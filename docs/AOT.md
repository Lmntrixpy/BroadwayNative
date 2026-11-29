# Ahead-of-Time Compilation

## Pipeline

```text
guest code ──▶ bn-ppc-analysis ──▶ bn-ppc-recompiler::lift ──▶ bn-ppc-optimizer
 (DOL/raw)      region discovery      PowerPC → IR                SSA, fold, CSE, DCE, CFG
                                                                       │
            native entry table ◀── xcrun clang -c / ar ◀── bn-aarch64-codegen
```

`bn-ppc-recompiler::compile_program` drives everything for a set of entry
points and follows direct call targets, return points, loop headers and the
instructions after unsupported instructions, so native execution resumes
quickly after every exit.

## Regions

A region is the set of guest basic blocks reachable from an entry through
direct, non-linking branches. It ends at calls, indirect branches,
unsupported instructions, unreadable memory or a size limit. Each region
becomes one native function.

## IR (`bn-ppc-ir`)

SSA with phi nodes; typed values (`I32`, `F64`); guest registers via
`GetReg`/`SetReg`; fallible memory ops that must be followed by `CheckFault`;
`Exit { pc, reason }` terminators. The reference evaluator (`eval`) defines
the semantics; constant folding reuses it. All integer operations are total
(e.g. shifts ≥ 32, division by zero) and documented on `BinOp`.

## Optimizer (`bn-ppc-optimizer`)

1. CFG cleanup.
2. SSA construction (Braun et al.): guest registers become SSA values;
   registers are loaded once in the entry block and written back only at
   region exits (each exit writes back every register the region may have
   modified, so the guest state is precise at every exit; unchanged values
   are not written).
3. Constant folding / algebraic simplification / reassociation / branch
   folding, dominator-scoped CSE, DCE, block merging, trivial phi removal,
   iterated to a fixed point (O2).

The verifier runs after every pass when `Options::verify` is set (default).

## AArch64 back end (`bn-aarch64-codegen`)

* Emits Apple-syntax assembly; Apple's `clang`/`as` assembles it. Generated
  code is therefore ordinary Mach-O code, linked and **signed with the app**.
* Calling convention: `uint32_t f(CpuState *cpu, void *env)`; `x19`/`x20`
  hold the pointers, SSA values live in callee-saved `x21`–`x28` or stack
  slots (linear scan over a conservative interval per value), constants are
  rematerialized, phi copies are sequentialized (cycles via `w15`).
* Memory accesses call `bn_rt_read_*`/`bn_rt_write_*` (`bn-aot-runtime`),
  which translate through the BATs and access the bus. Bit 63 of the result
  is a fault flag.
* Integer semantics that differ between PowerPC and AArch64 are handled
  explicitly (`divw` corner cases, shift amounts ≥ 32, rotates).
* Floating-point IR is not supported by the back end yet (the lifter never
  emits it; FP instructions run in the interpreter).

## Exits and the dispatcher

| Exit reason | Meaning | Dispatcher action |
|-------------|---------|-------------------|
| `Branch` (0) | normal control transfer | continue at `cpu.pc` |
| `Fallback` (1) | unsupported instruction at `pc` | interpret one instruction |
| `Fault` (2) | memory access at `pc` faulted | interpret it (raises the precise exception or error) |
| `Budget` (3) | loop back-edge exhausted `downcount` | continue (scheduler hook point) |

Before a region runs for the first time, the dispatcher checks that the
guest code currently in memory has the fingerprint (`bn_common::code_fingerprint`)
recorded at compile time; otherwise the region is never used and the code is
interpreted. `icbi` clears all checks.

## Testing

* `crates/ppc-recompiler/tests/ir_differential.rs`: runs the optimized IR
  (via an IR-evaluating dispatcher back end) against the interpreter for all
  test programs, many random states, all optimization levels and a budget of
  1.
* `tests/aot`: the same comparison with **native** code on Apple Silicon:
  `build.rs` compiles the programs at build time, assembles them with
  `xcrun clang`, links the archive, and the tests compare final registers
  and memory against the interpreter.
* Both suites were checked to fail on deliberately injected lifter and
  back-end bugs.

## Supported instructions in AOT code

Integer arithmetic (no `o` forms yet), logical, rotate/shift, compares, CR
logic, `mfcr`/`mtcrf`, `mfspr`/`mtspr` for XER/LR/CTR, all integer
loads/stores incl. update, indexed and byte-reversed forms, all branch forms,
barriers and cache hints without visible effect. Everything else falls back
to the interpreter.

## Known limitations / next steps

* No inline fast path for RAM accesses (every access is a helper call).
* No known-bits analysis yet (CR field insert/extract chains are not
  simplified), no cross-region linking (every region exit goes through the
  dispatcher).
* AOT table is keyed by effective address and assumes stable instruction
  address translation (validated by fingerprints, not by mapping).
* Not yet: FP/paired-single lifting, OE forms, `lmw`/`stmw`, the WAC artifact
  container (M5), REL relocation-aware compilation (M5).

## Why not JIT

iOS does not allow writable+executable memory for normally signed apps, and
BroadwayNative must not depend on JIT entitlements. All native code exists at
build time on the Mac and goes through Apple's normal signing process. Code
that was not compiled (unknown games, dynamically loaded or modified code)
always has the interpreter as a correct, if slower, path.
