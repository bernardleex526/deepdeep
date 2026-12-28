//! Core monitoring, adaptive stage state machine, ETA prediction, and local archival engine
//! for DeepDeep.
//!
//! This crate is intentionally free of GUI/Tauri dependencies so core logic, replay tests,
//! and offline baseline retraining run headlessly at full speed.

pub mod adapters;
pub mod collector;
pub mod config;
pub mod event;
pub mod predictor;
pub mod scheduler;
pub mod simulator;
pub mod skin;
pub mod state;
pub mod storage;
pub mod types;

/// Current semantic version of the `deepdeep-core` crate.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");
