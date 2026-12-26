// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end `R -> Sema -> HLRIR -> RIR -> MLIR -> LLVM IR` lowering tests covering all `RirOp` arms.

use rook_codegen::{
    ClangToolDriver, CodegenContext, LlvmToolDriver, OptLevel, TargetConfig, codegen_err,
    lower_rir_to_mlir, print_mlir, run_mlir_passes, translate_mlir_to_llvm_ir,
};
use rook_core::{
    BlockId, FileId, FuncId, InstId, RComplex, RDouble, RInteger, RLogical, RRaw, RegionId,
    SymbolId, Unresolved, Unverified,
};
use rook_error::{RookResult, ensure};
use rook_hlrir::{
    HlArithOp, HlCallee, HlMathOp, HlReduceKind, HlScalar, HlSubsetKind, HlUnaryOp,
    lower_sema_module, optimize_hlrir,
};
use rook_parser::parse_source;
use rook_rir::{
    RirBlock, RirBlockParam, RirBoxMeta, RirElemTy, RirFunc, RirInst, RirModule, RirOp, RirRegion,
    RirType, ValId, bufferize_hlrir, optimize_rir, verify_rir,
};
use rook_sema::{CowState, ScopePurity, analyze_module};
use rook_source::SymbolInterner;

/// Shared SSA operands and symbol handles used when constructing the synthetic all-ops [`RirModule`].
#[derive(Clone, Copy)]
struct SynthRirRefs {
    /// Entry `f64` vector parameter.
    p_vec_f: ValId,
    /// Entry `i32` vector parameter.
    p_vec_i: ValId,
    /// `f64` 1-D `VecBox` type.
    dbl_vec_ty: RirType,
    /// `i32` 1-D `VecBox` type.
    int_vec_ty: RirType,
    /// Primary `ConstIndex(1)` SSA value.
    v_idx1: ValId,
    /// Duplicate `ConstIndex(1)` SSA value (exercises CSE).
    v_idx1_dup: ValId,
    /// `ConstI1(true)` SSA value.
    v_i1: ValId,
    /// `ConstI32(1)` SSA value.
    int_scalar: ValId,
    /// `ConstF64(NA)` SSA value.
    dbl_scalar: ValId,
    /// Interned `"hello"` symbol.
    sym_s: SymbolId,
    /// Interned `"c"` builtin symbol.
    sym_c: SymbolId,
}

/// Appends one [`RirInst`] to `m` and returns its [`InstId`].
///
/// # Arguments
/// * `m` - Target [`RirModule`].
/// * `res` - Optional `(ValId, RirType)` result pair.
/// * `op` - [`RirOp`] payload.
///
/// # Returns
/// Newly allocated [`InstId`].
///
/// # Errors
/// Returns [`rook_error::RookError`] if `InstId` overflows.
fn push_rir_inst(
    m: &mut RirModule,
    res: Option<(ValId, RirType)>,
    op: RirOp,
) -> RookResult<InstId> {
    let id = InstId::from_zero_index(m.insts.len()).ok_or_else(|| codegen_err("inst id"))?;
    m.insts.push(RirInst {
        id,
        results: res.into_iter().collect(),
        op,
        span: None,
    });
    Ok(id)
}

/// Compiles R programs end-to-end (`R -> Sema -> HLRIR -> RIR -> MLIR -> LLVM IR`) across `-O0`..`-O3`
/// and lowers a synthetic all-ops [`RirModule`] through `clang -x ir`.
///
/// # Returns
/// `Ok(())` when all lowering, optimization, printing, and LLVM IR translation paths pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn end_to_end_rir_to_mlir_passes_and_llvm_ir_cover_all_ops() -> RookResult<()> {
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

    verify_synthetic_rir_all_ops()
}

/// Builds and lowers a synthetic [`RirModule`] covering all `RirOp` / `MlirOp` / `LlvmTy` variants.
///
/// # Returns
/// `Ok(())` when lowered, optimized, printed, and compiled by `clang -x ir -S`.
///
/// # Errors
/// Returns [`rook_error::RookError`] on failure.
fn verify_synthetic_rir_all_ops() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let sym_f = interner.intern("all_ops")?;
    let sym_s = interner.intern("hello")?;
    let sym_c = interner.intern("c")?;

    let mut m = RirModule::new();
    let mut entry_insts = Vec::new();
    let refs = emit_constants_and_allocs(&mut m, &mut entry_insts, sym_s, sym_c)?;
    emit_unboxed_arith_unary_math(&mut m, &mut entry_insts, refs.dbl_scalar, refs.int_scalar)?;
    let v_sexp0 = emit_sexp_ops_and_env(&mut m, &mut entry_insts, &refs)?;
    emit_promise_calls_and_s3(&mut m, &mut entry_insts, &refs, v_sexp0)?;
    finalize_scf_loops_and_func(&mut m, entry_insts, sym_f, &refs, v_sexp0)?;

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

/// Emits scalar constants, `ConstVec`, and `AllocVec` operations into `m` and `entry_insts`.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `sym_s` - Interned string literal symbol.
/// * `sym_c` - Interned `"c"` builtin symbol.
///
/// # Returns
/// Populated [`SynthRirRefs`] bundle.
///
/// # Errors
/// Propagates instruction ID allocation errors.
fn emit_constants_and_allocs(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    sym_s: SymbolId,
    sym_c: SymbolId,
) -> RookResult<SynthRirRefs> {
    let p_vec_f = m.fresh_val();
    let p_vec_i = m.fresh_val();
    let dbl_vec_ty = RirType::VecBox(RirBoxMeta::vector_1d(
        RirElemTy::Double,
        CowState::BorrowedReadOnly,
        true,
    ));
    let int_vec_ty = RirType::VecBox(RirBoxMeta::vector_1d(
        RirElemTy::Int,
        CowState::BorrowedReadOnly,
        true,
    ));
    let v_idx1 = m.fresh_val();
    let v_idx1_dup = m.fresh_val();
    let v_i1 = m.fresh_val();
    let int_scalar = m.fresh_val();
    let dbl_scalar = m.fresh_val();
    for (res, op) in [
        ((v_idx1, RirType::Index), RirOp::ConstIndex(1)),
        ((v_idx1_dup, RirType::Index), RirOp::ConstIndex(1)),
        ((v_i1, RirType::I1), RirOp::ConstI1(true)),
        ((int_scalar, RirType::I32), RirOp::ConstI32(RInteger::ONE)),
        ((dbl_scalar, RirType::F64), RirOp::ConstF64(RDouble::NA)),
    ] {
        entry_insts.push(push_rir_inst(m, Some(res), op)?);
    }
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
        entry_insts.push(push_rir_inst(
            m,
            Some((vs, RirType::Sexp)),
            RirOp::ConstScalar(sc),
        )?);
    }
    let cv_v = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((cv_v, dbl_vec_ty)),
        RirOp::ConstVec {
            elem_ty: RirElemTy::Double,
            elements: vec![HlScalar::Double(RDouble::ONE)],
        },
    )?);
    for et in [RirElemTy::Double, RirElemTy::Raw, RirElemTy::Character] {
        let av = m.fresh_val();
        let bty = RirType::VecBox(RirBoxMeta::vector_1d(et, CowState::UniqueOwned, true));
        entry_insts.push(push_rir_inst(
            m,
            Some((av, bty)),
            RirOp::AllocVec {
                elem_ty: et,
                len: v_idx1_dup,
                no_na: true,
            },
        )?);
    }
    Ok(SynthRirRefs {
        p_vec_f,
        p_vec_i,
        dbl_vec_ty,
        int_vec_ty,
        v_idx1,
        v_idx1_dup,
        v_i1,
        int_scalar,
        dbl_scalar,
        sym_s,
        sym_c,
    })
}

/// Appends unboxed arithmetic, comparison (`I1` and `I32` `zext`), checked `i32`, unary, and math ops.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `dbl_val` - `f64` operand value.
/// * `int_val` - `i32` operand value.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates instruction ID allocation errors.
fn emit_unboxed_arith_unary_math(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    dbl_val: ValId,
    int_val: ValId,
) -> RookResult<()> {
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
        entry_insts.push(push_rir_inst(
            m,
            Some((rf, out_ty_f)),
            RirOp::UnboxedArith {
                op,
                lhs: dbl_val,
                rhs: dbl_val,
                checked_i32: false,
            },
        )?);
        let ri = m.fresh_val();
        let out_ty_i = if op == HlArithOp::Eq {
            RirType::I1
        } else {
            RirType::I32
        };
        entry_insts.push(push_rir_inst(
            m,
            Some((ri, out_ty_i)),
            RirOp::UnboxedArith {
                op,
                lhs: int_val,
                rhs: int_val,
                checked_i32: false,
            },
        )?);
    }
    for (op, operand, checked) in [
        (HlArithOp::Lt, dbl_val, false),
        (HlArithOp::Lt, int_val, false),
        (HlArithOp::Add, int_val, true),
    ] {
        let res_v = m.fresh_val();
        entry_insts.push(push_rir_inst(
            m,
            Some((res_v, RirType::I32)),
            RirOp::UnboxedArith {
                op,
                lhs: operand,
                rhs: operand,
                checked_i32: checked,
            },
        )?);
    }
    emit_unboxed_unary_and_math(m, entry_insts, dbl_val, int_val)
}

/// Appends `UnboxedUnary` and `UnboxedMath` ops onto `entry_insts`.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `dbl_val` - `f64` operand.
/// * `int_val` - `i32` operand.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates ID allocation errors.
fn emit_unboxed_unary_and_math(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    dbl_val: ValId,
    int_val: ValId,
) -> RookResult<()> {
    for uop in [HlUnaryOp::Neg, HlUnaryOp::Plus, HlUnaryOp::Not] {
        let uf = m.fresh_val();
        let ui = m.fresh_val();
        entry_insts.push(push_rir_inst(
            m,
            Some((uf, RirType::F64)),
            RirOp::UnboxedUnary {
                op: uop,
                input: dbl_val,
            },
        )?);
        entry_insts.push(push_rir_inst(
            m,
            Some((ui, RirType::I32)),
            RirOp::UnboxedUnary {
                op: uop,
                input: int_val,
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
        entry_insts.push(push_rir_inst(
            m,
            Some((mf, RirType::F64)),
            RirOp::UnboxedMath {
                op: mop,
                input: dbl_val,
            },
        )?);
    }
    Ok(())
}

/// Appends `BoxSexp`, `VecLen`, `MatMul`, `SeqBoxCreate`, `UnboxVec`, `SlowReduce`, `Transpose`,
/// `Subset`, `Subassign`, and `EnvAlloc`/`Load`/`Store` ops.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `refs` - [`SynthRirRefs`] operands.
///
/// # Returns
/// Boxed `SEXP` [`ValId`] (`v_sexp0`).
///
/// # Errors
/// Propagates instruction ID allocation errors.
fn emit_sexp_ops_and_env(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    refs: &SynthRirRefs,
) -> RookResult<ValId> {
    let v_sexp0 = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((v_sexp0, RirType::Sexp)),
        RirOp::BoxSexp {
            input: refs.p_vec_f,
        },
    )?);
    let v_len_s = m.fresh_val();
    let mm_s = m.fresh_val();
    let seq_v = m.fresh_val();
    let unb_v = m.fresh_val();
    for (res, op) in [
        ((v_len_s, RirType::Index), RirOp::VecLen { input: v_sexp0 }),
        (
            (mm_s, RirType::Sexp),
            RirOp::MatMul {
                lhs: v_sexp0,
                rhs: v_sexp0,
            },
        ),
        (
            (seq_v, RirType::SeqBox),
            RirOp::SeqBoxCreate {
                start: refs.int_scalar,
                end: refs.int_scalar,
                step: refs.int_scalar,
            },
        ),
        (
            (unb_v, refs.dbl_vec_ty),
            RirOp::UnboxVec {
                elem_ty: RirElemTy::Double,
                input: v_sexp0,
            },
        ),
    ] {
        entry_insts.push(push_rir_inst(m, Some(res), op)?);
    }
    for rk in [
        HlReduceKind::Sum,
        HlReduceKind::Prod,
        HlReduceKind::Min,
        HlReduceKind::Max,
        HlReduceKind::Any,
        HlReduceKind::All,
    ] {
        let rv = m.fresh_val();
        entry_insts.push(push_rir_inst(
            m,
            Some((rv, RirType::Sexp)),
            RirOp::SlowReduce {
                kind: rk,
                input: v_sexp0,
                na_rm: true,
            },
        )?);
    }
    emit_subset_and_env_ops(m, entry_insts, refs, v_sexp0)?;
    Ok(v_sexp0)
}

/// Appends `Transpose`, `Subset`, `Subassign`, and `EnvAlloc`/`Load`/`Store` ops.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `refs` - [`SynthRirRefs`] operands.
/// * `v_sexp0` - Boxed `SEXP` operand.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates ID allocation errors.
fn emit_subset_and_env_ops(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    refs: &SynthRirRefs,
    v_sexp0: ValId,
) -> RookResult<()> {
    let tr_v = m.fresh_val();
    let extract_v = m.fresh_val();
    let replace_v = m.fresh_val();
    let env_v = m.fresh_val();
    let env_ld = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((tr_v, refs.dbl_vec_ty)),
        RirOp::Transpose {
            input: refs.p_vec_f,
        },
    )?);
    entry_insts.push(push_rir_inst(
        m,
        Some((extract_v, RirType::Sexp)),
        RirOp::Subset {
            kind: HlSubsetKind::Single,
            base: v_sexp0,
            indices: vec![refs.v_idx1],
        },
    )?);
    entry_insts.push(push_rir_inst(
        m,
        Some((replace_v, RirType::Sexp)),
        RirOp::Subassign {
            kind: HlSubsetKind::Single,
            base: v_sexp0,
            indices: vec![refs.v_idx1],
            value: v_sexp0,
        },
    )?);
    entry_insts.push(push_rir_inst(
        m,
        Some((env_v, RirType::EnvRef)),
        RirOp::EnvAlloc,
    )?);
    entry_insts.push(push_rir_inst(
        m,
        Some((env_ld, RirType::Sexp)),
        RirOp::EnvLoad {
            env: env_v,
            sym: refs.sym_s,
        },
    )?);
    entry_insts.push(push_rir_inst(
        m,
        None,
        RirOp::EnvStore {
            env: env_v,
            sym: refs.sym_s,
            value: v_sexp0,
            is_super: true,
        },
    )?);
    Ok(())
}

/// Appends `PromiseCreate`, `PromiseForce`, `ClosureCreate`, `Call` (`Direct`, `Builtin`, `Indirect`), and `DispatchS3`.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `refs` - [`SynthRirRefs`] operands.
/// * `v_sexp0` - Boxed `SEXP` operand.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates ID allocation errors.
fn emit_promise_calls_and_s3(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    refs: &SynthRirRefs,
    v_sexp0: ValId,
) -> RookResult<()> {
    let prom_y = push_rir_inst(
        m,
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
    entry_insts.push(push_rir_inst(
        m,
        Some((prom_v, RirType::PromiseRef)),
        RirOp::PromiseCreate {
            expr_hint: Some(refs.sym_s),
            body: prom_reg,
        },
    )?);
    let forced_v = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((forced_v, RirType::Sexp)),
        RirOp::PromiseForce { promise: prom_v },
    )?);

    let clos_v = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((clos_v, RirType::ClosureRef)),
        RirOp::ClosureCreate {
            func: FuncId::MIN,
            captures: vec![v_sexp0],
        },
    )?);
    for callee in [
        HlCallee::Direct(FuncId::MIN),
        HlCallee::Builtin(refs.sym_c),
        HlCallee::Indirect(clos_v),
    ] {
        let cv = m.fresh_val();
        entry_insts.push(push_rir_inst(
            m,
            Some((cv, RirType::Sexp)),
            RirOp::Call {
                callee,
                args: vec![v_sexp0],
            },
        )?);
    }
    for ret_ty in [RirType::F64, RirType::Sexp] {
        let cv = m.fresh_val();
        entry_insts.push(push_rir_inst(
            m,
            Some((cv, ret_ty)),
            RirOp::Call {
                callee: HlCallee::Direct(FuncId::MIN),
                args: vec![refs.p_vec_f, refs.p_vec_i],
            },
        )?);
    }
    let s3_v = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((s3_v, RirType::Sexp)),
        RirOp::DispatchS3 {
            generic: refs.sym_c,
            args: vec![v_sexp0],
        },
    )?);
    Ok(())
}

/// Appends non-elemental `ScfFor` and `ScfWhile` loops, `Return`, and the enclosing [`RirFunc`].
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `sym_f` - Function symbol.
/// * `refs` - [`SynthRirRefs`] operands.
/// * `v_sexp0` - Boxed `SEXP` operand.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates ID allocation errors.
fn finalize_scf_loops_and_func(
    m: &mut RirModule,
    mut entry_insts: Vec<InstId>,
    sym_f: SymbolId,
    refs: &SynthRirRefs,
    v_sexp0: ValId,
) -> RookResult<()> {
    let for_out = emit_scf_for_loop(m, &mut entry_insts, refs, v_sexp0)?;
    let cond_param = m.fresh_val();
    let cond_inst = push_rir_inst(
        m,
        None,
        RirOp::Condition {
            cond: refs.v_i1,
            args: vec![cond_param],
        },
    )?;
    let cond_block =
        BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("wc bb"))?;
    m.blocks.push(RirBlock {
        id: cond_block,
        params: vec![RirBlockParam {
            val: cond_param,
            ty: RirType::Sexp,
        }],
        insts: vec![cond_inst],
    });
    let cond_region =
        RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("wc reg"))?;
    m.regions.push(RirRegion {
        id: cond_region,
        blocks: vec![cond_block],
    });

    let (body_param, false_val) = (m.fresh_val(), m.fresh_val());
    let false_inst = push_rir_inst(m, Some((false_val, RirType::I1)), RirOp::ConstI1(false))?;
    let body_yield_inst = push_rir_inst(
        m,
        None,
        RirOp::Yield {
            values: vec![body_param],
        },
    )?;
    let body_block =
        BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("wb bb"))?;
    m.blocks.push(RirBlock {
        id: body_block,
        params: vec![RirBlockParam {
            val: body_param,
            ty: RirType::Sexp,
        }],
        insts: vec![false_inst, body_yield_inst],
    });
    let body_region =
        RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("wb reg"))?;
    m.regions.push(RirRegion {
        id: body_region,
        blocks: vec![body_block],
    });
    let w_out = m.fresh_val();
    entry_insts.push(push_rir_inst(
        m,
        Some((w_out, RirType::Sexp)),
        RirOp::ScfWhile {
            init_args: vec![for_out],
            cond_region,
            body_region,
        },
    )?);
    entry_insts.push(push_rir_inst(m, None, RirOp::Return { value: w_out })?);
    let entry_bb =
        BlockId::from_zero_index(m.blocks.len()).ok_or_else(|| codegen_err("entry bb"))?;
    m.blocks.push(RirBlock {
        id: entry_bb,
        params: vec![
            RirBlockParam {
                val: refs.p_vec_f,
                ty: refs.dbl_vec_ty,
            },
            RirBlockParam {
                val: refs.p_vec_i,
                ty: refs.int_vec_ty,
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
    Ok(())
}

/// Emits the 2-result `ScfFor` loop with `Retain` and `Release` body ops onto `entry_insts`.
///
/// # Arguments
/// * `m` - Mutable [`RirModule`].
/// * `entry_insts` - Entry block instruction list.
/// * `refs` - [`SynthRirRefs`] operands.
/// * `v_sexp0` - Boxed `SEXP` operand.
///
/// # Returns
/// Primary `ScfFor` output [`ValId`].
///
/// # Errors
/// Propagates ID allocation errors.
fn emit_scf_for_loop(
    m: &mut RirModule,
    entry_insts: &mut Vec<InstId>,
    refs: &SynthRirRefs,
    v_sexp0: ValId,
) -> RookResult<ValId> {
    let (for_iv, for_acc, for_acc2, for_c) =
        (m.fresh_val(), m.fresh_val(), m.fresh_val(), m.fresh_val());
    let for_const_inst = push_rir_inst(m, Some((for_c, RirType::Index)), RirOp::ConstIndex(2))?;
    let retain_inst = push_rir_inst(m, None, RirOp::Retain { value: v_sexp0 })?;
    let release_inst = push_rir_inst(m, None, RirOp::Release { value: v_sexp0 })?;
    let for_yield_inst = push_rir_inst(
        m,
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
        insts: vec![for_const_inst, retain_inst, release_inst, for_yield_inst],
    });
    let for_reg =
        RegionId::from_zero_index(m.regions.len()).ok_or_else(|| codegen_err("for reg"))?;
    m.regions.push(RirRegion {
        id: for_reg,
        blocks: vec![for_bb],
    });
    let (for_out, for_out2) = (m.fresh_val(), m.fresh_val());
    let for_iid = InstId::from_zero_index(m.insts.len()).ok_or_else(|| codegen_err("for iid"))?;
    m.insts.push(RirInst {
        id: for_iid,
        results: vec![(for_out, RirType::Sexp), (for_out2, RirType::Sexp)],
        op: RirOp::ScfFor {
            lower: refs.v_idx1,
            upper: refs.v_idx1_dup,
            iter_args: vec![v_sexp0, v_sexp0],
            body: for_reg,
        },
        span: None,
    });
    entry_insts.push(for_iid);
    Ok(for_out)
}
