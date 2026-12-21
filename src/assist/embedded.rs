//! In-process English dictation with a user-supplied Wav2Vec2 CTC graph.
//! No recording, model or transcript goes to a service.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use rten::{Model, Value};
use sha2::{Digest, Sha256};

use super::speech;

const MAX_BYTES: u64 = 512 * 1024 * 1024;
// facebook/wav2vec2-base-960h uses pad as the CTC blank, followed by
// start, end, unknown, word delimiter and the English alphabet by frequency.
const VOCAB: &[u8; 32] = b"____ ETAONIHSRDLUMWCFGYPBVK'XJQZ";
const FORMAT: &str =
    "Expected a Wav2Vec2 model with one waveform input and [1, frames, 32] float logits.";

/// Run on a blocking worker. Verify the graph before opening the microphone.
pub fn local(seconds: u8, restart: speech::Restart<'_>) -> Result<String, String> {
    let _session = speech::SESSION
        .try_lock()
        .map_err(|_| "Voice capture is busy.")?;
    speech::check_idle()?;
    let model = load()?;
    speech::check_idle()?;
    let samples = speech::local_clip(seconds, Some(restart))?;
    speech::check_idle()?;
    let text = transcribe(&model, &samples)?;
    speech::check_idle()?;
    speech::draft(&text)
}

fn load() -> Result<Model, String> {
    let path = std::env::var_os("MAGE_ASSIST_WAV2VEC_MODEL")
        .map(PathBuf::from)
        .ok_or("Set MAGE_ASSIST_WAV2VEC_MODEL to a local Wav2Vec2 .rten file.")?;
    let size = std::env::var("MAGE_ASSIST_WAV2VEC_BYTES")
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or("Set MAGE_ASSIST_WAV2VEC_BYTES to the exact model size.")?;
    let pin = std::env::var("MAGE_ASSIST_WAV2VEC_SHA256")
        .map_err(|_| "Set MAGE_ASSIST_WAV2VEC_SHA256 to the trusted model digest.")?;
    let bytes = verified(&path, size, &pin)?;
    speech::check_idle()?;
    let model = Model::load(bytes).map_err(|e| format!("Cannot load Wav2Vec2 model: {e}"))?;
    if model.input_ids().len() != 1 || model.output_ids().len() != 1 {
        return Err(FORMAT.into());
    }
    Ok(model)
}

fn verified(path: &Path, size: u64, pin: &str) -> Result<Vec<u8>, String> {
    if !path.is_absolute() || !(1..=MAX_BYTES).contains(&size) {
        return Err("Use an absolute Wav2Vec2 model path and a size of 1 byte to 512 MiB.".into());
    }
    let mut digest = [0u8; 32];
    hex::decode_to_slice(pin, &mut digest).map_err(|_| "Invalid Wav2Vec2 SHA-256.")?;
    let meta = path.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() || meta.len() != size {
        return Err("Wav2Vec2 model file is missing or has the wrong size.".into());
    }
    // Pass the verified buffer directly to RTen rather than reopening the path.
    let mut bytes = Vec::with_capacity(size as usize);
    File::open(path)
        .and_then(|file| file.take(size + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 != size || Sha256::digest(&bytes)[..] != digest {
        return Err("Wav2Vec2 model integrity check failed.".into());
    }
    Ok(bytes)
}

fn transcribe(model: &Model, samples: &[f32]) -> Result<String, String> {
    let input =
        Value::from_shape([1, samples.len()], normalize(samples)?).map_err(|e| e.to_string())?;
    let logits = model
        .run_one(input.into(), None)
        .map_err(|e| format!("Wav2Vec2 inference failed: {e}"))?;
    decode(logits)
}

// Match Wav2Vec2FeatureExtractor's per-utterance population variance.
fn normalize(samples: &[f32]) -> Result<Vec<f32>, String> {
    if samples.is_empty() || samples.len() > 160_000 || !samples.iter().all(|s| s.is_finite()) {
        return Err("Expected up to ten seconds of finite 16 kHz mono samples.".into());
    }
    let n = samples.len() as f64;
    let mean = samples.iter().map(|&x| f64::from(x)).sum::<f64>() / n;
    let centered = samples.iter().map(|&x| f64::from(x) - mean);
    let variance = centered.clone().map(|x| x * x).sum::<f64>() / n;
    let scale = (variance + 1e-7).sqrt();
    Ok(centered.map(|x| (x / scale) as f32).collect())
}

fn decode(logits: Value) -> Result<String, String> {
    let ([batch, frames, classes], values) =
        logits.into_shape_vec::<f32, 3>().map_err(|_| FORMAT)?;
    if batch != 1 || frames == 0 || classes != VOCAB.len() {
        return Err(FORMAT.into());
    }
    let mut text = String::new();
    let mut previous = 0;
    for frame in values.as_chunks::<{ VOCAB.len() }>().0 {
        let mut best = 0;
        for (i, score) in frame.iter().enumerate() {
            if !score.is_finite() {
                return Err("Invalid Wav2Vec2 logits.".into());
            }
            if *score > frame[best] {
                best = i;
            }
        }
        // Collapse repeats before removing blanks, preserving doubled letters.
        if best != previous && best >= 4 {
            text.push(char::from(VOCAB[best]));
        }
        previous = best;
    }
    Ok(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins_exact_bytes_before_loading() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let bytes = std::fs::read(&path).unwrap();
        let size = bytes.len() as u64;
        let pin = hex::encode(Sha256::digest(&bytes));
        assert_eq!(verified(&path, size, &pin).unwrap(), bytes);
        assert!(verified(&path, size, &"00".repeat(32)).is_err());
        assert!(verified(&path, size, "bad").is_err());
        assert!(verified(&path, size + 1, &pin).is_err());
        assert!(verified(&path, MAX_BYTES + 1, &pin).is_err());
        assert!(verified(Path::new("relative"), size, &pin).is_err());
    }

    #[test]
    fn centers_and_scales_each_clip() {
        let out = normalize(&[0.25, 0.75]).unwrap();
        assert!((out[0] + 1.0).abs() < 1e-5 && (out[1] - 1.0).abs() < 1e-5);
        assert_eq!(normalize(&[0.5; 4]).unwrap(), [0.0; 4]);
        assert!(normalize(&[]).is_err());
        assert!(normalize(&[f32::NAN]).is_err());
    }

    #[test]
    fn decodes_english_ctc_with_repeats_blanks_and_delimiters() {
        let ids = [1, 4, 11, 11, 5, 15, 0, 15, 8, 4, 0, 4, 10, 27, 17, 2];
        let mut data = vec![-2.0f32; ids.len() * 32];
        for (frame, id) in ids.iter().enumerate() {
            data[32 * frame + id] = -1.0;
        }
        let logits = Value::from_shape([1, ids.len(), 32], data).unwrap();
        assert_eq!(decode(logits).unwrap(), "HELLO I'M");
    }

    #[test]
    fn rejects_invalid_outputs() {
        assert!(decode(Value::from_shape([1, 32], vec![0f32; 32]).unwrap()).is_err());
        assert!(decode(Value::from_shape([1, 1, 31], vec![0f32; 31]).unwrap()).is_err());
        assert!(decode(Value::from_shape([1, 1, 32], vec![f32::NAN; 32]).unwrap()).is_err());
    }
}
