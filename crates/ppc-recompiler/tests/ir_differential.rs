//! Differential test of the compiler front and middle end: for every test
//! program and many random initial states, executing the *optimized IR*
//! (through the real dispatcher, with an IR-evaluating back end) must give
//! exactly the same final machine state as the interpreter.

use bn_aot_dispatcher::Dispatcher;
use bn_ppc_analysis::CodeImage;
use bn_ppc_interpreter::Interpreter;
use bn_ppc_optimizer::Level;
use bn_ppc_recompiler::{compile_program, Options};
use bn_test_framework::{
    compare, programs, random_state, run_dispatch, run_reference, IrBackend, IrRegion, Outcome,
};

fn backend_for(p: &programs::Program, level: Level) -> IrBackend {
    let code = CodeImage::new(p.base, p.words.clone());
    let opts = Options {
        level,
        ..Options::default()
    };
    let module = compile_program(&code, &[p.entry], &opts, 64);
    assert!(
        !module.regions.is_empty(),
        "{}: nothing compiled: {:?}",
        p.name,
        module.skipped
    );
    IrBackend::new(
        module
            .regions
            .into_iter()
            .map(|r| IrRegion {
                entry: r.entry,
                func: r.ir,
                code_ranges: r.code_ranges,
                code_hash: r.code_hash,
            })
            .collect(),
    )
}

fn check(level: Level, budget: i32, seeds: u64) {
    for p in programs::all() {
        let backend = backend_for(&p, level);
        for seed in 0..seeds {
            let mut reference = random_state(&p, seed);
            let mut test = reference.clone();
            let r = run_reference(&mut reference, 100_000);
            let mut d = Dispatcher::new(backend.clone(), Interpreter::default());
            d.budget = budget;
            let t = run_dispatch(&mut d, &mut test, 100_000);
            assert_eq!(r, t, "{} seed {seed}: outcome differs", p.name);
            if p.expect_error {
                assert!(
                    matches!(r, Outcome::Error(_)),
                    "{}: expected an error, got {r:?}",
                    p.name
                );
            } else {
                assert_eq!(r, Outcome::Finished, "{} seed {seed}", p.name);
            }
            let diff = compare(&reference, &test);
            assert!(
                diff.is_empty(),
                "{} seed {seed} (level {level:?}): {diff:#?}",
                p.name
            );
            assert!(
                d.stats.native_calls > 0,
                "{}: no compiled code was executed",
                p.name
            );
        }
    }
}

#[test]
fn optimized_ir_matches_interpreter() {
    check(Level::O2, 10_000, 40);
}

#[test]
fn o1_ir_matches_interpreter() {
    check(Level::O1, 10_000, 10);
}

#[test]
fn unoptimized_ir_matches_interpreter() {
    check(Level::O0, 10_000, 10);
}

#[test]
fn tiny_budget_still_matches() {
    check(Level::O2, 1, 10);
}

#[test]
fn optimizer_shrinks_code() {
    let p = programs::arith();
    let code = CodeImage::new(p.base, p.words.clone());
    let m = compile_program(&code, &[p.entry], &Options::default(), 8);
    let r = &m.regions[0];
    assert!(
        r.ir_after < r.ir_before,
        "before {} after {}",
        r.ir_before,
        r.ir_after
    );
    let text = r.ir.to_string();
    // After SSA construction guest registers are read only in the entry block.
    assert!(
        !text.contains("get r3") || text.matches("get r3").count() == 1,
        "{text}"
    );
}

#[test]
fn modified_code_is_not_executed_natively() {
    let p = programs::arith();
    let backend = backend_for(&p, Level::O2);
    let mut m = random_state(&p, 1);
    // Patch the first instruction (add -> subf): fingerprint no longer matches.
    m.ram.load_words(p.base, &[0x7D43_2050]).unwrap();
    let mut reference = m.clone();
    run_reference(&mut reference, 10_000);
    let mut d = Dispatcher::new(backend, Interpreter::default());
    run_dispatch(&mut d, &mut m, 10_000);
    assert!(compare(&reference, &m).is_empty());
    assert_eq!(d.stats.native_calls, 0);
    assert_eq!(d.stats.rejected_regions, 1);
}
