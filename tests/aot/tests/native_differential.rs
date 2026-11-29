//! The first concrete milestone of BroadwayNative's AOT design:
//! PowerPC test programs → decode → IR → optimize → AArch64 → executed
//! natively on Apple Silicon → compared against the PowerPC interpreter.

use bn_aot_dispatcher::{Dispatcher, NativeBackend};
use bn_aot_tests::{table, GENERATED_ASM, NATIVE_AVAILABLE, REPORT};
use bn_ppc_interpreter::Interpreter;
use bn_test_framework::{compare, programs, random_state, run_dispatch, run_reference, Outcome};

fn skip() -> bool {
    if !NATIVE_AVAILABLE {
        eprintln!("SKIPPED: native AOT execution requires aarch64-apple-darwin");
    }
    !NATIVE_AVAILABLE
}

fn check_all(budget: i32, seeds: u64) {
    for p in programs::all() {
        let entries = table(p.name);
        assert!(!entries.is_empty(), "{}: no native entries linked", p.name);
        for seed in 0..seeds {
            let mut reference = random_state(&p, seed);
            let mut native = reference.clone();
            let r = run_reference(&mut reference, 100_000);
            let mut d = Dispatcher::new(NativeBackend::new(entries), Interpreter::default());
            d.budget = budget;
            let n = run_dispatch(&mut d, &mut native, 100_000);
            assert_eq!(r, n, "{} seed {seed}: outcome differs", p.name);
            if p.expect_error {
                assert!(
                    matches!(r, Outcome::Error(_)),
                    "{}: expected an error",
                    p.name
                );
            } else {
                assert_eq!(r, Outcome::Finished, "{} seed {seed}", p.name);
            }
            let diff = compare(&reference, &native);
            assert!(
                diff.is_empty(),
                "{} seed {seed}: native and interpreter differ: {diff:#?}",
                p.name
            );
            assert!(
                d.stats.native_calls > 0,
                "{}: native code was never executed",
                p.name
            );
            assert_eq!(
                d.stats.rejected_regions, 0,
                "{}: a region failed its code check",
                p.name
            );
        }
    }
}

#[test]
fn native_code_matches_interpreter() {
    if skip() {
        return;
    }
    eprintln!("{REPORT}");
    check_all(10_000, 200);
}

#[test]
fn native_code_matches_interpreter_with_tiny_budget() {
    if skip() {
        return;
    }
    check_all(1, 20);
}

#[test]
fn fallback_and_fault_paths_are_used() {
    if skip() {
        return;
    }
    let p = programs::fallback();
    let mut m = random_state(&p, 7);
    let mut d = Dispatcher::new(NativeBackend::new(table(p.name)), Interpreter::default());
    assert_eq!(run_dispatch(&mut d, &mut m, 10_000), Outcome::Finished);
    assert!(d.stats.fallbacks >= 4, "{:?}", d.stats);

    let p = programs::fault();
    let mut m = random_state(&p, 7);
    let mut d = Dispatcher::new(NativeBackend::new(table(p.name)), Interpreter::default());
    assert!(matches!(
        run_dispatch(&mut d, &mut m, 10_000),
        Outcome::Error(_)
    ));
    assert_eq!(d.stats.faults, 1, "{:?}", d.stats);

    let p = programs::long_loop();
    let mut m = random_state(&p, 7);
    let mut d = Dispatcher::new(NativeBackend::new(table(p.name)), Interpreter::default());
    d.budget = 100;
    assert_eq!(run_dispatch(&mut d, &mut m, 100_000), Outcome::Finished);
    assert!(d.stats.budget_exits > 5, "{:?}", d.stats);
}

#[test]
fn generated_code_is_aarch64_assembly() {
    assert!(GENERATED_ASM.contains(".globl _bn_aot_arith_00003000"));
    assert!(GENERATED_ASM.contains("bl _bn_rt_read_u32"));
    assert!(!GENERATED_ASM.contains("<no terminator>"));
}
