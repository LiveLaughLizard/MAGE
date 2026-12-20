//! One explicit microphone request produces a draft, never an action or an approval.
//! The caller must show the local destination before capture and ask for manual review.

#[cfg(not(feature = "assist-audio"))]
pub fn listen(_seconds: u8) -> Result<String, String> {
    Err("Microphone capture requires a build with assist-audio.".into())
}

#[cfg(feature = "assist-audio")]
pub fn listen(seconds: u8) -> Result<String, String> {
    use std::sync::Mutex;

    static SESSION: Mutex<()> = Mutex::new(());
    let _session = SESSION.try_lock().map_err(|_| "Voice capture is busy.")?;
    let duration = duration(seconds)?;
    check_idle()?;
    let url = endpoint(&std::env::var("MAGE_ASSIST_WHISPER_PORT").unwrap_or_default())?;
    let samples = capture(duration)?;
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

#[cfg(feature = "assist-audio")]
fn capture(duration: std::time::Duration) -> Result<Vec<f32>, String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};
    use std::time::{Duration, Instant};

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
    // Unlike continuous dictation, one fixed-size clip fits in a single buffer.
    // Move it out exactly once; never block, grow the buffer or infer on the callback.
    let limit = rate as usize * duration.as_secs() as usize;
    let mut samples = Vec::with_capacity(limit);
    let (tx, rx) = sync_channel(1);
    let errors = tx.clone();
    macro_rules! input {
        ($t:ty) => {
            device.build_input_stream::<$t, _, _>(
                config,
                move |data: &[$t], _| {
                    if samples.capacity() == 0 {
                        return;
                    }
                    for frame in data.chunks_exact(channels) {
                        let sum = frame
                            .iter()
                            .map(|s| cpal::Sample::to_sample::<f32>(*s))
                            .sum::<f32>();
                        samples.push(sum / channels as f32);
                        if samples.len() == limit {
                            let _ = tx.try_send(Ok(std::mem::take(&mut samples)));
                            break;
                        }
                    }
                },
                move |_| {
                    let _ = errors.try_send(Err("Microphone stream failed."));
                },
                None,
            )
        };
    }
    check_idle()?;
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => input!(f32),
        cpal::SampleFormat::I16 => input!(i16),
        cpal::SampleFormat::U16 => input!(u16),
        cpal::SampleFormat::I32 => input!(i32),
        _ => return Err("Unsupported microphone sample format.".into()),
    }
    .map_err(|e| e.to_string())?;
    check_idle()?;
    stream.play().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + duration + Duration::from_millis(500);
    let clip = loop {
        check_idle()?;
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(result) => break result?,
            Err(RecvTimeoutError::Timeout) if Instant::now() < deadline => continue,
            Err(_) => return Err("The microphone stopped delivering samples.".into()),
        }
    };
    drop(stream);
    Ok(resample(&clip, rate))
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
    }
}
