//! One unpredictable, empty directory per leased request. Stop can only revoke
//! that generation. It cannot authorize input or signal a reused process ID.
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[cfg(target_os = "linux")]
mod logind;

struct Generation {
    path: PathBuf,
    suspend_offset: i128,
    #[cfg(target_os = "linux")]
    seat: Option<logind::Watch>,
}

static CURRENT: Mutex<Option<Generation>> = Mutex::new(None);
pub(super) struct Lifetime;

pub(super) fn pause(root: &Path) -> Result<(), String> {
    super::ensure_root(root)?;
    fs::create_dir_all(root.join("paused")).map_err(|_| "Cannot pause Assist.".into())
}

pub(super) fn resume(root: &Path) -> Result<(), String> {
    // A paused owner must exit before its cancellation can be cleared.
    let _lease = super::lease(root)?;
    let marker = root.join("paused");
    if marker
        .try_exists()
        .map_err(|_| "Cannot read pause state.")?
    {
        fs::write(root.join("epoch"), uuid::Uuid::new_v4().as_bytes())
            .map_err(|_| "Cannot reset Assist state.")?;
        fs::remove_dir(marker).map_err(|_| "Cannot resume Assist.")?;
    }
    Ok(())
}

pub(super) fn epoch(root: &Path) -> Result<Option<uuid::Uuid>, String> {
    if root.join("paused").try_exists().unwrap_or(true) {
        return Err("Assist is paused. Use resume to start fresh.".into());
    }
    match fs::read(root.join("epoch")) {
        Ok(bytes) => uuid::Uuid::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "Invalid Assist epoch.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Cannot read Assist epoch.".into()),
    }
}

// Instant excludes system suspend on Linux. Compare the two kernel clocks
// instead of trusting wall time or allowing a pre-sleep review to resume.
#[cfg(target_os = "linux")]
fn offset() -> Result<i128, String> {
    fn nanos(clock: libc::clockid_t) -> Result<i128, String> {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: ts is writable for the duration of the syscall.
        if unsafe { libc::clock_gettime(clock, &mut ts) } != 0 {
            return Err("Could not check for suspension.".into());
        }
        Ok(i128::from(ts.tv_sec) * 1_000_000_000 + i128::from(ts.tv_nsec))
    }
    Ok(nanos(libc::CLOCK_BOOTTIME)? - nanos(libc::CLOCK_MONOTONIC)?)
}

#[cfg(not(target_os = "linux"))]
fn offset() -> Result<i128, String> {
    Ok(0)
}

fn markers(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut paths = vec![];
    for entry in fs::read_dir(root).map_err(|_| "No active Assist request.")? {
        let entry = entry.map_err(|_| "Could not inspect Assist requests.")?;
        let name = entry.file_name();
        if name
            .to_str()
            .and_then(|s| s.strip_prefix(".running-"))
            .is_some_and(|s| uuid::Uuid::try_parse(s).is_ok())
            && entry.file_type().is_ok_and(|t| t.is_dir())
        {
            paths.push(entry.path());
        }
    }
    Ok(paths)
}

impl Generation {
    // Called only while holding the process-independent lease.
    fn new(root: &Path) -> Result<Self, String> {
        for old in markers(root)? {
            if let Err(e) = fs::remove_dir(old)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err("Could not recover the interrupted Assist request.".into());
            }
        }
        let suspend_offset = offset()?;
        #[cfg(target_os = "linux")]
        let seat = match std::env::var_os("MAGE_ASSIST_REQUIRE_LOGIND") {
            None => None,
            Some(value) if value == "1" => Some(logind::Watch::start()?),
            Some(_) => return Err("Set MAGE_ASSIST_REQUIRE_LOGIND to 1 or unset it.".into()),
        };
        let path = root.join(format!(".running-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&path).map_err(|_| "Could not register the Assist request.")?;
        Ok(Self {
            path,
            suspend_offset,
            #[cfg(target_os = "linux")]
            seat,
        })
    }

    fn revoked(&self, current: Result<i128, String>) -> bool {
        #[cfg(target_os = "linux")]
        if self.seat.as_ref().is_some_and(logind::Watch::revoked) {
            return true;
        }
        !current.is_ok_and(|now| now.abs_diff(self.suspend_offset) < 10_000_000)
            || self
                .path
                .with_file_name("paused")
                .try_exists()
                .unwrap_or(true)
            || !self.path.symlink_metadata().is_ok_and(|m| m.is_dir())
    }
}

impl Drop for Generation {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.path);
    }
}

impl Lifetime {
    pub(super) fn begin(root: &Path) -> Result<Self, String> {
        *CURRENT.lock().unwrap() = Some(Generation::new(root)?);
        Ok(Self)
    }
}

impl Drop for Lifetime {
    fn drop(&mut self) {
        *CURRENT.lock().unwrap() = None;
    }
}

pub(super) fn interrupted() -> bool {
    CURRENT
        .lock()
        .unwrap()
        .as_ref()
        .is_some_and(|g| g.revoked(offset()))
}

pub(super) fn interrupt(root: &Path) -> Result<(), String> {
    if super::lease(root).is_ok() {
        return Err("No active Assist request.".into());
    }
    let paths = markers(root)?;
    let [active] = paths.as_slice() else {
        return Err("No unique active Assist request.".into());
    };
    fs::remove_dir(active).map_err(|_| "Could not stop that Assist request.".into())
}

#[test]
fn pause_invalidates_review_and_rotates_session_only_after_release() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let lock = super::lease(&root).unwrap();
    let task = Generation::new(&root).unwrap();
    assert_eq!(epoch(&root).unwrap(), None);
    pause(&root).unwrap();
    assert!(task.revoked(offset()));
    assert!(resume(&root).is_err());
    assert!(epoch(&root).is_err());
    drop(task);
    drop(lock);
    resume(&root).unwrap();
    let first = epoch(&root).unwrap().unwrap();
    pause(&root).unwrap();
    resume(&root).unwrap();
    assert_ne!(first, epoch(&root).unwrap().unwrap());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_stop_and_sleep_cannot_authorize_or_cancel_the_next_task() {
    let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let lock = super::lease(&root).unwrap();
    let old = Generation::new(&root).unwrap();
    assert!(!old.revoked(offset()));
    assert!(old.revoked(Ok(old.suspend_offset + 1_000_000_000)));
    assert!(old.revoked(Err("clock unavailable".into())));
    let next = Generation::new(&root).unwrap();
    assert!(old.revoked(offset()));
    drop(old);
    assert!(!next.revoked(offset()));
    interrupt(&root).unwrap();
    assert!(next.revoked(offset()));
    drop(lock);
    assert!(interrupt(&root).is_err());
    fs::remove_dir_all(root).unwrap();
}
