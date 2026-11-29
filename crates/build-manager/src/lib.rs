//! # bn-build-manager
//!
//! The multi-game AOT build pipeline behind `bn build` / `bn compile-game`:
//! configuration ([`config`]) and the build itself ([`pipeline`]).

pub mod config;
pub mod pipeline;

pub use config::{Config, ConfigError, Game, Target};
pub use pipeline::{build, BuildError, BuildOptions, BuildReport, ModuleKind, COMPILER_VERSION};
