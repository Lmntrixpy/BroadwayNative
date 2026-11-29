//! # bn-ppc-registers
//!
//! Architectural state of the Broadway (PowerPC 750CL) processor.
//!
//! [`CpuState`] is `#[repr(C)]` and its layout is part of the **AOT ABI**:
//! generated AArch64 code reads and writes fields at fixed offsets (see the
//! [`offsets`] module). Changing the layout requires regenerating all AOT
//! artifacts; [`STATE_LAYOUT_VERSION`] must be bumped when that happens.

use std::fmt::Write as _;

/// Version of the [`CpuState`] memory layout. Embedded in AOT artifacts.
pub const STATE_LAYOUT_VERSION: u32 = 1;

/// Broadway processor version register value (750CL, as found in the Wii).
pub const PVR_BROADWAY: u32 = 0x0008_7102;

/// Machine State Register bits (values are masks, not PowerPC bit numbers).
pub mod msr {
    pub const POW: u32 = 1 << 18;
    pub const ILE: u32 = 1 << 16;
    pub const EE: u32 = 1 << 15;
    pub const PR: u32 = 1 << 14;
    pub const FP: u32 = 1 << 13;
    pub const ME: u32 = 1 << 12;
    pub const FE0: u32 = 1 << 11;
    pub const SE: u32 = 1 << 10;
    pub const BE: u32 = 1 << 9;
    pub const FE1: u32 = 1 << 8;
    pub const IP: u32 = 1 << 6;
    pub const IR: u32 = 1 << 5;
    pub const DR: u32 = 1 << 4;
    pub const PM: u32 = 1 << 2;
    pub const RI: u32 = 1 << 1;
    pub const LE: u32 = 1 << 0;
    /// Bits that `mtmsr` / `rfi` may set on the 750CL.
    pub const WRITABLE: u32 =
        POW | ILE | EE | PR | FP | ME | FE0 | SE | BE | FE1 | IP | IR | DR | PM | RI | LE;
}

/// Fixed-point exception register bits.
pub mod xer {
    pub const SO: u32 = 1 << 31;
    pub const OV: u32 = 1 << 30;
    pub const CA: u32 = 1 << 29;
    pub const BYTE_COUNT: u32 = 0x7F;
    /// Bits that exist in XER (others read as zero).
    pub const MASK: u32 = SO | OV | CA | BYTE_COUNT;
}

/// Condition register field bits (within a 4-bit field, MSB first).
pub mod cr {
    pub const LT: u32 = 0b1000;
    pub const GT: u32 = 0b0100;
    pub const EQ: u32 = 0b0010;
    pub const SO: u32 = 0b0001;

    /// Shift of CR field `n` (0..=7) within the 32-bit CR.
    pub const fn field_shift(n: u32) -> u32 {
        28 - 4 * n
    }
}

/// Special purpose register numbers.
pub mod spr {
    pub const XER: u32 = 1;
    pub const LR: u32 = 8;
    pub const CTR: u32 = 9;
    pub const DSISR: u32 = 18;
    pub const DAR: u32 = 19;
    pub const DEC: u32 = 22;
    pub const SDR1: u32 = 25;
    pub const SRR0: u32 = 26;
    pub const SRR1: u32 = 27;
    pub const TBL_READ: u32 = 268;
    pub const TBU_READ: u32 = 269;
    pub const SPRG0: u32 = 272;
    pub const SPRG3: u32 = 275;
    pub const EAR: u32 = 282;
    pub const TBL_WRITE: u32 = 284;
    pub const TBU_WRITE: u32 = 285;
    pub const PVR: u32 = 287;
    pub const IBAT0U: u32 = 528;
    pub const DBAT3L: u32 = 543;
    pub const IBAT4U: u32 = 560;
    pub const DBAT7L: u32 = 575;
    pub const GQR0: u32 = 912;
    pub const GQR7: u32 = 919;
    pub const HID2: u32 = 920;
    pub const WPAR: u32 = 921;
    pub const DMA_U: u32 = 922;
    pub const DMA_L: u32 = 923;
    pub const UMMCR0: u32 = 936;
    pub const UPMC1: u32 = 937;
    pub const UPMC2: u32 = 938;
    pub const USIA: u32 = 939;
    pub const UMMCR1: u32 = 940;
    pub const UPMC3: u32 = 941;
    pub const UPMC4: u32 = 942;
    pub const MMCR0: u32 = 952;
    pub const PMC1: u32 = 953;
    pub const PMC2: u32 = 954;
    pub const SIA: u32 = 955;
    pub const MMCR1: u32 = 956;
    pub const PMC3: u32 = 957;
    pub const PMC4: u32 = 958;
    pub const HID0: u32 = 1008;
    pub const HID1: u32 = 1009;
    pub const IABR: u32 = 1010;
    pub const HID4: u32 = 1011;
    pub const DABR: u32 = 1013;
    pub const L2CR: u32 = 1017;
    pub const ICTC: u32 = 1019;
    pub const THRM1: u32 = 1020;
    pub const THRM3: u32 = 1022;

    /// Human readable SPR name, for disassembly and errors.
    pub fn name(n: u32) -> Option<&'static str> {
        Some(match n {
            XER => "xer",
            LR => "lr",
            CTR => "ctr",
            DSISR => "dsisr",
            DAR => "dar",
            DEC => "dec",
            SDR1 => "sdr1",
            SRR0 => "srr0",
            SRR1 => "srr1",
            TBL_READ => "tbl",
            TBU_READ => "tbu",
            272 => "sprg0",
            273 => "sprg1",
            274 => "sprg2",
            275 => "sprg3",
            EAR => "ear",
            TBL_WRITE => "tbl(w)",
            TBU_WRITE => "tbu(w)",
            PVR => "pvr",
            HID0 => "hid0",
            HID1 => "hid1",
            HID2 => "hid2",
            HID4 => "hid4",
            WPAR => "wpar",
            DMA_U => "dmau",
            DMA_L => "dmal",
            L2CR => "l2cr",
            IABR => "iabr",
            DABR => "dabr",
            ICTC => "ictc",
            912..=919 => [
                "gqr0", "gqr1", "gqr2", "gqr3", "gqr4", "gqr5", "gqr6", "gqr7",
            ][(n - 912) as usize],
            _ => return None,
        })
    }
}

/// Bits of [`CpuState::pending`]: asynchronous interrupts waiting for delivery.
pub mod pending {
    pub const EXTERNAL: u32 = 1 << 0;
    pub const DECREMENTER: u32 = 1 << 1;
}

/// Complete architectural state of one Broadway core, plus a few
/// emulator-internal fields (`downcount`, `reserve*`, `pending`).
///
/// Floating-point registers are stored as `[ps0, ps1]` pairs of `f64`, which
/// matches how the 750CL treats them in paired-single mode.
#[repr(C)]
#[derive(Clone, Debug)]
pub struct CpuState {
    pub gpr: [u32; 32],
    pub pc: u32,
    pub lr: u32,
    pub ctr: u32,
    pub cr: u32,
    pub xer: u32,
    pub msr: u32,
    pub fpscr: u32,
    /// Emulator-internal execution budget. AOT code decrements it on loop
    /// back-edges and exits to the dispatcher when it drops to zero or below.
    pub downcount: i32,
    pub fpr: [[f64; 2]; 32],
    pub gqr: [u32; 8],
    pub srr0: u32,
    pub srr1: u32,
    pub dar: u32,
    pub dsisr: u32,
    pub sprg: [u32; 4],
    pub dec: u32,
    pub tbl: u32,
    pub tbu: u32,
    pub ear: u32,
    pub sdr1: u32,
    pub pvr: u32,
    pub hid0: u32,
    pub hid1: u32,
    pub hid2: u32,
    pub hid4: u32,
    pub l2cr: u32,
    pub wpar: u32,
    pub dmau: u32,
    pub dmal: u32,
    pub ictc: u32,
    pub thrm: [u32; 3],
    pub mmcr: [u32; 2],
    pub iabr: u32,
    pub dabr: u32,
    /// IBAT0..7, each `[upper, lower]`. Entries 4..7 exist only with HID4[SBE].
    pub ibat: [[u32; 2]; 8],
    /// DBAT0..7, each `[upper, lower]`.
    pub dbat: [[u32; 2]; 8],
    pub sr: [u32; 16],
    /// `lwarx` reservation flag (0/1) and address.
    pub reserve: u32,
    pub reserve_addr: u32,
    /// Pending asynchronous interrupts, see [`pending`].
    pub pending: u32,
}

impl Default for CpuState {
    fn default() -> Self {
        Self::new()
    }
}

impl CpuState {
    /// Power-on state: supervisor, real mode, all registers zero.
    pub fn new() -> Self {
        Self {
            gpr: [0; 32],
            pc: 0,
            lr: 0,
            ctr: 0,
            cr: 0,
            xer: 0,
            msr: 0,
            fpscr: 0,
            downcount: 0,
            fpr: [[0.0; 2]; 32],
            gqr: [0; 8],
            srr0: 0,
            srr1: 0,
            dar: 0,
            dsisr: 0,
            sprg: [0; 4],
            dec: 0,
            tbl: 0,
            tbu: 0,
            ear: 0,
            sdr1: 0,
            pvr: PVR_BROADWAY,
            hid0: 0,
            hid1: 0,
            hid2: 0,
            hid4: 0,
            l2cr: 0,
            wpar: 0,
            dmau: 0,
            dmal: 0,
            ictc: 0,
            thrm: [0; 3],
            mmcr: [0; 2],
            iabr: 0,
            dabr: 0,
            ibat: [[0; 2]; 8],
            dbat: [[0; 2]; 8],
            sr: [0; 16],
            reserve: 0,
            reserve_addr: 0,
            pending: 0,
        }
    }

    /// Value of condition register bit `bi` (0 = MSB) as 0 or 1.
    pub fn cr_bit(&self, bi: u32) -> u32 {
        (self.cr >> (31 - bi)) & 1
    }

    pub fn set_cr_bit(&mut self, bi: u32, value: bool) {
        let mask = 1 << (31 - bi);
        if value {
            self.cr |= mask;
        } else {
            self.cr &= !mask;
        }
    }

    /// 4-bit CR field `n`.
    pub fn cr_field(&self, n: u32) -> u32 {
        (self.cr >> cr::field_shift(n)) & 0xF
    }

    pub fn set_cr_field(&mut self, n: u32, value: u32) {
        let s = cr::field_shift(n);
        self.cr = (self.cr & !(0xF << s)) | ((value & 0xF) << s);
    }

    pub fn xer_ca(&self) -> bool {
        self.xer & xer::CA != 0
    }

    pub fn set_xer_ca(&mut self, ca: bool) {
        if ca {
            self.xer |= xer::CA;
        } else {
            self.xer &= !xer::CA;
        }
    }

    pub fn xer_so(&self) -> bool {
        self.xer & xer::SO != 0
    }

    /// Sets XER[OV] and, if set, the sticky XER[SO].
    pub fn set_xer_ov(&mut self, ov: bool) {
        if ov {
            self.xer |= xer::OV | xer::SO;
        } else {
            self.xer &= !xer::OV;
        }
    }

    /// 64-bit time base.
    pub fn time_base(&self) -> u64 {
        ((self.tbu as u64) << 32) | self.tbl as u64
    }

    /// Lists every architectural difference between two states (FPRs are
    /// compared bitwise, so NaN payloads matter). `downcount` is ignored
    /// because it is an emulator-internal budget, not guest state.
    pub fn diff(&self, other: &CpuState) -> Vec<String> {
        let mut out = Vec::new();
        let mut cmp = |name: &str, a: u64, b: u64| {
            if a != b {
                let mut s = String::new();
                let _ = write!(s, "{name}: 0x{a:08X} != 0x{b:08X}");
                out.push(s);
            }
        };
        for i in 0..32 {
            cmp(&format!("r{i}"), self.gpr[i] as u64, other.gpr[i] as u64);
        }
        for i in 0..32 {
            cmp(
                &format!("f{i}.ps0"),
                self.fpr[i][0].to_bits(),
                other.fpr[i][0].to_bits(),
            );
            cmp(
                &format!("f{i}.ps1"),
                self.fpr[i][1].to_bits(),
                other.fpr[i][1].to_bits(),
            );
        }
        let scalars: [(&str, u32, u32); 31] = [
            ("pc", self.pc, other.pc),
            ("lr", self.lr, other.lr),
            ("ctr", self.ctr, other.ctr),
            ("cr", self.cr, other.cr),
            ("xer", self.xer, other.xer),
            ("msr", self.msr, other.msr),
            ("fpscr", self.fpscr, other.fpscr),
            ("srr0", self.srr0, other.srr0),
            ("srr1", self.srr1, other.srr1),
            ("dar", self.dar, other.dar),
            ("dsisr", self.dsisr, other.dsisr),
            ("dec", self.dec, other.dec),
            ("tbl", self.tbl, other.tbl),
            ("tbu", self.tbu, other.tbu),
            ("ear", self.ear, other.ear),
            ("sdr1", self.sdr1, other.sdr1),
            ("pvr", self.pvr, other.pvr),
            ("hid0", self.hid0, other.hid0),
            ("hid1", self.hid1, other.hid1),
            ("hid2", self.hid2, other.hid2),
            ("hid4", self.hid4, other.hid4),
            ("l2cr", self.l2cr, other.l2cr),
            ("wpar", self.wpar, other.wpar),
            ("dmau", self.dmau, other.dmau),
            ("dmal", self.dmal, other.dmal),
            ("ictc", self.ictc, other.ictc),
            ("iabr", self.iabr, other.iabr),
            ("dabr", self.dabr, other.dabr),
            ("reserve", self.reserve, other.reserve),
            ("reserve_addr", self.reserve_addr, other.reserve_addr),
            ("pending", self.pending, other.pending),
        ];
        for (n, a, b) in scalars {
            cmp(n, a as u64, b as u64);
        }
        let arrays: [(&str, &[u32], &[u32]); 5] = [
            ("gqr", &self.gqr, &other.gqr),
            ("sprg", &self.sprg, &other.sprg),
            ("sr", &self.sr, &other.sr),
            ("thrm", &self.thrm, &other.thrm),
            ("mmcr", &self.mmcr, &other.mmcr),
        ];
        for (n, a, b) in arrays {
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                cmp(&format!("{n}{i}"), *x as u64, *y as u64);
            }
        }
        for i in 0..8 {
            for j in 0..2 {
                let ul = ["u", "l"][j];
                cmp(
                    &format!("ibat{i}{ul}"),
                    self.ibat[i][j] as u64,
                    other.ibat[i][j] as u64,
                );
                cmp(
                    &format!("dbat{i}{ul}"),
                    self.dbat[i][j] as u64,
                    other.dbat[i][j] as u64,
                );
            }
        }
        out
    }
}

/// Byte offsets of [`CpuState`] fields, used by the AArch64 code generator.
pub mod offsets {
    use super::CpuState;
    use std::mem::offset_of;

    pub const GPR: usize = offset_of!(CpuState, gpr);
    pub const PC: usize = offset_of!(CpuState, pc);
    pub const LR: usize = offset_of!(CpuState, lr);
    pub const CTR: usize = offset_of!(CpuState, ctr);
    pub const CR: usize = offset_of!(CpuState, cr);
    pub const XER: usize = offset_of!(CpuState, xer);
    pub const MSR: usize = offset_of!(CpuState, msr);
    pub const FPSCR: usize = offset_of!(CpuState, fpscr);
    pub const DOWNCOUNT: usize = offset_of!(CpuState, downcount);
    pub const FPR: usize = offset_of!(CpuState, fpr);
    pub const GQR: usize = offset_of!(CpuState, gqr);

    /// Offset of general purpose register `n`.
    pub const fn gpr(n: usize) -> usize {
        GPR + 4 * n
    }

    /// Offset of `ps0` (`half == 0`) or `ps1` (`half == 1`) of FPR `n`.
    pub const fn fpr(n: usize, half: usize) -> usize {
        FPR + 16 * n + 8 * half
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_layout_is_stable() {
        // These offsets are baked into AOT artifacts. If this test fails,
        // bump STATE_LAYOUT_VERSION and regenerate all artifacts.
        assert_eq!(offsets::GPR, 0);
        assert_eq!(offsets::PC, 128);
        assert_eq!(offsets::LR, 132);
        assert_eq!(offsets::CTR, 136);
        assert_eq!(offsets::CR, 140);
        assert_eq!(offsets::XER, 144);
        assert_eq!(offsets::MSR, 148);
        assert_eq!(offsets::FPSCR, 152);
        assert_eq!(offsets::DOWNCOUNT, 156);
        assert_eq!(offsets::FPR, 160);
        assert_eq!(offsets::fpr(1, 1), 160 + 24);
        assert_eq!(offsets::GQR, 160 + 512);
        assert_eq!(STATE_LAYOUT_VERSION, 1);
    }

    #[test]
    fn cr_helpers() {
        let mut s = CpuState::new();
        s.set_cr_field(0, cr::LT | cr::SO);
        assert_eq!(s.cr, 0x9000_0000);
        assert_eq!(s.cr_bit(0), 1);
        assert_eq!(s.cr_bit(1), 0);
        s.set_cr_field(7, cr::EQ);
        assert_eq!(s.cr_field(7), cr::EQ);
        s.set_cr_bit(30, false);
        assert_eq!(s.cr_field(7), 0);
    }

    #[test]
    fn xer_helpers() {
        let mut s = CpuState::new();
        s.set_xer_ov(true);
        assert!(s.xer_so());
        s.set_xer_ov(false);
        assert!(s.xer_so(), "SO is sticky");
        s.set_xer_ca(true);
        assert!(s.xer_ca());
    }

    #[test]
    fn diff_reports_changes() {
        let a = CpuState::new();
        let mut b = a.clone();
        assert!(a.diff(&b).is_empty());
        b.gpr[3] = 7;
        b.fpr[1][1] = f64::NAN;
        b.downcount = 99;
        let d = a.diff(&b);
        assert_eq!(d.len(), 2, "{d:?}");
    }
}
