//! Kokoro: natural spoken replies made on this computer, with nothing else to install.
//!
//! [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) (Apache-2.0) is a small
//! text-to-speech model with American and British English voices. MAGE runs it in
//! ONNX Runtime (linked into MAGE), turns text into its phonemes with its own
//! phonemizer (`g2p`), and plays the sound itself (`audio`).
//!
//! Its files (the 8-bit model, 92 MB; a voice, 0.5 MB; the pronunciation dictionary for
//! its accent, about 5 MB) are pinned in `files.txt` with their SHA-256. MAGE uses
//! them from beside itself when they ship with it (air-gapped downloads, the Nix
//! package, or the separate voices download unpacked there), and otherwise downloads
//! them once into its data folder. Air-gapped builds never download.

pub mod audio;
pub mod g2p;
pub mod moonshine;

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// ONNX Runtime's environment, shared by Kokoro and Moonshine (one per process).
fn environment() -> anyhow::Result<&'static ort::environment::Environment> {
    static ENVIRONMENT: OnceLock<ort::environment::Environment> = OnceLock::new();
    if let Some(env) = ENVIRONMENT.get() {
        return Ok(env);
    }
    let env = ort::environment::init().with_name("mage-voice").build()?;
    Ok(ENVIRONMENT.get_or_init(|| env))
}

/// The model's sample rate.
pub const SAMPLE_RATE: u32 = 24_000;
/// Phonemes the model takes at once (its 512 tokens, less the padding at each end).
const MAX_PHONEMES: usize = 510;

/// The pinned files: `name sha256 url` a line.
const FILES: &str = include_str!("files.txt");
const MODEL: &str = "model_quantized.onnx";

/// A pinned file's checksum and download address.
fn pinned(name: &str) -> anyhow::Result<(&'static str, &'static str)> {
    FILES
        .lines()
        .filter(|l| !l.starts_with('#'))
        .find_map(|l| {
            let mut parts = l.split_whitespace();
            (parts.next()? == name).then(|| Some((parts.next()?, parts.next()?)))?
        })
        .ok_or_else(|| anyhow::anyhow!("Kokoro has no file {name}"))
}

/// The files a voice needs: the model, the voice, and its accent's dictionaries.
fn needed(voice: &Voice) -> [String; 4] {
    let accent = if voice.british { "gb" } else { "us" };
    [
        MODEL.to_owned(),
        format!("{}.bin", voice.name),
        format!("{accent}_gold.json"),
        format!("{accent}_silver.json"),
    ]
}

/// A voice: its name, accent, and the authors' grade of its training data.
pub struct Voice {
    pub name: &'static str,
    pub british: bool,
    pub grade: &'static str,
}

impl Voice {
    /// "Heart (American, female, A)".
    pub fn label(&self) -> String {
        let (accent, rest) = self.name.split_at(2);
        let mut name = rest.trim_start_matches('_').to_owned();
        if let Some(first) = name.get(0..1) {
            name = first.to_uppercase() + &name[1..];
        }
        format!(
            "{name} ({}, {}, {})",
            if accent.starts_with('b') {
                "British"
            } else {
                "American"
            },
            if accent.ends_with('f') {
                "female"
            } else {
                "male"
            },
            self.grade
        )
    }
}

macro_rules! voices {
    ($(($name:literal, $grade:literal)),* $(,)?) => {
        &[$(Voice { name: $name, british: $name.as_bytes()[0] == b'b', grade: $grade }),*]
    };
}

/// The English voices, best first (grades from the model's VOICES.md).
pub const VOICES: &[Voice] = voices![
    ("af_heart", "A"),
    ("af_bella", "A-"),
    ("af_nicole", "B-"),
    ("bf_emma", "B-"),
    ("af_aoede", "C+"),
    ("af_kore", "C+"),
    ("af_sarah", "C+"),
    ("am_fenrir", "C+"),
    ("am_michael", "C+"),
    ("am_puck", "C+"),
    ("af_alloy", "C"),
    ("af_nova", "C"),
    ("bf_isabella", "C"),
    ("bm_fable", "C"),
    ("bm_george", "C"),
    ("af_sky", "C-"),
    ("bm_lewis", "D+"),
    ("af_jessica", "D"),
    ("af_river", "D"),
    ("am_echo", "D"),
    ("am_eric", "D"),
    ("am_liam", "D"),
    ("am_onyx", "D"),
    ("bf_alice", "D"),
    ("bf_lily", "D"),
    ("bm_daniel", "D"),
    ("am_santa", "D-"),
    ("am_adam", "F+"),
];

/// The voice used when none is chosen.
pub const DEFAULT_VOICE: &str = "af_heart";

pub fn voice(name: &str) -> anyhow::Result<&'static Voice> {
    VOICES.iter().find(|v| v.name == name).ok_or_else(|| {
        anyhow::anyhow!(
            "Kokoro has no voice {name:?}; pick one of: {}",
            VOICES.iter().map(|v| v.name).collect::<Vec<_>>().join(", ")
        )
    })
}

/// Where downloads go (and where files can be put by hand): MAGE's data folder.
pub fn folder() -> PathBuf {
    crate::config::data_dir().join("voice")
}

/// Where Kokoro's files may ship with MAGE: `MAGE_VOICE_DIR`, then `share/mage/voice`
/// beside the program (a release archive) or one level up (an AppImage's `usr/`, the
/// Nix package, a system install).
fn shipped() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = std::env::var_os("MAGE_VOICE_DIR")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.canonicalize().ok())
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        places.push(dir.join("share/mage/voice"));
        if let Some(up) = dir.parent() {
            places.push(up.join("share/mage/voice"));
        }
    }
    places
}

/// Where a file is: shipped with MAGE, or already downloaded.
fn find(name: &str) -> Option<PathBuf> {
    shipped()
        .into_iter()
        .chain([folder()])
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
}

/// Whether everything a voice needs is here already (nothing to download).
pub fn ready(voice_name: &str) -> bool {
    voice(voice_name).is_ok_and(|voice| needed(voice).iter().all(|name| find(name).is_some()))
}

/// A line to hear a voice by.
pub fn sample(voice_name: &str) -> String {
    let name = voice(voice_name)
        .map(|v| v.label())
        .unwrap_or_default()
        .split(' ')
        .next()
        .unwrap_or("")
        .to_owned();
    format!(
        "Hi, I'm {name}. This is how I'll read MAGE's answers to you: the tests pass, and the build is ready."
    )
}

/// The phoneme vocabulary (Kokoro's config.json); id 0 is the padding.
const VOCAB: &[(char, i64)] = &[
    (';', 1),
    (':', 2),
    (',', 3),
    ('.', 4),
    ('!', 5),
    ('?', 6),
    ('—', 9),
    ('…', 10),
    ('"', 11),
    ('(', 12),
    (')', 13),
    ('“', 14),
    ('”', 15),
    (' ', 16),
    ('\u{303}', 17),
    ('ʣ', 18),
    ('ʥ', 19),
    ('ʦ', 20),
    ('ʨ', 21),
    ('ᵝ', 22),
    ('ꭧ', 23),
    ('A', 24),
    ('I', 25),
    ('O', 31),
    ('Q', 33),
    ('S', 35),
    ('T', 36),
    ('W', 39),
    ('Y', 41),
    ('ᵊ', 42),
    ('a', 43),
    ('b', 44),
    ('c', 45),
    ('d', 46),
    ('e', 47),
    ('f', 48),
    ('h', 50),
    ('i', 51),
    ('j', 52),
    ('k', 53),
    ('l', 54),
    ('m', 55),
    ('n', 56),
    ('o', 57),
    ('p', 58),
    ('q', 59),
    ('r', 60),
    ('s', 61),
    ('t', 62),
    ('u', 63),
    ('v', 64),
    ('w', 65),
    ('x', 66),
    ('y', 67),
    ('z', 68),
    ('ɑ', 69),
    ('ɐ', 70),
    ('ɒ', 71),
    ('æ', 72),
    ('β', 75),
    ('ɔ', 76),
    ('ɕ', 77),
    ('ç', 78),
    ('ɖ', 80),
    ('ð', 81),
    ('ʤ', 82),
    ('ə', 83),
    ('ɚ', 85),
    ('ɛ', 86),
    ('ɜ', 87),
    ('ɟ', 90),
    ('ɡ', 92),
    ('ɥ', 99),
    ('ɨ', 101),
    ('ɪ', 102),
    ('ʝ', 103),
    ('ɯ', 110),
    ('ɰ', 111),
    ('ŋ', 112),
    ('ɳ', 113),
    ('ɲ', 114),
    ('ɴ', 115),
    ('ø', 116),
    ('ɸ', 118),
    ('θ', 119),
    ('œ', 120),
    ('ɹ', 123),
    ('ɾ', 125),
    ('ɻ', 126),
    ('ʁ', 128),
    ('ɽ', 129),
    ('ʂ', 130),
    ('ʃ', 131),
    ('ʈ', 132),
    ('ʧ', 133),
    ('ʊ', 135),
    ('ʋ', 136),
    ('ʌ', 138),
    ('ɣ', 139),
    ('ɤ', 140),
    ('χ', 142),
    ('ʎ', 143),
    ('ʒ', 147),
    ('ʔ', 148),
    ('ˈ', 156),
    ('ˌ', 157),
    ('ː', 158),
    ('ʰ', 162),
    ('ʲ', 164),
    ('↓', 169),
    ('→', 171),
    ('↗', 172),
    ('↘', 173),
    ('ᵻ', 177),
];

fn tokens(phonemes: &str) -> Vec<i64> {
    phonemes
        .chars()
        .filter_map(|c| VOCAB.iter().find(|(v, _)| *v == c).map(|(_, id)| *id))
        .collect()
}

fn sha256(path: &Path) -> anyhow::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// A file, from beside MAGE or the data folder, downloaded (and checked) into the
/// data folder if it's in neither.
async fn ensure(name: &str, notify: &(dyn Fn(String) + Sync)) -> anyhow::Result<PathBuf> {
    if let Some(path) = find(name) {
        return Ok(path);
    }
    let (sha, url) = pinned(name)?;
    let path = folder().join(name);
    if !cfg!(feature = "cloud") {
        anyhow::bail!(
            "Kokoro needs {name} in {} (this build doesn't download: unpack the mage-voices \
             download there, or get the file from {url})",
            folder().display()
        );
    }
    notify(format!("Downloading Kokoro's {name} (once)…"));
    let bytes = crate::workspace::http_client()?
        .get(url)
        .timeout(std::time::Duration::from_secs(600))
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    let got = format!("{:x}", Sha256::digest(&bytes));
    anyhow::ensure!(
        got == sha,
        "the download of {name} didn't match its checksum; not using it"
    );
    std::fs::create_dir_all(folder())?;
    let partial = path.with_extension("part");
    std::fs::write(&partial, &bytes)?;
    std::fs::rename(&partial, &path)?;
    Ok(path)
}

/// What's loaded once and kept: the model, and each accent's dictionary.
struct Loaded {
    session: ort::session::Session,
    lexicons: [Option<Arc<g2p::Lexicon>>; 2],
}

static LOADED: OnceLock<Mutex<Option<Loaded>>> = OnceLock::new();

/// Gets the files and loads what isn't loaded; returns the voice's style vectors.
async fn prepare(voice: &Voice, notify: &(dyn Fn(String) + Sync)) -> anyhow::Result<Vec<f32>> {
    let [model, voice_file, gold, silver] = needed(voice);
    let model = ensure(&model, notify).await?;
    let voice_path = ensure(&voice_file, notify).await?;
    let dicts = [ensure(&gold, notify).await?, ensure(&silver, notify).await?];
    let british = voice.british;
    tokio::task::spawn_blocking(move || load(&model, &voice_path, &dicts, british)).await?
}

fn load(
    model: &Path,
    voice_path: &Path,
    dicts: &[PathBuf; 2],
    british: bool,
) -> anyhow::Result<Vec<f32>> {
    let cell = LOADED.get_or_init(|| Mutex::new(None));
    let mut loaded = cell.lock().unwrap_or_else(|e| e.into_inner());
    if loaded.is_none() {
        // Checked once a run: a file damaged on disk isn't loaded.
        anyhow::ensure!(
            sha256(model)? == pinned(MODEL)?.0,
            "{} is damaged; delete it to download it again",
            model.display()
        );
        let session = ort::session::Session::builder(environment()?)?.commit_from_file(model)?;
        *loaded = Some(Loaded {
            session,
            lexicons: [None, None],
        });
    }
    let state = loaded.as_mut().expect("loaded");
    let slot = &mut state.lexicons[british as usize];
    if slot.is_none() {
        let gold = std::fs::read_to_string(&dicts[0])?;
        let silver = std::fs::read_to_string(&dicts[1])?;
        *slot = Some(Arc::new(g2p::Lexicon::from_json(&gold, &silver, british)?));
    }
    let bytes = std::fs::read(voice_path)?;
    anyhow::ensure!(bytes.len() >= 1024, "Kokoro's voice file is incomplete");
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect())
}

/// Makes one piece of speech (at most [`MAX_PHONEMES`] phonemes).
fn synthesize(phonemes: &str, styles: &[f32], speed: f32) -> anyhow::Result<Vec<f32>> {
    use ort::value::Tensor;
    let ids = tokens(phonemes);
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // One style vector per length.
    let row = ids.len().min(styles.len() / 256 - 1);
    let style = styles[row * 256..row * 256 + 256].to_vec();
    let mut input = Vec::with_capacity(ids.len() + 2);
    input.push(0);
    input.extend(ids);
    input.push(0);
    let length = input.len();
    let cell = LOADED
        .get()
        .ok_or_else(|| anyhow::anyhow!("Kokoro isn't loaded"))?;
    let mut loaded = cell.lock().unwrap_or_else(|e| e.into_inner());
    let session = &mut loaded
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("Kokoro isn't loaded"))?
        .session;
    let outputs = session.run(ort::inputs![
        "input_ids" => Tensor::from_array(([1usize, length], input))?,
        "style" => Tensor::from_array(([1usize, 256], style))?,
        "speed" => Tensor::from_array(([1usize], vec![speed]))?,
    ])?;
    let (_, audio) = outputs["waveform"].try_extract_tensor::<f32>()?;
    Ok(audio.to_vec())
}

/// The phonemes for `text` in a voice's accent (after [`prepare`]).
fn phonemize(text: &str, british: bool) -> anyhow::Result<Vec<String>> {
    let cell = LOADED
        .get()
        .ok_or_else(|| anyhow::anyhow!("Kokoro isn't loaded"))?;
    let lexicon = cell
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|l| l.lexicons[british as usize].clone())
        .ok_or_else(|| anyhow::anyhow!("Kokoro's dictionary isn't loaded"))?;
    Ok(g2p::chunks(&lexicon.phonemize(text), MAX_PHONEMES))
}

/// Says `text` in `voice` (a name from [`VOICES`]) at `speed` (1.0 normal): speech
/// starts with the first sentence while the rest is made. `notify` hears about
/// one-off downloads.
pub async fn speak(
    text: &str,
    voice_name: &str,
    speed: f32,
    notify: &(dyn Fn(String) + Sync),
) -> anyhow::Result<audio::Queue> {
    let voice = voice(voice_name)?;
    let styles = prepare(voice, notify).await?;
    let pieces = phonemize(text, voice.british)?;
    let queue = audio::play(SAMPLE_RATE)?;
    let player = queue.clone();
    let speed = speed.clamp(0.5, 2.0);
    std::thread::Builder::new()
        .name("mage-kokoro".into())
        .spawn(move || {
            for piece in pieces {
                if player.stopped() {
                    break;
                }
                match synthesize(&piece, &styles, speed) {
                    Ok(samples) => player.push(&samples),
                    Err(error) => {
                        tracing::warn!("Kokoro couldn't speak: {error:#}");
                        break;
                    }
                }
            }
            player.finish();
        })?;
    Ok(queue)
}

/// Render from installed files only. Never call `prepare`, even if a file disappears.
#[cfg(feature = "assist-audio")]
pub(crate) fn render_offline(
    text: &str,
    max_samples: usize,
    check: impl Fn() -> Result<(), String>,
) -> anyhow::Result<Vec<f32>> {
    let voice = voice(DEFAULT_VOICE)?;
    let installed = |name: String| -> anyhow::Result<PathBuf> {
        check().map_err(anyhow::Error::msg)?;
        let path =
            find(&name).ok_or_else(|| anyhow::anyhow!("Missing local voice file: {name}"))?;
        // The loader checks the model itself on first use.
        if name != MODEL {
            anyhow::ensure!(sha256(&path)? == pinned(&name)?.0, "Damaged {name}");
        }
        Ok(path)
    };
    let [model, style, gold, silver] = needed(voice);
    let styles = load(
        &installed(model)?,
        &installed(style)?,
        &[installed(gold)?, installed(silver)?],
        voice.british,
    )?;
    check().map_err(anyhow::Error::msg)?;
    let mut samples = Vec::new();
    for piece in phonemize(text, voice.british)? {
        check().map_err(anyhow::Error::msg)?;
        let chunk = synthesize(&piece, &styles, 1.0)?;
        anyhow::ensure!(
            chunk.len() <= max_samples - samples.len(),
            "Speech is too long."
        );
        samples.extend(chunk);
    }
    Ok(samples)
}

/// Makes speech for `text` without playing it (for tests and saving to a file).
#[cfg(test)]
fn render(text: &str, voice_name: &str) -> anyhow::Result<Vec<f32>> {
    let voice = voice(voice_name)?;
    let runtime = tokio::runtime::Runtime::new()?;
    let styles = runtime.block_on(prepare(voice, &|_| {}))?;
    let mut all = Vec::new();
    for piece in phonemize(text, voice.british)? {
        all.extend(synthesize(&piece, &styles, 1.0)?);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "assist-audio")]
    #[test]
    fn offline_stop_precedes_file_lookup() {
        let error = render_offline("Hello", 100, || Err("Stopped.".into())).unwrap_err();
        assert_eq!(error.to_string(), "Stopped.");
    }

    #[test]
    fn voices_have_labels_and_pinned_checksums() {
        assert_eq!(VOICES.len(), 28);
        assert_eq!(
            voice("af_heart").unwrap().label(),
            "Heart (American, female, A)"
        );
        assert_eq!(
            voice("bm_george").unwrap().label(),
            "George (British, male, C)"
        );
        assert!(voice("bm_george").unwrap().british);
        assert!(voice("nobody").is_err());
        // Every voice, the model and both accents' dictionaries are pinned.
        for v in VOICES {
            for name in needed(v) {
                let (sha, url) = pinned(&name).unwrap();
                assert_eq!(sha.len(), 64, "{name}");
                assert!(url.starts_with("https://") && url.ends_with(&name), "{url}");
            }
        }
        for size in [moonshine::Size::Base, moonshine::Size::Tiny] {
            for name in size.files() {
                assert_eq!(pinned(&name).unwrap().0.len(), 64, "{name}");
            }
        }
        assert!(pinned("nothing.bin").is_err());
    }

    #[test]
    fn phonemes_become_the_model_s_tokens() {
        assert_eq!(tokens("hˈi."), vec![50, 156, 51, 4]);
        // Anything outside the vocabulary is dropped.
        assert_eq!(tokens("h❓i"), vec![50, 51]);
    }

    /// Speaks with the real model when its files are already downloaded (they're
    /// checked against their pinned checksums, and nothing is fetched here).
    #[test]
    fn the_real_model_speaks_when_present() {
        let have = ready("af_heart");
        if !have {
            return;
        }
        let audio = render(
            "Hello there. The tests pass, and the build is green.",
            "af_heart",
        )
        .unwrap();
        let seconds = audio.len() as f32 / SAMPLE_RATE as f32;
        assert!((1.5..10.0).contains(&seconds), "{seconds}s");
        let loudness = (audio.iter().map(|s| s * s).sum::<f32>() / audio.len() as f32).sqrt();
        assert!(loudness > 0.01, "{loudness}");
    }
}

#[cfg(test)]
mod samples {
    /// Writes each voice's sample to `$KOKORO_SAMPLES/<voice>.wav`, when asked.
    #[test]
    #[ignore]
    fn write_samples() {
        let Ok(dir) = std::env::var("KOKORO_SAMPLES") else {
            return;
        };
        for name in ["af_heart", "af_bella", "bf_emma", "am_michael", "bm_george"] {
            let audio = super::render(&super::sample(name), name).unwrap();
            let mut wav = Vec::new();
            let len = (audio.len() * 2) as u32;
            wav.extend(b"RIFF");
            wav.extend((36 + len).to_le_bytes());
            wav.extend(b"WAVEfmt ");
            wav.extend(16u32.to_le_bytes());
            wav.extend(1u16.to_le_bytes());
            wav.extend(1u16.to_le_bytes());
            wav.extend(super::SAMPLE_RATE.to_le_bytes());
            wav.extend((super::SAMPLE_RATE * 2).to_le_bytes());
            wav.extend(2u16.to_le_bytes());
            wav.extend(16u16.to_le_bytes());
            wav.extend(b"data");
            wav.extend(len.to_le_bytes());
            for s in audio {
                wav.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
            std::fs::write(format!("{dir}/{name}.wav"), wav).unwrap();
        }
    }
}
