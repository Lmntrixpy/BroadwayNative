//! Instruction-level tests of the interpreter. Each test assembles a small
//! program with `bn-ppc-asm`, runs it and checks the architectural results.

use super::*;
use bn_memory::FlatRam;
use bn_ppc_asm::Asm;
use bn_ppc_registers::{cr, xer};

const BASE: u32 = 0x1000;
const STOP: u32 = 0xDEAD_0000;

struct Machine {
    cpu: CpuState,
    ram: FlatRam,
    interp: Interpreter,
}

fn machine(build: impl FnOnce(&mut Asm)) -> Machine {
    let mut a = Asm::new(BASE);
    build(&mut a);
    a.blr();
    let words = a.finish().unwrap();
    let mut ram = FlatRam::new(0, 0x10_0000);
    ram.load_words(BASE, &words).unwrap();
    let mut cpu = CpuState::new();
    cpu.pc = BASE;
    cpu.lr = STOP;
    cpu.msr = msr::FP;
    cpu.hid2 = exec::HID2_PSE | exec::HID2_LSQE;
    Machine {
        cpu,
        ram,
        interp: Interpreter::default(),
    }
}

impl Machine {
    fn run(&mut self) -> &mut Self {
        self.interp
            .run_until(&mut self.cpu, &mut self.ram, 10_000, |c| c.pc == STOP)
            .unwrap();
        assert_eq!(self.cpu.pc, STOP, "program did not finish");
        self
    }
    fn step(&mut self) -> Result<Step, ExecError> {
        self.interp.step(&mut self.cpu, &mut self.ram)
    }
}

fn run(build: impl FnOnce(&mut Asm)) -> CpuState {
    let mut m = machine(build);
    m.run();
    m.cpu
}

#[test]
fn immediate_arithmetic() {
    let c = run(|a| {
        a.li(3, -5)
            .addi(4, 3, 10)
            .lis(5, 0x8000)
            .addis(6, 5, 1)
            .mulli(7, 3, 7)
            .subfic(8, 3, 1);
    });
    assert_eq!(c.gpr[3], -5i32 as u32);
    assert_eq!(c.gpr[4], 5);
    assert_eq!(c.gpr[5], 0x8000_0000);
    assert_eq!(c.gpr[6], 0x8001_0000);
    assert_eq!(c.gpr[7], -35i32 as u32);
    assert_eq!(c.gpr[8], 6);
    // 1 - (-5): subfic computes 1 + ~(-5) + 1 = 6 with carry only if 1 >= 0xFFFFFFFB (no).
    assert!(!c.xer_ca());
}

#[test]
fn carry_chain() {
    // 64-bit add: (0x00000001_FFFFFFFF + 0x00000000_00000001)
    let c = run(|a| {
        a.li(3, 1).li(4, -1).li(5, 0).li(6, 1);
        a.addc(8, 4, 6).adde(7, 3, 5);
    });
    assert_eq!((c.gpr[7], c.gpr[8]), (2, 0));
    // 64-bit subtract: 0x2_00000000 - 1
    let c = run(|a| {
        a.li(3, 2).li(4, 0).li(5, 0).li(6, 1);
        a.subfc(8, 6, 4).subfe(7, 5, 3);
    });
    assert_eq!((c.gpr[7], c.gpr[8]), (1, 0xFFFF_FFFF));
    let c = run(|a| {
        a.li(3, -1).addic(4, 3, 1).addze(5, 0).li(6, 0).addme(7, 6);
    });
    assert_eq!(c.gpr[4], 0);
    assert_eq!(c.gpr[5], 1, "addze consumed CA=1 and produced no carry");
    // addme: 0 + CA(=0) - 1 = -1, no carry out
    assert_eq!(c.gpr[7], u32::MAX);
    assert!(!c.xer_ca());
}

#[test]
fn overflow_and_record_forms() {
    let c = run(|a| {
        a.li32(3, 0x7FFF_FFFF).li(4, 1).addo(5, 3, 4);
    });
    assert_eq!(c.gpr[5], 0x8000_0000);
    assert_eq!(c.xer & (xer::OV | xer::SO), xer::OV | xer::SO);
    let c = run(|a| {
        a.li(3, 3).li(4, 3).subf_rc(5, 3, 4);
    });
    assert_eq!(c.cr_field(0), cr::EQ);
    let c = run(|a| {
        a.li(3, -1).and_rc(4, 3, 3);
    });
    assert_eq!(c.cr_field(0), cr::LT);
    let c = run(|a| {
        a.li32(3, 0x7FFF_FFFF)
            .li(4, 2)
            .mullwo(5, 3, 4)
            .mullw_rc(6, 4, 4);
    });
    assert_ne!(c.xer & xer::OV, 0);
    assert_eq!(c.cr_field(0), cr::GT | cr::SO, "SO is copied into CR0");
}

#[test]
fn multiply_divide() {
    let c = run(|a| {
        a.li32(3, 0x8000_0000).li(4, -1).li(5, 0).li(6, 7).li(7, -2);
        a.divw(8, 3, 4); // undefined case
        a.divw(9, 6, 5); // divide by zero, positive
        a.divw(10, 7, 5); // divide by zero, negative
        a.divwu(11, 6, 5);
        a.divw(12, 6, 7); // 7 / -2 = -3
        a.divwu(13, 3, 6);
        a.mulhw(14, 3, 3).mulhwu(15, 3, 3);
    });
    assert_eq!(c.gpr[8], u32::MAX);
    assert_eq!(c.gpr[9], 0);
    assert_eq!(c.gpr[10], u32::MAX);
    assert_eq!(c.gpr[11], 0);
    assert_eq!(c.gpr[12], -3i32 as u32);
    assert_eq!(c.gpr[13], 0x8000_0000 / 7);
    assert_eq!(c.gpr[14], 0x4000_0000);
    assert_eq!(c.gpr[15], 0x4000_0000);
}

#[test]
fn logical_and_rotate() {
    let c = run(|a| {
        a.li32(3, 0x1234_5678).li32(4, 0xFF00_FF00);
        a.and(5, 3, 4)
            .andc(6, 3, 4)
            .or(7, 3, 4)
            .orc(8, 3, 4)
            .xor(9, 3, 4)
            .nor(10, 3, 4)
            .nand(11, 3, 4)
            .eqv(12, 3, 4);
        a.rlwinm(13, 3, 8, 24, 31)
            .rlwinm(14, 3, 0, 16, 15)
            .mr(15, 4)
            .rlwimi(15, 3, 16, 8, 15);
        a.li(16, 12)
            .rlwnm(17, 3, 16, 0, 31)
            .extsb(18, 3)
            .extsh(19, 4)
            .cntlzw(20, 3);
        a.andi_rc(21, 3, 0x00F0)
            .andis_rc(22, 3, 0xF000)
            .xoris(23, 3, 0xFFFF);
    });
    let (x, y) = (0x1234_5678u32, 0xFF00_FF00u32);
    assert_eq!(c.gpr[5], x & y);
    assert_eq!(c.gpr[6], x & !y);
    assert_eq!(c.gpr[7], x | y);
    assert_eq!(c.gpr[8], x | !y);
    assert_eq!(c.gpr[9], x ^ y);
    assert_eq!(c.gpr[10], !(x | y));
    assert_eq!(c.gpr[11], !(x & y));
    assert_eq!(c.gpr[12], !(x ^ y));
    assert_eq!(c.gpr[13], 0x12);
    assert_eq!(c.gpr[14], 0xFFFF_5678 & x | (x & 0xFFFF_0000)); // wrapping mask: all except nothing
    assert_eq!(c.gpr[15], 0xFF78_FF00);
    assert_eq!(c.gpr[17], x.rotate_left(12));
    assert_eq!(c.gpr[18], 0x78);
    assert_eq!(c.gpr[19], 0xFFFF_FF00);
    assert_eq!(c.gpr[20], 3);
    assert_eq!(c.gpr[21], 0x70);
    assert_eq!(c.gpr[22], 0x1000_0000);
    assert_eq!(c.gpr[23], 0xEDCB_5678);
}

#[test]
fn shifts() {
    let c = run(|a| {
        a.li32(3, 0x8000_0010).li(4, 4).li(5, 32).li(6, 63);
        a.slw(7, 3, 4).srw(8, 3, 4).slw(9, 3, 5).srw(10, 3, 6);
        a.sraw(11, 3, 4); // negative with ones shifted out? 0x10 >> 4: bits shifted out are 0 -> CA=0
    });
    assert_eq!(c.gpr[7], 0x0000_0100);
    assert_eq!(c.gpr[8], 0x0800_0001);
    assert_eq!(c.gpr[9], 0);
    assert_eq!(c.gpr[10], 0);
    assert_eq!(c.gpr[11], 0xF800_0001);
    assert!(!c.xer_ca());
    let c = run(|a| {
        a.li(3, -3).srawi(4, 3, 1).li(5, 40).sraw(6, 3, 5);
    });
    assert_eq!(c.gpr[4], -2i32 as u32);
    assert!(c.xer_ca());
    assert_eq!(c.gpr[6], u32::MAX);
}

#[test]
fn compares_and_branches() {
    let c = run(|a| {
        a.li(3, -1).li(4, 1);
        a.cmpw(0, 3, 4)
            .cmplw(1, 3, 4)
            .cmpwi(2, 3, -1)
            .cmplwi(3, 4, 0);
        // count down from 5 with a loop
        a.li(5, 5).li(6, 0);
        let top = a.label();
        a.bind(top);
        a.addi(6, 6, 2).addi(5, 5, -1).cmpwi(7, 5, 0).bne(7, top);
    });
    assert_eq!(c.cr_field(0), cr::LT);
    assert_eq!(c.cr_field(1), cr::GT);
    assert_eq!(c.cr_field(2), cr::EQ);
    assert_eq!(c.cr_field(3), cr::GT);
    assert_eq!(c.gpr[6], 10);
}

#[test]
fn ctr_loops_and_calls() {
    let c = run(|a| {
        let func = a.label();
        let done = a.label();
        a.mflr(31);
        a.li(3, 0).li(4, 10).mtctr(4);
        let top = a.label();
        a.bind(top);
        a.bl(func);
        a.bdnz(top);
        a.mtlr(31);
        a.b(done);
        a.bind(func);
        a.addi(3, 3, 3);
        a.blr();
        a.bind(done);
    });
    assert_eq!(c.gpr[3], 30);
    assert_eq!(c.ctr, 0);
}

#[test]
fn indirect_branch_through_ctr() {
    let c = run(|a| {
        let target = a.label();
        let skip = a.label();
        a.mflr(31);
        a.bl(skip); // get our own address into LR
        a.bind(skip);
        a.mflr(4);
        a.addi(4, 4, 20); // address of `target`
        a.mtctr(4);
        a.bctr();
        a.li(3, 99); // skipped
        a.bind(target);
        a.li(5, 7);
        a.mtlr(31);
    });
    assert_eq!(c.gpr[3], 0);
    assert_eq!(c.gpr[5], 7);
}

#[test]
fn condition_register_logic() {
    let c = run(|a| {
        a.li(3, 1).cmpwi(0, 3, 1); // cr0 = EQ
        a.cror(4, 2, 0); // cr1.lt = eq | lt = 1
        a.crxor(5, 2, 2); // cr1.gt = 0
        a.crnor(6, 0, 1); // cr1.eq = !(lt|gt) = 1
        a.mcrf(7, 1);
        a.mfcr(10);
        a.li32(11, 0xA000_0005).mtcrf(0x81, 11).mfcr(12);
    });
    assert_eq!(c.gpr[10] >> 28, cr::EQ);
    assert_eq!((c.gpr[10] >> 24) & 0xF, cr::LT | cr::EQ);
    assert_eq!(c.gpr[10] & 0xF, cr::LT | cr::EQ);
    assert_eq!(c.gpr[12] >> 28, 0xA);
    assert_eq!(c.gpr[12] & 0xF, 5);
}

#[test]
fn loads_and_stores() {
    let mut m = machine(|a| {
        a.li32(3, 0x8000);
        a.li32(4, 0x1122_3344);
        a.stw(4, 3, 0).sth(4, 3, 4).stb(4, 3, 6);
        a.lwz(5, 3, 0).lhz(6, 3, 0).lha(7, 3, 4).lbz(8, 3, 6);
        a.li(9, 8).stwx(4, 3, 9).lwzx(10, 3, 9);
        a.stwu(4, 3, 16).lbzu(11, 3, 1);
        a.lwbrx(12, 0, 3).stwbrx(4, 3, 9);
        a.li32(13, 0xFFFF_8001).sth(13, 3, 20).lha(14, 3, 20);
    });
    m.run();
    let c = &m.cpu;
    assert_eq!(c.gpr[5], 0x1122_3344);
    assert_eq!(c.gpr[6], 0x1122);
    assert_eq!(c.gpr[7], 0x3344);
    assert_eq!(c.gpr[8], 0x44);
    assert_eq!(c.gpr[10], 0x1122_3344);
    assert_eq!(c.gpr[3], 0x8011);
    assert_eq!(c.gpr[11], 0x22);
    assert_eq!(m.ram.read_u32(0x8011 + 8).unwrap(), 0x4433_2211);
    assert_eq!(c.gpr[14], 0xFFFF_8001);
}

#[test]
fn load_store_multiple_and_string() {
    let mut m = machine(|a| {
        a.li32(3, 0x9000);
        for r in 26..32 {
            a.li(r, r as i16);
        }
        a.stmw(26, 3, 0);
        a.li(26, 0).li(27, 0);
        a.lmw(26, 3, 0);
        a.lswi(5, 3, 6); // 6 bytes: r5 = word0, r6 = high half of word1
        a.stswi(5, 3, 3);
    });
    m.run();
    for r in 26..32 {
        assert_eq!(m.cpu.gpr[r], r as u32);
    }
    assert_eq!(m.cpu.gpr[5], 26);
    assert_eq!(m.cpu.gpr[6], 0);
    assert_eq!(m.ram.read_u32(0x9000).unwrap(), 26);
}

#[test]
fn reservation() {
    let c = run(|a| {
        a.li32(3, 0x8000).li(4, 5);
        a.stwcx_rc(4, 0, 3); // no reservation -> fails
        a.mfcr(10);
        a.lwarx(5, 0, 3).stwcx_rc(4, 0, 3).mfcr(11).lwz(6, 3, 0);
    });
    assert_eq!(c.gpr[10] >> 28, 0);
    assert_eq!(c.gpr[11] >> 28, cr::EQ);
    assert_eq!(c.gpr[6], 5);
}

#[test]
fn dcbz_zeroes_a_block() {
    let mut m = machine(|a| {
        a.li32(3, 0x8010).li(4, -1);
        for k in 0..8 {
            a.stw(4, 3, k * 4 - 16);
        }
        a.dcbz(0, 3);
    });
    m.run();
    for k in 0..8 {
        assert_eq!(m.ram.read_u32(0x8000 + 4 * k).unwrap(), 0);
    }
}

#[test]
fn system_call_and_rfi() {
    let mut m = machine(|a| {
        a.li(3, 1).sc().li(3, 2);
    });
    // Handler at 0xC00: set r4 = 42 and return.
    let mut h = Asm::new(0xC00);
    h.li(4, 42).rfi();
    m.ram.load_words(0xC00, &h.finish().unwrap()).unwrap();
    m.cpu.msr |= msr::EE;
    m.run();
    assert_eq!(m.cpu.gpr[3], 2);
    assert_eq!(m.cpu.gpr[4], 42);
    assert_eq!(m.cpu.srr0, BASE + 8);
    assert_ne!(m.cpu.msr & msr::EE, 0, "rfi restores MSR[EE]");
}

#[test]
fn exceptions_set_srr_and_msr() {
    let mut m = machine(|a| {
        a.trap();
    });
    m.cpu.msr |= msr::EE | msr::IP;
    let s = m.step().unwrap();
    assert_eq!(
        s,
        Step::Exception(Exception::Program {
            reason: exception::PROGRAM_TRAP
        })
    );
    assert_eq!(m.cpu.pc, 0xFFF0_0700);
    assert_eq!(m.cpu.srr0, BASE);
    assert_eq!(
        m.cpu.srr1 & exception::PROGRAM_TRAP,
        exception::PROGRAM_TRAP
    );
    assert_ne!(m.cpu.srr1 & msr::EE, 0);
    assert_eq!(m.cpu.msr & (msr::EE | msr::FP), 0);
    assert_ne!(m.cpu.msr & msr::IP, 0);
}

#[test]
fn privileged_instruction_in_user_mode() {
    let mut m = machine(|a| {
        a.mfmsr(3);
    });
    m.cpu.msr |= msr::PR;
    let s = m.step().unwrap();
    assert_eq!(
        s,
        Step::Exception(Exception::Program {
            reason: exception::PROGRAM_PRIVILEGED
        })
    );
}

#[test]
fn fp_unavailable() {
    let mut m = machine(|a| {
        a.fadd(1, 2, 3);
    });
    m.cpu.msr &= !msr::FP;
    assert_eq!(m.step().unwrap(), Step::Exception(Exception::FpUnavailable));
    assert_eq!(m.cpu.pc, 0x800);
}

#[test]
fn external_and_decrementer_interrupts() {
    let mut m = machine(|a| {
        a.nop();
    });
    m.cpu.pending = pending::DECREMENTER;
    // EE off: interrupt is held.
    assert_eq!(m.step().unwrap(), Step::Executed);
    m.cpu.msr |= msr::EE;
    assert_eq!(m.step().unwrap(), Step::Exception(Exception::Decrementer));
    assert_eq!(m.cpu.srr0, BASE + 4);
    assert_eq!(m.cpu.pending, 0);
}

#[test]
fn invalid_instruction_policies() {
    let mut m = machine(|a| {
        a.emit(0);
    });
    assert_eq!(
        m.step(),
        Err(ExecError::InvalidInstruction { pc: BASE, word: 0 })
    );
    m.interp.config.invalid_instruction = InvalidInstructionPolicy::ProgramException;
    assert_eq!(
        m.step().unwrap(),
        Step::Exception(Exception::Program {
            reason: exception::PROGRAM_ILLEGAL
        })
    );
}

#[test]
fn unimplemented_is_reported_not_skipped() {
    let mut m = machine(|a| {
        a.fres(1, 2);
    });
    let err = m.step().unwrap_err();
    assert!(
        matches!(err, ExecError::Unimplemented { pc: BASE, .. }),
        "{err}"
    );
    assert_eq!(
        m.cpu.pc, BASE,
        "PC must not advance past an unimplemented instruction"
    );
}

#[test]
fn bus_errors_are_reported() {
    let mut m = machine(|a| {
        a.li32(3, 0x4000_0000).lwz(4, 3, 0);
    });
    m.step().unwrap();
    m.step().unwrap();
    let err = m.step().unwrap_err();
    assert!(matches!(err, ExecError::Bus { .. }), "{err}");
}

#[test]
fn bat_translation_and_dsi() {
    let mut m = machine(|a| {
        a.lis(3, 0x8000)
            .ori(3, 3, 0x8000)
            .li(4, 77)
            .stw(4, 3, 0)
            .lwz(5, 3, 0);
        a.lis(6, 0xC000).stw(4, 6, 0); // read-only BAT -> DSI
    });
    m.cpu.dbat[0] = [0x8000_0000 | (0x7FF << 2) | 2, 2];
    m.cpu.dbat[1] = [0xC000_0000 | (0x7FF << 2) | 2, 1];
    m.cpu.msr |= msr::DR;
    for _ in 0..6 {
        assert_eq!(m.step().unwrap(), Step::Executed);
    }
    assert_eq!(m.cpu.gpr[5], 77);
    assert_eq!(m.ram.read_u32(0x8000).unwrap(), 77);
    let s = m.step().unwrap();
    assert!(
        matches!(
            s,
            Step::Exception(Exception::Dsi {
                dar: 0xC000_0000,
                ..
            })
        ),
        "{s:?}"
    );
    assert_eq!(m.cpu.dsisr, mmu::DSISR_PROTECTION | mmu::DSISR_STORE);
    assert_eq!(m.cpu.pc, 0x300);
}

#[test]
fn alignment_exception_for_lmw() {
    let mut m = machine(|a| {
        a.li(3, 0x2001).lmw(30, 3, 0);
    });
    m.step().unwrap();
    let s = m.step().unwrap();
    assert!(matches!(
        s,
        Step::Exception(Exception::Alignment { dar: 0x2001, .. })
    ));
}

#[test]
fn spr_access() {
    let c = run(|a| {
        a.li(3, 0x55).mtspr(912 + 3, 3).mfspr(4, 912 + 3);
        a.mtspr(272, 3).mfspr(5, 272);
        a.mfspr(6, 287); // PVR
        a.li32(7, 0xFFFF_FFFF).mtxer(7).mfxer(8);
        a.mtspr(536, 3).mfspr(9, 536); // DBAT0U
    });
    assert_eq!(c.gpr[4], 0x55);
    assert_eq!(c.gqr[3], 0x55);
    assert_eq!(c.gpr[5], 0x55);
    assert_eq!(c.gpr[6], bn_ppc_registers::PVR_BROADWAY);
    assert_eq!(c.gpr[8], xer::MASK);
    assert_eq!(c.gpr[9], 0x55);
    assert_eq!(c.dbat[0][0], 0x55);
}

#[test]
fn floating_point_basic() {
    let mut m = machine(|a| {
        a.li32(3, 0x8000);
        a.lfd(1, 3, 0).lfd(2, 3, 8);
        a.fadd(3, 1, 2)
            .fsub(4, 1, 2)
            .fmul(5, 1, 2)
            .fdiv(6, 1, 2)
            .fmadd(7, 1, 2, 2);
        a.fadds(8, 1, 2).fneg(9, 1).fabs(10, 9).fcmpu(2, 1, 2);
        a.fctiwz(11, 6).stfiwx(11, 3, 0); // overwrite at 0x8000 + r0? (rA|0)=0 -> use r3 below
        a.li(12, 16).stfiwx(11, 3, 12).lfs(13, 3, 20).stfs(1, 3, 24);
    });
    m.ram.write_u64(0x8000, 3.0f64.to_bits()).unwrap();
    m.ram.write_u64(0x8008, 0.5f64.to_bits()).unwrap();
    m.ram.write_u32(0x8014, 1.25f32.to_bits()).unwrap();
    m.run();
    let f = &m.cpu.fpr;
    assert_eq!(f[3][0], 3.5);
    assert_eq!(f[4][0], 2.5);
    assert_eq!(f[5][0], 1.5);
    assert_eq!(f[6][0], 6.0);
    assert_eq!(f[7][0], 3.0 * 0.5 + 0.5);
    assert_eq!(f[8], [3.5, 3.5], "single ops fill ps0 and ps1");
    assert_eq!(f[9][0], -3.0);
    assert_eq!(f[10][0], 3.0);
    assert_eq!(m.cpu.cr_field(2), 0b0100);
    assert_eq!(m.ram.read_u32(0x8010).unwrap(), 6);
    assert_eq!(f[13], [1.25, 1.25]);
    assert_eq!(m.ram.read_u32(0x8018).unwrap(), 3.0f32.to_bits());
    assert_eq!(
        (m.cpu.fpscr >> 12) & 0x1F,
        0x04,
        "FPRF of last arithmetic result (+normal)"
    );
}

#[test]
fn paired_singles() {
    let mut m = machine(|a| {
        a.li32(3, 0x8000);
        a.psq_l(1, 3, 0, false, 0); // float pair
        a.psq_l(2, 3, 8, false, 1); // s16 pair, scale 1 -> /2
        a.ps_add(3, 1, 2)
            .ps_mul(4, 1, 2)
            .ps_madd(5, 1, 2, 2)
            .ps_sum0(6, 1, 2, 1);
        a.ps_merge(1, 7, 1, 2).ps_neg(8, 1).ps_muls0(9, 1, 2);
        a.psq_st(3, 3, 16, false, 0);
        a.psq_st(2, 3, 24, true, 1); // store ps0 only, s16 scale 1 -> *2
    });
    m.cpu.gqr[1] = (7 << 16) | (1 << 24) | 7 | (1 << 8);
    m.ram.write_u32(0x8000, 1.5f32.to_bits()).unwrap();
    m.ram.write_u32(0x8004, (-2.0f32).to_bits()).unwrap();
    m.ram.write_u16(0x8008, 10).unwrap();
    m.ram.write_u16(0x800A, (-4i16) as u16).unwrap();
    m.run();
    let f = &m.cpu.fpr;
    assert_eq!(f[1], [1.5, -2.0]);
    assert_eq!(f[2], [5.0, -2.0]);
    assert_eq!(f[3], [6.5, -4.0]);
    assert_eq!(f[4], [7.5, 4.0]);
    assert_eq!(f[5], [12.5, 2.0]);
    assert_eq!(f[6], [1.5 + -2.0, -2.0]);
    assert_eq!(f[7], [1.5, -2.0]);
    assert_eq!(f[8], [-1.5, 2.0]);
    assert_eq!(f[9], [7.5, -10.0]);
    assert_eq!(m.ram.read_u32(0x8010).unwrap(), 6.5f32.to_bits());
    assert_eq!(m.ram.read_u32(0x8014).unwrap(), (-4.0f32).to_bits());
    assert_eq!(m.ram.read_u16(0x8018).unwrap(), 10);
}

#[test]
fn paired_single_needs_hid2_pse() {
    let mut m = machine(|a| {
        a.ps_add(1, 2, 3);
    });
    m.cpu.hid2 = 0;
    assert_eq!(
        m.step().unwrap(),
        Step::Exception(Exception::Program {
            reason: exception::PROGRAM_ILLEGAL
        })
    );
}

#[test]
fn nonzero_rounding_mode_is_reported() {
    let mut m = machine(|a| {
        a.fadd(1, 2, 3);
    });
    m.cpu.fpscr = 1;
    assert!(matches!(m.step(), Err(ExecError::Unimplemented { .. })));
}

#[test]
fn divw_helper_semantics() {
    assert_eq!(divw(7, 2), 3);
    assert_eq!(divw(-7i32 as u32, 2), -3i32 as u32);
    assert_eq!(divw(5, 0), 0);
    assert_eq!(divw(-5i32 as u32, 0), u32::MAX);
    assert_eq!(divw(0x8000_0000, u32::MAX), u32::MAX);
    assert_eq!(divwu(5, 0), 0);
}
