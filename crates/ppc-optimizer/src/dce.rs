//! Dead code elimination (mark and sweep from side effects and terminators).

use bn_ppc_ir::{Block, Function, Value};
use std::collections::HashSet;

pub fn run(f: &mut Function) -> bool {
    let blocks: Vec<Block> = f.block_ids().collect();
    let mut live: HashSet<Value> = HashSet::new();
    let mut work: Vec<Value> = Vec::new();
    for &b in &blocks {
        let bd = f.block(b);
        for &v in &bd.insts {
            if f.inst(v).kind.has_side_effects() && live.insert(v) {
                work.push(v);
            }
        }
        for v in bd.term.operands() {
            if live.insert(v) {
                work.push(v);
            }
        }
    }
    while let Some(v) = work.pop() {
        for o in f.inst(v).kind.operands() {
            if live.insert(o) {
                work.push(o);
            }
        }
    }
    let mut changed = false;
    for b in blocks {
        let bd = f.block_mut(b);
        let (np, ni) = (bd.phis.len(), bd.insts.len());
        bd.phis.retain(|v| live.contains(v));
        bd.insts.retain(|v| live.contains(v));
        changed |= bd.phis.len() != np || bd.insts.len() != ni;
    }
    changed
}
