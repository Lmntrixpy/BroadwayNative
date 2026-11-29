//! # bn-aot-dispatcher
//!
//! Runs Broadway code by switching transparently between AOT-compiled native
//! regions and the PowerPC interpreter.
//!
//! * A guest PC with a native entry whose code fingerprint matches the code
//!   in guest memory runs natively.
//! * Everything else runs in the interpreter, one instruction at a time,
//!   until a native entry is reached again.
//! * A native region exits with a reason: `Branch`/`Budget` continue at the
//!   new PC; `Fallback`/`Fault` make the interpreter execute exactly one
//!   instruction at the exit PC (the unsupported or faulting instruction).
//! * `icbi` invalidates all fingerprint checks, so modified code is detected.
//!
//! The dispatcher is generic over a [`Backend`] so the same logic drives
//! real native code (`bn-aot-runtime`) and test back ends (IR evaluation).

use bn_memory::{Bus, BusResult};
use bn_ppc_interpreter::mmu::{translate, Access};
use bn_ppc_interpreter::{ExecError, Interpreter};
use bn_ppc_registers::{msr, CpuState};
use exit::ExitCode;
use std::collections::HashMap;
use std::fmt;

/// Exit codes returned by native regions (mirrors `bn_ppc_ir::ExitReason`;
/// duplicated here so the runtime path does not depend on the IR crate).
mod exit {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ExitCode {
        Branch,
        Fallback,
        Fault,
        Budget,
    }
    impl ExitCode {
        pub fn from_code(c: u32) -> Option<Self> {
            Some(match c {
                0 => ExitCode::Branch,
                1 => ExitCode::Fallback,
                2 => ExitCode::Fault,
                3 => ExitCode::Budget,
                _ => return None,
            })
        }
    }
}

/// Source of native (or native-like) code for guest PCs.
pub trait Backend {
    /// Index of the region whose entry is `pc`.
    fn lookup(&self, pc: u32) -> Option<usize>;
    /// Guest code `(start, word_count)` ranges and fingerprint of region `idx`.
    fn code_info(&self, idx: usize) -> (&[(u32, u32)], u64);
    /// Executes region `idx`; returns the raw exit code.
    fn call(&mut self, idx: usize, cpu: &mut CpuState, bus: &mut dyn Bus) -> u32;
}

/// Native back end over a static table of linked AOT entries.
#[derive(Debug, Clone)]
pub struct NativeBackend {
    entries: &'static [bn_aot_runtime::AotEntry],
    by_pc: HashMap<u32, usize>,
}

impl NativeBackend {
    pub fn new(entries: &'static [bn_aot_runtime::AotEntry]) -> Self {
        let by_pc = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.guest_pc, i))
            .collect();
        Self { entries, by_pc }
    }
    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Backend for NativeBackend {
    fn lookup(&self, pc: u32) -> Option<usize> {
        self.by_pc.get(&pc).copied()
    }
    fn code_info(&self, idx: usize) -> (&[(u32, u32)], u64) {
        let e = &self.entries[idx];
        (e.code_ranges, e.code_hash)
    }
    fn call(&mut self, idx: usize, cpu: &mut CpuState, bus: &mut dyn Bus) -> u32 {
        // SAFETY: entries come from the generated AOT table, which is built
        // by bn-aarch64-codegen for this CpuState layout.
        unsafe { bn_aot_runtime::call(&self.entries[idx], cpu, bus) }
    }
}

/// A back end with no native code (pure interpretation).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoBackend;

impl Backend for NoBackend {
    fn lookup(&self, _: u32) -> Option<usize> {
        None
    }
    fn code_info(&self, _: usize) -> (&[(u32, u32)], u64) {
        (&[], 0)
    }
    fn call(&mut self, _: usize, _: &mut CpuState, _: &mut dyn Bus) -> u32 {
        unreachable!("NoBackend has no regions")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DispatchError {
    Exec(ExecError),
    /// A native region returned an exit code that does not exist.
    BadExitCode {
        pc: u32,
        code: u32,
    },
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DispatchError::Exec(e) => write!(f, "{e}"),
            DispatchError::BadExitCode { pc, code } => write!(
                f,
                "native code returned invalid exit code {code} (pc 0x{pc:08X})"
            ),
        }
    }
}

impl std::error::Error for DispatchError {}

impl From<ExecError> for DispatchError {
    fn from(e: ExecError) -> Self {
        DispatchError::Exec(e)
    }
}

/// Execution statistics.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub native_calls: u64,
    pub interpreted: u64,
    pub fallbacks: u64,
    pub faults: u64,
    pub budget_exits: u64,
    pub rejected_regions: u64,
}

/// Why [`Dispatcher::run`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunEnd {
    ReachedStop,
    StepLimit,
}

/// Bus wrapper that notices instruction-cache invalidation.
struct TrackingBus<'a> {
    inner: &'a mut dyn Bus,
    icbi: bool,
}

impl Bus for TrackingBus<'_> {
    fn read_u8(&mut self, a: u32) -> BusResult<u8> {
        self.inner.read_u8(a)
    }
    fn read_u16(&mut self, a: u32) -> BusResult<u16> {
        self.inner.read_u16(a)
    }
    fn read_u32(&mut self, a: u32) -> BusResult<u32> {
        self.inner.read_u32(a)
    }
    fn write_u8(&mut self, a: u32, v: u8) -> BusResult<()> {
        self.inner.write_u8(a, v)
    }
    fn write_u16(&mut self, a: u32, v: u16) -> BusResult<()> {
        self.inner.write_u16(a, v)
    }
    fn write_u32(&mut self, a: u32, v: u32) -> BusResult<()> {
        self.inner.write_u32(a, v)
    }
    fn invalidate_icache(&mut self, addr: u32) {
        self.icbi = true;
        self.inner.invalidate_icache(addr);
    }
}

/// The hybrid AOT/interpreter dispatcher.
#[derive(Debug)]
pub struct Dispatcher<B: Backend> {
    pub backend: B,
    pub interp: Interpreter,
    /// Execution budget given to each native call (see `CpuState::downcount`).
    pub budget: i32,
    pub stats: Stats,
    /// Cached fingerprint check results per region index.
    validated: HashMap<usize, bool>,
}

impl<B: Backend> Dispatcher<B> {
    pub fn new(backend: B, interp: Interpreter) -> Self {
        Self {
            backend,
            interp,
            budget: 10_000,
            stats: Stats::default(),
            validated: HashMap::new(),
        }
    }

    /// Checks that the guest code in memory matches what region `idx` was
    /// compiled from.
    fn region_valid(&mut self, idx: usize, cpu: &CpuState, bus: &mut dyn Bus) -> bool {
        if let Some(&v) = self.validated.get(&idx) {
            return v;
        }
        let (ranges, hash) = self.backend.code_info(idx);
        let mut words = Vec::new();
        let mut ok = true;
        'outer: for &(start, count) in ranges {
            for k in 0..count {
                let ea = start.wrapping_add(4 * k);
                match translate(cpu, ea, Access::Fetch)
                    .ok()
                    .and_then(|p| bus.read_u32(p).ok())
                {
                    Some(w) => words.push((ea, w)),
                    None => {
                        ok = false;
                        break 'outer;
                    }
                }
            }
        }
        let valid = ok && bn_common::code_fingerprint(words) == hash;
        if !valid {
            self.stats.rejected_regions += 1;
        }
        self.validated.insert(idx, valid);
        valid
    }

    /// Runs until `cpu.pc == stop_pc` or `max_steps` dispatch steps (native
    /// calls + interpreted instructions) have been taken.
    pub fn run(
        &mut self,
        cpu: &mut CpuState,
        bus: &mut dyn Bus,
        stop_pc: u32,
        max_steps: u64,
    ) -> Result<RunEnd, DispatchError> {
        let mut steps = 0u64;
        loop {
            if cpu.pc == stop_pc {
                return Ok(RunEnd::ReachedStop);
            }
            if steps >= max_steps {
                return Ok(RunEnd::StepLimit);
            }
            steps += 1;
            let interrupt_pending = cpu.pending != 0 && cpu.msr & msr::EE != 0;
            let native_ok = cpu.msr & msr::LE == 0 && !interrupt_pending;
            if native_ok {
                if let Some(idx) = self.backend.lookup(cpu.pc) {
                    if self.region_valid(idx, cpu, bus) {
                        let pc = cpu.pc;
                        cpu.downcount = self.budget;
                        let code = self.backend.call(idx, cpu, bus);
                        self.stats.native_calls += 1;
                        match ExitCode::from_code(code) {
                            Some(ExitCode::Branch) => {}
                            Some(ExitCode::Budget) => self.stats.budget_exits += 1,
                            Some(c @ (ExitCode::Fallback | ExitCode::Fault)) => {
                                if c == ExitCode::Fault {
                                    self.stats.faults += 1;
                                } else {
                                    self.stats.fallbacks += 1;
                                }
                                self.interpret_one(cpu, bus)?;
                            }
                            None => return Err(DispatchError::BadExitCode { pc, code }),
                        }
                        continue;
                    }
                }
            }
            self.interpret_one(cpu, bus)?;
        }
    }

    fn interpret_one(
        &mut self,
        cpu: &mut CpuState,
        bus: &mut dyn Bus,
    ) -> Result<(), DispatchError> {
        let mut tb = TrackingBus {
            inner: bus,
            icbi: false,
        };
        let r = self.interp.step(cpu, &mut tb);
        if tb.icbi {
            self.validated.clear();
        }
        self.stats.interpreted += 1;
        r.map(|_| ()).map_err(DispatchError::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bn_memory::FlatRam;

    #[test]
    fn interpreter_only_run() {
        let mut ram = FlatRam::new(0, 0x1000);
        // li r3, 5 ; addi r3, r3, 1 ; blr
        ram.load_words(0x100, &[0x3860_0005, 0x3863_0001, 0x4E80_0020])
            .unwrap();
        let mut cpu = CpuState::new();
        cpu.pc = 0x100;
        cpu.lr = 0xDEAD_0000;
        let mut d = Dispatcher::new(NoBackend, Interpreter::default());
        assert_eq!(
            d.run(&mut cpu, &mut ram, 0xDEAD_0000, 100).unwrap(),
            RunEnd::ReachedStop
        );
        assert_eq!(cpu.gpr[3], 6);
        assert_eq!(d.stats.interpreted, 3);
    }
}
