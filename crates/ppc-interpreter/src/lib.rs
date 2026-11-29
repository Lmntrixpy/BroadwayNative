//! # bn-ppc-interpreter
//!
//! The reference interpreter for the Broadway (PowerPC 750CL) CPU.
//!
//! The interpreter defines the *semantics* every other execution engine
//! (in particular AOT-compiled native code) must reproduce exactly.
//!
//! Design rules:
//! * Every opcode the decoder knows is either implemented or returns
//!   [`ExecError::Unimplemented`] with the PC, the word and a reason. Nothing
//!   is silently treated as a no-op. Instructions whose architectural effect
//!   is genuinely nothing in this emulator (e.g. `sync`, `dcbt`) are executed
//!   as such and documented in `docs/PPC.md`.
//! * Architectural exceptions (DSI, ISI, program, system call, ...) are
//!   delivered to the guest exactly like the hardware does: SRR0/SRR1, MSR
//!   update, jump to the vector.
//! * Emulator limitations (e.g. hashed page-table translation, which is not
//!   implemented yet) are errors, never guesses.

mod exception;
mod exec;
mod fp;
mod mem;
pub mod mmu;

pub use exception::Exception;
pub use mmu::{Access, TranslateError};

use bn_memory::{Bus, BusError};
use bn_ppc_decoder::{decode, disassemble};
use bn_ppc_registers::{msr, pending, CpuState};
use std::fmt;

/// What to do with words that are not valid 750CL instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidInstructionPolicy {
    /// Deliver a program exception (illegal instruction), like the hardware.
    ProgramException,
    /// Stop with [`ExecError::InvalidInstruction`]. Default: during bring-up
    /// an illegal instruction almost always means an emulator bug.
    Error,
}

/// Interpreter configuration.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub invalid_instruction: InvalidInstructionPolicy,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            invalid_instruction: InvalidInstructionPolicy::Error,
        }
    }
}

/// Emulator-level failure: execution cannot continue faithfully.
#[derive(Debug, Clone, PartialEq)]
pub enum ExecError {
    /// The instruction or feature is valid on the hardware but not
    /// implemented by BroadwayNative yet.
    Unimplemented { pc: u32, word: u32, what: String },
    /// The word is not a valid instruction (with [`InvalidInstructionPolicy::Error`]).
    InvalidInstruction { pc: u32, word: u32 },
    /// A physical bus access failed (nothing is mapped there). The hardware
    /// behaviour for such accesses is not modelled yet.
    Bus { pc: u32, error: BusError },
}

impl ExecError {
    pub fn pc(&self) -> u32 {
        match self {
            ExecError::Unimplemented { pc, .. }
            | ExecError::InvalidInstruction { pc, .. }
            | ExecError::Bus { pc, .. } => *pc,
        }
    }
}

impl fmt::Display for ExecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExecError::Unimplemented { pc, word, what } => write!(
                f,
                "unimplemented at 0x{pc:08X} ({word:08X}: {}): {what}",
                disassemble(*pc, *word)
            ),
            ExecError::InvalidInstruction { pc, word } => {
                write!(f, "invalid instruction 0x{word:08X} at 0x{pc:08X}")
            }
            ExecError::Bus { pc, error } => write!(f, "{error} (pc 0x{pc:08X})"),
        }
    }
}

impl std::error::Error for ExecError {}

/// Result of a single [`Interpreter::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// One instruction completed normally.
    Executed,
    /// An exception or interrupt was delivered; the PC is now at its vector.
    Exception(Exception),
}

/// Internal: how an instruction ended.
pub(crate) enum Trap {
    Exception(Exception),
    Error(ExecError),
}

pub(crate) type ExecResult<T = Flow> = Result<T, Trap>;

/// Internal: control flow after an instruction.
pub(crate) enum Flow {
    Next,
    Jump(u32),
}

/// Execution context for a single instruction.
pub(crate) struct Ctx<'a> {
    pub cpu: &'a mut CpuState,
    pub bus: &'a mut dyn Bus,
    pub pc: u32,
    pub word: u32,
}

impl Ctx<'_> {
    pub fn unimplemented<T>(&self, what: impl Into<String>) -> ExecResult<T> {
        Err(Trap::Error(ExecError::Unimplemented {
            pc: self.pc,
            word: self.word,
            what: what.into(),
        }))
    }
}

/// The PowerPC interpreter. It holds no CPU state itself; state lives in
/// [`CpuState`] so that native code and the interpreter can share it.
#[derive(Debug, Clone, Default)]
pub struct Interpreter {
    pub config: Config,
    /// Number of instructions retired (including those that raised exceptions).
    pub retired: u64,
}

impl Interpreter {
    pub fn new(config: Config) -> Self {
        Self { config, retired: 0 }
    }

    /// Executes one instruction (or delivers one pending interrupt).
    pub fn step(&mut self, cpu: &mut CpuState, bus: &mut dyn Bus) -> Result<Step, ExecError> {
        // Asynchronous interrupts are taken between instructions.
        if cpu.msr & msr::EE != 0 && cpu.pending != 0 {
            let exc = if cpu.pending & pending::EXTERNAL != 0 {
                Exception::External
            } else {
                cpu.pending &= !pending::DECREMENTER;
                Exception::Decrementer
            };
            exception::deliver(cpu, exc, cpu.pc);
            return Ok(Step::Exception(exc));
        }

        let pc = cpu.pc;
        if cpu.msr & msr::LE != 0 {
            return Err(ExecError::Unimplemented {
                pc,
                word: 0,
                what: "little-endian mode (MSR[LE])".into(),
            });
        }

        let word = match self.fetch(cpu, bus, pc) {
            Ok(w) => w,
            Err(Trap::Exception(e)) => {
                exception::deliver(cpu, e, pc);
                return Ok(Step::Exception(e));
            }
            Err(Trap::Error(e)) => return Err(e),
        };

        let decoded = match decode(word) {
            Ok(d) => d,
            Err(_) => match self.config.invalid_instruction {
                InvalidInstructionPolicy::Error => {
                    return Err(ExecError::InvalidInstruction { pc, word })
                }
                InvalidInstructionPolicy::ProgramException => {
                    let e = Exception::Program {
                        reason: exception::PROGRAM_ILLEGAL,
                    };
                    exception::deliver(cpu, e, pc);
                    self.retired += 1;
                    return Ok(Step::Exception(e));
                }
            },
        };

        let mut ctx = Ctx { cpu, bus, pc, word };
        let result = exec::execute(&mut ctx, decoded);
        let cpu = ctx.cpu;
        match result {
            Ok(Flow::Next) => {
                cpu.pc = pc.wrapping_add(4);
                self.retired += 1;
                Ok(Step::Executed)
            }
            Ok(Flow::Jump(target)) => {
                cpu.pc = target;
                self.retired += 1;
                Ok(Step::Executed)
            }
            Err(Trap::Exception(e)) => {
                exception::deliver(cpu, e, pc);
                self.retired += 1;
                Ok(Step::Exception(e))
            }
            Err(Trap::Error(e)) => Err(e),
        }
    }

    /// Runs until `stop(cpu)` returns true, `max_steps` instructions have
    /// executed, or an error occurs. Returns the number of steps taken.
    pub fn run_until(
        &mut self,
        cpu: &mut CpuState,
        bus: &mut dyn Bus,
        max_steps: u64,
        mut stop: impl FnMut(&CpuState) -> bool,
    ) -> Result<u64, ExecError> {
        let mut n = 0;
        while n < max_steps && !stop(cpu) {
            self.step(cpu, bus)?;
            n += 1;
        }
        Ok(n)
    }

    fn fetch(&self, cpu: &mut CpuState, bus: &mut dyn Bus, pc: u32) -> ExecResult<u32> {
        let phys =
            mmu::translate(cpu, pc, Access::Fetch).map_err(|e| mmu::to_trap(e, pc, 0, pc))?;
        bus.read_u32(phys)
            .map_err(|error| Trap::Error(ExecError::Bus { pc, error }))
    }
}

/// Divide-word result for the cases the architecture leaves undefined
/// (`b == 0` or `0x80000000 / -1`). BroadwayNative defines them as
/// `0xFFFFFFFF` if the dividend is negative, else `0`.
///
/// **Unverified against hardware**; this rule is shared by the interpreter
/// and the AOT back end so both engines agree. See `docs/PPC.md`.
pub const fn divw(a: u32, b: u32) -> u32 {
    let (sa, sb) = (a as i32, b as i32);
    if sb == 0 || (sa == i32::MIN && sb == -1) {
        if sa < 0 {
            u32::MAX
        } else {
            0
        }
    } else {
        sa.wrapping_div(sb) as u32
    }
}

/// Unsigned divide-word; division by zero yields 0 (unverified, see [`divw`]).
pub const fn divwu(a: u32, b: u32) -> u32 {
    if b == 0 {
        0
    } else {
        a / b
    }
}

#[cfg(test)]
mod tests;
