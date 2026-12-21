//! Sway supplies focus transitions (including away and back). The Wayland
//! seat supplies activity without exposing key codes or pointer coordinates.
//! Neither protocol binds a portal input request to a specific surface.
use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::{
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::UnixStream,
    },
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    protocol::{wl_registry, wl_seat::WlSeat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{Event, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

#[derive(Default)]
struct Watch {
    seat: Option<WlSeat>,
    notifier: Option<ExtIdleNotifierV1>,
    registry_ready: bool,
    idle: bool,
    lost: bool,
}

delegate_noop!(Watch: ignore WlSeat);
delegate_noop!(Watch: ignore ExtIdleNotifierV1);

impl Dispatch<wl_registry::WlRegistry, ()> for Watch {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_seat" if state.seat.is_none() && version >= 1 => {
                    state.seat = Some(registry.bind(name, 1, q, ()))
                }
                "ext_idle_notifier_v1" if state.notifier.is_none() && version >= 2 => {
                    state.notifier = Some(registry.bind(name, 2, q, ()));
                }
                "wl_seat" | "ext_idle_notifier_v1" => state.lost = true,
                "wl_output" => state.output_added(),
                _ => (),
            }
        } else {
            state.lost = true;
        }
    }
}

impl Watch {
    fn output_added(&mut self) {
        // Only the initial registry enumeration belongs to this sample.
        if self.registry_ready {
            self.lost = true;
        }
    }

    fn activity(&mut self, event: Event) {
        match event {
            Event::Idled => self.idle = true,
            _ => self.lost = true,
        }
    }

    fn verify(&self) -> Result<()> {
        ensure!(!self.lost, "Seat activity or topology change detected.");
        ensure!(self.idle, "No idle baseline from the compositor.");
        Ok(())
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for Watch {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        state.activity(event);
    }
}

// Sway IPC replies and events share one ordered stream. Any event between
// snapshots invalidates the guard, even when the final focus looks identical.
fn request(socket: &mut UnixStream, kind: u32, body: &[u8]) -> Result<Value> {
    socket.write_all(b"i3-ipc")?;
    socket.write_all(&(body.len() as u32).to_le_bytes())?;
    socket.write_all(&kind.to_le_bytes())?;
    socket.write_all(body)?;
    let mut header = [0; 14];
    socket.read_exact(&mut header)?;
    ensure!(&header[..6] == b"i3-ipc", "Invalid Sway response.");
    ensure!(
        header[10..] == kind.to_le_bytes(),
        "Focus or desktop event detected."
    );
    let size = u32::from_le_bytes(header[6..10].try_into()?) as usize;
    ensure!(size <= 4 * 1024 * 1024, "Oversized Sway reply.");
    let mut data = vec![0; size];
    socket.read_exact(&mut data)?;
    Ok(serde_json::from_slice(&data)?)
}

fn focus(tree: &Value) -> Result<&Value> {
    let mut stack = vec![tree];
    let mut found = None;
    while let Some(node) = stack.pop() {
        for key in ["nodes", "floating_nodes"] {
            stack.extend(
                node[key]
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("Invalid tree."))?,
            );
        }
        if node["focused"] == true {
            ensure!(
                found.is_none() && node["shell"] == "xdg_shell" && node["visible"] == true,
                "An unambiguous visible native focus is required."
            );
            ensure!(
                node["id"].as_u64().is_some_and(|id| id > 0)
                    && node["pid"].as_u64().is_some_and(|pid| pid > 0),
                "Missing native window identity."
            );
            found = Some(node);
        }
    }
    found.ok_or_else(|| anyhow::anyhow!("No focused window."))
}

type Pair = (i32, i32);

#[derive(Debug, PartialEq, serde::Deserialize)]
struct Rect {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
}

impl Rect {
    fn contains(&self, x: i64, y: i64) -> bool {
        (0..i64::from(self.width)).contains(&(x - i64::from(self.x)))
            && (0..i64::from(self.height)).contains(&(y - i64::from(self.y)))
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Identity {
    compositor: libc::pid_t,
    output: String,
    screen: Rect,
    point: Pair,
    id: u64,
    pid: u64,
    app: String,
    frame: Rect,
    client: Rect,
}

impl Identity {
    pub(super) fn description(&self) -> String {
        format!(
            "Sway app {:?}, PID {}, window {} on {:?}",
            self.app, self.pid, self.id, self.output
        )
    }
}

struct Target {
    origin: Pair,
    size: Pair,
    point: Pair,
}

fn label(value: &Value) -> Result<String> {
    let Some(text) = value.as_str() else {
        bail!("Missing Sway identifier.");
    };
    ensure!(
        !text.trim().is_empty() && text.len() <= 256 && !text.chars().any(char::is_control),
        "Invalid Sway identifier."
    );
    Ok(text.to_owned())
}

impl Target {
    fn identify(&self, compositor: libc::pid_t, outputs: &Value, node: &Value) -> Result<Identity> {
        let mut active = None;
        for output in outputs
            .as_array()
            .ok_or_else(|| anyhow::anyhow!("Missing outputs."))?
        {
            match output["active"].as_bool() {
                Some(false) => (),
                Some(true) if active.is_none() => active = Some(output),
                _ => bail!("Expected one active Sway output."),
            }
        }
        let output = active.ok_or_else(|| anyhow::anyhow!("No active Sway output."))?;
        let screen: Rect = serde_json::from_value(output["rect"].clone())?;
        let x = i64::from(self.origin.0) + i64::from(self.point.0);
        let y = i64::from(self.origin.1) + i64::from(self.point.1);
        ensure!(
            (screen.x, screen.y) == self.origin
                && (screen.width, screen.height) == self.size
                && screen.contains(x, y),
            "Portal point or geometry does not match Sway."
        );
        let app = label(&node["app_id"])?;
        let pid = serde_json::from_value(node["pid"].clone())?;
        ensure!(
            pid != u64::from(std::process::id())
                && !["mage", "mage-assist"]
                    .iter()
                    .any(|id| app.trim().eq_ignore_ascii_case(id)),
            "MAGE cannot be the input target."
        );
        let frame: Rect = serde_json::from_value(node["rect"].clone())?;
        let client: Rect = serde_json::from_value(node["window_rect"].clone())?;
        // Sway's window_rect is relative to the container and excludes its decorations.
        ensure!(
            frame.contains(x, y) && client.contains(x - i64::from(frame.x), y - i64::from(frame.y)),
            "Point is outside the focused client."
        );
        Ok(Identity {
            compositor,
            output: label(&output["name"])?,
            screen,
            point: self.point,
            id: serde_json::from_value(node["id"].clone())?,
            pid,
            app,
            frame,
            client,
        })
    }
}

struct Sample<T> {
    conn: Connection,
    ipc: UnixStream,
    observed: T,
}

fn sample<T: PartialEq>(
    stream: UnixStream,
    mut ipc: UnixStream,
    observe: impl Fn(&mut UnixStream, &Value) -> Result<T>,
) -> Result<Sample<T>> {
    let conn = Connection::from_socket(stream)?;
    let mut queue = conn.new_event_queue();
    let q = queue.handle();
    let mut state = Watch::default();
    let _registry = conn.display().get_registry(&q, ());
    queue.roundtrip(&mut state)?;
    state.registry_ready = true;
    let (Some(seat), Some(notifier)) = (&state.seat, &state.notifier) else {
        bail!("A seat and ext-idle-notify v2 are required.");
    };
    let _notification = notifier.get_input_idle_notification(0, seat, &q, ());
    queue.roundtrip(&mut state)?;
    ensure!(
        request(
            &mut ipc,
            2,
            br#"["window","workspace","input","shutdown","output"]"#
        )?["success"]
            == true,
        "Sway subscription failed."
    );
    let mut inspect = || {
        let tree = request(&mut ipc, 4, b"")?;
        observe(&mut ipc, focus(&tree)?)
    };
    let observed = inspect()?;
    for _ in 0..25 {
        super::super::executor::pause(40).map_err(anyhow::Error::msg)?;
        queue.roundtrip(&mut state)?;
        state.verify()?;
    }
    ensure!(inspect()? == observed, "Focus or geometry changed.");
    queue.roundtrip(&mut state)?;
    state.verify()?;
    Ok(Sample {
        conn,
        ipc,
        observed,
    })
}

pub(super) fn peer(socket: &UnixStream) -> Result<libc::pid_t> {
    let mut cred = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut size = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: The connected socket remains open and the kernel writes at most
    // `size` bytes. Only read the result after checking the returned size.
    unsafe {
        ensure!(
            libc::getsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                cred.as_mut_ptr().cast(),
                &mut size
            ) == 0
                && size as usize == size_of::<libc::ucred>(),
            "Cannot identify compositor."
        );
        let cred = cred.assume_init();
        ensure!(
            cred.pid > 0 && cred.uid == libc::geteuid(),
            "Unexpected compositor owner."
        );
        Ok(cred.pid)
    }
}

fn run<T: PartialEq + Send>(
    observe: impl Fn(&mut UnixStream, &Value) -> Result<T> + Send,
) -> Result<Sample<T>> {
    ensure!(
        std::env::var_os("WAYLAND_SOCKET").is_none(),
        "Inherited displays are unsupported."
    );
    let path = std::path::PathBuf::from(std::env::var("XDG_RUNTIME_DIR")?)
        .join(std::env::var("WAYLAND_DISPLAY")?);
    let stream = UnixStream::connect(path)?;
    let ipc = UnixStream::connect(std::env::var("SWAYSOCK")?)?;
    ensure!(peer(&stream)? == peer(&ipc)?, "Different compositors.");
    let sockets = [stream.try_clone()?, ipc.try_clone()?];
    // Interrupt a stuck roundtrip on Stop or timeout. Never detach a reader.
    std::thread::scope(|scope| {
        let task = scope.spawn(|| sample(stream, ipc, observe));
        let start = Instant::now();
        while !task.is_finished() {
            if super::super::cancelled() || start.elapsed() >= Duration::from_secs(3) {
                for socket in sockets {
                    let _ = socket.shutdown(std::net::Shutdown::Both);
                }
                bail!("Guard stopped or timed out.");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        task.join().map_err(|_| anyhow::anyhow!("Guard failed."))?
    })
}

pub(crate) fn monitor() -> Result<String, String> {
    run(|_, node| Ok((node["id"].clone(), node["pid"].clone())))
        .map_err(|e| format!("Wayland input blocked: {e}"))?;
    Ok("Sway focus and seat activity were stable for one second. Input blocked: no atomic surface binding.".into())
}

// The ordinary input path has neither a reviewed client nor a bound stream.
pub(crate) fn require_input() -> Result<(), String> {
    monitor()?;
    conditional_input()
}

// Neither the RemoteDesktop portal nor Sway IPC accepts a reviewed surface
// and activity generation as a condition on input. An idle sample is not a
// permit. Keep this gate independent of the diagnostic returned by monitor().
fn conditional_input() -> Result<(), String> {
    Err("Input blocked: no atomic surface binding.".into())
}

fn quiet(sockets: [&dyn AsFd; 2]) -> Result<()> {
    let mut fds = sockets.map(|socket| libc::pollfd {
        fd: socket.as_fd().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    });
    // SAFETY: Both descriptors remain borrowed and poll only writes within fds.
    ensure!(
        unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, 0) } == 0,
        "Pending desktop event or lost compositor."
    );
    Ok(())
}

async fn checked(origin: Pair, size: Pair, point: Pair) -> Result<Sample<Identity>> {
    let target = Target {
        origin,
        size,
        point,
    };
    let sample = tokio::task::spawn_blocking(move || {
        run(|ipc, node| target.identify(peer(ipc)?, &request(ipc, 3, b"")?, node))
    })
    .await??;
    ensure!(!super::super::cancelled(), "Guard stopped.");
    Ok(sample)
}

pub(super) async fn snapshot(origin: Pair, size: Pair, point: Pair) -> Result<Identity> {
    let sample = checked(origin, size, point).await?;
    quiet([&sample.conn, &sample.ipc])?;
    Ok(sample.observed)
}

pub(super) async fn bound(
    origin: Pair,
    size: Pair,
    point: Pair,
    expected: &Identity,
    verify_frame: impl Future<Output = Result<()>>,
) -> Result<()> {
    let sample = checked(origin, size, point).await?;
    ensure!(
        &sample.observed == expected,
        "Reviewed client or geometry changed."
    );
    // Keep both subscriptions open while recapturing the reviewed pixels.
    // Reject any queued change during the frame comparison.
    verify_frame.await?;
    // This is not an input permit. Only the compositor can atomically
    // compare the reviewed generation with the seat at delivery.
    quiet([&sample.conn, &sample.ipc])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn output_hotplug_invalidates_the_sample_even_before_idle() {
        let mut watch = Watch::default();
        watch.output_added();
        watch.output_added();
        assert!(!watch.lost);
        watch.registry_ready = true;
        watch.output_added();
        watch.activity(Event::Idled);
        assert!(watch.verify().is_err());
    }

    #[test]
    fn takeover_is_sticky_even_after_return_to_idle() {
        let mut watch = Watch::default();
        assert!(watch.verify().is_err());
        watch.activity(Event::Idled);
        watch.verify().unwrap();
        watch.activity(Event::Resumed);
        watch.activity(Event::Idled);
        assert!(watch.verify().is_err());
    }

    #[test]
    fn disconnected_or_malformed_ipc_cannot_supply_focus() {
        for header in [b"i3-ipc".as_slice(), b"i3-ipc\xff\xff\xff\xff\x04\0\0\0"] {
            let (mut client, mut server) = UnixStream::pair().unwrap();
            server.write_all(header).unwrap();
            server.shutdown(std::net::Shutdown::Write).unwrap();
            assert!(request(&mut client, 4, b"").is_err());
        }
    }

    #[test]
    fn require_unique_native_focus() {
        let mut node = json!({"nodes":[],"floating_nodes":[],"visible":true,"focused":true,
            "shell":"xdg_shell","id":8,"pid":10});
        assert_eq!(focus(&node).unwrap(), &node);
        node["floating_nodes"] = json!([node]);
        assert!(focus(&node).is_err());
        node["floating_nodes"] = json!([]);
        node["shell"] = json!("xwayland");
        assert!(focus(&node).is_err());
        node["focused"] = json!(false);
        assert!(focus(&node).is_err());
    }
    fn fixture() -> (Target, Value, Value) {
        let target = Target {
            origin: (-100, 50),
            size: (100, 100),
            point: (12, 20),
        };
        let outputs = json!([{
            "name":"screen","active":true,"rect":{"x":-100,"y":50,"width":100,"height":100}
        },{"active":false}]);
        let node = json!({
            "id":5,"pid":std::process::id()+1,"app_id":"editor",
            "rect":{"x":-90,"y":60,"width":80,"height":80},
            "window_rect":{"x":2,"y":10,"width":76,"height":68}
        });
        (target, outputs, node)
    }
    #[tokio::test]
    #[ignore = "Run only under tests/assist-sway.sh with a disposable compositor."]
    async fn private_sway_reviewed_binding() {
        assert_eq!(std::env::var("MAGE_TEST_SWAY").as_deref(), Ok("1"));
        let point = (512, 384);
        let id = snapshot((0, 0), (1024, 768), point).await.unwrap();
        assert!(conditional_input().is_err());
        let verified = || std::future::ready(Ok(()));
        bound((0, 0), (1024, 768), point, &id, verified())
            .await
            .unwrap();
        let changed = async { bail!("Frame changed.") };
        let result = bound((0, 0), (1024, 768), point, &id, changed).await;
        assert_eq!(result.unwrap_err().to_string(), "Frame changed.");
        for (origin, size, at) in [
            ((0, 0), (1024, 768), (513, 384)),
            ((0, 0), (1023, 768), point),
            ((1, 0), (1024, 768), point),
        ] {
            assert!(bound(origin, size, at, &id, verified()).await.is_err());
        }
        let activity = std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(450));
            assert!(
                crate::procs::command("swaymsg")
                    .args(["seat", "seat0", "cursor", "move", "10", "10"])
                    .status()
                    .unwrap()
                    .success()
            );
        });
        let denied = bound((0, 0), (1024, 768), point, &id, verified()).await;
        assert!(denied.is_err());
        activity.join().unwrap();
    }
    #[test]
    fn only_client_pixels_on_one_matching_output_are_accepted() {
        let (mut target, mut outputs, node) = fixture();
        for (point, allowed) in [
            ((12, 20), true),
            ((87, 87), true),
            ((11, 20), false),
            ((12, 19), false),
            ((88, 87), false),
            ((87, 88), false),
            ((i32::MIN, i32::MAX), false),
        ] {
            target.point = point;
            assert_eq!(target.identify(1, &outputs, &node).is_ok(), allowed);
        }
        target.point = (50, 50);
        for field in ["x", "y", "width", "height"] {
            let mut changed = outputs.clone();
            changed[0]["rect"][field] = json!(99);
            assert!(target.identify(1, &changed, &node).is_err());
        }
        outputs[1] = outputs[0].clone();
        assert!(target.identify(1, &outputs, &node).is_err());
    }
    #[test]
    fn stock_portal_cannot_authorize_conditional_input() {
        assert_eq!(
            conditional_input().unwrap_err(),
            "Input blocked: no atomic surface binding."
        );
    }

    #[test]
    fn review_binds_point_app_and_geometry_and_excludes_mage() {
        let (mut target, outputs, mut node) = fixture();
        let expected = target.identify(1, &outputs, &node).unwrap();
        for path in ["/id", "/pid", "/rect/height", "/window_rect/width"] {
            let mut changed = node.clone();
            let field = changed.pointer_mut(path).unwrap();
            *field = json!(field.as_u64().unwrap() + 1);
            assert_ne!(target.identify(1, &outputs, &changed).unwrap(), expected);
        }
        target.point = (20, 30);
        assert_ne!(target.identify(1, &outputs, &node).unwrap(), expected);
        for app in ["", "MAGE", "mage-assist", "editor\n"] {
            node["app_id"] = json!(app);
            assert!(target.identify(1, &outputs, &node).is_err());
        }
        node["app_id"] = json!("editor");
        node["pid"] = json!(std::process::id());
        assert!(target.identify(1, &outputs, &node).is_err());
    }
    #[test]
    fn late_activity_or_disconnect_on_either_socket_blocks_dispatch() {
        for disconnect in [true, false] {
            let (a, mut peer) = UnixStream::pair().unwrap();
            let (b, _other) = UnixStream::pair().unwrap();
            quiet([&a, &b]).unwrap();
            if disconnect {
                drop(peer);
            } else {
                peer.write_all(b"event").unwrap();
            }
            assert!(quiet([&a, &b]).is_err());
            assert!(quiet([&b, &a]).is_err());
        }
    }

    #[test]
    fn queued_focus_event_preempts_tree_reply() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        server.write_all(b"i3-ipc\0\0\0\0\x03\0\0\x80").unwrap();
        assert!(
            request(&mut client, 4, b"")
                .unwrap_err()
                .to_string()
                .contains("event")
        );
    }
}
