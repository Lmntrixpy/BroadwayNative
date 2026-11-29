//! Common subexpression elimination over the dominator tree.
//!
//! Pure instructions (constants, arithmetic, compares, selects) with equal
//! operands are merged when one dominates the other. Commutative operations
//! are matched regardless of operand order.

use bn_ppc_ir::{Block, Cfg, DomTree, Function, InstKind, Type, Value};
use std::collections::HashMap;

fn key(f: &Function, v: Value) -> Option<(InstKind, Option<Type>)> {
    let d = f.inst(v);
    if !d.kind.is_pure() {
        return None;
    }
    let mut k = d.kind.clone();
    if let InstKind::Binary(op, a, b) = &mut k {
        if op.is_commutative() && a.0 > b.0 {
            std::mem::swap(a, b);
        }
    }
    Some((k, d.ty))
}

pub fn run(f: &mut Function) -> bool {
    let cfg = Cfg::compute(f);
    let dom = DomTree::compute(f, &cfg);
    let mut table: HashMap<(InstKind, Option<Type>), Value> = HashMap::new();
    let mut replace: HashMap<Value, Value> = HashMap::new();
    // Iterative DFS over the dominator tree with explicit scope undo.
    enum Item {
        Enter(Block),
        Leave(Vec<(InstKind, Option<Type>)>),
    }
    let mut stack = vec![Item::Enter(f.entry)];
    while let Some(item) = stack.pop() {
        match item {
            Item::Leave(keys) => {
                for k in keys {
                    table.remove(&k);
                }
            }
            Item::Enter(b) => {
                let mut added = Vec::new();
                for v in f.block(b).insts.clone() {
                    // Operands may have been replaced earlier in the walk.
                    let mut kind = f.inst(v).kind.clone();
                    kind.map_operands(|x| *replace.get(&x).unwrap_or(&x));
                    f.inst_mut(v).kind = kind;
                    if let Some(k) = key(f, v) {
                        if let Some(&prev) = table.get(&k) {
                            replace.insert(v, prev);
                        } else {
                            table.insert(k.clone(), v);
                            added.push(k);
                        }
                    }
                }
                stack.push(Item::Leave(added));
                for &c in dom.children(b).iter().rev() {
                    stack.push(Item::Enter(c));
                }
            }
        }
    }
    if replace.is_empty() {
        return false;
    }
    f.replace_values(&replace);
    let blocks: Vec<Block> = f.block_ids().collect();
    for b in blocks {
        f.block_mut(b).insts.retain(|v| !replace.contains_key(v));
    }
    true
}
