//! # bn-inspect
//!
//! Inspection and one-shot compilation helpers used by the `bn` CLI:
//! disassembly, DOL information and compiling raw PowerPC binaries or DOL
//! executables to AArch64 assembly.

use bn_loaders::dol::{Dol, SectionKind};
use bn_ppc_analysis::CodeImage;
use bn_ppc_decoder::disassemble;
use bn_ppc_recompiler::{compile_program, Module, Options};
use std::fmt::Write as _;

/// Disassembles big-endian code bytes starting at `base`.
pub fn disasm(base: u32, bytes: &[u8]) -> String {
    let mut out = String::new();
    for (i, w) in bytes.chunks_exact(4).enumerate() {
        let word = u32::from_be_bytes([w[0], w[1], w[2], w[3]]);
        let pc = base.wrapping_add(4 * i as u32);
        let _ = writeln!(out, "{pc:08X}:  {word:08X}  {}", disassemble(pc, word));
    }
    out
}

/// Human-readable summary of a DOL.
pub fn dol_info(dol: &Dol) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "DOL executable");
    let _ = writeln!(out, "  entry point: 0x{:08X}", dol.entry);
    let _ = writeln!(
        out,
        "  bss:         0x{:08X} (+0x{:X})",
        dol.bss_address, dol.bss_size
    );
    for s in &dol.sections {
        let kind = if s.kind == SectionKind::Text {
            "text"
        } else {
            "data"
        };
        let _ = writeln!(
            out,
            "  {kind}{:<2} file 0x{:08X}  addr 0x{:08X}  size 0x{:08X}",
            s.index, s.file_offset, s.address, s.size
        );
    }
    let _ = writeln!(out, "  total code: {} bytes", dol.text_size());
    out
}

/// Code images for all text sections of a DOL.
pub fn dol_code(dol: &Dol) -> Vec<CodeImage> {
    dol.text_sections()
        .map(|s| CodeImage::from_bytes(s.address, dol.section_bytes(s)))
        .collect()
}

/// Compile summary of a module.
pub fn report(module: &Module) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "compiled {} regions ({} guest instructions); {} entries left to the interpreter",
        module.regions.len(),
        module.guest_instructions(),
        module.skipped.len()
    );
    for r in &module.regions {
        let _ = writeln!(
            out,
            "  0x{:08X} {:<28} {:>5} insts  IR {:>5} -> {:>5}",
            r.entry, r.symbol, r.guest_instructions, r.ir_before, r.ir_after
        );
    }
    for s in &module.skipped {
        let _ = writeln!(out, "  skipped {s}");
    }
    out
}

/// Compiles a raw binary.
pub fn compile_raw(
    base: u32,
    bytes: &[u8],
    entries: &[u32],
    opts: &Options,
    max_regions: usize,
) -> Module {
    let code = CodeImage::from_bytes(base, bytes);
    compile_program(&code, entries, opts, max_regions)
}

/// Compiles a DOL from its entry point.
pub fn compile_dol(dol: &Dol, opts: &Options, max_regions: usize) -> Module {
    let code = dol_code(dol);
    compile_program(code.as_slice(), &[dol.entry], opts, max_regions)
}

/// IR listing of all regions.
pub fn ir_listing(module: &Module) -> String {
    module
        .regions
        .iter()
        .map(|r| r.ir.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disassembles_and_compiles_a_dol() {
        // li r3, 1 ; addi r3, r3, 2 ; blr
        let code: Vec<u8> = [0x3860_0001u32, 0x3863_0002, 0x4E80_0020]
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect();
        let img = Dol::build(&[(0x8000_3100, &code)], &[], 0x8000_3100, (0, 0));
        let dol = Dol::parse(&img).unwrap();
        assert!(dol_info(&dol).contains("entry point: 0x80003100"));
        assert!(disasm(0x8000_3100, &code).contains("blr"));
        let m = compile_dol(&dol, &Options::default(), 16);
        assert_eq!(m.regions.len(), 1);
        assert!(m.assembly().contains("_bn_aot_80003100:"));
        assert!(report(&m).contains("compiled 1 regions"));
        assert!(ir_listing(&m).contains("exit"));
    }
}
