//! The caller must review the exact text, destination and audible playback first.

use super::speech::{Active, DeviceHealth};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::Arc;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const RATE: usize = 24_000;
const MAX_BYTES: usize = RATE * 2 * 30;
const POLL: Duration = Duration::from_millis(20);
static SESSION: Mutex<()> = Mutex::new(());
mod playback;
pub(super) use playback::Playback;

pub fn destination() -> Result<String, String> {
    endpoint(&std::env::var("MAGE_ASSIST_TTS_PORT").unwrap_or_default())
}

fn endpoint(port: &str) -> Result<String, String> {
    let port = port
        .parse::<std::num::NonZeroU16>()
        .map_err(|_| "Set MAGE_ASSIST_TTS_PORT to opt in to a speech service on 127.0.0.1.")?;
    Ok(format!("http://127.0.0.1:{port}/v1/audio/speech"))
}

pub(super) fn validate(text: &str) -> Result<(), String> {
    if text.len() > 512 || text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(
            "Speak one nonempty line of at most 512 bytes without control characters.".into(),
        );
    }
    Ok(())
}

pub(super) fn check_idle() -> Result<(), String> {
    if super::cancelled() {
        return Err("Speech cancelled.".into());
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

pub fn speak(text: &str) -> Result<(), String> {
    let _session = SESSION.try_lock().map_err(|_| "Speech is busy.")?;
    validate(text)?;
    let url = destination()?;
    check_idle()?;
    let samples = crate::runtime::block_on(async {
        tokio::select! {
            result = request(&url, text) => result,
            _ = async {
                while !super::cancelled() {
                    tokio::time::sleep(POLL).await;
                }
            } => Err("Speech cancelled.".into()),
        }
    })?;
    play_locked(samples, None)
}

pub(super) fn play_pcm(samples: Vec<i16>) -> Result<(), String> {
    let _session = SESSION.try_lock().map_err(|_| "Speech is busy.")?;
    play_locked(samples, None)
}

pub(super) fn play_reviewed(samples: Vec<i16>, output: &cpal::DeviceId) -> Result<(), String> {
    let _session = SESSION.try_lock().map_err(|_| "Speech is busy.")?;
    play_locked(samples, Some(output))
}

fn play_locked(samples: Vec<i16>, expected: Option<&cpal::DeviceId>) -> Result<(), String> {
    if samples.is_empty() || samples.len() > MAX_BYTES / 2 {
        return Err("Invalid speech duration.".into());
    }
    check_idle()?;
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("No default audio output.")?;
    if expected.is_some_and(|id| device.id().ok().as_ref() != Some(id)) {
        return Err("Audio device changed. Review it again.".into());
    }
    let supported = device.default_output_config().map_err(|e| e.to_string())?;
    let config = super::speech::stream_config(&supported);
    if !(8_000..=192_000).contains(&config.sample_rate) || !(1..=8).contains(&config.channels) {
        return Err("Unsupported audio output configuration.".into());
    }
    match supported.sample_format() {
        cpal::SampleFormat::F32 => play::<f32>(device, config, samples),
        cpal::SampleFormat::I16 => play::<i16>(device, config, samples),
        cpal::SampleFormat::U16 => play::<u16>(device, config, samples),
        cpal::SampleFormat::I32 => play::<i32>(device, config, samples),
        _ => Err("Unsupported audio output format.".into()),
    }
}

async fn request(url: &str, text: &str) -> Result<Vec<i16>, String> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|_| "Cannot create speech client.")?;
    check_idle()?;
    let mut response = client
        .post(url)
        .json(&serde_json::json!({
            "input": text, "model": "tts-1", "voice": "alloy", "response_format": "pcm"
        }))
        .send()
        .await
        .map_err(|_| "Speech request failed.")?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(format!("Speech service returned {}.", response.status()));
    }
    let mime = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if !matches!(mime, "audio/pcm" | "application/octet-stream") {
        return Err("Expected raw PCM from the speech service.".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Cannot read speech audio.")?
    {
        check_idle()?;
        if chunk.len() > MAX_BYTES - bytes.len() {
            return Err("Speech exceeds 30 seconds.".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    decode(&bytes)
}

fn decode(bytes: &[u8]) -> Result<Vec<i16>, String> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) || bytes.starts_with(b"RIFF") {
        return Err("Invalid speech PCM.".into());
    }
    Ok(bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|s| i16::from_le_bytes([s[0], s[1]]))
        .collect())
}

// Interpolate mono samples at the output rate and attenuate untrusted audio.
fn resample(samples: impl AsRef<[i16]>, rate: usize) -> impl Iterator<Item = f32> {
    let rate = rate as u64;
    (0..samples.as_ref().len() as u64 * rate)
        .step_by(RATE)
        .map(move |pos| {
            let samples = samples.as_ref();
            let i = (pos / rate) as usize;
            let a = f32::from(samples[i]);
            let b = f32::from(samples.get(i + 1).copied().unwrap_or_default());
            (a + (b - a) * ((pos % rate) as f32 / rate as f32)) / 65536.0
        })
}

fn render<T: cpal::SizedSample + cpal::FromSample<f32>>(
    out: &mut [T],
    channels: usize,
    cursor: &Mutex<impl Iterator<Item = f32>>,
    health: &DeviceHealth,
    cancelled: impl Fn() -> bool,
) -> bool {
    out.fill(T::from_sample(0.0));
    if !out.len().is_multiple_of(channels) {
        health.fail();
        return false;
    }
    if !out.is_empty() {
        health.progress();
    }
    let Ok(mut audio) = cursor.try_lock() else {
        return false;
    };
    for frame in out.chunks_mut(channels) {
        if cancelled() || health.failed() {
            break;
        }
        let Some(value) = audio.next() else {
            return true;
        };
        frame.fill(T::from_sample(value));
    }
    false
}

fn play<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: cpal::Device,
    config: cpal::StreamConfig,
    samples: Vec<i16>,
) -> Result<(), String> {
    let host = cpal::default_host();
    let id = device.id().map_err(|_| "Cannot identify audio output.")?;
    let channels = usize::from(config.channels);
    let rate = config.sample_rate as usize;
    let check_device = |health: &DeviceHealth| {
        check_idle()?;
        let current = host.default_output_device().and_then(|d| d.id().ok());
        health.check_default("Speech playback", &id, current)?;
        check_idle()
    };
    // Keep the cursor and drain silence across replacements. Frames handed
    // to the backend are never replayed, even if it lost them.
    let cursor = Arc::new(Mutex::new(
        resample(samples, rate).chain(std::iter::repeat_n(0.0, rate / 5)),
    ));
    let (done, rx) = mpsc::sync_channel(1);
    let build = |health: Arc<DeviceHealth>| {
        let cursor = cursor.clone();
        let done = done.clone();
        let callback = health.clone();
        let failed = health;
        let mut recovered = false;
        device.build_output_stream(
            config,
            move |out: &mut [T], _| {
                if render(out, channels, &cursor, &callback, || {
                    super::CANCEL.load(std::sync::atomic::Ordering::Acquire)
                }) {
                    let _ = done.try_send(());
                }
            },
            move |error| failed.output_error(error.kind(), &mut recovered),
            Some(Duration::from_secs(2)),
        )
    };
    let mut active = Active::start(check_device, build, StreamTrait::play)?;
    let deadline = Instant::now() + Duration::from_secs(35);
    let mut next_check = Instant::now();
    while Instant::now() < deadline {
        check_idle()?;
        active.poll(
            "Speech playback",
            || Ok(()),
            check_device,
            build,
            StreamTrait::play,
        )?;
        if Instant::now() >= next_check {
            check_device(&active.health)?;
            next_check = Instant::now() + Duration::from_millis(500);
        }
        match rx.recv_timeout(POLL) {
            Ok(()) => {
                let health = active.health.clone();
                drop(active);
                return check_device(&health);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            _ => return Err("Speech playback failed.".into()),
        }
    }
    Err("Speech playback timed out.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_loopback_ports() {
        for port in [
            "",
            "0",
            "65536",
            "80/path",
            "80@evil.test",
            "https://example.org",
        ] {
            assert!(endpoint(port).is_err());
        }
        assert_eq!(
            endpoint("8181").unwrap(),
            "http://127.0.0.1:8181/v1/audio/speech"
        );
    }

    #[test]
    fn speech_is_one_bounded_line() {
        for text in ["", "  ", "a\nb", "a\x1b[0m", &"é".repeat(257)] {
            assert!(validate(text).is_err());
        }
        assert!(validate(&"é".repeat(256)).is_ok());
    }

    #[test]
    fn recovering_mid_resample_never_replays_frames_or_advances_on_cancel() {
        let samples = [100, -200, 300, -400, 500];
        let expected: Vec<_> = resample(samples, 44_100).collect();
        for split in 0..=expected.len() {
            let cursor = Mutex::new(resample(samples, 44_100));
            let mut active = Active::start(|_| Ok(()), |_| Ok(()), |_| Ok(())).unwrap();
            let mut out = vec![0.0_f32; expected.len()];
            let old = active.health.clone();
            assert!(!render(&mut out[..split], 1, &cursor, &old, || false));
            old.output_error(cpal::ErrorKind::DeviceBusy, &mut false);
            active
                .poll(
                    "Speech playback",
                    || Ok(()),
                    |_| Ok(()),
                    |_| Ok(()),
                    |_| Ok(()),
                )
                .unwrap();
            let mut muted = [1.0_f32; 2];
            assert!(!render(&mut muted, 1, &cursor, &old, || false));
            assert_eq!(muted, [0.0; 2]);
            assert!(!render(&mut muted, 1, &cursor, &active.health, || true));
            assert!(!render(
                &mut out[split..],
                1,
                &cursor,
                &active.health,
                || false
            ));
            assert_eq!(out, expected);
            assert!(render(&mut muted, 1, &cursor, &active.health, || false));
        }
    }

    #[test]
    fn raw_pcm_is_little_endian_and_resampled_at_half_gain() {
        for bytes in [&[][..], &[1], b"RIFF"] {
            assert!(decode(bytes).is_err());
        }
        let samples = decode(&[0, 128, 0, 0]).unwrap();
        assert_eq!(
            resample(samples, RATE * 2).collect::<Vec<_>>(),
            [-0.5, -0.25, 0.0, 0.0]
        );
    }
}
