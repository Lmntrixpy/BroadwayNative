# BroadwayNative

BroadwayNative is a from-scratch Nintendo Wii emulator for Apple platforms
(iOS / iPadOS on Apple Silicon), written primarily in Rust.

It does **not** use Dolphin or any other existing emulator core. Its defining
feature is a **hybrid ahead-of-time (AOT)** execution model:

* Wii PowerPC (Broadway) code is analysed and compiled to native ARM64 **on a
  Mac**, at build time.
* The generated code is linked into the iOS application **before code
  signing**, so it is ordinary signed code at runtime.
* Anything that was not compiled ahead of time (dynamically loaded modules,
  self-modifying code, unanalysable regions, unsupported instructions) runs in
  a PowerPC interpreter.
* **No JIT.** No native code is ever generated at runtime. iOS does not allow
  this for normally signed apps, and BroadwayNative's design does not depend
  on it.

> **Project status: early development (M0 to M5 done, M6 partial).** There is a working,
> tested PowerPC → IR → AArch64 pipeline that runs natively on Apple Silicon
> and is checked against the interpreter, a multi-game AOT build pipeline,
> and the first Wii hardware blocks. There is no IOS, no NAND, no video/
> audio output, no DSP core and no iOS app yet, so nothing here can run Wii
> software yet. See [`docs/ROADMAP.md`](docs/ROADMAP.md).

## What works today

| Component | Status |
|-----------|--------|
| PowerPC 750CL decoder (incl. paired singles, quantized load/store) + disassembler | implemented, tested |
| PowerPC interpreter: integer, branch, load/store, CR, SPR, system, BAT MMU, exceptions | implemented, tested |
| PowerPC interpreter: floating point / paired singles | implemented except the gaps listed in `docs/PPC.md` |
| SSA IR with phi nodes, builder, verifier, dominators, reference evaluator | implemented, tested |
| Optimizer: SSA construction, constant folding, CSE, DCE, CFG simplification | implemented, tested |
| PPC → IR lifter (integer/branch/memory subset; the rest falls back to the interpreter) | implemented, tested |
| AArch64 back end (Apple toolchain, linear-scan register allocation) | implemented, tested |
| AOT runtime + dispatcher (native ↔ interpreter switching, code validation) | implemented, tested |
| Native AOT vs. interpreter differential tests on Apple Silicon | passing |
| DOL, REL (with relocation) and ELF loaders | implemented, tested |
| Wii discs: ISO, WBFS, partition decryption (your own common key), FST, DOL/REL extraction | implemented, tested with synthetic discs |
| WAC artifact container | implemented, tested |
| `bn build`: multi-game AOT build with deduplication and caching → static library + entry table | implemented, tested |
| `bn` CLI | `disasm`, `inspect`, `compile-ppc`, `compile-dol`, `compile-game`, `build`, `make-demo-disc`, `test` work; `compile-system`/`package`/`sign` and IPA creation report "not implemented" |
| Wii memory map, scheduler/time base, Hollywood interrupts + IPC + timer, machine composition | implemented, tested |
| Starlet ARM926EJ-S interpreter (ARM + Thumb) | implemented, tested (no MMU) |
| GX command-stream decoding | implemented, tested (no rendering) |
| DSP interface (mailboxes, control) | implemented; **DSP core not implemented** |
| VI, PE, MI, DI, SI, EXI, AI, IOS, NAND, System Menu, iOS app | **not implemented** |

## Repository layout

```text
crates/          Rust library crates (one responsibility each, prefix `bn-`)
tools/bn-build   The `bn` command-line tool
tools/bn-inspect Inspection helpers (disassembly, IR dumps, DOL info)
tests/aot        Native AOT ↔ interpreter differential tests
app/             Future SwiftUI/Metal iOS application (M9)
docs/            Architecture and design documentation
config/          Example build configuration (wiinative.example.toml)
```

## Quick start (macOS, Apple Silicon)

```bash
cargo test --workspace                                  # all tests, incl. native AOT
cargo run -p bn-build -- help                           # the `bn` CLI
cargo run -p bn-build -- disasm prog.bin --base 0x80003000
cargo run -p bn-build -- compile-ppc prog.bin --base 0x80003000 -o prog.s --emit-ir
cargo run -p bn-build -- compile-dol game.dol -o game.s # your own legally obtained DOL
cargo run -p bn-build -- build --config wiinative.toml --artifacts-only
```

See [`docs/BUILD.md`](docs/BUILD.md) for details.

## Legal

BroadwayNative ships **no** Nintendo software: no System Menu, IOS, firmware,
keys or games. Users must supply their own legally obtained data. Do not
commit such files to this repository (`.gitignore` blocks common formats).
All test programs are written from scratch in Rust (`bn-test-framework`).

## License

BroadwayNative is licensed under the **GNU General Public License v3.0**
(`GPL-3.0-only`), see [`LICENSE`](LICENSE).

Third-party dependencies must use licences compatible with GPL-3.0 (e.g. MIT,
Apache-2.0, BSD, ISC, Zlib, LGPL/GPL-3.0); see the dependency policy in
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).

## Documentation

* [Architecture](docs/ARCHITECTURE.md)
* [Roadmap and status](docs/ROADMAP.md)
* [Build instructions](docs/BUILD.md)
* [PowerPC emulation](docs/PPC.md)
* [AOT compilation](docs/AOT.md)
* [Hardware](docs/HARDWARE.md)
* [NAND](docs/NAND.md)
* [Wii IOS](docs/IOS.md)
