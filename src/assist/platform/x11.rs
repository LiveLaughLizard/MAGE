use super::{Action, AtomicBool, Snapshot};
mod paste;
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use std::{cell::Cell, sync::atomic::Ordering};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        randr::{ConnectionExt as _, MonitorInfo, NotifyMask},
        xinput::{self, ConnectionExt as _, XIEventMask as Xi},
        xkb::{self, ConnectionExt as _},
        xproto::*,
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SwitchTarget {
    pub window: Window,
    pub pid: u32,
    client: u32,
    listed: bool,
    title_atom: Atom,
    parents: [Window; 8],
    bounds: (i16, i16, u16, u16),
}

fn normal_state(property: &GetPropertyReply, state: Atom) -> bool {
    property.type_ == state
        && property.bytes_after == 0
        && property.value_len == 2
        && property.value32().and_then(|mut values| values.next()) == Some(1)
}

fn exact_title(property: &GetPropertyReply, encoding: Atom, title: &str) -> bool {
    property.type_ == encoding
        && property.format == 8
        && property.bytes_after == 0
        && property.value == title.as_bytes()
        // STRING is Latin-1, not UTF-8. Only their printable ASCII subset agrees.
        && (encoding != u32::from(AtomEnum::STRING)
            || title.bytes().all(|b| (0x20..=0x7e).contains(&b)))
}

fn managed_windows(property: &GetPropertyReply) -> Result<Option<Vec<Window>>> {
    if property.type_ == x11rb::NONE {
        return Ok(None);
    }
    ensure!(
        property.type_ == u32::from(AtomEnum::WINDOW)
            && property.format == 32
            && property.bytes_after == 0,
        "invalid or oversized window list"
    );
    let windows: Vec<_> = property.value32().context("invalid window list")?.collect();
    let mut seen = std::collections::HashSet::new();
    ensure!(
        windows.iter().all(|&id| id != 0 && seen.insert(id)),
        "invalid or duplicate window in client list"
    );
    Ok(Some(windows))
}

pub struct Desktop {
    exclude: Cell<Option<Window>>,
    display_name: Option<String>,
    conn: RustConnection,
    root: Window,
    pid_atom: Atom,
    epoch: Cell<u64>,
    focus_events: Cell<u64>,
    configure_events: Cell<u64>,
    keyboard: Cell<u64>,
    synthetic: Option<Sources>,
}

#[derive(PartialEq)]
struct Sources {
    keyboard: u16,
    pointer: u16,
}

impl Sources {
    fn query(conn: &RustConnection) -> Result<Option<Self>> {
        use xinput::DeviceType;
        let devices = conn.xinput_xi_query_device(0u16)?.reply()?.infos;
        let unique = |name: &[u8], kind| {
            let mut matches = devices
                .iter()
                .filter(|d| d.enabled && d.type_ == kind && d.name == name);
            let id = matches.next()?.deviceid;
            matches.next().is_none().then_some(id)
        };
        let keyboard = unique(b"Virtual core XTEST keyboard", DeviceType::SLAVE_KEYBOARD);
        let pointer = unique(b"Virtual core XTEST pointer", DeviceType::SLAVE_POINTER);
        Ok(keyboard
            .zip(pointer)
            .map(|(keyboard, pointer)| Self { keyboard, pointer }))
    }

    fn source(&self, kind: u8) -> u16 {
        if matches!(kind, KEY_PRESS_EVENT | KEY_RELEASE_EVENT) {
            self.keyboard
        } else {
            self.pointer
        }
    }
}

pub(crate) fn overlay_window(c: &RustConnection, root: Window, title: &str) -> Result<Window> {
    let atom = c.intern_atom(false, b"_NET_WM_NAME")?.reply()?.atom;
    let mut windows = c.query_tree(root)?.reply()?.children;
    // A reparenting manager can put the client inside a decoration frame.
    if let Ok(reply) = c
        .get_property(
            false,
            root,
            c.intern_atom(false, b"_NET_CLIENT_LIST")?.reply()?.atom,
            AtomEnum::WINDOW,
            0,
            4096,
        )?
        .reply()
        && let Some(clients) = reply.value32()
    {
        windows.extend(clients);
    }
    for window in windows.into_iter().rev() {
        if let Ok(reply) = c
            .get_property(false, window, atom, AtomEnum::ANY, 0, 128)?
            .reply()
            && reply.value == title.as_bytes()
            && paste::client(c, window, std::process::id()).is_ok()
        {
            return Ok(window);
        }
    }
    anyhow::bail!("Could not identify the new Assist window.")
}

fn error(e: anyhow::Error) -> String {
    format!("X11: {e:#}")
}

fn glide(
    start: (i16, i16),
    end: (i16, i16),
    mut step: impl FnMut((i16, i16), (i16, i16)) -> Result<()>,
) -> Result<()> {
    let mut previous = start;
    for i in 1..=24 {
        let t = f64::from(i) / 24.0;
        let ease = t * t * (3.0 - 2.0 * t);
        let axis =
            |a: i16, b: i16| (f64::from(a) + (f64::from(b) - f64::from(a)) * ease).round() as i16;
        let next = (axis(start.0, end.0), axis(start.1, end.1));
        if next != previous {
            step(previous, next)?;
            previous = next;
        }
    }
    Ok(())
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        if crate::assist::portal::wayland() {
            return Err("Wayland input blocked. Use portal guard to check focus and takeover; XWayland fallback is forbidden.".into());
        }
        Self::open(None).map_err(error)
    }

    fn open(name: Option<&str>) -> Result<Self> {
        let (conn, screen) = x11rb::connect(name)?;
        // Session variables can be missing in a terminal or service.
        ensure!(
            !conn.query_extension(b"XWAYLAND")?.reply()?.present,
            "Wayland input blocked. XWayland fallback is forbidden."
        );
        let root = conn.setup().roots[screen].root;
        ensure!(
            conn.xkb_use_extension(1, 0)?.reply()?.supported,
            "XKB is required to verify the active keyboard layout"
        );
        let version = conn.randr_query_version(1, 5)?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (1, 5),
            "RandR 1.5 is required"
        );
        conn.randr_select_input(
            root,
            NotifyMask::SCREEN_CHANGE
                | NotifyMask::CRTC_CHANGE
                | NotifyMask::OUTPUT_CHANGE
                | NotifyMask::RESOURCE_CHANGE,
        )?
        .check()?;
        let version = conn.xinput_xi_query_version(2, 2)?.reply()?;
        ensure!(
            (version.major_version, version.minor_version) >= (2, 2),
            "XInput 2.2 is required to detect takeover"
        );
        conn.xinput_xi_select_events(
            root,
            &[
                xinput::EventMask {
                    deviceid: 1,
                    mask: vec![
                        Xi::RAW_KEY_PRESS
                            | Xi::RAW_KEY_RELEASE
                            | Xi::RAW_MOTION
                            | Xi::RAW_BUTTON_PRESS
                            | Xi::RAW_BUTTON_RELEASE
                            | Xi::RAW_TOUCH_BEGIN
                            | Xi::RAW_TOUCH_UPDATE
                            | Xi::RAW_TOUCH_END,
                    ],
                },
                xinput::EventMask {
                    deviceid: 0,
                    mask: vec![Xi::HIERARCHY],
                },
            ],
        )?
        .check()?;
        let pid_atom = conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
        let synthetic = if conn.query_extension(b"XTEST")?.reply()?.present {
            conn.xtest_get_version(2, 2)?.reply()?;
            Sources::query(&conn)?
        } else {
            None
        };
        Ok(Self {
            exclude: Cell::new(None),
            display_name: name.map(str::to_owned),
            conn,
            root,
            pid_atom,
            epoch: Cell::new(0),
            focus_events: Cell::new(0),
            configure_events: Cell::new(0),
            keyboard: Cell::new(0),
            synthetic,
        })
    }

    fn monitors(&self) -> Result<Vec<MonitorInfo>> {
        Ok(self
            .conn
            .randr_get_monitors(self.root, true)?
            .reply()?
            .monitors)
    }

    pub fn displays(&self) -> Result<Vec<super::DisplayInfo>, String> {
        self.monitors()
            .map_err(error)?
            .iter()
            .map(|m| {
                let name = self
                    .conn
                    .get_atom_name(m.name)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?
                    .name;
                let bounds = crate::assist::frame::Rect {
                    x: m.x.into(),
                    y: m.y.into(),
                    width: m.width.into(),
                    height: m.height.into(),
                };
                let description = format!(
                    "{} ({}×{} at {}, {})",
                    String::from_utf8_lossy(&name),
                    m.width,
                    m.height,
                    m.x,
                    m.y
                );
                Ok((description, bounds))
            })
            .collect()
    }

    // Count transient activity, including a pointer or focus that moved away and back.
    // Only suppress one matching XI2 echo from our own checked XTEST request.
    fn drain(&self, mut own: Option<(u64, u8, u32)>) -> Result<()> {
        while let Some((event, seq)) = self.conn.poll_for_event_with_sequence()? {
            let (kind, detail, source) = match event {
                // Xvfb announces its initial mapping when the first XTEST key
                // arrives. The guard re-resolves the plan before continuing.
                Event::MappingNotify(_) => continue,
                // FocusOut may also describe the pointer's path to the root.
                // Count returns, not departures; every snapshot separately
                // checks that the original window is actually focused.
                Event::FocusOut(_) => continue,
                Event::FocusIn(_) => {
                    self.focus_events.set(self.focus_events.get() + 1);
                    continue;
                }
                Event::ConfigureNotify(_) => {
                    self.configure_events.set(self.configure_events.get() + 1);
                    continue;
                }
                Event::XinputRawKeyPress(e) => (KEY_PRESS_EVENT, e.detail, e.sourceid),
                Event::XinputRawKeyRelease(e) => (KEY_RELEASE_EVENT, e.detail, e.sourceid),
                Event::XinputRawButtonPress(e) => (BUTTON_PRESS_EVENT, e.detail, e.sourceid),
                Event::XinputRawButtonRelease(e) => (BUTTON_RELEASE_EVENT, e.detail, e.sourceid),
                Event::XinputRawMotion(e) => (MOTION_NOTIFY_EVENT, 0, e.sourceid),
                Event::Error(_) => bail!("activity monitoring failed"),
                _ => {
                    self.epoch.set(self.epoch.get() + 1);
                    continue;
                }
            };
            if own == Some((seq, kind, detail))
                && self
                    .synthetic
                    .as_ref()
                    .is_some_and(|s| s.source(kind) == source)
            {
                own = None;
            } else if matches!(kind, KEY_PRESS_EVENT | KEY_RELEASE_EVENT) {
                self.keyboard.set(self.keyboard.get() + 1);
            } else {
                self.epoch.set(self.epoch.get() + 1);
            }
        }
        ensure!(own.is_none(), "XTEST input was not confirmed by XInput");
        Ok(())
    }

    fn client(&self, focus: Window) -> Result<(Window, u32)> {
        let mut window = focus;
        for _ in 0..64 {
            ensure!(
                window > 1 && window != self.root,
                "no identifiable focused client"
            );
            let prop = self
                .conn
                .get_property(false, window, self.pid_atom, AtomEnum::CARDINAL, 0, 1)?
                .reply()?;
            if let Some(pid) = prop
                .value32()
                .and_then(|mut v| v.next())
                .filter(|pid| *pid != 0)
            {
                return Ok((window, pid));
            }
            window = self.conn.query_tree(window)?.reply()?.parent;
        }
        bail!("cannot identify focused client")
    }

    pub fn observe(&self, display: Option<usize>) -> Result<Snapshot, String> {
        self.capture(display).map_err(error)
    }

    // GPUI's X11 window_handle is unimplemented. Bind the currently focused
    // window to our own XRes identity before starting the target countdown.
    pub(crate) fn exclude_focused_bar(&self) -> Result<(), String> {
        let focus = self
            .conn
            .get_input_focus()
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?
            .focus;
        paste::client(&self.conn, focus, std::process::id())
            .map_err(|_| "Keep MAGE focused until target selection begins.".to_owned())?;
        self.exclude.set(Some(focus));
        Ok(())
    }

    fn exclude_bar(&self, own: Window, target: Window, m: &MonitorInfo) -> Result<()> {
        let c = &self.conn;
        ensure!(own > 1 && own != target, "Switch away from Desktop Assist.");
        paste::client(c, own, std::process::id()).context("Cannot verify Assist window.")?;
        let bounds = |window| -> Result<[i32; 4]> {
            let geo = c.get_geometry(window)?.reply()?;
            let pos = c.translate_coordinates(window, self.root, 0, 0)?.reply()?;
            ensure!(pos.same_screen);
            let (x, y) = (i32::from(pos.dst_x), i32::from(pos.dst_y));
            Ok([x, y, x + i32::from(geo.width), y + i32::from(geo.height)])
        };
        let [x, y, r, b] = bounds(own)?;
        let (mx, my) = (i32::from(m.x), i32::from(m.y));
        let overlap = [
            x.max(mx),
            y.max(my),
            r.min(mx + i32::from(m.width)),
            b.min(my + i32::from(m.height)),
        ];
        let [left, top, right, bottom] = overlap;
        if left >= right || top >= bottom {
            return Ok(());
        }
        // Only trust full coverage by a direct, rectangular, uncomposited
        // client. A reparented or translucent surface is not proof of coverage.
        let [tx, ty, tr, tb] = bounds(target)?;
        let screen = c
            .setup()
            .roots
            .iter()
            .position(|s| s.root == self.root)
            .context("No screen")?;
        let selection = format!("_NET_WM_CM_S{screen}");
        let atom = c.intern_atom(true, selection.as_bytes())?.reply()?.atom;
        let stack = c.query_tree(self.root)?.reply()?.children;
        let index = |window| stack.iter().position(|w| *w == window);
        let shape = x11rb::protocol::shape::query_extents(c, target)?.reply()?;
        let attributes = c.get_window_attributes(target)?.reply()?;
        ensure!(
            tx <= left
                && ty <= top
                && tr >= right
                && tb >= bottom
                && index(own).zip(index(target)).is_some_and(|(a, b)| a < b)
                && attributes.map_state == MapState::VIEWABLE
                && attributes.class == WindowClass::INPUT_OUTPUT
                && (atom == 0 || c.get_selection_owner(atom)?.reply()?.owner == 0)
                && !shape.bounding_shaped
                && !shape.clip_shaped,
            "Assist may be visible. Move MAGE to a different display before capture."
        );
        Ok(())
    }

    pub fn switch_target(&self, title: &str) -> Result<SwitchTarget, String> {
        self.unique_window(title).map_err(error)
    }

    fn viewable(&self, window: Window) -> Result<bool> {
        let attrs = self.conn.get_window_attributes(window)?.reply()?;
        Ok(attrs.map_state == MapState::VIEWABLE
            && !attrs.override_redirect
            && attrs.class == WindowClass::INPUT_OUTPUT)
    }

    // Without a client list, descend through anonymous frames only. Even a
    // malformed client marker ends the search on that branch, before widgets.
    fn unlisted_windows(&self, state: Atom, name: Atom) -> Result<Vec<Window>> {
        let c = &self.conn;
        let markers = [
            state,
            self.pid_atom,
            AtomEnum::WM_CLASS.into(),
            name,
            AtomEnum::WM_NAME.into(),
        ];
        let mut clients = Vec::new();
        let mut pending = vec![(self.root, 0)];
        let mut remaining = 1024;
        while let Some((parent, depth)) = pending.pop() {
            let tree = c.query_tree(parent)?.reply()?;
            ensure!(tree.root == self.root, "window is on another screen");
            ensure!(tree.children.len() <= remaining, "too many windows");
            remaining -= tree.children.len();
            'child: for window in tree.children {
                if !self.viewable(window)? {
                    continue;
                }
                ensure!(depth < 8, "window nesting exceeds limit");
                for atom in markers {
                    let marker = c
                        .get_property(false, window, atom, AtomEnum::ANY, 0, 0)?
                        .reply()?;
                    if marker.type_ != x11rb::NONE {
                        clients.push(window);
                        continue 'child;
                    }
                }
                pending.push((window, depth + 1));
            }
        }
        Ok(clients)
    }

    fn unique_window(&self, title: &str) -> Result<SwitchTarget> {
        let c = &self.conn;
        let name = c.intern_atom(false, b"_NET_WM_NAME")?.reply()?.atom;
        let utf8 = c.intern_atom(false, b"UTF8_STRING")?.reply()?.atom;
        let state = c.intern_atom(false, b"WM_STATE")?.reply()?.atom;
        // Even an empty client list is authoritative. Never recover from an
        // invalid list by searching the window tree.
        let list = c.intern_atom(false, b"_NET_CLIENT_LIST")?.reply()?.atom;
        let property = c
            .get_property(false, self.root, list, AtomEnum::WINDOW, 0, 1024)?
            .reply()?;
        let (windows, listed) = match managed_windows(&property)? {
            Some(windows) => (windows, true),
            None => (self.unlisted_windows(state, name)?, false),
        };
        ensure!(windows.len() <= 1024, "too many windows");
        let mut found = None;
        for &window in &windows {
            ensure!(window != self.root, "invalid root in window list");
            if !self.viewable(window)? {
                continue;
            }
            let property = c.get_property(false, window, name, utf8, 0, 128)?.reply()?;
            let (property, title_atom, encoding) = if property.type_ == x11rb::NONE {
                let legacy = AtomEnum::WM_NAME.into();
                let string = AtomEnum::STRING.into();
                let property = c
                    .get_property(false, window, legacy, string, 0, 128)?
                    .reply()?;
                (property, legacy, string)
            } else {
                (property, name, utf8)
            };
            if exact_title(&property, encoding, title) {
                ensure!(found.is_none(), "ambiguous window title");
                found = Some((window, title_atom));
            }
        }
        let (window, title_atom) =
            found.context("no mapped top-level window with that exact title")?;
        let mut parents = [0; 8];
        let mut node = window;
        for parent in &mut parents {
            let tree = c.query_tree(node)?.reply()?;
            ensure!(tree.root == self.root, "window is on another screen");
            if tree.parent == self.root {
                node = self.root;
                break;
            }
            ensure!(
                !windows.contains(&tree.parent),
                "window is nested inside another client"
            );
            *parent = tree.parent;
            node = tree.parent;
        }
        ensure!(node == self.root, "window nesting exceeds limit");
        let wm = c.get_property(false, window, state, state, 0, 2)?.reply()?;
        if parents[0] != 0 || wm.type_ != x11rb::NONE {
            ensure!(normal_state(&wm, state), "window is not in normal WM_STATE");
        }
        let identity = c
            .get_property(false, window, self.pid_atom, AtomEnum::CARDINAL, 0, 1)?
            .reply()?;
        let pid = identity
            .value32()
            .and_then(|mut values| values.next())
            .filter(|pid| *pid != 0 && *pid != std::process::id() && identity.bytes_after == 0)
            .context("invalid switch target")?;
        let geo = c.get_geometry(window)?.reply()?;
        let pos = c.translate_coordinates(window, self.root, 0, 0)?.reply()?;
        ensure!(pos.same_screen, "window is on another screen");
        Ok(SwitchTarget {
            window,
            pid,
            client: paste::client(c, window, pid)?,
            listed,
            title_atom,
            parents,
            bounds: (pos.dst_x, pos.dst_y, geo.width, geo.height),
        })
    }

    pub fn switch_window(
        &self,
        source: &Snapshot,
        title: &str,
        target: SwitchTarget,
        stop: &AtomicBool,
    ) -> Result<Snapshot, String> {
        self.switch_checked(source, title, target, stop)
            .map_err(error)
    }

    fn switch_checked(
        &self,
        source: &Snapshot,
        title: &str,
        target: SwitchTarget,
        stop: &AtomicBool,
    ) -> Result<Snapshot> {
        let c = &self.conn;
        let _grab = paste::Grab::acquire(c)?;
        ensure!(
            self.unique_window(title)? == target && source.window != target.window,
            "switch target changed or already focused"
        );
        let target = (target.window, target.pid);
        let monitors = self.monitors()?;
        let m = monitors.get(source.display).context("display changed")?;
        let geo = c.get_geometry(target.0)?.reply()?;
        let pos = c
            .translate_coordinates(target.0, self.root, 0, 0)?
            .reply()?;
        ensure!(
            pos.same_screen && inside(m, pos.dst_x, pos.dst_y, geo.width, geo.height),
            "switch target is outside the selected display"
        );
        c.change_window_attributes(
            target.0,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::FOCUS_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
        let display = Some(source.display);
        ensure!(
            self.capture_inner(display, true)? == *source,
            "source changed before switch"
        );
        ensure!(!stop.load(Ordering::SeqCst), "stopped");
        c.set_input_focus(InputFocus::PARENT, target.0, x11rb::CURRENT_TIME)?
            .check()?;
        let after = self.capture_inner(display, true)?;
        ensure!(
            (after.window, after.pid) == target
                && after.focus == target.0
                && after.focus_events == source.focus_events + 1
                && after.configure_events == source.configure_events
                && after.epoch == source.epoch
                && after.keyboard == source.keyboard
                && after.monitor == source.monitor
                && after.origin == source.origin
                && after.state == source.state
                && after.pointer == source.pointer,
            "unexpected activity during window switch"
        );
        Ok(after)
    }

    fn capture(&self, display: Option<usize>) -> Result<Snapshot> {
        self.capture_inner(display, false)
    }

    fn capture_inner(&self, display: Option<usize>, grabbed: bool) -> Result<Snapshot> {
        let monitors = self.monitors()?;
        let display = display
            .or_else(|| (monitors.len() == 1).then_some(0))
            .context("select one display explicitly")?;
        let m = monitors
            .get(display)
            .context("selected display is unavailable")?;
        let c = &self.conn;
        let focus = c.get_input_focus()?.reply()?.focus;
        let (window, pid) = self.client(focus)?;
        c.change_window_attributes(
            focus,
            &ChangeWindowAttributesAux::new()
                .event_mask(EventMask::FOCUS_CHANGE | EventMask::STRUCTURE_NOTIFY),
        )?
        .check()?;
        let geo = c.get_geometry(window)?.reply()?;
        let pos = c.translate_coordinates(window, self.root, 0, 0)?.reply()?;
        ensure!(
            pos.same_screen && inside(m, pos.dst_x, pos.dst_y, geo.width, geo.height),
            "focused window must be on the selected display"
        );
        let pointer = c.query_pointer(self.root)?.reply()?;
        ensure!(pointer.same_screen, "pointer is on another X screen");
        self.drain(None)?;
        let (epoch, keyboard) = (self.epoch.get(), self.keyboard.get());
        let (focus_events, configure_events) =
            (self.focus_events.get(), self.configure_events.get());
        ensure!(
            u64::from(m.width) * u64::from(m.height) <= 33_554_432,
            "display exceeds capture limit"
        );
        let grab = if let Some(own) = self.exclude.get() {
            let grab = (!grabbed).then(|| paste::Grab::acquire(c)).transpose()?;
            self.exclude_bar(own, window, m)?;
            grab
        } else {
            None
        };
        let frame = c
            .get_image(
                ImageFormat::Z_PIXMAP,
                self.root,
                m.x,
                m.y,
                m.width,
                m.height,
                u32::MAX,
            )?
            .reply()?;
        drop(grab);
        let setup = c.setup();
        let visual = setup
            .roots
            .iter()
            .flat_map(|s| &s.allowed_depths)
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == frame.visual)
            .context("unknown root visual")?;
        ensure!(
            setup.image_byte_order == ImageOrder::LSB_FIRST
                && setup
                    .pixmap_formats
                    .iter()
                    .any(|f| f.depth == frame.depth && f.bits_per_pixel == 32)
                && (visual.red_mask, visual.green_mask, visual.blue_mask)
                    == (0xff0000, 0xff00, 0xff),
            "unsupported X11 pixel format"
        );
        let image = decode(m.width, m.height, frame.data)?;
        ensure!(
            c.get_input_focus()?.reply()?.focus == focus,
            "focus changed during capture"
        );
        self.drain(None)?;
        ensure!(
            epoch == self.epoch.get()
                && keyboard == self.keyboard.get()
                && focus_events == self.focus_events.get()
                && configure_events == self.configure_events.get(),
            "desktop activity during capture"
        );
        Ok(Snapshot {
            image,
            window,
            pid,
            display,
            origin: (m.x.into(), m.y.into()),
            monitor: (m.name, m.outputs.clone()),
            pointer: (pointer.root_x.into(), pointer.root_y.into()),
            geometry: (pos.dst_x, pos.dst_y, geo.width, geo.height),
            focus,
            epoch,
            focus_events,
            configure_events,
            keyboard,
            state: pointer.mask.into(),
        })
    }

    pub fn supports(&self, action: &Action) -> bool {
        self.synthetic.is_some() && self.plan(action).is_ok()
    }

    fn plan(&self, action: &Action) -> Result<Plan> {
        use Action::*;
        let (x, y, button, count) = match action {
            Drag { x, y, to_x, to_y } => {
                ensure!(
                    [x, y, to_x, to_y]
                        .iter()
                        .all(|v| (0.0..=1000.0).contains(*v)),
                    "invalid drag coordinates"
                );
                return Ok(Plan::Drag((*x, *y), (*to_x, *to_y)));
            }
            Type { text } => return self.typing(text),
            Paste { text } => {
                ensure!(
                    self.group()? == 0
                        && text.chars().count() <= 160
                        && !text.chars().any(char::is_control)
                        && !text.trim().is_empty(),
                    "paste requires short text and the primary layout"
                );
                return self.keys(
                    std::iter::once(u32::from(b'v')),
                    &[(0xffe3, KeyButMask::CONTROL)],
                );
            }
            Press { text } => {
                ensure!(self.group()? == 0, "shortcuts require the primary layout");
                let lower = text.to_ascii_lowercase();
                let ctrl = (0xffe3, KeyButMask::CONTROL);
                let shift = (0xffe1, KeyButMask::SHIFT);
                let alt = (0xffe9, KeyButMask::MOD1);
                let (key, modifiers): (_, &[_]) = match lower.split_once('+') {
                    Some(("primary" | "ctrl", "shift+t")) => ("t", &[ctrl, shift]),
                    Some(("ctrl", "shift+tab")) => ("tab", &[ctrl, shift]),
                    Some(("ctrl", "shift+left")) => ("left", &[ctrl, shift]),
                    Some(("ctrl", "shift+right")) => ("right", &[ctrl, shift]),
                    Some(("shift", name @ ("home" | "end" | "tab"))) => (name, &[shift]),
                    Some(("alt", name @ ("left" | "right" | "tab"))) => (name, &[alt]),
                    Some((
                        "primary" | "ctrl",
                        name @ ("a" | "b" | "c" | "f" | "i" | "l" | "t" | "u" | "=" | "-" | "0"
                        | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "home"
                        | "end" | "tab"),
                    )) => (name, &[ctrl]),
                    Some(_) if lower != "+" => bail!("unsupported chord"),
                    _ => (text.as_str(), &[]),
                };
                let sym = match key.to_ascii_lowercase().as_str() {
                    "home" => 0xff50,
                    "pageup" => 0xff55,
                    "pagedown" => 0xff56,
                    "end" => 0xff57,
                    "return" | "enter" => 0xff0d,
                    "tab" => 0xff09,
                    "backspace" => 0xff08,
                    "space" => 32,
                    "escape" | "esc" => 0xff1b,
                    "left" => 0xff51,
                    "up" => 0xff52,
                    "right" => 0xff53,
                    "down" => 0xff54,
                    _ if key.len() == 1 && key.as_bytes()[0].is_ascii_graphic() => {
                        u32::from(key.as_bytes()[0])
                    }
                    _ => bail!("unsupported key"),
                };
                return self.keys([sym].into_iter(), modifiers);
            }
            Move { x, y } => (Some(*x), Some(*y), 0, 0),
            Click { x, y } => (*x, *y, 1, 1),
            DoubleClick { x, y } => (*x, *y, 1, 2),
            RightClick { x, y } => (*x, *y, 3, 1),
            // One small scroll command is one wheel notch. Positive deltas go down.
            Scroll { x, y, delta } if (1..=3000).contains(&delta.unsigned_abs()) => (
                *x,
                *y,
                if *delta < 0 { 4 } else { 5 },
                delta.unsigned_abs().div_ceil(200),
            ),
            _ => bail!("unsupported desktop action"),
        };
        let point = match (x, y) {
            (Some(x), Some(y)) if (0.0..=1000.0).contains(&x) && (0.0..=1000.0).contains(&y) => {
                Some((x, y))
            }
            (None, None) => None,
            _ => bail!("invalid grid point"),
        };
        if count != 0 {
            let mapping = self.conn.get_pointer_mapping()?.reply()?;
            ensure!(
                mapping.map.get(usize::from(button) - 1) == Some(&button),
                "the requested pointer button is remapped or disabled"
            );
        }
        Ok(Plan::Pointer {
            point,
            button,
            count,
        })
    }

    fn group(&self) -> Result<u8> {
        let state = self
            .conn
            .xkb_get_state(xkb::ID::USE_CORE_KBD.into())?
            .reply()?;
        ensure!(
            state.latched_group == 0
                && state.base_group == 0
                && state.latched_mods == ModMask::default()
                && state.locked_mods == ModMask::default(),
            "release latched or locked modifiers before input"
        );
        Ok(state.group.into())
    }

    fn typing(&self, text: &str) -> Result<Plan> {
        use xkb::MapPart;
        let group = self.group()?;
        let full = MapPart::KEY_TYPES
            | MapPart::KEY_SYMS
            | MapPart::KEY_ACTIONS
            | MapPart::KEY_BEHAVIORS
            | MapPart::MODIFIER_MAP;
        // Request full components. All partial ranges are unused.
        let reply = self
            .conn
            .xkb_get_map(
                xkb::ID::USE_CORE_KBD.into(),
                full,
                MapPart::default(),
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                xkb::VMod::default(),
                0,
                0,
                0,
                0,
                0,
                0,
            )?
            .reply()?;
        ensure!(
            reply.first_type == 0 && reply.first_key_action == reply.first_key_sym,
            "incomplete keyboard mapping"
        );
        typing_plan(text, group, reply.first_key_sym, &reply.map)
    }

    fn keys(
        &self,
        symbols: impl Iterator<Item = u32>,
        chord: &[(u32, KeyButMask)],
    ) -> Result<Plan> {
        let setup = self.conn.setup();
        let first = setup.min_keycode;
        let mapping = self
            .conn
            .get_keyboard_mapping(first, setup.max_keycode - first + 1)?
            .reply()?;
        let stride = usize::from(mapping.keysyms_per_keycode);
        ensure!(stride >= 2, "unsupported keyboard map");
        let lookup = |sym| {
            mapping
                .keysyms
                .chunks_exact(stride)
                .enumerate()
                .find_map(|(i, row)| {
                    row[..2]
                        .iter()
                        .position(|&s| s == sym)
                        .map(|level| (first + i as u8, level == 1))
                })
                .context("key is not available in current layout")
        };
        let mut keys = Vec::new();
        for symbol in symbols {
            let (key, shifted) = lookup(symbol)?;
            ensure!(!shifted || chord.is_empty(), "unsupported chord layout");
            let mut held = vec![];
            for &(sym, mask) in chord {
                let (code, level) = lookup(sym)?;
                ensure!(!level && code != key, "unsupported modifier layout");
                held.push((code, mask));
            }
            if shifted {
                held.push((lookup(0xffe1)?.0, KeyButMask::SHIFT));
            }
            keys.push((key, held));
        }
        Ok(Plan::Keys(0, keys))
    }

    pub(in crate::assist) fn inject(
        &self,
        permit: crate::assist::executor::Permit<'_>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let (snapshot, action) = permit.consume()?;
        self.execute(snapshot, action, cancel).map_err(error)
    }

    #[cfg(test)]
    fn apply(
        &self,
        expected: &Snapshot,
        action: &Action,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        self.execute(expected, action, cancel).map_err(error)
    }

    fn execute(&self, s: &Snapshot, action: &Action, cancel: &AtomicBool) -> Result<()> {
        ensure!(
            self.synthetic.is_some() && Sources::query(&self.conn)? == self.synthetic,
            "XTEST input is unavailable or devices changed"
        );
        let plan = self.plan(action)?;
        // XKB encodes the group above the button and modifier bits.
        let group_bits = match &plan {
            Plan::Keys(group, _) => u16::from(*group) << 13,
            Plan::Pointer { .. } | Plan::Drag(..) => 0,
        };
        ensure!(
            s.state == 0 || s.state == group_bits,
            "release all buttons and modifiers before input"
        );
        ensure!(
            self.capture(Some(s.display))? == *s,
            "desktop changed since review"
        );
        let reviewed = &plan;
        let dragging = Cell::new(false);
        let guard = |held: &[Modifier]| -> Result<()> {
            ensure!(&self.plan(action)? == reviewed, "keyboard map changed");
            // QueryPointer does not report held non-modifier keys. Only our
            // own modifiers may be down between the parts of a chord.
            ensure!(
                self.conn.query_keymap()?.reply()?.keys == expected_keys(held),
                "keyboard state changed or a key is held"
            );
            let pointer = self.conn.query_pointer(self.root)?.reply()?;
            let expected = held
                .iter()
                .fold(KeyButMask::from(s.state), |m, &(_, flag)| m | flag);
            let expected = if dragging.get() {
                expected | KeyButMask::BUTTON1
            } else {
                expected
            };
            ensure!(
                pointer.same_screen && pointer.mask == expected,
                "button or modifier state changed"
            );
            ensure!(
                self.conn.get_input_focus()?.reply()?.focus == s.focus,
                "focus changed"
            );
            self.drain(None)?;
            ensure!(
                self.epoch.get() == s.epoch
                    && self.keyboard.get() == s.keyboard
                    && self.focus_events.get() == s.focus_events
                    && self.configure_events.get() == s.configure_events,
                "desktop activity interrupted input"
            );
            ensure!(!cancel.load(Ordering::SeqCst), "input cancelled");
            crate::assist::check().map_err(anyhow::Error::msg)?;
            Ok(())
        };
        let stroke = |event, code, held: &[Modifier]| -> Result<()> {
            guard(held)?;
            // Always attempt the matching release, even on cancellation or
            // a missing echo. The server may have processed the press.
            let down = self.send(event, code, 0, 0);
            let up = self.send(event + 1, code, 0, 0);
            down.and(up)
        };
        let slow = crate::assist::cli::slow();
        let verify = |(x, y)| -> Result<()> {
            let p = self.conn.query_pointer(self.root)?.reply()?;
            ensure!(
                p.same_screen && (p.root_x, p.root_y) == (x, y),
                "pointer missed its target"
            );
            self.hit(s, x, y)?;
            guard(&[])
        };
        let approach = |x, y| -> Result<()> {
            if !slow {
                guard(&[])?;
                return self.send(MOTION_NOTIFY_EVENT, 0, x, y);
            }
            let start = (s.pointer.0.try_into()?, s.pointer.1.try_into()?);
            glide(start, (x, y), |previous, (x, y)| {
                verify(previous)?;
                self.hit(s, x, y)?;
                guard(&[])?;
                self.send(MOTION_NOTIFY_EVENT, 0, x, y)?;
                verify((x, y))?;
                crate::assist::executor::pause(12).map_err(anyhow::Error::msg)
            })?;
            verify((x, y))
        };
        match plan.clone() {
            Plan::Keys(_, keys) => {
                let mut selection = if let Action::Paste { text } = action {
                    guard(&[])?;
                    let owner = paste::Paste::claim(
                        &self.conn,
                        s.focus,
                        s.pid,
                        self.display_name.as_deref(),
                    )?;
                    Some((owner, text))
                } else {
                    None
                };
                for (key, modifiers) in keys {
                    let mut attempted = 0;
                    let mut result = (|| {
                        for &(code, _) in &modifiers {
                            guard(&modifiers[..attempted])?;
                            attempted += 1;
                            self.send(KEY_PRESS_EVENT, code, 0, 0)?;
                        }
                        stroke(KEY_PRESS_EVENT, key, &modifiers)
                    })();
                    for &(code, _) in modifiers[..attempted].iter().rev() {
                        result = result.and(self.send(KEY_RELEASE_EVENT, code, 0, 0));
                    }
                    result?;
                }
                if let Some((owner, text)) = selection.as_mut() {
                    owner.deliver(text, || guard(&[]))?;
                }
            }
            Plan::Drag(from, to) => {
                let pixel = |(x, y)| -> Result<(i16, i16)> {
                    Ok((
                        axis(x, s.image.width(), s.origin.0)?,
                        axis(y, s.image.height(), s.origin.1)?,
                    ))
                };
                let (x, y) = pixel(from)?;
                let end = pixel(to)?;
                let span = x.abs_diff(end.0).max(y.abs_diff(end.1));
                ensure!((4..=2048).contains(&span), "invalid drag length");
                let steps = i32::from(span.div_ceil(12).max(2));
                let position = |i: i32| {
                    let axis = |a: i16, b: i16| {
                        let a = i32::from(a);
                        (a + (i32::from(b) - a) * i / steps) as i16
                    };
                    (axis(x, end.0), axis(y, end.1))
                };
                for i in 0..=steps {
                    if slow {
                        guard(&[])?;
                    }
                    let (x, y) = position(i);
                    self.hit(s, x, y)?;
                }
                approach(x, y)?;
                verify((x, y))?;
                // Even a lost press acknowledgement can mean the button is down.
                let mut release = ButtonReleaseGuard(Some(self));
                let result = (|| -> Result<()> {
                    self.send(BUTTON_PRESS_EVENT, 1, 0, 0)?;
                    dragging.set(true);
                    for i in 1..=steps {
                        verify(position(i - 1))?;
                        let (x, y) = position(i);
                        self.hit(s, x, y)?;
                        guard(&[])?;
                        self.send(MOTION_NOTIFY_EVENT, 0, x, y)?;
                        if slow {
                            verify((x, y))?;
                            crate::assist::executor::pause(12).map_err(anyhow::Error::msg)?;
                        }
                    }
                    verify(end)
                })();
                let released = release.finish();
                dragging.set(false);
                released?;
                result?;
            }
            Plan::Pointer {
                point,
                button,
                count,
            } => {
                let (x, y) = match point {
                    Some((x, y)) => (
                        axis(x, s.image.width(), s.origin.0)?,
                        axis(y, s.image.height(), s.origin.1)?,
                    ),
                    None => (s.pointer.0.try_into()?, s.pointer.1.try_into()?),
                };
                self.hit(s, x, y)?;
                if point.is_some() {
                    approach(x, y)?;
                }
                // Check the landing even for a move without a click.
                for _ in 0..count.max(1) {
                    let pointer = self.conn.query_pointer(self.root)?.reply()?;
                    ensure!(
                        pointer.same_screen && (pointer.root_x, pointer.root_y) == (x, y),
                        "pointer missed its target"
                    );
                    self.hit(s, x, y)?;
                    if count != 0 {
                        stroke(BUTTON_PRESS_EVENT, button, &[])?;
                    }
                }
            }
        }
        guard(&[])
    }

    fn hit(&self, s: &Snapshot, x: i16, y: i16) -> Result<()> {
        let mut parent = self.root;
        for _ in 0..64 {
            let child = self
                .conn
                .translate_coordinates(self.root, parent, x, y)?
                .reply()?
                .child;
            if child == s.window {
                return Ok(());
            }
            if child == 0 {
                break;
            }
            parent = child;
        }
        bail!("point is not over the reviewed client")
    }

    fn send(&self, kind: u8, detail: u8, x: i16, y: i16) -> Result<()> {
        let request = self
            .conn
            .xtest_fake_input(kind, detail, 0, self.root, x, y, 0)?;
        let seq = request.sequence_number();
        request.check()?;
        self.drain(Some((seq, kind, detail.into())))
    }
}

type Modifier = (u8, KeyButMask);

// Core mapping columns mix levels and groups. Only use levels actually selected
// by the active XKB type, never a guessed column or a temporary server remap.
fn symbol(
    key: &xkb::KeySymMap,
    types: &[xkb::KeyType],
    group: u8,
    mods: ModMask,
) -> Option<(usize, u32)> {
    let groups = key.group_info & 0x0f;
    let group = match groups {
        1 => 0,
        2..=4 if group < groups => usize::from(group),
        _ => return None,
    };
    let ty = types.get(usize::from(key.kt_index[group]))?;
    let level = ty
        .map
        .iter()
        .find(|entry| entry.active && entry.mods_mask == (mods & ty.mods_mask))
        .map_or(0, |entry| entry.level);
    if level >= ty.num_levels || level >= key.width {
        return None;
    }
    let index = group * usize::from(key.width) + usize::from(level);
    Some((index, *key.syms.get(index)?))
}

fn typing_plan(text: &str, group: u8, first: u8, map: &xkb::GetMapMap) -> Result<Plan> {
    use xkeysym::key;
    ensure!(
        !text.is_empty()
            && text.len() <= 512
            && !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')),
        "only short printable text is supported"
    );
    ensure!(group < 4, "unknown keyboard group");
    let types = map.types_rtrn.as_deref().context("missing key types")?;
    let syms = map.syms_rtrn.as_deref().context("missing key symbols")?;
    let mods = map.modmap_rtrn.as_deref().context("missing modifiers")?;
    let behaviors = map
        .behaviors_rtrn
        .as_deref()
        .context("missing key behaviors")?;
    let actions = map.key_actions.as_ref().context("missing key actions")?;
    ensure!(
        syms.len() == actions.acts_rtrn_count.len(),
        "incomplete key actions"
    );
    let mut remaining = actions.acts_rtrn_acts.as_slice();
    let mut candidates = Vec::new();
    for (i, (sym, &count)) in syms.iter().zip(&actions.acts_rtrn_count).enumerate() {
        let code = first
            .checked_add(i.try_into()?)
            .context("invalid keycode")?;
        let (acts, rest) = remaining
            .split_at_checked(count.into())
            .context("incomplete key actions")?;
        remaining = rest;
        if code >= 8 && !behaviors.iter().any(|b| b.keycode == code) {
            candidates.push((code, sym, acts));
        }
    }
    // Require momentary SetMods. Group toggles, latches and Ctrl+Alt are
    // not substitutes for a real third-level selector.
    let modifier = |wanted: &[u32], mask, held| {
        candidates.iter().find_map(|&(code, sym, acts)| {
            let (index, sym) = symbol(sym, types, group, held)?;
            let action = acts.get(index)?.as_setmods();
            (wanted.contains(&sym)
                && action.type_ == xkb::SAType::SET_MODS
                && action.mask == mask
                && mods.iter().all(|m| m.keycode != code || m.mods == mask))
            .then_some(code)
        })
    };
    let none = ModMask::default();
    let shift = modifier(&[key::Shift_L, key::Shift_R], ModMask::SHIFT, none);
    let mut chords = vec![(none, vec![])];
    if let Some(code) = shift {
        chords.push((ModMask::SHIFT, vec![(code, KeyButMask::SHIFT)]));
    }
    for (mask, mut held) in chords.clone() {
        if let Some(code) = modifier(&[key::ISO_Level3_Shift], ModMask::M5, mask) {
            held.push((code, KeyButMask::MOD5));
            chords.push((mask | ModMask::M5, held));
        }
    }
    let mut lookup = std::collections::HashMap::new();
    for (mask, held) in chords {
        for &(code, sym, acts) in &candidates {
            if !acts.is_empty() || mods.iter().any(|m| m.keycode == code) {
                continue;
            }
            let Some((_, sym)) = symbol(sym, types, group, mask) else {
                continue;
            };
            // Exclude dead keys, keypad aliases and other special keysyms.
            if !(0xfe00..=0xffff).contains(&sym)
                && let Some(c) = xkeysym::Keysym::new(sym).key_char()
            {
                lookup.entry(c).or_insert_with(|| (code, held.clone()));
            }
        }
    }
    let keys = text
        .chars()
        .map(|c| {
            lookup
                .get(&c)
                .cloned()
                .context("text is not on the active keyboard layout")
        })
        .collect::<Result<_>>()?;
    Ok(Plan::Keys(group, keys))
}

#[derive(Clone, PartialEq)]
enum Plan {
    Drag((f64, f64), (f64, f64)),
    Keys(u8, Vec<(u8, Vec<Modifier>)>),
    Pointer {
        point: Option<(f64, f64)>,
        button: u8,
        count: u32,
    },
}

fn expected_keys(held: &[Modifier]) -> [u8; 32] {
    let mut keys = [0; 32];
    for &(key, _) in held {
        keys[usize::from(key / 8)] |= 1 << (key % 8);
    }
    keys
}

// Attempt release even on unwind, but never replay a release after a lost reply.
struct ButtonReleaseGuard<'a>(Option<&'a Desktop>);

impl ButtonReleaseGuard<'_> {
    fn finish(&mut self) -> Result<()> {
        if let Some(desktop) = self.0.take() {
            desktop.send(BUTTON_RELEASE_EVENT, 1, 0, 0)?;
        }
        Ok(())
    }
}

impl Drop for ButtonReleaseGuard<'_> {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

fn axis(grid: f64, size: u32, origin: i32) -> Result<i16> {
    let offset = (grid * f64::from(size) / 1000.0)
        .round()
        .min(f64::from(size - 1));
    Ok((origin + offset as i32).try_into()?)
}

fn inside(m: &MonitorInfo, x: i16, y: i16, width: u16, height: u16) -> bool {
    x >= m.x
        && y >= m.y
        && i32::from(x) + i32::from(width) <= i32::from(m.x) + i32::from(m.width)
        && i32::from(y) + i32::from(height) <= i32::from(m.y) + i32::from(m.height)
}

fn decode(width: u16, height: u16, mut data: Vec<u8>) -> Result<RgbaImage> {
    ensure!(
        data.len() == usize::from(width) * usize::from(height) * 4,
        "invalid image length"
    );
    for pixel in data.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    ensure!(
        data.as_chunks::<4>().0.iter().any(|p| p != &data[..4]),
        "blank display capture"
    );
    RgbaImage::from_raw(width.into(), height.into(), data).context("invalid capture dimensions")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_titles_require_complete_printable_ascii_strings() {
        let string = AtomEnum::STRING.into();
        let mut title = GetPropertyReply {
            type_: string,
            format: 8,
            value: b"Edit".to_vec(),
            ..Default::default()
        };
        assert!(exact_title(&title, string, "Edit"));
        assert!(!exact_title(&title, string, "edit"));
        title.bytes_after = 1;
        assert!(!exact_title(&title, string, "Edit"));
        title.bytes_after = 0;
        title.value = "Édit".as_bytes().to_vec();
        assert!(!exact_title(&title, string, "Édit"));
        let utf8 = 200;
        title.type_ = utf8;
        assert!(!exact_title(&title, string, "Édit"));
        assert!(exact_title(&title, utf8, "Édit"));
    }

    #[test]
    fn normal_state_requires_two_complete_words_of_the_right_type() {
        let state = 200;
        let mut property = GetPropertyReply {
            type_: state,
            format: 32,
            value_len: 2,
            value: [1u32.to_ne_bytes(), 0u32.to_ne_bytes()].concat(),
            ..Default::default()
        };
        assert!(normal_state(&property, state));
        assert!(!normal_state(&property, state + 1));
        property.bytes_after = 4;
        assert!(!normal_state(&property, state));
        property.bytes_after = 0;
        property.value_len = 1;
        assert!(!normal_state(&property, state));
        property.value_len = 2;
        property.format = 8;
        assert!(!normal_state(&property, state));
    }

    #[test]
    fn only_absent_client_lists_allow_root_fallback() {
        let mut property = GetPropertyReply::default();
        assert_eq!(managed_windows(&property).unwrap(), None);
        property.type_ = AtomEnum::WINDOW.into();
        property.format = 32;
        assert_eq!(managed_windows(&property).unwrap(), Some(vec![]));
        property.value = 7u32.to_ne_bytes().to_vec();
        property.value_len = 1;
        assert_eq!(managed_windows(&property).unwrap(), Some(vec![7]));
        property.type_ = AtomEnum::CARDINAL.into();
        assert!(managed_windows(&property).is_err());
        property.type_ = AtomEnum::WINDOW.into();
        property.format = 8;
        assert!(managed_windows(&property).is_err());
        property.format = 32;
        property.bytes_after = 4;
        assert!(managed_windows(&property).is_err());
        property.bytes_after = 0;
        property.value_len = 2;
        property.value.extend(7u32.to_ne_bytes());
        assert!(managed_windows(&property).is_err());
        property.value.fill(0);
        assert!(managed_windows(&property).is_err());
    }

    #[test]
    fn glide_visits_distinct_pixels_in_order_and_lands_exactly() {
        for (start, end) in [
            ((i16::MIN, i16::MAX), (i16::MAX, i16::MIN)),
            ((-1, 0), (0, -2)),
            ((1, 1), (1, 1)),
        ] {
            let mut last = start;
            let mut count = 0;
            glide(start, end, |from, to| {
                assert_eq!(from, last);
                assert_ne!(from, to);
                assert!(from.0 <= to.0 && from.1 >= to.1);
                last = to;
                count += 1;
                Ok(())
            })
            .unwrap();
            assert_eq!(last, end);
            assert!(count <= 24);
        }
    }

    #[test]
    fn glide_aborts_on_the_first_interrupted_step() {
        let mut calls = 0;
        let result = glide((0, 0), (300, 300), |_, _| {
            calls += 1;
            ensure!(calls != 3, "input cancelled");
            Ok(())
        });
        assert_eq!(result.unwrap_err().to_string(), "input cancelled");
        assert_eq!(calls, 3);
    }

    #[test]
    fn typing_uses_the_active_group_and_verified_level_selectors() {
        use xkeysym::key;
        let set = |mask| {
            xkb::SASetMods {
                type_: xkb::SAType::SET_MODS,
                mask,
                ..Default::default()
            }
            .into()
        };
        let selector = |sym| xkb::KeySymMap {
            group_info: 1,
            width: 1,
            syms: vec![sym],
            ..Default::default()
        };
        let mut map = xkb::GetMapMap {
            types_rtrn: Some(vec![
                xkb::KeyType {
                    num_levels: 1,
                    ..Default::default()
                },
                xkb::KeyType {
                    num_levels: 4,
                    mods_mask: ModMask::SHIFT | ModMask::M5,
                    map: [
                        (ModMask::SHIFT, 1),
                        (ModMask::M5, 2),
                        (ModMask::SHIFT | ModMask::M5, 3),
                    ]
                    .map(|(mods_mask, level)| xkb::KTMapEntry {
                        active: true,
                        mods_mask,
                        level,
                        ..Default::default()
                    })
                    .into(),
                    ..Default::default()
                },
            ]),
            syms_rtrn: Some(vec![
                selector(key::Shift_L),
                selector(key::ISO_Level3_Shift),
                xkb::KeySymMap {
                    group_info: 2,
                    width: 4,
                    kt_index: [1, 1, 0, 0],
                    syms: vec![
                        key::a,
                        key::A,
                        0,
                        0,
                        key::Greek_alpha,
                        key::Eacute,
                        key::EuroSign,
                        0x0101f642,
                    ],
                },
            ]),
            behaviors_rtrn: Some(vec![]),
            modmap_rtrn: Some(vec![]),
            key_actions: Some(xkb::GetMapMapKeyActions {
                acts_rtrn_count: vec![1, 1, 0],
                acts_rtrn_acts: vec![set(ModMask::SHIFT), set(ModMask::M5)],
            }),
            ..Default::default()
        };
        let shift = (8, KeyButMask::SHIFT);
        let altgr = (9, KeyButMask::MOD5);
        let expected = Plan::Keys(
            1,
            vec![
                (10, vec![]),
                (10, vec![shift]),
                (10, vec![altgr]),
                (10, vec![shift, altgr]),
            ],
        );
        assert!(typing_plan("αÉ€🙂", 1, 8, &map).unwrap() == expected);
        assert!(typing_plan("α", 0, 8, &map).is_err());
        for text in ["", "αa", "α\n", "α\u{85}", "α\u{2028}", "α🛑"] {
            assert!(typing_plan(text, 1, 8, &map).is_err());
        }
        map.key_actions.as_mut().unwrap().acts_rtrn_acts[1] = set(ModMask::CONTROL);
        assert!(typing_plan("€", 1, 8, &map).is_err());
        map.modmap_rtrn = Some(vec![xkb::KeyModMap {
            keycode: 10,
            mods: ModMask::M1,
        }]);
        assert!(typing_plan("α", 1, 8, &map).is_err());
    }

    #[test]
    fn a_chord_permits_only_its_shift_and_echoes_use_the_right_device() {
        assert_eq!(expected_keys(&[]), [0; 32]);
        let mut shift = [0; 32];
        shift[6] = 4; // Left Shift is keycode 50 on the test server.
        assert_eq!(expected_keys(&[(50, KeyButMask::SHIFT)]), shift);
        let sources = Sources {
            pointer: 4,
            keyboard: 5,
        };
        for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            assert_eq!(sources.source(kind), 5);
        }
        for kind in [
            MOTION_NOTIFY_EVENT,
            BUTTON_PRESS_EVENT,
            BUTTON_RELEASE_EVENT,
        ] {
            assert_eq!(sources.source(kind), 4);
        }
    }

    #[test]
    fn converts_root_pixels_and_rejects_missing_evidence() {
        let image = decode(2, 1, vec![1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
        assert_eq!(image.as_raw(), &[3, 2, 1, 255, 6, 5, 4, 255]);
        assert!(decode(2, 1, vec![0; 8]).is_err());
        assert!(decode(2, 1, vec![0; 7]).is_err());
        assert_eq!(axis(1000., 1920, -1920).unwrap(), -1);
        assert!(axis(500., 1920, 32767).is_err());
    }

    #[test]
    #[ignore = "Requires setxkbmap and Xvfb with XKB, XTEST, XI2 and RandR. Starts a private server."]
    fn disposable_xvfb_form() {
        use std::{
            io::{BufRead, BufReader},
            process::{Child, Stdio},
        };
        use x11rb::wrapper::ConnectionExt as _;
        struct Server(Child);
        impl Drop for Server {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut server = Server(
            crate::procs::command("Xvfb")
                .args([
                    "-displayfd",
                    "1",
                    "-nolisten",
                    "tcp",
                    "-screen",
                    "0",
                    "640x480x24",
                ])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut number = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut number)
            .unwrap();
        let name = format!(":{}", number.trim().parse::<u16>().unwrap());
        let desktop = Desktop::open(Some(&name)).unwrap();
        let (form, _) = x11rb::connect(Some(&name)).unwrap();
        let window = form.generate_id().unwrap();
        form.create_window(
            0,
            window,
            desktop.root,
            100,
            100,
            400,
            300,
            0,
            WindowClass::INPUT_OUTPUT,
            0,
            &CreateWindowAux::new()
                .background_pixel(0xffffff)
                .event_mask(
                    EventMask::KEY_PRESS | EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE,
                ),
        )
        .unwrap()
        .check()
        .unwrap();
        form.change_property32(
            PropMode::REPLACE,
            window,
            desktop.pid_atom,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        )
        .unwrap()
        .check()
        .unwrap();
        form.map_window(window).unwrap().check().unwrap();
        let focus = |id| {
            form.set_input_focus(InputFocus::PARENT, id, 0u32)
                .unwrap()
                .check()
                .unwrap()
        };
        focus(window);
        assert_eq!(desktop.displays().unwrap().len(), 1);
        assert!(desktop.observe(Some(1)).is_err());
        let snapshot = desktop.observe(None).unwrap();
        assert_eq!(snapshot.window, window);
        let action = Action::Type { text: "Hi".into() };
        let cancel = AtomicBool::new(true);
        assert!(desktop.apply(&snapshot, &action, &cancel).is_err());
        cancel.store(false, Ordering::SeqCst);
        focus(desktop.root);
        focus(window);
        assert!(desktop.apply(&snapshot, &action, &cancel).is_err());
        let returned = desktop.observe(None).unwrap();
        assert!(!snapshot.same_target(&returned, false));
        assert!(snapshot.same_target(&returned, true));
        assert!(!snapshot.same_context(&returned));
        focus(desktop.root);
        focus(window);
        assert!(!snapshot.same_target(&desktop.observe(None).unwrap(), true));
        let snapshot = desktop.observe(None).unwrap();
        desktop.apply(&snapshot, &action, &cancel).unwrap();
        let click = Action::Click {
            x: Some(400.),
            y: Some(400.),
        };
        desktop
            .apply(&desktop.observe(None).unwrap(), &click, &cancel)
            .unwrap();
        form.get_input_focus().unwrap().reply().unwrap();
        let mut events = Vec::new();
        while let Some(e) = form.poll_for_event().unwrap() {
            match e {
                Event::KeyPress(_) => events.push("key"),
                Event::ButtonPress(e) => {
                    assert_eq!((e.root_x, e.root_y), (256, 192));
                    events.push("click");
                }
                _ => {}
            }
        }
        assert_eq!(events, ["key", "key", "key", "click"]);
        let drag = Action::Drag {
            x: 400.,
            y: 400.,
            to_x: 500.,
            to_y: 400.,
        };
        let snapshot = desktop.observe(None).unwrap();
        desktop.apply(&snapshot, &drag, &cancel).unwrap();
        form.get_input_focus().unwrap().reply().unwrap();
        let mut buttons = Vec::new();
        while let Some(event) = form.poll_for_event().unwrap() {
            match event {
                Event::ButtonPress(e) => buttons.push((true, e.root_x)),
                Event::ButtonRelease(e) => buttons.push((false, e.root_x)),
                _ => {}
            }
        }
        assert_eq!(buttons, [(true, 256), (false, 320)]);
        {
            let _release = ButtonReleaseGuard(Some(&desktop));
            desktop.send(BUTTON_PRESS_EVENT, 1, 0, 0).unwrap();
            let state = form.query_pointer(desktop.root).unwrap().reply().unwrap();
            assert!(state.mask.contains(KeyButMask::BUTTON1));
        }
        let state = form.query_pointer(desktop.root).unwrap().reply().unwrap();
        assert!(!state.mask.contains(KeyButMask::BUTTON1));
        let atom = |name: &[u8]| form.intern_atom(false, name).unwrap().reply().unwrap().atom;
        let clipboard = atom(b"CLIPBOARD");
        let utf8 = atom(b"UTF8_STRING");
        let owner = || {
            form.get_selection_owner(clipboard)
                .unwrap()
                .reply()
                .unwrap()
                .owner
        };
        let paste = Action::Paste {
            text: "Rīga 日本".into(),
        };
        form.set_selection_owner(window, clipboard, 0u32)
            .unwrap()
            .check()
            .unwrap();
        let snapshot = desktop.observe(None).unwrap();
        assert!(desktop.apply(&snapshot, &paste, &cancel).is_err());
        assert_eq!(owner(), window);
        form.set_selection_owner(x11rb::NONE, clipboard, 0u32)
            .unwrap()
            .check()
            .unwrap();
        while let Some(event) = form.poll_for_event().unwrap() {
            assert!(!matches!(event, Event::KeyPress(_)));
        }
        let snapshot = desktop.observe(None).unwrap();
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| {
                let start = std::time::Instant::now();
                loop {
                    assert!(start.elapsed().as_secs() < 3, "no clipboard delivery");
                    match form.poll_for_event().unwrap() {
                        Some(Event::KeyPress(e)) if e.state.contains(KeyButMask::CONTROL) => {
                            form.convert_selection(window, clipboard, utf8, utf8, e.time)
                                .unwrap()
                                .check()
                                .unwrap();
                        }
                        Some(Event::SelectionNotify(e)) => {
                            assert_eq!(e.property, utf8);
                            let data = form
                                .get_property(true, window, utf8, utf8, 0, 1024)
                                .unwrap()
                                .reply()
                                .unwrap();
                            assert_eq!(data.value, "Rīga 日本".as_bytes());
                            break;
                        }
                        _ => std::thread::sleep(std::time::Duration::from_millis(1)),
                    }
                }
            });
            desktop.apply(&snapshot, &paste, &cancel).unwrap();
            reader.join().unwrap();
        });
        assert_eq!(owner(), x11rb::NONE);
        for line in include_str!("../fixtures/opensky-shortcuts.txt")
            .lines()
            .filter(|s| !s.starts_with('#'))
        {
            let text = line.split('|').nth(1).unwrap();
            desktop
                .plan(&Action::Press { text: text.into() })
                .unwrap_or_else(|e| panic!("{text}: {e}"));
        }
        let chord = Action::Press {
            text: "primary+shift+t".into(),
        };
        desktop
            .apply(&desktop.observe(None).unwrap(), &chord, &cancel)
            .unwrap();
        assert_eq!(form.query_keymap().unwrap().reply().unwrap().keys, [0; 32]);
        assert!(
            desktop
                .plan(&Action::Press {
                    text: "ctrl+alt+delete".into()
                })
                .is_err()
        );
        let before = desktop.observe(None).unwrap();
        for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            form.xtest_fake_input(kind, 38, 0, desktop.root, 0, 0, 0)
                .unwrap()
                .check()
                .unwrap();
        }
        assert!(desktop.apply(&before, &action, &cancel).is_err());

        // A held ordinary key has no modifier mask and predates the new
        // snapshot, so the event counters alone cannot detect it.
        form.xtest_fake_input(KEY_PRESS_EVENT, 38, 0, desktop.root, 0, 0, 0)
            .unwrap()
            .check()
            .unwrap();
        let held = desktop.observe(None).unwrap();
        assert_eq!(held.state, 0);
        let refusal = desktop.apply(&held, &action, &cancel);
        form.xtest_fake_input(KEY_RELEASE_EVENT, 38, 0, desktop.root, 0, 0, 0)
            .unwrap()
            .check()
            .unwrap();
        assert!(refusal.unwrap_err().contains("a key is held"));

        // Only change the private server selected by Xvfb's displayfd.
        // The receiving client must understand XKB group bits in key events.
        assert!(
            form.xkb_use_extension(1, 0)
                .unwrap()
                .reply()
                .unwrap()
                .supported
        );
        assert!(
            crate::procs::command("setxkbmap")
                .env("DISPLAY", &name)
                .args(["-display", &name, "-layout", "us,de"])
                .status()
                .unwrap()
                .success()
        );
        desktop
            .conn
            .xkb_latch_lock_state(
                xkb::ID::USE_CORE_KBD.into(),
                ModMask::default(),
                ModMask::default(),
                true,
                xkb::Group::M2,
                ModMask::default(),
                false,
                0,
            )
            .unwrap()
            .check()
            .unwrap();
        assert_eq!(desktop.group().unwrap(), 1);
        while form.poll_for_event().unwrap().is_some() {}
        let german = Action::Type {
            text: "zÜ€".into()
        };
        desktop
            .apply(&desktop.observe(None).unwrap(), &german, &cancel)
            .unwrap();
        assert_eq!(form.query_keymap().unwrap().reply().unwrap().keys, [0; 32]);
        let mut presses = Vec::new();
        while let Some(event) = form.poll_for_event().unwrap() {
            if let Event::KeyPress(e) = event {
                presses.push((e.detail, u16::from(e.state)));
            }
        }
        // German Z uses the US Y position, Ü is Shift+[ and € is AltGr+E.
        let group = 1 << 13;
        assert_eq!(presses.len(), 5);
        assert_eq!(presses[0], (29, group));
        assert_eq!(presses[2], (34, group | u16::from(ModMask::SHIFT)));
        assert_eq!(presses[4], (26, group | u16::from(ModMask::M5)));

        let mut mapping = form.get_pointer_mapping().unwrap().reply().unwrap().map;
        mapping.swap(0, 2);
        form.set_pointer_mapping(&mapping).unwrap().reply().unwrap();
        assert!(!desktop.supports(&click));
        assert!(desktop.drain(Some((0, KEY_PRESS_EVENT, 38))).is_err());
    }
}
