//! # bn-aot-tests
//!
//! Native AOT ↔ interpreter differential tests. `build.rs` compiles the
//! programs from `bn-test-framework` to AArch64 at build time; this crate
//! exposes the generated module table (same generator as `bn build`).
//!
//! Native execution is only possible on `aarch64-apple-darwin`; elsewhere
//! [`NATIVE_AVAILABLE`] is false and the tests report that they are skipped.

#![allow(clippy::all)]

include!(concat!(env!("OUT_DIR"), "/aot_table.rs"));

/// Native entries of the module (test program) called `name`.
pub fn table(name: &str) -> &'static [bn_aot_runtime::AotEntry] {
    MODULES
        .iter()
        .find(|m| m.name == name)
        .map(|m| m.entries)
        .unwrap_or(&[])
}

/// The generated AArch64 assembly (for inspection and tests).
pub const GENERATED_ASM: &str = include_str!(concat!(env!("OUT_DIR"), "/aot.s"));

/// Per-program compile statistics produced by the build script.
pub const REPORT: &str = include_str!(concat!(env!("OUT_DIR"), "/aot_report.txt"));
