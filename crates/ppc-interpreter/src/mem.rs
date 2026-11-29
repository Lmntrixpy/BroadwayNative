//! Load/store, floating-point load/store, quantized load/store and cache
//! management instructions.

use crate::exec::HID2_LCE;
use crate::fp::{f32_bits_to_f64, f64_to_f32_bits_store};
use crate::mmu::{self, Access};
use crate::{Ctx, Exception, ExecError, ExecResult, Flow, Trap};
use bn_ppc_decoder::{Instruction, Opcode};
use bn_ppc_registers::cr;

impl Ctx<'_> {
    pub fn translate(&self, ea: u32, access: Access) -> ExecResult<u32> {
        mmu::translate(self.cpu, ea, access).map_err(|e| mmu::to_trap(e, self.pc, self.word, ea))
    }
    fn bus_err(&self, error: bn_memory::BusError) -> Trap {
        Trap::Error(ExecError::Bus { pc: self.pc, error })
    }
    pub fn load8(&mut self, ea: u32) -> ExecResult<u32> {
        let p = self.translate(ea, Access::Read)?;
        self.bus
            .read_u8(p)
            .map(u32::from)
            .map_err(|e| self.bus_err(e))
    }
    pub fn load16(&mut self, ea: u32) -> ExecResult<u32> {
        let p = self.translate(ea, Access::Read)?;
        self.bus
            .read_u16(p)
            .map(u32::from)
            .map_err(|e| self.bus_err(e))
    }
    pub fn load32(&mut self, ea: u32) -> ExecResult<u32> {
        let p = self.translate(ea, Access::Read)?;
        self.bus.read_u32(p).map_err(|e| self.bus_err(e))
    }
    pub fn load64(&mut self, ea: u32) -> ExecResult<u64> {
        let p = self.translate(ea, Access::Read)?;
        self.bus.read_u64(p).map_err(|e| self.bus_err(e))
    }
    pub fn store8(&mut self, ea: u32, v: u32) -> ExecResult<()> {
        let p = self.translate(ea, Access::Write)?;
        self.bus.write_u8(p, v as u8).map_err(|e| self.bus_err(e))
    }
    pub fn store16(&mut self, ea: u32, v: u32) -> ExecResult<()> {
        let p = self.translate(ea, Access::Write)?;
        self.bus.write_u16(p, v as u16).map_err(|e| self.bus_err(e))
    }
    pub fn store32(&mut self, ea: u32, v: u32) -> ExecResult<()> {
        let p = self.translate(ea, Access::Write)?;
        self.bus.write_u32(p, v).map_err(|e| self.bus_err(e))
    }
    pub fn store64(&mut self, ea: u32, v: u64) -> ExecResult<()> {
        let p = self.translate(ea, Access::Write)?;
        self.bus.write_u64(p, v).map_err(|e| self.bus_err(e))
    }
}

/// DSISR value for an alignment exception, derived from the instruction
/// encoding as specified for the 750.
fn alignment_dsisr(i: Instruction) -> u32 {
    let w = i.0;
    let regs = ((i.rd() as u32) << 5) | i.ra() as u32;
    if i.opcd() == 31 {
        (((w >> 1) & 3) << 15) | (((w >> 6) & 1) << 14) | (((w >> 7) & 0xF) << 10) | regs
    } else {
        (((w >> 26) & 1) << 14) | (((w >> 27) & 0xF) << 10) | regs
    }
}

fn alignment(i: Instruction, ea: u32) -> Trap {
    Trap::Exception(Exception::Alignment {
        dar: ea,
        dsisr: alignment_dsisr(i),
    })
}

/// Quantization type of a GQR field.
fn quant_type(c: &Ctx, t: u32) -> ExecResult<u32> {
    match t {
        0 | 4..=7 => Ok(t),
        _ => c.unimplemented(format!("reserved GQR quantization type {t}")),
    }
}

/// 2^-scale for the 6-bit signed GQR scale field (dequantization factor).
fn dequant_factor(scale: u32) -> f64 {
    let s = ((scale << 26) as i32) >> 26; // sign-extend 6 bits
    2f64.powi(-s)
}

fn quant_size(t: u32) -> u32 {
    match t {
        0 => 4,
        4 | 6 => 1,
        _ => 2,
    }
}

fn dequantize(t: u32, raw: u32, scale: u32) -> f64 {
    let f = dequant_factor(scale);
    match t {
        0 => f32_bits_to_f64(raw),
        4 => raw as u8 as f64 * f,
        5 => raw as u16 as f64 * f,
        6 => raw as u8 as i8 as f64 * f,
        _ => raw as u16 as i16 as f64 * f,
    }
}

/// Quantizes with clamping and truncation toward zero.
fn quantize(t: u32, v: f64, scale: u32) -> u32 {
    if t == 0 {
        return f64_to_f32_bits_store(v.to_bits());
    }
    // Scaling is computed in single precision like the hardware's datapath.
    let scaled = (v as f32) * (1.0 / dequant_factor(scale)) as f32;
    let (lo, hi) = match t {
        4 => (0.0, 255.0),
        5 => (0.0, 65535.0),
        6 => (-128.0, 127.0),
        _ => (-32768.0, 32767.0),
    };
    let clamped = if scaled.is_nan() {
        0.0
    } else {
        scaled.clamp(lo, hi)
    };
    match t {
        4 | 5 => clamped as u32,
        _ => clamped as i32 as u32,
    }
}

pub(crate) fn execute(c: &mut Ctx, op: Opcode, i: Instruction) -> ExecResult {
    use Opcode::*;
    let d_ea = |c: &Ctx| c.ra0(i).wrapping_add(i.simm() as u32);
    let du_ea = |c: &Ctx| c.r(i.ra()).wrapping_add(i.simm() as u32);
    let x_ea = |c: &Ctx| c.ra0(i).wrapping_add(c.r(i.rb()));
    let xu_ea = |c: &Ctx| c.r(i.ra()).wrapping_add(c.r(i.rb()));

    // (ea, update rA afterwards)
    let (ea, update) = match op {
        Lbz | Lhz | Lha | Lwz | Stb | Sth | Stw | Lfs | Lfd | Stfs | Stfd | Lmw | Stmw => {
            (d_ea(c), false)
        }
        Lbzu | Lhzu | Lhau | Lwzu | Stbu | Sthu | Stwu | Lfsu | Lfdu | Stfsu | Stfdu => {
            (du_ea(c), true)
        }
        Lbzx | Lhzx | Lhax | Lwzx | Stbx | Sthx | Stwx | Lhbrx | Lwbrx | Sthbrx | Stwbrx | Lfsx
        | Lfdx | Stfsx | Stfdx | Stfiwx | Lwarx | Stwcx | Lswx | Stswx | Dcbf | Dcbi | Dcbst
        | Dcbt | Dcbtst | Dcbz | DcbzL | Icbi | PsqLx | PsqStx | Eciwx | Ecowx => (x_ea(c), false),
        Lbzux | Lhzux | Lhaux | Lwzux | Stbux | Sthux | Stwux | Lfsux | Lfdux | Stfsux | Stfdux
        | PsqLux | PsqStux => (xu_ea(c), true),
        PsqL | PsqSt => (c.ra0(i).wrapping_add(i.psq_d() as u32), false),
        PsqLu | PsqStu => (c.r(i.ra()).wrapping_add(i.psq_d() as u32), true),
        Lswi | Stswi => (c.ra0(i), false),
        _ => {
            return c.unimplemented(format!(
                "{} not handled by the load/store unit (internal dispatch error)",
                op.mnemonic()
            ))
        }
    };

    match op {
        // ---------------- integer loads ----------------
        Lbz | Lbzu | Lbzx | Lbzux => {
            let v = c.load8(ea)?;
            c.set_r(i.rd(), v);
        }
        Lhz | Lhzu | Lhzx | Lhzux => {
            let v = c.load16(ea)?;
            c.set_r(i.rd(), v);
        }
        Lha | Lhau | Lhax | Lhaux => {
            let v = c.load16(ea)? as u16 as i16 as i32 as u32;
            c.set_r(i.rd(), v);
        }
        Lwz | Lwzu | Lwzx | Lwzux => {
            let v = c.load32(ea)?;
            c.set_r(i.rd(), v);
        }
        Lhbrx => {
            let v = (c.load16(ea)? as u16).swap_bytes() as u32;
            c.set_r(i.rd(), v);
        }
        Lwbrx => {
            let v = c.load32(ea)?.swap_bytes();
            c.set_r(i.rd(), v);
        }
        // ---------------- integer stores ----------------
        Stb | Stbu | Stbx | Stbux => c.store8(ea, c.r(i.rs()))?,
        Sth | Sthu | Sthx | Sthux => c.store16(ea, c.r(i.rs()))?,
        Stw | Stwu | Stwx | Stwux => c.store32(ea, c.r(i.rs()))?,
        Sthbrx => c.store16(ea, (c.r(i.rs()) as u16).swap_bytes() as u32)?,
        Stwbrx => c.store32(ea, c.r(i.rs()).swap_bytes())?,
        // ---------------- multiple / string ----------------
        Lmw => {
            if ea & 3 != 0 {
                return Err(alignment(i, ea));
            }
            // Read everything first so a fault leaves registers untouched.
            let mut vals = Vec::with_capacity(32 - i.rd());
            for (k, _) in (i.rd()..32).enumerate() {
                vals.push(c.load32(ea.wrapping_add(4 * k as u32))?);
            }
            for (k, r) in (i.rd()..32).enumerate() {
                c.set_r(r, vals[k]);
            }
        }
        Stmw => {
            if ea & 3 != 0 {
                return Err(alignment(i, ea));
            }
            for (k, r) in (i.rs()..32).enumerate() {
                c.store32(ea.wrapping_add(4 * k as u32), c.r(r))?;
            }
        }
        Lswi | Lswx => {
            let n = if op == Lswi {
                if i.rb() == 0 {
                    32
                } else {
                    i.rb() as u32
                }
            } else {
                c.cpu.xer & 0x7F
            };
            let mut bytes = Vec::with_capacity(n as usize);
            for k in 0..n {
                bytes.push(c.load8(ea.wrapping_add(k))?);
            }
            let mut r = i.rd();
            for chunk in bytes.chunks(4) {
                let mut v = 0u32;
                for (k, b) in chunk.iter().enumerate() {
                    v |= b << (24 - 8 * k);
                }
                c.set_r(r, v);
                r = (r + 1) % 32;
            }
        }
        Stswi | Stswx => {
            let n = if op == Stswi {
                if i.rb() == 0 {
                    32
                } else {
                    i.rb() as u32
                }
            } else {
                c.cpu.xer & 0x7F
            };
            for k in 0..n {
                let r = (i.rs() + (k / 4) as usize) % 32;
                let b = c.r(r) >> (24 - 8 * (k % 4));
                c.store8(ea.wrapping_add(k), b)?;
            }
        }
        // ---------------- reservations ----------------
        Lwarx => {
            if ea & 3 != 0 {
                return Err(alignment(i, ea));
            }
            let v = c.load32(ea)?;
            c.set_r(i.rd(), v);
            c.cpu.reserve = 1;
            c.cpu.reserve_addr = ea;
        }
        Stwcx => {
            if ea & 3 != 0 {
                return Err(alignment(i, ea));
            }
            let so = if c.cpu.xer_so() { cr::SO } else { 0 };
            if c.cpu.reserve != 0 {
                c.store32(ea, c.r(i.rs()))?;
                c.cpu.reserve = 0;
                c.cpu.set_cr_field(0, cr::EQ | so);
            } else {
                c.cpu.set_cr_field(0, so);
            }
        }
        Eciwx | Ecowx => {
            return c.unimplemented("external control (eciwx/ecowx, EAR) is not modelled")
        }
        // ---------------- floating point ----------------
        Lfs | Lfsu | Lfsx | Lfsux => {
            let v = f32_bits_to_f64(c.load32(ea)?);
            c.cpu.fpr[i.rd()] = [v, v];
        }
        Lfd | Lfdu | Lfdx | Lfdux => {
            let v = f64::from_bits(c.load64(ea)?);
            c.cpu.fpr[i.rd()][0] = v;
        }
        Stfs | Stfsu | Stfsx | Stfsux => {
            let bits = f64_to_f32_bits_store(c.cpu.fpr[i.rs()][0].to_bits());
            c.store32(ea, bits)?;
        }
        Stfd | Stfdu | Stfdx | Stfdux => c.store64(ea, c.cpu.fpr[i.rs()][0].to_bits())?,
        Stfiwx => c.store32(ea, c.cpu.fpr[i.rs()][0].to_bits() as u32)?,
        // ---------------- quantized ----------------
        PsqL | PsqLu | PsqLx | PsqLux => {
            let (w, q) = if matches!(op, PsqL | PsqLu) {
                (i.psq_w(), i.psq_i())
            } else {
                (i.psqx_w(), i.psqx_i())
            };
            let gqr = c.cpu.gqr[q];
            let t = quant_type(c, (gqr >> 16) & 7)?;
            let scale = (gqr >> 24) & 0x3F;
            let size = quant_size(t);
            let read = |c: &mut Ctx, a: u32| match size {
                1 => c.load8(a),
                2 => c.load16(a),
                _ => c.load32(a),
            };
            let p0 = dequantize(t, read(c, ea)?, scale);
            let p1 = if w {
                1.0
            } else {
                dequantize(t, read(c, ea.wrapping_add(size))?, scale)
            };
            c.cpu.fpr[i.rd()] = [p0, p1];
        }
        PsqSt | PsqStu | PsqStx | PsqStux => {
            let (w, q) = if matches!(op, PsqSt | PsqStu) {
                (i.psq_w(), i.psq_i())
            } else {
                (i.psqx_w(), i.psqx_i())
            };
            let gqr = c.cpu.gqr[q];
            let t = quant_type(c, gqr & 7)?;
            let scale = (gqr >> 8) & 0x3F;
            let size = quant_size(t);
            let [p0, p1] = c.cpu.fpr[i.rs()];
            let write = |c: &mut Ctx, a: u32, v: u32| match size {
                1 => c.store8(a, v),
                2 => c.store16(a, v),
                _ => c.store32(a, v),
            };
            write(c, ea, quantize(t, p0, scale))?;
            if !w {
                write(c, ea.wrapping_add(size), quantize(t, p1, scale))?;
            }
        }
        // ---------------- cache management ----------------
        Dcbz => {
            let block = ea & !31;
            // Translate once up front so a fault happens before any write.
            c.translate(block, Access::Write)?;
            for k in 0..8 {
                c.store32(block + 4 * k, 0)?;
            }
        }
        DcbzL => {
            if c.cpu.hid2 & HID2_LCE == 0 {
                return Err(Trap::Exception(Exception::Program {
                    reason: crate::exception::PROGRAM_ILLEGAL,
                }));
            }
            return c.unimplemented("dcbz_l: the locked L1 data cache is not modelled");
        }
        Dcbi => c.privileged()?,
        // No data cache is modelled: memory is always coherent, so flush,
        // store and touch hints have no architecturally visible effect.
        Dcbf | Dcbst | Dcbt | Dcbtst => {}
        Icbi => {
            let p = c.translate(ea, Access::Read)?;
            c.bus.invalidate_icache(p & !31);
        }
        _ => unreachable!("filtered by the EA match above"),
    }
    if update {
        c.set_r(i.ra(), ea);
    }
    Ok(Flow::Next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantization_round_trip() {
        // s16 with scale 8: value * 256
        assert_eq!(quantize(7, 1.5, 8), 384);
        assert_eq!(dequantize(7, 384, 8), 1.5);
        // u8 clamps
        assert_eq!(quantize(4, 300.0, 0), 255);
        assert_eq!(quantize(4, -3.0, 0), 0);
        // s8 negative, truncation toward zero
        assert_eq!(quantize(6, -1.75, 0) as u8 as i8, -1);
        // negative scale (-1 encoded as 0x3F): dequant multiplies by 2
        assert_eq!(dequantize(5, 3, 0x3F), 6.0);
    }

    #[test]
    fn alignment_dsisr_matches_encoding() {
        // lwarx r5, r3, r4: X-form, xo 20
        let w = (31 << 26) | (5 << 21) | (3 << 16) | (4 << 11) | (20 << 1);
        let d = alignment_dsisr(Instruction(w));
        assert_eq!(d & 0x3FF, (5 << 5) | 3);
    }
}
