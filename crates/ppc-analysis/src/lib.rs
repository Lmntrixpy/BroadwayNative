//! # bn-ppc-analysis
//!
//! Static discovery of guest code regions for AOT compilation.
//!
//! Starting from an entry address, the analyser follows straight-line code
//! and *direct* branches (`b`, `bc` without link) and partitions the reached
//! instructions into guest basic blocks. Calls (`bl`), indirect branches
//! (`blr`, `bctr`), unsupported instructions and unreadable memory end the
//! path; the recompiler turns those into exits to the dispatcher.
//!
//! Call targets are collected so that a driver can compile them as further
//! regions.

use bn_ppc_decoder::{decode, Decoded, Opcode};
use std::collections::{BTreeMap, BTreeSet};

/// Read access to guest code (big-endian words by guest address).
pub trait CodeSource {
    fn read_word(&self, addr: u32) -> Option<u32>;
}

/// A contiguous code image at a base address.
#[derive(Debug, Clone)]
pub struct CodeImage {
    pub base: u32,
    pub words: Vec<u32>,
}

impl CodeImage {
    pub fn new(base: u32, words: Vec<u32>) -> Self {
        Self { base, words }
    }

    /// Builds an image from big-endian bytes (trailing partial words are dropped).
    pub fn from_bytes(base: u32, bytes: &[u8]) -> Self {
        let words = bytes
            .chunks_exact(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        Self { base, words }
    }

    pub fn end(&self) -> u32 {
        self.base.wrapping_add(4 * self.words.len() as u32)
    }
}

impl CodeSource for CodeImage {
    fn read_word(&self, addr: u32) -> Option<u32> {
        if addr & 3 != 0 || addr < self.base {
            return None;
        }
        self.words.get(((addr - self.base) / 4) as usize).copied()
    }
}

/// Several images (e.g. the sections of a DOL).
impl CodeSource for [CodeImage] {
    fn read_word(&self, addr: u32) -> Option<u32> {
        self.iter().find_map(|i| i.read_word(addr))
    }
}

/// Why the analysis stopped before an address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopReason {
    /// The instruction is valid but not supported by the recompiler.
    Unsupported,
    /// The word does not decode to a valid instruction.
    Undecodable,
    /// No code is available at this address in the code source.
    Unreadable,
    /// The region size limit was reached.
    Limit,
}

/// How a guest basic block ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockEnd {
    /// The last instruction of the block is a branch instruction.
    Branch,
    /// Execution falls through into the block starting at this address.
    FallThrough(u32),
    /// The region ends before `at`; the dispatcher continues there.
    Stop { at: u32, reason: StopReason },
}

/// A guest basic block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestBlock {
    pub start: u32,
    pub insts: Vec<(u32, Decoded)>,
    pub end: BlockEnd,
}

/// A region: the blocks reachable from `entry` through direct branches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Region {
    pub entry: u32,
    pub blocks: BTreeMap<u32, GuestBlock>,
    /// Targets of direct calls (`bl`/`bcl`) found in the region.
    pub call_targets: BTreeSet<u32>,
    /// Return addresses of all linking branches (where execution resumes
    /// after a call returns).
    pub return_points: BTreeSet<u32>,
    /// Addresses where analysis stopped, with the reason.
    pub stops: BTreeMap<u32, StopReason>,
}

impl Region {
    pub fn instruction_count(&self) -> usize {
        self.blocks.values().map(|b| b.insts.len()).sum()
    }

    pub fn contains_block(&self, addr: u32) -> bool {
        self.blocks.contains_key(&addr)
    }
}

/// Analysis limits.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_instructions: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_instructions: 4096,
        }
    }
}

/// Branch targets of a branch instruction at `pc`:
/// `(direct_target, is_conditional, links)`.
pub fn branch_info(pc: u32, d: &Decoded) -> Option<(Option<u32>, bool, bool)> {
    let i = d.inst;
    match d.op {
        Opcode::B => {
            let t = if i.aa() {
                i.li() as u32
            } else {
                pc.wrapping_add(i.li() as u32)
            };
            Some((Some(t), false, i.lk()))
        }
        Opcode::Bc => {
            let t = if i.aa() {
                i.bd() as u32
            } else {
                pc.wrapping_add(i.bd() as u32)
            };
            Some((Some(t), i.bo() & 0x14 != 0x14, i.lk()))
        }
        Opcode::Bclr | Opcode::Bcctr => Some((None, i.bo() & 0x14 != 0x14, i.lk())),
        _ => None,
    }
}

/// Discovers the region reachable from `entry`.
///
/// `supported` decides whether the recompiler can translate an instruction;
/// branch instructions are always analysed but `supported` is still asked
/// so that the recompiler may reject exotic branch forms.
pub fn discover(
    code: &(impl CodeSource + ?Sized),
    entry: u32,
    limits: Limits,
    supported: impl Fn(&Decoded) -> bool,
) -> Region {
    let mut insts: BTreeMap<u32, Decoded> = BTreeMap::new();
    let mut stops: BTreeMap<u32, StopReason> = BTreeMap::new();
    let mut leaders: BTreeSet<u32> = BTreeSet::new();
    let mut calls = BTreeSet::new();
    let mut returns = BTreeSet::new();
    let mut work = vec![entry];
    leaders.insert(entry);

    'outer: while let Some(start) = work.pop() {
        let mut pc = start;
        loop {
            if insts.contains_key(&pc) || stops.contains_key(&pc) {
                if pc != start {
                    leaders.insert(pc);
                }
                break;
            }
            if insts.len() >= limits.max_instructions {
                stops.insert(pc, StopReason::Limit);
                break 'outer;
            }
            let Some(word) = code.read_word(pc) else {
                stops.insert(pc, StopReason::Unreadable);
                break;
            };
            let Ok(d) = decode(word) else {
                stops.insert(pc, StopReason::Undecodable);
                break;
            };
            if !supported(&d) {
                stops.insert(pc, StopReason::Unsupported);
                break;
            }
            insts.insert(pc, d);
            if let Some((target, conditional, link)) = branch_info(pc, &d) {
                if link {
                    returns.insert(pc.wrapping_add(4));
                    if let Some(t) = target {
                        calls.insert(t);
                    }
                } else if let Some(t) = target {
                    if leaders.insert(t) || !insts.contains_key(&t) {
                        work.push(t);
                    }
                }
                // The not-taken path of a conditional, non-linking branch
                // stays in the region. Calls (`bl`, `bcl`) exit the region;
                // the dispatcher resumes at the return address later.
                if conditional && !link {
                    let next = pc.wrapping_add(4);
                    leaders.insert(next);
                    work.push(next);
                }
                break;
            }
            pc = pc.wrapping_add(4);
        }
    }

    // Partition into blocks.
    let mut blocks = BTreeMap::new();
    for &leader in &leaders {
        let mut b = GuestBlock {
            start: leader,
            insts: Vec::new(),
            end: BlockEnd::Branch,
        };
        let mut pc = leader;
        loop {
            match insts.get(&pc) {
                None => {
                    let reason = stops.get(&pc).copied().unwrap_or(StopReason::Limit);
                    b.end = BlockEnd::Stop { at: pc, reason };
                    break;
                }
                Some(d) => {
                    b.insts.push((pc, *d));
                    if branch_info(pc, d).is_some() {
                        b.end = BlockEnd::Branch;
                        break;
                    }
                    let next = pc.wrapping_add(4);
                    if leaders.contains(&next) {
                        b.end = BlockEnd::FallThrough(next);
                        break;
                    }
                    pc = next;
                }
            }
        }
        blocks.insert(leader, b);
    }
    Region {
        entry,
        blocks,
        call_targets: calls,
        return_points: returns,
        stops,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-encoded words (keeps this crate free of the encoder dependency).
    const LI_R3_0: u32 = 0x3860_0000; // li r3, 0
    const ADDI_R3_1: u32 = 0x3863_0001; // addi r3, r3, 1
    const CMPWI_R3_10: u32 = 0x2C03_000A; // cmpwi r3, 10
    const BLT_M8: u32 = 0x4180_FFF8; // blt -8
    const BLR: u32 = 0x4E80_0020;
    const BL_P8: u32 = 0x4800_0009; // bl +8
    const FADD: u32 = 0xFC20_102A;

    fn all(_: &Decoded) -> bool {
        true
    }

    #[test]
    fn loop_region() {
        // 0x100: li r3,0 ; 0x104: addi ; 0x108: cmpwi ; 0x10C: blt 0x104 ; 0x110: blr
        let code = CodeImage::new(0x100, vec![LI_R3_0, ADDI_R3_1, CMPWI_R3_10, BLT_M8, BLR]);
        let r = discover(&code, 0x100, Limits::default(), all);
        let starts: Vec<u32> = r.blocks.keys().copied().collect();
        assert_eq!(starts, vec![0x100, 0x104, 0x110]);
        assert_eq!(r.blocks[&0x100].end, BlockEnd::FallThrough(0x104));
        assert_eq!(r.blocks[&0x104].insts.len(), 3);
        assert_eq!(r.blocks[&0x104].end, BlockEnd::Branch);
        assert_eq!(r.blocks[&0x110].end, BlockEnd::Branch);
        assert_eq!(r.instruction_count(), 5);
    }

    #[test]
    fn calls_and_unsupported() {
        // 0x0: bl 0x8 ; 0x4: blr ; 0x8: fadd (unsupported here) ; 0xC: blr
        let code = CodeImage::new(0, vec![BL_P8, BLR, FADD, BLR]);
        let not_fp = |d: &Decoded| d.op != Opcode::Fadd;
        let r = discover(&code, 0, Limits::default(), not_fp);
        assert_eq!(r.call_targets.iter().copied().collect::<Vec<_>>(), vec![8]);
        assert_eq!(r.blocks.len(), 1);
        let r2 = discover(&code, 8, Limits::default(), not_fp);
        assert_eq!(
            r2.blocks[&8].end,
            BlockEnd::Stop {
                at: 8,
                reason: StopReason::Unsupported
            }
        );
        assert!(r2.blocks[&8].insts.is_empty());
    }

    #[test]
    fn unreadable_and_limit() {
        let code = CodeImage::new(0, vec![LI_R3_0, ADDI_R3_1]);
        let r = discover(&code, 0, Limits::default(), all);
        assert_eq!(
            r.blocks[&0].end,
            BlockEnd::Stop {
                at: 8,
                reason: StopReason::Unreadable
            }
        );
        let r = discover(
            &code,
            0,
            Limits {
                max_instructions: 1,
            },
            all,
        );
        assert_eq!(
            r.blocks[&0].end,
            BlockEnd::Stop {
                at: 4,
                reason: StopReason::Limit
            }
        );
    }
}
