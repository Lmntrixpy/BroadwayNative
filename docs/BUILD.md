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
| `bn disasm <file> --base <addr>` / `bn disasm <file.dol>` | works |
| `bn inspect <file> [--common-key k]` | works for Wii ISO/WBFS, DOL, ELF, REL |
| `bn compile-ppc <file> --base <addr> [--entry <addr>]... [-o out.s] [--emit-ir]` | works |
| `bn compile-dol <file.dol> [-o out.s] [--max-regions N] [--emit-ir]` | works |
| `bn build [--config wiinative.toml] [--artifacts-only]` | works up to `libbn_aot.a` + `bn_aot_table.rs`; IPA build/signing not implemented (reported, exit code 2 unless `--artifacts-only`) |
| `bn compile-game <image> [--common-key k] [--target t] [-o dir]` | works (single-game build, artifacts only) |
| `bn make-demo-disc <out.iso> [--wbfs]` | works (synthetic disc with a self-written program) |
| `bn test` | works |
| `bn compile-system`, `bn package`, `bn sign` | **not implemented** (M7/M10) |

### Trying the build pipeline without game data

```bash
cargo build -p bn-build
target/debug/bn make-demo-disc demo.iso
cat > wiinative.toml <<'TOML'
[build]
target = "aarch64-apple-ios"
[[games]]
name = "Demo"
path = "demo.iso"
TOML
target/debug/bn build --artifacts-only
```

### Your own games

Point `[[games]]` at ISO or WBFS dumps of discs you own, and set
`system.common_key` to a 16-byte file with your console's common key.
RVZ/WIA/CISO/GCZ images must be converted to ISO first. Output lands in
`build-output/` (configurable): `wac/` (artifacts, also the build cache),
`obj/`, `libbn_aot.a`, `bn_aot_table.rs`, `build-report.txt`.

## How the AOT test build works

`tests/aot/build.rs` runs the real compiler pipeline at Cargo build time:

1. assembles the PowerPC test programs from `bn-test-framework`,
2. analyses → lifts → optimizes → generates AArch64 assembly,
3. assembles it with `xcrun clang -c -arch arm64`,
4. archives it with `ar` into `libbn_aot_tests.a`,
5. generates a Rust table mapping guest PCs to the linked symbols.

This is the same model the iOS app will use: native code is produced before
linking and signing, never at runtime.
