//! `wiinative.toml`: the multi-game build configuration.
//!
//! Unknown keys are rejected (typos must not be silently ignored), and
//! settings that BroadwayNative cannot honour (`jit = true`,
//! `interpreter_fallback = false`, other back ends) are errors.

use serde::Deserialize;
use std::fmt;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "configuration error: {}", self.0)
    }
}

impl std::error::Error for ConfigError {}

/// Apple targets the AOT output can be built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Target {
    #[serde(rename = "aarch64-apple-ios")]
    Ios,
    #[serde(rename = "aarch64-apple-ios-sim")]
    IosSimulator,
    #[serde(rename = "aarch64-apple-darwin")]
    MacOs,
}

impl Target {
    pub fn triple(self) -> &'static str {
        match self {
            Target::Ios => "aarch64-apple-ios",
            Target::IosSimulator => "aarch64-apple-ios-sim",
            Target::MacOs => "aarch64-apple-darwin",
        }
    }
    /// SDK name for `xcrun --sdk`.
    pub fn sdk(self) -> &'static str {
        match self {
            Target::Ios => "iphoneos",
            Target::IosSimulator => "iphonesimulator",
            Target::MacOs => "macosx",
        }
    }
    pub fn from_triple(s: &str) -> Option<Self> {
        Some(match s {
            "aarch64-apple-ios" => Target::Ios,
            "aarch64-apple-ios-sim" => Target::IosSimulator,
            "aarch64-apple-darwin" => Target::MacOs,
            _ => return None,
        })
    }
    /// Target triple for Apple's clang.
    pub fn clang_target(self) -> &'static str {
        match self {
            Target::Ios => "arm64-apple-ios15.0",
            Target::IosSimulator => "arm64-apple-ios15.0-simulator",
            Target::MacOs => "arm64-apple-macos12.0",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum Region {
    #[serde(rename = "EUR")]
    Eur,
    #[serde(rename = "USA")]
    Usa,
    #[serde(rename = "JPN")]
    Jpn,
    #[serde(rename = "KOR")]
    Kor,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBuild {
    target: Target,
    #[serde(default = "default_opt")]
    optimization: u32,
    #[serde(default)]
    include_system_menu: bool,
    #[serde(default)]
    include_shared_modules: bool,
    #[serde(default = "yes")]
    interpreter_fallback: bool,
    #[serde(default)]
    output: Option<PathBuf>,
    #[serde(default)]
    max_regions_per_module: Option<usize>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSystem {
    nand_path: Option<PathBuf>,
    system_menu_version: Option<String>,
    region: Option<Region>,
    /// File with the 16-byte Wii common key (user supplied, never bundled).
    common_key: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCompiler {
    #[serde(default = "default_backend")]
    backend: String,
    #[serde(default = "default_mode")]
    mode: String,
    #[serde(default)]
    jit: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGame {
    name: String,
    path: PathBuf,
    #[serde(default = "yes")]
    enabled: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    build: RawBuild,
    #[serde(default)]
    system: RawSystem,
    compiler: Option<RawCompiler>,
    #[serde(default)]
    games: Vec<RawGame>,
}

fn default_opt() -> u32 {
    2
}
fn yes() -> bool {
    true
}
fn default_backend() -> String {
    "aarch64".into()
}
fn default_mode() -> String {
    "hybrid-aot".into()
}

/// A game entry with its path resolved relative to the config file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    pub name: String,
    pub path: PathBuf,
    pub enabled: bool,
}

/// Validated configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub target: Target,
    pub optimization: u32,
    pub include_system_menu: bool,
    pub include_shared_modules: bool,
    pub output: PathBuf,
    pub max_regions_per_module: usize,
    pub nand_path: Option<PathBuf>,
    pub system_menu_version: Option<String>,
    pub region: Option<Region>,
    pub common_key: Option<PathBuf>,
    pub games: Vec<Game>,
}

impl Config {
    /// Parses `text`; relative paths are resolved against `base_dir`.
    pub fn parse(text: &str, base_dir: &Path) -> Result<Self, ConfigError> {
        let raw: RawConfig = toml::from_str(text).map_err(|e| ConfigError(e.to_string()))?;
        if let Some(c) = &raw.compiler {
            if c.jit {
                return Err(ConfigError(
                    "compiler.jit = true is not supported: iOS forbids runtime code generation; \
                     BroadwayNative only supports hybrid AOT + interpreter"
                        .into(),
                ));
            }
            if c.backend != "aarch64" {
                return Err(ConfigError(format!(
                    "unknown compiler.backend `{}` (only `aarch64`)",
                    c.backend
                )));
            }
            if c.mode != "hybrid-aot" {
                return Err(ConfigError(format!(
                    "unknown compiler.mode `{}` (only `hybrid-aot`)",
                    c.mode
                )));
            }
        }
        if !raw.build.interpreter_fallback {
            return Err(ConfigError(
                "build.interpreter_fallback = false is not supported: AOT coverage is never complete \
                 (dynamic code, unsupported instructions), so the interpreter is always required"
                    .into(),
            ));
        }
        if raw.build.optimization > 2 {
            return Err(ConfigError(format!(
                "build.optimization must be 0, 1 or 2 (got {})",
                raw.build.optimization
            )));
        }
        let resolve = |p: PathBuf| if p.is_absolute() { p } else { base_dir.join(p) };
        let mut names = std::collections::HashSet::new();
        for g in &raw.games {
            if g.name.trim().is_empty() {
                return Err(ConfigError("a [[games]] entry has an empty name".into()));
            }
            if !names.insert(g.name.clone()) {
                return Err(ConfigError(format!("duplicate game name `{}`", g.name)));
            }
        }
        Ok(Config {
            target: raw.build.target,
            optimization: raw.build.optimization,
            include_system_menu: raw.build.include_system_menu,
            include_shared_modules: raw.build.include_shared_modules,
            output: resolve(
                raw.build
                    .output
                    .unwrap_or_else(|| PathBuf::from("build-output")),
            ),
            max_regions_per_module: raw.build.max_regions_per_module.unwrap_or(100_000),
            nand_path: raw.system.nand_path.map(resolve),
            system_menu_version: raw.system.system_menu_version,
            region: raw.system.region,
            common_key: raw.system.common_key.map(resolve),
            games: raw
                .games
                .into_iter()
                .map(|g| Game {
                    name: g.name,
                    path: resolve(g.path),
                    enabled: g.enabled,
                })
                .collect(),
        })
    }

    /// Reads and parses a configuration file.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigError(format!("cannot read {}: {e}", path.display())))?;
        Self::parse(&text, path.parent().unwrap_or(Path::new(".")))
    }

    pub fn enabled_games(&self) -> impl Iterator<Item = &Game> {
        self.games.iter().filter(|g| g.enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = include_str!("../../../config/wiinative.example.toml");

    #[test]
    fn example_config_parses() {
        let c = Config::parse(EXAMPLE, Path::new("/proj")).unwrap();
        assert_eq!(c.target, Target::Ios);
        assert_eq!(c.optimization, 2);
        assert_eq!(c.region, Some(Region::Eur));
        assert_eq!(c.games[0].path, PathBuf::from("/proj/games/example.iso"));
        assert_eq!(c.output, PathBuf::from("/proj/build-output"));
    }

    #[test]
    fn brief_config_parses() {
        let text = r#"
[build]
target = "aarch64-apple-ios"
optimization = 2
include_system_menu = true
include_shared_modules = true
interpreter_fallback = true
[system]
system_menu_version = "4.3"
region = "EUR"
[compiler]
backend = "aarch64"
mode = "hybrid-aot"
jit = false
[[games]]
name = "A"
path = "games/a.iso"
enabled = true
[[games]]
name = "B"
path = "/abs/b.wbfs"
enabled = false
"#;
        let c = Config::parse(text, Path::new("/p")).unwrap();
        assert_eq!(c.enabled_games().count(), 1);
        assert_eq!(c.games[1].path, PathBuf::from("/abs/b.wbfs"));
    }

    fn err(text: &str) -> String {
        Config::parse(text, Path::new(".")).unwrap_err().0
    }

    #[test]
    fn rejects_unsupported_settings() {
        let b = "[build]\ntarget = \"aarch64-apple-ios\"\n";
        assert!(err(&format!("{b}[compiler]\njit = true\n")).contains("jit"));
        assert!(err(&format!("{b}[compiler]\nbackend = \"x86\"\n")).contains("backend"));
        assert!(
            err("[build]\ntarget = \"aarch64-apple-ios\"\ninterpreter_fallback = false\n")
                .contains("interpreter")
        );
        assert!(
            err("[build]\ntarget = \"aarch64-apple-ios\"\noptimization = 7\n")
                .contains("optimization")
        );
        assert!(err("[build]\ntarget = \"x86_64-pc-windows\"\n").contains("target"));
        assert!(err(&format!("{b}typo_key = 1\n")).contains("typo_key"));
        assert!(err(&format!(
            "{b}[[games]]\nname=\"x\"\npath=\"a\"\n[[games]]\nname=\"x\"\npath=\"b\"\n"
        ))
        .contains("duplicate"));
    }
}
