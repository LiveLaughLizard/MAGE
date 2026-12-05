//! Moonshine: speech to text on this computer, for talking to MAGE with nothing to
//! install. [Moonshine](https://github.com/moonshine-ai/moonshine) (MIT, code and
//! English weights) runs in the same ONNX Runtime as Kokoro: an encoder over the
//! sound, then a decoder that writes the words a token at a time, keeping its
//! attention cache between steps.
//!
//! Two sizes: base (about 63 MB, more accurate) for what you say to MAGE, and tiny
//! (about 28 MB, quick) for listening for the wake word. Their files are pinned in
//! `files.txt` like Kokoro's.

use super::{ensure, environment, pinned};
use ort::session::{Session, SessionInputValue};
use ort::value::Tensor;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// The rate Moonshine hears at.
pub const SAMPLE_RATE: u32 = 16_000;
const START: i64 = 1;
const END: i64 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Size {
    /// For what you say to MAGE.
    Base,
    /// For the wake word.
    Tiny,
}

impl Size {
    fn name(self) -> &'static str {
        match self {
            Size::Base => "base",
            Size::Tiny => "tiny",
        }
    }

    /// Decoder layers, attention heads and each head's width (from the models'
    /// config.json).
    fn shape(self) -> (usize, usize, usize) {
        match self {
            Size::Base => (8, 8, 52),
            Size::Tiny => (6, 8, 36),
        }
    }

    pub fn files(self) -> [String; 3] {
        [
            format!("moonshine_{}_encoder.onnx", self.name()),
            format!("moonshine_{}_decoder.onnx", self.name()),
            "moonshine_tokenizer.json".to_owned(),
        ]
    }
}

struct Model {
    encoder: Session,
    decoder: Session,
    vocab: std::sync::Arc<Vec<String>>,
}

static MODELS: OnceLock<Mutex<HashMap<Size, Model>>> = OnceLock::new();

/// The tokenizer's pieces by id, from its tokenizer.json (a byte-fallback BPE).
fn vocabulary(json: &str) -> anyhow::Result<Vec<String>> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    let vocab = value["model"]["vocab"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("the tokenizer has no vocabulary"))?;
    let mut pieces = vec![String::new(); vocab.len()];
    for (piece, id) in vocab {
        if let Some(slot) = id.as_u64().and_then(|i| pieces.get_mut(i as usize)) {
            *slot = piece.clone();
        }
    }
    Ok(pieces)
}

/// Token ids back to text: `▁` is a space, `<0xNN>` a raw byte, special tokens
/// (`<unk>`, `<s>`, `</s>` and the added ones) are dropped.
fn decode(vocab: &[String], ids: &[i64]) -> String {
    let mut bytes = Vec::new();
    for &id in ids {
        let Some(piece) = usize::try_from(id)
            .ok()
            .filter(|i| *i > 2)
            .and_then(|i| vocab.get(i))
        else {
            continue;
        };
        if let Some(hex) = piece.strip_prefix("<0x").and_then(|p| p.strip_suffix('>'))
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            bytes.push(byte);
        } else {
            bytes.extend(piece.replace('▁', " ").as_bytes());
        }
    }
    String::from_utf8_lossy(&bytes).trim().to_owned()
}

/// Gets the files (from beside MAGE, the data folder, or a download) and loads the
/// model once.
pub async fn prepare(size: Size, notify: &(dyn Fn(String) + Sync)) -> anyhow::Result<()> {
    let [encoder, decoder, tokenizer] = size.files();
    let encoder = ensure(&encoder, notify).await?;
    let decoder = ensure(&decoder, notify).await?;
    let tokenizer = ensure(&tokenizer, notify).await?;
    tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
        let cell = MODELS.get_or_init(|| Mutex::new(HashMap::new()));
        let mut models = cell.lock().unwrap_or_else(|e| e.into_inner());
        if models.contains_key(&size) {
            return Ok(());
        }
        for path in [&encoder, &decoder] {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            anyhow::ensure!(
                super::sha256(path)? == pinned(name)?.0,
                "{} is damaged; delete it to download it again",
                path.display()
            );
        }
        let env = environment()?;
        // The vocabulary is the same for both sizes.
        let vocab = match models.values().next() {
            Some(other) => other.vocab.clone(),
            None => std::sync::Arc::new(vocabulary(&std::fs::read_to_string(&tokenizer)?)?),
        };
        models.insert(
            size,
            Model {
                encoder: Session::builder(env)?.commit_from_file(&encoder)?,
                decoder: Session::builder(env)?.commit_from_file(&decoder)?,
                vocab,
            },
        );
        Ok(())
    })
    .await?
}

/// What was said in `samples` (16 kHz mono), after [`prepare`].
pub fn transcribe(size: Size, samples: &[f32]) -> anyhow::Result<String> {
    // Too short to be speech (the encoder needs about a quarter second).
    if samples.len() < SAMPLE_RATE as usize / 4 {
        return Ok(String::new());
    }
    let cell = MODELS
        .get()
        .ok_or_else(|| anyhow::anyhow!("Moonshine isn't loaded"))?;
    let mut models = cell.lock().unwrap_or_else(|e| e.into_inner());
    let model = models
        .get_mut(&size)
        .ok_or_else(|| anyhow::anyhow!("Moonshine {} isn't loaded", size.name()))?;
    let mut encoded = model.encoder.run(ort::inputs![
        "input_values" => Tensor::from_array(([1usize, samples.len()], samples.to_vec()))?,
    ])?;
    let hidden = encoded
        .remove("last_hidden_state")
        .ok_or_else(|| anyhow::anyhow!("Moonshine's encoder gave nothing"))?;
    drop(encoded);

    let (layers, heads, width) = size.shape();
    let mut cache: HashMap<String, ort::value::DynValue> = HashMap::new();
    for layer in 0..layers {
        for part in ["decoder", "encoder"] {
            for kv in ["key", "value"] {
                let empty = Tensor::from_array(([1usize, heads, 0, width], Vec::<f32>::new()))?;
                cache.insert(
                    format!("past_key_values.{layer}.{part}.{kv}"),
                    empty.into_dyn(),
                );
            }
        }
    }
    // At most six tokens a second of sound, and never past the model's 512.
    let seconds = samples.len() / SAMPLE_RATE as usize;
    let limit = (seconds.max(1) * 6).min(448);
    let mut tokens = vec![START];
    for step in 0..limit {
        let mut inputs: Vec<(Cow<str>, SessionInputValue)> = vec![
            (
                "input_ids".into(),
                Tensor::from_array(([1usize, 1], vec![*tokens.last().unwrap_or(&START)]))?.into(),
            ),
            ("encoder_hidden_states".into(), (&hidden).into()),
            (
                "use_cache_branch".into(),
                Tensor::from_array(([1usize], vec![step > 0]))?.into(),
            ),
        ];
        for (name, value) in &cache {
            inputs.push((Cow::Owned(name.clone()), value.into()));
        }
        let mut outputs = model.decoder.run(inputs)?;
        let (shape, logits) = outputs["logits"].try_extract_tensor::<f32>()?;
        let vocab_size = *shape.last().unwrap_or(&0) as usize;
        let last = &logits[logits.len() - vocab_size..];
        let next = last
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(END, |(i, _)| i as i64);
        // The decoder's own cache grows every step; the encoder's is made once.
        for layer in 0..layers {
            for part in ["decoder", "encoder"] {
                if part == "encoder" && step > 0 {
                    continue;
                }
                for kv in ["key", "value"] {
                    if let Some(value) = outputs.remove(format!("present.{layer}.{part}.{kv}")) {
                        cache.insert(format!("past_key_values.{layer}.{part}.{kv}"), value);
                    }
                }
            }
        }
        if next == END {
            break;
        }
        tokens.push(next);
    }
    Ok(decode(&model.vocab, &tokens))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_decode_to_text() {
        let mut vocab: Vec<String> = ["<unk>", "<s>", "</s>"].map(String::from).to_vec();
        vocab.extend((0..=255u8).map(|b| format!("<0x{b:02X}>")));
        vocab.extend(["▁hello", "▁wor", "ld"].map(String::from));
        let base = 3 + 256;
        let ids = [
            1,
            base as i64,
            base as i64 + 1,
            base as i64 + 2,
            3 + 0x21,
            2,
        ];
        assert_eq!(decode(&vocab, &ids), "hello world!");
    }

    #[test]
    fn the_real_tokenizer_reads() {
        let path = super::super::folder().join("moonshine_tokenizer.json");
        let Ok(json) = std::fs::read_to_string(path) else {
            return;
        };
        let vocab = vocabulary(&json).unwrap();
        assert_eq!(vocab[1], "<s>");
        assert_eq!(vocab[3], "<0x00>");
    }
}

#[cfg(test)]
mod round_trip {
    use super::*;

    /// Kokoro says a sentence and Moonshine writes it down again, when both models'
    /// files are present.
    #[test]
    fn kokoro_speaks_and_moonshine_hears() {
        if !super::super::ready("af_heart")
            || !Size::Base
                .files()
                .iter()
                .all(|f| super::super::find(f).is_some())
        {
            return;
        }
        let spoken =
            super::super::render("Please run the tests and fix the build.", "af_heart").unwrap();
        let heard = super::super::audio::resample(&spoken, super::super::SAMPLE_RATE, SAMPLE_RATE);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        runtime.block_on(prepare(Size::Base, &|_| {})).unwrap();
        let text = transcribe(Size::Base, &heard).unwrap().to_lowercase();
        println!("heard: {text}");
        for word in ["run", "tests", "fix", "build"] {
            assert!(text.contains(word), "{text}");
        }
    }
}

/// Whether a size's files are here already (nothing to download).
pub fn ready(size: Size) -> bool {
    size.files().iter().all(|f| super::find(f).is_some())
}
