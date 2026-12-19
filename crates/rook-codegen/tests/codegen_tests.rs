// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 12.5 `.mlir` / `.ll` `FileCheck` suites and 100% branch-coverage tests for `rook-codegen`.
#![allow(clippy::too_many_lines, clippy::similar_names)]

use rook_codegen::{
    AotCompiler, ClangToolDriver, CodegenContext, ElementalKernelOp, HostArch, HostOs, JitEngine,
    JitExecOutcome, LinkerStripPolicy, LlvmToolDriver, MlirBlock, MlirDialect, MlirElemTy,
    MlirFunc, MlirInst, MlirModule, MlirOp, MlirType, MlirVal, OptLevel, RuntimeSymbol,
    TargetConfig, build_self_contained_driver_ll, codegen_err, extract_link_dir_from_ir,
    extract_triple_from_ir, locate_driver_shared_lib_dir, lower_rir_to_mlir, print_mlir,
    resolve_clang_toolchain, run_mlir_passes, sanitize_ident, translate_mlir_to_llvm_ir,
    verify_balanced_refcounts,
};
use rook_core::{
    BlockId, FileId, FuncId, InstId, RComplex, RDouble, RInteger, RLogical, RRaw, RegionId,
    Unresolved, Unverified,
};
use rook_error::{RookResult, ensure};
use rook_hlrir::{
    HlArithOp, HlCallee, HlMathOp, HlReduceKind, HlScalar, HlSubsetKind, HlUnaryOp,
    lower_sema_module, optimize_hlrir,
};
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_parser::parse_source;
use rook_rir::{
    RirBlock, RirBlockParam, RirBoxMeta, RirElemTy, RirFunc, RirInst, RirModule, RirOp, RirRank,
    RirRegion, RirType, ValId, bufferize_hlrir, optimize_rir, parse_rir, verify_rir,
};
use rook_rt::{
    RefCountWord, RtHeap, Sexp, SexpTag, VecData, VecElemKind, VecFlags, VecHeader, VecId,
};
use rook_sema::{CowState, ScopePurity, analyze_module};
use rook_source::SymbolInterner;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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

        // Also verify real clang -x ir assembly emission on every lit module!
        let asm = aot.emit_assembly(&opt_mlir)?;
        ensure(
            !asm.trim().is_empty(),
            "clang emitted non-empty native assembly",
        )?;
    }
    Ok(())
}

/// Tests `OptLevel`, `MlirDialect`, `TargetConfig`, `CodegenContext`, `MlirType`, and `sanitize_ident`.
///
/// # Returns
/// `Ok(())` when all context, dialect, and target configuration checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn context_dialects_opt_levels_and_types_validate_cleanly() -> RookResult<()> {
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

    for d in MlirDialect::ALL {
        ensure(!d.namespace().is_empty(), "dialect namespace")?;
    }

    let apple = TargetConfig::apple_silicon();
    let x86_mac = TargetConfig::x86_64_macos();
    let x86 = TargetConfig::x86_64_avx2();
    let arm_linux = TargetConfig::aarch64_linux();
    let x86_win = TargetConfig::x86_64_windows_msvc();
    let arm_win = TargetConfig::aarch64_windows_msvc();
    let def_t = TargetConfig::default();
    ensure(
        apple.cpu == "apple-m1"
            && x86_mac.cpu == "x86-64-v3"
            && x86.cpu == "x86-64-v3"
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
            apple.clone(),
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
            x86.clone(),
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

    let mut empty_triple = apple.clone();
    empty_triple.triple = "   ".to_owned();
    ensure(
        CodegenContext::new(empty_triple.clone(), OptLevel::O2).is_err(),
        "empty triple err",
    )?;
    ensure(
        CodegenContext::with_dialects(vec![MlirDialect::Func], empty_triple, OptLevel::O2).is_err(),
        "with_dialects propagates target err",
    )?;

    let mut zero_f64 = apple.clone();
    zero_f64.f64_simd_lanes = 0;
    ensure(
        CodegenContext::new(zero_f64, OptLevel::O2).is_err(),
        "zero f64 lanes err",
    )?;

    let mut zero_i32 = apple;
    zero_i32.i32_simd_lanes = 0;
    ensure(
        CodegenContext::new(zero_i32, OptLevel::O2).is_err(),
        "zero i32 lanes err",
    )?;

    let min_ctx = CodegenContext::with_dialects(vec![MlirDialect::Func], x86, OptLevel::O2)?;
    ensure(
        min_ctx.require_dialect(MlirDialect::Func).is_ok(),
        "Func registered",
    )?;
    ensure(
        min_ctx.require_dialect(MlirDialect::Vector).is_err(),
        "Vector missing",
    )?;
    let _ = CodegenContext::llvm_backend_enabled();
    ensure(
        codegen_err("probe").to_string().contains("probe"),
        "codegen_err",
    )?;

    ensure(sanitize_ident("") == "_", "empty ident")?;
    ensure(
        sanitize_ident("9a+b_c") == "_9a_x2bb_c",
        "digit/symbol ident",
    )?;

    // MlirElemTy & MlirType coverage across all variants
    for (ety, s, refc) in [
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
            ety.to_string() == s && ety.is_refcounted() == refc,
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

/// Compiles R programs end-to-end (`R -> Sema -> HLRIR -> RIR -> MLIR -> LLVM IR`) and exercises
/// every `RirOp`, `MlirOp`, pass tier (`-O0`..`-O3`), and error branch in `mlir.rs` & `llvm_ir.rs`.
///
/// # Returns
/// `Ok(())` when all lowering, optimization, printing, and LLVM IR translation paths pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn end_to_end_rir_to_mlir_passes_and_llvm_ir_cover_all_ops() -> RookResult<()> {
    // 1. Compile rich R source through full frontend + IR pipeline
    let r_src = r"
        f <- function(a, b) {
            x <- a + b * 2.0
            s <- sum(x)
            if (TRUE) x[1L] <- 3.0 else x[1L] <- 4.0
            i <- 1L
            while (i < 3L) { i <- i + 1L }
            s
        }
        f(c(1.0, 2.0), c(3.0, 4.0))
    ";
    let mut interner = SymbolInterner::new();
    let ast = parse_source(FileId::MIN, r_src, &mut interner)?;
    let sema = analyze_module(Unresolved::new(ast), &mut interner)?;
    let hl = optimize_hlrir(lower_sema_module(&sema, &mut interner)?)?;
    let rir = optimize_rir(bufferize_hlrir(&hl, &mut interner)?)?;

    for opt in [OptLevel::O0, OptLevel::O1, OptLevel::O2, OptLevel::O3] {
        let ctx = CodegenContext::new(TargetConfig::host(), opt)?;
        let raw_mlir = lower_rir_to_mlir(&ctx, &rir, &interner)?;
        let opt_mlir = run_mlir_passes(&ctx, &raw_mlir)?;
        let _ = print_mlir(&opt_mlir);
        let ll = translate_mlir_to_llvm_ir(&ctx, &opt_mlir)?;
        ensure(ll.contains("define "), "LLVM IR defines functions")?;
    }

    // 2. Construct comprehensive synthetic Verified<RirModule> exercising every RirOp, HlArithOp,
    // HlMathOp, HlReduceKind, HlScalar, HlUnaryOp, HlCallee, AllocVec elem types, and elemental loops!
    verify_synthetic_rir_all_ops()?;
    verify_mlir_passes_and_error_contracts()
}

/// Builds and lowers a synthetic [`RirModule`] covering all remaining `RirOp` / `MlirOp` / `LlvmTy` variants.
///
/// # Returns
/// `Ok(())` when lowered, optimized, printed, and compiled by `clang -x ir -c`.
///
/// # Errors
/// Returns [`rook_error::RookError`] on failure.
fn verify_synthetic_rir_all_ops() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_f = interner.intern("all_ops")?;
    let sym_s = interner.intern("hello")?;
    let sym_c = interner.intern("c")?;

    let mut m = RirModule::new();
    let push_inst =
        |m: &mut RirModule, res: Option<(ValId, RirType)>, op: RirOp| -> RookResult<InstId> {
            let id =
                InstId::from_zero_index(m.insts.len()).ok_or_else(|| codegen_err("inst id"))?;
            m.insts.push(RirInst {
                id,
                results: res.into_iter().collect(),
                op,
                span: None,
            });
            Ok(id)
        };

    let mut entry_insts = Vec::new();
    let p_vec_f = m.fresh_val();
    let p_vec_i = m.fresh_val();
    let vf_ty = RirType::VecBox(RirBoxMeta::vector_1d(
        RirElemTy::Double,
        CowState::BorrowedReadOnly,
        true,
    ));
    let vi_ty = RirType::VecBox(RirBoxMeta::vector_1d(
        RirElemTy::Int,
        CowState::BorrowedReadOnly,
        true,
    ));

    // Constants across all scalar & unboxed domains (including duplicate constants to trigger CSE!)
    let v_idx1 = m.fresh_val();
    let v_idx1_dup = m.fresh_val();
    let v_i1 = m.fresh_val();
    let v_i32 = m.fresh_val();
    let v_f64 = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((v_idx1, RirType::Index)),
        RirOp::ConstIndex(1),
    )?);
    entry_insts.push(push_inst(
        &mut m,
        Some((v_idx1_dup, RirType::Index)),
        RirOp::ConstIndex(1),
    )?);
    entry_insts.push(push_inst(
        &mut m,
        Some((v_i1, RirType::I1)),
        RirOp::ConstI1(true),
    )?);
    entry_insts.push(push_inst(
        &mut m,
        Some((v_i32, RirType::I32)),
        RirOp::ConstI32(RInteger::ONE),
    )?);
    entry_insts.push(push_inst(
        &mut m,
        Some((v_f64, RirType::F64)),
        RirOp::ConstF64(RDouble::NA),
    )?);

    for sc in [
        HlScalar::Null,
        HlScalar::Logical(RLogical::True),
        HlScalar::Int(RInteger::ONE),
        HlScalar::Double(RDouble::ONE),
        HlScalar::Complex(RComplex::NA),
        HlScalar::Raw(RRaw::new(0x2a)),
        HlScalar::Str(rook_core::InternedStr::Na),
        HlScalar::Str(rook_core::InternedStr::Present(sym_s)),
    ] {
        let vs = m.fresh_val();
        entry_insts.push(push_inst(
            &mut m,
            Some((vs, RirType::Sexp)),
            RirOp::ConstScalar(sc),
        )?);
    }

    // ConstVec & AllocVec across Logical(I32), Raw(I8), Character(I64), Double(F64), plus zero-result AllocVec
    let cv_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((cv_v, vf_ty)),
        RirOp::ConstVec {
            elem_ty: RirElemTy::Double,
            elements: vec![HlScalar::Double(RDouble::ONE)],
        },
    )?);
    for et in [RirElemTy::Double, RirElemTy::Raw, RirElemTy::Character] {
        let av = m.fresh_val();
        let bty = RirType::VecBox(RirBoxMeta::vector_1d(et, CowState::UniqueOwned, true));
        entry_insts.push(push_inst(
            &mut m,
            Some((av, bty)),
            RirOp::AllocVec {
                elem_ty: et,
                len: v_idx1_dup,
                no_na: true,
            },
        )?);
    }

    // VecLen on Sexp (runtime path) and VecBox (memref.dim path)
    let v_sexp0 = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((v_sexp0, RirType::Sexp)),
        RirOp::BoxSexp { input: p_vec_f },
    )?);
    let v_len_s = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((v_len_s, RirType::Index)),
        RirOp::VecLen { input: v_sexp0 },
    )?);

    // UnboxedArith across all ops (float, int, checked_i32), UnboxedUnary, UnboxedMath
    for op in [
        HlArithOp::Add,
        HlArithOp::Sub,
        HlArithOp::Mul,
        HlArithOp::Div,
        HlArithOp::Pow,
        HlArithOp::IntDiv,
        HlArithOp::Modulo,
        HlArithOp::Eq,
        HlArithOp::And,
        HlArithOp::Or,
    ] {
        let rf = m.fresh_val();
        let out_ty_f = if op == HlArithOp::Eq {
            RirType::I1
        } else {
            RirType::F64
        };
        entry_insts.push(push_inst(
            &mut m,
            Some((rf, out_ty_f)),
            RirOp::UnboxedArith {
                op,
                lhs: v_f64,
                rhs: v_f64,
                checked_i32: false,
            },
        )?);
        let ri = m.fresh_val();
        let out_ty_i = if op == HlArithOp::Eq {
            RirType::I1
        } else {
            RirType::I32
        };
        entry_insts.push(push_inst(
            &mut m,
            Some((ri, out_ty_i)),
            RirOp::UnboxedArith {
                op,
                lhs: v_i32,
                rhs: v_i32,
                checked_i32: false,
            },
        )?);
    }
    // cmpf/cmpi with I32 result (exercises zext branch!) + checked_i32=true
    let r_cmpf_z = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((r_cmpf_z, RirType::I32)),
        RirOp::UnboxedArith {
            op: HlArithOp::Lt,
            lhs: v_f64,
            rhs: v_f64,
            checked_i32: false,
        },
    )?);
    let r_cmpi_z = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((r_cmpi_z, RirType::I32)),
        RirOp::UnboxedArith {
            op: HlArithOp::Lt,
            lhs: v_i32,
            rhs: v_i32,
            checked_i32: false,
        },
    )?);
    let r_chk = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((r_chk, RirType::I32)),
        RirOp::UnboxedArith {
            op: HlArithOp::Add,
            lhs: v_i32,
            rhs: v_i32,
            checked_i32: true,
        },
    )?);

    for uop in [HlUnaryOp::Neg, HlUnaryOp::Plus, HlUnaryOp::Not] {
        let uf = m.fresh_val();
        entry_insts.push(push_inst(
            &mut m,
            Some((uf, RirType::F64)),
            RirOp::UnboxedUnary {
                op: uop,
                input: v_f64,
            },
        )?);
        let ui = m.fresh_val();
        entry_insts.push(push_inst(
            &mut m,
            Some((ui, RirType::I32)),
            RirOp::UnboxedUnary {
                op: uop,
                input: v_i32,
            },
        )?);
    }
    for mop in [
        HlMathOp::Sqrt,
        HlMathOp::Log,
        HlMathOp::Exp,
        HlMathOp::Sin,
        HlMathOp::Cos,
        HlMathOp::Abs,
        HlMathOp::Floor,
        HlMathOp::Ceiling,
        HlMathOp::Trunc,
    ] {
        let mf = m.fresh_val();
        entry_insts.push(push_inst(
            &mut m,
            Some((mf, RirType::F64)),
            RirOp::UnboxedMath {
                op: mop,
                input: v_f64,
            },
        )?);
    }

    // Sexp MatMul, SeqBoxCreate, UnboxVec, SlowReduce (all 6 kinds), Transpose, Subset, Subassign,
    // EnvAlloc/Load/Store, PromiseCreate/Force, ClosureCreate, Call (Direct, Builtin, Indirect), DispatchS3
    let mm_s = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((mm_s, RirType::Sexp)),
        RirOp::MatMul {
            lhs: v_sexp0,
            rhs: v_sexp0,
        },
    )?);
    let seq_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((seq_v, RirType::SeqBox)),
        RirOp::SeqBoxCreate {
            start: v_i32,
            end: v_i32,
            step: v_i32,
        },
    )?);
    let unb_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((unb_v, vf_ty)),
        RirOp::UnboxVec {
            elem_ty: RirElemTy::Double,
            input: v_sexp0,
        },
    )?);
    for rk in [
        HlReduceKind::Sum,
        HlReduceKind::Prod,
        HlReduceKind::Min,
        HlReduceKind::Max,
        HlReduceKind::Any,
        HlReduceKind::All,
    ] {
        let rv = m.fresh_val();
        entry_insts.push(push_inst(
            &mut m,
            Some((rv, RirType::Sexp)),
            RirOp::SlowReduce {
                kind: rk,
                input: v_sexp0,
                na_rm: true,
            },
        )?);
    }
    let tr_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((tr_v, vf_ty)),
        RirOp::Transpose { input: p_vec_f },
    )?);
    let sub_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((sub_v, RirType::Sexp)),
        RirOp::Subset {
            kind: HlSubsetKind::Single,
            base: v_sexp0,
            indices: vec![v_idx1],
        },
    )?);
    let suba_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((suba_v, RirType::Sexp)),
        RirOp::Subassign {
            kind: HlSubsetKind::Single,
            base: v_sexp0,
            indices: vec![v_idx1],
            value: v_sexp0,
        },
    )?);
    let env_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((env_v, RirType::EnvRef)),
        RirOp::EnvAlloc,
    )?);
    let env_ld = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((env_ld, RirType::Sexp)),
        RirOp::EnvLoad {
            env: env_v,
            sym: sym_s,
        },
    )?);
    entry_insts.push(push_inst(
        &mut m,
        None,
        RirOp::EnvStore {
            env: env_v,
            sym: sym_s,
            value: v_sexp0,
            is_super: true,
        },
    )?);

    // PromiseCreate region
    let prom_y = push_inst(
        &mut m,
        None,
        RirOp::Yield {
            values: vec![v_sexp0],
        },
    )?;
    let prom_bb = BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("bb"))?;
    m.blocks.push(RirBlock {
        id: prom_bb,
        params: vec![],
        insts: vec![prom_y],
    });
    let prom_reg = RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("reg"))?;
    m.regions.push(RirRegion {
        id: prom_reg,
        blocks: vec![prom_bb],
    });
    let prom_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((prom_v, RirType::PromiseRef)),
        RirOp::PromiseCreate {
            expr_hint: Some(sym_s),
            body: prom_reg,
        },
    )?);
    let forced_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((forced_v, RirType::Sexp)),
        RirOp::PromiseForce { promise: prom_v },
    )?);

    let clos_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((clos_v, RirType::ClosureRef)),
        RirOp::ClosureCreate {
            func: FuncId::MIN,
            captures: vec![v_sexp0],
        },
    )?);
    for callee in [
        HlCallee::Direct(FuncId::MIN),
        HlCallee::Builtin(sym_c),
        HlCallee::Indirect(clos_v),
    ] {
        let cv = m.fresh_val();
        entry_insts.push(push_inst(
            &mut m,
            Some((cv, RirType::Sexp)),
            RirOp::Call {
                callee,
                args: vec![v_sexp0],
            },
        )?);
    }
    let cv_ret_mismatch = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((cv_ret_mismatch, RirType::F64)),
        RirOp::Call {
            callee: HlCallee::Direct(FuncId::MIN),
            args: vec![p_vec_f, p_vec_i],
        },
    )?);
    let cv_tail_self = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((cv_tail_self, RirType::Sexp)),
        RirOp::Call {
            callee: HlCallee::Direct(FuncId::MIN),
            args: vec![p_vec_f, p_vec_i],
        },
    )?);
    let s3_v = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((s3_v, RirType::Sexp)),
        RirOp::DispatchS3 {
            generic: sym_c,
            args: vec![v_sexp0],
        },
    )?);

    // Non-elemental ScfFor (contains 2 iter_args, internal constant for LICM + retain/release!) and ScfWhile
    let for_iv = m.fresh_val();
    let for_acc = m.fresh_val();
    let for_acc2 = m.fresh_val();
    let for_c = m.fresh_val();
    let fc_i = push_inst(&mut m, Some((for_c, RirType::Index)), RirOp::ConstIndex(2))?;
    let fr_ret = push_inst(&mut m, None, RirOp::Retain { value: v_sexp0 })?;
    let fr_rel = push_inst(&mut m, None, RirOp::Release { value: v_sexp0 })?;
    let fy_i = push_inst(
        &mut m,
        None,
        RirOp::Yield {
            values: vec![for_acc, for_acc2],
        },
    )?;
    let for_bb = BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("for bb"))?;
    m.blocks.push(RirBlock {
        id: for_bb,
        params: vec![
            RirBlockParam {
                val: for_iv,
                ty: RirType::Index,
            },
            RirBlockParam {
                val: for_acc,
                ty: RirType::Sexp,
            },
            RirBlockParam {
                val: for_acc2,
                ty: RirType::Sexp,
            },
        ],
        insts: vec![fc_i, fr_ret, fr_rel, fy_i],
    });
    let for_reg =
        RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("for reg"))?;
    m.regions.push(RirRegion {
        id: for_reg,
        blocks: vec![for_bb],
    });
    let for_out = m.fresh_val();
    let for_out2 = m.fresh_val();
    let for_iid = InstId::from_zero_index(m.insts.len()).ok_or_else(|| codegen_err("for iid"))?;
    m.insts.push(RirInst {
        id: for_iid,
        results: vec![(for_out, RirType::Sexp), (for_out2, RirType::Sexp)],
        op: RirOp::ScfFor {
            lower: v_idx1,
            upper: v_idx1_dup,
            iter_args: vec![v_sexp0, v_sexp0],
            body: for_reg,
        },
        span: None,
    });
    entry_insts.push(for_iid);

    // ScfWhile with iter_args
    let w_p = m.fresh_val();
    let wc_i = push_inst(
        &mut m,
        None,
        RirOp::Condition {
            cond: v_i1,
            args: vec![w_p],
        },
    )?;
    let wc_bb = BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("wc bb"))?;
    m.blocks.push(RirBlock {
        id: wc_bb,
        params: vec![RirBlockParam {
            val: w_p,
            ty: RirType::Sexp,
        }],
        insts: vec![wc_i],
    });
    let wc_reg = RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("wc reg"))?;
    m.regions.push(RirRegion {
        id: wc_reg,
        blocks: vec![wc_bb],
    });

    let wb_p = m.fresh_val();
    let w_f_val = m.fresh_val();
    let w_f = push_inst(&mut m, Some((w_f_val, RirType::I1)), RirOp::ConstI1(false))?;
    let wb_y = push_inst(&mut m, None, RirOp::Yield { values: vec![wb_p] })?;
    let wb_bb = BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("wb bb"))?;
    m.blocks.push(RirBlock {
        id: wb_bb,
        params: vec![RirBlockParam {
            val: wb_p,
            ty: RirType::Sexp,
        }],
        insts: vec![w_f, wb_y],
    });
    let wb_reg = RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("wb reg"))?;
    m.regions.push(RirRegion {
        id: wb_reg,
        blocks: vec![wb_bb],
    });
    let w_out = m.fresh_val();
    entry_insts.push(push_inst(
        &mut m,
        Some((w_out, RirType::Sexp)),
        RirOp::ScfWhile {
            init_args: vec![for_out],
            cond_region: wc_reg,
            body_region: wb_reg,
        },
    )?);

    // Return
    entry_insts.push(push_inst(&mut m, None, RirOp::Return { value: w_out })?);
    let entry_bb =
        BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("entry bb"))?;
    m.blocks.push(RirBlock {
        id: entry_bb,
        params: vec![
            RirBlockParam {
                val: p_vec_f,
                ty: vf_ty,
            },
            RirBlockParam {
                val: p_vec_i,
                ty: vi_ty,
            },
        ],
        insts: entry_insts,
    });
    let entry_reg =
        RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("entry reg"))?;
    m.regions.push(RirRegion {
        id: entry_reg,
        blocks: vec![entry_bb],
    });
    m.funcs.push(RirFunc {
        id: FuncId::MIN,
        name: sym_f,
        return_type: RirType::Sexp,
        purity: ScopePurity::ClosedWellBehaved,
        body: entry_reg,
    });

    let verified = verify_rir(Unverified::new(m))?;
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let raw_mlir = lower_rir_to_mlir(&ctx, &verified, &interner)?;
    let _ = print_mlir(&raw_mlir);
    let opt_mlir = run_mlir_passes(&ctx, &raw_mlir)?;
    let _ = print_mlir(&opt_mlir);
    let ll = translate_mlir_to_llvm_ir(&ctx, &opt_mlir)?;
    let clang = ClangToolDriver::default();
    let _ = clang.ir_to_assembly(&ll, OptLevel::O1)?;
    Ok(())
}

/// Exercises MLIR pass edge cases, remaining SIMD `ElementalKernelOp` variants (`Sub`, `Mul`, `Div`, `Sqrt`),
/// `LinalgGeneric1D` at `-O1` (unvectorized), unbalanced refcount rejection, and malformed IR error contracts.
///
/// # Returns
/// `Ok(())` when all pass & error contracts hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_mlir_passes_and_error_contracts() -> RookResult<()> {
    let ctx_o1 = CodegenContext::new(TargetConfig::host(), OptLevel::O1)?;
    let ctx_o2 = CodegenContext::new(TargetConfig::host(), OptLevel::O2)?;

    // Build an MlirModule directly exercising every ElementalKernelOp (Sub, Mul, Div, Sqrt) in
    // both f64 and i32 SIMD, LinalgGeneric1D (I8 skipped by vectorizer + O1 scalar), ScfIf inside
    // fuse/licm/vectorize, MemRefLoad/Store, non-i1 ScfIf/ScfCondition, and mismatched Return!
    let mut insts = vec![
        MlirInst {
            result: Some((MlirVal(3), MlirType::Index)),
            op: MlirOp::ArithConstant {
                literal: "4".to_owned(),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(4), MlirType::MemRef1D(MlirElemTy::I1))),
            op: MlirOp::MemRefAlloc {
                len: MlirVal(3),
                elem: MlirElemTy::I1,
                no_na: true,
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(5), MlirType::MemRef1D(MlirElemTy::I8))),
            op: MlirOp::LinalgGeneric1D {
                kernel: ElementalKernelOp::Add,
                elem: MlirElemTy::I8,
                inputs: vec![MlirVal(1), MlirVal(1)],
                output: MlirVal(1),
                tile_size: Some(32),
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(6), MlirType::F64)),
            op: MlirOp::MemRefLoad {
                buffer: MlirVal(1),
                index: MlirVal(3),
            },
            loc: None,
        },
        MlirInst {
            result: None,
            op: MlirOp::MemRefStore {
                value: MlirVal(6),
                buffer: MlirVal(1),
                index: MlirVal(3),
            },
            loc: None,
        },
    ];
    let mut next_v = 7_u32;
    for k in [
        ElementalKernelOp::Sub,
        ElementalKernelOp::Mul,
        ElementalKernelOp::Div,
        ElementalKernelOp::Sqrt,
    ] {
        let vf = MlirVal(next_v);
        next_v = next_v.saturating_add(1);
        insts.push(MlirInst {
            result: Some((vf, MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::LinalgGeneric1D {
                kernel: k,
                elem: MlirElemTy::F64,
                inputs: vec![MlirVal(1), MlirVal(1)],
                output: MlirVal(1),
                tile_size: None,
            },
            loc: None,
        });
        if matches!(k, ElementalKernelOp::Sub | ElementalKernelOp::Mul) {
            let vi = MlirVal(next_v);
            next_v = next_v.saturating_add(1);
            insts.push(MlirInst {
                result: Some((vi, MlirType::MemRef1D(MlirElemTy::I32))),
                op: MlirOp::LinalgGeneric1D {
                    kernel: k,
                    elem: MlirElemTy::I32,
                    inputs: vec![MlirVal(2), MlirVal(2)],
                    output: MlirVal(2),
                    tile_size: None,
                },
                loc: None,
            });
        }
    }
    // Nested ScfIf with ptr condition + early FuncReturn in then_body + ScfFor inside else_body
    let nested_if = MlirInst {
        result: Some((MlirVal(next_v), MlirType::MemRef1D(MlirElemTy::F64))),
        op: MlirOp::ScfIf {
            cond: MlirVal(1),
            then_body: MlirBlock {
                insts: vec![MlirInst {
                    result: None,
                    op: MlirOp::FuncReturn { value: MlirVal(3) }, // mismatched return type fallback,
                    loc: None,
                }],
            },
            else_body: MlirBlock {
                insts: vec![
                    MlirInst {
                        result: Some((MlirVal(90), MlirType::MemRef1D(MlirElemTy::F64))),
                        op: MlirOp::ScfFor {
                            iv: MlirVal(91),
                            lower: MlirVal(3),
                            upper: MlirVal(3),
                            iter_args: vec![(
                                MlirVal(92),
                                MlirVal(1),
                                MlirType::MemRef1D(MlirElemTy::F64),
                            )],
                            body: MlirBlock {
                                insts: vec![MlirInst {
                                    result: None,
                                    op: MlirOp::FuncReturn { value: MlirVal(1) },
                                    loc: None,
                                }],
                            },
                        },
                        loc: None,
                    },
                    MlirInst {
                        result: Some((MlirVal(93), MlirType::MemRef1D(MlirElemTy::F64))),
                        op: MlirOp::ScfWhile {
                            init_args: vec![(
                                MlirVal(94),
                                MlirVal(1),
                                MlirType::MemRef1D(MlirElemTy::F64),
                            )],
                            cond_block: MlirBlock {
                                insts: vec![MlirInst {
                                    result: None,
                                    op: MlirOp::ScfCondition {
                                        cond: MlirVal(3), // non-I1 condition fallback
                                        args: vec![MlirVal(94)],
                                    },
                                    loc: None,
                                }],
                            },
                            body_block: MlirBlock {
                                insts: vec![MlirInst {
                                    result: None,
                                    op: MlirOp::FuncReturn { value: MlirVal(1) },
                                    loc: None,
                                }],
                            },
                        },
                        loc: None,
                    },
                    MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(1)],
                        },
                        loc: None,
                    },
                ],
            },
        },
        loc: None,
    };
    insts.push(nested_if);
    // Intentionally omit trailing FuncReturn so emit_llvm_func exercises `!terminated` fallback!

    let m_direct = MlirModule {
        target_triple: ctx_o2.target.triple.clone(),
        funcs: vec![MlirFunc {
            sym_name: "direct_cov".to_owned(),
            params: vec![
                (MlirVal(1), MlirType::MemRef1D(MlirElemTy::F64)),
                (MlirVal(2), MlirType::MemRef1D(MlirElemTy::I32)),
            ],
            ret_ty: MlirType::MemRef1D(MlirElemTy::F64),
            body: MlirBlock { insts },
            next_val: 100,
        }],
    };
    let o1_m = run_mlir_passes(&ctx_o1, &m_direct)?;
    let _ = print_mlir(&o1_m);
    let ll_o1 = translate_mlir_to_llvm_ir(&ctx_o1, &o1_m)?;
    let o2_m = run_mlir_passes(&ctx_o2, &m_direct)?;
    let _ = print_mlir(&o2_m);
    let ll_o2 = translate_mlir_to_llvm_ir(&ctx_o2, &o2_m)?;

    let clang = ClangToolDriver::default();
    let _ = clang.ir_to_assembly(&ll_o1, OptLevel::O0)?;
    let _ = clang.ir_to_assembly(&ll_o2, OptLevel::O2)?;

    // Also test sqrt elemental recognition in recognize_elemental_for_loop + mismatched store/buffer rejection
    let sqrt_rir_src = r#"
    rir.module {
      rir.func #fn1 "sqrt_elem" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
      ^bb1(%v1 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<raw, rank(1), unique, no_na=true, obj=false, attrs=false>):
        %v3 : !rir.index = rir.vec_len %v1
        %v4 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec f64 len=%v3 no_na=true
        %v5 : !rir.index = rir.const_index 1
        %v10 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v5 to %v3 iter_args(%v4) {
        ^bb2(%v6 : !rir.index, %v7 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v8 : !rir.f64 = rir.vec_load_unboxed %v1[%v6]
          %v9 : !rir.f64 = rir.unboxed_math sqrt %v8
          rir.vec_store_unboxed %v7[%v6] <- %v9
          rir.yield (%v7)
        }
        %v11 : !rir.vec_box<raw, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v5 to %v3 iter_args(%v2) {
        ^bb3(%v12 : !rir.index, %v13 : !rir.vec_box<raw, rank(1), unique, no_na=true, obj=false, attrs=false>):
          rir.yield (%v13)
        }
        %v14 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v5 to %v3 iter_args(%v10) {
        ^bb4(%v15 : !rir.index, %v16 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v17 : !rir.f64 = rir.vec_load_unboxed %v1[%v15]
          %v18 : !rir.f64 = rir.unboxed_arith pow %v17, %v17 checked_i32=false
          rir.vec_store_unboxed %v16[%v15] <- %v18
          rir.yield (%v16)
        }
        %v19 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v5 to %v3 iter_args(%v14) {
        ^bb5(%v20 : !rir.index, %v21 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v22 : !rir.f64 = rir.vec_load_unboxed %v1[%v20]
          rir.vec_store_unboxed %v21[%v20] <- %v22
          rir.yield (%v21)
        }
        rir.return %v19
      }
    }
    "#;
    let mut sq_int = SymbolInterner::new();
    let sq_rir = verify_rir(parse_rir(sqrt_rir_src, &mut sq_int)?)?;
    let sq_mlir = run_mlir_passes(&ctx_o2, &lower_rir_to_mlir(&ctx_o2, &sq_rir, &sq_int)?)?;
    ensure(
        print_mlir(&sq_mlir).contains("math.sqrt : vector<4xf64>"),
        "SIMD sqrt",
    )?;

    // Also lower tests/lit/rir/01_versioned_fast_slow_elemental.rir to exercise RirOp::ScfIf & RirOp::SlowElemental!
    let rir_lit_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/lit/rir/01_versioned_fast_slow_elemental.rir");
    let rir_lit_txt = fs::read_to_string(&rir_lit_path)
        .map_err(|e| rook_error::RookError::io_with_path(&rir_lit_path, e))?;
    let rir_lit_body = rir_lit_txt
        .get(rir_lit_txt.find("rir.module").unwrap_or(0)..)
        .unwrap_or_default();
    let mut rir_lit_int = SymbolInterner::new();
    let rir_lit_ver = verify_rir(parse_rir(rir_lit_body, &mut rir_lit_int)?)?;
    let _ = run_mlir_passes(
        &ctx_o2,
        &lower_rir_to_mlir(&ctx_o2, &rir_lit_ver, &rir_lit_int)?,
    )?;

    // Exercise recognize_elemental_for_loop negative cases + fuse_linalg_elementwise arity/None branches + store_opt None!
    let neg_loops_rir = r#"
    rir.module {
      rir.func #fn1 "neg_loops" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {
      ^bb1(%v1 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>, %v3 : !rir.f64):
        %v4 : !rir.index = rir.const_index 1
        %v10 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v2) {
        ^bb2(%v5 : !rir.index, %v6 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v7 : !rir.f64 = rir.vec_load_unboxed %v1[%v4]
          rir.yield (%v6)
        }
        %v11 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v10) {
        ^bb3(%v12 : !rir.index, %v13 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v14 : !rir.f64 = rir.vec_load_unboxed %v13[%v12]
          rir.yield (%v13)
        }
        %v15 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v11) {
        ^bb4(%v16 : !rir.index, %v17 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v18 : !rir.f64 = rir.unboxed_arith add %v3, %v3 checked_i32=false
          rir.yield (%v17)
        }
        %v19 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v15) {
        ^bb5(%v20 : !rir.index, %v21 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v22 : !rir.f64 = rir.vec_load_unboxed %v1[%v20]
          %v23 : !rir.f64 = rir.unboxed_arith add %v22, %v3 checked_i32=false
          rir.yield (%v21)
        }
        %v24 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v19) {
        ^bb6(%v25 : !rir.index, %v26 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v27 : !rir.f64 = rir.unboxed_math sqrt %v3
          rir.yield (%v26)
        }
        %v28 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v24) {
        ^bb7(%v29 : !rir.index, %v30 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          rir.vec_store_unboxed %v30[%v4] <- %v3
          rir.yield (%v30)
        }
        %v31 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v28) {
        ^bb8(%v32 : !rir.index, %v33 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          rir.vec_store_unboxed %v2[%v32] <- %v3
          rir.yield (%v33)
        }
        %v34 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v31) {
        ^bb9(%v35 : !rir.index, %v36 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          rir.yield (%v2)
        }
        %v40 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v34) {
        ^bb10(%v41 : !rir.index, %v42 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v43 : !rir.f64 = rir.vec_load_unboxed %v1[%v41]
          %v44 : !rir.f64 = rir.unboxed_arith sub %v43, %v43 checked_i32=false
          rir.vec_store_unboxed %v42[%v41] <- %v44
          rir.yield (%v42)
        }
        %v45 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v40) {
        ^bb11(%v46 : !rir.index, %v47 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v48 : !rir.f64 = rir.vec_load_unboxed %v1[%v46]
          %v49 : !rir.f64 = rir.unboxed_arith div %v48, %v48 checked_i32=false
          rir.vec_store_unboxed %v47[%v46] <- %v49
          rir.yield (%v47)
        }
        %v50 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v45) {
        ^bb12(%v51 : !rir.index, %v52 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
          %v53 : !rir.index = rir.const_index 9
          rir.yield (%v52)
        }
        rir.return %v50
      }
    }
    "#;
    let mut nl_int = SymbolInterner::new();
    let nl_ver = verify_rir(parse_rir(neg_loops_rir, &mut nl_int)?)?;
    let mut nl_mlir = lower_rir_to_mlir(&ctx_o2, &nl_ver, &nl_int)?;
    if let Some(f0) = nl_mlir.funcs.first_mut() {
        // Zero-result ArithConstant (covers store_opt None) + 1-arg Mul/Add LinalgGeneric1D (covers fuse slice false branches)
        f0.body.insts.insert(
            0,
            MlirInst {
                result: None,
                op: MlirOp::ArithConstant {
                    literal: "0".to_owned(),
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            1,
            MlirInst {
                result: None,
                op: MlirOp::LinalgGeneric1D {
                    kernel: ElementalKernelOp::Mul,
                    elem: MlirElemTy::F64,
                    inputs: vec![MlirVal(1), MlirVal(1)],
                    output: MlirVal(2),
                    tile_size: None,
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            2,
            MlirInst {
                result: Some((MlirVal(201), MlirType::MemRef1D(MlirElemTy::F64))),
                op: MlirOp::LinalgGeneric1D {
                    kernel: ElementalKernelOp::Mul,
                    elem: MlirElemTy::F64,
                    inputs: vec![MlirVal(1)],
                    output: MlirVal(2),
                    tile_size: None,
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            3,
            MlirInst {
                result: Some((MlirVal(202), MlirType::MemRef1D(MlirElemTy::F64))),
                op: MlirOp::LinalgGeneric1D {
                    kernel: ElementalKernelOp::Add,
                    elem: MlirElemTy::F64,
                    inputs: vec![MlirVal(1)],
                    output: MlirVal(2),
                    tile_size: None,
                },
                loc: None,
            },
        );
    }
    let nl_opt = run_mlir_passes(&ctx_o2, &nl_mlir)?;
    let _ = translate_mlir_to_llvm_ir(&ctx_o2, &nl_opt)?;

    // Leaky module rejected by run_mlir_passes
    let mut leaky_mod = m_direct.clone();
    if let Some(f0) = leaky_mod.funcs.first_mut() {
        f0.body.insts.insert(
            0,
            MlirInst {
                result: None,
                op: MlirOp::Retain { value: MlirVal(1) },
                loc: None,
            },
        );
    }
    ensure(
        run_mlir_passes(&ctx_o2, &leaky_mod).is_err(),
        "run_mlir_passes rejects leak",
    )?;
    let leaky = MlirBlock {
        insts: vec![MlirInst {
            result: None,
            op: MlirOp::Retain { value: MlirVal(1) },
            loc: None,
        }],
    };
    ensure(
        verify_balanced_refcounts(&leaky).is_err(),
        "leaky retain rejected",
    )?;
    for nested_op in [
        MlirOp::ScfIf {
            cond: MlirVal(1),
            then_body: leaky.clone(),
            else_body: MlirBlock::default(),
        },
        MlirOp::ScfIf {
            cond: MlirVal(1),
            then_body: MlirBlock::default(),
            else_body: leaky.clone(),
        },
        MlirOp::ScfFor {
            iv: MlirVal(2),
            lower: MlirVal(3),
            upper: MlirVal(3),
            iter_args: vec![],
            body: leaky.clone(),
        },
        MlirOp::ScfWhile {
            init_args: vec![],
            cond_block: leaky.clone(),
            body_block: MlirBlock::default(),
        },
        MlirOp::ScfWhile {
            init_args: vec![],
            cond_block: MlirBlock::default(),
            body_block: leaky,
        },
    ] {
        let blk = MlirBlock {
            insts: vec![MlirInst {
                result: None,
                op: nested_op,
                loc: None,
            }],
        };
        ensure(
            verify_balanced_refcounts(&blk).is_err(),
            "nested leaky rejected",
        )?;
    }

    // Multi-block CFG Br + Logical AllocVec + I1 ScfIf + else-early-return + zero-result ScfFor/While + Ptr const
    let cfg_rir_src = r#"
    rir.module {
      rir.func #fn1 "cfg_br" -> !rir.sexp purity=closed_well_behaved {
      ^bb1(%v1 : !rir.sexp):
        %v2 : !rir.index = rir.const_index 1
        %v3 : !rir.vec_box<logical, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.alloc_vec logical len=%v2 no_na=true
        rir.br ^bb2(%v1)
      ^bb2(%v4 : !rir.sexp):
        rir.return %v4
      }
    }
    "#;
    let mut cfg_int = SymbolInterner::new();
    let cfg_rir = verify_rir(parse_rir(cfg_rir_src, &mut cfg_int)?)?;
    let mut cfg_mlir = lower_rir_to_mlir(&ctx_o2, &cfg_rir, &cfg_int)?;
    if let Some(f0) = cfg_mlir.funcs.first_mut() {
        f0.body.insts.insert(
            0,
            MlirInst {
                result: Some((MlirVal(70), MlirType::I1)),
                op: MlirOp::ArithConstant {
                    literal: "true".to_owned(),
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            1,
            MlirInst {
                result: Some((MlirVal(71), MlirType::SexpStruct)),
                op: MlirOp::ArithConstant {
                    literal: "null".to_owned(),
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            2,
            MlirInst {
                result: None,
                op: MlirOp::ScfIf {
                    cond: MlirVal(70),
                    then_body: MlirBlock::default(),
                    else_body: MlirBlock {
                        insts: vec![MlirInst {
                            result: None,
                            op: MlirOp::FuncReturn { value: MlirVal(71) },
                            loc: None,
                        }],
                    },
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            3,
            MlirInst {
                result: None,
                op: MlirOp::ScfFor {
                    iv: MlirVal(72),
                    lower: MlirVal(1),
                    upper: MlirVal(2),
                    iter_args: vec![],
                    body: MlirBlock::default(),
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            4,
            MlirInst {
                result: None,
                op: MlirOp::ScfWhile {
                    init_args: vec![],
                    cond_block: MlirBlock::default(),
                    body_block: MlirBlock::default(),
                },
                loc: None,
            },
        );
    }
    let _ = translate_mlir_to_llvm_ir(&ctx_o2, &cfg_mlir)?;

    // Missing dialect errors in lower_rir_to_mlir & run_mlir_passes + empty LLVM IR module error
    let no_linalg = CodegenContext::with_dialects(
        vec![
            MlirDialect::Func,
            MlirDialect::Arith,
            MlirDialect::Math,
            MlirDialect::Scf,
            MlirDialect::MemRef,
        ],
        TargetConfig::host(),
        OptLevel::O2,
    )?;
    ensure(
        lower_rir_to_mlir(&no_linalg, &sq_rir, &sq_int).is_err(),
        "missing linalg err",
    )?;
    let no_vec = CodegenContext::with_dialects(
        vec![MlirDialect::Func, MlirDialect::Llvm],
        TargetConfig::host(),
        OptLevel::O2,
    )?;
    ensure(
        run_mlir_passes(&no_vec, &m_direct).is_err(),
        "missing vector err",
    )?;
    let no_llvm = CodegenContext::with_dialects(
        vec![MlirDialect::Func, MlirDialect::Vector],
        TargetConfig::host(),
        OptLevel::O1,
    )?;
    ensure(
        run_mlir_passes(&no_llvm, &m_direct).is_err(),
        "missing llvm err",
    )?;
    ensure(
        translate_mlir_to_llvm_ir(
            &ctx_o2,
            &MlirModule {
                target_triple: "arm64-apple-macosx14.0.0".to_owned(),
                funcs: vec![],
            },
        )
        .is_err(),
        "empty MlirModule rejected",
    )?;
    Ok(())
}

/// Tests `AotCompiler` `.o` object emission, standalone executable linking & execution, and `ClangToolDriver` error paths.
///
/// # Returns
/// `Ok(())` when native `.o` and executable builds run cleanly and error paths fail gracefully.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn aot_object_and_standalone_executable_compile_and_run() -> RookResult<()> {
    let rir_src = r#"
    rir.module {
      rir.func #fn1 "aot_probe" -> !rir.sexp purity=closed_well_behaved {
      ^bb1(%v1 : !rir.sexp, %v7 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):
        %v2 : !rir.i1 = rir.fast_guard (%v1) unshadowed=true
        %v3 : !rir.index = rir.vec_len %v1
        %v4 : !rir.i32 = rir.const_i32 7
        %v5 : !rir.i32 = rir.unboxed_arith add %v4, %v4 checked_i32=true
        %v6 : !rir.f64 = rir.const_f64 1.5
        rir.set_no_na %v7, true
        rir.return %v1
      }
    }
    "#;
    let mut interner = SymbolInterner::new();
    let rir = verify_rir(parse_rir(rir_src, &mut interner)?)?;
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O2)?;
    let mlir = run_mlir_passes(&ctx, &lower_rir_to_mlir(&ctx, &rir, &interner)?)?;

    // Inject double-returning & ptr-returning external calls so generate_c_runtime_stub covers all return types
    let mut mlir_ext = mlir;
    if let Some(f0) = mlir_ext.funcs.first_mut() {
        f0.body.insts.insert(
            0,
            MlirInst {
                result: Some((MlirVal(88), MlirType::F64)),
                op: MlirOp::RuntimeCall {
                    callee: "rook_rt_dbl_probe".to_owned(),
                    args: vec![],
                },
                loc: None,
            },
        );
        f0.body.insts.insert(
            1,
            MlirInst {
                result: Some((MlirVal(89), MlirType::SexpStruct)),
                op: MlirOp::RuntimeCall {
                    callee: "rook_rt_ptr_probe".to_owned(),
                    args: vec![],
                },
                loc: None,
            },
        );
    }

    let clang = ClangToolDriver::default();
    let aot = AotCompiler::new(&ctx, &clang);
    let tmp_dir = std::env::temp_dir().join(format!("rook_codegen_aot_{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).map_err(|e| rook_error::RookError::io_with_path(&tmp_dir, e))?;

    let obj_path = tmp_dir.join("probe.o");
    aot.emit_object_file(&mlir_ext, &obj_path)?;
    ensure(obj_path.exists(), ".o object file created")?;

    // Exercise LinkerStripPolicy & extract_triple_from_ir across Mach-O, ELF, and PE/Windows triples
    for (triple, expected_pol, strip_o3, libm) in [
        (
            "arm64-apple-macosx14.0.0",
            LinkerStripPolicy::MachODeadStrip,
            &["-Wl,-dead_strip"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-pc-darwin23.0.0",
            LinkerStripPolicy::MachODeadStrip,
            &["-Wl,-dead_strip"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-unknown-linux-gnu",
            LinkerStripPolicy::ElfGcSections,
            &["-Wl,--gc-sections"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-unknown-freebsd14",
            LinkerStripPolicy::ElfGcSections,
            &["-Wl,--gc-sections"][..],
            &["-lm"][..],
        ),
        (
            "x86_64-pc-windows-msvc",
            LinkerStripPolicy::PeOrDefault,
            &[
                "-Xlinker",
                "/OPT:REF",
                "-Xlinker",
                "/OPT:ICF",
                "-Xlinker",
                "/INCREMENTAL:NO",
                "-Xlinker",
                "/BREPRO",
            ][..],
            &[][..],
        ),
    ] {
        let pol = LinkerStripPolicy::for_target_triple(triple);
        ensure(pol == expected_pol, triple)?;
        ensure(pol.dead_strip_flags(OptLevel::O0).is_empty(), "O0 no strip")?;
        ensure(pol.dead_strip_flags(OptLevel::O1).is_empty(), "O1 no strip")?;
        ensure(pol.dead_strip_flags(OptLevel::O2) == strip_o3, "O2 strip")?;
        ensure(pol.dead_strip_flags(OptLevel::O3) == strip_o3, "O3 strip")?;
        ensure(
            pol.section_split_flags(OptLevel::O0).is_empty(),
            "O0 no split",
        )?;
        ensure(
            pol.section_split_flags(OptLevel::O1).is_empty(),
            "O1 no split",
        )?;
        let expect_split = pol != LinkerStripPolicy::MachODeadStrip;
        ensure(
            pol.section_split_flags(OptLevel::O2).is_empty() != expect_split
                && pol.section_split_flags(OptLevel::O3).is_empty() != expect_split,
            "O2/O3 section_split_flags",
        )?;
        ensure(pol.libm_flags() == libm, "libm flags")?;
    }
    ensure(
        extract_triple_from_ir("; hdr\ntarget triple = \"x86_64-unknown-linux-gnu\"\n")
            == Some("x86_64-unknown-linux-gnu")
            && extract_triple_from_ir("; no triple\ntarget triple = \"unclosed\n").is_none()
            && extract_link_dir_from_ir("; rook-link-dir: /tmp/lib\n") == Some("/tmp/lib")
            && extract_link_dir_from_ir("; plain\n").is_none(),
        "extract_triple_from_ir & extract_link_dir_from_ir branches",
    )?;

    // Exercise resolve_clang_toolchain, locate_driver_shared_lib_dir, and build_self_contained_driver_ll
    let fake_clang_file = tmp_dir.join("fake_clang_bin");
    fs::write(&fake_clang_file, b"stub")?;
    let missing_p = tmp_dir.join("missing_entry");
    let (res_fb, args_fb) = resolve_clang_toolchain(
        Path::new("clang"),
        &[(&missing_p, &tmp_dir), (&fake_clang_file, &missing_p)],
    );
    ensure(
        res_fb == Path::new("clang") && args_fb.is_empty(),
        "fallback",
    )?;
    let (res_ok, args_ok) =
        resolve_clang_toolchain(Path::new("clang"), &[(&fake_clang_file, &tmp_dir)]);
    ensure(
        res_ok == fake_clang_file && args_ok.len() == 2,
        "resolved direct clang + -isysroot",
    )?;

    ensure(
        locate_driver_shared_lib_dir(None, LinkerStripPolicy::MachODeadStrip).is_none()
            && locate_driver_shared_lib_dir(Some(Path::new("")), LinkerStripPolicy::MachODeadStrip)
                .is_none()
            && locate_driver_shared_lib_dir(
                Some(Path::new("rel_rook")),
                LinkerStripPolicy::MachODeadStrip,
            )
            .is_none()
            && locate_driver_shared_lib_dir(Some(&fake_clang_file), LinkerStripPolicy::PeOrDefault)
                .is_none()
            && locate_driver_shared_lib_dir(
                Some(&fake_clang_file),
                LinkerStripPolicy::MachODeadStrip,
            )
            .is_none(),
        "locate_driver_shared_lib_dir negative cases",
    )?;
    fs::write(tmp_dir.join("librook_driver.dylib"), b"macho")?;
    fs::write(tmp_dir.join("librook_driver.so"), b"elf")?;
    fs::write(tmp_dir.join("rook_driver.dll"), b"pe")?;
    ensure(
        locate_driver_shared_lib_dir(Some(&fake_clang_file), LinkerStripPolicy::MachODeadStrip)
            == Some(tmp_dir.clone())
            && locate_driver_shared_lib_dir(
                Some(&fake_clang_file),
                LinkerStripPolicy::ElfGcSections,
            ) == Some(tmp_dir.clone())
            && locate_driver_shared_lib_dir(Some(&fake_clang_file), LinkerStripPolicy::PeOrDefault)
                == Some(tmp_dir.clone()),
        "locate_driver_shared_lib_dir Mach-O, ELF, & PE hits",
    )?;
    let macho_ctx = CodegenContext::new(TargetConfig::apple_silicon(), OptLevel::O2)?;
    let pe_ctx = CodegenContext::new(TargetConfig::x86_64_windows_msvc(), OptLevel::O2)?;
    ensure(
        AotCompiler::new(
            &macho_ctx,
            &ClangToolDriver::with_binary_and_temp(
                PathBuf::from("/nonexistent/rook_clang_fused"),
                std::env::temp_dir(),
            ),
        )
        .emit_standalone_executable(
            &mlir_ext,
            &tmp_dir.join("fused_probe_bin"),
            b"bundle",
            Some(&fake_clang_file),
        )
        .is_err()
            && AotCompiler::new(
                &pe_ctx,
                &ClangToolDriver::with_binary_and_temp(
                    PathBuf::from("/nonexistent/rook_clang_pe_fused"),
                    std::env::temp_dir(),
                ),
            )
            .emit_standalone_executable(
                &mlir_ext,
                &tmp_dir.join("fused_pe_probe.exe"),
                b"bundle",
                Some(&fake_clang_file),
            )
            .is_err(),
        "emit_standalone_executable exercises both Unix and PE fused shared-lib IR branches",
    )?;
    let _ = fs::remove_file(tmp_dir.join("librook_driver.dylib"));
    let _ = fs::remove_file(tmp_dir.join("librook_driver.so"));
    let _ = fs::remove_file(tmp_dir.join("rook_driver.dll"));

    let all_decl_ir = concat!(
        "; sample\n",
        "declare void @rt_v(ptr)\n",
        "declare i1 @rt_b(ptr)\n",
        "declare i32 @rt_i32(ptr)\n",
        "declare i64 @rt_i64(ptr)\n",
        "declare double @rt_f64(ptr)\n",
        "declare ptr @rt_ptr(ptr)\n",
        "declare double @llvm.sqrt.f64(double)\n",
        "define ptr @rook_fn_main() {\nentry:\n  ret ptr null\n}\n",
    );
    let fused_text = build_self_contained_driver_ll(all_decl_ir, b"AB", &tmp_dir);
    ensure(
        fused_text.contains("@rook_driver_exec_bundle_c")
            && fused_text.contains("declare double @llvm.sqrt.f64(double)")
            && fused_text.contains("define internal ptr @rook_fn_main()"),
        "build_self_contained_driver_ll rewrites all return types",
    )?;

    // Also exercise explicit `.o` + C-stub `link_executable` AND triple-less `compile_ir_and_link_executable`
    let min_ir = "define internal void @rook_min_probe() {\n  ret void\n}\n";
    let min_c = "int main(void) { return 0; }\n";
    let min_obj = tmp_dir.join("min_probe.o");
    clang.ir_to_object(min_ir, OptLevel::O2, &min_obj)?;
    let bin_linked_obj = tmp_dir.join(format!("probe_obj_lnk{}", std::env::consts::EXE_SUFFIX));
    clang.link_executable(&min_obj, min_c, OptLevel::O2, &bin_linked_obj)?;
    ensure(bin_linked_obj.exists(), "link_executable created binary")?;
    let bin_notriple = tmp_dir.join(format!("probe_notriple{}", std::env::consts::EXE_SUFFIX));
    clang.compile_ir_and_link_executable(min_ir, min_c, OptLevel::O0, &bin_notriple)?;
    ensure(
        bin_notriple.exists(),
        "compile_ir_and_link_executable without target triple succeeded",
    )?;

    // Standalone binary without runtime_driver_bin (both empty and non-empty bundle_bytes)
    let bin_plain = tmp_dir.join(format!("probe_plain{}", std::env::consts::EXE_SUFFIX));
    aot.emit_standalone_executable(&mlir_ext, &bin_plain, b"1 + 1\n", None)?;
    let st_plain = Command::new(&bin_plain)
        .status()
        .map_err(|e| rook_error::RookError::io_with_path(&bin_plain, e))?;
    ensure(st_plain.success(), "standalone native executable exited 0")?;

    // Standalone binary WITH runtime_driver_bin (`bin_plain` exits 0 across Unix and Windows!)
    let bin_drv = tmp_dir.join(format!("probe_drv{}", std::env::consts::EXE_SUFFIX));
    aot.emit_standalone_executable(&mlir_ext, &bin_drv, b"", Some(&bin_plain))?;
    let st_drv = Command::new(&bin_drv)
        .arg("--sample-arg")
        .status()
        .map_err(|e| rook_error::RookError::io_with_path(&bin_drv, e))?;
    ensure(
        st_drv.success(),
        "driver-backed standalone executable exited 0",
    )?;

    // ClangToolDriver & AotCompiler error paths: missing temp dir, missing binary, invalid LLVM IR/C, empty MlirModule
    let bad_tmp_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("clang"),
        PathBuf::from("/nonexistent_dir_rook_aot/sub"),
    );
    ensure(
        bad_tmp_clang
            .ir_to_assembly("invalid", OptLevel::O0)
            .is_err(),
        "bad temp dir err",
    )?;
    let missing_clang = ClangToolDriver::with_binary_and_temp(
        PathBuf::from("/nonexistent/rook_clang_xyz"),
        std::env::temp_dir(),
    );
    ensure(
        missing_clang
            .ir_to_assembly("invalid", OptLevel::O0)
            .is_err(),
        "missing clang asm",
    )?;
    ensure(
        missing_clang
            .ir_to_object("invalid", OptLevel::O0, &obj_path)
            .is_err(),
        "missing clang obj",
    )?;
    ensure(
        missing_clang
            .link_executable(&obj_path, "invalid", OptLevel::O0, &bin_plain)
            .is_err(),
        "missing clang link",
    )?;
    ensure(
        missing_clang
            .compile_ir_and_link_executable(
                "target triple = \"x86_64-pc-windows-msvc\"\n",
                min_c,
                OptLevel::O2,
                &bin_plain,
            )
            .is_err(),
        "missing clang single-step compile+link",
    )?;
    ensure(
        missing_clang
            .compile_ir_and_link_executable(
                "; rook-link-dir: /tmp\ntarget triple = \"x86_64-pc-windows-msvc\"\n",
                "",
                OptLevel::O2,
                &bin_plain,
            )
            .is_err(),
        "missing clang single-unit IR compile+link with link-dir",
    )?;
    ensure(
        clang
            .ir_to_assembly("not valid llvm ir {{{", OptLevel::O0)
            .is_err(),
        "bad IR err",
    )?;
    let aot_bad = AotCompiler::new(&ctx, &missing_clang);
    ensure(
        aot_bad
            .emit_standalone_executable(&mlir_ext, &bin_plain, b"", None)
            .is_err(),
        "aot obj err",
    )?;
    let empty_m = MlirModule {
        target_triple: "arm64-apple-macosx14.0.0".to_owned(),
        funcs: vec![],
    };
    ensure(aot.emit_assembly(&empty_m).is_err(), "empty asm err")?;
    ensure(
        aot.emit_object_file(&empty_m, &obj_path).is_err(),
        "empty obj err",
    )?;
    ensure(
        aot.emit_standalone_executable(&empty_m, &bin_plain, b"", None)
            .is_err(),
        "empty bin err",
    )?;

    let _ = fs::remove_dir_all(&tmp_dir);
    Ok(())
}

/// Tests `JitEngine` runtime symbol registration, caching, `base_guard_epoch` speculative invalidation,
/// and all `f64`/`i32` SIMD fast-path & `DeoptimizedToDynamic` fallback branches.
///
/// # Returns
/// `Ok(())` when all JIT symbol, cache, and fast/slow execution invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn jit_engine_registers_symbols_caches_and_invalidates_on_shadowing() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let mut jit = JitEngine::new(ctx);
    ensure(
        jit.registered_symbol_count() >= 25,
        "rook-rt symbols registered",
    )?;
    ensure(
        jit.lookup_runtime_symbol("no_such_sym").is_none(),
        "unknown sym None",
    )?;

    // Exercise callable `RuntimeSymbol` pointers registered in-process!
    if let Some(RuntimeSymbol::NullarySexp(f)) = jit.lookup_runtime_symbol("rook_rt_sexp_null") {
        ensure(f().is_null(), "rook_rt_sexp_null via JIT symbol table")?;
    }
    if let Some(RuntimeSymbol::IntToSexp(f)) = jit.lookup_runtime_symbol("rook_rt_sexp_from_int") {
        ensure(f(5).tag == SexpTag::IntScalar, "rook_rt_sexp_from_int")?;
    }
    if let Some(RuntimeSymbol::BitsToSexp(f)) =
        jit.lookup_runtime_symbol("rook_rt_sexp_from_double_bits")
    {
        ensure(
            f(1.0_f64.to_bits()).tag == SexpTag::DoubleScalar,
            "from_double_bits",
        )?;
    }
    if let Some(RuntimeSymbol::RefIsUnique(f)) =
        jit.lookup_runtime_symbol("rook_rt_refcount_is_unique")
    {
        ensure(f(RefCountWord::UNIQUE), "refcount unique")?;
    }
    if let Some(RuntimeSymbol::RefRetain(f)) = jit.lookup_runtime_symbol("rook_rt_refcount_retain")
    {
        ensure(!f(RefCountWord::UNIQUE).is_unique(), "refcount retain")?;
    }
    if let Some(RuntimeSymbol::RefRelease(f)) =
        jit.lookup_runtime_symbol("rook_rt_refcount_release")
    {
        ensure(
            f(RefCountWord::UNIQUE).should_deallocate,
            "refcount release",
        )?;
    }
    let mut hdr = VecHeader::new_unique(VecElemKind::Int, 1, true, 0);
    if let Some(RuntimeSymbol::VecHdrRetain(f)) =
        jit.lookup_runtime_symbol("rook_rt_vec_header_retain")
    {
        f(&mut hdr);
    }
    if let Some(RuntimeSymbol::VecHdrRelease(f)) =
        jit.lookup_runtime_symbol("rook_rt_vec_header_release")
    {
        ensure(!f(&mut hdr), "hdr release 2->1")?;
    }
    if let Some(RuntimeSymbol::NullaryBits(f)) = jit.lookup_runtime_symbol("rook_rt_na_real_bits") {
        ensure(f() != 0, "na_real_bits")?;
    }
    if let Some(RuntimeSymbol::BitsPred(f)) = jit.lookup_runtime_symbol("rook_rt_is_na_real") {
        ensure(!f(0), "is_na_real(0)")?;
    }
    if let Some(RuntimeSymbol::F64Bin(f)) = jit.lookup_runtime_symbol("rook_rt_f64_add") {
        ensure(
            f(1.0_f64.to_bits(), 2.0_f64.to_bits()) == 3.0_f64.to_bits(),
            "f64_add",
        )?;
    }
    if let Some(RuntimeSymbol::F64Unary(f)) = jit.lookup_runtime_symbol("rook_rt_f64_neg") {
        ensure(f(1.0_f64.to_bits()) == (-1.0_f64).to_bits(), "f64_neg")?;
    }
    if let Some(RuntimeSymbol::F64Math(f)) = jit.lookup_runtime_symbol("rook_rt_f64_sqrt") {
        ensure(!f(4.0_f64.to_bits()).nan_produced, "f64_sqrt")?;
    }
    if let Some(RuntimeSymbol::I32CheckedBin(f)) = jit.lookup_runtime_symbol("rook_rt_i32_add") {
        ensure(!f(2, 3).overflowed, "i32_add")?;
    }
    if let Some(RuntimeSymbol::I32Bin(f)) = jit.lookup_runtime_symbol("rook_rt_i32_idiv") {
        ensure(f(6, 2) == 3, "i32_idiv")?;
    }
    if let Some(RuntimeSymbol::I32Unary(f)) = jit.lookup_runtime_symbol("rook_rt_i32_neg") {
        ensure(f(3) == -3, "i32_neg")?;
    }

    // Empty RirModule rejected by JIT
    let mut heap = RtHeap::new();
    let mut interner = SymbolInterner::new();
    let empty_rir = verify_rir(Unverified::new(RirModule::new()))?;
    ensure(
        jit.compile_module(&empty_rir, &interner, &heap).is_err(),
        "empty RIR err",
    )?;

    // Compile valid RIR module -> hits cache on second compile -> invalidates when `+` is shadowed!
    let plus_sym = interner.intern("+")?;
    heap.envs.watch_base_primitive(plus_sym);
    let rir_src = r#"
    rir.module {
      rir.func #fn1 "jit_k" -> !rir.sexp purity=closed_well_behaved {
      ^bb1(%v1 : !rir.sexp):
        rir.return %v1
      }
    }
    "#;
    let rir = verify_rir(parse_rir(rir_src, &mut interner)?)?;
    let unit_e0 = jit.compile_module(&rir, &interner, &heap)?;
    let unit_cached = jit.compile_module(&rir, &interner, &heap)?;
    ensure(
        unit_e0.compiled_guard_epoch == 0
            && unit_cached.compiled_guard_epoch == 0
            && jit.invalidation_count == 0,
        "cache hit",
    )?;

    // Execute f64 & i32 fast paths across all ElementalKernelOp variants before shadowing
    let (_, vf1) = heap.alloc_vec(VecData::Double(vec![
        RDouble::from_f64(4.0),
        RDouble::from_f64(9.0),
    ]));
    let (_, vf2) = heap.alloc_vec(VecData::Double(vec![
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
    ]));
    for fk in [
        ElementalKernelOp::Add,
        ElementalKernelOp::Sub,
        ElementalKernelOp::Mul,
        ElementalKernelOp::Div,
        ElementalKernelOp::Fma,
        ElementalKernelOp::Sqrt,
    ] {
        ensure(
            matches!(
                jit.execute_simd_elemental(&unit_e0, fk, &[vf1, vf2, vf1], &mut heap),
                JitExecOutcome::FastPath(_)
            ),
            "f64 fast path",
        )?;
    }

    let (_, vi1) = heap.alloc_vec(VecData::Int(vec![
        RInteger::from_raw_abi(10),
        RInteger::from_raw_abi(20),
    ]));
    let (_, vi2) = heap.alloc_vec(VecData::Int(vec![
        RInteger::from_raw_abi(3),
        RInteger::from_raw_abi(4),
    ]));
    for ik in [
        ElementalKernelOp::Add,
        ElementalKernelOp::Sub,
        ElementalKernelOp::Mul,
    ] {
        ensure(
            matches!(
                jit.execute_simd_elemental(&unit_e0, ik, &[vi1, vi2], &mut heap),
                JitExecOutcome::FastPath(_)
            ),
            "i32 fast path",
        )?;
    }

    // Exercise all DeoptimizedToDynamic fallback guards!
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "empty args deopt",
    )?;
    let (_, v_na) = heap.alloc_vec(VecData::Double(vec![RDouble::NA]));
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[v_na], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "NA flag deopt",
    )?;
    let mut obj_s = vf1;
    obj_s.flags.set_is_object(true);
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[obj_s], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "classed object deopt",
    )?;
    let mut nonvec_no_na = Sexp::int(RInteger::ONE);
    nonvec_no_na.flags.set_no_na(true);
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[nonvec_no_na],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "non-vector deopt",
    )?;
    let dead_no_na = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::new(true, false),
    );
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[dead_no_na], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "dead vec0 deopt",
    )?;
    let (_, v_raw) = heap.alloc_vec(VecData::Raw(vec![RRaw::ZERO]));
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[v_raw], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "raw vec deopt",
    )?;
    // Mixed / unequal / NaN-producing f64 & i32 deopt paths
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[vf1, nonvec_no_na],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "f64 mixed nonvec",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[vf1, dead_no_na],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "f64 dead 2nd",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[vf1, vi1], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "f64 mixed int",
    )?;
    let (_, vf_len1) = heap.alloc_vec(VecData::Double(vec![RDouble::from_f64(-1.0)]));
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[vf1, vf_len1],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "f64 unequal len",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Sqrt, &[vf_len1], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "f64 sqrt(-1) NaN deopt",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[vi1, nonvec_no_na],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "i32 mixed nonvec",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[vi1, dead_no_na],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "i32 dead 2nd",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[vi1, vf1], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "i32 mixed dbl",
    )?;
    let (_, vi_max) = heap.alloc_vec(VecData::Int(vec![RInteger::MAX_FINITE]));
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[vi1, vi_max], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "i32 unequal len",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Add,
                &[vi_max, vi_max],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "i32 overflow deopt",
    )?;
    ensure(
        matches!(
            jit.execute_simd_elemental(
                &unit_e0,
                ElementalKernelOp::Div,
                &[vi_max, vi_max],
                &mut heap
            ),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "i32 non-int op deopt",
    )?;

    // Shadow `+` in .GlobalEnv -> invalidates stale unit_e0 AND triggers recompile in compile_module!
    heap.envs
        .define(heap.envs.global_env, plus_sym, Sexp::NULL)?;
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &[vf1, vf2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "shadowed '+' invalidates unit_e0",
    )?;
    let unit_e1 = jit.compile_module(&rir, &interner, &heap)?;
    ensure(
        unit_e1.compiled_guard_epoch == 1 && jit.invalidation_count == 2,
        "recompiled at epoch 1",
    )?;

    // Missing dialect error propagation in JitEngine::compile_module
    let ctx_no_linalg =
        CodegenContext::with_dialects(vec![MlirDialect::Func], TargetConfig::host(), OptLevel::O2)?;
    let mut jit_bad1 = JitEngine::new(ctx_no_linalg);
    ensure(
        jit_bad1.compile_module(&rir, &interner, &heap).is_err(),
        "jit lower err",
    )?;

    let ctx_no_llvm = CodegenContext::with_dialects(
        vec![
            MlirDialect::Func,
            MlirDialect::Arith,
            MlirDialect::Math,
            MlirDialect::Scf,
            MlirDialect::MemRef,
            MlirDialect::Linalg,
            MlirDialect::Vector,
        ],
        TargetConfig::host(),
        OptLevel::O2,
    )?;
    let mut jit_bad2 = JitEngine::new(ctx_no_llvm);
    ensure(
        jit_bad2.compile_module(&rir, &interner, &heap).is_err(),
        "jit passes err",
    )
}

/// Tests Phase 2 fused `ElementalKernelOp` variants (`Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`)
/// across MLIR fusion/printing, JIT SIMD execution, LLVM IR `<4 x double>` + scalar remainder
/// emission, and AOT `@ROOK_NATIVE_KERNELS` + `format_llvm_byte_string` extraction.
///
/// # Returns
/// `Ok(())` when all Phase 2 codegen, JIT, and AOT descriptor branches succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase_2_fused_elemental_kernels_and_aot_native_descriptors_cover_all_branches() -> RookResult<()>
{
    use rook_codegen::aot::{extract_self_contained_kernels, format_llvm_byte_string};

    let (arr_len, esc) = format_llvm_byte_string(b"A\"\\\x00\x7f");
    ensure(
        arr_len == 6 && esc == "A\\22\\5C\\00\\7F\\00",
        "format_llvm_byte_string escapes quotes, backslashes, and control bytes",
    )?;

    let synthetic_ll = concat!(
        "declare malformed_without_at\n",
        "declare double @llvm.sqrt.f64(double)\n",
        "declare noalias ptr @rook_rt_alloc_vec(i64, i32, i1)\n",
        "declare ptr @rook_rt_dyn_call(ptr)\n",
        "define malformed_no_at\n",
        "define void @rook_fn_bad_ret() {\n  ret void\n}\n",
        "define i32 @rook_fn_no_paren\n",
        "define i32 @other_fn(i32 %a) {\n  ret i32 %a\n}\n",
        "define i32 @rook_fn_main() {\n  ret i32 0\n}\n",
        "define i32 @rook_fn_lambda_0(i32 %a) {\n  ret i32 %a\n}\n",
        "define i32 @rook_fn_unclosed(i32 %a\n",
        "define i32 @rook_fn_bad_param(i1 %a) {\n  ret i32 0\n}\n",
        "define i64 @rook_fn_nullary() {\n  ret i64 7\n}\n",
        "define double @rook_fn_clean(i32 %a, double %b, ptr %c, i64 %d) {\n  %s = call double @llvm.sqrt.f64(double %b)\n  ret double %s\n}\n",
        "define ptr @rook_fn_dirty(ptr %x) {\n  %y = call ptr @rook_rt_dyn_call(ptr %x)\n  %z = call ptr @rook_rt_dyn_call(ptr %y)\n  ret ptr %z\n}\n",
    );
    let extracted = extract_self_contained_kernels(synthetic_ll);
    ensure(
        extracted.len() == 2
            && extracted.first().is_some_and(|(n, _, _)| n == "nullary")
            && extracted.get(1).is_some_and(|(n, _, _)| n == "clean"),
        "extract_self_contained_kernels filters stubbed and non-ABI functions cleanly",
    )?;
    let fused_with_kernels = build_self_contained_driver_ll(
        concat!(
            "target datalayout = \"e-m:o-i64:64-i128:128-n32:64-S128\"\n",
            "target triple = \"arm64-apple-macosx14.0.0\"\n",
            "declare noalias ptr @rook_rt_alloc_vec(i64, i32, i1)\n",
            "define double @rook_fn_clean(double %b) {\n  ret double %b\n}\n",
        ),
        b"RK",
        Path::new("/tmp"),
    );
    ensure(
        fused_with_kernels.contains("@ROOK_KSYM_0")
            && fused_with_kernels.contains("@ROOK_NATIVE_KERNELS")
            && fused_with_kernels.contains("declare noalias ptr @rook_rt_alloc_vec"),
        "build_self_contained_driver_ll emits non-empty @ROOK_NATIVE_KERNELS and preserves live rt decls",
    )?;

    // Build an MlirModule exercising LinalgGeneric1D fusion + SimdElementalLoop + LLVM IR + JIT
    // across Fms, SubAdd, ScaledMulAdd, and SumSq2!
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let mem1d = MlirType::MemRef1D(MlirElemTy::F64);
    let mk_generic =
        |res_id: u32, op: ElementalKernelOp, ins: Vec<MlirVal>, out_id: u32| MlirInst {
            result: Some((MlirVal(res_id), mem1d)),
            op: MlirOp::LinalgGeneric1D {
                kernel: op,
                elem: MlirElemTy::F64,
                inputs: ins,
                output: MlirVal(out_id),
                tile_size: None,
            },
            loc: None,
        };
    // 1. Fms: (v1 * v2) - v3
    // 2. SubAdd: (v1 - v2) + v3
    // 3. ScaledMulAdd: ((v0 * v1) * v2) + v3
    // 4. SumSq2: (v1 * v1) + (v2 * v2)
    let mlir_mod = MlirModule {
        target_triple: ctx.target.triple.clone(),
        funcs: vec![MlirFunc {
            sym_name: "fused_ops_suite".to_owned(),
            params: vec![
                (MlirVal(0), mem1d),
                (MlirVal(1), mem1d),
                (MlirVal(2), mem1d),
                (MlirVal(3), mem1d),
            ],
            ret_ty: mem1d,
            next_val: 35,
            body: MlirBlock {
                insts: vec![
                    // Edge cases for `Sub`: unary inputs & result=None, plus non-matching `SumSq2` pairs
                    MlirInst {
                        result: Some((MlirVal(20), mem1d)),
                        op: MlirOp::LinalgGeneric1D {
                            kernel: ElementalKernelOp::Sub,
                            elem: MlirElemTy::F64,
                            inputs: vec![MlirVal(1)],
                            output: MlirVal(0),
                            tile_size: None,
                        },
                        loc: None,
                    },
                    MlirInst {
                        result: None,
                        op: MlirOp::LinalgGeneric1D {
                            kernel: ElementalKernelOp::Sub,
                            elem: MlirElemTy::F64,
                            inputs: vec![MlirVal(1), MlirVal(2)],
                            output: MlirVal(0),
                            tile_size: None,
                        },
                        loc: None,
                    },
                    mk_generic(21, ElementalKernelOp::Mul, vec![MlirVal(1), MlirVal(2)], 0),
                    mk_generic(22, ElementalKernelOp::Mul, vec![MlirVal(1), MlirVal(1)], 0),
                    mk_generic(
                        23,
                        ElementalKernelOp::Add,
                        vec![MlirVal(21), MlirVal(22)],
                        0,
                    ),
                    mk_generic(
                        24,
                        ElementalKernelOp::Add,
                        vec![MlirVal(22), MlirVal(21)],
                        0,
                    ),
                    // Fms: t10 = v1 * v2; t11 = t10 - v3
                    mk_generic(10, ElementalKernelOp::Mul, vec![MlirVal(1), MlirVal(2)], 0),
                    mk_generic(11, ElementalKernelOp::Sub, vec![MlirVal(10), MlirVal(3)], 0),
                    // SubAdd: t12 = v1 - v2; t13 = t12 + v3
                    mk_generic(12, ElementalKernelOp::Sub, vec![MlirVal(1), MlirVal(2)], 0),
                    mk_generic(13, ElementalKernelOp::Add, vec![MlirVal(12), MlirVal(3)], 0),
                    // ScaledMulAdd: t14 = v0 * v1; t15 = t14 * v2; t16 = t15 + v3
                    mk_generic(14, ElementalKernelOp::Mul, vec![MlirVal(0), MlirVal(1)], 0),
                    mk_generic(15, ElementalKernelOp::Mul, vec![MlirVal(14), MlirVal(2)], 0),
                    mk_generic(16, ElementalKernelOp::Add, vec![MlirVal(15), MlirVal(3)], 0),
                    // SumSq2: t17 = v1 * v1; t18 = v2 * v2; t19 = t17 + t18
                    mk_generic(17, ElementalKernelOp::Mul, vec![MlirVal(1), MlirVal(1)], 0),
                    mk_generic(18, ElementalKernelOp::Mul, vec![MlirVal(2), MlirVal(2)], 0),
                    mk_generic(
                        19,
                        ElementalKernelOp::Add,
                        vec![MlirVal(17), MlirVal(18)],
                        0,
                    ),
                    MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(19) },
                        loc: None,
                    },
                ],
            },
        }],
    };
    let opt_mlir = run_mlir_passes(&ctx, &mlir_mod)?;
    let mlir_txt = print_mlir(&opt_mlir);
    ensure(
        mlir_txt.contains("fms")
            && mlir_txt.contains("sub_add")
            && mlir_txt.contains("scaled_mul_add")
            && mlir_txt.contains("sum_sq2"),
        "MLIR fusion recognizes Fms, SubAdd, ScaledMulAdd, and SumSq2",
    )?;
    let clang = ClangToolDriver::default();
    let aot = AotCompiler::new(&ctx, &clang);
    let asm = aot.emit_assembly(&opt_mlir)?;
    ensure(
        !asm.trim().is_empty(),
        "clang compiles all 4 new SIMD loops",
    )?;

    // Exercise JIT SIMD execution on Fms, SubAdd, ScaledMulAdd, SumSq2 (5 elements = 1 SIMD vec + 1 scalar rem)
    let mut interner = SymbolInterner::new();
    let rir = verify_rir(parse_rir(
        "rir.module {\n  rir.func #fn1 \"k\" -> !rir.f64 purity=closed_well_behaved {\n  ^bb1(%v1 : !rir.f64):\n    rir.return %v1\n  }\n}\n",
        &mut interner,
    )?)?;
    let mut heap = RtHeap::new();
    let mut jit = JitEngine::new(ctx);
    let unit = jit.compile_module(&rir, &interner, &heap)?;
    let vals: Vec<RDouble> = [2.0, 3.0, 4.0, 5.0, 6.0]
        .into_iter()
        .map(RDouble::from_f64)
        .collect();
    let (_, a) = heap.alloc_vec(VecData::Double(vals.clone()));
    let (_, b) = heap.alloc_vec(VecData::Double(vals.clone()));
    let (_, c) = heap.alloc_vec(VecData::Double(vals.clone()));
    let (_, d) = heap.alloc_vec(VecData::Double(vals));
    for (op, ins) in [
        (ElementalKernelOp::Fms, &[a, b, c][..]),
        (ElementalKernelOp::SubAdd, &[a, b, c][..]),
        (ElementalKernelOp::ScaledMulAdd, &[a, b, c, d][..]),
        (ElementalKernelOp::SumSq2, &[a, b][..]),
    ] {
        ensure(
            matches!(
                jit.execute_simd_elemental(&unit, op, ins, &mut heap),
                JitExecOutcome::FastPath(_)
            ),
            "JIT executes new fused ElementalKernelOp on f64 SIMD fast path",
        )?;
    }
    Ok(())
}

/// Verifies `JitKernelBridge`, `JitEngine::compile_and_bridge`, `PureRustWasmJitBackend`,
/// `JitExecutionPort::execute_kernel`, `classify_mlir_func_for_jit`, and all 14
/// `rook_jit_simd_f64_*` `extern "C"` SIMD trampolines across all branches in `jit.rs`.
#[test]
fn phase2_jit_kernel_bridge_wasm_backend_and_simd_trampolines_cover_all_branches() -> RookResult<()>
{
    use rook_codegen::jit::{
        rook_jit_simd_f64_add, rook_jit_simd_f64_div, rook_jit_simd_f64_fma, rook_jit_simd_f64_fms,
        rook_jit_simd_f64_mul, rook_jit_simd_f64_recurrence_step, rook_jit_simd_f64_reduce_max,
        rook_jit_simd_f64_reduce_min, rook_jit_simd_f64_reduce_prod, rook_jit_simd_f64_reduce_sum,
        rook_jit_simd_f64_sqrt, rook_jit_simd_f64_sub, rook_jit_simd_f64_sub_add,
        rook_jit_simd_f64_sum_sq2,
    };
    use rook_codegen::{
        CompiledJitKernel, JitCompiledModule, JitExecutionPort, JitKernelKind, JitReduceOp,
        PureRustWasmJitBackend,
    };
    use rook_rt::abi::{
        NativeKernelSig, NativeParamAbi, NativeRetAbi, alloc_f64_kernel_buf_from_f64,
        rook_rt_release, take_f64_kernel_buf_to_rdouble,
    };

    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let empty_mlir = MlirModule {
        target_triple: ctx.target.triple.clone(),
        funcs: Vec::new(),
    };
    ensure(
        PureRustWasmJitBackend::from_mlir(&ctx, &empty_mlir).is_err(),
        "empty MlirModule rejected by PureRustWasmJitBackend::from_mlir",
    )?;

    let mut jit = JitEngine::new(ctx.clone());
    let mut heap = RtHeap::new();
    let mut interner = SymbolInterner::new();
    let empty_rir = verify_rir(parse_rir("rir.module {\n}\n", &mut interner)?)?;
    let empty_bridge = jit.compile_and_bridge(&empty_rir, &interner, &heap, 0);
    ensure(
        empty_bridge.kernels.is_empty()
            && empty_bridge.native_entries.is_empty()
            && empty_bridge.wasm_backend.is_none(),
        "empty RirModule yields default empty JitKernelBridge",
    )?;

    let valid_rir = verify_rir(parse_rir(
        "rir.module {\n  rir.func #fn1 \"k\" -> !rir.f64 purity=closed_well_behaved {\n  ^bb1(%v1 : !rir.f64):\n    rir.return %v1\n  }\n}\n",
        &mut interner,
    )?)?;
    let valid_bridge = jit.compile_and_bridge(&valid_rir, &interner, &heap, 0);
    ensure(
        valid_bridge.wasm_backend.is_some(),
        "valid RirModule yields PureRustWasmJitBackend",
    )?;

    // Build synthetic MlirModule covering every classify_mlir_func_for_jit / find_jit_kind_in_block /
    // classify_runtime_call_for_jit / is_disqualifying_runtime_call / kernel_abi_for_kind arm!
    let mk_params = |n: u32| -> Vec<(MlirVal, MlirType)> {
        (1..=n)
            .map(|i| (MlirVal(i), MlirType::SexpStruct))
            .collect()
    };
    let mk_ret = || MlirInst {
        result: None,
        op: MlirOp::FuncReturn { value: MlirVal(1) },
        loc: None,
    };
    let mk_rt_call = |callee: &str| MlirInst {
        result: Some((MlirVal(90), MlirType::SexpStruct)),
        op: MlirOp::RuntimeCall {
            callee: callee.to_owned(),
            args: vec![MlirVal(1)],
        },
        loc: None,
    };
    let mk_fn = |name: &str, arity: u32, mut insts: Vec<MlirInst>| -> MlirFunc {
        insts.push(mk_ret());
        MlirFunc {
            sym_name: name.to_owned(),
            params: mk_params(arity),
            ret_ty: MlirType::SexpStruct,
            next_val: 100,
            body: MlirBlock { insts },
        }
    };

    let vec_ty = MlirType::Vector {
        lanes: 2,
        elem: MlirElemTy::F64,
    };
    let mut funcs = vec![
        // Skipped entry/lambda names + out-of-range arities 0 and 4 + mismatched (Add, 1)
        mk_fn("main", 1, vec![mk_rt_call("rook_rt_call_sqrt")]),
        mk_fn("lambda_0", 1, vec![mk_rt_call("rook_rt_call_sqrt")]),
        mk_fn("arity0", 0, vec![]),
        mk_fn("arity4", 4, vec![]),
        mk_fn(
            "mismatch_add_arity1",
            1,
            vec![MlirInst {
                result: None,
                op: MlirOp::LinalgGeneric1D {
                    kernel: ElementalKernelOp::Add,
                    elem: MlirElemTy::F64,
                    inputs: vec![MlirVal(1)],
                    output: MlirVal(1),
                    tile_size: None,
                },
                loc: None,
            }],
        ),
        // LinalgMatmul / ScfFor / ScfWhile on arity 1 (fallthrough) vs arity 2 (matched)
        mk_fn(
            "fallthrough_arity1_ops",
            1,
            vec![
                MlirInst {
                    result: None,
                    op: MlirOp::LinalgMatmul {
                        lhs: MlirVal(1),
                        rhs: MlirVal(1),
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::ScfFor {
                        iv: MlirVal(2),
                        lower: MlirVal(1),
                        upper: MlirVal(1),
                        iter_args: vec![],
                        body: MlirBlock { insts: vec![] },
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::ScfWhile {
                        init_args: vec![],
                        cond_block: MlirBlock { insts: vec![] },
                        body_block: MlirBlock { insts: vec![] },
                    },
                    loc: None,
                },
                MlirInst {
                    result: None,
                    op: MlirOp::ScfIf {
                        cond: MlirVal(1),
                        then_body: MlirBlock { insts: vec![] },
                        else_body: MlirBlock { insts: vec![] },
                    },
                    loc: None,
                },
            ],
        ),
        mk_fn(
            "matmul_op2",
            2,
            vec![MlirInst {
                result: None,
                op: MlirOp::LinalgMatmul {
                    lhs: MlirVal(1),
                    rhs: MlirVal(2),
                },
                loc: None,
            }],
        ),
        mk_fn(
            "for_rec2",
            2,
            vec![MlirInst {
                result: None,
                op: MlirOp::ScfFor {
                    iv: MlirVal(3),
                    lower: MlirVal(1),
                    upper: MlirVal(2),
                    iter_args: vec![],
                    body: MlirBlock { insts: vec![] },
                },
                loc: None,
            }],
        ),
        mk_fn(
            "while_rec2",
            2,
            vec![MlirInst {
                result: None,
                op: MlirOp::ScfWhile {
                    init_args: vec![],
                    cond_block: MlirBlock { insts: vec![] },
                    body_block: MlirBlock { insts: vec![] },
                },
                loc: None,
            }],
        ),
        // ScfIf containing SimdElementalLoop + all 5 non-disqualifying guard prefixes
        mk_fn(
            "guarded_sum_sq2",
            2,
            vec![
                mk_rt_call("rook_rt_fast_guard_vec"),
                mk_rt_call("rook_rt_broadcast_len"),
                mk_rt_call("rook_rt_set_no_na"),
                mk_rt_call("rook_rt_box_sexp"),
                mk_rt_call("rook_rt_unbox_f64"),
                MlirInst {
                    result: None,
                    op: MlirOp::ScfIf {
                        cond: MlirVal(1),
                        then_body: MlirBlock {
                            insts: vec![MlirInst {
                                result: None,
                                op: MlirOp::SimdElementalLoop {
                                    kernel: ElementalKernelOp::SumSq2,
                                    vec_ty,
                                    inputs: vec![MlirVal(1), MlirVal(2)],
                                    output: MlirVal(1),
                                    tile_size: None,
                                },
                                loc: None,
                            }],
                        },
                        else_body: MlirBlock { insts: vec![] },
                    },
                    loc: None,
                },
            ],
        ),
        // SubAdd 3-arg elemental + disqualifying runtime call
        mk_fn(
            "sub_add3",
            3,
            vec![MlirInst {
                result: None,
                op: MlirOp::SimdElementalLoop {
                    kernel: ElementalKernelOp::SubAdd,
                    vec_ty,
                    inputs: vec![MlirVal(1), MlirVal(2), MlirVal(3)],
                    output: MlirVal(1),
                    tile_size: None,
                },
                loc: None,
            }],
        ),
        mk_fn(
            "disqualified_after_match",
            1,
            vec![
                mk_rt_call("rook_rt_call_sqrt"),
                mk_rt_call("rook_rt_arbitrary_side_effect"),
            ],
        ),
    ];

    // Arity 1 runtime calls: sum, prod, min, max, slow_sqrt, call_sqrt
    for (idx, sym) in [
        "rook_rt_reduce_sum_narm0",
        "rook_rt_reduce_prod_narm0",
        "rook_rt_reduce_min_narm0",
        "rook_rt_reduce_max_narm0",
        "rook_rt_slow_sqrt",
        "rook_rt_call_sqrt",
    ]
    .into_iter()
    .enumerate()
    {
        funcs.push(mk_fn(&format!("rt1_{idx}"), 1, vec![mk_rt_call(sym)]));
    }

    // Arity 2 runtime calls: slow/call +, -, *, /, and %*%
    for (idx, sym) in [
        "rook_rt_slow__plus_",
        "rook_rt_call__plus_",
        "rook_rt_slow__minus_",
        "rook_rt_call__minus_",
        "rook_rt_slow__star_",
        "rook_rt_call__star_",
        "rook_rt_slow__slash_",
        "rook_rt_call__slash_",
        "rook_rt_call__pct__star__pct_",
    ]
    .into_iter()
    .enumerate()
    {
        funcs.push(mk_fn(&format!("rt2_{idx}"), 2, vec![mk_rt_call(sym)]));
    }

    // Arity 3 runtime calls: Mul -> Add (Fma), Mul -> Sub (Fms), standalone Add (no prior Mul), Mul -> guard
    funcs.push(mk_fn(
        "rt3_fma_slow",
        3,
        vec![
            mk_rt_call("rook_rt_slow__star_"),
            mk_rt_call("rook_rt_slow__plus_"),
        ],
    ));
    funcs.push(mk_fn(
        "rt3_fma_call",
        3,
        vec![
            mk_rt_call("rook_rt_call__star_"),
            mk_rt_call("rook_rt_call__plus_"),
        ],
    ));
    funcs.push(mk_fn(
        "rt3_fms_slow",
        3,
        vec![
            mk_rt_call("rook_rt_call__star_"),
            mk_rt_call("rook_rt_slow__minus_"),
        ],
    ));
    funcs.push(mk_fn(
        "rt3_fms_call",
        3,
        vec![
            mk_rt_call("rook_rt_call__star_"),
            mk_rt_call("rook_rt_call__minus_"),
        ],
    ));
    funcs.push(mk_fn(
        "rt3_no_prior_mul",
        3,
        vec![mk_rt_call("rook_rt_fast_guard_x")],
    ));
    funcs.push(mk_fn(
        "rt3_mul_then_guard",
        3,
        vec![
            mk_rt_call("rook_rt_call__star_"),
            mk_rt_call("rook_rt_fast_guard_x"),
        ],
    ));

    let syn_unit = JitCompiledModule {
        mlir: MlirModule {
            target_triple: ctx.target.triple,
            funcs,
        },
        mlir_text: String::new(),
        llvm_ir: String::new(),
        compiled_guard_epoch: 0,
        opt_level: OptLevel::O3,
    };
    let bridge = jit.build_kernel_bridge(&syn_unit, 0);
    ensure(
        bridge.kernels.len() == 24 && bridge.native_entries.len() == 24,
        "all 24 eligible MLIR kernels bridged and 7 non-eligible skipped",
    )?;

    // Test PureRustWasmJitBackend::execute_kernel across all 4 JitKernelKinds and all deopt paths
    let mut wasm_backend = valid_bridge
        .wasm_backend
        .ok_or_else(|| codegen_err("expected PureRustWasmJitBackend"))?;
    for name in [
        "k_elem",
        "k_sum",
        "k_prod",
        "k_min",
        "k_max",
        "k_rec",
        "k_dgemm",
        "k_bad_red",
        "k_bad_rec",
        "k_bad_mm",
    ] {
        wasm_backend
            .exported_functions
            .insert(format!("rook_fn_{name}"), 0);
    }

    let sig1 = NativeKernelSig::new(vec![NativeParamAbi::F64SliceRef], NativeRetAbi::F64SliceMut);
    let mk_ck = |name: &str, arity: u16, kind: JitKernelKind| CompiledJitKernel {
        symbol_name: name.to_owned(),
        arity,
        kind,
        sig: sig1.clone(),
        compiled_guard_epoch: 0,
        compiled_s3_epoch: 0,
    };

    let (_, d2) = heap.alloc_vec(VecData::Double(vec![
        RDouble::from_f64(2.0),
        RDouble::from_f64(5.0),
    ]));
    let (_, d4) = heap.alloc_vec(VecData::Double(vec![
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
        RDouble::from_f64(4.0),
    ]));
    let (_, d3) = heap.alloc_vec(VecData::Double(vec![
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
    ]));
    let (_, d_empty) = heap.alloc_vec(VecData::Double(Vec::new()));
    let (_, d_nan_prod) = heap.alloc_vec(VecData::Double(vec![
        RDouble::from_f64(0.0),
        RDouble::from_f64(f64::INFINITY),
    ]));
    let (_, d_inf_pos) = heap.alloc_vec(VecData::Double(vec![RDouble::from_f64(f64::INFINITY)]));
    let (_, d_inf_neg) =
        heap.alloc_vec(VecData::Double(vec![RDouble::from_f64(f64::NEG_INFINITY)]));
    let (_, int_vec) = heap.alloc_vec(VecData::Int(vec![RInteger::ONE, RInteger::ONE]));

    let non_vec_no_na = Sexp {
        tag: SexpTag::Null,
        flags: VecFlags::new(true, false),
        aux: 0,
        hi: 0,
        lo: 0,
    };
    let bad_vid_sexp = Sexp::vector(
        VecId::from_raw(99_999).unwrap_or(VecId::MIN),
        VecFlags::new(true, false),
    );
    let obj_sexp = Sexp::vector(VecId::MIN, VecFlags::new(true, true));
    let na_sexp = Sexp::vector(VecId::MIN, VecFlags::new(false, false));

    // Guard mismatches on execute_kernel: base_guard_epoch, s3_dispatch_epoch, missing export, arity, object, na
    let k_elem = mk_ck(
        "k_elem",
        2,
        JitKernelKind::SimdElemental(ElementalKernelOp::Add),
    );
    heap.envs.base_guard_epoch = 1;
    ensure(
        matches!(
            wasm_backend.execute_kernel(&k_elem, 0, &[d2, d2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "base_guard_epoch mismatch deopts",
    )?;
    heap.envs.base_guard_epoch = 0;
    ensure(
        matches!(
            wasm_backend.execute_kernel(&k_elem, 1, &[d2, d2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "s3_dispatch_epoch mismatch deopts",
    )?;
    let k_unexported = mk_ck(
        "not_exported",
        1,
        JitKernelKind::SimdElemental(ElementalKernelOp::Sqrt),
    );
    ensure(
        matches!(
            wasm_backend.execute_kernel(&k_unexported, 0, &[d2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "missing wasm export deopts",
    )?;
    ensure(
        matches!(
            wasm_backend.execute_kernel(&k_elem, 0, &[d2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ) && matches!(
            wasm_backend.execute_kernel(&k_elem, 0, &[obj_sexp, d2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ) && matches!(
            wasm_backend.execute_kernel(&k_elem, 0, &[na_sexp, d2], &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "arity, classed object, and !no_na guards deopt",
    )?;

    // FastPath across Elemental, Sum/Prod/Min/Max Reductions, Recurrence, and TiledDgemm
    for (ck, args) in [
        (&k_elem, &[d2, d2][..]),
        (
            &mk_ck("k_sum", 1, JitKernelKind::SimdReduction(JitReduceOp::Sum)),
            &[d2][..],
        ),
        (
            &mk_ck("k_prod", 1, JitKernelKind::SimdReduction(JitReduceOp::Prod)),
            &[d2][..],
        ),
        (
            &mk_ck("k_min", 1, JitKernelKind::SimdReduction(JitReduceOp::Min)),
            &[d2][..],
        ),
        (
            &mk_ck("k_max", 1, JitKernelKind::SimdReduction(JitReduceOp::Max)),
            &[d2][..],
        ),
        (
            &mk_ck("k_rec", 2, JitKernelKind::VectorRecurrence),
            &[d2, d2][..],
        ),
        (
            &mk_ck("k_dgemm", 2, JitKernelKind::TiledDgemm),
            &[d4, d4][..],
        ),
    ] {
        ensure(
            matches!(
                wasm_backend.execute_kernel(ck, 0, args, &mut heap),
                JitExecOutcome::FastPath(_)
            ),
            "PureRustWasmJitBackend::execute_kernel FastPath succeeds",
        )?;
    }

    // Inner deopt paths for Reduction, Recurrence, and TiledDgemm + extract_heap_f64_vec errors
    let k_sum = mk_ck("k_sum", 1, JitKernelKind::SimdReduction(JitReduceOp::Sum));
    let k_prod = mk_ck("k_prod", 1, JitKernelKind::SimdReduction(JitReduceOp::Prod));
    let k_rec = mk_ck("k_rec", 2, JitKernelKind::VectorRecurrence);
    let k_mm = mk_ck("k_dgemm", 2, JitKernelKind::TiledDgemm);
    let k_bad_red = mk_ck(
        "k_bad_red",
        2,
        JitKernelKind::SimdReduction(JitReduceOp::Sum),
    );
    let k_bad_rec = mk_ck("k_bad_rec", 1, JitKernelKind::VectorRecurrence);
    let k_bad_mm = mk_ck("k_bad_mm", 1, JitKernelKind::TiledDgemm);

    for (ck, args) in [
        (&k_bad_red, &[d2, d2][..]),
        (&k_sum, &[non_vec_no_na][..]),
        (&k_sum, &[bad_vid_sexp][..]),
        (&k_sum, &[int_vec][..]),
        (&k_sum, &[d_empty][..]),
        (&k_prod, &[d_empty][..]),
        (&k_prod, &[d_nan_prod][..]),
        (&k_bad_rec, &[d2][..]),
        (&k_rec, &[int_vec, d2][..]),
        (&k_rec, &[d2, int_vec][..]),
        (&k_rec, &[d2, d4][..]),
        (&k_rec, &[d_inf_pos, d_inf_neg][..]),
        (&k_bad_mm, &[d4][..]),
        (&k_mm, &[int_vec, d4][..]),
        (&k_mm, &[d4, int_vec][..]),
        (&k_mm, &[d_empty, d_empty][..]),
        (&k_mm, &[d4, d2][..]),
        (&k_mm, &[d3, d3][..]),
    ] {
        ensure(
            matches!(
                wasm_backend.execute_kernel(ck, 0, args, &mut heap),
                JitExecOutcome::DeoptimizedToDynamic { .. }
            ),
            "inner reduction/recurrence/DGEMM guard deoptimizes cleanly",
        )?;
    }

    // All 14 `extern "C"` SIMD trampolines across valid, null, empty, and NaN inputs
    let null = core::ptr::null_mut();
    let b_pos = alloc_f64_kernel_buf_from_f64(&[4.0, 9.0, 16.0], true);
    let b_two = alloc_f64_kernel_buf_from_f64(&[2.0, 3.0, 4.0], true);
    let b_three = alloc_f64_kernel_buf_from_f64(&[1.0, 1.0, 1.0], true);
    let b_neg = alloc_f64_kernel_buf_from_f64(&[-1.0], true);
    let b_zero = alloc_f64_kernel_buf_from_f64(&[0.0], true);
    let b_empty = alloc_f64_kernel_buf_from_f64(&[], true);

    let take_ok = |ptr: *mut u8| -> RookResult<Vec<RDouble>> {
        take_f64_kernel_buf_to_rdouble(ptr)
            .map(|(v, _)| v)
            .ok_or_else(|| codegen_err("expected non-null SIMD output buffer"))
    };

    ensure(
        rook_jit_simd_f64_sqrt(null).is_null()
            && rook_jit_simd_f64_sqrt(b_neg).is_null()
            && take_ok(rook_jit_simd_f64_sqrt(b_pos))?.len() == 3,
        "rook_jit_simd_f64_sqrt valid, null, and NaN deopt",
    )?;
    for bin_fn in [
        rook_jit_simd_f64_add,
        rook_jit_simd_f64_sub,
        rook_jit_simd_f64_mul,
        rook_jit_simd_f64_div,
        rook_jit_simd_f64_sum_sq2,
        rook_jit_simd_f64_recurrence_step,
    ] {
        ensure(
            bin_fn(null, b_pos).is_null()
                && bin_fn(b_pos, null).is_null()
                && take_ok(bin_fn(b_pos, b_two))?.len() == 3,
            "binary SIMD trampoline valid and null guards",
        )?;
    }
    ensure(
        rook_jit_simd_f64_div(b_zero, b_zero).is_null(),
        "0/0 NaN deoptimizes to null_mut()",
    )?;

    for tern_fn in [
        rook_jit_simd_f64_fma,
        rook_jit_simd_f64_fms,
        rook_jit_simd_f64_sub_add,
    ] {
        ensure(
            tern_fn(null, b_pos, b_two).is_null()
                && tern_fn(b_pos, null, b_two).is_null()
                && tern_fn(b_pos, b_two, null).is_null()
                && take_ok(tern_fn(b_pos, b_two, b_three))?.len() == 3,
            "ternary SIMD trampoline valid and null guards",
        )?;
    }

    for red_fn in [
        rook_jit_simd_f64_reduce_sum,
        rook_jit_simd_f64_reduce_prod,
        rook_jit_simd_f64_reduce_min,
        rook_jit_simd_f64_reduce_max,
    ] {
        ensure(
            red_fn(null).is_null()
                && red_fn(b_empty).is_null()
                && take_ok(red_fn(b_two))?.len() == 1,
            "reduction SIMD trampoline valid, null, and empty guards",
        )?;
    }

    for p in [b_pos, b_two, b_three, b_neg, b_zero, b_empty] {
        rook_rt_release(p);
    }
    Ok(())
}

/// Verifies end-to-end 1-based `LineCorrelationMap` tracking across MLIR, LLVM IR, WAT, and
/// pure-Rust `x86_64` (AVX2/FMA) + `AArch64` (NEON) assembly previews across all branches.
#[test]
#[allow(clippy::too_many_lines)]
fn phase2_line_correlations_and_pure_rust_native_asm_previews_cover_all_branches() -> RookResult<()>
{
    use rook_codegen::{
        LineCorrelationMap, MlirSourceLoc, NativeAsmArch, OutputLineRange,
        emit_aarch64_asm_preview, emit_native_asm_preview, emit_x86_64_asm_preview,
        last_written_line_1based, lower_mlir_to_wasm, lower_rir_to_mlir_with_sources,
        next_output_line_1based, print_mlir_correlated, print_wat_module_correlated,
        record_line_correlation, shift_line_correlations, translate_mlir_to_llvm_ir_correlated,
    };
    use rook_core::{BytePos, ColumnNumber, FileId, LineNumber, Span, Unresolved};
    use rook_hlrir::{lower_sema_module, optimize_hlrir};
    use rook_parser::parse_source;
    use rook_rir::{bufferize_hlrir, optimize_rir};
    use rook_sema::analyze_module;
    use rook_source::{SourceMap, SymbolInterner};

    // 1. Exhaustive `line_corr` unit coverage.
    let mut smap = SourceMap::new();
    let r_src = "a <- c(1.0, 2.0, 3.0, 4.0)\nb <- c(2.0, 3.0, 4.0, 5.0)\nc <- a * b + a\n";
    let fid = smap.add_virtual_file("dir\\\"bad\n\rname.R", r_src)?;
    let unknown_fid = FileId::from_raw(99).unwrap_or(FileId::MIN);
    ensure(
        MlirSourceLoc::from_span(None, &smap).is_none()
            && MlirSourceLoc::from_span(Some(Span::point(unknown_fid, BytePos::ZERO)), &smap)
                .is_none(),
        "from_span None and unknown FileId return None",
    )?;
    let loc_esc = MlirSourceLoc::from_span(Some(Span::point(fid, BytePos::ZERO)), &smap)
        .ok_or_else(|| rook_error::RookError::Codegen {
            message: "resolved loc".to_owned(),
        })?;
    ensure(
        loc_esc
            .format_mlir_suffix()
            .contains(r#"loc("dir\\\"bad__name.R":1:1)"#)
            && loc_esc.format_llvm_dbg_suffix().contains("; !dbg")
            && loc_esc.format_asm_loc_suffix("#").contains("# loc")
            && loc_esc.to_string().ends_with(":1:1"),
        "MlirSourceLoc escaping and formatting",
    )?;

    let r0 = OutputLineRange::new(0, 0);
    let r_clamped = OutputLineRange::new(5, 2);
    let r_norm = OutputLineRange::new(2, 6);
    ensure(
        r0 == OutputLineRange {
            start_line: 1,
            end_line: 1,
        } && r_clamped
            == OutputLineRange {
                start_line: 5,
                end_line: 5,
            }
            && r_norm
                == OutputLineRange {
                    start_line: 2,
                    end_line: 6,
                }
            && next_output_line_1based("a\nb\n") == 3
            && last_written_line_1based("a\nb\n", 1) == 2,
        "OutputLineRange clamping and line helpers",
    )?;

    let mut cmap = LineCorrelationMap::new();
    record_line_correlation(&mut cmap, 0, 1, 2);
    ensure(cmap.is_empty(), "source_line 0 ignored")?;
    record_line_correlation(&mut cmap, 3, 10, 12);
    record_line_correlation(&mut cmap, 3, 13, 15); // adjacent forward merge
    record_line_correlation(&mut cmap, 3, 11, 14); // contained merge
    record_line_correlation(&mut cmap, 3, 8, 9); // adjacent backward merge -> [8, 15]
    record_line_correlation(&mut cmap, 3, 2, 4); // precedes disjoint -> pushed
    record_line_correlation(&mut cmap, 3, 20, 22); // succeeds disjoint -> pushed
    let shifted = shift_line_correlations(&cmap, 5);
    ensure(
        shifted
            .get(&3)
            .is_some_and(|v| v.len() == 3 && v.first().is_some_and(|r| r.start_line == 13)),
        "record_line_correlation coalescing and shift_line_correlations",
    )?;

    // 2. End-to-end R -> HLRIR -> RIR -> MLIR -> LLVM IR / WAT / x86_64 / AArch64 correlation pipeline.
    let mut interner = SymbolInterner::new();
    let ast = parse_source(fid, r_src, &mut interner)?;
    let sema = analyze_module(Unresolved::new(ast), &mut interner)?;
    let hl = optimize_hlrir(lower_sema_module(&sema, &mut interner)?)?;
    let rir = optimize_rir(bufferize_hlrir(&hl, &mut interner)?)?;
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let raw_mlir = lower_rir_to_mlir_with_sources(&ctx, &rir, &interner, &smap)?;
    let opt_mlir = run_mlir_passes(&ctx, &raw_mlir)?;

    let (mlir_txt, mlir_corr) = print_mlir_correlated(&opt_mlir);
    let (llvm_txt, llvm_corr) = translate_mlir_to_llvm_ir_correlated(&ctx, &opt_mlir)?;
    let wasm_ctx =
        CodegenContext::from_validated_target(TargetConfig::wasm32_unknown_unknown(), OptLevel::O3);
    let wasm_mod = lower_mlir_to_wasm(&wasm_ctx, &opt_mlir)?;
    let (wat_txt, wat_corr) = wasm_mod.print_wat_correlated();
    let (wat_txt2, _) = print_wat_module_correlated(wasm_mod.module());
    let (x64_txt, x64_corr) = emit_x86_64_asm_preview(&opt_mlir)?;
    let (arm_txt, arm_corr) = emit_aarch64_asm_preview(&opt_mlir)?;
    ensure(
        mlir_txt.contains("loc(\"")
            && !mlir_corr.is_empty()
            && llvm_txt.contains("; !dbg")
            && !llvm_corr.is_empty()
            && wat_txt == wat_txt2
            && wat_txt.contains(";; @line")
            && !wat_corr.is_empty()
            && x64_txt.contains("rook_fn_")
            && !x64_corr.is_empty()
            && arm_txt.contains("_rook_fn_")
            && !arm_corr.is_empty(),
        "end-to-end correlated MLIR, LLVM IR, WAT, x86_64, and AArch64 outputs",
    )?;

    // 3. Exhaustive `NativeAsmArch` + synthetic `MlirModule` covering every op, tail-call loc, and register limit.
    let empty_mlir = MlirModule {
        target_triple: "x86_64-unknown-linux-gnu".to_owned(),
        funcs: Vec::new(),
    };
    ensure(
        NativeAsmArch::X86_64.to_string() == "x86_64"
            && NativeAsmArch::Aarch64.to_string() == "aarch64"
            && emit_native_asm_preview(&empty_mlir, NativeAsmArch::X86_64).is_err()
            && translate_mlir_to_llvm_ir_correlated(&ctx, &empty_mlir).is_err(),
        "NativeAsmArch Display and empty module errors",
    )?;

    let mk_loc = |line: u32| {
        Some(MlirSourceLoc::new(
            "synth.R",
            LineNumber::from_raw(line).unwrap_or(LineNumber::MIN),
            ColumnNumber::MIN,
        ))
    };

    // Tail-call function with located `RuntimeCall` + `FuncReturn` for `llvm_ir` musttail & `wasm_lower` return_call.
    let mut tail_target = TargetConfig::wasm32_unknown_unknown();
    tail_target.features = "+simd128,+relaxed-simd,+tail-call".to_owned();
    let tail_ctx = CodegenContext::from_validated_target(tail_target, OptLevel::O3);
    let tail_mod = MlirModule {
        target_triple: "wasm32-unknown-unknown".to_owned(),
        funcs: vec![MlirFunc {
            sym_name: "tc".to_owned(),
            params: vec![(MlirVal(1), MlirType::I64)],
            ret_ty: MlirType::I64,
            body: MlirBlock {
                insts: vec![
                    MlirInst {
                        result: Some((MlirVal(2), MlirType::I64)),
                        op: MlirOp::RuntimeCall {
                            callee: "rook_fn_tc".to_owned(),
                            args: vec![MlirVal(1)],
                        },
                        loc: mk_loc(7),
                    },
                    MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(2) },
                        loc: mk_loc(7),
                    },
                ],
            },
            next_val: 3,
        }],
    };
    let (_, tc_ll_corr) = translate_mlir_to_llvm_ir_correlated(&tail_ctx, &tail_mod)?;
    let tc_wasm = lower_mlir_to_wasm(&tail_ctx, &tail_mod)?;
    let (_, tc_wat_corr) = tc_wasm.print_wat_correlated();
    ensure(
        tc_ll_corr.contains_key(&7) && tc_wat_corr.contains_key(&7),
        "tail-call correlated spans in LLVM IR and WAT",
    )?;

    // Build exhaustive synthetic `MlirModule` exercising every `MlirOp`, kernel, and epilogue arm in `native_asm_preview`.
    let mut big_insts = Vec::new();
    for (idx, lit) in [
        "true",
        "false",
        "0x123456789abcdef0",
        "0X0000000000000010",
        "-42",
        "3.5",
        "invalid_lit",
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(20)).unwrap_or(20);
        big_insts.push(MlirInst {
            result: Some((MlirVal(vid), MlirType::I64)),
            op: MlirOp::ArithConstant {
                literal: lit.to_owned(),
            },
            loc: if idx % 2 == 0 { mk_loc(1) } else { None },
        });
    }
    for (idx, (elem, no_na)) in [
        (MlirElemTy::I1, true),
        (MlirElemTy::I8, false),
        (MlirElemTy::I32, true),
        (MlirElemTy::I64, false),
        (MlirElemTy::F64, true),
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(30)).unwrap_or(30);
        big_insts.push(MlirInst {
            result: Some((MlirVal(vid), MlirType::MemRef1D(elem))),
            op: MlirOp::MemRefAlloc {
                len: MlirVal(20),
                elem,
                no_na,
            },
            loc: mk_loc(2),
        });
    }
    big_insts.push(MlirInst {
        result: None,
        op: MlirOp::LinalgFill {
            value: MlirVal(25),
            dst: MlirVal(34),
        },
        loc: mk_loc(3),
    });
    big_insts.push(MlirInst {
        result: Some((MlirVal(40), MlirType::MemRef1D(MlirElemTy::F64))),
        op: MlirOp::LinalgGeneric1D {
            kernel: ElementalKernelOp::Add,
            elem: MlirElemTy::F64,
            inputs: vec![MlirVal(34), MlirVal(34)],
            output: MlirVal(34),
            tile_size: Some(64),
        },
        loc: mk_loc(4),
    });
    big_insts.push(MlirInst {
        result: None,
        op: MlirOp::LinalgGeneric1D {
            kernel: ElementalKernelOp::Add,
            elem: MlirElemTy::I32,
            inputs: vec![MlirVal(32), MlirVal(32)],
            output: MlirVal(32),
            tile_size: None,
        },
        loc: None,
    });
    let f64_vty = MlirType::Vector {
        lanes: 4,
        elem: MlirElemTy::F64,
    };
    let i32_vty = MlirType::Vector {
        lanes: 8,
        elem: MlirElemTy::I32,
    };
    for (k, arity) in [
        (ElementalKernelOp::Add, 2_usize),
        (ElementalKernelOp::Sub, 2),
        (ElementalKernelOp::Mul, 2),
        (ElementalKernelOp::Div, 2),
        (ElementalKernelOp::Fma, 3),
        (ElementalKernelOp::Fms, 3),
        (ElementalKernelOp::SubAdd, 3),
        (ElementalKernelOp::ScaledMulAdd, 4),
        (ElementalKernelOp::SumSq2, 2),
        (ElementalKernelOp::Sqrt, 1),
    ] {
        big_insts.push(MlirInst {
            result: None,
            op: MlirOp::SimdElementalLoop {
                kernel: k,
                vec_ty: f64_vty,
                inputs: vec![MlirVal(34); arity],
                output: MlirVal(34),
                tile_size: None,
            },
            loc: mk_loc(5),
        });
    }
    for k_i32 in [
        ElementalKernelOp::Add,
        ElementalKernelOp::Sub,
        ElementalKernelOp::Mul,
    ] {
        big_insts.push(MlirInst {
            result: None,
            op: MlirOp::SimdElementalLoop {
                kernel: k_i32,
                vec_ty: i32_vty,
                inputs: vec![MlirVal(32), MlirVal(32)],
                output: MlirVal(32),
                tile_size: None,
            },
            loc: None,
        });
    }
    big_insts.extend([
        MlirInst {
            result: Some((MlirVal(41), MlirType::MemRef2D(MlirElemTy::F64))),
            op: MlirOp::LinalgMatmul {
                lhs: MlirVal(34),
                rhs: MlirVal(34),
            },
            loc: mk_loc(6),
        },
        MlirInst {
            result: Some((MlirVal(42), MlirType::Index)),
            op: MlirOp::MemRefDim {
                buffer: MlirVal(34),
            },
            loc: mk_loc(6),
        },
        MlirInst {
            result: Some((MlirVal(43), MlirType::F64)),
            op: MlirOp::MemRefLoad {
                buffer: MlirVal(34),
                index: MlirVal(20),
            },
            loc: mk_loc(6),
        },
        MlirInst {
            result: None,
            op: MlirOp::MemRefStore {
                value: MlirVal(43),
                buffer: MlirVal(34),
                index: MlirVal(20),
            },
            loc: mk_loc(6),
        },
        MlirInst {
            result: None,
            op: MlirOp::Retain { value: MlirVal(34) },
            loc: mk_loc(7),
        },
        MlirInst {
            result: None,
            op: MlirOp::Release { value: MlirVal(34) },
            loc: mk_loc(7),
        },
        MlirInst {
            result: Some((MlirVal(44), MlirType::MemRef1D(MlirElemTy::F64))),
            op: MlirOp::EnsureUnique { input: MlirVal(34) },
            loc: mk_loc(7),
        },
        MlirInst {
            result: Some((MlirVal(45), MlirType::I64)),
            op: MlirOp::RuntimeCall {
                callee: "rook_rt_many_args".to_owned(),
                args: vec![
                    MlirVal(1),
                    MlirVal(2),
                    MlirVal(3),
                    MlirVal(4),
                    MlirVal(5),
                    MlirVal(6),
                    MlirVal(7),
                ],
            },
            loc: mk_loc(8),
        },
    ]);
    for (idx, (mnem, rty, has_res)) in [
        ("arith.addf", MlirType::F64, true),
        ("arith.subf", MlirType::F64, true),
        ("arith.mulf", MlirType::F64, true),
        ("arith.divf", MlirType::F64, false),
        ("arith.cmpf", MlirType::I1, true),
        ("arith.addi", MlirType::I64, true),
        ("arith.subi", MlirType::I64, true),
        ("arith.muli", MlirType::I64, true),
        ("arith.andi", MlirType::I64, true),
        ("arith.ori", MlirType::I64, false),
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(50)).unwrap_or(50);
        big_insts.push(MlirInst {
            result: has_res.then_some((MlirVal(vid), rty)),
            op: MlirOp::ArithBinary {
                mnemonic: mnem,
                lhs: MlirVal(1),
                rhs: MlirVal(2),
            },
            loc: mk_loc(9),
        });
    }
    for (idx, (umnem, has_res)) in [
        ("math.sqrt", true),
        ("arith.negf", true),
        ("rook.pos", false),
    ]
    .into_iter()
    .enumerate()
    {
        let vid = u32::try_from(idx.saturating_add(65)).unwrap_or(65);
        big_insts.push(MlirInst {
            result: has_res.then_some((MlirVal(vid), MlirType::F64)),
            op: MlirOp::UnaryIntrinsic {
                mnemonic: umnem,
                input: MlirVal(8),
            },
            loc: mk_loc(10),
        });
    }
    // Structured ScfIf, ScfFor (with and without iter_args), ScfWhile (with and without init_args).
    big_insts.extend([
        MlirInst {
            result: Some((MlirVal(70), MlirType::I64)),
            op: MlirOp::ScfIf {
                cond: MlirVal(20),
                then_body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(1)],
                        },
                        loc: mk_loc(11),
                    }],
                },
                else_body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(2)],
                        },
                        loc: mk_loc(12),
                    }],
                },
            },
            loc: mk_loc(11),
        },
        MlirInst {
            result: Some((MlirVal(71), MlirType::I64)),
            op: MlirOp::ScfFor {
                iv: MlirVal(72),
                lower: MlirVal(20),
                upper: MlirVal(21),
                iter_args: vec![(MlirVal(73), MlirVal(1), MlirType::I64)],
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(73)],
                        },
                        loc: mk_loc(13),
                    }],
                },
            },
            loc: mk_loc(13),
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfFor {
                iv: MlirVal(74),
                lower: MlirVal(20),
                upper: MlirVal(21),
                iter_args: Vec::new(),
                body: MlirBlock { insts: Vec::new() },
            },
            loc: None,
        },
        MlirInst {
            result: Some((MlirVal(75), MlirType::I64)),
            op: MlirOp::ScfWhile {
                init_args: vec![(MlirVal(76), MlirVal(1), MlirType::I64)],
                cond_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfCondition {
                            cond: MlirVal(20),
                            args: vec![MlirVal(76)],
                        },
                        loc: mk_loc(14),
                    }],
                },
                body_block: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::ScfYield {
                            values: vec![MlirVal(76)],
                        },
                        loc: mk_loc(15),
                    }],
                },
            },
            loc: mk_loc(14),
        },
        MlirInst {
            result: None,
            op: MlirOp::ScfWhile {
                init_args: Vec::new(),
                cond_block: MlirBlock { insts: Vec::new() },
                body_block: MlirBlock { insts: Vec::new() },
            },
            loc: None,
        },
        // Unbound slot fallback + GPR return
        MlirInst {
            result: None,
            op: MlirOp::FuncReturn {
                value: MlirVal(999),
            },
            loc: mk_loc(16),
        },
    ]);

    // 7 I64 params (1..=7) + 7 F64 params (8..=14) to exercise ABI register spill limits (`<= 6` and `> 6`).
    let mut big_params = Vec::new();
    for pid in 1_u32..=7 {
        big_params.push((MlirVal(pid), MlirType::I64));
    }
    for pid in 8_u32..=14 {
        big_params.push((MlirVal(pid), MlirType::F64));
    }

    let synth_mod = MlirModule {
        target_triple: "x86_64-unknown-linux-gnu".to_owned(),
        funcs: vec![
            MlirFunc {
                sym_name: "all_ops_gpr".to_owned(),
                params: big_params,
                ret_ty: MlirType::I64,
                body: MlirBlock { insts: big_insts },
                next_val: 100,
            },
            MlirFunc {
                sym_name: "ret_f64".to_owned(),
                params: vec![(MlirVal(1), MlirType::F64)],
                ret_ty: MlirType::F64,
                body: MlirBlock {
                    insts: vec![MlirInst {
                        result: None,
                        op: MlirOp::FuncReturn { value: MlirVal(1) },
                        loc: mk_loc(17),
                    }],
                },
                next_val: 2,
            },
            MlirFunc {
                sym_name: "fallthrough_gpr".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::I64,
                body: MlirBlock { insts: Vec::new() },
                next_val: 1,
            },
            MlirFunc {
                sym_name: "fallthrough_f64".to_owned(),
                params: Vec::new(),
                ret_ty: MlirType::F64,
                body: MlirBlock { insts: Vec::new() },
                next_val: 1,
            },
        ],
    };

    let (mlir_s, mlir_sc) = print_mlir_correlated(&synth_mod);
    let (x64_s, x64_sc) = emit_x86_64_asm_preview(&synth_mod)?;
    let (arm_s, arm_sc) = emit_aarch64_asm_preview(&synth_mod)?;
    ensure(
        mlir_s.contains("scf.while")
            && mlir_sc.contains_key(&14)
            && x64_s.contains("vfmadd213pd")
            && x64_s.contains("vmulpd")
            && x64_s.contains("callq\trook_rt_alloc_vec")
            && x64_sc.contains_key(&5)
            && arm_s.contains("fmla\tv")
            && arm_s.contains("bl\t_rook_rt_alloc_vec")
            && arm_sc.contains_key(&5),
        "x86_64 AVX2/FMA and AArch64 NEON instructions and correlations verified",
    )
}
