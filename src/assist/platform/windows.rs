//! Physical display coordinates throughout. SendInput is global: never activate a window,
//! change desktops, or fall back to window messages when a check fails.
use super::{Action, AtomicBool, Snapshot};
use crate::assist::{
    executor::Permit,
    frame::{DesktopPx, DisplayEpoch, DisplayId, Frame, FrameId, Rect},
    targeting::Control,
};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    mem::size_of,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{
            Com::*,
            Ole::*,
            StationsAndDesktops::*,
            Threading::*,
            Variant::{VT_BOOL, VT_I4},
        },
        UI::{Accessibility::*, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{BOOL, Interface},
};

pub struct Desktop;

fn error(e: anyhow::Error) -> String {
    format!("Windows desktop: {e:#}")
}

// Keep both thread-local settings scoped, including on an early return. The UIA interfaces
// are created after this guard and released before leaving the apartment.
struct ThreadContext(DPI_AWARENESS_CONTEXT);
impl ThreadContext {
    fn enter() -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let old = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            if old.0.is_null() {
                CoUninitialize();
                bail!("Physical display coordinates are unavailable.");
            }
            Ok(Self(old))
        }
    }
}
impl Drop for ThreadContext {
    fn drop(&mut self) {
        unsafe {
            SetThreadDpiAwarenessContext(self.0);
            CoUninitialize();
        }
    }
}

fn check_desktop() -> Result<()> {
    // UOI_IO is true only for the current input desktop. Do not follow a switch to
    // the lock screen, a UAC prompt, or even another ordinary desktop.
    unsafe {
        let desktop = GetThreadDesktop(GetCurrentThreadId())?;
        let mut active = BOOL::default();
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_IO,
            Some((&raw mut active).cast()),
            size_of::<BOOL>() as u32,
            None,
        )?;
        let mut name = [0u16; 32];
        GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            size_of::<[u16; 32]>() as u32,
            None,
        )?;
        ensure!(
            active.as_bool()
                && name
                    .split(|&c| c == 0)
                    .next()
                    .unwrap_or_default()
                    .iter()
                    .copied()
                    .eq("Default".encode_utf16()),
            "Not on the default input desktop."
        );
    }
    Ok(())
}

fn bounds(r: RECT) -> Result<Rect> {
    ensure!(
        r.right > r.left && r.bottom > r.top,
        "Invalid desktop rectangle."
    );
    Ok(Rect {
        x: r.left,
        y: r.top,
        width: r.right.abs_diff(r.left),
        height: r.bottom.abs_diff(r.top),
    })
}

#[derive(Clone, Debug, PartialEq)]
struct Monitor {
    id: usize,
    device: [u16; 32],
    rect: Rect,
    dpi: (u32, u32),
}

fn monitors() -> Result<Vec<Monitor>> {
    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // EnumDisplayMonitors invokes this synchronously, with our live vector as LPARAM.
        unsafe { (*(data.0 as *mut Vec<HMONITOR>)).push(m) };
        BOOL(1)
    }
    check_desktop()?;
    let mut handles: Vec<HMONITOR> = vec![];
    unsafe {
        ensure!(
            EnumDisplayMonitors(
                None,
                None,
                Some(collect),
                LPARAM((&raw mut handles) as isize)
            )
            .as_bool()
                && !handles.is_empty(),
            "Display enumeration failed."
        );
        let mut result = Vec::new();
        for m in handles {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            ensure!(
                GetMonitorInfoW(m, &raw mut info.monitorInfo).as_bool(),
                "Missing display geometry."
            );
            let (mut x, mut y) = (0, 0);
            GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y)?;
            result.push(Monitor {
                id: m.0 as usize,
                device: info.szDevice,
                rect: bounds(info.monitorInfo.rcMonitor)?,
                dpi: (x, y),
            });
        }
        result.sort_by_key(|m| m.device);
        Ok(result)
    }
}

fn capture(r: Rect) -> Result<RgbaImage> {
    let (w, h) = (i32::try_from(r.width)?, i32::try_from(r.height)?);
    let pixels = u64::from(r.width) * u64::from(r.height);
    ensure!(
        pixels > 0 && pixels <= 33_554_432,
        "Unsupported display size."
    );
    let mut data = vec![0u8; pixels as usize * 4];
    // GetDIBits requires the bitmap to be deselected. Destroy the memory DC before
    // reading it, even when the blit failed. Never publish a partial frame.
    unsafe {
        let screen = GetDC(None);
        ensure!(!screen.is_invalid(), "No screen DC.");
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, w, h);
        let copied = !memory.is_invalid()
            && !bitmap.is_invalid()
            && !SelectObject(memory, bitmap.into()).is_invalid()
            && BitBlt(
                memory,
                0,
                0,
                w,
                h,
                Some(screen),
                r.x,
                r.y,
                SRCCOPY | CAPTUREBLT,
            )
            .is_ok();
        let released = !memory.is_invalid() && DeleteDC(memory).as_bool();
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let complete = copied
            && released
            && GetDIBits(
                screen,
                bitmap,
                0,
                r.height,
                Some(data.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            ) == h;
        if !bitmap.is_invalid() {
            let _ = DeleteObject(bitmap.into());
        }
        ReleaseDC(None, screen);
        ensure!(complete, "Incomplete screen capture.");
    }
    for px in data.chunks_exact_mut(4) {
        px.swap(0, 2);
        px[3] = 255;
    }
    ensure!(
        data.chunks_exact(4).any(|px| px != &data[..4]),
        "Blank display capture."
    );
    RgbaImage::from_raw(r.width, r.height, data).context("Invalid frame.")
}

#[derive(PartialEq)]
struct Guard {
    displays: Vec<Monitor>,
    window: HWND,
    focus: HWND,
    pid: u32,
    created: u64,
    geometry: Rect,
    layout: usize,
    pointer: (i32, i32),
    last_input: u32,
}

fn owner(hwnd: HWND) -> Result<(u32, u32)> {
    let mut pid = 0;
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    ensure!(
        tid != 0 && pid != 0 && pid != unsafe { GetCurrentProcessId() },
        "Unknown or local window owner."
    );
    Ok((tid, pid))
}

impl Guard {
    fn read(display: usize) -> Result<Self> {
        let displays = monitors()?;
        let monitor = displays.get(display).context("Missing selected display.")?;
        unsafe {
            let window = GetForegroundWindow();
            let (tid, pid) = owner(window)?;
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            GetGUIThreadInfo(tid, &mut gui)?;
            ensure!(
                gui.hwndActive == window
                    && gui.hwndCapture.is_invalid()
                    && gui.hwndMenuOwner.is_invalid()
                    && gui.hwndMoveSize.is_invalid()
                    && GetAncestor(gui.hwndFocus, GA_ROOT) == window
                    && owner(gui.hwndFocus)? == (tid, pid)
                    && IsWindowVisible(window).as_bool()
                    && IsWindowEnabled(gui.hwndFocus).as_bool()
                    && !IsIconic(window).as_bool(),
                "No stable foreground focus."
            );
            let mut rect = RECT::default();
            DwmGetWindowAttribute(
                window,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&raw mut rect).cast(),
                size_of::<RECT>() as u32,
            )?;
            let geometry = bounds(rect)?;
            ensure!(
                geometry.clip(monitor.rect) == Some(geometry),
                "Foreground window must fit the selected display."
            );
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
            let mut start = FILETIME::default();
            let times = GetProcessTimes(
                process,
                &mut start,
                &mut FILETIME::default(),
                &mut FILETIME::default(),
                &mut FILETIME::default(),
            );
            CloseHandle(process)?;
            times?;
            let created = (u64::from(start.dwHighDateTime) << 32) | u64::from(start.dwLowDateTime);
            let layout = GetKeyboardLayout(tid).0 as usize;
            ensure!(
                created != 0 && layout != 0,
                "Incomplete foreground identity."
            );
            let mut p = POINT::default();
            GetCursorPos(&mut p)?;
            let mut last = LASTINPUTINFO {
                cbSize: size_of::<LASTINPUTINFO>() as u32,
                ..Default::default()
            };
            ensure!(
                GetLastInputInfo(&mut last).as_bool()
                    && (1..=254).all(|vk| GetAsyncKeyState(vk) >= 0),
                "Input state is unavailable or busy."
            );
            Ok(Self {
                displays,
                window,
                focus: gui.hwndFocus,
                pid,
                created,
                geometry,
                layout,
                pointer: (p.x, p.y),
                last_input: last.dwTime,
            })
        }
    }
}

fn hash(value: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

fn runtime_id(element: &IUIAutomationElement) -> Result<u64> {
    // UIA returns an owned SAFEARRAY of signed 32-bit integers, not a pointer identity.
    unsafe {
        let array = element.GetRuntimeId()?;
        ensure!(!array.is_null(), "Missing UIA identity.");
        let result = (|| -> Result<u64> {
            ensure!(
                SafeArrayGetDim(array) == 1
                    && SafeArrayGetVartype(array)? == VT_I4
                    && SafeArrayGetElemsize(array) == 4,
                "Invalid UIA identity."
            );
            let lo = SafeArrayGetLBound(array, 1)?;
            let hi = SafeArrayGetUBound(array, 1)?;
            ensure!(
                hi >= lo && hi.abs_diff(lo) < 128,
                "Invalid runtime ID length."
            );
            let mut parts = vec![];
            for i in lo..=hi {
                let mut part = 0i32;
                SafeArrayGetElement(array, &i, (&raw mut part).cast())?;
                parts.push(part);
            }
            Ok(hash(parts))
        })();
        SafeArrayDestroy(array)?;
        result
    }
}

fn automation() -> Result<IUIAutomation> {
    unsafe {
        let api: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        api.SetConnectionTimeout(500)?;
        api.SetTransactionTimeout(500)?;
        Ok(api.cast()?)
    }
}

fn password(node: &IUIAutomationElement) -> Result<bool> {
    // CurrentIsPassword substitutes false for a missing property. In particular,
    // never accept this default for an editable input.
    unsafe {
        if node.CurrentControlType()? == UIA_EditControlTypeId {
            let value = node.GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, true)?;
            ensure!(value.vt() == VT_BOOL, "Unknown edit security state.");
            return Ok(bool::try_from(&value)?);
        }
        Ok(node.CurrentIsPassword()?.as_bool())
    }
}

#[allow(non_upper_case_globals)] // Match the Windows SDK's UIA_*ControlTypeId names.
fn control_map(g: &Guard) -> Result<Vec<Control>> {
    let api = automation()?;
    let start = Instant::now();
    let mut controls = vec![];
    unsafe {
        let focus = api.GetFocusedElement()?;
        ensure!(
            focus.CurrentProcessId()? as u32 == g.pid && !password(&focus)?,
            "Unknown or protected focus."
        );
        let focus_id = runtime_id(&focus)?;
        let condition = api.CreateTrueCondition()?;
        let mut nodes = vec![(api.ElementFromHandle(g.window)?, 0)];
        let mut seen = 0;
        while let Some((node, depth)) = nodes.pop() {
            seen += 1;
            ensure!(depth <= 32, "Control tree is too deep.");
            ensure!(
                start.elapsed() < Duration::from_secs(2),
                "Control inspection timed out."
            );
            ensure!(
                node.CurrentProcessId()? as u32 == g.pid,
                "Unexpected embedded process."
            );
            let children = node.FindAll(TreeScope_Children, &condition)?;
            let count = children.Length()?;
            ensure!(
                count >= 0 && seen + nodes.len() + count as usize <= 512,
                "Control tree is too large."
            );
            for index in (0..count).rev() {
                nodes.push((children.GetElement(index)?, depth + 1));
            }
            if node.CurrentIsOffscreen()?.as_bool() {
                continue;
            }
            let kind = node.CurrentControlType()?;
            let secure = password(&node)?;
            let focused = node.CurrentHasKeyboardFocus()?.as_bool();
            let role = match kind {
                UIA_ButtonControlTypeId => "button",
                UIA_EditControlTypeId => "edit",
                UIA_HyperlinkControlTypeId => "link",
                UIA_CheckBoxControlTypeId => "checkbox",
                UIA_RadioButtonControlTypeId => "radio",
                UIA_ListItemControlTypeId => "item",
                UIA_TabItemControlTypeId => "tab",
                UIA_ComboBoxControlTypeId => "combobox",
                UIA_ScrollBarControlTypeId => "scrollbar",
                UIA_SliderControlTypeId => "slider",
                _ => "other",
            };
            let id = runtime_id(&node)?;
            ensure!(
                id != 0 && !controls.iter().any(|c: &Control| c.id == id),
                "Duplicate or empty control identity."
            );
            ensure!(
                focused == (id == focus_id) && (!focused || !secure),
                "Inconsistent keyboard focus."
            );
            let rect = bounds(node.CurrentBoundingRectangle()?)?
                .clip(g.geometry)
                .context("Control outside the foreground window.")?;
            let name = if secure {
                String::new()
            } else {
                let label = node.CurrentName()?;
                ensure!(label.len() <= 512, "UIA name is too long.");
                String::from_utf16(&label)?
            };
            controls.push(Control {
                id,
                name,
                role: role.into(),
                rect,
                enabled: node.CurrentIsEnabled()?.as_bool(),
                visible: true,
                secure,
                actionable: role != "other",
                focused,
            });
        }
        ensure!(
            controls.iter().filter(|c| c.focused).count() == 1
                && runtime_id(&api.GetFocusedElement()?)? == focus_id,
            "No unique focused control."
        );
    }
    Ok(controls)
}

fn observe(display: Option<usize>) -> Result<(Snapshot, Vec<Control>, Guard)> {
    let index = match display {
        Some(i) => i,
        None if monitors()?.len() == 1 => 0,
        None => bail!("Select one display explicitly."),
    };
    let g = Guard::read(index)?;
    let m = &g.displays[index];
    let controls = control_map(&g)?;
    let image = capture(m.rect)?;
    ensure!(Guard::read(index)? == g, "Desktop changed during capture.");
    let r = g.geometry;
    // Windows user handles have 32 significant bits. Keep the entire monitor topology,
    // DPI, UIA evidence and keyboard layout in the context checked after review.
    let snapshot = Snapshot {
        image,
        window: g.window.0 as u32,
        pid: g.pid,
        display: index,
        origin: (m.rect.x, m.rect.y),
        pointer: g.pointer,
        monitor: (
            index.try_into()?,
            g.displays
                .iter()
                .flat_map(|d| {
                    let mut words = vec![
                        d.id as u32,
                        (d.id as u64 >> 32) as u32,
                        d.rect.x as u32,
                        d.rect.y as u32,
                        d.rect.width,
                        d.rect.height,
                        d.dpi.0,
                        d.dpi.1,
                    ];
                    words.extend(d.device.map(u32::from));
                    words
                })
                .collect(),
        ),
        geometry: (
            r.x.try_into()?,
            r.y.try_into()?,
            r.width.try_into()?,
            r.height.try_into()?,
        ),
        focus: g.focus.0 as u32,
        epoch: g.created,
        focus_events: runtime_focus(&controls)?,
        configure_events: u64::from(g.last_input),
        keyboard: hash((g.layout, format!("{controls:?}"))),
        state: 0,
    };
    Ok((snapshot, controls, g))
}

fn runtime_focus(controls: &[Control]) -> Result<u64> {
    controls
        .iter()
        .find(|c| c.focused)
        .map(|c| c.id)
        .context("Missing focus.")
}

pub fn checked_controls(expected: &Snapshot) -> Result<Vec<Control>, String> {
    let _context = ThreadContext::enter().map_err(error)?;
    let (fresh, controls, _) = observe(Some(expected.display)).map_err(error)?;
    if &fresh != expected {
        return Err("Desktop changed during control inspection.".into());
    }
    Ok(controls)
}

enum Plan {
    Keys(Vec<INPUT>),
    Pointer(Option<(f64, f64)>, Vec<INPUT>),
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                dwFlags: flags,
                mouseData: data as u32,
                ..Default::default()
            },
        },
    }
}

fn stroke(vk: VIRTUAL_KEY, unit: u16, flags: KEYBD_EVENT_FLAGS) -> [INPUT; 2] {
    [flags, flags | KEYEVENTF_KEYUP].map(|dw_flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: unit,
                dwFlags: dw_flags,
                ..Default::default()
            },
        },
    })
}

fn plan(action: &Action) -> Result<Plan> {
    use Action::*;
    let (x, y, events) = match action {
        Type { text } => {
            ensure!(
                !text.is_empty() && text.len() <= 512 && !text.chars().any(char::is_control),
                "Type short printable text only."
            );
            return Ok(Plan::Keys(
                text.encode_utf16()
                    .flat_map(|unit| stroke(VIRTUAL_KEY(0), unit, KEYEVENTF_UNICODE))
                    .collect(),
            ));
        }
        Press { text } => {
            let vk = match text.as_str() {
                "enter" => VK_RETURN,
                "escape" => VK_ESCAPE,
                "backspace" => VK_BACK,
                "tab" => VK_TAB,
                "space" => VK_SPACE,
                _ => bail!("Unsupported key."),
            };
            return Ok(Plan::Keys(stroke(vk, 0, KEYBD_EVENT_FLAGS(0)).to_vec()));
        }
        Move { x, y } => (Some(*x), Some(*y), vec![]),
        Click { x, y } | RightClick { x, y } | DoubleClick { x, y } => {
            let (down, up) = if matches!(action, RightClick { .. }) {
                (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
            } else {
                (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
            };
            let clicks = if matches!(action, DoubleClick { .. }) {
                2
            } else {
                1
            };
            (
                *x,
                *y,
                [mouse(down, 0, 0, 0), mouse(up, 0, 0, 0)].repeat(clicks),
            )
        }
        Scroll { x, y, delta } if (1..=3000).contains(&delta.unsigned_abs()) => {
            let notches = delta.unsigned_abs().div_ceil(200) as i32;
            (
                *x,
                *y,
                vec![mouse(
                    MOUSEEVENTF_WHEEL,
                    0,
                    0,
                    -delta.signum() * notches * WHEEL_DELTA as i32,
                )],
            )
        }
        _ => bail!("Unsupported desktop action."),
    };
    let point = match (x, y) {
        (Some(x), Some(y)) if (0.0..=1000.0).contains(&x) && (0.0..=1000.0).contains(&y) => {
            Some((x, y))
        }
        (None, None) => None,
        _ => bail!("Invalid grid point."),
    };
    Ok(Plan::Pointer(point, events))
}

fn absolute(pixel: i32, origin: i32, size: i32) -> Result<i32> {
    let offset = i64::from(pixel) - i64::from(origin);
    ensure!(
        (1..=65536).contains(&size) && (0..i64::from(size)).contains(&offset),
        "Outside the virtual screen."
    );
    Ok(((offset * 65536 + 32768) / i64::from(size)) as i32)
}

fn check_point(g: &Guard, point: DesktopPx, target: Option<u64>) -> Result<()> {
    ensure!(g.geometry.contains(point), "Outside foreground window.");
    let p = POINT {
        x: point.x,
        y: point.y,
    };
    unsafe {
        let hit = WindowFromPoint(p);
        ensure!(
            GetAncestor(hit, GA_ROOT) == g.window
                && owner(hit)?.1 == g.pid
                && IsWindowEnabled(hit).as_bool(),
            "Obscured or disabled point."
        );
        if let Some(id) = target {
            let element = automation()?.ElementFromPoint(p)?;
            ensure!(
                id != 0
                    && runtime_id(&element)? == id
                    && element.CurrentProcessId()? as u32 == g.pid
                    && !password(&element)?
                    && element.CurrentIsEnabled()?.as_bool(),
                "Pointer target changed."
            );
        }
    }
    Ok(())
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        let _context = ThreadContext::enter().map_err(error)?;
        monitors().map_err(error)?;
        automation().map_err(error)?;
        Ok(Self)
    }

    pub fn displays(&self) -> Result<Vec<super::DisplayInfo>, String> {
        let _context = ThreadContext::enter().map_err(error)?;
        Ok(monitors()
            .map_err(error)?
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let r = m.rect;
                let description =
                    format!("display {i}: {}x{} at {},{}", r.width, r.height, r.x, r.y);
                (description, r)
            })
            .collect())
    }

    pub fn observe(&self, display: Option<usize>) -> Result<Snapshot, String> {
        let _context = ThreadContext::enter().map_err(error)?;
        observe(display).map(|v| v.0).map_err(error)
    }

    pub fn supports(&self, action: &Action) -> bool {
        plan(action).is_ok()
    }

    pub(in crate::assist) fn inject(
        &self,
        permit: Permit<'_>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let (snapshot, action) = permit.consume()?;
        execute(snapshot, action, cancel).map_err(error)
    }
}

fn execute(expected: &Snapshot, action: &Action, cancel: &AtomicBool) -> Result<()> {
    let started = Instant::now();
    let _context = ThreadContext::enter()?;
    let plan = plan(action)?;
    let (fresh, controls, mut guard) = observe(Some(expected.display))?;
    ensure!(&fresh == expected, "Desktop changed since review.");
    let send = |g: &Guard, events: &[INPUT]| -> Result<()> {
        ensure!(Guard::read(expected.display)? == *g, "Input interrupted.");
        ensure!(
            !cancel.load(Ordering::SeqCst) && started.elapsed() < Duration::from_secs(2),
            "Input cancelled or expired."
        );
        // Submit balanced down/up events together. A short write may have effects;
        // report it once, never replay or attempt an alternative injection path.
        let sent = unsafe { SendInput(events, size_of::<INPUT>() as i32) };
        ensure!(
            sent as usize == events.len(),
            "Input blocked or incomplete. Check the desktop."
        );
        Ok(())
    };
    match plan {
        Plan::Keys(events) => {
            let focus = controls.iter().find(|c| c.focused).context("No focus.")?;
            ensure!(
                focus.enabled
                    && focus.actionable
                    && !focus.secure
                    && (!matches!(action, Action::Type { .. }) || focus.role == "edit"),
                "Not a supported focused control."
            );
            let live = unsafe { automation()?.GetFocusedElement()? };
            ensure!(
                runtime_id(&live)? == focus.id && !password(&live)?,
                "Focus changed."
            );
            send(&guard, &events)
        }
        Plan::Pointer(position, events) => {
            let rect = guard.displays[expected.display].rect;
            let frame = Frame::full(
                FrameId(1),
                DisplayId(expected.display as u64 + 1),
                DisplayEpoch(1),
                1,
                rect,
                Some(expected.window.into()),
            )
            .map_err(anyhow::Error::msg)?;
            let point = match position {
                Some((x, y)) => frame.grid_xy(x, y).context("Invalid grid point.")?,
                None => DesktopPx {
                    x: guard.pointer.0,
                    y: guard.pointer.1,
                },
            };
            ensure!(rect.contains(point), "Pointer outside selected display.");
            let target = if events.is_empty() {
                None
            } else {
                let mut hits = controls
                    .iter()
                    .filter(|c| c.visible && (c.actionable || c.secure) && c.rect.contains(point));
                let hit = hits.next().context("No pointer target.")?;
                ensure!(
                    hits.next().is_none() && hit.enabled && !hit.secure,
                    "Ambiguous or protected target."
                );
                Some(hit.id)
            };
            check_point(&guard, point, target)?;
            if (point.x, point.y) != guard.pointer {
                let (x, y) = unsafe {
                    (
                        absolute(
                            point.x,
                            GetSystemMetrics(SM_XVIRTUALSCREEN),
                            GetSystemMetrics(SM_CXVIRTUALSCREEN),
                        )?,
                        absolute(
                            point.y,
                            GetSystemMetrics(SM_YVIRTUALSCREEN),
                            GetSystemMetrics(SM_CYVIRTUALSCREEN),
                        )?,
                    )
                };
                let movement = mouse(
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    x,
                    y,
                    0,
                );
                send(&guard, &[movement])?;
                let after = Guard::read(expected.display)?;
                guard.pointer = (point.x, point.y);
                guard.last_input = after.last_input;
                ensure!(
                    after == guard,
                    "Pointer missed its target or focus changed."
                );
                if !events.is_empty() {
                    ensure!(
                        control_map(&guard)? == controls && capture(rect)? == expected.image,
                        "Hover changed the reviewed target."
                    );
                    check_point(&guard, point, target)?;
                }
            }
            if !events.is_empty() {
                send(&guard, &events)?;
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_coordinates_round_trip_on_negative_origin_displays() {
        for offset in 0..5760 {
            let x = absolute(offset - 1920, -1920, 5760).unwrap();
            assert_eq!(x * 5760 / 65536, offset);
        }
        assert!(absolute(-1921, -1920, 5760).is_err());
        assert!(absolute(3840, -1920, 5760).is_err());
        assert!(absolute(1, 0, 65537).is_err());
    }

    #[test]
    fn rejects_partial_positions_chords_controls_and_oversized_input() {
        assert!(
            plan(&Action::Click {
                x: Some(4.),
                y: None
            })
            .is_err()
        );
        assert!(plan(&Action::Move { x: f64::NAN, y: 0. }).is_err());
        assert!(
            plan(&Action::Press {
                text: "alt+tab".into()
            })
            .is_err()
        );
        for text in ["".into(), "a\\nb".into(), "a".repeat(513)] {
            assert!(plan(&Action::Type { text }).is_err());
        }
        assert!(
            plan(&Action::Scroll {
                x: None,
                y: None,
                delta: i32::MIN
            })
            .is_err()
        );
    }

    #[test]
    fn unicode_events_are_balanced_without_clipboard_or_layout_changes() {
        let Plan::Keys(events) = plan(&Action::Type {
            text: "é🦀".into()
        })
        .unwrap() else {
            panic!()
        };
        assert_eq!(events.len(), 6);
        for (pair, unit) in events.chunks_exact(2).zip("é🦀".encode_utf16()) {
            assert!(pair.iter().all(|e| e.r#type == INPUT_KEYBOARD));
            unsafe {
                assert_eq!(pair[0].Anonymous.ki.wScan, unit);
                assert_eq!(pair[1].Anonymous.ki.wScan, unit);
                assert_eq!(pair[0].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
                assert_eq!(
                    pair[1].Anonymous.ki.dwFlags,
                    KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                );
            }
        }
    }
}
