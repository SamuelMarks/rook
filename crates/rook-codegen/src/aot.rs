// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Ahead-of-Time (`AOT`) `.s` assembly, `.o` object file, and standalone native executable emission (`rook-codegen::aot`).
//!
//! Translates [`MlirModule`] to LLVM IR (`.ll`) and drives host `clang` / LLVM target code generation
//! across `-O0`..`-O3` behind an injectable [`LlvmToolDriver`] trait for deterministic testing.

use crate::context::{CodegenContext, HostArch, HostOs, OptLevel, TargetConfig, codegen_err};
use crate::llvm_ir::translate_mlir_to_llvm_ir;
use crate::mlir::MlirModule;
use crate::msvc::{
    MsvcProbePort, OsMsvcProbe, PeLinkerKind, ResolvedWindowsToolchain, WindowsCompilerKind,
    resolve_windows_toolchain,
};
use crate::target_spec::MsvcArch;
use core::fmt::Write as _;
use rook_error::RookResult;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Monotonic counter guaranteeing collision-free temporary source paths across threads.
static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Platform dead-code stripping and math-library linker policy derived from an LLVM target triple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkerStripPolicy {
    /// Apple Mach-O targets (`*-apple-macosx*` / `*-apple-darwin*`): `-Wl,-dead_strip` and `-lm`.
    MachODeadStrip,
    /// Linux and BSD ELF targets (`*-linux-*` / `*-freebsd*` / `*-elf*`): `-Wl,--gc-sections` and `-lm`.
    ElfGcSections,
    /// Windows `PE`/`COFF` `MSVC` targets (`*-windows-*`): `-Xlinker /OPT:REF,ICF,INCREMENTAL:NO,BREPRO` and no `-lm`.
    PeOrDefault,
    /// WebAssembly `wasm-ld` targets (`wasm32-*`, `wasm64-*`): `-Wl,--gc-sections,-O3,--lto-O3,--strip-debug`.
    WasmLdGcStrip,
}

impl LinkerStripPolicy {
    /// Selects the [`LinkerStripPolicy`] matching an LLVM target `triple` with zero `#[cfg]` branches.
    ///
    /// # Arguments
    /// * `triple` - LLVM target triple string (e.g., `"arm64-apple-macosx14.0.0"`, `"x86_64-unknown-linux-gnu"`, `"wasm32-wasip1"`).
    ///
    /// # Returns
    /// Matching [`LinkerStripPolicy`].
    #[must_use]
    pub fn for_target_triple(triple: &str) -> Self {
        let lower = triple.to_ascii_lowercase();
        if lower.starts_with("wasm32") || lower.starts_with("wasm64") {
            Self::WasmLdGcStrip
        } else if lower.contains("apple") || lower.contains("darwin") {
            Self::MachODeadStrip
        } else if lower.contains("linux") || lower.contains("bsd") {
            Self::ElfGcSections
        } else {
            Self::PeOrDefault
        }
    }

    /// Returns platform dead-symbol stripping and identical-COMDAT-folding linker flags enabled when `opt >= OptLevel::O2`.
    ///
    /// # Arguments
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Platform dead-strip linker flags at `-O2`/`-O3`; `&[]` at `-O0`/`-O1`.
    #[must_use]
    pub const fn dead_strip_flags(self, opt: OptLevel) -> &'static [&'static str] {
        match (self, opt) {
            (Self::MachODeadStrip, OptLevel::O2 | OptLevel::O3) => &["-Wl,-dead_strip"],
            (Self::ElfGcSections, OptLevel::O2 | OptLevel::O3) => &["-Wl,--gc-sections"],
            (Self::PeOrDefault, OptLevel::O2 | OptLevel::O3) => &[
                "-Xlinker",
                "/OPT:REF",
                "-Xlinker",
                "/OPT:ICF",
                "-Xlinker",
                "/INCREMENTAL:NO",
                "-Xlinker",
                "/BREPRO",
            ],
            (Self::WasmLdGcStrip, OptLevel::O2 | OptLevel::O3) => &[
                "-Wl,--gc-sections",
                "-Wl,-O3",
                "-Wl,--lto-O3",
                "-Wl,--strip-debug",
            ],
            (_, OptLevel::O0 | OptLevel::O1) => &[],
        }
    }

    /// Returns frontend COMDAT / section-splitting flags enabling linker dead-stripping at `opt >= OptLevel::O2`.
    ///
    /// # Arguments
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// `&["-ffunction-sections", "-fdata-sections"]` on `ELF`, `PE`/`COFF`, and `WASM` at `-O2`/`-O3`, otherwise `&[]`.
    #[must_use]
    pub const fn section_split_flags(self, opt: OptLevel) -> &'static [&'static str] {
        match (self, opt) {
            (
                Self::ElfGcSections | Self::PeOrDefault | Self::WasmLdGcStrip,
                OptLevel::O2 | OptLevel::O3,
            ) => &["-ffunction-sections", "-fdata-sections"],
            (Self::MachODeadStrip, _) | (_, OptLevel::O0 | OptLevel::O1) => &[],
        }
    }

    /// Returns platform math library linker flags (`&["-lm"]` on Unix Mach-O/ELF, `&[]` on Windows/PE and freestanding WASM).
    ///
    /// # Returns
    /// Static slice of math library flags.
    #[must_use]
    pub const fn libm_flags(self) -> &'static [&'static str] {
        match self {
            Self::MachODeadStrip | Self::ElfGcSections => &["-lm"],
            Self::PeOrDefault | Self::WasmLdGcStrip => &[],
        }
    }
}

/// Extracts the `target triple = "..."` directive value from textual LLVM IR when present.
///
/// # Arguments
/// * `llvm_ir` - Textual `.ll` module buffer.
///
/// # Returns
/// `Some(triple)` when a `target triple = "..."` line is found, otherwise `None`.
#[must_use]
pub fn extract_triple_from_ir(llvm_ir: &str) -> Option<&str> {
    llvm_ir.lines().find_map(|line| {
        line.trim()
            .strip_prefix("target triple = \"")
            .and_then(|rest| rest.strip_suffix('"'))
    })
}

/// Extracts an optional `; rook-link-dir: <dir>` directive from standalone LLVM IR.
///
/// # Arguments
/// * `llvm_ir` - Textual `.ll` module buffer.
///
/// # Returns
/// `Some(link_dir)` when present, otherwise `None`.
#[must_use]
pub fn extract_link_dir_from_ir(llvm_ir: &str) -> Option<&str> {
    llvm_ir
        .lines()
        .find_map(|line| line.trim().strip_prefix("; rook-link-dir: "))
}

/// Resolves a direct `clang` binary and `-isysroot` flag pair when present on disk.
///
/// Bypasses macOS `/usr/bin/xcrun` trampoline overhead with zero `#[cfg]` branches.
///
/// # Arguments
/// * `fallback_bin` - Fallback compiler executable name or path (`"clang"`).
/// * `candidates` - Ordered `(clang_binary_path, sdk_root_dir)` candidate pairs.
///
/// # Returns
/// Tuple `(resolved_clang_bin, extra_driver_args)`.
#[must_use]
pub fn resolve_clang_toolchain(
    fallback_bin: &Path,
    candidates: &[(&Path, &Path)],
) -> (PathBuf, Vec<String>) {
    for &(clang_path, sdk_path) in candidates {
        if clang_path.is_file() && sdk_path.is_dir() {
            return (
                clang_path.to_path_buf(),
                vec![
                    "-isysroot".to_owned(),
                    sdk_path.to_string_lossy().into_owned(),
                ],
            );
        }
    }
    (fallback_bin.to_path_buf(), Vec::new())
}

/// Locates `rook-driver` shared library (`librook_driver.dylib`, `librook_driver.so`, or `rook_driver.dll`)
/// beside `driver_bin` or in a sibling `../lib` release directory when present.
///
/// Enables single-process fused AOT bundle execution without `pipe` or child process spawning.
///
/// # Arguments
/// * `driver_bin` - Optional path to the `rook` driver executable.
/// * `policy` - Target [`LinkerStripPolicy`].
///
/// # Returns
/// `Some(shared_lib_dir)` when a matching `rook_driver` shared library exists next to `driver_bin` or in `../lib`.
#[must_use]
pub fn locate_driver_shared_lib_dir(
    driver_bin: Option<&Path>,
    policy: LinkerStripPolicy,
) -> Option<PathBuf> {
    let drv = driver_bin?;
    let parent = drv.parent().filter(|p| !p.as_os_str().is_empty())?;
    let filename = match policy {
        LinkerStripPolicy::MachODeadStrip => "librook_driver.dylib",
        LinkerStripPolicy::ElfGcSections => "librook_driver.so",
        LinkerStripPolicy::PeOrDefault => "rook_driver.dll",
        LinkerStripPolicy::WasmLdGcStrip => "rook_wasm.wasm",
    };
    if parent.join(filename).is_file() {
        return Some(parent.to_path_buf());
    }
    let sibling_lib = parent
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|root| root.join("lib"))?;
    sibling_lib.join(filename).is_file().then_some(sibling_lib)
}

/// Pluggable external LLVM/Clang toolchain runner used by [`AotCompiler`].
pub trait LlvmToolDriver {
    /// Compiles textual LLVM IR (`llvm_ir`) to native target assembly (`.s`).
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR module text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Target assembly text (`.s`).
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if tool invocation fails.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String>;

    /// Compiles textual LLVM IR (`llvm_ir`) to a native relocatable object file (`.o`) at `out_obj`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR module text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_obj` - Destination `.o` path.
    ///
    /// # Returns
    /// `Ok(())` when `out_obj` is written.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if compilation fails.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()>;

    /// Links a compiled `.o` object file and C runtime launcher stub into a standalone executable at `out_bin`.
    ///
    /// # Arguments
    /// * `obj_path` - Compiled `.o` object file path.
    /// * `c_stub` - C `main` + ABI shim source text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_bin` - Destination executable path.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is linked.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Codegen`] if linking fails.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()>;

    /// Compiles textual LLVM IR (`llvm_ir`) and C runtime launcher stub (`c_stub`) directly into a
    /// standalone native executable at `out_bin` in a single toolchain invocation.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR module text.
    /// * `c_stub` - C `main` + ABI shim source text (or `""` when `@main` is embedded directly in `llvm_ir`).
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_bin` - Destination executable path.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is compiled and linked.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Io`] or [`rook_error::RookError::Codegen`] if compilation or linking fails.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()>;
}

/// Removes temporary translation unit files on best-effort cleanup.
///
/// # Arguments
/// * `paths` - Slice of temporary file paths to remove.
fn cleanup_temp_files(paths: &[PathBuf]) {
    for path in paths {
        let _ = fs::remove_file(path);
    }
}

/// Production [`LlvmToolDriver`] backed by host `clang` / `clang-cl` and `MSVC` SDK discovery.
#[derive(Debug, Clone)]
pub struct ClangToolDriver {
    /// Executable name or path of `clang` / `clang-cl`.
    pub clang_bin: PathBuf,
    /// Scratch directory for temporary `.ll` / `.c` translation units.
    pub temp_dir: PathBuf,
    /// Additional driver arguments (e.g., `["-isysroot", "<sdk>"]` on macOS or `["--driver-mode=gcc"]` for `clang-cl`).
    pub extra_args: Vec<String>,
    /// Synthesized environment variable overrides (e.g., `INCLUDE` and `LIB` from [`crate::msvc::MsvcSdkLayout`]).
    pub env_overrides: Vec<(String, String)>,
    /// When `true`, passes `-fuse-ld=lld` on Windows `PE`/`COFF` link invocations.
    pub prefer_lld_link: bool,
}

impl Default for ClangToolDriver {
    /// Constructs a [`ClangToolDriver`] resolving Xcode/CLT `clang` on macOS, Visual Studio / LLVM
    /// `clang` + Windows SDK on Windows, or `"clang"` on `PATH`.
    ///
    /// # Returns
    /// Host-configured [`ClangToolDriver`].
    fn default() -> Self {
        let candidates = [
            (
                Path::new(
                    "/Applications/Xcode.app/Contents/Developer/Toolchains/XcodeDefault.xctoolchain/usr/bin/clang",
                ),
                Path::new(
                    "/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk",
                ),
            ),
            (
                Path::new("/Library/Developer/CommandLineTools/usr/bin/clang"),
                Path::new("/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk"),
            ),
        ];
        Self::for_host_platform(
            HostOs::from_env_os(std::env::consts::OS),
            HostArch::from_env_arch(std::env::consts::ARCH),
            &OsMsvcProbe,
            &candidates,
        )
    }
}

/// Returns a WASI-safe scratch directory path for `arch` (`"."` on WebAssembly where
/// `std::env::temp_dir()` panics in WASI `std`, or `std::env::temp_dir()` on native hosts).
///
/// # Arguments
/// * `arch` - Target/host [`HostArch`].
///
/// # Returns
/// Scratch directory [`PathBuf`].
#[must_use]
fn platform_temp_dir(arch: HostArch) -> PathBuf {
    if matches!(arch, HostArch::Wasm32 | HostArch::Wasm64) {
        PathBuf::from(".")
    } else {
        std::env::temp_dir()
    }
}

impl ClangToolDriver {
    /// Constructs a [`ClangToolDriver`] with an explicit binary path and scratch directory.
    ///
    /// # Arguments
    /// * `clang_bin` - Path to `clang`.
    /// * `temp_dir` - Directory for temporary source files.
    ///
    /// # Returns
    /// Configured [`ClangToolDriver`].
    #[must_use]
    pub const fn with_binary_and_temp(clang_bin: PathBuf, temp_dir: PathBuf) -> Self {
        Self {
            clang_bin,
            temp_dir,
            extra_args: Vec::new(),
            env_overrides: Vec::new(),
            prefer_lld_link: false,
        }
    }

    /// Resolves a [`ClangToolDriver`] for `(os, arch)` via `probe` with zero `#[cfg]` branches.
    ///
    /// # Arguments
    /// * `os` - Target/host [`HostOs`].
    /// * `arch` - Target/host [`HostArch`].
    /// * `probe` - [`MsvcProbePort`] used when `os == HostOs::Windows`.
    /// * `macos_candidates` - Ordered `(clang_bin, sdk_dir)` pairs probed on non-Windows hosts.
    ///
    /// # Returns
    /// Configured [`ClangToolDriver`].
    #[must_use]
    pub fn for_host_platform(
        os: HostOs,
        arch: HostArch,
        probe: &dyn MsvcProbePort,
        macos_candidates: &[(&Path, &Path)],
    ) -> Self {
        if os == HostOs::Windows {
            let msvc_arch = match arch {
                HostArch::Aarch64 => MsvcArch::Arm64,
                HostArch::X86_64 | HostArch::Wasm32 | HostArch::Wasm64 => MsvcArch::X64,
            };
            if let Ok(ResolvedWindowsToolchain {
                kind,
                compiler_bin,
                linker_kind,
                linker_bin: _,
                sdk,
            }) = resolve_windows_toolchain(msvc_arch, probe)
                && kind != WindowsCompilerKind::MsvcClExe
            {
                let mut extra_args = Vec::with_capacity(2);
                if kind == WindowsCompilerKind::ClangClDriver {
                    extra_args.push("--driver-mode=gcc".to_owned());
                }
                extra_args.push(format!("--target={}", msvc_arch.canonical_triple()));
                let env_overrides = sdk.map_or_else(Vec::new, |layout| {
                    layout.synthesized_env(
                        probe.read_env("INCLUDE").as_deref(),
                        probe.read_env("LIB").as_deref(),
                    )
                });
                return Self {
                    clang_bin: compiler_bin,
                    temp_dir: platform_temp_dir(arch),
                    extra_args,
                    env_overrides,
                    prefer_lld_link: linker_kind == PeLinkerKind::LldLink,
                };
            }
            return Self::with_binary_and_temp(PathBuf::from("clang"), platform_temp_dir(arch));
        }
        let (clang_bin, extra_args) = resolve_clang_toolchain(Path::new("clang"), macos_candidates);
        Self {
            clang_bin,
            temp_dir: platform_temp_dir(arch),
            extra_args,
            env_overrides: Vec::new(),
            prefer_lld_link: false,
        }
    }

    /// Writes each `(ext, src_text)` translation unit to a unique temporary file and invokes `self.clang_bin`.
    ///
    /// # Arguments
    /// * `sources` - Ordered `(extension, source_text)` pairs (`"ll"` and/or `"c"`).
    /// * `prefix_args` - Arguments preceding the temporary source file paths.
    /// * `suffix_args` - Arguments following the temporary source file paths.
    ///
    /// # Returns
    /// Captured stdout bytes on exit status `0`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Io`] or [`rook_error::RookError::Codegen`] if writing, spawning, or compilation fails.
    fn run_clang_with_temps(
        &self,
        sources: &[(&str, &str)],
        prefix_args: &[&str],
        suffix_args: &[&str],
    ) -> RookResult<Vec<u8>> {
        let pid = std::process::id();
        let mut tmp_paths = Vec::with_capacity(sources.len());
        for &(ext, src_text) in sources {
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_src = self.temp_dir.join(format!("rook_clang_{pid}_{seq}.{ext}"));
            let write_res = fs::write(&tmp_src, src_text);
            tmp_paths.push(tmp_src);
            if let Err(err) = write_res {
                cleanup_temp_files(&tmp_paths);
                return Err(rook_error::RookError::from(err));
            }
        }
        let mut cmd = Command::new(&self.clang_bin);
        for (k, v) in &self.env_overrides {
            cmd.env(k, v);
        }
        let output_res = cmd
            .args(&self.extra_args)
            .args(prefix_args)
            .args(&tmp_paths)
            .args(suffix_args)
            .output();
        cleanup_temp_files(&tmp_paths);
        let output = output_res.map_err(|e| {
            codegen_err(&format!(
                "failed to spawn '{}': {e}",
                self.clang_bin.display()
            ))
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(codegen_err(&format!("clang codegen failed: {stderr}")));
        }
        Ok(output.stdout)
    }
}

impl LlvmToolDriver for ClangToolDriver {
    /// Compiles `llvm_ir` to native target assembly (`.s`) via `clang -S`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Native `.s` assembly text.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn ir_to_assembly(&self, llvm_ir: &str, opt: OptLevel) -> RookResult<String> {
        let stdout = self.run_clang_with_temps(
            &[("ll", llvm_ir)],
            &[opt.as_clang_flag(), "-Wno-override-module", "-S"],
            &["-o", "-"],
        )?;
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    /// Compiles `llvm_ir` to a native relocatable object file (`.o`) at `out_obj` via `clang -c`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_obj` - Destination `.o` path.
    ///
    /// # Returns
    /// `Ok(())` when `out_obj` is emitted.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn ir_to_object(&self, llvm_ir: &str, opt: OptLevel, out_obj: &Path) -> RookResult<()> {
        let out_str = out_obj.to_string_lossy();
        let _ = self.run_clang_with_temps(
            &[("ll", llvm_ir)],
            &[opt.as_clang_flag(), "-Wno-override-module", "-c"],
            &["-o", &out_str],
        )?;
        Ok(())
    }

    /// Links `obj_path` and `c_stub` into a native executable at `out_bin` via `clang`.
    ///
    /// # Arguments
    /// * `obj_path` - Compiled `.o` object file path.
    /// * `c_stub` - C `main` + ABI shim source text.
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_bin` - Destination executable path.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is linked.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn link_executable(
        &self,
        obj_path: &Path,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let obj_str = obj_path.to_string_lossy();
        let bin_str = out_bin.to_string_lossy();
        let policy = LinkerStripPolicy::for_target_triple(&TargetConfig::host().triple);
        let mut prefix_args = vec![opt.as_clang_flag(), &obj_str];
        prefix_args.extend_from_slice(policy.dead_strip_flags(opt));
        let mut suffix_args = Vec::with_capacity(3);
        suffix_args.extend_from_slice(policy.libm_flags());
        suffix_args.extend_from_slice(&["-o", &bin_str]);
        let _ = self.run_clang_with_temps(&[("c", c_stub)], &prefix_args, &suffix_args)?;
        Ok(())
    }

    /// Compiles `llvm_ir` and `c_stub` directly into `out_bin` in **one single `clang` invocation**
    /// with target-matched dead-symbol stripping (`-Wl,-dead_strip` / `-Wl,--gc-sections`).
    ///
    /// # Arguments
    /// * `llvm_ir` - Valid `.ll` LLVM IR module text.
    /// * `c_stub` - C `main` + ABI shim source text (when empty, only `llvm_ir` is compiled).
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    /// * `out_bin` - Destination executable path.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is compiled and linked.
    ///
    /// # Errors
    /// Propagates [`rook_error::RookError::Codegen`] or [`rook_error::RookError::Io`] on `clang` failure.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        c_stub: &str,
        opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        let host_triple = TargetConfig::host().triple;
        let triple = extract_triple_from_ir(llvm_ir).unwrap_or(&host_triple);
        let policy = LinkerStripPolicy::for_target_triple(triple);
        let mut prefix_args = vec![opt.as_clang_flag(), "-Wno-override-module"];
        prefix_args.extend_from_slice(policy.section_split_flags(opt));
        if policy == LinkerStripPolicy::PeOrDefault && self.prefer_lld_link {
            prefix_args.push("-fuse-ld=lld");
        }
        prefix_args.extend_from_slice(policy.dead_strip_flags(opt));

        let mut owned_link_flags: Vec<String> = Vec::new();
        if let Some(link_dir) = extract_link_dir_from_ir(llvm_ir) {
            owned_link_flags.push(format!("-L{link_dir}"));
            owned_link_flags.push(format!("-Wl,-rpath,{link_dir}"));
            owned_link_flags.push("-lrook_driver".to_owned());
        }

        let bin_str = out_bin.to_string_lossy();
        let mut suffix_args: Vec<&str> = Vec::with_capacity(6);
        for flag in &owned_link_flags {
            suffix_args.push(flag.as_str());
        }
        suffix_args.extend_from_slice(policy.libm_flags());
        suffix_args.extend_from_slice(&["-o", &bin_str]);

        let sources: &[(&str, &str)] = if c_stub.is_empty() {
            &[("ll", llvm_ir)]
        } else {
            &[("ll", llvm_ir), ("c", c_stub)]
        };
        let _ = self.run_clang_with_temps(sources, &prefix_args, &suffix_args)?;
        Ok(())
    }
}

/// High-level AOT compilation facade emitting `.ll`, `.s`, `.o`, and linked executables.
pub struct AotCompiler<'a> {
    /// Active [`CodegenContext`].
    pub ctx: &'a CodegenContext,
    /// Toolchain backend driver.
    pub driver: &'a dyn LlvmToolDriver,
}

impl<'a> AotCompiler<'a> {
    /// Constructs a new [`AotCompiler`].
    ///
    /// # Arguments
    /// * `ctx` - [`CodegenContext`].
    /// * `driver` - [`LlvmToolDriver`] implementation.
    ///
    /// # Returns
    /// Configured [`AotCompiler`].
    #[must_use]
    pub fn new(ctx: &'a CodegenContext, driver: &'a dyn LlvmToolDriver) -> Self {
        Self { ctx, driver }
    }

    /// Emits target-configured LLVM IR (`.ll`) from `module`.
    ///
    /// # Arguments
    /// * `module` - [`MlirModule`].
    ///
    /// # Returns
    /// `.ll` assembly text.
    ///
    /// # Errors
    /// Propagates [`translate_mlir_to_llvm_ir`] errors.
    pub fn emit_llvm_ir(&self, module: &MlirModule) -> RookResult<String> {
        translate_mlir_to_llvm_ir(self.ctx, module)
    }

    /// Emits native target assembly (`.s`) from `module`.
    ///
    /// # Arguments
    /// * `module` - [`MlirModule`].
    ///
    /// # Returns
    /// `.s` native assembly text.
    ///
    /// # Errors
    /// Propagates LLVM IR translation or `driver.ir_to_assembly` errors.
    pub fn emit_assembly(&self, module: &MlirModule) -> RookResult<String> {
        let ll = self.emit_llvm_ir(module)?;
        self.driver.ir_to_assembly(&ll, self.ctx.opt_level)
    }

    /// Compiles `module` into a native relocatable object file (`.o`) at `out_obj`.
    ///
    /// # Arguments
    /// * `module` - [`MlirModule`].
    /// * `out_obj` - Output `.o` path.
    ///
    /// # Returns
    /// `Ok(())` when `out_obj` is emitted.
    ///
    /// # Errors
    /// Propagates LLVM IR translation or `driver.ir_to_object` errors.
    pub fn emit_object_file(&self, module: &MlirModule, out_obj: &Path) -> RookResult<()> {
        let ll = self.emit_llvm_ir(module)?;
        self.driver.ir_to_object(&ll, self.ctx.opt_level, out_obj)
    }

    /// Compiles `module` and links a standalone native executable at `out_bin` in a single driver invocation.
    ///
    /// When `librook_driver` is available beside `runtime_driver_bin`, emits a single-unit `.ll`
    /// module calling `@rook_driver_exec_bundle_c` directly in-process (zero `pipe` / `execv` hop
    /// and a single `clang -cc1` frontend invocation); otherwise links the portable C pipe launcher.
    ///
    /// # Arguments
    /// * `module` - Lowered/optimized [`MlirModule`].
    /// * `out_bin` - Destination executable path.
    /// * `bundle_bytes` - Pre-lowered binary program bundle bytes to embed in the standalone binary.
    /// * `runtime_driver_bin` - Optional path to the `rook` runtime driver binary.
    ///
    /// # Returns
    /// `Ok(())` when `out_bin` is compiled and linked.
    ///
    /// # Errors
    /// Propagates `.ll` translation or single-step `compile_ir_and_link_executable` errors.
    pub fn emit_standalone_executable(
        &self,
        module: &MlirModule,
        out_bin: &Path,
        bundle_bytes: &[u8],
        runtime_driver_bin: Option<&Path>,
    ) -> RookResult<()> {
        let ll = self.emit_llvm_ir(module)?;
        let policy = LinkerStripPolicy::for_target_triple(&self.ctx.target.triple);
        if let Some(link_dir) = locate_driver_shared_lib_dir(runtime_driver_bin, policy) {
            let fused_ll = match policy {
                LinkerStripPolicy::PeOrDefault => {
                    build_pe_inproc_driver_ll(&ll, bundle_bytes, &link_dir)
                }
                LinkerStripPolicy::WasmLdGcStrip => build_wasi_standalone_driver_ll(
                    &ll,
                    bundle_bytes,
                    self.ctx.target.pointer_width,
                    Some(&link_dir),
                ),
                LinkerStripPolicy::MachODeadStrip | LinkerStripPolicy::ElfGcSections => {
                    build_self_contained_driver_ll(&ll, bundle_bytes, &link_dir)
                }
            };
            return self.driver.compile_ir_and_link_executable(
                &fused_ll,
                "",
                self.ctx.opt_level,
                out_bin,
            );
        }
        let c_stub =
            generate_c_runtime_stub(&ll, bundle_bytes, runtime_driver_bin, self.ctx.opt_level);
        let standalone_ll = internalize_standalone_ir(&ll);
        self.driver.compile_ir_and_link_executable(
            &standalone_ll,
            &c_stub,
            self.ctx.opt_level,
            out_bin,
        )
    }
}

/// Live `extern "C"` runtime symbols exported directly by `librook_driver`.
const LIVE_DRIVER_RT_SYMS: &[&str] = &[
    "rook_rt_retain",
    "rook_rt_release",
    "rook_rt_ensure_unique",
    "rook_rt_alloc_vec",
    "rook_rt_fill_zero",
    "rook_rt_buf_len",
    "rook_rt_matmul_blas",
];

/// Formats `bytes` (plus one trailing `0` byte) as a compact LLVM IR `c"..."` byte-string literal.
///
/// # Arguments
/// * `bytes` - Raw binary payload slice.
///
/// # Returns
/// Tuple `(total_array_len, escaped_llvm_c_string_body)`.
#[must_use]
pub fn format_llvm_byte_string(bytes: &[u8]) -> (usize, String) {
    let arr_len = bytes.len().saturating_add(1);
    let mut esc = String::with_capacity(arr_len.saturating_mul(2));
    for b in bytes.iter().copied().chain(core::iter::once(0_u8)) {
        if (0x20..=0x7E).contains(&b) && b != b'"' && b != b'\\' {
            esc.push(char::from(b));
        } else {
            let _ = write!(esc, "\\{b:02X}");
        }
    }
    (arr_len, esc)
}

/// Maps an LLVM IR parameter type token to its [`rook_rt_core::NativeParamAbi`] counterpart.
///
/// # Arguments
/// * `tok` - Trimmed LLVM IR parameter type token (`"i32"`, `"double"`, `"ptr"`, `"i64"`).
///
/// # Returns
/// `Some(NativeParamAbi)` when ABI-compatible, else `None`.
fn parse_llvm_param_abi(tok: &str) -> Option<rook_rt_core::NativeParamAbi> {
    match tok {
        "i32" => Some(rook_rt_core::NativeParamAbi::I32),
        "double" => Some(rook_rt_core::NativeParamAbi::F64),
        "ptr" => Some(rook_rt_core::NativeParamAbi::F64SliceRef),
        "i64" => Some(rook_rt_core::NativeParamAbi::LenU64),
        _ => None,
    }
}

/// Maps an LLVM IR return type token to its [`rook_rt_core::NativeRetAbi`] counterpart.
///
/// # Arguments
/// * `tok` - Trimmed LLVM IR return type token (`"i32"`, `"double"`, `"ptr"`, `"i64"`).
///
/// # Returns
/// `Some(NativeRetAbi)` when ABI-compatible, else `None`.
fn parse_llvm_ret_abi(tok: &str) -> Option<rook_rt_core::NativeRetAbi> {
    match tok {
        "i32" => Some(rook_rt_core::NativeRetAbi::I32),
        "double" => Some(rook_rt_core::NativeRetAbi::F64),
        "ptr" => Some(rook_rt_core::NativeRetAbi::F64SliceMut),
        "i64" => Some(rook_rt_core::NativeRetAbi::LenU64),
        _ => None,
    }
}

/// Extracts all self-contained `@rook_fn_<name>` kernels in `llvm_ir` whose bodies do not invoke
/// unresolved dynamic placeholder declarations.
///
/// # Arguments
/// * `llvm_ir` - Source `.ll` module text.
///
/// # Returns
/// Ordered `(r_symbol_name, llvm_fn_symbol, NativeKernelSig)` tuples.
#[must_use]
pub fn extract_self_contained_kernels(
    llvm_ir: &str,
) -> Vec<(String, String, rook_rt_core::NativeKernelSig)> {
    let mut stubbed_decls: Vec<&str> = Vec::new();
    for line in llvm_ir.lines() {
        if let Some(rest) = line.strip_prefix("declare ")
            && let Some((_, after_at)) = rest.split_once('@')
        {
            let sym = after_at.split('(').next().unwrap_or_default();
            if !sym.starts_with("llvm.") && !LIVE_DRIVER_RT_SYMS.contains(&sym) {
                stubbed_decls.push(sym);
            }
        }
    }

    let mut kernels = Vec::new();
    let mut current: Option<(String, String, rook_rt_core::NativeKernelSig, bool)> = None;
    for line in llvm_ir.lines() {
        if let Some(rest) = line.strip_prefix("define ") {
            current = parse_define_header_for_kernel(rest);
            continue;
        }
        if line.starts_with('}') {
            if let Some((r_name, llvm_sym, sig, clean)) = current.take()
                && clean
            {
                kernels.push((r_name, llvm_sym, sig));
            }
            continue;
        }
        if let Some((_, _, _, ref mut clean)) = current
            && *clean
            && stubbed_decls
                .iter()
                .any(|stub| line.contains(&format!("@{stub}(")))
        {
            *clean = false;
        }
    }
    kernels
}

/// Parses a `define <ret> @rook_fn_<name>(<params>) ...` header line into a candidate kernel tuple.
///
/// # Arguments
/// * `rest` - Suffix after `"define "`.
///
/// # Returns
/// `Some((r_name, llvm_sym, sig, true))` for eligible named functions, else `None`.
fn parse_define_header_for_kernel(
    rest: &str,
) -> Option<(String, String, rook_rt_core::NativeKernelSig, bool)> {
    let (ret_part, after_at) = rest.split_once('@')?;
    let ret_abi = parse_llvm_ret_abi(ret_part.trim())?;
    let (llvm_sym, after_name) = after_at.split_once('(')?;
    let r_name = llvm_sym.strip_prefix("rook_fn_")?;
    if r_name == "main" || r_name.starts_with("lambda_") {
        return None;
    }
    let (params_str, _) = after_name.split_once(')')?;
    let mut param_abis = Vec::new();
    if !params_str.trim().is_empty() {
        for raw_param in params_str.split(',') {
            let ty_tok = raw_param.split_whitespace().next().unwrap_or_default();
            param_abis.push(parse_llvm_param_abi(ty_tok)?);
        }
    }
    Some((
        r_name.to_owned(),
        llvm_sym.to_owned(),
        rook_rt_core::NativeKernelSig::new(param_abis, ret_abi),
        true,
    ))
}

/// Emits the internalized LLVM IR module body, `@ROOK_BUNDLE` byte-string constant, and
/// `@ROOK_NATIVE_KERNELS` descriptor table shared by Unix and Windows `PE`/`COFF` launchers.
///
/// # Arguments
/// * `out` - Destination `.ll` string buffer.
/// * `llvm_ir` - Source `.ll` module text.
/// * `bundle_bytes` - Serialized `ROOKAOT` bundle bytes.
/// * `link_live_rt` - `true` when linking directly against `librook_driver` (`Mach-O` / `ELF`).
///
/// # Returns
/// Number of registered self-contained `@rook_fn_*` kernels in `@ROOK_NATIVE_KERNELS`.
fn emit_internalized_bundle_ir(
    out: &mut String,
    llvm_ir: &str,
    bundle_bytes: &[u8],
    link_live_rt: bool,
) -> usize {
    let kernels = extract_self_contained_kernels(llvm_ir);
    for line in llvm_ir.lines() {
        if let Some(rest) = line.strip_prefix("declare ") {
            let (ret_part, after_at) = rest.split_once('@').unwrap_or(("void", ""));
            let ret_tok = ret_part.trim();
            let sym = after_at.split('(').next().unwrap_or_default();
            if sym.starts_with("llvm.") || (link_live_rt && LIVE_DRIVER_RT_SYMS.contains(&sym)) {
                let _ = writeln!(out, "{line}");
                continue;
            }
            let ret_body = match ret_tok {
                "void" => "ret void",
                "i1" => "ret i1 false",
                "i32" => "ret i32 0",
                "i64" => "ret i64 0",
                "double" => "ret double 0.0",
                _ => "ret ptr null",
            };
            let decl_no_attr = rest.trim_start_matches("noalias ").trim_start();
            let _ = writeln!(out, "define internal {decl_no_attr} {{\n  {ret_body}\n}}");
        } else if let Some(rest) = line.strip_prefix("define ") {
            let _ = writeln!(out, "define internal {rest}");
        } else {
            let _ = writeln!(out, "{line}");
        }
    }

    let _ = writeln!(
        out,
        "%rook.kernel_desc = type {{ ptr, i64, ptr, i16, i64, i64 }}"
    );
    let (arr_len, esc_bundle) = format_llvm_byte_string(bundle_bytes);
    let _ = writeln!(
        out,
        "@ROOK_BUNDLE = private unnamed_addr constant [{arr_len} x i8] c\"{esc_bundle}\", align 1"
    );

    if kernels.is_empty() {
        let _ = writeln!(
            out,
            "@ROOK_NATIVE_KERNELS = private unnamed_addr constant [1 x %rook.kernel_desc] zeroinitializer, align 8"
        );
        return 0;
    }

    let mut entries_ir = Vec::with_capacity(kernels.len());
    for (idx, (r_name, llvm_sym, sig)) in kernels.iter().enumerate() {
        let (sym_arr_len, sym_esc) = format_llvm_byte_string(r_name.as_bytes());
        let _ = writeln!(
            out,
            "@ROOK_KSYM_{idx} = private unnamed_addr constant [{sym_arr_len} x i8] c\"{sym_esc}\", align 1"
        );
        let name_len = r_name.len();
        let arity = u16::try_from(sig.params.len()).unwrap_or(u16::MAX);
        let hash_i64 = sig.sig_hash().cast_signed();
        entries_ir.push(format!(
            "%rook.kernel_desc {{ ptr @ROOK_KSYM_{idx}, i64 {name_len}, ptr @{llvm_sym}, i16 {arity}, i64 {hash_i64}, i64 0 }}"
        ));
    }
    let _ = writeln!(
        out,
        "@ROOK_NATIVE_KERNELS = private unnamed_addr constant [{} x %rook.kernel_desc] [{}], align 8",
        kernels.len(),
        entries_ir.join(", ")
    );
    kernels.len()
}

/// Builds a single-unit Unix (`Mach-O` / `ELF`) LLVM IR module embedding `@ROOK_BUNDLE`,
/// `@ROOK_NATIVE_KERNELS`, and in-process `@main`.
///
/// # Arguments
/// * `llvm_ir` - Emitted `.ll` module text.
/// * `bundle_bytes` - Serialized `ROOKAOT` bundle bytes.
/// * `link_dir` - Directory containing `librook_driver.{dylib,so}`.
///
/// # Returns
/// Self-contained `.ll` module text with `@main`.
#[must_use]
pub fn build_self_contained_driver_ll(
    llvm_ir: &str,
    bundle_bytes: &[u8],
    link_dir: &Path,
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "; rook-link-dir: {}", link_dir.display());
    let kernel_cnt = emit_internalized_bundle_ir(&mut out, llvm_ir, bundle_bytes, true);
    let _ = writeln!(
        out,
        "declare i32 @rook_driver_exec_bundle_c(ptr, i64, i32, ptr)"
    );
    let _ = writeln!(
        out,
        "declare i32 @rook_driver_exec_bundle_with_kernels_c(ptr, i64, ptr, i64, i32, ptr)"
    );
    let _ = writeln!(out, "define i32 @main(i32 %argc, ptr %argv) {{");
    let _ = writeln!(out, "entry:");
    let _ = writeln!(
        out,
        "  %rc = call i32 @rook_driver_exec_bundle_with_kernels_c(ptr @ROOK_BUNDLE, i64 {}, ptr @ROOK_NATIVE_KERNELS, i64 {kernel_cnt}, i32 %argc, ptr %argv)",
        bundle_bytes.len()
    );
    let _ = writeln!(out, "  ret i32 %rc");
    let _ = writeln!(out, "}}");
    out
}

/// Builds a single-unit `WASI` LLVM IR module embedding `@ROOK_BUNDLE` and `@ROOK_NATIVE_KERNELS`.
///
/// Matches `usize` parameters (`bundle_len` and `kernels_len`) to `pointer_width.llvm_int_ty()`
/// (`i32` on `wasm32`, `i64` on `wasm64`) while preserving the fixed-width `u64` (`i64`) fields
/// in `%rook.kernel_desc = type { ptr, i64, ptr, i16, i64, i64 }`.
///
/// # Arguments
/// * `llvm_ir` - Emitted `.ll` module text.
/// * `bundle_bytes` - Serialized `ROOKAOT` bundle bytes.
/// * `pointer_width` - Target [`rook_core::PointerWidth`] (`Bits32` on `wasm32`, `Bits64` on `wasm64`).
/// * `link_dir` - Optional runtime archive directory.
///
/// # Returns
/// Self-contained `WASI` `.ll` module text with `@main`.
#[must_use]
pub fn build_wasi_standalone_driver_ll(
    llvm_ir: &str,
    bundle_bytes: &[u8],
    pointer_width: rook_core::PointerWidth,
    link_dir: Option<&Path>,
) -> String {
    let mut out = String::new();
    if let Some(dir) = link_dir {
        let _ = writeln!(out, "; rook-link-dir: {}", dir.display());
    }
    let kernel_cnt = emit_internalized_bundle_ir(&mut out, llvm_ir, bundle_bytes, true);
    let usize_ty = pointer_width.llvm_int_ty();
    let _ = writeln!(
        out,
        "declare i32 @rook_driver_exec_bundle_with_kernels_c(ptr, {usize_ty}, ptr, {usize_ty}, i32, ptr)"
    );
    let _ = writeln!(out, "define i32 @main(i32 %argc, ptr %argv) {{");
    let _ = writeln!(out, "entry:");
    let _ = writeln!(
        out,
        "  %rc = call i32 @rook_driver_exec_bundle_with_kernels_c(ptr @ROOK_BUNDLE, {usize_ty} {}, ptr @ROOK_NATIVE_KERNELS, {usize_ty} {kernel_cnt}, i32 %argc, ptr %argv)",
        bundle_bytes.len()
    );
    let _ = writeln!(out, "  ret i32 %rc");
    let _ = writeln!(out, "}}");
    out
}

/// Formats a UTF-16LE NUL-terminated `[N x i16]` LLVM IR constant array for Win32 wide APIs.
///
/// # Arguments
/// * `sym` - Global constant symbol name (e.g., `"@ROOK_DLL_PATH_W"`).
/// * `text` - UTF-8 text to encode as UTF-16LE + trailing `0`.
///
/// # Returns
/// Tuple `(array_len, llvm_ir_global_decl)`.
#[must_use]
fn format_utf16_global_ir(sym: &str, text: &str) -> String {
    let units: Vec<u16> = text.encode_utf16().chain(core::iter::once(0_u16)).collect();
    let len = units.len();
    let csv = units
        .iter()
        .map(|u| format!("i16 {u}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{sym} = private unnamed_addr constant [{len} x i16] [{csv}], align 2")
}

/// Builds a single-unit Windows `PE`/`COFF` LLVM IR module executing `@ROOK_BUNDLE` and
/// `@ROOK_NATIVE_KERNELS` in-process via Win32 `LoadLibraryExW` + `GetProcAddress`.
///
/// Eliminates `CreateProcessW` and `_pipe` overhead on Windows without requiring `rook_driver.dll`
/// to reside in the output `.exe`'s directory or global `PATH`.
///
/// # Arguments
/// * `llvm_ir` - Emitted `.ll` module text.
/// * `bundle_bytes` - Serialized `ROOKAOT` bundle bytes.
/// * `link_dir` - Directory containing `rook_driver.dll`.
///
/// # Returns
/// Self-contained `PE`/`COFF` `.ll` module text with `@main`.
#[must_use]
pub fn build_pe_inproc_driver_ll(llvm_ir: &str, bundle_bytes: &[u8], link_dir: &Path) -> String {
    let mut out = String::new();
    let dll_full = link_dir.join("rook_driver.dll");
    let _ = writeln!(out, "; rook-pe-dll: {}", dll_full.display());
    let kernel_cnt = emit_internalized_bundle_ir(&mut out, llvm_ir, bundle_bytes, false);
    let _ = writeln!(
        out,
        "{}",
        format_utf16_global_ir("@ROOK_DLL_PATH_W", &dll_full.to_string_lossy())
    );
    let _ = writeln!(
        out,
        "{}",
        format_utf16_global_ir("@ROOK_DLL_LOCAL_W", "rook_driver.dll")
    );
    let _ = writeln!(
        out,
        "@ROOK_EXEC_SYM = private unnamed_addr constant [39 x i8] c\"rook_driver_exec_bundle_with_kernels_c\\00\", align 1"
    );
    let _ = writeln!(out, "declare dllimport ptr @LoadLibraryExW(ptr, ptr, i32)");
    let _ = writeln!(out, "declare dllimport ptr @GetProcAddress(ptr, ptr)");
    let _ = writeln!(out, "define i32 @main(i32 %argc, ptr %argv) {{");
    let _ = writeln!(out, "entry:");
    // 0x00001100 = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS
    let _ = writeln!(
        out,
        "  %h0 = call ptr @LoadLibraryExW(ptr @ROOK_DLL_PATH_W, ptr null, i32 4352)"
    );
    let _ = writeln!(out, "  %ok0 = icmp ne ptr %h0, null");
    let _ = writeln!(out, "  br i1 %ok0, label %resolve_h0, label %try_local");
    let _ = writeln!(out, "try_local:");
    let _ = writeln!(
        out,
        "  %h1 = call ptr @LoadLibraryExW(ptr @ROOK_DLL_LOCAL_W, ptr null, i32 0)"
    );
    let _ = writeln!(out, "  %ok1 = icmp ne ptr %h1, null");
    let _ = writeln!(out, "  br i1 %ok1, label %resolve_h1, label %dll_fail");
    let _ = writeln!(out, "resolve_h0:");
    let _ = writeln!(out, "  br label %resolve_sym");
    let _ = writeln!(out, "resolve_h1:");
    let _ = writeln!(out, "  br label %resolve_sym");
    let _ = writeln!(out, "resolve_sym:");
    let _ = writeln!(
        out,
        "  %hmod = phi ptr [ %h0, %resolve_h0 ], [ %h1, %resolve_h1 ]"
    );
    let _ = writeln!(
        out,
        "  %fn = call ptr @GetProcAddress(ptr %hmod, ptr @ROOK_EXEC_SYM)"
    );
    let _ = writeln!(out, "  %ok_fn = icmp ne ptr %fn, null");
    let _ = writeln!(out, "  br i1 %ok_fn, label %run_inproc, label %dll_fail");
    let _ = writeln!(out, "run_inproc:");
    let _ = writeln!(
        out,
        "  %rc = call i32 %fn(ptr @ROOK_BUNDLE, i64 {}, ptr @ROOK_NATIVE_KERNELS, i64 {kernel_cnt}, i32 %argc, ptr %argv)",
        bundle_bytes.len()
    );
    let _ = writeln!(out, "  ret i32 %rc");
    let _ = writeln!(out, "dll_fail:");
    let _ = writeln!(out, "  ret i32 127");
    let _ = writeln!(out, "}}");
    out
}

/// Quotes a single command-line argument according to Microsoft `CommandLineToArgvW` / `MSVCRT` rules.
///
/// # Arguments
/// * `arg` - Raw command-line argument string.
///
/// # Returns
/// Properly escaped argument token safe for Win32 `CreateProcessW` / `CreateProcessA` command lines.
#[must_use]
pub fn escape_win32_cmdline_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len().saturating_add(4));
    out.push('"');
    let mut backslashes: usize = 0;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes = backslashes.saturating_add(1);
        } else if ch == '"' {
            for _ in 0..backslashes.saturating_mul(2).saturating_add(1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..backslashes.saturating_mul(2) {
        out.push('\\');
    }
    out.push('"');
    out
}

/// Marks module-level `@rook_fn_*` definitions `internal` for standalone executable builds so
/// LLVM's `GlobalDCE` and linker dead-stripping discard unreferenced IR helpers cleanly.
///
/// # Arguments
/// * `llvm_ir` - Emitted `.ll` module text.
///
/// # Returns
/// `.ll` text with `define internal ` linkage on module functions.
#[must_use]
fn internalize_standalone_ir(llvm_ir: &str) -> String {
    llvm_ir.replace("\ndefine ", "\ndefine internal ")
}

/// Generates the C ABI shim and `main(int argc, char **argv)` launcher linked with the `.ll` module.
///
/// # Arguments
/// * `llvm_ir` - Generated `.ll` text (scanned for `declare` runtime helper symbols to stub cleanly).
/// * `bundle_bytes` - Embedded `ROOKAOT\x01` pre-lowered program bundle bytes.
/// * `runtime_driver_bin` - Optional `rook` runtime executable path for zero-parse bundle execution.
/// * `opt` - Optimization level (`-O0`..`-O3`) forwarded to `rook exec-bundle`.
///
/// # Returns
/// Valid C99/C11 source text.
fn generate_c_runtime_stub(
    llvm_ir: &str,
    bundle_bytes: &[u8],
    runtime_driver_bin: Option<&Path>,
    opt: OptLevel,
) -> String {
    let mut c = String::new();
    append_c_stub_preamble_and_decls(&mut c, llvm_ir, bundle_bytes);
    if let Some(drv) = runtime_driver_bin {
        let escaped_drv = drv
            .to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let opt_flag = opt.as_clang_flag();
        c.push_str("int main(int argc, char **argv) {\n");
        append_win32_driver_main(&mut c, &escaped_drv, opt_flag);
        append_posix_driver_main(&mut c, &escaped_drv, opt_flag);
        c.push_str("}\n");
    } else {
        c.push_str("int main(void) { return ROOK_BUNDLE[0] == 255 ? 1 : 0; }\n");
    }
    c
}

/// Appends platform C headers, core runtime ABI stubs, `.ll` external stubs, and `ROOK_BUNDLE` bytes.
///
/// # Arguments
/// * `c` - Mutable C source buffer.
/// * `llvm_ir` - Emitted `.ll` text scanned for `declare` external symbols.
/// * `bundle_bytes` - Serialized `ROOKAOT` bundle bytes.
fn append_c_stub_preamble_and_decls(c: &mut String, llvm_ir: &str, bundle_bytes: &[u8]) {
    c.push_str("#ifdef _WIN32\n");
    c.push_str("#define _CRT_SECURE_NO_WARNINGS 1\n");
    c.push_str("#define WIN32_LEAN_AND_MEAN 1\n");
    c.push_str("#include <windows.h>\n");
    c.push_str("#include <stdint.h>\n");
    c.push_str("#include <stdlib.h>\n");
    c.push_str("#include <string.h>\n");
    c.push_str(
        "static size_t rook_win32_quote_len(const char *s) { size_t n = strlen(s); return n * 2 + 4; }\n",
    );
    c.push_str("static char *rook_win32_append_arg(char *dst, const char *s) {\n");
    c.push_str("  int need_q = (*s == '\\0');\n");
    c.push_str(
        "  for (const char *p = s; *p && !need_q; ++p) { if (*p == ' ' || *p == '\\t' || *p == '\\n' || *p == '\\v' || *p == '\"') need_q = 1; }\n",
    );
    c.push_str("  if (!need_q) { while (*s) *dst++ = *s++; return dst; }\n");
    c.push_str("  *dst++ = '\"'; size_t bs = 0;\n");
    c.push_str("  for (const char *p = s; *p; ++p) {\n");
    c.push_str("    if (*p == '\\\\') { ++bs; }\n");
    c.push_str(
        "    else if (*p == '\"') { for (size_t k = 0; k < bs * 2 + 1; ++k) *dst++ = '\\\\'; *dst++ = '\"'; bs = 0; }\n",
    );
    c.push_str(
        "    else { for (size_t k = 0; k < bs; ++k) *dst++ = '\\\\'; bs = 0; *dst++ = *p; }\n",
    );
    c.push_str("  }\n");
    c.push_str("  for (size_t k = 0; k < bs * 2; ++k) *dst++ = '\\\\';\n");
    c.push_str("  *dst++ = '\"'; return dst;\n");
    c.push_str("}\n");
    c.push_str("#else\n");
    c.push_str("typedef __INT32_TYPE__ int32_t;\n");
    c.push_str("typedef __INT64_TYPE__ int64_t;\n");
    c.push_str("typedef __SIZE_TYPE__ size_t;\n");
    c.push_str("typedef __INTPTR_TYPE__ ssize_t;\n");
    c.push_str("typedef int pid_t;\n");
    c.push_str("#define NULL ((void *)0)\n");
    c.push_str("extern void *calloc(size_t, size_t);\n");
    c.push_str("extern void free(void *);\n");
    c.push_str("extern int pipe(int[2]);\n");
    c.push_str("extern ssize_t write(int, const void *, size_t);\n");
    c.push_str("extern int close(int);\n");
    c.push_str("extern int dup2(int, int);\n");
    c.push_str("extern pid_t fork(void);\n");
    c.push_str("extern int execv(const char *, char *const[]);\n");
    c.push_str("extern _Noreturn void _exit(int);\n");
    c.push_str("#endif\n");

    let _ = writeln!(c, "void rook_rt_retain(void *p) {{ (void)p; }}");
    let _ = writeln!(c, "void rook_rt_release(void *p) {{ (void)p; }}");
    let _ = writeln!(c, "void *rook_rt_ensure_unique(void *p) {{ return p; }}");
    let _ = writeln!(
        c,
        "void *rook_rt_alloc_vec(int64_t n, int32_t k, _Bool no_na) {{ (void)k; (void)no_na; return calloc((size_t)(n > 0 ? n : 1), 8); }}"
    );
    let _ = writeln!(c, "void rook_rt_fill_zero(void *p) {{ (void)p; }}");
    let _ = writeln!(
        c,
        "int64_t rook_rt_buf_len(void *p) {{ (void)p; return 0; }}"
    );
    let _ = writeln!(
        c,
        "void *rook_rt_matmul_blas(void *a, void *b) {{ (void)b; return a; }}"
    );
    let _ = writeln!(
        c,
        "void cblas_dgemm(int o, int ta, int tb, int m, int n, int k, double al, void *a, int lda, void *b, int ldb, double be, void *cc, int ldc) {{ (void)o;(void)ta;(void)tb;(void)m;(void)n;(void)k;(void)al;(void)a;(void)lda;(void)b;(void)ldb;(void)be;(void)cc;(void)ldc; }}"
    );

    for line in llvm_ir.lines() {
        if let Some(rest) = line.strip_prefix("declare ") {
            let (ret_part, after_at) = rest.split_once('@').unwrap_or(("void", ""));
            let ret_tok = ret_part.trim();
            let sym = after_at.split('(').next().unwrap_or_default();
            if sym.starts_with("llvm.")
                || matches!(
                    sym,
                    "rook_rt_retain"
                        | "rook_rt_release"
                        | "rook_rt_ensure_unique"
                        | "rook_rt_alloc_vec"
                        | "rook_rt_fill_zero"
                        | "rook_rt_buf_len"
                        | "rook_rt_matmul_blas"
                        | "cblas_dgemm"
                )
            {
                continue;
            }
            let (c_ret, c_val) = match ret_tok {
                "void" => ("void", ""),
                "i1" => ("_Bool", "return 0;"),
                "i32" => ("int32_t", "return 0;"),
                "i64" => ("int64_t", "return 0;"),
                "double" => ("double", "return 0.0;"),
                _ => ("void *", "return NULL;"),
            };
            let _ = writeln!(c, "{c_ret} {sym}(void) {{ {c_val} }}");
        }
    }

    let bytes_csv = bundle_bytes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let _ = writeln!(
        c,
        "static const unsigned char ROOK_BUNDLE[] = {{ {bytes_csv}{comma}0 }};",
        comma = if bytes_csv.is_empty() { "" } else { "," }
    );
    let _ = writeln!(
        c,
        "static const size_t ROOK_BUNDLE_LEN = {};",
        bundle_bytes.len()
    );
}

/// Appends the `#ifdef _WIN32` `CreatePipe` + `CreateProcessA` driver launcher block into `c`.
///
/// # Arguments
/// * `c` - Mutable C source buffer.
/// * `escaped_drv` - C-escaped path to `rook` driver executable.
/// * `opt_flag` - Optimization flag (`"-O0"`..`"-O3"`).
fn append_win32_driver_main(c: &mut String, escaped_drv: &str, opt_flag: &str) {
    c.push_str("#ifdef _WIN32\n");
    c.push_str("  SECURITY_ATTRIBUTES sa; sa.nLength = sizeof(sa); sa.lpSecurityDescriptor = NULL; sa.bInheritHandle = TRUE;\n");
    c.push_str("  HANDLE hRead = NULL, hWrite = NULL;\n");
    c.push_str("  if (!CreatePipe(&hRead, &hWrite, &sa, 0)) return 1;\n");
    c.push_str("  SetHandleInformation(hWrite, HANDLE_FLAG_INHERIT, 0);\n");
    let _ = writeln!(c, "  const char *drv_path = \"{escaped_drv}\";");
    c.push_str("  size_t cmd_cap = rook_win32_quote_len(drv_path) + 64;\n");
    c.push_str("  for (int i = 1; i < argc; ++i) cmd_cap += rook_win32_quote_len(argv[i]) + 2;\n");
    c.push_str("  char *cmdline = (char *)calloc(cmd_cap, 1);\n");
    c.push_str("  if (!cmdline) { CloseHandle(hRead); CloseHandle(hWrite); return 1; }\n");
    c.push_str("  char *cur = rook_win32_append_arg(cmdline, drv_path);\n");
    let _ = writeln!(
        c,
        "  const char *fixed_tail = \" exec-bundle {opt_flag}\"; memcpy(cur, fixed_tail, strlen(fixed_tail)); cur += strlen(fixed_tail);"
    );
    c.push_str("  if (argc > 1) {\n");
    c.push_str("    memcpy(cur, \" --\", 3); cur += 3;\n");
    c.push_str("    for (int i = 1; i < argc; ++i) { *cur++ = ' '; cur = rook_win32_append_arg(cur, argv[i]); }\n");
    c.push_str("  }\n");
    c.push_str("  *cur = '\\0';\n");
    c.push_str("  STARTUPINFOA si; ZeroMemory(&si, sizeof(si)); si.cb = sizeof(si);\n");
    c.push_str("  si.dwFlags = STARTF_USESTDHANDLES;\n");
    c.push_str("  si.hStdInput = hRead;\n");
    c.push_str("  si.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);\n");
    c.push_str("  si.hStdError = GetStdHandle(STD_ERROR_HANDLE);\n");
    c.push_str("  PROCESS_INFORMATION pi; ZeroMemory(&pi, sizeof(pi));\n");
    c.push_str("  BOOL ok = CreateProcessA(drv_path, cmdline, NULL, NULL, TRUE, 0, NULL, NULL, &si, &pi);\n");
    c.push_str("  free(cmdline);\n");
    c.push_str("  CloseHandle(hRead);\n");
    c.push_str("  if (!ok) { CloseHandle(hWrite); return 127; }\n");
    c.push_str("  size_t off = 0;\n");
    c.push_str("  while (off < ROOK_BUNDLE_LEN) {\n");
    c.push_str("    size_t rem = ROOK_BUNDLE_LEN - off;\n");
    c.push_str("    DWORD chunk = (DWORD)(rem > 65536u ? 65536u : rem);\n");
    c.push_str("    DWORD nw = 0;\n");
    c.push_str(
        "    if (!WriteFile(hWrite, ROOK_BUNDLE + off, chunk, &nw, NULL) || nw == 0) break;\n",
    );
    c.push_str("    off += (size_t)nw;\n");
    c.push_str("  }\n");
    c.push_str("  CloseHandle(hWrite);\n");
    c.push_str("  WaitForSingleObject(pi.hProcess, INFINITE);\n");
    c.push_str("  DWORD exit_code = 1;\n");
    c.push_str("  GetExitCodeProcess(pi.hProcess, &exit_code);\n");
    c.push_str("  CloseHandle(pi.hProcess); CloseHandle(pi.hThread);\n");
    c.push_str("  return (int)exit_code;\n");
}

/// Appends the `#else` POSIX `pipe`/`fork`/`dup2`/`execv` driver launcher block into `c`.
///
/// # Arguments
/// * `c` - Mutable C source buffer.
/// * `escaped_drv` - C-escaped path to `rook` driver executable.
/// * `opt_flag` - Optimization flag (`"-O0"`..`"-O3"`).
fn append_posix_driver_main(c: &mut String, escaped_drv: &str, opt_flag: &str) {
    c.push_str("#else\n");
    c.push_str("  int pfd[2];\n");
    c.push_str("  if (pipe(pfd) != 0) return 1;\n");
    c.push_str("  if (ROOK_BUNDLE_LEN <= 16384) {\n");
    c.push_str("    size_t off = 0;\n");
    c.push_str("    while (off < ROOK_BUNDLE_LEN) {\n");
    c.push_str("      ssize_t nw = write(pfd[1], ROOK_BUNDLE + off, ROOK_BUNDLE_LEN - off);\n");
    c.push_str("      if (nw <= 0) { close(pfd[0]); close(pfd[1]); return 1; }\n");
    c.push_str("      off += (size_t)nw;\n");
    c.push_str("    }\n");
    c.push_str("    close(pfd[1]);\n");
    c.push_str("  } else {\n");
    c.push_str("    pid_t writer = fork();\n");
    c.push_str("    if (writer < 0) { close(pfd[0]); close(pfd[1]); return 1; }\n");
    c.push_str("    if (writer == 0) {\n");
    c.push_str("      close(pfd[0]);\n");
    c.push_str("      size_t off = 0;\n");
    c.push_str("      while (off < ROOK_BUNDLE_LEN) {\n");
    c.push_str("        ssize_t nw = write(pfd[1], ROOK_BUNDLE + off, ROOK_BUNDLE_LEN - off);\n");
    c.push_str("        if (nw <= 0) _exit(1);\n");
    c.push_str("        off += (size_t)nw;\n");
    c.push_str("      }\n");
    c.push_str("      close(pfd[1]);\n");
    c.push_str("      _exit(0);\n");
    c.push_str("    }\n");
    c.push_str("    close(pfd[1]);\n");
    c.push_str("  }\n");
    c.push_str("  if (dup2(pfd[0], 0) < 0) { close(pfd[0]); return 1; }\n");
    c.push_str("  close(pfd[0]);\n");
    c.push_str("  char **nargv = (char **)calloc((size_t)argc + 4, sizeof(char *));\n");
    let _ = writeln!(c, "  nargv[0] = (char *)\"{escaped_drv}\";");
    c.push_str("  nargv[1] = (char *)\"exec-bundle\";\n");
    let _ = writeln!(c, "  nargv[2] = (char *)\"{opt_flag}\";");
    c.push_str(
        "  if (argc > 1) { nargv[3] = (char *)\"--\"; for (int i = 1; i < argc; ++i) nargv[i + 3] = argv[i]; }\n",
    );
    let _ = writeln!(c, "  execv(\"{escaped_drv}\", nargv);");
    c.push_str("  free(nargv);\n");
    c.push_str("  return 127;\n");
    c.push_str("#endif\n");
}
