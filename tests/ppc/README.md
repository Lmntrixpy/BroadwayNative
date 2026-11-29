# PowerPC tests

Instruction-level tests live next to the code they test:

* `crates/ppc-decoder/src/tests.rs`: decoding, reachability of every opcode
* `crates/ppc-asm/tests/roundtrip.rs`: encoder ↔ decoder round trip
* `crates/ppc-interpreter/src/tests.rs`: instruction semantics, exceptions,
  MMU, FP and paired singles

Reference results against real hardware are not available yet (no hardware
test harness); see the "unverified behaviour" list in `docs/PPC.md`.
