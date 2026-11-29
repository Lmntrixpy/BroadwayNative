# Building BroadwayNative

## Requirements

* macOS on Apple Silicon (arm64). The AOT tests execute generated ARM64 code
  natively, so they only run on `aarch64-apple-darwin`; on other hosts they
  are skipped and say so.
* Rust stable (see `rust-toolchain.toml`; tested with 1.92).
* Xcode command line tools (`xcrun clang`, `ar`). They assemble the AOT
  output into Mach-O objects.
* Later milestones: full Xcode with the iOS SDK for building the app (M9).

## Everyday commands

```bash
cargo build --workspace
cargo test --workspace                 # all unit tests + AOT differential tests
cargo test -p bn-aot-tests -- --nocapture   # AOT tests with pipeline output
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

## The `bn` CLI

```bash
cargo run -p bn-build -- help
```

| Command | Status |
|---------|--------|
| `bn disasm <file> --base <addr>` | works (raw big-endian PowerPC binary) |
| `bn inspect <file.dol>` | works for DOL executables; disc images not yet |
| `bn compile-ppc <file> --base <addr> --entry <addr> [-o out.s] [--emit-ir]` | works: raw binary → AArch64 assembly |
| `bn compile-dol <file.dol> [-o out.s] [--max-regions N]` | works: DOL entry point + reachable `bl` targets → AArch64 assembly |
| `bn test` | works: runs `cargo test --workspace` |
| `bn build`, `bn compile-game`, `bn compile-system`, `bn package`, `bn sign` | **not implemented** (M5/M10); they exit with an error |

## How the AOT test build works

`tests/aot/build.rs` runs the real compiler pipeline at Cargo build time:

1. assembles the PowerPC test programs from `bn-test-framework`,
2. analyses → lifts → optimizes → generates AArch64 assembly,
3. assembles it with `xcrun clang -c -arch arm64`,
4. archives it with `ar` into `libbn_aot_tests.a`,
5. generates a Rust table mapping guest PCs to the linked symbols.

This is the same model the iOS app will use: native code is produced before
linking and signing, never at runtime.
