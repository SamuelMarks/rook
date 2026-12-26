// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `BaseGuardEpoch` primitive-shadowing deoptimization, `rook-eval::arith` in-place `Rc` vector
//! and `TernaryF64Op`/`eval_sum_sq2_owned` buffer reuse, and fast scalar/gather subsetting tests.

use super::{lower_fn_parts, shared_rval_pair};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::arith::{
    TernaryF64Op, eval_binary_arith_owned, eval_fma_owned, eval_sum_sq2_owned,
    eval_ternary_f64_owned, f64_to_rdouble_no_na_real, unique_unattributed_dbl_mut,
    unique_unattributed_int_mut,
};
use rook_eval::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan, FastRegOp, compile_closure_plan,
    is_eager_safe_raw_arg,
};
use rook_eval::lower_ast::parse_and_lower_r;
use rook_eval::oop::PicTable;
use rook_eval::subset::{
    apply_subassign_single, vec_gather_contiguous_int_fast, vec_get_scalar_fast,
    vec_set_scalar_fast,
};
use rook_eval::value::{
    AtomicStorage, ClosureVal, EvalFlow, FormalSpec, LangCall, RAttrs, RVal, VecBox,
};
use rook_eval::vm::{EnvGenId, Vm};
use rook_rt::{VecElemKind, VecHeader};
use std::rc::Rc;

/// Verifies `BaseGuardEpoch` mid-session primitive shadowing deoptimization (`<-`, `<<-`,
/// `delayedAssign`, `withCallingHandlers`, and post-shadow function definitions).
///
/// # Returns
/// `Ok(())` when all `BaseGuardEpoch` deoptimization and eager-var guard checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn base_guard_epoch_deoptimizes_transparently_when_primitives_shadowed() -> RookResult<()> {
    let mut s = RSession::default();
    let _ = s.eval_source(
        FileId::MIN,
        r"
        add_ten <- function(x) x + 10L
        print(add_ten(5L) == 15L)
        wch_res <- withCallingHandlers(add_ten(7L), warning = function(w) NULL)
        print(wch_res == 17L)
    ",
    )?;
    ensure(
        s.vm.base_guard_epoch() == BaseGuardEpoch::INITIAL,
        "epoch still initial before shadowing",
    )?;
    let _ = s.eval_source(
        FileId::MIN,
        r"
        `+` <- function(a, b) a - b
        print(add_ten(25L) == 15L)
        post_shadow <- function(x) x + 1L
        print(post_shadow(10L) == 9L)
    ",
    )?;
    ensure(
        s.vm.base_guard_epoch().raw() >= 1 && !s.take_stdout().contains("FALSE"),
        "epoch incremented on shadowing + and deoptimized results exact",
    )?;

    let mut s2 = RSession::default();
    let _ = s2.eval_source(
        FileId::MIN,
        r#"
        outer_shadow <- function() {
          sum <- function(v) 100L
          mutate_sum <- function() { sum <<- function(v) 200L }
          mutate_sum()
          sum(1L:5L)
        }
        print(outer_shadow() == 200L)
        delayedAssign("mean", function(v) 999.0)
        delayedAssign("unforced_lazy", 123L)
        print(mean(c(1.0, 2.0)) == 999.0)
    "#,
    )?;
    ensure(
        s2.vm.base_guard_epoch().raw() >= 2 && !s2.take_stdout().contains("FALSE"),
        "super_set_var and delayedAssign bump base_guard_epoch",
    )?;
    ensure(
        !s2.vm.has_eager_var(9999, "x")
            && !s2.vm.has_eager_var(Vm::GLOBAL_ENV, "unbound_xyz")
            && !s2.vm.has_eager_var(Vm::GLOBAL_ENV, "unforced_lazy")
            && s2.vm.read_eager_var(9999, "x") == RVal::Null
            && s2.vm.read_eager_var(Vm::GLOBAL_ENV, "unbound_xyz") == RVal::Null
            && s2.vm.read_eager_var(Vm::GLOBAL_ENV, "unforced_lazy") == RVal::Null,
        "out-of-bounds, unbound, and promise vars handled safely",
    )?;
    ensure(
        !is_eager_safe_raw_arg(&RVal::MissingArg, &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(&RVal::Symbol(String::new()), &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(&RVal::Symbol("...".to_owned()), &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(&RVal::Symbol("..1".to_owned()), &s2.vm, Vm::GLOBAL_ENV)
            && !is_eager_safe_raw_arg(
                &RVal::Symbol("unbound_xyz".to_owned()),
                &s2.vm,
                Vm::GLOBAL_ENV,
            ),
        "MissingArg, empty, ..., ..1, and unbound symbols are not eager-safe",
    )?;
    let (ok_p, ok_b) = lower_fn_parts("function(x) x + 1L")?;
    if let Some(plan0) = compile_closure_plan(&ok_p, &ok_b, BaseGuardEpoch::INITIAL) {
        let vm_fresh = Vm::default();
        ensure(
            !vm_fresh.can_enter_fast_plan(&plan0, 99),
            "non-global enclosing_env rejected by can_enter_fast_plan",
        )?;
    }
    Ok(())
}

/// Exercises `eval_binary_arith_owned` across unique/shared `double` vector and `%%` operands.
///
/// # Returns
/// `Ok(())` when all `double` binary ownership and `%%` warning modes pass.
///
/// # Errors
/// Propagates arithmetic or assertion failures.
fn verify_inplace_binary_arith_double_modes() -> RookResult<()> {
    let mut warns = Vec::new();
    let dbl_lhs_uniq = RVal::dbl_vec(vec![RDouble::from_f64(2.0), RDouble::from_f64(4.0)]);
    let (rhs_shared, _hold_rhs) = shared_rval_pair(&RVal::dbl_vec(vec![
        RDouble::from_f64(3.0),
        RDouble::from_f64(5.0),
    ]));
    let out_vec_add = eval_binary_arith_owned("+", dbl_lhs_uniq, rhs_shared.clone(), &mut warns)?;
    let dbl_lhs_div = RVal::dbl_vec(vec![RDouble::from_f64(6.0), RDouble::from_f64(8.0)]);
    let out_vec_div = eval_binary_arith_owned(
        "/",
        dbl_lhs_div,
        RVal::scalar_dbl(RDouble::from_f64(2.0)),
        &mut warns,
    )?;
    let (lhs_shared, _hold_lhs) = shared_rval_pair(&RVal::dbl_vec(vec![
        RDouble::from_f64(10.0),
        RDouble::from_f64(20.0),
    ]));
    let out_vec_sub = eval_binary_arith_owned(
        "-",
        lhs_shared.clone(),
        RVal::dbl_vec(vec![RDouble::from_f64(1.0), RDouble::from_f64(2.0)]),
        &mut warns,
    )?;
    let (scalar_shared, _hold_scalar) = shared_rval_pair(&RVal::scalar_dbl(RDouble::from_f64(3.0)));
    let dbl_rhs_mul = RVal::dbl_vec(vec![RDouble::from_f64(4.0), RDouble::from_f64(5.0)]);
    let out_scal_mul = eval_binary_arith_owned("*", scalar_shared, dbl_rhs_mul, &mut warns)?;
    let out_both_sh =
        eval_binary_arith_owned("+", lhs_shared.clone(), rhs_shared.clone(), &mut warns)?;
    let out_scal_lhs = eval_binary_arith_owned(
        "+",
        shared_rval_pair(&RVal::scalar_dbl(RDouble::ONE)).0,
        rhs_shared,
        &mut warns,
    )?;
    let out_scal_rhs = eval_binary_arith_owned(
        "+",
        lhs_shared,
        shared_rval_pair(&RVal::scalar_dbl(RDouble::ONE)).0,
        &mut warns,
    )?;
    ensure(
        out_vec_add.r_len_u64() == 2
            && out_vec_div.r_len_u64() == 2
            && out_vec_sub.r_len_u64() == 2
            && out_scal_mul.r_len_u64() == 2
            && out_both_sh.r_len_u64() == 2
            && out_scal_lhs.r_len_u64() == 2
            && out_scal_rhs.r_len_u64() == 2,
        "double eval_binary_arith_owned ownership arms",
    )?;

    warns.clear();
    let mod_u = eval_binary_arith_owned(
        "%%",
        RVal::scalar_dbl(RDouble::from_f64(10.0)),
        RVal::scalar_dbl(RDouble::ZERO),
        &mut warns,
    )?;
    ensure(
        !warns.is_empty() && mod_u.r_len_u64() == 1,
        "scalar %% 0.0 warns",
    )?;
    let (sh_mod, _hold_mod) = shared_rval_pair(&RVal::scalar_dbl(RDouble::from_f64(10.0)));
    for (lhs_m, rhs_m) in [
        (sh_mod, RVal::scalar_dbl(RDouble::from_f64(3.0))),
        (
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
            RVal::scalar_dbl(RDouble::ONE),
        ),
        (
            RVal::scalar_dbl(RDouble::ONE),
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        ),
        (
            RVal::scalar_dbl(RDouble::ONE),
            RVal::scalar_dbl(RDouble::NA),
        ),
    ] {
        let _ = eval_binary_arith_owned("%%", lhs_m, rhs_m, &mut warns)?;
    }
    Ok(())
}

/// Exercises `eval_binary_arith_owned` across unique/shared `double` and `integer` vector operands.
///
/// # Returns
/// `Ok(())` when all `double`/`integer` binary ownership and overflow modes pass.
///
/// # Errors
/// Propagates arithmetic or assertion failures.
fn verify_inplace_binary_arith_ownership_modes() -> RookResult<()> {
    verify_inplace_binary_arith_double_modes()?;
    let mut warns = Vec::new();
    let unique_left_ints = RVal::int_vec(vec![RInteger::MAX_FINITE, RInteger::ONE]);
    let (shared_right_ints, _hold_ir) = shared_rval_pair(&RVal::scalar_int(RInteger::ONE));
    let _ = eval_binary_arith_owned("+", unique_left_ints, shared_right_ints.clone(), &mut warns)?;
    ensure(!warns.is_empty(), "lhs unique int overflow warning")?;
    let _ = eval_binary_arith_owned(
        "-",
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        &mut warns,
    )?;

    warns.clear();
    let (shared_left_ints, _hold_il) = shared_rval_pair(&RVal::scalar_int(RInteger::MAX_FINITE));
    let unique_right_ints = RVal::int_vec(vec![RInteger::ONE, RInteger::ZERO]);
    let _ = eval_binary_arith_owned("+", shared_left_ints.clone(), unique_right_ints, &mut warns)?;
    ensure(!warns.is_empty(), "rhs unique int overflow warning")?;
    let _ = eval_binary_arith_owned(
        "*",
        shared_rval_pair(&RVal::int_vec(vec![RInteger::ONE, RInteger::ONE])).0,
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        &mut warns,
    )?;
    let _ = eval_binary_arith_owned("*", shared_left_ints, shared_right_ints, &mut warns)?;
    let _ = eval_binary_arith_owned(
        "+",
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE, RInteger::ONE]),
        RVal::int_vec(vec![RInteger::ONE, RInteger::ONE]),
        &mut warns,
    )?;
    Ok(())
}

/// Exercises `unique_unattributed_*_mut` rejection arms on attributed, empty, and non-matching vectors.
///
/// # Returns
/// `Ok(())` when all `unique_unattributed_*_mut` rejection checks pass.
///
/// # Errors
/// Propagates arithmetic or assertion failures.
fn verify_unattributed_mut_guard_rejections() -> RookResult<()> {
    let mut warns = Vec::new();
    let named_attrs = RAttrs {
        names: Some(vec![Some("n".to_owned())]),
        ..RAttrs::default()
    };
    let named_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: named_attrs.clone(),
        all_finite_or_no_na: false,
    }));
    let named_int = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE]),
        attrs: named_attrs.clone(),
        all_finite_or_no_na: false,
    }));
    let mut uniq_attr_dbl = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: named_attrs.clone(),
        all_finite_or_no_na: false,
    }));
    let mut uniq_attr_int = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE]),
        attrs: named_attrs,
        all_finite_or_no_na: false,
    }));
    let mut non_atomic = RVal::Null;
    let mut empty_dbl = RVal::dbl_vec(Vec::new());
    let mut empty_int = RVal::int_vec(Vec::new());
    let mut wrong_dbl = RVal::scalar_int(RInteger::ONE);
    let mut wrong_int = RVal::scalar_dbl(RDouble::ONE);
    let mut attr_dbl = named_dbl.clone();
    let mut attr_int = named_int.clone();
    ensure(
        unique_unattributed_dbl_mut(&mut non_atomic).is_none()
            && unique_unattributed_dbl_mut(&mut uniq_attr_dbl).is_none()
            && unique_unattributed_dbl_mut(&mut attr_dbl).is_none()
            && unique_unattributed_dbl_mut(&mut wrong_dbl).is_none()
            && unique_unattributed_dbl_mut(&mut empty_dbl).is_none()
            && unique_unattributed_int_mut(&mut non_atomic).is_none()
            && unique_unattributed_int_mut(&mut uniq_attr_int).is_none()
            && unique_unattributed_int_mut(&mut attr_int).is_none()
            && unique_unattributed_int_mut(&mut wrong_int).is_none()
            && unique_unattributed_int_mut(&mut empty_int).is_none(),
        "unique_unattributed_*_mut rejects non-atomic, attributed, wrong-type, and empty",
    )?;
    let _ = eval_binary_arith_owned("+", named_dbl, RVal::scalar_dbl(RDouble::ONE), &mut warns)?;
    let _ = eval_binary_arith_owned("+", named_int, RVal::scalar_int(RInteger::ONE), &mut warns)?;
    Ok(())
}

/// Exercises `unique_unattributed_*_mut` rejections and `eval_fma_owned` across all ownership modes.
///
/// # Returns
/// `Ok(())` when all `unique_unattributed_*_mut` and `eval_fma_owned` branches pass.
///
/// # Errors
/// Propagates arithmetic or assertion failures.
fn verify_unattributed_mut_guards_and_fma_ownership_modes() -> RookResult<()> {
    verify_unattributed_mut_guard_rejections()?;
    let mut warns = Vec::new();
    let (first_shared, _ka) = shared_rval_pair(&RVal::dbl_vec(vec![
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
    ]));
    let (second_shared, _kb) = shared_rval_pair(&RVal::dbl_vec(vec![
        RDouble::from_f64(4.0),
        RDouble::from_f64(5.0),
    ]));
    let (third_shared, _kc) = shared_rval_pair(&RVal::dbl_vec(vec![
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
    ]));
    let (scalar_shared, _ks) = shared_rval_pair(&RVal::scalar_dbl(RDouble::from_f64(2.0)));
    let v3 = RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]);
    for (op_a, op_b, op_c) in [
        (
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
            scalar_shared.clone(),
            scalar_shared.clone(),
        ),
        (
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
            second_shared.clone(),
            third_shared.clone(),
        ),
        (
            scalar_shared.clone(),
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
            scalar_shared.clone(),
        ),
        (
            first_shared.clone(),
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
            third_shared.clone(),
        ),
        (
            scalar_shared.clone(),
            scalar_shared.clone(),
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        ),
        (
            first_shared.clone(),
            second_shared.clone(),
            RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        ),
        (
            first_shared.clone(),
            second_shared.clone(),
            third_shared.clone(),
        ),
        (first_shared.clone(), scalar_shared.clone(), third_shared),
        (scalar_shared.clone(), second_shared, scalar_shared),
        (
            RVal::scalar_dbl(RDouble::NA),
            first_shared.clone(),
            first_shared.clone(),
        ),
        (
            first_shared.clone(),
            RVal::scalar_dbl(RDouble::NA),
            first_shared.clone(),
        ),
        (
            first_shared.clone(),
            first_shared.clone(),
            RVal::scalar_dbl(RDouble::NA),
        ),
        (first_shared.clone(), v3.clone(), v3.clone()),
        (v3.clone(), first_shared.clone(), v3.clone()),
        (v3.clone(), v3, first_shared),
    ] {
        let _ = eval_fma_owned(op_a, op_b, op_c, &mut warns)?;
    }
    Ok(())
}

/// Verifies synthetic empty-plan execution (`RVal::Null`) and `MissingArg` fast-plan fallback.
///
/// # Returns
/// `Ok(())` when empty `ops` returns `Null` and `MissingArg` triggers dynamic missing-arg error.
///
/// # Errors
/// Propagates assertion failures.
fn verify_empty_plan_and_missing_arg_fallback() -> RookResult<()> {
    let empty_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: Vec::new(),
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: Vec::new(),
    });
    let synth_cl = Rc::new(ClosureVal {
        id: 99,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(empty_plan.clone()),
        attrs: RAttrs::default(),
    });
    let mut vm_empty = Vm::default();
    let empty_out = vm_empty
        .exec_fast_plan(&synth_cl, &empty_plan, Vec::new(), Vm::GLOBAL_ENV, None)
        .map_err(|f| match f {
            EvalFlow::Error(e) => e,
            EvalFlow::Return(_)
            | EvalFlow::TailCall(_)
            | EvalFlow::Break
            | EvalFlow::Next
            | EvalFlow::ExitingCatch { .. }
            | EvalFlow::RestartJump { .. }
            | EvalFlow::AbortToTopLevel => rook_eval::value::rt_err("unexpected flow"),
        })?;
    let mut vm_miss = Vm::default();
    let formal_x = FormalSpec {
        name: "x".to_owned(),
        default_expr: None,
        is_dots: false,
    };
    let miss_fn = RVal::Closure(Rc::new(ClosureVal {
        id: 100,
        params: vec![formal_x.clone()],
        body: RVal::Symbol("x".to_owned()),
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: compile_closure_plan(
            &[formal_x],
            &RVal::Symbol("x".to_owned()),
            BaseGuardEpoch::INITIAL,
        ),
        attrs: RAttrs::default(),
    }));
    ensure(
        vm_miss
            .invoke_evaluated_callable(miss_fn, vec![(None, RVal::MissingArg)], Vm::GLOBAL_ENV)
            .is_err()
            && empty_out.value == RVal::Null,
        "MissingArg fallback and empty plan return Null",
    )?;
    let _ = (
        parse_and_lower_r,
        FastRegOp::Jump { target_pc: 0 },
        LangCall {
            head: RVal::Null,
            args: Vec::new(),
            attrs: RAttrs::default(),
        },
    );
    Ok(())
}

/// Verifies `eval_binary_arith_owned`, `eval_fma_owned`, mid-frame epoch bump, and empty-plan execution.
///
/// # Returns
/// `Ok(())` when all in-place vector arithmetic, FMA, and empty-plan checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn inplace_vector_arithmetic_and_fma_kernels_cover_all_ownership_modes() -> RookResult<()> {
    verify_inplace_binary_arith_ownership_modes()?;
    verify_unattributed_mut_guards_and_fma_ownership_modes()?;

    let mut s_mid = RSession::default();
    let _ = s_mid.eval_source(
        FileId::MIN,
        r"
        fast_leaf_m <- function(a, b) a - b
        bump_epoch <- function(z = 1L) { `+` <<- function(a, b) a - b; z }
        mid_caller <- function(v) { ign <- bump_epoch(); fast_leaf_m(v, 3L) }
        print(mid_caller(10L) == 7L)
    ",
    )?;
    ensure(
        s_mid.take_stdout().contains("TRUE"),
        "mid-execution CallDynamic deoptimization",
    )?;
    verify_empty_plan_and_missing_arg_fallback()
}

/// Verifies `vec_get_scalar_fast` and `vec_set_scalar_fast` across hits, shared COW, and fallbacks.
///
/// # Arguments
/// * `named_d` - Mutable named double vector fixture.
///
/// # Returns
/// `Ok(())` when all scalar fast-path reads, writes, and fallbacks pass.
///
/// # Errors
/// Propagates subassignment or assertion failures.
fn verify_scalar_get_and_set_fast_paths(named_d: &mut RVal) -> RookResult<()> {
    let i0 = RVal::scalar_int(RInteger::ZERO);
    let i1 = RVal::scalar_int(RInteger::ONE);
    let i2 = RVal::scalar_int(RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE));
    let i9 = RVal::scalar_int(RInteger::from_finite_i32(9).unwrap_or(RInteger::ONE));
    let i_neg = RVal::scalar_int(RInteger::from_finite_i32(-1).unwrap_or(RInteger::ONE));
    let i_na = RVal::scalar_int(RInteger::NA);
    let i_vec = RVal::int_vec(vec![
        RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE),
        RInteger::ONE,
    ]);
    let d1 = RVal::scalar_dbl(RDouble::ONE);
    let dbl_v = RVal::dbl_vec(vec![RDouble::from_f64(10.0), RDouble::from_f64(20.0)]);
    let int_v = RVal::int_vec(vec![
        RInteger::from_finite_i32(10).unwrap_or(RInteger::ONE),
        RInteger::from_finite_i32(20).unwrap_or(RInteger::ONE),
    ]);
    let chr_vec = RVal::chr_vec(vec![Some("a".to_owned()), Some("b".to_owned())]);

    ensure(
        vec_get_scalar_fast(&dbl_v, &i2) == Some(RVal::scalar_dbl(RDouble::from_f64(20.0)))
            && vec_get_scalar_fast(&int_v, &i1)
                == Some(RVal::scalar_int(
                    RInteger::from_finite_i32(10).unwrap_or(RInteger::ONE),
                )),
        "scalar dbl & int hits",
    )?;
    for miss in [
        vec_get_scalar_fast(&RVal::Null, &i1),
        vec_get_scalar_fast(&dbl_v, &RVal::Null),
        vec_get_scalar_fast(named_d, &i1),
        vec_get_scalar_fast(&dbl_v, &d1),
        vec_get_scalar_fast(&dbl_v, &i_vec),
        vec_get_scalar_fast(&dbl_v, &i_na),
        vec_get_scalar_fast(&dbl_v, &i0),
        vec_get_scalar_fast(&dbl_v, &i_neg),
        vec_get_scalar_fast(&dbl_v, &i9),
        vec_get_scalar_fast(&int_v, &i9),
        vec_get_scalar_fast(&chr_vec, &i1),
    ] {
        ensure(miss.is_none(), "vec_get_scalar_fast fallback")?;
    }

    let mut cow = 0_u64;
    let mut uniq_dbl = dbl_v.clone();
    if let RVal::Atomic(rc) = &mut uniq_dbl {
        let _ = Rc::make_mut(rc);
    }
    ensure(
        vec_set_scalar_fast(&mut uniq_dbl, &i1, &d1, &mut cow) && cow == 0,
        "unique dbl scalar set without COW",
    )?;
    let (mut sh_int, _keep_sh) = shared_rval_pair(&int_v);
    ensure(
        vec_set_scalar_fast(&mut sh_int, &i2, &i9, &mut cow) && cow == 1,
        "shared int scalar set increments COW",
    )?;
    let mut null_t = RVal::Null;
    let mut mut_chr_vec = chr_vec;
    for ok in [
        vec_set_scalar_fast(&mut null_t, &i1, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &RVal::Null, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i1, &RVal::Null, &mut cow),
        vec_set_scalar_fast(named_d, &i1, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i1, &dbl_v, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &d1, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i_vec, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i_na, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i0, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i9, &d1, &mut cow),
        vec_set_scalar_fast(&mut uniq_dbl, &i1, &i1, &mut cow),
        vec_set_scalar_fast(&mut mut_chr_vec, &i1, &RVal::scalar_str("z"), &mut cow),
    ] {
        ensure(!ok, "vec_set_scalar_fast fallback")?;
    }
    let mut warns = Vec::new();
    apply_subassign_single(
        named_d,
        std::slice::from_ref(&i1),
        &d1,
        &mut cow,
        &mut warns,
    )
}

/// Exercises `vec_get_scalar_fast`, `vec_set_scalar_fast`, and `vec_gather_contiguous_int_fast`.
///
/// # Returns
/// `Ok(())` when all scalar index and contiguous gather fast-path checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn scalar_index_and_contiguous_gather_fast_paths_cover_all_branches() -> RookResult<()> {
    let mut named_d = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE, RDouble::ZERO]),
        attrs: RAttrs {
            names: Some(vec![Some("x".to_owned()), Some("y".to_owned())]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    verify_scalar_get_and_set_fast_paths(&mut named_d)?;

    let dbl_v = RVal::dbl_vec(vec![RDouble::from_f64(10.0), RDouble::from_f64(20.0)]);
    let int_v = RVal::int_vec(vec![
        RInteger::from_finite_i32(10).unwrap_or(RInteger::ONE),
        RInteger::from_finite_i32(20).unwrap_or(RInteger::ONE),
    ]);
    let chr_vec = RVal::chr_vec(vec![Some("a".to_owned()), Some("b".to_owned())]);
    let i_vec = RVal::int_vec(vec![
        RInteger::from_finite_i32(2).unwrap_or(RInteger::ONE),
        RInteger::ONE,
    ]);
    let i_empty = RVal::int_vec(Vec::new());
    let gathered_dbl = vec_gather_contiguous_int_fast(&dbl_v, &i_vec);
    let gathered_int = vec_gather_contiguous_int_fast(&int_v, &i_vec);
    ensure(
        gathered_dbl.is_some() && gathered_int.is_some(),
        "contiguous gather Double & Integer hits",
    )?;
    let mat_idx = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Integer(vec![RInteger::ONE, RInteger::ONE]),
        attrs: RAttrs {
            dim: Some(vec![1, 2]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let idx_with_na = RVal::int_vec(vec![RInteger::ONE, RInteger::NA]);
    let idx_with_zero = RVal::int_vec(vec![RInteger::ONE, RInteger::ZERO]);
    let idx_with_oob = RVal::int_vec(vec![
        RInteger::ONE,
        RInteger::from_finite_i32(9).unwrap_or(RInteger::ONE),
    ]);
    for miss in [
        vec_gather_contiguous_int_fast(&RVal::Null, &i_vec),
        vec_gather_contiguous_int_fast(&dbl_v, &RVal::Null),
        vec_gather_contiguous_int_fast(&named_d, &i_vec),
        vec_gather_contiguous_int_fast(&dbl_v, &mat_idx),
        vec_gather_contiguous_int_fast(&dbl_v, &dbl_v),
        vec_gather_contiguous_int_fast(&dbl_v, &i_empty),
        vec_gather_contiguous_int_fast(&chr_vec, &i_vec),
        vec_gather_contiguous_int_fast(&dbl_v, &idx_with_na),
        vec_gather_contiguous_int_fast(&dbl_v, &idx_with_zero),
        vec_gather_contiguous_int_fast(&dbl_v, &idx_with_oob),
        vec_gather_contiguous_int_fast(&int_v, &idx_with_na),
        vec_gather_contiguous_int_fast(&int_v, &idx_with_zero),
        vec_gather_contiguous_int_fast(&int_v, &idx_with_oob),
    ] {
        ensure(miss.is_none(), "vec_gather_contiguous_int_fast fallback")?;
    }

    let mut sess = RSession::default();
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        gather_fn <- function(v, ix) v[ix]
        dv <- c(10.0, 20.0, 30.0)
        iv_ok <- c(3L, 1L); iv_zero <- c(0L, 2L)
        print(gather_fn(dv, iv_ok)[1L] == 30.0 && gather_fn(dv, iv_zero)[1L] == 20.0)
    ",
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "fast_plan Subset1D gather + fallback",
    )
}

/// Verifies `TernaryF64Op` (`eval_ternary_f64_owned`) and `eval_sum_sq2_owned` ownership combinations.
///
/// # Returns
/// `Ok(())` when all ternary and sum-of-squares ownership combinations succeed.
///
/// # Errors
/// Propagates arithmetic failures.
fn verify_ternary_and_sumsq_ownership_modes() -> RookResult<()> {
    let v2 = RVal::dbl_vec_no_na(vec![RDouble::from_f64(2.0), RDouble::from_f64(3.0)]);
    let v3 = RVal::dbl_vec_no_na(vec![RDouble::from_f64(4.0), RDouble::from_f64(5.0)]);
    let s1 = RVal::scalar_dbl(RDouble::from_f64(1.5));
    let v_na = RVal::dbl_vec(vec![RDouble::NA, RDouble::ONE]);
    let mut warns = Vec::new();
    for kind in [
        TernaryF64Op::Fma,
        TernaryF64Op::Fms,
        TernaryF64Op::SubAdd,
        TernaryF64Op::ScaledMulAdd(2.0_f64.to_bits()),
        TernaryF64Op::ScaledMulAdd(RDouble::NA.to_bits()),
    ] {
        let _ = eval_ternary_f64_owned(kind, v2.clone(), s1.clone(), s1.clone(), &mut warns)?;
        let shared_first = v2.clone();
        let _ = eval_ternary_f64_owned(
            kind,
            shared_first.clone(),
            RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
            s1.clone(),
            &mut warns,
        )?;
        let _ = eval_ternary_f64_owned(
            kind,
            s1.clone(),
            shared_first.clone(),
            RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
            &mut warns,
        )?;
        let shared_second = v3.clone();
        let _ = eval_ternary_f64_owned(
            kind,
            shared_first.clone(),
            shared_second.clone(),
            shared_first.clone(),
            &mut warns,
        )?;
        let _ = eval_ternary_f64_owned(
            kind,
            s1.clone(),
            shared_first.clone(),
            s1.clone(),
            &mut warns,
        )?;
        let _ = eval_ternary_f64_owned(
            kind,
            s1.clone(),
            s1.clone(),
            shared_first.clone(),
            &mut warns,
        )?;
        let _ = eval_ternary_f64_owned(kind, v_na.clone(), v2.clone(), v3.clone(), &mut warns)?;
        drop((shared_first, shared_second));
    }
    let v_len3 = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]);
    let _ = eval_ternary_f64_owned(
        TernaryF64Op::Fma,
        v2.clone(),
        v_len3,
        v2.clone(),
        &mut warns,
    )?;

    let sq_sh = v2;
    let _ = eval_sum_sq2_owned(
        RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
        sq_sh.clone(),
        &mut warns,
    )?;
    let _ = eval_sum_sq2_owned(
        sq_sh.clone(),
        RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]),
        &mut warns,
    )?;
    let _ = eval_sum_sq2_owned(sq_sh.clone(), sq_sh.clone(), &mut warns)?;
    let _ = eval_sum_sq2_owned(v_na, sq_sh, &mut warns)?;
    Ok(())
}

/// Verifies `VecBox::sync_vec_header`, IEEE-754 `1954` non-synthesis, and `TernaryF64Op` ownership.
///
/// # Returns
/// `Ok(())` when all `no_na` header, `1954` non-synthesis, and ternary/sum-of-squares ownership modes pass.
///
/// # Errors
/// Propagates arithmetic or assertion failures.
#[test]
fn no_na_header_1954_invariant_and_ternary_sumsq_ownership_modes() -> RookResult<()> {
    let vb_sync = VecBox::with_no_na(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["cls".to_owned()]),
            ..Default::default()
        },
        true,
    );
    let mut hdr = VecHeader::new_unique(VecElemKind::Double, 1, false, 0);
    vb_sync.sync_vec_header(&mut hdr);
    ensure(
        hdr.flags.no_na() && hdr.flags.is_object(),
        "VecBox::sync_vec_header syncs no_na and is_object flags",
    )?;

    let special_non_na = [
        0.0_f64,
        -0.0,
        1.0,
        -2.5,
        1e300,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::from_bits(RDouble::NAN.to_bits()),
    ];
    for &x in &special_non_na {
        for &y in &special_non_na {
            for z in [x + y, x - y, x * y, x / y, x.mul_add(y, x)] {
                ensure(
                    !f64_to_rdouble_no_na_real(z).is_na_real(),
                    "IEEE-754 hardware ops on non-1954 inputs never synthesize NA_real_ (1954)",
                )?;
            }
        }
    }
    verify_ternary_and_sumsq_ownership_modes()
}

/// Verifies `arith.rs` `!both_no_na`, length-mismatch, empty, and non-numeric fallback errors.
///
/// # Returns
/// `Ok(())` when all `eval_ternary_f64_owned` and `eval_sum_sq2_owned` fallback branches pass.
///
/// # Errors
/// Propagates unexpected successes or assertion failures.
#[test]
fn ternary_and_sum_sq2_fallback_and_type_error_branches() -> RookResult<()> {
    let mut fallback_warns = Vec::new();
    let (sh_na, _keep_sh_na) = shared_rval_pair(&RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA]));
    let rhs_uniq_na = eval_binary_arith_owned(
        "+",
        sh_na,
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
        &mut fallback_warns,
    )?;
    ensure(
        rhs_uniq_na.r_len_u64() == 2,
        "shared lhs + unique rhs !both_no_na",
    )?;

    let dbl2_no_na = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE]);
    let dbl3_no_na = RVal::dbl_vec_no_na(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]);
    let d2_na = RVal::dbl_vec(vec![RDouble::ONE, RDouble::NA]);
    let bad_s = RVal::chr_vec(vec![Some("bad".to_owned())]);
    let _ = eval_sum_sq2_owned(dbl2_no_na.clone(), d2_na.clone(), &mut fallback_warns)?;
    let _ = eval_sum_sq2_owned(dbl2_no_na.clone(), dbl3_no_na, &mut fallback_warns)?;
    let _ = eval_sum_sq2_owned(
        dbl2_no_na.clone(),
        RVal::dbl_vec_no_na(Vec::new()),
        &mut fallback_warns,
    )?;
    ensure(
        eval_sum_sq2_owned(bad_s.clone(), dbl2_no_na.clone(), &mut fallback_warns).is_err()
            && eval_sum_sq2_owned(dbl2_no_na.clone(), bad_s.clone(), &mut fallback_warns).is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::Fms,
                bad_s.clone(),
                dbl2_no_na.clone(),
                dbl2_no_na.clone(),
                &mut fallback_warns,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::Fms,
                d2_na.clone(),
                dbl2_no_na.clone(),
                bad_s.clone(),
                &mut fallback_warns,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::SubAdd,
                bad_s.clone(),
                dbl2_no_na.clone(),
                dbl2_no_na.clone(),
                &mut fallback_warns,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::SubAdd,
                d2_na,
                dbl2_no_na.clone(),
                bad_s.clone(),
                &mut fallback_warns,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::ScaledMulAdd(2.0_f64.to_bits()),
                bad_s.clone(),
                dbl2_no_na.clone(),
                dbl2_no_na.clone(),
                &mut fallback_warns,
            )
            .is_err()
            && eval_ternary_f64_owned(
                TernaryF64Op::ScaledMulAdd(2.0_f64.to_bits()),
                dbl2_no_na.clone(),
                bad_s,
                dbl2_no_na,
                &mut fallback_warns,
            )
            .is_err(),
        "ternary and sum_sq2 fallback error branches",
    )
}
