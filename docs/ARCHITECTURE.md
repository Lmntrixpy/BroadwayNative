# BroadwayNative Architecture

This document describes the overall structure of BroadwayNative and the
reasoning behind it. Component-specific details live in `PPC.md`, `AOT.md`,
`HARDWARE.md`, `NAND.md` and `IOS.md`.

## 1. Guiding constraints

1. **No JIT, no runtime code generation.** iOS refuses to execute pages that
   were written at runtime unless the app has the dynamic-codesigning
   entitlement, which is not available to normal apps. All native guest code
   is therefore produced **on a Mac at build time**, assembled and linked with
   Apple's toolchain, and signed together with the app.
2. **Interpreter as the safety net.** Everything that has no AOT code runs in
   the PowerPC interpreter. The interpreter is the *reference semantics*:
   AOT code must be observably identical to it, and this is checked by
   differential tests.
3. **Rust core, thin Swift shell.** Emulation logic lives in Rust crates. The
   SwiftUI application only does platform integration (UI, Metal, audio,
   input, files) through a C ABI.
4. **No silent failure.** Unknown or unimplemented instructions, SPRs,
   hardware registers and IOS calls produce traceable errors. They are never
   treated as no-ops.

## 2. The two CPUs

| CPU | Architecture | Role | Execution in BroadwayNative |
|-----|--------------|------|-----------------------------|
| Broadway | IBM PowerPC 750CL (32-bit, big-endian, paired singles) | runs games and the System Menu | AOT-compiled ARM64 + PowerPC interpreter |
| Starlet | ARM926EJ-S (ARMv5TEJ) | runs IOS (Wii's security/I-O OS) | separate ARM interpreter (M6) |

The two are completely separate code paths. Starlet code is never fed through
the PowerPC pipeline.

## 3. Crate map

Crate directory names follow the project brief; Rust package names carry the
`bn-` prefix (`crates/ppc-decoder` → `bn-ppc-decoder`).

### Foundation
* `bn-common`: shared error/result types, small utilities (no deps).
* `bn-memory`: the physical `Bus` trait used by every CPU, plus a flat RAM
  implementation for tests. The Wii memory map (MEM1/MEM2/MMIO) is in
  `bn-wii-memory` (M6).

### Broadway (PowerPC)
* `bn-ppc-registers`: `#[repr(C)]` architectural state (`CpuState`), SPR
  numbers, MSR/XER/CR bit definitions. The layout is a stable ABI because
  AOT code accesses it directly by offset.
* `bn-ppc-decoder`: 32-bit word → `Opcode` + field accessors, plus a
  disassembler. Pure, table-free, exhaustive over the 750CL ISA.
* `bn-ppc-asm`: a small PowerPC *encoder* used to write test programs in
  Rust (we cannot ship Nintendo code as test data).
* `bn-ppc-interpreter`: the reference interpreter, including MMU (BAT)
  translation and exception delivery.
* `bn-ppc-ir`: target-independent SSA IR (blocks, phis, CFG, dominators,
  builder, verifier, printer).
* `bn-ppc-analysis`: discovers code regions and basic blocks in guest code.
* `bn-ppc-recompiler`: lifts PowerPC instructions to IR (the "front end")
  and drives the whole AOT pipeline (`compile_region`, `compile_program`).
* `bn-ppc-optimizer`: IR passes (SSA construction, const folding, CSE, DCE,
  CFG simplification, redundant write-back removal).

### AOT back end and runtime
* `bn-aarch64-codegen`: IR → AArch64 assembly (Apple syntax), with linear
  scan register allocation and the AOT calling convention.
* `bn-macho-writer`: reserved. We currently use Apple's assembler (`xcrun
  clang -c`) to produce Mach-O objects instead of writing them ourselves.
* `bn-aot-runtime`: the C-ABI helper functions generated code calls (memory
  access), and the runtime environment passed to native code.
* `bn-aot-dispatcher`: maps guest PCs to native entry points and switches
  between native code and the interpreter.

### Wii hardware (M6, partial; see `HARDWARE.md`)
* `bn-wii-memory`: MEM1/MEM2, MMIO routing (`Mmio` trait), DMA primitive.
* `bn-scheduler`: cycle event queue, time base, decrementer.
* `bn-hollywood`: PI interrupt controller, Hollywood IRQs, IPC, timer; owns
  the GX command processor and the DSP interface.
* `bn-wii-gpu`: GX command decoding into an abstract command list.
* `bn-wii-dsp`: DSP interface (the DSP core is not implemented).
* `bn-starlet`: ARM926EJ-S interpreter.
* `bn-machine`: composes Broadway, bus, Hollywood, scheduler.
* Planned: `bn-wii-input`, `bn-core`.

### System software and content
* `bn-loaders`: DOL, REL (parse + relocate) and ELF executables.
* `bn-disc`: ISO/WBFS images, partitions, decryption with the user's key,
  FST, extraction of the main DOL and RELs.
* `bn-aot-container`: the WAC build artifact format.
* Planned (M7+): `bn-nand`, `bn-ios-emulation`, `bn-ios-services`,
  `bn-channels`.

> Naming note: in this project **"IOS" means the Wii's Starlet operating
> system**, not Apple's iOS. Crates for Apple platform integration would be
> named `app-*`/`platform-*`.

### Build tooling
* `tools/bn-build`: the `bn` CLI.
* `tools/bn-inspect`: inspection helpers shared by the CLI.
* `bn-build-manager`: `wiinative.toml` and the multi-game build pipeline
  (implemented up to the static library + entry table).
* `bn-package-manager`: IPA packaging and signing (M10, not implemented).
* `bn-test-framework`: shared test programs, deterministic RNG, state
  comparison and an IR-evaluating dispatcher back end for differential
  testing.
* `tests/aot` (`bn-aot-tests`): native AOT ↔ interpreter differential tests;
  its `build.rs` is a miniature of the eventual `bn build` flow.

## 4. Hybrid AOT execution

```text
   Mac (build time)                                  iPhone/iPad (runtime)
 ┌──────────────────────────────────────┐        ┌────────────────────────────┐
 │ DOL/REL/disc → analysis → PPC→IR     │        │  Dispatcher                │
 │ → optimizer → AArch64 asm            │        │   pc in AOT table? ──yes──▶│ native fn
 │ → xcrun clang -c → .o → static lib   │ ─────▶ │        │no                 │
 │ → linked into app → codesign → IPA   │        │        ▼                   │
 └──────────────────────────────────────┘        │   PowerPC interpreter      │
                                                 └────────────────────────────┘
```

A native region is an `extern "C" fn(*mut CpuState, *mut AotEnv) -> u32`.
It returns an *exit reason* (branch, fallback, fault, budget) and leaves the
next guest PC in `CpuState::pc`. Details: `AOT.md`.

## 5. Memory and endianness

The guest is big-endian; the host is little-endian. All guest memory accesses
go through the `Bus` trait (physical addresses) after MMU translation. AOT
code currently calls runtime helpers for every access; an inline fast path for
plain RAM is a planned optimisation.

## 6. Swift ⇄ Rust boundary (M9)

A single C ABI (`bn_emu_*` functions, opaque handle) will be exposed from a
Rust static library. Swift owns the UI, Metal drawable, audio engine and
controller objects and only exchanges plain data (frames, PCM buffers, input
snapshots, status codes) with the core.

## 7. Technical decisions log

| # | Decision | Rationale |
|---|----------|-----------|
| D1 | AOT output is assembly text assembled by Apple's `clang`/`as` | Uses Apple's supported toolchain; easy to inspect and debug; avoids a custom Mach-O writer at this stage. |
| D2 | Interpreter is the semantic reference | Single source of truth; AOT correctness is checked differentially. |
| D3 | Memory faults in AOT code exit to the dispatcher, which re-executes the faulting instruction in the interpreter | Exception delivery (SRR0/SRR1/DAR/DSISR) is implemented once, in the interpreter; AOT code only has to flush state precisely. |
| D4 | Guest registers live in `CpuState` and are promoted to SSA values inside a region; they are written back at every region exit | Gives the optimizer and register allocator full freedom inside a region with precise state at exits. |
| D5 | Unsupported instructions end an AOT block with a "fallback" exit | Keeps the lifter small and correct; coverage grows incrementally. |
| D6 | Few, well-known dependencies; only GPL-3.0-compatible licences | See the dependency policy below. |
| D8 | Project licence: GPL-3.0-only | Owner decision (2026-11-29). |

## 8. Dependency policy

* BroadwayNative is `GPL-3.0-only`. Every dependency (including transitive
  ones) must be compatible with it: MIT, Apache-2.0, BSD-2/3-Clause, ISC,
  Zlib, Unicode-3.0, MPL-2.0, LGPL-2.1+/3.0, GPL-3.0 are acceptable.
  GPL-2.0-only, proprietary, "non-commercial" or unlicensed code is not.
* Prefer small, widely used crates; avoid dependencies for trivial code.
* Record each new dependency and its licence in the table below when adding it.

| Crate | Used by | Licence |
|-------|---------|---------|
| `serde`, `serde_core`, `serde_derive` | bn-build-manager (config) | MIT OR Apache-2.0 |
| `toml` (+ `toml_parser`, `toml_datetime`, `toml_writer`, `serde_spanned`, `winnow`, `indexmap`, `hashbrown`, `equivalent`) | bn-build-manager (config) | MIT OR Apache-2.0 / MIT |
| `aes` (+ `cipher`, `inout`, `crypto-common`, `hybrid-array`, `typenum`, `cpufeatures`, `cpubits`, `libc`, `cfg-if`) | bn-disc (partition decryption) | MIT OR Apache-2.0 |
| `sha2` (+ `digest`, `block-buffer`, `const-oid`) | bn-aot-container, bn-build-manager | MIT OR Apache-2.0 |
| `proc-macro2`, `quote`, `syn`, `unicode-ident` | serde_derive (build time) | MIT OR Apache-2.0 (+ Unicode-3.0) |

`cargo metadata` is the source of truth; re-check licences when updating.
| D7 | Backward branches inside a region decrement a downcount and can exit | Guarantees that native loops return to the dispatcher so interrupts and scheduling can run. |
