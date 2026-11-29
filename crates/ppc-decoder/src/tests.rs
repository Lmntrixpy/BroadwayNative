use super::*;
use std::collections::HashSet;

fn op(word: u32) -> Opcode {
    decode(word).unwrap_or_else(|e| panic!("{e}")).op
}

#[test]
fn known_encodings() {
    assert_eq!(op(0x3860_0001), Opcode::Addi); // li r3, 1
    assert_eq!(op(0x7C08_02A6), Opcode::Mfspr); // mflr r0
    assert_eq!(op(0x4E80_0020), Opcode::Bclr); // blr
    assert_eq!(op(0x9421_FFF0), Opcode::Stwu); // stwu r1, -16(r1)
    assert_eq!(op(0x7C63_1A14), Opcode::Add);
    assert_eq!(op(0x4800_0001), Opcode::B);
    assert_eq!(op(0x7C00_04AC), Opcode::Sync);
    assert_eq!(op(0x4C00_012C), Opcode::Isync);
    assert_eq!(op(0x4400_0002), Opcode::Sc);
    assert_eq!(op(0x4C00_0064), Opcode::Rfi);
    assert_eq!(op(0xFC20_102A), Opcode::Fadd);
    assert_eq!(op(0x7C00_07EC), Opcode::Dcbz);
    assert_eq!(op(0x1000_07EC), Opcode::DcbzL);
    assert_eq!(op(0xE020_0000), Opcode::PsqL);
    assert_eq!(op(0x1000_000C), Opcode::PsqLx);
    assert_eq!(op(0x7C63_1DD6), Opcode::Mullw); // mullwo r3,r3,r3 (OE=1)
}

#[test]
fn oe_and_rc_bits() {
    let mullwo = decode(0x7C63_1DD6).unwrap();
    assert_eq!(mullwo.op, Opcode::Mullw);
    assert!(mullwo.inst.oe());
    assert_eq!(disassemble(0, 0x7C63_1DD7), "mullwo. r3, r3, r3");
    // mulhw has no OE form: OE=1 is invalid.
    assert_eq!(op(0x7C63_1896), Opcode::Mulhw);
    assert!(decode(0x7C63_1896 | (1 << 10)).is_err());
}

#[test]
fn invalid_encodings_are_errors() {
    for w in [
        0x0000_0000u32,
        0x7C63_07B4, /* extsw (64-bit) */
        0xFC00_002C, /* fsqrt */
        0x4400_0000,
        0xEC00_0000, /* op59 xo 0 */
    ] {
        assert!(decode(w).is_err(), "0x{w:08X} must be invalid");
    }
    assert!(disassemble(0, 0).contains("invalid"));
}

#[test]
fn every_opcode_is_reachable() {
    // Walk every primary opcode with every value of the low 11 bits (which
    // contain all extended opcodes and the Rc bit), plus bit 21 (OE).
    let mut seen = HashSet::new();
    for primary in 0..64u32 {
        for low in 0..2048u32 {
            for oe in [0, 1 << 10] {
                if let Ok(d) = decode((primary << 26) | low | oe) {
                    seen.insert(d.op);
                }
            }
        }
    }
    let missing: Vec<_> = Opcode::ALL.iter().filter(|o| !seen.contains(o)).collect();
    assert!(missing.is_empty(), "unreachable opcodes: {missing:?}");
}

#[test]
fn field_accessors() {
    // bc 12, 2, -8 (beq -8) at bits: opcd 16, BO 12, BI 2, BD -8
    let w = (16 << 26) | (12 << 21) | (2 << 16) | ((-8i32 as u32) & 0xFFFC);
    let i = Instruction(w);
    assert_eq!((i.bo(), i.bi(), i.bd()), (12, 2, -8));
    // b -4
    let b = Instruction((18 << 26) | ((-4i32 as u32) & 0x03FF_FFFC));
    assert_eq!(b.li(), -4);
    // mtspr lr encodes the SPR halves swapped
    let mtlr = Instruction(0x7C08_03A6);
    assert_eq!(mtlr.spr(), 8);
    assert_eq!(disassemble(0, 0x7C08_03A6), "mtspr lr, r0");
    // psq_l f1, -8(r3), 1, qr5
    let psq = Instruction((56 << 26) | (1 << 21) | (3 << 16) | (1 << 15) | (5 << 12) | 0xFF8);
    assert_eq!((psq.psq_d(), psq.psq_w(), psq.psq_i()), (-8, true, 5));
}

#[test]
fn rotate_masks() {
    assert_eq!(rotate_mask(0, 31), 0xFFFF_FFFF);
    assert_eq!(rotate_mask(16, 31), 0x0000_FFFF);
    assert_eq!(rotate_mask(0, 15), 0xFFFF_0000);
    assert_eq!(rotate_mask(31, 0), 0x8000_0001);
    assert_eq!(rotate_mask(5, 5), 0x0400_0000);
}

#[test]
fn disassembly_samples() {
    assert_eq!(disassemble(0, 0x3860_0001), "addi r3, 0, 1");
    assert_eq!(disassemble(0, 0x4E80_0020), "blr");
    assert_eq!(disassemble(0x8000_0000, 0x4BFF_FFFC), "b 0x7FFFFFFC");
    assert_eq!(disassemble(0, 0x9421_FFF0), "stwu r1, -16(r1)");
}
