// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `JitEngine` runtime symbol registration, compilation cache, fast/slow execution, and shadowing invalidation tests.

use rook_codegen::{
    CodegenContext, ElementalKernelOp, JitCompiledModule, JitEngine, JitExecOutcome, MlirDialect,
    OptLevel, RuntimeSymbol, TargetConfig,
};
use rook_core::{RDouble, RInteger, RRaw, Unverified};
use rook_error::{RookResult, ensure};
use rook_rir::{RirModule, parse_rir, verify_rir};
use rook_rt_core::{
    RefCountWord, RtHeap, Sexp, SexpTag, VecData, VecElemKind, VecFlags, VecHeader, VecId,
};
use rook_source::SymbolInterner;

/// Invokes every callable [`RuntimeSymbol`] variant registered in `jit` and checks its output.
///
/// # Arguments
/// * `jit` - [`JitEngine`] with default `rook-rt` symbols registered.
///
/// # Returns
/// `Ok(())` when every registered symbol pointer executes cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_jit_registered_runtime_symbols(jit: &JitEngine) -> RookResult<()> {
    ensure(
        jit.registered_symbol_count() >= 25 && jit.lookup_runtime_symbol("no_such_sym").is_none(),
        "rook-rt symbols registered and unknown sym returns None",
    )?;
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
    verify_jit_numeric_runtime_symbols(jit)
}

/// Invokes numeric scalar [`RuntimeSymbol`] helpers (`f64`, `i32`, NA bit predicates) registered in `jit`.
///
/// # Arguments
/// * `jit` - [`JitEngine`] under test.
///
/// # Returns
/// `Ok(())` when all scalar symbol trampolines validate.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_jit_numeric_runtime_symbols(jit: &JitEngine) -> RookResult<()> {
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
    Ok(())
}

/// Exercises `execute_simd_elemental` across all `f64`/`i32` fast paths and every `DeoptimizedToDynamic` guard.
///
/// # Arguments
/// * `jit` - Mutable [`JitEngine`].
/// * `unit_e0` - Epoch-0 [`JitCompiledModule`].
/// * `heap` - Mutable [`RtHeap`].
///
/// # Returns
/// Pair `(vf1, vf2)` of `f64` vectors for subsequent shadowing invalidation assertions.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_jit_fast_paths_and_deopt_guards(
    jit: &mut JitEngine,
    unit_e0: &JitCompiledModule,
    heap: &mut RtHeap,
) -> RookResult<(Sexp, Sexp)> {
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
                jit.execute_simd_elemental(unit_e0, fk, &[vf1, vf2, vf1], heap),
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
                jit.execute_simd_elemental(unit_e0, ik, &[vi1, vi2], heap),
                JitExecOutcome::FastPath(_)
            ),
            "i32 fast path",
        )?;
    }

    verify_jit_elemental_deopt_cases(jit, unit_e0, heap, vf1, vi1)?;
    Ok((vf1, vf2))
}

/// Verifies every `DeoptimizedToDynamic` guard in `JitEngine::execute_simd_elemental`.
///
/// # Arguments
/// * `jit` - Mutable [`JitEngine`].
/// * `unit_e0` - Compiled module.
/// * `heap` - Mutable [`RtHeap`].
/// * `vf1` - Sample `f64` vector.
/// * `vi1` - Sample `i32` vector.
///
/// # Returns
/// `Ok(())` when every invalid or mixed argument slice deoptimizes cleanly.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_jit_elemental_deopt_cases(
    jit: &mut JitEngine,
    unit_e0: &JitCompiledModule,
    heap: &mut RtHeap,
    vf1: Sexp,
    vi1: Sexp,
) -> RookResult<()> {
    let (_, v_na) = heap.alloc_vec(VecData::Double(vec![RDouble::NA]));
    let mut obj_s = vf1;
    obj_s.flags.set_is_object(true);
    let mut nonvec_no_na = Sexp::int(RInteger::ONE);
    nonvec_no_na.flags.set_no_na(true);
    let dead_no_na = Sexp::vector(
        VecId::from_zero_index(999).unwrap_or(VecId::MIN),
        VecFlags::new(true, false),
    );
    let (_, v_raw) = heap.alloc_vec(VecData::Raw(vec![RRaw::ZERO]));
    let (_, vf_len1) = heap.alloc_vec(VecData::Double(vec![RDouble::from_f64(-1.0)]));
    let (_, vi_max) = heap.alloc_vec(VecData::Int(vec![RInteger::MAX_FINITE]));

    for (op, args) in [
        (ElementalKernelOp::Add, &[][..]),
        (ElementalKernelOp::Add, &[v_na][..]),
        (ElementalKernelOp::Add, &[obj_s][..]),
        (ElementalKernelOp::Add, &[nonvec_no_na][..]),
        (ElementalKernelOp::Add, &[dead_no_na][..]),
        (ElementalKernelOp::Add, &[v_raw][..]),
        (ElementalKernelOp::Add, &[vf1, nonvec_no_na][..]),
        (ElementalKernelOp::Add, &[vf1, dead_no_na][..]),
        (ElementalKernelOp::Add, &[vf1, vi1][..]),
        (ElementalKernelOp::Add, &[vf1, vf_len1][..]),
        (ElementalKernelOp::Sqrt, &[vf_len1][..]),
        (ElementalKernelOp::Add, &[vi1, nonvec_no_na][..]),
        (ElementalKernelOp::Add, &[vi1, dead_no_na][..]),
        (ElementalKernelOp::Add, &[vi1, vf1][..]),
        (ElementalKernelOp::Add, &[vi1, vi_max][..]),
        (ElementalKernelOp::Add, &[vi_max, vi_max][..]),
        (ElementalKernelOp::Div, &[vi_max, vi_max][..]),
    ] {
        ensure(
            matches!(
                jit.execute_simd_elemental(unit_e0, op, args, heap),
                JitExecOutcome::DeoptimizedToDynamic { .. }
            ),
            "elemental guard deoptimizes cleanly",
        )?;
    }
    Ok(())
}

/// Tests `JitEngine` runtime symbol registration, caching, `base_guard_epoch` speculative invalidation,
/// and missing-dialect error propagation.
///
/// # Returns
/// `Ok(())` when all JIT symbol, cache, and invalidation invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn jit_engine_registers_symbols_caches_and_invalidates_on_shadowing() -> RookResult<()> {
    let ctx = CodegenContext::new(TargetConfig::host(), OptLevel::O3)?;
    let mut jit = JitEngine::new(ctx);
    verify_jit_registered_runtime_symbols(&jit)?;

    let mut heap = RtHeap::new();
    let mut interner = SymbolInterner::new();
    let empty_rir = verify_rir(Unverified::new(RirModule::new()))?;
    ensure(
        jit.compile_module(&empty_rir, &interner, &heap).is_err(),
        "empty RIR err",
    )?;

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

    let vf_pair: [_; 2] =
        verify_jit_fast_paths_and_deopt_guards(&mut jit, &unit_e0, &mut heap)?.into();

    heap.envs
        .define(heap.envs.global_env, plus_sym, Sexp::NULL)?;
    ensure(
        matches!(
            jit.execute_simd_elemental(&unit_e0, ElementalKernelOp::Add, &vf_pair, &mut heap),
            JitExecOutcome::DeoptimizedToDynamic { .. }
        ),
        "shadowed '+' invalidates unit_e0",
    )?;
    let unit_e1 = jit.compile_module(&rir, &interner, &heap)?;
    ensure(
        unit_e1.compiled_guard_epoch == 1 && jit.invalidation_count == 2,
        "recompiled at epoch 1",
    )?;

    let ctx_no_linalg =
        CodegenContext::with_dialects(vec![MlirDialect::Func], TargetConfig::host(), OptLevel::O2)?;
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
    let mut jit_bad_lower = JitEngine::new(ctx_no_linalg);
    let mut jit_bad_passes = JitEngine::new(ctx_no_llvm);
    ensure(
        jit_bad_lower
            .compile_module(&rir, &interner, &heap)
            .is_err()
            && jit_bad_passes
                .compile_module(&rir, &interner, &heap)
                .is_err(),
        "missing dialect errors propagate through JitEngine::compile_module",
    )
}
