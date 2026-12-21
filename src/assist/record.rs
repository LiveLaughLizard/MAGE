//! Silent local clips. The caller obtains consent and checks the target on every capture.

use image::RgbaImage;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_SIDE: u64 = 960;
const PERIOD: Duration = Duration::from_millis(250);

#[cfg(feature = "assist-webm")]
mod mux;
#[cfg(target_os = "linux")]
pub(super) mod stream;

fn check_cancelled() -> Result<(), String> {
    if super::cancelled() {
        Err("Recording cancelled.".into())
    } else {
        Ok(())
    }
}

pub fn record(
    root: &Path,
    seconds: u8,
    mut capture: impl FnMut() -> Result<RgbaImage, String>,
) -> Result<String, String> {
    write_clip(root, seconds, "gif", |out, duration| {
        encode(out, duration, &mut capture)
    })
}

#[cfg(feature = "assist-webm")]
pub(super) fn webm(
    root: &Path,
    seconds: u8,
    capture: impl FnMut() -> Result<RgbaImage, String>,
) -> Result<String, String> {
    write_clip(root, seconds, "webm", |out, duration| {
        mux::encode(out, duration, capture)
    })
}

#[cfg(not(feature = "assist-webm"))]
pub(super) fn webm(
    _: &Path,
    _: u8,
    _: impl FnMut() -> Result<RgbaImage, String>,
) -> Result<String, String> {
    Err("WebM recording requires the assist-webm build feature.".into())
}

fn write_clip(
    root: &Path,
    seconds: u8,
    extension: &str,
    encode_clip: impl FnOnce(&mut File, Duration) -> Result<(), String>,
) -> Result<String, String> {
    if !(1..=15).contains(&seconds) {
        return Err("Record for 1–15 seconds.".into());
    }
    check_cancelled()?;
    let dir = root.join("recordings");
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(&dir).map_err(save_error)?;
    let path = dir.join(format!("{}.{extension}", uuid::Uuid::new_v4()));
    save(&path, |out| {
        encode_clip(out, Duration::from_secs(seconds.into()))
    })?;
    Ok(path.display().to_string())
}

fn save_error(e: io::Error) -> String {
    format!("Cannot save recording: {e}")
}

#[cfg(unix)]
struct DirectoryLock(File);

#[cfg(unix)]
impl Drop for DirectoryLock {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // A concurrent fork can keep a duplicate open until exec. Unlock now.
        // SAFETY: The directory remains open until Drop returns.
        unsafe { libc::flock(self.0.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(unix)]
fn lock_directory(dir: &Path) -> io::Result<DirectoryLock> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let directory = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)?;
    let metadata = directory.metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::Error::other("The recordings directory is not private."));
    }
    // Hold the lock through publication so recovery never unlinks a live recording.
    // SAFETY: The directory descriptor stays open for the lifetime of the lock.
    if unsafe { libc::flock(directory.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(DirectoryLock(directory))
}

#[cfg(unix)]
fn partial_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|s| s.to_str())
        .and_then(|s| s.strip_suffix(".part"))
        .and_then(|s| s.split_once('.'))
        .is_some_and(|(clip, nonce)| {
            [clip, nonce].iter().all(|s| {
                uuid::Uuid::parse_str(s)
                    .is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == *s)
            })
        })
}

#[cfg(unix)]
fn prepare_directory(dir: &Path) -> io::Result<DirectoryLock> {
    use std::os::fd::AsRawFd;

    let directory = lock_directory(dir)?;
    // A killed process cannot run Drop. Reclaim its space before checking capacity.
    for entry in dir.read_dir()? {
        let entry = entry?;
        if partial_name(&entry.path()) && entry.file_type()?.is_file() {
            fs::remove_file(entry.path())?;
        }
    }
    let mut space = std::mem::MaybeUninit::uninit();
    // SAFETY: The descriptor stays open and fstatvfs initializes the buffer on success.
    let space = unsafe {
        if libc::fstatvfs(directory.0.as_raw_fd(), space.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        space.assume_init()
    };
    if u128::from(space.f_bavail) * u128::from(space.f_frsize) < MAX_BYTES as u128 {
        return Err(io::Error::other("Not enough space for a recording."));
    }
    Ok(directory)
}

#[cfg(not(unix))]
fn prepare_directory(_: &Path) -> io::Result<File> {
    Err(io::Error::other(
        "Private recording is unavailable on this platform.",
    ))
}

#[cfg(unix)]
pub(super) fn status(root: &Path) -> &'static str {
    let dir = root.join("recordings");
    match lock_directory(&dir) {
        Ok(_) => "idle",
        Err(e) if e.kind() == io::ErrorKind::NotFound => "idle",
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
            // Only the writer creates a .part file under this lock. Never
            // expose the file name, inspect frames or run crash recovery here.
            match dir.read_dir() {
                Ok(mut files) => {
                    if files.any(|entry| entry.is_ok_and(|e| partial_name(&e.path()))) {
                        "recording"
                    } else {
                        "busy"
                    }
                }
                Err(_) => "unknown",
            }
        }
        Err(_) => "unknown",
    }
}

#[cfg(unix)]
pub(super) fn manage(
    root: &Path,
    delete: Option<&str>,
    review: impl Fn(String) -> bool,
) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;

    let dir = root.join("recordings");
    if delete.is_none() && matches!(dir.try_exists(), Ok(false)) {
        return Ok("No recordings.".into());
    }
    let _lock = lock_directory(&dir).map_err(|_| "Cannot access private recordings.")?;
    let canonical = |id: &str| {
        uuid::Uuid::parse_str(id).is_ok_and(|u| u.get_version_num() == 4 && u.to_string() == id)
    };
    let private = |path: &Path| {
        let m = path
            .symlink_metadata()
            .map_err(|_| "Recording not found.")?;
        // SAFETY: geteuid has no preconditions.
        if !m.is_file() || m.uid() != unsafe { libc::geteuid() } || m.mode() & 0o077 != 0 {
            return Err("Not a private recording.");
        }
        Ok(m)
    };
    if let Some(id) = delete {
        if !canonical(id.strip_suffix(".webm").unwrap_or(id)) {
            return Err("Use a recording ID from list recordings.".into());
        }
        let path = if id.ends_with(".webm") {
            dir.join(id)
        } else {
            dir.join(format!("{id}.gif"))
        };
        let before = private(&path)?;
        if !review(format!(
            "Permanently delete recording {id} ({} bytes)?",
            before.len()
        )) {
            return Err("Deletion declined.".into());
        }
        let after = private(&path)?;
        let identity = |m: &fs::Metadata| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
        if identity(&before) != identity(&after) {
            return Err("Recording changed during review.".into());
        }
        super::check()?;
        fs::remove_file(path).map_err(|_| "Cannot remove recording.")?;
        return Ok(format!("Deleted recording {id}."));
    }
    let mut lines = Vec::new();
    for entry in dir.read_dir().map_err(|_| "Cannot list recordings.")? {
        let entry = entry.map_err(|_| "Cannot read recording entry.")?;
        if let Some(id) = entry.file_name().to_str().and_then(|s| {
            s.strip_suffix(".gif")
                .filter(|stem| canonical(stem))
                .or_else(|| {
                    s.strip_suffix(".webm")
                        .filter(|stem| canonical(stem))
                        .map(|_| s)
                })
        }) && let Ok(meta) = private(&entry.path())
        {
            lines.push(format!("{id} · {} bytes", meta.len()));
        }
    }
    lines.sort_unstable();
    if lines.is_empty() {
        return Ok("No recordings.".into());
    }
    Ok(lines.join("\n"))
}

struct Partial<'a>(&'a Path);

impl Drop for Partial<'_> {
    fn drop(&mut self) {
        // If removal fails, the next recording retries under the directory lock.
        let _ = fs::remove_file(self.0);
    }
}

fn save(path: &Path, write: impl FnOnce(&mut File) -> Result<(), String>) -> Result<(), String> {
    let _directory = prepare_directory(path.parent().unwrap()).map_err(save_error)?;
    let tmp = path.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let mut options = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(save_error)?;
    let _partial = Partial(&tmp);
    write(&mut file)?;
    check_cancelled()?;
    file.sync_all().map_err(save_error)?;
    drop(file);
    // Linking publishes only a complete file and fails if the destination already exists.
    check_cancelled()?;
    fs::hard_link(&tmp, path).map_err(save_error)
}

struct Limited<W> {
    writer: W,
    remaining: usize,
}

impl<W: Write> Write for Limited<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(io::Error::other("Recording exceeds the size limit."));
        }
        let n = self.writer.write(bytes)?;
        self.remaining -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

fn gif_error(e: gif::EncodingError) -> String {
    format!("Cannot encode recording: {e}")
}

fn gif_encoder<W: Write>(out: W, size: (u32, u32)) -> Result<gif::Encoder<Limited<W>>, String> {
    // Use one RGB332 palette for all frames so quantization needs no training or frame queue.
    let palette: Vec<u8> = (0..256u16)
        .flat_map(|i| [(i >> 5) * 255 / 7, ((i >> 2) & 7) * 255 / 7, (i & 3) * 85])
        .map(|v| v as u8)
        .collect();
    let (w, h) = (u64::from(size.0), u64::from(size.1));
    if w == 0 || h == 0 {
        return Err("Cannot record an empty display.".into());
    }
    let scale = w.max(h).max(MAX_SIDE);
    let width = (w * MAX_SIDE / scale).max(1) as u16;
    let height = (h * MAX_SIDE / scale).max(1) as u16;
    let writer = Limited {
        writer: out,
        remaining: MAX_BYTES,
    };
    gif::Encoder::new(writer, width, height, &palette).map_err(gif_error)
}

fn indexed(image: RgbaImage) -> gif::Frame<'static> {
    let (w, h) = (u64::from(image.width()), u64::from(image.height()));
    let scale = w.max(h).max(MAX_SIDE);
    let width = (w * MAX_SIDE / scale).max(1) as u16;
    let height = (h * MAX_SIDE / scale).max(1) as u16;
    let mut pixels = Vec::with_capacity(width as usize * height as usize);
    for y in 0..u64::from(height) {
        let sy = (y * h / u64::from(height)) as u32;
        for x in 0..u64::from(width) {
            let sx = (x * w / u64::from(width)) as u32;
            let [r, g, b, _] = image.get_pixel(sx, sy).0;
            pixels.push((r & 0xe0) | ((g >> 3) & 0x1c) | (b >> 6));
        }
    }
    gif::Frame::from_indexed_pixels(width, height, pixels, None)
}

fn encode(
    out: &mut File,
    duration: Duration,
    capture: &mut impl FnMut() -> Result<RgbaImage, String>,
) -> Result<(), String> {
    check_cancelled()?;
    let start = Instant::now();
    let mut image = capture()?;
    let size = image.dimensions();
    let mut encoder = gif_encoder(BufWriter::new(out), size)?;
    let mut next = Duration::ZERO;
    loop {
        check_cancelled()?;
        if image.dimensions() != size {
            return Err("The display size changed during recording.".into());
        }
        let mut frame = indexed(image);
        let previous = next;
        next += PERIOD;
        while next < duration && next <= start.elapsed() {
            next += PERIOD;
        }
        frame.delay = ((next - previous).as_millis() / 10) as u16;
        encoder.write_frame(&frame).map_err(gif_error)?;
        while let Some(left) = next.checked_sub(start.elapsed()) {
            check_cancelled()?;
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
        check_cancelled()?;
        if start.elapsed() >= duration {
            break;
        }
        image = capture()?;
    }
    encoder
        .into_inner()
        .map_err(gif_error)?
        .flush()
        .map_err(save_error)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn root() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("mage-record-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn management_rechecks_private_ids_and_reviewed_files() {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, symlink};
        let root = root();
        let dir = root.join("recordings");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let path = dir.join(format!("{id}.gif"));
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        let link = uuid::Uuid::new_v4().to_string();
        symlink(&path, dir.join(format!("{link}.gif"))).unwrap();
        assert_eq!(
            manage(&root, None, |_| panic!()).unwrap(),
            format!("{id} · 0 bytes")
        );
        for invalid in ["../escape", &link] {
            assert!(manage(&root, Some(invalid), |_| panic!()).is_err());
        }
        assert!(manage(&root, Some(&id), |_| false).is_err());
        assert!(
            manage(&root, Some(&id), |_| {
                fs::write(&path, b"changed").unwrap();
                true
            })
            .is_err()
        );
        assert!(path.exists());
        manage(&root, Some(&id), |_| true).unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_invalid_duration_before_capture() {
        let root = root();
        for seconds in [0, 16] {
            assert!(record(&root, seconds, || panic!()).is_err());
        }
        assert!(!root.exists());
    }

    #[test]
    fn recovers_after_process_exit_without_removing_other_files() {
        const CHILD: &str = "MAGE_TEST_RECORDING_CRASH_ROOT";
        if let Some(root) = std::env::var_os(CHILD) {
            let _ = record(Path::new(&root), 1, || std::process::exit(42));
            panic!("The child did not reach capture.");
        }
        let root = root();
        let status = crate::procs::command(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(format!(
                "{}::recovers_after_process_exit_without_removing_other_files",
                module_path!().split_once("::").unwrap().1
            ))
            .env(CHILD, &root)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(42));
        let dir = root.join("recordings");
        let orphan = dir.read_dir().unwrap().next().unwrap().unwrap().path();
        assert_eq!(orphan.extension().unwrap(), "part");
        let other = dir.join("other.part");
        fs::write(&other, b"unrelated").unwrap();
        let link = dir.join(format!(
            "{}.{}.part",
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4()
        ));
        std::os::unix::fs::symlink(&other, &link).unwrap();
        let path = dir.join("clip.gif");
        save(&path, |file| {
            file.write_all(b"complete").map_err(save_error)
        })
        .unwrap();
        assert!(!orphan.exists());
        assert!(link.is_symlink());
        assert_eq!(fs::read(other).unwrap(), b"unrelated");
        assert_eq!(fs::read(path).unwrap(), b"complete");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn excludes_overlapping_writers_and_cleans_up_on_unwind() {
        let root = root();
        assert_eq!(status(&root), "idle");
        let result = std::panic::catch_unwind(|| {
            let _ = record(&root, 1, || {
                assert_eq!(status(&root), "recording");
                assert!(record(&root, 1, || Ok(RgbaImage::new(1, 1))).is_err());
                panic!("Capture panicked.");
            });
        });
        assert_eq!(
            result.unwrap_err().downcast_ref::<&str>(),
            Some(&"Capture panicked.")
        );
        assert_eq!(root.join("recordings").read_dir().unwrap().count(), 0);
        assert_eq!(status(&root), "idle");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn slow_capture_skips_missed_frames_without_extending_the_clip() {
        let root = root();
        let mut captures = 0;
        let path = record(&root, 1, || {
            captures += 1;
            std::thread::sleep(Duration::from_secs(1));
            Ok(RgbaImage::new(2, 2))
        })
        .unwrap();
        assert_eq!(captures, 1);
        let mut decoder = gif::DecodeOptions::new()
            .read_info(File::open(path).unwrap())
            .unwrap();
        assert_eq!(decoder.read_next_frame().unwrap().unwrap().delay, 100);
        assert!(decoder.read_next_frame().unwrap().is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn saves_private_decodable_animation_without_overwriting() {
        use std::os::unix::fs::PermissionsExt;
        let root = root();
        let path = record(&root, 1, || Ok(RgbaImage::new(1920, 2))).unwrap();
        let path = Path::new(&path);
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        let bytes = fs::read(path).unwrap();
        let mut decoder = gif::DecodeOptions::new()
            .read_info(bytes.as_slice())
            .unwrap();
        assert_eq!((decoder.width(), decoder.height()), (960, 1));
        let mut delay = 0;
        while let Some(frame) = decoder.read_next_frame().unwrap() {
            delay += frame.delay;
        }
        assert_eq!(delay, 100);
        assert!(save(path, |_| Ok(())).is_err());
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert_eq!(path.parent().unwrap().read_dir().unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn removes_partial_files_after_capture_and_write_errors() {
        let root = root();
        let dir = root.join("recordings");
        let mut first = Some(RgbaImage::new(2, 2));
        let result = record(&root, 1, || first.take().ok_or("Lost focus.".into()));
        assert_eq!(result.unwrap_err(), "Lost focus.");
        let result = save(&dir.join("clip.gif"), |file| {
            let mut writer = Limited {
                writer: file,
                remaining: 3,
            };
            writer.write_all(b"GIF").unwrap();
            writer.write_all(b"89a").map_err(save_error)
        });
        assert!(result.unwrap_err().contains("size limit"));
        assert_eq!(dir.read_dir().unwrap().count(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}
