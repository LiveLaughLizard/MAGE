//! Read only the active window's AT-SPI tree. Never invoke accessible actions.

use super::{frame::Rect, targeting::Control};
use std::{
    collections::{HashSet, VecDeque, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use zbus::{
    blocking::{Connection, connection::Builder},
    zvariant::{OwnedObjectPath, OwnedValue, Type},
};

const TIMEOUT: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_millis(200);
const MAX_NODES: usize = 512;
const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ROOT: &str = "/org/a11y/atspi/accessible/root";
const PASSWORD_TEXT: u32 = 40;
type Object = (String, OwnedObjectPath);

// AT-SPI returns its state set as an array of 32-bit words.
const ACTIVE: u32 = 1 << 1;
const DEFUNCT: u32 = 1 << 6;
const EDITABLE: u32 = 1 << 7;
const ENABLED: u32 = 1 << 8;
const FOCUSED: u32 = 1 << 12;
const ICONIFIED: u32 = 1 << 15;
const SENSITIVE: u32 = 1 << 24;
const SHOWING: u32 = 1 << 25;
const STALE: u32 = 1 << 27;
const VISIBLE: u32 = 1 << 30;

pub fn controls(pid: u32) -> Result<Vec<Control>, String> {
    // The method timeout does not bound connection setup. Only allow one
    // outstanding worker, even if a bus never completes its handshake.
    static BUSY: AtomicBool = AtomicBool::new(false);
    if pid == 0 || BUSY.swap(true, Ordering::AcqRel) {
        return Err("No process selected or accessibility discovery is busy.".into());
    }
    let deadline = Instant::now() + TIMEOUT;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let result = discover(pid, deadline);
            BUSY.store(false, Ordering::Release);
            let _ = tx.send(result);
        })
        .map_err(|e| {
            BUSY.store(false, Ordering::Release);
            e.to_string()
        })?;
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|_| "Accessibility discovery timed out.".to_string())?
}

struct Bus {
    connection: Connection,
    deadline: Instant,
}

impl Bus {
    fn call<T: Type + serde::de::DeserializeOwned>(
        &self,
        destination: &str,
        path: &str,
        interface: &str,
        method: &str,
        args: &(impl Type + serde::Serialize),
    ) -> Result<T, String> {
        if Instant::now() >= self.deadline {
            return Err("Accessibility discovery timed out.".into());
        }
        let reply = self
            .connection
            .call_method(Some(destination), path, Some(interface), method, args)
            .map_err(|e| e.to_string())?;
        if reply.body().len() > 256 * 1024 {
            return Err("Accessibility reply is too large.".into());
        }
        reply.body().deserialize().map_err(|e| e.to_string())
    }

    fn read<T: Type + serde::de::DeserializeOwned>(
        &self,
        object: &Object,
        method: &str,
    ) -> Result<T, String> {
        self.call(&object.0, object.1.as_str(), ACCESSIBLE, method, &())
    }

    fn state(&self, object: &Object) -> Result<u32, String> {
        let words: Vec<u32> = self.read(object, "GetState")?;
        words
            .first()
            .copied()
            .ok_or_else(|| "Missing accessibility state.".into())
    }

    fn active_frame(&self, pid: u32) -> Result<Object, String> {
        let apps: Vec<Object> = self.call(
            "org.a11y.atspi.Registry",
            ROOT,
            ACCESSIBLE,
            "GetChildren",
            &(),
        )?;
        let mut active = None;
        if apps.len() > MAX_NODES {
            return Err("The accessibility application list is incomplete.".into());
        }
        for app in apps {
            if !app.0.starts_with(':') || app.1.as_str() != ROOT {
                continue;
            }
            let owner: Result<u32, _> = self.call(
                "org.freedesktop.DBus",
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "GetConnectionUnixProcessID",
                &(&app.0,),
            );
            if owner != Ok(pid) {
                continue;
            }
            let frames: Vec<Object> = self.read(&app, "GetChildren")?;
            if frames.len() > MAX_NODES {
                return Err("The accessibility window list is incomplete.".into());
            }
            for frame in frames.into_iter().filter(|f| f.0 == app.0) {
                if is_active(self.state(&frame)?)
                    && is_frame(&self.read::<String>(&frame, "GetRoleName")?)
                {
                    if active.is_some() {
                        return Err("Multiple active accessibility windows.".into());
                    }
                    active = Some(frame);
                }
            }
        }
        active.ok_or_else(|| "No active accessibility window for this process.".into())
    }

    fn control(
        &self,
        object: &Object,
        state: u32,
        role: String,
        secure: bool,
    ) -> Result<Control, String> {
        let path = object.1.as_str();
        let (x, y, width, height): (i32, i32, i32, i32) = self.call(
            &object.0,
            path,
            "org.a11y.atspi.Component",
            "GetExtents",
            &(0u32,),
        )?;
        if width <= 0 || height <= 0 || x == i32::MIN || y == i32::MIN {
            return Err("Missing screen bounds.".into());
        }
        let name = if secure {
            String::new()
        } else {
            let value: OwnedValue = self.call(
                &object.0,
                path,
                "org.freedesktop.DBus.Properties",
                "Get",
                &(ACCESSIBLE, "Name"),
            )?;
            let name = String::try_from(value).map_err(|e| e.to_string())?;
            if name.chars().count() > 256 {
                return Err("The accessibility label is too long to verify.".into());
            }
            name
        };
        let interfaces: Vec<String> = self.read(object, "GetInterfaces")?;
        let mut hash = DefaultHasher::new();
        object.hash(&mut hash);
        Ok(Control {
            id: hash.finish(),
            name,
            role,
            rect: Rect {
                x,
                y,
                width: width as u32,
                height: height as u32,
            },
            enabled: state & (ENABLED | SENSITIVE) == ENABLED | SENSITIVE,
            visible: state & (VISIBLE | SHOWING) == VISIBLE | SHOWING,
            secure,
            actionable: !secure
                && (state & EDITABLE != 0
                    || interfaces.iter().any(|i| i == "org.a11y.atspi.Action")),
            focused: state & FOCUSED != 0,
        })
    }
}

fn is_active(state: u32) -> bool {
    state & (ACTIVE | DEFUNCT | STALE | ICONIFIED) == ACTIVE
}

fn is_frame(role: &str) -> bool {
    matches!(role, "frame" | "window" | "dialog" | "alert")
}

fn enqueue(
    frame: &Object,
    children: Vec<Object>,
    seen: &mut HashSet<Object>,
    queue: &mut VecDeque<Object>,
) -> Result<(), String> {
    for child in children {
        // Never follow an embedded application onto another bus connection.
        if child.0 == frame.0 && child.1.as_str() != ROOT && seen.insert(child.clone()) {
            if seen.len() > MAX_NODES {
                return Err("The accessibility tree exceeds the safe traversal limit.".into());
            }
            queue.push_back(child);
        }
    }
    Ok(())
}

fn discover(pid: u32, deadline: Instant) -> Result<Vec<Control>, String> {
    let session = Bus {
        connection: Builder::session()
            .and_then(|b| b.method_timeout(CALL_TIMEOUT).build())
            .map_err(|e| e.to_string())?,
        deadline,
    };
    let address: String = session.call(
        "org.a11y.Bus",
        "/org/a11y/bus",
        "org.a11y.Bus",
        "GetAddress",
        &(),
    )?;
    let bus = Bus {
        connection: Builder::address(address.as_str())
            .and_then(|b| b.method_timeout(CALL_TIMEOUT).build())
            .map_err(|e| e.to_string())?,
        deadline,
    };
    let frame = bus.active_frame(pid)?;
    let mut seen = HashSet::from([frame.clone()]);
    let mut queue = VecDeque::new();
    enqueue(
        &frame,
        bus.read(&frame, "GetChildren")?,
        &mut seen,
        &mut queue,
    )?;
    let mut result = Vec::new();
    while let Some(object) = queue.pop_front() {
        let state = bus.state(&object)?;
        if state & (DEFUNCT | STALE) != 0 {
            continue;
        }
        let role: String = bus.read(&object, "GetRoleName")?;
        if is_frame(&role) {
            continue;
        }
        let secure =
            role == "password text" || bus.read::<u32>(&object, "GetRole")? == PASSWORD_TEXT;
        match bus.control(&object, state, role, secure) {
            Ok(control) => result.push(control),
            Err(error) if secure || state & FOCUSED != 0 => return Err(error),
            // Structural nodes need not implement Component.
            Err(_) => {}
        }
        if !secure {
            enqueue(
                &frame,
                bus.read(&object, "GetChildren")?,
                &mut seen,
                &mut queue,
            )?;
        }
    }
    if bus.active_frame(pid)? != frame {
        return Err("The accessibility window lost focus.".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_alone_is_not_an_active_window() {
        assert!(is_active(ACTIVE | VISIBLE));
        assert!(!is_active(FOCUSED | VISIBLE));
        for flag in [STALE, DEFUNCT, ICONIFIED] {
            assert!(!is_active(ACTIVE | flag));
        }
        assert!(is_frame("dialog"));
        assert!(!is_frame("document frame"));
    }

    #[test]
    fn traversal_is_bounded_and_never_leaves_the_frame_connection() {
        let object =
            |bus: &str, path: &str| (bus.to_string(), OwnedObjectPath::try_from(path).unwrap());
        let frame = object(":1.1", "/frame");
        let mut seen = HashSet::from([frame.clone()]);
        let mut queue = VecDeque::new();
        enqueue(
            &frame,
            vec![
                frame.clone(),
                object(":1.2", "/foreign"),
                object(":1.1", ROOT),
            ],
            &mut seen,
            &mut queue,
        )
        .unwrap();
        assert!(queue.is_empty());
        let children = (0..MAX_NODES + 10)
            .map(|n| object(":1.1", &format!("/child{n}")))
            .collect();
        assert!(enqueue(&frame, children, &mut seen, &mut queue).is_err());
        assert_eq!(queue.len(), MAX_NODES - 1);
    }
}
