//! Optional Linux seat guard. Never wait for D-Bus from a cancellation check.
use std::{
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use zbus::{blocking::connection::Builder, zvariant::OwnedObjectPath};

const DEST: &str = "org.freedesktop.login1";
const DEADLINE: Duration = Duration::from_secs(1);
const SAMPLE: Duration = Duration::from_millis(150);

pub(super) struct Watch {
    _stop: mpsc::Sender<()>,
    last: std::sync::Arc<std::sync::Mutex<Option<Instant>>>,
}

impl Watch {
    pub(super) fn start() -> Result<Self, String> {
        Self::spawn(|stop, report| {
            let bus = Builder::system()?.method_timeout(DEADLINE).build()?;
            // PID zero means the sender, not a session chosen by an environment variable.
            let reply = bus.call_method(
                Some(DEST),
                "/org/freedesktop/login1",
                Some("org.freedesktop.login1.Manager"),
                "GetSessionByPID",
                &(0u32,),
            )?;
            let path: OwnedObjectPath = reply.body().deserialize()?;
            let owner = reply
                .header()
                .sender()
                .ok_or_else(|| anyhow::anyhow!("Missing logind owner."))?
                .to_string();
            loop {
                // Pin the service's unique name and read both fields in one uncached reply.
                let reply = bus.call_method(
                    Some(owner.as_str()),
                    &path,
                    Some("org.freedesktop.DBus.Properties"),
                    "GetAll",
                    &("org.freedesktop.login1.Session",),
                )?;
                let props: std::collections::HashMap<String, zbus::zvariant::OwnedValue> =
                    reply.body().deserialize()?;
                let value = |name: &str| props.get(name).and_then(|v| bool::try_from(v).ok());
                if value("Active") != Some(true) || value("LockedHint") != Some(false) {
                    break;
                }
                if !report() {
                    break;
                }
                if stop.recv_timeout(SAMPLE) != Err(RecvTimeoutError::Timeout) {
                    break;
                }
            }
            Ok(())
        })
    }

    fn spawn(
        run: impl FnOnce(Receiver<()>, &dyn Fn() -> bool) -> anyhow::Result<()> + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, stop) = mpsc::channel();
        let (ready, first) = mpsc::sync_channel(1);
        let last = std::sync::Arc::new(std::sync::Mutex::new(None));
        let state = last.clone();
        std::thread::Builder::new()
            .name("assist-seat".into())
            .spawn(move || {
                let _ = run(stop, &|| {
                    let mut sample = state.lock().unwrap();
                    if sample.is_some_and(|t: Instant| t.elapsed() >= DEADLINE) {
                        return false;
                    }
                    *sample = Some(Instant::now());
                    let _ = ready.try_send(());
                    true
                });
                *state.lock().unwrap() = None;
            })
            .map_err(|_| "Cannot start the logind guard.")?;
        first
            .recv_timeout(DEADLINE)
            .map_err(|_| "Assist requires an active, unlocked logind session.")?;
        Ok(Self { _stop: tx, last })
    }

    pub(super) fn revoked(&self) -> bool {
        !self
            .last
            .lock()
            .unwrap()
            .is_some_and(|t| t.elapsed() < DEADLINE)
    }
}

#[test]
fn guard_requires_a_fresh_sample_and_revokes_on_disconnect() {
    assert!(Watch::spawn(|_, _| Ok(())).is_err());
    let (tx, rx) = mpsc::channel();
    let watch = Watch::spawn(move |_, report| {
        report();
        rx.recv()?;
        Ok(())
    })
    .unwrap();
    assert!(!watch.revoked());
    tx.send(()).unwrap();
    let start = Instant::now();
    while watch.last.lock().unwrap().is_some() {
        assert!(start.elapsed() < DEADLINE);
        std::thread::yield_now();
    }
    assert!(watch.revoked());
}
