//! `bn`: the BroadwayNative command-line tool.
//!
//! Commands that belong to later milestones exist so the interface is stable,
//! but they fail with an explicit "not implemented" error instead of
//! pretending to work.

use bn_build_manager::{build, BuildOptions, Config, Game, Target};
use bn_common::parse_u32;
use bn_inspect::{compile_dol, compile_raw, disasm, dol_info, ir_listing, report};
use bn_loaders::dol::Dol;
use bn_ppc_optimizer::Level;
use bn_ppc_recompiler::Options;
use std::process::ExitCode;

const HELP: &str = "\
bn - BroadwayNative build and inspection tool

USAGE:
    bn <command> [options]

WORKING COMMANDS:
    disasm <file> --base <addr>            Disassemble a raw big-endian PowerPC binary
    disasm <file.dol>                      Disassemble the text sections of a DOL
    inspect <file> [--common-key <file>]   Show DOL, REL, ELF or Wii disc (ISO/WBFS) information
    compile-ppc <file> --base <addr> [--entry <addr>]... [-o out.s] [-O<n>] [--emit-ir]
                                           AOT-compile a raw binary to AArch64 assembly
    compile-dol <file.dol> [-o out.s] [--max-regions N] [-O<n>] [--emit-ir]
                                           AOT-compile a DOL (entry point and reachable code)
    build [--config wiinative.toml] [--artifacts-only]
                                           Multi-game AOT build: discs -> DOL/REL -> AArch64 ->
                                           WAC artifacts -> libbn_aot.a + bn_aot_table.rs
    compile-game <image> [--common-key <file>] [--target <triple>] [-o <dir>] [-O<n>]
                                           AOT-compile one disc image (ISO/WBFS)
    make-demo-disc <out.iso> [--wbfs]      Write a synthetic, unencrypted Wii disc containing a
                                           self-written test program (no Nintendo data)
    test                                   Run the full test suite (cargo test --workspace)
    help                                   Show this help

NOT IMPLEMENTED YET (see docs/ROADMAP.md):
    building/signing the IPA in `bn build` (the iOS app does not exist yet; M9/M10)
    compile-system                         Compile System Menu / NAND titles  (M7)
    package                                Package the iOS application        (M10)
    sign                                   Code-sign the application          (M10)
";

type Result<T> = std::result::Result<T, String>;

struct Args {
    rest: Vec<String>,
}

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        if let Some(i) = self.rest.iter().position(|a| a == name) {
            self.rest.remove(i);
            true
        } else {
            false
        }
    }
    fn value(&mut self, names: &[&str]) -> Result<Option<String>> {
        if let Some(i) = self.rest.iter().position(|a| names.contains(&a.as_str())) {
            if i + 1 >= self.rest.len() {
                return Err(format!("{} needs a value", self.rest[i]));
            }
            let v = self.rest.remove(i + 1);
            self.rest.remove(i);
            Ok(Some(v))
        } else {
            Ok(None)
        }
    }
    fn values(&mut self, name: &str) -> Result<Vec<String>> {
        let mut out = Vec::new();
        while let Some(v) = self.value(&[name])? {
            out.push(v);
        }
        Ok(out)
    }
    fn level(&mut self) -> Level {
        for n in 0..=2 {
            if self.flag(&format!("-O{n}")) {
                return Level::from_number(n);
            }
        }
        Level::O2
    }
    fn positional(&mut self, what: &str) -> Result<String> {
        if self.rest.is_empty() || self.rest[0].starts_with('-') {
            return Err(format!("missing {what}"));
        }
        Ok(self.rest.remove(0))
    }
    fn done(&self) -> Result<()> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(format!("unexpected arguments: {}", self.rest.join(" ")))
        }
    }
}

fn addr(s: &str) -> Result<u32> {
    parse_u32(s).ok_or_else(|| format!("invalid address or number: {s}"))
}

fn read(path: &str) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| format!("cannot read {path}: {e}"))
}

fn write_output(path: Option<String>, text: &str) -> Result<()> {
    match path {
        Some(p) => std::fs::write(&p, text).map_err(|e| format!("cannot write {p}: {e}")),
        None => {
            print!("{text}");
            Ok(())
        }
    }
}

fn not_implemented(cmd: &str, milestone: &str) -> Result<()> {
    Err(format!(
        "`bn {cmd}` is not implemented yet (planned for milestone {milestone}, see docs/ROADMAP.md). \
         Nothing was built."
    ))
}

fn run(cmd: &str, mut a: Args) -> Result<()> {
    match cmd {
        "help" | "--help" | "-h" => {
            print!("{HELP}");
            Ok(())
        }
        "disasm" => {
            let file = a.positional("input file")?;
            let base = a.value(&["--base"])?;
            a.done()?;
            let bytes = read(&file)?;
            match base {
                Some(b) => print!("{}", disasm(addr(&b)?, &bytes)),
                None => {
                    let dol = Dol::parse(&bytes).map_err(|e| {
                        format!("{file}: not a valid DOL ({e}); use --base for raw binaries")
                    })?;
                    for s in dol.text_sections() {
                        println!("; text{} at 0x{:08X}", s.index, s.address);
                        print!("{}", disasm(s.address, dol.section_bytes(s)));
                    }
                }
            }
            Ok(())
        }
        "inspect" => {
            let file = a.positional("input file")?;
            let key = a.value(&["--common-key"])?;
            a.done()?;
            inspect(&file, key)
        }
        "compile-ppc" => {
            let file = a.positional("input file")?;
            let base = addr(&a.value(&["--base"])?.ok_or("--base <addr> is required")?)?;
            let mut entries = a
                .values("--entry")?
                .iter()
                .map(|e| addr(e))
                .collect::<Result<Vec<_>>>()?;
            if entries.is_empty() {
                entries.push(base);
            }
            let out = a.value(&["-o", "--output"])?;
            let emit_ir = a.flag("--emit-ir");
            let max = a
                .value(&["--max-regions"])?
                .map(|v| addr(&v))
                .transpose()?
                .unwrap_or(1024);
            let opts = Options {
                level: a.level(),
                ..Options::default()
            };
            a.done()?;
            let module = compile_raw(base, &read(&file)?, &entries, &opts, max as usize);
            finish_compile(module, out, emit_ir)
        }
        "compile-dol" => {
            let file = a.positional("input file")?;
            let out = a.value(&["-o", "--output"])?;
            let emit_ir = a.flag("--emit-ir");
            let max = a
                .value(&["--max-regions"])?
                .map(|v| addr(&v))
                .transpose()?
                .unwrap_or(4096);
            let opts = Options {
                level: a.level(),
                ..Options::default()
            };
            a.done()?;
            let dol = Dol::parse(&read(&file)?).map_err(|e| format!("{file}: {e}"))?;
            finish_compile(compile_dol(&dol, &opts, max as usize), out, emit_ir)
        }
        "test" => {
            a.done()?;
            let status = std::process::Command::new("cargo")
                .args(["test", "--workspace"])
                .status()
                .map_err(|e| format!("cannot run cargo: {e}"))?;
            if status.success() {
                Ok(())
            } else {
                Err("test suite failed".into())
            }
        }
        "build" => {
            let cfg_path = a
                .value(&["--config"])?
                .unwrap_or_else(|| "wiinative.toml".into());
            let artifacts_only = a.flag("--artifacts-only");
            a.done()?;
            if !std::path::Path::new(&cfg_path).exists() {
                return Err(format!(
                    "configuration file {cfg_path} not found (see config/wiinative.example.toml)"
                ));
            }
            let cfg = Config::load(std::path::Path::new(&cfg_path)).map_err(|e| e.to_string())?;
            run_build(&cfg, artifacts_only)
        }
        "compile-game" => {
            let image = a.positional("disc image")?;
            let key = a.value(&["--common-key"])?;
            let target = a
                .value(&["--target"])?
                .unwrap_or_else(|| "aarch64-apple-ios".into());
            let out = a
                .value(&["-o", "--output"])?
                .unwrap_or_else(|| "build-output".into());
            let level = a.level();
            a.done()?;
            let target =
                Target::from_triple(&target).ok_or_else(|| format!("unknown target {target}"))?;
            let cfg = Config {
                target,
                optimization: level as u32,
                include_system_menu: false,
                include_shared_modules: false,
                output: out.into(),
                max_regions_per_module: 100_000,
                nand_path: None,
                system_menu_version: None,
                region: None,
                common_key: key.map(Into::into),
                games: vec![Game {
                    name: image.clone(),
                    path: image.into(),
                    enabled: true,
                }],
            };
            run_build(&cfg, true)
        }
        "compile-system" => not_implemented("compile-system", "M7"),
        "make-demo-disc" => {
            let out = a.positional("output file")?;
            let wbfs = a.flag("--wbfs");
            a.done()?;
            let p = bn_test_framework::programs::calls();
            let code: Vec<u8> = p.words.iter().flat_map(|w| w.to_be_bytes()).collect();
            let dol = Dol::build(&[(p.base, &code)], &[], p.entry, (0, 0));
            let img = bn_disc::synthetic::SyntheticDisc {
                game_id: "BNDE01",
                title: "BroadwayNative demo disc (synthetic)",
                main_dol: &dol,
                files: vec![],
                common_key: None,
                title_key: [0; 16],
                title_id: 0x0001_0000_424E_4445,
            }
            .build();
            let img = if wbfs { bn_disc::wbfs::pack(&img) } else { img };
            std::fs::write(&out, img).map_err(|e| format!("cannot write {out}: {e}"))?;
            eprintln!("wrote {out}");
            Ok(())
        }
        "package" => not_implemented("package", "M10"),
        "sign" => not_implemented("sign", "M10"),
        other => Err(format!("unknown command `{other}` (try `bn help`)")),
    }
}

fn run_build(cfg: &Config, artifacts_only: bool) -> Result<()> {
    let report = build(cfg, &BuildOptions { artifacts_only }, &mut |m| {
        eprintln!("{m}")
    })
    .map_err(|e| e.to_string())?;
    eprint!("{}", report.text());
    if report.not_done.is_empty() {
        eprintln!("AOT artifacts complete in {}", cfg.output.display());
        Ok(())
    } else {
        Err(format!(
            "build incomplete: {} requested step(s) are not implemented (artifacts that could be built are in {})",
            report.not_done.len(),
            cfg.output.display()
        ))
    }
}

fn inspect(file: &str, key: Option<String>) -> Result<()> {
    let path = std::path::Path::new(file);
    let bytes_head = {
        let mut r =
            bn_disc::FileReader::open(path).map_err(|e| format!("cannot read {file}: {e}"))?;
        use bn_disc::DiscReader;
        let n = r.size().min(0x100) as usize;
        r.read_vec(0, n).map_err(|e| e.to_string())?
    };
    if bn_disc::detect(&bytes_head).is_ok() {
        let keys = bn_disc::Keys {
            common: key
                .map(|k| bn_disc::read_key_file(std::path::Path::new(&k)))
                .transpose()
                .map_err(|e| e.to_string())?,
            korean: None,
        };
        let mut r = bn_disc::open(path).map_err(|e| e.to_string())?;
        let g = bn_disc::read_game(r.as_mut(), &keys).map_err(|e| format!("{file}: {e}"))?;
        println!(
            "Wii disc {} \"{}\" (disc {}, version {})",
            g.header.game_id, g.header.title, g.header.disc_number, g.header.version
        );
        println!(
            "  data partition title ID {:016X}{}",
            g.title_id,
            if g.header.encryption_disabled {
                " (unencrypted image)"
            } else {
                ""
            }
        );
        let dol = Dol::parse(&g.executables.main_dol).map_err(|e| format!("main DOL: {e}"))?;
        print!("main.dol: {}", dol_info(&dol));
        println!(
            "  files: {}, REL modules: {}",
            g.executables.files.len(),
            g.executables.rels.len()
        );
        for (p, b) in &g.executables.rels {
            match bn_loaders::rel::Rel::parse(b) {
                Ok(rel) => println!(
                    "    {p}  id {}  v{}  {} sections  {} relocations",
                    rel.id,
                    rel.version,
                    rel.sections.len(),
                    rel.relocations.len()
                ),
                Err(e) => println!("    {p}  INVALID: {e}"),
            }
        }
        return Ok(());
    }
    let bytes = read(file)?;
    if let Ok(dol) = Dol::parse(&bytes) {
        print!("{}", dol_info(&dol));
        return Ok(());
    }
    if let Ok(elf) = bn_loaders::elf::Elf::parse(&bytes) {
        println!("ELF executable, entry 0x{:08X}", elf.entry);
        for s in &elf.segments {
            println!(
                "  segment vaddr 0x{:08X} file 0x{:X} mem 0x{:X}{}",
                s.vaddr,
                s.file_size,
                s.mem_size,
                if s.executable { " (exec)" } else { "" }
            );
        }
        return Ok(());
    }
    if let Ok(rel) = bn_loaders::rel::Rel::parse(&bytes) {
        println!(
            "REL module id {} version {}, {} sections, {} relocations",
            rel.id,
            rel.version,
            rel.sections.len(),
            rel.relocations.len()
        );
        return Ok(());
    }
    match bn_disc::detect(&bytes_head) {
        Err(bn_disc::DiscError::Unsupported(m)) => Err(format!("{file}: unsupported format: {m}")),
        _ => Err(format!(
            "{file}: not a recognised Wii disc image, DOL, ELF or REL (WAD/NAND inspection: M7)"
        )),
    }
}

fn finish_compile(
    module: bn_ppc_recompiler::Module,
    out: Option<String>,
    emit_ir: bool,
) -> Result<()> {
    eprint!("{}", report(&module));
    if module.regions.is_empty() {
        return Err("no region could be compiled; all code would run in the interpreter".into());
    }
    if emit_ir {
        eprintln!("{}", ir_listing(&module));
    }
    write_output(out, &module.assembly())
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprint!("{HELP}");
        return ExitCode::from(2);
    }
    let cmd = args.remove(0);
    match run(&cmd, Args { rest: args }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}
