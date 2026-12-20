//! The caller must review the exact text and audible local playback first.

use super::speak;
use crate::local_voice;

pub(super) fn say(text: &str) -> Result<(), String> {
    speak::validate(text)?;
    speak::check_idle()?;
    let samples = local_voice::render_offline(
        text,
        local_voice::SAMPLE_RATE as usize * 30,
        speak::check_idle,
    )
    .map_err(|e| e.to_string())?;
    // Playback checks Stop again before opening the device and in the callback.
    speak::play_pcm(pcm(samples)?)
}

fn pcm(samples: Vec<f32>) -> Result<Vec<i16>, String> {
    if samples.is_empty() || samples.iter().any(|s| !s.is_finite()) {
        return Err("Kokoro returned empty or invalid audio.".into());
    }
    Ok(samples
        .into_iter()
        .map(|s| (s * 32768.0).round() as i16)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires installed Kokoro and a private output monitor as the default input."]
    fn offline_narration_reaches_virtual_microphone() {
        assert_eq!(
            std::env::var("MAGE_TEST_VIRTUAL_AUDIO").as_deref(),
            Ok("1"),
            "Isolate both default audio devices before opting in."
        );
        let samples = local_voice::render_offline(
            "Hello there. The tests pass, and the build is green.",
            local_voice::SAMPLE_RATE as usize * 10,
            speak::check_idle,
        )
        .unwrap();
        let seconds = samples.len() as f32 / local_voice::SAMPLE_RATE as f32;
        assert!((1.5..10.0).contains(&seconds), "{seconds}s");
        let audio = pcm(samples).unwrap();
        let clip = std::thread::scope(|scope| {
            let recording = scope.spawn(|| super::super::speech::local_clip(5, None));
            std::thread::sleep(std::time::Duration::from_millis(500));
            speak::play_pcm(audio).unwrap();
            recording.join().unwrap().unwrap()
        });
        let rms = (clip.iter().map(|s| s * s).sum::<f32>() / clip.len() as f32).sqrt();
        eprintln!(
            "Rendered {seconds}s; captured {} samples at 16 kHz, RMS {rms}.",
            clip.len()
        );
        assert!(rms > 0.005);
    }

    #[test]
    fn invalid_text_never_needs_a_model_or_device() {
        for text in [" ", "a\nb", &"x".repeat(513)] {
            assert_eq!(say(text), speak::validate(text));
        }
    }

    #[test]
    fn reject_bad_audio_and_saturate_peaks() {
        assert!(pcm(vec![]).is_err());
        assert!(pcm(vec![0.1, f32::NAN]).is_err());
        assert!(pcm(vec![f32::INFINITY]).is_err());
        assert_eq!(
            pcm(vec![-1.1, -0.5, 0.0, 0.5, 1.1]).unwrap(),
            [i16::MIN, -16384, 0, 16384, i16::MAX]
        );
    }
}
