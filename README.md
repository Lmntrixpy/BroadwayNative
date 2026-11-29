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
  this for App Store / normally signed apps, and BroadwayNative's design does
  not depend on it.

> **Project status: M0 (repository and architecture).** No emulation
> functionality exists yet. See [`docs/ROADMAP.md`](docs/ROADMAP.md).

## Repository layout

```text
crates/        Rust library crates (one responsibility each, prefix `bn-`)
tools/bn-build The `bn` command-line tool
tools/bn-inspect Inspection helpers (disassembly, IR dumps, DOL info)
tests/aot      Native AOT ↔ interpreter differential tests
app/           Future SwiftUI/Metal iOS application (M9)
docs/          Architecture and design documentation
config/        Example build configuration (wiinative.example.toml)
```

## Quick start (macOS, Apple Silicon)

```bash
cargo test --workspace
```

See [`docs/BUILD.md`](docs/BUILD.md).

## Legal

BroadwayNative ships **no** Nintendo software: no System Menu, IOS, firmware,
keys or games. Users must supply their own legally obtained data. Do not
commit such files to this repository (`.gitignore` blocks common formats).

## License

**No license has been chosen yet.** The project owner will decide this; until
then, all rights are reserved by the authors.

## Documentation

* [Architecture](docs/ARCHITECTURE.md)
* [Roadmap and status](docs/ROADMAP.md)
* [Build instructions](docs/BUILD.md)
* [PowerPC emulation](docs/PPC.md)
* [AOT compilation](docs/AOT.md)
* [Hardware](docs/HARDWARE.md)
* [NAND](docs/NAND.md)
* [Wii IOS](docs/IOS.md)
