// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 12.5 `.mlir` / `.ll` `FileCheck` suites and `CodegenContext` / `TargetConfig` / `MlirType` tests.

use rook_codegen::{
    AotCompiler, ClangToolDriver, CodegenContext, HostArch, HostOs, LinkerStripPolicy, MlirDialect,
    MlirElemTy, MlirType, OptLevel, TargetConfig, codegen_err, lower_rir_to_mlir, print_mlir,
    run_mlir_passes, sanitize_ident,
};
use rook_error::{RookResult, ensure};
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_rir::{RirBoxMeta, RirElemTy, RirRank, RirType, parse_rir, verify_rir};
use rook_sema::CowState;
use rook_source::SymbolInterner;
use std::fs;
use std::path::Path;

/// Executes all Domain 12.5 `.mlir` and `.ll` `FileCheck` tests under `tests/lit/mlir/`.
///
/// # Returns
/// `Ok(())` when every `FileCheck` assertion passes and `.ll` compiles cleanly via `clang`.
///
/// # Errors
/// Propagates file I/O, RIR parse/verify, MLIR/LLVM lowering, or `FileCheck` errors.
#[test]
fn domain_12_5_mlir_and_llvm_filecheck_suites_pass() -> RookResult<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/lit/mlir");
    let cases = [
        ("01_linalg_matmul.mlir", true),
        ("02_simd_vectorization.mlir", true),
        ("03_blas_and_balanced_drops.ll", false),
    ];
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let clang = ClangToolDriver::default();
    let aot = AotCompiler::new(&ctx, &clang);

    for (filename, emit_mlir_flag) in cases {
        let path = dir.join(filename);
        let text =
            fs::read_to_string(&path).map_err(|e| rook_error::RookError::io_with_path(&path, e))?;
        let spec = parse_lit_directives(&path, &text)?;

        let rir_start = text.find("rir.module").unwrap_or(0);
        let rir_src = text.get(rir_start..).unwrap_or_default();
        let mut interner = SymbolInterner::new();
        let raw_rir = parse_rir(rir_src, &mut interner)?;
        let verified_rir = verify_rir(raw_rir)?;

        let raw_mlir = lower_rir_to_mlir(&ctx, &verified_rir, &interner)?;
        let opt_mlir = run_mlir_passes(&ctx, &raw_mlir)?;
        let rendered = if emit_mlir_flag {
            print_mlir(&opt_mlir)
        } else {
            aot.emit_llvm_ir(&opt_mlir)?
        };
        verify_filecheck(&path, &spec.checks, &rendered)?;

        let asm = aot.emit_assembly(&opt_mlir)?;
        ensure(
            !asm.trim().is_empty(),
            "clang emitted non-empty native assembly",
        )?;
    }
    Ok(())
}

/// Tests `OptLevel`, `MlirDialect`, `HostArch`, `HostOs`, and `TargetConfig::for_host_platform`.
///
/// # Returns
/// `Ok(())` when all optimization levels, dialect namespaces, and host platform selectors validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn context_opt_levels_dialects_and_host_targets_validate_cleanly() -> RookResult<()> {
    ensure(OptLevel::default() == OptLevel::O2, "default O2")?;
    for (flag, expected, vec_on, tile_on, clang_s) in [
        ("-O0", OptLevel::O0, false, false, "-O0"),
        ("1", OptLevel::O1, false, false, "-O1"),
        ("O2", OptLevel::O2, true, false, "-O2"),
        ("-O3", OptLevel::O3, true, true, "-O3"),
    ] {
        let parsed = OptLevel::from_cli_flag(flag)?;
        ensure(parsed == expected, "OptLevel parse")?;
        ensure(parsed.enables_vectorization() == vec_on, "vec flag")?;
        ensure(parsed.enables_tiling() == tile_on, "tile flag")?;
        ensure(parsed.to_string() == clang_s, "Display OptLevel")?;
    }
    ensure(
        OptLevel::from_cli_flag("-O9").is_err(),
        "bad opt flag rejected",
    )?;
    for dialect in MlirDialect::ALL {
        ensure(!dialect.namespace().is_empty(), "dialect namespace")?;
    }

    let apple = TargetConfig::apple_silicon();
    let x86_mac = TargetConfig::x86_64_macos();
    let x86_avx = TargetConfig::x86_64_avx2();
    let arm_linux = TargetConfig::aarch64_linux();
    let x86_win = TargetConfig::x86_64_windows_msvc();
    let arm_win = TargetConfig::aarch64_windows_msvc();
    let def_t = TargetConfig::default();
    ensure(
        apple.cpu == "apple-m1"
            && x86_mac.cpu == "x86-64-v3"
            && x86_avx.cpu == "x86-64-v3"
            && arm_linux.cpu == "generic"
            && x86_win.cpu == "x86-64-v3"
            && arm_win.cpu == "generic"
            && !def_t.triple.is_empty(),
        "targets",
    )?;
    ensure(
        HostArch::from_env_arch("aarch64") == HostArch::Aarch64
            && HostArch::from_env_arch("arm64") == HostArch::Aarch64
            && HostArch::from_env_arch("x86_64") == HostArch::X86_64
            && HostOs::from_env_os("macos") == HostOs::MacOs
            && HostOs::from_env_os("darwin") == HostOs::MacOs
            && HostOs::from_env_os("windows") == HostOs::Windows
            && HostOs::from_env_os("linux") == HostOs::LinuxOrBsd,
        "HostArch::from_env_arch & HostOs::from_env_os cover all branches",
    )?;
    for (arch, os, expected_cfg, expected_policy) in [
        (
            HostArch::Aarch64,
            HostOs::MacOs,
            apple,
            LinkerStripPolicy::MachODeadStrip,
        ),
        (
            HostArch::X86_64,
            HostOs::MacOs,
            x86_mac,
            LinkerStripPolicy::MachODeadStrip,
        ),
        (
            HostArch::Aarch64,
            HostOs::Windows,
            arm_win,
            LinkerStripPolicy::PeOrDefault,
        ),
        (
            HostArch::X86_64,
            HostOs::Windows,
            x86_win,
            LinkerStripPolicy::PeOrDefault,
        ),
        (
            HostArch::Aarch64,
            HostOs::LinuxOrBsd,
            arm_linux,
            LinkerStripPolicy::ElfGcSections,
        ),
        (
            HostArch::X86_64,
            HostOs::LinuxOrBsd,
            x86_avx,
            LinkerStripPolicy::ElfGcSections,
        ),
    ] {
        let selected = TargetConfig::for_host_platform(arch, os);
        ensure(
            selected == expected_cfg
                && LinkerStripPolicy::for_target_triple(&selected.triple) == expected_policy,
            "TargetConfig::for_host_platform aligns with LinkerStripPolicy",
        )?;
    }
    Ok(())
}

/// Tests `CodegenContext` validation errors, `sanitize_ident`, and `MlirType` formatting & refcount traits.
///
/// # Returns
/// `Ok(())` when all context error guards and `MlirType` conversions validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn context_errors_identifiers_and_mlir_types_validate_cleanly() -> RookResult<()> {
    let apple = TargetConfig::apple_silicon();
    let x86_avx = TargetConfig::x86_64_avx2();
    let mut empty_triple = apple.clone();
    empty_triple.triple = "   ".to_owned();
    ensure(
        CodegenContext::new(empty_triple.clone(), OptLevel::O2).is_err()
            && CodegenContext::with_dialects(vec![MlirDialect::Func], empty_triple, OptLevel::O2)
                .is_err(),
        "empty triple err",
    )?;

    let mut zero_dbl_lanes = apple.clone();
    zero_dbl_lanes.f64_simd_lanes = 0;
    let mut zero_int_lanes = apple;
    zero_int_lanes.i32_simd_lanes = 0;
    ensure(
        CodegenContext::new(zero_dbl_lanes, OptLevel::O2).is_err()
            && CodegenContext::new(zero_int_lanes, OptLevel::O2).is_err(),
        "zero SIMD lanes err",
    )?;

    let min_ctx = CodegenContext::with_dialects(vec![MlirDialect::Func], x86_avx, OptLevel::O2)?;
    let _ = CodegenContext::llvm_backend_enabled();
    ensure(
        min_ctx.require_dialect(MlirDialect::Func).is_ok()
            && min_ctx.require_dialect(MlirDialect::Vector).is_err()
            && codegen_err("probe").to_string().contains("probe")
            && sanitize_ident("") == "_"
            && sanitize_ident("9a+b_c") == "_9a_x2bb_c",
        "require_dialect, codegen_err, & sanitize_ident",
    )?;

    for (ety, expected_str, refc) in [
        (MlirType::Index, "index", false),
        (MlirType::I1, "i1", false),
        (MlirType::I32, "i32", false),
        (MlirType::I64, "i64", false),
        (MlirType::F64, "f64", false),
        (MlirType::MemRef1D(MlirElemTy::I1), "memref<?xi1>", true),
        (MlirType::MemRef1D(MlirElemTy::I8), "memref<?xi8>", true),
        (MlirType::MemRef1D(MlirElemTy::I64), "memref<?xi64>", true),
        (MlirType::MemRef2D(MlirElemTy::F64), "memref<?x?xf64>", true),
        (
            MlirType::Vector {
                lanes: 4,
                elem: MlirElemTy::F64,
            },
            "vector<4xf64>",
            false,
        ),
        (
            MlirType::SexpStruct,
            "!llvm.struct<\"rook.sexp\", (i64, i64)>",
            true,
        ),
        (MlirType::LlvmPtr, "!llvm.ptr", true),
    ] {
        ensure(
            ety.to_string() == expected_str && ety.is_refcounted() == refc,
            "MlirType fmt/refc",
        )?;
    }
    for r_elem in [
        RirElemTy::Logical,
        RirElemTy::Int,
        RirElemTy::Double,
        RirElemTy::Complex,
        RirElemTy::Raw,
        RirElemTy::Character,
        RirElemTy::Sexp,
    ] {
        let dyn_box = RirType::VecBox(RirBoxMeta {
            elem_ty: r_elem,
            rank: RirRank::Dynamic,
            cow: CowState::UniqueOwned,
            no_na: true,
            is_object: false,
            has_attrs: false,
        });
        ensure(
            MlirType::from_rir_type(&dyn_box).is_refcounted(),
            "VecBox refc",
        )?;
    }
    for r_ty in [
        RirType::Sexp,
        RirType::SeqBox,
        RirType::EnvRef,
        RirType::PromiseRef,
        RirType::ClosureRef,
        RirType::Index,
        RirType::I1,
        RirType::I32,
        RirType::F64,
    ] {
        let _ = MlirType::from_rir_type(&r_ty);
    }
    Ok(())
}
