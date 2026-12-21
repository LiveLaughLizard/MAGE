//! A single reviewed proposal to a pinned local Sway compositor.
use super::sway_packet::{Action, encode};
use std::fs::{self, Metadata};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const USAGE: &str = "Expected sway click, scroll ±1..10, text (1–32 lowercase ASCII letters, digits or spaces), drag DX DY (at most 256 pixels per axis), or key CODE (plain evdev letter, digit or space).";
const TICK: Duration = Duration::from_millis(50);
const FLAGS: i32 = libc::SOCK_SEQPACKET | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
pub(super) const UNKNOWN: &str =
    "Sway input outcome unknown. Check the target before trying again.";

fn parse(command: &str) -> Result<(String, Vec<u8>), String> {
    let action = if let Some(text) = command.strip_prefix("text ") {
        Action::Text(text.into())
    } else {
        let mut parts = command.split_ascii_whitespace();
        let action = match parts.next() {
            Some("click") => Action::Click,
            Some("scroll") => match parts.next().and_then(|n| n.parse().ok()) {
                Some(n @ (-10..=-1 | 1..=10)) => Action::Scroll(n),
                _ => return Err(USAGE.into()),
            },
            Some("key") => match parts.next().and_then(|n| n.parse().ok()) {
                Some(n @ (2..=11 | 16..=25 | 30..=38 | 44..=50 | 57)) => Action::Key(n),
                _ => return Err(USAGE.into()),
            },
            Some("drag") => {
                let mut delta = || parts.next().and_then(|n| n.parse().ok()).ok_or(USAGE);
                Action::Drag(delta()?, delta()?)
            }
            _ => return Err(USAGE.into()),
        };
        if parts.next().is_some() {
            return Err(USAGE.into());
        }
        action
    };
    let summary = match &action {
        Action::Click => "Left click".into(),
        Action::Scroll(n) => format!("Scroll {n} vertical steps (positive is down)"),
        Action::Key(code) => format!("Press and release evdev key {code}"),
        Action::Text(text) => format!("Type '{text}'"),
        Action::Drag(x, y) => format!("Left drag by ({x}, {y}) pixels"),
    };
    // Validate before review. Only the challenge fields change afterwards.
    let packet = encode(0, 0, 0, action).map_err(|_| USAGE)?;
    Ok((summary, packet))
}

fn address(runtime: &Path, display: &str) -> Result<libc::sockaddr_un, String> {
    if !runtime.is_absolute()
        || display.is_empty()
        || matches!(display, "." | "..")
        || display.contains('/')
    {
        return Err("Expected absolute XDG_RUNTIME_DIR and a simple WAYLAND_DISPLAY name.".into());
    }
    let path = runtime.join(format!("{display}.mage"));
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: All fields are integers. Leave the unused path bytes zeroed.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err("Invalid Sway socket path.".into());
    }
    addr.sun_family = libc::AF_UNIX as _;
    for (dst, &byte) in addr.sun_path.iter_mut().zip(bytes) {
        *dst = byte as _;
    }
    Ok(addr)
}

fn authenticate(fd: &OwnedFd, expected: &Metadata) -> Result<(), String> {
    let denied = "Cannot verify Sway compositor credentials or executable.";
    let mut peer = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: The output buffer and its size remain live for the call.
    let status = unsafe {
        libc::getsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut len,
        )
    };
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    if status != 0 || len as usize != size_of::<libc::ucred>() || peer.pid <= 0 || peer.uid != uid {
        return Err(denied.into());
    }
    let exe = fs::metadata(format!("/proc/{}/exe", peer.pid)).map_err(|_| denied)?;
    if (exe.dev(), exe.ino()) != (expected.dev(), expected.ino()) {
        return Err(denied.into());
    }
    Ok(())
}

fn connect(addr: &libc::sockaddr_un, expected: &Metadata) -> Result<OwnedFd, String> {
    // SAFETY: This creates a new descriptor, owned exclusively on success.
    let raw = unsafe { libc::socket(libc::AF_UNIX, FLAGS, 0) };
    if raw < 0 {
        return Err("Cannot create Sway client socket.".into());
    }
    // SAFETY: The descriptor was just created and has no other owner.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };
    // Linux nonblocking Unix sockets fail immediately on a full backlog.
    // SAFETY: addr is initialized and valid for the supplied length.
    let status = unsafe {
        libc::connect(
            raw,
            std::ptr::from_ref(addr).cast(),
            size_of::<libc::sockaddr_un>() as _,
        )
    };
    if status != 0 {
        return Err("Cannot connect to the Sway input socket.".into());
    }
    authenticate(&fd, expected)?;
    Ok(fd)
}

fn receive<const N: usize>(
    fd: &OwnedFd,
    check: &impl Fn() -> Result<(), String>,
) -> Result<[u8; N], String> {
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        check()?;
        // SAFETY: poll points to one writable entry for a live descriptor.
        match unsafe { libc::poll(&mut poll, 1, TICK.as_millis() as _) } {
            0 => continue,
            1 if poll.revents & libc::POLLIN != 0 => {}
            _ => return Err("Sway input socket closed.".into()),
        }
        let mut bytes = [0; N];
        // SAFETY: The buffer holds N bytes. MSG_TRUNC reports oversize packets.
        let len = unsafe { libc::recv(poll.fd, bytes.as_mut_ptr().cast(), N, libc::MSG_TRUNC) };
        if len != N as isize {
            return Err("Invalid Sway input message.".into());
        }
        return Ok(bytes);
    }
    Err("Timed out waiting for Sway.".into())
}

fn exchange(
    fd: OwnedFd,
    mut packet: Vec<u8>,
    check: impl Fn() -> Result<(), String>,
) -> Result<String, String> {
    let challenge = receive::<24>(&fd, &check)?;
    if challenge.as_chunks::<8>().0.contains(&[0; 8]) {
        return Err("Invalid Sway input challenge.".into());
    }
    packet[4..28].copy_from_slice(&challenge);
    check()?;
    // SAFETY: packet remains readable for this single atomic seqpacket send.
    let sent = unsafe {
        libc::send(
            fd.as_raw_fd(),
            packet.as_ptr().cast(),
            packet.len(),
            libc::MSG_NOSIGNAL,
        )
    };
    if sent < 0 {
        return Err("Could not send the Sway input proposal.".into());
    }
    if sent as usize != packet.len() {
        return Err(UNKNOWN.into());
    }
    match receive::<1>(&fd, &check) {
        Ok([1]) => Ok("Sway dispatched the reviewed input.".into()),
        Ok([0]) => Err("Sway refused the input proposal.".into()),
        _ => Err(UNKNOWN.into()),
    }
}

pub(super) fn run(command: &str, review: impl Fn(String) -> bool) -> Result<String, String> {
    let (action, packet) = parse(command)?;
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").ok_or("Missing XDG_RUNTIME_DIR.")?;
    let display = std::env::var("WAYLAND_DISPLAY").map_err(|_| "Missing WAYLAND_DISPLAY.")?;
    let addr = address(Path::new(&runtime), &display)?;
    let pin = "Set MAGE_SWAY_COMPOSITOR to the absolute path of the trusted compositor.";
    let path = std::env::var_os("MAGE_SWAY_COMPOSITOR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(pin)?;
    let expected = fs::metadata(path).map_err(|_| pin)?;
    if !expected.is_file() {
        return Err(pin.into());
    }
    if !review(format!(
        "Sway: {action} on the focused target under the pointer. After terminal approval, switch focus from this terminal and position the pointer on the intended target within 3 seconds. Then use the physical keyboard: F11 to reveal the Sway review, F12 only if correct. Confirmation expires after 10 seconds."
    )) {
        return Err("Sway input declined.".into());
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        super::check()?;
        std::thread::sleep(TICK.min(deadline.saturating_duration_since(Instant::now())));
    }
    super::check()?;
    exchange(connect(&addr, &expected)?, packet, super::check)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn validates_before_review_and_preserves_literal_spaces() {
        for bad in [
            "click twice",
            "scroll 0",
            "scroll -11",
            "drag 0 0",
            "drag 257 1",
            "drag 2",
            "key 28",
            "key 30 31",
            "text ",
            "text Upper",
            "text a\nb",
            "text 123456789012345678901234567890123",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let (summary, packet) = parse("text  x 2 ").unwrap();
        assert_eq!(summary, "Type ' x 2 '");
        assert_eq!(&packet[..4], b"MAG2");
        assert_eq!(&packet[37..42], b" x 2 ");
        assert_eq!(packet.len(), 69);
        let (_, drag) = parse("drag -256 2").unwrap();
        assert_eq!(&drag[28..37], &[4, 255, 255, 255, 0, 0, 0, 0, 2]);
        assert_eq!(&parse("key 30").unwrap().1[28..], &[2, 0, 0, 0, 30]);
    }

    #[test]
    fn socket_stays_in_runtime_dir() {
        let root = Path::new("/run/user/1");
        for name in ["", ".", "..", "/tmp/socket", "dir/name", "a\0b"] {
            assert!(address(root, name).is_err());
        }
        assert!(address(root, "wayland-0").is_ok());
        assert!(address(Path::new("."), "wayland-0").is_err());
        assert!(address(root, &"w".repeat(108)).is_err());
    }

    fn pair() -> (OwnedFd, OwnedFd) {
        let mut fds = [-1; 2];
        // SAFETY: socketpair writes two new descriptors, each taken once.
        unsafe {
            assert_eq!(
                libc::socketpair(libc::AF_UNIX, FLAGS, 0, fds.as_mut_ptr()),
                0
            );
            (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
        }
    }

    fn send(fd: &OwnedFd, bytes: &[u8]) {
        // SAFETY: bytes is readable for the entire send.
        let n = unsafe { libc::send(fd.as_raw_fd(), bytes.as_ptr().cast(), bytes.len(), 0) };
        assert_eq!(n as usize, bytes.len());
    }

    #[test]
    fn checks_peer_and_echoes_challenge_once() {
        let (client, server) = pair();
        authenticate(&client, &fs::metadata("/proc/self/exe").unwrap()).unwrap();
        assert!(authenticate(&client, &fs::metadata("/").unwrap()).is_err());
        let challenge = std::array::from_fn::<_, 24, _>(|i| i as u8);
        send(&server, &challenge);
        let worker = std::thread::spawn(move || {
            let packet = receive::<33>(&server, &|| Ok(())).unwrap();
            assert_eq!(&packet[..4], b"MAG1");
            assert_eq!(&packet[4..28], &challenge);
            assert_eq!(&packet[28..], &[1, 255, 255, 255, 254]);
            send(&server, &[1]);
        });
        exchange(client, parse("scroll -2").unwrap().1, || Ok(())).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn rejects_oversized_challenges_and_distinguishes_missing_ack() {
        let packet = parse("click").unwrap().1;
        let (client, server) = pair();
        send(&server, &[1; 25]);
        assert!(exchange(client, packet.clone(), || Ok(())).is_err());
        for reply in [&[0][..], &[1, 0], &[2]] {
            let (client, server) = pair();
            send(&server, &[1; 24]);
            send(&server, reply);
            let error = exchange(client, packet.clone(), || Ok(())).unwrap_err();
            assert_eq!(error == UNKNOWN, reply != [0]);
        }
    }

    #[test]
    fn cancellation_closes_pending_socket_before_or_after_send() {
        for sent in [false, true] {
            let (client, server) = pair();
            if sent {
                send(&server, &[1; 24]);
            }
            let checks = Cell::new(0);
            let error = exchange(client, parse("click").unwrap().1, || {
                checks.set(checks.get() + 1);
                if checks.get() > if sent { 3 } else { 1 } {
                    Err("Stopped.".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert_eq!(error, if sent { UNKNOWN } else { "Stopped." });
            if sent {
                receive::<33>(&server, &|| Ok(())).unwrap();
            }
            let mut byte = 0u8;
            // SAFETY: The buffer holds one byte. Only EOF is expected.
            let n = unsafe { libc::recv(server.as_raw_fd(), (&raw mut byte).cast(), 1, 0) };
            assert_eq!(n, 0);
        }
    }
}
