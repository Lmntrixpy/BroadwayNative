//! # bn-build-manager
//!
//! The multi-game AOT build pipeline behind `bn build`.

pub mod config;

pub use config::{Config, ConfigError, Game, Target};
