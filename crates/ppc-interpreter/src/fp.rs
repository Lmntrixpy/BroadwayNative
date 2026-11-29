//! Floating-point and paired-single arithmetic.
//!
//! Implemented: arithmetic with round-to-nearest, PowerPC NaN propagation,
//! single-precision rounding, the 750's 25-bit `frC` truncation for single
//! multiplies, FPRF/FPCC and CR1 updates, conversions, moves, compares,
//! FPSCR moves, and all paired-single arithmetic/merge/compare forms.
//!
//! Not implemented (these return errors instead of guessing):
//! * rounding modes other than round-to-nearest for arithmetic,
//! * FP-enabled exception traps (MSR[FE0]/MSR[FE1] with enabled FPSCR bits),
//! * hardware estimate tables (`fres`, `frsqrte`, `ps_res`, `ps_rsqrte`).
//!
//! FPSCR exception *status* bits (FX, VX*, OX, UX, ZX, XX, FR, FI) are not
//! computed yet; only FPRF is. This is documented in `docs/PPC.md`.

use crate::{Ctx, ExecResult, Flow};
use bn_ppc_decoder::{Instruction, Opcode};
use bn_ppc_registers::msr;

const DEFAULT_QNAN: u64 = 0x7FF8_0000_0000_0000;
const QUIET_BIT: u64 = 1 << 51;

/// Single → double conversion as done by `lfs` (bit-exact, SNaN preserved).
pub fn f32_bits_to_f64(x: u32) -> f64 {
    let f = f32::from_bits(x);
    if f.is_nan() {
        let sign = ((x >> 31) as u64) << 63;
        let frac = ((x & 0x007F_FFFF) as u64) << 29;
        f64::from_bits(sign | (0x7FF << 52) | frac)
    } else {
        f as f64
    }
}

/// Double → single conversion as done by `stfs` (bit selection, no
/// rounding; denormalizes when required). Values below the single denormal
/// range are architecturally undefined; BroadwayNative stores signed zero.
pub fn f64_to_f32_bits_store(d: u64) -> u32 {
    let exp = ((d >> 52) & 0x7FF) as i32;
    let sign = ((d >> 63) as u32) << 31;
    if exp > 896 || d & 0x7FFF_FFFF_FFFF_FFFF == 0 {
        // No denormalization required (normal, zero, infinity, NaN).
        return (((d >> 32) as u32) & 0xC000_0000) | (((d >> 29) as u32) & 0x3FFF_FFFF);
    }
    if exp >= 874 {
        let mut frac = (1u64 << 52) | (d & 0x000F_FFFF_FFFF_FFFF);
        let mut e = exp - 1023;
        while e < -126 {
            frac >>= 1;
            e += 1;
        }
        return sign | ((frac >> 29) as u32 & 0x007F_FFFF);
    }
    sign
}

fn quiet(x: f64) -> f64 {
    f64::from_bits(x.to_bits() | QUIET_BIT)
}

/// PowerPC NaN propagation: the first NaN operand (in architectural order),
/// quieted; otherwise if the computation produced a NaN, the default QNaN.
fn propagate(ops: &[f64], result: f64) -> f64 {
    for &o in ops {
        if o.is_nan() {
            return quiet(o);
        }
    }
    if result.is_nan() {
        f64::from_bits(DEFAULT_QNAN)
    } else {
        result
    }
}

/// Rounds to single precision (round to nearest even), keeping NaN payloads.
fn round_single(x: f64) -> f64 {
    if x.is_nan() {
        let b = x.to_bits();
        // Keep the upper 23 fraction bits, like the single-precision format.
        f64::from_bits(b & 0xFFFF_FFFF_E000_0000)
    } else {
        x as f32 as f64
    }
}

/// The 750 multiplies single-precision operands with a 25-bit (rounded) frC
/// mantissa. Rounds the 52-bit fraction to 24 bits (round half up).
fn force_25bit(x: f64) -> f64 {
    if !x.is_finite() {
        return x;
    }
    let b = x.to_bits();
    let rounded = (b & 0xFFFF_FFFF_F800_0000).wrapping_add(b & 0x0800_0000);
    f64::from_bits(rounded)
}

/// FPRF class code for a result.
fn fprf_class(x: f64, single: bool) -> u32 {
    let neg = x.is_sign_negative();
    if x.is_nan() {
        return 0x11;
    }
    if x.is_infinite() {
        return if neg { 0x09 } else { 0x05 };
    }
    if x == 0.0 {
        return if neg { 0x12 } else { 0x02 };
    }
    let denormal = if single {
        (x.abs() as f32) < f32::MIN_POSITIVE
    } else {
        x.abs() < f64::MIN_POSITIVE
    };
    match (neg, denormal) {
        (true, true) => 0x18,
        (true, false) => 0x08,
        (false, true) => 0x14,
        (false, false) => 0x04,
    }
}

impl Ctx<'_> {
    fn set_fprf(&mut self, x: f64, single: bool) {
        self.cpu.fpscr = (self.cpu.fpscr & !(0x1F << 12)) | (fprf_class(x, single) << 12);
    }
    /// CR1 <- FPSCR[FX, FEX, VX, OX].
    fn record_cr1(&mut self) {
        self.cpu.set_cr_field(1, self.cpu.fpscr >> 28);
    }
    fn check_fp_env(&self) -> ExecResult<()> {
        if self.cpu.fpscr & 3 != 0 {
            return self.unimplemented(format!(
                "FPSCR[RN]={} (only round-to-nearest is implemented for arithmetic)",
                self.cpu.fpscr & 3
            ));
        }
        if self.cpu.msr & (msr::FE0 | msr::FE1) != 0 && self.cpu.fpscr & 0xF8 != 0 {
            return self.unimplemented("floating-point enabled exception traps");
        }
        Ok(())
    }
}

/// Compare two values, returning the 4-bit FPCC (FL FG FE FU).
fn fcmp(a: f64, b: f64) -> u32 {
    if a.is_nan() || b.is_nan() {
        0b0001
    } else if a < b {
        0b1000
    } else if a > b {
        0b0100
    } else {
        0b0010
    }
}

/// Convert to integer for fctiw/fctiwz with saturation.
fn to_int(x: f64, rn: u32) -> u32 {
    if x.is_nan() {
        return 0x8000_0000;
    }
    let r = match rn {
        0 => {
            let f = x.floor();
            let diff = x - f;
            if diff > 0.5 || (diff == 0.5 && (f as i64) % 2 != 0) {
                f + 1.0
            } else {
                f
            }
        }
        1 => x.trunc(),
        2 => x.ceil(),
        _ => x.floor(),
    };
    if r > i32::MAX as f64 {
        0x7FFF_FFFF
    } else if r < i32::MIN as f64 {
        0x8000_0000
    } else {
        r as i32 as u32
    }
}

fn madd(a: f64, c: f64, b: f64, negate_b: bool, negate_result: bool) -> f64 {
    let bb = if negate_b { -b } else { b };
    let r = propagate(&[a, b, c], a.mul_add(c, bb));
    if negate_result && !r.is_nan() {
        -r
    } else {
        r
    }
}

pub(crate) fn execute(c: &mut Ctx, op: Opcode, i: Instruction) -> ExecResult {
    use Opcode::*;
    let (d, a, b, cc) = (i.rd(), i.ra(), i.rb(), i.rc_reg());
    let fa = c.cpu.fpr[a];
    let fb = c.cpu.fpr[b];
    let fc = c.cpu.fpr[cc];

    match op {
        // ---------------- double-precision arithmetic (ps0 only) ----------------
        Fadd | Fsub | Fmul | Fdiv | Fmadd | Fmsub | Fnmadd | Fnmsub => {
            c.check_fp_env()?;
            let (x, y, z) = (fa[0], fb[0], fc[0]);
            let r = match op {
                Fadd => propagate(&[x, y], x + y),
                Fsub => propagate(&[x, y], x - y),
                Fmul => propagate(&[x, z], x * z),
                Fdiv => propagate(&[x, y], x / y),
                Fmadd => madd(x, z, y, false, false),
                Fmsub => madd(x, z, y, true, false),
                Fnmadd => madd(x, z, y, false, true),
                _ => madd(x, z, y, true, true),
            };
            c.cpu.fpr[d][0] = r;
            c.set_fprf(r, false);
        }
        // ---------------- single-precision arithmetic (ps0 = ps1 = result) ----------------
        Fadds | Fsubs | Fmuls | Fdivs | Fmadds | Fmsubs | Fnmadds | Fnmsubs => {
            c.check_fp_env()?;
            let (x, y, z) = (fa[0], fb[0], force_25bit(fc[0]));
            let r = match op {
                Fadds => propagate(&[x, y], x + y),
                Fsubs => propagate(&[x, y], x - y),
                Fmuls => propagate(&[x, z], x * z),
                Fdivs => propagate(&[x, y], x / y),
                Fmadds => madd(x, z, y, false, false),
                Fmsubs => madd(x, z, y, true, false),
                Fnmadds => madd(x, z, y, false, true),
                _ => madd(x, z, y, true, true),
            };
            let r = round_single(r);
            c.cpu.fpr[d] = [r, r];
            c.set_fprf(r, true);
        }
        Fres | Frsqrte | PsRes | PsRsqrte => {
            return c.unimplemented("hardware reciprocal estimate tables are not implemented yet")
        }
        Fsel => {
            let r = if !fa[0].is_nan() && fa[0] >= 0.0 {
                fc[0]
            } else {
                fb[0]
            };
            c.cpu.fpr[d][0] = r;
        }
        Frsp => {
            c.check_fp_env()?;
            let r = round_single(propagate(&[fb[0]], fb[0]));
            c.cpu.fpr[d] = [r, r];
            c.set_fprf(r, true);
        }
        Fctiw | Fctiwz => {
            let rn = if op == Fctiwz { 1 } else { c.cpu.fpscr & 3 };
            let v = to_int(fb[0], rn);
            c.cpu.fpr[d][0] = f64::from_bits(0xFFF8_0000_0000_0000 | v as u64);
        }
        Fmr => c.cpu.fpr[d][0] = fb[0],
        Fneg => c.cpu.fpr[d][0] = f64::from_bits(fb[0].to_bits() ^ (1 << 63)),
        Fabs => c.cpu.fpr[d][0] = f64::from_bits(fb[0].to_bits() & !(1 << 63)),
        Fnabs => c.cpu.fpr[d][0] = f64::from_bits(fb[0].to_bits() | (1 << 63)),
        Fcmpu | Fcmpo => {
            let fpcc = fcmp(fa[0], fb[0]);
            c.cpu.set_cr_field(i.crfd(), fpcc);
            c.cpu.fpscr = (c.cpu.fpscr & !(0xF << 12)) | (fpcc << 12);
        }
        Mffs => c.cpu.fpr[d][0] = f64::from_bits(0xFFF8_0000_0000_0000 | c.cpu.fpscr as u64),
        Mtfsf => {
            let fm = i.fm();
            let mut mask = 0u32;
            for f in 0..8 {
                if fm & (0x80 >> f) != 0 {
                    mask |= 0xF << (28 - 4 * f);
                }
            }
            c.cpu.fpscr = (c.cpu.fpscr & !mask) | (fb[0].to_bits() as u32 & mask);
        }
        Mtfsfi => {
            let s = 28 - 4 * i.crfd();
            c.cpu.fpscr = (c.cpu.fpscr & !(0xF << s)) | (i.fpscr_imm() << s);
        }
        Mtfsb0 => c.cpu.fpscr &= !(0x8000_0000 >> d),
        Mtfsb1 => c.cpu.fpscr |= 0x8000_0000 >> d,
        Mcrfs => {
            let s = 28 - 4 * i.crfs();
            let f = (c.cpu.fpscr >> s) & 0xF;
            c.cpu.set_cr_field(i.crfd(), f);
            // Exception bits copied by mcrfs are cleared (FX and the sticky
            // exception bits; FEX/VX summary bits are not modelled yet).
            let clearable = 0x9FF8_0700u32 & (0xF << s);
            c.cpu.fpscr &= !clearable;
        }

        // ---------------- paired singles ----------------
        PsAdd | PsSub | PsMul | PsDiv | PsMadd | PsMsub | PsNmadd | PsNmsub => {
            c.check_fp_env()?;
            let lane = |k: usize| {
                let (x, y, z) = (fa[k], fb[k], force_25bit(fc[k]));
                round_single(match op {
                    PsAdd => propagate(&[x, y], x + y),
                    PsSub => propagate(&[x, y], x - y),
                    PsMul => propagate(&[x, z], x * z),
                    PsDiv => propagate(&[x, y], x / y),
                    PsMadd => madd(x, z, y, false, false),
                    PsMsub => madd(x, z, y, true, false),
                    PsNmadd => madd(x, z, y, false, true),
                    _ => madd(x, z, y, true, true),
                })
            };
            let r = [lane(0), lane(1)];
            c.cpu.fpr[d] = r;
            c.set_fprf(r[0], true);
        }
        PsMuls0 | PsMuls1 | PsMadds0 | PsMadds1 => {
            c.check_fp_env()?;
            let k = if matches!(op, PsMuls0 | PsMadds0) {
                0
            } else {
                1
            };
            let z = force_25bit(fc[k]);
            let lane = |j: usize| {
                round_single(if matches!(op, PsMuls0 | PsMuls1) {
                    propagate(&[fa[j], z], fa[j] * z)
                } else {
                    madd(fa[j], z, fb[j], false, false)
                })
            };
            let r = [lane(0), lane(1)];
            c.cpu.fpr[d] = r;
            c.set_fprf(r[0], true);
        }
        PsSum0 | PsSum1 => {
            c.check_fp_env()?;
            let s = round_single(propagate(&[fa[0], fb[1]], fa[0] + fb[1]));
            let r = if op == PsSum0 {
                [s, round_single(fc[1])]
            } else {
                [round_single(fc[0]), s]
            };
            c.cpu.fpr[d] = r;
            c.set_fprf(s, true);
        }
        PsSel => {
            let sel = |k: usize| {
                if !fa[k].is_nan() && fa[k] >= 0.0 {
                    fc[k]
                } else {
                    fb[k]
                }
            };
            c.cpu.fpr[d] = [sel(0), sel(1)];
        }
        PsNeg | PsMr | PsAbs | PsNabs => {
            let f = |x: f64| {
                let b = x.to_bits();
                f64::from_bits(match op {
                    PsNeg => b ^ (1 << 63),
                    PsAbs => b & !(1 << 63),
                    PsNabs => b | (1 << 63),
                    _ => b,
                })
            };
            c.cpu.fpr[d] = [f(fb[0]), f(fb[1])];
        }
        PsMerge00 => c.cpu.fpr[d] = [fa[0], fb[0]],
        PsMerge01 => c.cpu.fpr[d] = [fa[0], fb[1]],
        PsMerge10 => c.cpu.fpr[d] = [fa[1], fb[0]],
        PsMerge11 => c.cpu.fpr[d] = [fa[1], fb[1]],
        PsCmpu0 | PsCmpo0 | PsCmpu1 | PsCmpo1 => {
            let k = if matches!(op, PsCmpu0 | PsCmpo0) {
                0
            } else {
                1
            };
            let fpcc = fcmp(fa[k], fb[k]);
            c.cpu.set_cr_field(i.crfd(), fpcc);
            c.cpu.fpscr = (c.cpu.fpscr & !(0xF << 12)) | (fpcc << 12);
        }
        _ => {
            return c.unimplemented(format!(
                "{} not handled by the FP unit (internal dispatch error)",
                op.mnemonic()
            ))
        }
    }
    if op.has_rc() && i.rc() {
        c.record_cr1();
    }
    Ok(Flow::Next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_double_conversions() {
        // SNaN must survive lfs without being quieted.
        let snan = 0x7F80_0001u32;
        let d = f32_bits_to_f64(snan);
        assert!(d.is_nan());
        assert_eq!(d.to_bits() & QUIET_BIT, 0);
        assert_eq!(f64_to_f32_bits_store(d.to_bits()), snan);
        // Normal values round trip.
        for v in [1.5f32, -0.0, f32::MAX, f32::MIN_POSITIVE, 1e-40] {
            let d = f32_bits_to_f64(v.to_bits());
            assert_eq!(d, v as f64);
            assert_eq!(f64_to_f32_bits_store(d.to_bits()), v.to_bits(), "{v}");
        }
        // stfs truncates instead of rounding.
        let x = 1.0f64 + f64::EPSILON * 3.0;
        assert_eq!(f64_to_f32_bits_store(x.to_bits()), 1.0f32.to_bits());
    }

    #[test]
    fn nan_propagation_order() {
        let qa = f64::from_bits(0x7FF8_0000_0000_00AA);
        let sb = f64::from_bits(0x7FF0_0000_0000_00BB);
        assert_eq!(propagate(&[qa, sb], 0.0).to_bits(), qa.to_bits());
        assert_eq!(propagate(&[1.0, sb], 0.0).to_bits(), 0x7FF8_0000_0000_00BB);
        assert_eq!(
            propagate(&[1.0, 2.0], f64::INFINITY - f64::INFINITY).to_bits(),
            DEFAULT_QNAN
        );
    }

    #[test]
    fn integer_conversion() {
        assert_eq!(to_int(2.5, 0), 2);
        assert_eq!(to_int(3.5, 0), 4);
        assert_eq!(to_int(-2.7, 1), (-2i32) as u32);
        assert_eq!(to_int(1e20, 0), 0x7FFF_FFFF);
        assert_eq!(to_int(-1e20, 0), 0x8000_0000);
        assert_eq!(to_int(f64::NAN, 0), 0x8000_0000);
        assert_eq!(to_int(1.2, 2), 2);
        assert_eq!(to_int(-1.2, 3), (-2i32) as u32);
    }

    #[test]
    fn fprf_classes() {
        assert_eq!(fprf_class(1.0, false), 0x04);
        assert_eq!(fprf_class(-0.0, false), 0x12);
        assert_eq!(fprf_class(1e-40, true), 0x14);
        assert_eq!(fprf_class(1e-40, false), 0x04);
        assert_eq!(fprf_class(f64::NEG_INFINITY, false), 0x09);
    }
}
