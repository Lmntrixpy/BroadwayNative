//! End-to-end test of the multi-game build on synthetic discs (own code,
//! fake keys): extraction, compilation, assembly with Apple's toolchain,
//! deduplication, caching and the link stage.

use bn_aot_container::Wac;
use bn_build_manager::{build, BuildOptions, Config, ModuleKind};
use bn_disc::synthetic::SyntheticDisc;
use bn_loaders::dol::Dol;
use bn_loaders::rel::Rel;
use bn_test_framework::programs;
use std::path::Path;
use std::process::Command;

const FAKE_KEY: [u8; 16] = *b"test-common-key!";

fn write_disc(path: &Path, game_id: &str, dol: &[u8], rel: &[u8], key: Option<[u8; 16]>) {
    let img = SyntheticDisc {
        game_id,
        title: "Synthetic",
        main_dol: dol,
        files: vec![("mod.rel", rel)],
        common_key: key,
        title_key: *b"title-key-123456",
        title_id: 0x0001_0000_4142_4344,
    }
    .build();
    std::fs::write(path, img).unwrap();
}

fn native_toolchain() -> bool {
    cfg!(all(target_os = "macos", target_arch = "aarch64"))
}

#[test]
fn multi_game_build_dedups_and_caches() {
    if !native_toolchain() {
        eprintln!("SKIPPED: requires macOS on Apple Silicon with Xcode");
        return;
    }
    let dir = std::env::temp_dir().join(format!("bn-build-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("games")).unwrap();
    std::fs::write(dir.join("common-key.bin"), FAKE_KEY).unwrap();

    let p = programs::calls();
    let code: Vec<u8> = p.words.iter().flat_map(|w| w.to_be_bytes()).collect();
    let dol = Dol::build(&[(p.base, &code)], &[], p.entry, (0, 0));
    let rel = Rel::build(7, &[(&[], false), (&[0x4E, 0x80, 0x00, 0x20], true)], &[]);
    // Two games share the same main DOL (deduplicated); one is WBFS-packed.
    write_disc(
        &dir.join("games/a.iso"),
        "RAAE01",
        &dol,
        &rel,
        Some(FAKE_KEY),
    );
    write_disc(
        &dir.join("games/b.iso"),
        "RBBE01",
        &dol,
        &rel,
        Some(FAKE_KEY),
    );
    let c = std::fs::read(dir.join("games/b.iso")).unwrap();
    std::fs::write(dir.join("games/b.wbfs"), bn_disc::wbfs::pack(&c)).unwrap();

    let cfg_text = r#"
[build]
target = "aarch64-apple-ios"
optimization = 2
[system]
common_key = "common-key.bin"
[[games]]
name = "A"
path = "games/a.iso"
[[games]]
name = "B"
path = "games/b.wbfs"
[[games]]
name = "Disabled"
path = "games/missing.iso"
enabled = false
"#;
    let cfg = Config::parse(cfg_text, &dir).unwrap();
    let mut log = Vec::new();
    let r = build(
        &cfg,
        &BuildOptions {
            artifacts_only: true,
        },
        &mut |m| log.push(m.to_string()),
    )
    .unwrap();
    assert!(r.not_done.is_empty(), "{:?}", r.not_done);
    assert_eq!(r.modules.len(), 4, "{}", r.text());
    let dols: Vec<_> = r
        .modules
        .iter()
        .filter(|m| m.kind == ModuleKind::Dol)
        .collect();
    assert!(
        !dols[0].deduplicated && dols[1].deduplicated,
        "{}",
        r.text()
    );
    assert_eq!(dols[0].cache_key, dols[1].cache_key);
    assert!(dols[0].regions > 0);

    // The WAC is valid and carries a real Mach-O object for iOS.
    let wac = Wac::parse(&std::fs::read(&dols[0].wac_path).unwrap()).unwrap();
    wac.check_compatible("aarch64-apple-ios", bn_build_manager::COMPILER_VERSION, 1)
        .unwrap();
    assert_eq!(
        &wac.object[..4],
        &[0xCF, 0xFA, 0xED, 0xFE],
        "64-bit Mach-O magic"
    );
    assert_eq!(wac.meta("game_id"), Some("RAAE01"));
    let rel_wac = Wac::parse(&std::fs::read(&r.modules[1].wac_path).unwrap()).unwrap();
    assert!(rel_wac.regions.is_empty() && !rel_wac.fallbacks.is_empty());

    // The archive exports the region symbols; the table references them.
    let lib = r.library.as_ref().unwrap();
    let nm = Command::new("nm").arg(lib).output().unwrap();
    let syms = String::from_utf8_lossy(&nm.stdout);
    for reg in &wac.regions {
        assert!(
            syms.contains(&format!("T _{}", reg.symbol)),
            "{} missing",
            reg.symbol
        );
    }
    let table = std::fs::read_to_string(r.table.as_ref().unwrap()).unwrap();
    assert!(table.contains("RAAE01:main.dol") && table.contains("AotModule"));

    // Second build: everything comes from the cache.
    let r2 = build(
        &cfg,
        &BuildOptions {
            artifacts_only: false,
        },
        &mut |_| {},
    )
    .unwrap();
    assert!(
        r2.modules.iter().all(|m| m.cached || m.deduplicated),
        "{}",
        r2.text()
    );
    assert_eq!(
        r2.not_done.len(),
        1,
        "packaging must be reported as not done"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn missing_key_fails_clearly() {
    let dir = std::env::temp_dir().join(format!("bn-build-nokey-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dol = Dol::build(
        &[(0x8000_3100, &[0x4E, 0x80, 0x00, 0x20])],
        &[],
        0x8000_3100,
        (0, 0),
    );
    write_disc(&dir.join("g.iso"), "RCCE01", &dol, &[], Some(FAKE_KEY));
    let cfg = Config::parse(
        "[build]\ntarget = \"aarch64-apple-ios\"\n[[games]]\nname = \"G\"\npath = \"g.iso\"\n",
        &dir,
    )
    .unwrap();
    let err = build(
        &cfg,
        &BuildOptions {
            artifacts_only: true,
        },
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.0.contains("common key"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
