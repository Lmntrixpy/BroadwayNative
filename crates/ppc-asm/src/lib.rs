//! # bn-ppc-asm
//!
//! A small PowerPC instruction *encoder* with label support. It is used to
//! write test programs directly in Rust, because BroadwayNative's test suite
//! must not contain Nintendo code.
//!
//! This is not a general-purpose assembler: it covers the instructions the
//! test-suite needs and grows with it.
//!
//! ```
//! use bn_ppc_asm::Asm;
//! let mut a = Asm::new(0x8000_3000);
//! a.li(3, 0);
//! let top = a.label();
//! a.bind(top);
//! a.addi(3, 3, 1);
//! a.cmpwi(0, 3, 10);
//! a.blt(0, top);
//! a.blr();
//! let words = a.finish().unwrap();
//! assert_eq!(words.len(), 5);
//! ```

use std::collections::HashMap;
use std::fmt;

/// A forward or backward branch target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Label(usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsmError {
    UnboundLabel(usize),
    BranchOutOfRange { at: u32, target: u32 },
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AsmError::UnboundLabel(l) => write!(f, "label {l} was never bound"),
            AsmError::BranchOutOfRange { at, target } => {
                write!(f, "branch at 0x{at:08X} cannot reach 0x{target:08X}")
            }
        }
    }
}

impl std::error::Error for AsmError {}

#[derive(Debug, Clone, Copy)]
enum Fixup {
    /// I-form `b`: 26-bit displacement.
    Long,
    /// B-form `bc`: 16-bit displacement.
    Cond,
}

/// Instruction encoder. All register arguments are register numbers (0..=31).
#[derive(Debug, Clone)]
pub struct Asm {
    base: u32,
    words: Vec<u32>,
    labels: Vec<Option<u32>>,
    fixups: Vec<(usize, Label, Fixup)>,
    names: HashMap<String, Label>,
}

const fn d_form(op: u32, rt: u32, ra: u32, imm: u32) -> u32 {
    (op << 26) | ((rt & 31) << 21) | ((ra & 31) << 16) | (imm & 0xFFFF)
}

const fn x_form(op: u32, rt: u32, ra: u32, rb: u32, xo: u32, rc: bool) -> u32 {
    (op << 26)
        | ((rt & 31) << 21)
        | ((ra & 31) << 16)
        | ((rb & 31) << 11)
        | ((xo & 0x3FF) << 1)
        | rc as u32
}

const fn xo_form(rt: u32, ra: u32, rb: u32, xo: u32, oe: bool, rc: bool) -> u32 {
    (31 << 26)
        | ((rt & 31) << 21)
        | ((ra & 31) << 16)
        | ((rb & 31) << 11)
        | ((oe as u32) << 10)
        | ((xo & 0x1FF) << 1)
        | rc as u32
}

const fn a_form(op: u32, frt: u32, fra: u32, frb: u32, frc: u32, xo: u32, rc: bool) -> u32 {
    (op << 26)
        | ((frt & 31) << 21)
        | ((fra & 31) << 16)
        | ((frb & 31) << 11)
        | ((frc & 31) << 6)
        | ((xo & 31) << 1)
        | rc as u32
}

const fn m_form(op: u32, rs: u32, ra: u32, sh: u32, mb: u32, me: u32, rc: bool) -> u32 {
    (op << 26)
        | ((rs & 31) << 21)
        | ((ra & 31) << 16)
        | ((sh & 31) << 11)
        | ((mb & 31) << 6)
        | ((me & 31) << 1)
        | rc as u32
}

const fn spr_field(spr: u32) -> u32 {
    ((spr & 31) << 5) | (spr >> 5)
}

/// Generates simple D-form instruction methods.
macro_rules! d_ops {
    ($($name:ident = $op:literal;)*) => {$(
        pub fn $name(&mut self, rt: u32, ra: u32, imm: i32) -> &mut Self {
            self.emit(d_form($op, rt, ra, imm as u32))
        }
    )*};
}

/// Generates logical D-form methods (`op rA, rS, UIMM`).
macro_rules! logical_imm {
    ($($name:ident = $op:literal;)*) => {$(
        pub fn $name(&mut self, ra: u32, rs: u32, uimm: u16) -> &mut Self {
            self.emit(d_form($op, rs, ra, uimm as u32))
        }
    )*};
}

/// XO-form arithmetic `op rD, rA, rB` with `.`/`o` variants.
macro_rules! xo_ops {
    ($($name:ident, $name_rc:ident, $name_o:ident = $xo:literal;)*) => {$(
        pub fn $name(&mut self, rd: u32, ra: u32, rb: u32) -> &mut Self { self.emit(xo_form(rd, ra, rb, $xo, false, false)) }
        pub fn $name_rc(&mut self, rd: u32, ra: u32, rb: u32) -> &mut Self { self.emit(xo_form(rd, ra, rb, $xo, false, true)) }
        pub fn $name_o(&mut self, rd: u32, ra: u32, rb: u32) -> &mut Self { self.emit(xo_form(rd, ra, rb, $xo, true, false)) }
    )*};
}

/// XO-form `op rD, rA` (rB = 0).
macro_rules! xo_unary {
    ($($name:ident, $name_rc:ident = $xo:literal;)*) => {$(
        pub fn $name(&mut self, rd: u32, ra: u32) -> &mut Self { self.emit(xo_form(rd, ra, 0, $xo, false, false)) }
        pub fn $name_rc(&mut self, rd: u32, ra: u32) -> &mut Self { self.emit(xo_form(rd, ra, 0, $xo, false, true)) }
    )*};
}

/// X-form logical `op rA, rS, rB` with `.` variant.
macro_rules! x_logical {
    ($($name:ident, $name_rc:ident = $xo:literal;)*) => {$(
        pub fn $name(&mut self, ra: u32, rs: u32, rb: u32) -> &mut Self { self.emit(x_form(31, rs, ra, rb, $xo, false)) }
        pub fn $name_rc(&mut self, ra: u32, rs: u32, rb: u32) -> &mut Self { self.emit(x_form(31, rs, ra, rb, $xo, true)) }
    )*};
}

/// X-form indexed load/store `op rT, rA, rB`.
macro_rules! x_mem {
    ($($name:ident = $op:literal, $xo:literal;)*) => {$(
        pub fn $name(&mut self, rt: u32, ra: u32, rb: u32) -> &mut Self { self.emit(x_form($op, rt, ra, rb, $xo, false)) }
    )*};
}

/// A-form floating point `op frD, frA, frB`.
macro_rules! a_ab {
    ($($name:ident = $op:literal, $xo:literal;)*) => {$(
        pub fn $name(&mut self, frd: u32, fra: u32, frb: u32) -> &mut Self { self.emit(a_form($op, frd, fra, frb, 0, $xo, false)) }
    )*};
}

/// A-form floating point `op frD, frA, frC` (multiply).
macro_rules! a_ac {
    ($($name:ident = $op:literal, $xo:literal;)*) => {$(
        pub fn $name(&mut self, frd: u32, fra: u32, frc: u32) -> &mut Self { self.emit(a_form($op, frd, fra, 0, frc, $xo, false)) }
    )*};
}

/// A-form floating point `op frD, frA, frC, frB`.
macro_rules! a_acb {
    ($($name:ident = $op:literal, $xo:literal;)*) => {$(
        pub fn $name(&mut self, frd: u32, fra: u32, frc: u32, frb: u32) -> &mut Self { self.emit(a_form($op, frd, fra, frb, frc, $xo, false)) }
    )*};
}

/// X-form floating point / paired single `op frD, frB`.
macro_rules! x_fb {
    ($($name:ident = $op:literal, $xo:literal;)*) => {$(
        pub fn $name(&mut self, frd: u32, frb: u32) -> &mut Self { self.emit(x_form($op, frd, 0, frb, $xo, false)) }
    )*};
}

impl Asm {
    /// Creates an encoder whose first instruction is at guest address `base`.
    pub fn new(base: u32) -> Self {
        Self {
            base,
            words: Vec::new(),
            labels: Vec::new(),
            fixups: Vec::new(),
            names: HashMap::new(),
        }
    }

    pub fn base(&self) -> u32 {
        self.base
    }

    /// Address of the next instruction.
    pub fn pc(&self) -> u32 {
        self.base + 4 * self.words.len() as u32
    }

    /// Emits a raw instruction word.
    pub fn emit(&mut self, word: u32) -> &mut Self {
        self.words.push(word);
        self
    }

    /// Creates an unbound label.
    pub fn label(&mut self) -> Label {
        self.labels.push(None);
        Label(self.labels.len() - 1)
    }

    /// Creates (or returns) a label with a name, useful for exported entry points.
    pub fn named(&mut self, name: &str) -> Label {
        if let Some(l) = self.names.get(name) {
            return *l;
        }
        let l = self.label();
        self.names.insert(name.to_string(), l);
        l
    }

    /// Binds `label` to the current position.
    pub fn bind(&mut self, label: Label) -> &mut Self {
        self.labels[label.0] = Some(self.pc());
        self
    }

    /// Address of a bound label.
    pub fn addr_of(&self, label: Label) -> Option<u32> {
        self.labels[label.0]
    }

    /// Resolves all branches and returns the instruction words.
    pub fn finish(mut self) -> Result<Vec<u32>, AsmError> {
        for (idx, label, kind) in std::mem::take(&mut self.fixups) {
            let target = self.labels[label.0].ok_or(AsmError::UnboundLabel(label.0))?;
            let at = self.base + 4 * idx as u32;
            let disp = target.wrapping_sub(at) as i32;
            let w = &mut self.words[idx];
            match kind {
                Fixup::Long => {
                    if !(-(1 << 25)..(1 << 25)).contains(&disp) {
                        return Err(AsmError::BranchOutOfRange { at, target });
                    }
                    *w |= (disp as u32) & 0x03FF_FFFC;
                }
                Fixup::Cond => {
                    if !(-(1 << 15)..(1 << 15)).contains(&disp) {
                        return Err(AsmError::BranchOutOfRange { at, target });
                    }
                    *w |= (disp as u32) & 0xFFFC;
                }
            }
        }
        Ok(self.words)
    }

    /// Resolves branches and returns big-endian bytes.
    pub fn finish_bytes(self) -> Result<Vec<u8>, AsmError> {
        Ok(self
            .finish()?
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect())
    }

    // ------------------------------------------------------------------
    // Integer arithmetic
    // ------------------------------------------------------------------
    d_ops! {
        addi = 14; addis = 15; addic = 12; addic_rc = 13; subfic = 8; mulli = 7;
        lwz = 32; lwzu = 33; lbz = 34; lbzu = 35; stw = 36; stwu = 37; stb = 38; stbu = 39;
        lhz = 40; lhzu = 41; lha = 42; lhau = 43; sth = 44; sthu = 45; lmw = 46; stmw = 47;
        lfs = 48; lfsu = 49; lfd = 50; lfdu = 51; stfs = 52; stfsu = 53; stfd = 54; stfdu = 55;
    }

    logical_imm! { ori = 24; oris = 25; xori = 26; xoris = 27; andi_rc = 28; andis_rc = 29; }

    xo_ops! {
        add, add_rc, addo = 266; addc, addc_rc, addco = 10; adde, adde_rc, addeo = 138;
        subf, subf_rc, subfo = 40; subfc, subfc_rc, subfco = 8; subfe, subfe_rc, subfeo = 136;
        mullw, mullw_rc, mullwo = 235; divw, divw_rc, divwo = 491; divwu, divwu_rc, divwuo = 459;
    }

    xo_unary! { addze, addze_rc = 202; addme, addme_rc = 234; subfze, subfze_rc = 200; subfme, subfme_rc = 232; neg, neg_rc = 104; }

    pub fn mulhw(&mut self, rd: u32, ra: u32, rb: u32) -> &mut Self {
        self.emit(xo_form(rd, ra, rb, 75, false, false))
    }
    pub fn mulhwu(&mut self, rd: u32, ra: u32, rb: u32) -> &mut Self {
        self.emit(xo_form(rd, ra, rb, 11, false, false))
    }

    /// `li rD, simm` = `addi rD, 0, simm`.
    pub fn li(&mut self, rd: u32, simm: i16) -> &mut Self {
        self.addi(rd, 0, simm as i32)
    }
    /// `lis rD, simm` = `addis rD, 0, simm`.
    pub fn lis(&mut self, rd: u32, simm: u16) -> &mut Self {
        self.addis(rd, 0, simm as i32)
    }
    /// Loads a full 32-bit constant with `lis` + `ori`.
    pub fn li32(&mut self, rd: u32, value: u32) -> &mut Self {
        self.lis(rd, (value >> 16) as u16).ori(rd, rd, value as u16)
    }
    /// `mr rA, rS` = `or rA, rS, rS`.
    pub fn mr(&mut self, ra: u32, rs: u32) -> &mut Self {
        self.or(ra, rs, rs)
    }
    pub fn nop(&mut self) -> &mut Self {
        self.ori(0, 0, 0)
    }

    // ------------------------------------------------------------------
    // Logical, rotate, shift
    // ------------------------------------------------------------------
    x_logical! {
        and, and_rc = 28; andc, andc_rc = 60; or, or_rc = 444; orc, orc_rc = 412; xor, xor_rc = 316;
        nor, nor_rc = 124; nand, nand_rc = 476; eqv, eqv_rc = 284; slw, slw_rc = 24; srw, srw_rc = 536;
        sraw, sraw_rc = 792;
    }

    pub fn extsb(&mut self, ra: u32, rs: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, 0, 954, false))
    }
    pub fn extsh(&mut self, ra: u32, rs: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, 0, 922, false))
    }
    pub fn cntlzw(&mut self, ra: u32, rs: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, 0, 26, false))
    }
    pub fn srawi(&mut self, ra: u32, rs: u32, sh: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, sh, 824, false))
    }
    pub fn srawi_rc(&mut self, ra: u32, rs: u32, sh: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, sh, 824, true))
    }
    pub fn rlwinm(&mut self, ra: u32, rs: u32, sh: u32, mb: u32, me: u32) -> &mut Self {
        self.emit(m_form(21, rs, ra, sh, mb, me, false))
    }
    pub fn rlwinm_rc(&mut self, ra: u32, rs: u32, sh: u32, mb: u32, me: u32) -> &mut Self {
        self.emit(m_form(21, rs, ra, sh, mb, me, true))
    }
    pub fn rlwimi(&mut self, ra: u32, rs: u32, sh: u32, mb: u32, me: u32) -> &mut Self {
        self.emit(m_form(20, rs, ra, sh, mb, me, false))
    }
    pub fn rlwnm(&mut self, ra: u32, rs: u32, rb: u32, mb: u32, me: u32) -> &mut Self {
        self.emit(m_form(23, rs, ra, rb, mb, me, false))
    }
    /// `slwi rA, rS, n` = `rlwinm rA, rS, n, 0, 31-n`.
    pub fn slwi(&mut self, ra: u32, rs: u32, n: u32) -> &mut Self {
        self.rlwinm(ra, rs, n, 0, 31 - n)
    }
    /// `srwi rA, rS, n` = `rlwinm rA, rS, 32-n, n, 31`.
    pub fn srwi(&mut self, ra: u32, rs: u32, n: u32) -> &mut Self {
        self.rlwinm(ra, rs, (32 - n) & 31, n, 31)
    }

    // ------------------------------------------------------------------
    // Compare
    // ------------------------------------------------------------------
    pub fn cmpw(&mut self, crf: u32, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, crf << 2, ra, rb, 0, false))
    }
    pub fn cmplw(&mut self, crf: u32, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, crf << 2, ra, rb, 32, false))
    }
    pub fn cmpwi(&mut self, crf: u32, ra: u32, simm: i16) -> &mut Self {
        self.emit(d_form(11, crf << 2, ra, simm as u16 as u32))
    }
    pub fn cmplwi(&mut self, crf: u32, ra: u32, uimm: u16) -> &mut Self {
        self.emit(d_form(10, crf << 2, ra, uimm as u32))
    }

    // ------------------------------------------------------------------
    // Branches
    // ------------------------------------------------------------------
    fn b_to(&mut self, target: Label, lk: bool) -> &mut Self {
        self.fixups.push((self.words.len(), target, Fixup::Long));
        self.emit((18 << 26) | lk as u32)
    }
    pub fn b(&mut self, target: Label) -> &mut Self {
        self.b_to(target, false)
    }
    pub fn bl(&mut self, target: Label) -> &mut Self {
        self.b_to(target, true)
    }
    /// `bc BO, BI, target`.
    pub fn bc(&mut self, bo: u32, bi: u32, target: Label) -> &mut Self {
        self.fixups.push((self.words.len(), target, Fixup::Cond));
        self.emit((16 << 26) | (bo << 21) | (bi << 16))
    }
    /// `bcl BO, BI, target`.
    pub fn bcl(&mut self, bo: u32, bi: u32, target: Label) -> &mut Self {
        self.fixups.push((self.words.len(), target, Fixup::Cond));
        self.emit((16 << 26) | (bo << 21) | (bi << 16) | 1)
    }
    pub fn blt(&mut self, crf: u32, t: Label) -> &mut Self {
        self.bc(12, crf * 4, t)
    }
    pub fn bgt(&mut self, crf: u32, t: Label) -> &mut Self {
        self.bc(12, crf * 4 + 1, t)
    }
    pub fn beq(&mut self, crf: u32, t: Label) -> &mut Self {
        self.bc(12, crf * 4 + 2, t)
    }
    pub fn bge(&mut self, crf: u32, t: Label) -> &mut Self {
        self.bc(4, crf * 4, t)
    }
    pub fn ble(&mut self, crf: u32, t: Label) -> &mut Self {
        self.bc(4, crf * 4 + 1, t)
    }
    pub fn bne(&mut self, crf: u32, t: Label) -> &mut Self {
        self.bc(4, crf * 4 + 2, t)
    }
    /// `bdnz target`: decrement CTR, branch if CTR != 0.
    pub fn bdnz(&mut self, t: Label) -> &mut Self {
        self.bc(16, 0, t)
    }
    /// `bclr BO, BI` (`lk` selects `bclrl`).
    pub fn bclr(&mut self, bo: u32, bi: u32, lk: bool) -> &mut Self {
        self.emit(x_form(19, bo, bi, 0, 16, lk))
    }
    pub fn bcctr(&mut self, bo: u32, bi: u32, lk: bool) -> &mut Self {
        self.emit(x_form(19, bo, bi, 0, 528, lk))
    }
    pub fn blr(&mut self) -> &mut Self {
        self.bclr(20, 0, false)
    }
    pub fn blrl(&mut self) -> &mut Self {
        self.bclr(20, 0, true)
    }
    pub fn bctr(&mut self) -> &mut Self {
        self.bcctr(20, 0, false)
    }
    pub fn bctrl(&mut self) -> &mut Self {
        self.bcctr(20, 0, true)
    }

    // ------------------------------------------------------------------
    // Condition register / SPR
    // ------------------------------------------------------------------
    pub fn crand(&mut self, d: u32, a: u32, b: u32) -> &mut Self {
        self.emit(x_form(19, d, a, b, 257, false))
    }
    pub fn cror(&mut self, d: u32, a: u32, b: u32) -> &mut Self {
        self.emit(x_form(19, d, a, b, 449, false))
    }
    pub fn crxor(&mut self, d: u32, a: u32, b: u32) -> &mut Self {
        self.emit(x_form(19, d, a, b, 193, false))
    }
    pub fn crnor(&mut self, d: u32, a: u32, b: u32) -> &mut Self {
        self.emit(x_form(19, d, a, b, 33, false))
    }
    pub fn crandc(&mut self, d: u32, a: u32, b: u32) -> &mut Self {
        self.emit(x_form(19, d, a, b, 129, false))
    }
    pub fn creqv(&mut self, d: u32, a: u32, b: u32) -> &mut Self {
        self.emit(x_form(19, d, a, b, 289, false))
    }
    pub fn mcrf(&mut self, d: u32, s: u32) -> &mut Self {
        self.emit(x_form(19, d << 2, s << 2, 0, 0, false))
    }
    pub fn mfcr(&mut self, rd: u32) -> &mut Self {
        self.emit(x_form(31, rd, 0, 0, 19, false))
    }
    pub fn mtcrf(&mut self, crm: u32, rs: u32) -> &mut Self {
        self.emit((31 << 26) | (rs << 21) | ((crm & 0xFF) << 12) | (144 << 1))
    }
    pub fn mcrxr(&mut self, crf: u32) -> &mut Self {
        self.emit(x_form(31, crf << 2, 0, 0, 512, false))
    }
    pub fn mfspr(&mut self, rd: u32, spr: u32) -> &mut Self {
        self.emit((31 << 26) | (rd << 21) | (spr_field(spr) << 11) | (339 << 1))
    }
    pub fn mtspr(&mut self, spr: u32, rs: u32) -> &mut Self {
        self.emit((31 << 26) | (rs << 21) | (spr_field(spr) << 11) | (467 << 1))
    }
    pub fn mflr(&mut self, rd: u32) -> &mut Self {
        self.mfspr(rd, 8)
    }
    pub fn mtlr(&mut self, rs: u32) -> &mut Self {
        self.mtspr(8, rs)
    }
    pub fn mfctr(&mut self, rd: u32) -> &mut Self {
        self.mfspr(rd, 9)
    }
    pub fn mtctr(&mut self, rs: u32) -> &mut Self {
        self.mtspr(9, rs)
    }
    pub fn mfxer(&mut self, rd: u32) -> &mut Self {
        self.mfspr(rd, 1)
    }
    pub fn mtxer(&mut self, rs: u32) -> &mut Self {
        self.mtspr(1, rs)
    }
    pub fn mfmsr(&mut self, rd: u32) -> &mut Self {
        self.emit(x_form(31, rd, 0, 0, 83, false))
    }
    pub fn mtmsr(&mut self, rs: u32) -> &mut Self {
        self.emit(x_form(31, rs, 0, 0, 146, false))
    }
    pub fn mftb(&mut self, rd: u32, tbr: u32) -> &mut Self {
        self.emit((31 << 26) | (rd << 21) | (spr_field(tbr) << 11) | (371 << 1))
    }

    // ------------------------------------------------------------------
    // Indexed / special loads and stores
    // ------------------------------------------------------------------
    x_mem! {
        lwzx = 31, 23; lwzux = 31, 55; lbzx = 31, 87; lbzux = 31, 119; lhzx = 31, 279; lhzux = 31, 311;
        lhax = 31, 343; lhaux = 31, 375; stwx = 31, 151; stwux = 31, 183; stbx = 31, 215; stbux = 31, 247;
        sthx = 31, 407; sthux = 31, 439; lwbrx = 31, 534; lhbrx = 31, 790; stwbrx = 31, 662; sthbrx = 31, 918;
        lwarx = 31, 20; lswx = 31, 533; stswx = 31, 661;
        lfsx = 31, 535; lfdx = 31, 599; stfsx = 31, 663; stfdx = 31, 727; stfiwx = 31, 983;
    }
    pub fn stwcx_rc(&mut self, rs: u32, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, rb, 150, true))
    }
    pub fn lswi(&mut self, rd: u32, ra: u32, nb: u32) -> &mut Self {
        self.emit(x_form(31, rd, ra, nb, 597, false))
    }
    pub fn stswi(&mut self, rs: u32, ra: u32, nb: u32) -> &mut Self {
        self.emit(x_form(31, rs, ra, nb, 725, false))
    }
    pub fn dcbz(&mut self, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, 0, ra, rb, 1014, false))
    }
    pub fn dcbf(&mut self, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, 0, ra, rb, 86, false))
    }
    pub fn icbi(&mut self, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, 0, ra, rb, 982, false))
    }

    // ------------------------------------------------------------------
    // Floating point and paired singles
    // ------------------------------------------------------------------
    a_ab! {
        fadd = 63, 21; fsub = 63, 20; fdiv = 63, 18; fadds = 59, 21; fsubs = 59, 20; fdivs = 59, 18;
        ps_add = 4, 21; ps_sub = 4, 20; ps_div = 4, 18;
    }
    a_ac! { fmul = 63, 25; fmuls = 59, 25; ps_mul = 4, 25; ps_muls0 = 4, 12; ps_muls1 = 4, 13; }
    a_acb! {
        fmadd = 63, 29; fmsub = 63, 28; fnmadd = 63, 31; fnmsub = 63, 30; fsel = 63, 23;
        fmadds = 59, 29; fmsubs = 59, 28; fnmadds = 59, 31; fnmsubs = 59, 30;
        ps_madd = 4, 29; ps_msub = 4, 28; ps_nmadd = 4, 31; ps_nmsub = 4, 30;
        ps_madds0 = 4, 14; ps_madds1 = 4, 15; ps_sum0 = 4, 10; ps_sum1 = 4, 11; ps_sel = 4, 23;
    }
    x_fb! {
        fmr = 63, 72; fneg = 63, 40; fabs = 63, 264; fnabs = 63, 136; frsp = 63, 12; fctiw = 63, 14; fctiwz = 63, 15;
        ps_mr = 4, 72; ps_neg = 4, 40; ps_abs = 4, 264; ps_nabs = 4, 136;
    }
    pub fn fres(&mut self, frd: u32, frb: u32) -> &mut Self {
        self.emit(a_form(59, frd, 0, frb, 0, 24, false))
    }
    pub fn frsqrte(&mut self, frd: u32, frb: u32) -> &mut Self {
        self.emit(a_form(63, frd, 0, frb, 0, 26, false))
    }
    pub fn fcmpu(&mut self, crf: u32, fra: u32, frb: u32) -> &mut Self {
        self.emit(x_form(63, crf << 2, fra, frb, 0, false))
    }
    pub fn fcmpo(&mut self, crf: u32, fra: u32, frb: u32) -> &mut Self {
        self.emit(x_form(63, crf << 2, fra, frb, 32, false))
    }
    pub fn ps_merge(&mut self, which: u32, frd: u32, fra: u32, frb: u32) -> &mut Self {
        let xo = [528, 560, 592, 624][which as usize & 3];
        self.emit(x_form(4, frd, fra, frb, xo, false))
    }
    pub fn ps_cmpu0(&mut self, crf: u32, fra: u32, frb: u32) -> &mut Self {
        self.emit(x_form(4, crf << 2, fra, frb, 0, false))
    }
    pub fn mffs(&mut self, frd: u32) -> &mut Self {
        self.emit(x_form(63, frd, 0, 0, 583, false))
    }
    pub fn mtfsf(&mut self, fm: u32, frb: u32) -> &mut Self {
        self.emit((63 << 26) | ((fm & 0xFF) << 17) | (frb << 11) | (711 << 1))
    }
    /// `psq_l frD, d(rA), W, I`.
    pub fn psq_l(&mut self, frd: u32, ra: u32, d: i32, w: bool, i: u32) -> &mut Self {
        self.emit(
            (56 << 26)
                | (frd << 21)
                | (ra << 16)
                | ((w as u32) << 15)
                | ((i & 7) << 12)
                | (d as u32 & 0xFFF),
        )
    }
    /// `psq_st frS, d(rA), W, I`.
    pub fn psq_st(&mut self, frs: u32, ra: u32, d: i32, w: bool, i: u32) -> &mut Self {
        self.emit(
            (60 << 26)
                | (frs << 21)
                | (ra << 16)
                | ((w as u32) << 15)
                | ((i & 7) << 12)
                | (d as u32 & 0xFFF),
        )
    }

    // ------------------------------------------------------------------
    // System
    // ------------------------------------------------------------------
    pub fn sc(&mut self) -> &mut Self {
        self.emit(0x4400_0002)
    }
    pub fn rfi(&mut self) -> &mut Self {
        self.emit(0x4C00_0064)
    }
    pub fn sync(&mut self) -> &mut Self {
        self.emit(0x7C00_04AC)
    }
    pub fn isync(&mut self) -> &mut Self {
        self.emit(0x4C00_012C)
    }
    pub fn twi(&mut self, to: u32, ra: u32, simm: i16) -> &mut Self {
        self.emit(d_form(3, to, ra, simm as u16 as u32))
    }
    pub fn tw(&mut self, to: u32, ra: u32, rb: u32) -> &mut Self {
        self.emit(x_form(31, to, ra, rb, 4, false))
    }
    /// Trap unconditionally (`tw 31, 0, 0`).
    pub fn trap(&mut self) -> &mut Self {
        self.tw(31, 0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reference_words() {
        let mut a = Asm::new(0);
        a.li(3, 1)
            .mflr(0)
            .blr()
            .stwu(1, 1, -16)
            .add(3, 3, 3)
            .mtlr(0)
            .sync()
            .isync();
        a.mullwo(3, 3, 3)
            .rlwinm(3, 4, 2, 0, 29)
            .cmpwi(7, 3, -1)
            .fadd(1, 0, 2);
        let w = a.finish().unwrap();
        assert_eq!(
            w,
            [
                0x3860_0001,
                0x7C08_02A6,
                0x4E80_0020,
                0x9421_FFF0,
                0x7C63_1A14,
                0x7C08_03A6,
                0x7C00_04AC,
                0x4C00_012C,
                0x7C63_1DD6,
                0x5483_103A,
                0x2F83_FFFF,
                0xFC20_102A
            ]
        );
    }

    #[test]
    fn labels_resolve() {
        let mut a = Asm::new(0x8000_0000);
        let fwd = a.label();
        let back = a.label();
        a.bind(back);
        a.beq(0, fwd); // 0x80000000 -> 0x80000008
        a.b(back); // 0x80000004 -> 0x80000000
        a.bind(fwd);
        a.bl(back); // 0x80000008 -> 0x80000000
        let w = a.finish().unwrap();
        assert_eq!(w[0], 0x4182_0008);
        assert_eq!(w[1], 0x4BFF_FFFC);
        assert_eq!(w[2], 0x4BFF_FFF9);
    }

    #[test]
    fn unbound_label_is_an_error() {
        let mut a = Asm::new(0);
        let l = a.label();
        a.b(l);
        assert_eq!(a.finish(), Err(AsmError::UnboundLabel(0)));
    }
}
