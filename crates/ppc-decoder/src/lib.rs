//! # bn-ppc-decoder
//!
//! Decoder for the IBM PowerPC 750CL ("Broadway") instruction set, including
//! the Gekko/Broadway paired-single and quantized load/store extensions.
//!
//! [`decode`] maps a 32-bit instruction word to an [`Opcode`]. Operand fields
//! are read from the raw word through accessor methods on [`Instruction`].
//! Words that do not encode a 750CL instruction return
//! [`DecodeError::InvalidEncoding`]; they are never mapped to a no-op.
//!
//! 64-bit-only PowerPC instructions, AltiVec, and optional instructions the
//! 750CL does not implement (e.g. `fsqrt`, `fsqrts`) are rejected as invalid.
//! Reserved bits inside otherwise valid encodings are currently not checked.

mod disasm;
mod opcode;

pub use disasm::disassemble;
pub use opcode::{Category, Opcode};

use std::fmt;

/// Error returned for words that are not valid 750CL instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeError {
    InvalidEncoding { word: u32 },
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::InvalidEncoding { word } => {
                write!(
                    f,
                    "invalid instruction encoding 0x{word:08X} (primary opcode {})",
                    word >> 26
                )
            }
        }
    }
}

impl std::error::Error for DecodeError {}

/// A raw instruction word with field accessors (PowerPC bit numbering: bit 0
/// is the most significant bit).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Instruction(pub u32);

impl fmt::Debug for Instruction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Instruction(0x{:08X})", self.0)
    }
}

#[inline]
const fn bits(w: u32, shift: u32, mask: u32) -> u32 {
    (w >> shift) & mask
}

impl Instruction {
    /// Primary opcode (bits 0-5).
    pub const fn opcd(self) -> u32 {
        self.0 >> 26
    }
    /// rD / rS / frD / frS / BO / crbD (bits 6-10).
    pub const fn rd(self) -> usize {
        bits(self.0, 21, 31) as usize
    }
    pub const fn rs(self) -> usize {
        self.rd()
    }
    /// rA / frA / BI / crbA (bits 11-15).
    pub const fn ra(self) -> usize {
        bits(self.0, 16, 31) as usize
    }
    /// rB / frB / SH / NB / crbB (bits 16-20).
    pub const fn rb(self) -> usize {
        bits(self.0, 11, 31) as usize
    }
    /// frC (bits 21-25).
    pub const fn rc_reg(self) -> usize {
        bits(self.0, 6, 31) as usize
    }
    /// Signed 16-bit immediate.
    pub const fn simm(self) -> i32 {
        self.0 as u16 as i16 as i32
    }
    /// Unsigned 16-bit immediate.
    pub const fn uimm(self) -> u32 {
        self.0 & 0xFFFF
    }
    /// Record bit (bit 31): update CR0/CR1.
    pub const fn rc(self) -> bool {
        self.0 & 1 != 0
    }
    /// Link bit (bit 31) of branches.
    pub const fn lk(self) -> bool {
        self.0 & 1 != 0
    }
    /// Absolute address bit (bit 30) of branches.
    pub const fn aa(self) -> bool {
        self.0 & 2 != 0
    }
    /// Overflow-enable bit (bit 21) of XO-form instructions.
    pub const fn oe(self) -> bool {
        self.0 & (1 << 10) != 0
    }
    /// Sign-extended 26-bit branch displacement (`LI || 0b00`).
    pub const fn li(self) -> i32 {
        ((self.0 & 0x03FF_FFFC) << 6) as i32 >> 6
    }
    /// Sign-extended 16-bit conditional branch displacement (`BD || 0b00`).
    pub const fn bd(self) -> i32 {
        (self.0 & 0xFFFC) as u16 as i16 as i32
    }
    pub const fn bo(self) -> u32 {
        self.rd() as u32
    }
    pub const fn bi(self) -> u32 {
        self.ra() as u32
    }
    /// Shift amount (bits 16-20).
    pub const fn sh(self) -> u32 {
        self.rb() as u32
    }
    /// Mask begin (bits 21-25).
    pub const fn mb(self) -> u32 {
        bits(self.0, 6, 31)
    }
    /// Mask end (bits 26-30).
    pub const fn me(self) -> u32 {
        bits(self.0, 1, 31)
    }
    /// Destination CR field (bits 6-8).
    pub const fn crfd(self) -> u32 {
        bits(self.0, 23, 7)
    }
    /// Source CR field (bits 11-13).
    pub const fn crfs(self) -> u32 {
        bits(self.0, 18, 7)
    }
    /// L bit of compare instructions (bit 10); must be 0 on 32-bit cores.
    pub const fn cmp_l(self) -> bool {
        self.0 & (1 << 21) != 0
    }
    /// SPR / TBR number with its two 5-bit halves swapped back.
    pub const fn spr(self) -> u32 {
        bits(self.0, 16, 31) | (bits(self.0, 11, 31) << 5)
    }
    /// CRM field of `mtcrf` (bits 12-19).
    pub const fn crm(self) -> u32 {
        bits(self.0, 12, 0xFF)
    }
    /// FM field of `mtfsf` (bits 7-14).
    pub const fn fm(self) -> u32 {
        bits(self.0, 17, 0xFF)
    }
    /// Segment register number (bits 12-15).
    pub const fn sr(self) -> usize {
        bits(self.0, 16, 15) as usize
    }
    /// TO field of traps (bits 6-10).
    pub const fn to(self) -> u32 {
        self.rd() as u32
    }
    /// IMM field of `mtfsfi` (bits 16-19).
    pub const fn fpscr_imm(self) -> u32 {
        bits(self.0, 12, 15)
    }
    /// psq_l/psq_st (D-form): W bit (bit 16).
    pub const fn psq_w(self) -> bool {
        self.0 & (1 << 15) != 0
    }
    /// psq_l/psq_st (D-form): GQR index I (bits 17-19).
    pub const fn psq_i(self) -> usize {
        bits(self.0, 12, 7) as usize
    }
    /// psq_l/psq_st (D-form): sign-extended 12-bit displacement.
    pub const fn psq_d(self) -> i32 {
        ((self.0 & 0xFFF) << 20) as i32 >> 20
    }
    /// psq_lx/psq_stx (X-form): W bit (bit 21).
    pub const fn psqx_w(self) -> bool {
        self.0 & (1 << 10) != 0
    }
    /// psq_lx/psq_stx (X-form): GQR index I (bits 22-24).
    pub const fn psqx_i(self) -> usize {
        bits(self.0, 7, 7) as usize
    }
    /// 10-bit extended opcode (bits 21-30).
    pub const fn xo10(self) -> u32 {
        bits(self.0, 1, 0x3FF)
    }
    /// 9-bit XO-form extended opcode (bits 22-30).
    pub const fn xo9(self) -> u32 {
        bits(self.0, 1, 0x1FF)
    }
    /// 5-bit A-form extended opcode (bits 26-30).
    pub const fn xo5(self) -> u32 {
        bits(self.0, 1, 0x1F)
    }
    /// 6-bit extended opcode used by indexed quantized loads/stores.
    pub const fn xo6(self) -> u32 {
        bits(self.0, 1, 0x3F)
    }
}

/// A decoded instruction: opcode plus the raw word for operand access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    pub op: Opcode,
    pub inst: Instruction,
}

/// Decodes one instruction word.
pub fn decode(word: u32) -> Result<Decoded, DecodeError> {
    let inst = Instruction(word);
    opcode::decode_opcode(inst)
        .map(|op| Decoded { op, inst })
        .ok_or(DecodeError::InvalidEncoding { word })
}

/// Computes the 32-bit rotate mask for `rlw*` instructions (MSB-0 bit
/// numbering, wrapping when `mb > me`).
pub const fn rotate_mask(mb: u32, me: u32) -> u32 {
    let begin = u32::MAX >> mb;
    let end = u32::MAX << (31 - me);
    if mb <= me {
        begin & end
    } else {
        begin | end
    }
}

#[cfg(test)]
mod tests;
