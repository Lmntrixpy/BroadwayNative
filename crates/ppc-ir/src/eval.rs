//! Reference evaluator: the executable definition of IR semantics.
//!
//! Used by tests to check that optimizations preserve behaviour, and by the
//! constant folder (through [`unop`], [`binop`]) so folding and execution can
//! never disagree.

use crate::{
    BinOp, Block, ExitReason, Function, GuestReg, InstKind, MemSize, Terminator, Type, UnOp, Value,
};
use std::collections::HashMap;
use std::fmt;

/// Guest state seen by the evaluator. Values are raw bits (`u32` for I32,
/// IEEE bits for F64).
pub trait Env {
    fn get(&mut self, r: GuestReg) -> u64;
    fn set(&mut self, r: GuestReg, v: u64);
    /// Big-endian load; `None` means the access faulted.
    fn load(&mut self, size: MemSize, addr: u32) -> Option<u32>;
    /// Big-endian store; `false` means the access faulted.
    fn store(&mut self, size: MemSize, addr: u32, value: u32) -> bool;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub pc: u32,
    pub reason: ExitReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvalError {
    StepLimit,
    Malformed(String),
}

impl fmt::Display for EvalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalError::StepLimit => write!(f, "evaluation step limit reached"),
            EvalError::Malformed(m) => write!(f, "malformed IR: {m}"),
        }
    }
}

impl std::error::Error for EvalError {}

/// Integer/float unary semantics.
pub fn unop(op: UnOp, a: u64) -> u64 {
    let x = a as u32;
    match op {
        UnOp::Not => (!x) as u64,
        UnOp::Neg => x.wrapping_neg() as u64,
        UnOp::Clz => x.leading_zeros() as u64,
        UnOp::Sext8 => x as u8 as i8 as i32 as u32 as u64,
        UnOp::Sext16 => x as u16 as i16 as i32 as u32 as u64,
        UnOp::Bswap16 => (x as u16).swap_bytes() as u64,
        UnOp::Bswap32 => x.swap_bytes() as u64,
        UnOp::FNeg => a ^ (1 << 63),
        UnOp::FAbs => a & !(1 << 63),
    }
}

/// Integer/float binary semantics (see [`BinOp`] for the total definitions).
pub fn binop(op: BinOp, a: u64, b: u64) -> u64 {
    let (x, y) = (a as u32, b as u32);
    let (fx, fy) = (f64::from_bits(a), f64::from_bits(b));
    let r: u32 = match op {
        BinOp::Add => x.wrapping_add(y),
        BinOp::Sub => x.wrapping_sub(y),
        BinOp::Mul => x.wrapping_mul(y),
        BinOp::MulHiS => ((x as i32 as i64 * y as i32 as i64) >> 32) as u32,
        BinOp::MulHiU => ((x as u64 * y as u64) >> 32) as u32,
        BinOp::DivS => {
            let (sx, sy) = (x as i32, y as i32);
            if sy == 0 || (sx == i32::MIN && sy == -1) {
                if sx < 0 {
                    u32::MAX
                } else {
                    0
                }
            } else {
                (sx / sy) as u32
            }
        }
        BinOp::DivU => x.checked_div(y).unwrap_or(0),
        BinOp::And => x & y,
        BinOp::Or => x | y,
        BinOp::Xor => x ^ y,
        BinOp::Shl => {
            if y >= 32 {
                0
            } else {
                x << y
            }
        }
        BinOp::LShr => {
            if y >= 32 {
                0
            } else {
                x >> y
            }
        }
        BinOp::AShr => ((x as i32) >> y.min(31)) as u32,
        BinOp::Rotl => x.rotate_left(y & 31),
        BinOp::FAdd => return (fx + fy).to_bits(),
        BinOp::FSub => return (fx - fy).to_bits(),
        BinOp::FMul => return (fx * fy).to_bits(),
        BinOp::FDiv => return (fx / fy).to_bits(),
    };
    r as u64
}

/// Runs `f` from its entry until an `Exit`, or until `max_steps` blocks.
pub fn run(f: &Function, env: &mut dyn Env, max_steps: usize) -> Result<Outcome, EvalError> {
    let mut vals: HashMap<Value, u64> = HashMap::new();
    let mut block = f.entry;
    let mut prev: Option<Block> = None;
    let mut fault = false;
    let get = |vals: &HashMap<Value, u64>, v: Value| {
        vals.get(&v)
            .copied()
            .ok_or_else(|| EvalError::Malformed(format!("{v} used before definition")))
    };
    for _ in 0..max_steps {
        let bd = f.block(block);
        // Phis are evaluated simultaneously.
        let mut phi_vals = Vec::new();
        for &p in &bd.phis {
            let InstKind::Phi(inc) = &f.inst(p).kind else {
                return Err(EvalError::Malformed(format!("{p} is not a phi")));
            };
            let from = prev.ok_or_else(|| EvalError::Malformed("phi in entry block".into()))?;
            let (_, src) = inc
                .iter()
                .find(|(b, _)| *b == from)
                .ok_or_else(|| EvalError::Malformed(format!("phi {p} lacks entry for {from}")))?;
            phi_vals.push((p, get(&vals, *src)?));
        }
        vals.extend(phi_vals);
        for &v in &bd.insts {
            let d = f.inst(v);
            let r = match &d.kind {
                InstKind::Const(c) => *c,
                InstKind::GetReg(r) => env.get(*r),
                InstKind::SetReg(r, x) => {
                    let x = get(&vals, *x)?;
                    env.set(*r, x);
                    continue;
                }
                InstKind::Unary(op, a) => unop(*op, get(&vals, *a)?),
                InstKind::Binary(op, a, b) => binop(*op, get(&vals, *a)?, get(&vals, *b)?),
                InstKind::Icmp(c, a, b) => {
                    c.eval(get(&vals, *a)? as u32, get(&vals, *b)? as u32) as u64
                }
                InstKind::Select(c, a, b) => {
                    if get(&vals, *c)? as u32 != 0 {
                        get(&vals, *a)?
                    } else {
                        get(&vals, *b)?
                    }
                }
                InstKind::Load(size, a) => {
                    let addr = get(&vals, *a)? as u32;
                    match env.load(*size, addr) {
                        Some(x) => {
                            fault = false;
                            x as u64
                        }
                        None => {
                            fault = true;
                            0
                        }
                    }
                }
                InstKind::Store(size, a, x) => {
                    let addr = get(&vals, *a)? as u32;
                    let x = get(&vals, *x)? as u32;
                    fault = !env.store(*size, addr, x);
                    continue;
                }
                InstKind::Phi(_) => {
                    return Err(EvalError::Malformed(format!("phi {v} in instruction list")))
                }
            };
            let r = if d.ty == Some(Type::I32) {
                r & 0xFFFF_FFFF
            } else {
                r
            };
            vals.insert(v, r);
        }
        let next = match &bd.term {
            Terminator::None => {
                return Err(EvalError::Malformed(format!("{block} has no terminator")))
            }
            Terminator::Jump(t) => *t,
            Terminator::Branch {
                cond,
                then_block,
                else_block,
            } => {
                if get(&vals, *cond)? as u32 != 0 {
                    *then_block
                } else {
                    *else_block
                }
            }
            Terminator::CheckFault { ok, fault: fb } => {
                if fault {
                    *fb
                } else {
                    *ok
                }
            }
            Terminator::Exit { pc, reason } => {
                return Ok(Outcome {
                    pc: get(&vals, *pc)? as u32,
                    reason: *reason,
                })
            }
        };
        prev = Some(block);
        block = next;
    }
    Err(EvalError::StepLimit)
}
