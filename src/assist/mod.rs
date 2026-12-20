//! Local desktop assistance. This path never invokes the shell-backed desktop tool.

#[cfg(target_os = "linux")]
pub mod access;
pub mod action;
pub mod commands;
pub mod frame;
pub mod marks;
pub mod platform;
pub mod targeting;
pub mod workflow;
