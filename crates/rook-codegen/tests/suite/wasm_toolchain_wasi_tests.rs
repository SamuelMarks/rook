// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! WebAssembly toolchain discovery (`wasi-sdk`, `SystemClangWasm`, `wasm-opt`) and WASI standalone driver tests.

use rook_codegen::{
    AotCompiler, CodegenContext, ElementalKernelOp, LinkerStripPolicy, LlvmToolDriver, MlirBlock,
    MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType, MlirVal, OptLevel, OsWasmProbe,
    ResolvedWasmToolchain, SimdIsaTier, TargetConfig, WasmExecModel, WasmOptConfig, WasmOptProfile,
    WasmProbePort, build_wasi_standalone_driver_ll, build_wasm_clang_link_args,
    build_wasm_opt_args, emit_shared_memory_simd_kernel_wasm, find_exe_in_dirs,
    locate_driver_shared_lib_dir, resolve_wasm_toolchain, run_wasm_opt_pass,
    wasm_linker_failed_err,
};
use rook_core::PointerWidth;
use rook_error::{RookError, RookResult, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Deterministic in-memory [`WasmProbePort`] fake for testing all `wasm_toolchain` discovery paths.
#[derive(Default)]
struct FakeWasmProbe {
    /// Simulated environment variables.
    env: BTreeMap<String, String>,
    /// Simulated regular files.
    files: BTreeSet<PathBuf>,
    /// Simulated directories.
    dirs: BTreeSet<PathBuf>,
    /// Simulated `PATH` executable lookups.
    path_bins: BTreeMap<String, PathBuf>,
    /// Set of `clang` binaries supporting `--target=wasm32-*`.
    wasm_capable_clangs: BTreeSet<PathBuf>,
    /// When `true`, `run_wasm_opt` returns `Err(WasmOptFailed)`.
    fail_wasm_opt: bool,
}

impl WasmProbePort for FakeWasmProbe {
    /// Reads simulated env var `key`.
    ///
    /// # Arguments
    /// * `key` - Variable name.
    ///
    /// # Returns
    /// Simulated value if set.
    fn read_env(&self, key: &str) -> Option<String> {
        self.env.get(key).cloned()
    }

    /// Checks simulated file set.
    ///
    /// # Arguments
    /// * `path` - File path.
    ///
    /// # Returns
    /// `true` if in `self.files`.
    fn is_file(&self, path: &Path) -> bool {
        self.files.contains(path)
    }

    /// Checks simulated directory set.
    ///
    /// # Arguments
    /// * `path` - Directory path.
    ///
    /// # Returns
    /// `true` if in `self.dirs`.
    fn is_dir(&self, path: &Path) -> bool {
        self.dirs.contains(path)
    }

    /// Looks up `exe_name` in `self.path_bins`.
    ///
    /// # Arguments
    /// * `exe_name` - Executable stem.
    ///
    /// # Returns
    /// Simulated path if present.
    fn find_on_path(&self, exe_name: &str) -> Option<PathBuf> {
        self.path_bins.get(exe_name).cloned()
    }

    /// Checks whether `clang_bin` is in `self.wasm_capable_clangs`.
    ///
    /// # Arguments
    /// * `clang_bin` - Path to `clang`.
    /// * `_triple` - Target triple.
    ///
    /// # Returns
    /// `true` if registered.
    fn probe_clang_wasm_target(&self, clang_bin: &Path, _triple: &str) -> bool {
        self.wasm_capable_clangs.contains(clang_bin)
    }

    /// Simulates `wasm-opt` execution.
    ///
    /// # Arguments
    /// * `wasm_opt_bin` - Path to `wasm-opt`.
    /// * `_args` - Arguments.
    ///
    /// # Returns
    /// `Ok(())` unless `self.fail_wasm_opt` is `true`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmOptFailed`] when `self.fail_wasm_opt` is set.
    fn run_wasm_opt(&self, wasm_opt_bin: &Path, _args: &[String]) -> RookResult<()> {
        if self.fail_wasm_opt {
            Err(RookError::WasmOptFailed {
                binary: wasm_opt_bin.to_path_buf(),
                exit_code: 1,
                stderr: "simulated wasm-opt error".to_owned(),
            })
        } else {
            Ok(())
        }
    }
}

/// Verifies `resolve_wasm_toolchain` across `PureRustDirectEmitter`, `ROOK_WASI_SDK`, `E0901`, and `E0902`.
///
/// # Returns
/// `Ok(())` when `WasiSdk` discovery and fallback error codes match.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn wasm_toolchain_wasi_sdk_and_fallback_discovery_validate() -> RookResult<()> {
    let mut probe = FakeWasmProbe::default();
    ensure(
        resolve_wasm_toolchain("wasm32-unknown-unknown", true, &probe)?
            == ResolvedWasmToolchain::PureRustDirectEmitter
            && matches!(
                resolve_wasm_toolchain("wasm32-unknown-unknown", false, &probe),
                Err(RookError::WasmToolchainNotFound { .. })
            )
            && matches!(
                resolve_wasm_toolchain("wasm32-wasip1", true, &probe),
                Err(RookError::WasmToolchainNotFound { .. })
            ),
        "fallback vs E0901 when empty",
    )?;

    probe
        .env
        .insert("ROOK_WASI_SDK".to_owned(), "/sdk".to_owned());
    ensure(
        matches!(
            resolve_wasm_toolchain("wasm32-wasip1", false, &probe),
            Err(RookError::WasiSdkIncomplete { .. })
        ),
        "missing bin/clang returns E0902",
    )?;
    probe.files.insert(PathBuf::from("/sdk/bin/clang.exe"));
    ensure(
        matches!(
            resolve_wasm_toolchain("wasm32-wasip1", false, &probe),
            Err(RookError::WasiSdkIncomplete { .. })
        ),
        "missing share/wasi-sysroot returns E0902",
    )?;
    probe.dirs.insert(PathBuf::from("/sdk/share/wasi-sysroot"));
    probe.files.insert(PathBuf::from("/sdk/bin/wasm-ld"));
    let sdk_tc = resolve_wasm_toolchain("wasm32-wasip1", false, &probe)?;
    let cmd_args = build_wasm_clang_link_args(
        "wasm32-wasip1",
        &sdk_tc,
        WasmExecModel::WasiCommand,
        OptLevel::O3,
    );
    ensure(
        matches!(sdk_tc, ResolvedWasmToolchain::WasiSdk { .. })
            && cmd_args.iter().any(|a| a == "-Wl,--lto-O3"),
        "resolved WasiSdk and command link args",
    )
}

/// Verifies `SystemClangWasm` discovery, `build_wasm_clang_link_args`, and `wasm_linker_failed_err`.
///
/// # Returns
/// `Ok(())` when freestanding and WASI reactor link arguments validate.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn wasm_toolchain_system_clang_and_link_args_cover_all_branches() -> RookResult<()> {
    let mut probe = FakeWasmProbe::default();
    probe.files.insert(PathBuf::from("/usr/bin/apple_clang"));
    probe
        .path_bins
        .insert("clang".to_owned(), PathBuf::from("/usr/bin/apple_clang"));
    probe
        .env
        .insert("ROOK_CLANG".to_owned(), "/llvm/bin/clang".to_owned());
    probe.files.insert(PathBuf::from("/llvm/bin/clang"));
    probe
        .wasm_capable_clangs
        .insert(PathBuf::from("/llvm/bin/clang"));
    ensure(
        resolve_wasm_toolchain("wasm32-unknown-unknown", true, &probe)?
            == ResolvedWasmToolchain::PureRustDirectEmitter,
        "missing wasm-ld skips candidate and falls back",
    )?;
    probe
        .path_bins
        .insert("wasm-ld".to_owned(), PathBuf::from("/usr/bin/wasm-ld"));
    ensure(
        matches!(
            resolve_wasm_toolchain("wasm32-wasip1", false, &probe),
            Err(RookError::WasiSdkIncomplete { .. })
        ),
        "WASI without sysroot returns E0902",
    )?;
    let free_tc = resolve_wasm_toolchain("wasm32-unknown-unknown", false, &probe)?;
    ensure(
        matches!(free_tc, ResolvedWasmToolchain::SystemClangWasm { .. }),
        "freestanding SystemClangWasm without sysroot succeeds",
    )?;
    probe
        .env
        .insert("ROOK_WASI_SYSROOT".to_owned(), "/sysroot".to_owned());
    probe.dirs.insert(PathBuf::from("/sysroot"));
    let sys_wasi = resolve_wasm_toolchain("wasm32-wasip1", false, &probe)?;

    let reac_args = build_wasm_clang_link_args(
        "wasm32-wasip1",
        &sys_wasi,
        WasmExecModel::WasiReactor,
        OptLevel::O0,
    );
    let free_args = build_wasm_clang_link_args(
        "wasm32-unknown-unknown",
        &free_tc,
        WasmExecModel::FreestandingNoEntry {
            import_memory: true,
        },
        OptLevel::O2,
    );
    let free_no_imp = build_wasm_clang_link_args(
        "wasm32-unknown-unknown",
        &ResolvedWasmToolchain::PureRustDirectEmitter,
        WasmExecModel::FreestandingNoEntry {
            import_memory: false,
        },
        OptLevel::O0,
    );
    ensure(
        reac_args.iter().any(|a| a == "-mexec-model=reactor")
            && free_args.iter().any(|a| a == "-Wl,--import-memory")
            && !free_no_imp.iter().any(|a| a == "-Wl,--import-memory")
            && matches!(
                wasm_linker_failed_err(Path::new("wasm-ld"), 1, " undef "),
                RookError::WasmLinkerFailed { exit_code: 1, .. }
            ),
        "build_wasm_clang_link_args and E0903 helper",
    )
}

/// Verifies `WasmOptProfile`, `build_wasm_opt_args`, and `run_wasm_opt_pass` across all config variants.
///
/// # Returns
/// `Ok(())` when `Disabled`, `AutoIfAvailable`, `Required`, and `E0904` branches validate.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn wasm_opt_superoptimizer_cli_and_pass_modes_cover_all_branches() -> RookResult<()> {
    ensure(
        WasmOptConfig::default() == WasmOptConfig::AutoIfAvailable
            && WasmOptProfile::default() == WasmOptProfile::SpeedO3
            && WasmOptProfile::parse_cli_mode("none")?.0 == WasmOptConfig::Disabled
            && WasmOptProfile::parse_cli_mode("off")?.0 == WasmOptConfig::Disabled
            && WasmOptProfile::AggressiveO4.as_flag() == "-O4"
            && WasmOptProfile::parse_cli_mode("auto")?.0 == WasmOptConfig::AutoIfAvailable
            && WasmOptProfile::parse_cli_mode("O3")?.1 == WasmOptProfile::SpeedO3
            && WasmOptProfile::parse_cli_mode("O4")?.1 == WasmOptProfile::AggressiveO4
            && WasmOptProfile::parse_cli_mode("Oz")?.1 == WasmOptProfile::SizeOz
            && WasmOptProfile::parse_cli_mode("bad").is_err(),
        "WasmOptProfile CLI parsing",
    )?;
    for tier in [
        SimdIsaTier::WasmMvpScalar,
        SimdIsaTier::WasmSimd128,
        SimdIsaTier::WasmRelaxedSimd128,
        SimdIsaTier::WasmThreadsSimd128,
    ] {
        let args = build_wasm_opt_args(
            WasmOptProfile::SizeOz,
            tier,
            Path::new("in.wasm"),
            Path::new("out.wasm"),
        );
        ensure(args.first().is_some_and(|a| a == "-Oz"), "wasm-opt flag")?;
    }
    verify_wasm_opt_probe_resolution()
}

/// Exercises `run_wasm_opt_pass` across `Disabled`, `AutoIfAvailable`, `Required`, `ROOK_WASM_OPT`, and `E0904`.
///
/// # Returns
/// `Ok(())` when all `run_wasm_opt_pass` resolution and error branches validate.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_wasm_opt_probe_resolution() -> RookResult<()> {
    let mut probe = FakeWasmProbe::default();
    let p = Path::new("k.wasm");
    ensure(
        !run_wasm_opt_pass(
            &WasmOptConfig::Disabled,
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && !run_wasm_opt_pass(
            &WasmOptConfig::AutoIfAvailable,
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("/missing/wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )
        .is_err(),
        "Disabled, Auto missing, and Required missing",
    )?;
    probe
        .path_bins
        .insert("wasm-opt".to_owned(), PathBuf::from("/bin/wasm-opt"));
    probe
        .env
        .insert("ROOK_WASM_OPT".to_owned(), "/env/wasm-opt".to_owned());
    ensure(
        run_wasm_opt_pass(
            &WasmOptConfig::AutoIfAvailable,
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )?,
        "Auto and Required via PATH when ROOK_WASM_OPT is not yet a file",
    )?;
    probe.files.insert(PathBuf::from("/env/wasm-opt"));
    ensure(
        run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )? && run_wasm_opt_pass(
            &WasmOptConfig::Required(PathBuf::from("/env/wasm-opt")),
            WasmOptProfile::SpeedO3,
            SimdIsaTier::WasmSimd128,
            p,
            &probe,
        )?,
        "Required via ROOK_WASM_OPT and explicit file",
    )?;
    probe.fail_wasm_opt = true;
    ensure(
        matches!(
            run_wasm_opt_pass(
                &WasmOptConfig::AutoIfAvailable,
                WasmOptProfile::SpeedO3,
                SimdIsaTier::WasmSimd128,
                p,
                &probe,
            ),
            Err(RookError::WasmOptFailed { .. })
        ),
        "wasm-opt failure maps to E0904",
    )
}

/// Verifies `OsWasmProbe` live filesystem, `PATH` / `.exe` lookup, and subprocess branches.
///
/// # Returns
/// `Ok(())` when all `OsWasmProbe` methods execute deterministically.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn os_wasm_probe_filesystem_and_subprocess_checks_cover_all_branches() -> RookResult<()> {
    let os_probe = OsWasmProbe;
    let tmp = std::env::temp_dir().join(format!("rook_wasm_opt_test_{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let wasm_file = tmp.join("kern.wasm");
    let kern = emit_shared_memory_simd_kernel_wasm(
        "k",
        ElementalKernelOp::Fma,
        MlirElemTy::F64,
        1,
        false,
    )?;
    std::fs::write(&wasm_file, kern.encode_binary())?;
    let fake_direct_exe = tmp.join("rook_fake_direct_tool");
    std::fs::write(&fake_direct_exe, b"bin")?;
    let fake_win_exe = tmp.join("rook_fake_win_tool.exe");
    std::fs::write(&fake_win_exe, b"exe")?;
    let _ = os_probe.read_env("PATH");
    let _ = os_probe.find_on_path("rustc");
    let _ = os_probe.find_on_path("rook_nonexistent_binary_xyz");
    let _ = os_probe.probe_clang_wasm_target(Path::new("rustc"), "wasm32-wasip1");
    let _ = os_probe.probe_clang_wasm_target(Path::new("/nonexistent_clang_xyz"), "wasm32-wasip1");
    os_probe.run_wasm_opt(Path::new("rustc"), &["--version".to_owned()])?;
    let bad_exit = os_probe.run_wasm_opt(
        Path::new("rustc"),
        &["--rook-invalid-wasm-opt-flag".to_owned()],
    );
    let checks_ok = find_exe_in_dirs("rook_fake_direct_tool", std::slice::from_ref(&tmp))
        == Some(fake_direct_exe.clone())
        && find_exe_in_dirs("rook_fake_win_tool", std::slice::from_ref(&tmp))
            == Some(fake_win_exe.clone())
        && os_probe.is_file(&wasm_file)
        && os_probe.is_dir(&tmp)
        && os_probe
            .run_wasm_opt(Path::new("/nonexistent_wasm_opt_xyz"), &[])
            .is_err()
        && matches!(bad_exit, Err(RookError::WasmOptFailed { exit_code, .. }) if exit_code != 0);
    let _ = std::fs::remove_file(&fake_direct_exe);
    let _ = std::fs::remove_file(&fake_win_exe);
    let _ = std::fs::remove_file(&wasm_file);
    let _ = std::fs::remove_dir(&tmp);
    ensure(
        checks_ok,
        "OsWasmProbe filesystem, direct & .exe lookup, spawn-error, exit-0, & non-zero exit checks",
    )
}

/// Capturing [`LlvmToolDriver`] recording the `.ll` passed to `compile_ir_and_link_executable`.
struct CapturingWasiDriver;

impl LlvmToolDriver for CapturingWasiDriver {
    /// Unused assembly hook.
    ///
    /// # Arguments
    /// * `_llvm_ir` - IR text.
    /// * `_opt` - Opt level.
    ///
    /// # Returns
    /// Empty string.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_assembly(&self, _llvm_ir: &str, _opt: OptLevel) -> RookResult<String> {
        Ok(String::new())
    }

    /// Unused object hook.
    ///
    /// # Arguments
    /// * `_llvm_ir` - IR text.
    /// * `_opt` - Opt level.
    /// * `_out_obj` - Object path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn ir_to_object(&self, _llvm_ir: &str, _opt: OptLevel, _out_obj: &Path) -> RookResult<()> {
        Ok(())
    }

    /// Unused link hook.
    ///
    /// # Arguments
    /// * `_obj_path` - Object path.
    /// * `_c_stub` - C stub.
    /// * `_opt` - Opt level.
    /// * `_out_bin` - Out binary.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Never fails.
    fn link_executable(
        &self,
        _obj_path: &Path,
        _c_stub: &str,
        _opt: OptLevel,
        _out_bin: &Path,
    ) -> RookResult<()> {
        Ok(())
    }

    /// Writes `llvm_ir` directly to `out_bin` so tests can inspect the fused WASI `.ll`.
    ///
    /// # Arguments
    /// * `llvm_ir` - Fused LLVM IR text.
    /// * `_c_stub` - Empty C stub.
    /// * `_opt` - Opt level.
    /// * `out_bin` - Destination path.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Propagates filesystem write errors.
    fn compile_ir_and_link_executable(
        &self,
        llvm_ir: &str,
        _c_stub: &str,
        _opt: OptLevel,
        out_bin: &Path,
    ) -> RookResult<()> {
        std::fs::write(out_bin, llvm_ir)?;
        Ok(())
    }
}

/// Verifies `LinkerStripPolicy::WasmLdGcStrip` and `build_wasi_standalone_driver_ll` (`Bits32` & `Bits64`).
///
/// # Returns
/// `Ok(())` when 32-bit and 64-bit WASI standalone driver LLVM IR and `WasmLdGcStrip` routing succeed.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn wasi_linker_strip_policy_and_standalone_driver_ir_cover_all_branches() -> RookResult<()> {
    let pol = LinkerStripPolicy::for_target_triple("wasm32-wasip1");
    ensure(
        pol == LinkerStripPolicy::WasmLdGcStrip
            && LinkerStripPolicy::for_target_triple("wasm64-unknown-unknown")
                == LinkerStripPolicy::WasmLdGcStrip
            && pol.dead_strip_flags(OptLevel::O3).contains(&"-Wl,--lto-O3")
            && pol.section_split_flags(OptLevel::O2) == ["-ffunction-sections", "-fdata-sections"]
            && pol.libm_flags().is_empty(),
        "WasmLdGcStrip flags",
    )?;

    let ir32 = build_wasi_standalone_driver_ll(
        "define i32 @rook_fn_sq(i32 %x) {\n  ret i32 %x\n}\n",
        b"ROOKAOT\x02",
        PointerWidth::Bits32,
        None,
    );
    let ir64 = build_wasi_standalone_driver_ll(
        "define i32 @rook_fn_sq(i32 %x) {\n  ret i32 %x\n}\n",
        b"ROOKAOT\x02",
        PointerWidth::Bits64,
        Some(Path::new("/wasi/lib")),
    );
    ensure(
        ir32.contains(
            "declare i32 @rook_driver_exec_bundle_with_kernels_c(ptr, i32, ptr, i32, i32, ptr)",
        ) && ir64.contains("; rook-link-dir: /wasi/lib")
            && ir64.contains(
                "declare i32 @rook_driver_exec_bundle_with_kernels_c(ptr, i64, ptr, i64, i32, ptr)",
            ),
        "32-bit vs 64-bit WASI standalone driver LLVM IR",
    )?;

    let tmp = std::env::temp_dir().join(format!("rook_wasi_aot_{}", std::process::id()));
    std::fs::create_dir_all(&tmp)?;
    let fake_drv = tmp.join("rook");
    let fake_wasm_rt = tmp.join("rook_wasm.wasm");
    let out_ll = tmp.join("out.wasm");
    std::fs::write(&fake_drv, b"drv")?;
    std::fs::write(&fake_wasm_rt, b"wasm")?;
    ensure(
        locate_driver_shared_lib_dir(Some(&fake_drv), LinkerStripPolicy::WasmLdGcStrip)
            == Some(tmp.clone()),
        "locate_driver_shared_lib_dir finds rook_wasm.wasm",
    )?;
    let ctx = CodegenContext::new(TargetConfig::wasm32_wasip1(), OptLevel::O3)?;
    let drv = CapturingWasiDriver;
    let aot = AotCompiler::new(&ctx, &drv);
    let mlir = MlirModule {
        target_triple: "wasm32-wasip1".to_owned(),
        funcs: vec![MlirFunc {
            sym_name: "id".to_owned(),
            params: vec![(MlirVal(1), MlirType::I32)],
            ret_ty: MlirType::I32,
            body: MlirBlock {
                insts: vec![MlirInst {
                    result: None,
                    op: MlirOp::FuncReturn { value: MlirVal(1) },
                    loc: None,
                }],
            },
            next_val: 2,
        }],
    };
    aot.emit_standalone_executable(&mlir, &out_ll, b"ROOKAOT\x02", Some(&fake_drv))?;
    let emitted = std::fs::read_to_string(&out_ll)?;
    let _ = std::fs::remove_file(&fake_drv);
    let _ = std::fs::remove_file(&fake_wasm_rt);
    let _ = std::fs::remove_file(&out_ll);
    let _ = std::fs::remove_dir(&tmp);
    ensure(
        emitted.contains("@rook_driver_exec_bundle_with_kernels_c(ptr @ROOK_BUNDLE, i32 8"),
        "AotCompiler::emit_standalone_executable routes WasmLdGcStrip through 32-bit WASI IR",
    )
}
