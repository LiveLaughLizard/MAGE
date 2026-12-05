//! Playing speech on the computer's own speakers, with no program to install: sound
//! goes to the default output device through the system's audio (ALSA, CoreAudio or
//! WASAPI, via cpal).
//!
//! Samples arrive while later sentences are still being made, so speech starts as
//! soon as the first one is ready. The player runs on a thread of its own (an audio
//! stream can't always move between threads) until the speech ends or it's stopped.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Speech queued for the speakers.
#[derive(Clone, Default)]
pub struct Queue {
    samples: Arc<Mutex<VecDeque<f32>>>,
    /// No more samples are coming.
    finished: Arc<AtomicBool>,
    /// Stop now (the user pressed esc).
    stop: Arc<AtomicBool>,
    /// The player has played everything, or given up.
    done: Arc<AtomicBool>,
}

impl Queue {
    /// Adds samples (mono, at the rate the queue was made for).
    pub fn push(&self, samples: &[f32]) {
        self.samples
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(samples.iter().copied());
    }

    pub fn finish(&self) {
        self.finished.store(true, Ordering::SeqCst);
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Whether it's still talking.
    pub fn busy(&self) -> bool {
        !self.done.load(Ordering::SeqCst)
    }
}

/// Starts playing what arrives in a new queue, made at `rate` Hz (mono).
pub fn play(rate: u32) -> anyhow::Result<Queue> {
    let queue = Queue::default();
    let player = queue.clone();
    let (ready, started) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("mage-speech".into())
        .spawn(move || {
            let result = run(&player, rate, &ready);
            if let Err(error) = &result {
                let _ = ready.send(Err(anyhow::anyhow!("{error:#}")));
            }
            player.done.store(true, Ordering::SeqCst);
        })?;
    started
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| anyhow::anyhow!("the speakers didn't start"))??;
    Ok(queue)
}

fn run(
    queue: &Queue,
    rate: u32,
    ready: &std::sync::mpsc::Sender<anyhow::Result<()>>,
) -> anyhow::Result<()> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("there's no sound output device"))?;
    let supported = device.default_output_config()?;
    let config = supported.config();
    let channels = config.channels as usize;
    // Simple linear resampling from the model's rate to the device's.
    let step = rate as f64 / config.sample_rate as f64;
    let samples = queue.samples.clone();
    let finished = queue.finished.clone();
    let stop = queue.stop.clone();
    let mut position = 0.0f64;
    let mut current = 0.0f32;
    let mut next = 0.0f32;
    let mut primed = false;
    let drained = Arc::new(AtomicBool::new(false));
    let drained_cb = drained.clone();
    let stream = device.build_output_stream::<f32, _, _>(
        config,
        move |out: &mut [f32], _| {
            let mut queue = samples.lock().unwrap_or_else(|e| e.into_inner());
            for frame in out.chunks_mut(channels) {
                let value = if stop.load(Ordering::Relaxed) {
                    0.0
                } else {
                    if !primed {
                        match (queue.pop_front(), queue.pop_front()) {
                            (Some(a), Some(b)) => {
                                current = a;
                                next = b;
                                primed = true;
                            }
                            (Some(a), None) => queue.push_front(a),
                            _ => {}
                        }
                    }
                    if primed {
                        position += step;
                        while position >= 1.0 {
                            position -= 1.0;
                            current = next;
                            match queue.pop_front() {
                                Some(s) => next = s,
                                None => {
                                    primed = false;
                                    break;
                                }
                            }
                        }
                        current + (next - current) * position as f32
                    } else {
                        if finished.load(Ordering::Relaxed) && queue.is_empty() {
                            drained_cb.store(true, Ordering::Relaxed);
                        }
                        0.0
                    }
                };
                frame.fill(value);
            }
            set_activity(Activity::Speaking, loudness(out));
        },
        |error| tracing::warn!("speech playback: {error}"),
        None,
    )?;
    stream.play()?;
    let _ = ready.send(Ok(()));
    while !queue.stop.load(Ordering::SeqCst) && !drained.load(Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(50));
    }
    // Let the device play out its last buffer.
    std::thread::sleep(Duration::from_millis(150));
    drop(stream);
    set_activity(Activity::Idle, 0.0);
    Ok(())
}

/// Sound at another sample rate (linear interpolation; fine for speech).
pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.is_empty() {
        return samples.to_vec();
    }
    let step = from as f64 / to as f64;
    let count = (samples.len() as f64 / step) as usize;
    (0..count)
        .map(|i| {
            let at = i as f64 * step;
            let low = at.floor() as usize;
            let high = (low + 1).min(samples.len() - 1);
            let t = (at - low as f64) as f32;
            samples[low] + (samples[high] - samples[low]) * t
        })
        .collect()
}

// ---- What's being heard or said, for the voice visualizer ----

/// What the voice is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    /// The microphone is open.
    Listening,
    /// Speech is playing.
    Speaking,
}

static LEVEL: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static ACTIVITY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn set_activity(activity: Activity, level: f32) {
    ACTIVITY.store(activity as u8, Ordering::Relaxed);
    LEVEL.store(level.to_bits(), Ordering::Relaxed);
}

/// How loud the voice is now (0 to about 1) and what it's doing.
pub fn now() -> (f32, Activity) {
    let activity = match ACTIVITY.load(Ordering::Relaxed) {
        1 => Activity::Listening,
        2 => Activity::Speaking,
        _ => Activity::Idle,
    };
    (f32::from_bits(LEVEL.load(Ordering::Relaxed)), activity)
}

/// A level that reads well: speech's loudness, raised so quiet speech still shows.
fn loudness(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
    (rms * 4.0).sqrt().min(1.0)
}

// ---- The microphone ----

/// How a recording ends.
#[derive(Clone, Copy, Debug)]
pub enum Until {
    /// After the speaker pauses (or `wait` passes with nobody speaking).
    Pause { wait: Duration },
    /// After a fixed time.
    Time(Duration),
}

/// Records from the default microphone, as `rate` Hz mono. `None` when it ended
/// with nobody speaking (`Until::Pause`) or was stopped.
/// Why recording couldn't start, said so a person can fix it: usually no microphone is
/// plugged in, or the system has its input turned off.
fn no_microphone(error: impl std::fmt::Display) -> anyhow::Error {
    anyhow::anyhow!(
        "MAGE couldn't open a microphone ({error}). Check that one is plugged in and turned on in your system's sound settings."
    )
}

pub fn record(
    rate: u32,
    until: Until,
    longest: Duration,
    stop: &AtomicBool,
) -> anyhow::Result<Option<Vec<f32>>> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| no_microphone("there isn't one"))?;
    let supported = device.default_input_config().map_err(no_microphone)?;
    let format = supported.sample_format();
    let config = supported.config();
    let channels = config.channels as usize;
    let device_rate = config.sample_rate;
    let heard: Arc<Mutex<Vec<f32>>> = Arc::default();
    let error = |e| tracing::warn!("microphone: {e}");
    macro_rules! stream {
        ($t:ty) => {{
            let heard = heard.clone();
            device
                .build_input_stream::<$t, _, _>(
                    config,
                    move |data: &[$t], _| {
                        let mono = data.chunks(channels).map(|frame| {
                            frame
                                .iter()
                                .map(|s| cpal::Sample::to_sample::<f32>(*s))
                                .sum::<f32>()
                                / channels as f32
                        });
                        heard.lock().unwrap_or_else(|e| e.into_inner()).extend(mono);
                    },
                    error,
                    None,
                )
                .map_err(no_microphone)?
        }};
    }
    let stream = match format {
        cpal::SampleFormat::F32 => stream!(f32),
        cpal::SampleFormat::I16 => stream!(i16),
        cpal::SampleFormat::U16 => stream!(u16),
        cpal::SampleFormat::I32 => stream!(i32),
        other => anyhow::bail!("the microphone gives {other:?} samples, which MAGE can't read"),
    };
    stream.play().map_err(no_microphone)?;
    let started = std::time::Instant::now();
    let block = (device_rate as usize / 1000 * 30).max(1);
    let mut read = 0;
    let mut floor = f32::MAX;
    let mut spoke = false;
    let mut quiet_since: Option<std::time::Instant> = None;
    let said = loop {
        std::thread::sleep(Duration::from_millis(30));
        if stop.load(Ordering::Relaxed) {
            break None;
        }
        let elapsed = started.elapsed();
        let fresh: Vec<f32> = {
            let all = heard.lock().unwrap_or_else(|e| e.into_inner());
            let fresh = all[read..].to_vec();
            read = all.len();
            fresh
        };
        for chunk in fresh.chunks(block) {
            let level = loudness(chunk);
            set_activity(Activity::Listening, level);
            // The room's own noise, learned from the quietest moments.
            floor = floor.min(level.max(0.01));
            let speaking = level > (floor * 2.5).max(0.12);
            if speaking {
                spoke = true;
                quiet_since = None;
            } else if spoke && quiet_since.is_none() {
                quiet_since = Some(std::time::Instant::now());
            }
        }
        match until {
            Until::Time(length) if elapsed >= length => break Some(()),
            Until::Pause { wait } => {
                if quiet_since.is_some_and(|q| q.elapsed() >= Duration::from_millis(1200)) {
                    break Some(());
                }
                if !spoke && elapsed >= wait {
                    break None;
                }
            }
            _ => {}
        }
        if elapsed >= longest {
            break spoke.then_some(());
        }
    };
    drop(stream);
    set_activity(Activity::Idle, 0.0);
    if said.is_none() {
        return Ok(None);
    }
    let all = std::mem::take(&mut *heard.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(Some(resample(&all, device_rate, rate)))
}

/// 16-bit mono WAV bytes, for programs that read sound from a file.
pub fn wav(samples: &[f32], rate: u32) -> Vec<u8> {
    let len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + len as usize);
    out.extend(b"RIFF");
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(len.to_le_bytes());
    for s in samples {
        out.extend(((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    out
}

/// Samples back from [`wav`]'s format (16-bit mono PCM); its rate too.
pub fn read_wav(bytes: &[u8]) -> anyhow::Result<(Vec<f32>, u32)> {
    anyhow::ensure!(
        bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
        "not a WAV file"
    );
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]).max(1) as usize;
    // Find the data chunk (other chunks can come first).
    let mut at = 12;
    while at + 8 <= bytes.len() {
        let size = u32::from_le_bytes([bytes[at + 4], bytes[at + 5], bytes[at + 6], bytes[at + 7]])
            as usize;
        if &bytes[at..at + 4] == b"data" {
            let data = &bytes[at + 8..(at + 8 + size).min(bytes.len())];
            let samples: Vec<f32> = data
                .as_chunks::<2>()
                .0
                .chunks(channels)
                .map(|frame| {
                    frame
                        .iter()
                        .map(|b| i16::from_le_bytes(*b) as f32 / 32768.0)
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            return Ok((samples, rate));
        }
        at += 8 + size + (size % 2);
    }
    anyhow::bail!("the WAV file has no sound in it")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_round_trips_and_resampling_keeps_length() {
        let samples: Vec<f32> = (0..1600).map(|i| (i as f32 / 50.0).sin() * 0.5).collect();
        let (back, rate) = read_wav(&wav(&samples, 16_000)).unwrap();
        assert_eq!(rate, 16_000);
        assert_eq!(back.len(), samples.len());
        assert!((back[100] - samples[100]).abs() < 0.001);
        assert_eq!(resample(&samples, 24_000, 16_000).len(), 1066);
        assert!(loudness(&[0.0; 10]) == 0.0 && loudness(&[0.5; 10]) > 0.9);
    }
}
