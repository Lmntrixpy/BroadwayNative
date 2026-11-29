//! Shared helpers for passes.

use bn_ppc_ir::{Block, Cfg, Function, InstKind, Value};
use std::collections::{HashMap, HashSet};

/// Follows a replacement chain.
pub fn resolve(map: &HashMap<Value, Value>, mut v: Value) -> Value {
    let mut guard = 0;
    while let Some(&n) = map.get(&v) {
        if n == v || guard > 100_000 {
            break;
        }
        v = n;
        guard += 1;
    }
    v
}

/// Marks unreachable blocks as removed and drops phi entries that refer to
/// them (or to blocks that are no longer predecessors).
pub fn remove_unreachable(f: &mut Function) -> bool {
    let cfg = Cfg::compute(f);
    let reachable: HashSet<Block> = cfg.rpo.iter().copied().collect();
    let mut changed = false;
    let all: Vec<Block> = f.block_ids().collect();
    for b in all {
        if !reachable.contains(&b) {
            f.block_mut(b).removed = true;
            changed = true;
        }
    }
    fix_phi_preds(f);
    changed
}

/// Removes phi incoming entries whose block is not a predecessor anymore.
pub fn fix_phi_preds(f: &mut Function) {
    let cfg = Cfg::compute(f);
    let blocks: Vec<Block> = f.block_ids().collect();
    for b in blocks {
        let preds: HashSet<Block> = cfg.preds(b).iter().copied().collect();
        for p in f.block(b).phis.clone() {
            if let InstKind::Phi(inc) = &mut f.inst_mut(p).kind {
                inc.retain(|(ib, _)| preds.contains(ib));
            }
        }
    }
}

/// Replaces phis whose operands (ignoring self references) are all one
/// value. Iterates to a fixed point.
pub fn remove_trivial_phis(f: &mut Function) -> bool {
    let mut any = false;
    loop {
        let mut map: HashMap<Value, Value> = HashMap::new();
        let blocks: Vec<Block> = f.block_ids().collect();
        for &b in &blocks {
            for &p in &f.block(b).phis {
                let InstKind::Phi(inc) = &f.inst(p).kind else {
                    continue;
                };
                let mut same: Option<Value> = None;
                let mut trivial = true;
                for &(_, v) in inc {
                    let v = resolve(&map, v);
                    if v == p || Some(v) == same {
                        continue;
                    }
                    if same.is_some() {
                        trivial = false;
                        break;
                    }
                    same = Some(v);
                }
                if trivial {
                    if let Some(s) = same {
                        map.insert(p, s);
                    }
                }
            }
        }
        if map.is_empty() {
            return any;
        }
        any = true;
        for &b in &blocks {
            let phis = f.block(b).phis.clone();
            f.block_mut(b).phis = phis.into_iter().filter(|p| !map.contains_key(p)).collect();
        }
        let resolved: HashMap<Value, Value> = map.keys().map(|&k| (k, resolve(&map, k))).collect();
        f.replace_values(&resolved);
    }
}
