//! PowerPC → IR lifting.
//!
//! Every lifted instruction must match the interpreter (`bn-ppc-interpreter`)
//! exactly; the AOT differential tests enforce this. Instructions not listed
//! in [`is_supported`] end the AOT block with a fallback exit so that the
//! interpreter executes them.

use bn_ppc_analysis::{branch_info, BlockEnd, Region, StopReason};
use bn_ppc_decoder::{rotate_mask, Decoded, Instruction, Opcode};
use bn_ppc_ir::{
    BinOp, Block, Builder, Cond, ExitReason, Function, GuestReg, MemSize, UnOp, Value,
};
use bn_ppc_registers::xer;
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiftError {
    pub pc: u32,
    pub message: String,
}

impl fmt::Display for LiftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "lift error at 0x{:08X}: {}", self.pc, self.message)
    }
}

impl std::error::Error for LiftError {}

/// Returns true if the lifter can translate `d` exactly.
pub fn is_supported(d: &Decoded) -> bool {
    use Opcode::*;
    let i = d.inst;
    match d.op {
        // XO-form arithmetic: the OE (overflow) forms are not lifted yet.
        Add | Addc | Adde | Addze | Addme | Subf | Subfc | Subfe | Subfze | Subfme | Neg
        | Mullw | Divw | Divwu => !i.oe(),
        Mulhw | Mulhwu | Addi | Addis | Addic | AddicRc | Subfic | Mulli => true,
        Andi | Andis | Ori | Oris | Xori | Xoris | And | Andc | Or | Orc | Xor | Nor | Nand
        | Eqv => true,
        Extsb | Extsh | Cntlzw | Rlwinm | Rlwimi | Rlwnm | Slw | Srw | Sraw | Srawi => true,
        Cmp | Cmpl | Cmpi | Cmpli => !i.cmp_l(),
        B | Bc | Bclr => true,
        // The decrementing form of bcctr is invalid.
        Bcctr => i.bo() & 4 != 0,
        Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor | Mcrf | Mfcr | Mtcrf => {
            true
        }
        Mfspr | Mtspr => matches!(i.spr(), 1 | 8 | 9),
        Lbz | Lbzu | Lbzx | Lbzux | Lhz | Lhzu | Lhzx | Lhzux | Lha | Lhau | Lhax | Lhaux | Lwz
        | Lwzu | Lwzx | Lwzux => true,
        Stb | Stbu | Stbx | Stbux | Sth | Sthu | Sthx | Sthux | Stw | Stwu | Stwx | Stwux => true,
        Lhbrx | Lwbrx | Sthbrx | Stwbrx => true,
        // No architecturally visible effect in BroadwayNative's memory model
        // (same as the interpreter).
        Sync | Isync | Eieio | Dcbt | Dcbtst | Dcbf | Dcbst => true,
        _ => false,
    }
}

struct Lifter<'f> {
    b: Builder<'f>,
    blocks: BTreeMap<u32, Block>,
    /// Number of guest instructions in the block being lifted (budget cost).
    block_len: u32,
}

/// Lifts a region into a fresh IR function named `name`.
pub fn lift(region: &Region, name: &str) -> Result<Function, LiftError> {
    let mut func = Function::new(name, region.entry);
    let entry = func.entry;
    let mut blocks = BTreeMap::new();
    for &addr in region.blocks.keys() {
        blocks.insert(addr, func.add_block(Some(addr)));
    }
    let mut l = Lifter {
        b: Builder::new(&mut func, entry),
        blocks,
        block_len: 0,
    };
    let first = *l.blocks.get(&region.entry).ok_or(LiftError {
        pc: region.entry,
        message: "entry block missing".into(),
    })?;
    l.b.jump(first);

    for (addr, gb) in &region.blocks {
        let irb = l.blocks[addr];
        l.b.switch_to(irb);
        l.block_len = gb.insts.len().max(1) as u32;
        for (pc, d) in &gb.insts {
            l.inst(*pc, d)?;
        }
        match gb.end {
            BlockEnd::Branch => {} // terminator emitted by the branch instruction
            BlockEnd::FallThrough(next) => {
                let t = l.blocks[&next];
                l.b.jump(t);
            }
            BlockEnd::Stop { at, reason } => {
                let why = match reason {
                    StopReason::Unsupported | StopReason::Undecodable => ExitReason::Fallback,
                    StopReason::Unreadable | StopReason::Limit => ExitReason::Branch,
                };
                l.b.exit_const(at, why);
            }
        }
    }
    Ok(func)
}

impl Lifter<'_> {
    fn c(&mut self, v: u32) -> Value {
        self.b.iconst(v)
    }
    fn gpr(&mut self, n: usize) -> Value {
        self.b.get(GuestReg::Gpr(n as u8))
    }
    fn set_gpr(&mut self, n: usize, v: Value) {
        self.b.set(GuestReg::Gpr(n as u8), v)
    }
    /// `(rA|0)`.
    fn ra0(&mut self, i: Instruction) -> Value {
        if i.ra() == 0 {
            self.c(0)
        } else {
            self.gpr(i.ra())
        }
    }
    fn bin(&mut self, op: BinOp, a: Value, b: Value) -> Value {
        self.b.binary(op, a, b)
    }
    fn not(&mut self, a: Value) -> Value {
        self.b.unary(UnOp::Not, a)
    }

    /// a + b + cin with carry out (each 0/1 as I32).
    fn add3(&mut self, a: Value, b: Value, cin: Value) -> (Value, Value) {
        let t = self.b.add(a, b);
        let c1 = self.b.icmp(Cond::Ult, t, a);
        let v = self.b.add(t, cin);
        let c2 = self.b.icmp(Cond::Ult, v, t);
        let ca = self.b.or(c1, c2);
        (v, ca)
    }

    fn get_ca(&mut self) -> Value {
        let x = self.b.get(GuestReg::Xer);
        let s = self.b.lshr_imm(x, 29);
        self.b.and_imm(s, 1)
    }

    fn set_ca(&mut self, ca: Value) {
        let x = self.b.get(GuestReg::Xer);
        let cleared = self.b.and_imm(x, !xer::CA);
        let bit = self.b.shl_imm(ca, 29);
        let nx = self.b.or(cleared, bit);
        self.b.set(GuestReg::Xer, nx);
    }

    /// Builds a 4-bit CR field from a comparison of `a` and `b`.
    fn compare_field(&mut self, a: Value, b: Value, signed: bool) -> Value {
        let (lt_c, gt_c) = if signed {
            (Cond::Slt, Cond::Sgt)
        } else {
            (Cond::Ult, Cond::Ugt)
        };
        let lt = self.b.icmp(lt_c, a, b);
        let gt = self.b.icmp(gt_c, a, b);
        let eq = self.b.icmp(Cond::Eq, a, b);
        let lt3 = self.b.shl_imm(lt, 3);
        let gt2 = self.b.shl_imm(gt, 2);
        let eq1 = self.b.shl_imm(eq, 1);
        let x = self.b.get(GuestReg::Xer);
        let so = self.b.lshr_imm(x, 31);
        let f = self.b.or(lt3, gt2);
        let f = self.b.or(f, eq1);
        self.b.or(f, so)
    }

    fn set_cr_field(&mut self, n: u32, field: Value) {
        let shift = 28 - 4 * n;
        let cr = self.b.get(GuestReg::Cr);
        let cleared = self.b.and_imm(cr, !(0xF << shift));
        let placed = self.b.shl_imm(field, shift);
        let ncr = self.b.or(cleared, placed);
        self.b.set(GuestReg::Cr, ncr);
    }

    fn record(&mut self, v: Value) {
        let zero = self.c(0);
        let f = self.compare_field(v, zero, true);
        self.set_cr_field(0, f);
    }

    fn cr_bit(&mut self, bit: u32) -> Value {
        let cr = self.b.get(GuestReg::Cr);
        let s = self.b.lshr_imm(cr, 31 - bit);
        self.b.and_imm(s, 1)
    }

    /// Emits a guest load and the fault check; returns the loaded value.
    fn load(&mut self, size: MemSize, addr: Value, pc: u32) -> Value {
        let v = self.b.load(size, addr);
        self.fault_check(pc);
        v
    }

    fn store(&mut self, size: MemSize, addr: Value, value: Value, pc: u32) {
        self.b.store(size, addr, value);
        self.fault_check(pc);
    }

    fn fault_check(&mut self, pc: u32) {
        let ok = self.b.new_block(None);
        let fault = self.b.new_block(None);
        self.b.check_fault(ok, fault);
        self.b.switch_to(fault);
        self.b.exit_const(pc, ExitReason::Fault);
        self.b.switch_to(ok);
    }

    /// Block that continues execution at `target` from a branch at `pc`:
    /// a region block (with a budget check on backward edges) or an exit.
    fn destination(&mut self, pc: u32, target: u32) -> Block {
        let saved = self.b.current;
        let dest = if let Some(&blk) = self.blocks.get(&target) {
            if target <= pc {
                // Backward edge: charge the budget, exit when exhausted.
                let check = self.b.new_block(None);
                let out = self.b.new_block(None);
                self.b.switch_to(check);
                let dc = self.b.get(GuestReg::Downcount);
                let cost = self.c(self.block_len);
                let ndc = self.bin(BinOp::Sub, dc, cost);
                self.b.set(GuestReg::Downcount, ndc);
                let zero = self.c(0);
                let expired = self.b.icmp(Cond::Sle, ndc, zero);
                self.b.branch(expired, out, blk);
                self.b.switch_to(out);
                self.b.exit_const(target, ExitReason::Budget);
                check
            } else {
                blk
            }
        } else {
            let out = self.b.new_block(None);
            self.b.switch_to(out);
            self.b.exit_const(target, ExitReason::Branch);
            out
        };
        self.b.switch_to(saved);
        dest
    }

    /// Exit block with a dynamic target.
    fn exit_block(&mut self, target: Value) -> Block {
        let saved = self.b.current;
        let out = self.b.new_block(None);
        self.b.switch_to(out);
        self.b.exit(target, ExitReason::Branch);
        self.b.switch_to(saved);
        out
    }

    /// Evaluates BO/BI. Returns `None` for "always taken".
    fn branch_cond(&mut self, i: Instruction) -> Option<Value> {
        let bo = i.bo();
        let mut cond: Option<Value> = None;
        if bo & 4 == 0 {
            let ctr = self.b.get(GuestReg::Ctr);
            let one = self.c(1);
            let nctr = self.bin(BinOp::Sub, ctr, one);
            self.b.set(GuestReg::Ctr, nctr);
            let zero = self.c(0);
            let c = if bo & 2 != 0 { Cond::Eq } else { Cond::Ne };
            cond = Some(self.b.icmp(c, nctr, zero));
        }
        if bo & 16 == 0 {
            let bit = self.cr_bit(i.bi());
            let zero = self.c(0);
            let c = if bo & 8 != 0 { Cond::Ne } else { Cond::Eq };
            let ok = self.b.icmp(c, bit, zero);
            cond = Some(match cond {
                Some(prev) => self.bin(BinOp::And, prev, ok),
                None => ok,
            });
        }
        cond
    }

    fn branch_to(&mut self, cond: Option<Value>, taken: Block, not_taken: Block) {
        match cond {
            None => self.b.jump(taken),
            Some(_) if taken == not_taken => self.b.jump(taken),
            Some(c) => self.b.branch(c, taken, not_taken),
        }
    }

    fn inst(&mut self, pc: u32, d: &Decoded) -> Result<(), LiftError> {
        use Opcode::*;
        let i = d.inst;
        match d.op {
            Addi | Addis => {
                let a = self.ra0(i);
                let imm = if d.op == Addi {
                    i.simm() as u32
                } else {
                    i.uimm() << 16
                };
                let v = self.b.add_imm(a, imm);
                self.set_gpr(i.rd(), v);
            }
            Addic | AddicRc => {
                let a = self.gpr(i.ra());
                let imm = self.c(i.simm() as u32);
                let zero = self.c(0);
                let (v, ca) = self.add3(a, imm, zero);
                self.set_gpr(i.rd(), v);
                self.set_ca(ca);
                if d.op == AddicRc {
                    self.record(v);
                }
            }
            Subfic => {
                let a = self.gpr(i.ra());
                let na = self.not(a);
                let imm = self.c(i.simm() as u32);
                let one = self.c(1);
                let (v, ca) = self.add3(na, imm, one);
                self.set_gpr(i.rd(), v);
                self.set_ca(ca);
            }
            Mulli => {
                let a = self.gpr(i.ra());
                let imm = self.c(i.simm() as u32);
                let v = self.bin(BinOp::Mul, a, imm);
                self.set_gpr(i.rd(), v);
            }
            Add | Subf | Neg | Mullw | Mulhw | Mulhwu | Divw | Divwu => {
                let a = self.gpr(i.ra());
                let v = if d.op == Neg {
                    self.b.unary(UnOp::Neg, a)
                } else {
                    let b = self.gpr(i.rb());
                    match d.op {
                        Add => self.bin(BinOp::Add, a, b),
                        Subf => self.bin(BinOp::Sub, b, a),
                        Mullw => self.bin(BinOp::Mul, a, b),
                        Mulhw => self.bin(BinOp::MulHiS, a, b),
                        Mulhwu => self.bin(BinOp::MulHiU, a, b),
                        Divw => self.bin(BinOp::DivS, a, b),
                        _ => self.bin(BinOp::DivU, a, b),
                    }
                };
                self.set_gpr(i.rd(), v);
                if i.rc() {
                    self.record(v);
                }
            }
            Addc | Adde | Addze | Addme | Subfc | Subfe | Subfze | Subfme => {
                let a = self.gpr(i.ra());
                let x = if matches!(d.op, Subfc | Subfe | Subfze | Subfme) {
                    self.not(a)
                } else {
                    a
                };
                let y = match d.op {
                    Addc | Adde | Subfc | Subfe => self.gpr(i.rb()),
                    Addze | Subfze => self.c(0),
                    _ => self.c(u32::MAX),
                };
                let cin = match d.op {
                    Addc => self.c(0),
                    Subfc => self.c(1),
                    _ => self.get_ca(),
                };
                let (v, ca) = self.add3(x, y, cin);
                self.set_gpr(i.rd(), v);
                self.set_ca(ca);
                if i.rc() {
                    self.record(v);
                }
            }
            Andi | Andis | Ori | Oris | Xori | Xoris => {
                let s = self.gpr(i.rs());
                let (op, imm) = match d.op {
                    Andi => (BinOp::And, i.uimm()),
                    Andis => (BinOp::And, i.uimm() << 16),
                    Ori => (BinOp::Or, i.uimm()),
                    Oris => (BinOp::Or, i.uimm() << 16),
                    Xori => (BinOp::Xor, i.uimm()),
                    _ => (BinOp::Xor, i.uimm() << 16),
                };
                let c = self.c(imm);
                let v = self.bin(op, s, c);
                self.set_gpr(i.ra(), v);
                if matches!(d.op, Andi | Andis) {
                    self.record(v);
                }
            }
            And | Andc | Or | Orc | Xor | Nor | Nand | Eqv | Slw | Srw | Sraw => {
                let s = self.gpr(i.rs());
                let b = self.gpr(i.rb());
                let v = match d.op {
                    And => self.bin(BinOp::And, s, b),
                    Andc => {
                        let nb = self.not(b);
                        self.bin(BinOp::And, s, nb)
                    }
                    Or => self.bin(BinOp::Or, s, b),
                    Orc => {
                        let nb = self.not(b);
                        self.bin(BinOp::Or, s, nb)
                    }
                    Xor => self.bin(BinOp::Xor, s, b),
                    Nor => {
                        let t = self.bin(BinOp::Or, s, b);
                        self.not(t)
                    }
                    Nand => {
                        let t = self.bin(BinOp::And, s, b);
                        self.not(t)
                    }
                    Eqv => {
                        let t = self.bin(BinOp::Xor, s, b);
                        self.not(t)
                    }
                    Slw | Srw => {
                        let n = self.b.and_imm(b, 0x3F);
                        self.bin(if d.op == Slw { BinOp::Shl } else { BinOp::LShr }, s, n)
                    }
                    _ => {
                        let n = self.b.and_imm(b, 0x3F);
                        self.sra(s, n)
                    }
                };
                self.set_gpr(i.ra(), v);
                if i.rc() {
                    self.record(v);
                }
            }
            Srawi => {
                let s = self.gpr(i.rs());
                let n = self.c(i.sh());
                let v = self.sra(s, n);
                self.set_gpr(i.ra(), v);
                if i.rc() {
                    self.record(v);
                }
            }
            Extsb | Extsh | Cntlzw => {
                let s = self.gpr(i.rs());
                let op = match d.op {
                    Extsb => UnOp::Sext8,
                    Extsh => UnOp::Sext16,
                    _ => UnOp::Clz,
                };
                let v = self.b.unary(op, s);
                self.set_gpr(i.ra(), v);
                if i.rc() {
                    self.record(v);
                }
            }
            Rlwinm | Rlwnm | Rlwimi => {
                let s = self.gpr(i.rs());
                let n = if d.op == Rlwnm {
                    self.gpr(i.rb())
                } else {
                    self.c(i.sh())
                };
                let rot = self.bin(BinOp::Rotl, s, n);
                let m = rotate_mask(i.mb(), i.me());
                let masked = self.b.and_imm(rot, m);
                let v = if d.op == Rlwimi {
                    let a = self.gpr(i.ra());
                    let keep = self.b.and_imm(a, !m);
                    self.b.or(masked, keep)
                } else {
                    masked
                };
                self.set_gpr(i.ra(), v);
                if i.rc() {
                    self.record(v);
                }
            }
            Cmp | Cmpl | Cmpi | Cmpli => {
                let a = self.gpr(i.ra());
                let b = match d.op {
                    Cmp | Cmpl => self.gpr(i.rb()),
                    Cmpi => self.c(i.simm() as u32),
                    _ => self.c(i.uimm()),
                };
                let f = self.compare_field(a, b, matches!(d.op, Cmp | Cmpi));
                self.set_cr_field(i.crfd(), f);
            }
            Crand | Crandc | Creqv | Crnand | Crnor | Cror | Crorc | Crxor => {
                let a = self.cr_bit(i.ra() as u32);
                let b = self.cr_bit(i.rb() as u32);
                let one = self.c(1);
                let r = match d.op {
                    Crand => self.bin(BinOp::And, a, b),
                    Crandc => {
                        let nb = self.bin(BinOp::Xor, b, one);
                        self.bin(BinOp::And, a, nb)
                    }
                    Creqv => {
                        let t = self.bin(BinOp::Xor, a, b);
                        self.bin(BinOp::Xor, t, one)
                    }
                    Crnand => {
                        let t = self.bin(BinOp::And, a, b);
                        self.bin(BinOp::Xor, t, one)
                    }
                    Crnor => {
                        let t = self.bin(BinOp::Or, a, b);
                        self.bin(BinOp::Xor, t, one)
                    }
                    Cror => self.bin(BinOp::Or, a, b),
                    Crorc => {
                        let nb = self.bin(BinOp::Xor, b, one);
                        self.bin(BinOp::Or, a, nb)
                    }
                    _ => self.bin(BinOp::Xor, a, b),
                };
                let shift = 31 - i.rd() as u32;
                let cr = self.b.get(GuestReg::Cr);
                let cleared = self.b.and_imm(cr, !(1 << shift));
                let placed = self.b.shl_imm(r, shift);
                let ncr = self.b.or(cleared, placed);
                self.b.set(GuestReg::Cr, ncr);
            }
            Mcrf => {
                let cr = self.b.get(GuestReg::Cr);
                let s = self.b.lshr_imm(cr, 28 - 4 * i.crfs());
                let f = self.b.and_imm(s, 0xF);
                self.set_cr_field(i.crfd(), f);
            }
            Mfcr => {
                let cr = self.b.get(GuestReg::Cr);
                self.set_gpr(i.rd(), cr);
            }
            Mtcrf => {
                let mut mask = 0u32;
                for f in 0..8 {
                    if i.crm() & (0x80 >> f) != 0 {
                        mask |= 0xF << (28 - 4 * f);
                    }
                }
                let cr = self.b.get(GuestReg::Cr);
                let s = self.gpr(i.rs());
                let keep = self.b.and_imm(cr, !mask);
                let new = self.b.and_imm(s, mask);
                let ncr = self.b.or(keep, new);
                self.b.set(GuestReg::Cr, ncr);
            }
            Mfspr => {
                let v = match i.spr() {
                    1 => self.b.get(GuestReg::Xer),
                    8 => self.b.get(GuestReg::Lr),
                    _ => self.b.get(GuestReg::Ctr),
                };
                self.set_gpr(i.rd(), v);
            }
            Mtspr => {
                let s = self.gpr(i.rs());
                match i.spr() {
                    1 => {
                        let v = self.b.and_imm(s, xer::MASK);
                        self.b.set(GuestReg::Xer, v);
                    }
                    8 => self.b.set(GuestReg::Lr, s),
                    _ => self.b.set(GuestReg::Ctr, s),
                }
            }
            Lbz | Lbzu | Lbzx | Lbzux | Lhz | Lhzu | Lhzx | Lhzux | Lha | Lhau | Lhax | Lhaux
            | Lwz | Lwzu | Lwzx | Lwzux | Lhbrx | Lwbrx => {
                let (ea, update) = self.ea(d.op, i);
                let size = match d.op {
                    Lbz | Lbzu | Lbzx | Lbzux => MemSize::U8,
                    Lwz | Lwzu | Lwzx | Lwzux | Lwbrx => MemSize::U32,
                    _ => MemSize::U16,
                };
                let raw = self.load(size, ea, pc);
                let v = match d.op {
                    Lha | Lhau | Lhax | Lhaux => self.b.unary(UnOp::Sext16, raw),
                    Lhbrx => self.b.unary(UnOp::Bswap16, raw),
                    Lwbrx => self.b.unary(UnOp::Bswap32, raw),
                    _ => raw,
                };
                self.set_gpr(i.rd(), v);
                if update {
                    self.set_gpr(i.ra(), ea);
                }
            }
            Stb | Stbu | Stbx | Stbux | Sth | Sthu | Sthx | Sthux | Stw | Stwu | Stwx | Stwux
            | Sthbrx | Stwbrx => {
                let (ea, update) = self.ea(d.op, i);
                let s = self.gpr(i.rs());
                let (size, v) = match d.op {
                    Stb | Stbu | Stbx | Stbux => (MemSize::U8, s),
                    Sth | Sthu | Sthx | Sthux => (MemSize::U16, s),
                    Sthbrx => (MemSize::U16, self.b.unary(UnOp::Bswap16, s)),
                    Stwbrx => (MemSize::U32, self.b.unary(UnOp::Bswap32, s)),
                    _ => (MemSize::U32, s),
                };
                self.store(size, ea, v, pc);
                if update {
                    self.set_gpr(i.ra(), ea);
                }
            }
            Sync | Isync | Eieio | Dcbt | Dcbtst | Dcbf | Dcbst => {}
            B | Bc | Bclr | Bcctr => self.branch(pc, d)?,
            op => {
                return Err(LiftError {
                    pc,
                    message: format!("{} passed is_supported but has no lifter", op.mnemonic()),
                })
            }
        }
        Ok(())
    }

    /// Arithmetic shift right with XER[CA] update (sraw/srawi semantics).
    fn sra(&mut self, s: Value, n: Value) -> Value {
        let v = self.bin(BinOp::AShr, s, n);
        let ones = self.c(u32::MAX);
        let kept = self.bin(BinOp::Shl, ones, n);
        let lost_mask = self.not(kept);
        let lost = self.bin(BinOp::And, s, lost_mask);
        let zero = self.c(0);
        let any_lost = self.b.icmp(Cond::Ne, lost, zero);
        let neg = self.b.icmp(Cond::Slt, s, zero);
        let ca = self.bin(BinOp::And, any_lost, neg);
        self.set_ca(ca);
        v
    }

    /// Effective address of a load/store and whether rA is updated.
    fn ea(&mut self, op: Opcode, i: Instruction) -> (Value, bool) {
        use Opcode::*;
        match op {
            Lbz | Lhz | Lha | Lwz | Stb | Sth | Stw => {
                let a = self.ra0(i);
                (self.b.add_imm(a, i.simm() as u32), false)
            }
            Lbzu | Lhzu | Lhau | Lwzu | Stbu | Sthu | Stwu => {
                let a = self.gpr(i.ra());
                (self.b.add_imm(a, i.simm() as u32), true)
            }
            Lbzux | Lhzux | Lhaux | Lwzux | Stbux | Sthux | Stwux => {
                let a = self.gpr(i.ra());
                let b = self.gpr(i.rb());
                (self.b.add(a, b), true)
            }
            _ => {
                let a = self.ra0(i);
                let b = self.gpr(i.rb());
                (self.b.add(a, b), false)
            }
        }
    }

    fn branch(&mut self, pc: u32, d: &Decoded) -> Result<(), LiftError> {
        let i = d.inst;
        let next = pc.wrapping_add(4);
        let (target, conditional, link) = branch_info(pc, d).expect("branch instruction");
        // The not-taken path: inside the region for conditional non-linking
        // branches, otherwise an exit to the return address.
        let fallthrough = |l: &mut Self| -> Block {
            if conditional && !link {
                l.destination(pc, next)
            } else {
                let saved = l.b.current;
                let out = l.b.new_block(None);
                l.b.switch_to(out);
                l.b.exit_const(next, ExitReason::Branch);
                l.b.switch_to(saved);
                out
            }
        };
        match d.op {
            Opcode::B | Opcode::Bc => {
                let target = target.expect("direct branch");
                let cond = if d.op == Opcode::Bc {
                    self.branch_cond(i)
                } else {
                    None
                };
                if link {
                    let r = self.c(next);
                    self.b.set(GuestReg::Lr, r);
                }
                let taken = if link {
                    let saved = self.b.current;
                    let out = self.b.new_block(None);
                    self.b.switch_to(out);
                    self.b.exit_const(target, ExitReason::Branch);
                    self.b.switch_to(saved);
                    out
                } else {
                    self.destination(pc, target)
                };
                let not_taken = if cond.is_some() {
                    fallthrough(self)
                } else {
                    taken
                };
                self.branch_to(cond, taken, not_taken);
            }
            _ => {
                // bclr / bcctr: read the target before LR is updated.
                let src = if d.op == Opcode::Bclr {
                    self.b.get(GuestReg::Lr)
                } else {
                    self.b.get(GuestReg::Ctr)
                };
                let tgt = self.b.and_imm(src, !3);
                let cond = self.branch_cond(i);
                if link {
                    let r = self.c(next);
                    self.b.set(GuestReg::Lr, r);
                }
                let taken = self.exit_block(tgt);
                let not_taken = if cond.is_some() {
                    fallthrough(self)
                } else {
                    taken
                };
                self.branch_to(cond, taken, not_taken);
            }
        }
        Ok(())
    }
}
