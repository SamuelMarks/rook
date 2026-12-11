// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal WebAssembly AOT toolchain & `wasm-opt` driver (`rook-codegen::wasm_toolchain`).
//!
//! Mirrors `rook-codegen::msvc` with a zero-`#[cfg]` [`WasmProbePort`] trait and [`OsWasmProbe`]
//! adapter so 100% of `wasi-sdk`, system LLVM `clang` + `wasm-ld`, pure-Rust fallback, and
//! `wasm-opt` superoptimizer paths (`E0901`–`E0904`) are deterministically unit-tested on every host.

use crate::context::OptLevel;
use crate::target_spec::SimdIsaTier;
use rook_error::{RookError, RookResult};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Hexagonal host environment & filesystem probe port for WebAssembly toolchain discovery.
pub trait WasmProbePort {
    /// Reads an environment variable (`ROOK_WASI_SDK`, `WASI_SDK_PATH`, `ROOK_CLANG`, `ROOK_WASM_OPT`, etc.).
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// `Some(non_empty_value)` when set and non-empty, else `None`.
    fn read_env(&self, key: &str) -> Option<String>;

    /// Returns `true` when `path` exists as a regular file.
    ///
    /// # Arguments
    /// * `path` - Candidate file path.
    ///
    /// # Returns
    /// `true` if `path` is a file.
    fn is_file(&self, path: &Path) -> bool;

    /// Returns `true` when `path` exists as a directory.
    ///
    /// # Arguments
    /// * `path` - Candidate directory path.
    ///
    /// # Returns
    /// `true` if `path` is a directory.
    fn is_dir(&self, path: &Path) -> bool;

    /// Searches `PATH` for an executable named `exe_name` (trying both `<name>` and `<name>.exe`).
    ///
    /// # Arguments
    /// * `exe_name` - Base executable stem (e.g., `"clang"`, `"wasm-ld"`, `"wasm-opt"`).
    ///
    /// # Returns
    /// `Some(resolved_path)` when found on `PATH`, else `None`.
    fn find_on_path(&self, exe_name: &str) -> Option<PathBuf>;

    /// Probes whether `clang_bin` supports compiling for WebAssembly target `triple`.
    ///
    /// # Arguments
    /// * `clang_bin` - Path to `clang`.
    /// * `triple` - WebAssembly LLVM target triple (`"wasm32-wasip1"`, `"wasm32-unknown-unknown"`, etc.).
    ///
    /// # Returns
    /// `true` when `clang_bin` supports `triple`.
    fn probe_clang_wasm_target(&self, clang_bin: &Path, triple: &str) -> bool;

    /// Executes Binaryen `wasm-opt` at `wasm_opt_bin` with `args`.
    ///
    /// # Arguments
    /// * `wasm_opt_bin` - Path to `wasm-opt`.
    /// * `args` - Full CLI arguments passed to `wasm-opt`.
    ///
    /// # Returns
    /// `Ok(())` on exit code `0`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmOptFailed`] (`E0904`) on spawn failure or non-zero exit status.
    fn run_wasm_opt(&self, wasm_opt_bin: &Path, args: &[String]) -> RookResult<()>;
}

/// Production [`WasmProbePort`] querying the real host OS environment, `PATH`, and processes.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsWasmProbe;

impl WasmProbePort for OsWasmProbe {
    /// Reads `key` via `std::env::var`, filtering empty strings.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// Non-empty string if present.
    fn read_env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.trim().is_empty())
    }

    /// Checks `path.is_file()`.
    ///
    /// # Arguments
    /// * `path` - File path.
    ///
    /// # Returns
    /// `true` when `path` is a file.
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    /// Checks `path.is_dir()`.
    ///
    /// # Arguments
    /// * `path` - Directory path.
    ///
    /// # Returns
    /// `true` when `path` is a directory.
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    /// Scans `PATH` entries for `exe_name` or `<exe_name>.exe`.
    ///
    /// # Arguments
    /// * `exe_name` - Base executable name.
    ///
    /// # Returns
    /// First matching executable path on `PATH`.
    fn find_on_path(&self, exe_name: &str) -> Option<PathBuf> {
        let path_os = std::env::var_os("PATH").unwrap_or_default();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path_os).collect();
        find_exe_in_dirs(exe_name, &dirs)
    }

    /// Invokes `clang_bin --target=<triple> -print-effective-triple` and checks exit status `0`.
    ///
    /// # Arguments
    /// * `clang_bin` - Path to `clang`.
    /// * `triple` - WebAssembly target triple.
    ///
    /// # Returns
    /// `true` if `clang_bin` accepts `--target=<triple>`.
    fn probe_clang_wasm_target(&self, clang_bin: &Path, triple: &str) -> bool {
        Command::new(clang_bin)
            .args([
                format!("--target={triple}"),
                "-print-effective-triple".to_owned(),
            ])
            .output()
            .is_ok_and(|out| out.status.success())
    }

    /// Spawns `wasm_opt_bin` with `args` and maps failures to [`RookError::WasmOptFailed`] (`E0904`).
    ///
    /// # Arguments
    /// * `wasm_opt_bin` - Path to Binaryen `wasm-opt`.
    /// * `args` - CLI arguments.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::WasmOptFailed`] (`E0904`) on spawn error or non-zero exit code.
    fn run_wasm_opt(&self, wasm_opt_bin: &Path, args: &[String]) -> RookResult<()> {
        let out = Command::new(wasm_opt_bin)
            .args(args)
            .output()
            .map_err(|e| RookError::WasmOptFailed {
                binary: wasm_opt_bin.to_path_buf(),
                exit_code: -1,
                stderr: format!("failed to spawn '{}': {e}", wasm_opt_bin.display()),
            })?;
        if !out.status.success() {
            return Err(RookError::WasmOptFailed {
                binary: wasm_opt_bin.to_path_buf(),
                exit_code: out.status.code().unwrap_or(-1),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        }
        Ok(())
    }
}

/// Searches `dirs` in order for `exe_name` or `<exe_name>.exe`.
///
/// # Arguments
/// * `exe_name` - Base executable stem.
/// * `dirs` - Candidate directory slice.
///
/// # Returns
/// First existing executable file path, or `None`.
#[must_use]
pub fn find_exe_in_dirs(exe_name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let win_name = format!("{exe_name}.exe");
    for dir in dirs {
        let direct = dir.join(exe_name);
        if direct.is_file() {
            return Some(direct);
        }
        let with_exe = dir.join(&win_name);
        if with_exe.is_file() {
            return Some(with_exe);
        }
    }
    None
}

/// WebAssembly execution model governing entrypoints and memory linkage flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WasmExecModel {
    /// WASI command executable (`_start` entrypoint, `2 MiB` shadow stack, `-lm`).
    WasiCommand,
    /// WASI reactor library (`-mexec-model=reactor`, `_initialize` entrypoint, `2 MiB` shadow stack, `-lm`).
    WasiReactor,
    /// Freestanding module (`-nostdlib`, `--no-entry`, `--export-dynamic`, `1 MiB` shadow stack).
    FreestandingNoEntry {
        /// When `true`, adds `-Wl,--import-memory` for shared host `WebAssembly.Memory`.
        import_memory: bool,
    },
}

/// Resolved WebAssembly compilation & linking backend discovered via [`WasmProbePort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedWasmToolchain {
    /// Self-contained `wasi-sdk` installation (`<sdk>/bin/clang` + `<sdk>/share/wasi-sysroot`).
    WasiSdk {
        /// Path to `<sdk>/bin/clang` (or `clang.exe`).
        clang_bin: PathBuf,
        /// Path to `<sdk>/share/wasi-sysroot`.
        sysroot_dir: PathBuf,
        /// Optional companion `<sdk>/bin/wasm-ld`.
        wasm_ld_bin: Option<PathBuf>,
    },
    /// System or Homebrew LLVM `clang` supporting `--target=wasm32-*` paired with `wasm-ld`.
    SystemClangWasm {
        /// Path to `clang`.
        clang_bin: PathBuf,
        /// Path to `wasm-ld`.
        wasm_ld_bin: PathBuf,
        /// Optional WASI sysroot (`Required` for `wasm32-wasip1` / `wasm32-wasip2`).
        sysroot_dir: Option<PathBuf>,
    },
    /// Pure-Rust `rook-codegen::wasm_emit` direct `.wasm` emitter for freestanding kernel builds.
    PureRustDirectEmitter,
}

/// Locates `exe_stem` (`<stem>` or `<stem>.exe`) inside `bin_dir`.
///
/// # Arguments
/// * `bin_dir` - Directory containing toolchain binaries.
/// * `exe_stem` - Base executable name without `.exe`.
/// * `probe` - [`WasmProbePort`].
///
/// # Returns
/// `Some(file_path)` when found.
fn find_in_bin_dir(bin_dir: &Path, exe_stem: &str, probe: &dyn WasmProbePort) -> Option<PathBuf> {
    let unix = bin_dir.join(exe_stem);
    if probe.is_file(&unix) {
        return Some(unix);
    }
    let win = bin_dir.join(format!("{exe_stem}.exe"));
    if probe.is_file(&win) {
        return Some(win);
    }
    None
}

/// Resolves the best available [`ResolvedWasmToolchain`] for `triple` via `probe`.
///
/// Priority order:
/// 1. Explicit `ROOK_WASI_SDK` or `WASI_SDK_PATH`.
/// 2. Explicit `ROOK_CLANG` / Homebrew LLVM / `PATH` `clang` supporting `triple` + `wasm-ld`.
/// 3. [`ResolvedWasmToolchain::PureRustDirectEmitter`] for freestanding `wasm32-unknown-unknown` /
///    `wasm64-unknown-unknown` when `allow_pure_rust_fallback` is `true`.
///
/// # Arguments
/// * `triple` - Target triple (`"wasm32-unknown-unknown"`, `"wasm32-wasip1"`, `"wasm32-wasip2"`, `"wasm64-unknown-unknown"`).
/// * `allow_pure_rust_fallback` - `true` to permit [`ResolvedWasmToolchain::PureRustDirectEmitter`] on freestanding targets.
/// * `probe` - [`WasmProbePort`] host adapter.
///
/// # Returns
/// Validated [`ResolvedWasmToolchain`].
///
/// # Errors
/// Returns [`RookError::WasiSdkIncomplete`] (`E0902`) if an explicit `wasi-sdk` root is incomplete
/// or a WASI target lacks `wasi-sysroot`, or [`RookError::WasmToolchainNotFound`] (`E0901`) when no
/// WebAssembly compiler/linker is found.
pub fn resolve_wasm_toolchain(
    triple: &str,
    allow_pure_rust_fallback: bool,
    probe: &dyn WasmProbePort,
) -> RookResult<ResolvedWasmToolchain> {
    let needs_wasi_sysroot = triple.contains("wasi");

    // 1. Explicit ROOK_WASI_SDK or WASI_SDK_PATH
    if let Some(sdk_raw) = probe
        .read_env("ROOK_WASI_SDK")
        .or_else(|| probe.read_env("WASI_SDK_PATH"))
    {
        let sdk_root = PathBuf::from(&sdk_raw);
        let bin_dir = sdk_root.join("bin");
        let sysroot_dir = sdk_root.join("share").join("wasi-sysroot");
        let Some(clang_bin) = find_in_bin_dir(&bin_dir, "clang", probe) else {
            return Err(RookError::WasiSdkIncomplete {
                component: "bin/clang",
                detail: format!("missing clang under '{sdk_raw}'"),
            });
        };
        if !probe.is_dir(&sysroot_dir) {
            return Err(RookError::WasiSdkIncomplete {
                component: "share/wasi-sysroot",
                detail: format!("missing sysroot under '{sdk_raw}'"),
            });
        }
        let wasm_ld_bin = find_in_bin_dir(&bin_dir, "wasm-ld", probe);
        return Ok(ResolvedWasmToolchain::WasiSdk {
            clang_bin,
            sysroot_dir,
            wasm_ld_bin,
        });
    }

    // 2. Explicit ROOK_CLANG / Homebrew LLVM / PATH clang + wasm-ld
    let mut clang_candidates: Vec<PathBuf> = Vec::new();
    if let Some(explicit_clang) = probe.read_env("ROOK_CLANG") {
        clang_candidates.push(PathBuf::from(explicit_clang));
    }
    clang_candidates.push(PathBuf::from("/opt/homebrew/opt/llvm/bin/clang"));
    clang_candidates.push(PathBuf::from("/usr/local/opt/llvm/bin/clang"));
    if let Some(path_clang) = probe.find_on_path("clang") {
        clang_candidates.push(path_clang);
    }

    for clang_bin in clang_candidates {
        if !probe.is_file(&clang_bin) || !probe.probe_clang_wasm_target(&clang_bin, triple) {
            continue;
        }
        let sibling_ld = clang_bin
            .parent()
            .and_then(|p| find_in_bin_dir(p, "wasm-ld", probe));
        let Some(wasm_ld_bin) = sibling_ld.or_else(|| probe.find_on_path("wasm-ld")) else {
            continue;
        };
        let sysroot_dir = probe
            .read_env("ROOK_WASI_SYSROOT")
            .map(PathBuf::from)
            .filter(|p| probe.is_dir(p));
        if needs_wasi_sysroot && sysroot_dir.is_none() {
            return Err(RookError::WasiSdkIncomplete {
                component: "ROOK_WASI_SYSROOT",
                detail: format!(
                    "WASI target '{triple}' requires sysroot alongside '{}'",
                    clang_bin.display()
                ),
            });
        }
        return Ok(ResolvedWasmToolchain::SystemClangWasm {
            clang_bin,
            wasm_ld_bin,
            sysroot_dir,
        });
    }

    // 3. Pure-Rust direct `.wasm` emitter fallback for freestanding targets
    if !needs_wasi_sysroot && allow_pure_rust_fallback {
        return Ok(ResolvedWasmToolchain::PureRustDirectEmitter);
    }

    Err(RookError::WasmToolchainNotFound {
        searched_locations:
            "ROOK_WASI_SDK, WASI_SDK_PATH, ROOK_CLANG, /opt/homebrew/opt/llvm/bin, PATH".to_owned(),
        reason: format!("no clang + wasm-ld (or wasi-sdk) supporting '{triple}'"),
    })
}

/// Builds optimal `clang` + `wasm-ld` driver arguments for WebAssembly compilation and linking.
///
/// # Arguments
/// * `triple` - WebAssembly target triple.
/// * `toolchain` - Resolved [`ResolvedWasmToolchain`].
/// * `exec_model` - [`WasmExecModel`] (`WasiCommand`, `WasiReactor`, or `FreestandingNoEntry`).
/// * `opt` - Optimization level (`-O0`..`-O3`).
///
/// # Returns
/// Ordered CLI argument vector for `clang`.
#[must_use]
pub fn build_wasm_clang_link_args(
    triple: &str,
    toolchain: &ResolvedWasmToolchain,
    exec_model: WasmExecModel,
    opt: OptLevel,
) -> Vec<String> {
    let mut args = vec![
        format!("--target={triple}"),
        opt.as_clang_flag().to_owned(),
        "-Wno-override-module".to_owned(),
    ];
    match toolchain {
        ResolvedWasmToolchain::WasiSdk { sysroot_dir, .. }
        | ResolvedWasmToolchain::SystemClangWasm {
            sysroot_dir: Some(sysroot_dir),
            ..
        } => {
            args.push(format!("--sysroot={}", sysroot_dir.display()));
        }
        ResolvedWasmToolchain::SystemClangWasm {
            sysroot_dir: None, ..
        }
        | ResolvedWasmToolchain::PureRustDirectEmitter => {}
    }

    if matches!(opt, OptLevel::O2 | OptLevel::O3) {
        args.extend([
            "-ffunction-sections".to_owned(),
            "-fdata-sections".to_owned(),
            "-Wl,--gc-sections".to_owned(),
            "-Wl,-O3".to_owned(),
            "-Wl,--lto-O3".to_owned(),
            "-Wl,--strip-debug".to_owned(),
        ]);
    }

    args.push("-Wl,--stack-first".to_owned());
    match exec_model {
        WasmExecModel::WasiCommand => {
            args.push("-Wl,-z,stack-size=2097152".to_owned());
            args.push("-lm".to_owned());
        }
        WasmExecModel::WasiReactor => {
            args.push("-mexec-model=reactor".to_owned());
            args.push("-Wl,-z,stack-size=2097152".to_owned());
            args.push("-lm".to_owned());
        }
        WasmExecModel::FreestandingNoEntry { import_memory } => {
            args.push("-nostdlib".to_owned());
            args.push("-Wl,--no-entry".to_owned());
            args.push("-Wl,--export-dynamic".to_owned());
            if import_memory {
                args.push("-Wl,--import-memory".to_owned());
            }
            args.push("-Wl,-z,stack-size=1048576".to_owned());
        }
    }
    args
}

/// Maps a raw `wasm-ld` / `clang` link exit code and stderr into [`RookError::WasmLinkerFailed`] (`E0903`).
///
/// # Arguments
/// * `linker` - Linker executable path (`wasm-ld` or `clang`).
/// * `exit_code` - Process exit status code.
/// * `stderr` - Captured stderr text.
///
/// # Returns
/// [`RookError::WasmLinkerFailed`].
#[must_use]
pub fn wasm_linker_failed_err(linker: &Path, exit_code: i32, stderr: &str) -> RookError {
    RookError::WasmLinkerFailed {
        linker: linker.to_path_buf(),
        exit_code,
        stderr: stderr.trim().to_owned(),
    }
}

/// Binaryen `wasm-opt` post-link superoptimizer availability policy.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum WasmOptConfig {
    /// Skip `wasm-opt` completely (`--wasm-opt none`).
    Disabled,
    /// Run `wasm-opt` automatically when found via `ROOK_WASM_OPT` or `PATH` (`--wasm-opt auto`).
    #[default]
    AutoIfAvailable,
    /// Require `wasm-opt` at the specified path (or `"wasm-opt"` on `PATH`), failing with `E0901` if absent.
    Required(
        /// Explicit executable path or `"wasm-opt"` token.
        PathBuf,
    ),
}

/// Binaryen `wasm-opt` optimization goal profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WasmOptProfile {
    /// Speed-focused superoptimization (`-O3 --converge`).
    #[default]
    SpeedO3,
    /// Maximum aggressive superoptimization (`-O4 --converge`).
    AggressiveO4,
    /// Minimum binary size superoptimization (`-Oz --converge`).
    SizeOz,
}

impl WasmOptProfile {
    /// Canonical `wasm-opt` optimization level flag (`"-O3"`, `"-O4"`, or `"-Oz"`).
    ///
    /// # Returns
    /// Static CLI flag string.
    #[must_use]
    pub const fn as_flag(self) -> &'static str {
        match self {
            Self::SpeedO3 => "-O3",
            Self::AggressiveO4 => "-O4",
            Self::SizeOz => "-Oz",
        }
    }

    /// Parses a CLI `--wasm-opt <mode>` token into `(WasmOptConfig, WasmOptProfile)`.
    ///
    /// # Arguments
    /// * `raw` - CLI flag argument (`"none"`, `"auto"`, `"O3"`, `"O4"`, `"Oz"`).
    ///
    /// # Returns
    /// Pair `(WasmOptConfig, WasmOptProfile)`.
    ///
    /// # Errors
    /// Returns [`RookError::UnsupportedTargetSpec`] (`E0803`) on unrecognized mode.
    pub fn parse_cli_mode(raw: &str) -> RookResult<(WasmOptConfig, Self)> {
        if raw.eq_ignore_ascii_case("none") || raw.eq_ignore_ascii_case("off") {
            Ok((WasmOptConfig::Disabled, Self::SpeedO3))
        } else if raw.eq_ignore_ascii_case("auto") {
            Ok((WasmOptConfig::AutoIfAvailable, Self::SpeedO3))
        } else if raw.eq_ignore_ascii_case("o3") {
            Ok((
                WasmOptConfig::Required(PathBuf::from("wasm-opt")),
                Self::SpeedO3,
            ))
        } else if raw.eq_ignore_ascii_case("o4") {
            Ok((
                WasmOptConfig::Required(PathBuf::from("wasm-opt")),
                Self::AggressiveO4,
            ))
        } else if raw.eq_ignore_ascii_case("oz") {
            Ok((
                WasmOptConfig::Required(PathBuf::from("wasm-opt")),
                Self::SizeOz,
            ))
        } else {
            Err(RookError::UnsupportedTargetSpec {
                flag: "--wasm-opt",
                value: raw.to_owned(),
                supported: "none, auto, O3, O4, Oz",
            })
        }
    }
}

/// Builds feature-matched Binaryen `wasm-opt` CLI arguments for `(profile, tier)`.
///
/// # Arguments
/// * `profile` - [`WasmOptProfile`] (`-O3`, `-O4`, or `-Oz`).
/// * `tier` - Target [`SimdIsaTier`] governing enabled WebAssembly proposals.
/// * `input_wasm` - Input `.wasm` path.
/// * `output_wasm` - Destination `.wasm` path.
///
/// # Returns
/// Complete CLI argument vector for `wasm-opt`.
#[must_use]
pub fn build_wasm_opt_args(
    profile: WasmOptProfile,
    tier: SimdIsaTier,
    input_wasm: &Path,
    output_wasm: &Path,
) -> Vec<String> {
    let mut args = vec![
        profile.as_flag().to_owned(),
        "--converge".to_owned(),
        "--strip-producers".to_owned(),
        "--strip-dwarf".to_owned(),
        "--enable-mutable-globals".to_owned(),
        "--enable-sign-ext".to_owned(),
        "--enable-nontrapping-float-to-int".to_owned(),
    ];
    if tier != SimdIsaTier::WasmMvpScalar {
        args.extend([
            "--enable-simd".to_owned(),
            "--enable-bulk-memory".to_owned(),
            "--enable-reference-types".to_owned(),
            "--enable-multivalue".to_owned(),
        ]);
    }
    if tier == SimdIsaTier::WasmRelaxedSimd128 {
        args.extend([
            "--enable-relaxed-simd".to_owned(),
            "--enable-tail-call".to_owned(),
            "--enable-extended-const".to_owned(),
        ]);
    }
    if tier == SimdIsaTier::WasmThreadsSimd128 {
        args.push("--enable-threads".to_owned());
    }
    args.push(input_wasm.to_string_lossy().into_owned());
    args.push("-o".to_owned());
    args.push(output_wasm.to_string_lossy().into_owned());
    args
}

/// Runs Binaryen `wasm-opt` in-place on `wasm_path` according to `config` and `profile`.
///
/// # Arguments
/// * `config` - [`WasmOptConfig`] (`Disabled`, `AutoIfAvailable`, or `Required`).
/// * `profile` - [`WasmOptProfile`].
/// * `tier` - [`SimdIsaTier`].
/// * `wasm_path` - Path to the `.wasm` binary optimized in-place.
/// * `probe` - [`WasmProbePort`] adapter.
///
/// # Returns
/// `Ok(true)` if `wasm-opt` ran, `Ok(false)` if skipped (`Disabled` or unavailable under `AutoIfAvailable`).
///
/// # Errors
/// Returns [`RookError::WasmToolchainNotFound`] (`E0901`) when `Required` and missing, or
/// [`RookError::WasmOptFailed`] (`E0904`) when `wasm-opt` exits non-zero.
pub fn run_wasm_opt_pass(
    config: &WasmOptConfig,
    profile: WasmOptProfile,
    tier: SimdIsaTier,
    wasm_path: &Path,
    probe: &dyn WasmProbePort,
) -> RookResult<bool> {
    let resolved_bin = match config {
        WasmOptConfig::Disabled => return Ok(false),
        WasmOptConfig::AutoIfAvailable => {
            let env_opt = probe
                .read_env("ROOK_WASM_OPT")
                .map(PathBuf::from)
                .filter(|p| probe.is_file(p));
            let Some(bin) = env_opt.or_else(|| probe.find_on_path("wasm-opt")) else {
                return Ok(false);
            };
            bin
        }
        WasmOptConfig::Required(req_path) => {
            if probe.is_file(req_path) {
                req_path.clone()
            } else if let Some(env_bin) = probe
                .read_env("ROOK_WASM_OPT")
                .map(PathBuf::from)
                .filter(|p| probe.is_file(p))
            {
                env_bin
            } else if let Some(path_bin) = probe.find_on_path("wasm-opt") {
                path_bin
            } else {
                return Err(RookError::WasmToolchainNotFound {
                    searched_locations: format!("{}, ROOK_WASM_OPT, PATH", req_path.display()),
                    reason: "Binaryen wasm-opt executable not found".to_owned(),
                });
            }
        }
    };

    let args = build_wasm_opt_args(profile, tier, wasm_path, wasm_path);
    probe.run_wasm_opt(&resolved_bin, &args)?;
    Ok(true)
}
