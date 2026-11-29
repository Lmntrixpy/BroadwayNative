//! Textual disassembly in conventional PowerPC syntax.

use crate::{decode, Instruction, Opcode};

fn spr_name(n: u32) -> String {
    let name = match n {
        1 => "xer",
        8 => "lr",
        9 => "ctr",
        18 => "dsisr",
        19 => "dar",
        22 => "dec",
        25 => "sdr1",
        26 => "srr0",
        27 => "srr1",
        268 => "tbl",
        269 => "tbu",
        272..=275 => return format!("sprg{}", n - 272),
        287 => "pvr",
        528..=543 => {
            let k = n - 528;
            return format!(
                "{}bat{}{}",
                if k < 8 { "i" } else { "d" },
                (k % 8) / 2,
                if k & 1 == 0 { "u" } else { "l" }
            );
        }
        912..=919 => return format!("gqr{}", n - 912),
        920 => "hid2",
        1008 => "hid0",
        1009 => "hid1",
        1011 => "hid4",
        1017 => "l2cr",
        _ => return n.to_string(),
    };
    name.to_string()
}

/// Disassembles `word` located at address `pc`. Invalid words are rendered
/// as `.long 0x...  # invalid`.
pub fn disassemble(pc: u32, word: u32) -> String {
    let d = match decode(word) {
        Ok(d) => d,
        Err(_) => return format!(".long 0x{word:08X}  # invalid"),
    };
    let i: Instruction = d.inst;
    use Opcode::*;
    let rc = if d.op.has_rc() && i.rc() && !matches!(d.op, Andi | Andis | AddicRc | Stwcx) {
        "."
    } else {
        ""
    };
    let oe = if d.op.has_oe() && i.oe() { "o" } else { "" };
    let m = format!("{}{}{}", d.op.mnemonic(), oe, rc);
    let (rd, ra, rb) = (i.rd(), i.ra(), i.rb());
    let ra0 = |r: usize| {
        if r == 0 {
            "0".to_string()
        } else {
            format!("r{r}")
        }
    };
    match d.op {
        Addi | Addic | AddicRc | Subfic | Mulli => format!("{m} r{rd}, {}, {}", ra0(ra), i.simm()),
        Addis => format!("{m} r{rd}, {}, 0x{:X}", ra0(ra), i.uimm()),
        Ori | Oris | Xori | Xoris | Andi | Andis => format!("{m} r{ra}, r{rd}, 0x{:X}", i.uimm()),
        Add | Addc | Adde | Subf | Subfc | Subfe | Mullw | Mulhw | Mulhwu | Divw | Divwu => {
            format!("{m} r{rd}, r{ra}, r{rb}")
        }
        Addze | Addme | Subfze | Subfme | Neg => format!("{m} r{rd}, r{ra}"),
        And | Andc | Or | Orc | Xor | Nor | Nand | Eqv | Slw | Srw | Sraw => {
            format!("{m} r{ra}, r{rd}, r{rb}")
        }
        Extsb | Extsh | Cntlzw => format!("{m} r{ra}, r{rd}"),
        Srawi => format!("{m} r{ra}, r{rd}, {}", i.sh()),
        Rlwinm | Rlwimi => format!("{m} r{ra}, r{rd}, {}, {}, {}", i.sh(), i.mb(), i.me()),
        Rlwnm => format!("{m} r{ra}, r{rd}, r{rb}, {}, {}", i.mb(), i.me()),
        Cmp | Cmpl => format!("{m} cr{}, {}, r{ra}, r{rb}", i.crfd(), i.cmp_l() as u32),
        Cmpi => format!(
            "{m} cr{}, {}, r{ra}, {}",
            i.crfd(),
            i.cmp_l() as u32,
            i.simm()
        ),
        Cmpli => format!(
            "{m} cr{}, {}, r{ra}, 0x{:X}",
            i.crfd(),
            i.cmp_l() as u32,
            i.uimm()
        ),
        B => {
            let target = if i.aa() {
                i.li() as u32
            } else {
                pc.wrapping_add(i.li() as u32)
            };
            format!(
                "b{}{} 0x{target:08X}",
                if i.lk() { "l" } else { "" },
                if i.aa() { "a" } else { "" }
            )
        }
        Bc => {
            let target = if i.aa() {
                i.bd() as u32
            } else {
                pc.wrapping_add(i.bd() as u32)
            };
            format!(
                "bc{}{} {}, {}, 0x{target:08X}",
                if i.lk() { "l" } else { "" },
                if i.aa() { "a" } else { "" },
                i.bo(),
                i.bi()
            )
        }
        Bclr | Bcctr => {
            if i.bo() & 0x14 == 0x14 {
                format!(
                    "{}{}",
                    if d.op == Bclr { "blr" } else { "bctr" },
                    if i.lk() { "l" } else { "" }
                )
            } else {
                format!(
                    "{m}{} {}, {}",
                    if i.lk() { "l" } else { "" },
                    i.bo(),
                    i.bi()
                )
            }
        }
        Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor => {
            format!("{m} {rd}, {ra}, {rb}")
        }
        Mcrf => format!("{m} cr{}, cr{}", i.crfd(), i.crfs()),
        Mcrxr => format!("{m} cr{}", i.crfd()),
        Mfcr | Mfmsr => format!("{m} r{rd}"),
        Mtcrf => format!("{m} 0x{:02X}, r{rd}", i.crm()),
        Mtmsr => format!("{m} r{rd}"),
        Mfspr => format!("mfspr r{rd}, {}", spr_name(i.spr())),
        Mtspr => format!("mtspr {}, r{rd}", spr_name(i.spr())),
        Mftb => format!("mftb r{rd}, {}", i.spr()),
        Mfsr => format!("{m} r{rd}, {}", i.sr()),
        Mtsr => format!("{m} {}, r{rd}", i.sr()),
        Mfsrin | Mtsrin => format!("{m} r{rd}, r{rb}"),
        Lbz | Lbzu | Lhz | Lhzu | Lha | Lhau | Lwz | Lwzu | Stb | Stbu | Sth | Sthu | Stw
        | Stwu | Lmw | Stmw => {
            format!("{m} r{rd}, {}({})", i.simm(), ra0(ra))
        }
        Lfs | Lfsu | Lfd | Lfdu | Stfs | Stfsu | Stfd | Stfdu => {
            format!("{m} f{rd}, {}({})", i.simm(), ra0(ra))
        }
        Lbzx | Lbzux | Lhzx | Lhzux | Lhax | Lhaux | Lwzx | Lwzux | Stbx | Stbux | Sthx | Sthux
        | Stwx | Stwux | Lhbrx | Lwbrx | Sthbrx | Stwbrx | Lswx | Stswx | Lwarx | Stwcx | Eciwx
        | Ecowx => {
            format!("{m} r{rd}, {}, r{rb}", ra0(ra))
        }
        Lfsx | Lfsux | Lfdx | Lfdux | Stfsx | Stfsux | Stfdx | Stfdux | Stfiwx => {
            format!("{m} f{rd}, {}, r{rb}", ra0(ra))
        }
        Lswi | Stswi => format!("{m} r{rd}, {}, {}", ra0(ra), rb),
        Fadd | Fsub | Fdiv | Fadds | Fsubs | Fdivs | PsAdd | PsSub | PsDiv | PsMerge00
        | PsMerge01 | PsMerge10 | PsMerge11 => format!("{m} f{rd}, f{ra}, f{rb}"),
        Fmul | Fmuls | PsMul | PsMuls0 | PsMuls1 => format!("{m} f{rd}, f{ra}, f{}", i.rc_reg()),
        Fmadd | Fmsub | Fnmadd | Fnmsub | Fmadds | Fmsubs | Fnmadds | Fnmsubs | Fsel | PsMadd
        | PsMsub | PsNmadd | PsNmsub | PsMadds0 | PsMadds1 | PsSum0 | PsSum1 | PsSel => {
            format!("{m} f{rd}, f{ra}, f{}, f{rb}", i.rc_reg())
        }
        Frsqrte | Fres | Frsp | Fctiw | Fctiwz | Fmr | Fneg | Fabs | Fnabs | PsRes | PsRsqrte
        | PsNeg | PsMr | PsAbs | PsNabs => format!("{m} f{rd}, f{rb}"),
        Fcmpu | Fcmpo | PsCmpu0 | PsCmpo0 | PsCmpu1 | PsCmpo1 => {
            format!("{m} cr{}, f{ra}, f{rb}", i.crfd())
        }
        Mffs => format!("{m} f{rd}"),
        Mtfsf => format!("{m} 0x{:02X}, f{rb}", i.fm()),
        Mtfsfi => format!("{m} cr{}, {}", i.crfd(), i.fpscr_imm()),
        Mtfsb0 | Mtfsb1 => format!("{m} {rd}"),
        Mcrfs => format!("{m} cr{}, cr{}", i.crfd(), i.crfs()),
        PsqL | PsqLu | PsqSt | PsqStu => {
            format!(
                "{m} f{rd}, {}({}), {}, qr{}",
                i.psq_d(),
                ra0(ra),
                i.psq_w() as u32,
                i.psq_i()
            )
        }
        PsqLx | PsqLux | PsqStx | PsqStux => {
            format!(
                "{m} f{rd}, {}, r{rb}, {}, qr{}",
                ra0(ra),
                i.psqx_w() as u32,
                i.psqx_i()
            )
        }
        Sc | Rfi | Sync | Isync | Eieio | Tlbsync => m,
        Tw => format!("{m} {}, r{ra}, r{rb}", i.to()),
        Twi => format!("{m} {}, r{ra}, {}", i.to(), i.simm()),
        Tlbie => format!("{m} r{rb}"),
        Dcbf | Dcbi | Dcbst | Dcbt | Dcbtst | Dcbz | DcbzL | Icbi => {
            format!("{m} {}, r{rb}", ra0(ra))
        }
    }
}
