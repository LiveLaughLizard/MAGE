//! MAGE's agent engine and embedding API.

// A refused tool call is returned as `Err(ToolOutput)`; it carries images now and
// is bigger than clippy likes, but it is made once per call, so the size is no cost.
#![allow(clippy::result_large_err)]
// Shared modules also contain commands and helpers used only by the desktop host.
#![cfg_attr(not(feature = "desktop"), allow(dead_code))]

mod acp;
mod agent;
#[cfg(feature = "assist")]
// The private Assist module includes public helpers for other capture backends.
#[allow(dead_code)]
mod assist;
mod background;
mod batch;
mod browser;
mod catalog;
#[cfg(feature = "cloud")]
mod chatgpt;
mod checkpoint;
mod claude_code;
#[cfg(feature = "desktop")]
mod cli;
mod code_index;
mod commands;
mod config;
mod context;
mod delegate;
mod desktop;
mod desktop_control;
mod docs;
mod doctor;
mod execute;
mod export;
mod format;
mod fuzzy;
mod git;
mod goal;
mod guard;
mod headless;
mod hg;
mod highlight;
mod hooks;
mod host;
#[cfg(feature = "kanban")]
mod kanban;
mod learn;
#[cfg(feature = "local-voice")]
mod local_voice;
mod logging;
mod lsp;
mod mcp;
mod mcp_media;
#[cfg(feature = "cloud")]
mod media;
mod memory;
mod memory_service;
mod mixture;
mod muse;
mod network;
mod noise;
mod notes;
mod org;
mod patch;
mod plugins;
mod policy;
mod pool;
mod procs;
mod profile;
mod providers;
mod recall;
mod recovery;
mod remote;
mod repair;
mod review;
mod rg;
mod rpc;
mod runtime;
mod sandbox;
mod schedule;
mod sdk;
mod secrets;
mod session;
mod skills;
mod state;
mod store;
mod subagents;
mod title;
mod tools;
mod transfer;
#[cfg(feature = "desktop")]
mod ui;
mod update;
mod usage;
#[cfg(feature = "visualizer")]
mod vitals;
#[cfg(feature = "voice")]
mod voice;
#[cfg(feature = "web-ui")]
mod web;
mod websearch;
mod workspace;

#[cfg(feature = "desktop")]
pub use cli::main as run_desktop;
pub use sdk::*;
