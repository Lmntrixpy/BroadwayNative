//! # bn-wii-memory
//!
//! The Wii physical address map as seen by Broadway:
//!
//! | Physical range | Contents |
//! |----------------|----------|
//! | `0x0000_0000`–`0x017F_FFFF` | MEM1, 24 MiB (1T-SRAM) |
//! | `0x0C00_0000`–`0x0C00_7FFF` | legacy ("Flipper") registers: CP, PE, VI, PI, MI, DSP |
//! | `0x0D00_0000`–`0x0D00_7FFF` | Hollywood registers incl. IPC, DI, SI, EXI, AI |
//! | `0x0D80_0000`–`0x0D80_7FFF` | Hollywood registers (alias used by Starlet; Broadway is normally not given access) |
//! | `0x1000_0000`–`0x13FF_FFFF` | MEM2, 64 MiB (GDDR3) |
//!
//! RAM is implemented here. Register accesses are forwarded to an [`Mmio`]
//! implementation (`bn-hollywood`). Everything else is an
//! `Unmapped` bus error; nothing is silently read as zero.
//!
//! Also provides [`dma_copy`], the checked RAM-to-RAM transfer primitive
//! device DMA engines use.

use bn_memory::{Bus, BusError, BusErrorKind, BusResult};
use std::fmt;

pub const MEM1_BASE: u32 = 0x0000_0000;
pub const MEM1_SIZE: usize = 24 << 20;
pub const MEM2_BASE: u32 = 0x1000_0000;
pub const MEM2_SIZE: usize = 64 << 20;
pub const MMIO_BASE: u32 = 0x0C00_0000;
pub const MMIO_END: u32 = 0x0E00_0000;

/// Hardware register space. `size` is 1, 2 or 4 bytes; values are in guest
/// (big-endian) numeric order.
pub trait Mmio {
    fn mmio_read(&mut self, addr: u32, size: u8) -> BusResult<u32>;
    fn mmio_write(&mut self, addr: u32, size: u8, value: u32) -> BusResult<()>;
}

/// MMIO space with no devices (every access is an error).
#[derive(Debug, Default)]
pub struct NoMmio;

impl Mmio for NoMmio {
    fn mmio_read(&mut self, addr: u32, size: u8) -> BusResult<u32> {
        Err(BusError {
            addr,
            size,
            write: false,
            kind: BusErrorKind::Unimplemented,
        })
    }
    fn mmio_write(&mut self, addr: u32, size: u8, _: u32) -> BusResult<()> {
        Err(BusError {
            addr,
            size,
            write: true,
            kind: BusErrorKind::Unimplemented,
        })
    }
}

/// MEM1 + MEM2 storage.
#[derive(Clone)]
pub struct Ram {
    pub mem1: Vec<u8>,
    pub mem2: Vec<u8>,
}

impl fmt::Debug for Ram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ram")
            .field("mem1", &self.mem1.len())
            .field("mem2", &self.mem2.len())
            .finish()
    }
}

impl Default for Ram {
    fn default() -> Self {
        Self::new()
    }
}

impl Ram {
    pub fn new() -> Self {
        Self {
            mem1: vec![0; MEM1_SIZE],
            mem2: vec![0; MEM2_SIZE],
        }
    }

    /// Slice of RAM for `[addr, addr+len)` if it lies entirely in MEM1 or MEM2.
    pub fn slice(&self, addr: u32, len: usize) -> Option<&[u8]> {
        let (mem, off) = self.locate(addr)?;
        mem.get(off..off.checked_add(len)?)
    }

    pub fn slice_mut(&mut self, addr: u32, len: usize) -> Option<&mut [u8]> {
        let (base, is2) = if (MEM2_BASE..MEM2_BASE + MEM2_SIZE as u32).contains(&addr) {
            (MEM2_BASE, true)
        } else if (addr as usize) < MEM1_SIZE {
            (MEM1_BASE, false)
        } else {
            return None;
        };
        let off = (addr - base) as usize;
        let mem = if is2 { &mut self.mem2 } else { &mut self.mem1 };
        mem.get_mut(off..off.checked_add(len)?)
    }

    fn locate(&self, addr: u32) -> Option<(&Vec<u8>, usize)> {
        if (addr as usize) < MEM1_SIZE {
            Some((&self.mem1, addr as usize))
        } else if (MEM2_BASE..MEM2_BASE + MEM2_SIZE as u32).contains(&addr) {
            Some((&self.mem2, (addr - MEM2_BASE) as usize))
        } else {
            None
        }
    }
}

/// Checked RAM-to-RAM DMA. Both ranges must lie entirely within MEM1 or
/// MEM2 (not straddle) and `align` must divide addresses and length.
pub fn dma_copy(ram: &mut Ram, src: u32, dst: u32, len: u32, align: u32) -> BusResult<()> {
    let misaligned = |a: u32, w: bool| BusError {
        addr: a,
        size: 0,
        write: w,
        kind: BusErrorKind::BadWidth,
    };
    if !src.is_multiple_of(align) || !len.is_multiple_of(align) {
        return Err(misaligned(src, false));
    }
    if !dst.is_multiple_of(align) {
        return Err(misaligned(dst, true));
    }
    let data = ram
        .slice(src, len as usize)
        .ok_or(BusError {
            addr: src,
            size: 0,
            write: false,
            kind: BusErrorKind::Unmapped,
        })?
        .to_vec();
    ram.slice_mut(dst, len as usize)
        .ok_or(BusError {
            addr: dst,
            size: 0,
            write: true,
            kind: BusErrorKind::Unmapped,
        })?
        .copy_from_slice(&data);
    Ok(())
}

/// The Broadway physical bus: RAM plus an MMIO implementation.
#[derive(Debug)]
pub struct WiiBus<M: Mmio> {
    pub ram: Ram,
    pub mmio: M,
    /// Addresses invalidated with `icbi` since the last call to
    /// [`WiiBus::take_icache_invalidations`].
    icache_invalidations: Vec<u32>,
}

impl<M: Mmio> WiiBus<M> {
    pub fn new(mmio: M) -> Self {
        Self {
            ram: Ram::new(),
            mmio,
            icache_invalidations: Vec::new(),
        }
    }

    pub fn take_icache_invalidations(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.icache_invalidations)
    }

    fn ram_read<const N: usize>(&self, addr: u32) -> Option<[u8; N]> {
        self.ram.slice(addr, N).map(|s| s.try_into().unwrap())
    }

    fn ram_write(&mut self, addr: u32, bytes: &[u8]) -> bool {
        match self.ram.slice_mut(addr, bytes.len()) {
            Some(s) => {
                s.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }

    fn read(&mut self, addr: u32, size: u8) -> BusResult<u32> {
        let v = match size {
            1 => self.ram_read::<1>(addr).map(|b| b[0] as u32),
            2 => self
                .ram_read::<2>(addr)
                .map(|b| u16::from_be_bytes(b) as u32),
            _ => self.ram_read::<4>(addr).map(u32::from_be_bytes),
        };
        if let Some(v) = v {
            return Ok(v);
        }
        if (MMIO_BASE..MMIO_END).contains(&addr) {
            return self.mmio.mmio_read(addr, size);
        }
        Err(BusError {
            addr,
            size,
            write: false,
            kind: BusErrorKind::Unmapped,
        })
    }

    fn write(&mut self, addr: u32, size: u8, value: u32) -> BusResult<()> {
        let bytes = value.to_be_bytes();
        if self.ram_write(addr, &bytes[4 - size as usize..]) {
            return Ok(());
        }
        if (MMIO_BASE..MMIO_END).contains(&addr) {
            return self.mmio.mmio_write(addr, size, value);
        }
        Err(BusError {
            addr,
            size,
            write: true,
            kind: BusErrorKind::Unmapped,
        })
    }
}

impl<M: Mmio> Bus for WiiBus<M> {
    fn read_u8(&mut self, a: u32) -> BusResult<u8> {
        self.read(a, 1).map(|v| v as u8)
    }
    fn read_u16(&mut self, a: u32) -> BusResult<u16> {
        self.read(a, 2).map(|v| v as u16)
    }
    fn read_u32(&mut self, a: u32) -> BusResult<u32> {
        self.read(a, 4)
    }
    fn write_u8(&mut self, a: u32, v: u8) -> BusResult<()> {
        self.write(a, 1, v as u32)
    }
    fn write_u16(&mut self, a: u32, v: u16) -> BusResult<()> {
        self.write(a, 2, v as u32)
    }
    fn write_u32(&mut self, a: u32, v: u32) -> BusResult<()> {
        self.write(a, 4, v)
    }
    fn invalidate_icache(&mut self, addr: u32) {
        self.icache_invalidations.push(addr);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ram_map() {
        let mut b = WiiBus::new(NoMmio);
        b.write_u32(0x0000_1000, 0xAABB_CCDD).unwrap();
        b.write_u32(0x1000_0000, 0x1122_3344).unwrap();
        b.write_u32(0x13FF_FFFC, 0x5566_7788).unwrap();
        assert_eq!(b.read_u16(0x0000_1002).unwrap(), 0xCCDD);
        assert_eq!(b.read_u8(0x1000_0001).unwrap(), 0x22);
        assert_eq!(b.read_u32(0x13FF_FFFC).unwrap(), 0x5566_7788);
        assert_eq!(b.ram.mem2[3], 0x44);
        // Last valid MEM1 word, first invalid address after it.
        b.write_u32(MEM1_SIZE as u32 - 4, 1).unwrap();
        assert_eq!(
            b.read_u32(MEM1_SIZE as u32).unwrap_err().kind,
            BusErrorKind::Unmapped
        );
        // Accesses straddling the end of RAM fail instead of wrapping.
        assert!(b.read_u32(MEM1_SIZE as u32 - 2).is_err());
        assert!(b.read_u32(0x1400_0000).is_err());
    }

    #[test]
    fn mmio_routing() {
        struct Regs(Vec<(u32, u8, u32)>);
        impl Mmio for Regs {
            fn mmio_read(&mut self, a: u32, _: u8) -> BusResult<u32> {
                Ok(a & 0xFFFF)
            }
            fn mmio_write(&mut self, a: u32, s: u8, v: u32) -> BusResult<()> {
                self.0.push((a, s, v));
                Ok(())
            }
        }
        let mut b = WiiBus::new(Regs(Vec::new()));
        assert_eq!(b.read_u16(0x0C00_2002).unwrap(), 0x2002);
        b.write_u16(0x0D00_0004, 0x31).unwrap();
        assert_eq!(b.mmio.0, vec![(0x0D00_0004, 2, 0x31)]);
        let mut n = WiiBus::new(NoMmio);
        assert_eq!(
            n.read_u32(0x0C00_3000).unwrap_err().kind,
            BusErrorKind::Unimplemented
        );
        assert_eq!(
            n.read_u32(0x0800_0000).unwrap_err().kind,
            BusErrorKind::Unmapped
        );
        n.invalidate_icache(0x80);
        assert_eq!(n.take_icache_invalidations(), vec![0x80]);
    }

    #[test]
    fn dma() {
        let mut r = Ram::new();
        r.mem1[0x100..0x120].copy_from_slice(&[7; 0x20]);
        dma_copy(&mut r, 0x100, 0x1000_0040, 0x20, 32).unwrap();
        assert_eq!(&r.mem2[0x40..0x60], &[7; 0x20]);
        assert!(dma_copy(&mut r, 0x101, 0x0, 0x20, 32).is_err());
        assert!(dma_copy(&mut r, 0x100, MEM1_SIZE as u32, 0x20, 32).is_err());
        assert!(
            dma_copy(&mut r, MEM1_SIZE as u32 - 0x20, 0, 0x40, 32).is_err(),
            "must not straddle"
        );
    }
}
