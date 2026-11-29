//! Control-flow graph utilities: predecessors, reverse post-order and
//! dominators (Cooper, Harvey & Kennedy, "A Simple, Fast Dominance
//! Algorithm").

use crate::{Block, Function};
use std::collections::HashMap;

/// Predecessor/successor maps and a reverse post-order of reachable blocks.
#[derive(Debug, Clone)]
pub struct Cfg {
    pub preds: HashMap<Block, Vec<Block>>,
    pub succs: HashMap<Block, Vec<Block>>,
    /// Reachable blocks in reverse post-order (entry first).
    pub rpo: Vec<Block>,
}

impl Cfg {
    pub fn compute(f: &Function) -> Self {
        let mut preds: HashMap<Block, Vec<Block>> = HashMap::new();
        let mut succs: HashMap<Block, Vec<Block>> = HashMap::new();
        for b in f.block_ids() {
            preds.entry(b).or_default();
            let s = f.block(b).term.successors();
            for &t in &s {
                let p = preds.entry(t).or_default();
                // A block may branch to the same successor twice (e.g. both
                // arms of a branch); record each predecessor once.
                if !p.contains(&b) {
                    p.push(b);
                }
            }
            let mut uniq = Vec::new();
            for t in s {
                if !uniq.contains(&t) {
                    uniq.push(t);
                }
            }
            succs.insert(b, uniq);
        }
        // Iterative post-order DFS from the entry.
        let mut visited = std::collections::HashSet::new();
        let mut post = Vec::new();
        let mut stack = vec![(f.entry, 0usize)];
        visited.insert(f.entry);
        while let Some((b, idx)) = stack.pop() {
            let s = &succs[&b];
            if idx < s.len() {
                stack.push((b, idx + 1));
                let n = s[idx];
                if visited.insert(n) {
                    stack.push((n, 0));
                }
            } else {
                post.push(b);
            }
        }
        post.reverse();
        // Predecessor lists only contain reachable blocks.
        for p in preds.values_mut() {
            p.retain(|b| visited.contains(b));
        }
        Self {
            preds,
            succs,
            rpo: post,
        }
    }

    pub fn preds(&self, b: Block) -> &[Block] {
        self.preds.get(&b).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn succs(&self, b: Block) -> &[Block] {
        self.succs.get(&b).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn is_reachable(&self, b: Block) -> bool {
        self.rpo.contains(&b)
    }
}

/// Immediate-dominator tree.
#[derive(Debug, Clone)]
pub struct DomTree {
    idom: HashMap<Block, Block>,
    rpo_index: HashMap<Block, usize>,
    children: HashMap<Block, Vec<Block>>,
    entry: Block,
}

impl DomTree {
    pub fn compute(f: &Function, cfg: &Cfg) -> Self {
        let rpo_index: HashMap<Block, usize> =
            cfg.rpo.iter().enumerate().map(|(i, b)| (*b, i)).collect();
        let mut idom: HashMap<Block, Block> = HashMap::new();
        idom.insert(f.entry, f.entry);
        let intersect = |idom: &HashMap<Block, Block>, mut a: Block, mut b: Block| {
            while a != b {
                while rpo_index[&a] > rpo_index[&b] {
                    a = idom[&a];
                }
                while rpo_index[&b] > rpo_index[&a] {
                    b = idom[&b];
                }
            }
            a
        };
        let mut changed = true;
        while changed {
            changed = false;
            for &b in cfg.rpo.iter().skip(1) {
                let mut new_idom: Option<Block> = None;
                for &p in cfg.preds(b) {
                    if idom.contains_key(&p) {
                        new_idom = Some(match new_idom {
                            None => p,
                            Some(cur) => intersect(&idom, p, cur),
                        });
                    }
                }
                if let Some(n) = new_idom {
                    if idom.get(&b) != Some(&n) {
                        idom.insert(b, n);
                        changed = true;
                    }
                }
            }
        }
        let mut children: HashMap<Block, Vec<Block>> = HashMap::new();
        for &b in &cfg.rpo {
            if b != f.entry {
                children.entry(idom[&b]).or_default().push(b);
            }
        }
        Self {
            idom,
            rpo_index,
            children,
            entry: f.entry,
        }
    }

    /// Immediate dominator (`None` for the entry and unreachable blocks).
    pub fn idom(&self, b: Block) -> Option<Block> {
        if b == self.entry {
            None
        } else {
            self.idom.get(&b).copied()
        }
    }

    /// True if `a` dominates `b` (reflexive).
    pub fn dominates(&self, a: Block, b: Block) -> bool {
        if !self.rpo_index.contains_key(&a) || !self.rpo_index.contains_key(&b) {
            return false;
        }
        let mut x = b;
        loop {
            if x == a {
                return true;
            }
            if x == self.entry {
                return false;
            }
            x = self.idom[&x];
        }
    }

    pub fn children(&self, b: Block) -> &[Block] {
        self.children.get(&b).map(|v| v.as_slice()).unwrap_or(&[])
    }
}
