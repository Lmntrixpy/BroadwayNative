//! REL relocatable modules (Nintendo's dynamic-linking format).
//!
//! On real hardware the *game itself* links REL modules at runtime
//! (`OSLink`), at addresses chosen while it runs. BroadwayNative therefore
//! executes that linking code like any other guest code. This module parses
//! and validates RELs and can apply their relocations for a given set of
//! load addresses, for inspection, tests and AOT compilation at predicted
//! addresses. Code whose final address is not known at build time must run
//! in the interpreter.

use bn_common::{read_be_u16, read_be_u32};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelError(pub String);

impl fmt::Display for RelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid REL: {}", self.0)
    }
}

impl std::error::Error for RelError {}

fn err<T>(m: impl Into<String>) -> Result<T, RelError> {
    Err(RelError(m.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelSection {
    /// File offset (0 for BSS / empty sections).
    pub offset: u32,
    pub size: u32,
    pub executable: bool,
}

impl RelSection {
    pub fn is_bss(&self) -> bool {
        self.offset == 0 && self.size != 0
    }
}

/// One relocation entry, with its absolute position resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relocation {
    /// Module the target symbol belongs to (0 = main executable).
    pub module: u32,
    /// Section (of *this* module) containing the patched location.
    pub section: u8,
    /// Byte offset of the patched location inside that section.
    pub offset: u32,
    pub kind: u8,
    /// Section of the target module.
    pub target_section: u8,
    pub addend: u32,
}

pub mod reloc {
    pub const NONE: u8 = 0;
    pub const ADDR32: u8 = 1;
    pub const ADDR24: u8 = 2;
    pub const ADDR16: u8 = 3;
    pub const ADDR16_LO: u8 = 4;
    pub const ADDR16_HI: u8 = 5;
    pub const ADDR16_HA: u8 = 6;
    pub const ADDR14: u8 = 7;
    pub const ADDR14_BRTAKEN: u8 = 8;
    pub const ADDR14_BRNTAKEN: u8 = 9;
    pub const REL24: u8 = 10;
    pub const REL14: u8 = 11;
    pub const REL14_BRTAKEN: u8 = 12;
    pub const REL14_BRNTAKEN: u8 = 13;
    pub const DOLPHIN_NOP: u8 = 201;
    pub const DOLPHIN_SECTION: u8 = 202;
    pub const DOLPHIN_END: u8 = 203;
    pub const DOLPHIN_MRKREF: u8 = 204;
}

/// Relocation description for [`Rel::build`]: (section, offset, kind, target_section, addend).
pub type RelocSpec = (u8, u32, u8, u8, u32);

/// A parsed REL module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rel {
    pub id: u32,
    pub version: u32,
    pub sections: Vec<RelSection>,
    pub bss_size: u32,
    /// (section, offset) of prolog/epilog/unresolved functions.
    pub prolog: (u8, u32),
    pub epilog: (u8, u32),
    pub unresolved: (u8, u32),
    pub relocations: Vec<Relocation>,
    data: Vec<u8>,
}

impl Rel {
    pub fn parse(data: &[u8]) -> Result<Self, RelError> {
        let w = |o: usize| {
            read_be_u32(data, o).ok_or_else(|| RelError(format!("truncated at 0x{o:X}")))
        };
        let version = w(0x1C)?;
        if !(1..=3).contains(&version) {
            return err(format!("unsupported version {version}"));
        }
        let header_size = match version {
            1 => 0x40,
            2 => 0x48,
            _ => 0x4C,
        };
        if data.len() < header_size {
            return err("file smaller than its header");
        }
        let id = w(0)?;
        let count = w(0x0C)? as usize;
        let table = w(0x10)? as usize;
        if count > 256 || table.checked_add(count * 8).is_none_or(|e| e > data.len()) {
            return err("section table out of range");
        }
        let mut sections = Vec::with_capacity(count);
        for i in 0..count {
            let off = w(table + 8 * i)?;
            let size = w(table + 8 * i + 4)?;
            let s = RelSection {
                offset: off & !1,
                size,
                executable: off & 1 != 0,
            };
            if s.offset != 0 && (s.offset as u64 + size as u64) > data.len() as u64 {
                return err(format!("section {i} exceeds the file"));
            }
            sections.push(s);
        }
        let sec = |b: u8| -> Result<u8, RelError> {
            if b != 0 && b as usize >= count {
                return err(format!("reference to missing section {b}"));
            }
            Ok(b)
        };
        let prolog = (sec(data[0x30])?, w(0x34)?);
        let epilog = (sec(data[0x31])?, w(0x38)?);
        let unresolved = (sec(data[0x32])?, w(0x3C)?);

        // Import table: (module, relocation offset) pairs.
        let imp_off = w(0x28)? as usize;
        let imp_size = w(0x2C)? as usize;
        if imp_off.checked_add(imp_size).is_none_or(|e| e > data.len())
            || !imp_size.is_multiple_of(8)
        {
            return err("import table out of range");
        }
        let mut relocations = Vec::new();
        for k in 0..imp_size / 8 {
            let module = w(imp_off + 8 * k)?;
            let mut p = w(imp_off + 8 * k + 4)? as usize;
            let mut section = 0u8;
            let mut pos = 0u32;
            loop {
                let delta = read_be_u16(data, p)
                    .ok_or_else(|| RelError("relocation list not terminated".into()))?;
                let kind = data[p + 2];
                let tsec = *data
                    .get(p + 3)
                    .ok_or_else(|| RelError("truncated relocation".into()))?;
                let addend = w(p + 4)?;
                p += 8;
                pos = pos.wrapping_add(delta as u32);
                match kind {
                    reloc::DOLPHIN_END => break,
                    reloc::DOLPHIN_SECTION => {
                        section = sec(tsec)?;
                        pos = 0;
                    }
                    reloc::DOLPHIN_NOP | reloc::DOLPHIN_MRKREF => {}
                    reloc::NONE..=reloc::REL14_BRNTAKEN => relocations.push(Relocation {
                        module,
                        section,
                        offset: pos,
                        kind,
                        target_section: tsec,
                        addend,
                    }),
                    other => return err(format!("unknown relocation type {other}")),
                }
            }
        }
        Ok(Self {
            id,
            version,
            sections,
            bss_size: w(0x20)?,
            prolog,
            epilog,
            unresolved,
            relocations,
            data: data.to_vec(),
        })
    }

    pub fn section_bytes(&self, i: usize) -> Option<&[u8]> {
        let s = self.sections.get(i)?;
        if s.offset == 0 {
            return None;
        }
        Some(&self.data[s.offset as usize..(s.offset + s.size) as usize])
    }

    /// Applies relocations. `section_addr(module, section)` returns the load
    /// address of a section of the given module (for module 0, the main
    /// executable, addends are absolute and the section is ignored).
    /// Returns the relocated bytes of each section (`None` for BSS/empty).
    pub fn link(
        &self,
        section_addr: impl Fn(u32, u8) -> Option<u32>,
    ) -> Result<Vec<Option<Vec<u8>>>, RelError> {
        let mut out: Vec<Option<Vec<u8>>> = (0..self.sections.len())
            .map(|i| self.section_bytes(i).map(|b| b.to_vec()))
            .collect();
        for r in &self.relocations {
            let target = if r.module == 0 {
                r.addend
            } else {
                section_addr(r.module, r.target_section)
                    .ok_or_else(|| {
                        RelError(format!(
                            "unresolved module {} section {}",
                            r.module, r.target_section
                        ))
                    })?
                    .wrapping_add(r.addend)
            };
            let here = section_addr(self.id, r.section)
                .ok_or_else(|| RelError(format!("own section {} has no address", r.section)))?
                .wrapping_add(r.offset);
            let Some(bytes) = out.get_mut(r.section as usize).and_then(|b| b.as_mut()) else {
                return err(format!(
                    "relocation into section {} without data",
                    r.section
                ));
            };
            let o = r.offset as usize;
            let get32 = |b: &Vec<u8>| -> Result<u32, RelError> {
                read_be_u32(b, o)
                    .ok_or_else(|| RelError(format!("relocation at 0x{o:X} outside section")))
            };
            let put32 = |b: &mut Vec<u8>, v: u32| b[o..o + 4].copy_from_slice(&v.to_be_bytes());
            let put16 = |b: &mut Vec<u8>, v: u16| -> Result<(), RelError> {
                if o + 2 > b.len() {
                    return err(format!("relocation at 0x{o:X} outside section"));
                }
                b[o..o + 2].copy_from_slice(&v.to_be_bytes());
                Ok(())
            };
            use reloc::*;
            match r.kind {
                NONE => {}
                ADDR32 => {
                    get32(bytes)?;
                    put32(bytes, target);
                }
                ADDR24 => {
                    let v = get32(bytes)?;
                    put32(bytes, (v & !0x03FF_FFFC) | (target & 0x03FF_FFFC));
                }
                ADDR16 | ADDR16_LO => put16(bytes, target as u16)?,
                ADDR16_HI => put16(bytes, (target >> 16) as u16)?,
                ADDR16_HA => put16(bytes, ((target >> 16) + ((target >> 15) & 1)) as u16)?,
                ADDR14 | ADDR14_BRTAKEN | ADDR14_BRNTAKEN => {
                    let v = get32(bytes)?;
                    put32(bytes, (v & !0xFFFC) | (target & 0xFFFC));
                }
                REL24 => {
                    let d = target.wrapping_sub(here) as i32;
                    if !(-(1 << 25)..(1 << 25)).contains(&d) {
                        return err(format!(
                            "REL24 target 0x{target:08X} out of range from 0x{here:08X}"
                        ));
                    }
                    let v = get32(bytes)?;
                    put32(bytes, (v & !0x03FF_FFFC) | (d as u32 & 0x03FF_FFFC));
                }
                _ => {
                    let d = target.wrapping_sub(here) as i32;
                    if !(-(1 << 15)..(1 << 15)).contains(&d) {
                        return err(format!(
                            "REL14 target 0x{target:08X} out of range from 0x{here:08X}"
                        ));
                    }
                    let v = get32(bytes)?;
                    put32(bytes, (v & !0xFFFC) | (d as u32 & 0xFFFC));
                }
            }
        }
        Ok(out)
    }

    /// Builds a REL (version 3) from sections and relocations; for tests and tools.
    /// `sections`: (bytes, executable); `relocs`: per imported module, entries of
    /// (section, offset, kind, target_section, addend) sorted by section/offset.
    pub fn build(id: u32, sections: &[(&[u8], bool)], relocs: &[(u32, Vec<RelocSpec>)]) -> Vec<u8> {
        let header = 0x4C;
        let table = header;
        let mut out = vec![0u8; table + 8 * sections.len()];
        let put =
            |out: &mut Vec<u8>, o: usize, v: u32| out[o..o + 4].copy_from_slice(&v.to_be_bytes());
        put(&mut out, 0, id);
        put(&mut out, 0x0C, sections.len() as u32);
        put(&mut out, 0x10, table as u32);
        put(&mut out, 0x1C, 3);
        for (i, (bytes, exec)) in sections.iter().enumerate() {
            if bytes.is_empty() {
                continue;
            }
            while !out.len().is_multiple_of(4) {
                out.push(0);
            }
            let off = out.len() as u32;
            out.extend_from_slice(bytes);
            put(&mut out, table + 8 * i, off | *exec as u32);
            put(&mut out, table + 8 * i + 4, bytes.len() as u32);
        }
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
        let mut lists = Vec::new();
        for (module, list) in relocs {
            let start = out.len() as u32;
            let mut cur: Option<u8> = None;
            let mut pos = 0u32;
            for &(sec, off, kind, tsec, addend) in list {
                if cur != Some(sec) {
                    out.extend_from_slice(&[0, 0, reloc::DOLPHIN_SECTION, sec, 0, 0, 0, 0]);
                    cur = Some(sec);
                    pos = 0;
                }
                let delta = (off - pos) as u16;
                pos = off;
                out.extend_from_slice(&delta.to_be_bytes());
                out.extend_from_slice(&[kind, tsec]);
                out.extend_from_slice(&addend.to_be_bytes());
            }
            out.extend_from_slice(&[0, 0, reloc::DOLPHIN_END, 0, 0, 0, 0, 0]);
            lists.push((*module, start));
        }
        let imp = out.len() as u32;
        for (m, s) in &lists {
            out.extend_from_slice(&m.to_be_bytes());
            out.extend_from_slice(&s.to_be_bytes());
        }
        put(&mut out, 0x28, imp);
        put(&mut out, 0x2C, 8 * lists.len() as u32);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_link() {
        // Section 1 (text): bl <self text+0x10> ; lis r3,hi ; addi r3,r3,lo ; .long ADDR32 ; 4 pad words
        let mut text = vec![0u8; 0x20];
        text[0..4].copy_from_slice(&0x4800_0001u32.to_be_bytes()); // bl 0
        text[4..8].copy_from_slice(&0x3C60_0000u32.to_be_bytes()); // lis r3, 0
        text[8..12].copy_from_slice(&0x3863_0000u32.to_be_bytes()); // addi r3, r3, 0
        let data = vec![0u8; 8];
        let img = Rel::build(
            5,
            &[(&[], false), (&text, true), (&data, false)],
            &[
                (
                    5,
                    vec![
                        (1, 0, reloc::REL24, 1, 0x10),
                        (1, 6, reloc::ADDR16_HA, 2, 4),
                        (1, 10, reloc::ADDR16_LO, 2, 4),
                        (1, 12, reloc::ADDR32, 2, 0),
                    ],
                ),
                (0, vec![(2, 0, reloc::ADDR32, 0, 0x8000_1234)]),
            ],
        );
        let rel = Rel::parse(&img).unwrap();
        assert_eq!(rel.id, 5);
        assert_eq!(rel.sections.len(), 3);
        assert!(rel.sections[1].executable);
        assert_eq!(rel.relocations.len(), 5);
        let addr = |m: u32, s: u8| match (m, s) {
            (5, 1) => Some(0x8070_0000),
            (5, 2) => Some(0x8071_8000),
            _ => None,
        };
        let linked = rel.link(addr).unwrap();
        let t = linked[1].as_ref().unwrap();
        let word = |o: usize| u32::from_be_bytes(t[o..o + 4].try_into().unwrap());
        assert_eq!(word(0), 0x4800_0011, "bl +0x10");
        assert_eq!(word(4), 0x3C60_8072, "lis r3, ha(0x80718004)");
        assert_eq!(word(8), 0x3863_8004u32, "addi r3, r3, lo");
        assert_eq!(word(12), 0x8071_8000);
        let d = linked[2].as_ref().unwrap();
        assert_eq!(&d[0..4], &0x8000_1234u32.to_be_bytes());
        // Unresolvable import.
        assert!(rel
            .link(|m, s| if m == 5 && s == 1 {
                Some(0x8070_0000)
            } else {
                None
            })
            .is_err());
    }

    #[test]
    fn rejects_garbage() {
        assert!(Rel::parse(&[0; 8]).is_err());
        let mut img = Rel::build(1, &[(&[1, 2, 3, 4], true)], &[]);
        img[0x1F] = 9; // version 9
        assert!(Rel::parse(&img).is_err());
    }
}
