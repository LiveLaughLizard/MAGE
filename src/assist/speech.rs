//! One explicit microphone request produces a draft, never an action or an approval.
//! The caller must show the local destination before capture and ask for manual review.

#[cfg(feature = "assist-audio")]
static SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(not(feature = "assist-audio"))]
pub fn stream(_seconds: u8, _tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Result<(), String> {
    Err("Microphone capture requires a build with assist-audio.".into())
}

/// Run on a blocking worker. Each message holds 20 ms of mono 24 kHz PCM16 LE.
#[cfg(feature = "assist-audio")]
pub fn stream(seconds: u8, tx: tokio::sync::mpsc::Sender<Vec<u8>>) -> Result<(), String> {
    let _session = SESSION.try_lock().map_err(|_| "Voice capture is busy.")?;
    let duration = duration(seconds)?;
    let mut sent = 0;
    capture(
        duration,
        || tx.is_closed(),
        |clip, rate| send_frames(clip, rate, &mut sent, &tx),
    )?;
    Ok(())
}

#[cfg(not(feature = "assist-audio"))]
pub fn listen(_seconds: u8) -> Result<String, String> {
    Err("Microphone capture requires a build with assist-audio.".into())
}

#[cfg(feature = "assist-audio")]
pub fn listen(seconds: u8) -> Result<String, String> {
    let _session = SESSION.try_lock().map_err(|_| "Voice capture is busy.")?;
    let duration = duration(seconds)?;
    check_idle()?;
    let url = endpoint(&std::env::var("MAGE_ASSIST_WHISPER_PORT").unwrap_or_default())?;
    let (clip, rate) = capture(duration, || false, |_, _| Ok(()))?;
    let samples = resample(&clip.read(), rate);
    check_idle()?;
    if !audible(&samples) {
        return Err("No speech detected.".into());
    }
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
fn check_idle() -> Result<(), String> {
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
        (0..self.samples.len()).map(|i| self.sample(i)).collect()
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
fn capture(
    duration: std::time::Duration,
    closed: impl Fn() -> bool,
    mut consume: impl FnMut(&Clip, u32) -> Result<(), String>,
) -> Result<(std::sync::Arc<Clip>, u32), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};

    let check = || -> Result<(), String> {
        if closed() {
            return Err("Voice capture cancelled.".into());
        }
        check_idle()
    };
    check()?;
    let device = cpal::default_host()
        .default_input_device()
        .ok_or("No default microphone is available.")?;
    let supported = device.default_input_config().map_err(|e| e.to_string())?;
    let config = supported.config();
    let rate = config.sample_rate;
    let channels = usize::from(config.channels);
    if !(8_000..=192_000).contains(&rate) || channels == 0 {
        return Err("Unsupported microphone configuration.".into());
    }
    let limit = rate as usize * duration.as_secs() as usize;
    let clip = Arc::new(Clip::new(limit));
    let writer = clip.clone();
    let failed = Arc::new(AtomicBool::new(false));
    let malformed = failed.clone();
    let errors = failed.clone();
    macro_rules! input {
        ($t:ty) => {
            device.build_input_stream::<$t, _, _>(
                config,
                move |data: &[$t], _| {
                    if !data.len().is_multiple_of(channels) {
                        malformed.store(true, Ordering::Relaxed);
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
                move |_| {
                    errors.store(true, Ordering::Relaxed);
                },
                None,
            )
        };
    }
    check()?;
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => input!(f32),
        cpal::SampleFormat::I16 => input!(i16),
        cpal::SampleFormat::U16 => input!(u16),
        cpal::SampleFormat::I32 => input!(i32),
        _ => return Err("Unsupported microphone sample format.".into()),
    }
    .map_err(|e| e.to_string())?;
    check()?;
    stream.play().map_err(|e| e.to_string())?;
    // Allow device startup latency, never extra samples beyond the requested clip.
    let deadline = Instant::now() + duration + Duration::from_millis(500);
    loop {
        check()?;
        if failed.load(Ordering::Relaxed) {
            return Err("Microphone stream failed.".into());
        }
        if clip.available() == limit {
            drop(stream);
            check()?;
            if failed.load(Ordering::Relaxed) {
                return Err("Microphone stream failed.".into());
            }
            consume(&clip, rate)?;
            return Ok((clip, rate));
        }
        if Instant::now() >= deadline {
            return Err("The microphone stopped delivering samples.".into());
        }
        consume(&clip, rate)?;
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
fn draft(text: &str) -> Result<String, String> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_control) {
        return Err("No usable voice transcript.".into());
    }
    Ok(text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(listen(1).unwrap_err().contains("assist-audio"));
        assert!(
            stream(1, tokio::sync::mpsc::channel(1).0)
                .unwrap_err()
                .contains("assist-audio")
        );
    }
}
