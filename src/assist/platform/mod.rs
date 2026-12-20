//! Desktop evidence is local to a single connection, never a persistent display ID.
use super::action::Action;
use std::sync::atomic::AtomicBool;

#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub use x11::Desktop;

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
    pub fn same_context(&self, other: &Self) -> bool {
        self.window == other.window
            && self.pid == other.pid
            && self.display == other.display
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
            && (self.focus_events == other.focus_events
                || (handoff && other.focus_events.checked_sub(self.focus_events) == Some(1)))
            && (self.configure_events == other.configure_events || handoff)
            && self.state == other.state
            && self.image == other.image
    }
}

#[cfg(not(target_os = "linux"))]
pub struct Desktop(std::convert::Infallible);

#[cfg(not(target_os = "linux"))]
impl Desktop {
    pub fn connect() -> Result<Self, String> {
        Err("Desktop assistance requires a native Linux X11 session.".into())
    }
    pub fn displays(&self) -> Result<Vec<String>, String> {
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
