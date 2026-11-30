//! ARM-state instruction execution (ARMv5TE).

use crate::{psr, Exception, Result, Starlet};
use bn_memory::Bus;

/// Shifts `v` and returns (result, carry out).
pub(crate) fn shift(kind: u32, v: u32, amount: u32, carry: bool, immediate: bool) -> (u32, bool) {
    match kind {
        // LSL
        0 => match amount {
            0 => (v, carry),
            1..=31 => (v << amount, (v >> (32 - amount)) & 1 != 0),
            32 => (0, v & 1 != 0),
            _ => (0, false),
        },
        // LSR (immediate 0 means 32)
        1 => {
            let a = if immediate && amount == 0 { 32 } else { amount };
            match a {
                0 => (v, carry),
                1..=31 => (v >> a, (v >> (a - 1)) & 1 != 0),
                32 => (0, v >> 31 != 0),
                _ => (0, false),
            }
        }
        // ASR (immediate 0 means 32)
        2 => {
            let a = if immediate && amount == 0 { 32 } else { amount };
            match a {
                0 => (v, carry),
                1..=31 => (((v as i32) >> a) as u32, (v >> (a - 1)) & 1 != 0),
                _ => (((v as i32) >> 31) as u32, v >> 31 != 0),
            }
        }
        // ROR (immediate 0 means RRX)
        _ => {
            if immediate && amount == 0 {
                (((carry as u32) << 31) | (v >> 1), v & 1 != 0)
            } else if amount == 0 {
                (v, carry)
            } else if amount & 31 == 0 {
                (v, v >> 31 != 0)
            } else {
                let r = v.rotate_right(amount & 31);
                (r, r >> 31 != 0)
            }
        }
    }
}

/// a + b + c with (result, carry, overflow).
pub(crate) fn add_with_carry(a: u32, b: u32, c: bool) -> (u32, bool, bool) {
    let wide = a as u64 + b as u64 + c as u64;
    let r = wide as u32;
    let v = ((a ^ r) & (b ^ r)) >> 31 != 0;
    (r, wide >> 32 != 0, v)
}

fn sat_add(s: &mut Starlet, a: i32, b: i32) -> u32 {
    match a.checked_add(b) {
        Some(v) => v as u32,
        None => {
            s.cpsr |= psr::Q;
            if b < 0 {
                i32::MIN as u32
            } else {
                i32::MAX as u32
            }
        }
    }
}

fn sat_sub(s: &mut Starlet, a: i32, b: i32) -> u32 {
    match a.checked_sub(b) {
        Some(v) => v as u32,
        None => {
            s.cpsr |= psr::Q;
            if b > 0 {
                i32::MIN as u32
            } else {
                i32::MAX as u32
            }
        }
    }
}

/// Data-processing ALU. Returns `Some(result)` for ops that write Rd.
pub(crate) fn alu(
    s: &mut Starlet,
    op: u32,
    a: u32,
    b: u32,
    shifter_carry: bool,
    set_flags: bool,
) -> Option<u32> {
    let c = s.flag(psr::C);
    let (res, carry, ovf, writes) = match op {
        0x0 => (a & b, shifter_carry, None, true),
        0x1 => (a ^ b, shifter_carry, None, true),
        0x2 => {
            let (r, c2, v) = add_with_carry(a, !b, true);
            (r, c2, Some(v), true)
        }
        0x3 => {
            let (r, c2, v) = add_with_carry(b, !a, true);
            (r, c2, Some(v), true)
        }
        0x4 => {
            let (r, c2, v) = add_with_carry(a, b, false);
            (r, c2, Some(v), true)
        }
        0x5 => {
            let (r, c2, v) = add_with_carry(a, b, c);
            (r, c2, Some(v), true)
        }
        0x6 => {
            let (r, c2, v) = add_with_carry(a, !b, c);
            (r, c2, Some(v), true)
        }
        0x7 => {
            let (r, c2, v) = add_with_carry(b, !a, c);
            (r, c2, Some(v), true)
        }
        0x8 => (a & b, shifter_carry, None, false),
        0x9 => (a ^ b, shifter_carry, None, false),
        0xA => {
            let (r, c2, v) = add_with_carry(a, !b, true);
            (r, c2, Some(v), false)
        }
        0xB => {
            let (r, c2, v) = add_with_carry(a, b, false);
            (r, c2, Some(v), false)
        }
        0xC => (a | b, shifter_carry, None, true),
        0xD => (b, shifter_carry, None, true),
        0xE => (a & !b, shifter_carry, None, true),
        _ => (!b, shifter_carry, None, true),
    };
    if set_flags {
        s.set_nz(res);
        s.set_flag(psr::C, carry);
        if let Some(v) = ovf {
            s.set_flag(psr::V, v);
        }
    }
    writes.then_some(res)
}

pub(crate) fn execute(s: &mut Starlet, bus: &mut dyn Bus, w: u32) -> Result<Option<Exception>> {
    let rn = ((w >> 16) & 15) as usize;
    let rd = ((w >> 12) & 15) as usize;
    let rs = ((w >> 8) & 15) as usize;
    let rm = (w & 15) as usize;

    if w >> 28 == 0xF {
        // Unconditional space.
        if (w >> 25) & 7 == 0b101 {
            // BLX <imm>: always to Thumb; H bit adds a halfword.
            let off = (((w & 0x00FF_FFFF) << 8) as i32 >> 6) as u32 | ((w >> 23) & 2);
            s.r[14] = s.pc.wrapping_add(4);
            s.branch_exchange(s.reg(15).wrapping_add(off) | 1);
            return Ok(None);
        }
        if w & 0x0D70_F000 == 0x0550_F000 {
            return Ok(None); // PLD: cache hint
        }
        return undefined(s);
    }

    match (w >> 25) & 7 {
        0b000 | 0b001 => {
            let imm = (w >> 25) & 1 != 0;
            if !imm {
                if w & 0x0FC0_00F0 == 0x0000_0090 {
                    return multiply(s, w, rn, rd, rs, rm);
                }
                if w & 0x0F80_00F0 == 0x0080_0090 {
                    return multiply_long(s, w, rn, rd, rs, rm);
                }
                if w & 0x0FB0_0FF0 == 0x0100_0090 {
                    // SWP / SWPB
                    let addr = s.reg(rn);
                    if w & (1 << 22) != 0 {
                        let old = s.rd8(bus, addr)?;
                        s.wr8(bus, addr, s.reg(rm))?;
                        s.set_reg(rd, old);
                    } else {
                        let old = s.rd32_rotated(bus, addr)?;
                        s.wr32(bus, addr, s.reg(rm))?;
                        s.set_reg(rd, old);
                    }
                    return Ok(None);
                }
                if w & 0x0E00_0090 == 0x0000_0090 {
                    return halfword_transfer(s, bus, w, rn, rd, rm);
                }
            }
            if w & 0x0190_0000 == 0x0100_0000 {
                return misc(s, w, rn, rd, rs, rm, imm);
            }
            // Data processing.
            let op = (w >> 21) & 15;
            let set = w & (1 << 20) != 0;
            let c = s.flag(psr::C);
            let (b, sc) = if imm {
                let rot = ((w >> 8) & 15) * 2;
                let v = (w & 0xFF).rotate_right(rot);
                (v, if rot == 0 { c } else { v >> 31 != 0 })
            } else if w & (1 << 4) == 0 {
                shift((w >> 5) & 3, s.reg(rm), (w >> 7) & 31, c, true)
            } else {
                // Register-specified shift: PC operands read as PC + 12.
                let val = if rm == 15 {
                    s.reg(15).wrapping_add(4)
                } else {
                    s.reg(rm)
                };
                shift((w >> 5) & 3, val, s.reg(rs) & 0xFF, c, false)
            };
            let a = if !imm && w & (1 << 4) != 0 && rn == 15 {
                s.reg(15).wrapping_add(4)
            } else {
                s.reg(rn)
            };
            if set && rd == 15 {
                // Exception return: compute without flags, CPSR = SPSR.
                if let Some(res) = alu(s, op, a, b, sc, false) {
                    let spsr = match s.spsr() {
                        Some(x) => x,
                        None => {
                            return s.unimpl(
                                "flag-setting write to PC in user/system mode (unpredictable)",
                            )
                        }
                    };
                    s.set_cpsr(spsr)?;
                    let mask = if s.thumb() { !1 } else { !3 };
                    s.branch(res & mask);
                }
                return Ok(None);
            }
            if let Some(res) = alu(s, op, a, b, sc, set) {
                s.set_reg(rd, res);
            }
            Ok(None)
        }
        0b010 | 0b011 => {
            if (w >> 25) & 1 != 0 && w & (1 << 4) != 0 {
                return undefined(s);
            }
            single_transfer(s, bus, w, rn, rd, rm)
        }
        0b100 => block_transfer(s, bus, w, rn),
        0b101 => {
            let off = ((w & 0x00FF_FFFF) << 8) as i32 >> 6;
            if w & (1 << 24) != 0 {
                s.r[14] = s.pc.wrapping_add(4);
            }
            let t = s.reg(15).wrapping_add(off as u32);
            s.branch(t);
            Ok(None)
        }
        0b110 => s.unimpl("coprocessor load/store (LDC/STC)"),
        _ => {
            if w & (1 << 24) != 0 {
                let ret = s.pc.wrapping_add(4);
                s.raise(Exception::Swi, ret);
                return Ok(Some(Exception::Swi));
            }
            if w & (1 << 4) == 0 {
                return s.unimpl("coprocessor data operation (CDP)");
            }
            let cp = (w >> 8) & 15;
            if cp != 15 {
                return s.unimpl(format!("coprocessor p{cp} register transfer"));
            }
            let load = w & (1 << 20) != 0;
            let (op1, crn, crm, op2) = ((w >> 21) & 7, (w >> 16) & 15, w & 15, (w >> 5) & 7);
            if s.mode() == crate::mode::USR {
                return undefined(s);
            }
            let v = s.cp15_access(load, crn, op1, crm, op2, s.reg(rd))?;
            if load {
                if rd == 15 {
                    // MRC to PC sets the flags from the top nibble.
                    s.cpsr = (s.cpsr & 0x0FFF_FFFF) | (v & 0xF000_0000);
                } else {
                    s.r[rd] = v;
                }
            }
            Ok(None)
        }
    }
}

fn undefined(s: &mut Starlet) -> Result<Option<Exception>> {
    let ret = s.pc.wrapping_add(if s.thumb() { 2 } else { 4 });
    s.raise(Exception::Undefined, ret);
    Ok(Some(Exception::Undefined))
}

fn multiply(
    s: &mut Starlet,
    w: u32,
    rn: usize,
    rd: usize,
    rs: usize,
    rm: usize,
) -> Result<Option<Exception>> {
    // MUL/MLA: Rd = bits 19-16, Rn (accumulate) = bits 15-12.
    let (dst, acc) = (rn, rd);
    let mut v = s.reg(rm).wrapping_mul(s.reg(rs));
    if w & (1 << 21) != 0 {
        v = v.wrapping_add(s.reg(acc));
    }
    s.set_reg(dst, v);
    if w & (1 << 20) != 0 {
        s.set_nz(v);
    }
    Ok(None)
}

fn multiply_long(
    s: &mut Starlet,
    w: u32,
    rn: usize,
    rd: usize,
    rs: usize,
    rm: usize,
) -> Result<Option<Exception>> {
    let (hi, lo) = (rn, rd);
    let signed = w & (1 << 22) != 0;
    let prod: u64 = if signed {
        (s.reg(rm) as i32 as i64).wrapping_mul(s.reg(rs) as i32 as i64) as u64
    } else {
        s.reg(rm) as u64 * s.reg(rs) as u64
    };
    let acc = if w & (1 << 21) != 0 {
        ((s.reg(hi) as u64) << 32) | s.reg(lo) as u64
    } else {
        0
    };
    let r = prod.wrapping_add(acc);
    s.set_reg(lo, r as u32);
    s.set_reg(hi, (r >> 32) as u32);
    if w & (1 << 20) != 0 {
        s.set_flag(psr::N, r >> 63 != 0);
        s.set_flag(psr::Z, r == 0);
    }
    Ok(None)
}

fn misc(
    s: &mut Starlet,
    w: u32,
    rn: usize,
    rd: usize,
    rs: usize,
    rm: usize,
    imm: bool,
) -> Result<Option<Exception>> {
    let spsr_sel = w & (1 << 22) != 0;
    if imm {
        if w & 0x0FB0_F000 == 0x0320_F000 {
            let v = (w & 0xFF).rotate_right(((w >> 8) & 15) * 2);
            return msr(s, w, v, spsr_sel);
        }
        return undefined(s);
    }
    if w & 0x0FBF_0FFF == 0x010F_0000 {
        let v = if spsr_sel {
            match s.spsr() {
                Some(v) => v,
                None => return s.unimpl("MRS SPSR in user/system mode (unpredictable)"),
            }
        } else {
            s.cpsr
        };
        s.set_reg(rd, v);
        return Ok(None);
    }
    if w & 0x0FB0_FFF0 == 0x0120_F000 {
        return msr(s, w, s.reg(rm), spsr_sel);
    }
    if w & 0x0FFF_FFF0 == 0x012F_FF10 {
        s.branch_exchange(s.reg(rm));
        return Ok(None);
    }
    if w & 0x0FFF_FFF0 == 0x012F_FF30 {
        let t = s.reg(rm);
        s.r[14] = s.pc.wrapping_add(4);
        s.branch_exchange(t);
        return Ok(None);
    }
    if w & 0x0FFF_FFF0 == 0x012F_FF20 {
        return s.unimpl("BXJ (Jazelle)");
    }
    if w & 0x0FFF_0FF0 == 0x016F_0F10 {
        s.set_reg(rd, s.reg(rm).leading_zeros());
        return Ok(None);
    }
    if w & 0x0FF0_00F0 == 0x0120_0070 {
        return s.unimpl("BKPT (debug)");
    }
    if w & 0x0F90_0FF0 == 0x0100_0050 {
        // QADD, QSUB, QDADD, QDSUB
        let (a, b) = (s.reg(rm) as i32, s.reg(rn) as i32);
        let v = match (w >> 21) & 3 {
            0 => sat_add(s, a, b),
            1 => sat_sub(s, a, b),
            2 => {
                let d = sat_add(s, b, b) as i32;
                sat_add(s, a, d)
            }
            _ => {
                let d = sat_add(s, b, b) as i32;
                sat_sub(s, a, d)
            }
        };
        s.set_reg(rd, v);
        return Ok(None);
    }
    if w & 0x0F90_0090 == 0x0100_0080 {
        // Signed 16-bit multiplies. Rd = 19-16, Rn (acc) = 15-12.
        let x = (w >> 5) & 1 != 0;
        let y = (w >> 6) & 1 != 0;
        let half = |v: u32, top: bool| {
            if top {
                (v >> 16) as i16 as i32
            } else {
                v as i16 as i32
            }
        };
        let (dst, acc) = (rn, rd);
        match (w >> 21) & 3 {
            0 => {
                // SMLA<x><y>
                let p = half(s.reg(rm), x) * half(s.reg(rs), y);
                let v = sat_flag_add(s, p, s.reg(acc) as i32);
                s.set_reg(dst, v);
            }
            1 => {
                let p = ((s.reg(rm) as i32 as i64 * half(s.reg(rs), y) as i64) >> 16) as i32;
                if !x {
                    // SMLAW<y>
                    let v = sat_flag_add(s, p, s.reg(acc) as i32);
                    s.set_reg(dst, v);
                } else {
                    // SMULW<y>
                    s.set_reg(dst, p as u32);
                }
            }
            2 => {
                // SMLAL<x><y>: RdHi = 19-16, RdLo = 15-12
                let p = (half(s.reg(rm), x) * half(s.reg(rs), y)) as i64;
                let a = ((s.reg(dst) as u64) << 32 | s.reg(acc) as u64) as i64;
                let r = a.wrapping_add(p) as u64;
                s.set_reg(acc, r as u32);
                s.set_reg(dst, (r >> 32) as u32);
            }
            _ => {
                // SMUL<x><y>
                let p = half(s.reg(rm), x) * half(s.reg(rs), y);
                s.set_reg(dst, p as u32);
            }
        }
        return Ok(None);
    }
    undefined(s)
}

/// Addition that sets Q on signed overflow but wraps (SMLA semantics).
fn sat_flag_add(s: &mut Starlet, a: i32, b: i32) -> u32 {
    let (r, o) = a.overflowing_add(b);
    if o {
        s.cpsr |= psr::Q;
    }
    r as u32
}

fn msr(s: &mut Starlet, w: u32, v: u32, spsr: bool) -> Result<Option<Exception>> {
    let mut mask = 0u32;
    for (bit, m) in [
        (16, 0x0000_00FFu32),
        (17, 0x0000_FF00),
        (18, 0x00FF_0000),
        (19, 0xFF00_0000),
    ] {
        if w & (1 << bit) != 0 {
            mask |= m;
        }
    }
    if spsr {
        match s.spsr() {
            Some(old) => s.set_spsr((old & !mask) | (v & mask)),
            None => return s.unimpl("MSR SPSR in user/system mode (unpredictable)"),
        }
    } else {
        if s.mode() == crate::mode::USR {
            mask &= 0xFF00_0000; // user mode may only change flags
        }
        // The T bit cannot be changed by MSR.
        let new = (s.cpsr & !mask) | (v & mask & !psr::T);
        s.set_cpsr(new | (s.cpsr & psr::T))?;
    }
    Ok(None)
}

fn single_transfer(
    s: &mut Starlet,
    bus: &mut dyn Bus,
    w: u32,
    rn: usize,
    rd: usize,
    rm: usize,
) -> Result<Option<Exception>> {
    let reg_off = (w >> 25) & 1 != 0;
    let pre = w & (1 << 24) != 0;
    let up = w & (1 << 23) != 0;
    let byte = w & (1 << 22) != 0;
    let wb = w & (1 << 21) != 0;
    let load = w & (1 << 20) != 0;
    let offset = if reg_off {
        shift((w >> 5) & 3, s.reg(rm), (w >> 7) & 31, s.flag(psr::C), true).0
    } else {
        w & 0xFFF
    };
    let base = s.reg(rn);
    let moved = if up {
        base.wrapping_add(offset)
    } else {
        base.wrapping_sub(offset)
    };
    let addr = if pre { moved } else { base };
    if load {
        let v = if byte {
            s.rd8(bus, addr)?
        } else {
            s.rd32_rotated(bus, addr)?
        };
        if !pre || wb {
            s.set_reg(rn, moved);
        }
        if rd == 15 {
            s.branch_exchange(v); // ARMv5: LDR to PC interworks
        } else {
            s.r[rd] = v;
        }
    } else {
        // STR of PC stores PC + 12 on the ARM9.
        let v = if rd == 15 {
            s.reg(15).wrapping_add(4)
        } else {
            s.reg(rd)
        };
        if byte {
            s.wr8(bus, addr, v)?;
        } else {
            s.wr32(bus, addr, v)?;
        }
        if !pre || wb {
            s.set_reg(rn, moved);
        }
    }
    Ok(None)
}

fn halfword_transfer(
    s: &mut Starlet,
    bus: &mut dyn Bus,
    w: u32,
    rn: usize,
    rd: usize,
    rm: usize,
) -> Result<Option<Exception>> {
    let pre = w & (1 << 24) != 0;
    let up = w & (1 << 23) != 0;
    let imm = w & (1 << 22) != 0;
    let wb = w & (1 << 21) != 0;
    let load = w & (1 << 20) != 0;
    let sh = (w >> 5) & 3;
    let offset = if imm {
        ((w >> 4) & 0xF0) | (w & 0xF)
    } else {
        s.reg(rm)
    };
    let base = s.reg(rn);
    let moved = if up {
        base.wrapping_add(offset)
    } else {
        base.wrapping_sub(offset)
    };
    let addr = if pre { moved } else { base };
    let writeback = !pre || wb;
    match (load, sh) {
        (true, 1) => {
            let v = s.rd16(bus, addr)?;
            if writeback {
                s.set_reg(rn, moved);
            }
            s.set_reg(rd, v);
        }
        (true, 2) => {
            let v = s.rd8(bus, addr)? as u8 as i8 as i32 as u32;
            if writeback {
                s.set_reg(rn, moved);
            }
            s.set_reg(rd, v);
        }
        (true, 3) => {
            let v = s.rd16(bus, addr)? as u16 as i16 as i32 as u32;
            if writeback {
                s.set_reg(rn, moved);
            }
            s.set_reg(rd, v);
        }
        (false, 1) => {
            s.wr16(bus, addr, s.reg(rd))?;
            if writeback {
                s.set_reg(rn, moved);
            }
        }
        (false, 2) | (false, 3) => {
            // LDRD (sh=2) / STRD (sh=3): Rd must be even.
            if rd & 1 != 0 {
                return undefined(s);
            }
            if sh == 2 {
                let lo = s.rd32_aligned(bus, addr)?;
                let hi = s.rd32_aligned(bus, addr.wrapping_add(4))?;
                if writeback {
                    s.set_reg(rn, moved);
                }
                s.set_reg(rd, lo);
                s.set_reg(rd + 1, hi);
            } else {
                s.wr32(bus, addr, s.reg(rd))?;
                s.wr32(bus, addr.wrapping_add(4), s.reg(rd + 1))?;
                if writeback {
                    s.set_reg(rn, moved);
                }
            }
        }
        _ => return undefined(s),
    }
    Ok(None)
}

fn block_transfer(
    s: &mut Starlet,
    bus: &mut dyn Bus,
    w: u32,
    rn: usize,
) -> Result<Option<Exception>> {
    let pre = w & (1 << 24) != 0;
    let up = w & (1 << 23) != 0;
    let s_bit = w & (1 << 22) != 0;
    let wb = w & (1 << 21) != 0;
    let load = w & (1 << 20) != 0;
    let list = w & 0xFFFF;
    let count = list.count_ones();
    let base = s.reg(rn);
    // Lowest register at the lowest address.
    let (start, new_base) = if up {
        (
            if pre { base.wrapping_add(4) } else { base },
            base.wrapping_add(4 * count),
        )
    } else {
        let low = base.wrapping_sub(4 * count);
        (if pre { low } else { low.wrapping_add(4) }, low)
    };
    if count == 0 {
        return s.unimpl("LDM/STM with an empty register list (unpredictable)");
    }
    let user_bank = s_bit && !(load && list & (1 << 15) != 0);
    let mut addr = start;
    if load {
        let mut vals = Vec::with_capacity(count as usize);
        for i in 0..16 {
            if list & (1 << i) != 0 {
                vals.push((i, s.rd32_aligned(bus, addr)?));
                addr = addr.wrapping_add(4);
            }
        }
        if wb && list & (1 << rn) == 0 {
            s.set_reg(rn, new_base);
        }
        for (i, v) in vals {
            if i == 15 {
                if s_bit {
                    let spsr = match s.spsr() {
                        Some(x) => x,
                        None => {
                            return s.unimpl("LDM ^ with PC in user/system mode (unpredictable)")
                        }
                    };
                    s.set_cpsr(spsr)?;
                    let mask = if s.thumb() { !1 } else { !3 };
                    s.branch(v & mask);
                } else {
                    s.branch_exchange(v);
                }
            } else if user_bank {
                s.set_user_reg(i, v);
            } else {
                s.r[i] = v;
            }
        }
    } else {
        for i in 0..16 {
            if list & (1 << i) != 0 {
                let v = if i == 15 {
                    s.reg(15).wrapping_add(4)
                } else if user_bank {
                    s.user_reg(i)
                } else {
                    s.r[i]
                };
                s.wr32(bus, addr, v)?;
                addr = addr.wrapping_add(4);
            }
        }
        if wb {
            s.set_reg(rn, new_base);
        }
    }
    Ok(None)
}
