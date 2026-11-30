# Roadmap and Status

Status legend: **done** (implemented and tested) · **partial** (works for a
documented subset) · **planned** (not started; the crate may exist as an
empty placeholder that says so).

## M0: Repository and architecture: **done**
- [x] Cargo workspace, crate layout, `bn-` prefix
- [x] README, ARCHITECTURE, ROADMAP, BUILD and component docs
- [x] CI workflow (GitHub Actions, macOS arm64: fmt, clippy, tests)
- [x] Example configuration `config/wiinative.example.toml`
- [x] Project licence: GPL-3.0-only

## M1: PowerPC fundamentals: **done**
- [x] Register model with fixed AOT ABI layout (`bn-ppc-registers`)
- [x] Decoder for the full 750CL ISA incl. paired singles / quantized ops
- [x] Disassembler
- [x] Test encoder (`bn-ppc-asm`) with encoder↔decoder round-trip test

## M2: PowerPC interpreter: **partial**
- [x] Integer, branch, CR, SPR, system instructions
- [x] Loads/stores incl. string/multiple/reservation, `dcbz`, `icbi`
- [x] BAT translation, DSI/ISI/alignment/program/syscall/FP-unavailable/
      external/decrementer exceptions
- [x] FP arithmetic (round-to-nearest), conversions, compares, FPSCR moves
- [x] Paired singles and quantized load/store
- [x] Differential test framework (`bn-test-framework`)
- [ ] Page-table translation, FPSCR exception bits, non-RN rounding,
      estimate tables (`fres`/`frsqrte`), locked cache, PMCs
      (all reported as `Unimplemented`, see `docs/PPC.md`)
- [ ] Verification against real-hardware test results

## M3: IR and analysis: **done**
- [x] SSA IR with phi nodes, builder, verifier, printer, reference evaluator
- [x] CFG, reverse post-order, dominators
- [x] Region discovery (`bn-ppc-analysis`)
- [x] SSA construction, constant folding, CSE, DCE, CFG simplification
- [ ] Known-bits / CR-field simplification, loop-invariant code motion

## M4: AArch64 backend: **done for the integer subset**
- [x] PPC → IR lifter (integer, branch, CR, load/store); other instructions
      fall back to the interpreter
- [x] AArch64 assembly generator, linear-scan register allocation, Apple
      arm64 ABI, stack spills, phi copy sequentialization
- [x] Assembly + link with Apple's toolchain at build time
- [x] AOT runtime helpers and dispatcher (fallback, fault, budget exits,
      code fingerprint validation)
- [x] **First concrete goal reached:** PowerPC test programs → IR → optimized
      → AArch64 → executed natively on Apple Silicon → identical to the
      interpreter (10 programs × 200 random states, plus tiny-budget runs)
- [ ] FP/paired-single lifting, OE forms, `lmw`/`stmw` in AOT code
- [ ] Inline RAM fast path, direct region-to-region linking

## M5: AOT build system: **done up to the link stage**
- [x] CLI: `disasm`, `inspect` (disc/DOL/ELF/REL), `compile-ppc`,
      `compile-dol`, `compile-game`, `build`, `make-demo-disc`, `test`
- [x] `wiinative.toml` parsing with strict validation
- [x] Disc analysis: ISO, WBFS, partitions, ticket/title-key decryption with
      the user's common key, FST, DOL and REL extraction
- [x] DOL, REL (parse + relocation) and ELF loaders
- [x] WAC artifact container (versioned, integrity-checked, validated)
- [x] Multi-game build: per-module compilation, assembly per Apple target,
      deduplication, persistent artifact cache, interpreter-fallback records
- [x] Link stage: one static library + generated `MODULES` entry table
      (the same generator feeds the native tests)
- [ ] Real-disc verification (so far tested with synthetic images built
      from the documented layout; please test with your own dumps)
- [ ] H0-H3 hash verification, RVZ/WIA support
- [ ] AOT for RELs at predicted load addresses
- [ ] System Menu / NAND titles (`compile-system`, needs M7)
- [ ] App build, signing and IPA packaging (needs M9/M10)

## M6: Wii hardware: **partial**
- [x] MEM1/MEM2 physical map, MMIO routing, checked DMA primitive
- [x] Cycle scheduler, time base and decrementer
- [x] Hollywood: PI interrupt controller, Hollywood IRQs, IPC, timer/alarm,
      GX pipe and DSP interface routing
- [x] Machine composition (Broadway side) with interrupt-driven
      integration tests
- [x] Starlet ARM926EJ-S interpreter (ARM + Thumb, modes, exceptions, CP15)
- [x] GX command-stream decoding (vertex formats, CP/XF/BP state)
- [x] DSP interface (mailboxes, control register)
- [ ] DSP core
- [ ] VI, PE/CP registers, MI, DI, SI, EXI, AI, GPIO, OTP, crypto engines
- [ ] Starlet bus view, Starlet MMU, Starlet in the machine
- [ ] Hardware verification of IPC/IRQ bit assignments

## M7: IOS and NAND: planned
NAND filesystem, IOS IPC, ES/FS/DI/…, title management, WAD.

## M8: System Menu: planned
## M9: iOS application: planned
## M10: Integration, optimisation, packaging and signing: planned
