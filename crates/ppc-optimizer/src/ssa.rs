//! SSA construction: promotes guest register accesses (`GetReg`/`SetReg`)
//! to SSA values with phi nodes.
//!
//! Algorithm: Braun et al., "Simple and Efficient Construction of Static
//! Single Assignment Form" (CC 2013), with block sealing in reverse
//! post-order. Afterwards:
//! * `GetReg` only appears at the start of the entry block (one per register
//!   that is read before being written on some path),
//! * `SetReg` only appears directly before `Exit` terminators, writing back
//!   every register the function modifies (redundant write-backs of an
//!   unmodified value are removed).

use crate::util::{remove_trivial_phis, remove_unreachable, resolve};
use bn_ppc_ir::{Block, Cfg, Function, GuestReg, InstKind, Terminator, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

struct State {
    defs: HashMap<(GuestReg, Block), Value>,
    sealed: HashSet<Block>,
    incomplete: HashMap<Block, Vec<(GuestReg, Value)>>,
    entry_loads: HashMap<GuestReg, Value>,
    entry_order: Vec<Value>,
    replace: HashMap<Value, Value>,
}

impl State {
    fn write(&mut self, r: GuestReg, b: Block, v: Value) {
        self.defs.insert((r, b), v);
    }

    fn read(&mut self, f: &mut Function, cfg: &Cfg, r: GuestReg, b: Block) -> Value {
        if let Some(&v) = self.defs.get(&(r, b)) {
            return resolve(&self.replace, v);
        }
        self.read_recursive(f, cfg, r, b)
    }

    fn read_recursive(&mut self, f: &mut Function, cfg: &Cfg, r: GuestReg, b: Block) -> Value {
        let preds = cfg.preds(b).to_vec();
        let v = if !self.sealed.contains(&b) {
            let phi = f.add_phi(b, r.ty());
            self.incomplete.entry(b).or_default().push((r, phi));
            phi
        } else if preds.is_empty() {
            // Entry block: load the incoming guest value once.
            if let Some(&v) = self.entry_loads.get(&r) {
                v
            } else {
                let v = f.create_inst(f.entry, InstKind::GetReg(r), Some(r.ty()));
                self.entry_loads.insert(r, v);
                self.entry_order.push(v);
                v
            }
        } else if preds.len() == 1 {
            self.read(f, cfg, r, preds[0])
        } else {
            let phi = f.add_phi(b, r.ty());
            self.write(r, b, phi);
            self.add_operands(f, cfg, r, phi, b);
            phi
        };
        self.write(r, b, v);
        v
    }

    fn add_operands(&mut self, f: &mut Function, cfg: &Cfg, r: GuestReg, phi: Value, b: Block) {
        let preds = cfg.preds(b).to_vec();
        let mut inc = Vec::with_capacity(preds.len());
        for p in preds {
            let v = self.read(f, cfg, r, p);
            inc.push((p, v));
        }
        f.inst_mut(phi).kind = InstKind::Phi(inc);
    }

    fn seal(&mut self, f: &mut Function, cfg: &Cfg, b: Block) {
        if let Some(list) = self.incomplete.remove(&b) {
            for (r, phi) in list {
                self.add_operands(f, cfg, r, phi, b);
            }
        }
        self.sealed.insert(b);
    }
}

/// Runs SSA construction. The function must not contain phis yet.
pub fn construct(f: &mut Function) {
    remove_unreachable(f);
    let cfg = Cfg::compute(f);
    let written: BTreeSet<GuestReg> = f
        .block_ids()
        .flat_map(|b| f.block(b).insts.clone())
        .filter_map(|v| match f.inst(v).kind {
            InstKind::SetReg(r, _) => Some(r),
            _ => None,
        })
        .collect();

    let mut st = State {
        defs: HashMap::new(),
        sealed: HashSet::new(),
        incomplete: HashMap::new(),
        entry_loads: HashMap::new(),
        entry_order: Vec::new(),
        replace: HashMap::new(),
    };
    let mut filled: HashSet<Block> = HashSet::new();
    st.seal(f, &cfg, f.entry);

    for &b in &cfg.rpo {
        let old = std::mem::take(&mut f.block_mut(b).insts);
        let mut new = Vec::with_capacity(old.len());
        for v in old {
            // Operands may refer to values that were replaced already.
            let mut kind = f.inst(v).kind.clone();
            kind.map_operands(|x| resolve(&st.replace, x));
            match kind {
                InstKind::GetReg(r) => {
                    let x = st.read(f, &cfg, r, b);
                    st.replace.insert(v, x);
                }
                InstKind::SetReg(r, x) => st.write(r, b, x),
                other => {
                    f.inst_mut(v).kind = other;
                    new.push(v);
                }
            }
        }
        if matches!(f.block(b).term, Terminator::Exit { .. }) {
            for &r in &written {
                let x = st.read(f, &cfg, r, b);
                let s = f.create_inst(b, InstKind::SetReg(r, x), None);
                new.push(s);
            }
        }
        f.block_mut(b).insts = new;
        let mut t = f.block(b).term.clone();
        t.map_operands(|x| resolve(&st.replace, x));
        f.block_mut(b).term = t;
        filled.insert(b);
        for &s in &cfg.rpo {
            if !st.sealed.contains(&s) && cfg.preds(s).iter().all(|p| filled.contains(p)) {
                st.seal(f, &cfg, s);
            }
        }
    }

    // Entry loads go first in the entry block.
    let entry = f.entry;
    let mut insts = st.entry_order.clone();
    insts.extend(std::mem::take(&mut f.block_mut(entry).insts));
    f.block_mut(entry).insts = insts;

    f.replace_values(&st.replace);
    remove_trivial_phis(f);
    remove_redundant_writebacks(f);
}

/// Removes `SetReg(r, x)` when `x` is the value `r` had on entry.
pub fn remove_redundant_writebacks(f: &mut Function) {
    let entry = f.entry;
    let entry_loads: HashMap<Value, GuestReg> = f
        .block(entry)
        .insts
        .iter()
        .filter_map(|&v| match f.inst(v).kind {
            InstKind::GetReg(r) => Some((v, r)),
            _ => None,
        })
        .collect();
    let blocks: Vec<Block> = f.block_ids().collect();
    for b in blocks {
        let insts = f.block(b).insts.clone();
        let kept: Vec<Value> = insts
            .into_iter()
            .filter(|&v| match f.inst(v).kind {
                InstKind::SetReg(r, x) => entry_loads.get(&x) != Some(&r),
                _ => true,
            })
            .collect();
        f.block_mut(b).insts = kept;
    }
}
