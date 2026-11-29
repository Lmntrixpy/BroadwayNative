//! # bn-ppc-ir
//!
//! BroadwayNative's intermediate representation for ahead-of-time
//! compilation of Broadway (PowerPC) code.
//!
//! * A [`Function`] is a control-flow graph of basic blocks.
//! * Each instruction defines at most one SSA [`Value`]; the value id *is* the
//!   instruction id.
//! * Blocks start with phi nodes, contain ordinary instructions and end with
//!   exactly one [`Terminator`].
//! * Guest registers are accessed with [`InstKind::GetReg`] /
//!   [`InstKind::SetReg`]. The front end emits these freely; the
//!   SSA-construction pass in `bn-ppc-optimizer` promotes them to SSA values
//!   and phi nodes.
//! * Guest memory is accessed with `Load`/`Store`, which may fault. A memory
//!   instruction must be the last instruction of its block, followed by a
//!   [`Terminator::CheckFault`] (enforced by the verifier).
//!
//! The IR is independent of the AArch64 back end. Its semantics are defined
//! by [`eval`], a reference evaluator used in tests.

mod cfg;
pub mod eval;
mod print;
mod verify;

pub use cfg::{Cfg, DomTree};
pub use verify::{verify, VerifyError};

use std::fmt;

/// An SSA value (equal to the id of the instruction that defines it).
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Value(pub u32);

/// A basic block id.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Block(pub u32);

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.0)
    }
}
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "v{}", self.0)
    }
}
impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "b{}", self.0)
    }
}
impl fmt::Display for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "b{}", self.0)
    }
}

/// Value types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Type {
    I32,
    F64,
}

/// Guest architectural registers visible to the IR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GuestReg {
    Gpr(u8),
    Lr,
    Ctr,
    Cr,
    Xer,
    /// Emulator execution budget (`CpuState::downcount`).
    Downcount,
    /// Floating-point register `n`, half 0 (ps0) or 1 (ps1).
    Fpr(u8, u8),
}

impl GuestReg {
    pub fn ty(self) -> Type {
        match self {
            GuestReg::Fpr(..) => Type::F64,
            _ => Type::I32,
        }
    }
}

impl fmt::Display for GuestReg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GuestReg::Gpr(n) => write!(f, "r{n}"),
            GuestReg::Lr => write!(f, "lr"),
            GuestReg::Ctr => write!(f, "ctr"),
            GuestReg::Cr => write!(f, "cr"),
            GuestReg::Xer => write!(f, "xer"),
            GuestReg::Downcount => write!(f, "downcount"),
            GuestReg::Fpr(n, h) => write!(f, "f{n}.ps{h}"),
        }
    }
}

/// Memory access width. Loads zero-extend to `I32`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemSize {
    U8,
    U16,
    U32,
}

impl MemSize {
    pub fn bytes(self) -> u32 {
        match self {
            MemSize::U8 => 1,
            MemSize::U16 => 2,
            MemSize::U32 => 4,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnOp {
    Not,
    Neg,
    /// Count leading zeros (32 for zero).
    Clz,
    Sext8,
    Sext16,
    /// Byte-swap the low 16 bits (upper 16 bits become zero).
    Bswap16,
    Bswap32,
    FNeg,
    FAbs,
}

/// Binary operations. Integer ops are 32-bit and total (no UB):
/// * `Shl`/`LShr` with an amount ≥ 32 yield 0; `AShr` yields the sign fill.
/// * `Rotl` rotates by `amount mod 32`.
/// * `DivS`: `b == 0` or `MIN / -1` → `-1` if `a < 0`, else `0`.
/// * `DivU`: `b == 0` → `0`.
/// * `MulHiS`/`MulHiU`: upper 32 bits of the 64-bit product.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    MulHiS,
    MulHiU,
    DivS,
    DivU,
    And,
    Or,
    Xor,
    Shl,
    LShr,
    AShr,
    Rotl,
    FAdd,
    FSub,
    FMul,
    FDiv,
}

impl BinOp {
    pub fn is_float(self) -> bool {
        matches!(self, BinOp::FAdd | BinOp::FSub | BinOp::FMul | BinOp::FDiv)
    }
    pub fn is_commutative(self) -> bool {
        matches!(
            self,
            BinOp::Add
                | BinOp::Mul
                | BinOp::MulHiS
                | BinOp::MulHiU
                | BinOp::And
                | BinOp::Or
                | BinOp::Xor
        )
    }
}

/// Integer comparison producing `I32` 0 or 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cond {
    Eq,
    Ne,
    Ult,
    Ule,
    Ugt,
    Uge,
    Slt,
    Sle,
    Sgt,
    Sge,
}

impl Cond {
    pub fn eval(self, a: u32, b: u32) -> bool {
        let (sa, sb) = (a as i32, b as i32);
        match self {
            Cond::Eq => a == b,
            Cond::Ne => a != b,
            Cond::Ult => a < b,
            Cond::Ule => a <= b,
            Cond::Ugt => a > b,
            Cond::Uge => a >= b,
            Cond::Slt => sa < sb,
            Cond::Sle => sa <= sb,
            Cond::Sgt => sa > sb,
            Cond::Sge => sa >= sb,
        }
    }
}

/// Why a function returns to the dispatcher. The numeric value is the
/// native return code (part of the AOT ABI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ExitReason {
    /// Control left the region normally; continue at the exit PC.
    Branch = 0,
    /// The instruction at the exit PC is not compiled; interpret it.
    Fallback = 1,
    /// A memory access at the exit PC faulted; re-execute it in the
    /// interpreter, which raises the precise exception (or error).
    Fault = 2,
    /// The execution budget (downcount) ran out at a loop back-edge.
    Budget = 3,
}

impl ExitReason {
    pub fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            0 => ExitReason::Branch,
            1 => ExitReason::Fallback,
            2 => ExitReason::Fault,
            3 => ExitReason::Budget,
            _ => return None,
        })
    }
}

/// Instruction kinds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum InstKind {
    /// Constant. For `F64`, the payload is the IEEE bit pattern.
    Const(u64),
    GetReg(GuestReg),
    SetReg(GuestReg, Value),
    Unary(UnOp, Value),
    Binary(BinOp, Value, Value),
    Icmp(Cond, Value, Value),
    /// `cond != 0 ? a : b`.
    Select(Value, Value, Value),
    /// Big-endian guest load from an effective address; zero-extended.
    Load(MemSize, Value),
    /// Big-endian guest store: `Store(size, addr, value)`.
    Store(MemSize, Value, Value),
    /// Phi node: one incoming value per predecessor.
    Phi(Vec<(Block, Value)>),
}

impl InstKind {
    /// Operands in a fixed order.
    pub fn operands(&self) -> Vec<Value> {
        match self {
            InstKind::Const(_) | InstKind::GetReg(_) => vec![],
            InstKind::SetReg(_, v) | InstKind::Unary(_, v) | InstKind::Load(_, v) => vec![*v],
            InstKind::Binary(_, a, b) | InstKind::Icmp(_, a, b) | InstKind::Store(_, a, b) => {
                vec![*a, *b]
            }
            InstKind::Select(c, a, b) => vec![*c, *a, *b],
            InstKind::Phi(inc) => inc.iter().map(|(_, v)| *v).collect(),
        }
    }

    /// Rewrites every operand with `f`.
    pub fn map_operands(&mut self, mut f: impl FnMut(Value) -> Value) {
        match self {
            InstKind::Const(_) | InstKind::GetReg(_) => {}
            InstKind::SetReg(_, v) | InstKind::Unary(_, v) | InstKind::Load(_, v) => *v = f(*v),
            InstKind::Binary(_, a, b) | InstKind::Icmp(_, a, b) | InstKind::Store(_, a, b) => {
                *a = f(*a);
                *b = f(*b);
            }
            InstKind::Select(c, a, b) => {
                *c = f(*c);
                *a = f(*a);
                *b = f(*b);
            }
            InstKind::Phi(inc) => {
                for (_, v) in inc {
                    *v = f(*v);
                }
            }
        }
    }

    /// True if the instruction must not be removed even when unused.
    pub fn has_side_effects(&self) -> bool {
        matches!(
            self,
            InstKind::SetReg(..) | InstKind::Load(..) | InstKind::Store(..)
        )
    }

    /// True for memory accesses (which may fault).
    pub fn is_memory(&self) -> bool {
        matches!(self, InstKind::Load(..) | InstKind::Store(..))
    }

    /// True if the instruction is a pure function of its operands
    /// (eligible for CSE and dead-code elimination).
    pub fn is_pure(&self) -> bool {
        matches!(
            self,
            InstKind::Const(_)
                | InstKind::Unary(..)
                | InstKind::Binary(..)
                | InstKind::Icmp(..)
                | InstKind::Select(..)
        )
    }
}

/// Block terminators.
#[derive(Debug, Clone, PartialEq)]
pub enum Terminator {
    /// Placeholder while a block is being built. Invalid in finished IR.
    None,
    Jump(Block),
    Branch {
        cond: Value,
        then_block: Block,
        else_block: Block,
    },
    /// Must follow a memory instruction: continue at `ok`, or at `fault`
    /// if that access faulted.
    CheckFault {
        ok: Block,
        fault: Block,
    },
    /// Return to the dispatcher with the next guest PC.
    Exit {
        pc: Value,
        reason: ExitReason,
    },
}

impl Terminator {
    pub fn successors(&self) -> Vec<Block> {
        match self {
            Terminator::None | Terminator::Exit { .. } => vec![],
            Terminator::Jump(b) => vec![*b],
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => vec![*then_block, *else_block],
            Terminator::CheckFault { ok, fault } => vec![*ok, *fault],
        }
    }

    pub fn operands(&self) -> Vec<Value> {
        match self {
            Terminator::Branch { cond, .. } => vec![*cond],
            Terminator::Exit { pc, .. } => vec![*pc],
            _ => vec![],
        }
    }

    pub fn map_operands(&mut self, mut f: impl FnMut(Value) -> Value) {
        match self {
            Terminator::Branch { cond, .. } => *cond = f(*cond),
            Terminator::Exit { pc, .. } => *pc = f(*pc),
            _ => {}
        }
    }

    pub fn map_successors(&mut self, mut f: impl FnMut(Block) -> Block) {
        match self {
            Terminator::Jump(b) => *b = f(*b),
            Terminator::Branch {
                then_block,
                else_block,
                ..
            } => {
                *then_block = f(*then_block);
                *else_block = f(*else_block);
            }
            Terminator::CheckFault { ok, fault } => {
                *ok = f(*ok);
                *fault = f(*fault);
            }
            _ => {}
        }
    }
}

/// Instruction storage.
#[derive(Debug, Clone, PartialEq)]
pub struct InstData {
    pub kind: InstKind,
    /// Result type; `None` for instructions without a result.
    pub ty: Option<Type>,
    /// Block that contains the instruction.
    pub block: Block,
}

/// Block storage.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockData {
    pub phis: Vec<Value>,
    pub insts: Vec<Value>,
    pub term: Terminator,
    /// Guest address this block corresponds to, if any (for debugging).
    pub guest_addr: Option<u32>,
    /// Removed blocks stay in the arena but are ignored everywhere.
    pub removed: bool,
}

/// A compilation unit: one guest code region.
#[derive(Debug, Clone, PartialEq)]
pub struct Function {
    pub name: String,
    /// Guest address of the region entry.
    pub guest_entry: u32,
    pub entry: Block,
    pub blocks: Vec<BlockData>,
    pub insts: Vec<InstData>,
}

impl Function {
    /// Creates a function with an empty entry block.
    pub fn new(name: impl Into<String>, guest_entry: u32) -> Self {
        let mut f = Self {
            name: name.into(),
            guest_entry,
            entry: Block(0),
            blocks: Vec::new(),
            insts: Vec::new(),
        };
        f.entry = f.add_block(None);
        f
    }

    pub fn add_block(&mut self, guest_addr: Option<u32>) -> Block {
        self.blocks.push(BlockData {
            phis: Vec::new(),
            insts: Vec::new(),
            term: Terminator::None,
            guest_addr,
            removed: false,
        });
        Block(self.blocks.len() as u32 - 1)
    }

    pub fn block(&self, b: Block) -> &BlockData {
        &self.blocks[b.0 as usize]
    }

    pub fn block_mut(&mut self, b: Block) -> &mut BlockData {
        &mut self.blocks[b.0 as usize]
    }

    pub fn inst(&self, v: Value) -> &InstData {
        &self.insts[v.0 as usize]
    }

    pub fn inst_mut(&mut self, v: Value) -> &mut InstData {
        &mut self.insts[v.0 as usize]
    }

    /// Iterator over live block ids in creation order.
    pub fn block_ids(&self) -> impl Iterator<Item = Block> + '_ {
        self.blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.removed)
            .map(|(i, _)| Block(i as u32))
    }

    /// Creates an instruction (not yet placed in any block's list).
    pub fn create_inst(&mut self, block: Block, kind: InstKind, ty: Option<Type>) -> Value {
        self.insts.push(InstData { kind, ty, block });
        Value(self.insts.len() as u32 - 1)
    }

    /// Appends an instruction to `block`.
    pub fn append(&mut self, block: Block, kind: InstKind, ty: Option<Type>) -> Value {
        let v = self.create_inst(block, kind, ty);
        self.block_mut(block).insts.push(v);
        v
    }

    /// Adds an (initially empty) phi node at the start of `block`.
    pub fn add_phi(&mut self, block: Block, ty: Type) -> Value {
        let v = self.create_inst(block, InstKind::Phi(Vec::new()), Some(ty));
        self.block_mut(block).phis.push(v);
        v
    }

    pub fn set_term(&mut self, block: Block, term: Terminator) {
        self.block_mut(block).term = term;
    }

    pub fn ty(&self, v: Value) -> Option<Type> {
        self.inst(v).ty
    }

    /// Constant value of `v`, if it is a `Const` instruction.
    pub fn as_const(&self, v: Value) -> Option<u64> {
        match self.inst(v).kind {
            InstKind::Const(c) => Some(c),
            _ => None,
        }
    }

    /// Rewrites every operand (instructions and terminators) through `f`.
    pub fn map_all_operands(&mut self, mut f: impl FnMut(Value) -> Value) {
        let blocks: Vec<Block> = self.block_ids().collect();
        for b in blocks {
            let ids: Vec<Value> = {
                let bd = self.block(b);
                bd.phis.iter().chain(bd.insts.iter()).copied().collect()
            };
            for v in ids {
                self.insts[v.0 as usize].kind.map_operands(&mut f);
            }
            self.blocks[b.0 as usize].term.map_operands(&mut f);
        }
    }

    /// Replaces values according to `map` (following chains), everywhere.
    pub fn replace_values(&mut self, map: &std::collections::HashMap<Value, Value>) {
        if map.is_empty() {
            return;
        }
        let resolve = |mut v: Value| {
            let mut guard = 0;
            while let Some(&n) = map.get(&v) {
                if n == v || guard > 10_000 {
                    break;
                }
                v = n;
                guard += 1;
            }
            v
        };
        self.map_all_operands(resolve);
    }

    /// Number of live instructions (phis + instructions) in all live blocks.
    pub fn live_inst_count(&self) -> usize {
        self.block_ids()
            .map(|b| self.block(b).phis.len() + self.block(b).insts.len())
            .sum()
    }
}

/// Convenience builder that tracks a current insertion block.
#[derive(Debug)]
pub struct Builder<'f> {
    pub func: &'f mut Function,
    pub current: Block,
}

impl<'f> Builder<'f> {
    pub fn new(func: &'f mut Function, at: Block) -> Self {
        Self { func, current: at }
    }

    pub fn switch_to(&mut self, b: Block) {
        self.current = b;
    }

    pub fn new_block(&mut self, guest_addr: Option<u32>) -> Block {
        self.func.add_block(guest_addr)
    }

    fn push(&mut self, kind: InstKind, ty: Option<Type>) -> Value {
        self.func.append(self.current, kind, ty)
    }

    pub fn iconst(&mut self, c: u32) -> Value {
        self.push(InstKind::Const(c as u64), Some(Type::I32))
    }
    pub fn fconst(&mut self, c: f64) -> Value {
        self.push(InstKind::Const(c.to_bits()), Some(Type::F64))
    }
    pub fn get(&mut self, r: GuestReg) -> Value {
        self.push(InstKind::GetReg(r), Some(r.ty()))
    }
    pub fn set(&mut self, r: GuestReg, v: Value) {
        self.push(InstKind::SetReg(r, v), None);
    }
    pub fn unary(&mut self, op: UnOp, a: Value) -> Value {
        let ty = if matches!(op, UnOp::FNeg | UnOp::FAbs) {
            Type::F64
        } else {
            Type::I32
        };
        self.push(InstKind::Unary(op, a), Some(ty))
    }
    pub fn binary(&mut self, op: BinOp, a: Value, b: Value) -> Value {
        let ty = if op.is_float() { Type::F64 } else { Type::I32 };
        self.push(InstKind::Binary(op, a, b), Some(ty))
    }
    pub fn icmp(&mut self, c: Cond, a: Value, b: Value) -> Value {
        self.push(InstKind::Icmp(c, a, b), Some(Type::I32))
    }
    pub fn select(&mut self, c: Value, a: Value, b: Value) -> Value {
        let ty = self.func.ty(a);
        self.push(InstKind::Select(c, a, b), ty)
    }
    pub fn load(&mut self, size: MemSize, addr: Value) -> Value {
        self.push(InstKind::Load(size, addr), Some(Type::I32))
    }
    pub fn store(&mut self, size: MemSize, addr: Value, value: Value) {
        self.push(InstKind::Store(size, addr, value), None);
    }

    // Small helpers used heavily by the front end.
    pub fn add(&mut self, a: Value, b: Value) -> Value {
        self.binary(BinOp::Add, a, b)
    }
    pub fn add_imm(&mut self, a: Value, imm: u32) -> Value {
        let c = self.iconst(imm);
        self.add(a, c)
    }
    pub fn and_imm(&mut self, a: Value, imm: u32) -> Value {
        let c = self.iconst(imm);
        self.binary(BinOp::And, a, c)
    }
    pub fn or(&mut self, a: Value, b: Value) -> Value {
        self.binary(BinOp::Or, a, b)
    }
    pub fn shl_imm(&mut self, a: Value, n: u32) -> Value {
        let c = self.iconst(n);
        self.binary(BinOp::Shl, a, c)
    }
    pub fn lshr_imm(&mut self, a: Value, n: u32) -> Value {
        let c = self.iconst(n);
        self.binary(BinOp::LShr, a, c)
    }

    pub fn jump(&mut self, to: Block) {
        self.func.set_term(self.current, Terminator::Jump(to));
    }
    pub fn branch(&mut self, cond: Value, then_block: Block, else_block: Block) {
        self.func.set_term(
            self.current,
            Terminator::Branch {
                cond,
                then_block,
                else_block,
            },
        );
    }
    pub fn check_fault(&mut self, ok: Block, fault: Block) {
        self.func
            .set_term(self.current, Terminator::CheckFault { ok, fault });
    }
    pub fn exit(&mut self, pc: Value, reason: ExitReason) {
        self.func
            .set_term(self.current, Terminator::Exit { pc, reason });
    }
    pub fn exit_const(&mut self, pc: u32, reason: ExitReason) {
        let v = self.iconst(pc);
        self.exit(v, reason);
    }
}
