//! # bn-hollywood
//!
//! Hollywood chipset registers as seen by Broadway.
//!
//! ## Implemented
//! * **PI interrupt controller** (`0x0C003000` cause, `0x0C003004` mask):
//!   drives Broadway's external interrupt line. Cause bit 14 reflects the
//!   Hollywood interrupt (`PPCIRQFLAG & PPCIRQMASK`).
//! * **PI FIFO registers** (`0x0C00300C`/`10`/`14`): stored; consumed by the
//!   GX command processor in `bn-wii-gpu`.
//! * **Hollywood IRQ registers** (`0x0D000030`–`3C`): flag (write 1 to
//!   clear) and mask for Broadway and Starlet.
//! * **IPC** (`0x0D000000`–`0C`): message registers and the X1/X2/Y1/Y2
//!   handshake with interrupt enables, for both sides.
//! * **GX write-gather pipe** (`0x0C008000`, any width): bytes are fed to
//!   the GX command processor (`bn-wii-gpu`); decoded commands queue in
//!   [`Hollywood::gx_commands`]. The PI FIFO ring buffer in RAM is not
//!   modelled (the pipe feeds the command processor directly).
//! * **DSP interface** (`0x0C005000`, 16/32-bit): mailboxes and control
//!   register (`bn-wii-dsp`; the DSP core itself is not implemented).
//! * **Hollywood timer and alarm** (`0x0D000010`/`14`): 243 MHz / 128;
//!   reaching the alarm raises Starlet IRQ 0.
//!
//! The same registers are visible at `0x0D800000` (Starlet's alias).
//!
//! ## Not implemented
//! Everything else (CP/PE registers, VI, MI, DI, SI, EXI, AI, GPIO, OTP, AHB,
//! clocks, ...) returns `BusErrorKind::Unimplemented` with its address.
//! IPC bit semantics and IRQ bit numbers follow public documentation
//! (wiibrew) and are **not yet verified against hardware**.

use bn_memory::{BusError, BusErrorKind, BusResult};
use bn_wii_dsp::DspInterface;
use bn_wii_gpu::{CommandProcessor, GxCommand, GxError};
use bn_wii_memory::Mmio;

/// PI interrupt cause bits.
pub mod pi_cause {
    pub const ERROR: u32 = 1 << 0;
    pub const RESET_SWITCH: u32 = 1 << 1;
    pub const DI: u32 = 1 << 2;
    pub const SI: u32 = 1 << 3;
    pub const EXI: u32 = 1 << 4;
    pub const AI: u32 = 1 << 5;
    pub const DSP: u32 = 1 << 6;
    pub const MEM: u32 = 1 << 7;
    pub const VI: u32 = 1 << 8;
    pub const PE_TOKEN: u32 = 1 << 9;
    pub const PE_FINISH: u32 = 1 << 10;
    pub const CP: u32 = 1 << 11;
    pub const DEBUG: u32 = 1 << 12;
    pub const HSP: u32 = 1 << 13;
    /// Hollywood interrupt (IPC and other Hollywood sources).
    pub const HOLLYWOOD: u32 = 1 << 14;
    /// Reset switch state (not an interrupt).
    pub const RESET_STATE: u32 = 1 << 16;
}

/// Hollywood IRQ flag bits used here.
pub mod hw_irq {
    pub const TIMER: u32 = 1 << 0;
    /// IPC interrupt towards Broadway.
    pub const IPC_PPC: u32 = 1 << 30;
    /// IPC interrupt towards Starlet.
    pub const IPC_ARM: u32 = 1 << 31;
}

/// Bits of `HW_IPC_PPCCTRL` (Broadway's view).
pub mod ppcctrl {
    pub const X1: u32 = 1 << 0;
    pub const Y2: u32 = 1 << 1;
    pub const Y1: u32 = 1 << 2;
    pub const X2: u32 = 1 << 3;
    pub const IY1: u32 = 1 << 4;
    pub const IY2: u32 = 1 << 5;
}

/// Bits of `HW_IPC_ARMCTRL` (Starlet's view).
pub mod armctrl {
    pub const Y1: u32 = 1 << 0;
    pub const X2: u32 = 1 << 1;
    pub const X1: u32 = 1 << 2;
    pub const Y2: u32 = 1 << 3;
    pub const IX1: u32 = 1 << 4;
    pub const IX2: u32 = 1 << 5;
}

/// A Hollywood register offset that is not implemented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownRegister(pub u32);

/// CPU cycles per Hollywood timer tick (243 MHz bus / 128).
pub const CPU_CYCLES_PER_TIMER_TICK: u64 = 3 * 128;

/// IPC handshake state (shared flags, viewed from both sides).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ipc {
    pub ppc_msg: u32,
    pub arm_msg: u32,
    /// Broadway → Starlet: "command in PPCMSG".
    pub x1: bool,
    /// Broadway → Starlet: "reply consumed / relaunch".
    pub x2: bool,
    /// Starlet → Broadway: "reply in ARMMSG".
    pub y1: bool,
    /// Starlet → Broadway: "command acknowledged".
    pub y2: bool,
    pub iy1: bool,
    pub iy2: bool,
    pub ix1: bool,
    pub ix2: bool,
}

impl Ipc {
    pub fn ppc_ctrl(&self) -> u32 {
        (self.x1 as u32)
            | (self.y2 as u32) << 1
            | (self.y1 as u32) << 2
            | (self.x2 as u32) << 3
            | (self.iy1 as u32) << 4
            | (self.iy2 as u32) << 5
    }
    pub fn arm_ctrl(&self) -> u32 {
        (self.y1 as u32)
            | (self.x2 as u32) << 1
            | (self.x1 as u32) << 2
            | (self.y2 as u32) << 3
            | (self.ix1 as u32) << 4
            | (self.ix2 as u32) << 5
    }
    /// Broadway writes PPCCTRL: X1/X2 set, Y1/Y2 acknowledge (clear),
    /// interrupt enables are stored.
    pub fn write_ppc_ctrl(&mut self, v: u32) {
        if v & ppcctrl::X1 != 0 {
            self.x1 = true;
        }
        if v & ppcctrl::X2 != 0 {
            self.x2 = true;
        }
        if v & ppcctrl::Y1 != 0 {
            self.y1 = false;
        }
        if v & ppcctrl::Y2 != 0 {
            self.y2 = false;
        }
        self.iy1 = v & ppcctrl::IY1 != 0;
        self.iy2 = v & ppcctrl::IY2 != 0;
    }
    /// Starlet writes ARMCTRL: Y1/Y2 set, X1/X2 acknowledge (clear).
    pub fn write_arm_ctrl(&mut self, v: u32) {
        if v & armctrl::Y1 != 0 {
            self.y1 = true;
        }
        if v & armctrl::Y2 != 0 {
            self.y2 = true;
        }
        if v & armctrl::X1 != 0 {
            self.x1 = false;
        }
        if v & armctrl::X2 != 0 {
            self.x2 = false;
        }
        self.ix1 = v & armctrl::IX1 != 0;
        self.ix2 = v & armctrl::IX2 != 0;
    }
    pub fn ppc_irq(&self) -> bool {
        (self.y1 && self.iy1) || (self.y2 && self.iy2)
    }
    pub fn arm_irq(&self) -> bool {
        (self.x1 && self.ix1) || (self.x2 && self.ix2)
    }
}

/// PI FIFO registers (GX command FIFO in main memory).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PiFifo {
    pub base: u32,
    pub end: u32,
    /// Write pointer; bit 29 is the wrap flag.
    pub write_ptr: u32,
}

/// Hollywood register state.
#[derive(Debug, Clone, Default)]
pub struct Hollywood {
    /// Level of PI cause bits driven by devices (excluding HOLLYWOOD,
    /// which is computed).
    pub pi_cause: u32,
    pub pi_mask: u32,
    pub pi_fifo: PiFifo,
    pub ipc: Ipc,
    pub ppc_irq_flag: u32,
    pub ppc_irq_mask: u32,
    pub arm_irq_flag: u32,
    pub arm_irq_mask: u32,
    pub alarm: u32,
    pub gx: CommandProcessor,
    /// Decoded GX commands not yet consumed by a renderer.
    pub gx_commands: Vec<GxCommand>,
    /// First GX decoding error (the failing pipe write is also a bus error).
    pub gx_error: Option<GxError>,
    pub dsp: DspInterface,
    timer_base: u32,
    timer_base_time: u64,
    now: u64,
}

fn unimplemented(addr: u32, size: u8, write: bool) -> BusError {
    BusError {
        addr,
        size,
        write,
        kind: BusErrorKind::Unimplemented,
    }
}

impl Hollywood {
    pub fn new() -> Self {
        Self {
            dsp: DspInterface::new(),
            ..Self::default()
        }
    }

    fn gx_write(&mut self, addr: u32, size: u8, value: u32) -> BusResult<()> {
        let bytes = value.to_be_bytes();
        match self.gx.push(&bytes[4 - size as usize..]) {
            Ok(cmds) => {
                self.gx_commands.extend(cmds);
                Ok(())
            }
            Err(e) => {
                self.gx_error.get_or_insert(e);
                Err(unimplemented(addr, size, true))
            }
        }
    }

    fn dsp_read(&mut self, addr: u32, size: u8) -> Option<u32> {
        let off = addr - 0x0C00_5000;
        match size {
            2 => self.dsp.read16(off).map(u32::from),
            4 => {
                let hi = self.dsp.read16(off)? as u32;
                let lo = self.dsp.read16(off + 2)? as u32;
                Some(hi << 16 | lo)
            }
            _ => None,
        }
    }

    fn dsp_write(&mut self, addr: u32, size: u8, value: u32) -> Option<()> {
        let off = addr - 0x0C00_5000;
        match size {
            2 => self.dsp.write16(off, value as u16),
            4 => {
                self.dsp.write16(off, (value >> 16) as u16)?;
                self.dsp.write16(off + 2, value as u16)
            }
            _ => None,
        }
    }

    /// Current Hollywood timer value.
    pub fn timer(&self) -> u32 {
        self.timer_base
            .wrapping_add(((self.now - self.timer_base_time) / CPU_CYCLES_PER_TIMER_TICK) as u32)
    }

    /// Advances Hollywood's notion of time (CPU cycles). Raises the timer
    /// IRQ when the timer passes the alarm value.
    pub fn advance_to(&mut self, now: u64) {
        let before = self.timer();
        self.now = now.max(self.now);
        let after = self.timer();
        let passed = after.wrapping_sub(before);
        if passed > 0 && self.alarm.wrapping_sub(before).wrapping_sub(1) < passed {
            self.arm_irq_flag |= hw_irq::TIMER;
        }
    }

    /// CPU cycles until the alarm fires (for scheduling).
    pub fn cycles_until_alarm(&self) -> u64 {
        let ticks = self.alarm.wrapping_sub(self.timer()).max(1) as u64;
        ticks * CPU_CYCLES_PER_TIMER_TICK
            - (self.now - self.timer_base_time) % CPU_CYCLES_PER_TIMER_TICK
    }

    fn update_ipc_irqs(&mut self) {
        if self.ipc.ppc_irq() {
            self.ppc_irq_flag |= hw_irq::IPC_PPC;
        }
        if self.ipc.arm_irq() {
            self.arm_irq_flag |= hw_irq::IPC_ARM;
        }
    }

    /// Full PI cause register value.
    pub fn pi_cause(&self) -> u32 {
        let hw = if self.ppc_irq_flag & self.ppc_irq_mask != 0 {
            pi_cause::HOLLYWOOD
        } else {
            0
        };
        let dsp = if self.dsp.interrupt() {
            pi_cause::DSP
        } else {
            0
        };
        self.pi_cause | hw | dsp
    }

    /// Broadway's external interrupt line.
    pub fn ppc_external_interrupt(&self) -> bool {
        self.pi_cause() & self.pi_mask != 0
    }

    /// Starlet's IRQ line.
    pub fn arm_interrupt(&self) -> bool {
        self.arm_irq_flag & self.arm_irq_mask != 0
    }

    /// Raises or lowers a device's PI cause bit.
    pub fn set_pi_cause(&mut self, bit: u32, level: bool) {
        if level {
            self.pi_cause |= bit;
        } else {
            self.pi_cause &= !bit;
        }
    }

    /// Starlet-side register write (offset from the Hollywood base).
    pub fn arm_write(&mut self, offset: u32, value: u32) -> Result<(), UnknownRegister> {
        match offset {
            0x08 => self.ipc.arm_msg = value,
            0x0C => self.ipc.write_arm_ctrl(value),
            _ => return self.hw_write(offset, value),
        }
        self.update_ipc_irqs();
        Ok(())
    }

    /// Starlet-side register read.
    pub fn arm_read(&self, offset: u32) -> Result<u32, UnknownRegister> {
        match offset {
            0x0C => Ok(self.ipc.arm_ctrl()),
            _ => self.hw_read(offset),
        }
    }

    fn hw_read(&self, offset: u32) -> Result<u32, UnknownRegister> {
        Ok(match offset {
            0x00 => self.ipc.ppc_msg,
            0x04 => self.ipc.ppc_ctrl(),
            0x08 => self.ipc.arm_msg,
            0x0C => self.ipc.arm_ctrl(),
            0x10 => self.timer(),
            0x14 => self.alarm,
            0x30 => self.ppc_irq_flag,
            0x34 => self.ppc_irq_mask,
            0x38 => self.arm_irq_flag,
            0x3C => self.arm_irq_mask,
            _ => return Err(UnknownRegister(offset)),
        })
    }

    fn hw_write(&mut self, offset: u32, value: u32) -> Result<(), UnknownRegister> {
        match offset {
            0x00 => self.ipc.ppc_msg = value,
            0x04 => self.ipc.write_ppc_ctrl(value),
            0x08 => self.ipc.arm_msg = value,
            0x10 => {
                self.timer_base = value;
                self.timer_base_time = self.now;
            }
            0x14 => self.alarm = value,
            0x30 => self.ppc_irq_flag &= !value,
            0x34 => self.ppc_irq_mask = value,
            0x38 => self.arm_irq_flag &= !value,
            0x3C => self.arm_irq_mask = value,
            _ => return Err(UnknownRegister(offset)),
        }
        self.update_ipc_irqs();
        Ok(())
    }

    fn pi_read(&self, offset: u32) -> Option<u32> {
        Some(match offset {
            0x00 => self.pi_cause(),
            0x04 => self.pi_mask,
            0x0C => self.pi_fifo.base,
            0x10 => self.pi_fifo.end,
            0x14 => self.pi_fifo.write_ptr,
            _ => return None,
        })
    }

    fn pi_write(&mut self, offset: u32, value: u32) -> Option<()> {
        match offset {
            // Writing 1 acknowledges edge-triggered causes (reset switch).
            0x00 => self.pi_cause &= !(value & pi_cause::RESET_SWITCH),
            0x04 => self.pi_mask = value,
            0x0C => self.pi_fifo.base = value & 0x3FFF_FFE0,
            0x10 => self.pi_fifo.end = value & 0x3FFF_FFE0,
            0x14 => self.pi_fifo.write_ptr = value & 0x3FFF_FFE0,
            _ => return None,
        }
        Some(())
    }
}

impl Mmio for Hollywood {
    fn mmio_read(&mut self, addr: u32, size: u8) -> BusResult<u32> {
        if (0x0C00_5000..0x0C00_5200).contains(&addr) {
            return self
                .dsp_read(addr, size)
                .ok_or_else(|| unimplemented(addr, size, false));
        }
        if size != 4 {
            return Err(BusError {
                addr,
                size,
                write: false,
                kind: BusErrorKind::BadWidth,
            });
        }
        let v = match addr {
            0x0C00_3000..=0x0C00_3FFF => self.pi_read(addr - 0x0C00_3000),
            0x0D00_0000..=0x0D00_03FF => self.hw_read(addr - 0x0D00_0000).ok(),
            0x0D80_0000..=0x0D80_03FF => self.hw_read(addr - 0x0D80_0000).ok(),
            _ => None,
        };
        v.ok_or_else(|| unimplemented(addr, size, false))
    }

    fn mmio_write(&mut self, addr: u32, size: u8, value: u32) -> BusResult<()> {
        if (0x0C00_8000..0x0C00_8020).contains(&addr) {
            return self.gx_write(addr, size, value);
        }
        if (0x0C00_5000..0x0C00_5200).contains(&addr) {
            return self
                .dsp_write(addr, size, value)
                .ok_or_else(|| unimplemented(addr, size, true));
        }
        if size != 4 {
            return Err(BusError {
                addr,
                size,
                write: true,
                kind: BusErrorKind::BadWidth,
            });
        }
        let ok = match addr {
            0x0C00_3000..=0x0C00_3FFF => self.pi_write(addr - 0x0C00_3000, value).is_some(),
            0x0D00_0000..=0x0D00_03FF => self.hw_write(addr - 0x0D00_0000, value).is_ok(),
            0x0D80_0000..=0x0D80_03FF => self.hw_write(addr - 0x0D80_0000, value).is_ok(),
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(unimplemented(addr, size, true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_handshake_and_interrupts() {
        let mut h = Hollywood::new();
        h.ppc_irq_mask = hw_irq::IPC_PPC;
        h.pi_mask = pi_cause::HOLLYWOOD;
        h.arm_irq_mask = hw_irq::IPC_ARM;
        // Starlet enables X1 interrupts; Broadway sends a command.
        h.arm_write(0x0C, armctrl::IX1).unwrap();
        h.mmio_write(0x0D00_0000, 4, 0x1234_5678).unwrap();
        h.mmio_write(0x0D00_0004, 4, ppcctrl::X1 | ppcctrl::IY1)
            .unwrap();
        assert!(h.arm_interrupt());
        assert!(!h.ppc_external_interrupt());
        assert_eq!(h.arm_read(0x00).unwrap(), 0x1234_5678);
        assert_ne!(h.arm_read(0x0C).unwrap() & armctrl::X1, 0);
        // Clearing the flag while X1 is still pending re-asserts it.
        h.arm_write(0x38, hw_irq::IPC_ARM).unwrap();
        assert!(h.arm_interrupt());
        // Starlet acknowledges X1, clears the flag and posts a reply with Y1.
        h.arm_write(0x08, 0xCAFE_0000).unwrap();
        h.arm_write(0x0C, armctrl::X1 | armctrl::Y1 | armctrl::IX1)
            .unwrap();
        h.arm_write(0x38, hw_irq::IPC_ARM).unwrap();
        assert!(!h.ipc.x1);
        assert!(!h.arm_interrupt());
        assert!(h.ppc_external_interrupt());
        assert_eq!(
            h.mmio_read(0x0C00_3000, 4).unwrap() & pi_cause::HOLLYWOOD,
            pi_cause::HOLLYWOOD
        );
        assert_eq!(h.mmio_read(0x0D00_0008, 4).unwrap(), 0xCAFE_0000);
        // Broadway acknowledges Y1 and clears the Hollywood flag.
        h.mmio_write(0x0D00_0004, 4, ppcctrl::Y1 | ppcctrl::IY1)
            .unwrap();
        h.mmio_write(0x0D00_0030, 4, hw_irq::IPC_PPC).unwrap();
        assert!(!h.ppc_external_interrupt());
        assert_eq!(h.mmio_read(0x0D00_0004, 4).unwrap() & ppcctrl::Y1, 0);
    }

    #[test]
    fn timer_and_alarm() {
        let mut h = Hollywood::new();
        h.mmio_write(0x0D00_0010, 4, 100).unwrap();
        h.mmio_write(0x0D00_0014, 4, 110).unwrap();
        assert_eq!(h.cycles_until_alarm(), 10 * CPU_CYCLES_PER_TIMER_TICK);
        h.advance_to(9 * CPU_CYCLES_PER_TIMER_TICK);
        assert_eq!(h.timer(), 109);
        assert_eq!(h.arm_irq_flag & hw_irq::TIMER, 0);
        h.advance_to(10 * CPU_CYCLES_PER_TIMER_TICK);
        assert_eq!(h.timer(), 110);
        assert_ne!(h.arm_irq_flag & hw_irq::TIMER, 0);
        assert_eq!(h.mmio_read(0x0D80_0010, 4).unwrap(), 110, "Starlet alias");
    }

    #[test]
    fn unknown_registers_are_errors() {
        let mut h = Hollywood::new();
        for a in [
            0x0C00_2000u32,
            0x0C00_5012,
            0x0D00_6000,
            0x0D00_0040,
            0x0C00_3024,
        ] {
            assert_eq!(
                h.mmio_read(a, 4).unwrap_err().kind,
                BusErrorKind::Unimplemented,
                "0x{a:08X}"
            );
        }
        assert_eq!(
            h.mmio_read(0x0C00_3000, 2).unwrap_err().kind,
            BusErrorKind::BadWidth
        );
    }

    #[test]
    fn gx_pipe_and_dsp_interface() {
        let mut h = Hollywood::new();
        // LOAD_CP_REG(0x50) written as byte + byte + word through the pipe.
        h.mmio_write(0x0C00_8000, 1, 0x08).unwrap();
        h.mmio_write(0x0C00_8000, 1, 0x50).unwrap();
        h.mmio_write(0x0C00_8000, 4, 0x0000_0200).unwrap();
        assert_eq!(
            h.gx_commands,
            vec![GxCommand::LoadCp {
                reg: 0x50,
                value: 0x200
            }]
        );
        assert!(h.mmio_write(0x0C00_8000, 1, 0x77).is_err());
        assert!(matches!(
            h.gx_error,
            Some(GxError::UnknownOpcode { opcode: 0x77, .. })
        ));
        // DSP mail via a 32-bit write; DSP interrupt reaches the PI.
        h.mmio_write(0x0C00_5000, 4, 0x1234_5678).unwrap();
        assert_eq!(h.dsp.dsp_take_mail(), Some(0x1234_5678));
        h.mmio_write(0x0C00_500A, 2, bn_wii_dsp::csr::DSPINTMSK as u32)
            .unwrap();
        h.dsp.dsp_raise_interrupt();
        h.pi_mask = pi_cause::DSP;
        assert!(h.ppc_external_interrupt());
    }

    #[test]
    fn pi_mask_gates_device_causes() {
        let mut h = Hollywood::new();
        h.set_pi_cause(pi_cause::VI, true);
        assert!(!h.ppc_external_interrupt());
        h.mmio_write(0x0C00_3004, 4, pi_cause::VI).unwrap();
        assert!(h.ppc_external_interrupt());
        h.set_pi_cause(pi_cause::VI, false);
        assert!(!h.ppc_external_interrupt());
    }
}
