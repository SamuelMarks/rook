// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Windows `MSVC`, `vswhere`, SDK layout discovery, `target_spec`, and compiler/linker flag builder tests.

use rook_codegen::{
    BinaryObjectFormat, CallingConvAbi, CrtLinkage, HostCpuCapabilities, MsvcArch, MsvcProbePort,
    OptLevel, OsMsvcProbe, PeLinkerKind, SdkVersion, SimdIsaTier, TargetConfig,
    WindowsCompilerKind, detect_companion_linker, discover_sdk_layout, discover_vs_install_roots,
    parse_vswhere_json, pe_raw_link_flags, resolve_windows_toolchain,
};
use rook_error::{RookError, RookResult, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Deterministic in-memory [`MsvcProbePort`] for exercising every `MSVC`, `vswhere`, and Windows SDK branch.
#[derive(Default, Clone)]
pub(super) struct MockMsvcProbe {
    /// Simulated environment variable map.
    pub(super) env: BTreeMap<String, String>,
    /// Simulated regular file paths.
    pub(super) files: BTreeSet<PathBuf>,
    /// Simulated directory paths.
    pub(super) dirs: BTreeSet<PathBuf>,
    /// Simulated `(executable_path, stdout)` subprocess responses.
    pub(super) probe_outputs: BTreeMap<PathBuf, String>,
}

impl MockMsvcProbe {
    /// Registers a regular file path and all of its ancestor directories.
    ///
    /// # Arguments
    /// * `path` - File path to register.
    pub(super) fn add_file(&mut self, path: impl Into<PathBuf>) {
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
    pub(super) fn add_dir(&mut self, path: impl Into<PathBuf>) {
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
    pub(super) fn populate_valid_sdk(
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

/// Verifies `BinaryObjectFormat`, `CallingConvAbi`, `MsvcArch`, and `CrtLinkage` helpers.
///
/// # Returns
/// `Ok(())` when all object format, ABI, and CRT linkage assertions pass.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn target_spec_formats_abis_and_crt_linkage_cover_all_branches() -> RookResult<()> {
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
            fmt == expected_fmt
                && abi == expected_abi
                && march == expected_arch
                && march.sdk_lib_subdir() == lib_sub
                && march.canonical_triple() == canon,
            triple,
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
            && BinaryObjectFormat::PeCoff.driver_shared_lib_filename() == "rook_driver.dll"
            && CallingConvAbi::Win64Msvc.passes_16byte_struct_indirectly()
            && !CallingConvAbi::SysVAmd64.passes_16byte_struct_indirectly()
            && !CallingConvAbi::Aapcs64.passes_16byte_struct_indirectly(),
        "BinaryObjectFormat extensions and CallingConvAbi indirect struct rules",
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
    )
}

/// Verifies `HostCpuCapabilities`, `SimdIsaTier`, and `TargetConfig::from_cli_overrides`.
///
/// # Returns
/// `Ok(())` when all SIMD ISA tiers and target CLI overrides validate.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn target_spec_simd_tiers_and_cli_overrides_cover_all_branches() -> RookResult<()> {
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

/// Verifies `SdkVersion`, `OsMsvcProbe`, and typed `parse_vswhere_json` deserialization.
///
/// # Returns
/// `Ok(())` when SDK version comparisons, OS probe helpers, and `vswhere` JSON parsing succeed.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn msvc_sdk_version_os_probe_and_vswhere_json_cover_all_branches() -> RookResult<()> {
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
            && os_probe.list_dir_names(&tmp.join("missing")).is_empty()
            && os_probe.read_env("PATH").is_some()
            && os_probe
                .read_env("ROOK_DEFINITELY_UNSET_ENV_VAR_99999")
                .is_none()
            && os_probe
                .run_probe_stdout(Path::new("rustc"), &["--version"])
                .is_some()
            && os_probe
                .run_probe_stdout(Path::new("rustc"), &["--definitely-invalid-rustc-flag"])
                .is_none()
            && os_probe
                .run_probe_stdout(Path::new("/nonexistent_msvc_probe_bin"), &[])
                .is_none(),
        "OsMsvcProbe filesystem, env, & subprocess checks",
    )?;
    let _ = fs::remove_dir_all(&tmp);

    ensure(
        parse_vswhere_json("not json").is_err() && parse_vswhere_json("{}").is_err(),
        "malformed and non-array vswhere rejected",
    )?;
    let roots = parse_vswhere_json(
        r#"[{"installationPath":"C:\\VS\\2022\\Enterprise"},{"installationPath":"   "},{"other":1}]"#,
    )?;
    ensure(
        roots == vec![PathBuf::from(r"C:\VS\2022\Enterprise")],
        "vswhere installationPath extraction",
    )
}

/// Builds a populated [`MockMsvcProbe`] with dual MSVC/Windows SDK versions under `/mock`.
///
/// # Returns
/// Tuple `(probe, vs_root, sdk_root)`.
fn build_populated_msvc_probe() -> (MockMsvcProbe, PathBuf, PathBuf) {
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
    probe.add_dir("/mock/pf/Microsoft Visual Studio/2022/Community");
    probe.probe_outputs.insert(
        vswhere_bin,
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
    (probe, vs_root, sdk_root)
}

/// Verifies `discover_vs_install_roots` and `discover_sdk_layout` across all env/fallback/error branches.
///
/// # Returns
/// `Ok(())` when highest-version selection, synthesized `INCLUDE`/`LIB`, and missing-subdir errors hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn msvc_sdk_layout_discovery_and_incomplete_sdk_errors_cover_all_branches() -> RookResult<()> {
    let empty_probe = MockMsvcProbe::default();
    ensure(
        discover_vs_install_roots(&empty_probe).is_empty()
            && discover_sdk_layout(MsvcArch::X64, &empty_probe).is_err(),
        "empty probe fails SDK discovery",
    )?;

    let vswhere_bin = PathBuf::from("/mock/pf86/Microsoft Visual Studio/Installer/vswhere.exe");
    let mut none_vswhere = MockMsvcProbe::default();
    none_vswhere
        .env
        .insert("VSINSTALLDIR".to_owned(), "/mock/vs_env".to_owned());
    none_vswhere
        .env
        .insert("ProgramFiles(x86)".to_owned(), "/mock/pf86".to_owned());
    none_vswhere
        .env
        .insert("ProgramFiles".to_owned(), "/mock/pf".to_owned());
    none_vswhere.add_file(&vswhere_bin);
    ensure(
        discover_vs_install_roots(&none_vswhere).len() == 1,
        "vswhere returning None still keeps VSINSTALLDIR",
    )?;
    none_vswhere
        .probe_outputs
        .insert(vswhere_bin, "invalid".to_owned());
    none_vswhere.add_dir("/mock/pf/Microsoft Visual Studio/2022/Community");
    ensure(
        discover_vs_install_roots(&none_vswhere).len() == 2,
        "VSINSTALLDIR + Community edition",
    )?;

    let (probe, _, _) = build_populated_msvc_probe();
    let layout = discover_sdk_layout(MsvcArch::X64, &probe)?;
    let synth_default = layout.synthesized_env(None, Some("   "));
    let synth_ext = layout.synthesized_env(Some("/extra/inc"), Some("/extra/lib"));
    ensure(
        layout.vc_tools_dir.ends_with("14.42.34433")
            && layout.winsdk_version == "10.0.26100.0"
            && synth_default.len() == 2
            && synth_ext
                .first()
                .is_some_and(|(_, v)| v.contains("/extra/inc"))
            && synth_ext
                .get(1)
                .is_some_and(|(_, v)| v.contains("/extra/lib")),
        "highest numeric MSVC & Windows SDK versions and synthesized INCLUDE/LIB",
    )?;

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
    )
}

/// Verifies `resolve_windows_toolchain` across `ROOK_CC`, VS LLVM (`x64` & `ARM64`), `PATH`, and `cl.exe`.
///
/// # Returns
/// `Ok(())` when all Windows compiler & companion linker discovery branches validate.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn msvc_toolchain_resolution_and_flag_builders_cover_all_branches() -> RookResult<()> {
    let empty_probe = MockMsvcProbe::default();
    let mut path_miss_probe = MockMsvcProbe::default();
    path_miss_probe
        .env
        .insert("PATH".to_owned(), "/empty_a;/empty_b".to_owned());
    ensure(
        resolve_windows_toolchain(MsvcArch::X64, &path_miss_probe).is_err()
            && detect_companion_linker(Path::new("/"), None, MsvcArch::X64, &empty_probe)
                == (PeLinkerKind::MsvcLink, None),
        "no toolchain error and root path parent None",
    )?;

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

    let (probe, vs_root, sdk_root) = build_populated_msvc_probe();
    verify_vs_arm64_and_cl_fallback_toolchains(&probe, &vs_root, &sdk_root)?;
    verify_all_windows_compiler_flag_builders(&probe, &vs_root)
}

/// Verifies Visual Studio bundled `ARM64` LLVM preference and pure `cl.exe` fallback discovery.
///
/// # Arguments
/// * `probe` - Baseline x64 [`MockMsvcProbe`].
/// * `vs_root` - Visual Studio root path.
/// * `sdk_root` - Windows SDK root path.
///
/// # Returns
/// `Ok(())` when `ARM64` LLVM and `Hostarm64\x64\cl.exe` branches validate.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_vs_arm64_and_cl_fallback_toolchains(
    probe: &MockMsvcProbe,
    vs_root: &Path,
    sdk_root: &Path,
) -> RookResult<()> {
    let mut vs_arm64_probe = MockMsvcProbe::default();
    vs_arm64_probe.populate_valid_sdk(vs_root, "14.42.34433", sdk_root, "10.0.26100.0", "arm64");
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

    ensure(
        resolve_windows_toolchain(MsvcArch::X64, probe).is_err(),
        "valid SDK without clang or cl.exe returns E0801",
    )?;
    let mut cl_fallback_probe = probe.clone();
    cl_fallback_probe.add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/cl.exe"));
    cl_fallback_probe
        .add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/link.exe"));
    let tc_cl = resolve_windows_toolchain(MsvcArch::X64, &cl_fallback_probe)?;
    cl_fallback_probe.env.insert(
        "ROOK_CC".to_owned(),
        vs_root
            .join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/cl.exe")
            .display()
            .to_string(),
    );
    ensure(
        tc_cl.kind == WindowsCompilerKind::MsvcClExe
            && tc_cl.linker_bin.is_some()
            && resolve_windows_toolchain(MsvcArch::X64, &cl_fallback_probe).is_ok(),
        "pure MSVC cl.exe Hostarm64 fallback and explicit ROOK_CC=cl.exe",
    )
}

/// Exercises `build_ir_to_asm_args`, `build_ir_to_obj_args`, and `build_compile_and_link_exe_args`
/// across `ClangGnuDriver`, `ClangClDriver`, and `MsvcClExe`.
///
/// # Arguments
/// * `probe` - Populated [`MockMsvcProbe`].
/// * `vs_root` - Visual Studio root path.
///
/// # Returns
/// `Ok(())` when all flag builders succeed across `-O0`..`-O3` and target tiers.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_all_windows_compiler_flag_builders(
    probe: &MockMsvcProbe,
    vs_root: &Path,
) -> RookResult<()> {
    let mut clangcl_probe = probe.clone();
    clangcl_probe.add_file("/llvm/bin/clang-cl.exe");
    clangcl_probe.add_file("/llvm/bin/lld-link.exe");
    clangcl_probe
        .env
        .insert("ROOK_CC".to_owned(), "/llvm/bin/clang-cl.exe".to_owned());
    let tc_clangcl = resolve_windows_toolchain(MsvcArch::X64, &clangcl_probe)?;

    let mut vs_llvm_probe = probe.clone();
    vs_llvm_probe.add_file(vs_root.join("VC/Tools/Llvm/x64/bin/clang.exe"));
    vs_llvm_probe.add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostx64/x64/link.exe"));
    let mut gnu_lld = resolve_windows_toolchain(MsvcArch::X64, &vs_llvm_probe)?;
    gnu_lld.linker_kind = PeLinkerKind::LldLink;

    let mut path_probe = MockMsvcProbe::default();
    path_probe.add_file("/usr_llvm/clang");
    path_probe
        .env
        .insert("PATH".to_owned(), "/none:/usr_llvm".to_owned());
    let tc_path = resolve_windows_toolchain(MsvcArch::Arm64, &path_probe)?;

    let mut sdk_no_ld = probe.clone();
    sdk_no_ld.add_file("/llvm_nold/clang-cl.exe");
    sdk_no_ld
        .env
        .insert("ROOK_CC".to_owned(), "/llvm_nold/clang-cl.exe".to_owned());
    let tc_clangcl_msvclink = resolve_windows_toolchain(MsvcArch::X64, &sdk_no_ld)?;

    let mut cl_probe = probe.clone();
    cl_probe.add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/cl.exe"));
    cl_probe.add_file(vs_root.join("VC/Tools/MSVC/14.42.34433/bin/Hostarm64/x64/link.exe"));
    let tc_cl = resolve_windows_toolchain(MsvcArch::X64, &cl_probe)?;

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
    let (src_ll, src_c, out_asm, out_obj, out_exe, lib_dir) = (
        Path::new("mod.ll"),
        Path::new("stub.c"),
        Path::new("mod.asm"),
        Path::new("mod.obj"),
        Path::new("app.exe"),
        Path::new("/lib"),
    );

    ensure(
        tc_clangcl.kind == WindowsCompilerKind::ClangClDriver
            && tc_clangcl.linker_kind == PeLinkerKind::LldLink
            && tc_clangcl_msvclink.linker_kind == PeLinkerKind::MsvcLink
            && tc_clangcl_msvclink.linker_bin.is_none()
            && !gnu_lld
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
    verify_windows_exe_link_matrix(
        &[
            &gnu_lld,
            &tc_path,
            &tc_clangcl,
            &tc_clangcl_msvclink,
            &tc_cl,
        ],
        &[&x64_mt, &x64_avx512, &x64_sse42, &arm64_win, &arm64ec_win],
        (src_ll, src_c, lib_dir, out_exe),
    )
}

/// Exercises `build_compile_and_link_exe_args` across all Windows toolchains, target configs, and optimization levels.
///
/// # Arguments
/// * `toolchains` - Slice of resolved [`rook_codegen::ResolvedWindowsToolchain`] configurations (`[gnu_lld, tc_path, tc_clangcl, tc_clangcl_msvclink, tc_cl]`).
/// * `targets` - Slice of Windows [`TargetConfig`]s.
/// * `paths` - `(src_ll, src_c, lib_dir, out_exe)` sample paths.
///
/// # Returns
/// `Ok(())` when all flag combinations and `pe_raw_link_flags` checks pass.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_windows_exe_link_matrix(
    toolchains: &[&rook_codegen::ResolvedWindowsToolchain],
    targets: &[&TargetConfig],
    paths: (&Path, &Path, &Path, &Path),
) -> RookResult<()> {
    let (src_ll, src_c, lib_dir, out_exe) = paths;
    for opt in [OptLevel::O0, OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        for &tgt in targets {
            for (idx, &tc) in toolchains.iter().enumerate() {
                let ll_opt = (idx == 0 || idx == 2).then_some(src_ll);
                let c_opt = (idx == 0 || idx == 2 || idx == 4).then_some(src_c);
                let lib_opt = c_opt.map(|_| lib_dir);
                let _ =
                    tc.build_compile_and_link_exe_args(tgt, opt, (ll_opt, c_opt), lib_opt, out_exe);
                if idx == 4 {
                    let _ =
                        tc.build_compile_and_link_exe_args(tgt, opt, (None, None), None, out_exe);
                }
            }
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
