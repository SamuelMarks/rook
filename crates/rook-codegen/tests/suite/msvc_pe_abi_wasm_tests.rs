// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! PE/COFF fused `LoadLibraryExW` launcher, `Win64Msvc` `sret` ABI, and WASM 32-bit LLVM IR tests.

use super::msvc_sdk_toolchain_tests::MockMsvcProbe;
use rook_codegen::{
    BinaryObjectFormat, CallingConvAbi, ClangToolDriver, CodegenContext, CrtLinkage,
    ElementalKernelOp, HostArch, HostOs, LinkerStripPolicy, LlvmToolDriver, MlirBlock, MlirElemTy,
    MlirFunc, MlirInst, MlirModule, MlirOp, MlirType, MlirVal, OptLevel, SimdIsaTier,
    TargetArchFamily, TargetConfig, build_pe_inproc_driver_ll, escape_win32_cmdline_arg,
    format_extern_sexp_abi_call, locate_driver_shared_lib_dir, translate_mlir_to_llvm_ir,
};
use rook_error::{RookResult, ensure};
use std::fs;
use std::path::{Path, PathBuf};

/// Verifies `escape_win32_cmdline_arg` and `ClangToolDriver::for_host_platform` across Windows, Linux, and WASI.
///
/// # Returns
/// `Ok(())` when Win32 quoting and host driver selection validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn pe_win32_cmdline_quoting_and_clang_host_driver_cover_all_branches() -> RookResult<()> {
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
    let mut arm_probe = MockMsvcProbe::default();
    arm_probe.add_file("/w/arm_llvm/clang.exe");
    arm_probe
        .env
        .insert("ROOK_CC".to_owned(), "/w/arm_llvm/clang.exe".to_owned());
    let drv_win_arm =
        ClangToolDriver::for_host_platform(HostOs::Windows, HostArch::Aarch64, &arm_probe, &[]);
    ensure(
        drv_win_cl.prefer_lld_link
            && drv_win_cl.extra_args
                == vec![
                    "--driver-mode=gcc".to_owned(),
                    "--target=x86_64-pc-windows-msvc".to_owned(),
                ]
            && drv_win_cl.env_overrides.len() == 2
            && !drv_win_arm.prefer_lld_link
            && drv_win_arm.extra_args == vec!["--target=aarch64-pc-windows-msvc".to_owned()]
            && drv_win_arm.env_overrides.is_empty(),
        "Windows x64 clang-cl + ARM64 clang host drivers",
    )?;

    let mut cl_only_win = win_probe;
    cl_only_win.add_file("/w/vs/VC/Tools/MSVC/14.42.0/bin/Hostx64/x64/cl.exe");
    cl_only_win.env.insert(
        "ROOK_CC".to_owned(),
        "/w/vs/VC/Tools/MSVC/14.42.0/bin/Hostx64/x64/cl.exe".to_owned(),
    );
    let empty = MockMsvcProbe::default();
    ensure(
        ClangToolDriver::for_host_platform(HostOs::Windows, HostArch::X86_64, &cl_only_win, &[])
            .clang_bin
            == Path::new("clang")
            && ClangToolDriver::for_host_platform(HostOs::Windows, HostArch::X86_64, &empty, &[])
                .clang_bin
                == Path::new("clang")
            && ClangToolDriver::for_host_platform(
                HostOs::LinuxOrBsd,
                HostArch::X86_64,
                &empty,
                &[],
            )
            .clang_bin
                == Path::new("clang")
            && ClangToolDriver::for_host_platform(HostOs::Wasi, HostArch::Wasm32, &empty, &[])
                .temp_dir
                == Path::new(".")
            && ClangToolDriver::for_host_platform(
                HostOs::UnknownFreestanding,
                HostArch::Wasm64,
                &empty,
                &[],
            )
            .temp_dir
                == Path::new("."),
        "cl.exe/Linux fallbacks and WASI '.' scratch dir",
    )
}

/// Verifies `prefer_lld_link`, sibling `../lib/` shared-lib discovery, `build_pe_inproc_driver_ll`,
/// `Win64Msvc` `sret` ABI calls, `uwtable`, and multi-width AVX-512 SIMD IR.
///
/// # Returns
/// `Ok(())` when PE/COFF launcher, `sret`, and multi-width SIMD IR assertions hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn pe_fused_launcher_sret_abi_and_win64_avx512_simd_ir_validate() -> RookResult<()> {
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
        pe_ir.contains("@LoadLibraryExW")
            && pe_ir.contains("@GetProcAddress")
            && pe_ir.contains("@ROOK_DLL_PATH_W")
            && pe_ir.contains("define i32 @main")
            && win64_call.contains("sret(%rook.sexp)")
            && sysv_call.contains("declare %rook.sexp @rook_rt_demo")
            && !sysv_call.contains("sret("),
        "PE inproc launcher and Win64Msvc sret vs SysV direct ABI",
    )?;

    verify_win64_uwtable_and_avx512_simd_ir()
}

/// Verifies `uwtable` attributes and `<8 x double>` / `<2 x double>` SIMD intrinsics on `x86_64-pc-windows-msvc`.
///
/// # Returns
/// `Ok(())` when `uwtable`, `abi=win64-msvc-sret`, and strip-mined SIMD loops emit cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_win64_uwtable_and_avx512_simd_ir() -> RookResult<()> {
    let win_unopt = CodegenContext::new(TargetConfig::x86_64_windows_msvc(), OptLevel::O0)?;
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
    let ir_unopt = translate_mlir_to_llvm_ir(&win_unopt, &simd_mod)?;
    let ir_avx512 = translate_mlir_to_llvm_ir(&win_avx512, &simd_mod)?;
    let linux_ctx = CodegenContext::new(TargetConfig::x86_64_avx2(), OptLevel::O2)?;
    let ir_sysv = translate_mlir_to_llvm_ir(&linux_ctx, &simd_mod)?;
    ensure(
        ir_unopt.contains("noinline optnone uwtable")
            && ir_unopt.contains("abi=win64-msvc-sret")
            && ir_sysv.contains("abi=sysv-amd64")
            && ir_avx512.contains("nounwind uwtable")
            && ir_avx512.contains("@llvm.fma.v8f64")
            && ir_avx512.contains("@llvm.fma.v2f64")
            && ir_avx512.contains("simd_vec_body_")
            && ir_avx512.contains("simd_rem_body_"),
        "PE/COFF uwtable, v2f64/v8f64 intrinsics, and strip-mined SIMD + remainder loops",
    )
}

/// Verifies WebAssembly `BinaryObjectFormat`, `CallingConvAbi`, `TargetArchFamily`, `SimdIsaTier`, and `TargetConfig`.
///
/// # Returns
/// `Ok(())` when all WebAssembly target specs and `HostArch`/`HostOs` mappings validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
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

/// Builds the `kern` and `tail_edges` [`MlirModule`] for WASM 32-bit LLVM IR and `musttail` tests.
///
/// # Returns
/// Synthetic [`MlirModule`].
fn build_wasm_llvm_ir_test_module() -> MlirModule {
    MlirModule {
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
                                body: MlirBlock::default(),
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
            build_wasm_llvm_tail_edges_func(),
        ],
    }
}

/// Builds the `tail_edges` [`MlirFunc`] covering all `is_self_tail_call` negative branches in `llvm_ir`.
///
/// # Returns
/// [`MlirFunc`] for `tail_edges`.
fn build_wasm_llvm_tail_edges_func() -> MlirFunc {
    MlirFunc {
        sym_name: "tail_edges".to_owned(),
        params: vec![(MlirVal(1), MlirType::F64), (MlirVal(2), MlirType::I1)],
        ret_ty: MlirType::F64,
        body: MlirBlock {
            insts: vec![
                MlirInst {
                    result: Some((MlirVal(3), MlirType::F64)),
                    op: MlirOp::RuntimeCall {
                        callee: "other_fn".to_owned(),
                        args: vec![MlirVal(1)],
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::RuntimeCall {
                        callee: "rook_fn_tail_edges".to_owned(),
                        args: vec![MlirVal(1)],
                    },
                    loc: None,
                },
                MlirInst {
                    result: Some((MlirVal(4), MlirType::I32)),
                    op: MlirOp::RuntimeCall {
                        callee: "rook_fn_tail_edges".to_owned(),
                        args: vec![MlirVal(1)],
                    },
                    loc: None,
                },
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
                        else_body: MlirBlock::default(),
                    },
                    loc: None,
                },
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
    }
}

/// Verifies WebAssembly 32-bit `ptrtoint`, contracted/relaxed FMA, `@cblas_dgemm` omission, export attributes, and `musttail`.
///
/// # Returns
/// `Ok(())` when `wasm32` SIMD128 and Relaxed-SIMD LLVM IR emission match expected lowering rules.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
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
    let module = build_wasm_llvm_ir_test_module();
    let ir_simd = translate_mlir_to_llvm_ir(&wasm_simd, &module)?;
    let ir_relaxed = translate_mlir_to_llvm_ir(&wasm_relaxed, &module)?;
    ensure(
        ir_simd.contains("abi=wasm-basic-c-sret")
            && ir_simd.contains("\"wasm-export-name\"=\"rook_fn_kern\"")
            && ir_simd.contains("ptrtoint ptr")
            && ir_simd.contains("to i32")
            && ir_simd.contains("fmul contract <2 x double>")
            && !ir_simd.contains("@llvm.fma")
            && !ir_simd.contains("@cblas_dgemm")
            && ir_relaxed.contains("@llvm.fmuladd.v2f64")
            && ir_relaxed.contains("musttail call ptr @rook_fn_kern("),
        "WASM LLVM IR 32-bit ptrtoint, contracted FMA, relaxed fmuladd, no cblas_dgemm, and musttail",
    )
}
