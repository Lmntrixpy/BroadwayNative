# Integration tests

Current cross-component tests:

* `crates/ppc-recompiler/tests/ir_differential.rs`: lifter + optimizer +
  dispatcher vs. interpreter
* `tests/aot`: full native AOT pipeline vs. interpreter

System-level integration tests (boot flow, IOS, NAND) follow from M6 on.
