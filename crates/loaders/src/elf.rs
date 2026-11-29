//! ELF32 big-endian PowerPC executables (homebrew).

use bn_common::{read_be_u16, read_be_u32};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElfError(pub String);

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid ELF: {}", self.0)
    }
}

impl std::error::Error for ElfError {}

/// A loadable segment (`PT_LOAD`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub vaddr: u32,
    pub file_offset: u32,
    pub file_size: u32,
    pub mem_size: u32,
    pub executable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elf {
    pub entry: u32,
    pub segments: Vec<Segment>,
    data: Vec<u8>,
}

const PT_LOAD: u32 = 1;
const PF_X: u32 = 1;
const EM_PPC: u16 = 20;
const ET_EXEC: u16 = 2;

impl Elf {
    pub fn parse(data: &[u8]) -> Result<Self, ElfError> {
        let e = |m: &str| ElfError(m.to_string());
        if data.len() < 52 || &data[0..4] != b"\x7FELF" {
            return Err(e("missing ELF magic"));
        }
        if data[4] != 1 {
            return Err(e("not a 32-bit ELF"));
        }
        if data[5] != 2 {
            return Err(e("not big-endian"));
        }
        let h = |o: usize| read_be_u16(data, o).ok_or_else(|| e("truncated header"));
        let w = |o: usize| read_be_u32(data, o).ok_or_else(|| e("truncated header"));
        if h(16)? != ET_EXEC {
            return Err(e(
                "not an executable (relocatable/shared ELFs are not supported)",
            ));
        }
        if h(18)? != EM_PPC {
            return Err(e("machine is not PowerPC"));
        }
        let entry = w(24)?;
        let phoff = w(28)? as usize;
        let phentsize = h(42)? as usize;
        let phnum = h(44)? as usize;
        if phentsize < 32 {
            return Err(e("bad program header size"));
        }
        let mut segments = Vec::new();
        for i in 0..phnum {
            let b = phoff + i * phentsize;
            if w(b)? != PT_LOAD {
                continue;
            }
            let s = Segment {
                file_offset: w(b + 4)?,
                vaddr: w(b + 8)?,
                file_size: w(b + 16)?,
                mem_size: w(b + 20)?,
                executable: w(b + 24)? & PF_X != 0,
            };
            if s.file_offset as u64 + s.file_size as u64 > data.len() as u64 {
                return Err(e("segment exceeds the file"));
            }
            if s.file_size > s.mem_size {
                return Err(e("segment file size exceeds memory size"));
            }
            segments.push(s);
        }
        if segments.is_empty() {
            return Err(e("no loadable segments"));
        }
        if !segments
            .iter()
            .any(|s| s.executable && (s.vaddr..s.vaddr.wrapping_add(s.mem_size)).contains(&entry))
        {
            return Err(ElfError(format!(
                "entry 0x{entry:08X} is not in an executable segment"
            )));
        }
        Ok(Self {
            entry,
            segments,
            data: data.to_vec(),
        })
    }

    pub fn segment_bytes(&self, s: &Segment) -> &[u8] {
        &self.data[s.file_offset as usize..(s.file_offset + s.file_size) as usize]
    }

    /// Minimal ELF builder (tests and tools): one segment per (vaddr, bytes, executable).
    pub fn build(entry: u32, segs: &[(u32, &[u8], bool)]) -> Vec<u8> {
        let mut out = vec![0u8; 52 + 32 * segs.len()];
        out[0..4].copy_from_slice(b"\x7FELF");
        out[4] = 1;
        out[5] = 2;
        out[6] = 1;
        let p16 =
            |o: &mut Vec<u8>, at: usize, v: u16| o[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let p32 =
            |o: &mut Vec<u8>, at: usize, v: u32| o[at..at + 4].copy_from_slice(&v.to_be_bytes());
        p16(&mut out, 16, ET_EXEC);
        p16(&mut out, 18, EM_PPC);
        p32(&mut out, 20, 1);
        p32(&mut out, 24, entry);
        p32(&mut out, 28, 52);
        p16(&mut out, 40, 52);
        p16(&mut out, 42, 32);
        p16(&mut out, 44, segs.len() as u16);
        for (i, (vaddr, bytes, x)) in segs.iter().enumerate() {
            let off = out.len() as u32;
            out.extend_from_slice(bytes);
            let b = 52 + 32 * i;
            p32(&mut out, b, PT_LOAD);
            p32(&mut out, b + 4, off);
            p32(&mut out, b + 8, *vaddr);
            p32(&mut out, b + 12, *vaddr);
            p32(&mut out, b + 16, bytes.len() as u32);
            p32(&mut out, b + 20, bytes.len() as u32 + 16);
            p32(&mut out, b + 24, if *x { 5 } else { 6 });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_executable() {
        let code = [0x4E, 0x80, 0x00, 0x20];
        let img = Elf::build(
            0x8000_4000,
            &[(0x8000_4000, &code, true), (0x8001_0000, &[1, 2], false)],
        );
        let elf = Elf::parse(&img).unwrap();
        assert_eq!(elf.entry, 0x8000_4000);
        assert_eq!(elf.segments.len(), 2);
        assert_eq!(elf.segment_bytes(&elf.segments[0]), &code);
        assert_eq!(elf.segments[1].mem_size, 18);
    }

    #[test]
    fn rejects_invalid() {
        assert!(Elf::parse(b"not an elf at all, definitely not, no no no no no no no no").is_err());
        let mut img = Elf::build(0x8000_4000, &[(0x8000_4000, &[0; 4], true)]);
        img[19] = 3; // x86
        assert!(Elf::parse(&img).unwrap_err().0.contains("PowerPC"));
        let img = Elf::build(0x9000_0000, &[(0x8000_4000, &[0; 4], true)]);
        assert!(Elf::parse(&img).is_err());
    }
}
