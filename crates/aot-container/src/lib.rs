//! # bn-aot-container: the WAC format
//!
//! A WAC ("BroadwayNative AOT Container") stores the result of compiling one
//! guest module (a DOL or REL) so that builds can be cached, deduplicated and
//! inspected.
//!
//! **A WAC is a build-time artifact.** Its native code (a Mach-O object) is
//! linked into the application *before* code signing. The iOS app never
//! loads executable code from a WAC at runtime; that would be runtime code
//! loading, which iOS forbids and BroadwayNative does not do.
//!
//! ## Layout (all integers little-endian)
//!
//! ```text
//! 0x00  magic "BNWAC\0\0\0"
//! 0x08  u16 format version (= 1), u16 reserved (0)
//! 0x0C  u32 flags (0)
//! 0x10  u32 section count
//! 0x14  u32 header size (= 0x40)
//! 0x18  u64 total file size
//! 0x20  [u8; 32] SHA-256 of bytes 0x40..end
//! 0x40  section directory: count × { u32 kind, u32 0, u64 offset, u64 size }
//! ....  section payloads
//! ```
//!
//! Sections: `META` (UTF-8 `key=value` lines), `REGIONS` (guest entry →
//! symbol, code fingerprint and covered guest code ranges), `SYMBOLS`
//! (NUL-separated names), `OBJECT` (Mach-O object), `ASM` (optional source),
//! `FALLBACK` (guest addresses left to the interpreter, with reasons),
//! `IMPORTS` (external symbols the object needs, i.e. runtime helpers).
//! Relocations of the native code are the Mach-O object's own relocations
//! and are resolved by Apple's linker.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;

pub const MAGIC: &[u8; 8] = b"BNWAC\0\0\0";
pub const FORMAT_VERSION: u16 = 1;
const HEADER_SIZE: usize = 0x40;
const DIR_ENTRY: usize = 24;
const MAX_SECTIONS: usize = 64;
const MAX_REGIONS: usize = 1 << 22;
const MAX_RANGES_PER_REGION: usize = 1 << 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
pub enum SectionKind {
    Meta = 1,
    Regions = 2,
    Symbols = 3,
    Object = 4,
    Asm = 5,
    Fallback = 6,
    Imports = 7,
}

impl SectionKind {
    fn from_u32(v: u32) -> Option<Self> {
        Some(match v {
            1 => Self::Meta,
            2 => Self::Regions,
            3 => Self::Symbols,
            4 => Self::Object,
            5 => Self::Asm,
            6 => Self::Fallback,
            7 => Self::Imports,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WacError(pub String);

impl fmt::Display for WacError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid WAC: {}", self.0)
    }
}

impl std::error::Error for WacError {}

fn bad<T>(m: impl Into<String>) -> Result<T, WacError> {
    Err(WacError(m.into()))
}

/// Metadata keys every WAC must carry.
pub const REQUIRED_META: &[&str] = &[
    "target",
    "compiler_version",
    "state_layout_version",
    "module_name",
    "module_kind",
    "source_sha256",
    "options",
];

/// One compiled region.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub guest_pc: u32,
    pub symbol: String,
    pub code_hash: u64,
    pub code_ranges: Vec<(u32, u32)>,
}

/// Guest code left to the interpreter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fallback {
    pub guest_pc: u32,
    pub reason: String,
}

/// Parsed (or to-be-written) container contents.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Wac {
    pub meta: BTreeMap<String, String>,
    pub regions: Vec<Region>,
    pub fallbacks: Vec<Fallback>,
    pub imports: Vec<String>,
    /// Mach-O object with the native code (may be empty when only metadata
    /// is stored, e.g. interpreter-only modules).
    pub object: Vec<u8>,
    pub asm: Option<String>,
}

/// SHA-256 helper (hex).
pub fn sha256_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn le32(b: &[u8], o: usize) -> Result<u32, WacError> {
    b.get(o..o + 4)
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| WacError("truncated".into()))
}

fn le64(b: &[u8], o: usize) -> Result<u64, WacError> {
    b.get(o..o + 8)
        .map(|s| u64::from_le_bytes(s.try_into().unwrap()))
        .ok_or_else(|| WacError("truncated".into()))
}

impl Wac {
    pub fn meta(&self, key: &str) -> Option<&str> {
        self.meta.get(key).map(|s| s.as_str())
    }

    /// Serializes the container.
    pub fn to_bytes(&self) -> Result<Vec<u8>, WacError> {
        for (k, v) in &self.meta {
            if k.is_empty() || k.contains(['=', '\n']) || v.contains('\n') {
                return bad(format!("metadata entry {k:?} is not representable"));
            }
        }
        let meta: String = self
            .meta
            .iter()
            .map(|(k, v)| format!("{k}={v}\n"))
            .collect();
        let mut symbols = Vec::new();
        let mut regions = Vec::new();
        regions.extend_from_slice(&(self.regions.len() as u32).to_le_bytes());
        for r in &self.regions {
            if r.symbol.is_empty() || r.symbol.contains('\0') {
                return bad("invalid symbol name");
            }
            let sym = symbols.len() as u32;
            symbols.extend_from_slice(r.symbol.as_bytes());
            symbols.push(0);
            regions.extend_from_slice(&r.guest_pc.to_le_bytes());
            regions.extend_from_slice(&sym.to_le_bytes());
            regions.extend_from_slice(&r.code_hash.to_le_bytes());
            regions.extend_from_slice(&(r.code_ranges.len() as u32).to_le_bytes());
            for (s, n) in &r.code_ranges {
                regions.extend_from_slice(&s.to_le_bytes());
                regions.extend_from_slice(&n.to_le_bytes());
            }
        }
        let fallback: String = self
            .fallbacks
            .iter()
            .map(|f| format!("{:08X} {}\n", f.guest_pc, f.reason.replace('\n', " ")))
            .collect();
        let imports: String = self.imports.iter().map(|s| format!("{s}\n")).collect();
        let mut sections: Vec<(SectionKind, Vec<u8>)> = vec![
            (SectionKind::Meta, meta.into_bytes()),
            (SectionKind::Regions, regions),
            (SectionKind::Symbols, symbols),
            (SectionKind::Object, self.object.clone()),
            (SectionKind::Fallback, fallback.into_bytes()),
            (SectionKind::Imports, imports.into_bytes()),
        ];
        if let Some(a) = &self.asm {
            sections.push((SectionKind::Asm, a.clone().into_bytes()));
        }
        let mut out = vec![0u8; HEADER_SIZE + DIR_ENTRY * sections.len()];
        let mut dir = Vec::new();
        for (kind, data) in &sections {
            while !out.len().is_multiple_of(8) {
                out.push(0);
            }
            dir.push((*kind, out.len() as u64, data.len() as u64));
            out.extend_from_slice(data);
        }
        for (i, (k, off, size)) in dir.iter().enumerate() {
            let e = HEADER_SIZE + DIR_ENTRY * i;
            out[e..e + 4].copy_from_slice(&(*k as u32).to_le_bytes());
            out[e + 8..e + 16].copy_from_slice(&off.to_le_bytes());
            out[e + 16..e + 24].copy_from_slice(&size.to_le_bytes());
        }
        out[..8].copy_from_slice(MAGIC);
        out[8..10].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        out[0x10..0x14].copy_from_slice(&(sections.len() as u32).to_le_bytes());
        out[0x14..0x18].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
        let total = out.len() as u64;
        out[0x18..0x20].copy_from_slice(&total.to_le_bytes());
        let digest = Sha256::digest(&out[HEADER_SIZE..]);
        out[0x20..0x40].copy_from_slice(&digest);
        Ok(out)
    }

    /// Parses and validates a container: magic, version, sizes, section
    /// bounds and overlap, integrity hash, required metadata, and internal
    /// consistency of the region table.
    pub fn parse(b: &[u8]) -> Result<Self, WacError> {
        if b.len() < HEADER_SIZE || &b[..8] != MAGIC {
            return bad("missing magic");
        }
        let version = u16::from_le_bytes([b[8], b[9]]);
        if version != FORMAT_VERSION {
            return bad(format!(
                "unsupported format version {version} (expected {FORMAT_VERSION})"
            ));
        }
        if le32(b, 0x0C)? != 0 {
            return bad("unknown flags");
        }
        let count = le32(b, 0x10)? as usize;
        if le32(b, 0x14)? as usize != HEADER_SIZE {
            return bad("unexpected header size");
        }
        if le64(b, 0x18)? != b.len() as u64 {
            return bad("file size does not match header (truncated or padded)");
        }
        if count > MAX_SECTIONS || HEADER_SIZE + DIR_ENTRY * count > b.len() {
            return bad("section directory out of range");
        }
        if Sha256::digest(&b[HEADER_SIZE..]).as_slice() != &b[0x20..0x40] {
            return bad("integrity hash mismatch");
        }
        let dir_end = (HEADER_SIZE + DIR_ENTRY * count) as u64;
        let mut secs: BTreeMap<SectionKind, &[u8]> = BTreeMap::new();
        let mut spans: Vec<(u64, u64)> = Vec::new();
        for i in 0..count {
            let e = HEADER_SIZE + DIR_ENTRY * i;
            let Some(kind) = SectionKind::from_u32(le32(b, e)?) else {
                return bad(format!("unknown section kind {}", le32(b, e)?));
            };
            let (off, size) = (le64(b, e + 8)?, le64(b, e + 16)?);
            let end = off
                .checked_add(size)
                .filter(|&x| x <= b.len() as u64)
                .ok_or_else(|| WacError("section out of bounds".into()))?;
            if off < dir_end {
                return bad("section overlaps the header");
            }
            if spans.iter().any(|&(s, t)| off < t && s < end) {
                return bad("overlapping sections");
            }
            spans.push((off, end));
            if secs.insert(kind, &b[off as usize..end as usize]).is_some() {
                return bad(format!("duplicate section {kind:?}"));
            }
        }
        let need = |k: SectionKind| {
            secs.get(&k)
                .copied()
                .ok_or_else(|| WacError(format!("missing section {k:?}")))
        };
        let text = |k: SectionKind| -> Result<String, WacError> {
            String::from_utf8(need(k)?.to_vec())
                .map_err(|_| WacError(format!("section {k:?} is not UTF-8")))
        };

        let mut meta = BTreeMap::new();
        for line in text(SectionKind::Meta)?.lines() {
            let (k, v) = line
                .split_once('=')
                .ok_or_else(|| WacError(format!("bad metadata line {line:?}")))?;
            meta.insert(k.to_string(), v.to_string());
        }
        for k in REQUIRED_META {
            if !meta.contains_key(*k) {
                return bad(format!("missing metadata `{k}`"));
            }
        }

        let symbols = need(SectionKind::Symbols)?;
        let sym_at = |o: u32| -> Result<String, WacError> {
            let s = symbols
                .get(o as usize..)
                .ok_or_else(|| WacError("symbol offset out of range".into()))?;
            let end = s
                .iter()
                .position(|&c| c == 0)
                .ok_or_else(|| WacError("unterminated symbol".into()))?;
            String::from_utf8(s[..end].to_vec()).map_err(|_| WacError("symbol is not UTF-8".into()))
        };
        let r = need(SectionKind::Regions)?;
        let n = le32(r, 0)? as usize;
        if n > MAX_REGIONS {
            return bad("too many regions");
        }
        let mut regions = Vec::with_capacity(n);
        let mut p = 4;
        for _ in 0..n {
            let guest_pc = le32(r, p)?;
            let symbol = sym_at(le32(r, p + 4)?)?;
            let code_hash = le64(r, p + 8)?;
            let nr = le32(r, p + 16)? as usize;
            if nr > MAX_RANGES_PER_REGION {
                return bad("too many code ranges");
            }
            p += 20;
            let mut code_ranges = Vec::with_capacity(nr);
            for _ in 0..nr {
                code_ranges.push((le32(r, p)?, le32(r, p + 4)?));
                p += 8;
            }
            if guest_pc & 3 != 0 {
                return bad(format!("misaligned region entry 0x{guest_pc:08X}"));
            }
            regions.push(Region {
                guest_pc,
                symbol,
                code_hash,
                code_ranges,
            });
        }
        if p != r.len() {
            return bad("trailing bytes in region table");
        }
        let mut seen = std::collections::HashSet::new();
        for reg in &regions {
            if !seen.insert(reg.guest_pc) {
                return bad(format!("duplicate region entry 0x{:08X}", reg.guest_pc));
            }
        }
        let mut fallbacks = Vec::new();
        for line in text(SectionKind::Fallback)?.lines() {
            let (pc, reason) = line.split_once(' ').unwrap_or((line, ""));
            let guest_pc = u32::from_str_radix(pc, 16)
                .map_err(|_| WacError(format!("bad fallback line {line:?}")))?;
            fallbacks.push(Fallback {
                guest_pc,
                reason: reason.to_string(),
            });
        }
        let imports = text(SectionKind::Imports)?
            .lines()
            .map(str::to_string)
            .collect();
        let object = need(SectionKind::Object)?.to_vec();
        if !regions.is_empty() && object.len() < 4 {
            return bad("regions present but no native object");
        }
        let asm = secs
            .get(&SectionKind::Asm)
            .map(|a| String::from_utf8_lossy(a).into_owned());
        Ok(Self {
            meta,
            regions,
            fallbacks,
            imports,
            object,
            asm,
        })
    }

    /// Checks that the container fits the current build.
    pub fn check_compatible(
        &self,
        target: &str,
        compiler_version: &str,
        state_layout: u32,
    ) -> Result<(), WacError> {
        let want = |k: &str, v: &str| -> Result<(), WacError> {
            match self.meta(k) {
                Some(x) if x == v => Ok(()),
                other => bad(format!("{k} is {other:?}, expected {v:?}")),
            }
        };
        want("target", target)?;
        want("compiler_version", compiler_version)?;
        want("state_layout_version", &state_layout.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Wac {
        let mut meta = BTreeMap::new();
        for k in REQUIRED_META {
            meta.insert(k.to_string(), format!("v-{k}"));
        }
        meta.insert("target".into(), "aarch64-apple-ios".into());
        meta.insert("state_layout_version".into(), "1".into());
        meta.insert("compiler_version".into(), "0.1.0".into());
        Wac {
            meta,
            regions: vec![
                Region {
                    guest_pc: 0x8000_3100,
                    symbol: "bn_aot_a".into(),
                    code_hash: 7,
                    code_ranges: vec![(0x8000_3100, 5)],
                },
                Region {
                    guest_pc: 0x8000_3200,
                    symbol: "bn_aot_b".into(),
                    code_hash: 9,
                    code_ranges: vec![(0x8000_3200, 1), (0x8000_3300, 2)],
                },
            ],
            fallbacks: vec![Fallback {
                guest_pc: 0x8000_3114,
                reason: "Unsupported".into(),
            }],
            imports: vec!["_bn_rt_read_u32".into()],
            object: b"\xCF\xFA\xED\xFEfake mach-o".to_vec(),
            asm: Some("// asm".into()),
        }
    }

    #[test]
    fn round_trip() {
        let w = sample();
        let bytes = w.to_bytes().unwrap();
        let back = Wac::parse(&bytes).unwrap();
        assert_eq!(back, w);
        back.check_compatible("aarch64-apple-ios", "0.1.0", 1)
            .unwrap();
        assert!(back
            .check_compatible("aarch64-apple-darwin", "0.1.0", 1)
            .is_err());
        assert!(back
            .check_compatible("aarch64-apple-ios", "0.1.0", 2)
            .is_err());
    }

    #[test]
    fn rejects_tampering_and_truncation() {
        let bytes = sample().to_bytes().unwrap();
        let mut t = bytes.clone();
        let last = t.len() - 1;
        t[last] ^= 1;
        assert!(Wac::parse(&t).unwrap_err().0.contains("hash"));
        assert!(Wac::parse(&bytes[..bytes.len() - 1]).is_err());
        let mut v = bytes.clone();
        v[8] = 9;
        assert!(Wac::parse(&v).unwrap_err().0.contains("version"));
        assert!(Wac::parse(b"nope").is_err());
        // Bit flips anywhere must never panic.
        for i in (0..bytes.len()).step_by(7) {
            let mut c = bytes.clone();
            c[i] ^= 0x55;
            let _ = Wac::parse(&c);
        }
    }

    #[test]
    fn rejects_missing_metadata_and_duplicates() {
        let mut w = sample();
        w.meta.remove("source_sha256");
        assert!(Wac::parse(&w.to_bytes().unwrap())
            .unwrap_err()
            .0
            .contains("source_sha256"));
        let mut w = sample();
        w.regions[1].guest_pc = w.regions[0].guest_pc;
        assert!(Wac::parse(&w.to_bytes().unwrap())
            .unwrap_err()
            .0
            .contains("duplicate"));
        let mut w = sample();
        w.meta.insert("bad\nkey".into(), "x".into());
        assert!(w.to_bytes().is_err());
    }

    #[test]
    fn sha256_known_value() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
