//! The multi-game AOT build pipeline.
//!
//! ```text
//! config ─▶ per game: open disc ─▶ decrypt ─▶ main DOL + RELs
//!        ─▶ per module: hash ─▶ cache hit? ─▶ compile ─▶ assemble (xcrun) ─▶ WAC
//!        ─▶ link stage: all objects ─▶ libbn_aot.a + bn_aot_table.rs + report
//!        ─▶ packaging/signing (M9/M10, not implemented: reported as such)
//! ```
//!
//! Identical modules (same source bytes, compiler version, options and
//! target) are compiled once: WACs are stored content-addressed under
//! `wac/<cache key>.wac` and reused by later builds.

use crate::config::{Config, Target};
use bn_aarch64_codegen::{HELPER_READ, HELPER_WRITE};
use bn_aot_container::{sha256_hex, Fallback, Region, Wac};
use bn_disc::{read_game, read_key_file, Keys};
use bn_loaders::dol::Dol;
use bn_ppc_analysis::CodeImage;
use bn_ppc_optimizer::Level;
use bn_ppc_recompiler::{compile_program, Options};
use bn_ppc_registers::STATE_LAYOUT_VERSION;
use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Version string recorded in artifacts; part of the cache key.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug)]
pub struct BuildError(pub String);

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for BuildError {}

fn e<T>(m: impl Into<String>) -> Result<T, BuildError> {
    Err(BuildError(m.into()))
}

/// What kind of guest module an artifact was built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleKind {
    Dol,
    Rel,
}

/// Result for one module.
#[derive(Debug, Clone)]
pub struct ModuleResult {
    pub name: String,
    pub game_id: String,
    pub kind: ModuleKind,
    pub source_sha256: String,
    pub cache_key: String,
    pub wac_path: PathBuf,
    /// True if an existing artifact was reused.
    pub cached: bool,
    /// True if the module was already produced earlier in this build.
    pub deduplicated: bool,
    pub regions: usize,
    pub guest_instructions: usize,
    pub fallbacks: usize,
}

/// Summary of a build.
#[derive(Debug, Clone, Default)]
pub struct BuildReport {
    pub modules: Vec<ModuleResult>,
    pub library: Option<PathBuf>,
    pub table: Option<PathBuf>,
    /// Steps that were requested but are not implemented; never silently dropped.
    pub not_done: Vec<String>,
}

impl BuildReport {
    pub fn text(&self) -> String {
        let mut s = String::new();
        let _ = writeln!(
            s,
            "BroadwayNative AOT build report (compiler {COMPILER_VERSION})"
        );
        for m in &self.modules {
            let how = if m.deduplicated {
                "deduplicated"
            } else if m.cached {
                "cached"
            } else {
                "compiled"
            };
            let _ = writeln!(
                s,
                "  [{how:12}] {:<32} {:?}  regions {:>6}  guest insts {:>8}  interpreted entries {:>5}  key {}",
                m.name,
                m.kind,
                m.regions,
                m.guest_instructions,
                m.fallbacks,
                &m.cache_key[..16]
            );
        }
        if let Some(l) = &self.library {
            let _ = writeln!(s, "  static library: {}", l.display());
        }
        if let Some(t) = &self.table {
            let _ = writeln!(s, "  entry table:    {}", t.display());
        }
        for n in &self.not_done {
            let _ = writeln!(s, "  NOT DONE: {n}");
        }
        s
    }
}

/// Build options not stored in the config file.
#[derive(Debug, Clone)]
pub struct BuildOptions {
    /// Stop after the link stage (do not attempt packaging/signing).
    pub artifacts_only: bool,
}

struct Ctx<'a> {
    cfg: &'a Config,
    out: PathBuf,
    progress: &'a mut dyn FnMut(&str),
}

fn options_string(cfg: &Config) -> String {
    format!(
        "O{};max_instructions=4096;max_regions={}",
        cfg.optimization, cfg.max_regions_per_module
    )
}

fn cache_key(source_sha: &str, cfg: &Config) -> String {
    sha256_hex(
        format!(
            "{source_sha}|{COMPILER_VERSION}|{STATE_LAYOUT_VERSION}|{}|{}",
            cfg.target.triple(),
            options_string(cfg)
        )
        .as_bytes(),
    )
}

/// Assembles `asm` for `target` with Apple's toolchain.
pub fn assemble(asm: &str, target: Target, work: &Path, stem: &str) -> Result<Vec<u8>, BuildError> {
    let s = work.join(format!("{stem}.s"));
    let o = work.join(format!("{stem}.o"));
    fs::write(&s, asm).map_err(|x| BuildError(format!("cannot write {}: {x}", s.display())))?;
    let out = Command::new("xcrun")
        .args([
            "--sdk",
            target.sdk(),
            "clang",
            "-c",
            "-target",
            target.clang_target(),
            "-o",
        ])
        .arg(&o)
        .arg(&s)
        .output()
        .map_err(|x| {
            BuildError(format!(
                "cannot run xcrun (Xcode command line tools required): {x}"
            ))
        })?;
    if !out.status.success() {
        return e(format!(
            "assembling {} failed:\n{}",
            s.display(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    fs::read(&o).map_err(|x| BuildError(format!("cannot read {}: {x}", o.display())))
}

impl Ctx<'_> {
    fn say(&mut self, m: &str) {
        (self.progress)(m);
    }

    fn base_meta(
        &self,
        name: &str,
        kind: &str,
        sha: &str,
        game_id: &str,
        title_id: u64,
    ) -> BTreeMap<String, String> {
        let mut m = BTreeMap::new();
        m.insert("target".into(), self.cfg.target.triple().into());
        m.insert("compiler_version".into(), COMPILER_VERSION.into());
        m.insert(
            "state_layout_version".into(),
            STATE_LAYOUT_VERSION.to_string(),
        );
        m.insert("module_name".into(), name.into());
        m.insert("module_kind".into(), kind.into());
        m.insert("source_sha256".into(), sha.into());
        m.insert("options".into(), options_string(self.cfg));
        m.insert("game_id".into(), game_id.into());
        m.insert("title_id".into(), format!("{title_id:016X}"));
        m
    }

    /// Returns a valid cached artifact for `key`, if any.
    fn cached(&self, key: &str) -> Option<Wac> {
        let path = self.out.join("wac").join(format!("{key}.wac"));
        let bytes = fs::read(path).ok()?;
        let w = Wac::parse(&bytes).ok()?;
        w.check_compatible(
            self.cfg.target.triple(),
            COMPILER_VERSION,
            STATE_LAYOUT_VERSION,
        )
        .ok()?;
        Some(w)
    }

    fn compile_dol(
        &mut self,
        name: &str,
        dol_bytes: &[u8],
        key: &str,
        sha: &str,
        game_id: &str,
        title_id: u64,
    ) -> Result<Wac, BuildError> {
        let dol = Dol::parse(dol_bytes).map_err(|x| BuildError(format!("{name}: {x}")))?;
        let code: Vec<CodeImage> = dol
            .text_sections()
            .map(|s| CodeImage::from_bytes(s.address, dol.section_bytes(s)))
            .collect();
        let opts = Options {
            level: Level::from_number(self.cfg.optimization),
            symbol_prefix: format!("bn_aot_{}", &key[..12]),
            ..Options::default()
        };
        self.say(&format!(
            "  compiling {name} (entry 0x{:08X}, {} bytes of code)",
            dol.entry,
            dol.text_size()
        ));
        let module = compile_program(
            code.as_slice(),
            &[dol.entry],
            &opts,
            self.cfg.max_regions_per_module,
        );
        if module.regions.is_empty() {
            return e(format!(
                "{name}: no code region could be compiled: {:?}",
                module.skipped.first()
            ));
        }
        let asm = module.assembly();
        let work = self.out.join("work");
        let object = assemble(&asm, self.cfg.target, &work, &key[..16])?;
        let mut meta = self.base_meta(name, "dol", sha, game_id, title_id);
        meta.insert("entry".into(), format!("{:08X}", dol.entry));
        meta.insert(
            "guest_instructions".into(),
            module.guest_instructions().to_string(),
        );
        Ok(Wac {
            meta,
            regions: module
                .regions
                .iter()
                .map(|r| Region {
                    guest_pc: r.entry,
                    symbol: r.symbol.clone(),
                    code_hash: r.code_hash,
                    code_ranges: r.code_ranges.clone(),
                })
                .collect(),
            fallbacks: module
                .skipped
                .iter()
                .map(|s| Fallback {
                    guest_pc: s.entry,
                    reason: s.message.clone(),
                })
                .collect(),
            imports: HELPER_READ
                .iter()
                .chain(HELPER_WRITE.iter())
                .map(|h| format!("_{h}"))
                .collect(),
            object,
            asm: Some(asm),
        })
    }

    fn rel_artifact(
        &self,
        name: &str,
        bytes: &[u8],
        sha: &str,
        game_id: &str,
        title_id: u64,
    ) -> Result<Wac, BuildError> {
        let rel =
            bn_loaders::rel::Rel::parse(bytes).map_err(|x| BuildError(format!("{name}: {x}")))?;
        let mut meta = self.base_meta(name, "rel", sha, game_id, title_id);
        meta.insert("rel_id".into(), rel.id.to_string());
        Ok(Wac {
            meta,
            regions: Vec::new(),
            fallbacks: vec![Fallback {
                guest_pc: 0,
                reason: "REL module: its load address is chosen by the game at runtime, so it is interpreted".into(),
            }],
            imports: Vec::new(),
            object: Vec::new(),
            asm: None,
        })
    }
}

/// Generates the Rust source of the native entry table (`MODULES`) for the
/// given artifacts. Modules without native regions are omitted.
pub fn table_source(wacs: &[&Wac]) -> String {
    let mut table = String::from(
        "// Generated by BroadwayNative's build pipeline. Do not edit.\n\
         // Native entry points of all AOT modules; link with the matching archive.\n\
         use bn_aot_runtime::{AotEntry, AotModule};\n\
         use bn_ppc_registers::CpuState;\n\
         use std::ffi::c_void;\n\n",
    );
    let mut externs = String::from("extern \"C\" {\n");
    let mut mods = String::from("pub static MODULES: &[AotModule] = &[\n");
    let mut statics = String::new();
    for (i, w) in wacs.iter().enumerate() {
        if w.regions.is_empty() {
            continue;
        }
        let _ = writeln!(statics, "static ENTRIES_{i}: &[AotEntry] = &[");
        for r in &w.regions {
            let _ = writeln!(
                externs,
                "    fn {}(cpu: *mut CpuState, env: *mut c_void) -> u32;",
                r.symbol
            );
            let ranges: Vec<String> = r
                .code_ranges
                .iter()
                .map(|(s, n)| format!("(0x{s:08X}, {n})"))
                .collect();
            let _ = writeln!(
                statics,
                "    AotEntry {{ guest_pc: 0x{:08X}, func: {}, code_ranges: &[{}], code_hash: 0x{:016X} }},",
                r.guest_pc,
                r.symbol,
                ranges.join(", "),
                r.code_hash
            );
        }
        let _ = writeln!(statics, "];");
        let _ = writeln!(
            mods,
            "    AotModule {{ name: {:?}, game_id: {:?}, source_sha256: {:?}, entries: ENTRIES_{i} }},",
            w.meta("module_name").unwrap_or(""),
            w.meta("game_id").unwrap_or(""),
            w.meta("source_sha256").unwrap_or("")
        );
    }
    externs.push_str("}\n\n");
    mods.push_str("];\n");
    table.push_str(&externs);
    table.push_str(&statics);
    table.push('\n');
    table.push_str(&mods);
    table
}

/// Runs the build. `progress` receives human-readable status lines.
pub fn build(
    cfg: &Config,
    opts: &BuildOptions,
    progress: &mut dyn FnMut(&str),
) -> Result<BuildReport, BuildError> {
    let out = cfg.output.clone();
    for d in ["wac", "work", "obj"] {
        fs::create_dir_all(out.join(d))
            .map_err(|x| BuildError(format!("cannot create {}: {x}", out.join(d).display())))?;
    }
    let mut cx = Ctx {
        cfg,
        out: out.clone(),
        progress,
    };
    let mut report = BuildReport::default();
    if cfg.include_system_menu {
        report
            .not_done
            .push("System Menu compilation (needs NAND support, milestone M7)".into());
    }
    if cfg.include_shared_modules {
        report
            .not_done
            .push("shared system modules from NAND (milestone M7)".into());
    }
    let keys = Keys {
        common: match &cfg.common_key {
            Some(p) => Some(read_key_file(p).map_err(|x| BuildError(format!("common key: {x}")))?),
            None => None,
        },
        korean: None,
    };
    let games: Vec<_> = cfg.enabled_games().collect();
    if games.is_empty() && report.not_done.is_empty() {
        return e("no enabled [[games]] in the configuration; nothing to build");
    }

    let mut produced: BTreeMap<String, (Wac, PathBuf)> = BTreeMap::new();
    for g in games {
        cx.say(&format!("game `{}`: {}", g.name, g.path.display()));
        let mut reader =
            bn_disc::open(&g.path).map_err(|x| BuildError(format!("game `{}`: {x}", g.name)))?;
        let disc = read_game(reader.as_mut(), &keys)
            .map_err(|x| BuildError(format!("game `{}`: {x}", g.name)))?;
        let gid = disc.header.game_id.clone();
        cx.say(&format!(
            "  {} \"{}\", title {:016X}, {} REL modules",
            gid,
            disc.header.title,
            disc.title_id,
            disc.executables.rels.len()
        ));
        let mut modules: Vec<(String, ModuleKind, Vec<u8>)> = vec![(
            format!("{gid}:main.dol"),
            ModuleKind::Dol,
            disc.executables.main_dol.clone(),
        )];
        for (path, bytes) in &disc.executables.rels {
            modules.push((format!("{gid}:{path}"), ModuleKind::Rel, bytes.clone()));
        }
        for (name, kind, bytes) in modules {
            let sha = sha256_hex(&bytes);
            let key = cache_key(&sha, cfg);
            let wac_path = out.join("wac").join(format!("{key}.wac"));
            let (wac, cached, dedup) = if let Some((w, _)) = produced.get(&key) {
                (w.clone(), false, true)
            } else if let Some(w) = cx.cached(&key) {
                cx.say(&format!("  {name}: reusing cached artifact"));
                (w, true, false)
            } else {
                let w = match kind {
                    ModuleKind::Dol => {
                        cx.compile_dol(&name, &bytes, &key, &sha, &gid, disc.title_id)?
                    }
                    ModuleKind::Rel => cx.rel_artifact(&name, &bytes, &sha, &gid, disc.title_id)?,
                };
                let b = w.to_bytes().map_err(|x| BuildError(x.to_string()))?;
                fs::write(&wac_path, b)
                    .map_err(|x| BuildError(format!("cannot write {}: {x}", wac_path.display())))?;
                (w, false, false)
            };
            report.modules.push(ModuleResult {
                name,
                game_id: gid.clone(),
                kind,
                source_sha256: sha,
                cache_key: key.clone(),
                wac_path: wac_path.clone(),
                cached,
                deduplicated: dedup,
                regions: wac.regions.len(),
                guest_instructions: wac
                    .meta("guest_instructions")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0),
                fallbacks: wac.fallbacks.len(),
            });
            produced.entry(key).or_insert((wac, wac_path));
        }
    }

    // Link stage: one archive with every module's object, plus the table.
    let mut objects = Vec::new();
    for (key, (w, _)) in &produced {
        if w.regions.is_empty() {
            continue;
        }
        let o = out.join("obj").join(format!("{}.o", &key[..16]));
        fs::write(&o, &w.object)
            .map_err(|x| BuildError(format!("cannot write {}: {x}", o.display())))?;
        objects.push(o);
    }
    let wacs: Vec<&Wac> = produced.values().map(|(w, _)| w).collect();
    let table = table_source(&wacs);
    let table_path = out.join("bn_aot_table.rs");
    fs::write(&table_path, table).map_err(|x| BuildError(format!("cannot write table: {x}")))?;
    report.table = Some(table_path);

    if !objects.is_empty() {
        let lib = out.join("libbn_aot.a");
        let _ = fs::remove_file(&lib);
        let status = Command::new("xcrun")
            .arg("ar")
            .arg("rcs")
            .arg(&lib)
            .args(&objects)
            .status()
            .map_err(|x| BuildError(format!("cannot run ar: {x}")))?;
        if !status.success() {
            return e("creating libbn_aot.a failed");
        }
        report.library = Some(lib);
    }
    fs::write(out.join("build-report.txt"), report.text())
        .map_err(|x| BuildError(format!("cannot write report: {x}")))?;

    if !opts.artifacts_only {
        report.not_done.push(
            "building, signing and packaging the iOS app (IPA): the app (M9) and packaging (M10) do not exist yet; \
             use --artifacts-only to stop after the AOT artifacts"
                .into(),
        );
    }
    Ok(report)
}
