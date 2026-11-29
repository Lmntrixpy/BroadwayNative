//! Self-written PowerPC test programs.
//!
//! Every program is a function that ends with `blr` (to [`crate::STOP`]),
//! reads its inputs from the randomized registers and memory of
//! [`crate::random_state`], and leaves results in registers and memory.
//! Together they exercise every instruction the AOT lifter supports, plus
//! fallback (unsupported instructions), faults and loop budgets.

use bn_ppc_asm::Asm;

/// Code base address (physical, real mode).
pub const BASE: u32 = 0x0000_3000;
/// Start of the randomized data area.
pub const DATA: u32 = 0x0000_8000;
/// Initial stack pointer used by programs that need a stack.
pub const STACK: u32 = 0x0000_F000;

/// A test program.
#[derive(Debug, Clone)]
pub struct Program {
    pub name: &'static str,
    pub base: u32,
    pub entry: u32,
    pub words: Vec<u32>,
    /// True if the program is expected to end with an execution error
    /// (both engines must report the same error and state).
    pub expect_error: bool,
}

fn finish(name: &'static str, a: Asm, entry: u32, expect_error: bool) -> Program {
    let base = a.base();
    Program {
        name,
        base,
        entry,
        words: a.finish().expect("test program assembles"),
        expect_error,
    }
}

/// Integer arithmetic and logical operations, with and without Rc.
pub fn arith() -> Program {
    let mut a = Asm::new(BASE);
    a.add(10, 3, 4)
        .subf(11, 3, 4)
        .neg(12, 5)
        .mullw(13, 3, 4)
        .mulhw(14, 3, 5)
        .mulhwu(15, 4, 5);
    a.addi(16, 3, -1234).addis(17, 4, 0x7FFF).mulli(18, 5, -77);
    a.and(19, 3, 4)
        .andc(20, 3, 5)
        .or(21, 4, 5)
        .orc(22, 3, 4)
        .xor(23, 4, 5)
        .nor(24, 3, 5)
        .nand(25, 4, 3);
    a.eqv(26, 3, 4)
        .andi_rc(27, 3, 0xF0F0)
        .ori(28, 4, 0x1234)
        .xoris(29, 5, 0x8001)
        .extsb(30, 3)
        .extsh(31, 4);
    a.cntlzw(9, 5).add_rc(8, 10, 11).mfcr(7);
    a.subf_rc(6, 12, 13)
        .mullw_rc(0, 14, 15)
        .andis_rc(2, 16, 0xFFFF)
        .xori(16, 16, 0xAAAA)
        .oris(17, 17, 0x55);
    a.neg_rc(18, 18)
        .and_rc(19, 19, 20)
        .or_rc(20, 20, 21)
        .xor_rc(21, 21, 22)
        .nor_rc(22, 22, 23)
        .mfcr(23);
    a.blr();
    finish("arith", a, BASE, false)
}

/// Carry-using arithmetic and arithmetic shifts.
pub fn carry() -> Program {
    let mut a = Asm::new(BASE);
    a.addc(10, 3, 4).adde(11, 5, 6).addze(12, 7).addme(13, 8);
    a.subfc(14, 3, 4)
        .subfe(15, 5, 6)
        .subfze(16, 7)
        .subfme(17, 8);
    a.addic(18, 9, -1)
        .addic_rc(19, 10, 100)
        .subfic(20, 11, 0x1234);
    a.srawi(21, 3, 4)
        .srawi_rc(22, 4, 31)
        .andi_rc(23, 5, 0x3F)
        .sraw(24, 6, 23)
        .sraw_rc(25, 3, 23);
    a.addc_rc(26, 25, 24)
        .adde_rc(27, 26, 3)
        .subfc_rc(28, 27, 4)
        .subfe_rc(29, 5, 28);
    a.mfxer(30).mfcr(31);
    a.blr();
    finish("carry", a, BASE, false)
}

/// Rotates, masks and logical shifts with random amounts.
pub fn rotate() -> Program {
    let mut a = Asm::new(BASE);
    a.rlwinm(10, 3, 5, 0, 31)
        .rlwinm(11, 3, 0, 16, 31)
        .rlwinm(12, 4, 31, 1, 31)
        .rlwinm(13, 4, 8, 28, 3);
    a.mr(14, 5)
        .rlwimi(14, 3, 12, 4, 19)
        .rlwnm(15, 4, 6, 0, 31)
        .rlwnm(16, 5, 7, 8, 23);
    a.slwi(17, 3, 7).srwi(18, 4, 9);
    a.andi_rc(6, 6, 0x3F)
        .slw(19, 3, 6)
        .srw(20, 4, 6)
        .slw_rc(21, 5, 6)
        .srw_rc(22, 3, 6);
    a.rlwinm_rc(23, 7, 3, 0, 0).cntlzw(24, 23).mfcr(25);
    a.blr();
    finish("rotate", a, BASE, false)
}

/// Compares, CR logic and conditional branches with all BO forms.
pub fn branches() -> Program {
    let mut a = Asm::new(BASE);
    a.li(20, 0);
    a.cmpw(0, 3, 4)
        .cmplw(1, 3, 4)
        .cmpwi(2, 5, -5)
        .cmplwi(3, 5, 0x8000);
    let l1 = a.label();
    let l2 = a.label();
    let l3 = a.label();
    let l4 = a.label();
    let l5 = a.label();
    let l6 = a.label();
    a.blt(0, l1).addi(20, 20, 1);
    a.bind(l1);
    a.bgt(1, l2).addi(20, 20, 2);
    a.bind(l2);
    a.beq(2, l3).addi(20, 20, 4);
    a.bind(l3);
    a.bge(3, l4).addi(20, 20, 8);
    a.bind(l4);
    a.ble(0, l5).addi(20, 20, 16);
    a.bind(l5);
    a.bne(1, l6).addi(20, 20, 32);
    a.bind(l6);
    a.cror(16, 0, 5)
        .crand(17, 1, 6)
        .crxor(18, 2, 9)
        .crnor(19, 3, 10)
        .crandc(20, 4, 11)
        .creqv(21, 12, 13);
    a.mcrf(6, 1).mfcr(21).mtcrf(0x5A, 3).mfcr(22);
    // CTR loops: bdnz, bdz (BO=18), bdnzt (BO=8), bdnzf (BO=0)
    a.andi_rc(7, 7, 7).addi(7, 7, 1).mtctr(7).li(23, 0);
    let top = a.label();
    a.bind(top);
    a.addi(23, 23, 3).bdnz(top);
    a.li(8, 3).mtctr(8).li(24, 0);
    let top2 = a.label();
    let out2 = a.label();
    a.bind(top2);
    a.addi(24, 24, 1).bc(18, 0, out2).b(top2);
    a.bind(out2);
    a.andi_rc(9, 9, 3)
        .addi(9, 9, 2)
        .mtctr(9)
        .li(25, 0)
        .cmpwi(0, 25, 0);
    let top3 = a.label();
    a.bind(top3);
    a.addi(25, 25, 1).bc(8, 2, top3); // while (--ctr && cr0.eq)
    a.cmpwi(0, 25, 100).mtctr(9);
    let top4 = a.label();
    a.bind(top4);
    a.addi(25, 25, 1).bc(0, 2, top4); // while (--ctr && !cr0.eq)
    a.mfctr(26).mfcr(27);
    a.blr();
    finish("branches", a, BASE, false)
}

/// Division and multiplication edge cases.
pub fn divide() -> Program {
    let mut a = Asm::new(BASE);
    a.divw(10, 3, 4).divwu(11, 3, 4);
    a.andi_rc(5, 5, 3).divw(12, 3, 5).divwu(13, 4, 5); // divisor 0..3
    a.lis(6, 0x8000)
        .li(7, -1)
        .divw(14, 6, 7)
        .divwu(15, 6, 7)
        .divw_rc(16, 7, 6);
    a.mullw(17, 6, 7)
        .mulhw(18, 6, 6)
        .mulhwu(19, 6, 7)
        .divw(20, 6, 3)
        .divwu_rc(21, 8, 9);
    a.mfcr(22);
    a.blr();
    finish("divide", a, BASE, false)
}

/// Loads/stores of all widths, update and indexed forms, byte reversal.
pub fn memory() -> Program {
    let mut a = Asm::new(BASE);
    a.li32(9, DATA);
    a.andi_rc(5, 5, 0x1F)
        .addi(5, 5, 1)
        .mtctr(5)
        .li(6, 0)
        .mr(10, 9);
    let top = a.label();
    a.bind(top);
    a.stwu(3, 10, 4)
        .lwz(11, 10, 0)
        .add(6, 6, 11)
        .addi(3, 3, 7)
        .bdnz(top);
    a.li32(12, DATA + 0x400);
    a.stb(4, 12, 0)
        .sth(4, 12, 2)
        .stw(4, 12, 4)
        .lbz(13, 12, 3)
        .lhz(14, 12, 4)
        .lha(15, 12, 6);
    a.lbzu(16, 12, 1)
        .lhzu(17, 12, 1)
        .lhau(18, 12, 2)
        .lwzu(19, 12, 4);
    a.li(20, 8)
        .stwx(3, 12, 20)
        .lwzx(21, 12, 20)
        .sthx(3, 12, 20)
        .lhzx(22, 12, 20)
        .stbx(3, 12, 20)
        .lbzx(23, 12, 20);
    a.lhax(24, 12, 20)
        .stwux(4, 12, 20)
        .lwzux(25, 12, 20)
        .sthux(5, 12, 20)
        .lhzux(26, 12, 20);
    a.stbux(6, 12, 20).lbzux(27, 12, 20).lhaux(28, 12, 20);
    a.lwbrx(29, 0, 12)
        .stwbrx(3, 0, 12)
        .lhbrx(30, 12, 20)
        .sthbrx(4, 12, 20)
        .lwz(31, 12, 0);
    a.stbu(7, 12, -3).sthu(8, 12, -6).lwz(0, 9, 8);
    a.blr();
    finish("memory", a, BASE, false)
}

/// Calls, returns, a stack frame and indirect calls via CTR and LR.
pub fn calls() -> Program {
    let mut a = Asm::new(BASE);
    // f2: r4 ^= r3; return
    let f2 = a.pc();
    a.xor(4, 4, 3).blr();
    // f1: r3 += 1; call f2 (saving LR in r12); return
    let f1 = a.label();
    a.bind(f1);
    a.addi(3, 3, 1).mflr(12);
    a.li32(11, f2).mtctr(11).bctrl(); // indirect call through CTR
    a.mtlr(12).blr();
    // main
    let main = a.pc();
    a.li32(1, STACK).stwu(1, 1, -16).mflr(0).stw(0, 1, 20);
    a.bl(f1);
    a.li32(11, f2).mtlr(11).blrl(); // indirect call through LR
    a.bl(f1);
    a.lwz(0, 1, 20).mtlr(0).addi(1, 1, 16);
    a.blr();
    finish("calls", a, main, false)
}

/// Unsupported-by-AOT instructions in the middle of compiled code.
pub fn fallback() -> Program {
    let mut a = Asm::new(BASE);
    a.add(10, 3, 4).mftb(11, 268).add(12, 10, 11);
    a.fadd(1, 2, 3).fmul(4, 1, 2).addi(13, 12, 5);
    a.li32(14, DATA)
        .stmw(28, 14, 0)
        .lmw(20, 14, 4)
        .add(15, 20, 21);
    a.mfmsr(16).addo(17, 3, 4).mfxer(18).blr();
    finish("fallback", a, BASE, false)
}

/// A long loop that exhausts the AOT execution budget several times.
pub fn long_loop() -> Program {
    let mut a = Asm::new(BASE);
    a.li(10, 0).li(11, 0).li(12, 1000).mtctr(12);
    let top = a.label();
    a.bind(top);
    a.add(10, 10, 3)
        .xor(11, 11, 10)
        .rlwinm(11, 11, 1, 0, 31)
        .bdnz(top);
    a.blr();
    finish("long_loop", a, BASE, false)
}

/// Faults on an unmapped address after doing some work.
pub fn fault() -> Program {
    let mut a = Asm::new(BASE);
    a.li32(9, DATA).add(10, 3, 4).stw(10, 9, 0).addi(11, 10, 1);
    a.lis(12, 0x4000).lwz(13, 12, 0).addi(14, 13, 1).blr();
    finish("fault", a, BASE, true)
}

/// All programs used by the differential tests.
pub fn all() -> Vec<Program> {
    vec![
        arith(),
        carry(),
        rotate(),
        branches(),
        divide(),
        memory(),
        calls(),
        fallback(),
        long_loop(),
        fault(),
    ]
}
