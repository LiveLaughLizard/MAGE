//! Silent local GIFs. The caller obtains consent and checks the target on every capture.

use image::RgbaImage;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_SIDE: u64 = 960;
const PERIOD: Duration = Duration::from_millis(250);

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
    let path = dir.join(format!("{}.gif", uuid::Uuid::new_v4()));
    save(&path, |out| {
        encode(out, Duration::from_secs(seconds.into()), &mut capture)
    })?;
    Ok(path.display().to_string())
}

fn save_error(e: io::Error) -> String {
    format!("Cannot save recording: {e}")
}

#[cfg(unix)]
fn private_file(path: &Path) -> io::Result<File> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let dir = path.parent().unwrap();
    let metadata = dir.symlink_metadata()?;
    // SAFETY: geteuid has no preconditions.
    if !metadata.is_dir()
        || metadata.mode() & 0o077 != 0
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(io::Error::other("The recordings directory is not private."));
    }
    let directory = File::open(dir)?;
    let mut space = std::mem::MaybeUninit::uninit();
    // SAFETY: The descriptor stays open and fstatvfs initializes the buffer on success.
    let space = unsafe {
        if libc::fstatvfs(directory.as_raw_fd(), space.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        space.assume_init()
    };
    if u128::from(space.f_bavail) * u128::from(space.f_frsize) < MAX_BYTES as u128 {
        return Err(io::Error::other("Not enough space for a recording."));
    }
    File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn private_file(_: &Path) -> io::Result<File> {
    Err(io::Error::other(
        "Private recording is unavailable on this platform.",
    ))
}

fn save(path: &Path, write: impl FnOnce(&mut File) -> Result<(), String>) -> Result<(), String> {
    let tmp = path.with_extension(format!("{}.part", uuid::Uuid::new_v4()));
    let mut file = private_file(&tmp).map_err(save_error)?;
    let result = write(&mut file).and_then(|()| file.sync_all().map_err(save_error));
    drop(file);
    // Linking publishes only a complete file and fails if the destination already exists.
    let result = result.and_then(|()| {
        check_cancelled()?;
        fs::hard_link(&tmp, path).map_err(save_error)
    });
    fs::remove_file(tmp).map_err(save_error)?;
    result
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

fn encode(
    out: &mut File,
    duration: Duration,
    capture: &mut impl FnMut() -> Result<RgbaImage, String>,
) -> Result<(), String> {
    // Use one RGB332 palette for all frames so quantization needs no training or frame queue.
    let palette: Vec<u8> = (0..256u16)
        .flat_map(|i| [(i >> 5) * 255 / 7, ((i >> 2) & 7) * 255 / 7, (i & 3) * 85])
        .map(|v| v as u8)
        .collect();
    check_cancelled()?;
    let start = Instant::now();
    let mut image = capture()?;
    let size = image.dimensions();
    let (w, h) = (u64::from(size.0), u64::from(size.1));
    if w == 0 || h == 0 {
        return Err("Cannot record an empty display.".into());
    }
    let scale = w.max(h).max(MAX_SIDE);
    let width = (w * MAX_SIDE / scale).max(1) as u16;
    let height = (h * MAX_SIDE / scale).max(1) as u16;
    let writer = Limited {
        writer: BufWriter::new(out),
        remaining: MAX_BYTES,
    };
    let error = |e: gif::EncodingError| format!("Cannot encode recording: {e}");
    let mut encoder = gif::Encoder::new(writer, width, height, &palette).map_err(error)?;
    let mut next = Duration::ZERO;
    loop {
        check_cancelled()?;
        if image.dimensions() != size {
            return Err("The display size changed during recording.".into());
        }
        let mut pixels = Vec::with_capacity(width as usize * height as usize);
        for y in 0..u64::from(height) {
            let sy = (y * h / u64::from(height)) as u32;
            for x in 0..u64::from(width) {
                let sx = (x * w / u64::from(width)) as u32;
                let [r, g, b, _] = image.get_pixel(sx, sy).0;
                pixels.push((r & 0xe0) | ((g >> 3) & 0x1c) | (b >> 6));
            }
        }
        drop(image);
        let mut frame = gif::Frame::from_indexed_pixels(width, height, pixels, None);
        let previous = next;
        next += PERIOD;
        while next < duration && next <= start.elapsed() {
            next += PERIOD;
        }
        frame.delay = ((next - previous).as_millis() / 10) as u16;
        encoder.write_frame(&frame).map_err(error)?;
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
        .map_err(error)?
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
    fn rejects_invalid_duration_before_capture() {
        let root = root();
        for seconds in [0, 16] {
            assert!(record(&root, seconds, || panic!()).is_err());
        }
        assert!(!root.exists());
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
