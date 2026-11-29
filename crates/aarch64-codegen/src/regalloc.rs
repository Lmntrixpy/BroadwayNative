//! Liveness analysis and linear-scan register allocation.
//!
//! Values live either in callee-saved registers `x21`–`x28` (so they survive
//! the runtime helper calls made for memory accesses) or in 8-byte stack
//! slots. Constants are never allocated; they are rematerialized at each use.
//! Intervals are conservative single ranges `[first, last]` over a linear
//! block order (reverse post-order), extended across every block in which a
//! value is live-in or live-out.

use bn_ppc_ir::{Block, Cfg, Function, InstKind, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

/// First and last allocatable register numbers (x21..=x28).
pub const FIRST_REG: u8 = 21;
pub const LAST_REG: u8 = 28;

/// Where a value lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Loc {
    Reg(u8),
    /// Byte offset from `sp`.
    Stack(u32),
    Const(u32),
}

/// Linear block layout and instruction positions.
#[derive(Debug, Clone)]
pub struct Layout {
    pub order: Vec<Block>,
    pub block_start: HashMap<Block, u32>,
    pub block_end: HashMap<Block, u32>,
    pub inst_pos: HashMap<Value, u32>,
}

impl Layout {
    pub fn compute(f: &Function, cfg: &Cfg) -> Self {
        let mut pos = 0u32;
        let mut l = Layout {
            order: cfg.rpo.clone(),
            block_start: HashMap::new(),
            block_end: HashMap::new(),
            inst_pos: HashMap::new(),
        };
        for &b in &cfg.rpo {
            l.block_start.insert(b, pos);
            for &p in &f.block(b).phis {
                l.inst_pos.insert(p, pos);
            }
            for &v in &f.block(b).insts {
                pos += 2;
                l.inst_pos.insert(v, pos);
            }
            pos += 2; // terminator
            l.block_end.insert(b, pos + 1);
            pos += 2;
        }
        l
    }
}

/// Result of register allocation.
#[derive(Debug, Clone)]
pub struct Allocation {
    pub locs: HashMap<Value, Loc>,
    /// Number of spill slots used.
    pub spill_slots: u32,
    /// Registers that were assigned at least once.
    pub used_regs: BTreeSet<u8>,
}

fn allocatable(f: &Function, v: Value) -> bool {
    f.inst(v).ty.is_some() && !matches!(f.inst(v).kind, InstKind::Const(_))
}

/// Computes per-block live-in sets (values only, constants excluded).
pub fn liveness(
    f: &Function,
    cfg: &Cfg,
) -> (
    HashMap<Block, HashSet<Value>>,
    HashMap<Block, HashSet<Value>>,
) {
    let mut live_in: HashMap<Block, HashSet<Value>> = HashMap::new();
    let mut live_out: HashMap<Block, HashSet<Value>> = HashMap::new();
    for &b in &cfg.rpo {
        live_in.insert(b, HashSet::new());
        live_out.insert(b, HashSet::new());
    }
    let mut changed = true;
    while changed {
        changed = false;
        for &b in cfg.rpo.iter().rev() {
            let mut out: HashSet<Value> = HashSet::new();
            for &s in cfg.succs(b) {
                out.extend(live_in[&s].iter().copied());
                // Phi operands flowing from b are live out of b.
                for &p in &f.block(s).phis {
                    if let InstKind::Phi(inc) = &f.inst(p).kind {
                        for &(ib, v) in inc {
                            if ib == b && allocatable(f, v) {
                                out.insert(v);
                            }
                        }
                    }
                }
            }
            let mut inn = out.clone();
            let bd = f.block(b);
            for v in bd.term.operands() {
                if allocatable(f, v) {
                    inn.insert(v);
                }
            }
            for &v in bd.insts.iter().rev() {
                inn.remove(&v);
                for o in f.inst(v).kind.operands() {
                    if allocatable(f, o) {
                        inn.insert(o);
                    }
                }
            }
            for p in &bd.phis {
                inn.remove(p);
            }
            if out != live_out[&b] || inn != live_in[&b] {
                live_out.insert(b, out);
                live_in.insert(b, inn);
                changed = true;
            }
        }
    }
    (live_in, live_out)
}

/// Linear-scan allocation over the given layout.
pub fn allocate(f: &Function, cfg: &Cfg, layout: &Layout) -> Allocation {
    let (live_in, live_out) = liveness(f, cfg);
    let mut start: HashMap<Value, u32> = HashMap::new();
    let mut end: HashMap<Value, u32> = HashMap::new();
    let extend =
        |v: Value, p: u32, start: &mut HashMap<Value, u32>, end: &mut HashMap<Value, u32>| {
            let s = start.entry(v).or_insert(p);
            *s = (*s).min(p);
            let e = end.entry(v).or_insert(p);
            *e = (*e).max(p);
        };
    for &b in &layout.order {
        let bd = f.block(b);
        let (bs, be) = (layout.block_start[&b], layout.block_end[&b]);
        for &v in &live_in[&b] {
            extend(v, bs, &mut start, &mut end);
        }
        for &v in &live_out[&b] {
            extend(v, be, &mut start, &mut end);
        }
        for &v in bd.phis.iter().chain(bd.insts.iter()) {
            if allocatable(f, v) {
                extend(v, layout.inst_pos[&v], &mut start, &mut end);
            }
            if let InstKind::Phi(inc) = &f.inst(v).kind {
                for &(p, o) in inc {
                    if allocatable(f, o) {
                        extend(o, layout.block_end[&p], &mut start, &mut end);
                    }
                }
            } else {
                for o in f.inst(v).kind.operands() {
                    if allocatable(f, o) {
                        extend(o, layout.inst_pos[&v], &mut start, &mut end);
                    }
                }
            }
        }
        for o in bd.term.operands() {
            if allocatable(f, o) {
                extend(o, be - 1, &mut start, &mut end);
            }
        }
    }

    let mut intervals: Vec<(u32, u32, Value)> =
        start.iter().map(|(&v, &s)| (s, end[&v], v)).collect();
    intervals.sort();

    let mut locs: HashMap<Value, Loc> = HashMap::new();
    for b in f.block_ids() {
        let bd = f.block(b);
        for &v in bd.phis.iter().chain(bd.insts.iter()) {
            if let InstKind::Const(c) = f.inst(v).kind {
                locs.insert(v, Loc::Const(c as u32));
            }
        }
    }
    let mut free: Vec<u8> = (FIRST_REG..=LAST_REG).rev().collect();
    let mut active: Vec<(u32, Value, u8)> = Vec::new(); // (end, value, reg)
    let mut spill_slots = 0u32;
    let mut used_regs = BTreeSet::new();
    let new_slot = |spill_slots: &mut u32| {
        let s = *spill_slots;
        *spill_slots += 1;
        Loc::Stack(s * 8)
    };
    for (s, e, v) in intervals {
        // Expire intervals that ended strictly before this one starts, so a
        // value's register is never reused by the instruction that last
        // reads it (operands and results never alias).
        active.retain(|&(ae, _, r)| {
            if ae < s {
                free.push(r);
                false
            } else {
                true
            }
        });
        if let Some(r) = free.pop() {
            locs.insert(v, Loc::Reg(r));
            used_regs.insert(r);
            active.push((e, v, r));
        } else {
            // Spill whichever interval ends last.
            let (idx, &(ae, av, ar)) = active
                .iter()
                .enumerate()
                .max_by_key(|(_, (ae, _, _))| *ae)
                .unwrap();
            if ae > e {
                locs.insert(av, new_slot(&mut spill_slots));
                active.remove(idx);
                locs.insert(v, Loc::Reg(ar));
                active.push((e, v, ar));
            } else {
                locs.insert(v, new_slot(&mut spill_slots));
            }
        }
    }
    Allocation {
        locs,
        spill_slots,
        used_regs,
    }
}
