//! Local, read-only evidence. Only use trusted classifiers: the digest checks identity,
//! not the memory or compute required by an RTen graph. Never route labels to input.
use image::{RgbaImage, imageops};
use rten::{Dimension, Model, Value};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

const MAX_MODEL: u64 = 128 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(8);
const SHAPE: [usize; 4] = [1, 3, 224, 224];
const OUTPUT_ERROR: &str = "Expected one finite float32 logit per vision label in shape [1,N].";

#[derive(Deserialize)]
struct Settings {
    model: PathBuf,
    model_bytes: u64,
    model_sha256: String,
    labels: Vec<String>,
}

fn read(path: &Path, limit: u64) -> Result<Vec<u8>, String> {
    let error = "Cannot read a bounded, regular local vision file.";
    let meta = path.metadata().map_err(|_| error)?;
    if !meta.is_file() || meta.len() > limit {
        return Err(error.into());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| error)?;
    if bytes.len() as u64 > limit {
        return Err(error.into());
    }
    Ok(bytes)
}

fn settings() -> Result<Settings, String> {
    let path = crate::config::global_config_path().ok_or("No global config directory.")?;
    let bytes = read(&path, 1024 * 1024)?;
    let config: toml::Value = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| toml::from_str(s).ok())
        .ok_or("Invalid global config.")?;
    config
        .get("desktop")
        .and_then(|d| d.get("vision"))
        .cloned()
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| {
            "Configure the local classifier and labels in global [desktop.vision].".into()
        })
}

fn verified_bytes(cfg: &Settings) -> Result<Vec<u8>, String> {
    if !cfg.model.is_absolute() || !(1..=MAX_MODEL).contains(&cfg.model_bytes) {
        return Err("Vision requires an absolute model path and a size up to 128 MiB.".into());
    }
    if !(2..=10_000).contains(&cfg.labels.len())
        || cfg.labels.iter().any(|s| {
            s.trim().is_empty()
                || s.len() > 128
                || !s
                    .chars()
                    .all(|c| c.is_alphanumeric() || " -_.,'()/".contains(c))
        })
    {
        return Err("Provide 2 to 10000 short, plain-text vision labels in class order.".into());
    }
    let mut pin = [0; 32];
    hex::decode_to_slice(&cfg.model_sha256, &mut pin).map_err(|_| "Invalid vision SHA-256.")?;
    let bytes = read(&cfg.model, cfg.model_bytes)?;
    if bytes.len() as u64 != cfg.model_bytes || Sha256::digest(&bytes)[..] != pin {
        return Err("Vision model size or SHA-256 mismatch.".into());
    }
    Ok(bytes)
}

// Preserve the whole capture rather than cropping away windows at the edges.
fn input(image: &RgbaImage) -> Result<Value, String> {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 || w.max(h) > 16384 || w * h > 32_000_000 {
        return Err("Invalid or oversized vision capture.".into());
    }
    let small = imageops::resize(image, 224, 224, imageops::FilterType::Triangle);
    let mut data = Vec::with_capacity(SHAPE.iter().product());
    for (channel, (mean, std)) in [(0.485, 0.229), (0.456, 0.224), (0.406, 0.225)]
        .into_iter()
        .enumerate()
    {
        data.extend(
            small
                .pixels()
                .map(|p| (f32::from(p[channel]) / 255.0 - mean) / std),
        );
    }
    Value::from_shape(SHAPE, data).map_err(|_| "Cannot prepare vision input.".into())
}

fn prediction(output: Value, labels: &[String]) -> Result<String, String> {
    let (shape, scores) = output
        .into_shape_vec::<f32, 2>()
        .map_err(|_| OUTPUT_ERROR)?;
    if shape != [1, labels.len()] || scores.iter().any(|s| !s.is_finite()) {
        return Err(OUTPUT_ERROR.into());
    }
    let (class, &peak) = scores
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .ok_or(OUTPUT_ERROR)?;
    let sum: f32 = scores.iter().map(|s| (s - peak).exp()).sum();
    Ok(format!(
        "Local classifier guess: {} (softmax {:.1}%).",
        labels[class],
        100.0 / sum
    ))
}

fn check(start: Instant) -> Result<(), String> {
    super::check()?;
    if start.elapsed() >= TIMEOUT {
        return Err("Local vision timed out.".into());
    }
    Ok(())
}

fn infer(input: Value, start: Instant) -> Result<String, String> {
    // An in-flight native operation cannot be interrupted. Keep the slot until it exits,
    // even if the caller has already cancelled or stopped waiting.
    static BUSY: Mutex<()> = Mutex::new(());
    let _guard = BUSY
        .try_lock()
        .map_err(|_| "Local vision is busy or unavailable.")?;
    let cfg = settings()?;
    let bytes = verified_bytes(&cfg)?;
    check(start)?;
    let model = Model::load(bytes).map_err(|_| "Invalid RTen vision model.")?;
    if model.input_ids().len() != 1
        || model.output_ids().len() != 1
        || model.input_shape(0).is_some_and(|dims| {
            dims.len() != SHAPE.len()
                || dims
                    .iter()
                    .zip(SHAPE)
                    .any(|(d, size)| matches!(d, Dimension::Fixed(n) if *n != size))
        })
    {
        return Err("Expected a single RGB [1,3,224,224] input and one classifier output.".into());
    }
    check(start)?;
    let output = model
        .run_one(input.into(), None)
        .map_err(|_| "Local vision inference failed.")?;
    prediction(output, &cfg.labels)
}

pub(super) fn start_classification(
    image: RgbaImage,
    start: Instant,
) -> Result<mpsc::Receiver<Result<String, String>>, String> {
    start_worker(move || input(&image), start)
}

fn start_worker(
    prepare: impl FnOnce() -> Result<Value, String> + Send + 'static,
    start: Instant,
) -> Result<mpsc::Receiver<Result<String, String>>, String> {
    check(start)?;
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let _ = tx.send(prepare().and_then(|input| {
                check(start)?;
                infer(input, start)
            }));
        })
        .map_err(|_| "Cannot start local vision.")?;
    Ok(rx)
}

pub(super) fn classify(image: &RgbaImage) -> Result<String, String> {
    let start = Instant::now();
    check(start)?;
    let input = input(image)?;
    let rx = start_worker(move || Ok(input), start)?;
    loop {
        let result = rx.recv_timeout(Duration::from_millis(40));
        check(start)?;
        match result {
            Ok(value) => return value,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Local vision stopped.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rten::ops::FloatOperators;

    #[test]
    fn classifies_rgb_captures_with_a_local_channel_mean_classifier() {
        let labels = ["red".into(), "green".into(), "blue".into()];
        for (i, label) in labels.iter().enumerate() {
            let mut pixel = image::Rgba([0, 0, 0, 255]);
            pixel[i] = 255;
            let frame = RgbaImage::from_pixel(16, 9, pixel);
            let tensor = input(&frame).unwrap().into_tensor::<f32>().unwrap();
            let logits = tensor.reduce_mean(Some(&[2, 3]), false).unwrap();
            let result = prediction(logits.into(), &labels).unwrap();
            assert!(result.contains(label.as_str()));
        }
        assert!(input(&RgbaImage::new(0, 1)).is_err());
    }

    #[test]
    fn checks_score_shape_and_finiteness_and_handles_large_logits() {
        let labels = ["one".into(), "two".into()];
        let score =
            |shape, data: Vec<f32>| prediction(Value::from_shape(shape, data).unwrap(), &labels);
        assert!(score([2, 1], vec![1., 2.]).is_err());
        assert!(score([1, 2], vec![1., f32::NAN]).is_err());
        assert!(
            score([1, 2], vec![1000., 1001.])
                .unwrap()
                .contains("two (softmax 73.1%)")
        );
    }

    #[test]
    fn verifies_local_bytes_before_parsing_and_rejects_control_text() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let bytes = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let mut cfg = Settings {
            model: path,
            model_bytes: bytes.len() as u64,
            model_sha256: hex::encode(Sha256::digest(bytes)),
            labels: vec!["one".into(), "two".into()],
        };
        assert_eq!(verified_bytes(&cfg).unwrap().as_slice(), bytes);
        cfg.labels[0].push('\n');
        assert!(verified_bytes(&cfg).is_err());
        cfg.labels[0].pop();
        cfg.model_bytes += 1;
        assert!(verified_bytes(&cfg).is_err());
        cfg.model_bytes -= 1;
        cfg.model_sha256 = "00".repeat(32);
        assert!(verified_bytes(&cfg).is_err());
    }
}
