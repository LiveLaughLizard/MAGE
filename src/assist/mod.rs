//! Local desktop assistance. This path never invokes the shell-backed desktop tool.

#[cfg(target_os = "linux")]
mod access;
pub mod action;
mod cli;
#[cfg(target_os = "linux")]
mod clipboard;
pub mod commands;
mod executor;
pub mod frame;
#[cfg(target_os = "linux")]
mod launch;
#[cfg(feature = "assist-audio")]
mod live;
mod marks;
#[cfg(feature = "assist-ocr")]
mod ocr;
pub mod planner;
mod platform;
#[cfg(target_os = "linux")]
mod portal;
mod record;
#[cfg(feature = "assist-audio")]
mod speak;
#[cfg(feature = "assist-audio")]
mod speech;
pub mod targeting;
mod workflow;

pub use cli::run;

use image::RgbaImage;
use std::sync::{
    LazyLock, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

static CANCEL: AtomicBool = AtomicBool::new(false);
static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static PREVIEW: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

#[derive(Default)]
struct Session {
    owner: String,
    display: Option<usize>,
    numbers: Option<targeting::Numbers>,
    scroll: Option<commands::ScrollMemory>,
    planner: Option<planner::Planner>,
}

pub fn enabled() -> bool {
    // Project files and provider tools must not be able to opt a user in.
    crate::config::global_config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| toml::from_str::<crate::config::Config>(&s).ok())
        .is_some_and(|c| c.desktop.enabled && c.desktop.backend.as_deref() == Some("assist"))
}

pub fn stop() {
    CANCEL.store(true, Ordering::Release);
    if let Ok(mut session) = SESSION.try_lock() {
        *session = None;
    }
    *PREVIEW.lock().unwrap() = None;
}

fn cancelled() -> bool {
    CANCEL.load(Ordering::Acquire)
}

fn check() -> Result<(), String> {
    if cancelled() {
        Err("Stopped.".into())
    } else {
        Ok(())
    }
}

/// Keep a CLI client and a window from controlling the same desktop concurrently.
/// The kernel releases the lease if its owner crashes.
fn lease(root: &std::path::Path) -> Result<std::fs::File, String> {
    let mut dir = std::fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(root)
        .map_err(|_| "Cannot create the Assist data directory.")?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(root.join("session.lock"))
        .map_err(|_| "Cannot open the Assist lease.")?;
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        // SAFETY: The file descriptor is live for the full lease.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err("Another Assist client owns the desktop.".into());
        }
    }
    Ok(lock)
}

fn publish(image: &RgbaImage) -> Result<(), String> {
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image.clone())
        .thumbnail(1280, 900)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    let mut slot = PREVIEW.lock().unwrap();
    check()?;
    *slot = Some(bytes.into_inner());
    Ok(())
}

pub fn preview() -> Option<Vec<u8>> {
    PREVIEW.lock().unwrap().take()
}

pub fn request(
    owner: String,
    text: String,
    review: impl Fn(String) -> bool,
    progress: impl Fn(String) -> bool,
) -> Result<String, String> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("stop") {
        stop();
        return Ok("Stopped.".into());
    }
    if !enabled() || owner.is_empty() || text.is_empty() || text.len() > 65536 {
        return Err("Disabled or invalid Assist request.".into());
    }
    let mut slot = SESSION
        .try_lock()
        .map_err(|_| "Another Assist task is active.")?;
    if CANCEL.swap(false, Ordering::AcqRel) || slot.as_ref().is_none_or(|s| s.owner != owner) {
        *slot = Some(Session {
            owner,
            ..Default::default()
        });
    }
    *PREVIEW.lock().unwrap() = None;
    let session = slot.as_mut().unwrap();
    let root = crate::config::data_dir().join("assist");
    let _lease = lease(&root)?;
    let result = session.execute(text, &root, review, progress);
    if cancelled() || result.is_err() {
        *PREVIEW.lock().unwrap() = None;
        session.numbers = None;
        session.scroll = None;
        session.planner = None;
    }
    check()?;
    result
}

impl Session {
    fn execute(
        &mut self,
        text: &str,
        root: &std::path::Path,
        review: impl Fn(String) -> bool,
        progress: impl Fn(String) -> bool,
    ) -> Result<String, String> {
        let handoff = text.starts_with("target ");
        let text = text.strip_prefix("target ").unwrap_or(text);
        if !text.starts_with("follow ") {
            self.planner = None;
        }
        let numbers = self.numbers.take();
        let scroll = self.scroll.take();
        let readonly = self.owner.starts_with("cli:observe:");
        if text == "help" {
            return Ok("displays · display N · observe · controls · show numbers · click N/NAME · point NAME · ask PROMPT · list workflows · stop".into());
        }
        #[cfg(target_os = "linux")]
        if portal::wayland()
            && (text == "displays" || text == "observe" || text.starts_with("read "))
        {
            return portal::observe(text);
        }
        if let Some(n) = text.strip_prefix("display ") {
            let d: usize = n.parse().map_err(|_| "Use a zero-based display number.")?;
            let displays = platform::Desktop::connect()?.displays()?;
            let display = displays.get(d).ok_or("No such display.")?;
            self.display = Some(d);
            return Ok(format!("Selected {display}."));
        }
        if text == "displays" {
            return Ok(platform::Desktop::connect()?.displays()?.join("\n"));
        }
        if readonly
            && !matches!(
                text,
                "observe" | "controls" | "show numbers" | "list workflows"
            )
            && !text.starts_with("point ")
            && !text.starts_with("read ")
            && !text.starts_with("dry-run workflow ")
        {
            return Err("This command requires --control.".into());
        }
        if let Some(answer) = workflow::command(root, text)? {
            return Ok(answer);
        }
        #[cfg(feature = "assist-audio")]
        if let Some(value) = text.strip_prefix("live ") {
            let seconds = value
                .parse::<u8>()
                .ok()
                .filter(|s| (1..=10).contains(s))
                .ok_or("Use live 1–10.")?;
            let destination = live::destination()?;
            if !review(format!(
                "Stream up to {seconds}s of live microphone audio to {destination}, then play a reply aloud? No actions will be performed."
            )) {
                return Err("Live voice declined.".into());
            }
            check()?;
            if !progress(format!(
                "Live voice · up to {seconds}s on microphone, then playback. Stop cancels."
            )) {
                return Err("Voice client closed.".into());
            }
            return live::converse(seconds).map(|s| format!("Voice reply (not executed): {s}"));
        }
        #[cfg(feature = "assist-audio")]
        if let Some(words) = text.strip_prefix("say ") {
            let destination = speak::destination()?;
            if !review(format!(
                "Send “{}” to {destination} and play aloud on the default output?",
                words.escape_debug()
            )) {
                return Err("Speech declined.".into());
            }
            check()?;
            speak::speak(words)?;
            return Ok("Speech finished.".into());
        }
        #[cfg(feature = "assist-audio")]
        if let Some(seconds) = text.strip_prefix("listen ") {
            let seconds: u8 = seconds.parse().map_err(|_| "Use listen 1–10.")?;
            let port = std::env::var("MAGE_ASSIST_WHISPER_PORT")
                .ok()
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or("Configure MAGE_ASSIST_WHISPER_PORT.")?;
            if !(1..=10).contains(&seconds)
                || !review(format!(
                    "Send {seconds}s of microphone audio to 127.0.0.1:{port} for transcription?"
                ))
            {
                return Err("Recording declined.".into());
            }
            check()?;
            if !progress(format!(
                "Microphone active for up to {seconds}s. Stop cancels."
            )) {
                return Err("Voice client closed.".into());
            }
            return speech::listen(seconds).map(|s| format!("Draft (not executed): {s}"));
        }
        let steps = workflow::resolve(root, text)?;
        let desktop = platform::Desktop::connect()?;
        if handoff {
            executor::pause(3000)?;
        }
        let snapshot = desktop.observe(self.display)?;
        if handoff && (snapshot.pid == std::process::id() || snapshot.pid == 0) {
            return Err("Switch to a verified external window during handoff.".into());
        }
        let target = format!("{}:{}:{}", snapshot.display, snapshot.pid, snapshot.window);
        let context = commands::Context {
            target: &target,
            now: START.elapsed(),
            scroll: scroll.as_ref(),
            ..Default::default()
        };
        executor::Run {
            handoff,
            session: self,
            root,
            desktop: &desktop,
            review: &review,
            progress: &progress,
        }
        .execute(snapshot, text, numbers, steps, &context)
    }
}
