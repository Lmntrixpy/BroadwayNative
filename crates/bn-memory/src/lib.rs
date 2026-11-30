//! # bn-memory
//!
//! The physical bus abstraction shared by all emulated CPUs.
//!
//! All addresses are **physical** (after MMU translation) and all multi-byte
//! values are in **guest (big-endian) order** semantically: `read_u32`
//! returns the value the guest would see, regardless of host endianness.
//!
//! The real Wii memory map (MEM1, MEM2, MMIO) is implemented in
//! `bn-wii-memory` (milestone M6). This crate only provides the trait and a
//! simple flat RAM used by tests and the AOT proof-of-concept.

use std::fmt;

/// Why a physical access failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusErrorKind {
    /// No device or memory is mapped at this physical address.
    Unmapped,
    /// A device exists but does not support this access width.
    BadWidth,
    /// The address belongs to a known device, but this register (or the
    /// device itself) is not implemented by BroadwayNative yet.
    Unimplemented,
}

/// A failed physical bus access. Carries enough information to trace it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusError {
    pub addr: u32,
    pub size: u8,
    pub write: bool,
    pub kind: BusErrorKind,
}

impl fmt::Display for BusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "bus error: {:?} {}-byte {} at physical 0x{:08X}",
            self.kind,
            self.size,
            if self.write { "write" } else { "read" },
            self.addr
        )
    }
}

impl std::error::Error for BusError {}

pub type BusResult<T> = Result<T, BusError>;

/// Physical memory bus as seen by a CPU.
pub trait Bus {
    fn read_u8(&mut self, addr: u32) -> BusResult<u8>;
    fn read_u16(&mut self, addr: u32) -> BusResult<u16>;
    fn read_u32(&mut self, addr: u32) -> BusResult<u32>;
    fn write_u8(&mut self, addr: u32, value: u8) -> BusResult<()>;
    fn write_u16(&mut self, addr: u32, value: u16) -> BusResult<()>;
    fn write_u32(&mut self, addr: u32, value: u32) -> BusResult<()>;

    fn read_u64(&mut self, addr: u32) -> BusResult<u64> {
        let hi = self.read_u32(addr)? as u64;
        let lo = self.read_u32(addr.wrapping_add(4))? as u64;
        Ok((hi << 32) | lo)
    }

    fn write_u64(&mut self, addr: u32, value: u64) -> BusResult<()> {
        self.write_u32(addr, (value >> 32) as u32)?;
        self.write_u32(addr.wrapping_add(4), value as u32)
    }

    /// Called when the guest invalidates instruction cache lines (`icbi`).
    /// Code caches (e.g. an interpreter block cache) hook in here.
    fn invalidate_icache(&mut self, _addr: u32) {}
}

/// A contiguous RAM region starting at physical `base`.
/// Accesses outside the region fail with [`BusErrorKind::Unmapped`].
#[derive(Clone, PartialEq, Eq)]
pub struct FlatRam {
    base: u32,
    data: Vec<u8>,
}

impl fmt::Debug for FlatRam {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FlatRam")
            .field("base", &format_args!("0x{:08X}", self.base))
            .field("size", &self.data.len())
            .finish()
    }
}

impl FlatRam {
    pub fn new(base: u32, size: usize) -> Self {
        Self {
            base,
            data: vec![0; size],
        }
    }

    pub fn base(&self) -> u32 {
        self.base
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Copies `bytes` into RAM at physical `addr`.
    pub fn load(&mut self, addr: u32, bytes: &[u8]) -> BusResult<()> {
        let off = self.offset(addr, bytes.len(), true)?;
        self.data[off..off + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    /// Writes big-endian words at physical `addr`.
    pub fn load_words(&mut self, addr: u32, words: &[u32]) -> BusResult<()> {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
        self.load(addr, &bytes)
    }

    fn offset(&self, addr: u32, size: usize, write: bool) -> BusResult<usize> {
        let err = BusError {
            addr,
            size: size as u8,
            write,
            kind: BusErrorKind::Unmapped,
        };
        let off = addr.checked_sub(self.base).ok_or(err)? as usize;
        if off
            .checked_add(size)
            .is_some_and(|end| end <= self.data.len())
        {
            Ok(off)
        } else {
            Err(err)
        }
    }

    fn get<const N: usize>(&self, addr: u32) -> BusResult<[u8; N]> {
        let off = self.offset(addr, N, false)?;
        let mut out = [0; N];
        out.copy_from_slice(&self.data[off..off + N]);
        Ok(out)
    }

    fn put<const N: usize>(&mut self, addr: u32, v: [u8; N]) -> BusResult<()> {
        let off = self.offset(addr, N, true)?;
        self.data[off..off + N].copy_from_slice(&v);
        Ok(())
    }
}

impl Bus for FlatRam {
    fn read_u8(&mut self, addr: u32) -> BusResult<u8> {
        Ok(self.get::<1>(addr)?[0])
    }
    fn read_u16(&mut self, addr: u32) -> BusResult<u16> {
        Ok(u16::from_be_bytes(self.get(addr)?))
    }
    fn read_u32(&mut self, addr: u32) -> BusResult<u32> {
        Ok(u32::from_be_bytes(self.get(addr)?))
    }
    fn write_u8(&mut self, addr: u32, value: u8) -> BusResult<()> {
        self.put(addr, [value])
    }
    fn write_u16(&mut self, addr: u32, value: u16) -> BusResult<()> {
        self.put(addr, value.to_be_bytes())
    }
    fn write_u32(&mut self, addr: u32, value: u32) -> BusResult<()> {
        self.put(addr, value.to_be_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_endian_round_trip() {
        let mut ram = FlatRam::new(0x1000, 0x100);
        ram.write_u32(0x1000, 0x1122_3344).unwrap();
        assert_eq!(ram.read_u8(0x1000).unwrap(), 0x11);
        assert_eq!(ram.read_u16(0x1002).unwrap(), 0x3344);
        ram.write_u64(0x1008, 0x0102_0304_0506_0708).unwrap();
        assert_eq!(ram.read_u32(0x100C).unwrap(), 0x0506_0708);
        assert_eq!(ram.read_u64(0x1008).unwrap(), 0x0102_0304_0506_0708);
    }

    #[test]
    fn out_of_range_is_an_error() {
        let mut ram = FlatRam::new(0x1000, 0x10);
        assert_eq!(
            ram.read_u32(0x0FFF).unwrap_err().kind,
            BusErrorKind::Unmapped
        );
        assert!(ram.read_u32(0x100D).is_err());
        assert!(ram.read_u32(0x100C).is_ok());
        let e = ram.write_u8(0x2000, 1).unwrap_err();
        assert!(e.write);
        assert!(ram.read_u32(u32::MAX - 1).is_err());
    }
}
