//! One explicit microphone request produces a draft, never an action or an approval.
//! The caller must show the local destination before capture and ask for manual review.

#[cfg(feature = "assist-audio")]
pub(super) static SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

// ALSA can choose a multi-second default period. Request a 40 ms period
// instead so Stop, device monitoring and barge-in work between callbacks.
#[cfg(feature = "assist-audio")]
pub(super) fn stream_config(supported: &cpal::SupportedStreamConfig) -> cpal::StreamConfig {
    #[cfg(not(target_os = "linux"))]
    return supported.config();
    #[cfg(target_os = "linux")]
    {
        let mut config = supported.config();
        let frames = (config.sample_rate / 25).max(1);
        config.buffer_size = cpal::BufferSize::Fixed(match supported.buffer_size() {
            cpal::SupportedBufferSize::Range { min, max } if min <= max => frames.clamp(*min, *max),
            _ => frames,
        });
        config
    }
}

// Some backends stop calling us without reporting an error on unplug. Track
// callbacks, not signal level: silence is valid on both input and output.
#[cfg(any(feature = "assist-audio", test))]
pub(super) struct DeviceHealth {
    start: std::time::Instant,
    last_ms: std::sync::atomic::AtomicUsize,
    failed: std::sync::atomic::AtomicBool,
    interrupted: std::sync::atomic::AtomicBool,
}

#[cfg(any(feature = "assist-audio", test))]
impl Default for DeviceHealth {
    fn default() -> Self {
        Self {
            start: std::time::Instant::now(),
            // Stream setup time does not count toward callback starvation.
            last_ms: usize::MAX.into(),
            failed: false.into(),
            interrupted: false.into(),
        }
    }
}

#[cfg(any(feature = "assist-audio", test))]
impl DeviceHealth {
    const STALL_MS: usize = 2000;

    // Retry a busy device once, only before any audio has flowed. The worker
    // must recheck cancellation and the original default before retrying.
    #[cfg(feature = "assist-audio")]
    pub(super) fn open<T>(
        &self,
        check: impl Fn() -> Result<(), String>,
        mut build: impl FnMut() -> Result<T, cpal::Error>,
    ) -> Result<T, String> {
        check()?;
        let stream = match build() {
            Err(e) if e.kind() == cpal::ErrorKind::DeviceBusy => {
                std::thread::sleep(std::time::Duration::from_millis(50));
                check()?;
                if self.failed()
                    || self.last_ms.load(std::sync::atomic::Ordering::Acquire) != usize::MAX
                {
                    return Err(e.to_string());
                }
                build()
            }
            result => result,
        }
        .map_err(|e| e.to_string())?;
        check()?;
        Ok(stream)
    }

    pub(super) fn fail(&self) {
        self.failed
            .store(true, std::sync::atomic::Ordering::Release);
    }

    // CPAL recovers a Linux playback underrun by preparing the device again.
    // Never replay lost speech. Allow one glitch, but retain the stall deadline
    // and fail on a second underrun. Never bridge a gap in microphone samples.
    #[cfg(feature = "assist-audio")]
    pub(super) fn output_error(&self, kind: cpal::ErrorKind, recovered: &mut bool) {
        match kind {
            cpal::ErrorKind::RealtimeDenied => (),
            #[cfg(target_os = "linux")]
            cpal::ErrorKind::Xrun if !*recovered => *recovered = true,
            _ => self.stream_error(kind),
        }
    }

    #[cfg(feature = "assist-audio")]
    fn stream_error(&self, kind: cpal::ErrorKind) {
        match kind {
            cpal::ErrorKind::StreamInvalidated | cpal::ErrorKind::DeviceBusy => {
                self.interrupted
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            _ => self.fail(),
        }
    }

    pub(super) fn failed(&self) -> bool {
        self.failed.load(std::sync::atomic::Ordering::Acquire)
            || self.interrupted.load(std::sync::atomic::Ordering::Acquire)
    }

    pub(super) fn progress(&self) {
        // A late callback must not erase a stall between worker polls.
        let now = self.start.elapsed().as_millis() as usize;
        let last = self.last_ms.swap(now, std::sync::atomic::Ordering::AcqRel);
        if now.saturating_sub(last) >= Self::STALL_MS {
            self.fail();
        }
    }

    // Only probe defaults on the worker. A backend may expose a stable alias
    // rather than the physical route, so keep checking callback progress too.
    pub(super) fn check_default<T: Eq>(
        &self,
        device: &str,
        expected: &T,
        current: Option<T>,
    ) -> Result<(), String> {
        if current.as_ref() != Some(expected) {
            self.fail();
            return Err(format!("{device} changed or became unavailable."));
        }
        self.check(device)
    }

    pub(super) fn check(&self, device: &str) -> Result<(), String> {
        self.check_stall();
        if self.failed() {
            return Err(format!("{device} stream failed or stopped responding."));
        }
        Ok(())
    }

    fn check_stall(&self) {
        let last = self.last_ms.load(std::sync::atomic::Ordering::Acquire);
        if (self.start.elapsed().as_millis() as usize).saturating_sub(last) >= Self::STALL_MS {
            self.fail();
        }
    }
}

// A retired callback keeps its own muted health record. It cannot report
// progress for the replacement or consume any more queued speech.
#[cfg(feature = "assist-audio")]
pub(super) struct Active<T> {
    stream: Option<T>,
    pub(super) health: std::sync::Arc<DeviceHealth>,
    replaced: bool,
}

#[cfg(feature = "assist-audio")]
impl<T> Active<T> {
    pub(super) fn start(
        check: impl Fn(&DeviceHealth) -> Result<(), String>,
        mut build: impl FnMut(std::sync::Arc<DeviceHealth>) -> Result<T, cpal::Error>,
        play: impl FnOnce(&T) -> Result<(), cpal::Error>,
    ) -> Result<Self, String> {
        let health = std::sync::Arc::new(DeviceHealth::default());
        let stream = health.open(|| check(&health), || build(health.clone()))?;
        play(&stream).map_err(|e| e.to_string())?;
        health.progress();
        Ok(Self {
            stream: Some(stream),
            health,
            replaced: false,
        })
    }

    pub(super) fn poll(
        &mut self,
        name: &str,
        prepare: impl FnOnce() -> Result<(), String>,
        check: impl Fn(&DeviceHealth) -> Result<(), String>,
        build: impl FnOnce(std::sync::Arc<DeviceHealth>) -> Result<T, cpal::Error>,
        play: impl FnOnce(&T) -> Result<(), cpal::Error>,
    ) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        if self.health.check(name).is_ok() {
            return Ok(());
        }
        drop(self.stream.take());
        if self.replaced
            || self.health.failed.load(Ordering::Acquire)
            || !self.health.interrupted.load(Ordering::Acquire)
        {
            return Err(format!("{name} interrupted. Start a new session."));
        }
        self.replaced = true;
        // Human review must not count against the new stream's stall timer.
        prepare()?;
        // Revalidate the original route and cancellation on both sides of
        // the build. Do not nest startup retries inside active recovery.
        let fresh = std::sync::Arc::new(DeviceHealth::default());
        check(&fresh)?;
        let stream = build(fresh.clone()).map_err(|e| e.to_string())?;
        check(&fresh)?;
        play(&stream).map_err(|e| e.to_string())?;
        fresh.progress();
        self.stream = Some(stream);
        self.health = fresh;
        self.health.check(name)
    }
}

#[cfg(not(feature = "assist-audio"))]
pub fn stream(_seconds: u8, _tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Result<(), String> {
    Err("Microphone capture requires a build with assist-audio.".into())
}

/// Run on a blocking worker. Each message holds 20 ms of mono 24 kHz PCM16 LE.
#[cfg(feature = "assist-audio")]
pub fn stream(
    seconds: u8,
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    device: cpal::DeviceId,
) -> Result<(), String> {
    let _session = SESSION.try_lock().map_err(|_| "Voice capture is busy.")?;
    let duration = duration(seconds)?;
    stream_for(duration, tx, device)
}

#[cfg(feature = "assist-audio")]
pub(super) fn stream_for(
    duration: std::time::Duration,
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    device: cpal::DeviceId,
) -> Result<(), String> {
    let mut sent = 0;
    let result = capture(
        duration,
        || tx.is_closed(),
        None,
        Some(&device),
        |clip, rate, _| send_frames(clip, rate, &mut sent, &tx),
    );
    if tx.is_closed() {
        // The receiver owns the deadline and Stop; it may shut down mid-frame.
        return Ok(());
    }
    result.map(|_| ())
}

#[cfg(not(feature = "assist-audio"))]
pub fn listen(_seconds: u8, _restart: Restart<'_>) -> Result<String, String> {
    Err("Microphone capture requires a build with assist-audio.".into())
}

#[cfg(feature = "assist-audio")]
pub(super) fn local_clip(seconds: u8, restart: Option<Restart<'_>>) -> Result<Vec<f32>, String> {
    let duration = duration(seconds)?;
    check_idle()?;
    let (clip, rate) = capture(duration, || false, restart, None, |_, _, _| Ok(()))?;
    let samples = resample(&clip.read(), rate);
    check_idle()?;
    if !audible(&samples) {
        return Err("No speech detected.".into());
    }
    Ok(samples)
}

#[cfg_attr(not(feature = "assist-audio"), allow(dead_code))]
#[derive(Clone, Copy)]
pub(super) struct Restart<'a> {
    pub(super) confirm: &'a dyn Fn() -> bool,
    pub(super) ready: &'a dyn Fn(String) -> bool,
}

#[cfg(feature = "assist-audio")]
pub fn listen(seconds: u8, restart: Restart<'_>) -> Result<String, String> {
    let _session = SESSION.try_lock().map_err(|_| "Voice capture is busy.")?;
    let url = endpoint(&std::env::var("MAGE_ASSIST_WHISPER_PORT").unwrap_or_default())?;
    let samples = local_clip(seconds, Some(restart))?;
    let text = crate::runtime::block_on(async {
        tokio::select! {
            result = transcribe(&url, wav(&samples)) => result,
            _ = async {
                while !super::cancelled() {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            } => Err("Voice capture cancelled.".into()),
        }
    })?;
    check_idle()?;
    draft(&text)
}

#[cfg(any(feature = "assist-audio", test))]
fn endpoint(port: &str) -> Result<String, String> {
    let port = port.parse::<std::num::NonZeroU16>().map_err(
        |_| "Set MAGE_ASSIST_WHISPER_PORT to opt in to an external Whisper service on 127.0.0.1.",
    )?;
    Ok(format!("http://127.0.0.1:{port}/inference"))
}

#[cfg(feature = "assist-audio")]
async fn transcribe(url: &str, clip: Vec<u8>) -> Result<String, String> {
    use reqwest::multipart::{Form, Part};
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| e.to_string())?;
    let form = Form::new()
        .text("response_format", "json")
        .part("file", Part::bytes(clip).file_name("command.wav"));
    check_idle()?;
    let mut response = client
        .post(url)
        .multipart(form)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("Whisper returned {}.", response.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > 64 * 1024 {
            return Err("Whisper response too large.".into());
        }
        body.extend_from_slice(&chunk);
    }
    #[derive(serde::Deserialize)]
    struct Transcript {
        text: String,
    }
    serde_json::from_slice::<Transcript>(&body)
        .map(|result| result.text)
        .map_err(|_| "Invalid Whisper response.".into())
}

#[cfg(any(feature = "assist-audio", test))]
fn duration(seconds: u8) -> Result<std::time::Duration, String> {
    if !(1..=10).contains(&seconds) {
        return Err("Listen for between 1 and 10 seconds.".into());
    }
    Ok(std::time::Duration::from_secs(seconds.into()))
}

#[cfg(feature = "assist-audio")]
pub(super) fn check_idle() -> Result<(), String> {
    if super::cancelled() {
        return Err("Voice capture cancelled.".into());
    }
    #[cfg(feature = "local-voice")]
    if !matches!(
        crate::local_voice::audio::now().1,
        crate::local_voice::audio::Activity::Idle
    ) {
        return Err("Stop other voice playback or recording first.".into());
    }
    Ok(())
}

// A single writer publishes an immutable prefix. The entire bounded recording
// fits, so the callback never waits for the worker or overwrites unread audio.
#[cfg(any(feature = "assist-audio", test))]
struct Clip {
    samples: Vec<std::sync::atomic::AtomicU32>,
    len: std::sync::atomic::AtomicUsize,
}

#[cfg(any(feature = "assist-audio", test))]
impl Clip {
    // Never join recordings across a gap or treat a suffix as a new command.
    #[cfg(feature = "assist-audio")]
    fn restart<'a>(&self, review: Option<Restart<'a>>) -> Result<Option<Restart<'a>>, String> {
        if self.available() == 0 {
            return Ok(None);
        }
        // Only buffered dictation may restart in place. Streaming must close the socket first.
        let Some(review) = review else {
            return Err(INTERRUPTED.into());
        };
        self.len.store(0, std::sync::atomic::Ordering::Release);
        if !(review.confirm)() {
            return Err("Microphone restart declined.".into());
        }
        Ok(Some(review))
    }

    fn new(limit: usize) -> Self {
        Self {
            samples: (0..limit).map(|_| 0.into()).collect(),
            len: 0.into(),
        }
    }

    fn append(&self, input: impl Iterator<Item = f32>) {
        use std::sync::atomic::Ordering;
        let mut n = self.len.load(Ordering::Relaxed);
        for (slot, value) in self.samples[n..].iter().zip(input) {
            slot.store(value.to_bits(), Ordering::Relaxed);
            n += 1;
        }
        self.len.store(n, Ordering::Release);
    }

    fn available(&self) -> usize {
        self.len.load(std::sync::atomic::Ordering::Acquire)
    }

    fn sample(&self, index: usize) -> f32 {
        f32::from_bits(self.samples[index].load(std::sync::atomic::Ordering::Relaxed))
    }

    #[cfg(feature = "assist-audio")]
    fn read(&self) -> Vec<f32> {
        (0..self.available()).map(|i| self.sample(i)).collect()
    }
}

#[cfg(any(feature = "assist-audio", test))]
fn send_frames(
    clip: &Clip,
    rate: u32,
    sent: &mut u64,
    tx: &tokio::sync::mpsc::Sender<Vec<u8>>,
) -> Result<(), String> {
    use tokio::sync::mpsc::error::TrySendError;
    let available = clip.available();
    let rate = u64::from(rate);
    // Absolute sample positions keep fractional rates aligned across callbacks.
    while (*sent + 480) * rate <= available as u64 * 24_000 {
        let mut frame = Vec::with_capacity(960);
        for i in *sent..*sent + 480 {
            let position = i * rate;
            let low = (position / 24_000) as usize;
            let fraction = position % 24_000;
            if fraction != 0 && low + 1 == available && available < clip.samples.len() {
                return Ok(());
            }
            let a = clip.sample(low);
            let b = clip.sample((low + 1).min(available - 1));
            let sample = a + (b - a) * (fraction as f32 / 24_000.0);
            if !sample.is_finite() {
                return Err("Invalid microphone sample.".into());
            }
            frame.extend(((sample * 32768.0) as i16).to_le_bytes());
        }
        tx.try_send(frame).map_err(|e| match e {
            TrySendError::Full(_) => "Microphone stream overflow.",
            TrySendError::Closed(_) => "Voice capture cancelled.",
        })?;
        *sent += 480;
    }
    Ok(())
}

#[cfg(feature = "assist-audio")]
pub(super) const INTERRUPTED: &str = "Microphone interrupted. Start a new recording.";

#[cfg(all(test, feature = "assist-audio"))]
pub(super) static INTERRUPT_STREAM: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(feature = "assist-audio")]
fn capture(
    duration: std::time::Duration,
    closed: impl Fn() -> bool,
    restart: Option<Restart<'_>>,
    expected: Option<&cpal::DeviceId>,
    mut consume: impl FnMut(&Clip, u32, &DeviceHealth) -> Result<(), String>,
) -> Result<(std::sync::Arc<Clip>, u32), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    let check = || -> Result<(), String> {
        if closed() {
            return Err("Voice capture cancelled.".into());
        }
        check_idle()
    };
    check()?;
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or("No default microphone is available.")?;
    let id = device.id().map_err(|_| "Cannot identify the microphone.")?;
    if expected.is_some_and(|expected| expected != &id) {
        return Err("Microphone changed. Review it again.".into());
    }
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = stream_config(&supported);
    let rate = config.sample_rate;
    let channels = usize::from(config.channels);
    if !(8_000..=192_000).contains(&rate) || !(1..=8).contains(&channels) {
        return Err("Unsupported microphone configuration.".into());
    }
    let limit = rate as usize * duration.as_secs() as usize;
    let clip = Arc::new(Clip::new(limit));
    // Do not assume backend teardown joins an in-flight input callback.
    let writing = Arc::new(std::sync::Mutex::new(()));
    let check_device = |health: &DeviceHealth| {
        let current = host.default_input_device().and_then(|d| d.id().ok());
        health.check_default("Microphone", &id, current)
    };
    macro_rules! input {
        ($t:ty, $health:ident) => {{
            let writer = clip.clone();
            let writing = writing.clone();
            let callback = $health.clone();
            let errors = $health.clone();
            device.build_input_stream::<$t, _, _>(
                config,
                move |data: &[$t], _| {
                    if !data.len().is_multiple_of(channels) {
                        callback.fail();
                        return;
                    }
                    if data.is_empty() {
                        return;
                    }
                    callback.progress();
                    let Ok(_guard) = writing.try_lock() else {
                        callback.fail();
                        return;
                    };
                    if callback.failed() {
                        return;
                    }
                    writer.append(data.chunks_exact(channels).map(|frame| {
                        let sum = frame
                            .iter()
                            .map(|s| cpal::Sample::to_sample::<f32>(*s))
                            .sum::<f32>();
                        sum / channels as f32
                    }));
                },
                move |error| {
                    if error.kind() != cpal::ErrorKind::RealtimeDenied {
                        errors.stream_error(error.kind());
                    }
                },
                Some(Duration::from_secs(2)),
            )
        }};
    }
    let ready = |health: &DeviceHealth| {
        check()?;
        check_device(health)?;
        check()
    };
    let build = |health: Arc<DeviceHealth>| match supported.sample_format() {
        cpal::SampleFormat::F32 => input!(f32, health),
        cpal::SampleFormat::I16 => input!(i16, health),
        cpal::SampleFormat::U16 => input!(u16, health),
        cpal::SampleFormat::I32 => input!(i32, health),
        _ => Err(cpal::ErrorKind::UnsupportedConfig.into()),
    };
    let mut active = Active::start(ready, build, StreamTrait::play)?;
    let mut last_probe = Instant::now();
    // Allow device startup latency, never extra samples beyond the requested clip.
    let budget = duration + Duration::from_millis(500);
    let mut deadline = Instant::now() + budget;
    loop {
        check()?;
        let mut restarted = None;
        active.poll(
            "Microphone",
            || {
                check()?;
                let _guard = writing.try_lock().map_err(|_| "Microphone interrupted.")?;
                restarted = clip.restart(restart)?;
                Ok(())
            },
            ready,
            build,
            StreamTrait::play,
        )?;
        if let Some(review) = restarted {
            check()?;
            if !(review.ready)("Recording again. Repeat the entire phrase now.".into()) {
                return Err("Voice client closed.".into());
            }
            deadline = Instant::now() + budget;
        }
        if clip.available() == limit {
            drop(active.stream.take());
            ready(&active.health)?;
            consume(&clip, rate, &active.health)?;
            return Ok((clip, rate));
        }
        if last_probe.elapsed() >= Duration::from_millis(500) {
            check_device(&active.health)?;
            last_probe = Instant::now();
            check()?;
        }
        if Instant::now() >= deadline {
            return Err("The microphone stopped delivering samples.".into());
        }
        consume(&clip, rate, &active.health)?;
        #[cfg(test)]
        if expected.is_some()
            && clip.available() >= rate as usize / 5
            && INTERRUPT_STREAM.swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            active
                .health
                .stream_error(cpal::ErrorKind::StreamInvalidated);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(any(feature = "assist-audio", test))]
fn resample(clip: &[f32], rate: u32) -> Vec<f32> {
    let step = rate as f64 / 16_000.0;
    (0..(clip.len() as f64 / step) as usize)
        .map(|i| {
            let at = i as f64 * step;
            let low = at as usize;
            let high = (low + 1).min(clip.len() - 1);
            clip[low] + (clip[high] - clip[low]) * at.fract() as f32
        })
        .collect()
}

#[cfg(any(feature = "assist-audio", test))]
fn wav(samples: &[f32]) -> Vec<u8> {
    let len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + len as usize);
    out.extend(b"RIFF");
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(16_000u32.to_le_bytes());
    out.extend(32_000u32.to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(len.to_le_bytes());
    for s in samples {
        out.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

#[cfg(any(feature = "assist-audio", test))]
fn audible(samples: &[f32]) -> bool {
    // Require at least 100 ms above the silence floor in 20 ms blocks at 16 kHz.
    samples.iter().all(|s| s.is_finite())
        && samples
            .as_chunks::<320>()
            .0
            .iter()
            .filter(|frame| frame.iter().map(|s| s * s).sum::<f32>() > 320.0 * 0.005_f32.powi(2))
            .nth(4)
            .is_some()
}

#[cfg(any(feature = "assist-audio", test))]
pub(super) fn draft(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err("No usable voice transcript.".into());
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "assist-audio")]
    #[test]
    #[ignore = "Run tests/assist-ctc.sh --retake with an isolated PulseAudio monitor."]
    fn private_microphone_retake() {
        use std::cell::Cell;
        assert_eq!(
            std::env::var("PULSE_SOURCE").as_deref(),
            Ok("private.monitor")
        );
        assert_eq!(std::env::var("MAGE_TEST_RETAKE").as_deref(), Ok("1"));
        let phase = Cell::new(0);
        let restart = Restart {
            confirm: &|| {
                assert_eq!(phase.replace(2), 1);
                true
            },
            ready: &|_| {
                assert_eq!(phase.replace(3), 2);
                true
            },
        };
        // Use real callbacks for both clips. Inject only the device error,
        // after a quarter second of the first clip has actually arrived.
        let (clip, rate) = capture(
            std::time::Duration::from_secs(1),
            || false,
            Some(restart),
            None,
            |clip, rate, health| {
                if phase.get() == 0 && clip.available() >= rate as usize / 4 {
                    phase.set(1);
                    health.stream_error(cpal::ErrorKind::StreamInvalidated);
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(phase.get(), 3);
        assert_eq!(clip.available(), rate as usize);
        let expected = wav(&vec![0.0; 16_000]);
        assert!(wav(&resample(&clip.read(), rate)) == expected);
    }

    #[cfg(feature = "assist-audio")]
    #[test]
    fn reviewed_microphone_restart_matches_only_a_clean_second_recording() {
        use std::cell::Cell;
        let fresh = (0..960).map(|i| i as f32 / 960.0).collect::<Vec<_>>();
        let clean = wav(&resample(&fresh, 48_000));
        for prefix in [0, 1, 479, 480, 959, 960] {
            let clip = Clip::new(fresh.len());
            clip.append(std::iter::repeat_n(-1.0, prefix));
            let mut active = Active::start(|_| Ok(()), |_| Ok(()), |_| Ok(())).unwrap();
            let retired = active.health.clone();
            retired.stream_error(cpal::ErrorKind::StreamInvalidated);
            let reviewed = Cell::new(false);
            let review = Restart {
                confirm: &|| {
                    assert!(clip.read().is_empty());
                    assert!(!reviewed.replace(true));
                    true
                },
                ready: &|_| true,
            };
            active
                .poll(
                    "Microphone",
                    || {
                        assert_eq!(clip.restart(Some(review))?.is_some(), prefix != 0);
                        Ok(())
                    },
                    |_| Ok(()),
                    |_| {
                        assert_eq!(reviewed.get(), prefix != 0);
                        assert!(retired.failed());
                        Ok(())
                    },
                    |_| {
                        clip.append(fresh.iter().copied());
                        Ok(())
                    },
                )
                .unwrap();
            assert_eq!(wav(&resample(&clip.read(), 48_000)), clean);
        }
    }

    #[cfg(feature = "assist-audio")]
    #[test]
    fn declined_restart_or_stop_during_review_never_opens_another_stream() {
        for approve in [false, true] {
            let mut active = Active::start(|_| Ok(()), |_| Ok(()), |_| Ok(())).unwrap();
            let clip = Clip::new(2);
            clip.append([0.5].into_iter());
            active.health.stream_error(cpal::ErrorKind::DeviceBusy);
            let review = Restart {
                confirm: &|| approve,
                ready: &|_| unreachable!(),
            };
            let result = active.poll(
                "Microphone",
                || clip.restart(Some(review)).map(|_| ()),
                |_| Err("Stopped.".into()),
                |_| unreachable!(),
                |_| unreachable!(),
            );
            assert!(clip.read().is_empty());
            assert_eq!(result.unwrap_err() == "Stopped.", approve);
        }
    }

    #[cfg(feature = "assist-audio")]
    #[test]
    fn active_recovery_rechecks_route_and_cancellation_and_never_retries_twice() {
        use cpal::ErrorKind::{DeviceBusy, StreamInvalidated};
        for fault in ["cancel", "changed", "missing", "busy", "second"] {
            let mut active = Active::start(|_| Ok(()), |_| Ok(()), |_| Ok(())).unwrap();
            let retired = active.health.clone();
            retired.stream_error(StreamInvalidated);
            let built = std::cell::Cell::new(false);
            let mut played = false;
            let result = active.poll(
                "Audio",
                || Ok(()),
                |health| {
                    let current = match fault {
                        "missing" => None,
                        "changed" if built.get() => Some(2),
                        "cancel" if built.get() => return Err("Cancelled.".into()),
                        _ => Some(1),
                    };
                    health.check_default("Audio", &1, current)
                },
                |_| {
                    assert!(!built.replace(true));
                    if fault == "busy" {
                        return Err(DeviceBusy.into());
                    }
                    Ok(())
                },
                |_| {
                    played = true;
                    Ok(())
                },
            );
            assert_eq!(built.get(), fault != "missing");
            assert_eq!(played, fault == "second");
            assert_eq!(result.is_ok(), played);
            if played {
                retired.fail();
                active.health.check("Audio").unwrap();
                active.health.stream_error(DeviceBusy);
            }
            assert!(
                active
                    .poll(
                        "Audio",
                        || unreachable!(),
                        |_| Ok(()),
                        |_| unreachable!(),
                        |_| unreachable!()
                    )
                    .is_err()
            );
        }
    }

    #[cfg(feature = "assist-audio")]
    #[test]
    fn interrupted_capture_matches_clean_input_or_ends_without_appending_a_suffix() {
        let record = |fault: Option<usize>| {
            let clip = Clip::new(960);
            let mut active = Active::start(|_| Ok(()), |_| Ok(()), |_| Ok(())).unwrap();
            if let Some(prefix) = fault {
                clip.append(std::iter::repeat_n(0.25, prefix));
                active
                    .health
                    .stream_error(cpal::ErrorKind::StreamInvalidated);
                let result = active.poll(
                    "Microphone",
                    || clip.restart(None).map(|_| ()),
                    |_| Ok(()),
                    |_| {
                        assert_eq!(prefix, 0);
                        Ok(())
                    },
                    |_| Ok(()),
                );
                if prefix != 0 {
                    assert!(result.is_err());
                    assert_eq!(clip.available(), prefix);
                    return None;
                }
                result.unwrap();
            }
            clip.append((0..960).map(|i| i as f32 / 960.0));
            let (tx, mut rx) = tokio::sync::mpsc::channel(2);
            send_frames(&clip, 24_000, &mut 0, &tx).unwrap();
            Some([rx.try_recv().unwrap(), rx.try_recv().unwrap()])
        };
        assert_eq!(record(Some(0)), record(None));
        for prefix in [1, 479, 480, 959] {
            assert!(record(Some(prefix)).is_none());
        }
    }

    #[cfg(feature = "assist-audio")]
    #[test]
    fn only_a_busy_device_can_retry_once_before_audio_starts() {
        use cpal::ErrorKind::{DeviceBusy, DeviceNotAvailable};
        for (kind, ready, started, attempts, success) in [
            (DeviceBusy, true, false, 2, true),
            (DeviceBusy, false, false, 2, false),
            (DeviceBusy, true, true, 1, false),
            (DeviceNotAvailable, true, false, 1, false),
        ] {
            let health = DeviceHealth::default();
            let mut builds = 0;
            let result = health.open(
                || Ok(()),
                || {
                    builds += 1;
                    if started {
                        health.progress();
                    }
                    if ready && builds > 1 {
                        Ok(())
                    } else {
                        Err(kind.into())
                    }
                },
            );
            assert_eq!(builds, attempts);
            assert_eq!(result.is_ok(), success);
        }
    }

    #[cfg(feature = "assist-audio")]
    #[test]
    fn default_change_during_backoff_prevents_a_second_open() {
        let health = DeviceHealth::default();
        let builds = std::cell::Cell::new(0);
        let result = health.open::<()>(
            || health.check_default("Microphone", &0, Some(builds.get())),
            || {
                builds.set(builds.get() + 1);
                Err(cpal::ErrorKind::DeviceBusy.into())
            },
        );
        assert!(result.is_err());
        assert_eq!(builds.get(), 1);
        assert!(health.failed());
    }

    #[cfg(all(feature = "assist-audio", target_os = "linux"))]
    #[test]
    fn audio_period_respects_hardware_limits() {
        use cpal::{BufferSize, SampleFormat, SupportedBufferSize, SupportedStreamConfig};
        for (bounds, expected) in [
            (SupportedBufferSize::Unknown, 1920),
            (SupportedBufferSize::Range { min: 64, max: 512 }, 512),
            (
                SupportedBufferSize::Range {
                    min: 2048,
                    max: 4096,
                },
                2048,
            ),
        ] {
            let output = SupportedStreamConfig::new(2, 48_000, bounds, SampleFormat::F32);
            assert_eq!(
                stream_config(&output).buffer_size,
                BufferSize::Fixed(expected)
            );
        }
    }

    #[cfg(all(feature = "assist-audio", target_os = "linux"))]
    #[test]
    fn one_playback_underrun_can_recover_without_resetting_progress() {
        let health = DeviceHealth::default();
        let mut recovered = false;
        health.output_error(cpal::ErrorKind::RealtimeDenied, &mut recovered);
        assert!(!recovered && !health.failed());
        health.output_error(cpal::ErrorKind::Xrun, &mut recovered);
        assert!(recovered && !health.failed());
        health.output_error(cpal::ErrorKind::Xrun, &mut recovered);
        health.progress();
        assert!(health.failed());
        let unplugged = DeviceHealth::default();
        unplugged.output_error(cpal::ErrorKind::DeviceNotAvailable, &mut false);
        assert!(unplugged.failed());
    }

    #[test]
    fn device_loss_is_terminal_even_if_callbacks_resume() {
        let health = DeviceHealth {
            start: std::time::Instant::now() - std::time::Duration::from_secs(3),
            last_ms: 0.into(),
            ..DeviceHealth::default()
        };
        assert!(health.check("Microphone").is_err());
        health.progress();
        assert!(health.check("Microphone").is_err());
        let fresh = DeviceHealth::default();
        fresh.progress();
        assert!(fresh.check("Microphone").is_ok());
        fresh.fail();
        assert!(fresh.check("Microphone").is_err());
    }

    #[test]
    fn late_callback_cannot_hide_starvation_between_checks() {
        let health = DeviceHealth {
            start: std::time::Instant::now() - std::time::Duration::from_secs(3),
            last_ms: 0.into(),
            ..DeviceHealth::default()
        };
        health.progress();
        assert!(health.failed());
        assert!(health.check("Microphone").is_err());
    }

    #[test]
    fn changing_or_losing_the_default_requires_a_new_session() {
        for current in [Some(2), None] {
            let health = DeviceHealth::default();
            health.check_default("Microphone", &1, Some(1)).unwrap();
            assert!(health.check_default("Microphone", &1, current).is_err());
            health.progress();
            assert!(health.check_default("Microphone", &1, Some(1)).is_err());
        }
    }

    #[test]
    fn streaming_stays_aligned_across_callbacks_and_stops_at_the_limit() {
        for rate in [8_000, 22_050, 24_000, 44_100, 48_000, 192_000] {
            let clip = Clip::new(rate);
            let (tx, mut rx) = tokio::sync::mpsc::channel(50);
            let mut sent = 0;
            for start in (0..rate).step_by(317) {
                clip.append((start..start + 317).map(|i| i as f32 / rate as f32 - 0.5));
                send_frames(&clip, rate as u32, &mut sent, &tx).unwrap();
                if start >= rate / 2 {
                    assert!(sent > 0);
                }
            }
            assert_eq!(clip.available(), rate);
            assert_eq!(sent, 24_000);
            for i in 0..50 {
                let bytes = rx.try_recv().unwrap();
                assert_eq!(bytes.len(), 960);
                let first = i16::from_le_bytes([bytes[0], bytes[1]]);
                let expected = ((i as f32 / 50.0 - 0.5) * 32768.0) as i16;
                assert!(first.abs_diff(expected) <= 1);
            }
            assert!(rx.is_empty());
        }
    }

    #[test]
    fn streaming_fails_on_overflow_or_disconnect() {
        let clip = Clip::new(960);
        clip.append(std::iter::repeat(0.5));
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut sent = 0;
        let err = send_frames(&clip, 24_000, &mut sent, &tx).unwrap_err();
        assert!(err.contains("overflow"));
        assert_eq!(sent, 480);
        drop(rx);
        let err = send_frames(&clip, 24_000, &mut sent, &tx).unwrap_err();
        assert!(err.contains("cancelled"));
        assert_eq!(sent, 480);
    }

    #[test]
    fn capture_time_is_bounded() {
        assert!(duration(0).is_err());
        assert_eq!(duration(1).unwrap().as_secs(), 1);
        assert_eq!(duration(10).unwrap().as_secs(), 10);
        assert!(duration(11).is_err());
    }

    #[test]
    fn rejects_silence_clicks_and_invalid_samples() {
        let mut samples = vec![0.0; 1600];
        assert!(!audible(&samples));
        samples[0] = 1.0;
        assert!(!audible(&samples));
        samples.fill(0.02);
        assert!(audible(&samples));
        samples[0] = f32::NAN;
        assert!(!audible(&samples));
    }

    #[test]
    fn transcripts_remain_plain_drafts() {
        assert_eq!(draft("  Yes, send it! ").unwrap(), "Yes, send it!");
        assert!(draft(" \t").is_err());
        assert!(draft("hello\nsend").is_err());
    }

    #[test]
    fn external_service_requires_an_explicit_loopback_port() {
        for value in ["", "0", "65536", "host:80", "80@host"] {
            assert!(endpoint(value).is_err());
        }
        assert_eq!(endpoint("8181").unwrap(), "http://127.0.0.1:8181/inference");
    }

    #[test]
    fn device_rates_produce_mono_pcm_at_sixteen_khz() {
        for rate in [8_000, 44_100, 48_000] {
            let samples = resample(&vec![0.5; rate as usize], rate);
            assert_eq!(samples.len(), 16_000);
            let bytes = wav(&samples);
            assert_eq!(&bytes[24..28], &16_000u32.to_le_bytes());
            assert_eq!(bytes.len(), 32_044);
            assert_eq!(&bytes[44..46], &16_383i16.to_le_bytes());
        }
    }

    #[cfg(not(feature = "assist-audio"))]
    #[test]
    fn disabled_build_refuses_capture() {
        let restart = Restart {
            confirm: &|| unreachable!(),
            ready: &|_| unreachable!(),
        };
        assert!(listen(1, restart).unwrap_err().contains("assist-audio"));
        assert!(
            stream(1, tokio::sync::mpsc::channel(1).0)
                .unwrap_err()
                .contains("assist-audio")
        );
    }
}
