//! Kokoro: natural spoken replies made on this computer, with nothing else to install.
//!
//! [Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M) (Apache-2.0) is a small
//! text-to-speech model with American and British English voices. MAGE runs it in
//! ONNX Runtime (linked into MAGE), turns text into its phonemes with its own
//! phonemizer (`g2p`), and plays the sound itself (`audio`).
//!
//! The model (92 MB, 8-bit), the chosen voice (0.5 MB) and the pronunciation
//! dictionary for its accent (about 5 MB) are downloaded once into MAGE's data folder,
//! from pinned versions checked against their SHA-256. Air-gapped builds don't
//! download: they use the same files put in that folder by hand.

pub mod audio;
pub mod g2p;

use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// The model's sample rate.
pub const SAMPLE_RATE: u32 = 24_000;
/// Phonemes the model takes at once (its 512 tokens, less the padding at each end).
const MAX_PHONEMES: usize = 510;

const MODEL_REPO: &str = "https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/resolve/1939ad2a8e416c0acfeecc08a694d14ef25f2231";
const DICT_REPO: &str = "https://raw.githubusercontent.com/hexgrad/misaki/fba1236595f2d2bf21d414ba6e57d25256afada3/misaki/data";
const MODEL: (&str, &str) = (
    "model_quantized.onnx",
    "fbae9257e1e05ffc727e951ef9b9c98418e6d79f1c9b6b13bd59f5c9028a1478",
);
const DICTS: [(&str, &str); 4] = [
    (
        "us_gold.json",
        "dc414872a49a28ae6c141463d502fd945f3b2fde040484fdc47d00cc4612686f",
    ),
    (
        "us_silver.json",
        "de8f67be911bb6c659187b4a65fd966b6a30e56350e0f790d763210b053ac475",
    ),
    (
        "gb_gold.json",
        "29e62f4b60261c88f7f3c2c7811ca3825978948090b72d2b27d565b729282f71",
    ),
    (
        "gb_silver.json",
        "48131e2d92ccc41655f4543e87e0f938e71463eb5a54be7f0693bb712ebb6bce",
    ),
];

/// A voice: its name, accent, and the authors' grade of its training data.
pub struct Voice {
    pub name: &'static str,
    pub british: bool,
    pub grade: &'static str,
    sha256: &'static str,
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
    ($(($name:literal, $grade:literal, $sha:literal)),* $(,)?) => {
        &[$(Voice { name: $name, british: $name.as_bytes()[0] == b'b', grade: $grade, sha256: $sha }),*]
    };
}

/// The English voices, best first (grades from the model's VOICES.md).
pub const VOICES: &[Voice] = voices![
    (
        "af_heart",
        "A",
        "d583ccff3cdca2f7fae535cb998ac07e9fcb90f09737b9a41fa2734ec44a8f0b"
    ),
    (
        "af_bella",
        "A-",
        "f69d836209b78eb8c66e75e3cda491e26ea838a3674257e9d4e5703cbaf55c8b"
    ),
    (
        "af_nicole",
        "B-",
        "cd2191ab31b914ed7b318416b0e4440fdf392ddad9106a060819aa600a64f59a"
    ),
    (
        "bf_emma",
        "B-",
        "669fe0647f9dd04fcab92f1439a40eeb4c8b4ab1f82e4996fe3d918ce4a63b73"
    ),
    (
        "af_aoede",
        "C+",
        "4a004c33430762e2461eedb2013fad808ef4ab3121f5300f554476caf58d8361"
    ),
    (
        "af_kore",
        "C+",
        "9be5221b6a941c04b561959b8ff0b06e809444dcc4ab7e75a7b23606f691819e"
    ),
    (
        "af_sarah",
        "C+",
        "4409fbc125afabacc615d94db5398d847006a737b0247d6892b7a9a0007a2f0a"
    ),
    (
        "am_fenrir",
        "C+",
        "c27989f741f7ee34d273a39d8a595cc0837d35f5ced9a29b7cc162614616df43"
    ),
    (
        "am_michael",
        "C+",
        "1d1f21dd8da39c30705cd4c75d039d265e9bc4a2a93ed09bc9e1b1225eb95ba1"
    ),
    (
        "am_puck",
        "C+",
        "fcf73c989033e9233e0b98713eca600c8c74dcc1614b37009d5450ff4a2274a0"
    ),
    (
        "af_alloy",
        "C",
        "c4a6b876047fd7fb472edf4ebd63cfac7c3b958a7cae7c106e8f038ca6308c45"
    ),
    (
        "af_nova",
        "C",
        "18778272caa0d0eebaea251c35fd635f038434f9eee5e691d02a174bd328414f"
    ),
    (
        "bf_isabella",
        "C",
        "3754352c4aaa46d17f27654ab7518d65b62ad6163a0f55a5f4330c2da2c4e94f"
    ),
    (
        "bm_fable",
        "C",
        "f889083196807b4adb15e9204252165f503b8d33d3982e681c52443c49d798f1"
    ),
    (
        "bm_george",
        "C",
        "c4b235a4c1f2cd3b939fed08b899ce9385638b763f7b73a59616c4fc9bd6c9bc"
    ),
    (
        "af_sky",
        "C-",
        "4435255c9744f3f31659e0d714ab7689bf65d9e77ec1cce060f083912614f0b9"
    ),
    (
        "bm_lewis",
        "D+",
        "b8f671cef828c30e66fdf0b0756a76bba58f6bb3398cbbf27058642acbcedb97"
    ),
    (
        "af_jessica",
        "D",
        "a240a5e3c15b43563d6e923bdca8ef5613a23471d9b77653694012435df23bd8"
    ),
    (
        "af_river",
        "D",
        "00a2bcf82b1d86e8f19902ede58c65ccf6c0e43b44b7d74fad54e5d8933c9c30"
    ),
    (
        "am_echo",
        "D",
        "3968b92c3c4cd1c4416dbded36c13eaa388a90d5788d02a13e4d781f5f8cf3c3"
    ),
    (
        "am_eric",
        "D",
        "e8b5be17edd1e3636901ce7598baafe2dc8dd8ff707a0c23bf9e461add7e2832"
    ),
    (
        "am_liam",
        "D",
        "52403be32fd047c6a44517cb0bcd6b134f2a18baa73e70ef41651e0eab921ade"
    ),
    (
        "am_onyx",
        "D",
        "da5d135b424164916d75a68ffb4c2abce3d7d5ccc82dd1ee6cf447ce286145e6"
    ),
    (
        "bf_alice",
        "D",
        "08afa6ba24da61ea5e8efa139e5aadc938d83f0a6da5a900adaf763ac1da5573"
    ),
    (
        "bf_lily",
        "D",
        "5e0ee32ebe64a467124976b14e69590746f1c4ce41a12b587a50c862edfea335"
    ),
    (
        "bm_daniel",
        "D",
        "6b3194bbceffb746733cbc22c8f593dd44e401a71d53895a2dca891bc595a1e8"
    ),
    (
        "am_santa",
        "D-",
        "61150cf726ab6c5ed7a99f90a304f91f5a72c00c592e89ec94e5df11c319227a"
    ),
    (
        "am_adam",
        "F+",
        "162b035ed91cfc48b6046982184c645f72edcdd1b82843347f605d7bf7b15716"
    ),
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

/// Where the model and voices are kept.
pub fn folder() -> PathBuf {
    crate::config::data_dir().join("kokoro")
}

/// Whether everything a voice needs is downloaded already.
pub fn ready(voice_name: &str) -> bool {
    let Ok(voice) = voice(voice_name) else {
        return false;
    };
    let accent = if voice.british { "gb" } else { "us" };
    let dir = folder();
    dir.join(MODEL.0).is_file()
        && dir.join(format!("{}.bin", voice.name)).is_file()
        && DICTS
            .iter()
            .filter(|(n, _)| n.starts_with(accent))
            .all(|(n, _)| dir.join(n).is_file())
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

/// A file in the folder, downloaded (and checked) if it isn't there yet.
async fn ensure(
    name: &str,
    url: &str,
    sha: &str,
    notify: &(dyn Fn(String) + Sync),
) -> anyhow::Result<PathBuf> {
    let path = folder().join(name);
    if path.is_file() {
        return Ok(path);
    }
    if !cfg!(feature = "cloud") {
        anyhow::bail!(
            "Kokoro needs {name} in {} (this build doesn't download; get it from {url})",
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
    let model = ensure(
        MODEL.0,
        &format!("{MODEL_REPO}/onnx/{}", MODEL.0),
        MODEL.1,
        notify,
    )
    .await?;
    let file = format!("{}.bin", voice.name);
    let voice_path = ensure(
        &file,
        &format!("{MODEL_REPO}/voices/{file}"),
        voice.sha256,
        notify,
    )
    .await?;
    let accent = if voice.british { "gb" } else { "us" };
    let mut dicts = Vec::new();
    for (name, sha) in DICTS.iter().filter(|(n, _)| n.starts_with(accent)) {
        dicts.push(ensure(name, &format!("{DICT_REPO}/{name}"), sha, notify).await?);
    }
    let british = voice.british;
    tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<f32>> {
        let cell = LOADED.get_or_init(|| Mutex::new(None));
        let mut loaded = cell.lock().unwrap_or_else(|e| e.into_inner());
        if loaded.is_none() {
            // Checked once a run: a file damaged on disk isn't loaded.
            anyhow::ensure!(
                sha256(&model)? == MODEL.1,
                "{} is damaged; delete it to download it again",
                model.display()
            );
            let environment = ort::environment::init().with_name("mage-kokoro").build()?;
            let session = ort::session::Session::builder(&environment)?.commit_from_file(&model)?;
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
        let bytes = std::fs::read(&voice_path)?;
        Ok(bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect())
    })
    .await?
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
        assert!(VOICES.iter().all(|v| v.sha256.len() == 64));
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
        let have = folder().join(MODEL.0).is_file()
            && folder().join("af_heart.bin").is_file()
            && folder().join("us_gold.json").is_file()
            && folder().join("us_silver.json").is_file();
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
