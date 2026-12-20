//! The executor calls this adapter on its worker, never on the AppKit main thread.
use super::Snapshot;
use crate::assist::{
    action::Action,
    executor::Permit,
    frame::{DesktopPx, Rect},
    targeting::Control,
};
use anyhow::{Context, Result, ensure};
use block2::RcBlock;
use core_foundation::{
    array::CFArray,
    base::{CFHash, CFType, CFTypeRef, TCFType},
    boolean::CFBoolean,
    dictionary::CFDictionary,
    number::CFNumber,
    string::CFString,
};
use core_graphics::{
    base::kCGImageAlphaPremultipliedLast,
    color_space::CGColorSpace,
    context::CGContext,
    display::CGDisplay,
    event::{CGEvent, CGEventType, CGMouseButton, EventField},
    event_source::{CGEventSource, CGEventSourceStateID},
    geometry::{CGPoint, CGRect, CGSize},
    image::CGImage,
    window,
};
use foreign_types::ForeignType;
use image::RgbaImage;
use objc2::{
    msg_send,
    rc::{Retained, autoreleasepool},
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::{NSArray, NSError};
use std::{
    ffi::c_void,
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

#[link(name = "ScreenCaptureKit", kind = "framework")]
#[link(name = "AppKit", kind = "framework")]
#[link(name = "ApplicationServices", kind = "framework")]
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
    fn AXUIElementCreateSystemWide() -> CFTypeRef;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementSetMessagingTimeout(element: CFTypeRef, seconds: f32) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: CFTypeRef,
        key: CFTypeRef,
        out: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementCopyElementAtPosition(
        element: CFTypeRef,
        x: f32,
        y: f32,
        out: *mut CFTypeRef,
    ) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(value: CFTypeRef, kind: i32, out: *mut c_void) -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGEventSourceCounterForEventType(state: i32, kind: u32) -> u32;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
    fn IsSecureEventInputEnabled() -> u8;
    fn CGRectMakeWithDictionaryRepresentation(dict: CFTypeRef, r: *mut CGRect) -> bool;
    fn CGEventSetLocation(event: *mut c_void, p: CGPoint);
}

fn error(e: anyhow::Error) -> String {
    format!("macOS: {e:#}")
}
fn grants() -> Result<()> {
    unsafe {
        ensure!(AXIsProcessTrusted(), "Accessibility permission required");
        ensure!(
            CGPreflightScreenCaptureAccess(),
            "Screen Recording permission required"
        );
        ensure!(
            CGPreflightListenEventAccess(),
            "Input Monitoring permission required"
        );
        ensure!(
            IsSecureEventInputEnabled() == 0,
            "secure keyboard input is active"
        );
    }
    Ok(())
}

// Each copied value is owned by CFType. Check the dynamic type before passing
// data from another process to a more specific AX or CF API.
struct Ax(CFType);
impl Ax {
    fn new(value: CFType) -> Result<Self> {
        ensure!(
            value.type_of() == unsafe { AXUIElementGetTypeID() },
            "invalid AX element"
        );
        ensure!(
            unsafe { AXUIElementSetMessagingTimeout(value.as_CFTypeRef(), 0.25) } == 0,
            "cannot bound AX requests"
        );
        Ok(Self(value))
    }
    fn raw(&self) -> CFTypeRef {
        self.0.as_CFTypeRef()
    }
    fn attr(&self, key: &str) -> Result<Option<CFType>> {
        let mut value = ptr::null();
        let status = unsafe {
            AXUIElementCopyAttributeValue(self.raw(), CFString::new(key).as_CFTypeRef(), &mut value)
        };
        if matches!(status, -25205 | -25212) {
            return Ok(None);
        }
        ensure!(
            status == 0 && !value.is_null(),
            "AX {key} failed ({status})"
        );
        Ok(Some(unsafe { CFType::wrap_under_create_rule(value) }))
    }
    fn string(&self, key: &str) -> Result<Option<String>> {
        self.attr(key)?
            .map(|a| {
                Ok(a.downcast::<CFString>()
                    .context("invalid AX string")?
                    .to_string())
            })
            .transpose()
    }
    fn rect(&self) -> Result<Rect> {
        let position = self.attr("AXPosition")?.context("missing AX position")?;
        let size = self.attr("AXSize")?.context("missing AX size")?;
        let mut r = CGRect::default();
        unsafe {
            ensure!(
                position.type_of() == AXValueGetTypeID()
                    && size.type_of() == AXValueGetTypeID()
                    && AXValueGetValue(
                        position.as_CFTypeRef(),
                        1,
                        ptr::addr_of_mut!(r.origin).cast()
                    )
                    && AXValueGetValue(size.as_CFTypeRef(), 2, ptr::addr_of_mut!(r.size).cast()),
                "invalid AX bounds"
            );
        }
        rect(r)
    }
    fn secure(&self) -> Result<bool> {
        let role = self.string("AXRole")?.context("missing AX role")?;
        let sub = self.string("AXSubrole")?;
        Ok(role.contains("Secure")
            || sub.as_deref().is_some_and(|s| s.contains("Secure"))
            || (role == "AXTextField" && sub.is_none()))
    }
}

fn rect(r: CGRect) -> Result<Rect> {
    let [x, y, w, h] = [r.origin.x, r.origin.y, r.size.width, r.size.height];
    ensure!(
        [x, y, w, h]
            .iter()
            .all(|v| v.fract() == 0.0 && v.abs() <= 65535.)
            && w > 0.
            && h > 0.,
        "unsupported desktop geometry"
    );
    Ok(Rect {
        x: x as i32,
        y: y as i32,
        width: w as u32,
        height: h as u32,
    })
}
fn ax_window(pid: u32) -> Result<(Ax, Option<Ax>)> {
    ensure!(
        pid > 0 && unsafe { AXIsProcessTrusted() },
        "missing AX identity or permission"
    );
    let raw = unsafe { AXUIElementCreateApplication(pid.try_into()?) };
    ensure!(!raw.is_null(), "no AX application");
    let app = Ax::new(unsafe { CFType::wrap_under_create_rule(raw) })?;
    let window = Ax::new(app.attr("AXFocusedWindow")?.context("no focused window")?)?;
    let focus = app.attr("AXFocusedUIElement")?.map(Ax::new).transpose()?;
    if let Some(f) = &focus {
        ensure!(!f.secure()?, "secure or unknown text field");
    }
    Ok((window, focus))
}
fn hit(p: DesktopPx) -> Result<Ax> {
    unsafe {
        let system = AXUIElementCreateSystemWide();
        ensure!(!system.is_null(), "no AX desktop");
        let system = Ax::new(CFType::wrap_under_create_rule(system))?;
        let mut result = ptr::null();
        ensure!(
            AXUIElementCopyElementAtPosition(system.raw(), p.x as f32, p.y as f32, &mut result)
                == 0
                && !result.is_null(),
            "no AX hit"
        );
        Ax::new(CFType::wrap_under_create_rule(result))
    }
}
fn tree(pid: u32) -> Result<Vec<Control>> {
    let (window, focus) = ax_window(pid)?;
    let mut stack = vec![window];
    let mut controls = vec![];
    let mut remaining = 512;
    while let Some(node) = stack.pop() {
        ensure!(remaining > 0, "AX tree too large");
        remaining -= 1;
        if let Some(children) = node.attr("AXChildren")? {
            let array = children
                .downcast::<CFArray>()
                .context("invalid AX children")?;
            ensure!(
                array.len() as usize + stack.len() <= remaining,
                "AX tree too large"
            );
            for child in array.get_all_values() {
                stack.push(Ax::new(unsafe { CFType::wrap_under_get_rule(child) })?);
            }
        }
        let role = node.string("AXRole")?.context("missing AX role")?;
        let focused = focus.as_ref().is_some_and(|f| f.0 == node.0);
        let actionable = matches!(
            role.as_str(),
            "AXButton"
                | "AXCheckBox"
                | "AXRadioButton"
                | "AXLink"
                | "AXTextField"
                | "AXTextArea"
                | "AXPopUpButton"
        );
        if !actionable && !focused && role != "AXStaticText" {
            continue;
        }
        let rect = node.rect()?;
        let secure = node.secure()?;
        let enabled = node
            .attr("AXEnabled")?
            .and_then(|a| a.downcast::<CFBoolean>())
            .is_some_and(bool::from);
        let visible = hit(rect.center().context("empty control")?)?.0 == node.0;
        let name = if secure {
            String::new()
        } else {
            node.string("AXTitle")?
                .or(node.string("AXDescription")?)
                .unwrap_or_default()
        };
        controls.push(Control {
            id: unsafe { CFHash(node.raw()) } as u64,
            name,
            role,
            rect,
            enabled,
            focused,
            secure,
            visible,
            actionable,
        });
    }
    Ok(controls)
}
pub fn checked_controls(expected: &Snapshot) -> Result<Vec<Control>, String> {
    autoreleasepool(|_| {
        let controls = tree(expected.pid).map_err(error)?;
        let (current, _) = evidence(Some(expected.display)).map_err(error)?;
        if !current.same_context(expected) {
            return Err("The focused window changed while reading accessibility controls.".into());
        }
        Ok(controls)
    })
}

// ScreenCaptureKit callbacks may outlive a timed-out request. Blocks retain
// only owned data and copy the borrowed image before returning to the OS.
fn screenshot(id: u32, b: Rect) -> Result<RgbaImage> {
    let (tx, rx) = mpsc::channel();
    let content = AnyClass::get(c"SCShareableContent").context("ScreenCaptureKit unavailable")?;
    let manager = AnyClass::get(c"SCScreenshotManager").context("macOS 14 or newer required")?;
    let filter = AnyClass::get(c"SCContentFilter").context("missing content filter")?;
    let config = AnyClass::get(c"SCStreamConfiguration").context("missing stream configuration")?;
    let block = RcBlock::new(move |data: *mut AnyObject, err: *mut NSError| unsafe {
        if data.is_null() || !err.is_null() {
            let _ = tx.send(None);
            return;
        }
        let displays: Retained<NSArray<AnyObject>> = msg_send![data, displays];
        for i in 0..displays.count() {
            let d = displays.objectAtIndex(i);
            let number: u32 = msg_send![&*d, displayID];
            if number != id {
                continue;
            }
            let empty = NSArray::<AnyObject>::new();
            let alloc: objc2::rc::Allocated<AnyObject> = msg_send![filter, alloc];
            let f: Retained<AnyObject> =
                msg_send![alloc,initWithDisplay:&*d,excludingWindows:&*empty];
            let c: Retained<AnyObject> = msg_send![config, new];
            let _: () = msg_send![&*c,setWidth:b.width as usize];
            let _: () = msg_send![&*c,setHeight:b.height as usize];
            let _: () = msg_send![&*c,setShowsCursor:false];
            let send = tx.clone();
            let done = RcBlock::new(move |raw: *mut c_void, err: *mut NSError| {
                let image = if raw.is_null() || !err.is_null() {
                    None
                } else {
                    let image = std::mem::ManuallyDrop::new(CGImage::from_ptr(raw.cast()));
                    pixels(&image, b)
                };
                let _ = send.send(image);
            });
            let _: () = msg_send![manager,captureImageWithFilter:&*f,configuration:&*c,completionHandler:&*done];
            return;
        }
        let _ = tx.send(None);
    });
    unsafe {
        let _: () = msg_send![content,getShareableContentWithCompletionHandler:&*block];
    }
    rx.recv_timeout(Duration::from_secs(5))?
        .context("display capture failed")
}
fn pixels(image: &CGImage, b: Rect) -> Option<RgbaImage> {
    let (w, h) = (image.width(), image.height());
    if (w, h) != (b.width as usize, b.height as usize) {
        return None;
    }
    let mut ctx = CGContext::create_bitmap_context(
        None,
        w,
        h,
        8,
        4 * w,
        &CGColorSpace::create_device_rgb(),
        kCGImageAlphaPremultipliedLast,
    );
    ctx.draw_image(
        CGRect::new(&CGPoint::new(0., 0.), &CGSize::new(w as f64, h as f64)),
        image,
    );
    RgbaImage::from_raw(b.width, b.height, ctx.data().to_vec())
}

fn displays() -> Result<Vec<(u32, Rect)>> {
    let ids =
        CGDisplay::active_displays().map_err(|_| anyhow::anyhow!("cannot enumerate displays"))?;
    let mut found = vec![];
    for id in ids {
        let display = CGDisplay::new(id);
        let bounds = rect(display.bounds())?;
        ensure!(
            id != 0 && !display.is_in_mirror_set() && bounds.width * bounds.height <= 32_000_000,
            "unsupported display"
        );
        ensure!(
            found.iter().all(|&(_, b)| bounds.clip(b).is_none()),
            "overlapping displays"
        );
        found.push((id, bounds));
    }
    ensure!(!found.is_empty(), "no active display");
    Ok(found)
}

fn field(dict: &CFDictionary, key: CFTypeRef) -> Result<CFType> {
    let raw = *dict.find(key).context("missing window metadata")?;
    Ok(unsafe { CFType::wrap_under_get_rule(raw) })
}
fn number(dict: &CFDictionary, key: CFTypeRef) -> Result<i64> {
    field(dict, key)?
        .downcast::<CFNumber>()
        .and_then(|n| n.to_i64())
        .context("invalid window metadata")
}

// AX has no public window-number attribute. Require a unique, exact match
// in the on-screen window list rather than picking a window by title.
fn window_id(pid: u32, target: Rect) -> Result<u32> {
    let windows = window::copy_window_info(window::kCGWindowListOptionOnScreenOnly, 0)
        .context("no window list")?;
    let mut found = None;
    for raw in windows.get_all_values() {
        unsafe {
            let d = CFType::wrap_under_get_rule(raw)
                .downcast::<CFDictionary>()
                .context("invalid window")?;
            if number(&d, window::kCGWindowOwnerPID.cast())? != i64::from(pid)
                || number(&d, window::kCGWindowLayer.cast())? != 0
            {
                continue;
            }
            let bounds = field(&d, window::kCGWindowBounds.cast())?
                .downcast::<CFDictionary>()
                .context("missing window bounds")?;
            let mut r = CGRect::default();
            ensure!(
                CGRectMakeWithDictionaryRepresentation(bounds.as_CFTypeRef(), &mut r),
                "invalid window bounds"
            );
            if rect(r)? == target {
                let id = u32::try_from(number(&d, window::kCGWindowNumber.cast())?)?;
                ensure!(
                    id != 0 && found.replace(id).is_none(),
                    "ambiguous window identity"
                );
            }
        }
    }
    found.context("cannot identify focused window")
}

fn source() -> Result<CGEventSource> {
    CGEventSource::new(CGEventSourceStateID::CombinedSessionState)
        .map_err(|_| anyhow::anyhow!("cannot create event source"))
}

fn state() -> Result<((i32, i32), u64)> {
    unsafe {
        let event =
            CGEvent::new(source()?).map_err(|_| anyhow::anyhow!("cannot locate pointer"))?;
        let p = event.location();
        ensure!(p.x.is_finite() && p.y.is_finite(), "invalid pointer");
        ensure!(
            CGEventSourceFlagsState(0) & 0xffff0000 == 0
                && (0..32).all(|n| !CGEventSourceButtonState(0, n)),
            "release modifiers and mouse buttons"
        );
        // Include transitions, so moving away and back cannot restore approval.
        let counter = [1, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27]
            .into_iter()
            .map(|kind| u64::from(CGEventSourceCounterForEventType(0, kind)))
            .sum();
        Ok(((p.x.floor() as i32, p.y.floor() as i32), counter))
    }
}

fn evidence(index: Option<usize>) -> Result<(Snapshot, Rect)> {
    grants()?;
    let (pointer, keyboard) = state()?;
    let screens = displays()?;
    let workspace = AnyClass::get(c"NSWorkspace").context("AppKit unavailable")?;
    let pid = unsafe {
        let ws: Retained<AnyObject> = msg_send![workspace, sharedWorkspace];
        let app: Option<Retained<AnyObject>> = msg_send![&*ws, frontmostApplication];
        let app = app.context("no foreground application")?;
        let pid: i32 = msg_send![&*app, processIdentifier];
        u32::try_from(pid)?
    };
    ensure!(pid != std::process::id(), "MAGE is in front");
    let (ax, focused) = ax_window(pid)?;
    let r = ax.rect()?;
    let window = window_id(pid, r)?;
    let display = screens
        .iter()
        .position(|(_, b)| r.clip(*b) == Some(r))
        .context("window spans displays")?;
    ensure!(
        index.is_none_or(|i| i == display),
        "focused window outside selected display"
    );
    let (id, b) = screens[display];
    let geometry = (
        r.x.try_into()?,
        r.y.try_into()?,
        r.width.try_into()?,
        r.height.try_into()?,
    );
    let epoch = unsafe { CFHash(ax.raw()) } as u64;
    let focus_events = focused
        .as_ref()
        .map_or(0, |f| unsafe { CFHash(f.raw()) } as u64);
    ensure!(state()? == (pointer, keyboard), "desktop input changed");
    Ok((
        Snapshot {
            image: RgbaImage::default(),
            window,
            pid,
            display,
            origin: (b.x, b.y),
            pointer,
            monitor: (id, screens.into_iter().map(|s| s.0).collect()),
            geometry,
            focus: window,
            epoch,
            focus_events,
            configure_events: 0,
            keyboard,
            state: 0,
        },
        b,
    ))
}

fn capture(index: Option<usize>) -> Result<Snapshot> {
    let (mut s, b) = evidence(index)?;
    let image = screenshot(s.monitor.0, b)?;
    let (after, bounds) = evidence(Some(s.display))?;
    ensure!(after == s && bounds == b, "desktop changed during capture");
    s.image = image;
    Ok(s)
}

fn key(text: &str) -> Option<u16> {
    Some(match text.to_ascii_lowercase().as_str() {
        "enter" | "return" => 36,
        "tab" => 48,
        "space" => 49,
        "backspace" => 51,
        "escape" | "esc" => 53,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        _ => return None,
    })
}

fn supported(action: &Action) -> bool {
    match action {
        Action::Type { text } => {
            !text.is_empty()
                && text.encode_utf16().count() <= 20
                && !text.chars().any(char::is_control)
        }
        Action::Press { text } => key(text).is_some(),
        Action::Scroll { delta, .. } => (1..=3000).contains(&delta.unsigned_abs()),
        Action::Click { .. }
        | Action::DoubleClick { .. }
        | Action::RightClick { .. }
        | Action::Move { .. } => true,
        _ => false,
    }
}
fn events(s: &Snapshot, a: &Action) -> Result<Vec<CGEvent>> {
    use Action::*;
    ensure!(supported(a), "unsupported input");
    let failed = |()| anyhow::anyhow!("cannot construct event");
    let (x, y) = match a {
        Type { text } | Press { text } => {
            let (_, focus) = ax_window(s.pid)?;
            let f = focus.context("no focused control")?;
            let typing = matches!(a, Type { .. });
            let code = if typing {
                ensure!(
                    matches!(
                        f.string("AXRole")?.as_deref(),
                        Some("AXTextArea" | "AXTextField")
                    ),
                    "not a text field"
                );
                0
            } else {
                key(text).context("unsupported key")?
            };
            return [true, false]
                .into_iter()
                .map(|down| {
                    let e = CGEvent::new_keyboard_event(source()?, code, down).map_err(failed)?;
                    if typing {
                        e.set_string(text);
                    }
                    Ok(e)
                })
                .collect();
        }
        Move { x, y } => (Some(*x), Some(*y)),
        Click { x, y } | DoubleClick { x, y } | RightClick { x, y } | Scroll { x, y, .. } => {
            (*x, *y)
        }
        _ => anyhow::bail!("unsupported input"),
    };
    let axis = |v: f64, size: u32, origin: i32| -> Result<i32> {
        ensure!((0.0..=1000.0).contains(&v) && size > 0, "invalid position");
        Ok(origin + ((v * f64::from(size) / 1000.).round() as u32).min(size - 1) as i32)
    };
    let (x, y) = match (x, y) {
        (Some(x), Some(y)) => (
            axis(x, s.image.width(), s.origin.0)?,
            axis(y, s.image.height(), s.origin.1)?,
        ),
        (None, None) => s.pointer,
        _ => anyhow::bail!("incomplete position"),
    };
    let p = DesktopPx { x, y };
    let point = CGPoint::new(x.into(), y.into());
    let target = hit(p)?;
    let (window, _) = ax_window(s.pid)?;
    ensure!(
        !target.secure()? && target.attr("AXWindow")?.is_some_and(|w| w == window.0),
        "point not in focused window"
    );
    if let Scroll { delta, .. } = a {
        let event = CGEvent::new_scroll_event(source()?, 0, 1, *delta, 0, 0).map_err(failed)?;
        unsafe {
            CGEventSetLocation(event.as_ptr().cast(), point);
        }
        return Ok(vec![event]);
    }
    use CGEventType::*;
    if matches!(a, Move { .. }) {
        return Ok(vec![
            CGEvent::new_mouse_event(source()?, MouseMoved, point, CGMouseButton::Left)
                .map_err(failed)?,
        ]);
    }
    let mut result = vec![];
    for click in 1..=if matches!(a, DoubleClick { .. }) {
        2
    } else {
        1
    } {
        for down in [true, false] {
            let (kind, button) = if matches!(a, RightClick { .. }) {
                (
                    if down { RightMouseDown } else { RightMouseUp },
                    CGMouseButton::Right,
                )
            } else {
                (
                    if down { LeftMouseDown } else { LeftMouseUp },
                    CGMouseButton::Left,
                )
            };
            let event = CGEvent::new_mouse_event(source()?, kind, point, button).map_err(failed)?;
            event.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, click);
            result.push(event);
        }
    }
    Ok(result)
}

pub struct Desktop;
impl Desktop {
    pub fn connect() -> Result<Self, String> {
        grants().map_err(error)?;
        Ok(Self)
    }
    pub fn displays(&self) -> Result<Vec<super::DisplayInfo>, String> {
        Ok(displays()
            .map_err(error)?
            .iter()
            .enumerate()
            .map(|(i, (_, r))| (format!("Display {i} ({} × {})", r.width, r.height), *r))
            .collect())
    }
    pub fn observe(&self, index: Option<usize>) -> Result<Snapshot, String> {
        autoreleasepool(|_| capture(index).map_err(error))
    }
    pub fn supports(&self, a: &Action) -> bool {
        supported(a) && unsafe { CGPreflightPostEventAccess() }
    }
    pub(in crate::assist) fn inject(
        &self,
        permit: Permit<'_>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let (s, a) = permit.consume()?;
        autoreleasepool(|_| self.apply(s, a, cancel).map_err(error))
    }
    fn apply(&self, s: &Snapshot, a: &Action, cancel: &AtomicBool) -> Result<()> {
        let started = std::time::Instant::now();
        ensure!(self.supports(a), "input permission or action unavailable");
        ensure!(
            capture(Some(s.display))? == *s,
            "desktop changed before input"
        );
        let events = events(s, a)?;
        let (e, b) = evidence(Some(s.display))?;
        ensure!(
            s.same_context(&e)
                && e.pointer == s.pointer
                && e.origin == s.origin
                && s.image.dimensions() == (b.width, b.height),
            "target changed"
        );
        ensure!(
            started.elapsed() < Duration::from_secs(2) && !cancel.load(Ordering::SeqCst),
            "expired or cancelled"
        );
        // Never fall back to a global event tap. Keep each down/up pair together.
        for pair in events.chunks(2) {
            ensure!(!cancel.load(Ordering::SeqCst), "cancelled");
            for event in pair {
                event.post_to_pid(s.pid as i32);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_uncertain_geometry() {
        for x in [f64::NAN, 0.25, 65536.] {
            assert!(rect(CGRect::new(&CGPoint::new(x, 0.), &CGSize::new(1., 1.))).is_err());
        }
        assert!(rect(CGRect::default()).is_err());
    }
    #[test]
    fn reject_shortcuts_and_split_unicode() {
        assert!(key("cmd+w").is_none());
        assert!(key("Enter").is_some());
        assert!(!supported(&Action::Type { text: "\n".into() }));
        assert!(!supported(&Action::Type {
            text: "🍏".repeat(11)
        }));
        assert!(supported(&Action::Type {
            text: "🍏".repeat(10)
        }));
    }
}
