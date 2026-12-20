//! Local desktop assistance. This path never invokes the shell-backed desktop tool.

#[cfg(target_os = "linux")]
pub mod access;
pub mod action;
pub mod commands;
pub mod frame;
pub mod marks;
#[cfg(feature = "assist-ocr")]
pub mod ocr;
pub mod planner;
pub mod platform;
pub mod record;
#[cfg(feature = "assist-audio")]
pub mod speak;
#[cfg(feature = "assist-audio")]
pub mod speech;
pub mod targeting;
pub mod workflow;

use std::sync::atomic::{AtomicBool, Ordering};

static CANCEL: AtomicBool = AtomicBool::new(false);

pub fn stop() {
    CANCEL.store(true, Ordering::Release);
}

fn cancelled() -> bool {
    CANCEL.load(Ordering::Acquire)
}
