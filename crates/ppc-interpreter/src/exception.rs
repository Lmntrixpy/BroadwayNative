//! Exception and interrupt delivery (750CL semantics).

use bn_ppc_registers::{msr, CpuState};

/// SRR1 reason bits for program exceptions.
#[allow(dead_code)] // used once FP-enabled exception traps are implemented
pub const PROGRAM_FP_ENABLED: u32 = 1 << 20;
pub const PROGRAM_ILLEGAL: u32 = 1 << 19;
pub const PROGRAM_PRIVILEGED: u32 = 1 << 18;
pub const PROGRAM_TRAP: u32 = 1 << 17;

/// An architectural exception or interrupt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exception {
    SystemReset,
    MachineCheck,
    /// Data storage interrupt: DAR and DSISR values.
    Dsi {
        dar: u32,
        dsisr: u32,
    },
    /// Instruction storage interrupt: exception-specific SRR1 bits.
    Isi {
        srr1: u32,
    },
    External,
    /// Alignment interrupt: DAR and DSISR values.
    Alignment {
        dar: u32,
        dsisr: u32,
    },
    /// Program interrupt with SRR1 reason bits (`PROGRAM_*`).
    Program {
        reason: u32,
    },
    FpUnavailable,
    Decrementer,
    SystemCall,
    Trace,
    PerformanceMonitor,
}

impl Exception {
    /// Vector offset (added to 0 or 0xFFF00000 depending on MSR[IP]).
    pub const fn vector(self) -> u32 {
        match self {
            Exception::SystemReset => 0x100,
            Exception::MachineCheck => 0x200,
            Exception::Dsi { .. } => 0x300,
            Exception::Isi { .. } => 0x400,
            Exception::External => 0x500,
            Exception::Alignment { .. } => 0x600,
            Exception::Program { .. } => 0x700,
            Exception::FpUnavailable => 0x800,
            Exception::Decrementer => 0x900,
            Exception::SystemCall => 0xC00,
            Exception::Trace => 0xD00,
            Exception::PerformanceMonitor => 0xF00,
        }
    }
}

/// MSR bits copied into SRR1 (bits 16-23, 25-27, 30-31) and restored by `rfi`.
pub const SRR1_MSR_MASK: u32 = 0x0000_FF73;

/// Delivers `exc`. `pc` is the address of the instruction that caused it (or,
/// for asynchronous interrupts, the next instruction to execute).
pub(crate) fn deliver(cpu: &mut CpuState, exc: Exception, pc: u32) {
    let mut extra = 0;
    let mut srr0 = pc;
    match exc {
        Exception::Dsi { dar, dsisr } | Exception::Alignment { dar, dsisr } => {
            cpu.dar = dar;
            cpu.dsisr = dsisr;
        }
        Exception::Isi { srr1 } => extra = srr1,
        Exception::Program { reason } => extra = reason,
        Exception::SystemCall => srr0 = pc.wrapping_add(4),
        _ => {}
    }
    cpu.srr0 = srr0;
    cpu.srr1 = (cpu.msr & SRR1_MSR_MASK) | extra;
    let mut keep = msr::ME | msr::IP | msr::ILE;
    if matches!(exc, Exception::MachineCheck) {
        keep &= !msr::ME;
    }
    let mut new_msr = cpu.msr & keep;
    if cpu.msr & msr::ILE != 0 {
        new_msr |= msr::LE;
    }
    let base = if cpu.msr & msr::IP != 0 {
        0xFFF0_0000
    } else {
        0
    };
    cpu.msr = new_msr;
    cpu.pc = base | exc.vector();
}
