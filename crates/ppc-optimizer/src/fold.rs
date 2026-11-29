//! Constant folding, algebraic simplification and branch folding.
//!
//! Folding uses the IR's reference semantics (`bn_ppc_ir::eval`), so folded
//! results are identical to executing the instruction. Floating-point
//! operations are deliberately not folded.

use crate::util::{fix_phi_preds, resolve};
use bn_ppc_ir::eval::{binop, unop};
use bn_ppc_ir::{BinOp, Cfg, Function, InstKind, Terminator, Type, UnOp, Value};
use std::collections::HashMap;

enum Simplified {
    /// Replace all uses with an existing value.
    Use(Value),
    /// Turn the instruction into a constant.
    Const(u32),
    /// Rewrite the instruction.
    Kind(InstKind),
    /// Rewrite as `op x, <new constant c>`.
    Reassoc(BinOp, Value, u32),
}

fn simplify(f: &Function, v: Value) -> Option<Simplified> {
    use Simplified::*;
    let d = f.inst(v);
    if d.ty != Some(Type::I32) {
        return None;
    }
    let c = |x: Value| f.as_const(x).map(|c| c as u32);
    match d.kind {
        InstKind::Unary(op, a) => {
            if matches!(op, UnOp::FNeg | UnOp::FAbs) {
                return None;
            }
            if let Some(ca) = c(a) {
                return Some(Const(unop(op, ca as u64) as u32));
            }
            // not(not x), neg(neg x)
            if let InstKind::Unary(op2, inner) = f.inst(a).kind {
                if op2 == op && matches!(op, UnOp::Not | UnOp::Neg | UnOp::Bswap32) {
                    return Some(Use(inner));
                }
            }
            None
        }
        InstKind::Binary(op, a, b) => {
            if op.is_float() {
                return None;
            }
            match (c(a), c(b)) {
                (Some(x), Some(y)) => return Some(Const(binop(op, x as u64, y as u64) as u32)),
                // Canonicalize constants to the right for commutative ops.
                (Some(_), None) if op.is_commutative() => {
                    return Some(Kind(InstKind::Binary(op, b, a)))
                }
                _ => {}
            }
            let cb = c(b);
            match (op, cb) {
                (BinOp::Add | BinOp::Sub | BinOp::Or | BinOp::Xor, Some(0)) => return Some(Use(a)),
                (BinOp::Shl | BinOp::LShr | BinOp::AShr | BinOp::Rotl, Some(0)) => {
                    return Some(Use(a))
                }
                (BinOp::And, Some(0xFFFF_FFFF)) | (BinOp::Mul, Some(1)) => return Some(Use(a)),
                (BinOp::And | BinOp::Mul, Some(0)) => return Some(Const(0)),
                (BinOp::Or, Some(0xFFFF_FFFF)) => return Some(Const(0xFFFF_FFFF)),
                (BinOp::Rotl, Some(n)) if n & 31 == 0 => return Some(Use(a)),
                (BinOp::Shl | BinOp::LShr, Some(n)) if n >= 32 => return Some(Const(0)),
                _ => {}
            }
            if a == b {
                match op {
                    BinOp::And | BinOp::Or => return Some(Use(a)),
                    BinOp::Xor | BinOp::Sub => return Some(Const(0)),
                    _ => {}
                }
            }
            // Reassociate (x op c1) op c2 for associative ops.
            if let Some(c2) = cb {
                if let InstKind::Binary(op1, x, k) = f.inst(a).kind {
                    if let Some(c1) = c(k) {
                        if op1 == op
                            && matches!(
                                op,
                                BinOp::Add | BinOp::And | BinOp::Or | BinOp::Xor | BinOp::Mul
                            )
                        {
                            let folded = binop(op, c1 as u64, c2 as u64) as u32;
                            return Some(Reassoc(op, x, folded));
                        }
                    }
                }
            }
            None
        }
        InstKind::Icmp(cond, a, b) => match (c(a), c(b)) {
            (Some(x), Some(y)) => Some(Const(cond.eval(x, y) as u32)),
            _ if a == b => Some(Const(cond.eval(0, 0) as u32)),
            _ => None,
        },
        InstKind::Select(cond, a, b) => {
            if let Some(k) = c(cond) {
                return Some(Use(if k != 0 { a } else { b }));
            }
            if a == b {
                return Some(Use(a));
            }
            None
        }
        _ => None,
    }
}

/// Runs folding to a fixed point. Returns true if anything changed.
pub fn run(f: &mut Function) -> bool {
    let mut changed_any = false;
    loop {
        let mut changed = false;
        let mut replace: HashMap<Value, Value> = HashMap::new();
        let cfg = Cfg::compute(f);
        for &b in &cfg.rpo {
            let insts = f.block(b).insts.clone();
            let mut out = Vec::with_capacity(insts.len());
            for v in insts {
                let mut kind = f.inst(v).kind.clone();
                kind.map_operands(|x| resolve(&replace, x));
                f.inst_mut(v).kind = kind;
                match simplify(f, v) {
                    Some(Simplified::Use(x)) => {
                        replace.insert(v, x);
                        changed = true;
                    }
                    Some(Simplified::Const(k)) => {
                        f.inst_mut(v).kind = InstKind::Const(k as u64);
                        out.push(v);
                        changed = true;
                    }
                    Some(Simplified::Kind(k)) => {
                        f.inst_mut(v).kind = k;
                        out.push(v);
                        changed = true;
                    }
                    Some(Simplified::Reassoc(op, x, c)) => {
                        let cv = f.create_inst(b, InstKind::Const(c as u64), Some(Type::I32));
                        out.push(cv);
                        f.inst_mut(v).kind = InstKind::Binary(op, x, cv);
                        out.push(v);
                        changed = true;
                    }
                    None => out.push(v),
                }
            }
            f.block_mut(b).insts = out;
            let mut term = f.block(b).term.clone();
            term.map_operands(|x| resolve(&replace, x));
            if let Terminator::Branch {
                cond,
                then_block,
                else_block,
            } = term
            {
                if let Some(k) = f.as_const(cond) {
                    term = Terminator::Jump(if k != 0 { then_block } else { else_block });
                    changed = true;
                } else if then_block == else_block {
                    term = Terminator::Jump(then_block);
                    changed = true;
                }
            }
            f.block_mut(b).term = term;
        }
        f.replace_values(&replace);
        if changed {
            fix_phi_preds(f);
            crate::util::remove_unreachable(f);
            crate::util::remove_trivial_phis(f);
            changed_any = true;
        } else {
            return changed_any;
        }
    }
}
