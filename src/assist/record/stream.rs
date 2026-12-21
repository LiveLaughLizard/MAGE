//! Keep GIF bytes or bounded, downscaled WebM frames until sharing ends.
use super::*;

enum Encoder {
    Gif(
        Box<gif::Encoder<Limited<Vec<u8>>>>,
        Option<gif::Frame<'static>>,
    ),
    #[cfg(feature = "assist-webm")]
    Webm(Vec<(Duration, av1::Sample)>),
}

pub(crate) struct Recording {
    duration: Duration,
    extension: &'static str,
    started: Option<(Instant, (u32, u32))>,
    last: Duration,
    encoder: Option<Encoder>,
}

impl Recording {
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let usage = "Use portal record [gif|webm] SECONDS (1–15).";
        let (extension, seconds) = match text.split_once(' ') {
            Some(("webm", seconds)) => ("webm", seconds),
            Some(("gif", seconds)) => ("gif", seconds),
            None => ("gif", text),
            _ => return Err(usage.into()),
        };
        if extension == "webm" && !cfg!(feature = "assist-webm") {
            return Err("WebM recording requires assist-webm.".into());
        }
        let seconds = seconds
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=15).contains(n))
            .ok_or(usage)?;
        Ok(Self {
            duration: Duration::from_secs(seconds),
            extension,
            started: None,
            last: Duration::ZERO,
            encoder: None,
        })
    }

    pub(crate) fn duration(&self) -> Duration {
        self.duration
    }

    pub(crate) fn review(&self) -> String {
        format!(
            "Record the entire Wayland monitor you select for {}s and save a private silent {} in assist/recordings? Stop discards the recording.",
            self.duration.as_secs(),
            self.extension.to_uppercase()
        )
    }

    pub(crate) fn push(&mut self, image: RgbaImage) -> Result<(), String> {
        check_cancelled()?;
        let now = Instant::now();
        let (start, size) = *self.started.get_or_insert((now, image.dimensions()));
        if image.dimensions() != size {
            return Err("Display changed during recording.".into());
        }
        let timestamp = now.duration_since(start).min(self.duration);
        if self.encoder.is_none() {
            self.encoder = Some(match self.extension {
                #[cfg(feature = "assist-webm")]
                "webm" => Encoder::Webm(Vec::new()),
                _ => Encoder::Gif(Box::new(gif_encoder(Vec::new(), size)?), None),
            });
        }
        match self.encoder.as_mut().unwrap() {
            Encoder::Gif(encoder, pending) => {
                if let Some(mut previous) = pending.replace(indexed(image)) {
                    previous.delay = ticks(timestamp - self.last);
                    encoder.write_frame(&previous).map_err(gif_error)?;
                }
            }
            #[cfg(feature = "assist-webm")]
            Encoder::Webm(frames) => {
                // At most 60 unpadded 1080p samples use less than 178 MiB.
                if frames.len() < 60 && (frames.is_empty() || timestamp - self.last >= PERIOD) {
                    let target = mux::target_size(size, (1920, 1080))?;
                    frames.push((timestamp, av1::sample(&image, target)));
                } else {
                    return Ok(());
                }
            }
        }
        self.last = timestamp;
        check_cancelled()
    }

    pub(crate) fn finish(
        self,
        root: &Path,
        closed: Result<(), String>,
        progress: &dyn Fn(String) -> bool,
    ) -> Result<String, String> {
        closed?;
        check_cancelled()?;
        if !progress(format!(
            "Capture ended. Saving {}. Stop to discard.",
            self.extension.to_uppercase()
        )) {
            return Err("Viewer closed.".into());
        }
        let bytes = match self.encoder {
            Some(Encoder::Gif(mut encoder, Some(mut frame))) => {
                frame.delay = ticks(self.duration - self.last);
                encoder.write_frame(&frame).map_err(gif_error)?;
                encoder.into_inner().map_err(gif_error)?.writer
            }
            #[cfg(feature = "assist-webm")]
            Some(Encoder::Webm(frames)) if !frames.is_empty() => {
                let mut writer = Limited {
                    writer: Vec::new(),
                    remaining: MAX_BYTES,
                };
                let mut encoder = mux::start_track(&mut writer, frames[0].1.size, self.duration)?;
                let total = frames.len();
                let mut update = Instant::now();
                for (index, (timestamp, frame)) in frames.into_iter().enumerate() {
                    check_cancelled()?;
                    if update.elapsed() >= Duration::from_secs(1) {
                        if !progress(format!(
                            "Encoded {index} of {total} frames. Stop to discard."
                        )) {
                            return Err("Viewer closed.".into());
                        }
                        update = Instant::now();
                    }
                    mux::write_frame(&mut writer, &mut encoder, &frame, timestamp)?;
                }
                writer.writer
            }
            _ => return Err("No Wayland frames received.".into()),
        };
        write_clip(
            root,
            self.duration.as_secs() as u8,
            self.extension,
            |file, _| file.write_all(&bytes).map_err(save_error),
        )
    }
}

fn ticks(duration: Duration) -> u16 {
    (duration.as_millis() / 10).max(1) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "assist-webm")]
    #[test]
    fn webm_preserves_desktop_detail_within_the_frame_budget() {
        for (source, expected) in [
            ((1920, 1080), (1920, 1080)),
            ((2160, 3840), (1080, 1920)),
            ((1440, 1440), (1080, 1080)),
            ((801, 601), (800, 600)),
        ] {
            let mut stream = Recording::parse("webm 1").unwrap();
            stream.push(RgbaImage::new(source.0, source.1)).unwrap();
            let Some(Encoder::Webm(frames)) = stream.encoder else {
                panic!("Expected WebM frames.");
            };
            assert_eq!(frames[0].1.size, expected);
        }
    }

    #[test]
    fn only_completed_streams_are_saved() {
        for format in [
            "gif",
            #[cfg(feature = "assist-webm")]
            "webm",
        ] {
            let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            let recording = || Recording::parse(&format!("{format} 2")).unwrap();
            assert!(recording().finish(&root, Ok(()), &|_| true).is_err());
            for revoked in [true, false] {
                let mut stream = recording();
                assert!(stream.review().contains(&format.to_uppercase()));
                stream.push(RgbaImage::new(64, 64)).unwrap();
                stream.push(RgbaImage::new(64, 64)).unwrap();
                if revoked {
                    assert!(
                        stream
                            .finish(&root, Err("revoked".into()), &|_| unreachable!())
                            .is_err()
                    );
                    assert!(!root.exists());
                } else {
                    let saving = std::cell::Cell::new(false);
                    stream
                        .finish(&root, Ok(()), &|status| {
                            if status.starts_with("Capture ended.") {
                                assert!(!root.exists());
                                saving.set(true);
                            }
                            true
                        })
                        .unwrap();
                    assert!(saving.get());
                    let path = root
                        .join("recordings")
                        .read_dir()
                        .unwrap()
                        .next()
                        .unwrap()
                        .unwrap()
                        .path();
                    assert_eq!(path.extension().unwrap(), format);
                    let bytes = fs::read(path).unwrap();
                    if format == "gif" {
                        let mut decoder = gif::DecodeOptions::new().read_info(&bytes[..]).unwrap();
                        assert!(decoder.read_next_frame().unwrap().is_some());
                        assert!(decoder.read_next_frame().unwrap().is_some());
                    } else {
                        assert!(bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]));
                    }
                    fs::remove_dir_all(&root).unwrap();
                }
            }
        }
    }

    #[test]
    fn validates_duration_format_and_geometry() {
        for bad in ["", "0", "gif 16", "mp4 3", "3 extra"] {
            assert!(Recording::parse(bad).is_err());
        }
        assert_eq!(
            Recording::parse("webm 1").is_ok(),
            cfg!(feature = "assist-webm")
        );
        let mut stream = Recording::parse("15").unwrap();
        stream.push(RgbaImage::new(16, 16)).unwrap();
        assert!(stream.push(RgbaImage::new(17, 16)).is_err());
    }
}
