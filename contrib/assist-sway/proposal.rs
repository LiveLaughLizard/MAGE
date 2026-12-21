//! Client half of a private, single-proposal socketpair. No approval opcode exists.
use std::io::{self, ErrorKind};
use std::os::unix::net::UnixDatagram;
use std::time::Duration;

#[path = "../../src/assist/sway_packet.rs"]
mod packet;
pub use packet::Action;

pub fn propose(
    socket: UnixDatagram,
    session: u64,
    frame: u64,
    proposal: u64,
    action: Action,
    timeout: Duration,
) -> io::Result<bool> {
    let message = packet::encode(session, frame, proposal, action)?;
    socket.set_write_timeout(Some(timeout))?;
    socket.set_read_timeout(Some(timeout))?;
    if socket.send(&message)? != message.len() {
        return Err(ErrorKind::WriteZero.into());
    }
    let mut reply = [0; 2];
    match (socket.recv(&mut reply)?, reply[0]) {
        (1, 1) => Ok(true),
        (1, 0) => Ok(false),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

#[cfg(integration)]
fn main() {
    use std::os::fd::FromRawFd;
    // The test compositor passes a fresh connected socket as standard input.
    let socket = unsafe { UnixDatagram::from_raw_fd(0) };
    let peer = socket.try_clone().unwrap();
    assert!(propose(peer, 1, 3, 3, Action::Click, Duration::from_secs(3)).unwrap());
    socket.send(b"Y").unwrap();
}
