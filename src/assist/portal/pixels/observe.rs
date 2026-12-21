//! Session-local observation. Only verified frames reach this filter.
use super::PERIOD;
use image::RgbaImage;
use std::{collections::VecDeque, time::Duration};

const TILE: usize = 32;
const HISTORY: usize = 8;

#[derive(Default)]
pub(in crate::assist::portal) struct Observer {
    last: Option<RgbaImage>,
    recent: VecDeque<Vec<u8>>,
    repeats: u8,
}

// A sparse thumbnail is enough for recognizing recent scenes, but not for
// deciding whether to redraw: a single typed character can miss every sample.
fn thumbnail(frame: &RgbaImage) -> Vec<u8> {
    let mut pixels = Vec::new();
    for y in (0..frame.height()).step_by(frame.height().div_ceil(72) as usize) {
        for x in (0..frame.width()).step_by(frame.width().div_ceil(128) as usize) {
            pixels.extend_from_slice(&frame.get_pixel(x, y).0);
        }
    }
    pixels
}

fn changed_region(old: &RgbaImage, new: &RgbaImage) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = new.dimensions();
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    let mut count = 0;
    for y in (0..h).step_by(TILE) {
        let end = h.min(y + TILE as u32);
        for x in (0..w).step_by(TILE) {
            let edge = w.min(x + TILE as u32);
            if (y..end).any(|row| {
                let start = ((row * w + x) as usize) * 4;
                let range = start..start + (edge - x) as usize * 4;
                old.as_raw()[range.clone()] != new.as_raw()[range]
            }) {
                count += 1;
                left = left.min(x);
                right = right.max(edge);
                top = top.min(y);
                bottom = bottom.max(end);
            }
        }
    }
    // Ignore small activity such as a blinking caret for classification.
    (count >= 4).then(|| (left, top, right - left, bottom - top))
}

impl Observer {
    pub(in crate::assist::portal) fn accept(
        &mut self,
        frame: RgbaImage,
        publish: impl FnOnce(&RgbaImage, Option<(u32, u32, u32, u32)>) -> anyhow::Result<()>,
    ) -> anyhow::Result<Duration> {
        if self.last.as_ref() == Some(&frame) {
            self.repeats = self.repeats.saturating_add(1);
            return Ok(PERIOD
                * match self.repeats {
                    1..=2 => 1,
                    3..=5 => 2,
                    _ => 4,
                });
        }
        self.repeats = 0;
        let thumb = thumbnail(&frame);
        let familiar = self.recent.contains(&thumb);
        let region = self
            .last
            .as_ref()
            .filter(|old| !familiar && old.dimensions() == frame.dimensions())
            .and_then(|old| changed_region(old, &frame));
        publish(&frame, region)?;
        if !familiar {
            if self.recent.len() == HISTORY {
                self.recent.pop_front();
            }
            self.recent.push_back(thumb);
        }
        self.last = Some(frame);
        Ok(PERIOD)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_backs_off_but_even_unsampled_edits_wake_preview() {
        let mut observer = Observer::default();
        let mut frame = RgbaImage::new(256, 144);
        observer.accept(frame.clone(), |_, _| Ok(())).unwrap();
        for _ in 0..8 {
            assert!(observer.accept(frame.clone(), |_, _| panic!()).is_ok());
        }
        assert_eq!(
            observer.accept(frame.clone(), |_, _| panic!()).unwrap(),
            Duration::from_secs(1)
        );
        frame.get_pixel_mut(1, 1).0[0] = 1;
        assert_eq!(
            observer
                .accept(frame, |_, region| {
                    assert!(region.is_none());
                    Ok(())
                })
                .unwrap(),
            PERIOD
        );
    }

    #[test]
    fn only_novel_large_changes_yield_a_crop_and_history_is_bounded() {
        let mut observer = Observer::default();
        for value in (0..12).chain([10]) {
            let mut frame = RgbaImage::new(129, 129);
            for y in 32..96 {
                for x in 32..96 {
                    frame.get_pixel_mut(x, y).0[0] = value;
                }
            }
            let novel =
                value != 0 && observer.last.as_ref().unwrap().get_pixel(32, 32).0[0] < value;
            observer
                .accept(frame, |_, region| {
                    assert_eq!(region, novel.then_some((32, 32, 64, 64)));
                    Ok(())
                })
                .unwrap();
        }
        assert_eq!(observer.recent.len(), HISTORY);
    }
}
