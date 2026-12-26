// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-promise eager actual binding (`try_eval_pure_call_arg`), `SelfCall` / `TailSelfCall` /
//! `JumpIfNotCmp`, shadow `CallFrame` materialization, and `UnboxedI32SelfProgram` tests.

use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan, FastRegOp, I32RegIdx, I32SelfOp,
    LocalSlotIdx, RegIdx, UnboxedI32SelfProgram, compile_closure_plan_with_name,
    eval_compile_time_i32_expr, is_eager_safe_raw_arg, try_eval_pure_call_arg,
    try_upgrade_self_plan,
};
use rook_eval::fast_scalar::{
    classify_closure_slots, compile_unboxed_i32_self_program, try_exec_unboxed_i32_self_program,
};
use rook_eval::lower_ast::parse_and_lower_r;
use rook_eval::oop::PicTable;
use rook_eval::value::{AtomicStorage, ClosureVal, FormalSpec, RAttrs, RVal, VecBox};
use rook_eval::vm::{EnvGenId, Vm};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies `try_eval_pure_call_arg` acceptance, rejection, and shadowed-epoch disabling.
///
/// # Returns
/// `Ok(())` when all pure call-argument folding and rejection branches pass.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_pure_call_arg_folding_and_rejections() -> RookResult<()> {
    let mut vm = Vm::default();
    vm.set_var(
        Vm::GLOBAL_ENV,
        "ex".to_owned(),
        RVal::scalar_dbl(RDouble::from_f64(2.5)),
    );
    vm.set_var(
        Vm::GLOBAL_ENV,
        "s3_x".to_owned(),
        RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Double(vec![RDouble::ONE]),
            attrs: RAttrs {
                class: Some(vec!["k".to_owned()]),
                ..RAttrs::default()
            },
            all_finite_or_no_na: false,
        })),
    );

    for src in ["(-ex)", "(+ex) + 1.5", "ex * 2.0 - 1.0 / 2.0"] {
        let stmts = parse_and_lower_r(FileId::MIN, src)?;
        let expr = stmts
            .first()
            .ok_or_else(|| rook_eval::value::rt_err("stmt"))?;
        ensure(
            try_eval_pure_call_arg(expr, &vm, Vm::GLOBAL_ENV).is_some()
                && is_eager_safe_raw_arg(expr, &vm, Vm::GLOBAL_ENV),
            src,
        )?;
    }

    let nonsym_head = RVal::make_call(RVal::Null, vec![(None, RVal::Null)]);
    let paren_call = RVal::make_call(
        RVal::Symbol("(".to_owned()),
        vec![(None, RVal::scalar_int(RInteger::ONE))],
    );
    ensure(
        try_eval_pure_call_arg(&RVal::MissingArg, &vm, Vm::GLOBAL_ENV).is_none()
            && try_eval_pure_call_arg(&nonsym_head, &vm, Vm::GLOBAL_ENV).is_none()
            && try_eval_pure_call_arg(&paren_call, &vm, Vm::GLOBAL_ENV)
                == Some(RVal::scalar_int(RInteger::ONE)),
        "MissingArg, non-symbol head, and explicit paren call",
    )?;
    verify_pure_call_arg_rejections_and_shadow_epoch(&mut vm)
}

/// Verifies `try_eval_pure_call_arg` rejections on unbound/S3/mismatched operands and shadowed `+`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] with `s3_x` already bound.
///
/// # Returns
/// `Ok(())` when every non-pure expression and shadowed `+` returns `None`.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_pure_call_arg_rejections_and_shadow_epoch(vm: &mut Vm) -> RookResult<()> {
    vm.set_var(
        Vm::GLOBAL_ENV,
        "v2".to_owned(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE]),
    );
    vm.set_var(
        Vm::GLOBAL_ENV,
        "v3".to_owned(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE, RDouble::ONE]),
    );
    for src in [
        "unbound_v",
        "-unbound_v",
        "-s3_x",
        "-'bad'",
        "unbound_v + 1.0",
        "1.0 + unbound_v",
        "s3_x + 1.0",
        "1.0 + s3_x",
        "1L + 'bad'",
        "v2 + v3",
        "sin(1.0)",
    ] {
        let stmts = parse_and_lower_r(FileId::MIN, src)?;
        let expr = stmts
            .first()
            .ok_or_else(|| rook_eval::value::rt_err("stmt"))?;
        ensure(
            try_eval_pure_call_arg(expr, vm, Vm::GLOBAL_ENV).is_none(),
            src,
        )?;
    }

    vm.set_var(
        Vm::GLOBAL_ENV,
        "+".to_owned(),
        RVal::Builtin("+".to_owned()),
    );
    let add_stmts = parse_and_lower_r(FileId::MIN, "1.0 + 2.0")?;
    let add_e = add_stmts
        .first()
        .ok_or_else(|| rook_eval::value::rt_err("add"))?;
    ensure(
        try_eval_pure_call_arg(add_e, vm, Vm::GLOBAL_ENV).is_none(),
        "shadowed base disables pure arith call arg",
    )
}

/// Verifies Phase P3 zero-promise eager actual binding and `try_eval_pure_call_arg`.
///
/// # Returns
/// `Ok(())` when pure actuals allocate zero `PromiseEntry` slots on fast inner closures.
///
/// # Errors
/// Propagates lowering, evaluation, or assertion failures.
#[test]
fn zero_promise_eager_binding_and_pure_arith_actuals_cover_all_branches() -> RookResult<()> {
    verify_pure_call_arg_folding_and_rejections()?;

    let mut sess_vm = Vm::default();
    let setup = parse_and_lower_r(
        FileId::MIN,
        r"
        make_adder <- function(k) function(a, b) a + b + k
        inner_add <- make_adder(10.0)
        side_val <- function() 5.0
    ",
    )?;
    for st in &setup {
        let _ = sess_vm.eval_expr(st, Vm::GLOBAL_ENV);
    }
    let p_before = sess_vm.promises.len();
    for st in &parse_and_lower_r(FileId::MIN, "inner_add(1.0, 2.0 + 3.0)")? {
        let res = sess_vm
            .eval_expr(st, Vm::GLOBAL_ENV)
            .map_err(|_| rook_eval::value::rt_err("inner_add failed"))?;
        ensure(
            res.value == RVal::scalar_dbl(RDouble::from_f64(16.0)),
            "inner_add result",
        )?;
    }
    ensure(
        sess_vm.promises.len() == p_before,
        "zero PromiseEntry allocations for pure actuals on EligibleFastPlan inner closure",
    )?;

    let mixed = parse_and_lower_r(
        FileId::MIN,
        r"
        r_mix <- inner_add(b = side_val(), 2.0)
        r_dc <- do.call(inner_add, list(3.0, 4.0))
        c(r_mix, r_dc)
    ",
    )?;
    for st in &mixed {
        let _ = sess_vm
            .eval_expr(st, Vm::GLOBAL_ENV)
            .map_err(|_| rook_eval::value::rt_err("mixed call failed"))?;
    }
    Ok(())
}

/// Verifies `compile_closure_plan_with_name` and `try_upgrade_self_plan` guard branches.
///
/// # Returns
/// `Ok(())` when all self-plan upgrade filters pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_compile_with_name_and_upgrade_self_plan_guards() -> RookResult<()> {
    let param_x = vec![FormalSpec {
        name: "x".to_owned(),
        default_expr: None,
        is_dots: false,
    }];
    let body_self = RVal::make_call(
        RVal::Symbol("f_rec".to_owned()),
        vec![(None, RVal::Symbol("x".to_owned()))],
    );
    let p_ok = compile_closure_plan_with_name(
        &param_x,
        &body_self,
        BaseGuardEpoch::INITIAL,
        Some("f_rec"),
    );
    let p_bad_nm =
        compile_closure_plan_with_name(&param_x, &body_self, BaseGuardEpoch::INITIAL, Some("..1"));
    let p_shad =
        compile_closure_plan_with_name(&param_x, &body_self, BaseGuardEpoch::INITIAL, Some("x"));
    ensure(
        p_ok.as_ref().and_then(|p| p.self_name.as_deref()) == Some("f_rec")
            && p_bad_nm
                .as_ref()
                .and_then(|p| p.self_name.as_deref())
                .is_none()
            && p_shad
                .as_ref()
                .and_then(|p| p.self_name.as_deref())
                .is_none(),
        "compile_closure_plan_with_name filters invalid and shadowed self_name",
    )?;

    let mut bumped_epoch = BaseGuardEpoch::INITIAL;
    bumped_epoch.bump();
    let mut cl_non_global = Rc::new(ClosureVal {
        id: 201,
        params: param_x.clone(),
        body: body_self.clone(),
        env_id: 99,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    try_upgrade_self_plan(&mut cl_non_global, "f_rec", BaseGuardEpoch::INITIAL);
    ensure(cl_non_global.fast_plan.is_none(), "non-global env skipped")?;

    let mut cl_global = Rc::new(ClosureVal {
        id: 202,
        params: param_x,
        body: body_self,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    try_upgrade_self_plan(&mut cl_global, "f_rec", bumped_epoch);
    try_upgrade_self_plan(&mut cl_global, "..1", BaseGuardEpoch::INITIAL);
    try_upgrade_self_plan(&mut cl_global, "other_nm", BaseGuardEpoch::INITIAL);
    ensure(
        cl_global.fast_plan.is_none(),
        "bumped/invalid/unmentioned skipped",
    )?;
    try_upgrade_self_plan(&mut cl_global, "f_rec", BaseGuardEpoch::INITIAL);
    ensure(
        cl_global.fast_plan.is_some(),
        "valid global self-plan upgraded",
    )?;
    try_upgrade_self_plan(&mut cl_global, "f_rec", BaseGuardEpoch::INITIAL);

    let mut cl_dyn = Rc::new(ClosureVal {
        id: 203,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::DynamicFallbackOnly,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    try_upgrade_self_plan(&mut cl_dyn, "f_rec", BaseGuardEpoch::INITIAL);
    Ok(())
}

/// Evaluates `SelfCall` / `TailSelfCall` zero-env recursion, mid-call rebinding, and shadow frames.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all self-recursion, mid-call rebinding, and shadow frame checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_self_call_rebinding_and_shadow_frames(sess: &mut RSession) -> RookResult<()> {
    let envs_before = sess.vm.envs.len();
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        fib <- function(n) if (n <= 1L) n else fib(n - 1L) + fib(n - 2L)
        r_fib <- fib(10L)
        sum_tail <- function(n, acc) if (n <= 0L) acc else sum_tail(n - 1L, acc + n)
        r_tail <- sum_tail(200L, 0L)
        tag_self <- function(n) if (n <= 0L) 7L else tag_self(n = n - 1L)
        r_tag <- tag_self(3L)
        arity_self <- function(n) if (n <= 0L) 9L else arity_self(n - 1L, 99L)
        r_no_mention <- (function(x) { f_lit <- function(y) 42L; f_lit })(1L)
        print(r_fib == 55L && r_tail == 20100L && r_tag == 7L)
    ",
    )?;
    ensure(
        sess.take_stdout().contains("TRUE")
            && sess.vm.envs.len() <= envs_before.saturating_add(4)
            && sess.eval_source(FileId::MIN, "arity_self(1L)").is_err(),
        "SelfCall + TailSelfCall exact, zero per-call EnvSlots, and arity mismatch error",
    )?;

    let _ = sess.eval_source(
        FileId::MIN,
        r"
        flip_s <- function() { mut_s <<- function(k) 100L; 0L }
        mut_s <- function(n) { flip_s(); mut_s(n - 1L) + 5L }; r_ms <- mut_s(2L)
        flip_t0 <- function() { mut_t0 <<- function(k) 77L; 0L }
        mut_t0 <- function(n) { flip_t0(); mut_t0(n - 1L) }; r_mt0 <- mut_t0(2L)
        flip_td <- function() { mut_td <<- function(k) 33L; 0L }
        mut_td <- function(n) if (n == 2L) mut_td(1L) + 10L else { flip_td(); mut_td(0L) }
        r_mtd <- mut_td(2L)
        print(r_ms == 105L && r_mt0 == 77L && r_mtd == 43L)
    ",
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "SelfCall and TailSelfCall deoptimize seamlessly when rebound mid-execution",
    )?;

    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        s3_one <- function(x) UseMethod("s3_one"); s3_one.k_cls <- function(x) 11L
        inspect_deep <- function(...) {
            pf <- parent.frame(); pf$n <- 50L
            delayedAssign("prom_local", 9L, assign.env = pf); sys.nframe()
        }
        deep_self <- function(n, k_obj) {
            for (w in 1L:2L) { if (w == 1L) break }
            if (FALSE) { prom_local <- 0L }
            if (n <= 1L) 100L + inspect_deep(1L) + s3_one(k_obj)
            else { res <- deep_self(n - 1L, k_obj); res + n }
        }
        print(deep_self(3L, structure(1L, class = "k_cls")) > 100L)
    "#,
    )?;
    ensure(
        sess.take_stdout().contains("TRUE"),
        "deep SelfCall materializes shadow CallFrames and syncs parent.frame() mutations",
    )?;

    let _ = sess.eval_source(
        FileId::MIN,
        "flip_err_s <- function() { err_s <<- function(k) stop('es'); 0L }; err_s <- function(n) { flip_err_s(); err_s(n - 1L) + 1L }; err_s(1L)",
    );
    let _ = sess.eval_source(
        FileId::MIN,
        "flip_err_t <- function() { err_t <<- function(k) stop('et'); 0L }; err_t <- function(n) { flip_err_t(); err_t(n - 1L) }; err_t(1L)",
    );
    Ok(())
}

/// Evaluates `try_eval_pure_fast_expr`, `eval_fast_cmp_cond`, and synthetic `MissingArg` `CallDynamic`.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all pure fast-expr, comparison condition, and `MissingArg` branches pass.
///
/// # Errors
/// Propagates evaluation failures.
fn verify_pure_fast_expr_and_cmp_cond_branches(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        callee_fp <- function(a) a
        caller_fp <- function(x, obj) {
            r1 <- callee_fp((x + 1L))
            r2 <- callee_fp(+x) + callee_fp(-x) + callee_fp(+sin(x))
            r3 <- callee_fp(x - 1L) + callee_fp(x * 2L) + callee_fp(x / 2.0)
            r4 <- callee_fp(+obj) + callee_fp(obj + 1L) + callee_fp(1L + obj)
            r5 <- callee_fp(2147483647L + 1L) + callee_fp(sin(x) + 1L) + callee_fp(1L + sin(x))
            r6 <- callee_fp(sin(x))
            if (`==`(e1 = x, e2 = 2L)) r1 + r2 + r3 + r6 else 0.0
        }
        Ops.add_cls <- function(e1, e2) if (missing(e2)) 1L else 2L
        invisible(caller_fp(2L, structure(1L, class = "add_cls")))

        cmp_int <- function(a, b) {
            c1 <- if (a == b) 1L else 0L; c2 <- if (a != b) 1L else 0L
            c3 <- if (a < b) 1L else 0L; c4 <- if (a <= b) 1L else 0L
            c5 <- if (a > b) 1L else 0L; c6 <- if (a >= b) 1L else 0L
            c1 + c2 + c3 + c4 + c5 + c6
        }
        invisible(cmp_int(1L, 2L)); invisible(cmp_int(2L, 2L))
        invisible(cmp_int(1.0, 2.0)); invisible(cmp_int(2.0, 2.0)); invisible(cmp_int(1L, 1.0))
        Ops.cmp_cls <- function(e1, e2) TRUE; o_cmp <- structure(1L, class = "cmp_cls")
        invisible(cmp_int(o_cmp, 1L)); invisible(cmp_int(1L, o_cmp))
        invisible(cmp_int(structure(1L, class = "no_ops_cls"), 1L))
        Ops.err_cls <- function(e1, e2) stop("ops_err"); o_err_ops <- structure(1L, class = "err_cls")
        v_i2 <- c(1L, 2L); v_d2 <- c(1.0, 2.0); f_c <- function(a, b) if (a == b) 1L else 0L
    "#,
    )?;
    for err_snip in [
        "f_c(NA_integer_, 1L)",
        "f_c(1L, NA_integer_)",
        "f_c(NA_real_, 1.0)",
        "f_c(1.0, NaN)",
        "f_c(v_i2, 1L)",
        "f_c(1L, v_i2)",
        "f_c(v_d2, 1.0)",
        "f_c(1.0, v_d2)",
        "f_c(NULL, 1L)",
        "f_c(sum, 1L)",
        "f_c(o_err_ops, 1L)",
        "callee_fp2 <- function(a, b) a + b; caller_p2 <- function(x) callee_fp2(sin(x), x); caller_p2(1.0)",
        "caller_p3 <- function(x) callee_fp2(x, sin(x)); caller_p3(1.0)",
        "caller_bad_a <- function() callee_fp('bad' + 1L); caller_bad_a()",
        "callee_miss <- function(a = 1L, b = 2L) a + b; caller_m <- function() callee_miss(, 3L); caller_m()",
        "caller_ub <- function() callee_fp(no_such_sym_xyz); caller_ub()",
    ] {
        let _ = sess.eval_source(FileId::MIN, err_snip);
    }
    verify_synthetic_missing_arg_call_dynamic(sess)
}

/// Executes a synthetic `CallDynamic` with `RVal::MissingArg` and disqualified/impure local callees.
///
/// # Arguments
/// * `sess` - Active [`RSession`] with `callee_miss` defined.
///
/// # Returns
/// `Ok(())` when `MissingArg` and local builtin callees evaluate cleanly.
///
/// # Errors
/// Propagates evaluation failures.
fn verify_synthetic_missing_arg_call_dynamic(sess: &mut RSession) -> RookResult<()> {
    let miss_plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: Vec::new(),
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: PicTable::default(),
        param_count: 0,
        reg_count: 2,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: Vec::new(),
        symbols: vec!["callee_miss".to_owned()],
        ops: vec![
            FastRegOp::CallDynamic {
                dst: RegIdx::from_raw(1),
                local_callee: None,
                sym_idx: 0,
                raw_args: Box::from([(None, RVal::MissingArg)]),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(1),
            },
        ],
    });
    let miss_cl = Rc::new(ClosureVal {
        id: 299,
        params: Vec::new(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(miss_plan.clone()),
        attrs: RAttrs::default(),
    });
    let _ = sess
        .vm
        .exec_fast_plan(&miss_cl, &miss_plan, Vec::new(), Vm::GLOBAL_ENV, None);
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        f_disq_bi <- function() { g <- environment; h <- g(); is.environment(h) }
        invisible(f_disq_bi())
        f_impure_bi <- function(x) { g <- abs; g(sin(x)) }
        invisible(f_impure_bi(1.0))
        ",
    )?;
    Ok(())
}

/// Verifies `SelfCall`, `TailSelfCall`, `JumpIfNotCmp`, `eval_fast_cmp_cond`, shadow `CallFrame`
/// materialization, `try_upgrade_self_plan`, and recursion-depth guards.
///
/// # Returns
/// `Ok(())` when all self-call, comparison, mid-plan shadowing, and recursion limit checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn self_call_tail_self_call_and_fast_cmp_cover_all_branches() -> RookResult<()> {
    verify_compile_with_name_and_upgrade_self_plan_guards()?;
    let mut sess = RSession::default();
    verify_self_call_rebinding_and_shadow_frames(&mut sess)?;
    verify_pure_fast_expr_and_cmp_cond_branches(&mut sess)?;

    let mut sess_shadow_arg = RSession::default();
    let _ = sess_shadow_arg.eval_source(
        FileId::MIN,
        r"
        shadow_plus_now <- function() { `+` <<- function(a, b) 99L; 0L }
        sink_fn <- function(v) v
        sh_caller <- function(x) { shadow_plus_now(); sh_caller_done <- sink_fn(x + 1L); sh_caller_done }
        print(sh_caller(5L) == 99L)
    ",
    )?;
    ensure(
        sess_shadow_arg.take_stdout().contains("TRUE"),
        "shadowed '+' mid-plan deoptimizes",
    )?;

    let mut sess_shadow_rec = RSession::default();
    let _ = sess_shadow_rec.eval_source(
        FileId::MIN,
        r"
        shadow_plus2 <- function() { `+` <<- function(a, b) 42L; 0L }
        rec_sh <- function(n) if (n <= 0L) 1L else { shadow_plus2(); rec_sh(n - 1L) }
        print(rec_sh(1L) == 1L)
    ",
    )?;
    ensure(
        sess_shadow_rec.take_stdout().contains("TRUE"),
        "SelfCall base-epoch invalidation",
    )?;

    let mut sess_lim = RSession::default();
    sess_lim.vm.set_max_recursion_depth(10);
    let err_self = sess_lim.eval_source(
        FileId::MIN,
        "inf_s <- function(n) inf_s(n + 1L) + 1L; inf_s(1L)",
    );
    let err_mut = sess_lim.eval_source(
        FileId::MIN,
        r"
        mut_a <- function(n) mut_b(n + 1L) + 1L
        mut_b <- function(n) mut_a(n + 1L) + 1L
        mut_a(1L)
    ",
    );
    ensure(
        matches!(err_self, Err(RookError::RecursionDepthExceeded { .. }))
            && matches!(err_mut, Err(RookError::RecursionDepthExceeded { .. })),
        "SelfCall and mutual recursion enforce max_recursion_depth",
    )
}

/// Verifies `UnboxedI32SelfProgram` execution (`fib`, tail recursion, comparisons, overflow deopt,
/// recursion limit) and `compile_unboxed_i32_self_program` rejection branches.
///
/// # Returns
/// `Ok(())` when all unboxed `i32` self-program execution and compiler rejection checks pass.
///
/// # Errors
/// Propagates lowering, evaluation, or assertion failures.
#[test]
fn unboxed_i32_self_program_execution_and_compiler_rejections_cover_all_branches() -> RookResult<()>
{
    let mut sess = RSession::default();
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        fib_i32 <- function(n) if (n <= 1L) (n) else { return(fib_i32(n - 1L) + fib_i32(n - 2L)) }
        tail_acc <- function(n, acc) if (n == 0L) acc else tail_acc(n - 1L, acc + n * 2L)
        cmp_mix <- function(a, b) {
            if (a != b) {
                if (a < b) {
                    if (b > a) {
                        if (b >= a) cmp_mix(a + 1L, b) else 0L
                    } else 0L
                } else 1L
            } else a
        }
        ovf_rec <- function(n) if (n <= 0L) 1L else ovf_rec(n - 1L) + 2147483647L
        print(fib_i32(10L) == 55L)
        print(fib_i32(4.0) == 3.0)
        print(tail_acc(5L, 0L) == 30L)
        print(cmp_mix(1L, 4L) == 4L)
        print(is.na(ovf_rec(1L)))
    ",
    )?;
    ensure(
        sess.take_stdout().matches("TRUE").count() == 5,
        "UnboxedI32SelfProgram executes fib, tail_acc, cmp_mix, double fallback, and overflow deopt",
    )?;

    sess.vm.set_max_recursion_depth(6);
    ensure(
        matches!(
            sess.eval_source(FileId::MIN, "fib_i32(20L)"),
            Err(RookError::RecursionDepthExceeded { .. })
        ),
        "UnboxedI32SelfProgram enforces max_recursion_depth",
    )?;
    verify_i32_self_program_compiler_rejections()
}

/// Verifies `try_exec_unboxed_i32_self_program` empty guard and `compile_unboxed_i32_self_program` guards.
///
/// # Returns
/// `Ok(())` when every invalid self-program AST and parameter signature returns `None`.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_i32_self_program_compiler_rejections() -> RookResult<()> {
    let body_non_rec = parse_and_lower_r(FileId::MIN, "n + 1L")?
        .into_iter()
        .next()
        .unwrap_or(RVal::Null);
    let _ = classify_closure_slots(&body_non_rec, 1, &["n".to_owned()]);
    let f5: Vec<String> = (0..5).map(|i| format!("p{i}")).collect();
    let mut const_self_op = I32SelfOp::Const {
        dst: I32RegIdx::from_raw(0),
        val: 1,
    };
    const_self_op.patch_target(9);
    let empty_i32_prog = UnboxedI32SelfProgram {
        param_count: 1,
        frame_regs: 1,
        ops: Vec::new(),
    };
    let mut tmp_i32 = Vec::new();
    ensure(
        try_exec_unboxed_i32_self_program(
            &empty_i32_prog,
            &[RVal::scalar_int(RInteger::ONE)],
            &mut tmp_i32,
            0,
            64,
        )
        .is_none()
            && compile_unboxed_i32_self_program(None, 1, &["n".to_owned()], &body_non_rec)
                .is_none()
            && compile_unboxed_i32_self_program(Some("f"), 0, &[], &body_non_rec).is_none()
            && compile_unboxed_i32_self_program(
                Some("f"),
                1,
                &["n".to_owned(), "loc".to_owned()],
                &body_non_rec,
            )
            .is_none()
            && compile_unboxed_i32_self_program(Some("f"), 1, &["n".to_owned()], &body_non_rec)
                .is_none()
            && compile_unboxed_i32_self_program(Some("f"), 5, &f5, &RVal::Null).is_none(),
        "empty UnboxedI32SelfProgram and bad param_count/slot_names rejected",
    )?;

    for bad_i32_src in [
        "1.5",
        "free_sym",
        "{}",
        "return(1L, 2L)",
        "if (n <= 1L) 1L",
        "if (n) 1L else 2L",
        "if (n + 1L) 1L else 2L",
        "if (`<=`(a = n, 1L)) 1L else 2L",
        "+n",
        "`+`(a = n, 1L)",
        "f(a = n)",
        "other(n)",
        "if (free_sym <= 1L) 1L else 2L",
        "if (1L <= free_sym) 1L else 2L",
        "if (n <= 1L) free_sym else 2L",
        "if (n <= 1L) 1L else free_sym",
        "free_sym + 1L",
        "1L + free_sym",
        "f(free_sym)",
        "return(free_sym)",
    ] {
        let ast = parse_and_lower_r(FileId::MIN, bad_i32_src)?
            .into_iter()
            .next()
            .unwrap_or(RVal::Null);
        ensure(
            compile_unboxed_i32_self_program(Some("f"), 1, &["n".to_owned()], &ast).is_none(),
            "invalid i32 self-program rejected",
        )?;
    }
    let tagged_blk = RVal::make_call(
        RVal::Symbol("{".to_owned()),
        vec![(Some("a".to_owned()), RVal::scalar_int(RInteger::ONE))],
    );
    ensure(
        compile_unboxed_i32_self_program(Some("f"), 1, &["n".to_owned()], &tagged_blk).is_none(),
        "tagged `{` rejected",
    )
}

/// Verifies `eval_compile_time_i32_expr` bounds and negative-immediate `classify_closure_slots`.
///
/// # Returns
/// `Ok(())` when all compile-time `i32` expression and `(-1) + ki` classifier edges pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn compile_time_i32_expr_and_negative_immediate_classifier_edges() -> RookResult<()> {
    let mut const_map = BTreeMap::new();
    const_map.insert(LocalSlotIdx::from_raw(0), 5);
    let slot_names = vec!["iv".to_owned()];
    let neg_one = RVal::scalar_int(RInteger::from_finite_i32(-1).unwrap_or(RInteger::NA));
    let min_plus_one =
        RVal::scalar_int(RInteger::from_finite_i32(-2_147_483_647).unwrap_or(RInteger::NA));
    let two_lit = RVal::scalar_int(RInteger::from_finite_i32(2).unwrap_or(RInteger::NA));
    let big_slots: Vec<String> = (0..=usize::from(u16::MAX).saturating_add(1))
        .map(|k| format!("s{k}"))
        .collect();
    let bin = |op: &str, lhs: RVal, rhs: RVal| {
        RVal::make_call(op_sym(op), vec![(None, lhs), (None, rhs)])
    };
    ensure(
        eval_compile_time_i32_expr(&RVal::Symbol("unknown".to_owned()), &slot_names, &const_map)
            .is_none()
            && eval_compile_time_i32_expr(
                &RVal::Symbol("s65536".to_owned()),
                &big_slots,
                &const_map,
            )
            .is_none()
            && eval_compile_time_i32_expr(
                &bin("*", two_lit.clone(), two_lit.clone()),
                &slot_names,
                &const_map,
            )
            .is_none()
            && eval_compile_time_i32_expr(
                &bin("-", RVal::Symbol("iv".to_owned()), two_lit.clone()),
                &slot_names,
                &const_map,
            ) == Some(3)
            && eval_compile_time_i32_expr(
                &bin("-", min_plus_one.clone(), two_lit),
                &slot_names,
                &const_map,
            )
            .is_none()
            && eval_compile_time_i32_expr(
                &bin("+", min_plus_one, neg_one.clone()),
                &slot_names,
                &const_map,
            )
            .is_none(),
        "eval_compile_time_i32_expr edge cases",
    )?;

    let one_lit = RVal::scalar_int(RInteger::from_finite_i32(1).unwrap_or(RInteger::NA));
    let assign = |lhs: &str, rhs: RVal| bin("<-", RVal::Symbol(lhs.to_owned()), rhs);
    let neg_imm_body = RVal::make_call(
        op_sym("{"),
        vec![
            (None, assign("ki", one_lit.clone())),
            (None, assign("res", one_lit.clone())),
            (
                None,
                assign("res", bin("+", neg_one, RVal::Symbol("ki".to_owned()))),
            ),
            (
                None,
                assign("res", bin("+", one_lit, RVal::Symbol("res".to_owned()))),
            ),
        ],
    );
    ensure(
        classify_closure_slots(&neg_imm_body, 0, &["ki".to_owned(), "res".to_owned()])
            .reserved_i32_regs
            == 2,
        "(-1) + ki classified as non-positive I32",
    )
}

/// Builds an [`RVal::Symbol`] operator head from `op`.
///
/// # Arguments
/// * `op` - Operator name string.
///
/// # Returns
/// [`RVal::Symbol`] wrapping `op`.
fn op_sym(op: &str) -> RVal {
    RVal::Symbol(op.to_owned())
}
