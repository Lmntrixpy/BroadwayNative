//! # bn-ppc-recompiler
//!
//! The Broadway AOT recompiler:
//!
//! * [`lift`]: PowerPC instructions → BroadwayNative IR,
//! * [`compile`]: the driver that runs analysis → lifting → optimization →
//!   AArch64 code generation for single regions or whole programs.

pub mod compile;
pub mod lift;

pub use compile::{compile_program, compile_region, CompileError, CompiledRegion, Module, Options};
pub use lift::{is_supported, lift, LiftError};
