//! Build script of the native AOT differential tests.
//!
//! This is the AOT model in miniature: guest PowerPC code is compiled to
//! AArch64 assembly *at build time*, assembled with Apple's toolchain and
//! linked into the test binary. The entry table is produced by the same
//! generator `bn build` uses. Nothing is generated at runtime.

use bn_aot_container::{Region, Wac};
use bn_build_manager::pipeline::table_source;
use bn_ppc_analysis::CodeImage;
use bn_ppc_recompiler::{compile_program, Options};
use bn_test_framework::programs;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let native = arch == "aarch64" && os == "macos";

    let mut asm = bn_aarch64_codegen::module_header();
    let mut wacs = Vec::new();
    let mut report = String::new();
    for p in programs::all() {
        let code = CodeImage::new(p.base, p.words.clone());
        let opts = Options {
            symbol_prefix: format!("bn_aot_{}", p.name),
            ..Options::default()
        };
        let module = compile_program(&code, &[p.entry], &opts, 64);
        assert!(
            !module.regions.is_empty(),
            "program {}: nothing compiled: {:?}",
            p.name,
            module.skipped
        );
        let _ = writeln!(
            report,
            "{}: {} regions, {} guest instructions, {} entries left to the interpreter",
            p.name,
            module.regions.len(),
            module.guest_instructions(),
            module.skipped.len()
        );
        for r in &module.regions {
            asm.push_str(&r.asm);
        }
        let mut w = Wac::default();
        w.meta.insert("module_name".into(), p.name.into());
        w.meta.insert("game_id".into(), "TEST00".into());
        w.meta.insert("source_sha256".into(), String::new());
        w.regions = module
            .regions
            .iter()
            .map(|r| Region {
                guest_pc: r.entry,
                symbol: r.symbol.clone(),
                code_hash: r.code_hash,
                code_ranges: r.code_ranges.clone(),
            })
            .collect();
        wacs.push(w);
    }
    fs::write(out.join("aot.s"), &asm).unwrap();
    fs::write(out.join("aot_report.txt"), &report).unwrap();

    let rust = if native {
        let obj = out.join("aot.o");
        let status = Command::new("xcrun")
            .args(["clang", "-c", "-arch", "arm64", "-o"])
            .arg(&obj)
            .arg(out.join("aot.s"))
            .status()
            .expect("failed to run `xcrun clang` (Xcode command line tools required)");
        assert!(
            status.success(),
            "assembling the generated AArch64 code failed"
        );
        let lib = out.join("libbn_aot_tests.a");
        let _ = fs::remove_file(&lib);
        let status = Command::new("ar")
            .arg("rcs")
            .arg(&lib)
            .arg(&obj)
            .status()
            .expect("failed to run `ar`");
        assert!(status.success(), "archiving the AOT object failed");
        println!("cargo:rustc-link-search=native={}", out.display());
        println!("cargo:rustc-link-lib=static=bn_aot_tests");
        let refs: Vec<&Wac> = wacs.iter().collect();
        format!(
            "pub const NATIVE_AVAILABLE: bool = true;\n{}",
            table_source(&refs)
        )
    } else {
        "pub const NATIVE_AVAILABLE: bool = false;\n\
         pub static MODULES: &[bn_aot_runtime::AotModule] = &[];\n"
            .to_string()
    };
    fs::write(out.join("aot_table.rs"), rust).unwrap();
}
