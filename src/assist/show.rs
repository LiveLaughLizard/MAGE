//! Linux second-launch forwarding. No paths, prompts or approval tokens cross
//! this socket. Abstract names disappear when the owning process exits.
use super::planner::continuity::authenticate;
use sha2::{Digest, Sha256};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        linux::net::SocketAddrExt,
        unix::net::{SocketAddr, UnixListener, UnixStream},
    },
    sync::mpsc,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(2);

fn address() -> io::Result<SocketAddr> {
    let root = crate::config::data_dir();
    std::fs::create_dir_all(&root)?;
    let root = root.canonicalize()?;
    let hash = Sha256::digest(root.as_os_str().as_encoded_bytes());
    // SAFETY: geteuid has no preconditions. Peer credentials are checked
    // independently; a socket name is never trusted as authentication.
    let uid = unsafe { libc::geteuid() };
    SocketAddr::from_abstract_name(format!("mage-assist-{uid}-{hash:x}"))
}

pub(crate) struct Request {
    created: Instant,
    answer: mpsc::SyncSender<bool>,
}

impl Request {
    pub(crate) fn accept(self, available: bool) -> bool {
        let allow = available && self.created.elapsed() < LIMIT;
        self.answer.send(allow).is_ok() && allow
    }
}

fn serve(mut socket: UnixStream, tx: &tokio::sync::mpsc::Sender<Request>) -> io::Result<()> {
    authenticate(&socket)?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    let mut wire = [0; 5];
    socket.read_exact(&mut wire)?;
    let mut extra = [0];
    if wire != *b"SHOW\n" || socket.read(&mut extra)? != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let root = crate::config::data_dir().join("assist");
    let _lease = super::lease(&root).map_err(io::Error::other)?;
    let (answer, rx) = mpsc::sync_channel(1);
    let request = Request {
        created: Instant::now(),
        answer,
    };
    if tx.try_send(request).is_ok() && rx.recv_timeout(LIMIT) == Ok(true) {
        socket.write_all(b"OK")?;
    }
    Ok(())
}

pub(crate) fn listen() -> tokio::sync::mpsc::Receiver<Request> {
    let (tx, rx) = tokio::sync::mpsc::channel(1);
    std::thread::spawn(move || {
        let Ok(listener) = address().and_then(|addr| UnixListener::bind_addr(&addr)) else {
            return;
        };
        for stream in listener.incoming() {
            if tx.is_closed() {
                break;
            }
            let Ok(socket) = stream else { break };
            let _ = serve(socket, &tx);
        }
    });
    rx
}

pub(super) fn request() -> io::Result<()> {
    let mut socket = UnixStream::connect_addr(&address()?)?;
    authenticate(&socket)?;
    socket.set_read_timeout(Some(LIMIT + Duration::from_secs(1)))?;
    socket.write_all(b"SHOW\n")?;
    socket.shutdown(Shutdown::Write)?;
    let mut reply = [0; 2];
    socket.read_exact(&mut reply)?;
    if reply != *b"OK" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forwarding_rejects_text_and_expired_requests() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        for data in [b"SHOW\nresume".as_slice(), b"ALLOW", b"RUN\n"] {
            let (client, server) = UnixStream::pair().unwrap();
            (&client).write_all(data).unwrap();
            client.shutdown(Shutdown::Write).unwrap();
            assert!(serve(server, &tx).is_err());
            assert!(rx.try_recv().is_err());
        }
        let (answer, result) = mpsc::sync_channel(1);
        let stale = Request {
            created: Instant::now() - LIMIT,
            answer,
        };
        assert!(!stale.accept(true));
        assert_eq!(result.recv(), Ok(false));
    }
}
