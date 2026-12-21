//! A portal screenshot has no reliable relation to compositor input coordinates.
//! Keep this read-only path separate from the executor and never infer a display.
use ashpd::desktop::screenshot::Screenshot;
use image::{ImageFormat, ImageReader, RgbaImage};
use std::time::Duration;

mod authorization;
mod guard;
mod pixels;
mod preview;
mod registry;
pub(super) use authorization::{bind, probe, record, stream};
pub(super) use guard::{monitor, require_input};

pub fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var_os("WAYLAND_SOCKET").is_some()
        || ["SWAYSOCK", "NIRI_SOCKET", "HYPRLAND_INSTANCE_SIGNATURE"]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.trim().eq_ignore_ascii_case("wayland"))
}

fn decode(data: &[u8]) -> Result<RgbaImage, String> {
    let reader = ImageReader::with_format(std::io::Cursor::new(data), ImageFormat::Png);
    let (w, h) = reader
        .into_dimensions()
        .map_err(|_| "Invalid portal screenshot.")?;
    if w == 0 || h == 0 || w > 16384 || h > 16384 || u64::from(w) * u64::from(h) > 16_777_216 {
        return Err("The portal selection exceeds the preview limit.".into());
    }
    image::load_from_memory_with_format(data, ImageFormat::Png)
        .map(|img| img.into_rgba8())
        .map_err(|_| "Unreadable portal image.".into())
}

fn load(url: &reqwest::Url) -> Result<RgbaImage, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let path = url
        .to_file_path()
        .map_err(|_| "Expected a local portal document.")?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| "Cannot open portal selection.")?;
    const LIMIT: u64 = 64 * 1024 * 1024;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= LIMIT)
    {
        return Err("Expected a bounded portal image.".into());
    }
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Unable to read portal image.")?;
    if bytes.len() as u64 > LIMIT {
        return Err("Oversized screenshot.".into());
    }
    decode(&bytes)
}

pub fn observe(text: &str) -> Result<String, String> {
    if text == "displays" {
        return Ok(
            "Wayland: choose a screen or region with observe. Read-only; no XWayland input.".into(),
        );
    }
    #[cfg(not(feature = "assist-ocr"))]
    if text != "observe" {
        return Err("This build lacks assist-ocr.".into());
    }
    let url = crate::runtime::block_on(async {
        let capture = Screenshot::request().interactive(true).modal(true).send();
        tokio::pin!(capture);
        let deadline = tokio::time::sleep(Duration::from_secs(60));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                request=&mut capture=>{
                    let shot=request.and_then(|r|r.response()).map_err(|_|"Screenshot declined or portal unavailable.")?;
                    break Ok::<_,String>(shot.uri().clone())
                }
                _=&mut deadline=>break Err("Screenshot request timed out.".into()),
                _=tokio::time::sleep(Duration::from_millis(50))=>super::check()?,
            }
        }
    })?;
    super::check()?;
    let image = load(&url)?;
    #[cfg(feature = "assist-ocr")]
    if text == "classify" {
        return super::vision::classify(&image);
    }
    #[cfg(feature = "assist-ocr")]
    if let Some(name) = text.strip_prefix("read ") {
        let labels = super::ocr::labels(&image, (0, 0))?;
        let mut found = labels.iter().filter(|l| l.text.eq_ignore_ascii_case(name));
        let position = found
            .next()
            .and_then(|l| l.rect.center())
            .ok_or("No matching text.")?;
        if found.next().is_some() {
            return Err("Ambiguous text.".into());
        }
        let mut preview = image;
        super::marks::number(&mut preview, position.x, position.y, 1);
        super::publish(&preview)?;
        return Ok(format!(
            "Mark: selection pixel {}, {} (read-only).",
            position.x, position.y
        ));
    }
    super::publish(&image)?;
    Ok(format!(
        "Read-only portal selection: {}×{}.",
        image.width(),
        image.height()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_urls_and_invalid_pngs_are_never_opened() {
        assert!(load(&reqwest::Url::parse("https://example.org/image.png").unwrap()).is_err());
        assert!(decode(b"not an image").is_err());
    }
    #[test]
    fn reads_selected_png_without_changing_it() {
        let mut data = std::io::Cursor::new(Vec::new());
        let original = RgbaImage::from_pixel(2, 3, image::Rgba([1, 2, 3, 255]));
        original.write_to(&mut data, ImageFormat::Png).unwrap();
        assert_eq!(decode(data.get_ref()).unwrap(), original);
    }
}
