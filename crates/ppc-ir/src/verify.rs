//! IR verifier. Every pass must leave the function in a state that passes
//! [`verify`]; the optimizer runs it after each pass in debug builds and
//! tests.

use crate::{Block, Cfg, DomTree, Function, InstKind, Terminator, Type, UnOp, Value};
use std::collections::HashMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyError {
    pub message: String,
}

impl fmt::Display for VerifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "IR verification failed: {}", self.message)
    }
}

impl std::error::Error for VerifyError {}

macro_rules! fail {
    ($($t:tt)*) => { return Err(VerifyError { message: format!($($t)*) }) };
}

/// Checks structural and SSA invariants of `f`.
pub fn verify(f: &Function) -> Result<(), VerifyError> {
    if f.block(f.entry).removed {
        fail!("entry block {} is removed", f.entry);
    }
    // Locate every value: (block, position); phis get negative positions.
    let mut location: HashMap<Value, (Block, isize)> = HashMap::new();
    for b in f.block_ids() {
        let bd = f.block(b);
        if bd.term == Terminator::None {
            fail!("{b} has no terminator");
        }
        for s in bd.term.successors() {
            if s.0 as usize >= f.blocks.len() || f.block(s).removed {
                fail!("{b} branches to missing block {s}");
            }
        }
        for (i, &v) in bd.phis.iter().enumerate() {
            if !matches!(f.inst(v).kind, InstKind::Phi(_)) {
                fail!("{v} in phi list of {b} is not a phi");
            }
            if location
                .insert(v, (b, -(bd.phis.len() as isize) + i as isize - 1))
                .is_some()
            {
                fail!("{v} placed twice");
            }
        }
        for (i, &v) in bd.insts.iter().enumerate() {
            let k = &f.inst(v).kind;
            if matches!(k, InstKind::Phi(_)) {
                fail!("phi {v} in instruction list of {b}");
            }
            if k.is_memory() {
                if i + 1 != bd.insts.len() {
                    fail!("memory instruction {v} is not last in {b}");
                }
                if !matches!(bd.term, Terminator::CheckFault { .. }) {
                    fail!("memory instruction {v} in {b} is not followed by checkfault");
                }
            }
            if location.insert(v, (b, i as isize)).is_some() {
                fail!("{v} placed twice");
            }
        }
        if matches!(bd.term, Terminator::CheckFault { .. }) {
            match bd.insts.last() {
                Some(&v) if f.inst(v).kind.is_memory() => {}
                _ => fail!("checkfault in {b} does not follow a memory instruction"),
            }
        }
    }
    for (&v, &(b, _)) in &location {
        if f.inst(v).block != b {
            fail!("{v} is listed in {b} but records block {}", f.inst(v).block);
        }
    }

    let cfg = Cfg::compute(f);
    let dom = DomTree::compute(f, &cfg);
    if !cfg.preds(f.entry).is_empty() {
        fail!("entry block {} has predecessors", f.entry);
    }

    let ty_of = |v: Value| -> Result<Type, VerifyError> {
        if !location.contains_key(&v) {
            return Err(VerifyError {
                message: format!("use of undefined or removed value {v}"),
            });
        }
        f.ty(v).ok_or_else(|| VerifyError {
            message: format!("use of value {v} that has no result"),
        })
    };
    // `def` must be available at position `pos` of block `b`.
    let available = |def: Value, b: Block, pos: isize| -> bool {
        let (db, dpos) = location[&def];
        if db == b {
            dpos < pos
        } else {
            dom.dominates(db, b)
        }
    };

    for &b in &cfg.rpo {
        let bd = f.block(b);
        let preds = cfg.preds(b);
        for &v in &bd.phis {
            let InstKind::Phi(inc) = &f.inst(v).kind else {
                unreachable!()
            };
            let ty = f.ty(v).ok_or_else(|| VerifyError {
                message: format!("phi {v} has no type"),
            })?;
            if inc.len() != preds.len() {
                fail!(
                    "phi {v} in {b} has {} incoming values but {} predecessors",
                    inc.len(),
                    preds.len()
                );
            }
            for p in preds {
                let n = inc.iter().filter(|(ib, _)| ib == p).count();
                if n != 1 {
                    fail!("phi {v} in {b} has {n} entries for predecessor {p}");
                }
            }
            for &(p, x) in inc {
                if ty_of(x)? != ty {
                    fail!("phi {v} type mismatch for incoming {x}");
                }
                if !available(x, p, isize::MAX) {
                    fail!("phi {v}: incoming {x} does not dominate the end of {p}");
                }
            }
        }
        for (i, &v) in bd.insts.iter().enumerate() {
            let d = f.inst(v);
            for x in d.kind.operands() {
                ty_of(x)?;
                if !available(x, b, i as isize) {
                    fail!("{v} uses {x} which does not dominate it");
                }
            }
            let want = |x: Value, t: Type| -> Result<(), VerifyError> {
                if ty_of(x)? != t {
                    return Err(VerifyError {
                        message: format!("{v}: operand {x} should be {t:?}"),
                    });
                }
                Ok(())
            };
            match &d.kind {
                InstKind::Const(_) | InstKind::GetReg(_) => {
                    if d.ty.is_none() {
                        fail!("{v} has no type");
                    }
                }
                InstKind::SetReg(r, x) => want(*x, r.ty())?,
                InstKind::Unary(op, a) => {
                    let t = if matches!(op, UnOp::FNeg | UnOp::FAbs) {
                        Type::F64
                    } else {
                        Type::I32
                    };
                    want(*a, t)?;
                    if d.ty != Some(t) {
                        fail!("{v}: wrong result type");
                    }
                }
                InstKind::Binary(op, a, x) => {
                    let t = if op.is_float() { Type::F64 } else { Type::I32 };
                    want(*a, t)?;
                    want(*x, t)?;
                    if d.ty != Some(t) {
                        fail!("{v}: wrong result type");
                    }
                }
                InstKind::Icmp(_, a, x) => {
                    want(*a, Type::I32)?;
                    want(*x, Type::I32)?;
                }
                InstKind::Select(c, a, x) => {
                    want(*c, Type::I32)?;
                    let t = ty_of(*a)?;
                    want(*x, t)?;
                    if d.ty != Some(t) {
                        fail!("{v}: wrong result type");
                    }
                }
                InstKind::Load(_, a) => want(*a, Type::I32)?,
                InstKind::Store(_, a, x) => {
                    want(*a, Type::I32)?;
                    want(*x, Type::I32)?;
                }
                InstKind::Phi(_) => unreachable!(),
            }
        }
        for x in bd.term.operands() {
            if ty_of(x)? != Type::I32 {
                fail!("terminator of {b} uses non-i32 {x}");
            }
            if !available(x, b, isize::MAX) {
                fail!("terminator of {b} uses {x} which does not dominate it");
            }
        }
    }
    Ok(())
}
