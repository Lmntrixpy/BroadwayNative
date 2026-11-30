//! # bn-wii-dsp
//!
//! The audio DSP as seen from Broadway.
//!
//! ## Implemented: the DSP *interface* (`0x0C005000`)
//! * CPU→DSP and DSP→CPU mailboxes (32-bit mails written/read as two
//!   16-bit halves, "full" flag in bit 15 of the high half).
//! * Control/status register (`0x0C00500A`): reset (self-clearing), halt,
//!   PI→DSP interrupt request, and the AI-DMA / ARAM-DMA / DSP interrupt
//!   flags (write 1 to clear) with their masks; [`DspInterface::interrupt`]
//!   drives PI cause bit 6.
//! * A DSP-side API ([`DspInterface::dsp_take_mail`],
//!   [`DspInterface::dsp_send_mail`], [`DspInterface::dsp_raise_interrupt`])
//!   for the DSP core.
//!
//! ## Not implemented
//! **The DSP core itself** (the 16-bit DSP instruction set, IRAM/DRAM,
//! accelerator, DSP DMA) is not implemented: mails sent to the DSP are never
//! answered, so software waiting for the DSP will wait forever. ARAM / AR
//! DMA registers return errors.

/// Control register bits.
pub mod csr {
    pub const RESET: u16 = 1 << 0;
    pub const PIINT: u16 = 1 << 1;
    pub const HALT: u16 = 1 << 2;
    pub const AIDINT: u16 = 1 << 3;
    pub const AIDINTMSK: u16 = 1 << 4;
    pub const ARINT: u16 = 1 << 5;
    pub const ARINTMSK: u16 = 1 << 6;
    pub const DSPINT: u16 = 1 << 7;
    pub const DSPINTMSK: u16 = 1 << 8;
    pub const DSPDMA: u16 = 1 << 9;
}

const W1C: u16 = csr::AIDINT | csr::ARINT | csr::DSPINT;

/// DSP interface registers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DspInterface {
    to_dsp_hi: u16,
    to_dsp_lo: u16,
    to_dsp_full: bool,
    to_cpu: u32,
    to_cpu_full: bool,
    control: u16,
}

impl DspInterface {
    pub fn new() -> Self {
        Self {
            control: csr::HALT,
            ..Default::default()
        }
    }

    /// Interrupt request towards the PI (cause bit DSP).
    pub fn interrupt(&self) -> bool {
        let c = self.control;
        (c & csr::AIDINT != 0 && c & csr::AIDINTMSK != 0)
            || (c & csr::ARINT != 0 && c & csr::ARINTMSK != 0)
            || (c & csr::DSPINT != 0 && c & csr::DSPINTMSK != 0)
    }

    pub fn control(&self) -> u16 {
        self.control
    }

    /// 16-bit register read at `offset` from 0x0C005000.
    pub fn read16(&mut self, offset: u32) -> Option<u16> {
        Some(match offset {
            0x00 => (self.to_dsp_full as u16) << 15 | (self.to_dsp_hi & 0x7FFF),
            0x02 => self.to_dsp_lo,
            0x04 => (self.to_cpu_full as u16) << 15 | ((self.to_cpu >> 16) as u16 & 0x7FFF),
            0x06 => {
                self.to_cpu_full = false;
                self.to_cpu as u16
            }
            0x0A => self.control,
            _ => return None,
        })
    }

    /// 16-bit register write.
    pub fn write16(&mut self, offset: u32, v: u16) -> Option<()> {
        match offset {
            0x00 => self.to_dsp_hi = v,
            0x02 => {
                self.to_dsp_lo = v;
                self.to_dsp_full = true;
            }
            0x0A => {
                let keep_flags = self.control & W1C & !v;
                let mut c = (v & !W1C & !csr::RESET & !csr::DSPDMA) | keep_flags;
                if v & csr::RESET != 0 {
                    // Reset clears the mailboxes; the bit itself self-clears.
                    self.to_dsp_full = false;
                    self.to_cpu_full = false;
                }
                c |= self.control & csr::DSPDMA;
                self.control = c;
            }
            _ => return None,
        }
        Some(())
    }

    // ---- DSP side ----

    /// DSP core: takes the pending CPU→DSP mail, if any.
    pub fn dsp_take_mail(&mut self) -> Option<u32> {
        if !self.to_dsp_full {
            return None;
        }
        self.to_dsp_full = false;
        Some((self.to_dsp_hi as u32) << 16 | self.to_dsp_lo as u32)
    }

    /// DSP core: posts a DSP→CPU mail (bit 31 is the full flag position and
    /// is ignored).
    pub fn dsp_send_mail(&mut self, mail: u32) {
        self.to_cpu = mail & 0x7FFF_FFFF;
        self.to_cpu_full = true;
    }

    /// DSP core: raises the DSP interrupt towards the CPU.
    pub fn dsp_raise_interrupt(&mut self) {
        self.control |= csr::DSPINT;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailboxes() {
        let mut d = DspInterface::new();
        assert_eq!(d.read16(0x00).unwrap() >> 15, 0);
        d.write16(0x00, 0x8123).unwrap();
        assert_eq!(
            d.read16(0x00).unwrap() >> 15,
            0,
            "full only after the low half"
        );
        d.write16(0x02, 0x4567).unwrap();
        assert_eq!(d.read16(0x00).unwrap() >> 15, 1);
        assert_eq!(d.dsp_take_mail(), Some(0x8123_4567));
        assert_eq!(d.dsp_take_mail(), None);
        assert_eq!(d.read16(0x00).unwrap() >> 15, 0);
        d.dsp_send_mail(0xDCD1_0000);
        assert_eq!(d.read16(0x04).unwrap(), 0x8000 | 0x5CD1);
        assert_eq!(d.read16(0x06).unwrap(), 0);
        assert_eq!(
            d.read16(0x04).unwrap() >> 15,
            0,
            "reading the low half empties it"
        );
    }

    #[test]
    fn control_interrupts() {
        let mut d = DspInterface::new();
        assert_ne!(d.control() & csr::HALT, 0, "DSP is halted after power-on");
        d.dsp_raise_interrupt();
        assert!(!d.interrupt(), "masked");
        d.write16(0x0A, csr::DSPINTMSK).unwrap();
        assert!(d.interrupt());
        assert_ne!(
            d.control() & csr::DSPINT,
            0,
            "writing 0 does not clear the flag"
        );
        d.write16(0x0A, csr::DSPINTMSK | csr::DSPINT).unwrap();
        assert!(!d.interrupt(), "write 1 clears");
        d.write16(0x02, 1).unwrap();
        d.write16(0x0A, csr::RESET).unwrap();
        assert_eq!(d.control() & csr::RESET, 0, "reset self-clears");
        assert_eq!(d.dsp_take_mail(), None);
        assert!(
            d.read16(0x12).is_none(),
            "ARAM registers are not implemented"
        );
    }
}
