use bn_ppc_ir::eval::{self, Env};
use bn_ppc_ir::*;
use std::collections::HashMap;

#[derive(Default)]
struct TestEnv {
    regs: HashMap<GuestReg, u64>,
    mem: HashMap<u32, u8>,
}

impl Env for TestEnv {
    fn get(&mut self, r: GuestReg) -> u64 {
        *self.regs.get(&r).unwrap_or(&0)
    }
    fn set(&mut self, r: GuestReg, v: u64) {
        self.regs.insert(r, v);
    }
    fn load(&mut self, size: MemSize, addr: u32) -> Option<u32> {
        if addr >= 0x1000 {
            return None;
        }
        let mut v = 0;
        for k in 0..size.bytes() {
            v = (v << 8) | *self.mem.get(&(addr + k)).unwrap_or(&0) as u32;
        }
        Some(v)
    }
    fn store(&mut self, size: MemSize, addr: u32, value: u32) -> bool {
        if addr >= 0x1000 {
            return false;
        }
        for k in 0..size.bytes() {
            self.mem
                .insert(addr + k, (value >> (8 * (size.bytes() - 1 - k))) as u8);
        }
        true
    }
}

/// sum = 0; for i in (1..=n).rev() { sum += i } ; r3 = sum
fn loop_function() -> Function {
    let mut f = Function::new("sum", 0x100);
    let entry = f.entry;
    let mut b = Builder::new(&mut f, entry);
    let header = b.new_block(Some(0x104));
    let body = b.new_block(None);
    let exit = b.new_block(None);
    let n = b.get(GuestReg::Gpr(3));
    let zero = b.iconst(0);
    b.jump(header);
    b.switch_to(header);
    let i = b.func.add_phi(header, Type::I32);
    let sum = b.func.add_phi(header, Type::I32);
    let done = b.icmp(Cond::Eq, i, zero);
    b.branch(done, exit, body);
    b.switch_to(body);
    let sum2 = b.add(sum, i);
    let one = b.iconst(1);
    let i2 = b.binary(BinOp::Sub, i, one);
    b.jump(header);
    b.switch_to(exit);
    b.set(GuestReg::Gpr(3), sum);
    b.exit_const(0x200, ExitReason::Branch);
    f.inst_mut(i).kind = InstKind::Phi(vec![(entry, n), (body, i2)]);
    f.inst_mut(sum).kind = InstKind::Phi(vec![(entry, zero), (body, sum2)]);
    f
}

#[test]
fn verify_and_evaluate_loop() {
    let f = loop_function();
    verify(&f).unwrap();
    let mut env = TestEnv::default();
    env.regs.insert(GuestReg::Gpr(3), 10);
    let out = eval::run(&f, &mut env, 1000).unwrap();
    assert_eq!(
        out,
        eval::Outcome {
            pc: 0x200,
            reason: ExitReason::Branch
        }
    );
    assert_eq!(env.regs[&GuestReg::Gpr(3)], 55);
    let text = f.to_string();
    assert!(text.contains("phi"), "{text}");
}

#[test]
fn dominators_and_rpo() {
    let f = loop_function();
    let cfg = Cfg::compute(&f);
    assert_eq!(cfg.rpo[0], f.entry);
    let dom = DomTree::compute(&f, &cfg);
    let (header, body, exit) = (Block(1), Block(2), Block(3));
    assert_eq!(dom.idom(header), Some(f.entry));
    assert_eq!(dom.idom(body), Some(header));
    assert_eq!(dom.idom(exit), Some(header));
    assert!(dom.dominates(header, body));
    assert!(!dom.dominates(body, exit));
    assert_eq!(cfg.preds(header).len(), 2);
}

#[test]
fn verifier_rejects_bad_ir() {
    // Missing terminator.
    let f = Function::new("t", 0);
    assert!(verify(&f).is_err());

    // Use that does not dominate.
    let mut f = Function::new("t", 0);
    let entry = f.entry;
    let mut b = Builder::new(&mut f, entry);
    let left = b.new_block(None);
    let right = b.new_block(None);
    let c = b.iconst(1);
    b.branch(c, left, right);
    b.switch_to(left);
    let x = b.iconst(5);
    b.exit(x, ExitReason::Branch);
    b.switch_to(right);
    b.exit(x, ExitReason::Branch);
    let e = verify(&f).unwrap_err();
    assert!(e.message.contains("does not dominate"), "{e}");

    // Phi with wrong incoming count.
    let mut f = loop_function();
    let InstKind::Phi(inc) = &mut f.inst_mut(Value(2)).kind else {
        panic!()
    };
    inc.pop();
    assert!(verify(&f).is_err());

    // Memory instruction without checkfault.
    let mut f = Function::new("t", 0);
    let entry = f.entry;
    let mut b = Builder::new(&mut f, entry);
    let a = b.iconst(0);
    let v = b.load(MemSize::U32, a);
    b.exit(v, ExitReason::Branch);
    assert!(verify(&f).unwrap_err().message.contains("checkfault"));
}

#[test]
fn memory_and_faults() {
    let mut f = Function::new("mem", 0);
    let entry = f.entry;
    let mut b = Builder::new(&mut f, entry);
    let ok = b.new_block(None);
    let ok2 = b.new_block(None);
    let bad = b.new_block(None);
    let addr = b.get(GuestReg::Gpr(4));
    let val = b.iconst(0xAABB_CCDD);
    b.store(MemSize::U32, addr, val);
    b.check_fault(ok, bad);
    b.switch_to(ok);
    let two = b.iconst(2);
    let a2 = b.add(addr, two);
    let h = b.load(MemSize::U16, a2);
    b.check_fault(ok2, bad);
    b.switch_to(ok2);
    b.set(GuestReg::Gpr(5), h);
    b.exit_const(1, ExitReason::Branch);
    b.switch_to(bad);
    b.exit_const(0, ExitReason::Fault);
    verify(&f).unwrap();

    let mut env = TestEnv::default();
    env.regs.insert(GuestReg::Gpr(4), 0x10);
    assert_eq!(
        eval::run(&f, &mut env, 10).unwrap().reason,
        ExitReason::Branch
    );
    assert_eq!(env.regs[&GuestReg::Gpr(5)], 0xCCDD);

    env.regs.insert(GuestReg::Gpr(4), 0x2000);
    assert_eq!(
        eval::run(&f, &mut env, 10).unwrap().reason,
        ExitReason::Fault
    );
}

#[test]
fn total_operation_semantics() {
    use bn_ppc_ir::eval::binop;
    assert_eq!(binop(BinOp::Shl, 1, 32), 0);
    assert_eq!(binop(BinOp::LShr, 0x8000_0000, 31), 1);
    assert_eq!(binop(BinOp::AShr, 0x8000_0000, 40), 0xFFFF_FFFF);
    assert_eq!(binop(BinOp::Rotl, 0x8000_0001, 33), 3);
    assert_eq!(binop(BinOp::DivS, 0x8000_0000, 0xFFFF_FFFF), 0xFFFF_FFFF);
    assert_eq!(binop(BinOp::DivS, 5, 0), 0);
    assert_eq!(binop(BinOp::DivU, 5, 0), 0);
    assert_eq!(binop(BinOp::MulHiS, 0xFFFF_FFFF, 0xFFFF_FFFF), 0);
    assert_eq!(binop(BinOp::MulHiU, 0xFFFF_FFFF, 0xFFFF_FFFF), 0xFFFF_FFFE);
}
