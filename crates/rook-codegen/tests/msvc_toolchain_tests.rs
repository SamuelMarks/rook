// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exhaustive unit and branch-coverage tests for `rook-codegen` Windows `MSVC`, SDK discovery,
//! `clang-cl` / `cl.exe` / `lld-link` flag builders, `Win64Msvc` `sret` ABI lowering, `PE`/`COFF`
//! fused `LoadLibraryExW` launchers, and multi-width SIMD codegen (`target_spec`, `msvc`, `aot`, `llvm_ir`).
#![allow(clippy::too_many_lines)]

use rook_codegen::{
    BinaryObjectFormat, CallingConvAbi, ClangToolDriver, CodegenContext, CrtLinkage,
    ElementalKernelOp, HostArch, HostCpuCapabilities, HostOs, LinkerStripPolicy, LlvmToolDriver,
    MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType, MlirVal, MsvcArch,
    MsvcProbePort, OptLevel, OsMsvcProbe, PeLinkerKind, SdkVersion, SimdIsaTier, TargetArchFamily,
    TargetConfig, WindowsCompilerKind, build_pe_inproc_driver_ll, detect_companion_linker,
    discover_sdk_layout, discover_vs_install_roots, escape_win32_cmdline_arg,
    format_extern_sexp_abi_call, locate_driver_shared_lib_dir, parse_vswhere_json,
    pe_raw_link_flags, resolve_windows_toolchain, translate_mlir_to_llvm_ir,
};
use rook_error::{RookError, RookResult, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Deterministic in-memory [`MsvcProbePort`] for exercising every `MSVC`, `vswhere`, and Windows SDK branch.
#[derive(Default, Clone)]
struct MockMsvcProbe {
    /// Simulated environment variable map.
    env: BTreeMap<String, String>,
    /// Simulated regular file paths.
    files: BTreeSet<PathBuf>,
    /// Simulated directory paths.
    dirs: BTreeSet<PathBuf>,
    /// Simulated `(executable_path, stdout)` subprocess responses.
    probe_outputs: BTreeMap<PathBuf, String>,
}

impl MockMsvcProbe {
    /// Registers a regular file path and all of its ancestor directories.
    ///
    /// # Arguments
    /// * `path` - File path to register.
    fn add_file(&mut self, path: impl Into<PathBuf>) {
        let p = path.into();
        let mut cur = p.parent();
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() {
                break;
            }
            self.dirs.insert(dir.to_path_buf());
            cur = dir.parent();
        }
        self.files.insert(p);
    }

    /// Registers a directory path and all of its ancestor directories.
    ///
    /// # Arguments
    /// * `path` - Directory path to register.
    fn add_dir(&mut self, path: impl Into<PathBuf>) {
        let p = path.into();
        let mut cur = Some(p.as_path());
        while let Some(dir) = cur {
            if dir.as_os_str().is_empty() {
                break;
            }
            self.dirs.insert(dir.to_path_buf());
            cur = dir.parent();
        }
    }

    /// Populates a complete valid Visual Studio `MSVC` + Windows 10/11 SDK layout under `vs_root` and `sdk_root`.
    ///
    /// # Arguments
    /// * `vs_root` - Visual Studio root directory.
    /// * `msvc_ver` - `VC\Tools\MSVC\<ver>` directory name.
    /// * `sdk_root` - Windows Kits 10 root directory.
    /// * `sdk_ver` - Four-part Windows SDK version string.
    /// * `arch_sub` - `"x64"` or `"arm64"`.
    fn populate_valid_sdk(
        &mut self,
        vs_root: &Path,
        msvc_ver: &str,
        sdk_root: &Path,
        sdk_ver: &str,
        arch_sub: &str,
    ) {
        let vc = vs_root.join("VC").join("Tools").join("MSVC").join(msvc_ver);
        self.add_dir(vc.join("include"));
        self.add_dir(vc.join("lib").join(arch_sub));
        let inc = sdk_root.join("Include").join(sdk_ver);
        self.add_dir(inc.join("ucrt"));
        self.add_dir(inc.join("um"));
        self.add_dir(inc.join("shared"));
        let lib = sdk_root.join("Lib").join(sdk_ver);
        self.add_dir(lib.join("ucrt").join(arch_sub));
        self.add_dir(lib.join("um").join(arch_sub));
    }
}

impl MsvcProbePort for MockMsvcProbe {
    /// Reads `key` from `self.env`.
    ///
    /// # Arguments
    /// * `key` - Environment variable name.
    ///
    /// # Returns
    /// `Some(value)` when non-empty.
    fn read_env(&self, key: &str) -> Option<String> {
        self.env.get(key).filter(|v| !v.trim().is_empty()).cloned()
    }

    /// Checks membership in `self.files`.
    ///
    /// # Arguments
    /// * `path` - File path.
    ///
    /// # Returns
    /// `true` if registered as a file.
    fn is_file(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    /// Checks membership in `self.dirs`.
    ///
    /// # Arguments
    /// * `path` - Directory path.
    ///
    /// # Returns
    /// `true` if registered as a directory.
    fn is_dir(&self, path: &Path) -> bool {
        self.dirs.contains(path)
    }

    /// Returns sorted immediate child names under `dir`.
    ///
    /// # Arguments
    /// * `dir` - Parent directory path.
    ///
    /// # Returns
    /// Sorted immediate child entry names.
    fn list_dir_names(&self, dir: &Path) -> Vec<String> {
        let mut names = BTreeSet::new();
        for cand in self.dirs.iter().chain(self.files.iter()) {
            if cand.parent() == Some(dir)
                && let Some(name) = cand.file_name().and_then(|s| s.to_str())
            {
                names.insert(name.to_owned());
            }
        }
        names.into_iter().collect()
    }

    /// Returns canned stdout for `bin` when registered in `self.probe_outputs`.
    ///
    /// # Arguments
    /// * `bin` - Executable path.
    /// * `_args` - Unused arguments.
    ///
    /// # Returns
    /// `Some(stdout)` if registered.
    fn run_probe_stdout(&self, bin: &Path, _args: &[&str]) -> Option<String> {
        self.probe_outputs.get(bin).cloned()
    }
}

/// Verifies `target_spec` types, `TargetConfig::from_cli_overrides`, and `HostCpuCapabilities`.
#[test]
fn target_spec_formats_abis_crt_simd_tiers_and_cli_overrides_cover_all_branches() -> RookResult<()>
{
    for (triple, expected_fmt, expected_abi, expected_arch, lib_sub, canon) in [
        (
            "arm64-apple-macosx14.0.0",
            BinaryObjectFormat::MachO,
            CallingConvAbi::Aapcs64,
            MsvcArch::Arm64,
            "arm64",
            "aarch64-pc-windows-msvc",
        ),
        (
            "x86_64-unknown-darwin",
            BinaryObjectFormat::MachO,
            CallingConvAbi::SysVAmd64,
            MsvcArch::X64,
            "x64",
            "x86_64-pc-windows-msvc",
        ),
        (
            "x86_64-unknown-linux-gnu",
            BinaryObjectFormat::Elf,
            CallingConvAbi::SysVAmd64,
            MsvcArch::X64,
            "x64",
            "x86_64-pc-windows-msvc",
        ),
        (
            "x86_64-pc-windows-msvc",
            BinaryObjectFormat::PeCoff,
            CallingConvAbi::Win64Msvc,
            MsvcArch::X64,
            "x64",
            "x86_64-pc-windows-msvc",
        ),
        (
            "aarch64-pc-windows-msvc",
            BinaryObjectFormat::PeCoff,
            CallingConvAbi::Aapcs64,
            MsvcArch::Arm64,
            "arm64",
            "aarch64-pc-windows-msvc",
        ),
        (
            "arm64ec-pc-windows-msvc",
            BinaryObjectFormat::PeCoff,
            CallingConvAbi::Win64Msvc,
            MsvcArch::Arm64Ec,
            "arm64",
            "arm64ec-pc-windows-msvc",
        ),
    ] {
        let fmt = BinaryObjectFormat::from_target_triple(triple);
        let abi = CallingConvAbi::from_target_triple(triple);
        let march = MsvcArch::from_target_triple(triple);
        ensure(
            fmt == expected_fmt && abi == expected_abi && march == expected_arch,
            triple,
        )?;
        ensure(
            march.sdk_lib_subdir() == lib_sub && march.canonical_triple() == canon,
            "msvc arch helpers",
        )?;
    }

    ensure(
        BinaryObjectFormat::MachO.object_ext() == "o"
            && BinaryObjectFormat::Elf.object_ext() == "o"
            && BinaryObjectFormat::PeCoff.object_ext() == "obj"
            && BinaryObjectFormat::MachO.asm_ext() == "s"
            && BinaryObjectFormat::PeCoff.asm_ext() == "asm"
            && BinaryObjectFormat::Elf.exe_suffix().is_empty()
            && BinaryObjectFormat::PeCoff.exe_suffix() == ".exe"
            && BinaryObjectFormat::MachO.driver_shared_lib_filename() == "librook_driver.dylib"
            && BinaryObjectFormat::Elf.driver_shared_lib_filename() == "librook_driver.so"
            && BinaryObjectFormat::PeCoff.driver_shared_lib_filename() == "rook_driver.dll",
        "BinaryObjectFormat extensions and filenames",
    )?;

    ensure(
        CallingConvAbi::Win64Msvc.passes_16byte_struct_indirectly()
            && !CallingConvAbi::SysVAmd64.passes_16byte_struct_indirectly()
            && !CallingConvAbi::Aapcs64.passes_16byte_struct_indirectly(),
        "CallingConvAbi indirect struct rules",
    )?;

    ensure(
        CrtLinkage::default() == CrtLinkage::DynamicMd
            && CrtLinkage::from_cli_str("md")? == CrtLinkage::DynamicMd
            && CrtLinkage::from_cli_str("DYNAMIC")? == CrtLinkage::DynamicMd
            && CrtLinkage::from_cli_str("mt")? == CrtLinkage::StaticMt
            && CrtLinkage::from_cli_str("static")? == CrtLinkage::StaticMt
            && CrtLinkage::DynamicMd.as_cl_flag() == "/MD"
            && CrtLinkage::StaticMt.as_cl_flag() == "/MT"
            && CrtLinkage::DynamicMd.default_crt_lib() == "msvcrt"
            && CrtLinkage::StaticMt.default_crt_lib() == "libcmt"
            && matches!(
                CrtLinkage::from_cli_str("bad"),
                Err(RookError::UnsupportedTargetSpec { .. })
            ),
        "CrtLinkage parsing and flags",
    )?;

    for (caps, expected_tier, cpu_name, f64_lanes, i32_lanes) in [
        (
            HostCpuCapabilities {
                is_arm64: true,
                has_avx2_fma: false,
                has_avx512: false,
            },
            SimdIsaTier::Arm64Neon,
            "generic",
            4,
            8,
        ),
        (
            HostCpuCapabilities {
                is_arm64: false,
                has_avx2_fma: false,
                has_avx512: true,
            },
            SimdIsaTier::X86_64V4,
            "x86-64-v4",
            8,
            16,
        ),
        (
            HostCpuCapabilities {
                is_arm64: false,
                has_avx2_fma: true,
                has_avx512: false,
            },
            SimdIsaTier::X86_64V3,
            "x86-64-v3",
            4,
            8,
        ),
        (
            HostCpuCapabilities {
                is_arm64: false,
                has_avx2_fma: false,
                has_avx512: false,
            },
            SimdIsaTier::X86_64V2,
            "x86-64-v2",
            2,
            4,
        ),
    ] {
        let tier = caps.classify_simd_tier();
        ensure(
            tier == expected_tier
                && tier.default_llvm_cpu() == cpu_name
                && tier.f64_simd_lanes() == f64_lanes
                && tier.i32_simd_lanes() == i32_lanes
                && !tier.llvm_features().is_empty(),
            "HostCpuCapabilities & SimdIsaTier",
        )?;
    }

    ensure(
        SimdIsaTier::from_cpu_str(true, "generic")?.1 == "generic"
            && SimdIsaTier::from_cpu_str(true, "apple-m1")?.1 == "apple-m1"
            && SimdIsaTier::from_cpu_str(true, "oryon-1")?.1 == "oryon-1"
            && SimdIsaTier::from_cpu_str(true, "bad").is_err()
            && SimdIsaTier::from_cpu_str(false, "x86-64-v2")?.0 == SimdIsaTier::X86_64V2
            && SimdIsaTier::from_cpu_str(false, "avx2")?.0 == SimdIsaTier::X86_64V3
            && SimdIsaTier::from_cpu_str(false, "avx512")?.0 == SimdIsaTier::X86_64V4
            && SimdIsaTier::from_cpu_str(false, "bad").is_err(),
        "SimdIsaTier::from_cpu_str branches",
    )?;

    for triple in [
        "x86_64-pc-windows-msvc",
        "aarch64-pc-windows-msvc",
        "arm64ec-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "aarch64-apple-darwin",
        "x86_64-apple-darwin",
    ] {
        let cfg =
            TargetConfig::from_cli_overrides(Some(triple), Some("generic"), CrtLinkage::StaticMt)?;
        ensure(
            cfg.crt_linkage == CrtLinkage::StaticMt
                && cfg.object_format() == BinaryObjectFormat::from_target_triple(&cfg.triple)
                && cfg.calling_conv_abi() == CallingConvAbi::from_target_triple(&cfg.triple),
            triple,
        )?;
    }
    ensure(
        TargetConfig::from_cli_overrides(None, None, CrtLinkage::DynamicMd).is_ok()
            && TargetConfig::from_cli_overrides(Some("unknown"), None, CrtLinkage::DynamicMd)
                .is_err()
            && TargetConfig::from_cli_overrides(
                Some("x86_64-pc-windows-msvc"),
                Some("oryon-1"),
                CrtLinkage::DynamicMd,
            )
            .is_err(),
        "TargetConfig::from_cli_overrides default and error branches",
    )
}

/// Verifies `SdkVersion`, `OsMsvcProbe`, `parse_vswhere_json`, `discover_sdk_layout`, and `resolve_windows_toolchain`.
#[test]
fn msvc_sdk_discovery_vswhere_and_toolchain_resolution_cover_all_branches() -> RookResult<()> {
    // 1. SdkVersion parsing & numeric comparison (`10.0.26100.0 > 10.0.19041.0`)
    ensure(
        SdkVersion::parse("10.0.26100.0\\") == Some(SdkVersion(10, 0, 26100, 0))
            && SdkVersion::parse("14.42") == Some(SdkVersion(14, 42, 0, 0))
            && SdkVersion::parse("10.0.26100.0") > SdkVersion::parse("10.0.19041.0")
            && SdkVersion::parse("").is_none()
            && SdkVersion::parse("10").is_none()
            && SdkVersion::parse("10..0").is_none()
            && SdkVersion::parse("10.abc.0").is_none()
            && SdkVersion::parse("1.2.3.4.5").is_none(),
        "SdkVersion::parse branches",
    )?;

    // 2. Real OsMsvcProbe branches on host filesystem & `rustc` subprocess
    let os_probe = OsMsvcProbe;
    let tmp = std::env::temp_dir().join(format!("rook_msvc_probe_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("child_dir"))?;
    let sample_f = tmp.join("sample.txt");
    fs::write(&sample_f, b"ok")?;
    ensure(
        os_probe.is_file(&sample_f)
            && !os_probe.is_file(&tmp)
            && os_probe.is_dir(&tmp)
            && !os_probe.is_dir(&sample_f)
            && os_probe.list_dir_names(&tmp).len() == 2
            && os_probe.list_dir_names(&tmp.join("missing")).is_empty(),
        "OsMsvcProbe filesystem checks",
    )?;
    ensure(
        os_probe.read_env("PATH").is_some()
            && os_probe
                .read_env("ROOK_DEFINITELY_UNSET_ENV_VAR_99999")
                .is_none(),
        "OsMsvcProbe env checks",
    )?;
    ensure(
        os_probe
            .run_probe_stdout(Path::new("rustc"), &["--version"])
            .is_some()
            && os_probe
                .run_probe_stdout(Path::new("rustc"), &["--definitely-invalid-rustc-flag"])
                .is_none()
            && os_probe
                .run_probe_stdout(Path::new("/nonexistent_msvc_probe_bin"), &[])
                .is_none(),
        "OsMsvcProbe subprocess checks",
    )?;
    let _ = fs::remove_dir_all(&tmp);

    // 3. `parse_vswhere_json` valid, empty/missing fields, non-array, and malformed JSON
    ensure(parse_vswhere_json("not json").is_err(), "malformed vswhere")?;
    ensure(parse_vswhere_json("{}").is_err(), "non-array vswhere")?;
    let roots = parse_vswhere_json(
        r#"[{"installationPath":"C:\\VS\\2022\\Enterprise"},{"installationPath":"   "},{"other":1}]"#,
    )?;
    ensure(
        roots == vec![PathBuf::from(r"C:\VS\2022\Enterprise")],
        "vswhere installationPath extraction",
    )?;

    // 4. `discover_vs_install_roots` & `discover_sdk_layout` across all env/fallback/error branches
    let empty_probe = MockMsvcProbe::default();
    ensure(
        discover_vs_install_roots(&empty_probe).is_empty()
            && discover_sdk_layout(MsvcArch::X64, &empty_probe).is_err(),
        "empty probe fails SDK discovery",
    )?;

    let vs_root = PathBuf::from("/mock/vs/2022/Community");
    let sdk_root = PathBuf::from("/mock/winsdk/10");
    let vswhere_bin = PathBuf::from("/mock/pf86/Microsoft Visual Studio/Installer/vswhere.exe");
    let mut probe = MockMsvcProbe::default();
    probe
        .env
        .insert("VSINSTALLDIR".to_owned(), "/mock/vs_env".to_owned());
    probe
        .env
        .insert("ProgramFiles(x86)".to_owned(), "/mock/pf86".to_owned());
    probe
        .env
        .insert("ProgramFiles".to_owned(), "/mock/pf".to_owned());
    probe.add_file(&vswhere_bin);
    // Test vswhere existing when `run_probe_stdout` returns `None`
    ensure(
        discover_vs_install_roots(&probe).len() == 1,
        "vswhere returning None still keeps VSINSTALLDIR",
    )?;
    // Next test vswhere returning invalid JSON + filesystem edition discovery
    probe
        .probe_outputs
        .insert(vswhere_bin.clone(), "invalid".to_owned());
    probe.add_dir("/mock/pf/Microsoft Visual Studio/2022/Community");
    let roots_bad_json = discover_vs_install_roots(&probe);
    ensure(
        roots_bad_json.len() == 2,
        "VSINSTALLDIR + Community edition",
    )?;

    // Now return valid vswhere JSON + multiple MSVC & SDK versions (including file & non-version entries!)
    probe.probe_outputs.insert(
        vswhere_bin.clone(),
        format!(r#"[{{"installationPath":"{}"}}]"#, vs_root.display()),
    );
    probe.add_dir(vs_root.join("VC/Tools/MSVC/not_a_ver"));
    probe.add_file(vs_root.join("VC/Tools/MSVC/14.99.0"));
    probe.populate_valid_sdk(&vs_root, "14.38.33130", &sdk_root, "10.0.19041.0", "x64");
    probe.populate_valid_sdk(&vs_root, "14.42.34433", &sdk_root, "10.0.26100.0", "x64");
    probe.env.insert(
        "UniversalCRTSdkDir".to_owned(),
        sdk_root.display().to_string(),
    );
    let layout = discover_sdk_layout(MsvcArch::X64, &probe)?;
    ensure(
        layout.vc_tools_dir.ends_with("14.42.34433") && layout.winsdk_version == "10.0.26100.0",
        "highest numeric MSVC & Windows SDK versions selected",
    )?;
    let synth_default = layout.synthesized_env(None, Some("   "));
    let synth_ext = layout.synthesized_env(Some("/extra/inc"), Some("/extra/lib"));
    ensure(
        synth_default.len() == 2
            && synth_ext
                .first()
                .is_some_and(|(_, v)| v.contains("/extra/inc"))
            && synth_ext
                .get(1)
                .is_some_and(|(_, v)| v.contains("/extra/lib")),
        "synthesized INCLUDE & LIB",
    )?;

    // Test explicit VCToolsInstallDir, missing vc include/lib, missing SDK Include versions, and each missing SDK subdir
    let mut broken_vc = MockMsvcProbe::default();
    broken_vc
        .env
        .insert("VCToolsInstallDir".to_owned(), "/bad_vc".to_owned());
    ensure(
        discover_sdk_layout(MsvcArch::X64, &broken_vc).is_err(),
        "missing vc include",
    )?;
    broken_vc.add_dir("/bad_vc/include");
    ensure(
        discover_sdk_layout(MsvcArch::X64, &broken_vc).is_err(),
        "missing vc lib",
    )?;
    broken_vc.add_dir("/bad_vc/lib/x64");
    ensure(
        discover_sdk_layout(MsvcArch::X64, &broken_vc).is_err(),
        "missing SDK Include versions",
    )?;
    broken_vc
        .env
        .insert("WindowsSdkDir".to_owned(), "/sdk10".to_owned());
    broken_vc
        .env
        .insert("UCRTVersion".to_owned(), "10.0.22621.0\\".to_owned());
    for step_dir in [
        "/sdk10/Include/10.0.22621.0/ucrt",
        "/sdk10/Include/10.0.22621.0/um",
        "/sdk10/Include/10.0.22621.0/shared",
        "/sdk10/Lib/10.0.22621.0/ucrt/x64",
    ] {
        ensure(
            discover_sdk_layout(MsvcArch::X64, &broken_vc).is_err(),
            "incomplete SDK fails before all 5 subdirs exist",
        )?;
        broken_vc.add_dir(step_dir);
    }
    ensure(
        discover_sdk_layout(MsvcArch::X64, &broken_vc).is_err(),
        "missing um-lib fails",
    )?;
    broken_vc.add_dir("/sdk10/Lib/10.0.22621.0/um/x64");
    ensure(
        discover_sdk_layout(MsvcArch::X64, &broken_vc).is_ok(),
        "complete explicit SDK succeeds",
    )?;

    // 5. `resolve_windows_toolchain` & `detect_companion_linker` across ROOK_CC, VS LLVM, PATH, and cl.exe
    let mut path_miss_probe = MockMsvcProbe::default();
    path_miss_probe
        .env
        .insert("PATH".to_owned(), "/empty_a;/empty_b".to_owned());
    ensure(
        resolve_windows_toolchain(MsvcArch::X64, &path_miss_probe).is_err(),
        "no toolchain error with non-empty PATH",
    )?;
    ensure(
        detect_companion_linker(Path::new("/"), None, MsvcArch::X64, &empty_probe)
            == (PeLinkerKind::MsvcLink, None),
        "root path parent None in detect_companion_linker",
    )?;

    // ROOK_CC missing -> Err; ROOK_CC=cl.exe without SDK -> Err; ROOK_CC via `;`-delimited PATH -> Ok
    let mut cc_probe = MockMsvcProbe::default();
    cc_probe
        .env
        .insert("ROOK_CC".to_owned(), "missing_cc.exe".to_owned());
    ensure(
        resolve_windows_toolchain(MsvcArch::X64, &cc_probe).is_err(),
        "missing ROOK_CC fails",
    )?;
    cc_probe.add_file("/bin_dir/cl.exe");
    cc_probe
        .env
        .insert("PATH".to_owned(), "/empty_dir;/bin_dir".to_owned());
    cc_probe
        .env
        .insert("ROOK_CC".to_owned(), "cl.exe".to_owned());
    ensure(
        resolve_windows_toolchain(MsvcArch::X64, &cc_probe).is_err(),
        "ROOK_CC=cl.exe without SDK fails",
    )?;

    // ROOK_CC direct file `clang-cl.exe` + companion `lld-link.exe`
    let mut clangcl_probe = probe.clone();
    let clangcl_bin = PathBuf::from("/llvm/bin/clang-cl.exe");
    clangcl_probe.add_file(&clangcl_bin);
    clangcl_probe.add_file("/llvm/bin/lld-link.exe");
    clangcl_probe
        .env
        .insert("ROOK_CC".to_owned(), clangcl_bin.display().to_string());
    let tc_clangcl = resolve_windows_toolchain(MsvcArch::X64, &clangcl_probe)?;
    ensure(
        tc_clangcl.kind == WindowsCompilerKind::ClangClDriver
            && tc_clangcl.linker_kind == PeLinkerKind::LldLink,
        "ROOK_CC clang-cl + lld-link",
    )?;

    // Visual Studio bundled LLVM (`VC\Tools\Llvm\x64\bin\clang.exe` + SDK `link.exe` on X64,
    // and `VC\Tools\Llvm\ARM64\bin\clang.exe` preferred over `x64` + `Hostarm64\arm64\link.exe` on Arm64)
    let mut vs_llvm_probe = probe.clone();
    vs_llvm_probe.add_file(vs_root.join("VC/Tools/Llvm/x64/bin/clang.exe"));
    vs_llvm_probe.add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostx64/x64/link.exe"));
    let tc_vs_llvm = resolve_windows_toolchain(MsvcArch::X64, &vs_llvm_probe)?;
    ensure(
        tc_vs_llvm.kind == WindowsCompilerKind::ClangGnuDriver
            && tc_vs_llvm.linker_kind == PeLinkerKind::MsvcLink
            && tc_vs_llvm.linker_bin.is_some(),
        "VS bundled clang.exe + SDK link.exe",
    )?;

    let mut vs_arm64_probe = MockMsvcProbe::default();
    vs_arm64_probe.populate_valid_sdk(&vs_root, "14.42.34433", &sdk_root, "10.0.26100.0", "arm64");
    vs_arm64_probe
        .env
        .insert("VSINSTALLDIR".to_owned(), vs_root.display().to_string());
    vs_arm64_probe
        .env
        .insert("WindowsSdkDir".to_owned(), sdk_root.display().to_string());
    let arm64_clang = vs_root.join("VC/Tools/Llvm/ARM64/bin/clang.exe");
    vs_arm64_probe.add_file(vs_root.join("VC/Tools/Llvm/x64/bin/clang.exe"));
    vs_arm64_probe.add_file(&arm64_clang);
    let arm64_link = vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/arm64/link.exe");
    vs_arm64_probe.add_file(&arm64_link);
    let tc_vs_arm64 = resolve_windows_toolchain(MsvcArch::Arm64, &vs_arm64_probe)?;
    ensure(
        tc_vs_arm64.compiler_bin == arm64_clang
            && tc_vs_arm64.linker_kind == PeLinkerKind::MsvcLink
            && tc_vs_arm64.linker_bin == Some(arm64_link),
        "VS bundled ARM64 clang.exe preferred over x64 + Hostarm64 link.exe",
    )?;

    // `:`-delimited PATH `clang` discovery
    let mut path_probe = MockMsvcProbe::default();
    path_probe.add_file("/usr_llvm/clang");
    path_probe
        .env
        .insert("PATH".to_owned(), "/none:/usr_llvm".to_owned());
    let tc_path = resolve_windows_toolchain(MsvcArch::Arm64, &path_probe)?;
    ensure(
        tc_path.kind == WindowsCompilerKind::ClangGnuDriver,
        "PATH clang discovery",
    )?;

    // Pure Visual Studio `cl.exe` fallback (`Hostarm64`, SDK without cl.exe/link.exe, and explicit ROOK_CC=cl.exe with valid SDK)
    let mut sdk_no_cl = probe.clone();
    ensure(
        resolve_windows_toolchain(MsvcArch::X64, &sdk_no_cl).is_err(),
        "valid SDK without clang or cl.exe returns E0801",
    )?;
    sdk_no_cl.add_file("/llvm_nold/clang-cl.exe");
    sdk_no_cl
        .env
        .insert("ROOK_CC".to_owned(), "/llvm_nold/clang-cl.exe".to_owned());
    let tc_clangcl_msvclink = resolve_windows_toolchain(MsvcArch::X64, &sdk_no_cl)?;
    ensure(
        tc_clangcl_msvclink.linker_kind == PeLinkerKind::MsvcLink
            && tc_clangcl_msvclink.linker_bin.is_none(),
        "clang-cl with SDK missing link.exe falls back to (MsvcLink, None)",
    )?;

    let mut cl_fallback_probe = probe;
    cl_fallback_probe.add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/cl.exe"));
    cl_fallback_probe
        .add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/link.exe"));
    let tc_cl = resolve_windows_toolchain(MsvcArch::X64, &cl_fallback_probe)?;
    ensure(
        tc_cl.kind == WindowsCompilerKind::MsvcClExe && tc_cl.linker_bin.is_some(),
        "pure MSVC cl.exe Hostarm64 fallback",
    )?;
    let mut cl_explicit_ok = cl_fallback_probe.clone();
    cl_explicit_ok.env.insert(
        "ROOK_CC".to_owned(),
        vs_root
            .join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/cl.exe")
            .display()
            .to_string(),
    );
    ensure(
        resolve_windows_toolchain(MsvcArch::X64, &cl_explicit_ok).is_ok(),
        "ROOK_CC=cl.exe with valid SDK succeeds",
    )?;

    // 6. Exercise all command-builder branches on `ClangGnuDriver`, `ClangClDriver`, and `MsvcClExe`
    let mut x64_mt = TargetConfig::x86_64_windows_msvc();
    x64_mt.crt_linkage = CrtLinkage::StaticMt;
    let x64_avx512 = TargetConfig::from_cli_overrides(
        Some("x86_64-pc-windows-msvc"),
        Some("x86-64-v4"),
        CrtLinkage::DynamicMd,
    )?;
    let x64_sse42 = TargetConfig::from_cli_overrides(
        Some("x86_64-pc-windows-msvc"),
        Some("x86-64-v2"),
        CrtLinkage::DynamicMd,
    )?;
    let arm64_win = TargetConfig::aarch64_windows_msvc();
    let arm64ec_win = TargetConfig::arm64ec_windows_msvc();

    let mut gnu_lld = tc_vs_llvm;
    gnu_lld.linker_kind = PeLinkerKind::LldLink;

    let src_ll = Path::new("mod.ll");
    let src_c = Path::new("stub.c");
    let out_asm = Path::new("mod.asm");
    let out_obj = Path::new("mod.obj");
    let out_exe = Path::new("app.exe");
    let lib_dir = Path::new("/lib");

    ensure(
        !gnu_lld
            .build_ir_to_asm_args(&x64_mt, OptLevel::O2, src_ll, out_asm)?
            .is_empty()
            && !tc_clangcl
                .build_ir_to_asm_args(&x64_mt, OptLevel::O0, src_ll, out_asm)?
                .is_empty()
            && tc_cl
                .build_ir_to_asm_args(&x64_mt, OptLevel::O2, src_ll, out_asm)
                .is_err()
            && !gnu_lld
                .build_ir_to_obj_args(&x64_mt, OptLevel::O3, src_ll, out_obj)?
                .is_empty()
            && !tc_clangcl
                .build_ir_to_obj_args(&x64_mt, OptLevel::O1, src_ll, out_obj)?
                .is_empty()
            && tc_cl
                .build_ir_to_obj_args(&x64_mt, OptLevel::O2, src_ll, out_obj)
                .is_err(),
        "ir_to_asm & ir_to_obj builders across all 3 compiler kinds",
    )?;

    for opt in [OptLevel::O0, OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        for tgt in [&x64_mt, &x64_avx512, &x64_sse42, &arm64_win, &arm64ec_win] {
            let _ = gnu_lld.build_compile_and_link_exe_args(
                tgt,
                opt,
                Some(src_ll),
                Some(src_c),
                Some(lib_dir),
                out_exe,
            );
            let _ = tc_path.build_compile_and_link_exe_args(tgt, opt, None, None, None, out_exe);
            let _ = tc_clangcl.build_compile_and_link_exe_args(
                tgt,
                opt,
                Some(src_ll),
                Some(src_c),
                Some(lib_dir),
                out_exe,
            );
            let _ = tc_clangcl_msvclink
                .build_compile_and_link_exe_args(tgt, opt, None, None, None, out_exe);
            let _ = tc_cl.build_compile_and_link_exe_args(
                tgt,
                opt,
                None,
                Some(src_c),
                Some(lib_dir),
                out_exe,
            );
            let _ = tc_cl.build_compile_and_link_exe_args(tgt, opt, None, None, None, out_exe);
        }
    }
    ensure(
        pe_raw_link_flags("x86_64-pc-windows-msvc", OptLevel::O3).contains(&"/CETCOMPAT")
            && !pe_raw_link_flags("aarch64-pc-windows-msvc", OptLevel::O0).contains(&"/CETCOMPAT")
            && WindowsCompilerKind::classify_binary(Path::new("/"))
                == WindowsCompilerKind::ClangGnuDriver,
        "pe_raw_link_flags & root classify_binary",
    )
}

/// Verifies `ClangToolDriver::for_host_platform`, `build_pe_inproc_driver_ll`, `escape_win32_cmdline_arg`,
/// sibling `../lib/` shared-lib lookup, `Win64Msvc` `sret` ABI IR, `uwtable`, and multi-width SIMD IR.
#[test]
fn pe_fused_launcher_win32_quoting_clang_host_driver_and_win64_simd_ir() -> RookResult<()> {
    // 1. Win32 CommandLineToArgvW argument escaping
    for (raw, expected) in [
        ("", "\"\""),
        ("plain_arg", "plain_arg"),
        ("hello world", "\"hello world\""),
        ("a\"b", "\"a\\\"b\""),
        ("a\\\"b", "\"a\\\\\\\"b\""),
        ("C:\\Program Files\\", "\"C:\\Program Files\\\\\""),
        ("C:\\dir\\sub", "C:\\dir\\sub"),
        (
            "C:\\dir with space\\sub\\leaf",
            "\"C:\\dir with space\\sub\\leaf\"",
        ),
    ] {
        ensure(escape_win32_cmdline_arg(raw) == expected, raw)?;
    }

    // 2. `ClangToolDriver::for_host_platform` across Windows (`clang-cl` + SDK, `clang` without SDK,
    // `cl.exe` fallback to `"clang"`, and missing fallback) & Unix
    let vs_root = PathBuf::from("/w/vs");
    let sdk_root = PathBuf::from("/w/sdk");
    let mut win_probe = MockMsvcProbe::default();
    win_probe.populate_valid_sdk(&vs_root, "14.42.0", &sdk_root, "10.0.26100.0", "x64");
    win_probe
        .env
        .insert("VSINSTALLDIR".to_owned(), "/w/vs".to_owned());
    win_probe
        .env
        .insert("WindowsSdkDir".to_owned(), "/w/sdk".to_owned());
    win_probe.add_file("/w/llvm/clang-cl.exe");
    win_probe.add_file("/w/llvm/lld-link.exe");
    win_probe
        .env
        .insert("ROOK_CC".to_owned(), "/w/llvm/clang-cl.exe".to_owned());

    let drv_win_cl =
        ClangToolDriver::for_host_platform(HostOs::Windows, HostArch::X86_64, &win_probe, &[]);
    ensure(
        drv_win_cl.prefer_lld_link
            && drv_win_cl.extra_args
                == vec![
                    "--driver-mode=gcc".to_owned(),
                    "--target=x86_64-pc-windows-msvc".to_owned(),
                ]
            && drv_win_cl.env_overrides.len() == 2,
        "Windows clang-cl + lld-link + explicit x64 target + synthesized SDK env",
    )?;

    let mut arm_probe = MockMsvcProbe::default();
    arm_probe.add_file("/w/arm_llvm/clang.exe");
    arm_probe
        .env
        .insert("ROOK_CC".to_owned(), "/w/arm_llvm/clang.exe".to_owned());
    let drv_win_arm =
        ClangToolDriver::for_host_platform(HostOs::Windows, HostArch::Aarch64, &arm_probe, &[]);
    ensure(
        !drv_win_arm.prefer_lld_link
            && drv_win_arm.extra_args == vec!["--target=aarch64-pc-windows-msvc".to_owned()]
            && drv_win_arm.env_overrides.is_empty(),
        "Windows ARM64 clang passes --target=aarch64-pc-windows-msvc",
    )?;

    let mut cl_only_win = win_probe;
    cl_only_win.add_file("/w/vs/VC/Tools/MSVC/14.42.0/bin/Hostx64/x64/cl.exe");
    cl_only_win.env.insert(
        "ROOK_CC".to_owned(),
        "/w/vs/VC/Tools/MSVC/14.42.0/bin/Hostx64/x64/cl.exe".to_owned(),
    );
    let drv_win_cl_only =
        ClangToolDriver::for_host_platform(HostOs::Windows, HostArch::X86_64, &cl_only_win, &[]);
    ensure(
        drv_win_cl_only.clang_bin == Path::new("clang"),
        "for_host_platform falls back to clang when toolchain is pure cl.exe",
    )?;

    let drv_win_fb = ClangToolDriver::for_host_platform(
        HostOs::Windows,
        HostArch::X86_64,
        &MockMsvcProbe::default(),
        &[],
    );
    ensure(
        drv_win_fb.clang_bin == Path::new("clang"),
        "Windows fallback when no toolchain found",
    )?;

    let drv_linux = ClangToolDriver::for_host_platform(
        HostOs::LinuxOrBsd,
        HostArch::X86_64,
        &MockMsvcProbe::default(),
        &[],
    );
    ensure(drv_linux.clang_bin == Path::new("clang"), "Linux default")?;

    let wasi_driver = ClangToolDriver::for_host_platform(
        HostOs::Wasi,
        HostArch::Wasm32,
        &MockMsvcProbe::default(),
        &[],
    );
    let freestanding_wasm64_driver = ClangToolDriver::for_host_platform(
        HostOs::UnknownFreestanding,
        HostArch::Wasm64,
        &MockMsvcProbe::default(),
        &[],
    );
    ensure(
        wasi_driver.temp_dir == Path::new(".")
            && freestanding_wasm64_driver.temp_dir == Path::new("."),
        "WASI/WASM uses '.' scratch dir instead of panicking std::env::temp_dir()",
    )?;

    // Exercise `env_overrides` and `prefer_lld_link` inside `ClangToolDriver::compile_ir_and_link_executable`
    let mut missing_lld_drv = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("/nonexistent_clang_msvc_lld"),
        std::env::temp_dir(),
    );
    missing_lld_drv.prefer_lld_link = true;
    missing_lld_drv
        .env_overrides
        .push(("ROOK_DUMMY_ENV".to_owned(), "1".to_owned()));
    ensure(
        missing_lld_drv
            .compile_ir_and_link_executable(
                "target triple = \"x86_64-pc-windows-msvc\"\n",
                "",
                OptLevel::O3,
                Path::new("out.exe"),
            )
            .is_err(),
        "prefer_lld_link=true + env_overrides exercised",
    )?;
    missing_lld_drv.prefer_lld_link = false;
    ensure(
        missing_lld_drv
            .compile_ir_and_link_executable(
                "target triple = \"x86_64-pc-windows-msvc\"\n",
                "",
                OptLevel::O3,
                Path::new("out.exe"),
            )
            .is_err(),
        "prefer_lld_link=false on PeOrDefault exercised",
    )?;

    // 3. Sibling `../lib/` layout in `locate_driver_shared_lib_dir` & `build_pe_inproc_driver_ll`
    let tmp = std::env::temp_dir().join(format!("rook_pe_layout_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("bin"))?;
    fs::create_dir_all(tmp.join("lib"))?;
    let fake_rook_bin = tmp.join("bin").join("rook");
    fs::write(&fake_rook_bin, b"bin")?;
    fs::write(tmp.join("lib").join("librook_driver.so"), b"elf")?;
    ensure(
        locate_driver_shared_lib_dir(Some(&fake_rook_bin), LinkerStripPolicy::ElfGcSections)
            == Some(tmp.join("lib"))
            && locate_driver_shared_lib_dir(
                Some(Path::new("/rook_at_root")),
                LinkerStripPolicy::ElfGcSections,
            )
            .is_none(),
        "sibling ../lib shared-lib discovery and root parent case",
    )?;
    let _ = fs::remove_dir_all(&tmp);

    let pe_ir = build_pe_inproc_driver_ll(
        "declare double @llvm.sqrt.f64(double)\ndefine ptr @rook_fn_k() {\nentry:\n  ret ptr null\n}\n",
        b"ROOK",
        Path::new(r"C:\rook\bin"),
    );
    ensure(
        pe_ir.contains("@LoadLibraryExW")
            && pe_ir.contains("@GetProcAddress")
            && pe_ir.contains("@ROOK_DLL_PATH_W")
            && pe_ir.contains("define i32 @main"),
        "build_pe_inproc_driver_ll emits LoadLibraryExW + GetProcAddress @main",
    )?;

    // 4. `format_extern_sexp_abi_call` (`Win64Msvc` sret vs `SysVAmd64` / `Aapcs64` direct)
    let win64_call = format_extern_sexp_abi_call(
        CallingConvAbi::Win64Msvc,
        "rook_rt_demo",
        &["%arg0"],
        "%out_slot",
    );
    let sysv_call = format_extern_sexp_abi_call(
        CallingConvAbi::SysVAmd64,
        "rook_rt_demo",
        &["%arg0"],
        "%out_slot",
    );
    ensure(
        win64_call.contains("sret(%rook.sexp)")
            && win64_call.contains("declare void @rook_rt_demo")
            && sysv_call.contains("declare %rook.sexp @rook_rt_demo")
            && !sysv_call.contains("sret("),
        "Win64Msvc sret vs SysV direct %rook.sexp ABI call",
    )?;

    // 5. `uwtable` on PE/COFF + 8-lane AVX-512 & scalar-type fallback in `SimdElementalLoop`
    let win_o0 = CodegenContext::new(TargetConfig::x86_64_windows_msvc(), OptLevel::O0)?;
    let win_avx512 = CodegenContext::new(
        TargetConfig::from_cli_overrides(
            Some("x86_64-pc-windows-msvc"),
            Some("x86-64-v4"),
            CrtLinkage::DynamicMd,
        )?,
        OptLevel::O3,
    )?;
    let simd_mod = MlirModule {
        target_triple: "x86_64-pc-windows-msvc".to_owned(),
        funcs: vec![MlirFunc {
            sym_name: "avx512_probe".to_owned(),
            params: vec![(MlirVal(1), MlirType::MemRef1D(MlirElemTy::F64))],
            ret_ty: MlirType::MemRef1D(MlirElemTy::F64),
            body: MlirBlock {
                insts: vec![
                    MlirInst {
                        result: Some((MlirVal(2), MlirType::MemRef1D(MlirElemTy::F64))),
                        op: MlirOp::SimdElementalLoop {
                            kernel: ElementalKernelOp::Fma,
                            vec_ty: MlirType::Vector {
                                lanes: 2,
                                elem: MlirElemTy::F64,
                            },
                            inputs: vec![MlirVal(1), MlirVal(1), MlirVal(1)],
                            output: MlirVal(1),
                            tile_size: None,
                        },
                        loc: None,
                    },
                    MlirInst {
                        result: Some((MlirVal(3), MlirType::MemRef1D(MlirElemTy::F64))),
                        op: MlirOp::SimdElementalLoop {
                            kernel: ElementalKernelOp::Sqrt,
                            vec_ty: MlirType::F64,
                            inputs: vec![MlirVal(1)],
                            output: MlirVal(1),
                            tile_size: None,
                        },
                        loc: None,
                    },
                    MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(3) },
                        loc: None,
                    },
                ],
            },
            next_val: 4,
        }],
    };
    let ll_o0 = translate_mlir_to_llvm_ir(&win_o0, &simd_mod)?;
    let ll_avx512 = translate_mlir_to_llvm_ir(&win_avx512, &simd_mod)?;
    let linux_ctx = CodegenContext::new(TargetConfig::x86_64_avx2(), OptLevel::O2)?;
    let ll_sysv = translate_mlir_to_llvm_ir(&linux_ctx, &simd_mod)?;
    ensure(
        ll_o0.contains("noinline optnone uwtable")
            && ll_o0.contains("abi=win64-msvc-sret")
            && ll_sysv.contains("abi=sysv-amd64")
            && ll_avx512.contains("nounwind uwtable")
            && ll_avx512.contains("@llvm.fma.v8f64")
            && ll_avx512.contains("@llvm.fma.v2f64")
            && ll_avx512.contains("simd_vec_body_")
            && ll_avx512.contains("simd_rem_body_"),
        "PE/COFF uwtable, v2f64/v8f64 intrinsics, and strip-mined SIMD + remainder loops",
    )
}

/// Verifies WebAssembly `BinaryObjectFormat`, `CallingConvAbi`, `TargetArchFamily`, `SimdIsaTier`, and `TargetConfig`.
#[test]
fn wasm_target_specs_and_configs_cover_all_branches() -> RookResult<()> {
    ensure(
        BinaryObjectFormat::from_target_triple("wasm32-unknown-unknown")
            == BinaryObjectFormat::Wasm
            && BinaryObjectFormat::from_target_triple("wasm64-unknown-unknown")
                == BinaryObjectFormat::Wasm
            && BinaryObjectFormat::Wasm.object_ext() == "o"
            && BinaryObjectFormat::Wasm.asm_ext() == "s"
            && BinaryObjectFormat::Wasm.exe_suffix() == ".wasm"
            && BinaryObjectFormat::Wasm.driver_shared_lib_filename() == "rook_wasm.wasm"
            && CallingConvAbi::from_target_triple("wasm32-wasip1") == CallingConvAbi::WasmBasicCAbi
            && CallingConvAbi::from_target_triple("wasm64-unknown-unknown")
                == CallingConvAbi::WasmBasicCAbi
            && CallingConvAbi::WasmBasicCAbi.passes_16byte_struct_indirectly()
            && CallingConvAbi::WasmBasicCAbi.passes_multi_field_8byte_struct_indirectly()
            && !CallingConvAbi::Win64Msvc.passes_multi_field_8byte_struct_indirectly(),
        "WASM BinaryObjectFormat & CallingConvAbi",
    )?;
    ensure(
        TargetArchFamily::from_target_triple("wasm32-wasip2") == TargetArchFamily::Wasm32
            && TargetArchFamily::from_target_triple("wasm64-unknown-unknown")
                == TargetArchFamily::Wasm64
            && TargetArchFamily::from_target_triple("aarch64-apple-darwin")
                == TargetArchFamily::Arm64
            && TargetArchFamily::from_target_triple("arm64ec-pc-windows-msvc")
                == TargetArchFamily::X86_64
            && SimdIsaTier::WasmMvpScalar.default_llvm_cpu() == "mvp"
            && SimdIsaTier::WasmMvpScalar.f64_simd_lanes() == 1
            && SimdIsaTier::WasmMvpScalar.i32_simd_lanes() == 1
            && SimdIsaTier::WasmRelaxedSimd128.default_llvm_cpu() == "bleeding-edge"
            && SimdIsaTier::WasmThreadsSimd128
                .llvm_features()
                .contains("+atomics"),
        "WASM TargetArchFamily & SimdIsaTier properties",
    )?;
    for cpu in ["mvp", "simd128", "relaxed-simd", "threads-simd128"] {
        let cfg = TargetConfig::from_cli_overrides(
            Some("wasm32-unknown-unknown"),
            Some(cpu),
            CrtLinkage::DynamicMd,
        )?;
        ensure(cfg.is_wasm(), cpu)?;
    }
    for triple in [
        "wasm32-wasip1",
        "wasm32-wasi",
        "wasm32-wasip2",
        "wasm64-unknown-unknown",
    ] {
        let cfg = TargetConfig::from_cli_overrides(Some(triple), None, CrtLinkage::DynamicMd)?;
        ensure(cfg.is_wasm(), triple)?;
    }
    ensure(
        SimdIsaTier::from_arch_and_cpu(TargetArchFamily::Wasm32, "unknown").is_err()
            && HostArch::from_env_arch("wasm32") == HostArch::Wasm32
            && HostArch::from_env_arch("wasm64") == HostArch::Wasm64
            && HostOs::from_env_os("wasi") == HostOs::Wasi
            && HostOs::from_env_os("wasip1") == HostOs::Wasi
            && HostOs::from_env_os("wasip2") == HostOs::Wasi
            && HostOs::from_env_os("unknown") == HostOs::UnknownFreestanding
            && HostOs::from_env_os("none") == HostOs::UnknownFreestanding
            && CodegenContext::host(OptLevel::O2).opt_level == OptLevel::O2
            && TargetConfig::for_host_platform(HostArch::Wasm32, HostOs::Wasi).triple
                == "wasm32-wasip1"
            && TargetConfig::for_host_platform(HostArch::Wasm32, HostOs::UnknownFreestanding)
                .triple
                == "wasm32-unknown-unknown"
            && TargetConfig::for_host_platform(HostArch::Wasm64, HostOs::UnknownFreestanding)
                .triple
                == "wasm64-unknown-unknown",
        "HostArch/HostOs WASM selection",
    )
}

/// Verifies WebAssembly 32-bit `ptrtoint`, contracted/relaxed FMA, `@cblas_dgemm` omission, export attributes, and `musttail`.
#[test]
#[allow(clippy::too_many_lines)]
fn wasm_llvm_ir_lowering_covers_32bit_ptr_fma_matmul_and_musttail() -> RookResult<()> {
    let wasm_simd = CodegenContext::new(TargetConfig::wasm32_unknown_unknown(), OptLevel::O3)?;
    let wasm_relaxed = CodegenContext::new(
        TargetConfig::from_cli_overrides(
            Some("wasm32-unknown-unknown"),
            Some("relaxed-simd"),
            CrtLinkage::DynamicMd,
        )?,
        OptLevel::O3,
    )?;
    let module = MlirModule {
        target_triple: "wasm32-unknown-unknown".to_owned(),
        funcs: vec![
            MlirFunc {
                sym_name: "kern".to_owned(),
                params: vec![
                    (MlirVal(1), MlirType::MemRef1D(MlirElemTy::F64)),
                    (MlirVal(2), MlirType::LlvmPtr),
                ],
                ret_ty: MlirType::MemRef1D(MlirElemTy::F64),
                body: MlirBlock {
                    insts: vec![
                        MlirInst {
                            result: Some((MlirVal(3), MlirType::MemRef1D(MlirElemTy::F64))),
                            op: MlirOp::SimdElementalLoop {
                                kernel: ElementalKernelOp::Fma,
                                vec_ty: MlirType::Vector {
                                    lanes: 2,
                                    elem: MlirElemTy::F64,
                                },
                                inputs: vec![MlirVal(1), MlirVal(1), MlirVal(1)],
                                output: MlirVal(1),
                                tile_size: None,
                            },
                            loc: None,
                        },
                        MlirInst {
                            result: Some((MlirVal(4), MlirType::MemRef2D(MlirElemTy::F64))),
                            op: MlirOp::LinalgMatmul {
                                lhs: MlirVal(1),
                                rhs: MlirVal(1),
                            },
                            loc: None,
                        },
                        MlirInst {
                            result: None,
                            op: MlirOp::ScfFor {
                                iv: MlirVal(5),
                                lower: MlirVal(2),
                                upper: MlirVal(2),
                                iter_args: Vec::new(),
                                body: MlirBlock { insts: Vec::new() },
                            },
                            loc: None,
                        },
                        MlirInst {
                            result: Some((MlirVal(6), MlirType::MemRef1D(MlirElemTy::F64))),
                            op: MlirOp::RuntimeCall {
                                callee: "rook_fn_kern".to_owned(),
                                args: vec![MlirVal(3), MlirVal(2)],
                            },
                            loc: None,
                        },
                        MlirInst {
                            result: None,
                            op: MlirOp::FuncReturn { value: MlirVal(6) },
                            loc: None,
                        },
                    ],
                },
                next_val: 7,
            },
            MlirFunc {
                sym_name: "tail_edges".to_owned(),
                params: vec![(MlirVal(1), MlirType::F64), (MlirVal(2), MlirType::I1)],
                ret_ty: MlirType::F64,
                body: MlirBlock {
                    insts: vec![
                        // 1. Non-self callee (`*callee == self.current_fn_sym` false)
                        MlirInst {
                            result: Some((MlirVal(3), MlirType::F64)),
                            op: MlirOp::RuntimeCall {
                                callee: "other_fn".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: None,
                        },
                        // 2. Self callee with `result: None` (`let Some((rv, rty)) = res_info` false)
                        MlirInst {
                            result: None,
                            op: MlirOp::RuntimeCall {
                                callee: "rook_fn_tail_edges".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: None,
                        },
                        // 3. Self callee with mismatched return type (`rty == fn_ret_ty` false)
                        MlirInst {
                            result: Some((MlirVal(4), MlirType::I32)),
                            op: MlirOp::RuntimeCall {
                                callee: "rook_fn_tail_edges".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: None,
                        },
                        // 4. Self callee at end of nested block (`block.insts.get(idx + 1)` false)
                        MlirInst {
                            result: None,
                            op: MlirOp::ScfIf {
                                cond: MlirVal(2),
                                then_body: MlirBlock {
                                    insts: vec![MlirInst {
                                        result: Some((MlirVal(5), MlirType::F64)),
                                        op: MlirOp::RuntimeCall {
                                            callee: "rook_fn_tail_edges".to_owned(),
                                            args: vec![MlirVal(1)],
                                        },
                                        loc: None,
                                    }],
                                },
                                else_body: MlirBlock { insts: Vec::new() },
                            },
                            loc: None,
                        },
                        // 5. Self callee followed by `FuncReturn` of a different value (`matches!` false)
                        MlirInst {
                            result: Some((MlirVal(6), MlirType::F64)),
                            op: MlirOp::RuntimeCall {
                                callee: "rook_fn_tail_edges".to_owned(),
                                args: vec![MlirVal(1)],
                            },
                            loc: None,
                        },
                        MlirInst {
                            result: None,
                            op: MlirOp::FuncReturn { value: MlirVal(1) },
                            loc: None,
                        },
                    ],
                },
                next_val: 7,
            },
        ],
    };
    let ll_simd = translate_mlir_to_llvm_ir(&wasm_simd, &module)?;
    let ll_relaxed = translate_mlir_to_llvm_ir(&wasm_relaxed, &module)?;
    ensure(
        ll_simd.contains("abi=wasm-basic-c-sret")
            && ll_simd.contains("\"wasm-export-name\"=\"rook_fn_kern\"")
            && ll_simd.contains("ptrtoint ptr")
            && ll_simd.contains("to i32")
            && ll_simd.contains("fmul contract <2 x double>")
            && !ll_simd.contains("@llvm.fma")
            && !ll_simd.contains("@cblas_dgemm")
            && ll_relaxed.contains("@llvm.fmuladd.v2f64")
            && ll_relaxed.contains("musttail call ptr @rook_fn_kern("),
        "WASM LLVM IR 32-bit ptrtoint, contracted FMA, relaxed fmuladd, no cblas_dgemm, and musttail",
    )
}
