use super::{Action, AtomicBool, Snapshot};
use anyhow::{Context, Result, bail, ensure};
use image::RgbaImage;
use std::{cell::Cell, sync::atomic::Ordering};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        randr::{ConnectionExt as _, MonitorInfo, NotifyMask},
        xinput::{self, ConnectionExt as _, XIEventMask as Xi},
        xproto::*,
        xtest::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

pub struct Desktop {
    conn: RustConnection,
    root: Window,
    pid_atom: Atom,
    epoch: Cell<u64>,
    focus_events: Cell<u64>,
    configure_events: Cell<u64>,
    keyboard: Cell<u64>,
    synthetic: Vec<u16>,
}

fn error(e: anyhow::Error) -> String {
    format!("X11: {e:#}")
}

impl Desktop {
    pub fn connect() -> Result<Self, String> {
        if std::env::var_os("WAYLAND_DISPLAY").is_some()
            || std::env::var("XDG_SESSION_TYPE").as_deref() == Ok("wayland")
        {
            return Err("Native X11 is required. XWayland is not supported.".into());
        }
        Self::open(None).map_err(error)
    }

    fn open(name: Option<&str>) -> Result<Self> {
        let (conn, screen) = x11rb::connect(name)?;
        let root = conn.setup().roots[screen].root;
        ensure!(
            !conn.query_extension(b"XWAYLAND")?.reply()?.present,
            "XWayland is not supported"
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
            conn.xinput_xi_query_device(0u16)?
                .reply()?
                .infos
                .into_iter()
                .filter(|d| {
                    d.enabled
                        && matches!(
                            d.name.as_slice(),
                            b"Virtual core XTEST keyboard" | b"Virtual core XTEST pointer"
                        )
                })
                .map(|d| d.deviceid)
                .collect()
        } else {
            Vec::new()
        };
        Ok(Self {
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

    pub fn displays(&self) -> Result<Vec<String>, String> {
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
                Ok(format!(
                    "{} ({}×{} at {}, {})",
                    String::from_utf8_lossy(&name),
                    m.width,
                    m.height,
                    m.x,
                    m.y
                ))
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
            if own == Some((seq, kind, detail)) && self.synthetic.contains(&source) {
                own = None;
            } else if matches!(kind, KEY_PRESS_EVENT | KEY_RELEASE_EVENT) {
                self.keyboard.set(self.keyboard.get() + 1);
            } else {
                self.epoch.set(self.epoch.get() + 1);
            }
        }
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

    fn capture(&self, display: Option<usize>) -> Result<Snapshot> {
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
        self.synthetic.len() == 2 && self.plan(action).is_ok()
    }

    fn plan(&self, action: &Action) -> Result<Plan> {
        use Action::*;
        let (x, y, button, count) = match action {
            Type { text } => {
                ensure!(
                    !text.is_empty()
                        && text.len() <= 512
                        && text.bytes().all(|b| (32..127).contains(&b)),
                    "only short printable ASCII text is supported"
                );
                return self.keys(text.bytes().map(u32::from));
            }
            Press { text } => {
                let sym = match text.to_ascii_lowercase().as_str() {
                    "return" | "enter" => 0xff0d,
                    "tab" => 0xff09,
                    "backspace" => 0xff08,
                    "space" => 32,
                    "escape" | "esc" => 0xff1b,
                    "left" => 0xff51,
                    "up" => 0xff52,
                    "right" => 0xff53,
                    "down" => 0xff54,
                    _ if text.len() == 1 && text.as_bytes()[0].is_ascii_graphic() => {
                        u32::from(text.as_bytes()[0])
                    }
                    _ => bail!("unsupported key"),
                };
                return self.keys([sym].into_iter());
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
        Ok(Plan::Pointer {
            point,
            button,
            count,
        })
    }

    fn keys(&self, symbols: impl Iterator<Item = u32>) -> Result<Plan> {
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
        Ok(Plan::Keys {
            shift: lookup(0xffe1)?.0,
            keys: symbols.map(lookup).collect::<Result<_>>()?,
        })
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
        ensure!(self.synthetic.len() == 2, "XTEST input is unavailable");
        let plan = self.plan(action)?;
        ensure!(
            s.state == 0,
            "release all buttons and modifiers before input"
        );
        ensure!(
            self.capture(Some(s.display))? == *s,
            "desktop changed since review"
        );
        let reviewed = &plan;
        let guard = || -> Result<()> {
            ensure!(&self.plan(action)? == reviewed, "keyboard map changed");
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
            Ok(())
        };
        let stroke = |event, code| -> Result<()> {
            guard()?;
            let down = self.send(event, code, 0, 0);
            let up = self.send(event + 1, code, 0, 0);
            down.and(up)
        };
        match plan.clone() {
            Plan::Keys { shift, keys } => {
                for (key, shifted) in keys {
                    if shifted {
                        guard()?;
                        let result = self
                            .send(KEY_PRESS_EVENT, shift, 0, 0)
                            .and_then(|_| stroke(KEY_PRESS_EVENT, key));
                        let release = self.send(KEY_RELEASE_EVENT, shift, 0, 0);
                        result.and(release)?;
                    } else {
                        stroke(KEY_PRESS_EVENT, key)?;
                    }
                }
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
                    guard()?;
                    self.send(MOTION_NOTIFY_EVENT, 0, x, y)?;
                }
                for _ in 0..count {
                    let pointer = self.conn.query_pointer(self.root)?.reply()?;
                    ensure!(
                        (pointer.root_x, pointer.root_y) == (x, y),
                        "pointer missed its target"
                    );
                    self.hit(s, x, y)?;
                    stroke(BUTTON_PRESS_EVENT, button)?;
                }
            }
        }
        guard()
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

#[derive(Clone, PartialEq)]
enum Plan {
    Keys {
        shift: u8,
        keys: Vec<(u8, bool)>,
    },
    Pointer {
        point: Option<(f64, f64)>,
        button: u8,
        count: u32,
    },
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
    fn converts_root_pixels_and_rejects_missing_evidence() {
        let image = decode(2, 1, vec![1, 2, 3, 0, 4, 5, 6, 0]).unwrap();
        assert_eq!(image.as_raw(), &[3, 2, 1, 255, 6, 5, 4, 255]);
        assert!(decode(2, 1, vec![0; 8]).is_err());
        assert!(decode(2, 1, vec![0; 7]).is_err());
        assert_eq!(axis(1000., 1920, -1920).unwrap(), -1);
        assert!(axis(500., 1920, 32767).is_err());
    }

    #[test]
    #[ignore = "Requires Xvfb with XTEST, XI2 and RandR. Starts a private server."]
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
                .event_mask(EventMask::KEY_PRESS | EventMask::BUTTON_PRESS),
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
        let before = desktop.observe(None).unwrap();
        for kind in [KEY_PRESS_EVENT, KEY_RELEASE_EVENT] {
            form.xtest_fake_input(kind, 38, 0, desktop.root, 0, 0, 0)
                .unwrap()
                .check()
                .unwrap();
        }
        assert!(desktop.apply(&before, &action, &cancel).is_err());
    }
}
