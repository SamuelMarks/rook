// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! MLIR pass edge-case tests, elemental loop recognition, refcount leak verification, and fused kernels.

use rook_codegen::{
    AotCompiler, ClangToolDriver, CodegenContext, ElementalKernelOp, JitEngine, JitExecOutcome,
    LlvmToolDriver, MlirBlock, MlirDialect, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp,
    MlirType, MlirVal, OptLevel, TargetConfig, build_self_contained_driver_ll, lower_rir_to_mlir,
    print_mlir, run_mlir_passes, translate_mlir_to_llvm_ir, verify_balanced_refcounts,
};
use rook_core::{RDouble, Verified};
use rook_error::{RookResult, ensure};
use rook_rir::{RirModule, parse_rir, verify_rir};
use rook_rt_core::{RtHeap, VecData};
use rook_source::SymbolInterner;
use std::fs;
use std::path::Path;

/// Builds the synthetic `direct_cov` [`MlirModule`] covering `Sub`/`Mul`/`Div`/`Sqrt` `LinalgGeneric1D`,
/// `MemRefLoad`/`Store`, nested `ScfIf`/`ScfFor`/`ScfWhile`, and unterminated function fallthrough.
///
/// # Arguments
/// * `triple` - Target triple string.
///
/// # Returns
/// Synthetic [`MlirModule`].
fn build_direct_cov_mlir_module(triple: &str) -> MlirModule {
    let mut insts = build_direct_cov_head_insts();
    insts.push(build_direct_cov_nested_if());
    MlirModule {
        target_triple: triple.to_owned(),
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
    }
}

/// Builds the flat `MemRefAlloc`, `LinalgGeneric1D`, and `MemRefLoad`/`Store` prefix for `direct_cov`.
///
/// # Returns
/// Prefix instruction vector.
fn build_direct_cov_head_insts() -> Vec<MlirInst> {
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
    insts
}

/// Builds the nested `ScfIf` containing `ScfFor` and `ScfWhile` early-return regions for `direct_cov`.
///
/// # Returns
/// Nested [`MlirInst`].
fn build_direct_cov_nested_if() -> MlirInst {
    MlirInst {
        result: Some((MlirVal(15), MlirType::MemRef1D(MlirElemTy::F64))),
        op: MlirOp::ScfIf {
            cond: MlirVal(1),
            then_body: MlirBlock {
                insts: vec![MlirInst {
                    result: None,
                    op: MlirOp::FuncReturn { value: MlirVal(3) },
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
                                        cond: MlirVal(3),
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
    }
}

/// Exercises MLIR pass edge cases, elemental loop recognition, refcount leak rejection, and dialect errors.
///
/// # Returns
/// `Ok(())` when all pass & error contracts hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn mlir_passes_elemental_recognition_and_error_contracts_cover_all_branches() -> RookResult<()> {
    let ctx_scalar = CodegenContext::new(TargetConfig::host(), OptLevel::O1)?;
    let ctx_vec = CodegenContext::new(TargetConfig::host(), OptLevel::O2)?;
    let m_direct = build_direct_cov_mlir_module(&ctx_vec.target.triple);

    let scalar_mlir = run_mlir_passes(&ctx_scalar, &m_direct)?;
    let _ = print_mlir(&scalar_mlir);
    let ir_scalar = translate_mlir_to_llvm_ir(&ctx_scalar, &scalar_mlir)?;
    let vec_mlir = run_mlir_passes(&ctx_vec, &m_direct)?;
    let _ = print_mlir(&vec_mlir);
    let ir_vec = translate_mlir_to_llvm_ir(&ctx_vec, &vec_mlir)?;

    let clang = ClangToolDriver::default();
    let _ = clang.ir_to_assembly(&ir_scalar, OptLevel::O0)?;
    let _ = clang.ir_to_assembly(&ir_vec, OptLevel::O2)?;

    let (sq_rir, sq_int) = verify_sqrt_and_lit_elemental_lowering(&ctx_vec)?;
    verify_negative_elemental_and_fusion_edges(&ctx_vec)?;
    verify_refcount_leak_rejection(&ctx_vec, &m_direct)?;
    verify_cfg_br_and_missing_dialect_errors(&ctx_vec, &sq_rir, &sq_int, &m_direct)
}

/// Verifies `sqrt` elemental recognition and lowers `01_versioned_fast_slow_elemental.rir`.
///
/// # Arguments
/// * `ctx_vec` - Vectorizing [`CodegenContext`].
///
/// # Returns
/// `(Verified<RirModule>, SymbolInterner)` for subsequent dialect-error checks.
///
/// # Errors
/// Propagates RIR parse/verify or MLIR lowering errors.
fn verify_sqrt_and_lit_elemental_lowering(
    ctx_vec: &CodegenContext,
) -> RookResult<(Verified<RirModule>, SymbolInterner)> {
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
    let sq_mlir = run_mlir_passes(ctx_vec, &lower_rir_to_mlir(ctx_vec, &sq_rir, &sq_int)?)?;
    ensure(
        print_mlir(&sq_mlir).contains("math.sqrt : vector<4xf64>"),
        "SIMD sqrt",
    )?;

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
        ctx_vec,
        &lower_rir_to_mlir(ctx_vec, &rir_lit_ver, &rir_lit_int)?,
    )?;
    Ok((sq_rir, sq_int))
}

/// Exercises `recognize_elemental_for_loop` negative cases and `fuse_linalg_elementwise` arity edges.
///
/// # Arguments
/// * `ctx_vec` - Vectorizing [`CodegenContext`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates lowering or translation errors.
fn verify_negative_elemental_and_fusion_edges(ctx_vec: &CodegenContext) -> RookResult<()> {
    let neg_loops_rir = concat!(
        "rir.module {\n",
        "  rir.func #fn1 \"neg_loops\" -> !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> purity=closed_well_behaved {\n",
        "  ^bb1(%v1 : !rir.vec_box<f64, rank(1), borrowed, no_na=true, obj=false, attrs=false>, %v2 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>, %v3 : !rir.f64):\n",
        "    %v4 : !rir.index = rir.const_index 1\n",
        "    %v10 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v2) {\n",
        "    ^bb2(%v5 : !rir.index, %v6 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v7 : !rir.f64 = rir.vec_load_unboxed %v1[%v4]\n      rir.yield (%v6)\n    }\n",
        "    %v11 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v10) {\n",
        "    ^bb3(%v12 : !rir.index, %v13 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v14 : !rir.f64 = rir.vec_load_unboxed %v13[%v12]\n      rir.yield (%v13)\n    }\n",
        "    %v15 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v11) {\n",
        "    ^bb4(%v16 : !rir.index, %v17 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v18 : !rir.f64 = rir.unboxed_arith add %v3, %v3 checked_i32=false\n      rir.yield (%v17)\n    }\n",
        "    %v19 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v15) {\n",
        "    ^bb5(%v20 : !rir.index, %v21 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v22 : !rir.f64 = rir.vec_load_unboxed %v1[%v20]\n      %v23 : !rir.f64 = rir.unboxed_arith add %v22, %v3 checked_i32=false\n      rir.yield (%v21)\n    }\n",
        "    %v24 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v19) {\n",
        "    ^bb6(%v25 : !rir.index, %v26 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v27 : !rir.f64 = rir.unboxed_math sqrt %v3\n      rir.yield (%v26)\n    }\n",
        "    %v28 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v24) {\n",
        "    ^bb7(%v29 : !rir.index, %v30 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      rir.vec_store_unboxed %v30[%v4] <- %v3\n      rir.yield (%v30)\n    }\n",
        "    %v31 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v28) {\n",
        "    ^bb8(%v32 : !rir.index, %v33 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      rir.vec_store_unboxed %v2[%v32] <- %v3\n      rir.yield (%v33)\n    }\n",
        "    %v34 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v31) {\n",
        "    ^bb9(%v35 : !rir.index, %v36 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      rir.yield (%v2)\n    }\n",
        "    %v40 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v34) {\n",
        "    ^bb10(%v41 : !rir.index, %v42 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v43 : !rir.f64 = rir.vec_load_unboxed %v1[%v41]\n      %v44 : !rir.f64 = rir.unboxed_arith sub %v43, %v43 checked_i32=false\n      rir.vec_store_unboxed %v42[%v41] <- %v44\n      rir.yield (%v42)\n    }\n",
        "    %v45 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v40) {\n",
        "    ^bb11(%v46 : !rir.index, %v47 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v48 : !rir.f64 = rir.vec_load_unboxed %v1[%v46]\n      %v49 : !rir.f64 = rir.unboxed_arith div %v48, %v48 checked_i32=false\n      rir.vec_store_unboxed %v47[%v46] <- %v49\n      rir.yield (%v47)\n    }\n",
        "    %v50 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false> = rir.scf.for %v4 to %v4 iter_args(%v45) {\n",
        "    ^bb12(%v51 : !rir.index, %v52 : !rir.vec_box<f64, rank(1), unique, no_na=true, obj=false, attrs=false>):\n",
        "      %v53 : !rir.index = rir.const_index 9\n      rir.yield (%v52)\n    }\n",
        "    rir.return %v50\n  }\n}\n",
    );
    let mut nl_int = SymbolInterner::new();
    let nl_ver = verify_rir(parse_rir(neg_loops_rir, &mut nl_int)?)?;
    let mut nl_mlir = lower_rir_to_mlir(ctx_vec, &nl_ver, &nl_int)?;
    if let Some(f0) = nl_mlir.funcs.first_mut() {
        f0.body.insts.splice(
            0..0,
            [
                MlirInst {
                    result: None,
                    op: MlirOp::ArithConstant {
                        literal: "0".to_owned(),
                    },
                    loc: None,
                },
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
            ],
        );
    }
    let nl_opt = run_mlir_passes(ctx_vec, &nl_mlir)?;
    let _ = translate_mlir_to_llvm_ir(ctx_vec, &nl_opt)?;
    Ok(())
}

/// Verifies unbalanced `Retain`/`Release` leak rejection across flat and nested `scf` regions.
///
/// # Arguments
/// * `ctx_vec` - [`CodegenContext`].
/// * `m_direct` - Baseline [`MlirModule`].
///
/// # Returns
/// `Ok(())` when every leaky block is rejected.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_refcount_leak_rejection(
    ctx_vec: &CodegenContext,
    m_direct: &MlirModule,
) -> RookResult<()> {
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
    let leaky = MlirBlock {
        insts: vec![MlirInst {
            result: None,
            op: MlirOp::Retain { value: MlirVal(1) },
            loc: None,
        }],
    };
    ensure(
        run_mlir_passes(ctx_vec, &leaky_mod).is_err() && verify_balanced_refcounts(&leaky).is_err(),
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
    Ok(())
}

/// Verifies multi-block CFG `rir.br` lowering, zero-result `scf` regions, and missing-dialect errors.
///
/// # Arguments
/// * `ctx_vec` - Vectorizing [`CodegenContext`].
/// * `sq_rir` - Verified `sqrt` [`RirModule`].
/// * `sq_int` - [`SymbolInterner`] for `sq_rir`.
/// * `m_direct` - Direct [`MlirModule`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_cfg_br_and_missing_dialect_errors(
    ctx_vec: &CodegenContext,
    sq_rir: &Verified<RirModule>,
    sq_int: &SymbolInterner,
    m_direct: &MlirModule,
) -> RookResult<()> {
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
    let mut cfg_mlir = lower_rir_to_mlir(ctx_vec, &cfg_rir, &cfg_int)?;
    if let Some(f0) = cfg_mlir.funcs.first_mut() {
        f0.body.insts.splice(
            0..0,
            [
                MlirInst {
                    result: Some((MlirVal(70), MlirType::I1)),
                    op: MlirOp::ArithConstant {
                        literal: "true".to_owned(),
                    },
                    loc: None,
                },
                MlirInst {
                    result: Some((MlirVal(71), MlirType::SexpStruct)),
                    op: MlirOp::ArithConstant {
                        literal: "null".to_owned(),
                    },
                    loc: None,
                },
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
                MlirInst {
                    result: None,
                    op: MlirOp::ScfWhile {
                        init_args: vec![],
                        cond_block: MlirBlock::default(),
                        body_block: MlirBlock::default(),
                    },
                    loc: None,
                },
            ],
        );
    }
    let _ = translate_mlir_to_llvm_ir(ctx_vec, &cfg_mlir)?;
    verify_missing_dialect_errors(ctx_vec, sq_rir, sq_int, m_direct)
}

/// Checks missing-dialect and empty-module rejection paths across MLIR lowering, passes, and LLVM IR translation.
///
/// # Arguments
/// * `ctx_vec` - Full [`CodegenContext`].
/// * `sq_rir` - Sample [`Verified<RirModule>`].
/// * `sq_int` - [`SymbolInterner`].
/// * `m_direct` - Direct [`MlirModule`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_missing_dialect_errors(
    ctx_vec: &CodegenContext,
    sq_rir: &Verified<RirModule>,
    sq_int: &SymbolInterner,
    m_direct: &MlirModule,
) -> RookResult<()> {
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
    let no_vec = CodegenContext::with_dialects(
        vec![MlirDialect::Func, MlirDialect::Llvm],
        TargetConfig::host(),
        OptLevel::O2,
    )?;
    let no_llvm = CodegenContext::with_dialects(
        vec![MlirDialect::Func, MlirDialect::Vector],
        TargetConfig::host(),
        OptLevel::O1,
    )?;
    ensure(
        lower_rir_to_mlir(&no_linalg, sq_rir, sq_int).is_err()
            && run_mlir_passes(&no_vec, m_direct).is_err()
            && run_mlir_passes(&no_llvm, m_direct).is_err()
            && translate_mlir_to_llvm_ir(
                ctx_vec,
                &MlirModule {
                    target_triple: "arm64-apple-macosx14.0.0".to_owned(),
                    funcs: vec![],
                },
            )
            .is_err(),
        "missing dialect and empty MlirModule errors",
    )
}

/// Tests AOT `@ROOK_NATIVE_KERNELS` descriptor extraction and `format_llvm_byte_string` escaping.
///
/// # Returns
/// `Ok(())` when all descriptor extraction and byte-string escaping assertions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase_2_aot_native_kernel_descriptors_and_byte_escaping_cover_all_branches() -> RookResult<()> {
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
    )
}

/// Builds the synthetic [`MlirModule`] exercising `Fms`, `SubAdd`, `ScaledMulAdd`, and `SumSq2` fusion.
///
/// # Arguments
/// * `triple` - Target triple string.
///
/// # Returns
/// Synthetic [`MlirModule`].
fn build_fused_ops_suite_mlir_module(triple: &str) -> MlirModule {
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
    MlirModule {
        target_triple: triple.to_owned(),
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
                    mk_generic(20, ElementalKernelOp::Sub, vec![MlirVal(1)], 0),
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
                    mk_generic(10, ElementalKernelOp::Mul, vec![MlirVal(1), MlirVal(2)], 0),
                    mk_generic(11, ElementalKernelOp::Sub, vec![MlirVal(10), MlirVal(3)], 0),
                    mk_generic(12, ElementalKernelOp::Sub, vec![MlirVal(1), MlirVal(2)], 0),
                    mk_generic(13, ElementalKernelOp::Add, vec![MlirVal(12), MlirVal(3)], 0),
                    mk_generic(14, ElementalKernelOp::Mul, vec![MlirVal(0), MlirVal(1)], 0),
                    mk_generic(15, ElementalKernelOp::Mul, vec![MlirVal(14), MlirVal(2)], 0),
                    mk_generic(16, ElementalKernelOp::Add, vec![MlirVal(15), MlirVal(3)], 0),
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
    }
}

/// Tests Phase 2 fused `ElementalKernelOp` variants (`Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`)
/// across MLIR fusion, native assembly emission, and JIT SIMD fast-path execution.
///
/// # Returns
/// `Ok(())` when all 4 fused ops fuse, compile, and execute cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase_2_fused_elemental_kernels_mlir_asm_and_jit_cover_all_branches() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let mlir_mod = build_fused_ops_suite_mlir_module(&ctx.target.triple);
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
    let (_, vec_a) = heap.alloc_vec(VecData::Double(vals.clone()));
    let (_, vec_b) = heap.alloc_vec(VecData::Double(vals.clone()));
    let (_, vec_c) = heap.alloc_vec(VecData::Double(vals.clone()));
    let (_, vec_d) = heap.alloc_vec(VecData::Double(vals));
    for (op, ins) in [
        (ElementalKernelOp::Fms, &[vec_a, vec_b, vec_c][..]),
        (ElementalKernelOp::SubAdd, &[vec_a, vec_b, vec_c][..]),
        (
            ElementalKernelOp::ScaledMulAdd,
            &[vec_a, vec_b, vec_c, vec_d][..],
        ),
        (ElementalKernelOp::SumSq2, &[vec_a, vec_b][..]),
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
