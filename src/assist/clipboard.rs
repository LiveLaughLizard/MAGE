//! The GPUI process keeps the X11 selection alive after the Assist request returns.

use anyhow::{Result, ensure};
use image::{ImageEncoder, RgbaImage, codecs::png::PngEncoder};
use std::{
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{Event, xproto::*},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const LIFETIME: Duration = Duration::from_secs(300);
const MAX_RGBA: usize = 16 * 1024 * 1024;
const MAX_PNG: usize = 8 * 1024 * 1024;

pub fn copy(image: RgbaImage) -> Result<(), String> {
    super::check()?;
    let png = encode(image).map_err(|e| e.to_string())?;
    let owner = Owner::open(png).map_err(|e| format!("X11 clipboard: {e}"))?;
    super::check()?;
    thread::Builder::new()
        .name("assist-clipboard".into())
        .spawn(move || owner.serve())
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn encode(image: RgbaImage) -> Result<Vec<u8>> {
    let (width, height) = image.dimensions();
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        (1..=(MAX_RGBA / 4) as u64).contains(&pixels),
        "Select a smaller, nonempty region."
    );
    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(
        &image.as_raw()[..pixels as usize * 4],
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(png)
}

fn fits(bytes: usize, request_limit: usize) -> bool {
    // Allow for ChangeProperty, the BIG-REQUESTS length word and alignment padding.
    bytes <= MAX_PNG && bytes + 32 <= request_limit
}

struct Owner {
    conn: RustConnection,
    window: Window,
    clipboard: Atom,
    targets: Atom,
    mime: Atom,
    png: Vec<u8>,
}

impl Owner {
    fn open(png: Vec<u8>) -> Result<Self> {
        let (conn, screen) = x11rb::connect(None)?;
        ensure!(
            fits(png.len(), conn.maximum_request_bytes()),
            "Select a smaller region for the clipboard."
        );
        let window = conn.generate_id()?;
        conn.create_window(
            0,
            window,
            conn.setup().roots[screen].root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::default(),
        )?
        .check()?;
        let clipboard = conn.intern_atom(false, b"CLIPBOARD")?.reply()?.atom;
        let targets = conn.intern_atom(false, b"TARGETS")?.reply()?.atom;
        let mime = conn.intern_atom(false, b"image/png")?.reply()?.atom;
        ensure!(!super::cancelled(), "Stopped.");
        conn.set_selection_owner(window, clipboard, x11rb::CURRENT_TIME)?
            .check()?;
        ensure!(
            conn.get_selection_owner(clipboard)?.reply()?.owner == window,
            "Could not own the clipboard."
        );
        Ok(Self {
            conn,
            window,
            clipboard,
            targets,
            mime,
            png,
        })
    }

    fn serve(self) {
        // Dropping this connection destroys only our window, never a later owner's selection.
        let start = Instant::now();
        while start.elapsed() < LIFETIME && !super::cancelled() {
            match self.conn.poll_for_event() {
                Err(_) | Ok(Some(Event::SelectionClear(_))) => break,
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Ok(Some(Event::SelectionRequest(req)))
                    if req.owner == self.window
                        && req.selection == self.clipboard
                        && req.response_type == SELECTION_REQUEST_EVENT =>
                {
                    // A requestor may disappear before we can send its reply.
                    let _ = self.reply(req);
                }
                _ => {}
            }
        }
    }

    fn reply(&self, req: SelectionRequestEvent) -> Result<()> {
        let property = if req.property == x11rb::NONE {
            req.target
        } else {
            req.property
        };
        let success = if req.target == self.targets {
            self.conn
                .change_property32(
                    PropMode::REPLACE,
                    req.requestor,
                    property,
                    AtomEnum::ATOM,
                    &[self.targets, self.mime],
                )?
                .check()
                .is_ok()
        } else if req.target == self.mime {
            self.conn
                .change_property8(
                    PropMode::REPLACE,
                    req.requestor,
                    property,
                    self.mime,
                    &self.png,
                )?
                .check()
                .is_ok()
        } else {
            false
        };
        self.conn
            .send_event(
                false,
                req.requestor,
                EventMask::NO_EVENT,
                SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: req.time,
                    requestor: req.requestor,
                    selection: req.selection,
                    target: req.target,
                    property: if success { property } else { x11rb::NONE },
                },
            )?
            .check()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_preserves_rgba_pixels() {
        let image = RgbaImage::from_pixel(3, 2, image::Rgba([8, 29, 240, 127]));
        let bytes = encode(image.clone()).unwrap();
        assert_eq!(image::load_from_memory(&bytes).unwrap().to_rgba8(), image);
        assert!(encode(RgbaImage::new(0, 1)).is_err());
    }

    #[test]
    fn direct_transfer_respects_both_limits() {
        assert!(fits(992, 1024));
        assert!(!fits(993, 1024));
        assert!(!fits(1, 0));
        assert!(fits(MAX_PNG, usize::MAX));
        assert!(!fits(MAX_PNG + 1, usize::MAX));
    }
}
