// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-`#[cfg]` Windows `MSVC` and SDK toolchain discovery (`rook-codegen::msvc`).
//!
//! Resolves `Visual Studio` (`vswhere.exe`), Windows 10/11 SDK (`UCRT`/`um`), `clang`, `clang-cl`,
//! `lld-link`, and `cl.exe`/`link.exe` behind [`MsvcProbePort`] for deterministic cross-platform tests.

use crate::context::{OptLevel, TargetConfig};
use crate::target_spec::{CrtLinkage, MsvcArch};
use rook_error::{RookError, RookResult};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Parsed four-part numeric toolchain or SDK version (`major.minor.build.revision`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SdkVersion(
    /// Major version component (e.g., `10` or `14`).
    pub u32,
    /// Minor version component (e.g., `0` or `42`).
    pub u32,
    /// Build number component (e.g., `26100` or `34433`).
    pub u32,
    /// Revision component (e.g., `0`).
    pub u32,
);

impl SdkVersion {
    /// Parses a dotted numeric version directory name (`"10.0.26100.0"` or `"14.42.34433"`).
    ///
    /// # Arguments
    /// * `raw` - Directory name or version string (trailing `/` or `\` is stripped).
    ///
    /// # Returns
    /// `Some(SdkVersion)` when `raw` has `2..=4` base-10 integer segments, otherwise `None`.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_end_matches(['/', '\\']);
        let mut parts = [0_u32; 4];
        let mut count: usize = 0;
        for seg in trimmed.split('.') {
            if seg.is_empty() {
                return None;
            }
            let slot = parts.get_mut(count)?;
            *slot = seg.parse::<u32>().ok()?;
            count = count.saturating_add(1);
        }
        if count < 2 {
            return None;
        }
        let [a, b, c, d] = parts;
        Some(Self(a, b, c, d))
    }
}

/// Hexagonal host probe interface decoupling `MSVC` & Windows SDK discovery from the host OS.
pub trait MsvcProbePort {
    /// Reads an environment variable value when set and non-empty.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// `Some(value)` when `key` is set to a non-empty string, else `None`.
    fn read_env(&self, key: &str) -> Option<String>;

    /// Returns `true` if `path` exists as a regular file.
    ///
    /// # Arguments
    /// * `path` - Candidate file path.
    ///
    /// # Returns
    /// `true` when `path` is a regular file.
    fn is_file(&self, path: &Path) -> bool;

    /// Returns `true` if `path` exists as a directory.
    ///
    /// # Arguments
    /// * `path` - Candidate directory path.
    ///
    /// # Returns
    /// `true` when `path` is an existing directory.
    fn is_dir(&self, path: &Path) -> bool;

    /// Lists sorted child entry names inside `dir` (returning an empty vector if `dir` is unreadable).
    ///
    /// # Arguments
    /// * `dir` - Parent directory path to inspect.
    ///
    /// # Returns
    /// Sorted list of immediate entry names.
    fn list_dir_names(&self, dir: &Path) -> Vec<String>;

    /// Invokes `bin` with `args` and returns `Some(stdout)` iff it exits with status `0`.
    ///
    /// # Arguments
    /// * `bin` - Executable path.
    /// * `args` - Command-line arguments.
    ///
    /// # Returns
    /// `Some(stdout)` on exit code `0`, otherwise `None`.
    fn run_probe_stdout(&self, bin: &Path, args: &[&str]) -> Option<String>;
}

/// Production [`MsvcProbePort`] backed by `std::env`, `std::fs`, and `std::process::Command`.
#[derive(Debug, Clone, Copy, Default)]
pub struct OsMsvcProbe;

impl MsvcProbePort for OsMsvcProbe {
    /// Reads `key` via `std::env::var`, filtering out empty values.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// Non-empty `Some(String)` or `None`.
    fn read_env(&self, key: &str) -> Option<String> {
        std::env::var(key).ok().filter(|v| !v.trim().is_empty())
    }

    /// Checks `path.is_file()`.
    ///
    /// # Arguments
    /// * `path` - File path.
    ///
    /// # Returns
    /// `true` if `path` is a regular file.
    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    /// Checks `path.is_dir()`.
    ///
    /// # Arguments
    /// * `path` - Directory path.
    ///
    /// # Returns
    /// `true` if `path` is a directory.
    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    /// Lists sorted entry names in `dir` via `std::fs::read_dir`.
    ///
    /// # Arguments
    /// * `dir` - Directory path.
    ///
    /// # Returns
    /// Sorted child names (empty when `dir` cannot be read).
    fn list_dir_names(&self, dir: &Path) -> Vec<String> {
        let Ok(rd) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = rd
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Runs `bin` with `args` and captures UTF-8 stdout on exit status `0`.
    ///
    /// # Arguments
    /// * `bin` - Executable path.
    /// * `args` - Arguments slice.
    ///
    /// # Returns
    /// `Some(stdout)` on zero exit status, else `None`.
    fn run_probe_stdout(&self, bin: &Path, args: &[&str]) -> Option<String> {
        Command::new(bin)
            .args(args)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// Strongly-typed `vswhere.exe -format json -utf8` installation record.
#[derive(Debug, Deserialize)]
struct VsWhereInstallEntry {
    /// Optional Visual Studio root directory reported by `vswhere.exe`.
    #[serde(rename = "installationPath", default)]
    installation_path: Option<String>,
}

/// Parses `vswhere.exe -format json -utf8` output into ordered Visual Studio installation root paths.
///
/// # Arguments
/// * `raw_json` - UTF-8 JSON array emitted by `vswhere.exe`.
///
/// # Returns
/// Vector of discovered `installationPath` directories.
///
/// # Errors
/// Returns [`RookError::WindowsSdkIncomplete`] (`E0802`) if `raw_json` is not a valid JSON array.
pub fn parse_vswhere_json(raw_json: &str) -> RookResult<Vec<PathBuf>> {
    let entries: Vec<VsWhereInstallEntry> =
        serde_json::from_str(raw_json).map_err(|err| RookError::WindowsSdkIncomplete {
            component: "vswhere",
            detail: format!("invalid vswhere JSON output: {err}"),
        })?;
    let mut roots = Vec::new();
    for entry in entries {
        if let Some(inst_str) = entry.installation_path.as_deref() {
            let trimmed = inst_str.trim();
            if !trimmed.is_empty() {
                roots.push(PathBuf::from(trimmed));
            }
        }
    }
    Ok(roots)
}

/// Validated Visual Studio `VC\Tools\MSVC` and Windows 10/11 SDK (`ucrt` / `um` / `shared`) layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsvcSdkLayout {
    /// Root `VC\Tools\MSVC\<ver>` directory.
    pub vc_tools_dir: PathBuf,
    /// `VC\Tools\MSVC\<ver>\include` header directory.
    pub vc_include_dir: PathBuf,
    /// `VC\Tools\MSVC\<ver>\lib\<arch>` library directory (`libcmt.lib`, `msvcrt.lib`, `vcruntime.lib`).
    pub vc_lib_dir: PathBuf,
    /// Windows Kits 10 root directory (e.g., `C:\Program Files (x86)\Windows Kits\10`).
    pub winsdk_root: PathBuf,
    /// Selected four-part Windows SDK version string (e.g., `"10.0.26100.0"`).
    pub winsdk_version: String,
    /// `Include\<ver>\ucrt` header directory.
    pub ucrt_include_dir: PathBuf,
    /// `Include\<ver>\um` Win32 header directory (`windows.h`).
    pub um_include_dir: PathBuf,
    /// `Include\<ver>\shared` header directory.
    pub shared_include_dir: PathBuf,
    /// `Lib\<ver>\ucrt\<arch>` library directory (`ucrt.lib`).
    pub ucrt_lib_dir: PathBuf,
    /// `Lib\<ver>\um\<arch>` Win32 import library directory (`kernel32.lib`).
    pub um_lib_dir: PathBuf,
}

impl MsvcSdkLayout {
    /// Synthesizes semicolon-delimited `INCLUDE` and `LIB` environment variables for child MSVC/Clang processes.
    ///
    /// # Arguments
    /// * `existing_include` - Optional pre-existing `INCLUDE` value to append.
    /// * `existing_lib` - Optional pre-existing `LIB` value to append.
    ///
    /// # Returns
    /// Two-element vector `[("INCLUDE", ...), ("LIB", ...)]`.
    #[must_use]
    pub fn synthesized_env(
        &self,
        existing_include: Option<&str>,
        existing_lib: Option<&str>,
    ) -> Vec<(String, String)> {
        let mut inc_parts = vec![
            self.vc_include_dir.to_string_lossy().into_owned(),
            self.ucrt_include_dir.to_string_lossy().into_owned(),
            self.um_include_dir.to_string_lossy().into_owned(),
            self.shared_include_dir.to_string_lossy().into_owned(),
        ];
        if let Some(ext_inc) = existing_include.filter(|s| !s.trim().is_empty()) {
            inc_parts.push(ext_inc.to_owned());
        }
        let mut lib_parts = vec![
            self.vc_lib_dir.to_string_lossy().into_owned(),
            self.ucrt_lib_dir.to_string_lossy().into_owned(),
            self.um_lib_dir.to_string_lossy().into_owned(),
        ];
        if let Some(ext_lib) = existing_lib.filter(|s| !s.trim().is_empty()) {
            lib_parts.push(ext_lib.to_owned());
        }
        vec![
            ("INCLUDE".to_owned(), inc_parts.join(";")),
            ("LIB".to_owned(), lib_parts.join(";")),
        ]
    }
}

/// Picks the child directory inside `parent` with the highest numeric [`SdkVersion`].
///
/// # Arguments
/// * `parent` - Parent directory containing version-named subdirectories.
/// * `probe` - [`MsvcProbePort`].
///
/// # Returns
/// `Some((version_string, subdir_path))` for the highest valid version subdir, else `None`.
#[must_use]
fn pick_highest_version_subdir(
    parent: &Path,
    probe: &dyn MsvcProbePort,
) -> Option<(String, PathBuf)> {
    let mut candidates: Vec<(SdkVersion, String, PathBuf)> = Vec::new();
    for name in probe.list_dir_names(parent) {
        if let Some(ver) = SdkVersion::parse(&name) {
            let full = parent.join(&name);
            if probe.is_dir(&full) {
                candidates.push((ver, name, full));
            }
        }
    }
    candidates.sort_by_key(|a| a.0);
    candidates.pop().map(|(_, name, full)| (name, full))
}

/// Collects candidate Visual Studio installation roots from environment variables, `vswhere.exe`, and standard paths.
///
/// # Arguments
/// * `probe` - [`MsvcProbePort`].
///
/// # Returns
/// Ordered list of candidate Visual Studio installation directories.
#[must_use]
pub fn discover_vs_install_roots(probe: &dyn MsvcProbePort) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(vs_env) = probe.read_env("VSINSTALLDIR") {
        roots.push(PathBuf::from(vs_env));
    }
    let pf_x86 = probe
        .read_env("ProgramFiles(x86)")
        .unwrap_or_else(|| r"C:\Program Files (x86)".to_owned());
    let vswhere = PathBuf::from(&pf_x86)
        .join("Microsoft Visual Studio")
        .join("Installer")
        .join("vswhere.exe");
    if probe.is_file(&vswhere)
        && let Some(json) = probe.run_probe_stdout(
            &vswhere,
            &["-latest", "-products", "*", "-format", "json", "-utf8"],
        )
        && let Ok(parsed) = parse_vswhere_json(&json)
    {
        roots.extend(parsed);
    }
    let pf = probe
        .read_env("ProgramFiles")
        .unwrap_or_else(|| r"C:\Program Files".to_owned());
    let vs_base = PathBuf::from(&pf).join("Microsoft Visual Studio");
    for year in ["2026", "2022", "18", "17"] {
        for edition in ["Enterprise", "Professional", "Community", "BuildTools"] {
            let candidate = vs_base.join(year).join(edition);
            if probe.is_dir(&candidate) {
                roots.push(candidate);
            }
        }
    }
    roots
}

/// Discovers and validates a complete [`MsvcSdkLayout`] for `arch` using `probe`.
///
/// # Arguments
/// * `arch` - Target [`MsvcArch`] (`X64`, `Arm64`, or `Arm64Ec`).
/// * `probe` - [`MsvcProbePort`].
///
/// # Returns
/// Validated [`MsvcSdkLayout`].
///
/// # Errors
/// Returns [`RookError::WindowsSdkIncomplete`] (`E0802`) if `VC\Tools\MSVC` or Windows 10/11 SDK
/// headers/libraries cannot be located.
pub fn discover_sdk_layout(arch: MsvcArch, probe: &dyn MsvcProbePort) -> RookResult<MsvcSdkLayout> {
    let vc_tools_dir = if let Some(explicit_vc) = probe.read_env("VCToolsInstallDir") {
        PathBuf::from(explicit_vc)
    } else {
        let vs_roots = discover_vs_install_roots(probe);
        let mut found_vc: Option<PathBuf> = None;
        for root in &vs_roots {
            let msvc_parent = root.join("VC").join("Tools").join("MSVC");
            if let Some((_, best_dir)) = pick_highest_version_subdir(&msvc_parent, probe) {
                found_vc = Some(best_dir);
                break;
            }
        }
        found_vc.ok_or_else(|| RookError::WindowsSdkIncomplete {
            component: "VC\\Tools\\MSVC",
            detail: "no Visual Studio VC\\Tools\\MSVC\\<version> directory found".to_owned(),
        })?
    };

    let lib_sub = arch.sdk_lib_subdir();
    let vc_include_dir = vc_tools_dir.join("include");
    let vc_lib_dir = vc_tools_dir.join("lib").join(lib_sub);
    if !probe.is_dir(&vc_include_dir) || !probe.is_dir(&vc_lib_dir) {
        return Err(RookError::WindowsSdkIncomplete {
            component: "VC\\Tools\\MSVC",
            detail: format!(
                "missing include ('{}') or {} lib ('{}') directory",
                vc_include_dir.display(),
                lib_sub,
                vc_lib_dir.display()
            ),
        });
    }

    let winsdk_root = probe
        .read_env("WindowsSdkDir")
        .or_else(|| probe.read_env("UniversalCRTSdkDir"))
        .map_or_else(
            || {
                let pf_x86 = probe
                    .read_env("ProgramFiles(x86)")
                    .unwrap_or_else(|| r"C:\Program Files (x86)".to_owned());
                PathBuf::from(pf_x86).join("Windows Kits").join("10")
            },
            PathBuf::from,
        );

    let include_parent = winsdk_root.join("Include");
    let winsdk_version = if let Some(ver_env) = probe
        .read_env("WindowsSDKVersion")
        .or_else(|| probe.read_env("UCRTVersion"))
    {
        ver_env.trim().trim_end_matches(['/', '\\']).to_owned()
    } else {
        pick_highest_version_subdir(&include_parent, probe)
            .map(|(ver_str, _)| ver_str)
            .ok_or_else(|| RookError::WindowsSdkIncomplete {
                component: "Windows Kits\\10\\Include",
                detail: format!(
                    "no Windows 10/11 SDK version directory found under '{}'",
                    include_parent.display()
                ),
            })?
    };

    let inc_ver = include_parent.join(&winsdk_version);
    let lib_ver = winsdk_root.join("Lib").join(&winsdk_version);
    let ucrt_include_dir = inc_ver.join("ucrt");
    let um_include_dir = inc_ver.join("um");
    let shared_include_dir = inc_ver.join("shared");
    let ucrt_lib_dir = lib_ver.join("ucrt").join(lib_sub);
    let um_lib_dir = lib_ver.join("um").join(lib_sub);

    for (comp, req_dir) in [
        ("ucrt-include", &ucrt_include_dir),
        ("um-include", &um_include_dir),
        ("shared-include", &shared_include_dir),
        ("ucrt-lib", &ucrt_lib_dir),
        ("um-lib", &um_lib_dir),
    ] {
        if !probe.is_dir(req_dir) {
            return Err(RookError::WindowsSdkIncomplete {
                component: comp,
                detail: format!("missing required SDK directory '{}'", req_dir.display()),
            });
        }
    }

    Ok(MsvcSdkLayout {
        vc_tools_dir,
        vc_include_dir,
        vc_lib_dir,
        winsdk_root,
        winsdk_version,
        ucrt_include_dir,
        um_include_dir,
        shared_include_dir,
        ucrt_lib_dir,
        um_lib_dir,
    })
}

/// Compiler frontend flavor used when driving Windows `PE`/`COFF` compilation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowsCompilerKind {
    /// GNU-style `clang` / `clang.exe` targeting `*-pc-windows-msvc` (accepts `.ll` and `.c`).
    ClangGnuDriver,
    /// MSVC-compatible `clang-cl` / `clang-cl.exe` driver (accepts `/clang:-x /clang:ir` `.ll` and `.c`).
    ClangClDriver,
    /// Pure Visual Studio `cl.exe` C/C++ compiler paired with `link.exe` (accepts `.c` and `.obj`).
    MsvcClExe,
}

impl WindowsCompilerKind {
    /// Classifies a compiler binary path or command name into its [`WindowsCompilerKind`].
    ///
    /// # Arguments
    /// * `compiler_path` - Path or executable stem (e.g., `"clang.exe"`, `"clang-cl.exe"`, `"cl.exe"`).
    ///
    /// # Returns
    /// Matching [`WindowsCompilerKind`].
    #[must_use]
    pub fn classify_binary(compiler_path: &Path) -> Self {
        let stem = compiler_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("clang")
            .to_ascii_lowercase();
        if stem.contains("clang-cl") {
            Self::ClangClDriver
        } else if stem == "cl" {
            Self::MsvcClExe
        } else {
            Self::ClangGnuDriver
        }
    }
}

/// `PE`/`COFF` linker flavor paired with a [`WindowsCompilerKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PeLinkerKind {
    /// LLVM `lld-link.exe` (`3x`–`10x` faster parallel `COFF` linker with native `ThinLTO` cache).
    LldLink,
    /// Microsoft Visual Studio `link.exe` (`/LTCG`, `/OPT:REF,ICF`).
    MsvcLink,
}

/// Resolved Windows C/LLVM compiler, `PE`/`COFF` linker, and optional [`MsvcSdkLayout`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWindowsToolchain {
    /// Compiler driver flavor (`ClangGnuDriver`, `ClangClDriver`, or `MsvcClExe`).
    pub kind: WindowsCompilerKind,
    /// Resolved path to the compiler executable.
    pub compiler_bin: PathBuf,
    /// Selected `PE`/`COFF` linker flavor (`LldLink` preferred when present).
    pub linker_kind: PeLinkerKind,
    /// Optional explicit linker executable path (`lld-link.exe` or `link.exe`).
    pub linker_bin: Option<PathBuf>,
    /// Optional discovered [`MsvcSdkLayout`] supplying `INCLUDE` and `LIB` paths.
    pub sdk: Option<MsvcSdkLayout>,
}

/// Searches `PATH` (`;` and `:` aware via `split_paths_portable`) for any candidate executable filename.
///
/// # Arguments
/// * `path_env` - Raw `PATH` environment string.
/// * `names` - Candidate executable filenames (e.g., `&["clang.exe", "clang"]`).
/// * `probe` - [`MsvcProbePort`].
///
/// # Returns
/// First matching executable [`PathBuf`], or `None`.
#[must_use]
fn find_in_path_env(
    path_env: Option<&str>,
    names: &[&str],
    probe: &dyn MsvcProbePort,
) -> Option<PathBuf> {
    let raw = path_env?;
    let sep = if raw.contains(';') { ';' } else { ':' };
    for seg in raw.split(sep).filter(|s| !s.trim().is_empty()) {
        let dir = PathBuf::from(seg.trim());
        for &name in names {
            let cand = dir.join(name);
            if probe.is_file(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

/// Collects candidate Visual Studio and standalone `LLVM\bin` directories ordered for `arch`.
///
/// Probes the native `ARM64` Visual Studio `LLVM` subdirectory before `x64` when targeting
/// `MsvcArch::Arm64` or `MsvcArch::Arm64Ec`, and `x64` before `ARM64` when targeting `MsvcArch::X64`.
///
/// # Arguments
/// * `arch` - Target [`MsvcArch`] governing `LLVM\bin` architecture search priority.
/// * `probe` - [`MsvcProbePort`] environment/filesystem query implementation.
///
/// # Returns
/// Ordered candidate LLVM binary directories.
fn candidate_llvm_bin_dirs(arch: MsvcArch, probe: &dyn MsvcProbePort) -> Vec<PathBuf> {
    let mut llvm_bin_dirs: Vec<PathBuf> = Vec::new();
    let arch_subdirs = match arch {
        MsvcArch::X64 => ["x64", "ARM64"],
        MsvcArch::Arm64 | MsvcArch::Arm64Ec => ["ARM64", "x64"],
    };
    for vs_root in discover_vs_install_roots(probe) {
        let vc_llvm = vs_root.join("VC").join("Tools").join("Llvm");
        for sub in arch_subdirs {
            llvm_bin_dirs.push(vc_llvm.join(sub).join("bin"));
        }
    }
    let pf = probe
        .read_env("ProgramFiles")
        .unwrap_or_else(|| r"C:\Program Files".to_owned());
    llvm_bin_dirs.push(PathBuf::from(pf).join("LLVM").join("bin"));
    llvm_bin_dirs
}

/// Resolves the best available Windows compiler + linker toolchain for `arch` via `probe`.
///
/// Search order:
/// 1. Explicit `ROOK_CC` environment variable.
/// 2. Visual Studio bundled `LLVM` (`<vs>\VC\Tools\Llvm\{x64,ARM64}\bin`) & `%ProgramFiles%\LLVM\bin`.
/// 3. `clang.exe` / `clang` / `clang-cl.exe` / `clang-cl` on `PATH`.
/// 4. Visual Studio `cl.exe` + `link.exe` inside `<vc_tools_dir>\bin\Host{x64,arm64}\{x64,arm64}`.
///
/// # Arguments
/// * `arch` - Target [`MsvcArch`].
/// * `probe` - [`MsvcProbePort`] implementation.
///
/// # Returns
/// Validated [`ResolvedWindowsToolchain`].
///
/// # Errors
/// Returns [`RookError::MsvcToolchainNotFound`] (`E0801`) when no usable compiler can be found, or
/// [`RookError::WindowsSdkIncomplete`] (`E0802`) when `cl.exe` is selected without a valid Windows SDK.
pub fn resolve_windows_toolchain(
    arch: MsvcArch,
    probe: &dyn MsvcProbePort,
) -> RookResult<ResolvedWindowsToolchain> {
    let sdk = discover_sdk_layout(arch, probe).ok();
    let path_env = probe.read_env("PATH");

    // 1. Honor explicit `ROOK_CC` override first.
    if let Some(explicit_cc) = probe.read_env("ROOK_CC") {
        let explicit_path = PathBuf::from(&explicit_cc);
        let resolved_cc = if probe.is_file(&explicit_path) {
            Some(explicit_path)
        } else {
            find_in_path_env(path_env.as_deref(), &[explicit_cc.as_str()], probe)
        };
        let Some(compiler_bin) = resolved_cc else {
            return Err(RookError::MsvcToolchainNotFound {
                searched_locations: format!("ROOK_CC='{explicit_cc}' and PATH"),
                reason: "explicit ROOK_CC binary does not exist".to_owned(),
            });
        };
        let kind = WindowsCompilerKind::classify_binary(&compiler_bin);
        if kind == WindowsCompilerKind::MsvcClExe && sdk.is_none() {
            let _ = discover_sdk_layout(arch, probe)?;
        }
        let (linker_kind, linker_bin) =
            detect_companion_linker(&compiler_bin, sdk.as_ref(), arch, probe);
        return Ok(ResolvedWindowsToolchain {
            kind,
            compiler_bin,
            linker_kind,
            linker_bin,
            sdk,
        });
    }

    // 2. Probe Visual Studio bundled LLVM & standalone LLVM (`clang.exe` / `clang-cl.exe` + `lld-link.exe`).
    for bin_dir in candidate_llvm_bin_dirs(arch, probe) {
        for (exe_name, kind) in [
            ("clang.exe", WindowsCompilerKind::ClangGnuDriver),
            ("clang-cl.exe", WindowsCompilerKind::ClangClDriver),
        ] {
            let cand = bin_dir.join(exe_name);
            if probe.is_file(&cand) {
                let (linker_kind, linker_bin) =
                    detect_companion_linker(&cand, sdk.as_ref(), arch, probe);
                return Ok(ResolvedWindowsToolchain {
                    kind,
                    compiler_bin: cand,
                    linker_kind,
                    linker_bin,
                    sdk,
                });
            }
        }
    }

    // 3. Probe `PATH` for `clang.exe`, `clang`, `clang-cl.exe`, `clang-cl`.
    if let Some(path_clang) = find_in_path_env(
        path_env.as_deref(),
        &["clang.exe", "clang", "clang-cl.exe", "clang-cl"],
        probe,
    ) {
        let kind = WindowsCompilerKind::classify_binary(&path_clang);
        let (linker_kind, linker_bin) =
            detect_companion_linker(&path_clang, sdk.as_ref(), arch, probe);
        return Ok(ResolvedWindowsToolchain {
            kind,
            compiler_bin: path_clang,
            linker_kind,
            linker_bin,
            sdk,
        });
    }

    // 4. Fallback to pure Visual Studio `cl.exe` + `link.exe` inside discovered `VC\Tools\MSVC`.
    if let Some(valid_sdk) = sdk {
        let sub = arch.sdk_lib_subdir();
        for host_dir in ["Hostx64", "Hostarm64"] {
            let bin_dir = valid_sdk.vc_tools_dir.join("bin").join(host_dir).join(sub);
            let cl_bin = bin_dir.join("cl.exe");
            if probe.is_file(&cl_bin) {
                let link_bin = bin_dir.join("link.exe");
                let linker_bin = probe.is_file(&link_bin).then_some(link_bin);
                return Ok(ResolvedWindowsToolchain {
                    kind: WindowsCompilerKind::MsvcClExe,
                    compiler_bin: cl_bin,
                    linker_kind: PeLinkerKind::MsvcLink,
                    linker_bin,
                    sdk: Some(valid_sdk),
                });
            }
        }
    }

    Err(RookError::MsvcToolchainNotFound {
        searched_locations: "ROOK_CC, Visual Studio VC\\Tools\\Llvm, Program Files\\LLVM\\bin, PATH, VC\\Tools\\MSVC\\bin".to_owned(),
        reason: "no clang.exe, clang-cl.exe, or cl.exe executable was found".to_owned(),
    })
}

/// Detects `lld-link` beside `compiler_bin` (falling back to MSVC `link.exe` when absent).
///
/// # Arguments
/// * `compiler_bin` - Resolved compiler path.
/// * `sdk` - Optional [`MsvcSdkLayout`].
/// * `arch` - Target [`MsvcArch`].
/// * `probe` - [`MsvcProbePort`].
///
/// # Returns
/// Pair `(PeLinkerKind, Option<PathBuf>)`.
#[must_use]
pub fn detect_companion_linker(
    compiler_bin: &Path,
    sdk: Option<&MsvcSdkLayout>,
    arch: MsvcArch,
    probe: &dyn MsvcProbePort,
) -> (PeLinkerKind, Option<PathBuf>) {
    if let Some(parent) = compiler_bin.parent() {
        for lld_name in ["lld-link.exe", "lld-link"] {
            let lld = parent.join(lld_name);
            if probe.is_file(&lld) {
                return (PeLinkerKind::LldLink, Some(lld));
            }
        }
    }
    if let Some(valid_sdk) = sdk {
        let sub = arch.sdk_lib_subdir();
        let host_dirs = match arch {
            MsvcArch::X64 => ["Hostx64", "Hostarm64"],
            MsvcArch::Arm64 | MsvcArch::Arm64Ec => ["Hostarm64", "Hostx64"],
        };
        for host_dir in host_dirs {
            let link_exe = valid_sdk
                .vc_tools_dir
                .join("bin")
                .join(host_dir)
                .join(sub)
                .join("link.exe");
            if probe.is_file(&link_exe) {
                return (PeLinkerKind::MsvcLink, Some(link_exe));
            }
        }
    }
    (PeLinkerKind::MsvcLink, None)
}

impl ResolvedWindowsToolchain {
    /// Returns `PE`/`COFF` dead-stripping, `ICF`, reproducibility, and `CET`/`ASLR` security flags
    /// formatted for `self.kind` at optimization level `opt`.
    ///
    /// # Arguments
    /// * `target` - Active [`TargetConfig`].
    /// * `opt` - Optimization level (`-O0`..`-O3`).
    ///
    /// # Returns
    /// Ordered vector of linker optimization and hardening flags.
    #[must_use]
    pub fn pe_linker_opt_flags(&self, target: &TargetConfig, opt: OptLevel) -> Vec<String> {
        let raw_flags = pe_raw_link_flags(&target.triple, opt);
        match self.kind {
            WindowsCompilerKind::ClangGnuDriver | WindowsCompilerKind::ClangClDriver => raw_flags
                .into_iter()
                .flat_map(|f| ["-Xlinker".to_owned(), f.to_owned()])
                .collect(),
            WindowsCompilerKind::MsvcClExe => raw_flags.into_iter().map(str::to_owned).collect(),
        }
    }

    /// Builds command-line arguments compiling textual LLVM IR (`src_ll`) to target assembly (`out_asm`).
    ///
    /// # Arguments
    /// * `target` - [`TargetConfig`].
    /// * `opt` - [`OptLevel`].
    /// * `src_ll` - Input `.ll` path.
    /// * `out_asm` - Output `.asm`/`.s` path.
    ///
    /// # Returns
    /// Complete argument vector for `self.compiler_bin`.
    ///
    /// # Errors
    /// Returns [`RookError::Codegen`] if `self.kind == WindowsCompilerKind::MsvcClExe` (`cl.exe` does not ingest textual LLVM `.ll` directly).
    pub fn build_ir_to_asm_args(
        &self,
        target: &TargetConfig,
        opt: OptLevel,
        src_ll: &Path,
        out_asm: &Path,
    ) -> RookResult<Vec<String>> {
        let src_s = src_ll.to_string_lossy().into_owned();
        let out_s = out_asm.to_string_lossy().into_owned();
        match self.kind {
            WindowsCompilerKind::ClangGnuDriver => Ok(vec![
                format!("--target={}", target.triple),
                opt.as_clang_flag().to_owned(),
                "-Wno-override-module".to_owned(),
                "-S".to_owned(),
                src_s,
                "-o".to_owned(),
                out_s,
            ]),
            WindowsCompilerKind::ClangClDriver => Ok(vec![
                "/nologo".to_owned(),
                format!("/clang:--target={}", target.triple),
                clang_cl_opt_flag(opt).to_owned(),
                "/clang:-Wno-override-module".to_owned(),
                "/clang:-x".to_owned(),
                "/clang:ir".to_owned(),
                src_s,
                "/clang:-S".to_owned(),
                format!("/clang:-o{out_s}"),
            ]),
            WindowsCompilerKind::MsvcClExe => Err(RookError::Codegen {
                message: "MSVC cl.exe cannot compile textual LLVM IR (.ll) to assembly directly; install clang/clang-cl".to_owned(),
            }),
        }
    }

    /// Builds command-line arguments compiling textual LLVM IR (`src_ll`) to a `COFF` object (`out_obj`).
    ///
    /// # Arguments
    /// * `target` - [`TargetConfig`].
    /// * `opt` - [`OptLevel`].
    /// * `src_ll` - Input `.ll` path.
    /// * `out_obj` - Output `.obj` path.
    ///
    /// # Returns
    /// Complete argument vector for `self.compiler_bin`.
    ///
    /// # Errors
    /// Returns [`RookError::Codegen`] if `self.kind == WindowsCompilerKind::MsvcClExe`.
    pub fn build_ir_to_obj_args(
        &self,
        target: &TargetConfig,
        opt: OptLevel,
        src_ll: &Path,
        out_obj: &Path,
    ) -> RookResult<Vec<String>> {
        let src_s = src_ll.to_string_lossy().into_owned();
        let out_s = out_obj.to_string_lossy().into_owned();
        match self.kind {
            WindowsCompilerKind::ClangGnuDriver => Ok(vec![
                format!("--target={}", target.triple),
                opt.as_clang_flag().to_owned(),
                "-Wno-override-module".to_owned(),
                "-ffunction-sections".to_owned(),
                "-fdata-sections".to_owned(),
                "-c".to_owned(),
                src_s,
                "-o".to_owned(),
                out_s,
            ]),
            WindowsCompilerKind::ClangClDriver => Ok(vec![
                "/nologo".to_owned(),
                format!("/clang:--target={}", target.triple),
                clang_cl_opt_flag(opt).to_owned(),
                "/Gw".to_owned(),
                "/Gy".to_owned(),
                "/clang:-Wno-override-module".to_owned(),
                "/clang:-x".to_owned(),
                "/clang:ir".to_owned(),
                "/c".to_owned(),
                src_s,
                format!("/Fo{out_s}"),
            ]),
            WindowsCompilerKind::MsvcClExe => Err(RookError::Codegen {
                message: "MSVC cl.exe cannot compile textual LLVM IR (.ll) to COFF .obj directly; install clang/clang-cl".to_owned(),
            }),
        }
    }

    /// Builds command-line arguments compiling and linking a standalone `PE`/`COFF` `.exe` at `out_exe`.
    ///
    /// Supports single-invocation `.ll` + `.c` under `clang`/`clang-cl` as well as pure-C launcher
    /// compilation + `/LTCG` `/OPT:REF,ICF` linking under `cl.exe`!
    ///
    /// # Arguments
    /// * `target` - [`TargetConfig`] (supplying triple, CPU features, and [`CrtLinkage`]).
    /// * `opt` - [`OptLevel`].
    /// * `inputs` - `(ir_input, c_input)` optional `.ll` and `.c` translation unit paths.
    /// * `import_lib_dir` - Optional directory containing `rook_driver.dll.lib`.
    /// * `out_exe` - Output `.exe` path.
    ///
    /// # Returns
    /// Complete argument vector for `self.compiler_bin`.
    #[must_use]
    pub fn build_compile_and_link_exe_args(
        &self,
        target: &TargetConfig,
        opt: OptLevel,
        inputs: (Option<&Path>, Option<&Path>),
        import_lib_dir: Option<&Path>,
        out_exe: &Path,
    ) -> Vec<String> {
        let (ir_input, c_input) = inputs;
        let out_s = out_exe.to_string_lossy().into_owned();
        match self.kind {
            WindowsCompilerKind::ClangGnuDriver => {
                let mut args = vec![
                    format!("--target={}", target.triple),
                    opt.as_clang_flag().to_owned(),
                    "-Wno-override-module".to_owned(),
                ];
                if matches!(opt, OptLevel::O2 | OptLevel::O3) {
                    args.push("-ffunction-sections".to_owned());
                    args.push("-fdata-sections".to_owned());
                }
                if self.linker_kind == PeLinkerKind::LldLink {
                    args.push("-fuse-ld=lld".to_owned());
                }
                if target.crt_linkage == CrtLinkage::StaticMt {
                    args.push("-D_MT".to_owned());
                    args.push("-Xclang".to_owned());
                    args.push("--dependent-lib=libcmt".to_owned());
                }
                if let Some(ll_p) = ir_input {
                    args.push(ll_p.to_string_lossy().into_owned());
                }
                if let Some(c_p) = c_input {
                    args.push(c_p.to_string_lossy().into_owned());
                }
                if let Some(lib_dir) = import_lib_dir {
                    args.push("-Xlinker".to_owned());
                    args.push(format!("/LIBPATH:{}", lib_dir.display()));
                    args.push("-Xlinker".to_owned());
                    args.push("rook_driver.dll.lib".to_owned());
                }
                args.extend(self.pe_linker_opt_flags(target, opt));
                args.push("-o".to_owned());
                args.push(out_s);
                args
            }
            WindowsCompilerKind::ClangClDriver => {
                let mut args = vec![
                    "/nologo".to_owned(),
                    "/utf-8".to_owned(),
                    format!("/clang:--target={}", target.triple),
                    target.crt_linkage.as_cl_flag().to_owned(),
                    clang_cl_opt_flag(opt).to_owned(),
                    "/clang:-Wno-override-module".to_owned(),
                ];
                if matches!(opt, OptLevel::O2 | OptLevel::O3) {
                    args.push("/Gw".to_owned());
                    args.push("/Gy".to_owned());
                    args.push("/Zc:inline".to_owned());
                }
                if self.linker_kind == PeLinkerKind::LldLink {
                    args.push("-fuse-ld=lld".to_owned());
                }
                if let Some(ll_p) = ir_input {
                    args.push("/clang:-x".to_owned());
                    args.push("/clang:ir".to_owned());
                    args.push(ll_p.to_string_lossy().into_owned());
                }
                if let Some(c_p) = c_input {
                    args.push("/Tc".to_owned());
                    args.push(c_p.to_string_lossy().into_owned());
                }
                args.push(format!("/Fe{out_s}"));
                if let Some(lib_dir) = import_lib_dir {
                    args.push("-Xlinker".to_owned());
                    args.push(format!("/LIBPATH:{}", lib_dir.display()));
                    args.push("-Xlinker".to_owned());
                    args.push("rook_driver.dll.lib".to_owned());
                }
                args.extend(self.pe_linker_opt_flags(target, opt));
                args
            }
            WindowsCompilerKind::MsvcClExe => {
                self.build_msvc_cl_exe_args(target, opt, c_input, import_lib_dir, &out_s)
            }
        }
    }

    /// Builds pure Visual Studio `cl.exe` + `/link` command-line arguments for `out_exe`.
    ///
    /// # Arguments
    /// * `target` - [`TargetConfig`] supplying CRT linkage and SIMD tier.
    /// * `opt` - [`OptLevel`].
    /// * `c_input` - Optional C launcher file path.
    /// * `import_lib_dir` - Optional directory containing `rook_driver.dll.lib`.
    /// * `out_s` - Output `.exe` path string.
    ///
    /// # Returns
    /// Complete argument vector for `cl.exe`.
    fn build_msvc_cl_exe_args(
        &self,
        target: &TargetConfig,
        opt: OptLevel,
        c_input: Option<&Path>,
        import_lib_dir: Option<&Path>,
        out_s: &str,
    ) -> Vec<String> {
        let mut args = vec![
            "/nologo".to_owned(),
            "/utf-8".to_owned(),
            "/GS".to_owned(),
            target.crt_linkage.as_cl_flag().to_owned(),
        ];
        args.extend(
            msvc_cl_opt_flags(target, opt)
                .into_iter()
                .map(str::to_owned),
        );
        if let Some(c_p) = c_input {
            args.push("/TC".to_owned());
            args.push(c_p.to_string_lossy().into_owned());
        }
        args.push(format!("/Fe{out_s}"));
        args.push("/link".to_owned());
        args.push("/NOLOGO".to_owned());
        args.push("/SUBSYSTEM:CONSOLE".to_owned());
        if opt == OptLevel::O3 {
            args.push("/LTCG".to_owned());
        }
        if let Some(lib_dir) = import_lib_dir {
            args.push(format!("/LIBPATH:{}", lib_dir.display()));
            args.push("rook_driver.dll.lib".to_owned());
        }
        args.extend(self.pe_linker_opt_flags(target, opt));
        args
    }
}

/// Maps [`OptLevel`] to its `clang-cl` optimization flag.
///
/// # Arguments
/// * `opt` - [`OptLevel`].
///
/// # Returns
/// `"/Od"`, `"/O1"`, or `"/O2"`.
#[must_use]
const fn clang_cl_opt_flag(opt: OptLevel) -> &'static str {
    match opt {
        OptLevel::O0 => "/Od",
        OptLevel::O1 => "/O1",
        OptLevel::O2 | OptLevel::O3 => "/O2",
    }
}

/// Maps `(TargetConfig, OptLevel)` to pure Visual Studio `cl.exe` optimization & ISA flags.
///
/// Deliberately avoids `/fp:fast` so R's bit-exact `NA_real_` (`0x7ff80000000007a2`) payload
/// invariants are never corrupted by unsafe floating-point reassociation.
///
/// # Arguments
/// * `target` - [`TargetConfig`].
/// * `opt` - [`OptLevel`].
///
/// # Returns
/// Ordered static slice of `cl.exe` flags.
#[must_use]
fn msvc_cl_opt_flags(target: &TargetConfig, opt: OptLevel) -> Vec<&'static str> {
    let mut flags = match opt {
        OptLevel::O0 => vec!["/Od"],
        OptLevel::O1 => vec!["/O1", "/Oi", "/Zc:inline"],
        OptLevel::O2 => vec!["/O2", "/Oi", "/Ot", "/Gw", "/Gy", "/Zc:inline"],
        OptLevel::O3 => vec![
            "/O2",
            "/Ob3",
            "/Oi",
            "/Ot",
            "/GL",
            "/Gw",
            "/Gy",
            "/Zc:inline",
            "/fp:contract",
        ],
    };
    let lower_triple = target.triple.to_ascii_lowercase();
    if !lower_triple.contains("aarch64") && !lower_triple.contains("arm64") {
        if target.features.contains("+avx512f") {
            flags.push("/arch:AVX512");
        } else if target.features.contains("+avx2") {
            flags.push("/arch:AVX2");
        }
    }
    flags
}

/// Raw `link.exe` / `lld-link.exe` `PE`/`COFF` optimization, reproducibility, and security flags.
///
/// # Arguments
/// * `triple` - Target triple (used to gate x64-only `/CETCOMPAT`).
/// * `opt` - [`OptLevel`].
///
/// # Returns
/// Vector of raw `/FLAG` strings.
#[must_use]
pub fn pe_raw_link_flags(triple: &str, opt: OptLevel) -> Vec<&'static str> {
    let mut flags = vec![
        "/INCREMENTAL:NO",
        "/BREPRO",
        "/DYNAMICBASE",
        "/HIGHENTROPYVA",
    ];
    let lower = triple.to_ascii_lowercase();
    if lower.starts_with("x86_64") {
        flags.push("/CETCOMPAT");
    }
    if matches!(opt, OptLevel::O2 | OptLevel::O3) {
        flags.push("/OPT:REF");
        flags.push("/OPT:ICF");
    }
    flags
}
