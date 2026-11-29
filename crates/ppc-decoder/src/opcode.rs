//! Opcode enumeration and the decode tables.

use crate::Instruction;

/// Instruction category, used for statistics, coverage reports and to decide
/// which execution engine supports an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Category {
    Integer,
    Branch,
    LoadStore,
    Float,
    FloatLoadStore,
    PairedSingle,
    Quantized,
    ConditionRegister,
    System,
    Cache,
}

macro_rules! opcodes {
    ($( $name:ident = $mnem:literal, $cat:ident; )*) => {
        /// Every 750CL instruction known to the decoder. Variants that differ
        /// only by the Rc/OE/LK/AA bits share one opcode; read those bits from
        /// the [`Instruction`].
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[allow(non_camel_case_types)]
        pub enum Opcode { $( $name, )* }

        impl Opcode {
            /// All opcodes, in declaration order.
            pub const ALL: &'static [Opcode] = &[ $( Opcode::$name, )* ];

            /// Base mnemonic (without `.`, `o`, `l`, `a` suffixes).
            pub const fn mnemonic(self) -> &'static str {
                match self { $( Opcode::$name => $mnem, )* }
            }

            pub const fn category(self) -> Category {
                match self { $( Opcode::$name => Category::$cat, )* }
            }
        }
    };
}

opcodes! {
    // ---- integer arithmetic ----
    Addi = "addi", Integer; Addis = "addis", Integer; Addic = "addic", Integer; AddicRc = "addic.", Integer;
    Subfic = "subfic", Integer; Mulli = "mulli", Integer;
    Add = "add", Integer; Addc = "addc", Integer; Adde = "adde", Integer; Addze = "addze", Integer; Addme = "addme", Integer;
    Subf = "subf", Integer; Subfc = "subfc", Integer; Subfe = "subfe", Integer; Subfze = "subfze", Integer; Subfme = "subfme", Integer;
    Neg = "neg", Integer; Mullw = "mullw", Integer; Mulhw = "mulhw", Integer; Mulhwu = "mulhwu", Integer;
    Divw = "divw", Integer; Divwu = "divwu", Integer;
    // ---- integer logical / rotate / shift ----
    Andi = "andi.", Integer; Andis = "andis.", Integer; Ori = "ori", Integer; Oris = "oris", Integer;
    Xori = "xori", Integer; Xoris = "xoris", Integer;
    And = "and", Integer; Andc = "andc", Integer; Or = "or", Integer; Orc = "orc", Integer; Xor = "xor", Integer;
    Nor = "nor", Integer; Nand = "nand", Integer; Eqv = "eqv", Integer;
    Extsb = "extsb", Integer; Extsh = "extsh", Integer; Cntlzw = "cntlzw", Integer;
    Rlwinm = "rlwinm", Integer; Rlwimi = "rlwimi", Integer; Rlwnm = "rlwnm", Integer;
    Slw = "slw", Integer; Srw = "srw", Integer; Sraw = "sraw", Integer; Srawi = "srawi", Integer;
    // ---- compare ----
    Cmp = "cmp", Integer; Cmpi = "cmpi", Integer; Cmpl = "cmpl", Integer; Cmpli = "cmpli", Integer;
    // ---- branch ----
    B = "b", Branch; Bc = "bc", Branch; Bclr = "bclr", Branch; Bcctr = "bcctr", Branch;
    // ---- condition register ----
    Crand = "crand", ConditionRegister; Crandc = "crandc", ConditionRegister; Creqv = "creqv", ConditionRegister;
    Crnand = "crnand", ConditionRegister; Crnor = "crnor", ConditionRegister; Cror = "cror", ConditionRegister;
    Crorc = "crorc", ConditionRegister; Crxor = "crxor", ConditionRegister; Mcrf = "mcrf", ConditionRegister;
    Mcrxr = "mcrxr", ConditionRegister; Mfcr = "mfcr", ConditionRegister; Mtcrf = "mtcrf", ConditionRegister;
    // ---- integer load/store ----
    Lbz = "lbz", LoadStore; Lbzu = "lbzu", LoadStore; Lbzx = "lbzx", LoadStore; Lbzux = "lbzux", LoadStore;
    Lhz = "lhz", LoadStore; Lhzu = "lhzu", LoadStore; Lhzx = "lhzx", LoadStore; Lhzux = "lhzux", LoadStore;
    Lha = "lha", LoadStore; Lhau = "lhau", LoadStore; Lhax = "lhax", LoadStore; Lhaux = "lhaux", LoadStore;
    Lwz = "lwz", LoadStore; Lwzu = "lwzu", LoadStore; Lwzx = "lwzx", LoadStore; Lwzux = "lwzux", LoadStore;
    Stb = "stb", LoadStore; Stbu = "stbu", LoadStore; Stbx = "stbx", LoadStore; Stbux = "stbux", LoadStore;
    Sth = "sth", LoadStore; Sthu = "sthu", LoadStore; Sthx = "sthx", LoadStore; Sthux = "sthux", LoadStore;
    Stw = "stw", LoadStore; Stwu = "stwu", LoadStore; Stwx = "stwx", LoadStore; Stwux = "stwux", LoadStore;
    Lhbrx = "lhbrx", LoadStore; Lwbrx = "lwbrx", LoadStore; Sthbrx = "sthbrx", LoadStore; Stwbrx = "stwbrx", LoadStore;
    Lmw = "lmw", LoadStore; Stmw = "stmw", LoadStore;
    Lswi = "lswi", LoadStore; Lswx = "lswx", LoadStore; Stswi = "stswi", LoadStore; Stswx = "stswx", LoadStore;
    Lwarx = "lwarx", LoadStore; Stwcx = "stwcx.", LoadStore;
    Eciwx = "eciwx", LoadStore; Ecowx = "ecowx", LoadStore;
    // ---- floating-point load/store ----
    Lfs = "lfs", FloatLoadStore; Lfsu = "lfsu", FloatLoadStore; Lfsx = "lfsx", FloatLoadStore; Lfsux = "lfsux", FloatLoadStore;
    Lfd = "lfd", FloatLoadStore; Lfdu = "lfdu", FloatLoadStore; Lfdx = "lfdx", FloatLoadStore; Lfdux = "lfdux", FloatLoadStore;
    Stfs = "stfs", FloatLoadStore; Stfsu = "stfsu", FloatLoadStore; Stfsx = "stfsx", FloatLoadStore; Stfsux = "stfsux", FloatLoadStore;
    Stfd = "stfd", FloatLoadStore; Stfdu = "stfdu", FloatLoadStore; Stfdx = "stfdx", FloatLoadStore; Stfdux = "stfdux", FloatLoadStore;
    Stfiwx = "stfiwx", FloatLoadStore;
    // ---- floating point (double, opcode 63) ----
    Fadd = "fadd", Float; Fsub = "fsub", Float; Fmul = "fmul", Float; Fdiv = "fdiv", Float;
    Fmadd = "fmadd", Float; Fmsub = "fmsub", Float; Fnmadd = "fnmadd", Float; Fnmsub = "fnmsub", Float;
    Fsel = "fsel", Float; Frsqrte = "frsqrte", Float;
    Fcmpu = "fcmpu", Float; Fcmpo = "fcmpo", Float; Frsp = "frsp", Float; Fctiw = "fctiw", Float; Fctiwz = "fctiwz", Float;
    Fmr = "fmr", Float; Fneg = "fneg", Float; Fabs = "fabs", Float; Fnabs = "fnabs", Float;
    Mffs = "mffs", Float; Mtfsf = "mtfsf", Float; Mtfsfi = "mtfsfi", Float; Mtfsb0 = "mtfsb0", Float; Mtfsb1 = "mtfsb1", Float;
    Mcrfs = "mcrfs", Float;
    // ---- floating point (single, opcode 59) ----
    Fadds = "fadds", Float; Fsubs = "fsubs", Float; Fmuls = "fmuls", Float; Fdivs = "fdivs", Float; Fres = "fres", Float;
    Fmadds = "fmadds", Float; Fmsubs = "fmsubs", Float; Fnmadds = "fnmadds", Float; Fnmsubs = "fnmsubs", Float;
    // ---- paired single (opcode 4) ----
    PsAdd = "ps_add", PairedSingle; PsSub = "ps_sub", PairedSingle; PsMul = "ps_mul", PairedSingle; PsDiv = "ps_div", PairedSingle;
    PsMadd = "ps_madd", PairedSingle; PsMsub = "ps_msub", PairedSingle; PsNmadd = "ps_nmadd", PairedSingle; PsNmsub = "ps_nmsub", PairedSingle;
    PsSum0 = "ps_sum0", PairedSingle; PsSum1 = "ps_sum1", PairedSingle;
    PsMuls0 = "ps_muls0", PairedSingle; PsMuls1 = "ps_muls1", PairedSingle;
    PsMadds0 = "ps_madds0", PairedSingle; PsMadds1 = "ps_madds1", PairedSingle;
    PsSel = "ps_sel", PairedSingle; PsRes = "ps_res", PairedSingle; PsRsqrte = "ps_rsqrte", PairedSingle;
    PsNeg = "ps_neg", PairedSingle; PsMr = "ps_mr", PairedSingle; PsAbs = "ps_abs", PairedSingle; PsNabs = "ps_nabs", PairedSingle;
    PsCmpu0 = "ps_cmpu0", PairedSingle; PsCmpo0 = "ps_cmpo0", PairedSingle; PsCmpu1 = "ps_cmpu1", PairedSingle; PsCmpo1 = "ps_cmpo1", PairedSingle;
    PsMerge00 = "ps_merge00", PairedSingle; PsMerge01 = "ps_merge01", PairedSingle;
    PsMerge10 = "ps_merge10", PairedSingle; PsMerge11 = "ps_merge11", PairedSingle;
    // ---- quantized load/store ----
    PsqL = "psq_l", Quantized; PsqLu = "psq_lu", Quantized; PsqLx = "psq_lx", Quantized; PsqLux = "psq_lux", Quantized;
    PsqSt = "psq_st", Quantized; PsqStu = "psq_stu", Quantized; PsqStx = "psq_stx", Quantized; PsqStux = "psq_stux", Quantized;
    // ---- system ----
    Sc = "sc", System; Rfi = "rfi", System; Tw = "tw", System; Twi = "twi", System;
    Mfmsr = "mfmsr", System; Mtmsr = "mtmsr", System; Mfspr = "mfspr", System; Mtspr = "mtspr", System; Mftb = "mftb", System;
    Mfsr = "mfsr", System; Mfsrin = "mfsrin", System; Mtsr = "mtsr", System; Mtsrin = "mtsrin", System;
    Sync = "sync", System; Isync = "isync", System; Eieio = "eieio", System; Tlbie = "tlbie", System; Tlbsync = "tlbsync", System;
    // ---- cache ----
    Dcbf = "dcbf", Cache; Dcbi = "dcbi", Cache; Dcbst = "dcbst", Cache; Dcbt = "dcbt", Cache; Dcbtst = "dcbtst", Cache;
    Dcbz = "dcbz", Cache; DcbzL = "dcbz_l", Cache; Icbi = "icbi", Cache;
}

impl Opcode {
    /// True for XO-form arithmetic instructions that have an OE (overflow
    /// enable) variant.
    pub const fn has_oe(self) -> bool {
        use Opcode::*;
        matches!(
            self,
            Add | Addc
                | Adde
                | Addze
                | Addme
                | Subf
                | Subfc
                | Subfe
                | Subfze
                | Subfme
                | Neg
                | Mullw
                | Divw
                | Divwu
        )
    }

    /// True if the instruction has an Rc (record) bit that updates CR0/CR1.
    pub const fn has_rc(self) -> bool {
        use Category::*;
        use Opcode::*;
        match self {
            Andi | Andis | AddicRc | Stwcx => true, // always record
            Rlwinm | Rlwimi | Rlwnm => true,
            Cmp | Cmpi | Cmpl | Cmpli | Addi | Addis | Addic | Subfic | Mulli | Ori | Oris
            | Xori | Xoris => false,
            Fcmpu | Fcmpo | Mcrfs => false,
            PsCmpu0 | PsCmpo0 | PsCmpu1 | PsCmpo1 => false,
            _ => matches!(self.category(), Integer | Float | PairedSingle),
        }
    }
}

/// Decodes the opcode of `i`; `None` for invalid encodings.
pub(crate) fn decode_opcode(i: Instruction) -> Option<Opcode> {
    use Opcode::*;
    Some(match i.opcd() {
        3 => Twi,
        4 => decode_op4(i)?,
        7 => Mulli,
        8 => Subfic,
        10 => Cmpli,
        11 => Cmpi,
        12 => Addic,
        13 => AddicRc,
        14 => Addi,
        15 => Addis,
        16 => Bc,
        17 => {
            // sc requires bit 30 set; all other bits are reserved.
            if i.0 & 2 == 0 {
                return None;
            }
            Sc
        }
        18 => B,
        19 => decode_op19(i)?,
        20 => Rlwimi,
        21 => Rlwinm,
        23 => Rlwnm,
        24 => Ori,
        25 => Oris,
        26 => Xori,
        27 => Xoris,
        28 => Andi,
        29 => Andis,
        31 => decode_op31(i)?,
        32 => Lwz,
        33 => Lwzu,
        34 => Lbz,
        35 => Lbzu,
        36 => Stw,
        37 => Stwu,
        38 => Stb,
        39 => Stbu,
        40 => Lhz,
        41 => Lhzu,
        42 => Lha,
        43 => Lhau,
        44 => Sth,
        45 => Sthu,
        46 => Lmw,
        47 => Stmw,
        48 => Lfs,
        49 => Lfsu,
        50 => Lfd,
        51 => Lfdu,
        52 => Stfs,
        53 => Stfsu,
        54 => Stfd,
        55 => Stfdu,
        56 => PsqL,
        57 => PsqLu,
        59 => decode_op59(i)?,
        60 => PsqSt,
        61 => PsqStu,
        63 => decode_op63(i)?,
        _ => return None,
    })
}

fn decode_op4(i: Instruction) -> Option<Opcode> {
    use Opcode::*;
    // A-form (5-bit XO) first; those XO values never collide with the
    // 10-bit forms below (verified by the exhaustive uniqueness test).
    let a = match i.xo5() {
        10 => Some(PsSum0),
        11 => Some(PsSum1),
        12 => Some(PsMuls0),
        13 => Some(PsMuls1),
        14 => Some(PsMadds0),
        15 => Some(PsMadds1),
        18 => Some(PsDiv),
        20 => Some(PsSub),
        21 => Some(PsAdd),
        23 => Some(PsSel),
        24 => Some(PsRes),
        25 => Some(PsMul),
        26 => Some(PsRsqrte),
        28 => Some(PsMsub),
        29 => Some(PsMadd),
        30 => Some(PsNmsub),
        31 => Some(PsNmadd),
        _ => None,
    };
    if a.is_some() {
        return a;
    }
    match i.xo6() {
        6 => return Some(PsqLx),
        7 => return Some(PsqStx),
        38 => return Some(PsqLux),
        39 => return Some(PsqStux),
        _ => {}
    }
    Some(match i.xo10() {
        0 => PsCmpu0,
        32 => PsCmpo0,
        40 => PsNeg,
        64 => PsCmpu1,
        72 => PsMr,
        96 => PsCmpo1,
        136 => PsNabs,
        264 => PsAbs,
        528 => PsMerge00,
        560 => PsMerge01,
        592 => PsMerge10,
        624 => PsMerge11,
        1014 => DcbzL,
        _ => return None,
    })
}

fn decode_op19(i: Instruction) -> Option<Opcode> {
    use Opcode::*;
    Some(match i.xo10() {
        0 => Mcrf,
        16 => Bclr,
        33 => Crnor,
        50 => Rfi,
        129 => Crandc,
        150 => Isync,
        193 => Crxor,
        225 => Crnand,
        257 => Crand,
        289 => Creqv,
        417 => Crorc,
        449 => Cror,
        528 => Bcctr,
        _ => return None,
    })
}

fn decode_op31(i: Instruction) -> Option<Opcode> {
    use Opcode::*;
    let op = match i.xo10() {
        0 => Some(Cmp),
        4 => Some(Tw),
        19 => Some(Mfcr),
        20 => Some(Lwarx),
        23 => Some(Lwzx),
        24 => Some(Slw),
        26 => Some(Cntlzw),
        28 => Some(And),
        32 => Some(Cmpl),
        54 => Some(Dcbst),
        55 => Some(Lwzux),
        60 => Some(Andc),
        83 => Some(Mfmsr),
        86 => Some(Dcbf),
        87 => Some(Lbzx),
        119 => Some(Lbzux),
        124 => Some(Nor),
        144 => Some(Mtcrf),
        146 => Some(Mtmsr),
        150 => Some(Stwcx),
        151 => Some(Stwx),
        183 => Some(Stwux),
        210 => Some(Mtsr),
        215 => Some(Stbx),
        242 => Some(Mtsrin),
        246 => Some(Dcbtst),
        247 => Some(Stbux),
        278 => Some(Dcbt),
        279 => Some(Lhzx),
        284 => Some(Eqv),
        306 => Some(Tlbie),
        310 => Some(Eciwx),
        311 => Some(Lhzux),
        316 => Some(Xor),
        339 => Some(Mfspr),
        343 => Some(Lhax),
        371 => Some(Mftb),
        375 => Some(Lhaux),
        407 => Some(Sthx),
        412 => Some(Orc),
        438 => Some(Ecowx),
        439 => Some(Sthux),
        444 => Some(Or),
        467 => Some(Mtspr),
        470 => Some(Dcbi),
        476 => Some(Nand),
        512 => Some(Mcrxr),
        533 => Some(Lswx),
        534 => Some(Lwbrx),
        535 => Some(Lfsx),
        536 => Some(Srw),
        566 => Some(Tlbsync),
        567 => Some(Lfsux),
        595 => Some(Mfsr),
        597 => Some(Lswi),
        598 => Some(Sync),
        599 => Some(Lfdx),
        631 => Some(Lfdux),
        659 => Some(Mfsrin),
        661 => Some(Stswx),
        662 => Some(Stwbrx),
        663 => Some(Stfsx),
        695 => Some(Stfsux),
        725 => Some(Stswi),
        727 => Some(Stfdx),
        759 => Some(Stfdux),
        790 => Some(Lhbrx),
        792 => Some(Sraw),
        824 => Some(Srawi),
        854 => Some(Eieio),
        918 => Some(Sthbrx),
        922 => Some(Extsh),
        954 => Some(Extsb),
        982 => Some(Icbi),
        983 => Some(Stfiwx),
        1014 => Some(Dcbz),
        _ => None,
    };
    if op.is_some() {
        return op;
    }
    // XO-form arithmetic: 9-bit XO, bit 21 is OE.
    let op = match i.xo9() {
        8 => Subfc,
        10 => Addc,
        11 => Mulhwu,
        40 => Subf,
        75 => Mulhw,
        104 => Neg,
        136 => Subfe,
        138 => Adde,
        200 => Subfze,
        202 => Addze,
        232 => Subfme,
        234 => Addme,
        235 => Mullw,
        266 => Add,
        459 => Divwu,
        491 => Divw,
        _ => return None,
    };
    // mulhw/mulhwu have no OE form.
    if !op.has_oe() && i.oe() {
        return None;
    }
    Some(op)
}

fn decode_op59(i: Instruction) -> Option<Opcode> {
    use Opcode::*;
    Some(match i.xo5() {
        18 => Fdivs,
        20 => Fsubs,
        21 => Fadds,
        24 => Fres,
        25 => Fmuls,
        28 => Fmsubs,
        29 => Fmadds,
        30 => Fnmsubs,
        31 => Fnmadds,
        _ => return None,
    })
}

fn decode_op63(i: Instruction) -> Option<Opcode> {
    use Opcode::*;
    let a = match i.xo5() {
        18 => Some(Fdiv),
        20 => Some(Fsub),
        21 => Some(Fadd),
        23 => Some(Fsel),
        25 => Some(Fmul),
        26 => Some(Frsqrte),
        28 => Some(Fmsub),
        29 => Some(Fmadd),
        30 => Some(Fnmsub),
        31 => Some(Fnmadd),
        _ => None,
    };
    if a.is_some() {
        return a;
    }
    Some(match i.xo10() {
        0 => Fcmpu,
        12 => Frsp,
        14 => Fctiw,
        15 => Fctiwz,
        32 => Fcmpo,
        38 => Mtfsb1,
        40 => Fneg,
        64 => Mcrfs,
        70 => Mtfsb0,
        72 => Fmr,
        134 => Mtfsfi,
        136 => Fnabs,
        264 => Fabs,
        583 => Mffs,
        711 => Mtfsf,
        _ => return None,
    })
}
