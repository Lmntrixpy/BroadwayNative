//! CFG simplification: removes unreachable blocks and merges a block into
//! its unique predecessor when that predecessor jumps to it unconditionally.

use crate::util::{remove_trivial_phis, remove_unreachable};
use bn_ppc_ir::{Cfg, Function, InstKind, Terminator};
use std::collections::HashMap;

pub fn run(f: &mut Function) -> bool {
    let mut changed = remove_unreachable(f);
    loop {
        let cfg = Cfg::compute(f);
        let mut merged = false;
        for &a in &cfg.rpo {
            let Terminator::Jump(b) = f.block(a).term else {
                continue;
            };
            if b == a || b == f.entry || cfg.preds(b).len() != 1 {
                continue;
            }
            // b's phis have a single incoming value (from a): forward it.
            let mut map = HashMap::new();
            for &p in &f.block(b).phis {
                if let InstKind::Phi(inc) = &f.inst(p).kind {
                    if let Some(&(_, v)) = inc.first() {
                        map.insert(p, v);
                    }
                }
            }
            f.block_mut(b).phis.clear();
            let moved = std::mem::take(&mut f.block_mut(b).insts);
            for &v in &moved {
                f.inst_mut(v).block = a;
            }
            f.block_mut(a).insts.extend(moved);
            let term = std::mem::replace(&mut f.block_mut(b).term, Terminator::None);
            f.block_mut(a).term = term;
            f.block_mut(b).removed = true;
            // Successors of b now have a as predecessor.
            for s in f.block(a).term.successors() {
                for p in f.block(s).phis.clone() {
                    if let InstKind::Phi(inc) = &mut f.inst_mut(p).kind {
                        for (ib, _) in inc.iter_mut() {
                            if *ib == b {
                                *ib = a;
                            }
                        }
                    }
                }
            }
            f.replace_values(&map);
            merged = true;
            changed = true;
            break; // CFG changed; recompute.
        }
        if !merged {
            break;
        }
    }
    changed |= remove_trivial_phis(f);
    changed
}
