//! Foreground Linux text follow-ups. The owner holds the Assist lease and
//! lifetime throughout `serve`. Only the socket name lives outside RAM.

use super::{Duration, Instant, Planner};
use crate::assist::check;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

const FAILED: &str = "Text follow-up unavailable, declined or interrupted.";
const IO_TIMEOUT: Duration = Duration::from_secs(2);
const WAIT: Duration = Duration::from_secs(90);

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Request {
    prompt: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    answer: Option<String>,
}

fn printable(prompt: &str) -> bool {
    prompt.len() <= 512
        && !prompt.trim().is_empty()
        && prompt.bytes().all(|b| (b' '..=b'~').contains(&b))
}

fn uid() -> libc::uid_t {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

pub(in crate::assist) fn authenticate(stream: &UnixStream) -> io::Result<()> {
    let mut peer = std::mem::MaybeUninit::<libc::ucred>::uninit();
    let mut len = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: The socket is live and the output buffer has the supplied size.
    // Only read the credentials after a successful full-length result.
    unsafe {
        if libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            peer.as_mut_ptr().cast(),
            &mut len,
        ) != 0
            || len as usize != size_of::<libc::ucred>()
            || peer.assume_init().uid != uid()
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    stream.set_write_timeout(Some(IO_TIMEOUT))
}

// Pin the private directory, including for cleanup, and keep sockaddr_un
// short even when MAGE_DATA_DIR is deeply nested.
struct Address {
    _root: File,
    path: PathBuf,
}

impl Address {
    fn new(root: &Path, label: &str) -> io::Result<Self> {
        if label.is_empty()
            || label.len() > 32
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !root.is_absolute()
            || root.canonicalize()? != root
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let dir = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(root)?;
        let meta = dir.metadata()?;
        if meta.uid() != uid() || meta.mode() & 0o077 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let path = format!("/proc/self/fd/{}/text-{label}.sock", dir.as_raw_fd());
        Ok(Self {
            _root: dir,
            path: path.into(),
        })
    }

    fn socket(&self) -> io::Result<fs::Metadata> {
        let meta = fs::symlink_metadata(&self.path)?;
        if !meta.file_type().is_socket() || meta.uid() != uid() || meta.nlink() != 1 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(meta)
    }

    fn connect(&self) -> io::Result<UnixStream> {
        let before = self.socket()?;
        if before.mode() & 0o7777 != 0o600 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let stream = UnixStream::connect(&self.path)?;
        authenticate(&stream)?;
        if self.socket()?.ino() != before.ino() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        Ok(stream)
    }

    fn bind(self) -> io::Result<Server> {
        // The exclusive Assist lease rules out a live owner. Never adopt
        // the previous listener or remove anything except an owned socket.
        match self.socket() {
            Ok(_) => fs::remove_file(&self.path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        let listener = UnixListener::bind(&self.path)?;
        let inode = self.socket()?.ino();
        let server = Server {
            address: self,
            inode,
            listener,
        };
        let socket = File::options()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(&server.address.path)?;
        let meta = socket.metadata()?;
        if !meta.file_type().is_socket() || meta.ino() != inode {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        fs::set_permissions(
            format!("/proc/self/fd/{}", socket.as_raw_fd()),
            fs::Permissions::from_mode(0o600),
        )?;
        server.listener.set_nonblocking(true)?;
        Ok(server)
    }
}

struct Server {
    address: Address,
    inode: u64,
    listener: UnixListener,
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.address.socket().is_ok_and(|m| m.ino() == self.inode) {
            let _ = fs::remove_file(&self.address.path);
        }
    }
}

fn send(mut stream: &UnixStream, value: impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)
}

fn receive<T: serde::de::DeserializeOwned>(
    mut stream: &UnixStream,
    deadline: Instant,
    limit: usize,
) -> io::Result<T> {
    let mut bytes = Vec::new();
    let mut buf = [0; 2048];
    while bytes.len() < limit && Instant::now() < deadline {
        stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now())))?;
        let n = stream.read(&mut buf)?;
        if n == 0 || bytes.len() + n > limit {
            break;
        }
        bytes.extend_from_slice(&buf[..n]);
        if buf[..n].contains(&b'\n') {
            if bytes.last() == Some(&b'\n') {
                return Ok(serde_json::from_slice(&bytes)?);
            }
            break;
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

// A client waits silently for one reply. EOF, an error or more input
// invalidates the review rather than authorizing another request.
fn waiting(stream: &UnixStream) -> bool {
    let mut fd = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLIN | libc::POLLRDHUP,
        revents: 0,
    };
    // SAFETY: fd is one initialized pollfd with a live file descriptor.
    unsafe { libc::poll(&mut fd, 1, 0) == 0 }
}

fn exchange(
    stream: &UnixStream,
    planner: &mut Planner,
    approve: &mut impl FnMut(&str, &str) -> bool,
) -> Option<String> {
    let Request { prompt } = receive(stream, Instant::now() + IO_TIMEOUT, 2048).ok()?;
    let live = || waiting(stream) && check().is_ok() && Instant::now() < planner.deadline;
    if !printable(&prompt) || !live() || !approve(&planner.origin(), &prompt) || !live() {
        return None;
    }
    let answer = planner.follow_up(&prompt).ok()?;
    (waiting(stream) && check().is_ok() && Instant::now() < planner.deadline).then_some(answer)
}

pub(in crate::assist) fn serve(
    root: &Path,
    label: &str,
    mut planner: Planner,
    mut approve: impl FnMut(&str, &str) -> bool,
) -> Result<(), String> {
    let server = Address::new(root, label)
        .and_then(Address::bind)
        .map_err(|_| FAILED)?;
    while planner.text_active() {
        check().map_err(|_| FAILED)?;
        let stream = match server.listener.accept() {
            Ok((stream, _)) => stream,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(_) => return Err(FAILED.into()),
        };
        authenticate(&stream).map_err(|_| FAILED)?;
        let answer = exchange(&stream, &mut planner, &mut approve);
        let failed = answer.is_none();
        send(&stream, Reply { answer }).map_err(|_| FAILED)?;
        if failed {
            return Err(FAILED.into());
        }
    }
    Ok(())
}

pub(in crate::assist) fn request(root: &Path, label: &str, prompt: &str) -> Result<String, String> {
    if !printable(prompt) {
        return Err(FAILED.into());
    }
    let stream = Address::new(root, label)
        .and_then(|a| a.connect())
        .map_err(|_| FAILED)?;
    send(
        &stream,
        Request {
            prompt: prompt.into(),
        },
    )
    .map_err(|_| FAILED)?;
    let reply: Reply =
        receive(&stream, Instant::now() + WAIT, 6 * super::MAX_REPLY + 512).map_err(|_| FAILED)?;
    reply.answer.ok_or_else(|| FAILED.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{DirBuilderExt, symlink};

    #[test]
    fn only_private_owned_socket_names_are_recovered() {
        let root = std::env::temp_dir()
            .canonicalize()
            .unwrap()
            .join(format!("mage-text-{}", uuid::Uuid::new_v4()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        for label in ["", "..", "a/b", "two words", &"a".repeat(33)] {
            assert!(Address::new(&root, label).is_err());
        }
        let address = || Address::new(&root, "my-1_label").unwrap();
        let path = root.join("text-my-1_label.sock");
        symlink("other", &path).unwrap();
        assert!(address().bind().is_err());
        assert!(path.is_symlink());
        fs::remove_file(&path).unwrap();
        drop(UnixListener::bind(&address().path).unwrap());
        let server = address().bind().unwrap();
        assert_eq!(server.address.socket().unwrap().mode() & 0o777, 0o600);
        let client = address().connect().unwrap();
        let (peer, _) = server.listener.accept().unwrap();
        authenticate(&peer).unwrap();
        assert!(waiting(&peer));
        drop(client);
        assert!(!waiting(&peer));
        drop(server);
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn hidden_input_extra_fields_and_oversized_frames_never_reach_review() {
        for prompt in [
            "",
            " ",
            "\n",
            "a\tb",
            "a\u{202e}b",
            "\x1b",
            &"a".repeat(513),
        ] {
            assert!(!printable(prompt));
        }
        assert!(printable(&"a".repeat(512)));
        let (mut client, peer) = UnixStream::pair().unwrap();
        for bytes in [
            "{\"prompt\":\"ok\",\"approve\":true}\n",
            "{\"prompt\":\"ok\"}\n{}\n",
            &"x".repeat(2049),
        ] {
            client.write_all(bytes.as_bytes()).unwrap();
            assert!(receive::<Request>(&peer, Instant::now() + IO_TIMEOUT, 2048).is_err());
        }
    }

    #[test]
    fn disconnected_client_cannot_consume_a_turn() {
        let mut planner = Planner::new("http://127.0.0.1", "vision".into(), None, 10).unwrap();
        let (client, peer) = UnixStream::pair().unwrap();
        send(
            &client,
            Request {
                prompt: "text".into(),
            },
        )
        .unwrap();
        drop(client);
        let turns = planner.turns;
        assert!(exchange(&peer, &mut planner, &mut |_, _| panic!()).is_none());
        assert_eq!(planner.turns, turns);
    }
}
