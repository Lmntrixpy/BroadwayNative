//! # bn-aot-tests
//!
//! Native AOT ↔ interpreter differential tests. `build.rs` compiles the
//! programs from `bn-test-framework` to AArch64 at build time; this crate
//! exposes the generated table of native entry points.
//!
//! Native execution is only possible on `aarch64-apple-darwin`; elsewhere
//! [`NATIVE_AVAILABLE`] is false and the tests report that they are skipped.

#![allow(clippy::all)]

use bn_aot_runtime::AotEntry;
#[allow(unused_imports)]
use bn_ppc_registers::CpuState;
#[allow(unused_imports)]
use std::ffi::c_void;

include!(concat!(env!("OUT_DIR"), "/aot_table.rs"));

/// The generated AArch64 assembly (for inspection and tests).
pub const GENERATED_ASM: &str = include_str!(concat!(env!("OUT_DIR"), "/aot.s"));

/// Per-program compile statistics produced by the build script.
pub const REPORT: &str = include_str!(concat!(env!("OUT_DIR"), "/aot_report.txt"));
