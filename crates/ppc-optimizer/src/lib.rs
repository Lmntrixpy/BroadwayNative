//! # bn-ppc-optimizer
//!
//! IR optimization passes for BroadwayNative's AOT compiler.
//!
//! | Pass | Module |
//! |------|--------|
//! | SSA construction (guest registers → SSA values + phi nodes) | [`ssa`] |
//! | Constant folding, algebraic simplification, branch folding | [`fold`] |
//! | Common subexpression elimination (dominator scoped) | [`cse`] |
//! | Dead code elimination | [`dce`] |
//! | CFG simplification (unreachable blocks, block merging, trivial phis) | [`simplify`] |
//!
//! Every pass preserves the semantics defined by `bn_ppc_ir::eval`; the
//! pipeline verifies the IR after each pass when `verify_each` is set.

pub mod cse;
pub mod dce;
pub mod fold;
pub mod simplify;
pub mod ssa;
mod util;

use bn_ppc_ir::{verify, Function, VerifyError};

/// Optimization level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// No transformation at all (guest registers stay in memory).
    O0,
    /// SSA construction, folding, DCE, CFG simplification.
    O1,
    /// O1 plus CSE, iterated to a fixed point.
    O2,
}

impl Level {
    pub fn from_number(n: u32) -> Self {
        match n {
            0 => Level::O0,
            1 => Level::O1,
            _ => Level::O2,
        }
    }
}

/// Statistics of one optimization run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    pub insts_before: usize,
    pub insts_after: usize,
    pub iterations: usize,
}

/// Runs the pass pipeline. With `verify_each`, the verifier runs after every
/// pass and the first failure is returned with the pass name.
pub fn optimize(
    f: &mut Function,
    level: Level,
    verify_each: bool,
) -> Result<Stats, (String, VerifyError)> {
    let mut stats = Stats {
        insts_before: f.live_inst_count(),
        ..Default::default()
    };
    let check = |f: &Function, pass: &str| -> Result<(), (String, VerifyError)> {
        if verify_each {
            verify(f).map_err(|e| (pass.to_string(), e))?;
        }
        Ok(())
    };
    check(f, "input")?;
    if level == Level::O0 {
        stats.insts_after = stats.insts_before;
        return Ok(stats);
    }
    simplify::run(f);
    check(f, "simplify")?;
    ssa::construct(f);
    check(f, "ssa")?;
    for _ in 0..8 {
        stats.iterations += 1;
        let mut changed = fold::run(f);
        check(f, "fold")?;
        if level >= Level::O2 {
            changed |= cse::run(f);
            check(f, "cse")?;
        }
        changed |= dce::run(f);
        check(f, "dce")?;
        changed |= simplify::run(f);
        check(f, "simplify")?;
        if !changed || level < Level::O2 {
            break;
        }
    }
    ssa::remove_redundant_writebacks(f);
    dce::run(f);
    check(f, "final")?;
    stats.insts_after = f.live_inst_count();
    Ok(stats)
}
