//! WBFS container (as written by common Wii backup tools; one disc per file).
//!
//! Layout: the first "HD sector" holds the header (`WBFS` magic, number of
//! HD sectors, log2 HD sector size, log2 WBFS sector size) and a disc table.
//! Each disc slot has a disc-info block (0x100-byte disc header copy, then a
//! big-endian `u16` table mapping every WBFS-sector-sized block of the
//! logical disc to a WBFS sector; 0 = block not stored, reads as zeros).
//!
//! Implemented from the documented layout; only verified with synthetic
//! images built by the test suite.

use crate::reader::{out_of_range, DiscReader};
use std::io;

/// Wii disc size used by WBFS for address tables (dual-layer, in 0x8000 sectors).
pub const WII_SECTORS_PER_DISC: u64 = 143_432 * 2;
const WII_SECTOR_SHIFT: u32 = 15;

#[derive(Debug)]
pub struct WbfsReader<R: DiscReader> {
    inner: R,
    wbfs_sector_shift: u32,
    table: Vec<u16>,
}

impl<R: DiscReader> WbfsReader<R> {
    /// Opens disc slot `slot` of a WBFS image.
    pub fn new(mut inner: R, slot: usize) -> io::Result<Self> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, format!("WBFS: {m}"));
        let head = inner.read_vec(0, 12)?;
        if &head[0..4] != b"WBFS" {
            return Err(bad("missing magic"));
        }
        let hd_shift = head[8] as u32;
        let wbfs_shift = head[9] as u32;
        if !(9..=12).contains(&hd_shift)
            || !(WII_SECTOR_SHIFT..=28).contains(&wbfs_shift)
            || wbfs_shift < hd_shift
        {
            return Err(bad("unsupported sector sizes"));
        }
        let hd_size = 1u64 << hd_shift;
        let table_len = (WII_SECTORS_PER_DISC >> (wbfs_shift - WII_SECTOR_SHIFT)) as usize;
        let info_size = (0x100 + 2 * table_len as u64).div_ceil(hd_size) * hd_size;
        let slots = (hd_size - 12) as usize;
        if slot >= slots {
            return Err(bad("slot out of range"));
        }
        let used = inner.read_vec(12 + slot as u64, 1)?[0];
        if used == 0 {
            return Err(bad(&format!("disc slot {slot} is empty")));
        }
        let info_off = hd_size + slot as u64 * info_size;
        let raw = inner.read_vec(info_off + 0x100, 2 * table_len)?;
        let table = raw
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        Ok(Self {
            inner,
            wbfs_sector_shift: wbfs_shift,
            table,
        })
    }
}

impl<R: DiscReader> DiscReader for WbfsReader<R> {
    fn size(&self) -> u64 {
        WII_SECTORS_PER_DISC << WII_SECTOR_SHIFT
    }
    fn read_at(&mut self, mut offset: u64, buf: &mut [u8]) -> io::Result<()> {
        if offset
            .checked_add(buf.len() as u64)
            .is_none_or(|e| e > self.size())
        {
            return Err(out_of_range(offset, buf.len(), self.size()));
        }
        let sec = 1u64 << self.wbfs_sector_shift;
        let mut done = 0;
        while done < buf.len() {
            let block = (offset >> self.wbfs_sector_shift) as usize;
            let within = offset & (sec - 1);
            let n = ((sec - within) as usize).min(buf.len() - done);
            let wlba = self.table[block];
            if wlba == 0 {
                buf[done..done + n].fill(0);
            } else {
                self.inner.read_at(
                    ((wlba as u64) << self.wbfs_sector_shift) + within,
                    &mut buf[done..done + n],
                )?;
            }
            done += n;
            offset += n as u64;
        }
        Ok(())
    }
}

/// Packs a logical disc image into a single-slot WBFS image (for tests and
/// tools). Uses 512-byte HD sectors and 2 MiB WBFS sectors; all-zero blocks
/// are not stored.
pub fn pack(disc: &[u8]) -> Vec<u8> {
    let (hd_shift, wbfs_shift) = (9u32, 21u32);
    let hd = 1usize << hd_shift;
    let sec = 1usize << wbfs_shift;
    let table_len = (WII_SECTORS_PER_DISC >> (wbfs_shift - WII_SECTOR_SHIFT)) as usize;
    let info_size = (0x100 + 2 * table_len).div_ceil(hd) * hd;
    let mut out = vec![0u8; sec]; // WBFS sector 0: header + disc info
    out[0..4].copy_from_slice(b"WBFS");
    out[8] = hd_shift as u8;
    out[9] = wbfs_shift as u8;
    out[12] = 1; // slot 0 used
    out[hd..hd + 0x100].copy_from_slice(&disc[..0x100.min(disc.len())]);
    assert!(hd + info_size <= sec);
    let mut next = 1u16;
    for (b, chunk) in disc.chunks(sec).enumerate() {
        if chunk.iter().all(|&x| x == 0) {
            continue;
        }
        let at = hd + 0x100 + 2 * b;
        out[at..at + 2].copy_from_slice(&next.to_be_bytes());
        let mut block = chunk.to_vec();
        block.resize(sec, 0);
        out.extend_from_slice(&block);
        next += 1;
    }
    let n_hd = (out.len() / hd) as u32;
    out[4..8].copy_from_slice(&n_hd.to_be_bytes());
    out
}
