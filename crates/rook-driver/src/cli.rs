// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed CLI flag and subcommand parsers for `rook` and `rook-fc1` (`rook-driver::cli`).
//!
//! Mirrors LLVM Flang's `flang` user driver vs `flang -fc1` developer frontend split, parsing raw
//! `argv` slices into validated [`RookCommand`] and [`Fc1Options`] values without panics.

use rook_codegen::{
    CrtLinkage, OptLevel, SimdIsaTier, TargetConfig, WasmOptConfig, WasmOptProfile,
};
use rook_core::RLanguageVersion;
use rook_error::{RookError, RookResult};
use std::path::PathBuf;

/// Strongly-typed WebAssembly ISA feature preset selectable via `--wasm-features`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WasmFeaturesPreset {
    /// Portable scalar WebAssembly MVP (`--wasm-features mvp`).
    Mvp,
    /// IEEE-deterministic 128-bit WebAssembly `SIMD128` (`--wasm-features simd128`).
    #[default]
    Simd128,
    /// High-throughput `Relaxed-SIMD` + `Tail-Call` (`--wasm-features relaxed-simd`).
    RelaxedSimd,
    /// Shared-memory `SharedArrayBuffer` / `wasi-threads` + `SIMD128` (`--wasm-features threads`).
    Threads,
}

impl WasmFeaturesPreset {
    /// Parses `--wasm-features <mvp|simd128|relaxed-simd|threads>`.
    ///
    /// # Arguments
    /// * `raw` - CLI flag value.
    ///
    /// # Returns
    /// Validated [`WasmFeaturesPreset`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) on unrecognized feature preset.
    pub fn from_cli_str(raw: &str) -> RookResult<Self> {
        if raw.eq_ignore_ascii_case("mvp") {
            Ok(Self::Mvp)
        } else if raw.eq_ignore_ascii_case("simd128") {
            Ok(Self::Simd128)
        } else if raw.eq_ignore_ascii_case("relaxed-simd") {
            Ok(Self::RelaxedSimd)
        } else if raw.eq_ignore_ascii_case("threads") {
            Ok(Self::Threads)
        } else {
            Err(RookError::UnsupportedTargetSpec {
                flag: "--wasm-features",
                value: raw.to_owned(),
                supported: "mvp, simd128, relaxed-simd, threads",
            })
        }
    }

    /// Maps this preset to its canonical `--target-cpu` identifier for WebAssembly triples.
    ///
    /// # Returns
    /// Static CPU tier name.
    #[must_use]
    pub const fn as_cpu_tier_str(self) -> &'static str {
        match self {
            Self::Mvp => "mvp",
            Self::Simd128 => "simd128",
            Self::RelaxedSimd => "relaxed-simd",
            Self::Threads => "threads-simd128",
        }
    }

    /// Maps this preset to its [`SimdIsaTier`] for `wasm-opt` feature selection.
    ///
    /// # Returns
    /// Corresponding [`SimdIsaTier`].
    #[must_use]
    pub const fn as_simd_tier(self) -> SimdIsaTier {
        match self {
            Self::Mvp => SimdIsaTier::WasmMvpScalar,
            Self::Simd128 => SimdIsaTier::WasmSimd128,
            Self::RelaxedSimd => SimdIsaTier::WasmRelaxedSimd128,
            Self::Threads => SimdIsaTier::WasmThreadsSimd128,
        }
    }
}

/// WebAssembly `.wasm` emission backend selectable via `--wasm-linker <auto|pure|clang>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WasmLinkerMode {
    /// Pure-Rust direct `.wasm` emitter on freestanding WASM targets (external `clang` on WASI).
    #[default]
    AutoPureRust,
    /// Force external `clang` / `wasi-sdk` / `wasm-ld` AOT linker invocation.
    ExternalClang,
}

impl WasmLinkerMode {
    /// Parses `--wasm-linker <auto|pure|clang>`.
    ///
    /// # Arguments
    /// * `raw` - CLI flag value.
    ///
    /// # Returns
    /// Validated [`WasmLinkerMode`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) on unrecognized value.
    pub fn from_cli_str(raw: &str) -> RookResult<Self> {
        if raw.eq_ignore_ascii_case("auto") || raw.eq_ignore_ascii_case("pure") {
            Ok(Self::AutoPureRust)
        } else if raw.eq_ignore_ascii_case("clang") {
            Ok(Self::ExternalClang)
        } else {
            Err(RookError::UnsupportedTargetSpec {
                flag: "--wasm-linker",
                value: raw.to_owned(),
                supported: "auto, pure, clang",
            })
        }
    }
}

/// Optional CLI target triple, microarchitecture CPU, MSVC CRT, and WebAssembly overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TargetOverrides {
    /// Optional `--target <triple>` override (`None` selects [`TargetConfig::host`]).
    pub triple: Option<String>,
    /// Optional `--target-cpu <cpu>` override (`"native"`, `"x86-64-v2"`, `"x86-64-v3"`, `"x86-64-v4"`, `"oryon-1"`, etc.).
    pub cpu: Option<String>,
    /// Windows `MSVC` CRT linkage mode (`--msvc-crt <md|mt>`, defaults to [`CrtLinkage::DynamicMd`]).
    pub crt_linkage: CrtLinkage,
    /// Optional Binaryen `--wasm-opt <none|auto|O3|O4|Oz>` superoptimizer override.
    pub wasm_opt: Option<(WasmOptConfig, WasmOptProfile)>,
    /// Optional `--wasm-features <mvp|simd128|relaxed-simd|threads>` preset.
    pub wasm_features: Option<WasmFeaturesPreset>,
    /// WebAssembly emission backend (`--wasm-linker <auto|pure|clang>`).
    pub wasm_linker: WasmLinkerMode,
    /// Selected R 4.0–4.6 language standard (`--std <r4.0..r4.6>`, defaults to [`RLanguageVersion::R4_6`]).
    pub lang_version: RLanguageVersion,
}

impl TargetOverrides {
    /// Resolves these CLI overrides into a validated [`TargetConfig`].
    ///
    /// # Returns
    /// Resolved [`TargetConfig`].
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) if `self.triple` or `self.cpu` is unrecognized.
    pub fn resolve(&self) -> RookResult<TargetConfig> {
        let effective_cpu = self
            .cpu
            .as_deref()
            .or_else(|| self.wasm_features.map(WasmFeaturesPreset::as_cpu_tier_str));
        TargetConfig::from_cli_overrides(self.triple.as_deref(), effective_cpu, self.crt_linkage)
    }

    /// Returns the effective `(WasmOptConfig, WasmOptProfile)` for post-link `.wasm` optimization.
    ///
    /// # Returns
    /// Configured or default `(AutoIfAvailable, SpeedO3)` pair.
    #[must_use]
    pub fn resolved_wasm_opt(&self) -> (WasmOptConfig, WasmOptProfile) {
        self.wasm_opt
            .clone()
            .unwrap_or((WasmOptConfig::AutoIfAvailable, WasmOptProfile::SpeedO3))
    }

    /// Returns the effective WebAssembly [`SimdIsaTier`] for `wasm-opt` feature flags.
    ///
    /// # Returns
    /// Selected [`SimdIsaTier`] (defaulting to [`SimdIsaTier::WasmSimd128`]).
    #[must_use]
    pub fn resolved_wasm_simd_tier(&self) -> SimdIsaTier {
        self.wasm_features
            .map_or(SimdIsaTier::WasmSimd128, WasmFeaturesPreset::as_simd_tier)
    }
}

/// Optimization stage selector for `rook-fc1` IR emission (`--emit-hlrir` vs `--opt-hlrir`,
/// `--emit-rir` vs `--opt-rir`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassStage {
    /// Emit verified IR prior to pass optimization (`--emit-hlrir` / `--emit-rir`).
    Raw,
    /// Emit verified IR after running optimization passes (`--opt-hlrir` / `--opt-rir`).
    Optimized,
}

/// Pipeline inspection stage requested from `rook-fc1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fc1Action {
    /// `--emit-tokens`: Lossless token and trivia dump.
    EmitTokens,
    /// `--emit-ast`: Canonical S-expression AST dump.
    EmitAst,
    /// `--unparse`: Canonical minimal-parenthesis (or `--lossless` trivia-preserving) R source.
    Unparse {
        /// When `true` (`--lossless`), emits trivia-preserving lossless source text.
        lossless: bool,
    },
    /// `--emit-sema`: Scope graph, purity, primitive guards, strictness, and lattice summary.
    EmitSema,
    /// `--emit-hlrir` / `--opt-hlrir`: Textual `.hlrir` SSA assembly before/after optimization.
    EmitHlrir {
        /// Raw vs pass-optimized `HLRIR` stage.
        stage: PassStage,
    },
    /// `--emit-rir` / `--opt-rir`: Bufferized & loop-versioned `.rir` assembly before/after COW opt.
    EmitRir {
        /// Raw vs pass-optimized `RIR` stage.
        stage: PassStage,
    },
    /// `--emit-mlir`: Lowered and optimized upstream MLIR dialects.
    EmitMlir,
    /// `--emit-llvm`: Target-configured opaque-pointer LLVM IR (`.ll`).
    EmitLlvm,
    /// `--emit-asm`: Native target assembly (`.s` / `.asm`).
    EmitAsm,
    /// `--emit-wat`: Pure-Rust WebAssembly Text Format (`.wat`).
    EmitWat,
    /// `--emit-wasm`: Pure-Rust WebAssembly binary module (`.wasm`, written to `-o <path>` when given).
    EmitWasm,
}

/// Validated `rook-fc1` developer frontend invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fc1Options {
    /// When `true` (`--version` / `-V`), prints compiler version & target metadata and exits.
    pub version_only: bool,
    /// Pipeline inspection action to perform.
    pub action: Fc1Action,
    /// Input `.R`, `.hlrir`, or `.rir` file path (empty when `version_only` is `true`).
    pub input: PathBuf,
    /// Optional output path (`-o <out.wasm>`) used by `--emit-wasm`.
    pub output: Option<PathBuf>,
    /// Optimization tier (`-O0`..`-O3`, defaults to `OptLevel::O3`).
    pub opt_level: OptLevel,
    /// Optional `--target`, `--target-cpu`, `--msvc-crt`, and `--wasm-*` overrides.
    pub target: TargetOverrides,
}

/// Startup and history configuration flags for `rook repl` (`--vanilla`, `--no-init-file`, `--no-environ`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ReplInitOptions {
    /// Skip reading `.Renviron` and `HOME/.Renviron` on startup (`--no-environ` or `--vanilla`).
    pub no_environ: bool,
    /// Skip executing `.Rprofile` and `HOME/.Rprofile` on startup (`--no-init-file` or `--vanilla`).
    pub no_init_file: bool,
    /// Skip restoring and saving `.rook_history` (`--vanilla`).
    pub no_history: bool,
}

impl ReplInitOptions {
    /// Constructs `--vanilla` options disabling `.Renviron`, `.Rprofile`, and `.rook_history`.
    ///
    /// # Returns
    /// [`ReplInitOptions`] with all startup/shutdown file hooks disabled.
    #[must_use]
    pub const fn vanilla() -> Self {
        Self {
            no_environ: true,
            no_init_file: true,
            no_history: true,
        }
    }
}

/// Output mode for `rook fmt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FmtMode {
    /// Print canonically formatted R source to standard output.
    PrintStdout,
    /// Overwrite the input `.R` file in place (`-w` / `--write`).
    WriteInPlace,
    /// Verify the input `.R` file is already canonically formatted (`--check`).
    CheckFormatted,
}

/// Validated `rook pkg` package manager subcommand (`build`, `install`, `check`, `lock`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PkgCommand {
    /// `rook pkg build <dir> [-o <pkg_ver.rookpkg>] [-O0|-O1|-O2|-O3]`:
    /// Compiles `Collate`-ordered `R/*.R` files into a pre-verified `.rookpkg` (`ROOKPKG\x01`) archive.
    Build {
        /// Source package directory path.
        pkg_dir: PathBuf,
        /// Optional destination `.rookpkg` path (`None` emits `<pkg>_<ver>.rookpkg`).
        output: Option<PathBuf>,
        /// Bytecode optimization tier (`-O0`..`-O3`).
        opt_level: OptLevel,
    },
    /// `rook pkg install <path_or_archive> [--lib <dir>]`:
    /// Installs a source package directory or `.rookpkg` archive into `<lib>/<pkg>/`.
    Install {
        /// Source package directory or `.rookpkg` file path.
        source: PathBuf,
        /// Optional target library directory (`--lib <dir>`, defaulting to `.rook_lib`).
        lib_dir: Option<PathBuf>,
    },
    /// `rook pkg check <dir> [--strict-r46] [--lib <dir>]`:
    /// Validates `DESCRIPTION`, `NAMESPACE`, `rook-sema` undefined globals, 100% docs, `\examples{}`, and `tests/*.R`.
    Check {
        /// Source package directory path.
        pkg_dir: PathBuf,
        /// When `true` (`--strict-r46`), enforces R 4.6 best-practice static lints (`E1003`).
        strict_r46: bool,
        /// Optional extra library search directory (`--lib <dir>`).
        lib_dir: Option<PathBuf>,
    },
    /// `rook pkg lock <dir> [-o <rook.lock>] [--lib <dir>]`:
    /// Resolves transitive `Depends` / `Imports` manifests and emits a deterministic `rook.lock` file.
    Lock {
        /// Source package directory path.
        pkg_dir: PathBuf,
        /// Optional output lockfile path (`None` writes `<dir>/rook.lock`).
        output: Option<PathBuf>,
        /// Optional extra library search directory (`--lib <dir>`).
        lib_dir: Option<PathBuf>,
    },
}

/// Validated `rook build-shlib` (`R CMD SHLIB` clean-room counterpart) invocation options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildShlibOptions {
    /// Ordered C23, C++20, and/or Fortran source file paths.
    pub sources: Vec<PathBuf>,
    /// Optional explicit output `.so` / `.dylib` / `.dll` path (`-o <path>`).
    pub output: Option<PathBuf>,
    /// Extra header search directories (`-I <dir>`).
    pub include_dirs: Vec<PathBuf>,
    /// Extra library search directories (`-L <dir>`).
    pub lib_dirs: Vec<PathBuf>,
    /// Extra linked library names (`-l <lib>`).
    pub libs: Vec<String>,
    /// Compiler optimization level (`-O0`..`-O3`).
    pub opt_level: OptLevel,
    /// Optional `--target`, `--target-cpu`, and `--msvc-crt` overrides.
    pub target: TargetOverrides,
}

/// Validated user-facing `rook` CLI subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RookCommand {
    /// `rook --version` / `rook -V`: Print version, host triple, and default SIMD microarchitecture.
    Version,
    /// `rook build [--portable] <file.R> -o <bin|out.rookb>`: Ahead-of-Time native binary or portable `.rookb` compilation.
    Build {
        /// Input `.R` script path.
        input: PathBuf,
        /// Destination executable or `.rookb` bundle path (`-o <path>`).
        output: PathBuf,
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Target triple, CPU, and MSVC CRT overrides.
        target: TargetOverrides,
        /// Emit a standalone OS/CPU-independent `.rookb` (`ROOKAOT\x02`) bytecode bundle.
        portable: bool,
    },
    /// `rook run <file.R> [-O0|-O1|-O2|-O3] [--target <t>] [--target-cpu <c>] [-- args...]`: ORC JIT compile and execute in-process.
    Run {
        /// Input `.R` script path.
        input: PathBuf,
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Target triple and CPU overrides for JIT preparation.
        target: TargetOverrides,
        /// Trailing script arguments following `--` (`commandArgs()`).
        trailing_args: Vec<String>,
    },
    /// `rook check [--strict-r46] [--std <r4.0..r4.6>] <file.R>`: Fast static syntax, lexical scope, purity, lattice, and optional R 4.6 best-practice verification.
    Check {
        /// Input `.R` script path.
        input: PathBuf,
        /// When `true` (`--strict-r46`), enforces R 4.6 best-practice static lint rules (`E1003`).
        strict_r46: bool,
        /// Selected R 4.0–4.6 language standard (`--std <r4.0..r4.6>`, defaults to [`RLanguageVersion::R4_6`]).
        lang_version: RLanguageVersion,
    },
    /// `rook fmt [-w|--write|--check] <file.R>`: Canonical R source formatting via `rook-unparser`.
    Fmt {
        /// Input `.R` script path.
        input: PathBuf,
        /// Formatting output/verification mode.
        mode: FmtMode,
    },
    /// `rook repl [-O0|-O1|-O2|-O3] [--vanilla] [--no-init-file] [--no-environ]`:
    /// Interactive multi-line JIT REPL maintaining persistent `.GlobalEnv` and history.
    Repl {
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Startup and shutdown initialization flags.
        init_opts: ReplInitOptions,
    },
    /// `rook exec-bundle [<bundle.rookb>] [-O0|-O1|-O2|-O3] [-- args...]`: Execute a pre-lowered `ROOKAOT` bundle from disk or `stdin`.
    ExecBundle {
        /// Optional path to a `.rookb` bundle file (`None` reads from `stdin`).
        input: Option<PathBuf>,
        /// Optimization level (`-O0`..`-O3`).
        opt_level: OptLevel,
        /// Trailing script arguments following `--` (`commandArgs()`).
        trailing_args: Vec<String>,
    },
    /// `rook pkg <build|install|check|lock> ...`: Clean-room R 4.6 package build, install, QA check, and lockfile manager.
    Pkg(
        /// Parsed package subcommand payload.
        PkgCommand,
    ),
    /// `rook build-shlib <src.c|cpp|f90> [...] [-o <out.{so,dylib,dll}>] [-I <dir>] [-L <dir>] [-l <lib>]`:
    /// Compiles foreign C23/C++/Fortran extension sources against `rook_ext.h` into a shared object.
    BuildShlib(
        /// Parsed shared-library compilation options.
        BuildShlibOptions,
    ),
    /// `rook lsp [--strict-r46]`:
    /// Runs the `JSON-RPC` 2.0 Language Server Protocol server over `stdio`.
    Lsp {
        /// When `true` (`--strict-r46`), elevates R 4.6 best-practice lints (`E1003`) to `Error` severity.
        strict_r46: bool,
    },
    /// `rook doc <pkg_or_file.R> [-o <dir>]`:
    /// Generates `.Rd` manual pages and Markdown API reference docs from `#'` docblocks, enforcing 100% `@param`/`@returns` coverage.
    Doc {
        /// Package directory or `.R` script path.
        target: PathBuf,
        /// Optional destination directory (`-o <dir>`).
        output: Option<PathBuf>,
    },
}

/// Constructs a structured driver CLI diagnostic error.
///
/// # Arguments
/// * `tool` - CLI driver name (`"rook"` or `"rook-fc1"`).
/// * `message` - Human-readable error explanation.
///
/// # Returns
/// [`RookError::ToolQualityGate`] carrying `tool` and `message`.
#[must_use]
pub fn driver_err(tool: &'static str, message: impl Into<String>) -> RookError {
    RookError::ToolQualityGate {
        tool,
        message: message.into(),
    }
}

/// Matches `-O0`..`-O3` optimization flags without fallible branches.
///
/// # Arguments
/// * `tok` - Candidate CLI token.
///
/// # Returns
/// `Some(OptLevel)` for `-O0`..`-O3`, otherwise `None`.
#[must_use]
fn match_opt_flag(tok: &str) -> Option<OptLevel> {
    match tok {
        "-O0" => Some(OptLevel::O0),
        "-O1" => Some(OptLevel::O1),
        "-O2" => Some(OptLevel::O2),
        "-O3" => Some(OptLevel::O3),
        _ => None,
    }
}

/// Consumes a `--target`, `--target-cpu`, or `--msvc-crt` two-token flag pair from `tokens` at `idx`.
///
/// # Arguments
/// * `tool` - CLI driver name (`"rook"` or `"rook-fc1"`).
/// * `tok` - Current flag token (`tokens[idx]`).
/// * `tokens` - Full slice of CLI tokens.
/// * `idx` - Current token index.
/// * `overrides` - Mutable [`TargetOverrides`] accumulator.
///
/// # Returns
/// `Ok(Some(next_idx))` when `tok` was a target flag, `Ok(None)` when unrelated.
///
/// # Errors
/// Returns [`RookError`] on missing flag argument or invalid `--msvc-crt` value.
fn try_parse_target_flag(
    tool: &'static str,
    tok: &str,
    tokens: &[String],
    idx: usize,
    overrides: &mut TargetOverrides,
) -> RookResult<Option<usize>> {
    let flag_kind = match tok {
        "--target" => 1_u8,
        "--target-cpu" => 2_u8,
        "--msvc-crt" => 3_u8,
        "--wasm-opt" => 4_u8,
        "--wasm-features" => 5_u8,
        "--wasm-linker" => 6_u8,
        "--std" | "--r-version" => 7_u8,
        _ => return Ok(None),
    };
    let val_idx = idx.saturating_add(1);
    let Some(val) = tokens.get(val_idx) else {
        return Err(driver_err(tool, format!("flag '{tok}' requires a value")));
    };
    match flag_kind {
        1 => overrides.triple = Some(val.clone()),
        2 => overrides.cpu = Some(val.clone()),
        3 => overrides.crt_linkage = CrtLinkage::from_cli_str(val)?,
        4 => overrides.wasm_opt = Some(WasmOptProfile::parse_cli_mode(val)?),
        5 => overrides.wasm_features = Some(WasmFeaturesPreset::from_cli_str(val)?),
        6 => overrides.wasm_linker = WasmLinkerMode::from_cli_str(val)?,
        _ => overrides.lang_version = RLanguageVersion::from_token(val)?,
    }
    Ok(Some(idx.saturating_add(2)))
}

/// Matches a `rook-fc1` `--emit-*` / `--opt-*` / `--unparse` action token.
///
/// # Arguments
/// * `tok` - Candidate CLI flag string.
///
/// # Returns
/// `Some(Fc1Action)` when `tok` is an emit action flag, else `None`.
#[must_use]
fn match_fc1_emit_action(tok: &str) -> Option<Fc1Action> {
    match tok {
        "--emit-tokens" => Some(Fc1Action::EmitTokens),
        "--emit-ast" => Some(Fc1Action::EmitAst),
        "--unparse" => Some(Fc1Action::Unparse { lossless: false }),
        "--emit-sema" => Some(Fc1Action::EmitSema),
        "--emit-hlrir" => Some(Fc1Action::EmitHlrir {
            stage: PassStage::Raw,
        }),
        "--opt-hlrir" => Some(Fc1Action::EmitHlrir {
            stage: PassStage::Optimized,
        }),
        "--emit-rir" => Some(Fc1Action::EmitRir {
            stage: PassStage::Raw,
        }),
        "--opt-rir" => Some(Fc1Action::EmitRir {
            stage: PassStage::Optimized,
        }),
        "--emit-mlir" => Some(Fc1Action::EmitMlir),
        "--emit-llvm" => Some(Fc1Action::EmitLlvm),
        "--emit-asm" => Some(Fc1Action::EmitAsm),
        "--emit-wat" => Some(Fc1Action::EmitWat),
        "--emit-wasm" => Some(Fc1Action::EmitWasm),
        _ => None,
    }
}

/// Parses `rook-fc1` arguments (including `argv[0]`) into a strongly-typed [`Fc1Options`].
///
/// # Arguments
/// * `args` - Full command-line argument slice starting with `argv[0]`.
///
/// # Returns
/// Validated [`Fc1Options`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] or [`RookError::UnsupportedTargetSpec`] on unknown, conflicting, or missing flags/inputs.
pub fn parse_fc1_args(args: &[String]) -> RookResult<Fc1Options> {
    let rest = args.get(1..).unwrap_or_default();
    let mut action: Option<Fc1Action> = None;
    let mut lossless = false;
    let mut opt_level = OptLevel::O3;
    let mut target = TargetOverrides::default();
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut idx: usize = 0;

    while let Some(arg) = rest.get(idx) {
        if matches!(arg.as_str(), "--version" | "-V") {
            return Ok(Fc1Options {
                version_only: true,
                action: Fc1Action::EmitTokens,
                input: PathBuf::new(),
                output: None,
                opt_level,
                target,
            });
        }
        if let Some(next_idx) = try_parse_target_flag("rook-fc1", arg, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(arg) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        if let Some(next_act) = match_fc1_emit_action(arg) {
            if action.is_some() {
                return Err(driver_err("rook-fc1", "multiple emit actions supplied"));
            }
            action = Some(next_act);
            idx = idx.saturating_add(1);
            continue;
        }
        match arg.as_str() {
            "--lossless" => lossless = true,
            "-o" => {
                let next_idx = idx.saturating_add(1);
                let Some(out_str) = rest.get(next_idx) else {
                    return Err(driver_err(
                        "rook-fc1",
                        "flag '-o' requires an output file path",
                    ));
                };
                output = Some(PathBuf::from(out_str));
                idx = idx.saturating_add(2);
                continue;
            }
            flag if flag.starts_with('-') => {
                return Err(driver_err(
                    "rook-fc1",
                    format!("unknown rook-fc1 flag '{flag}'"),
                ));
            }
            path_str => {
                if input.is_some() {
                    return Err(driver_err(
                        "rook-fc1",
                        "multiple input files supplied to rook-fc1",
                    ));
                }
                input = Some(PathBuf::from(path_str));
            }
        }
        idx = idx.saturating_add(1);
    }

    let Some(mut resolved_action) = action else {
        return Err(driver_err(
            "rook-fc1",
            "rook-fc1 requires an emit action (--emit-tokens, --emit-ast, --unparse, --emit-sema, --emit-hlrir, --opt-hlrir, --emit-rir, --opt-rir, --emit-mlir, --emit-llvm, --emit-asm)",
        ));
    };
    let Some(input_path) = input else {
        return Err(driver_err(
            "rook-fc1",
            "rook-fc1 requires an input source file",
        ));
    };
    if let Fc1Action::Unparse { lossless: l_slot } = &mut resolved_action {
        *l_slot = lossless;
    }

    Ok(Fc1Options {
        version_only: false,
        action: resolved_action,
        input: input_path,
        output,
        opt_level,
        target,
    })
}

/// Parses user-facing `rook` CLI arguments (including `argv[0]`) into a [`RookCommand`].
///
/// # Arguments
/// * `args` - Full command-line argument slice starting with `argv[0]`.
///
/// # Returns
/// Validated [`RookCommand`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] or [`RookError::UnsupportedTargetSpec`] on missing subcommands, invalid flags, or missing paths.
pub fn parse_rook_args(args: &[String]) -> RookResult<RookCommand> {
    let Some(sub) = args.get(1).map(String::as_str) else {
        return Err(driver_err(
            "rook",
            "usage: rook <build|run|check|fmt|repl|--version> [options] [file.R]",
        ));
    };
    let rest = args.get(2..).unwrap_or_default();
    match sub {
        "--version" | "-V" | "version" => Ok(RookCommand::Version),
        "build" => parse_build_subcommand(rest),
        "run" => parse_run_subcommand(rest),
        "check" => parse_check_subcommand(rest),
        "fmt" => parse_fmt_subcommand(rest),
        "repl" => parse_repl_subcommand(rest),
        "exec-bundle" => parse_exec_bundle_subcommand(rest),
        "pkg" => parse_pkg_subcommand(rest).map(RookCommand::Pkg),
        "build-shlib" => parse_build_shlib_subcommand(rest).map(RookCommand::BuildShlib),
        "lsp" => parse_lsp_subcommand(rest),
        "doc" => parse_doc_subcommand(rest),
        other => Err(driver_err(
            "rook",
            format!(
                "unknown rook subcommand '{other}' (expected build, run, check, fmt, repl, or --version)"
            ),
        )),
    }
}

/// Parses `rook build <file.R> -o <bin> [-O0|-O1|-O2|-O3] [--target <t>] [--target-cpu <c>] [--msvc-crt <md|mt>]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook build`.
///
/// # Returns
/// [`RookCommand::Build`].
///
/// # Errors
/// Returns [`RookError`] on missing `<file.R>`, missing `-o <bin>`, or unknown flags.
fn parse_build_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O2;
    let mut target = TargetOverrides::default();
    let mut portable = false;
    let mut idx: usize = 0;

    while let Some(tok) = rest.get(idx) {
        if let Some(next_idx) = try_parse_target_flag("rook", tok, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        match tok.as_str() {
            "--portable" => {
                portable = true;
            }
            "-o" => {
                let next_idx = idx.saturating_add(1);
                let Some(out_str) = rest.get(next_idx) else {
                    return Err(driver_err(
                        "rook",
                        "flag '-o' requires an output executable path",
                    ));
                };
                output = Some(PathBuf::from(out_str));
                idx = idx.saturating_add(2);
                continue;
            }
            flag if flag.starts_with('-') => {
                return Err(driver_err(
                    "rook",
                    format!("unknown 'rook build' flag '{flag}'"),
                ));
            }
            path_str => {
                if input.is_some() {
                    return Err(driver_err(
                        "rook",
                        "multiple input files supplied to 'rook build'",
                    ));
                }
                input = Some(PathBuf::from(path_str));
            }
        }
        idx = idx.saturating_add(1);
    }

    let Some(in_path) = input else {
        return Err(driver_err(
            "rook",
            "'rook build' requires an input <file.R>",
        ));
    };
    let Some(out_path) = output else {
        return Err(driver_err("rook", "'rook build' requires '-o <bin>'"));
    };
    let is_rookb_ext = out_path.extension().and_then(|e| e.to_str()) == Some("rookb");
    Ok(RookCommand::Build {
        input: in_path,
        output: out_path,
        opt_level,
        target,
        portable: portable || is_rookb_ext,
    })
}

/// Parses `rook run <file.R> [-O0|-O1|-O2|-O3] [--target <t>] [--target-cpu <c>] [-- args...]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook run`.
///
/// # Returns
/// [`RookCommand::Run`].
///
/// # Errors
/// Returns [`RookError`] on missing `<file.R>` or unknown flags before `--`.
fn parse_run_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut input: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O2;
    let mut target = TargetOverrides::default();
    let mut trailing_args = Vec::new();
    let mut idx: usize = 0;

    while let Some(tok) = rest.get(idx) {
        if tok == "--" {
            let tail_start = idx.saturating_add(1);
            trailing_args.extend(rest.get(tail_start..).unwrap_or_default().iter().cloned());
            break;
        }
        if let Some(next_idx) = try_parse_target_flag("rook", tok, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook run' flag '{tok}'"),
            ));
        }
        if input.is_some() {
            return Err(driver_err(
                "rook",
                "unexpected positional argument in 'rook run' (pass '--' before script args)",
            ));
        }
        input = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }

    let Some(in_path) = input else {
        return Err(driver_err("rook", "'rook run' requires an input <file.R>"));
    };
    Ok(RookCommand::Run {
        input: in_path,
        opt_level,
        target,
        trailing_args,
    })
}

/// Parses `rook check [--strict-r46] <file.R>`.
///
/// # Arguments
/// * `rest` - Arguments following `rook check`.
///
/// # Returns
/// [`RookCommand::Check`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] unless `<file.R>` is provided without unknown flags.
fn parse_check_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut strict_r46 = false;
    let mut lang_version = RLanguageVersion::R4_6;
    let mut input: Option<PathBuf> = None;
    let mut idx: usize = 0;
    while let Some(tok) = rest.get(idx) {
        if tok == "--strict-r46" {
            strict_r46 = true;
            idx = idx.saturating_add(1);
        } else if matches!(tok.as_str(), "--std" | "--r-version") {
            let Some(val) = rest.get(idx.saturating_add(1)) else {
                return Err(driver_err("rook", format!("flag '{tok}' requires a value")));
            };
            lang_version = RLanguageVersion::from_token(val)?;
            idx = idx.saturating_add(2);
        } else if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook check' flag '{tok}'"),
            ));
        } else if input.is_some() {
            return Err(driver_err(
                "rook",
                "usage: rook check [--strict-r46] [--std <r4.0..r4.6>] <file.R>",
            ));
        } else {
            input = Some(PathBuf::from(tok));
            idx = idx.saturating_add(1);
        }
    }
    let Some(in_path) = input else {
        return Err(driver_err(
            "rook",
            "usage: rook check [--strict-r46] [--std <r4.0..r4.6>] <file.R>",
        ));
    };
    Ok(RookCommand::Check {
        input: in_path,
        strict_r46,
        lang_version,
    })
}

/// Parses `rook fmt [-w|--write|--check] <file.R>`.
///
/// # Arguments
/// * `rest` - Arguments following `rook fmt`.
///
/// # Returns
/// [`RookCommand::Fmt`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on missing `<file.R>` or unknown flags.
fn parse_fmt_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut mode = FmtMode::PrintStdout;
    let mut input: Option<PathBuf> = None;

    for tok in rest {
        match tok.as_str() {
            "-w" | "--write" => mode = FmtMode::WriteInPlace,
            "--check" => mode = FmtMode::CheckFormatted,
            flag if flag.starts_with('-') => {
                return Err(driver_err(
                    "rook",
                    format!("unknown 'rook fmt' flag '{flag}'"),
                ));
            }
            path_str => {
                if input.is_some() {
                    return Err(driver_err(
                        "rook",
                        "multiple input files supplied to 'rook fmt'",
                    ));
                }
                input = Some(PathBuf::from(path_str));
            }
        }
    }

    let Some(in_path) = input else {
        return Err(driver_err(
            "rook",
            "usage: rook fmt [-w|--write|--check] <file.R>",
        ));
    };
    Ok(RookCommand::Fmt {
        input: in_path,
        mode,
    })
}

/// Parses `rook repl [-O0|-O1|-O2|-O3] [--vanilla] [--no-init-file] [--no-environ]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook repl`.
///
/// # Returns
/// [`RookCommand::Repl`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on unknown flags or unexpected positional arguments.
fn parse_repl_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut opt_level = OptLevel::O2;
    let mut init_opts = ReplInitOptions::default();
    for tok in rest {
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
        } else if tok == "--vanilla" {
            init_opts = ReplInitOptions::vanilla();
        } else if tok == "--no-init-file" {
            init_opts.no_init_file = true;
        } else if tok == "--no-environ" {
            init_opts.no_environ = true;
        } else {
            return Err(driver_err(
                "rook",
                format!("unexpected 'rook repl' argument '{tok}'"),
            ));
        }
    }
    Ok(RookCommand::Repl {
        opt_level,
        init_opts,
    })
}

/// Parses `rook exec-bundle [<bundle.rookb>] [-O0|-O1|-O2|-O3] [-- args...]`.
///
/// # Arguments
/// * `rest` - Arguments following `rook exec-bundle`.
///
/// # Returns
/// [`RookCommand::ExecBundle`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on unknown flags or multiple bundle file paths before `--`.
fn parse_exec_bundle_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut input: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O2;
    let mut trailing_args = Vec::new();
    for (idx, tok) in rest.iter().enumerate() {
        if tok == "--" {
            let tail_start = idx.saturating_add(1);
            trailing_args.extend(rest.get(tail_start..).unwrap_or_default().iter().cloned());
            break;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook exec-bundle' flag '{tok}'"),
            ));
        }
        if input.is_some() {
            return Err(driver_err(
                "rook",
                "multiple bundle files supplied to 'rook exec-bundle'",
            ));
        }
        input = Some(PathBuf::from(tok));
    }
    Ok(RookCommand::ExecBundle {
        input,
        opt_level,
        trailing_args,
    })
}

/// Parses `rook pkg <build|install|check|lock> ...` arguments into a [`PkgCommand`].
///
/// # Arguments
/// * `rest` - Arguments following `rook pkg`.
///
/// # Returns
/// Validated [`PkgCommand`].
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on missing action, unknown flags, or missing paths.
fn parse_pkg_subcommand(rest: &[String]) -> RookResult<PkgCommand> {
    let Some(action) = rest.first().map(String::as_str) else {
        return Err(driver_err(
            "rook",
            "usage: rook pkg <build|install|check|lock> <dir_or_archive> [options]",
        ));
    };
    let tail = rest.get(1..).unwrap_or_default();
    match action {
        "build" => parse_pkg_build_args(tail),
        "install" => parse_pkg_install_args(tail),
        "check" => parse_pkg_check_args(tail),
        "lock" => parse_pkg_lock_args(tail),
        other => Err(driver_err(
            "rook",
            format!(
                "unknown 'rook pkg' subcommand '{other}' (expected build, install, check, or lock)"
            ),
        )),
    }
}

/// Parses `rook pkg build <dir> [-o <pkg_ver.rookpkg>] [-O0|-O1|-O2|-O3]`.
///
/// # Arguments
/// * `tail` - Tokens following `rook pkg build`.
///
/// # Returns
/// [`PkgCommand::Build`].
///
/// # Errors
/// Rejects missing `<dir>`, missing `-o` path, duplicate positional paths, or unknown flags.
fn parse_pkg_build_args(tail: &[String]) -> RookResult<PkgCommand> {
    let mut pkg_dir: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut opt_level = OptLevel::O3;
    let mut idx: usize = 0;

    while let Some(tok) = tail.get(idx) {
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        if tok == "-o" {
            let val_idx = idx.saturating_add(1);
            let Some(out_str) = tail.get(val_idx) else {
                return Err(driver_err(
                    "rook",
                    "flag '-o' requires an output .rookpkg path",
                ));
            };
            output = Some(PathBuf::from(out_str));
            idx = idx.saturating_add(2);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook pkg build' flag '{tok}'"),
            ));
        }
        if pkg_dir.is_some() {
            return Err(driver_err(
                "rook",
                "multiple package directories supplied to 'rook pkg build'",
            ));
        }
        pkg_dir = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }
    let Some(dir) = pkg_dir else {
        return Err(driver_err(
            "rook",
            "usage: rook pkg build <dir> [-o <pkg_ver.rookpkg>]",
        ));
    };
    Ok(PkgCommand::Build {
        pkg_dir: dir,
        output,
        opt_level,
    })
}

/// Parses `rook pkg install <path_or_archive> [--lib <dir>]`.
///
/// # Arguments
/// * `tail` - Tokens following `rook pkg install`.
///
/// # Returns
/// [`PkgCommand::Install`].
///
/// # Errors
/// Rejects missing `<path_or_archive>`, missing `--lib` argument, duplicate inputs, or unknown flags.
fn parse_pkg_install_args(tail: &[String]) -> RookResult<PkgCommand> {
    let mut source: Option<PathBuf> = None;
    let mut lib_dir: Option<PathBuf> = None;
    let mut idx: usize = 0;

    while let Some(tok) = tail.get(idx) {
        if tok == "--lib" {
            let val_idx = idx.saturating_add(1);
            let Some(lib_str) = tail.get(val_idx) else {
                return Err(driver_err("rook", "flag '--lib' requires a directory path"));
            };
            lib_dir = Some(PathBuf::from(lib_str));
            idx = idx.saturating_add(2);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook pkg install' flag '{tok}'"),
            ));
        }
        if source.is_some() {
            return Err(driver_err(
                "rook",
                "multiple targets supplied to 'rook pkg install'",
            ));
        }
        source = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }
    let Some(src) = source else {
        return Err(driver_err(
            "rook",
            "usage: rook pkg install <path_or_archive> [--lib <dir>]",
        ));
    };
    Ok(PkgCommand::Install {
        source: src,
        lib_dir,
    })
}

/// Parses `rook pkg check <dir> [--strict-r46] [--lib <dir>]`.
///
/// # Arguments
/// * `tail` - Tokens following `rook pkg check`.
///
/// # Returns
/// [`PkgCommand::Check`].
///
/// # Errors
/// Rejects missing `<dir>`, missing `--lib` argument, duplicate inputs, or unknown flags.
fn parse_pkg_check_args(tail: &[String]) -> RookResult<PkgCommand> {
    let mut pkg_dir: Option<PathBuf> = None;
    let mut strict_r46 = false;
    let mut lib_dir: Option<PathBuf> = None;
    let mut idx: usize = 0;

    while let Some(tok) = tail.get(idx) {
        if tok == "--strict-r46" {
            strict_r46 = true;
            idx = idx.saturating_add(1);
            continue;
        }
        if tok == "--lib" {
            let val_idx = idx.saturating_add(1);
            let Some(lib_str) = tail.get(val_idx) else {
                return Err(driver_err("rook", "flag '--lib' requires a directory path"));
            };
            lib_dir = Some(PathBuf::from(lib_str));
            idx = idx.saturating_add(2);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook pkg check' flag '{tok}'"),
            ));
        }
        if pkg_dir.is_some() {
            return Err(driver_err(
                "rook",
                "multiple directories supplied to 'rook pkg check'",
            ));
        }
        pkg_dir = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }
    let Some(dir) = pkg_dir else {
        return Err(driver_err(
            "rook",
            "usage: rook pkg check <dir> [--strict-r46] [--lib <dir>]",
        ));
    };
    Ok(PkgCommand::Check {
        pkg_dir: dir,
        strict_r46,
        lib_dir,
    })
}

/// Parses `rook pkg lock <dir> [-o <rook.lock>] [--lib <dir>]`.
///
/// # Arguments
/// * `tail` - Tokens following `rook pkg lock`.
///
/// # Returns
/// [`PkgCommand::Lock`].
///
/// # Errors
/// Rejects missing `<dir>`, missing `-o`/`--lib` value, duplicate inputs, or unknown flags.
fn parse_pkg_lock_args(tail: &[String]) -> RookResult<PkgCommand> {
    let mut pkg_dir: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut lib_dir: Option<PathBuf> = None;
    let mut idx: usize = 0;

    while let Some(tok) = tail.get(idx) {
        if tok == "-o" {
            let val_idx = idx.saturating_add(1);
            let Some(out_str) = tail.get(val_idx) else {
                return Err(driver_err(
                    "rook",
                    "flag '-o' requires an output lockfile path",
                ));
            };
            output = Some(PathBuf::from(out_str));
            idx = idx.saturating_add(2);
            continue;
        }
        if tok == "--lib" {
            let val_idx = idx.saturating_add(1);
            let Some(lib_str) = tail.get(val_idx) else {
                return Err(driver_err("rook", "flag '--lib' requires a directory path"));
            };
            lib_dir = Some(PathBuf::from(lib_str));
            idx = idx.saturating_add(2);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook pkg lock' flag '{tok}'"),
            ));
        }
        if pkg_dir.is_some() {
            return Err(driver_err(
                "rook",
                "multiple directories supplied to 'rook pkg lock'",
            ));
        }
        pkg_dir = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }
    let Some(dir) = pkg_dir else {
        return Err(driver_err(
            "rook",
            "usage: rook pkg lock <dir> [-o <rook.lock>] [--lib <dir>]",
        ));
    };
    Ok(PkgCommand::Lock {
        pkg_dir: dir,
        output,
        lib_dir,
    })
}

/// Parses `rook build-shlib <src1> [...] [-o <out>] [-I <dir>] [-L <dir>] [-l <lib>] [-O0..-O3] [--target <t>]`.
///
/// # Arguments
/// * `rest` - Tokens following `rook build-shlib`.
///
/// # Returns
/// Validated [`BuildShlibOptions`].
///
/// # Errors
/// Returns [`RookError`] on missing source files, missing flag arguments, or unknown flags.
fn parse_build_shlib_subcommand(rest: &[String]) -> RookResult<BuildShlibOptions> {
    let mut sources = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut include_dirs = Vec::new();
    let mut lib_dirs = Vec::new();
    let mut libs = Vec::new();
    let mut opt_level = OptLevel::O2;
    let mut target = TargetOverrides::default();
    let mut idx: usize = 0;

    while let Some(tok) = rest.get(idx) {
        if let Some(next_idx) = try_parse_target_flag("rook", tok, rest, idx, &mut target)? {
            idx = next_idx;
            continue;
        }
        if let Some(ol) = match_opt_flag(tok) {
            opt_level = ol;
            idx = idx.saturating_add(1);
            continue;
        }
        if tok == "-o" || tok == "-I" || tok == "-L" || tok == "-l" {
            let val_idx = idx.saturating_add(1);
            let Some(val) = rest.get(val_idx) else {
                return Err(driver_err(
                    "rook",
                    format!("flag '{tok}' in 'rook build-shlib' requires a value"),
                ));
            };
            match tok.as_str() {
                "-o" => output = Some(PathBuf::from(val)),
                "-I" => include_dirs.push(PathBuf::from(val)),
                "-L" => lib_dirs.push(PathBuf::from(val)),
                _ => libs.push(val.clone()),
            }
            idx = idx.saturating_add(2);
            continue;
        }
        if let Some(inc) = tok.strip_prefix("-I") {
            include_dirs.push(PathBuf::from(inc));
            idx = idx.saturating_add(1);
            continue;
        }
        if let Some(ldir) = tok.strip_prefix("-L") {
            lib_dirs.push(PathBuf::from(ldir));
            idx = idx.saturating_add(1);
            continue;
        }
        if let Some(lib) = tok.strip_prefix("-l") {
            libs.push(lib.to_owned());
            idx = idx.saturating_add(1);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook build-shlib' flag '{tok}'"),
            ));
        }
        sources.push(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }

    if sources.is_empty() {
        return Err(driver_err(
            "rook",
            "usage: rook build-shlib <src.c|cpp|f90> [...] [-o <out.{so,dylib,dll}>]",
        ));
    }
    Ok(BuildShlibOptions {
        sources,
        output,
        include_dirs,
        lib_dirs,
        libs,
        opt_level,
        target,
    })
}

/// Parses `rook lsp [--strict-r46] [--stdio]`.
///
/// # Arguments
/// * `rest` - Tokens following `rook lsp`.
///
/// # Returns
/// [`RookCommand::Lsp`].
///
/// # Errors
/// Returns [`RookError`] on unknown flags or unexpected positional arguments.
fn parse_lsp_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut strict_r46 = false;
    for tok in rest {
        match tok.as_str() {
            "--strict-r46" => strict_r46 = true,
            "--stdio" => {}
            _ => {
                return Err(driver_err(
                    "rook",
                    format!(
                        "unexpected 'rook lsp' argument '{tok}' (expected --strict-r46 or --stdio)"
                    ),
                ));
            }
        }
    }
    Ok(RookCommand::Lsp { strict_r46 })
}

/// Parses `rook doc <pkg_or_file.R> [-o <dir>]`.
///
/// # Arguments
/// * `rest` - Tokens following `rook doc`.
///
/// # Returns
/// [`RookCommand::Doc`].
///
/// # Errors
/// Returns [`RookError`] on missing `<pkg_or_file.R>`, missing `-o` path, duplicate targets, or unknown flags.
fn parse_doc_subcommand(rest: &[String]) -> RookResult<RookCommand> {
    let mut target: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut idx: usize = 0;

    while let Some(tok) = rest.get(idx) {
        if tok == "-o" {
            let val_idx = idx.saturating_add(1);
            let Some(out_str) = rest.get(val_idx) else {
                return Err(driver_err(
                    "rook",
                    "flag '-o' in 'rook doc' requires an output directory path",
                ));
            };
            output = Some(PathBuf::from(out_str));
            idx = idx.saturating_add(2);
            continue;
        }
        if tok.starts_with('-') {
            return Err(driver_err(
                "rook",
                format!("unknown 'rook doc' flag '{tok}'"),
            ));
        }
        if target.is_some() {
            return Err(driver_err(
                "rook",
                "multiple targets supplied to 'rook doc'",
            ));
        }
        target = Some(PathBuf::from(tok));
        idx = idx.saturating_add(1);
    }

    let Some(target_path) = target else {
        return Err(driver_err(
            "rook",
            "usage: rook doc <pkg_or_file.R> [-o <dir>]",
        ));
    };
    Ok(RookCommand::Doc {
        target: target_path,
        output,
    })
}
