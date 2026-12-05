//! Playing a video in the transcript. GPUI has no video element, so ffmpeg decodes the
//! file into raw frames that are drawn as images, at the video's own pace (`-re`), and
//! `ffplay` plays the sound alongside. The first frame shows until it plays; a click
//! plays or pauses (from the start: it's for short generated clips).

use super::theme;
use gpui::{
    Context, IntoElement, ParentElement, Render, RenderImage, SharedString, Styled, Window, div,
    prelude::*, px,
};
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::Arc;

/// The box a video is drawn in.
const MAX_WIDTH: u32 = 480;
const MAX_HEIGHT: u32 = 360;

pub struct VideoPlayer {
    path: PathBuf,
    /// The size frames are decoded at.
    size: Option<(u32, u32)>,
    frame: Option<Arc<RenderImage>>,
    playing: Option<Playing>,
    error: Option<String>,
}

struct Playing {
    video: Child,
    audio: Option<Child>,
}

impl Drop for Playing {
    fn drop(&mut self) {
        let _ = self.video.kill();
        if let Some(audio) = &mut self.audio {
            let _ = audio.kill();
        }
    }
}

impl VideoPlayer {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        let probe_path = path.clone();
        cx.spawn(async move |this, cx| {
            let probed = cx
                .background_executor()
                .spawn(async move {
                    let (w, h) = probe(&probe_path)?;
                    let (w, h) = fit(w, h);
                    let poster = decode_one(&probe_path, w, h)?;
                    Ok::<_, String>(((w, h), poster))
                })
                .await;
            let _ = this.update(cx, |player, cx| {
                match probed {
                    Ok((size, poster)) => {
                        player.size = Some(size);
                        player.frame = Some(poster);
                    }
                    Err(error) => player.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
        Self {
            path,
            size: None,
            frame: None,
            playing: None,
            error: None,
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        if self.playing.take().is_some() {
            cx.notify();
            return;
        }
        let Some((w, h)) = self.size else { return };
        let video = crate::procs::command("ffmpeg")
            .args(["-v", "error", "-re", "-i"])
            .arg(&self.path)
            .args([
                "-vf",
                &format!("scale={w}:{h}"),
                "-f",
                "rawvideo",
                "-pix_fmt",
                "bgra",
                "-",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut video = match video {
            Ok(child) => child,
            Err(error) => {
                self.error = Some(format!("couldn't start ffmpeg: {error}"));
                cx.notify();
                return;
            }
        };
        // Sound, if ffplay is there; the video plays without it otherwise.
        let audio = crate::procs::command("ffplay")
            .args(["-v", "error", "-nodisp", "-autoexit", "-vn"])
            .arg(&self.path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok();
        let mut stdout = video.stdout.take().expect("piped");
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(2);
        let frame_len = (w * h * 4) as usize;
        std::thread::spawn(move || {
            loop {
                let mut buffer = vec![0u8; frame_len];
                if stdout.read_exact(&mut buffer).is_err() || tx.blocking_send(buffer).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Some(bytes) = rx.recv().await {
                let Some(image) = image::RgbaImage::from_raw(w, h, bytes) else {
                    break;
                };
                let frame = Arc::new(RenderImage::new(vec![image::Frame::new(image)]));
                let alive = this.update(cx, |player, cx| {
                    if player.playing.is_none() {
                        return false;
                    }
                    // The frame before is drawn already: free its texture.
                    if let Some(old) = player.frame.replace(frame) {
                        cx.drop_image(old, None);
                    }
                    cx.notify();
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
            let _ = this.update(cx, |player, cx| {
                player.playing = None;
                cx.notify();
            });
        })
        .detach();
        self.playing = Some(Playing { video, audio });
        cx.notify();
    }
}

/// The video's width and height, from ffprobe.
fn probe(path: &std::path::Path) -> Result<(u32, u32), String> {
    let output = crate::procs::command("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "Install ffmpeg to play videos here.".to_owned())?;
    let text = String::from_utf8_lossy(&output.stdout);
    let mut numbers = text
        .trim()
        .split(',')
        .filter_map(|n| n.trim().parse::<u32>().ok());
    match (numbers.next(), numbers.next()) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Ok((w, h)),
        _ => Err("This file has no video ffmpeg can read.".to_owned()),
    }
}

/// The size to draw at: within `MAX_WIDTH`×`MAX_HEIGHT`, even sides (as encoders want).
fn fit(w: u32, h: u32) -> (u32, u32) {
    let scale = (MAX_WIDTH as f32 / w as f32)
        .min(MAX_HEIGHT as f32 / h as f32)
        .min(1.0);
    let even = |v: f32| ((v / 2.0).round() as u32 * 2).max(2);
    (even(w as f32 * scale), even(h as f32 * scale))
}

/// The first frame, decoded at `w`×`h`.
fn decode_one(path: &std::path::Path, w: u32, h: u32) -> Result<Arc<RenderImage>, String> {
    let output = crate::procs::command("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale={w}:{h}"),
            "-f",
            "rawvideo",
            "-pix_fmt",
            "bgra",
            "-",
        ])
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "Install ffmpeg to play videos here.".to_owned())?;
    let image = image::RgbaImage::from_raw(w, h, output.stdout)
        .ok_or("ffmpeg couldn't decode the video")?;
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

impl Render for VideoPlayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let url = format!("file://{}", self.path.display());
        let open = div()
            .id("open-video")
            .text_size(theme::SMALL_SIZE)
            .text_color(theme::secondary())
            .cursor_pointer()
            .on_click(move |_, _, cx| cx.open_url(&url))
            .child("open in your player \u{203a}");
        if let Some(error) = &self.error {
            return div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_color(theme::muted()).child(error.clone()))
                .child(open);
        }
        let Some((w, h)) = self.size else {
            return div().text_color(theme::muted()).child("Loading the video…");
        };
        let picture = match &self.frame {
            Some(frame) => gpui::img(frame.clone())
                .w(px(w as f32))
                .h(px(h as f32))
                .into_any_element(),
            None => div()
                .w(px(w as f32))
                .h(px(h as f32))
                .bg(theme::raised())
                .into_any_element(),
        };
        let label: SharedString = if self.playing.is_some() {
            "\u{23f8} pause".into()
        } else {
            "\u{25b6} play".into()
        };
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .id("video")
                    .relative()
                    .w(px(w as f32))
                    .h(px(h as f32))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
                    .child(picture)
                    .when(self.playing.is_none(), |d| {
                        d.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .px(px(14.))
                                        .py(px(6.))
                                        .bg(theme::selected_bg())
                                        .text_color(theme::text())
                                        .child("\u{25b6}"),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap(px(16.))
                    .child(
                        div()
                            .id("toggle-video")
                            .text_size(theme::SMALL_SIZE)
                            .text_color(theme::primary())
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
                            .child(label),
                    )
                    .child(open),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn videos_fit_their_box_with_even_sides() {
        assert_eq!(super::fit(1280, 720), (480, 270));
        assert_eq!(super::fit(720, 1280), (202, 360));
        assert_eq!(super::fit(320, 241), (320, 242));
    }
}
