//! Crash recovery: turns that were running when mage stopped.
//!
//! While a turn runs, `running:<session>` holds the project and the mage running it;
//! the starting snapshot is kept under `turn-before:<session>`. Both are cleared when
//! the turn ends, so anything left at startup whose mage is gone is a turn that never
//! finished. A turn another mage window is still running is left alone.

use crate::session::Session;

pub fn mark_running(session: &str, project: &str) {
    crate::store::get().set_kv(
        &format!("running:{session}"),
        format!("{project}\n{}", this_process()),
    );
}

pub fn clear(session: &str) {
    let store = crate::store::get();
    store.set_kv(&format!("running:{session}"), String::new());
    store.set_kv(&format!("turn-before:{session}"), String::new());
}

/// Sessions in this project whose last turn never finished, newest first.
pub fn interrupted(project: &str) -> Vec<String> {
    let mut ids: Vec<String> = crate::store::get()
        .kv_prefix("running:")
        .into_iter()
        .filter(|(_, value)| left_unfinished(value, project))
        .map(|(key, _)| key.trim_start_matches("running:").to_owned())
        .collect();
    ids.sort_by(|a, b| b.cmp(a));
    ids
}

/// Whether a `running:` entry is a turn in `project` whose mage has gone.
fn left_unfinished(value: &str, project: &str) -> bool {
    let (recorded, owner) = value.split_once('\n').unwrap_or((value, ""));
    recorded == project && !still_running(owner)
}

/// This process, as recorded with a running turn: its pid and (on Linux and Windows)
/// when it started.
fn this_process() -> String {
    let pid = std::process::id();
    #[cfg(target_os = "linux")]
    if let Some(started) = start_time(pid) {
        return format!("{pid} {started}");
    }
    #[cfg(windows)]
    if let Some(started) = windows_started(pid) {
        return format!("{pid} {started}");
    }
    pid.to_string()
}

/// When a Windows process started (its creation time, in 100 ns ticks), while it still
/// runs: `None` once it has exited, or when there's no such process.
#[cfg(windows)]
fn windows_started(pid: u32) -> Option<String> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: the handle is checked before use and closed after; the out-parameters
    // are plain locals.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut code = 0u32;
        let running = GetExitCodeProcess(process, &mut code) != 0 && code == STILL_ACTIVE as u32;
        let mut created = FILETIME::default();
        let (mut exited, mut kernel, mut user) = (created, created, created);
        let timed =
            GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user) != 0;
        CloseHandle(process);
        (running && timed).then(|| {
            ((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
                .to_string()
        })
    }
}

/// Whether the mage recorded as `owner` (from [`this_process`]) still runs. Entries
/// from before owners were recorded (empty) count as not running.
fn still_running(owner: &str) -> bool {
    let mut parts = owner.split_whitespace();
    let Some(Ok(pid)) = parts.next().map(str::parse::<u32>) else {
        return false;
    };
    #[cfg(target_os = "linux")]
    {
        // The same pid, started at the same moment: not a reused pid.
        match parts.next() {
            Some(started) => start_time(pid).as_deref() == Some(started),
            None => std::path::Path::new(&format!("/proc/{pid}")).exists(),
        }
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = parts;
        unsafe { libc::kill(pid as i32, 0) == 0 }
    }
    #[cfg(windows)]
    {
        // Running, and (when recorded) started at the same moment: not a reused pid.
        let started = windows_started(pid);
        match parts.next() {
            Some(recorded) => started.as_deref() == Some(recorded),
            None => started.is_some(),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (parts, pid);
        false
    }
}

/// Repairs an interrupted session so it can be used again, with an undo record for
/// what the unfinished turn changed.
pub fn repair(id: &str, cwd: &std::path::Path) -> anyhow::Result<Session> {
    let mut session = Session::load(id)?;
    let changes = crate::store::get()
        .kv(&format!("turn-before:{id}"))
        .filter(|tree| !tree.is_empty())
        .and_then(|before| {
            let snapshots =
                crate::checkpoint::Snapshots::open(&crate::context::project_root(cwd), id)?;
            let after = snapshots.snapshot().ok()?;
            let files = snapshots.changes(&before, &after).ok()?;
            Some((before, after, files))
        });
    session.repair_interrupted(changes);
    session.save()?;
    clear(id);
    tracing::info!(session = id, "repaired an interrupted turn");
    Ok(session)
}

/// When a process started, in clock ticks since boot (field 22 of /proc/<pid>/stat), so
/// a reused pid isn't mistaken for the one recorded.
#[cfg(target_os = "linux")]
fn start_time(pid: u32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The command name (field 2) can hold spaces; fields after it follow the last ')'.
    let rest = &stat[stat.rfind(')')? + 2..];
    rest.split_whitespace().nth(19).map(str::to_owned)
}

/// Records a running shell command's process group, so that if mage is killed before
/// the command ends, the next start can stop what it left running.
pub fn track_group(pgid: u32) {
    #[cfg(target_os = "linux")]
    if let Some(started) = start_time(pgid) {
        crate::store::get().set_kv(
            &format!("pgroup:{pgid}"),
            format!("{} {started}", std::process::id()),
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = pgid;
}

pub fn untrack_group(pgid: u32) {
    crate::store::get().set_kv(&format!("pgroup:{pgid}"), String::new());
}

/// Stops process groups left by a mage that no longer runs. Returns how many.
#[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
pub fn reap_orphans() -> usize {
    let mut reaped = 0;
    #[cfg(target_os = "linux")]
    for (key, value) in crate::store::get().kv_prefix("pgroup:") {
        let Some((owner, started)) = value.split_once(' ') else {
            continue;
        };
        let (Ok(pgid), Ok(owner)) = (
            key.trim_start_matches("pgroup:").parse::<u32>(),
            owner.parse::<i32>(),
        ) else {
            continue;
        };
        // Its mage is still running (this one or another window): leave it alone.
        if unsafe { libc::kill(owner, 0) } == 0 {
            continue;
        }
        if start_time(pgid).as_deref() == Some(started) {
            unsafe {
                libc::killpg(pgid as i32, libc::SIGKILL);
            }
            reaped += 1;
            tracing::info!(
                pgid,
                "stopped a shell command left by a mage that was killed"
            );
        }
        untrack_group(pgid);
    }
    reaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_another_window_is_running_is_not_interrupted() {
        let running = format!("proj\n{}", this_process());
        assert!(!left_unfinished(&running, "proj"), "this process is alive");
        // Gone: a pid that can't exist, or one reused by a later process.
        assert!(left_unfinished("proj\n4000000000 1", "proj"));
        #[cfg(any(target_os = "linux", windows))]
        assert!(left_unfinished(
            &format!("proj\n{} 1", std::process::id()),
            "proj"
        ));
        // Recorded before owners were: treated as interrupted, as it always was.
        assert!(left_unfinished("proj", "proj"));
        // Another project's turn isn't this one's to repair.
        assert!(!left_unfinished("other\n4000000000 1", "proj"));
    }
}
