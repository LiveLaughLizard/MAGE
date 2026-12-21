//! Shared with the standalone Sway integration client.
use std::io::{self, ErrorKind};

#[derive(Debug, PartialEq)]
pub enum Action {
    Click,
    Scroll(i32),
    Key(u32),
    Text(String),
    Drag(i32, i32),
}

pub fn encode(session: u64, frame: u64, proposal: u64, action: Action) -> io::Result<Vec<u8>> {
    let mut packet = vec![0; 69];
    let (kind, value) = match action {
        Action::Click => (0, 0),
        Action::Scroll(steps) => (1, steps as u32),
        Action::Key(code) => (2, code),
        Action::Text(text) => {
            if text.is_empty()
                || text.len() > 32
                || !text
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ')
            {
                return Err(ErrorKind::InvalidInput.into());
            }
            packet[37..37 + text.len()].copy_from_slice(text.as_bytes());
            (3, 0)
        }
        Action::Drag(dx, dy) => {
            if (dx == 0 && dy == 0) || dx.unsigned_abs().max(dy.unsigned_abs()) > 256 {
                return Err(ErrorKind::InvalidInput.into());
            }
            packet[33..37].copy_from_slice(&dy.to_be_bytes());
            (4, dx as u32)
        }
    };
    packet.truncate(if kind >= 3 { 69 } else { 33 });
    packet[..4].copy_from_slice(if kind >= 3 { b"MAG2" } else { b"MAG1" });
    packet[4..12].copy_from_slice(&session.to_be_bytes());
    packet[12..20].copy_from_slice(&frame.to_be_bytes());
    packet[20..28].copy_from_slice(&proposal.to_be_bytes());
    packet[28] = kind;
    packet[29..33].copy_from_slice(&value.to_be_bytes());
    Ok(packet)
}
