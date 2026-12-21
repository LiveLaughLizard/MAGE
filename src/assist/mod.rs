//! Local desktop assistance. This path never invokes the shell-backed desktop tool.

#[cfg(target_os = "linux")]
mod access;
pub mod action;
mod cli;
#[cfg(feature = "desktop")]
pub(crate) use cli::COMPLETIONS;
#[cfg(target_os = "linux")]
mod clipboard;
pub mod commands;
#[cfg(all(feature = "assist-audio", feature = "assist-ocr"))]
mod embedded;
mod executor;
pub mod frame;
#[cfg(target_os = "linux")]
mod launch;
mod lifecycle;
#[cfg(feature = "assist-audio")]
mod live;
mod marks;
#[cfg(all(feature = "assist-audio", feature = "local-voice"))]
mod narrate;
#[cfg(feature = "assist-ocr")]
mod ocr;
pub mod planner;
mod platform;
#[cfg(target_os = "linux")]
mod portal;
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub(crate) use {platform::overlay_window, portal::wayland};
mod privacy;
mod record;
#[cfg(target_os = "linux")]
pub(crate) mod show;
#[cfg(feature = "assist-audio")]
mod speak;
#[cfg(feature = "assist-audio")]
mod speech;
#[cfg(target_os = "linux")]
mod sway_packet;
#[cfg(target_os = "linux")]
mod sway_portal;
pub mod targeting;
#[cfg(target_os = "linux")]
pub(crate) mod tray;
#[cfg(feature = "assist-ocr")]
mod vision;
pub(crate) mod workflow;

#[cfg(feature = "desktop")]
pub use cli::run;

use image::RgbaImage;
use std::sync::{
    LazyLock, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

static CANCEL: AtomicBool = AtomicBool::new(false);
static ACTIVE: Mutex<Option<uuid::Uuid>> = Mutex::new(None);

pub struct RequestGuard {
    id: uuid::Uuid,
    closed: AtomicBool,
}

impl Default for RequestGuard {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4(),
            closed: AtomicBool::new(false),
        }
    }
}

impl RequestGuard {
    pub fn review_preview(&self) -> Option<Vec<u8>> {
        let active = ACTIVE.lock().unwrap();
        (*active == Some(self.id)).then(preview).flatten()
    }

    pub fn close(&self) {
        let active = ACTIVE.lock().unwrap();
        self.closed.store(true, Ordering::Release);
        if *active == Some(self.id) {
            CANCEL.store(true, Ordering::Release);
        }
    }
}

struct Running;

#[test]
fn a_closed_bar_cannot_start_a_queued_request() {
    let guard = RequestGuard::default();
    guard.close();
    let error = request(
        "closed".into(),
        "observe".into(),
        &guard,
        |_| panic!(),
        |_| panic!(),
    )
    .err()
    .expect("A closed bar must not start work.");
    assert_eq!(error, "Stopped.");
}

impl Drop for Running {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap() = None;
    }
}

static SESSION: Mutex<Option<Session>> = Mutex::new(None);
static PREVIEW: Mutex<Option<Vec<u8>>> = Mutex::new(None);
static START: LazyLock<Instant> = LazyLock::new(Instant::now);

#[derive(Default)]
struct Session {
    owner: String,
    epoch: Option<uuid::Uuid>,
    metadata: Option<Metadata>,
    display: Option<(usize, frame::Rect)>,
    numbers: Option<targeting::Numbers>,
    scroll: Option<commands::ScrollMemory>,
    planner: Option<planner::Planner>,
}

#[derive(serde::Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Metadata {
    Mark {
        display: usize,
        space: &'static str,
        x: f64,
        y: f64,
        source: &'static str,
    },
    Screens {
        displays: Vec<String>,
        bounds: Vec<frame::Rect>,
    },
}

pub(crate) struct Response {
    pub message: String,
    pub preview: Option<Vec<u8>>,
    metadata: Option<Metadata>,
}

pub fn enabled() -> bool {
    // Project files and provider tools must not be able to opt a user in.
    crate::config::global_config_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| toml::from_str::<crate::config::Config>(&s).ok())
        .is_some_and(|c| c.desktop.enabled && c.desktop.backend.as_deref() == Some("assist"))
}

fn configured_language(ui: bool) -> String {
    let key = if ui {
        "MAGE_ASSIST_UI_LANGUAGE"
    } else {
        "MAGE_ASSIST_LANGUAGE"
    };
    std::env::var(key)
        .ok()
        .or_else(|| {
            let path = crate::config::global_config_path()?;
            let desktop =
                toml::from_str::<crate::config::Config>(&std::fs::read_to_string(path).ok()?)
                    .ok()?
                    .desktop;
            if ui {
                desktop.ui_language
            } else {
                desktop.language
            }
        })
        .unwrap_or_else(|| "auto".into())
}

#[derive(serde::Deserialize)]
pub(crate) struct ActivityLabels {
    pub listening: &'static str,
    pub working: &'static str,
    pub done: &'static str,
}

pub(crate) static ACTIVITIES: LazyLock<std::collections::BTreeMap<&str, ActivityLabels>> =
    LazyLock::new(|| {
        serde_json::from_str(include_str!("fixtures/opensky-phrases.json"))
            .expect("The bundled phrasebook must include activity labels.")
    });

fn ui_tag(language: &str) -> &'static str {
    let normalized = language.to_ascii_lowercase().replace('_', "-");
    if let Some(&tag) = ACTIVITIES.keys().find(|id| {
        id.contains('-')
            && normalized
                .get(..id.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(id))
            && matches!(normalized.as_bytes().get(id.len()), None | Some(b'-'))
    }) {
        return tag;
    }
    let mut parts = normalized.split('-');
    match (parts.next(), parts.next()) {
        (Some("iw"), _) => "he",
        (Some("in"), _) => "id",
        (Some("no"), _) => "nb",
        (Some("tl"), _) => "fil",
        (Some("zh"), Some("tw" | "hk" | "mo" | "hant")) => "zh-Hant",
        (Some("zh"), _) => "zh-Hans",
        (Some(base), _) => ACTIVITIES.get_key_value(base).map_or("en", |(&tag, _)| tag),
        _ => "en",
    }
}

pub(crate) fn ui_language() -> &'static str {
    static UI: LazyLock<&str> = LazyLock::new(|| {
        let selected = configured_language(true);
        if selected != "auto" {
            return ui_tag(&selected);
        }
        let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.is_empty())
            .unwrap_or_default();
        ui_tag(locale.split(['.', '@']).next().unwrap_or_default())
    });
    &UI
}

pub(crate) fn activity_labels() -> &'static ActivityLabels {
    let tag = match ui_language() {
        "zh-Hans" => "zh",
        other => other,
    };
    &ACTIVITIES[tag]
}

#[test]
fn ui_languages_respect_explicit_script_and_region() {
    assert_eq!(ui_tag("zh_TW"), "zh-Hant");
    assert_eq!(ui_tag("zh-Hans-HK"), "zh-Hans");
    assert_eq!(ui_tag("zh-Hant-CN"), "zh-Hant");
    assert_eq!(ui_tag("ko-KR"), "ko");
    assert_eq!(ui_tag("es_MX"), "es");
    assert_eq!(ui_tag("sr_latn_RS"), "sr-Latn");
    assert_eq!(ui_tag("sr-latnX"), "sr");
    assert_eq!(ui_tag("pt-BR-x-private"), "pt-BR");
    assert_eq!(ui_tag("iw_IL"), "he");
    assert_eq!(ui_tag("in_ID"), "id");
    assert_eq!(ui_tag("no_NO"), "nb");
    assert_eq!(ui_tag("tl_PH"), "fil");
    assert_eq!(ACTIVITIES["es"].done, "Listo");
    assert_eq!(ACTIVITIES.len(), 67);
    for (id, labels) in ACTIVITIES.iter() {
        assert_eq!(ui_tag(id), if *id == "zh" { "zh-Hans" } else { id });
        for label in [labels.working, labels.done, labels.listening] {
            assert!(!label.is_empty() && !label.contains(char::is_control));
        }
    }
    assert_eq!(ui_tag("unknown"), "en");
}

pub fn stop() {
    CANCEL.store(true, Ordering::Release);
    if let Ok(mut session) = SESSION.try_lock() {
        *session = None;
    }
    *PREVIEW.lock().unwrap() = None;
}

#[derive(PartialEq, Eq)]
pub(crate) struct ProfileStatus {
    pub paused: bool,
    pub recording: &'static str,
}

pub(crate) fn profile_status() -> ProfileStatus {
    let root = crate::config::data_dir().join("assist");
    ProfileStatus {
        paused: root.join("paused").try_exists().unwrap_or(true),
        #[cfg(unix)]
        recording: record::status(&root),
        #[cfg(not(unix))]
        recording: "unsupported",
    }
}

pub(crate) fn set_paused(paused: bool) -> Result<(), String> {
    let root = crate::config::data_dir().join("assist");
    if paused {
        lifecycle::pause(&root)
    } else {
        lifecycle::resume(&root)
    }
}

pub(crate) fn preview_local(text: &str) -> Result<String, String> {
    dry_run(&crate::config::data_dir().join("assist"), text)
}

#[cfg(all(test, feature = "assist-audio"))]
pub(crate) fn declined_voice_review(command: &str) -> String {
    assert!(matches!(command, "live 3" | "duplex 3"));
    let prompt = std::cell::OnceCell::new();
    let outcome = Session::default().execute(
        command,
        &crate::config::data_dir(),
        |text| {
            prompt.set(text).unwrap();
            false
        },
        |_| panic!("A declined review must not start a stream."),
    );
    assert!(outcome.unwrap_err().ends_with("declined."));
    prompt.into_inner().unwrap()
}

pub(crate) fn cancelled() -> bool {
    if lifecycle::interrupted() {
        CANCEL.store(true, Ordering::Release);
    }
    CANCEL.load(Ordering::Acquire)
}

fn stop_remote() -> Result<(), String> {
    lifecycle::interrupt(&crate::config::data_dir().join("assist"))
}

fn check() -> Result<(), String> {
    if cancelled() {
        Err("Stopped.".into())
    } else {
        Ok(())
    }
}

fn ensure_root(root: &std::path::Path) -> Result<(), String> {
    let mut dir = std::fs::DirBuilder::new();
    dir.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    dir.create(root)
        .map_err(|_| "Cannot create the Assist data directory.".into())
}

struct Lease {
    _lock: std::fs::File,
}

#[cfg(unix)]
impl Drop for Lease {
    fn drop(&mut self) {
        use std::os::fd::AsRawFd;
        // A concurrent fork may keep a duplicate open until the child execs.
        // SAFETY: The owned descriptor is live until this destructor returns.
        unsafe { libc::flock(self._lock.as_raw_fd(), libc::LOCK_UN) };
    }
}

/// Keep a CLI client and a window from controlling the same desktop concurrently.
/// The kernel releases the lease if its owner crashes.
fn lease(root: &std::path::Path) -> Result<Lease, String> {
    ensure_root(root)?;
    let mut options = std::fs::OpenOptions::new();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    let lock = options
        .create(true)
        .truncate(false)
        .read(true)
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
    Ok(Lease { _lock: lock })
}

#[test]
fn desktop_lease_excludes_other_clients_until_drop() {
    let root = std::env::temp_dir().join(format!("mage-lease-{}", uuid::Uuid::new_v4()));
    let first = lease(&root).unwrap();
    assert!(lease(&root).is_err());
    #[cfg(unix)]
    let inherited = first._lock.try_clone().unwrap();
    drop(first);
    drop(lease(&root).unwrap());
    #[cfg(unix)]
    drop(inherited);
    std::fs::remove_file(root.join("session.lock")).unwrap();
    std::fs::remove_dir(root).unwrap();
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

fn preview() -> Option<Vec<u8>> {
    PREVIEW.lock().unwrap().take()
}

pub(crate) fn request(
    owner: String,
    text: String,
    guard: &RequestGuard,
    review: impl Fn(String) -> bool,
    progress: impl Fn(String) -> bool,
) -> Result<Response, String> {
    if guard.closed.load(Ordering::Acquire) {
        return Err("Stopped.".into());
    }
    #[cfg(target_os = "linux")]
    let sway = text.trim_start().strip_prefix("sway ");
    let text = commands::request_text(&text);
    if text.eq_ignore_ascii_case("stop") {
        stop();
        return Ok(Response {
            message: "Stopped.".into(),
            preview: None,
            metadata: None,
        });
    }
    if !enabled() || owner.is_empty() || text.is_empty() || text.len() > 65536 {
        return Err("Disabled or invalid Assist request.".into());
    }
    let root = crate::config::data_dir().join("assist");
    if text.eq_ignore_ascii_case("pause") || text.eq_ignore_ascii_case("resume") {
        let message = if text.eq_ignore_ascii_case("pause") {
            set_paused(true)?;
            "Assist paused."
        } else {
            set_paused(false)?;
            "Assist ready. Start a new request."
        };
        return Ok(Response {
            message: message.into(),
            preview: None,
            metadata: None,
        });
    }
    let mut slot = SESSION
        .try_lock()
        .map_err(|_| "Another Assist task is active.")?;
    let reset = {
        let mut active = ACTIVE.lock().unwrap();
        if guard.closed.load(Ordering::Acquire) {
            return Err("Stopped.".into());
        }
        *active = Some(guard.id);
        CANCEL.swap(false, Ordering::AcqRel)
    };
    let _running = Running;
    if reset {
        *slot = None;
    }
    *PREVIEW.lock().unwrap() = None;
    let _lease = lease(&root)?;
    let epoch = lifecycle::epoch(&root)?;
    if slot
        .as_ref()
        .is_none_or(|s| s.owner != owner || s.epoch != epoch)
    {
        *slot = Some(Session {
            owner,
            epoch,
            ..Default::default()
        });
    }
    let session = slot.as_mut().unwrap();
    session.metadata = None;
    let _lifetime = lifecycle::Lifetime::begin(&root)?;
    check()?;
    // Only direct CLI requests reach this gate. Never interpret planner, workflow
    // or handoff output as a Sway proposal, or mask an uncertain send with "Stopped".
    #[cfg(target_os = "linux")]
    if let Some(command) = sway {
        session.numbers = None;
        session.scroll = None;
        session.planner = None;
        if !session.owner.starts_with("cli:control:") {
            return Err("Sway input requires interactive CLI --control.".into());
        }
        return sway_portal::run(command, review).map(|message| Response {
            message,
            preview: None,
            metadata: None,
        });
    }
    let result = session.execute(text, &root, review, progress);
    if cancelled() || result.is_err() {
        *PREVIEW.lock().unwrap() = None;
        session.numbers = None;
        session.scroll = None;
        session.planner = None;
    }
    check()?;
    // Take the final preview before releasing the session to the next request.
    result.map(|message| Response {
        message,
        preview: preview(),
        metadata: session.metadata.take(),
    })
}

#[cfg(feature = "assist-audio")]
fn duration(value: &str, max: u8) -> Result<u8, String> {
    value
        .parse()
        .ok()
        .filter(|s| (1..=max).contains(s))
        .ok_or_else(|| format!("Specify a duration of 1–{max} seconds."))
}

fn dry_run(root: &std::path::Path, text: &str) -> Result<String, String> {
    let text = commands::request_text(text);
    if let Some(steps) = workflow::resolve(root, text)? {
        return Ok(workflow::redacted_summary("Workflow dry run:", &steps));
    }
    let action = commands::parse(text)?.ok_or("Unknown local action.")?;
    Ok(format!("Dry run only: {}", executor::describe(&action)))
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
        // Keep successful previews local without consuming planner history.
        if let Some(request) = text.strip_prefix("dry run ")
            && !request.starts_with("workflow ")
        {
            return dry_run(root, request);
        }
        if !text.starts_with("follow ")
            && !text.starts_with("serve text ")
            && !matches!(text, "help" | "displays")
        {
            self.planner = None;
        }
        let numbers = self.numbers.take();
        let scroll = self.scroll.take();
        let readonly = self.owner.starts_with("cli:observe:");
        if text == "help" {
            return Ok("displays · display N · observe · controls · show numbers · click N/NAME · point NAME · ask PROMPT · follow text PROMPT · auto GOAL · list workflows · classify · transcribe 3 · duplex 30 · narrate TEXT · portal probe · portal stream · portal record 3 · portal bind X Y · portal guard · stop · pause · resume".into());
        }
        #[cfg(target_os = "linux")]
        if text == "portal probe" && portal::wayland() && !readonly && !handoff {
            return portal::probe(&review);
        }
        #[cfg(target_os = "linux")]
        if text == "portal stream" && portal::wayland() && !readonly && !handoff {
            return portal::stream(&review, &progress);
        }
        if text == "portal record" || text.starts_with("portal record ") {
            #[cfg(target_os = "linux")]
            if portal::wayland() && !readonly && !handoff {
                return portal::record(
                    root,
                    text.strip_prefix("portal record")
                        .unwrap_or_default()
                        .trim(),
                    &review,
                    &progress,
                );
            }
            return Err("Portal recording requires Wayland and interactive control.".into());
        }
        #[cfg(target_os = "linux")]
        if let Some(at) = text.strip_prefix("portal bind ")
            && portal::wayland()
            && !readonly
            && !handoff
        {
            return portal::bind(at, &review);
        }
        #[cfg(target_os = "linux")]
        if text == "portal guard" && portal::wayland() && !readonly && !handoff {
            return portal::monitor();
        }
        #[cfg(target_os = "linux")]
        if portal::wayland()
            && (matches!(text, "displays" | "observe" | "classify") || text.starts_with("read "))
        {
            return portal::observe(text);
        }
        if matches!(text, "portal probe" | "portal guard" | "portal stream") {
            return Err("Portal checks require Wayland and interactive control.".into());
        }
        #[cfg(not(feature = "assist-ocr"))]
        if text == "classify" {
            return Err("Classification requires assist-ocr.".into());
        }
        if let Some(n) = text.strip_prefix("display ") {
            let d: usize = n.parse().map_err(|_| "Use a zero-based display number.")?;
            let displays = platform::Desktop::connect()?.displays()?;
            let (display, bounds) = displays.get(d).ok_or("No such display.")?;
            self.display = Some((d, *bounds));
            return Ok(format!("Selected {display}."));
        }
        if text == "displays" {
            let (displays, bounds): (Vec<_>, Vec<_>) = platform::Desktop::connect()?
                .displays()?
                .into_iter()
                .unzip();
            let message = displays.join("\n");
            self.metadata = Some(Metadata::Screens { displays, bounds });
            return Ok(message);
        }
        #[cfg(unix)]
        if text == "list recordings" {
            return record::manage(root, None, review);
        }
        if readonly
            && !matches!(
                text,
                "observe" | "controls" | "show numbers" | "list workflows" | "classify"
            )
            && !text.starts_with("point ")
            && !text.starts_with("read ")
            && !text.starts_with("list workflow ")
            && !text.starts_with("inspect workflow ")
            && !text.starts_with("dry-run workflow ")
        {
            return Err("This command requires --control.".into());
        }
        #[cfg(unix)]
        if let Some(id) = text.strip_prefix("delete recording ") {
            return record::manage(root, Some(id), review);
        }
        if let Some(answer) = workflow::command(root, text)? {
            return Ok(answer);
        }
        match text.split_whitespace().next() {
            Some("duplex") if !cfg!(feature = "assist-audio") => {
                return Err("Duplex requires assist-audio.".into());
            }
            Some("transcribe") if !cfg!(all(feature = "assist-audio", feature = "assist-ocr")) => {
                return Err("Transcription requires assist-audio and assist-ocr.".into());
            }
            Some("narrate") if !cfg!(all(feature = "assist-audio", feature = "local-voice")) => {
                return Err("Narration requires assist-audio and local-voice.".into());
            }
            _ => {}
        }
        #[cfg(all(feature = "assist-audio", feature = "assist-ocr"))]
        if let Some(value) = text.strip_prefix("transcribe ") {
            let seconds = duration(value, 10)?;
            if !review(format!(
                "Record {seconds}s on the default microphone for on-device transcription? No audio will be sent."
            )) {
                return Err("Microphone declined.".into());
            }
            check()?;
            if !progress(format!(
                "Local transcription · microphone up to {seconds}s. Stop cancels."
            )) {
                return Err("Voice client closed.".into());
            }
            let restart = speech::Restart {
                confirm: &|| {
                    review(format!(
                        "Microphone interrupted. The partial recording was discarded. Stop speaking before approving. Record a fresh {seconds}s locally? Wait for the recording prompt and repeat the entire phrase."
                    ))
                },
                ready: &progress,
            };
            return embedded::local(seconds, restart)
                .map(|s| format!("Voice draft (not executed): {s}"));
        }
        #[cfg(all(feature = "assist-audio", feature = "local-voice"))]
        if let Some(words) = text.strip_prefix("narrate ") {
            if !review(format!(
                "Synthesize “{}” locally and play aloud on the default output?",
                words.escape_debug()
            )) {
                return Err("Speech declined.".into());
            }
            check()?;
            narrate::say(words)?;
            return Ok("Local playback finished.".into());
        }
        #[cfg(feature = "assist-audio")]
        if let Some(value) = text.strip_prefix("duplex ") {
            let seconds = duration(value, 30)?;
            let destination = live::destination()?;
            if !review(format!(
                "Stream the microphone continuously for up to {seconds}s to {destination}, including during audible replies? The server may forward audio. Use headphones: loud speech or echo can interrupt playback. Stop cancels. No tools or actions."
            )) {
                return Err("Duplex voice declined.".into());
            }
            check()?;
            return live::reviewed(seconds, &destination, true, review, progress)
                .map(|s| format!("Voice session (not executed): {s}"));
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
            return live::reviewed(seconds, &destination, false, review, progress)
                .map(|s| format!("Voice reply (not executed): {s}"));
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
            let restart = speech::Restart {
                confirm: &|| {
                    review(format!(
                        "Microphone interrupted. The partial recording was discarded. Stop speaking before approving. Record a fresh {seconds}s and send it to 127.0.0.1:{port}? Wait for the recording prompt and repeat the entire phrase."
                    ))
                },
                ready: &progress,
            };
            return speech::listen(seconds, restart).map(|s| format!("Draft (not executed): {s}"));
        }
        #[cfg(target_os = "linux")]
        if let Some(label) = text.strip_prefix("serve text ") {
            if !self.owner.starts_with("cli:control:") {
                return Err("Start a controlled CLI line session first.".into());
            }
            let client = self
                .planner
                .take()
                .filter(planner::Planner::text_active)
                .ok_or("No active visual task. Start with ask.")?;
            if !review(format!(
                "Serve text session {label:?} to local clients? Each request needs another approval. Stop closes the session."
            )) {
                return Err("Text session declined.".into());
            }
            check()?;
            planner::continuity::serve(root, label, client, |origin, prompt| {
                review(format!(
                    "Share this prompt and prior text with {origin}, and return the answer to a local client? No screenshot or tools. Prompt: {prompt:?}"
                ))
            })?;
            return Ok("Text session closed.".into());
        }
        if let Some(prompt) = text.strip_prefix("follow text ") {
            let client = self
                .planner
                .as_mut()
                .ok_or("No active visual task. Start with ask.")?;
            if !review(format!(
                "Send this text and prior task text to {} without a screenshot? No actions will run.",
                client.origin()
            )) {
                return Err("Text sharing declined.".into());
            }
            check()?;
            return client.follow_up(prompt);
        }
        let steps = workflow::resolve(root, text)?;
        #[cfg(target_os = "linux")]
        if !readonly && portal::wayland() {
            portal::require_input()?;
        }
        let desktop = platform::Desktop::connect()?;
        #[cfg(target_os = "linux")]
        if !self.owner.starts_with("cli:") {
            desktop.exclude_focused_bar()?;
        }
        if handoff {
            executor::pause(3000)?;
        }
        let snapshot = desktop.observe(self.display.map(|(index, _)| index))?;
        if let Some((index, bounds)) = self.display {
            snapshot.check_selection(index, bounds)?;
        }
        if handoff && (snapshot.pid == std::process::id() || snapshot.pid == 0) {
            return Err("Switch to a verified external window during handoff.".into());
        }
        #[cfg(feature = "assist-ocr")]
        if text == "classify" {
            return vision::classify(&snapshot.image);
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
