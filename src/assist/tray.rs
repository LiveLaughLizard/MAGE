//! Optional session-bus indicator. Other session clients can also invoke the
//! two buttons, so neither operation may start or authorize anything.
use super::ProfileStatus;
use std::time::Duration;
use zbus::{
    blocking::{Connection, connection::Builder, object_server::InterfaceRef},
    object_server::SignalEmitter,
};

const WATCHER: &str = "org.kde.StatusNotifierWatcher";
const PATH: &str = "/StatusNotifierItem";
type Action = Box<dyn Fn() -> Result<(), String> + Send + Sync>;
type ToolTip = (String, Vec<(i32, i32, Vec<u8>)>, String, String);

struct Item {
    profile: ProfileStatus,
    stop: Action,
    pause: Action,
}

impl Item {
    fn display(&self) -> (&'static str, &'static str) {
        match (self.profile.recording, self.profile.paused) {
            ("recording", _) => ("Recording", "media-record"),
            (_, true) => ("Paused", "media-playback-pause"),
            ("idle", false) => ("Ready", "emblem-default"),
            ("busy", false) => ("Busy", "emblem-synchronizing"),
            _ => ("Unknown", "dialog-warning"),
        }
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn id(&self) -> &str {
        "mage-assist"
    }

    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn title(&self) -> String {
        format!("MAGE Assist: {}", self.display().0)
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn icon_name(&self) -> &str {
        self.display().1
    }

    #[zbus(property(emits_changed_signal = "false"))]
    fn tool_tip(&self) -> ToolTip {
        (
            self.icon_name().into(),
            Vec::new(),
            self.title(),
            "Click to stop. Middle-click to pause.".into(),
        )
    }

    fn activate(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        (self.stop)().map_err(zbus::fdo::Error::Failed)
    }

    fn secondary_activate(&self, _x: i32, _y: i32) -> zbus::fdo::Result<()> {
        (self.pause)().map_err(zbus::fdo::Error::Failed)
    }

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct Registration {
    conn: Connection,
    owner: String,
    item: InterfaceRef<Item>,
}

fn watcher(conn: &Connection) -> zbus::Result<String> {
    conn.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "GetNameOwner",
        &WATCHER,
    )?
    .body()
    .deserialize()
}

fn register(bus: Builder<'_>, item: Item) -> zbus::Result<Registration> {
    let conn = bus
        .method_timeout(Duration::from_secs(2))
        .serve_at(PATH, item)?
        .build()?;
    let owner = watcher(&conn)?;
    let name = conn.unique_name().ok_or(zbus::Error::MissingField)?;
    conn.call_method(
        Some(owner.as_str()),
        "/StatusNotifierWatcher",
        Some(WATCHER),
        "RegisterStatusNotifierItem",
        &name.as_str(),
    )?;
    let item = conn.object_server().interface(PATH)?;
    Ok(Registration { conn, owner, item })
}

fn update(item: &InterfaceRef<Item>, profile: ProfileStatus) -> zbus::Result<()> {
    {
        let mut current = item.get_mut();
        if current.profile == profile {
            return Ok(());
        }
        current.profile = profile;
    }
    let emitter = item.signal_emitter();
    futures::executor::block_on(async {
        Item::new_title(emitter).await?;
        Item::new_icon(emitter).await?;
        Item::new_tool_tip(emitter).await
    })
}

pub(crate) fn start() {
    if std::env::var_os("MAGE_ASSIST_TRAY").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return;
    }
    // Absence of a session bus or watcher must not prevent the window opening.
    let _ = std::thread::Builder::new()
        .name("assist-tray".into())
        .spawn(|| {
            loop {
                let _ = serve();
                std::thread::sleep(Duration::from_secs(5));
            }
        });
}

fn serve() -> zbus::Result<()> {
    let item = register(
        Builder::session()?,
        Item {
            profile: super::profile_status(),
            stop: Box::new(super::stop_remote),
            pause: Box::new(|| super::set_paused(true)),
        },
    )?;
    loop {
        std::thread::sleep(Duration::from_secs(1));
        if watcher(&item.conn)? != item.owner {
            return Ok(());
        }
        update(&item.item, super::profile_status())?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Stdio},
        sync::mpsc,
    };
    use zbus::blocking::{Proxy, proxy};

    struct Bus(Child);
    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct Watcher(mpsc::Sender<String>);
    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, name: String) {
            self.0.send(name).unwrap();
        }
    }

    #[test]
    fn private_bus_reports_changes_and_only_stops_or_pauses() -> zbus::Result<()> {
        let mut bus = Bus(crate::procs::command("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap());
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let connect = || Builder::address(address.trim());
        let (tx, calls) = mpsc::channel();
        let action = |name| -> Action {
            let tx = tx.clone();
            Box::new(move || {
                tx.send(name).unwrap();
                Ok(())
            })
        };
        let make_item = || Item {
            profile: ProfileStatus {
                paused: false,
                recording: "idle",
            },
            stop: action("stop"),
            pause: action("pause"),
        };
        assert!(register(connect()?, make_item()).is_err());
        let (notify, names) = mpsc::channel();
        let host = connect()?
            .name(WATCHER)?
            .serve_at("/StatusNotifierWatcher", Watcher(notify))?
            .build()?;
        let registration = register(connect()?, make_item())?;
        let item = &registration.item;
        assert_eq!(registration.owner, host.unique_name().unwrap().as_str());
        let proxy = proxy::Builder::<Proxy>::new(&host)
            .destination(names.try_recv().unwrap())?
            .path(PATH)?
            .interface("org.kde.StatusNotifierItem")?
            .cache_properties(zbus::proxy::CacheProperties::No)
            .build()?;
        assert_eq!(proxy.get_property::<String>("Title")?, "MAGE Assist: Ready");
        let mut signals = proxy.receive_signal("NewIcon")?;
        let (tx, icons) = mpsc::channel();
        std::thread::spawn(move || {
            for _ in signals.by_ref().take(3) {
                tx.send(()).unwrap();
            }
        });
        for (paused, recording, label, icon) in [
            (false, "busy", "Busy", "emblem-synchronizing"),
            (true, "recording", "Recording", "media-record"),
            (true, "idle", "Paused", "media-playback-pause"),
        ] {
            update(item, ProfileStatus { paused, recording })?;
            icons.recv_timeout(Duration::from_secs(2)).unwrap();
            let tip: ToolTip = proxy.get_property("ToolTip")?;
            assert_eq!(tip.0, icon);
            assert_eq!(tip.2, format!("MAGE Assist: {label}"));
        }
        assert!(calls.try_recv().is_err());
        for name in ["Resume", "Approve", "Enable"] {
            assert!(proxy.call::<_, _, ()>(name, &()).is_err());
        }
        for (method, expected) in [
            ("Activate", "stop"),
            ("SecondaryActivate", "pause"),
            ("SecondaryActivate", "pause"),
        ] {
            proxy.call::<_, _, ()>(method, &(10_i32, 20_i32))?;
            assert_eq!(calls.try_recv().unwrap(), expected);
        }
        assert!(calls.try_recv().is_err());
        assert!(host.release_name(WATCHER)?);
        assert!(watcher(&registration.conn).is_err());
        let (notify, names) = mpsc::channel();
        let restarted = connect()?
            .name(WATCHER)?
            .serve_at("/StatusNotifierWatcher", Watcher(notify))?
            .build()?;
        assert_ne!(watcher(&registration.conn)?, registration.owner);
        let replacement = register(connect()?, make_item())?;
        assert_eq!(replacement.owner, restarted.unique_name().unwrap().as_str());
        assert_eq!(
            names.try_recv().unwrap(),
            replacement.conn.unique_name().unwrap().as_str()
        );
        Ok(())
    }
}
