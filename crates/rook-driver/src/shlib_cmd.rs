// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `rook build-shlib` shared-library compiler (`rook-driver::shlib_cmd`).
//!
//! Counterpart to `R CMD SHLIB`, compiling C23, C++20, and Fortran foreign extension sources
//! against embedded `rook_ext.h` and `rook_compat_api.h` headers into Linux `.so`, macOS `.dylib`,
//! and Windows `MSVC` `.dll` shared objects behind a hexagonal [`ShlibToolRunner`] port.

use crate::cli::{BuildShlibOptions, driver_err};
use rook_codegen::OptLevel;
use rook_error::{RookError, RookResult};
use rook_ext_sdk::{ROOK_COMPAT_API_H_SOURCE, ROOK_EXT_H_SOURCE};
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic sequence counter disambiguating temporary `rook_ext.h` staging directories.
static SHLIB_STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Target shared-library ABI family derived from an LLVM target triple without `#[cfg]` branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShlibPlatformKind {
    /// Linux and BSD ELF shared object (`.so`).
    LinuxElfSo,
    /// Apple Mach-O dynamic library (`.dylib`).
    MacosMachODylib,
    /// Windows `PE`/`COFF` `MSVC` dynamic-link library (`.dll`).
    WindowsMsvcDll,
}

impl ShlibPlatformKind {
    /// Classifies an LLVM target `triple` into its [`ShlibPlatformKind`], rejecting WebAssembly triples.
    ///
    /// # Arguments
    /// * `triple` - Resolved LLVM target triple string.
    ///
    /// # Returns
    /// Matching [`ShlibPlatformKind`].
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) when `triple` targets WebAssembly.
    pub fn from_target_triple(triple: &str) -> RookResult<Self> {
        let lower = triple.to_ascii_lowercase();
        if lower.starts_with("wasm32") || lower.starts_with("wasm64") {
            return Err(RookError::WasmUnsupportedOperation {
                operation: "rook build-shlib",
                detail: format!(
                    "target '{triple}' does not support OS dynamic libraries (.so/.dylib/.dll)"
                ),
            });
        }
        if lower.contains("apple") || lower.contains("darwin") {
            Ok(Self::MacosMachODylib)
        } else if lower.contains("windows") {
            Ok(Self::WindowsMsvcDll)
        } else {
            Ok(Self::LinuxElfSo)
        }
    }

    /// Canonical shared-object filename extension (without leading dot).
    ///
    /// # Returns
    /// `"so"`, `"dylib"`, or `"dll"`.
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::LinuxElfSo => "so",
            Self::MacosMachODylib => "dylib",
            Self::WindowsMsvcDll => "dll",
        }
    }

    /// Shared-library PIC and undefined-symbol linker flags for `clang` / `clang++` / `gfortran`.
    ///
    /// # Returns
    /// Static slice of compiler/linker flags.
    #[must_use]
    pub const fn shared_flags(self) -> &'static [&'static str] {
        match self {
            Self::LinuxElfSo => &["-shared", "-fPIC"],
            Self::MacosMachODylib => &["-dynamiclib", "-fPIC", "-Wl,-undefined,dynamic_lookup"],
            Self::WindowsMsvcDll => &["-shared"],
        }
    }
}

/// Foreign source language classification for inputs passed to `rook build-shlib`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShlibSourceLang {
    /// ISO C23 source (`.c`).
    C23,
    /// ISO C++20 source (`.cc`, `.cpp`, `.cxx`).
    Cpp20,
    /// Fortran source (`.f`, `.for`, `.f90`, `.f95`).
    Fortran,
}

impl ShlibSourceLang {
    /// Classifies `path` by extension into a [`ShlibSourceLang`].
    ///
    /// # Arguments
    /// * `path` - Source file path.
    ///
    /// # Returns
    /// Classified [`ShlibSourceLang`].
    ///
    /// # Errors
    /// Returns [`RookError::ToolQualityGate`] if `path` has an unsupported extension.
    pub fn classify(path: &Path) -> RookResult<Self> {
        let ext = path
            .extension()
            .and_then(OsStr::to_str)
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "c" => Ok(Self::C23),
            "cc" | "cpp" | "cxx" => Ok(Self::Cpp20),
            "f" | "for" | "f90" | "f95" => Ok(Self::Fortran),
            _ => Err(driver_err(
                "rook",
                format!(
                    "unsupported 'rook build-shlib' source extension on '{}' (expected .c, .cc, .cpp, .cxx, .f, .f90, .f95)",
                    path.display()
                ),
            )),
        }
    }
}

/// Prepared compiler invocation specification constructed by [`plan_shlib_invocation`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShlibCompilerPlan {
    /// Compiler driver executable (`"clang"`, `"clang++"`, or `"gfortran"`).
    pub program: String,
    /// Ordered command-line flags and source paths.
    pub args: Vec<String>,
    /// Resolved output shared-object path.
    pub output_path: PathBuf,
    /// Target shared-library platform kind.
    pub platform: ShlibPlatformKind,
}

/// Hexagonal subprocess runner executing a [`ShlibCompilerPlan`].
pub trait ShlibToolRunner {
    /// Invokes `plan.program` with `plan.args`.
    ///
    /// # Arguments
    /// * `plan` - Validated compiler invocation plan.
    ///
    /// # Returns
    /// `Ok(())` on exit status `0`.
    ///
    /// # Errors
    /// Returns [`RookError::Codegen`] or [`RookError::Io`] if spawning fails or compiler exits non-zero.
    fn run_shlib_compiler(&self, plan: &ShlibCompilerPlan) -> RookResult<()>;
}

/// Production [`ShlibToolRunner`] invoking the host OS C/C++/Fortran compiler via [`Command`].
#[derive(Debug, Clone, Copy, Default)]
pub struct OsShlibToolRunner;

impl ShlibToolRunner for OsShlibToolRunner {
    /// Spawns `plan.program` with `plan.args` on the host OS.
    ///
    /// # Arguments
    /// * `plan` - Validated compiler invocation plan.
    ///
    /// # Returns
    /// `Ok(())` on zero exit status.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] on process spawn failure or [`RookError::Codegen`] on non-zero exit.
    fn run_shlib_compiler(&self, plan: &ShlibCompilerPlan) -> RookResult<()> {
        let out = Command::new(&plan.program)
            .args(&plan.args)
            .output()
            .map_err(|e| RookError::io_with_path(&plan.program, e))?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
            Err(RookError::Codegen {
                message: format!("'{}' shared-library build failed: {stderr}", plan.program),
            })
        }
    }
}

/// Maps [`OptLevel`] to its `-O0`..`-O3` compiler flag.
///
/// # Arguments
/// * `opt` - Optimization level.
///
/// # Returns
/// Static `-O*` flag string.
const fn opt_flag_str(opt: OptLevel) -> &'static str {
    match opt {
        OptLevel::O0 => "-O0",
        OptLevel::O1 => "-O1",
        OptLevel::O2 => "-O2",
        OptLevel::O3 => "-O3",
    }
}

/// Constructs a validated [`ShlibCompilerPlan`] for `opts` and `rook_include_dir`.
///
/// # Arguments
/// * `opts` - Parsed `rook build-shlib` CLI options.
/// * `rook_include_dir` - Directory containing staged `rook_ext.h` and `rook_compat_api.h`.
///
/// # Returns
/// Complete [`ShlibCompilerPlan`].
///
/// # Errors
/// Returns [`RookError`] on empty sources, unsupported source extensions, invalid `--target`, or WASM triple.
pub fn plan_shlib_invocation(
    opts: &BuildShlibOptions,
    rook_include_dir: &Path,
) -> RookResult<ShlibCompilerPlan> {
    let Some(first_src) = opts.sources.first() else {
        return Err(driver_err(
            "rook",
            "'rook build-shlib' requires at least one source file",
        ));
    };
    let target_cfg = opts.target.resolve()?;
    let platform = ShlibPlatformKind::from_target_triple(&target_cfg.triple)?;

    let mut has_c = false;
    let mut has_cpp = false;
    let mut has_fortran = false;
    for src in &opts.sources {
        match ShlibSourceLang::classify(src)? {
            ShlibSourceLang::C23 => has_c = true,
            ShlibSourceLang::Cpp20 => has_cpp = true,
            ShlibSourceLang::Fortran => has_fortran = true,
        }
    }

    let program = if has_fortran && !has_c && !has_cpp {
        "gfortran".to_owned()
    } else if has_cpp {
        "clang++".to_owned()
    } else {
        "clang".to_owned()
    };

    let output_path = opts.output.clone().unwrap_or_else(|| {
        let stem = first_src
            .file_stem()
            .and_then(OsStr::to_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("rook_ext");
        first_src.with_file_name(format!("{stem}.{}", platform.extension()))
    });

    let mut args = Vec::new();
    if program.starts_with("clang") && opts.target.triple.is_some() {
        args.push(format!("--target={}", target_cfg.triple));
    }
    if has_c && !has_cpp && !has_fortran {
        args.push("-std=c23".to_owned());
    } else if has_cpp && !has_c && !has_fortran {
        args.push("-std=c++20".to_owned());
    }
    args.push(opt_flag_str(opts.opt_level).to_owned());
    for &flag in platform.shared_flags() {
        args.push(flag.to_owned());
    }
    args.push("-I".to_owned());
    args.push(rook_include_dir.to_string_lossy().into_owned());
    for inc in &opts.include_dirs {
        args.push("-I".to_owned());
        args.push(inc.to_string_lossy().into_owned());
    }
    for src in &opts.sources {
        args.push(src.to_string_lossy().into_owned());
    }
    for ldir in &opts.lib_dirs {
        args.push("-L".to_owned());
        args.push(ldir.to_string_lossy().into_owned());
    }
    for lib in &opts.libs {
        args.push(format!("-l{lib}"));
    }
    if has_fortran && (has_c || has_cpp) {
        args.push("-lgfortran".to_owned());
    }
    args.push("-o".to_owned());
    args.push(output_path.to_string_lossy().into_owned());

    Ok(ShlibCompilerPlan {
        program,
        args,
        output_path,
        platform,
    })
}

/// Stages embedded `rook_ext.h` and `rook_compat_api.h` into `stage_dir`, executes
/// `rook build-shlib` via `runner`, cleans up `stage_dir`, and reports the output artifact.
///
/// # Arguments
/// * `opts` - Parsed [`BuildShlibOptions`].
/// * `runner` - [`ShlibToolRunner`] implementation.
/// * `stage_dir` - Temporary staging directory for C23 headers.
/// * `out_writer` - Destination standard output stream.
///
/// # Returns
/// Resolved output shared-library [`PathBuf`].
///
/// # Errors
/// Propagates I/O, target validation, or compiler failures.
pub fn execute_build_shlib_in_dir(
    opts: &BuildShlibOptions,
    runner: &dyn ShlibToolRunner,
    stage_dir: &Path,
    out_writer: &mut dyn Write,
) -> RookResult<PathBuf> {
    fs::create_dir_all(stage_dir).map_err(RookError::from)?;
    let ext_h = stage_dir.join("rook_ext.h");
    let compat_h = stage_dir.join("rook_compat_api.h");

    let mut write_and_run = || -> RookResult<PathBuf> {
        fs::write(&ext_h, ROOK_EXT_H_SOURCE).map_err(RookError::from)?;
        fs::write(&compat_h, ROOK_COMPAT_API_H_SOURCE).map_err(RookError::from)?;
        let plan = plan_shlib_invocation(opts, stage_dir)?;
        runner.run_shlib_compiler(&plan)?;
        writeln!(
            out_writer,
            "built shared library '{}'",
            plan.output_path.display()
        )
        .map_err(RookError::from)?;
        Ok(plan.output_path)
    };

    let result = write_and_run();
    let _ = fs::remove_dir_all(stage_dir);
    result
}

/// Stages embedded `rook_ext.h` and `rook_compat_api.h` into a unique temp directory, executes
/// `rook build-shlib` via `runner`, cleans up the staged headers, and reports the output artifact.
///
/// # Arguments
/// * `opts` - Parsed [`BuildShlibOptions`].
/// * `runner` - [`ShlibToolRunner`] implementation.
/// * `out_writer` - Destination standard output stream.
///
/// # Returns
/// Resolved output shared-library [`PathBuf`].
///
/// # Errors
/// Propagates I/O, target validation, or compiler failures.
pub fn execute_build_shlib_with_runner(
    opts: &BuildShlibOptions,
    runner: &dyn ShlibToolRunner,
    out_writer: &mut dyn Write,
) -> RookResult<PathBuf> {
    let seq = SHLIB_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let stage_dir = std::env::temp_dir().join(format!("rook_shlib_inc_{pid}_{seq}"));
    execute_build_shlib_in_dir(opts, runner, &stage_dir, out_writer)
}
