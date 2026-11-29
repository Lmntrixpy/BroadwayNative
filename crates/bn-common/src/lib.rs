//! # bn-common
//!
//! Small shared utilities used across BroadwayNative crates. This crate has
//! no dependencies and contains no emulation logic.

use std::fmt;

/// Reads a big-endian `u32` from `bytes` at `offset`, or `None` if out of range.
pub fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let b = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

/// Reads a big-endian `u16` from `bytes` at `offset`, or `None` if out of range.
pub fn read_be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let b = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_be_bytes([b[0], b[1]]))
}

/// Parses a number written in decimal or with a `0x` prefix (hexadecimal).
/// Underscores are allowed as separators.
pub fn parse_u32(text: &str) -> Option<u32> {
    let t = text.trim().replace('_', "");
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        t.parse().ok()
    }
}

/// A guest address formatted as `0x%08X`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Addr(pub u32);

impl fmt::Display for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:08X}", self.0)
    }
}

impl fmt::Debug for Addr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

/// Explicit marker error for functionality that does not exist yet.
///
/// BroadwayNative never pretends that missing functionality works; code paths
/// that are not implemented return this error with a description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotImplemented(pub String);

impl fmt::Display for NotImplemented {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "not implemented: {}", self.0)
    }
}

impl std::error::Error for NotImplemented {}

/// 64-bit FNV-1a fingerprint of guest code as `(address, word)` pairs.
///
/// Used to check at runtime that the guest code an AOT region was compiled
/// from is the code actually present in memory.
pub fn code_fingerprint(words: impl IntoIterator<Item = (u32, u32)>) -> u64 {
    let mut h: u64 = 0xCBF2_9CE4_8422_2325;
    for (addr, word) in words {
        for b in addr.to_be_bytes().into_iter().chain(word.to_be_bytes()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01B3);
        }
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_endian_reads() {
        let b = [0x12, 0x34, 0x56, 0x78, 0x9A];
        assert_eq!(read_be_u32(&b, 0), Some(0x1234_5678));
        assert_eq!(read_be_u32(&b, 1), Some(0x3456_789A));
        assert_eq!(read_be_u32(&b, 2), None);
        assert_eq!(read_be_u16(&b, 3), Some(0x789A));
        assert_eq!(read_be_u32(&b, usize::MAX), None);
    }

    #[test]
    fn fingerprint_depends_on_address_and_content() {
        let a = code_fingerprint([(0x100, 1), (0x104, 2)]);
        assert_ne!(a, code_fingerprint([(0x100, 1), (0x104, 3)]));
        assert_ne!(a, code_fingerprint([(0x200, 1), (0x204, 2)]));
        assert_eq!(a, code_fingerprint([(0x100, 1), (0x104, 2)]));
    }

    #[test]
    fn number_parsing() {
        assert_eq!(parse_u32("0x8000_3000"), Some(0x8000_3000));
        assert_eq!(parse_u32("42"), Some(42));
        assert_eq!(parse_u32("0xZZ"), None);
        assert_eq!(Addr(0x80003000).to_string(), "0x80003000");
    }
}
