//! Starlet instruction tests with hand-encoded ARM/Thumb programs.
// Zero register fields are spelled out to document the encodings.
#![allow(clippy::identity_op)]

use super::*;
use bn_memory::FlatRam;

const AL: u32 = 0xE000_0000;

// ---- tiny ARM encoders (condition AL) ----
fn dp_imm(op: u32, s: bool, rn: u32, rd: u32, imm8: u32, rot: u32) -> u32 {
    AL | 1 << 25 | op << 21 | (s as u32) << 20 | rn << 16 | rd << 12 | rot << 8 | imm8
}
fn dp_reg(op: u32, s: bool, rn: u32, rd: u32, rm: u32, sh: u32, amount: u32) -> u32 {
    AL | op << 21 | (s as u32) << 20 | rn << 16 | rd << 12 | amount << 7 | sh << 5 | rm
}
fn mov(rd: u32, imm: u32) -> u32 {
    dp_imm(0xD, false, 0, rd, imm, 0)
}
fn b(cond: u32, from: u32, to: u32, link: bool) -> u32 {
    let off = (to.wrapping_sub(from + 8) as i32 >> 2) as u32 & 0x00FF_FFFF;
    cond << 28 | 0b101 << 25 | (link as u32) << 24 | off
}
/// LDR/STR with immediate offset, pre-indexed, up, no writeback.
fn ldst(load: bool, byte: bool, rn: u32, rd: u32, off: u32) -> u32 {
    AL | 0b01 << 26
        | 1 << 24
        | 1 << 23
        | (byte as u32) << 22
        | (load as u32) << 20
        | rn << 16
        | rd << 12
        | off
}

struct Sys {
    cpu: Starlet,
    ram: FlatRam,
}

fn sys(arm: &[(u32, &[u32])]) -> Sys {
    let mut ram = FlatRam::new(0, 0x10000);
    for (addr, words) in arm {
        ram.load_words(*addr, words).unwrap();
    }
    let mut cpu = Starlet::new();
    cpu.r[15] = 0x100;
    Sys { cpu, ram }
}

impl Sys {
    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.cpu.step(&mut self.ram).unwrap();
        }
    }
    fn run_until(&mut self, pc: u32, max: usize) {
        for _ in 0..max {
            if self.cpu.r[15] == pc {
                return;
            }
            self.cpu.step(&mut self.ram).unwrap();
        }
        panic!("did not reach 0x{pc:X}; pc = 0x{:X}", self.cpu.r[15]);
    }
}

#[test]
fn data_processing_and_flags() {
    let prog = [
        dp_imm(0xD, true, 0, 0, 0, 0),      // MOVS r0, #0        -> Z
        dp_imm(0x2, true, 0, 1, 1, 0),      // SUBS r1, r0, #1    -> -1, N, !C
        dp_imm(0x4, true, 1, 2, 1, 0),      // ADDS r2, r1, #1    -> 0, Z, C
        dp_imm(0xD, false, 0, 3, 0x7F, 4),  // MOV r3, #0x7F000000
        dp_reg(0x4, true, 3, 4, 3, 0, 0),   // ADDS r4, r3, r3    -> V, N
        dp_reg(0xD, false, 0, 5, 3, 1, 24), // MOV r5, r3, LSR #24
        dp_reg(0xD, true, 0, 6, 1, 3, 0),   // MOVS r6, r1, RRX (C = 0 after the overflowing ADDS)
        dp_imm(0x3, false, 5, 7, 0, 0),     // RSB r7, r5, #0
        dp_reg(0xE, false, 1, 8, 5, 0, 0),  // BIC r8, r1, r5
    ];
    let mut s = sys(&[(0x100, &prog)]);
    s.run(2);
    assert_eq!(s.cpu.r[1], u32::MAX);
    assert!(
        s.cpu.flag(psr::N) && !s.cpu.flag(psr::C),
        "SUBS borrow clears C"
    );
    s.run(1);
    assert!(s.cpu.flag(psr::Z) && s.cpu.flag(psr::C));
    s.run(2);
    assert_eq!(s.cpu.r[4], 0xFE00_0000);
    assert!(s.cpu.flag(psr::V) && s.cpu.flag(psr::N) && !s.cpu.flag(psr::C));
    s.run(4);
    assert_eq!(s.cpu.r[5], 0x7F);
    assert_eq!(s.cpu.r[6], 0x7FFF_FFFF, "RRX shifts in C=0");
    assert!(s.cpu.flag(psr::C), "RRX carry out = bit 0");
    assert_eq!(s.cpu.r[7], (-0x7Fi32) as u32);
    assert_eq!(s.cpu.r[8], !0x7F);
}

#[test]
fn loop_with_conditional_branch() {
    // r0 = sum, r1 = counter 10..1
    let prog = [
        mov(0, 0),
        mov(1, 10),
        dp_reg(0x4, false, 0, 0, 1, 0, 0), // 0x108: ADD r0, r0, r1
        dp_imm(0x2, true, 1, 1, 1, 0),     // SUBS r1, r1, #1
        b(0x1, 0x110, 0x108, false),       // BNE 0x108
        mov(2, 1),                         // 0x114
    ];
    let mut s = sys(&[(0x100, &prog)]);
    s.run_until(0x118, 100);
    assert_eq!(s.cpu.r[0], 55);
    assert_eq!(s.cpu.r[2], 1);
}

#[test]
fn loads_stores_and_blocks() {
    let prog = [
        dp_imm(0xD, false, 0, 0, 0x02, 10), // MOV r0, #0x2000 (0x02 ror 20)
        dp_imm(0xD, false, 0, 1, 0xAB, 0),  // r1 = 0xAB
        ldst(false, false, 0, 1, 0),        // STR r1, [r0]
        ldst(true, true, 0, 2, 3),          // LDRB r2, [r0, #3]  (big-endian: low byte at +3)
        ldst(true, false, 0, 3, 1),         // LDR r3, [r0, #1]   (unaligned: rotated)
        // MVN r9, #0x7F (0xFFFFFF80); STRH r9, [r0, #8]; LDRSH r4, [r0, #8]; LDRH r10, [r0, #8]
        dp_imm(0xF, false, 0, 9, 0x7F, 0),
        AL | 1 << 24 | 1 << 23 | 1 << 22 | 9 << 12 | 0xB0 | 8,
        AL | 1 << 24 | 1 << 23 | 1 << 22 | 1 << 20 | 4 << 12 | 0xF0 | 8,
        AL | 1 << 24 | 1 << 23 | 1 << 22 | 1 << 20 | 10 << 12 | 0xB0 | 8,
        // STMDB r0!, {r1, r2, r3}; LDMIA r0!, {r5, r6, r7}
        AL | 0b100 << 25 | 1 << 24 | 1 << 21 | 0 << 16 | 0b1110,
        AL | 0b100 << 25 | 1 << 23 | 1 << 21 | 1 << 20 | 0 << 16 | 0b1110_0000,
    ];
    let mut s = sys(&[(0x100, &prog)]);
    s.run(prog.len());
    assert_eq!(s.cpu.r[0], 0x2000, "STMDB! then LDMIA! restores the base");
    assert_eq!(s.ram.read_u32(0x2000).unwrap(), 0xAB);
    assert_eq!(s.cpu.r[2], 0xAB);
    assert_eq!(
        s.cpu.r[3], 0xAB00_0000,
        "aligned word rotated right by 8 * addr[1:0]"
    );
    assert_eq!(s.ram.read_u16(0x2008).unwrap(), 0xFF80);
    assert_eq!(s.cpu.r[4], 0xFFFF_FF80, "LDRSH sign-extends");
    assert_eq!(s.cpu.r[10], 0xFF80, "LDRH zero-extends");
    assert_eq!(
        (s.cpu.r[5], s.cpu.r[6], s.cpu.r[7]),
        (0xAB, 0xAB, 0xAB00_0000)
    );
}

#[test]
fn calls_and_thumb_interworking() {
    // ARM: r0 = 0x201 (thumb fn at 0x200); BLX r0; then r1 = 7
    let arm = [
        dp_imm(0xD, false, 0, 0, 0x81, 15), // MOV r0, #0x204 (0x81 ror 30)
        dp_imm(0xC, false, 0, 0, 1, 0),     // ORR r0, r0, #1 -> 0x205 (Thumb bit)
        0xE12F_FF30,                        // BLX r0
        mov(1, 7),                          // 0x10C
    ];
    // Thumb at 0x204: PUSH {lr}; MOVS r2,#5; loop: ADDS r3, r3, r2; SUBS r2,#1; BNE loop; POP {pc}
    let thumb: [u16; 6] = [
        0xB500, // PUSH {lr}
        0x2205, // MOVS r2, #5
        0x189B, // ADDS r3, r3, r2
        0x3A01, // SUBS r2, #1
        0xD1FC, // BNE -4 (to ADDS)
        0xBD00, // POP {pc}
    ];
    let words: Vec<u32> = thumb
        .chunks(2)
        .map(|c| (c[0] as u32) << 16 | *c.get(1).unwrap_or(&0) as u32)
        .collect();
    let mut s = sys(&[(0x100, &arm), (0x204, &words)]);
    s.cpu.r[13] = 0x8000;
    s.run_until(0x110, 100);
    assert_eq!(s.cpu.r[0], 0x205);
    assert_eq!(s.cpu.r[3], 15);
    assert_eq!(s.cpu.r[1], 7);
    assert!(!s.cpu.thumb(), "POP {{pc}} with bit0 clear returns to ARM");
    assert_eq!(s.cpu.r[13], 0x8000);
}

#[test]
fn thumb_bl_pair() {
    // Thumb code at 0x100: BL 0x120 ; MOVS r1,#1 ; ... at 0x120: MOVS r0,#9 ; BX lr
    let mut ram = FlatRam::new(0, 0x1000);
    let off = (0x120i32 - 0x104) as u32; // target - (pc of first half + 4)
    ram.write_u16(0x100, 0xF000 | ((off >> 12) & 0x7FF) as u16)
        .unwrap();
    ram.write_u16(0x102, 0xF800 | ((off >> 1) & 0x7FF) as u16)
        .unwrap();
    ram.write_u16(0x104, 0x2101).unwrap();
    ram.write_u16(0x120, 0x2009).unwrap();
    ram.write_u16(0x122, 0x4770).unwrap(); // BX lr
    let mut cpu = Starlet::new();
    cpu.cpsr |= psr::T;
    cpu.r[15] = 0x100;
    for _ in 0..5 {
        cpu.step(&mut ram).unwrap();
    }
    assert_eq!(cpu.r[0], 9);
    assert_eq!(cpu.r[1], 1);
    assert_eq!(cpu.r[14], 0x105, "LR holds the Thumb return address");
    assert!(cpu.thumb());
}

#[test]
fn swi_banking_and_return() {
    // In SVC at reset: switch to SYS mode (MSR cpsr_c, #0x1F), set sp, SWI.
    let prog = [
        dp_imm(0xD, false, 0, 13, 0x40, 0), // SVC sp = 0x40 (kept banked)
        AL | 1 << 25 | 0b10010 << 20 | 1 << 16 | 0xF << 12 | 0x1F, // MSR cpsr_c, #0x1F
        dp_imm(0xD, false, 0, 13, 0x80, 0), // SYS sp = 0x80
        0xEF00_0042,                        // SWI 0x42
        mov(5, 1),                          // 0x110
    ];
    // Vector 0x08: MOV r4, sp ; MOVS pc, lr
    let vec = [dp_reg(0xD, false, 0, 4, 13, 0, 0), 0xE1B0_F00E];
    let mut s = sys(&[(0x100, &prog), (0x08, &vec)]);
    s.run(3);
    assert_eq!(s.cpu.mode(), mode::SYS);
    let st = s.cpu.step(&mut s.ram).unwrap();
    assert_eq!(st, Step::Exception(Exception::Swi));
    assert_eq!(s.cpu.mode(), mode::SVC);
    assert_eq!(s.cpu.r[14], 0x110);
    assert_eq!(s.cpu.r[15], 0x08);
    s.run(2);
    assert_eq!(s.cpu.r[4], 0x40, "SVC banked sp");
    assert_eq!(s.cpu.mode(), mode::SYS, "MOVS pc, lr restored CPSR");
    assert_eq!(s.cpu.r[13], 0x80);
    s.run(1);
    assert_eq!(s.cpu.r[5], 1);
}

#[test]
fn irq_delivery_and_return() {
    let prog = [
        AL | 1 << 25 | 0b10010 << 20 | 1 << 16 | 0xF << 12 | 0x13, // MSR cpsr_c, #0x13 (SVC, I clear)
        mov(0, 1),
        mov(0, 2),
        mov(0, 3),
    ];
    // IRQ vector 0x18: MOV r1, #0x55 ; SUBS pc, lr, #4
    let vec = [mov(1, 0x55), 0xE25E_F004];
    let mut s = sys(&[(0x100, &prog), (0x18, &vec)]);
    s.run(2); // MSR, MOV r0,#1
    s.cpu.irq_line = true;
    assert_eq!(
        s.cpu.step(&mut s.ram).unwrap(),
        Step::Exception(Exception::Irq)
    );
    assert_eq!(s.cpu.mode(), mode::IRQ);
    assert_eq!(s.cpu.r[14], 0x108 + 4);
    s.cpu.irq_line = false;
    s.run(2);
    assert_eq!(s.cpu.r[1], 0x55);
    assert_eq!(
        s.cpu.r[15], 0x108,
        "returned to the interrupted instruction"
    );
    assert_eq!(s.cpu.mode(), mode::SVC);
    s.run(2);
    assert_eq!(s.cpu.r[0], 3);
}

#[test]
fn multiplies_and_dsp() {
    let prog = [
        mov(0, 0xFF),
        dp_imm(0xD, false, 0, 1, 0x80, 4), // r1 = 0x80000000
        AL | 0x90 | 2 << 16 | 0 << 8 | 0,  // MUL r2, r0, r0
        AL | 0x00C0_0090 | 4 << 16 | 3 << 12 | 1 << 8 | 0, // SMULL r3, r4, r0, r1
        AL | 0x0080_0090 | 6 << 16 | 5 << 12 | 1 << 8 | 0, // UMULL r5, r6, r0, r1
        0xE16F_0F10 | 7 << 12 | 0,         // CLZ r7, r0
        0xE100_0050 | 1 << 16 | 8 << 12 | 1, // QADD r8, r1, r1 (saturates)
        AL | 0x0160_0080 | 9 << 16 | 0 << 8 | 0, // SMULBB r9, r0, r0
    ];
    let mut s = sys(&[(0x100, &prog)]);
    s.run(prog.len());
    assert_eq!(s.cpu.r[2], 0xFF * 0xFF);
    assert_eq!(
        ((s.cpu.r[4] as u64) << 32) | s.cpu.r[3] as u64,
        (0xFFi64 * i32::MIN as i64) as u64
    );
    assert_eq!(
        ((s.cpu.r[6] as u64) << 32) | s.cpu.r[5] as u64,
        0xFF * 0x8000_0000u64
    );
    assert_eq!(s.cpu.r[7], 24);
    assert_eq!(s.cpu.r[8], i32::MIN as u32);
    assert!(s.cpu.flag(psr::Q));
    assert_eq!(s.cpu.r[9], 0xFF * 0xFF);
}

#[test]
fn cp15_and_unimplemented_mmu() {
    let prog = [
        0xEE10_0F10,                        // MRC p15, 0, r0, c0, c0, 0 (ID)
        dp_imm(0xD, false, 0, 1, 0x02, 10), // MOV r1, #0x2000 (V bit)
        0xEE01_1F10,                        // MCR p15, 0, r1, c1, c0, 0
        0xEF00_0000,                        // SWI -> high vector
    ];
    let mut s = sys(&[(0x100, &prog)]);
    s.run(4);
    assert_eq!(s.cpu.r[0], MAIN_ID);
    assert_eq!(s.cpu.r[15], 0xFFFF_0008);
    // Enabling the MMU is reported as unimplemented.
    let mut s = sys(&[(0x100, &[mov(1, 1), 0xEE01_1F10])]);
    s.run(1);
    let e = s.cpu.step(&mut s.ram).unwrap_err();
    assert!(e.to_string().contains("MMU"), "{e}");
    assert_eq!(s.cpu.r[15], 0x104, "PC stays on the failing instruction");
}

#[test]
fn undefined_instruction_and_wfi() {
    let mut s = sys(&[(0x100, &[0xE7F0_00F0])]);
    assert_eq!(
        s.cpu.step(&mut s.ram).unwrap(),
        Step::Exception(Exception::Undefined)
    );
    assert_eq!(
        (s.cpu.r[15], s.cpu.mode(), s.cpu.r[14]),
        (0x04, mode::UND, 0x104)
    );
    // Wait for interrupt halts until an (enabled) IRQ arrives.
    let mut s = sys(&[(0x100, &[0xEE07_0F90, mov(0, 1)])]);
    s.cpu.cpsr &= !psr::I;
    s.run(1);
    assert_eq!(s.cpu.step(&mut s.ram).unwrap(), Step::Halted);
    s.cpu.irq_line = true;
    assert_eq!(
        s.cpu.step(&mut s.ram).unwrap(),
        Step::Exception(Exception::Irq)
    );
}

#[test]
fn shifter_edge_cases() {
    use crate::arm::shift;
    assert_eq!(shift(0, 1, 32, false, false), (0, true));
    assert_eq!(shift(0, 1, 33, true, false), (0, false));
    assert_eq!(
        shift(1, 0x8000_0000, 0, false, true),
        (0, true),
        "LSR #0 means #32"
    );
    assert_eq!(shift(2, 0x8000_0000, 40, false, false), (u32::MAX, true));
    assert_eq!(shift(3, 0x8000_0001, 32, false, false), (0x8000_0001, true));
    assert_eq!(shift(3, 1, 0, true, true), (0x8000_0000, true), "RRX");
    assert_eq!(
        shift(0, 5, 0, true, false),
        (5, true),
        "register shift by 0 keeps C"
    );
}
