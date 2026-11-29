//! Broadway address translation (block address translation, BAT).
//!
//! Real mode (MSR[IR]/MSR[DR] clear) maps effective = physical. With
//! translation enabled, the eight IBAT/DBAT pairs are searched (BATs 4-7
//! only when HID4[SBE] is set). Hashed page-table translation is **not
//! implemented yet**; an access that misses every BAT returns
//! [`TranslateError::PageTableUnimplemented`] instead of guessing.

use crate::{Exception, ExecError, Trap};
use bn_ppc_registers::{msr, CpuState};

/// Kind of memory access being translated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Fetch,
    Read,
    Write,
}

/// Why a translation failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranslateError {
    /// A BAT matched but its PP bits forbid the access (architectural fault).
    Protection { access: Access },
    /// No BAT matched; the hashed page table would have to be searched.
    PageTableUnimplemented { ea: u32, access: Access },
}

/// HID4[SBE]: enables BATs 4-7.
pub const HID4_SBE: u32 = 1 << 25;

/// Translates an effective address to a physical address.
pub fn translate(cpu: &CpuState, ea: u32, access: Access) -> Result<u32, TranslateError> {
    let (enabled, bats) = match access {
        Access::Fetch => (cpu.msr & msr::IR != 0, &cpu.ibat),
        Access::Read | Access::Write => (cpu.msr & msr::DR != 0, &cpu.dbat),
    };
    if !enabled {
        return Ok(ea);
    }
    let count = if cpu.hid4 & HID4_SBE != 0 { 8 } else { 4 };
    let user = cpu.msr & msr::PR != 0;
    for [upper, lower] in bats.iter().take(count).copied() {
        let valid = if user { upper & 1 != 0 } else { upper & 2 != 0 };
        if !valid {
            continue;
        }
        let bl = (upper >> 2) & 0x7FF;
        let block_mask = !(bl << 17) & 0xFFFE_0000;
        if ea & block_mask != upper & block_mask {
            continue;
        }
        let pp = lower & 3;
        let allowed = match (pp, access) {
            (0, _) => false,
            (2, _) => true,
            (_, Access::Write) => false, // 01 and 11: read-only
            _ => true,
        };
        if !allowed {
            return Err(TranslateError::Protection { access });
        }
        let phys = (lower & 0xFFFE_0000) | (ea & (bl << 17)) | (ea & 0x0001_FFFF);
        return Ok(phys);
    }
    Err(TranslateError::PageTableUnimplemented { ea, access })
}

/// DSISR bit: protection violation.
pub const DSISR_PROTECTION: u32 = 1 << 27;
/// DSISR bit: the access was a store.
pub const DSISR_STORE: u32 = 1 << 25;
/// SRR1 bit for ISI: protection violation.
pub const ISI_PROTECTION: u32 = 1 << 27;

/// Converts a translation failure into an exception or an emulator error.
pub(crate) fn to_trap(e: TranslateError, pc: u32, word: u32, ea: u32) -> Trap {
    match e {
        TranslateError::Protection {
            access: Access::Fetch,
        } => Trap::Exception(Exception::Isi {
            srr1: ISI_PROTECTION,
        }),
        TranslateError::Protection { access } => Trap::Exception(Exception::Dsi {
            dar: ea,
            dsisr: DSISR_PROTECTION
                | if access == Access::Write {
                    DSISR_STORE
                } else {
                    0
                },
        }),
        TranslateError::PageTableUnimplemented { ea, access } => {
            Trap::Error(ExecError::Unimplemented {
                pc,
                word,
                what: format!(
                    "hashed page-table translation ({access:?} of EA 0x{ea:08X} missed all BATs)"
                ),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu_with_bat() -> CpuState {
        let mut c = CpuState::new();
        // DBAT0: EA 0x80000000, 256 MiB (BL = 0x7FF), Vs=1, maps to phys 0, PP=10 (R/W).
        c.dbat[0] = [0x8000_0000 | (0x7FF << 2) | 2, 0x0000_0002];
        // DBAT1: EA 0xC0000000, 128 KiB, read-only, maps to 0x0C000000.
        c.dbat[1] = [0xC000_0000 | 2, 0x0C00_0001];
        c.msr = msr::DR;
        c
    }

    #[test]
    fn real_mode_is_identity() {
        let c = CpuState::new();
        assert_eq!(translate(&c, 0x1234_5678, Access::Read), Ok(0x1234_5678));
    }

    #[test]
    fn bat_hits_and_misses() {
        let c = cpu_with_bat();
        assert_eq!(translate(&c, 0x8123_4567, Access::Read), Ok(0x0123_4567));
        assert_eq!(translate(&c, 0xC000_0010, Access::Read), Ok(0x0C00_0010));
        assert_eq!(
            translate(&c, 0xC000_0010, Access::Write),
            Err(TranslateError::Protection {
                access: Access::Write
            })
        );
        assert!(matches!(
            translate(&c, 0xC002_0000, Access::Read),
            Err(TranslateError::PageTableUnimplemented { .. })
        ));
        // Fetches use IBATs, which are empty here, but IR is off -> identity.
        assert_eq!(translate(&c, 0xC002_0000, Access::Fetch), Ok(0xC002_0000));
    }

    #[test]
    fn user_mode_needs_vp() {
        let mut c = cpu_with_bat();
        c.msr |= msr::PR;
        assert!(translate(&c, 0x8000_0000, Access::Read).is_err());
        c.dbat[0][0] |= 1;
        assert_eq!(translate(&c, 0x8000_0000, Access::Read), Ok(0));
    }

    #[test]
    fn upper_bats_need_sbe() {
        let mut c = CpuState::new();
        c.msr = msr::DR;
        c.dbat[4] = [0x9000_0000 | 2, 0x1000_0002];
        assert!(translate(&c, 0x9000_0000, Access::Read).is_err());
        c.hid4 = HID4_SBE;
        assert_eq!(translate(&c, 0x9000_0004, Access::Read), Ok(0x1000_0004));
    }
}
