//! # bn-loaders
//!
//! Loaders for Broadway executable formats.
//!
//! | Format | Status |
//! |--------|--------|
//! | DOL (main executables) | implemented ([`dol`]) |
//! | REL (relocatable modules) | **not implemented** (M5) |
//! | ELF (homebrew executables) | **not implemented** (M5) |
//!
//! These are *executable* formats. Container formats (WAD, disc images) and
//! the NAND are handled by `bn-nand` / `bn-disc` and only hand executables
//! over to these loaders.

pub mod dol;
pub mod elf;
pub mod rel;
