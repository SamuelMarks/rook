// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `JitKernelBridge`, `PureRustWasmJitBackend`, and `extern "C"` SIMD `f64` trampoline tests.

use rook_codegen::jit::{
    rook_jit_simd_f64_add, rook_jit_simd_f64_div, rook_jit_simd_f64_fma, rook_jit_simd_f64_fms,
    rook_jit_simd_f64_mul, rook_jit_simd_f64_recurrence_step, rook_jit_simd_f64_reduce_max,
    rook_jit_simd_f64_reduce_min, rook_jit_simd_f64_reduce_prod, rook_jit_simd_f64_reduce_sum,
    rook_jit_simd_f64_sqrt, rook_jit_simd_f64_sub, rook_jit_simd_f64_sub_add,
    rook_jit_simd_f64_sum_sq2,
};
use rook_codegen::{
    CodegenContext, CompiledJitKernel, ElementalKernelOp, JitCompiledModule, JitEngine,
    JitExecOutcome, JitExecutionPort, JitKernelKind, JitReduceOp, MlirBlock, MlirElemTy, MlirFunc,
    MlirInst, MlirModule, MlirOp, MlirType, MlirVal, OptLevel, PureRustWasmJitBackend,
    TargetConfig, codegen_err,
};
use rook_core::{RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_rir::{parse_rir, verify_rir};
use rook_rt_core::abi::{
    NativeKernelSig, NativeParamAbi, NativeRetAbi, alloc_f64_kernel_buf_from_f64, rook_rt_release,
    take_f64_kernel_buf_to_rdouble,
};
use rook_rt_core::{RtHeap, Sexp, SexpTag, VecData, VecFlags, VecId};
use rook_source::SymbolInterner;

/// Builds a synthetic `RuntimeCall` [`MlirInst`] targeting `callee`.
///
/// # Arguments
/// * `callee` - Runtime function symbol name.
///
/// # Returns
/// [`MlirInst`] calling `callee` with `%m1`.
fn mk_rt_call(callee: &str) -> MlirInst {
    MlirInst {
        result: Some((MlirVal(90), MlirType::SexpStruct)),
        op: MlirOp::RuntimeCall {
            callee: callee.to_owned(),
            args: vec![MlirVal(1)],
        },
        loc: None,
    }
}

/// Builds a synthetic `SexpStruct`-returning [`MlirFunc`] with `arity` parameters and `insts`.
///
/// # Arguments
/// * `name` - Function symbol name.
/// * `arity` - Parameter count.
/// * `insts` - Body instructions before trailing `FuncReturn`.
///
/// # Returns
/// Constructed [`MlirFunc`].
fn mk_sexp_fn(name: &str, arity: u32, mut insts: Vec<MlirInst>) -> MlirFunc {
    let params = (1..=arity)
        .map(|i| (MlirVal(i), MlirType::SexpStruct))
        .collect();
    insts.push(MlirInst {
        result: None,
        op: MlirOp::FuncReturn { value: MlirVal(1) },
        loc: None,
    });
    MlirFunc {
        sym_name: name.to_owned(),
        params,
        ret_ty: MlirType::SexpStruct,
        next_val: 100,
        body: MlirBlock { insts },
    }
}

/// Builds the structural MLIR functions (`LinalgMatmul`, `ScfFor`, `ScfWhile`, `ScfIf`, `SimdElementalLoop`)
/// for `classify_mlir_func_for_jit` coverage.
///
/// # Returns
/// Vector of structural [`MlirFunc`] test cases.
fn build_structural_jit_bridge_funcs() -> Vec<MlirFunc> {
    let mut funcs = vec![
        mk_sexp_fn("main", 1, vec![mk_rt_call("rook_rt_call_sqrt")]),
        mk_sexp_fn("lambda_0", 1, vec![mk_rt_call("rook_rt_call_sqrt")]),
        mk_sexp_fn("arity0", 0, vec![]),
        mk_sexp_fn("arity4", 4, vec![]),
        mk_sexp_fn(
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
        mk_sexp_fn(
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
                MlirInst {
                    result: None,
                    op: MlirOp::ScfIf {
                        cond: MlirVal(1),
                        then_body: MlirBlock::default(),
                        else_body: MlirBlock::default(),
                    },
                    loc: None,
                },
            ],
        ),
        mk_sexp_fn(
            "disqualified_after_match",
            1,
            vec![
                mk_rt_call("rook_rt_call_sqrt"),
                mk_rt_call("rook_rt_arbitrary_side_effect"),
            ],
        ),
    ];
    append_simd_structural_jit_bridge_funcs(&mut funcs);
    funcs
}

/// Appends arity-2/3 `LinalgMatmul`, `ScfFor`, `ScfWhile`, and `SimdElementalLoop` structural cases.
///
/// # Arguments
/// * `funcs` - Mutable function list.
fn append_simd_structural_jit_bridge_funcs(funcs: &mut Vec<MlirFunc>) {
    let vec_ty = MlirType::Vector {
        lanes: 2,
        elem: MlirElemTy::F64,
    };
    funcs.extend([
        mk_sexp_fn(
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
        mk_sexp_fn(
            "for_rec2",
            2,
            vec![MlirInst {
                result: None,
                op: MlirOp::ScfFor {
                    iv: MlirVal(3),
                    lower: MlirVal(1),
                    upper: MlirVal(2),
                    iter_args: vec![],
                    body: MlirBlock::default(),
                },
                loc: None,
            }],
        ),
        mk_sexp_fn(
            "while_rec2",
            2,
            vec![MlirInst {
                result: None,
                op: MlirOp::ScfWhile {
                    init_args: vec![],
                    cond_block: MlirBlock::default(),
                    body_block: MlirBlock::default(),
                },
                loc: None,
            }],
        ),
        mk_sexp_fn(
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
                        else_body: MlirBlock::default(),
                    },
                    loc: None,
                },
            ],
        ),
        mk_sexp_fn(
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
    ]);
}

/// Appends arity-1, arity-2, and arity-3 runtime-call classification test functions to `funcs`.
///
/// # Arguments
/// * `funcs` - Mutable function list.
fn append_runtime_call_jit_bridge_funcs(funcs: &mut Vec<MlirFunc>) {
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
        funcs.push(mk_sexp_fn(&format!("rt1_{idx}"), 1, vec![mk_rt_call(sym)]));
    }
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
        funcs.push(mk_sexp_fn(&format!("rt2_{idx}"), 2, vec![mk_rt_call(sym)]));
    }
    for (name, syms) in [
        (
            "rt3_fma_slow",
            &["rook_rt_slow__star_", "rook_rt_slow__plus_"][..],
        ),
        (
            "rt3_fma_call",
            &["rook_rt_call__star_", "rook_rt_call__plus_"][..],
        ),
        (
            "rt3_fms_slow",
            &["rook_rt_call__star_", "rook_rt_slow__minus_"][..],
        ),
        (
            "rt3_fms_call",
            &["rook_rt_call__star_", "rook_rt_call__minus_"][..],
        ),
        ("rt3_no_prior_mul", &["rook_rt_fast_guard_x"][..]),
        (
            "rt3_mul_then_guard",
            &["rook_rt_call__star_", "rook_rt_fast_guard_x"][..],
        ),
    ] {
        let body = syms.iter().map(|s| mk_rt_call(s)).collect();
        funcs.push(mk_sexp_fn(name, 3, body));
    }
}

/// Verifies `JitEngine::compile_and_bridge` and `JitEngine::build_kernel_bridge` across all 24 eligible
/// and 9 non-eligible MLIR kernel patterns.
///
/// # Returns
/// `Ok(())` when bridge classification and empty-module handling succeed.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase2_jit_kernel_bridge_classifies_all_eligible_mlir_kernels() -> RookResult<()> {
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
    let heap = RtHeap::new();
    let mut interner = SymbolInterner::new();
    let empty_rir = verify_rir(parse_rir("rir.module {\n}\n", &mut interner)?)?;
    let empty_bridge = jit.compile_and_bridge(&empty_rir, &interner, &heap, 0);
    ensure(
        empty_bridge.kernels.is_empty()
            && empty_bridge.native_entries.is_empty()
            && empty_bridge.wasm_backend.is_none(),
        "empty RirModule yields default empty JitKernelBridge",
    )?;

    let mut funcs = build_structural_jit_bridge_funcs();
    append_runtime_call_jit_bridge_funcs(&mut funcs);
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
        "all 24 eligible MLIR kernels bridged and non-eligible skipped",
    )
}

/// Verifies `PureRustWasmJitBackend::execute_kernel` across all 4 `JitKernelKind`s and all deopt paths.
///
/// # Returns
/// `Ok(())` when every fast-path and guard-deopt branch executes cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase2_pure_rust_wasm_jit_backend_executes_and_deoptimizes_cleanly() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let mut jit = JitEngine::new(ctx);
    let mut heap = RtHeap::new();
    let mut interner = SymbolInterner::new();
    let valid_rir = verify_rir(parse_rir(
        "rir.module {\n  rir.func #fn1 \"k\" -> !rir.f64 purity=closed_well_behaved {\n  ^bb1(%v1 : !rir.f64):\n    rir.return %v1\n  }\n}\n",
        &mut interner,
    )?)?;
    let mut wasm_backend = jit
        .compile_and_bridge(&valid_rir, &interner, &heap, 0)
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
    let k_elem = mk_ck(
        "k_elem",
        2,
        JitKernelKind::SimdElemental(ElementalKernelOp::Add),
    );
    verify_wasm_jit_top_level_guards(&wasm_backend, &k_elem, d2, &mut heap)?;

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
    verify_wasm_jit_inner_deopt_guards(&wasm_backend, &sig1, d2, d4, &mut heap)
}

/// Checks top-level epoch, missing-export, arity, object, and NA guards on `PureRustWasmJitBackend`.
///
/// # Arguments
/// * `wasm_backend` - [`PureRustWasmJitBackend`] under test.
/// * `k_elem` - Elemental [`CompiledJitKernel`].
/// * `d2` - Two-element `f64` vector.
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// `Ok(())` when all top-level guards deoptimize cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_wasm_jit_top_level_guards(
    wasm_backend: &PureRustWasmJitBackend,
    k_elem: &CompiledJitKernel,
    d2: Sexp,
    heap: &mut RtHeap,
) -> RookResult<()> {
    heap.envs.base_guard_epoch = 1;
    ensure(
        matches!(
            wasm_backend.execute_kernel(k_elem, 0, &[d2, d2], heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "base_guard_epoch mismatch deopts",
    )?;
    heap.envs.base_guard_epoch = 0;
    let k_unexported = CompiledJitKernel {
        symbol_name: "not_exported".to_owned(),
        arity: 1,
        kind: JitKernelKind::SimdElemental(ElementalKernelOp::Sqrt),
        sig: k_elem.sig.clone(),
        compiled_guard_epoch: 0,
        compiled_s3_epoch: 0,
    };
    let obj_sexp = Sexp::vector(VecId::MIN, VecFlags::new(true, true));
    let na_sexp = Sexp::vector(VecId::MIN, VecFlags::new(false, false));
    ensure(
        matches!(
            wasm_backend.execute_kernel(k_elem, 1, &[d2, d2], heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ) && matches!(
            wasm_backend.execute_kernel(&k_unexported, 0, &[d2], heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ) && matches!(
            wasm_backend.execute_kernel(k_elem, 0, &[d2], heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ) && matches!(
            wasm_backend.execute_kernel(k_elem, 0, &[obj_sexp, d2], heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ) && matches!(
            wasm_backend.execute_kernel(k_elem, 0, &[na_sexp, d2], heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "s3_epoch, export, arity, classed object, and !no_na guards deopt",
    )
}

/// Checks inner reduction, recurrence, and `TiledDgemm` guard deopt paths on `PureRustWasmJitBackend`.
///
/// # Arguments
/// * `wasm_backend` - [`PureRustWasmJitBackend`] under test.
/// * `sig1` - Sample [`NativeKernelSig`].
/// * `d2` - 2-element `f64` vector.
/// * `d4` - 4-element `f64` vector.
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// `Ok(())` when every inner guard deoptimizes cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_wasm_jit_inner_deopt_guards(
    wasm_backend: &PureRustWasmJitBackend,
    sig1: &NativeKernelSig,
    d2: Sexp,
    d4: Sexp,
    heap: &mut RtHeap,
) -> RookResult<()> {
    let mk_ck = |name: &str, arity: u16, kind: JitKernelKind| CompiledJitKernel {
        symbol_name: name.to_owned(),
        arity,
        kind,
        sig: sig1.clone(),
        compiled_guard_epoch: 0,
        compiled_s3_epoch: 0,
    };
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
    let k_sum = mk_ck("k_sum", 1, JitKernelKind::SimdReduction(JitReduceOp::Sum));
    let k_prod = mk_ck("k_prod", 1, JitKernelKind::SimdReduction(JitReduceOp::Prod));
    let k_rec = mk_ck("k_rec", 2, JitKernelKind::VectorRecurrence);
    let k_mm = mk_ck("k_dgemm", 2, JitKernelKind::TiledDgemm);
    let bad_reduce_kern = mk_ck(
        "k_bad_red",
        2,
        JitKernelKind::SimdReduction(JitReduceOp::Sum),
    );
    let bad_recurrence_kern = mk_ck("k_bad_rec", 1, JitKernelKind::VectorRecurrence);
    let k_bad_mm = mk_ck("k_bad_mm", 1, JitKernelKind::TiledDgemm);

    for (ck, args) in [
        (&bad_reduce_kern, &[d2, d2][..]),
        (&k_sum, &[non_vec_no_na][..]),
        (&k_sum, &[bad_vid_sexp][..]),
        (&k_sum, &[int_vec][..]),
        (&k_sum, &[d_empty][..]),
        (&k_prod, &[d_empty][..]),
        (&k_prod, &[d_nan_prod][..]),
        (&bad_recurrence_kern, &[d2][..]),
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
                wasm_backend.execute_kernel(ck, 0, args, heap),
                JitExecOutcome::DeoptimizedToDynamic { .. }
            ),
            "inner reduction/recurrence/DGEMM guard deoptimizes cleanly",
        )?;
    }
    Ok(())
}

/// Verifies all 14 `rook_jit_simd_f64_*` `extern "C"` SIMD trampolines across valid, null, empty, and NaN inputs.
///
/// # Returns
/// `Ok(())` when all 14 trampolines validate and clean up allocated kernel buffers.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn phase2_extern_c_simd_f64_trampolines_cover_all_branches() -> RookResult<()> {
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

    for ptr in [b_pos, b_two, b_three, b_neg, b_zero, b_empty] {
        rook_rt_release(ptr);
    }
    Ok(())
}
