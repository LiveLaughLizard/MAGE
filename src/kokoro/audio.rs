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
    Ok(())
}
