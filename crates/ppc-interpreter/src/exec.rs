//! Integer, branch, condition-register and system instructions, plus the
//! top-level dispatch to the memory and floating-point modules.

use crate::exception::{PROGRAM_ILLEGAL, PROGRAM_PRIVILEGED, PROGRAM_TRAP};
use crate::{divw, divwu, fp, mem, Ctx, Exception, ExecError, ExecResult, Flow, Trap};
use bn_ppc_decoder::{rotate_mask, Category, Decoded, Instruction, Opcode};
use bn_ppc_registers::{cr, msr, spr, xer};

/// HID2 bits relevant to instruction availability.
pub const HID2_LSQE: u32 = 1 << 31;
pub const HID2_PSE: u32 = 1 << 29;
pub const HID2_LCE: u32 = 1 << 28;

impl Ctx<'_> {
    #[inline]
    pub fn r(&self, n: usize) -> u32 {
        self.cpu.gpr[n]
    }
    #[inline]
    pub fn set_r(&mut self, n: usize, v: u32) {
        self.cpu.gpr[n] = v;
    }
    /// `(rA|0)`: register value, or 0 when the field is r0.
    #[inline]
    pub fn ra0(&self, i: Instruction) -> u32 {
        if i.ra() == 0 {
            0
        } else {
            self.r(i.ra())
        }
    }
    /// Sets CR0 from a signed comparison of `v` with zero, plus XER[SO].
    pub fn record(&mut self, v: u32) {
        let v = v as i32;
        let mut f = if v < 0 {
            cr::LT
        } else if v > 0 {
            cr::GT
        } else {
            cr::EQ
        };
        if self.cpu.xer_so() {
            f |= cr::SO;
        }
        self.cpu.set_cr_field(0, f);
    }
    pub fn privileged(&self) -> ExecResult<()> {
        if self.cpu.msr & msr::PR != 0 {
            Err(Trap::Exception(Exception::Program {
                reason: PROGRAM_PRIVILEGED,
            }))
        } else {
            Ok(())
        }
    }
}

fn illegal() -> Trap {
    Trap::Exception(Exception::Program {
        reason: PROGRAM_ILLEGAL,
    })
}

/// Executes one decoded instruction.
pub(crate) fn execute(c: &mut Ctx, d: Decoded) -> ExecResult {
    let i = d.inst;
    // Floating-point availability and paired-single enable checks.
    match d.op.category() {
        Category::Float
        | Category::FloatLoadStore
        | Category::PairedSingle
        | Category::Quantized => {
            if c.cpu.msr & msr::FP == 0 {
                return Err(Trap::Exception(Exception::FpUnavailable));
            }
            if d.op.category() == Category::PairedSingle && c.cpu.hid2 & HID2_PSE == 0 {
                return Err(illegal());
            }
            if d.op.category() == Category::Quantized
                && (c.cpu.hid2 & HID2_PSE == 0 || c.cpu.hid2 & HID2_LSQE == 0)
            {
                return Err(illegal());
            }
        }
        _ => {}
    }
    match d.op.category() {
        Category::LoadStore | Category::FloatLoadStore | Category::Quantized | Category::Cache => {
            return mem::execute(c, d.op, i)
        }
        Category::Float | Category::PairedSingle => return fp::execute(c, d.op, i),
        _ => {}
    }
    use Opcode::*;
    match d.op {
        // ---------------- immediate arithmetic ----------------
        Addi => c.set_r(i.rd(), c.ra0(i).wrapping_add(i.simm() as u32)),
        Addis => c.set_r(i.rd(), c.ra0(i).wrapping_add((i.uimm()) << 16)),
        Addic | AddicRc => {
            let a = c.r(i.ra());
            let (v, ca) = a.overflowing_add(i.simm() as u32);
            c.set_r(i.rd(), v);
            c.cpu.set_xer_ca(ca);
            if d.op == AddicRc {
                c.record(v);
            }
        }
        Subfic => {
            let a = c.r(i.ra());
            let imm = i.simm() as u32;
            c.set_r(i.rd(), imm.wrapping_sub(a));
            // CA = carry out of (~a + imm + 1), i.e. "no borrow".
            c.cpu.set_xer_ca(imm >= a);
        }
        Mulli => c.set_r(i.rd(), (c.r(i.ra()) as i32).wrapping_mul(i.simm()) as u32),

        // ---------------- XO-form arithmetic ----------------
        Add | Addc | Adde | Addze | Addme | Subf | Subfc | Subfe | Subfze | Subfme | Neg
        | Mullw | Mulhw | Mulhwu | Divw | Divwu => arith(c, d.op, i),

        // ---------------- logical ----------------
        Andi | Andis | Ori | Oris | Xori | Xoris => {
            let s = c.r(i.rs());
            let v = match d.op {
                Andi => s & i.uimm(),
                Andis => s & (i.uimm() << 16),
                Ori => s | i.uimm(),
                Oris => s | (i.uimm() << 16),
                Xori => s ^ i.uimm(),
                _ => s ^ (i.uimm() << 16),
            };
            c.set_r(i.ra(), v);
            if matches!(d.op, Andi | Andis) {
                c.record(v);
            }
        }
        And | Andc | Or | Orc | Xor | Nor | Nand | Eqv | Slw | Srw | Sraw => {
            let (s, b) = (c.r(i.rs()), c.r(i.rb()));
            let v = match d.op {
                And => s & b,
                Andc => s & !b,
                Or => s | b,
                Orc => s | !b,
                Xor => s ^ b,
                Nor => !(s | b),
                Nand => !(s & b),
                Eqv => !(s ^ b),
                Slw => {
                    if b & 0x20 != 0 {
                        0
                    } else {
                        s << (b & 31)
                    }
                }
                Srw => {
                    if b & 0x20 != 0 {
                        0
                    } else {
                        s >> (b & 31)
                    }
                }
                _ => {
                    // sraw
                    let n = b & 0x3F;
                    let (v, ca) = if n > 31 {
                        let v = ((s as i32) >> 31) as u32;
                        (v, s & 0x8000_0000 != 0)
                    } else {
                        let v = ((s as i32) >> n) as u32;
                        (v, (s as i32) < 0 && n != 0 && (s & ((1u32 << n) - 1)) != 0)
                    };
                    c.cpu.set_xer_ca(ca);
                    v
                }
            };
            c.set_r(i.ra(), v);
            if i.rc() {
                c.record(v);
            }
        }
        Srawi => {
            let s = c.r(i.rs());
            let n = i.sh();
            let v = ((s as i32) >> n) as u32;
            c.cpu
                .set_xer_ca((s as i32) < 0 && n != 0 && (s & ((1u32 << n) - 1)) != 0);
            c.set_r(i.ra(), v);
            if i.rc() {
                c.record(v);
            }
        }
        Extsb | Extsh | Cntlzw => {
            let s = c.r(i.rs());
            let v = match d.op {
                Extsb => s as u8 as i8 as i32 as u32,
                Extsh => s as u16 as i16 as i32 as u32,
                _ => s.leading_zeros(),
            };
            c.set_r(i.ra(), v);
            if i.rc() {
                c.record(v);
            }
        }
        Rlwinm | Rlwimi | Rlwnm => {
            let s = c.r(i.rs());
            let n = if d.op == Rlwnm {
                c.r(i.rb()) & 31
            } else {
                i.sh()
            };
            let m = rotate_mask(i.mb(), i.me());
            let rot = s.rotate_left(n);
            let v = if d.op == Rlwimi {
                (rot & m) | (c.r(i.ra()) & !m)
            } else {
                rot & m
            };
            c.set_r(i.ra(), v);
            if i.rc() {
                c.record(v);
            }
        }

        // ---------------- compare ----------------
        Cmp | Cmpl | Cmpi | Cmpli => {
            let a = c.r(i.ra());
            let b = match d.op {
                Cmp | Cmpl => c.r(i.rb()),
                Cmpi => i.simm() as u32,
                _ => i.uimm(),
            };
            let (lt, gt) = if matches!(d.op, Cmp | Cmpi) {
                ((a as i32) < (b as i32), (a as i32) > (b as i32))
            } else {
                (a < b, a > b)
            };
            let mut f = if lt {
                cr::LT
            } else if gt {
                cr::GT
            } else {
                cr::EQ
            };
            if c.cpu.xer_so() {
                f |= cr::SO;
            }
            c.cpu.set_cr_field(i.crfd(), f);
        }

        // ---------------- branches ----------------
        B => {
            let target = if i.aa() {
                i.li() as u32
            } else {
                c.pc.wrapping_add(i.li() as u32)
            };
            if i.lk() {
                c.cpu.lr = c.pc.wrapping_add(4);
            }
            return Ok(Flow::Jump(target));
        }
        Bc => {
            let taken = branch_condition(c, i, true)?;
            if i.lk() {
                c.cpu.lr = c.pc.wrapping_add(4);
            }
            if taken {
                let target = if i.aa() {
                    i.bd() as u32
                } else {
                    c.pc.wrapping_add(i.bd() as u32)
                };
                return Ok(Flow::Jump(target));
            }
        }
        Bclr => {
            let taken = branch_condition(c, i, true)?;
            let target = c.cpu.lr & !3;
            if i.lk() {
                c.cpu.lr = c.pc.wrapping_add(4);
            }
            if taken {
                return Ok(Flow::Jump(target));
            }
        }
        Bcctr => {
            if i.bo() & 4 == 0 {
                // "Decrement CTR" form of bcctr is an invalid form.
                return c.unimplemented("bcctr with BO[2]=0 (invalid form, behaviour unknown)");
            }
            let taken = branch_condition(c, i, false)?;
            let target = c.cpu.ctr & !3;
            if i.lk() {
                c.cpu.lr = c.pc.wrapping_add(4);
            }
            if taken {
                return Ok(Flow::Jump(target));
            }
        }

        // ---------------- condition register ----------------
        Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor => {
            let a = c.cpu.cr_bit(i.ra() as u32) != 0;
            let b = c.cpu.cr_bit(i.rb() as u32) != 0;
            let v = match d.op {
                Crand => a & b,
                Crandc => a & !b,
                Creqv => !(a ^ b),
                Crnand => !(a & b),
                Crnor => !(a | b),
                Cror => a | b,
                Crorc => a | !b,
                _ => a ^ b,
            };
            c.cpu.set_cr_bit(i.rd() as u32, v);
        }
        Mcrf => {
            let f = c.cpu.cr_field(i.crfs());
            c.cpu.set_cr_field(i.crfd(), f);
        }
        Mcrxr => {
            c.cpu.set_cr_field(i.crfd(), c.cpu.xer >> 28);
            c.cpu.xer &= !0xF000_0000;
        }
        Mfcr => c.set_r(i.rd(), c.cpu.cr),
        Mtcrf => {
            let crm = i.crm();
            let mut mask = 0u32;
            for f in 0..8 {
                if crm & (0x80 >> f) != 0 {
                    mask |= 0xF << cr::field_shift(f);
                }
            }
            c.cpu.cr = (c.cpu.cr & !mask) | (c.r(i.rs()) & mask);
        }

        // ---------------- system ----------------
        Sc => return Err(Trap::Exception(Exception::SystemCall)),
        Rfi => {
            c.privileged()?;
            let mask = crate::exception::SRR1_MSR_MASK;
            c.cpu.msr = (c.cpu.msr & !mask) | (c.cpu.srr1 & mask);
            return Ok(Flow::Jump(c.cpu.srr0 & !3));
        }
        Tw | Twi => {
            let a = c.r(i.ra()) as i32;
            let b = if d.op == Tw {
                c.r(i.rb()) as i32
            } else {
                i.simm()
            };
            let to = i.to();
            let trap = (to & 16 != 0 && a < b)
                || (to & 8 != 0 && a > b)
                || (to & 4 != 0 && a == b)
                || (to & 2 != 0 && (a as u32) < (b as u32))
                || (to & 1 != 0 && (a as u32) > (b as u32));
            if trap {
                return Err(Trap::Exception(Exception::Program {
                    reason: PROGRAM_TRAP,
                }));
            }
        }
        Mfmsr => {
            c.privileged()?;
            c.set_r(i.rd(), c.cpu.msr);
        }
        Mtmsr => {
            c.privileged()?;
            let v = c.r(i.rs()) & msr::WRITABLE;
            if v & msr::POW != 0 {
                return c.unimplemented("power management (MSR[POW]) requires the scheduler (M6)");
            }
            c.cpu.msr = v;
        }
        Mfspr => mfspr(c, i)?,
        Mtspr => mtspr(c, i)?,
        Mftb => {
            let v = match i.spr() {
                spr::TBL_READ => c.cpu.tbl,
                spr::TBU_READ => c.cpu.tbu,
                _ => return Err(illegal()),
            };
            c.set_r(i.rd(), v);
        }
        Mfsr => {
            c.privileged()?;
            c.set_r(i.rd(), c.cpu.sr[i.sr()]);
        }
        Mfsrin => {
            c.privileged()?;
            c.set_r(i.rd(), c.cpu.sr[(c.r(i.rb()) >> 28) as usize]);
        }
        Mtsr => {
            c.privileged()?;
            c.cpu.sr[i.sr()] = c.r(i.rs());
        }
        Mtsrin => {
            c.privileged()?;
            c.cpu.sr[(c.r(i.rb()) >> 28) as usize] = c.r(i.rs());
        }
        // Memory barriers and context synchronisation have no observable
        // effect in this strictly sequential, cache-less memory model.
        Sync | Isync | Eieio => {}
        // No TLB is modelled (translations are never cached), so there is
        // nothing to invalidate.
        Tlbie | Tlbsync => c.privileged()?,
        op => {
            return Err(Trap::Error(ExecError::Unimplemented {
                pc: c.pc,
                word: c.word,
                what: format!(
                    "{} not handled by the integer unit (internal dispatch error)",
                    op.mnemonic()
                ),
            }))
        }
    }
    Ok(Flow::Next)
}

/// Evaluates BO/BI (and decrements CTR if requested).
fn branch_condition(c: &mut Ctx, i: Instruction, allow_ctr: bool) -> ExecResult<bool> {
    let bo = i.bo();
    let mut ctr_ok = true;
    if bo & 4 == 0 {
        if !allow_ctr {
            return Err(illegal());
        }
        c.cpu.ctr = c.cpu.ctr.wrapping_sub(1);
        ctr_ok = (c.cpu.ctr != 0) != (bo & 2 != 0);
    }
    let cond_ok = bo & 16 != 0 || (c.cpu.cr_bit(i.bi()) != 0) == (bo & 8 != 0);
    Ok(ctr_ok && cond_ok)
}

fn arith(c: &mut Ctx, op: Opcode, i: Instruction) {
    use Opcode::*;
    let a = c.r(i.ra());
    let b = c.r(i.rb());
    let ca_in = c.cpu.xer_ca() as u32;
    // (result, carry-out if this op sets CA, signed overflow)
    let add3 = |x: u32, y: u32, z: u32| -> (u32, Option<bool>, bool) {
        let wide = x as u64 + y as u64 + z as u64;
        let sw = x as i32 as i64 + y as i32 as i64 + z as i64;
        (
            wide as u32,
            Some(wide > u32::MAX as u64),
            sw != sw as i32 as i64,
        )
    };
    let (v, ca, ov) = match op {
        Add => {
            let (v, _, ov) = add3(a, b, 0);
            (v, None, ov)
        }
        Addc => add3(a, b, 0),
        Adde => add3(a, b, ca_in),
        Addze => add3(a, 0, ca_in),
        Addme => add3(a, u32::MAX, ca_in),
        Subf => {
            let (v, _, ov) = add3(!a, b, 1);
            (v, None, ov)
        }
        Subfc => add3(!a, b, 1),
        Subfe => add3(!a, b, ca_in),
        Subfze => add3(!a, 0, ca_in),
        Subfme => add3(!a, u32::MAX, ca_in),
        Neg => (a.wrapping_neg(), None, a == 0x8000_0000),
        Mullw => {
            let p = a as i32 as i64 * b as i32 as i64;
            (p as u32, None, p != p as i32 as i64)
        }
        Mulhw => (
            ((a as i32 as i64 * b as i32 as i64) >> 32) as u32,
            None,
            false,
        ),
        Mulhwu => (((a as u64 * b as u64) >> 32) as u32, None, false),
        Divw => (
            divw(a, b),
            None,
            b == 0 || (a == 0x8000_0000 && b == u32::MAX),
        ),
        _ => (divwu(a, b), None, b == 0),
    };
    c.set_r(i.rd(), v);
    if let Some(ca) = ca {
        c.cpu.set_xer_ca(ca);
    }
    if op.has_oe() && i.oe() {
        c.cpu.set_xer_ov(ov);
    }
    if i.rc() {
        c.record(v);
    }
}

fn mfspr(c: &mut Ctx, i: Instruction) -> ExecResult<()> {
    let n = i.spr();
    // User-readable SPRs on the 750: XER, LR, CTR and the user PMU mirrors.
    let user_ok =
        matches!(n, spr::XER | spr::LR | spr::CTR) || (spr::UMMCR0..=spr::UPMC4).contains(&n);
    if !user_ok {
        c.privileged()?;
    }
    let cpu = &*c.cpu;
    let v = match n {
        spr::XER => cpu.xer,
        spr::LR => cpu.lr,
        spr::CTR => cpu.ctr,
        spr::DSISR => cpu.dsisr,
        spr::DAR => cpu.dar,
        spr::DEC => cpu.dec,
        spr::SDR1 => cpu.sdr1,
        spr::SRR0 => cpu.srr0,
        spr::SRR1 => cpu.srr1,
        spr::SPRG0..=spr::SPRG3 => cpu.sprg[(n - spr::SPRG0) as usize],
        spr::EAR => cpu.ear,
        spr::TBL_READ => cpu.tbl,
        spr::TBU_READ => cpu.tbu,
        spr::PVR => cpu.pvr,
        spr::IBAT0U..=spr::DBAT3L => bat_get(cpu, n - spr::IBAT0U, 0),
        spr::IBAT4U..=spr::DBAT7L => bat_get(cpu, n - spr::IBAT4U, 4),
        spr::GQR0..=spr::GQR7 => cpu.gqr[(n - spr::GQR0) as usize],
        spr::HID0 => cpu.hid0,
        spr::HID1 => cpu.hid1,
        spr::HID2 => cpu.hid2,
        spr::HID4 => cpu.hid4,
        spr::WPAR => cpu.wpar,
        spr::DMA_U => cpu.dmau,
        spr::DMA_L => cpu.dmal,
        spr::L2CR => cpu.l2cr,
        spr::ICTC => cpu.ictc,
        spr::THRM1..=spr::THRM3 => cpu.thrm[(n - spr::THRM1) as usize],
        spr::MMCR0 | spr::UMMCR0 => cpu.mmcr[0],
        spr::MMCR1 | spr::UMMCR1 => cpu.mmcr[1],
        spr::IABR => cpu.iabr,
        spr::DABR => cpu.dabr,
        spr::PMC1
        | spr::PMC2
        | spr::PMC3
        | spr::PMC4
        | spr::SIA
        | spr::UPMC1
        | spr::UPMC2
        | spr::UPMC3
        | spr::UPMC4
        | spr::USIA => {
            return c.unimplemented(format!(
                "performance monitor counter SPR {n} (counting not modelled)"
            ))
        }
        _ => return c.unimplemented(format!("mfspr of unknown SPR {n}")),
    };
    c.set_r(i.rd(), v);
    Ok(())
}

fn bat_get(cpu: &bn_ppc_registers::CpuState, k: u32, base: usize) -> u32 {
    // k: 0..15 -> IBAT(k/2) for k < 8, DBAT((k-8)/2) otherwise; even = upper.
    let idx = base + ((k % 8) / 2) as usize;
    let half = (k % 2) as usize;
    if k < 8 {
        cpu.ibat[idx][half]
    } else {
        cpu.dbat[idx][half]
    }
}

fn bat_set(cpu: &mut bn_ppc_registers::CpuState, k: u32, base: usize, v: u32) {
    let idx = base + ((k % 8) / 2) as usize;
    let half = (k % 2) as usize;
    if k < 8 {
        cpu.ibat[idx][half] = v;
    } else {
        cpu.dbat[idx][half] = v;
    }
}

fn mtspr(c: &mut Ctx, i: Instruction) -> ExecResult<()> {
    let n = i.spr();
    if !matches!(n, spr::XER | spr::LR | spr::CTR) {
        c.privileged()?;
    }
    let v = c.r(i.rs());
    let cpu = &mut *c.cpu;
    match n {
        spr::XER => cpu.xer = v & xer::MASK,
        spr::LR => cpu.lr = v,
        spr::CTR => cpu.ctr = v,
        spr::DSISR => cpu.dsisr = v,
        spr::DAR => cpu.dar = v,
        spr::DEC => cpu.dec = v,
        spr::SDR1 => cpu.sdr1 = v,
        spr::SRR0 => cpu.srr0 = v,
        spr::SRR1 => cpu.srr1 = v,
        spr::SPRG0..=spr::SPRG3 => cpu.sprg[(n - spr::SPRG0) as usize] = v,
        spr::EAR => cpu.ear = v,
        spr::TBL_WRITE => cpu.tbl = v,
        spr::TBU_WRITE => cpu.tbu = v,
        spr::IBAT0U..=spr::DBAT3L => bat_set(cpu, n - spr::IBAT0U, 0, v),
        spr::IBAT4U..=spr::DBAT7L => bat_set(cpu, n - spr::IBAT4U, 4, v),
        spr::GQR0..=spr::GQR7 => cpu.gqr[(n - spr::GQR0) as usize] = v,
        spr::HID0 => cpu.hid0 = v,
        spr::HID1 => cpu.hid1 = v,
        spr::HID2 => cpu.hid2 = v,
        spr::HID4 => cpu.hid4 = v,
        spr::WPAR => cpu.wpar = v,
        spr::DMA_U => cpu.dmau = v,
        spr::DMA_L => {
            if v & 2 != 0 {
                return c.unimplemented(
                    "locked-cache DMA (DMA_L[T]); the locked L1 cache is not modelled",
                );
            }
            cpu.dmal = v;
        }
        spr::L2CR => cpu.l2cr = v,
        spr::ICTC => cpu.ictc = v,
        spr::THRM1..=spr::THRM3 => cpu.thrm[(n - spr::THRM1) as usize] = v,
        spr::MMCR0 => cpu.mmcr[0] = v,
        spr::MMCR1 => cpu.mmcr[1] = v,
        spr::IABR => {
            if v & 3 != 0 {
                return c.unimplemented("instruction address breakpoints (IABR) are not modelled");
            }
            cpu.iabr = v;
        }
        spr::DABR => {
            if v & 3 != 0 {
                return c.unimplemented("data address breakpoints (DABR) are not modelled");
            }
            cpu.dabr = v;
        }
        _ => return c.unimplemented(format!("mtspr to unknown or read-only SPR {n}")),
    }
    Ok(())
}
