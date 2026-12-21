//! Desktop evidence is local to a single connection, never a persistent display ID.
pub(super) type DisplayInfo = (String, super::frame::Rect);
#[cfg(not(target_os = "macos"))]
use super::action::Action;
#[cfg(not(target_os = "macos"))]
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{Desktop, checked_controls};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Desktop, checked_controls};

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub use x11::Desktop;
#[cfg(all(target_os = "linux", feature = "desktop"))]
pub(crate) use x11::overlay_window;

#[derive(PartialEq)]
pub struct Snapshot {
    pub image: image::RgbaImage,
    pub window: u32,
    pub pid: u32,
    pub display: usize,
    pub origin: (i32, i32),
    pub pointer: (i32, i32),
    monitor: (u32, Vec<u32>),
    geometry: (i16, i16, u16, u16),
    focus: u32,
    epoch: u64,
    focus_events: u64,
    configure_events: u64,
    keyboard: u64,
    state: u16,
}

impl Snapshot {
    /// An index may point to a different region after desktop reconfiguration.
    pub(super) fn check_selection(
        &self,
        index: usize,
        bounds: super::frame::Rect,
    ) -> Result<(), String> {
        if !bounds.valid_display_bounds()
            || self.display != index
            || self.origin != (bounds.x, bounds.y)
            || self.image.dimensions() != (bounds.width, bounds.height)
        {
            return Err("Display geometry changed. Select the display again.".into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            image: image::RgbaImage::new(2, 2),
            window: 1,
            pid: 42,
            display: 0,
            origin: (0, 0),
            pointer: (1, 1),
            monitor: (1, vec![1]),
            geometry: (0, 0, 2, 2),
            focus: 1,
            epoch: 1,
            focus_events: 0,
            configure_events: 0,
            keyboard: 0,
            state: 0,
        }
    }

    pub fn same_context(&self, other: &Self) -> bool {
        self.window == other.window
            && self.pid == other.pid
            && self.display == other.display
            && self.origin == other.origin
            && self.image.dimensions() == other.image.dimensions()
            && self.monitor == other.monitor
            && self.geometry == other.geometry
            && self.focus == other.focus
            && self.epoch == other.epoch
            && self.focus_events == other.focus_events
            && self.configure_events == other.configure_events
            && self.keyboard == other.keyboard
            && self.pointer == other.pointer
            && self.state == other.state
    }
    /// Explicit handoff permits one focus round trip and restacking for review.
    /// The final window, geometry, pixels, pointer and display must still match.
    pub fn same_target(&self, other: &Self, handoff: bool) -> bool {
        self.window == other.window
            && self.pid == other.pid
            && self.display == other.display
            && self.origin == other.origin
            && self.pointer == other.pointer
            && self.monitor == other.monitor
            && self.geometry == other.geometry
            && self.focus == other.focus
            && self.epoch == other.epoch
            && ((cfg!(target_os = "linux") && handoff) || self.keyboard == other.keyboard)
            && (self.focus_events == other.focus_events
                || (cfg!(target_os = "linux")
                    && handoff
                    && other.focus_events.checked_sub(self.focus_events) == Some(1)))
            && (self.configure_events == other.configure_events || handoff)
            && self.state == other.state
            && self.image == other.image
    }
}

#[test]
fn matching_capture_must_have_addressable_display_pixels() {
    let mut snapshot = Snapshot::fixture();
    let edge = i32::MAX - 1;
    for (x, y, width, height, valid) in [
        (edge, edge, 2, 2, true),
        (i32::MAX, edge, 2, 2, false),
        (edge, i32::MAX, 2, 2, false),
        (0, 0, 0, 2, false),
        (0, 0, 2, 0, false),
    ] {
        snapshot.origin = (x, y);
        snapshot.image = image::RgbaImage::new(width, height);
        let bounds = super::frame::Rect {
            x,
            y,
            width,
            height,
        };
        assert_eq!(
            snapshot.check_selection(0, bounds).is_ok(),
            valid,
            "{bounds:?}"
        );
    }
}

#[test]
fn selection_rejects_changed_index_origin_or_capture_size() {
    let mut snapshot = Snapshot::fixture();
    snapshot.origin = (-2, -1);
    let mut bounds = super::frame::Rect {
        x: -2,
        y: -1,
        width: 2,
        height: 2,
    };
    snapshot.check_selection(0, bounds).unwrap();
    assert!(snapshot.check_selection(1, bounds).is_err());
    bounds.x = 0;
    assert!(snapshot.check_selection(0, bounds).is_err());
    bounds.x = -2;
    bounds.height = 3;
    assert!(snapshot.check_selection(0, bounds).is_err());
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub struct Desktop(std::convert::Infallible);

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
impl Desktop {
    pub fn connect() -> Result<Self, String> {
        Err("Desktop assistance requires a native Linux X11 session.".into())
    }
    pub fn displays(&self) -> Result<Vec<DisplayInfo>, String> {
        match self.0 {}
    }
    pub fn observe(&self, _: Option<usize>) -> Result<Snapshot, String> {
        match self.0 {}
    }
    pub fn supports(&self, _: &Action) -> bool {
        false
    }
    pub(super) fn inject(
        &self,
        _: super::executor::Permit<'_>,
        _: &AtomicBool,
    ) -> Result<(), String> {
        match self.0 {}
    }
}
