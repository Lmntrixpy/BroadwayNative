//! # bn-starlet
//!
//! Interpreter for Starlet, the Wii's ARM926EJ-S (ARMv5TEJ) I/O processor
//! that runs IOS. This is entirely separate from the Broadway (PowerPC)
//! code path.
//!
//! Starlet runs **big-endian** (BE-32); memory goes through the same
//! big-endian [`Bus`] trait as Broadway.
//!
//! ## Implemented
//! * ARM state: data processing with the full barrel shifter, multiplies
//!   (incl. long and ARMv5TE DSP `SMLA<x><y>`/`SMUL<x><y>`/`SMLAW<y>`/
//!   `SMULW<y>`/`SMLAL<x><y>`), saturating `QADD`/`QSUB`/`QDADD`/`QDSUB`,
//!   `CLZ`, all single/half/double/signed loads and stores, `LDM`/`STM`
//!   (incl. user-bank and CPSR-restoring forms), `SWP`/`SWPB`,
//!   `B`/`BL`/`BX`/`BLX`, `MRS`/`MSR`, `SWI`, `PLD` (hint).
//! * Thumb state: all ARMv5T formats including `BLX`.
//! * Processor modes with banked registers and SPSRs; reset/undefined/SWI/
//!   IRQ/FIQ exceptions, low or high vectors.
//! * CP15: ID, control register (V bit), TTB, DACR, FSR/FAR, cache and TLB
//!   maintenance (no cache is modelled, so they have no effect), wait for
//!   interrupt.
//!
//! ## Not implemented (returns [`StarletError::Unimplemented`])
//! The MMU (CP15 c1 M bit), protection/alignment faults, TCM and cache
//! lockdown, other coprocessors, `BKPT`, Jazelle (`BXJ`). Unmapped bus
//! accesses are reported as errors instead of data aborts.

mod arm;
mod thumb;

use bn_memory::{Bus, BusError};
use std::fmt;

pub mod mode {
    pub const USR: u32 = 0x10;
    pub const FIQ: u32 = 0x11;
    pub const IRQ: u32 = 0x12;
    pub const SVC: u32 = 0x13;
    pub const ABT: u32 = 0x17;
    pub const UND: u32 = 0x1B;
    pub const SYS: u32 = 0x1F;
}

pub mod psr {
    pub const N: u32 = 1 << 31;
    pub const Z: u32 = 1 << 30;
    pub const C: u32 = 1 << 29;
    pub const V: u32 = 1 << 28;
    pub const Q: u32 = 1 << 27;
    pub const I: u32 = 1 << 7;
    pub const F: u32 = 1 << 6;
    pub const T: u32 = 1 << 5;
    pub const MODE: u32 = 0x1F;
}

/// ARM926EJ-S main ID register value (r0p5).
pub const MAIN_ID: u32 = 0x4106_9265;

#[derive(Debug, Clone, PartialEq)]
pub enum StarletError {
    Unimplemented { pc: u32, word: u32, what: String },
    Bus { pc: u32, error: BusError },
}

impl fmt::Display for StarletError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StarletError::Unimplemented { pc, word, what } => {
                write!(
                    f,
                    "Starlet: unimplemented at 0x{pc:08X} (0x{word:08X}): {what}"
                )
            }
            StarletError::Bus { pc, error } => write!(f, "Starlet: {error} (pc 0x{pc:08X})"),
        }
    }
}

impl std::error::Error for StarletError {}

pub type Result<T> = std::result::Result<T, StarletError>;

/// Exceptions (vector offsets).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exception {
    Reset,
    Undefined,
    Swi,
    PrefetchAbort,
    DataAbort,
    Irq,
    Fiq,
}

impl Exception {
    fn vector(self) -> u32 {
        match self {
            Exception::Reset => 0x00,
            Exception::Undefined => 0x04,
            Exception::Swi => 0x08,
            Exception::PrefetchAbort => 0x0C,
            Exception::DataAbort => 0x10,
            Exception::Irq => 0x18,
            Exception::Fiq => 0x1C,
        }
    }
    fn mode(self) -> u32 {
        match self {
            Exception::Reset | Exception::Swi => mode::SVC,
            Exception::Undefined => mode::UND,
            Exception::PrefetchAbort | Exception::DataAbort => mode::ABT,
            Exception::Irq => mode::IRQ,
            Exception::Fiq => mode::FIQ,
        }
    }
}

/// CP15 system control coprocessor state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cp15 {
    pub control: u32,
    pub ttb: u32,
    pub dacr: u32,
    pub dfsr: u32,
    pub ifsr: u32,
    pub far: u32,
}

/// Result of one [`Starlet::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Executed,
    Exception(Exception),
    /// Waiting for an interrupt (CP15 wait-for-interrupt).
    Halted,
}

/// Starlet CPU state.
#[derive(Debug, Clone)]
pub struct Starlet {
    /// Current register view (r15 = address of the current instruction
    /// while executing; reads of r15 return the pipelined value).
    pub r: [u32; 16],
    pub cpsr: u32,
    pub cp15: Cp15,
    /// External interrupt lines.
    pub irq_line: bool,
    pub fiq_line: bool,
    pub halted: bool,
    usr_r8_12: [u32; 5],
    fiq_r8_12: [u32; 5],
    /// Banked r13/r14: usr/sys, fiq, irq, svc, abt, und.
    sp_lr: [[u32; 2]; 6],
    /// SPSRs: fiq, irq, svc, abt, und.
    spsr: [u32; 5],
    pub(crate) pc: u32,
    pub(crate) word: u32,
    pub(crate) branched: bool,
}

impl Default for Starlet {
    fn default() -> Self {
        Self::new()
    }
}

fn bank_index(m: u32) -> usize {
    match m {
        mode::FIQ => 1,
        mode::IRQ => 2,
        mode::SVC => 3,
        mode::ABT => 4,
        mode::UND => 5,
        _ => 0,
    }
}

impl Starlet {
    /// Reset state: SVC mode, IRQ/FIQ disabled, ARM state, PC = 0.
    pub fn new() -> Self {
        Self {
            r: [0; 16],
            cpsr: mode::SVC | psr::I | psr::F,
            cp15: Cp15::default(),
            irq_line: false,
            fiq_line: false,
            halted: false,
            usr_r8_12: [0; 5],
            fiq_r8_12: [0; 5],
            sp_lr: [[0; 2]; 6],
            spsr: [0; 5],
            pc: 0,
            word: 0,
            branched: false,
        }
    }

    pub fn mode(&self) -> u32 {
        self.cpsr & psr::MODE
    }

    pub fn thumb(&self) -> bool {
        self.cpsr & psr::T != 0
    }

    pub(crate) fn unimpl<T>(&self, what: impl Into<String>) -> Result<T> {
        Err(StarletError::Unimplemented {
            pc: self.pc,
            word: self.word,
            what: what.into(),
        })
    }

    fn valid_mode(m: u32) -> bool {
        matches!(
            m,
            mode::USR | mode::FIQ | mode::IRQ | mode::SVC | mode::ABT | mode::UND | mode::SYS
        )
    }

    /// Switches the register bank to `new` mode (CPSR mode bits are set by
    /// the caller).
    fn switch_bank(&mut self, old: u32, new: u32) {
        if old == new {
            return;
        }
        if old == mode::FIQ {
            self.fiq_r8_12.copy_from_slice(&self.r[8..13]);
        } else {
            self.usr_r8_12.copy_from_slice(&self.r[8..13]);
        }
        self.sp_lr[bank_index(old)] = [self.r[13], self.r[14]];
        if new == mode::FIQ {
            self.r[8..13].copy_from_slice(&self.fiq_r8_12);
        } else {
            self.r[8..13].copy_from_slice(&self.usr_r8_12);
        }
        [self.r[13], self.r[14]] = self.sp_lr[bank_index(new)];
    }

    /// Writes CPSR (all bits), switching banks as needed.
    pub(crate) fn set_cpsr(&mut self, v: u32) -> Result<()> {
        let new = v & psr::MODE;
        if !Self::valid_mode(new) {
            return self.unimpl(format!("invalid processor mode 0x{new:02X}"));
        }
        self.switch_bank(self.mode(), new);
        self.cpsr = v;
        Ok(())
    }

    pub fn spsr(&self) -> Option<u32> {
        match self.mode() {
            mode::USR | mode::SYS => None,
            m => Some(self.spsr[bank_index(m) - 1]),
        }
    }

    pub(crate) fn set_spsr(&mut self, v: u32) {
        let m = self.mode();
        if !matches!(m, mode::USR | mode::SYS) {
            self.spsr[bank_index(m) - 1] = v;
        }
    }

    /// User-bank register (for LDM/STM with the S bit).
    pub(crate) fn user_reg(&self, i: usize) -> u32 {
        match (i, self.mode()) {
            (8..=12, mode::FIQ) => self.usr_r8_12[i - 8],
            (13 | 14, m) if bank_index(m) != 0 => self.sp_lr[0][i - 13],
            _ => self.r[i],
        }
    }

    pub(crate) fn set_user_reg(&mut self, i: usize, v: u32) {
        match (i, self.mode()) {
            (8..=12, mode::FIQ) => self.usr_r8_12[i - 8] = v,
            (13 | 14, m) if bank_index(m) != 0 => self.sp_lr[0][i - 13] = v,
            _ => self.r[i] = v,
        }
    }

    /// Takes an exception. `return_addr` is stored in the new mode's LR.
    pub fn raise(&mut self, e: Exception, return_addr: u32) {
        let old = self.cpsr;
        let new_mode = e.mode();
        self.switch_bank(self.mode(), new_mode);
        self.cpsr = (old & !(psr::MODE | psr::T)) | new_mode | psr::I;
        if matches!(e, Exception::Reset | Exception::Fiq) {
            self.cpsr |= psr::F;
        }
        self.set_spsr(old);
        self.r[14] = return_addr;
        let base = if self.cp15.control & (1 << 13) != 0 {
            0xFFFF_0000
        } else {
            0
        };
        self.r[15] = base + e.vector();
        self.halted = false;
    }

    pub(crate) fn flag(&self, f: u32) -> bool {
        self.cpsr & f != 0
    }

    pub(crate) fn set_nz(&mut self, v: u32) {
        self.cpsr &= !(psr::N | psr::Z);
        if v & 0x8000_0000 != 0 {
            self.cpsr |= psr::N;
        }
        if v == 0 {
            self.cpsr |= psr::Z;
        }
    }

    pub(crate) fn set_flag(&mut self, f: u32, on: bool) {
        if on {
            self.cpsr |= f;
        } else {
            self.cpsr &= !f;
        }
    }

    /// Evaluates a condition code.
    pub(crate) fn cond(&self, c: u32) -> bool {
        let (n, z, cf, v) = (
            self.flag(psr::N),
            self.flag(psr::Z),
            self.flag(psr::C),
            self.flag(psr::V),
        );
        match c {
            0x0 => z,
            0x1 => !z,
            0x2 => cf,
            0x3 => !cf,
            0x4 => n,
            0x5 => !n,
            0x6 => v,
            0x7 => !v,
            0x8 => cf && !z,
            0x9 => !cf || z,
            0xA => n == v,
            0xB => n != v,
            0xC => !z && n == v,
            0xD => z || n != v,
            _ => true,
        }
    }

    /// Branch to `target`; bit 0 selects Thumb state (interworking).
    pub(crate) fn branch_exchange(&mut self, target: u32) {
        self.set_flag(psr::T, target & 1 != 0);
        self.r[15] = if target & 1 != 0 {
            target & !1
        } else {
            target & !3
        };
        self.branched = true;
    }

    pub(crate) fn branch(&mut self, target: u32) {
        self.r[15] = target;
        self.branched = true;
    }

    // ---------- memory ----------
    fn bus_err(&self, error: BusError) -> StarletError {
        StarletError::Bus { pc: self.pc, error }
    }
    pub(crate) fn rd8(&self, bus: &mut dyn Bus, a: u32) -> Result<u32> {
        bus.read_u8(a).map(u32::from).map_err(|e| self.bus_err(e))
    }
    pub(crate) fn rd16(&self, bus: &mut dyn Bus, a: u32) -> Result<u32> {
        bus.read_u16(a & !1)
            .map(u32::from)
            .map_err(|e| self.bus_err(e))
    }
    pub(crate) fn rd32_aligned(&self, bus: &mut dyn Bus, a: u32) -> Result<u32> {
        bus.read_u32(a & !3).map_err(|e| self.bus_err(e))
    }
    /// ARMv5 `LDR`: unaligned addresses return the rotated aligned word.
    pub(crate) fn rd32_rotated(&self, bus: &mut dyn Bus, a: u32) -> Result<u32> {
        Ok(self.rd32_aligned(bus, a)?.rotate_right(8 * (a & 3)))
    }
    pub(crate) fn wr8(&self, bus: &mut dyn Bus, a: u32, v: u32) -> Result<()> {
        bus.write_u8(a, v as u8).map_err(|e| self.bus_err(e))
    }
    pub(crate) fn wr16(&self, bus: &mut dyn Bus, a: u32, v: u32) -> Result<()> {
        bus.write_u16(a & !1, v as u16).map_err(|e| self.bus_err(e))
    }
    pub(crate) fn wr32(&self, bus: &mut dyn Bus, a: u32, v: u32) -> Result<()> {
        bus.write_u32(a & !3, v).map_err(|e| self.bus_err(e))
    }

    /// CP15 register transfer (`MCR`/`MRC p15`).
    pub(crate) fn cp15_access(
        &mut self,
        load: bool,
        crn: u32,
        op1: u32,
        crm: u32,
        op2: u32,
        value: u32,
    ) -> Result<u32> {
        if op1 != 0 {
            return self.unimpl(format!("CP15 opcode1 {op1}"));
        }
        let c = &mut self.cp15;
        Ok(match (crn, crm, op2, load) {
            (0, 0, 0, true) => MAIN_ID,
            (1, 0, 0, true) => c.control,
            (1, 0, 0, false) => {
                if value & 1 != 0 {
                    return self
                        .unimpl("enabling the Starlet MMU (CP15 c1 M bit) - MMU not modelled yet");
                }
                c.control = value;
                0
            }
            (2, 0, 0, true) => c.ttb,
            (2, 0, 0, false) => {
                c.ttb = value;
                0
            }
            (3, 0, 0, true) => c.dacr,
            (3, 0, 0, false) => {
                c.dacr = value;
                0
            }
            (5, 0, 0, true) => c.dfsr,
            (5, 0, 0, false) => {
                c.dfsr = value;
                0
            }
            (5, 0, 1, true) => c.ifsr,
            (5, 0, 1, false) => {
                c.ifsr = value;
                0
            }
            (6, 0, 0, true) => c.far,
            (6, 0, 0, false) => {
                c.far = value;
                0
            }
            // Wait for interrupt.
            (7, 0, 4, false) => {
                self.halted = true;
                0
            }
            // Cache maintenance: no cache is modelled.
            (7, _, _, false) => 0,
            // "Test and clean" loops read c7,c10,3 / c7,c14,3 until Z is set.
            (7, 10 | 14, 3, true) => 1 << 30,
            // TLB maintenance: no TLB is modelled.
            (8, _, _, false) => 0,
            _ => {
                return self.unimpl(format!(
                    "CP15 {} c{crn}, c{crm}, {op2}",
                    if load { "MRC" } else { "MCR" }
                ))
            }
        })
    }

    /// Executes one instruction or takes one pending interrupt.
    pub fn step(&mut self, bus: &mut dyn Bus) -> Result<Step> {
        if self.fiq_line && !self.flag(psr::F) {
            let ret = self.r[15].wrapping_add(4);
            self.raise(Exception::Fiq, ret);
            return Ok(Step::Exception(Exception::Fiq));
        }
        if self.irq_line && !self.flag(psr::I) {
            let ret = self.r[15].wrapping_add(4);
            self.raise(Exception::Irq, ret);
            return Ok(Step::Exception(Exception::Irq));
        }
        if self.halted {
            return Ok(Step::Halted);
        }
        self.pc = self.r[15];
        self.branched = false;
        let r = if self.thumb() {
            self.word = self.rd16(bus, self.pc)?;
            thumb::execute(self, bus, self.word)
        } else {
            self.word = self.rd32_aligned(bus, self.pc)?;
            let cond = self.word >> 28;
            if cond != 0xF && !self.cond(cond) {
                Ok(None)
            } else {
                arm::execute(self, bus, self.word)
            }
        };
        match r {
            Ok(Some(e)) => Ok(Step::Exception(e)),
            Ok(None) => {
                if !self.branched {
                    self.r[15] = self.pc.wrapping_add(if self.thumb() { 2 } else { 4 });
                }
                Ok(Step::Executed)
            }
            Err(e) => {
                self.r[15] = self.pc;
                Err(e)
            }
        }
    }

    /// Value of register `i` as an operand (r15 reads as PC + 8 / + 4).
    pub(crate) fn reg(&self, i: usize) -> u32 {
        if i == 15 {
            self.pc.wrapping_add(if self.thumb() { 4 } else { 8 })
        } else {
            self.r[i]
        }
    }

    /// Writes register `i`; writing r15 branches (no interworking).
    pub(crate) fn set_reg(&mut self, i: usize, v: u32) {
        if i == 15 {
            let mask = if self.thumb() { !1 } else { !3 };
            self.branch(v & mask);
        } else {
            self.r[i] = v;
        }
    }
}

#[cfg(test)]
mod tests;
