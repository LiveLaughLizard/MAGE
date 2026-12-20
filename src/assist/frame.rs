//! Capture geometry. All rectangles are half-open. Only DesktopPx and Rect include the global origin.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayId(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DisplayEpoch(pub u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FrameId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopPx {
    pub x: i32,
    pub y: i32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridPoint {
    pub x: u16,
    pub y: u16,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImagePx {
    pub x: u32,
    pub y: u32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    fn right(self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }
    fn bottom(self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }
    /// The last pixel must fit in desktop coordinates, not the exclusive edge.
    pub(super) fn valid_display_bounds(self) -> bool {
        self.width > 0
            && self.height > 0
            && self.right() - 1 <= i64::from(i32::MAX)
            && self.bottom() - 1 <= i64::from(i32::MAX)
    }
    pub fn contains(self, point: DesktopPx) -> bool {
        point.x >= self.x
            && point.y >= self.y
            && i64::from(point.x) < self.right()
            && i64::from(point.y) < self.bottom()
    }
    pub fn clip(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = self.right().min(other.right()) - i64::from(x);
        let height = self.bottom().min(other.bottom()) - i64::from(y);
        (width > 0 && height > 0).then_some(Self {
            x,
            y,
            width: width as u32,
            height: height as u32,
        })
    }
    pub fn center(self) -> Option<DesktopPx> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        Some(DesktopPx {
            x: self.x.checked_add_unsigned(self.width / 2)?,
            y: self.y.checked_add_unsigned(self.height / 2)?,
        })
    }
}

/// Clockwise rotation required to present the captured pixels on the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Upright,
    Right,
    Inverted,
    Left,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub id: FrameId,
    pub display: DisplayId,
    pub epoch: DisplayEpoch,
    /// Milliseconds on the session's monotonic clock.
    pub captured_ms: u64,
    pub source_window: Option<u64>,
    pub bounds: Rect,
    pub crop: Rect,
    pub rotation: Rotation,
    pub scale: f64,
}

impl Frame {
    pub fn full(
        id: FrameId,
        display: DisplayId,
        epoch: DisplayEpoch,
        captured_ms: u64,
        bounds: Rect,
        source_window: Option<u64>,
    ) -> Result<Self, &'static str> {
        let frame = Self {
            id,
            display,
            epoch,
            captured_ms,
            source_window,
            bounds,
            crop: bounds,
            rotation: Rotation::Upright,
            scale: 1.0,
        };
        frame
            .valid()
            .then_some(frame)
            .ok_or("Invalid display bounds.")
    }
    pub fn valid(self) -> bool {
        self.scale.is_finite()
            && self.scale > 0.0
            && self.logical_size().0.is_finite()
            && self.logical_size().1.is_finite()
            && self.bounds.valid_display_bounds()
            && self.crop.clip(self.bounds) == Some(self.crop)
    }
    pub fn same_geometry(self, other: Self) -> bool {
        self.valid()
            && self.display == other.display
            && self.epoch == other.epoch
            && self.bounds == other.bounds
            && self.crop == other.crop
            && self.rotation == other.rotation
            && self.scale == other.scale
            && self.source_window == other.source_window
    }
    pub fn fresh(self, now_ms: u64, max_age_ms: u64) -> bool {
        self.valid()
            && now_ms
                .checked_sub(self.captured_ms)
                .is_some_and(|age| age <= max_age_ms)
    }
    pub fn logical_size(self) -> (f64, f64) {
        (
            f64::from(self.bounds.width) / self.scale,
            f64::from(self.bounds.height) / self.scale,
        )
    }
    pub fn image_size(self) -> (u32, u32) {
        match self.rotation {
            Rotation::Upright | Rotation::Inverted => (self.crop.width, self.crop.height),
            Rotation::Left | Rotation::Right => (self.crop.height, self.crop.width),
        }
    }
    pub fn grid(self, point: GridPoint) -> Option<DesktopPx> {
        self.grid_xy(point.x.into(), point.y.into())
    }
    /// Preserve fractional grid coordinates until the final pixel rounding.
    pub fn grid_xy(self, x: f64, y: f64) -> Option<DesktopPx> {
        let (w, h) = self.image_size();
        let pixel = |n: f64, size: u32| {
            (0.0..=1000.0).contains(&n).then(|| {
                ((n * f64::from(size) / 1000.0).round() as u32).min(size.saturating_sub(1))
            })
        };
        self.image(ImagePx {
            x: pixel(x, w)?,
            y: pixel(y, h)?,
        })
    }
    pub fn image(self, ImagePx { x, y }: ImagePx) -> Option<DesktopPx> {
        let (w, h) = self.image_size();
        if !self.valid() || x >= w || y >= h {
            return None;
        }
        let (dx, dy) = match self.rotation {
            Rotation::Upright => (x, y),
            Rotation::Right => (h - 1 - y, x),
            Rotation::Inverted => (w - 1 - x, h - 1 - y),
            Rotation::Left => (y, w - 1 - x),
        };
        Some(DesktopPx {
            x: self.crop.x.checked_add_unsigned(dx)?,
            y: self.crop.y.checked_add_unsigned(dy)?,
        })
    }
    pub fn to_image(self, point: DesktopPx) -> Option<ImagePx> {
        if !self.valid() || !self.crop.contains(point) {
            return None;
        }
        let dx = point.x.abs_diff(self.crop.x);
        let dy = point.y.abs_diff(self.crop.y);
        let (w, h) = self.image_size();
        let (x, y) = match self.rotation {
            Rotation::Upright => (dx, dy),
            Rotation::Right => (dy, h - 1 - dx),
            Rotation::Inverted => (w - 1 - dx, h - 1 - dy),
            Rotation::Left => (w - 1 - dy, dx),
        };
        Some(ImagePx { x, y })
    }
    /// Logical coordinates are relative to the oriented display, not the crop.
    pub fn logical(self, point: LogicalPoint) -> Option<DesktopPx> {
        let (w, h) = self.logical_size();
        if !self.valid() || !(0.0..w).contains(&point.x) || !(0.0..h).contains(&point.y) {
            return None;
        }
        let pixel = |n: f64, size: u32| ((n * self.scale).round() as u32).min(size - 1);
        let p = DesktopPx {
            x: self
                .bounds
                .x
                .checked_add_unsigned(pixel(point.x, self.bounds.width))?,
            y: self
                .bounds
                .y
                .checked_add_unsigned(pixel(point.y, self.bounds.height))?,
        };
        self.crop.contains(p).then_some(p)
    }
    /// Map opposite region edges, not pixel centers. Clip before rounding outward.
    pub fn region(self, left: f64, top: f64, right: f64, bottom: f64) -> Option<Rect> {
        let (w, h) = self.image_size();
        let edges = |a: f64, b: f64, size: u32| {
            if !a.is_finite() || !b.is_finite() || a.max(0.0) >= b.min(1000.0) {
                return None;
            }
            let edge = |n: f64| n.clamp(0.0, 1000.0) * f64::from(size) / 1000.0;
            Some((
                edge(a).floor() as u32,
                (edge(b).ceil() as u32).checked_sub(1)?,
            ))
        };
        let (x, y) = (edges(left, right, w)?, edges(top, bottom, h)?);
        let a = self.image(ImagePx { x: x.0, y: y.0 })?;
        let b = self.image(ImagePx { x: x.1, y: y.1 })?;
        Some(Rect {
            x: a.x.min(b.x),
            y: a.y.min(b.y),
            width: a.x.abs_diff(b.x) + 1,
            height: a.y.abs_diff(b.y) + 1,
        })
    }
}

pub fn select(displays: &[DisplayId], choice: Option<DisplayId>) -> Option<DisplayId> {
    match (displays, choice) {
        ([only], None) => Some(*only),
        (_, Some(id)) if displays.iter().filter(|&&d| d == id).count() == 1 => Some(id),
        _ => None,
    }
}

/// One pending capture. A failed or revoked capture must replace any previous success.
#[derive(Default)]
pub struct Latest<T>(Option<(Frame, T)>);
impl<T> Latest<T> {
    pub fn replace(&mut self, capture: Option<(Frame, T)>) {
        self.0 = capture;
    }
    pub fn take(&mut self, selected: Frame, now_ms: u64, max_age_ms: u64) -> Option<(Frame, T)> {
        self.0
            .take()
            .filter(|(frame, _)| frame.same_geometry(selected) && frame.fresh(now_ms, max_age_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Frame {
        Frame::full(
            FrameId(3),
            DisplayId(1),
            DisplayEpoch(2),
            10,
            Rect {
                x: -1200,
                y: -100,
                width: 1200,
                height: 1920,
            },
            None,
        )
        .unwrap()
    }
    #[test]
    fn portrait_negative_origin_and_fractional_scale() {
        let mut f = fixture();
        f.scale = 1.25;
        assert_eq!(f.logical_size(), (960., 1536.));
        assert_eq!(
            f.grid(GridPoint { x: 1000, y: 1000 }),
            Some(DesktopPx { x: -1, y: 1819 })
        );
        assert_eq!(f.grid_xy(0., 0.), Some(DesktopPx { x: -1200, y: -100 }));
        assert_eq!(f.grid_xy(1.3, 500.), Some(DesktopPx { x: -1198, y: 860 }));
        assert_eq!(
            f.logical(LogicalPoint { x: 2., y: 4. }),
            Some(DesktopPx { x: -1197, y: -95 })
        );
        assert!(f.logical(LogicalPoint { x: 960., y: 0. }).is_none());
        for bad in [-1., 1001., f64::NAN, f64::INFINITY] {
            assert!(f.grid_xy(bad, 5.).is_none());
        }
        assert!(f.image(ImagePx { x: 1200, y: 0 }).is_none());
        f.scale = f64::NAN;
        assert!(!f.valid());
    }
    #[test]
    fn rotated_crop_round_trips_every_pixel() {
        let mut f = fixture();
        f.crop = Rect {
            x: -20,
            y: 50,
            width: 3,
            height: 5,
        };
        for (rotation, x, y) in [
            (Rotation::Upright, -20, 50),
            (Rotation::Right, -18, 50),
            (Rotation::Inverted, -18, 54),
            (Rotation::Left, -20, 54),
        ] {
            f.rotation = rotation;
            assert_eq!(f.grid_xy(0., 0.), Some(DesktopPx { x, y }));
            assert_eq!(f.region(-100., 0., 1200., 1000.), Some(f.crop));
            let (w, h) = f.image_size();
            for x in 0..w {
                for y in 0..h {
                    let p = ImagePx { x, y };
                    assert_eq!(f.to_image(f.image(p).unwrap()), Some(p));
                }
            }
        }
        assert_eq!(
            f.region(100., 0., 300., 50.),
            Some(Rect {
                x: -20,
                y: 53,
                width: 1,
                height: 2
            })
        );
        assert!(f.region(1000., 0., 1010., 50.).is_none());
        assert!(f.region(5., 0., 5., 1.).is_none());
        assert!(f.to_image(DesktopPx { x: -21, y: 50 }).is_none());
        f.crop.x = -1;
        assert!(!f.valid());
    }
    #[test]
    fn crossing_and_extreme_rectangles() {
        let f = fixture();
        let window = Rect {
            x: -10,
            y: -120,
            width: 100,
            height: 90,
        };
        assert_eq!(
            window.clip(f.bounds),
            Some(Rect {
                x: -10,
                y: -100,
                width: 10,
                height: 70
            })
        );
        let mut invalid = f;
        invalid.bounds.x = i32::MAX;
        invalid.crop = invalid.bounds;
        assert!(!invalid.valid());
        invalid.bounds.width = 0;
        invalid.crop = invalid.bounds;
        assert!(!invalid.valid());
    }
    #[test]
    fn selection_and_capture_invalidation() {
        let f = fixture();
        let id = f.display;
        assert_eq!(select(&[id], None), Some(id));
        assert_eq!(select(&[id, DisplayId(2)], None), None);
        assert_eq!(select(&[id, id], Some(id)), None);
        assert_eq!(select(&[], Some(id)), None);
        let mut slot = Latest::default();
        slot.replace(Some((f, 1)));
        slot.replace(Some((f, 2)));
        assert_eq!(slot.take(f, 20, 10), Some((f, 2)));
        for (selected, now) in [
            (
                Frame {
                    epoch: DisplayEpoch(3),
                    ..f
                },
                11,
            ),
            (f, 9),
            (f, 21),
        ] {
            slot.replace(Some((f, 3)));
            assert!(slot.take(selected, now, 10).is_none());
            assert!(slot.take(f, 11, 10).is_none());
        }
        slot.replace(Some((f, 4)));
        slot.replace(None);
        assert!(slot.take(f, 11, 10).is_none());
    }
}
