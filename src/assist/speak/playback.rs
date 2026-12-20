use super::*;
use std::collections::VecDeque;
use std::sync::MutexGuard;

// Only the worker resamples. The device callback never allocates or waits.
#[derive(Default)]
struct Queue {
    frames: Mutex<VecDeque<f32>>,
}

impl Queue {
    fn push(&self, samples: Vec<i16>, rate: usize) -> Result<(), String> {
        if samples.len() > RATE * 6 {
            return Err("Live playback fell behind.".into());
        }
        let converted: Vec<_> = resample(samples, rate).collect();
        let mut frames = self.frames.lock().map_err(|_| "Playback failed.")?;
        if frames.len() + converted.len() > rate * 6 {
            return Err("Live playback fell behind.".into());
        }
        frames.extend(converted);
        Ok(())
    }

    fn render<T: cpal::SizedSample + cpal::FromSample<f32>>(
        &self,
        health: &DeviceHealth,
        out: &mut [T],
        channels: usize,
    ) {
        out.fill(T::from_sample(0.0));
        if channels == 0 || !out.len().is_multiple_of(channels) {
            health.fail();
            return;
        }
        if out.is_empty() {
            return;
        }
        health.progress();
        if let Ok(mut frames) = self.frames.try_lock() {
            for frame in out.chunks_mut(channels) {
                if health.failed() {
                    break;
                }
                let Some(sample) = frames.pop_front() else {
                    break;
                };
                frame.fill(T::from_sample(sample));
            }
        }
    }

    fn interrupt(&self) {
        if let Ok(mut frames) = self.frames.lock() {
            frames.clear();
        }
    }
}

pub(in crate::assist) struct Playback {
    active: std::cell::RefCell<Active<cpal::Stream>>,
    route: Route,
    _session: MutexGuard<'static, ()>,
    queue: Arc<Queue>,
    rate: usize,
}

struct Route {
    host: cpal::Host,
    id: cpal::DeviceId,
    device: cpal::Device,
    config: cpal::StreamConfig,
    format: cpal::SampleFormat,
}

impl Route {
    fn check(&self, health: &DeviceHealth) -> Result<(), String> {
        check_idle()?;
        let current = self.host.default_output_device().and_then(|d| d.id().ok());
        health.check_default("Live playback", &self.id, current)?;
        check_idle()
    }

    fn build(
        &self,
        queue: Arc<Queue>,
        health: Arc<DeviceHealth>,
    ) -> Result<cpal::Stream, cpal::Error> {
        let device = &self.device;
        let config = self.config;
        match self.format {
            cpal::SampleFormat::F32 => output::<f32>(device, config, queue, health),
            cpal::SampleFormat::I16 => output::<i16>(device, config, queue, health),
            cpal::SampleFormat::U16 => output::<u16>(device, config, queue, health),
            cpal::SampleFormat::I32 => output::<i32>(device, config, queue, health),
            _ => Err(cpal::ErrorKind::UnsupportedConfig.into()),
        }
    }
}

impl Playback {
    pub(in crate::assist) fn open(expected: &cpal::DeviceId) -> Result<Self, String> {
        let session = SESSION.try_lock().map_err(|_| "Speech is busy.")?;
        check_idle()?;
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("No default audio output.")?;
        let id = device.id().map_err(|_| "Cannot identify audio output.")?;
        if &id != expected {
            return Err("Audio device changed. Review it again.".into());
        }
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let config = crate::assist::speech::stream_config(&supported);
        let rate = config.sample_rate as usize;
        if !(8_000..=192_000).contains(&rate) || !(1..=8).contains(&config.channels) {
            return Err("Unsupported audio output configuration.".into());
        }
        let queue = Arc::new(Queue::default());
        let route = Route {
            host,
            id,
            device,
            config,
            format: supported.sample_format(),
        };
        let active = Active::start(
            |health| route.check(health),
            |health| route.build(queue.clone(), health),
            StreamTrait::play,
        )?;
        Ok(Self {
            active: active.into(),
            route,
            _session: session,
            queue,
            rate,
        })
    }

    pub(in crate::assist) fn check_device(&self) -> Result<(), String> {
        self.poll()?;
        self.route.check(&self.active.borrow().health)
    }

    fn poll(&self) -> Result<(), String> {
        check_idle()?;
        self.active.borrow_mut().poll(
            "Live playback",
            || Ok(()),
            |health| self.route.check(health),
            |health| self.route.build(self.queue.clone(), health),
            StreamTrait::play,
        )
    }

    pub(in crate::assist) fn push(&self, samples: Vec<i16>) -> Result<(), String> {
        self.poll()?;
        self.queue.push(samples, self.rate)
    }

    pub(in crate::assist) fn playing(&self) -> Result<bool, String> {
        self.poll()?;
        let frames = self.queue.frames.lock().map_err(|_| "Playback failed.")?;
        Ok(!frames.is_empty())
    }

    pub(in crate::assist) fn interrupt(&self) {
        self.queue.interrupt();
    }
}

fn output<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    queue: Arc<Queue>,
    health: Arc<DeviceHealth>,
) -> Result<cpal::Stream, cpal::Error> {
    let channels = usize::from(config.channels);
    let failed = health.clone();
    let mut recovered = false;
    device.build_output_stream(
        config,
        move |out: &mut [T], _| {
            if crate::assist::cancelled() {
                out.fill(T::from_sample(0.0));
            } else {
                queue.render(&health, out, channels);
            }
        },
        move |error| failed.output_error(error.kind(), &mut recovered),
        Some(Duration::from_secs(2)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn six_second_queue_rejects_oversize_and_cumulative_overflow() {
        let queue = Queue::default();
        assert!(queue.push(vec![1; RATE * 6 + 1], 48_000).is_err());
        assert!(queue.frames.lock().unwrap().is_empty());
        queue.push(vec![1; RATE * 6], 48_000).unwrap();
        assert!(queue.push(vec![1], 48_000).is_err());
        assert_eq!(queue.frames.lock().unwrap().len(), 48_000 * 6);
    }

    #[test]
    fn interruption_discards_old_frames_but_only_device_loss_mutes_new_ones() {
        let queue = Queue::default();
        let health = DeviceHealth::default();
        let mut out = [1.0_f32; 2];
        queue.frames.lock().unwrap().extend([0.25; 4]);
        queue.interrupt();
        queue.frames.lock().unwrap().push_back(0.5);
        queue.render(&health, &mut out, 1);
        assert_eq!(out, [0.5, 0.0]);
        queue.frames.lock().unwrap().push_back(0.25);
        health.fail();
        queue.render(&health, &mut out, 1);
        assert_eq!(out, [0.0; 2]);
        assert!(health.check("Live playback").is_err());
    }

    #[test]
    fn changed_output_mutes_already_queued_audio() {
        let queue = Queue::default();
        queue.frames.lock().unwrap().push_back(0.5);
        let health = DeviceHealth::default();
        let result = health.check_default("Live playback", &1, Some(2));
        assert!(result.is_err());
        let mut out = [1.0_f32; 2];
        queue.render(&health, &mut out, 2);
        assert_eq!(out, [0.0; 2]);
    }

    #[test]
    fn incomplete_output_frames_fail_silently_without_consuming_audio() {
        let queue = Queue::default();
        queue.frames.lock().unwrap().push_back(0.5);
        let mut out = [1.0_f32; 1];
        let health = DeviceHealth::default();
        queue.render(&health, &mut out, 2);
        assert!(health.failed());
        assert_eq!(out, [0.0]);
        assert_eq!(queue.frames.lock().unwrap().len(), 1);
    }

    #[test]
    fn callback_duplicates_mono_and_silences_underruns_and_contention() {
        let queue = Queue::default();
        let health = DeviceHealth::default();
        let mut out = [1.0_f32; 4];
        let mut frames = queue.frames.lock().unwrap();
        frames.push_back(0.25);
        queue.render(&health, &mut out, 2);
        assert_eq!(out, [0.0; 4]);
        drop(frames);
        queue.render(&health, &mut out, 2);
        assert_eq!(out, [0.25, 0.25, 0.0, 0.0]);
    }

    #[test]
    fn replacing_live_output_matches_uninterrupted_stereo_at_every_split() {
        let render = |split: usize| {
            let queue = Queue::default();
            queue.push(vec![100, -200, 300, -400], 48_000).unwrap();
            let mut active = Active::start(|_| Ok(()), |_| Ok(()), |_| Ok(())).unwrap();
            let mut out = [0.0_f32; 24];
            queue.render(&active.health, &mut out[..split], 2);
            let retired = active.health.clone();
            if split < out.len() {
                retired.output_error(cpal::ErrorKind::StreamInvalidated, &mut false);
                active
                    .poll(
                        "Live playback",
                        || Ok(()),
                        |_| Ok(()),
                        |_| Ok(()),
                        |_| Ok(()),
                    )
                    .unwrap();
                let mut stale = [1.0_f32; 2];
                queue.render(&retired, &mut stale, 2);
                assert_eq!(stale, [0.0; 2]);
            }
            queue.render(&active.health, &mut out[split..], 2);
            out
        };
        let expected = render(24);
        assert_ne!(expected[0], 0.0);
        for split in (0..24).step_by(2) {
            assert_eq!(render(split), expected);
        }
    }
}
