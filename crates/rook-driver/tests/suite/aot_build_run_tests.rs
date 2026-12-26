// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end `rook run`, AOT `rook build`, `.rookb` bundle, C-ABI, WebAssembly, and live JIT kernel tests.

use super::cli_pipeline_tests::{FailingStreamReader, FailingStreamWriter, argv};
use rook_codegen::{ClangToolDriver, OptLevel};
use rook_driver::{
    TargetOverrides, WasmFeaturesPreset, WasmLinkerMode, exec_bundle_status,
    exec_bundle_with_kernels_status, rook_driver_exec_bundle_c,
    rook_driver_exec_bundle_with_kernels_c, rook_rt_alloc_vec, rook_rt_buf_len,
    rook_rt_ensure_unique, rook_rt_fill_zero, rook_rt_matmul_blas, rook_rt_release, rook_rt_retain,
    run_fc1_cli, run_repl, run_rook_cli,
};
use rook_error::{RookError, RookResult, ensure};
use rook_rt::{
    NativeKernelDescriptor, NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi,
};
use std::fs;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Command;

/// Exercises `rook run`, native AOT `rook build`, compiled AOT binary execution, and real `rook`/`rook-fc1` binaries.
#[test]
fn rook_run_aot_build_and_real_driver_binaries_succeed() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_aot_run_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_path = tmp.join("sample.R");
    let bad_r = tmp.join("bad.R");
    let rt_err_r = tmp.join("rt_err.R");
    let sema_err_r = tmp.join("sema_err.R");
    fs::write(
        &r_path,
        "x <- c(1.0, 2.0, 3.0, 4.0)\ny <- x + 10.0\nprint(sum(y) + length(commandArgs()))\n",
    )?;
    fs::write(&bad_r, "1 +")?;
    fs::write(&rt_err_r, "stop('boom')\n")?;
    fs::write(&sema_err_r, "names(1L) <- \"a\"\n")?;
    let (sample_str, bad_str, runtime_err_str, sema_str) = (
        r_path.to_string_lossy().into_owned(),
        bad_r.to_string_lossy().into_owned(),
        rt_err_r.to_string_lossy().into_owned(),
        sema_err_r.to_string_lossy().into_owned(),
    );
    let rook_exe = PathBuf::from(env!("CARGO_BIN_EXE_rook"));
    let fc1_exe = PathBuf::from(env!("CARGO_BIN_EXE_rook-fc1"));
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());

    let mut run_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "run", "-O2", &sample_str, "--", "arg1", "arg2"]),
        &clang,
        Some(&rook_exe),
        &mut empty_in,
        &mut run_out,
    )?;
    ensure(
        String::from_utf8_lossy(&run_out).contains("[1] 52"),
        "rook run sum(y)=50 + 2 args == 52",
    )?;
    for bad_run in [&bad_str, &runtime_err_str, &"/nonexistent_run.R".to_owned()] {
        ensure(
            run_rook_cli(
                &argv(&["rook", "run", bad_run]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
            "rook run err",
        )?;
    }
    ensure(
        run_rook_cli(
            &argv(&["rook", "run", "--target", "bad-triple", &sample_str]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err()
            && run_rook_cli(
                &argv(&["rook", "run", &sample_str]),
                &clang,
                None,
                &mut empty_in,
                &mut FailingStreamWriter { remaining_ok: 0 },
            )
            .is_err(),
        "rook run target and writer errors",
    )?;

    verify_aot_build_and_driver_exes(&tmp, &sample_str, &bad_str, &sema_str, &rook_exe, &fc1_exe)?;
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Compiles `sample_str` into a native AOT executable across `-O0..-O3` and verifies binary execution.
///
/// # Arguments
/// * `tmp` - Scratch directory.
/// * `sample_str` - Valid R script path.
/// * `bad_str` - Syntax-error R script path.
/// * `sema_str` - Semantic-error R script path.
/// * `rook_exe` - Compiled `rook` binary path.
/// * `fc1_exe` - Compiled `rook-fc1` binary path.
///
/// # Returns
/// `Ok(())` when AOT build, execution, and error branches succeed.
///
/// # Errors
/// Propagates driver or subprocess errors.
fn verify_aot_build_and_driver_exes(
    tmp: &std::path::Path,
    sample_str: &str,
    bad_str: &str,
    sema_str: &str,
    rook_exe: &std::path::Path,
    fc1_exe: &std::path::Path,
) -> RookResult<()> {
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    let aot_bin = tmp.join(format!("sample_aot_bin{}", std::env::consts::EXE_SUFFIX));
    let aot_str = aot_bin.to_string_lossy().into_owned();
    for opt_f in ["-O0", "-O1", "-O2", "-O3"] {
        run_rook_cli(
            &argv(&["rook", "build", sample_str, "-o", &aot_str, opt_f]),
            &clang,
            Some(rook_exe),
            &mut empty_in,
            &mut Vec::new(),
        )?;
    }
    let aot_exec = Command::new(&aot_bin)
        .args(["alpha", "beta", "gamma"])
        .output()?;
    ensure(
        aot_exec.status.success() && String::from_utf8_lossy(&aot_exec.stdout).contains("[1] 53"),
        "AOT binary ran and printed [1] 53",
    )?;
    for bad_build in [bad_str, sema_str, "/nonexistent_build.R"] {
        ensure(
            run_rook_cli(
                &argv(&["rook", "build", bad_build, "-o", &aot_str]),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
            "build err",
        )?;
    }
    ensure(
        run_rook_cli(
            &argv(&[
                "rook",
                "build",
                "--target",
                "bad-triple",
                sample_str,
                "-o",
                "x",
            ]),
            &clang,
            None,
            &mut empty_in,
            &mut Vec::new(),
        )
        .is_err()
            && Command::new(rook_exe)
                .args(["check", sample_str])
                .output()?
                .status
                .success()
            && Command::new(fc1_exe)
                .args(["--emit-tokens", sample_str])
                .output()?
                .status
                .success(),
        "rook build bad target and real driver binaries",
    )
}

/// Exercises portable `.rookb` building, `rook run <bundle.rookb>`, and `rook exec-bundle <bundle.rookb>`.
#[test]
fn portable_rookb_build_run_and_exec_bundle_succeed() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_rookb_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_path = tmp.join("sample.R");
    let rookb_path = tmp.join("sample.rookb");
    fs::write(
        &r_path,
        "x <- c(1.0, 2.0, 3.0, 4.0)\ny <- x + 10.0\nprint(sum(y) + length(commandArgs()))\n",
    )?;
    let (r_str, rookb_str) = (
        r_path.to_string_lossy().into_owned(),
        rookb_path.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    run_rook_cli(
        &argv(&[
            "rook",
            "build",
            "--portable",
            &r_str,
            "-o",
            &rookb_str,
            "-O3",
        ]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )?;
    let rookb_bytes = fs::read(&rookb_path)?;
    let mut rookb_run_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "run", &rookb_str, "--", "u", "v"]),
        &clang,
        None,
        &mut empty_in,
        &mut rookb_run_out,
    )?;
    let mut rookb_eb_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "exec-bundle", &rookb_str, "--", "u"]),
        &clang,
        None,
        &mut empty_in,
        &mut rookb_eb_out,
    )?;
    let wr_err = run_rook_cli(
        &argv(&["rook", "run", &rookb_str]),
        &clang,
        None,
        &mut empty_in,
        &mut FailingStreamWriter { remaining_ok: 0 },
    )
    .is_err();
    let _ = fs::remove_dir_all(&tmp);
    ensure(
        rookb_bytes.len() <= 2048
            && rookb_bytes.starts_with(rook_eval::BUNDLE_MAGIC)
            && String::from_utf8_lossy(&rookb_run_out).contains("[1] 52")
            && String::from_utf8_lossy(&rookb_eb_out).contains("[1] 51")
            && wr_err,
        "portable .rookb build, run, exec-bundle, and writer error",
    )
}

/// Exercises portable `.rookb` build, run, and `exec-bundle` invalid-file and syntax-error branches.
#[test]
fn portable_rookb_rejects_corrupt_and_missing_inputs() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_rookb_err_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_path = tmp.join("sample.R");
    let bad_r = tmp.join("bad.R");
    let rookb_path = tmp.join("sample.rookb");
    let bad_rookb = tmp.join("corrupt.rookb");
    fs::write(&r_path, "x <- 1L\n")?;
    fs::write(&bad_r, "1 +")?;
    fs::write(&bad_rookb, b"bad_bundle")?;
    let (r_str, bad_r_str, rookb_str, bad_rookb_str, tmp_dir_s) = (
        r_path.to_string_lossy().into_owned(),
        bad_r.to_string_lossy().into_owned(),
        rookb_path.to_string_lossy().into_owned(),
        bad_rookb.to_string_lossy().into_owned(),
        tmp.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    for bad_args in [
        &[
            "rook",
            "build",
            "--portable",
            "/nonexistent_p.R",
            "-o",
            &rookb_str,
        ][..],
        &["rook", "build", "--portable", &bad_r_str, "-o", &rookb_str],
        &["rook", "build", "--portable", &r_str, "-o", &tmp_dir_s],
        &["rook", "run", "/nonexistent_bundle.rookb"],
        &["rook", "run", &bad_rookb_str],
        &["rook", "exec-bundle", "/nonexistent_eb.rookb"],
    ] {
        ensure(
            run_rook_cli(
                &argv(bad_args),
                &clang,
                None,
                &mut empty_in,
                &mut Vec::new(),
            )
            .is_err(),
            "rookb err",
        )?;
    }
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Exercises stdin `rook exec-bundle`, `exec_bundle_status`, and `rook_driver_exec_bundle_c`.
#[test]
fn exec_bundle_stdin_and_c_abi_entrypoints_cover_all_branches() -> RookResult<()> {
    let clang = ClangToolDriver::default();
    let valid_bundle = rook_eval::PreloweredBundle::compile_source(
        rook_core::FileId::MIN,
        "print(length(commandArgs()) + 10L)\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let mut eb_out = Vec::new();
    run_rook_cli(
        &argv(&["rook", "exec-bundle", "-O3", "--", "p", "q"]),
        &clang,
        None,
        &mut Cursor::new(valid_bundle.clone()),
        &mut eb_out,
    )?;
    ensure(
        String::from_utf8_lossy(&eb_out).contains("[1] 12"),
        "exec-bundle stdin output",
    )?;
    ensure(
        run_rook_cli(
            &argv(&["rook", "exec-bundle"]),
            &clang,
            None,
            &mut FailingStreamReader,
            &mut Vec::new(),
        )
        .is_err()
            && run_rook_cli(
                &argv(&["rook", "exec-bundle"]),
                &clang,
                None,
                &mut Cursor::new(b"corrupt".to_vec()),
                &mut Vec::new(),
            )
            .is_err()
            && run_rook_cli(
                &argv(&["rook", "exec-bundle"]),
                &clang,
                None,
                &mut Cursor::new(valid_bundle.clone()),
                &mut FailingStreamWriter { remaining_ok: 0 },
            )
            .is_err(),
        "exec-bundle stdin error branches",
    )?;

    let mut c_abi_out = Vec::new();
    let mut c_abi_err = Vec::new();
    ensure(
        exec_bundle_status(
            &valid_bundle,
            vec!["x".to_owned()],
            &mut c_abi_out,
            &mut c_abi_err,
        ) == 0
            && String::from_utf8_lossy(&c_abi_out).contains("[1] 11")
            && exec_bundle_status(b"corrupt", Vec::new(), &mut Vec::new(), &mut c_abi_err) == 1
            && exec_bundle_status(
                &valid_bundle,
                Vec::new(),
                &mut FailingStreamWriter { remaining_ok: 0 },
                &mut c_abi_err,
            ) == 1,
        "exec_bundle_status branches",
    )?;

    let silent_bundle = rook_eval::PreloweredBundle::compile_source(
        rook_core::FileId::MIN,
        "invisible(length(commandArgs()))\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let c_arg0 = std::ffi::CString::new("prog").map_err(|e| RookError::Codegen {
        message: e.to_string(),
    })?;
    let c_arg1 = std::ffi::CString::new("alpha").map_err(|e| RookError::Codegen {
        message: e.to_string(),
    })?;
    let ptr_table: [*const core::ffi::c_char; 3] =
        [c_arg0.as_ptr(), c_arg1.as_ptr(), core::ptr::null()];
    // SAFETY: All pointer/length combinations below satisfy `rook_driver_exec_bundle_c` preconditions.
    unsafe {
        ensure(
            rook_driver_exec_bundle_c(core::ptr::null(), 0, 0, core::ptr::null()) == 1
                && rook_driver_exec_bundle_c(core::ptr::null(), 4, 1, ptr_table.as_ptr()) == 1
                && rook_driver_exec_bundle_c(
                    silent_bundle.as_ptr(),
                    silent_bundle.len(),
                    0,
                    core::ptr::null(),
                ) == 0
                && rook_driver_exec_bundle_c(
                    silent_bundle.as_ptr(),
                    silent_bundle.len(),
                    3,
                    ptr_table.as_ptr(),
                ) == 0,
            "rook_driver_exec_bundle_c branches",
        )?;
    }
    Ok(())
}

/// Dummy `extern "C"` entrypoint registered through `rook_driver_exec_bundle_with_kernels_c`.
///
/// # Arguments
/// * `x` - Input `i32` lane.
///
/// # Returns
/// `x * 3`.
const extern "C" fn driver_test_i32_kernel(x: i32) -> i32 {
    x.saturating_mul(3)
}

/// Tests `rook_driver_exec_bundle_with_kernels_c`, `exec_bundle_with_kernels_status`, and all 7 `rook_rt_*` C-ABI symbols.
#[test]
fn driver_c_abi_native_kernels_and_rt_exports_cover_all_branches() -> RookResult<()> {
    let bundle = rook_eval::bundle::AotBundle::compile_source(
        rook_core::FileId::MIN,
        "tri <- function(n) n * 3L\nx <- tri(7L)\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    let sig = NativeKernelSig::new(vec![NativeParamAbi::I32], NativeRetAbi::I32);
    let sym = b"tri";
    let fn_ptr = NativeKernelFn::I32Unary(driver_test_i32_kernel).raw_ptr();
    let descs = [
        NativeKernelDescriptor {
            symbol_name_ptr: sym.as_ptr(),
            symbol_name_len: u64::try_from(sym.len()).unwrap_or(0),
            fn_ptr,
            arity: 1,
            sig_hash: sig.sig_hash(),
            required_base_epoch: 0,
        },
        NativeKernelDescriptor {
            symbol_name_ptr: core::ptr::null(),
            symbol_name_len: 0,
            fn_ptr: core::ptr::null(),
            arity: 0,
            sig_hash: 0,
            required_base_epoch: 0,
        },
    ];
    let arg0 = std::ffi::CString::new("rook_app").map_err(|e| RookError::Runtime {
        message: e.to_string(),
        span: None,
    })?;
    let arg1 = std::ffi::CString::new("--flag").map_err(|e| RookError::Runtime {
        message: e.to_string(),
        span: None,
    })?;
    let argv_ptrs: [*const core::ffi::c_char; 3] =
        [arg0.as_ptr(), arg1.as_ptr(), core::ptr::null()];

    // SAFETY: `bundle`, `descs`, and `argv_ptrs` all reference valid initialized stack/heap memory.
    let rc_ok = unsafe {
        rook_driver_exec_bundle_with_kernels_c(
            bundle.as_ptr(),
            bundle.len(),
            descs.as_ptr(),
            descs.len(),
            3,
            argv_ptrs.as_ptr(),
        )
    };
    // SAFETY: `bundle_len == 0` and `kernels_ptr` is null (guarded before slice creation).
    let rc_bad = unsafe {
        rook_driver_exec_bundle_with_kernels_c(
            core::ptr::null(),
            0,
            core::ptr::null(),
            2,
            0,
            core::ptr::null(),
        )
    };
    ensure(
        rc_ok == 0 && rc_bad == 1,
        "rook_driver_exec_bundle_with_kernels_c statuses",
    )?;

    let print_bundle = rook_eval::bundle::AotBundle::compile_source(
        rook_core::FileId::MIN,
        "print(1L)\n",
        rook_eval::OptLevelTag::O3,
    )?
    .encode();
    ensure(
        exec_bundle_with_kernels_status(
            &print_bundle,
            &[],
            Vec::new(),
            &mut FailingStreamWriter { remaining_ok: 0 },
            &mut Vec::new(),
        ) == 1,
        "writer failure returns status 1",
    )?;

    let p1 = rook_rt_alloc_vec(4, 5, true);
    let p2 = rook_rt_alloc_vec(4, 5, true);
    ensure(rook_rt_buf_len(p1) == 4, "driver rook_rt_buf_len")?;
    rook_rt_fill_zero(p1);
    rook_rt_retain(p1);
    let p1_u = rook_rt_ensure_unique(p1);
    let pm = rook_rt_matmul_blas(p1_u, p2);
    rook_rt_release(pm);
    rook_rt_release(p1_u);
    rook_rt_release(p1);
    rook_rt_release(p2);
    Ok(())
}

/// Verifies `WasmFeaturesPreset` and `WasmLinkerMode` CLI parsing and target resolution.
#[test]
fn wasm_presets_and_linker_modes_parse_and_resolve() -> RookResult<()> {
    for (raw, expected) in [
        ("mvp", WasmFeaturesPreset::Mvp),
        ("simd128", WasmFeaturesPreset::Simd128),
        ("relaxed-simd", WasmFeaturesPreset::RelaxedSimd),
        ("threads", WasmFeaturesPreset::Threads),
    ] {
        let p = WasmFeaturesPreset::from_cli_str(raw)?;
        ensure(
            p == expected && !p.as_cpu_tier_str().is_empty(),
            "WasmFeaturesPreset",
        )?;
        let ov = TargetOverrides {
            triple: Some("wasm32-unknown-unknown".to_owned()),
            wasm_features: Some(p),
            ..TargetOverrides::default()
        };
        ensure(
            ov.resolve()?.is_wasm() && ov.resolved_wasm_simd_tier() == p.as_simd_tier(),
            "wasm resolve",
        )?;
    }
    ensure(
        WasmLinkerMode::from_cli_str("auto")? == WasmLinkerMode::AutoPureRust
            && WasmLinkerMode::from_cli_str("pure")? == WasmLinkerMode::AutoPureRust
            && WasmLinkerMode::from_cli_str("clang")? == WasmLinkerMode::ExternalClang,
        "WasmLinkerMode parsing",
    )
}

/// Verifies `rook-fc1 --emit-wat` and `--emit-wasm` output and error branches.
#[test]
fn wasm_fc1_wat_and_wasm_emission_succeed() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_fc1_wasm_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_src = tmp.join("kern.R");
    let bad_src = tmp.join("bad.R");
    let fc1_wasm = tmp.join("fc1_out.wasm");
    fs::write(&r_src, "f <- function(x) x + 1.0\nprint(f(41.0))\n")?;
    fs::write(&bad_src, "f <- function(x) {")?;
    let (r_s, bad_s, wasm_s, dir_s) = (
        r_src.to_string_lossy().into_owned(),
        bad_src.to_string_lossy().into_owned(),
        fc1_wasm.to_string_lossy().into_owned(),
        tmp.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    let mut wat_out = Vec::new();
    run_fc1_cli(
        &argv(&[
            "rook-fc1",
            "--emit-wat",
            "--target",
            "wasm32-unknown-unknown",
            "--wasm-features",
            "relaxed-simd",
            &r_s,
        ]),
        &clang,
        &mut wat_out,
    )?;
    let mut summary_out = Vec::new();
    run_fc1_cli(
        &argv(&["rook-fc1", "--emit-wasm", &r_s]),
        &clang,
        &mut summary_out,
    )?;
    run_fc1_cli(
        &argv(&[
            "rook-fc1",
            "--emit-wasm",
            "--wasm-opt",
            "none",
            "-o",
            &wasm_s,
            &r_s,
        ]),
        &clang,
        &mut Vec::new(),
    )?;
    ensure(
        String::from_utf8_lossy(&wat_out).contains("(module $rook_module")
            && String::from_utf8_lossy(&summary_out).contains("rook-wasm-binary")
            && fc1_wasm.is_file(),
        "fc1 wat and wasm outputs",
    )?;
    for err_args in [
        &["rook-fc1", "--emit-wat", &bad_s][..],
        &["rook-fc1", "--emit-wasm", &bad_s],
        &[
            "rook-fc1",
            "--emit-wasm",
            "--wasm-opt",
            "none",
            "-o",
            &dir_s,
            &r_s,
        ],
    ] {
        ensure(
            run_fc1_cli(&argv(err_args), &clang, &mut Vec::new()).is_err(),
            "fc1 wasm err",
        )?;
    }
    let _ = fs::remove_dir_all(&tmp);
    Ok(())
}

/// Verifies `rook build --target wasm32-unknown-unknown` / `wasm64-unknown-unknown` and linker error branches.
#[test]
fn wasm_rook_build_and_error_branches_cover_all_paths() -> RookResult<()> {
    let tmp = std::env::temp_dir().join(format!("rook_build_wasm_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp)?;
    let r_src = tmp.join("kern.R");
    let build_wasm = tmp.join("build_out.wasm");
    let wasm64_out = tmp.join("build_out64.wasm");
    fs::write(&r_src, "f <- function(x) x + 1.0\nprint(f(41.0))\n")?;
    let (r_str, build_str, wasm64_str, tmp_dir_str) = (
        r_src.to_string_lossy().into_owned(),
        build_wasm.to_string_lossy().into_owned(),
        wasm64_out.to_string_lossy().into_owned(),
        tmp.to_string_lossy().into_owned(),
    );
    let clang = ClangToolDriver::default();
    let mut empty_in = Cursor::new(Vec::<u8>::new());
    for ok_args in [
        &[
            "rook",
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "--wasm-features",
            "simd128",
            "--wasm-opt",
            "none",
            "--wasm-linker",
            "pure",
            "-O3",
            &r_str,
            "-o",
            &build_str,
        ][..],
        &[
            "rook",
            "build",
            "--target",
            "wasm64-unknown-unknown",
            "--wasm-opt",
            "none",
            "-O2",
            &r_str,
            "-o",
            &wasm64_str,
        ],
    ] {
        run_rook_cli(&argv(ok_args), &clang, None, &mut empty_in, &mut Vec::new())?;
    }
    let wasm_bytes = fs::read(&build_wasm)?;
    let wasm64_exists = wasm64_out.is_file();
    let fail_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("/nonexistent_clang_driver_xyz"),
        tmp.clone(),
    );
    let err1 = run_rook_cli(
        &argv(&[
            "rook",
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "--wasm-opt",
            "none",
            &r_str,
            "-o",
            &tmp_dir_str,
        ]),
        &clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )
    .is_err();
    let err2 = run_rook_cli(
        &argv(&[
            "rook",
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "--wasm-linker",
            "clang",
            &r_str,
            "-o",
            &build_str,
        ]),
        &fail_clang,
        None,
        &mut empty_in,
        &mut Vec::new(),
    )
    .is_err();
    let _ = fs::remove_dir_all(&tmp);
    ensure(
        wasm64_exists
            && err1
            && err2
            && wasm_bytes.starts_with(b"\0asm\x01\0\0\0")
            && wasm_bytes.len() <= 16_384,
        "wasm32/wasm64 builds and error branches",
    )
}

/// Verifies `rook run` and `rook repl` execute live JIT-bridged SIMD kernels and deoptimize on `+` shadowing.
#[test]
fn rook_run_and_repl_execute_live_jit_bridged_simd_kernels() -> RookResult<()> {
    let clang = ClangToolDriver::default();
    let script = r"
        fma_vec <- function(a, b, c) a * b + c
        sum_vec <- function(x) sum(x)
        mm_sq <- function(a, b) a %*% b
        v1 <- c(1.0, 2.0, 3.0, 4.0)
        v2 <- c(10.0, 20.0, 30.0, 40.0)
        v3 <- c(0.5, 0.5, 0.5, 0.5)
        print(sum_vec(fma_vec(v1, v2, v3)) == 302.0)
        m <- matrix(c(1.0, 2.0, 3.0, 4.0), 2L, 2L)
        print(sum(mm_sq(m, m)) == 54.0)
        `+` <- function(x, y) x - y
        print(sum(fma_vec(v1, v2, v3)) == 298.0)
    ";
    let tmp_r = std::env::temp_dir().join("rook_phase2_jit_run.R");
    fs::write(&tmp_r, script)?;
    let tmp_r_str = tmp_r.to_string_lossy().into_owned();
    let mut run_in = Cursor::new(Vec::<u8>::new());
    let mut run_out = Vec::new();
    let run_res = run_rook_cli(
        &argv(&["rook", "run", "-O3", &tmp_r_str]),
        &clang,
        None,
        &mut run_in,
        &mut run_out,
    );
    let _ = fs::remove_file(&tmp_r);
    run_res?;
    let run_str = String::from_utf8_lossy(&run_out);
    ensure(
        !run_str.contains("FALSE") && run_str.contains("TRUE"),
        "rook run JIT + deopt",
    )?;

    let repl_src =
        "add_v <- function(a, b) a + b\nprint(sum(add_v(c(1.0, 2.0), c(3.0, 4.0))) == 10.0)\n:q\n";
    let mut repl_in = Cursor::new(repl_src.as_bytes());
    let mut repl_out = Vec::new();
    run_repl(OptLevel::O3, &mut repl_in, &mut repl_out)?;
    let repl_str = String::from_utf8_lossy(&repl_out);
    ensure(
        repl_str.contains("TRUE") && !repl_str.contains("FALSE"),
        "rook repl live JIT kernel",
    )
}
