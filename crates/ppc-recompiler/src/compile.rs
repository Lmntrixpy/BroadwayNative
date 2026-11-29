//! The AOT compile driver: analysis → lifting → optimization → AArch64.

use crate::lift::{is_supported, lift};
use bn_aarch64_codegen::{emit_function, module_header};
use bn_ppc_analysis::{branch_info, discover, BlockEnd, CodeSource, Limits, Region, StopReason};
use bn_ppc_ir::Function;
use bn_ppc_optimizer::{optimize, Level};
use std::collections::{BTreeSet, VecDeque};
use std::fmt;

/// Compiler options.
#[derive(Debug, Clone)]
pub struct Options {
    pub level: Level,
    pub limits: Limits,
    /// Run the IR verifier after every pass.
    pub verify: bool,
    /// Symbol prefix; symbols are `<prefix>_<pc as 8 hex digits>`.
    pub symbol_prefix: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            level: Level::O2,
            limits: Limits::default(),
            verify: true,
            symbol_prefix: "bn_aot".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    pub entry: u32,
    /// Set when the region is empty because its first instruction cannot be
    /// compiled (it will be interpreted).
    pub empty_because: Option<StopReason>,
    pub message: String,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "region 0x{:08X}: {}", self.entry, self.message)
    }
}

impl std::error::Error for CompileError {}

/// One compiled region.
#[derive(Debug, Clone)]
pub struct CompiledRegion {
    pub entry: u32,
    pub symbol: String,
    /// Guest code the region covers, as `(start, word_count)`.
    pub code_ranges: Vec<(u32, u32)>,
    pub code_hash: u64,
    pub guest_instructions: usize,
    pub ir_before: usize,
    pub ir_after: usize,
    /// Optimized IR (for inspection and IR-level testing).
    pub ir: Function,
    pub asm: String,
    pub region: Region,
}

/// Contiguous `(start, count)` ranges and the fingerprint of a region's code.
pub fn region_code(region: &Region) -> (Vec<(u32, u32)>, u64) {
    let mut words: Vec<(u32, u32)> = region
        .blocks
        .values()
        .flat_map(|b| b.insts.iter().map(|(a, d)| (*a, d.inst.0)))
        .collect();
    words.sort_unstable();
    words.dedup();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for &(a, _) in &words {
        match ranges.last_mut() {
            Some((s, n)) if s.wrapping_add(4 * *n) == a => *n += 1,
            _ => ranges.push((a, 1)),
        }
    }
    (ranges, bn_common::code_fingerprint(words))
}

/// Compiles the region starting at `entry`.
pub fn compile_region(
    code: &(impl CodeSource + ?Sized),
    entry: u32,
    opts: &Options,
) -> Result<CompiledRegion, CompileError> {
    let err = |m: String| CompileError {
        entry,
        empty_because: None,
        message: m,
    };
    let region = discover(code, entry, opts.limits, is_supported);
    let guest_instructions = region.instruction_count();
    if guest_instructions == 0 {
        let why = region.stops.get(&entry).copied();
        return Err(CompileError {
            entry,
            empty_because: why,
            message: format!("no compilable instructions at the entry ({why:?})"),
        });
    }
    let symbol = format!("{}_{entry:08x}", opts.symbol_prefix);
    let mut ir = lift(&region, &symbol).map_err(|e| err(e.to_string()))?;
    let stats = optimize(&mut ir, opts.level, opts.verify)
        .map_err(|(pass, e)| err(format!("after {pass}: {e}")))?;
    let asm = emit_function(&ir, &symbol).map_err(|e| err(e.to_string()))?;
    let (code_ranges, code_hash) = region_code(&region);
    Ok(CompiledRegion {
        entry,
        symbol,
        code_ranges,
        code_hash,
        guest_instructions,
        ir_before: stats.insts_before,
        ir_after: stats.insts_after,
        ir,
        asm,
        region,
    })
}

/// Result of compiling a whole program.
#[derive(Debug, Clone, Default)]
pub struct Module {
    pub regions: Vec<CompiledRegion>,
    /// Entries that could not be compiled (they run in the interpreter).
    pub skipped: Vec<CompileError>,
}

impl Module {
    /// Complete assembly source for all regions.
    pub fn assembly(&self) -> String {
        let mut s = module_header();
        for r in &self.regions {
            s.push_str(&r.asm);
        }
        s
    }

    pub fn guest_instructions(&self) -> usize {
        self.regions.iter().map(|r| r.guest_instructions).sum()
    }
}

/// Compiles `entries` and, transitively, all direct call targets, return
/// points, loop headers (targets of budget exits) and the instructions
/// following unsupported instructions (so that native execution resumes
/// right after an interpreter fallback), up to `max_regions` regions.
pub fn compile_program(
    code: &(impl CodeSource + ?Sized),
    entries: &[u32],
    opts: &Options,
    max_regions: usize,
) -> Module {
    let mut module = Module::default();
    let mut seen: BTreeSet<u32> = BTreeSet::new();
    let mut queue: VecDeque<u32> = entries.iter().copied().collect();
    while let Some(pc) = queue.pop_front() {
        if !seen.insert(pc) {
            continue;
        }
        if module.regions.len() >= max_regions {
            module.skipped.push(CompileError {
                entry: pc,
                empty_because: None,
                message: "region limit reached".into(),
            });
            continue;
        }
        match compile_region(code, pc, opts) {
            Ok(r) => {
                queue.extend(r.region.call_targets.iter().copied());
                queue.extend(r.region.return_points.iter().copied());
                // Budget exits leave at loop headers: make them entries too.
                for b in r.region.blocks.values() {
                    if let (BlockEnd::Branch, Some((pc, d))) = (b.end, b.insts.last()) {
                        if let Some((Some(t), _, false)) = branch_info(*pc, d) {
                            if t <= *pc && r.region.contains_block(t) {
                                queue.push_back(t);
                            }
                        }
                    }
                }
                for (&at, &why) in &r.region.stops {
                    if why == StopReason::Unsupported {
                        queue.push_back(at.wrapping_add(4));
                    }
                }
                module.regions.push(r);
            }
            Err(e) => {
                if e.empty_because == Some(StopReason::Unsupported) {
                    queue.push_back(pc.wrapping_add(4));
                }
                module.skipped.push(e);
            }
        }
    }
    module
}
