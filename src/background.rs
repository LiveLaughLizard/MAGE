//! Background shell commands: `bash` with `run_in_background` starts a command and
//! returns at once; `bash_output` reads what it printed since the last look and
//! `kill_shell` stops it. Dev servers, watchers and long builds run this way.
//!
//! A foreground `bash` command still running at its timeout is adopted here too
//! ([`adopt`]) rather than killed: small models run servers in the foreground, kill
//! them at the timeout, and start them again, never seeing that they worked.
//!
//! Output goes to a log file in the data folder. Each command runs in its own process
//! group, recorded for crash cleanup like foreground commands, and is stopped when its
//! session's tab closes, when a headless run ends and when mage exits.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::time::{Instant as Deadline, sleep_until};

/// The most output one `bash_output` call returns (the middle is cut beyond this).
const MAX_READ: usize = 30_000;
/// The logs are ordinary files. Check for appended bytes without blocking the executor.
const OUTPUT_CHECK_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    Running,
    Exited(Option<i32>),
    Killed,
}

#[derive(Clone, Debug)]
pub struct Shell {
    pub id: String,
    pub session: String,
    pub command: String,
    pub log: PathBuf,
    pub pgid: Option<u32>,
    pub started: Instant,
    pub status: Status,
    /// Bytes of the log already returned by `bash_output`.
    read: u64,
    /// The model has been told it finished.
    reported: bool,
}

static SHELLS: Mutex<BTreeMap<String, Shell>> = Mutex::new(BTreeMap::new());
static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

fn shells() -> std::sync::MutexGuard<'static, BTreeMap<String, Shell>> {
    SHELLS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Starts `argv` in the background. Returns the shell id.
pub fn start(
    argv: &[String],
    command: &str,
    workdir: &std::path::Path,
    session: &str,
    path_env: std::ffi::OsString,
) -> anyhow::Result<String> {
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = format!("bg{n}");
    let dir = crate::config::data_dir().join("background");
    std::fs::create_dir_all(&dir)?;
    let log = dir.join(format!("{}-{id}.log", std::process::id()));
    let file = std::fs::File::create(&log)?;
    let err = file.try_clone()?;
    let mut cmd = crate::procs::tokio_command(&argv[0]);
    cmd.args(&argv[1..])
        .current_dir(workdir)
        .stdin(std::process::Stdio::null())
        .stdout(file)
        .stderr(err)
        .env("MAGE", "1")
        .env("PATH", path_env)
        .env("GIT_PAGER", "cat")
        .env("PAGER", "cat");
    crate::procs::own_group(&mut cmd);
    let mut child = cmd.spawn()?;
    let pgid = child.id();
    if let Some(pgid) = pgid {
        crate::recovery::track_group(pgid);
    }
    shells().insert(
        id.clone(),
        Shell {
            id: id.clone(),
            session: session.to_owned(),
            command: command.to_owned(),
            log,
            pgid,
            started: Instant::now(),
            status: Status::Running,
            read: 0,
            reported: false,
        },
    );
    let watch = id.clone();
    tokio::spawn(async move {
        let status = child.wait().await.ok().and_then(|s| s.code());
        if let Some(pgid) = pgid {
            crate::recovery::untrack_group(pgid);
        }
        if let Some(shell) = shells().get_mut(&watch)
            && shell.status == Status::Running
        {
            shell.status = Status::Exited(status);
        }
    });
    Ok(id)
}

/// Where a foreground command's output goes: memory while `bash` waits for it, then
/// its background log once [`adopt`]ed.
pub enum Sink {
    Memory(Vec<u8>),
    File(std::fs::File),
}

pub type SharedSink = std::sync::Arc<Mutex<Sink>>;

/// Copies `reader` into `sink` until it closes.
pub async fn pump(mut reader: impl tokio::io::AsyncRead + Unpin, sink: SharedSink) {
    use std::io::Write;
    use tokio::io::AsyncReadExt;
    let mut buf = [0u8; 8192];
    while let Ok(n) = reader.read(&mut buf).await {
        if n == 0 {
            break;
        }
        match &mut *sink.lock().unwrap_or_else(|e| e.into_inner()) {
            Sink::Memory(bytes) => bytes.extend_from_slice(&buf[..n]),
            Sink::File(file) => {
                let _ = file.write_all(&buf[..n]);
            }
        }
    }
}

/// What a sink holds in memory (empty once it writes to a file).
pub fn drain(sink: &SharedSink) -> Vec<u8> {
    match &mut *sink.lock().unwrap_or_else(|e| e.into_inner()) {
        Sink::Memory(bytes) => std::mem::take(bytes),
        Sink::File(_) => Vec::new(),
    }
}

/// Takes over a running foreground command: its output so far (`sinks`, stdout then
/// stderr) goes into a new log and the rest follows it there. Its process group must
/// already be tracked for crash cleanup; it's untracked when the command ends. Returns
/// the shell id and the output so far.
pub fn adopt(
    mut child: tokio::process::Child,
    sinks: &[&SharedSink],
    command: &str,
    session: &str,
) -> anyhow::Result<(String, String)> {
    use std::io::Write;
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = format!("bg{n}");
    let dir = crate::config::data_dir().join("background");
    std::fs::create_dir_all(&dir)?;
    let log = dir.join(format!("{}-{id}.log", std::process::id()));
    let mut file = std::fs::File::create(&log)?;
    let mut so_far = Vec::new();
    for sink in sinks {
        let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
        if let Sink::Memory(bytes) = &*guard {
            so_far.extend_from_slice(bytes);
        }
        *guard = Sink::File(file.try_clone()?);
    }
    file.write_all(&so_far)?;
    let pgid = child.id();
    shells().insert(
        id.clone(),
        Shell {
            id: id.clone(),
            session: session.to_owned(),
            command: command.to_owned(),
            log,
            pgid,
            started: Instant::now(),
            status: Status::Running,
            // The model gets this output with the bash result.
            read: so_far.len() as u64,
            reported: false,
        },
    );
    let watch = id.clone();
    tokio::spawn(async move {
        let status = child.wait().await.ok().and_then(|s| s.code());
        if let Some(pgid) = pgid {
            crate::recovery::untrack_group(pgid);
        }
        if let Some(shell) = shells().get_mut(&watch)
            && shell.status == Status::Running
        {
            shell.status = Status::Exited(status);
        }
    });
    Ok((id, String::from_utf8_lossy(&so_far).into_owned()))
}

fn describe(status: &Status) -> String {
    match status {
        Status::Running => "running".into(),
        Status::Exited(Some(code)) => format!("exited with code {code}"),
        Status::Exited(None) => "ended by a signal".into(),
        Status::Killed => "stopped".into(),
    }
}

/// New output since the last call (lines matching `filter`, when given). Wait at most
/// `wait` for visible output or a stopped shell. An immediate snapshot uses zero.
pub async fn output(
    id: &str,
    session: &str,
    filter: Option<&str>,
    wait: Duration,
) -> anyhow::Result<String> {
    let deadline = Deadline::now() + wait;
    let (log, from) = {
        let shells = shells();
        let shell = shells
            .get(id)
            .filter(|s| s.session == session)
            .ok_or_else(|| anyhow::anyhow!("no background shell '{id}' in this session"))?;
        (shell.log.clone(), shell.read)
    };
    let regex = filter
        .map(regex::Regex::new)
        .transpose()
        .map_err(|e| anyhow::anyhow!("filter isn't a valid regex: {e}"))?;
    let mut file = tokio::fs::File::open(log).await.ok();
    if let Some(open) = &mut file
        && from != 0
        && open.seek(std::io::SeekFrom::Start(from)).await.is_err()
    {
        file = None;
    }
    let mut bytes = Vec::new();
    let mut text = String::new();
    let status = loop {
        // Read the log after checking status, so a final snapshot can include output
        // written just before the shell exited.
        let status = shells()[id].status.clone();
        let before = bytes.len();
        if let Some(file) = &mut file
            && let Ok(metadata) = file.metadata().await
        {
            // Read only the bytes already present; a busy shell could keep
            // appending faster than a read to EOF can finish.
            let available = metadata.len().saturating_sub(from + before as u64);
            if available != 0 {
                let _ = file.take(available).read_to_end(&mut bytes).await;
            }
        }
        if bytes.len() != before {
            let raw = String::from_utf8_lossy(&bytes);
            text = match &regex {
                Some(regex) => raw
                    .lines()
                    .filter(|line| regex.is_match(line))
                    .collect::<Vec<_>>()
                    .join("\n"),
                None => raw.into_owned(),
            };
        }
        let now = Deadline::now();
        if !text.trim().is_empty() || status != Status::Running || now >= deadline {
            break status;
        }
        sleep_until((now + OUTPUT_CHECK_INTERVAL).min(deadline)).await;
    };
    if let Some(shell) = shells().get_mut(id) {
        // A concurrent read may already have consumed more of the log.
        shell.read = shell.read.max(from + bytes.len() as u64);
        if status != Status::Running {
            shell.reported = true;
        }
    }
    if text.len() > MAX_READ {
        text = crate::tools::truncate_middle(&text, MAX_READ);
    }
    let body = if text.trim().is_empty() {
        "(no new output)".to_owned()
    } else {
        text.trim_end().to_owned()
    };
    Ok(format!("{body}\n\n[{id}: {}]", describe(&status)))
}

/// Stops a background shell: SIGTERM, then SIGKILL a moment later.
pub fn kill(id: &str, session: &str) -> anyhow::Result<String> {
    let pgid = {
        let mut shells = shells();
        let shell = shells
            .get_mut(id)
            .filter(|s| s.session == session)
            .ok_or_else(|| anyhow::anyhow!("no background shell '{id}' in this session"))?;
        if shell.status != Status::Running {
            return Ok(format!("{id} already {}.", describe(&shell.status)));
        }
        shell.status = Status::Killed;
        shell.reported = true;
        shell.pgid
    };
    if let Some(pgid) = pgid {
        crate::procs::stop_tree(pgid, true);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(2));
            crate::procs::stop_tree(pgid, false);
        });
    }
    Ok(format!("Stopped {id}."))
}

/// Stops every background shell of a session (its tab closed or its run ended).
pub fn kill_session(session: &str) {
    let ids: Vec<String> = shells()
        .values()
        .filter(|s| s.session == session && s.status == Status::Running)
        .map(|s| s.id.clone())
        .collect();
    for id in ids {
        let _ = kill(&id, session);
    }
}

/// Stops every background shell (mage is exiting). Immediate SIGKILL: there's no
/// later moment to wait for.
pub fn kill_all() {
    for shell in shells().values_mut() {
        if shell.status == Status::Running {
            shell.status = Status::Killed;
            if let Some(pgid) = shell.pgid {
                crate::procs::stop_tree(pgid, false);
                crate::recovery::untrack_group(pgid);
            }
        }
    }
}

/// A session's background shells, newest first.
pub fn list(session: &str) -> Vec<Shell> {
    let mut list: Vec<Shell> = shells()
        .values()
        .filter(|s| s.session == session)
        .cloned()
        .collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.started));
    list
}

/// For the model before each turn: what's running and what finished unseen.
pub fn reminder(session: &str) -> Option<String> {
    let mut lines = Vec::new();
    for shell in shells().values_mut().filter(|s| s.session == session) {
        match shell.status {
            Status::Running => lines.push(format!(
                "- {} running for {}s: {}",
                shell.id,
                shell.started.elapsed().as_secs(),
                shell.command
            )),
            _ if !shell.reported => {
                shell.reported = true;
                lines.push(format!(
                    "- {} {} (read the rest with bash_output): {}",
                    shell.id,
                    describe(&shell.status),
                    shell.command
                ));
            }
            _ => {}
        }
    }
    (!lines.is_empty()).then(|| {
        format!(
            "<background_shells>\nBackground shell commands:\n{}\n</background_shells>",
            lines.join("\n")
        )
    })
}

/// Only what's new since the main agent last heard: shells that finished unseen. For
/// delivery between its model calls.
pub fn news(session: &str) -> Option<String> {
    let mut lines = Vec::new();
    for shell in shells().values_mut().filter(|s| s.session == session) {
        if shell.status != Status::Running && !shell.reported {
            shell.reported = true;
            lines.push(format!(
                "- {} {} (read its output with bash_output): {}",
                shell.id,
                describe(&shell.status),
                shell.command
            ));
        }
    }
    (!lines.is_empty()).then(|| {
        format!(
            "<background_shells>\nBackground commands that finished:\n{}\n</background_shells>",
            lines.join("\n")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn start_read_and_stop() {
        let argv: Vec<String> = ["bash", "-c", "echo one; echo two; sleep 30"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let id = start(&argv, "printer", &std::env::temp_dir(), "s-test", path).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let first = output(&id, "s-test", None, Duration::ZERO).await.unwrap();
        assert!(first.contains("one\ntwo"), "{first}");
        assert!(first.contains("running"));
        // Only new output the second time.
        assert!(
            output(&id, "s-test", None, Duration::ZERO)
                .await
                .unwrap()
                .starts_with("(no new output)")
        );
        // Other sessions can't see it.
        assert!(output(&id, "other", None, Duration::ZERO).await.is_err());
        assert!(reminder("s-test").unwrap().contains("running"));
        kill(&id, "s-test").unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(list("s-test")[0].status, Status::Killed);
    }

    #[tokio::test]
    async fn finished_shells_are_reported_once() {
        let argv: Vec<String> = ["bash", "-c", "echo done; exit 3"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let id = start(&argv, "quick", &std::env::temp_dir(), "s-done", path).unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let note = reminder("s-done").unwrap();
        assert!(note.contains("exited with code 3"), "{note}");
        assert!(reminder("s-done").is_none());
        assert!(
            output(&id, "s-done", Some("done"), Duration::ZERO)
                .await
                .unwrap()
                .contains("done")
        );
    }

    #[tokio::test]
    async fn wait_returns_matching_output_while_shell_is_running() {
        let argv = [
            "bash",
            "-c",
            "echo ignored; sleep 0.35; echo wanted; sleep 30",
        ]
        .map(String::from);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let session = "s-wait-filter";
        let id = start(&argv, "filtered", &std::env::temp_dir(), session, path).unwrap();
        let result = output(&id, session, Some("^wanted$"), Duration::from_secs(3)).await;
        let following = output(&id, session, None, Duration::ZERO).await;
        kill(&id, session).unwrap();
        assert_eq!(result.unwrap(), format!("wanted\n\n[{id}: running]"));
        assert!(
            following.unwrap().starts_with("(no new output)"),
            "The filtered read should consume all output up to its snapshot."
        );
    }

    #[tokio::test]
    async fn silent_running_shell_waits_until_deadline() {
        let argv = ["bash", "-c", "sleep 30"].map(String::from);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let session = "s-wait-deadline";
        let id = start(&argv, "silent", &std::env::temp_dir(), session, path).unwrap();
        let wait = Duration::from_millis(50);
        let start = Deadline::now();
        let result = output(&id, session, None, wait).await;
        kill(&id, session).unwrap();
        assert!(start.elapsed() >= wait);
        assert_eq!(
            result.unwrap(),
            format!("(no new output)\n\n[{id}: running]")
        );
    }

    #[tokio::test]
    async fn wait_returns_on_exit_even_without_matching_output() {
        let argv = ["bash", "-c", "sleep 0.35; echo ignored; exit 7"].map(String::from);
        let path = std::env::var_os("PATH").unwrap_or_default();
        let session = "s-wait-exit";
        let id = start(&argv, "exit", &std::env::temp_dir(), session, path).unwrap();
        let result = tokio::time::timeout(
            Duration::from_secs(4),
            output(&id, session, Some("^wanted$"), Duration::from_secs(30)),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(
            result,
            format!("(no new output)\n\n[{id}: exited with code 7]")
        );
    }
}
