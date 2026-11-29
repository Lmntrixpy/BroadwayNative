//! DOL executable format.
//!
//! A DOL has a 0x100-byte big-endian header describing up to 7 text and 11
//! data sections (file offset, load address, size), a BSS range and the
//! entry point.

use bn_common::read_be_u32;
use std::fmt;

pub const HEADER_SIZE: usize = 0x100;
pub const TEXT_SECTIONS: usize = 7;
pub const DATA_SECTIONS: usize = 11;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionKind {
    Text,
    Data,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    pub kind: SectionKind,
    /// Index within its kind (text0..6, data0..10).
    pub index: usize,
    pub file_offset: u32,
    pub address: u32,
    pub size: u32,
}

impl Section {
    pub fn end(&self) -> u64 {
        self.address as u64 + self.size as u64
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DolError {
    TooSmall(usize),
    SectionOutOfFile {
        name: String,
        offset: u32,
        size: u32,
        file_size: usize,
    },
    Overlap(String, String),
    AddressOverflow(String),
    EntryNotInText(u32),
    NoTextSections,
}

impl fmt::Display for DolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DolError::TooSmall(n) => write!(f, "file of {n} bytes is too small for a DOL header"),
            DolError::SectionOutOfFile { name, offset, size, file_size } => write!(
                f,
                "section {name} (offset 0x{offset:X}, size 0x{size:X}) extends past the end of the file ({file_size} bytes)"
            ),
            DolError::Overlap(a, b) => write!(f, "sections {a} and {b} overlap in memory"),
            DolError::AddressOverflow(n) => write!(f, "section {n} wraps around the 32-bit address space"),
            DolError::EntryNotInText(e) => write!(f, "entry point 0x{e:08X} is not inside a text section"),
            DolError::NoTextSections => write!(f, "DOL has no text sections"),
        }
    }
}

impl std::error::Error for DolError {}

/// A parsed and validated DOL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dol {
    pub sections: Vec<Section>,
    pub bss_address: u32,
    pub bss_size: u32,
    pub entry: u32,
    data: Vec<u8>,
}

fn name(s: &Section) -> String {
    format!(
        "{}{}",
        if s.kind == SectionKind::Text {
            "text"
        } else {
            "data"
        },
        s.index
    )
}

impl Dol {
    /// Parses and validates a DOL file image.
    pub fn parse(data: &[u8]) -> Result<Self, DolError> {
        if data.len() < HEADER_SIZE {
            return Err(DolError::TooSmall(data.len()));
        }
        let word = |off: usize| read_be_u32(data, off).expect("header is in bounds");
        let mut sections = Vec::new();
        for (kind, count, base) in [
            (SectionKind::Text, TEXT_SECTIONS, 0usize),
            (SectionKind::Data, DATA_SECTIONS, 7),
        ] {
            for i in 0..count {
                let k = base + i;
                let s = Section {
                    kind,
                    index: i,
                    file_offset: word(4 * k),
                    address: word(0x48 + 4 * k),
                    size: word(0x90 + 4 * k),
                };
                if s.size == 0 {
                    continue;
                }
                let end = s.file_offset as u64 + s.size as u64;
                if s.file_offset < HEADER_SIZE as u32 || end > data.len() as u64 {
                    return Err(DolError::SectionOutOfFile {
                        name: name(&s),
                        offset: s.file_offset,
                        size: s.size,
                        file_size: data.len(),
                    });
                }
                if s.end() > 1 << 32 {
                    return Err(DolError::AddressOverflow(name(&s)));
                }
                sections.push(s);
            }
        }
        if !sections.iter().any(|s| s.kind == SectionKind::Text) {
            return Err(DolError::NoTextSections);
        }
        for (i, a) in sections.iter().enumerate() {
            for b in &sections[i + 1..] {
                if (a.address as u64) < b.end() && (b.address as u64) < a.end() {
                    return Err(DolError::Overlap(name(a), name(b)));
                }
            }
        }
        let entry = word(0xE0);
        let in_text = sections.iter().any(|s| {
            s.kind == SectionKind::Text && (s.address as u64..s.end()).contains(&(entry as u64))
        });
        if !in_text {
            return Err(DolError::EntryNotInText(entry));
        }
        Ok(Self {
            sections,
            bss_address: word(0xD8),
            bss_size: word(0xDC),
            entry,
            data: data.to_vec(),
        })
    }

    /// Raw bytes of a section.
    pub fn section_bytes(&self, s: &Section) -> &[u8] {
        &self.data[s.file_offset as usize..(s.file_offset + s.size) as usize]
    }

    pub fn text_sections(&self) -> impl Iterator<Item = &Section> {
        self.sections.iter().filter(|s| s.kind == SectionKind::Text)
    }

    /// Total bytes of code.
    pub fn text_size(&self) -> u64 {
        self.text_sections().map(|s| s.size as u64).sum()
    }

    /// Builds a minimal DOL image (used by tests and tools).
    pub fn build(
        text: &[(u32, &[u8])],
        data: &[(u32, &[u8])],
        entry: u32,
        bss: (u32, u32),
    ) -> Vec<u8> {
        assert!(text.len() <= TEXT_SECTIONS && data.len() <= DATA_SECTIONS);
        let mut out = vec![0u8; HEADER_SIZE];
        let put = |out: &mut Vec<u8>, off: usize, v: u32| {
            out[off..off + 4].copy_from_slice(&v.to_be_bytes())
        };
        let mut file_off = HEADER_SIZE as u32;
        let mut bodies = Vec::new();
        for (slot, (addr, bytes)) in text
            .iter()
            .enumerate()
            .chain(data.iter().enumerate().map(|(i, d)| (7 + i, d)))
        {
            put(&mut out, 4 * slot, file_off);
            put(&mut out, 0x48 + 4 * slot, *addr);
            put(&mut out, 0x90 + 4 * slot, bytes.len() as u32);
            file_off += bytes.len() as u32;
            bodies.push(*bytes);
        }
        put(&mut out, 0xD8, bss.0);
        put(&mut out, 0xDC, bss.1);
        put(&mut out, 0xE0, entry);
        for b in bodies {
            out.extend_from_slice(b);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_round_trip() {
        let code = [0x38u8, 0x60, 0x00, 0x01, 0x4E, 0x80, 0x00, 0x20];
        let img = Dol::build(
            &[(0x8000_3100, &code)],
            &[(0x8040_0000, &[1, 2, 3, 4])],
            0x8000_3100,
            (0x8050_0000, 0x100),
        );
        let dol = Dol::parse(&img).unwrap();
        assert_eq!(dol.entry, 0x8000_3100);
        assert_eq!(dol.sections.len(), 2);
        assert_eq!(dol.section_bytes(&dol.sections[0]), &code);
        assert_eq!(dol.text_size(), 8);
        assert_eq!((dol.bss_address, dol.bss_size), (0x8050_0000, 0x100));
    }

    #[test]
    fn rejects_invalid_files() {
        assert_eq!(Dol::parse(&[0; 16]), Err(DolError::TooSmall(16)));
        let code = [0u8; 8];
        let img = Dol::build(&[(0x8000_0000, &code)], &[], 0x9000_0000, (0, 0));
        assert_eq!(Dol::parse(&img), Err(DolError::EntryNotInText(0x9000_0000)));
        let img = Dol::build(
            &[(0x8000_0000, &code), (0x8000_0004, &code)],
            &[],
            0x8000_0000,
            (0, 0),
        );
        assert!(matches!(Dol::parse(&img), Err(DolError::Overlap(..))));
        let mut img = Dol::build(&[(0x8000_0000, &code)], &[], 0x8000_0000, (0, 0));
        img.truncate(img.len() - 4);
        assert!(matches!(
            Dol::parse(&img),
            Err(DolError::SectionOutOfFile { .. })
        ));
        assert_eq!(
            Dol::parse(&Dol::build(&[], &[(0, &code)], 0, (0, 0))),
            Err(DolError::NoTextSections)
        );
    }
}
