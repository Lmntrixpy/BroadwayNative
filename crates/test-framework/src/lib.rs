//! # bn-test-framework
//!
//! Shared infrastructure for BroadwayNative's differential tests:
//!
//! * [`programs`]: self-written PowerPC test programs (no Nintendo code),
//! * [`Rng`]: a tiny deterministic PRNG (no external dependencies),
//! * [`random_state`] / [`Machine`]: reproducible initial machine states,
//! * [`IrBackend`]: a dispatcher back end that *evaluates* optimized IR,
//!   so the whole compiler front/middle end can be checked without native
//!   code,
//! * [`run_reference`] / [`compare`]: run a program in the interpreter alone
//!   and compare final states.

pub mod programs;

use bn_aot_dispatcher::{Backend, DispatchError, Dispatcher, RunEnd};
use bn_memory::{Bus, FlatRam};
use bn_ppc_interpreter::mmu::{translate, Access};
use bn_ppc_interpreter::{ExecError, Interpreter};
use bn_ppc_ir::eval::{self, Env};
use bn_ppc_ir::{Function, GuestReg, MemSize};
use bn_ppc_registers::{msr, xer, CpuState};
use std::collections::HashMap;

/// Return address that ends a test program (`blr` to it stops execution).
pub const STOP: u32 = 0xDEAD_0000;
/// RAM size of the test machine (physical 0..RAM_SIZE).
pub const RAM_SIZE: usize = 0x10_0000;

/// xorshift64* PRNG.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    /// Random value biased towards interesting edge cases.
    pub fn interesting_u32(&mut self) -> u32 {
        const EDGES: [u32; 10] = [
            0,
            1,
            2,
            0x7FFF_FFFF,
            0x8000_0000,
            0xFFFF_FFFF,
            0xFFFF_FFFE,
            0x8000_0001,
            0xFFFF,
            0x1_0000,
        ];
        match self.next_u32() % 4 {
            0 => EDGES[(self.next_u32() % EDGES.len() as u32) as usize],
            1 => self.next_u32() & 0xFF,
            _ => self.next_u32(),
        }
    }
}

/// A test machine: CPU state and RAM.
#[derive(Debug, Clone)]
pub struct Machine {
    pub cpu: CpuState,
    pub ram: FlatRam,
}

/// Builds a reproducible random machine with `program` loaded.
pub fn random_state(program: &programs::Program, seed: u64) -> Machine {
    let mut rng = Rng::new(seed);
    let mut cpu = CpuState::new();
    for r in cpu.gpr.iter_mut() {
        *r = rng.interesting_u32();
    }
    cpu.cr = rng.next_u32();
    cpu.xer = rng.next_u32() & xer::MASK;
    cpu.ctr = rng.interesting_u32();
    for f in cpu.fpr.iter_mut() {
        *f = [
            (rng.next_u32() as i32) as f64 / 7.0,
            (rng.next_u32() as i32) as f64 / 3.0,
        ];
    }
    cpu.tbl = rng.next_u32();
    cpu.tbu = rng.next_u32();
    cpu.msr = msr::FP;
    cpu.pc = program.entry;
    cpu.lr = STOP;
    let mut ram = FlatRam::new(0, RAM_SIZE);
    // Random data area so loads see varied values.
    for k in 0..0x1000u32 {
        ram.write_u8(programs::DATA + k, rng.next_u32() as u8)
            .unwrap();
    }
    ram.load_words(program.base, &program.words).unwrap();
    Machine { cpu, ram }
}

/// Outcome of running a program.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Finished,
    Error(ExecError),
    StepLimit,
}

/// Runs a program in the interpreter only (the reference).
pub fn run_reference(m: &mut Machine, max_steps: u64) -> Outcome {
    let mut interp = Interpreter::default();
    match interp.run_until(&mut m.cpu, &mut m.ram, max_steps, |c| c.pc == STOP) {
        Ok(_) if m.cpu.pc == STOP => Outcome::Finished,
        Ok(_) => Outcome::StepLimit,
        Err(e) => Outcome::Error(e),
    }
}

/// Runs a program through a dispatcher with the given back end.
pub fn run_dispatch<B: Backend>(d: &mut Dispatcher<B>, m: &mut Machine, max_steps: u64) -> Outcome {
    match d.run(&mut m.cpu, &mut m.ram, STOP, max_steps) {
        Ok(RunEnd::ReachedStop) => Outcome::Finished,
        Ok(RunEnd::StepLimit) => Outcome::StepLimit,
        Err(DispatchError::Exec(e)) => Outcome::Error(e),
        Err(e) => panic!("dispatcher failure: {e}"),
    }
}

/// Compares two machines; returns a list of differences (empty = equal).
pub fn compare(a: &Machine, b: &Machine) -> Vec<String> {
    let mut d = a.cpu.diff(&b.cpu);
    let (x, y) = (a.ram.bytes(), b.ram.bytes());
    if let Some(pos) = x.iter().zip(y).position(|(p, q)| p != q) {
        d.push(format!(
            "memory differs first at 0x{pos:08X}: {:02X} != {:02X}",
            x[pos], y[pos]
        ));
    }
    d
}

/// IR environment over a CPU state and a bus (with MMU translation).
#[allow(missing_debug_implementations)]
pub struct CpuEnv<'a> {
    pub cpu: &'a mut CpuState,
    pub bus: &'a mut dyn Bus,
}

impl Env for CpuEnv<'_> {
    fn get(&mut self, r: GuestReg) -> u64 {
        let c = &self.cpu;
        match r {
            GuestReg::Gpr(n) => c.gpr[n as usize] as u64,
            GuestReg::Lr => c.lr as u64,
            GuestReg::Ctr => c.ctr as u64,
            GuestReg::Cr => c.cr as u64,
            GuestReg::Xer => c.xer as u64,
            GuestReg::Downcount => c.downcount as u32 as u64,
            GuestReg::Fpr(n, h) => c.fpr[n as usize][h as usize].to_bits(),
        }
    }
    fn set(&mut self, r: GuestReg, v: u64) {
        let c = &mut self.cpu;
        match r {
            GuestReg::Gpr(n) => c.gpr[n as usize] = v as u32,
            GuestReg::Lr => c.lr = v as u32,
            GuestReg::Ctr => c.ctr = v as u32,
            GuestReg::Cr => c.cr = v as u32,
            GuestReg::Xer => c.xer = v as u32,
            GuestReg::Downcount => c.downcount = v as u32 as i32,
            GuestReg::Fpr(n, h) => c.fpr[n as usize][h as usize] = f64::from_bits(v),
        }
    }
    fn load(&mut self, size: MemSize, addr: u32) -> Option<u32> {
        let p = translate(self.cpu, addr, Access::Read).ok()?;
        match size {
            MemSize::U8 => self.bus.read_u8(p).ok().map(u32::from),
            MemSize::U16 => self.bus.read_u16(p).ok().map(u32::from),
            MemSize::U32 => self.bus.read_u32(p).ok(),
        }
    }
    fn store(&mut self, size: MemSize, addr: u32, value: u32) -> bool {
        let Ok(p) = translate(self.cpu, addr, Access::Write) else {
            return false;
        };
        match size {
            MemSize::U8 => self.bus.write_u8(p, value as u8).is_ok(),
            MemSize::U16 => self.bus.write_u16(p, value as u16).is_ok(),
            MemSize::U32 => self.bus.write_u32(p, value).is_ok(),
        }
    }
}

/// One region for the [`IrBackend`].
#[derive(Debug, Clone)]
pub struct IrRegion {
    pub entry: u32,
    pub func: Function,
    pub code_ranges: Vec<(u32, u32)>,
    pub code_hash: u64,
}

/// Dispatcher back end that evaluates IR instead of running native code.
#[derive(Debug, Clone, Default)]
pub struct IrBackend {
    pub regions: Vec<IrRegion>,
    by_pc: HashMap<u32, usize>,
}

impl IrBackend {
    pub fn new(regions: Vec<IrRegion>) -> Self {
        let by_pc = regions
            .iter()
            .enumerate()
            .map(|(i, r)| (r.entry, i))
            .collect();
        Self { regions, by_pc }
    }
}

impl Backend for IrBackend {
    fn lookup(&self, pc: u32) -> Option<usize> {
        self.by_pc.get(&pc).copied()
    }
    fn code_info(&self, idx: usize) -> (&[(u32, u32)], u64) {
        let r = &self.regions[idx];
        (&r.code_ranges, r.code_hash)
    }
    fn call(&mut self, idx: usize, cpu: &mut CpuState, bus: &mut dyn Bus) -> u32 {
        let mut env = CpuEnv { cpu, bus };
        match eval::run(&self.regions[idx].func, &mut env, 10_000_000) {
            Ok(o) => {
                env.cpu.pc = o.pc;
                o.reason as u32
            }
            Err(e) => panic!(
                "IR evaluation failed in region 0x{:08X}: {e}",
                self.regions[idx].entry
            ),
        }
    }
}
