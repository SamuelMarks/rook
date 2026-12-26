// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexical upvalues (`LoadUpvalue`/`StoreUpvalue`), lazy epoch recompilation, `CallGeneric`
//! 4-way S3/S4 PIC loops, and `Map`/`Reduce`/`Filter` + R 4.1+ `\(x)` inline lambda tests.

use super::{assert_in_session_errs, lower_fn_parts};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan, FastRegOp, PicSlotIdx, RegIdx,
    UpvalueIdx, UpvalueSlot, collect_free_upvalue_names, compile_closure_plan,
};
use rook_eval::oop::PicTable;
use rook_eval::value::{ClosureVal, CompactSeqMode, RAttrs, RVal};
use rook_eval::vm::{EnvGenId, Vm};
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Verifies `UpvalueIdx`, `PicSlotIdx`, `collect_free_upvalue_names`, and `<<-` eligibility guards.
///
/// # Returns
/// `Ok(())` when all upvalue AST collection and `<<-` eligibility checks pass.
///
/// # Errors
/// Propagates lowering or assertion failures.
fn verify_upvalue_collection_and_super_assign_eligibility() -> RookResult<()> {
    let upval_slot = UpvalueIdx::from_raw(3);
    let pic_slot = PicSlotIdx::from_raw(2);
    ensure(
        upval_slot.raw() == 3
            && upval_slot.index() == 3
            && pic_slot.raw() == 2
            && pic_slot.index() == 2,
        "UpvalueIdx and PicSlotIdx accessors",
    )?;

    let mut free = Vec::new();
    let slots = vec!["loc".to_owned()];
    for expr in [
        RVal::Symbol(String::new()),
        RVal::Symbol("loc".to_owned()),
        RVal::Symbol("up1".to_owned()),
        RVal::Symbol("up1".to_owned()),
        RVal::make_call(
            RVal::Symbol("<<-".to_owned()),
            vec![
                (None, RVal::Symbol("up2".to_owned())),
                (None, RVal::Symbol("up3".to_owned())),
            ],
        ),
        RVal::make_call(
            RVal::Symbol("<<-".to_owned()),
            vec![(None, RVal::Symbol("up2".to_owned())), (None, RVal::Null)],
        ),
        RVal::make_call(RVal::Symbol("<<-".to_owned()), vec![(None, RVal::Null)]),
        RVal::make_call(RVal::Symbol("<<-".to_owned()), vec![]),
        RVal::make_call(
            RVal::Symbol("$".to_owned()),
            vec![
                (None, RVal::Symbol("up4".to_owned())),
                (None, RVal::Symbol("field_ignored".to_owned())),
            ],
        ),
        RVal::make_call(RVal::Symbol("$".to_owned()), vec![]),
    ] {
        collect_free_upvalue_names(&expr, &slots, &mut free);
    }
    ensure(
        free == vec!["up1", "up2", "up3", "up4"],
        "collect_free_upvalue_names deduplicates and ignores $-RHS field names",
    )?;

    let malformed_super = RVal::make_call(
        RVal::Symbol("<<-".to_owned()),
        vec![(None, RVal::Symbol("a".to_owned()))],
    );
    let (_, sub_super_body) = lower_fn_parts("function(v) { arr[1L] <<- v }")?;
    ensure(
        compile_closure_plan(&[], &malformed_super, BaseGuardEpoch::INITIAL).is_none()
            && compile_closure_plan(&[], &sub_super_body, BaseGuardEpoch::INITIAL).is_none(),
        "malformed 1-arg `<<-` and subassign `arr[1L] <<- v` rejected",
    )
}

/// Evaluates lexical closure factories, promise upvalues, `.GlobalEnv` `<<-`, and lazy recompilation.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all lexical upvalue and epoch recompilation scripts print `TRUE`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_lexical_upvalues_and_lazy_recompilation_in_session(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        make_acc <- function(start_val, lazy_bonus) {
            total <- start_val
            function(delta) {
                total <<- total + delta
                snap <- (total <<- total + 1L)
                snap + lazy_bonus + pi * 0.0
            }
        }
        acc <- make_acc(10L, 2L + 3L)
        print(acc(4L) == 20.0); print(acc(5L) == 26.0)

        g_total <- 100L
        local({
            bump_global <- function(d) { g_total <<- g_total + d; created_from_nested <<- d * 10L; g_total }
            print(bump_global(7L) == 107L)
        })
        print(g_total == 107L && created_from_nested == 70L)

        only_mul <- function(x) x * 3L; uses_add <- function(x) x + 10L
        print(only_mul(4L) == 12L && uses_add(4L) == 14L)
        `+` <- function(a, b) a - b
        nested_under_shadow <- local({ y <- 5L; function(x) x + y })
        print(only_mul(4L) == 12L); print(uses_add(10L) == 0L); print(nested_under_shadow(20L) == 15L)
        print(sum(unlist(lapply(1L:3L, only_mul))) == 18L)
        print(sum(unlist(lapply(10L:12L, uses_add))) == 3L)
        rm("+"); print(uses_add(4L) == 14L)
        withCallingHandlers(print(only_mul(5L) == 15L), warning = function(w) invokeRestart("muffleWarning"))
    "#,
    )?;
    ensure(
        !s.take_stdout().contains("FALSE"),
        "lexical upvalues, super-assignment, and epoch recompilation checks pass",
    )
}

/// Builds a minimal 1-register [`CompiledClosurePlan`] at `epoch` for synthetic upvalue/PIC tests.
///
/// # Arguments
/// * `epoch` - Current [`rook_eval::fast_plan::BaseGuardEpoch`].
///
/// # Returns
/// Baseline 1-register [`CompiledClosurePlan`].
fn empty_one_reg_plan(epoch: rook_eval::fast_plan::BaseGuardEpoch) -> CompiledClosurePlan {
    CompiledClosurePlan {
        compiled_epoch: epoch,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: vec![],
        upvalues: vec![],
        guarded_syms: vec![],
        pics: PicTable::default(),
        param_count: 0,
        reg_count: 1,
        f64_reg_count: 0,
        i32_reg_count: 0,
        bool_reg_count: 0,
        small_vec_count: 0,
        entry_f64_formals: vec![],
        slot_unboxed_sync: vec![],
        unboxed_self_prog: None,
        consts: vec![],
        symbols: vec![],
        ops: vec![],
    }
}

/// Verifies `resolve_or_recompile_fast_plan` and `upgrade_closure_fast_plan_in_place` branches.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `eval_body` - Ineligible `eval(quote(1L))` body [`RVal`].
///
/// # Returns
/// `Ok(())` when all recompilation and upgrade-in-place guards pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_recompile_and_upgrade_in_place_helpers(s: &RSession, eval_body: RVal) -> RookResult<()> {
    let fresh_s = RSession::default();
    let mut epoch0_no_plan = Rc::new(ClosureVal {
        id: 775,
        params: vec![],
        body: RVal::scalar_int(RInteger::ONE),
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    ensure(
        fresh_s
            .vm
            .upgrade_closure_fast_plan_in_place(&mut epoch0_no_plan)
            .is_some(),
        "resolve_or_recompile_fast_plan at INITIAL epoch succeeds",
    )?;
    if let Some(ref p0) = epoch0_no_plan.fast_plan {
        let mut stale_env_plan = (**p0).clone();
        stale_env_plan.enclosing_env = EnvGenId::new(Vm::GLOBAL_ENV, 999);
        ensure(
            !fresh_s
                .vm
                .can_enter_fast_plan(&stale_env_plan, Vm::GLOBAL_ENV),
            "stale enclosing_env generation rejected by can_enter_fast_plan",
        )?;
    }
    let mislabeled_ineligible_cl = Rc::new(ClosureVal {
        id: 776,
        params: vec![],
        body: eval_body,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    let mut bad_env_cl = Rc::new(ClosureVal {
        id: 777,
        params: vec![],
        body: RVal::scalar_int(RInteger::ONE),
        env_id: 999_999,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    });
    let mut valid_cl = Rc::new(ClosureVal::new_with_upvalues(
        778,
        vec![],
        RVal::scalar_int(RInteger::ONE),
        EnvGenId::new(Vm::GLOBAL_ENV, 0),
        s.vm.base_guard_epoch(),
        &[],
    ));
    let mut stale_cl = valid_cl.clone();
    Rc::make_mut(&mut stale_cl).fast_plan = None;
    ensure(
        fresh_s
            .vm
            .resolve_or_recompile_fast_plan(&mislabeled_ineligible_cl)
            .is_none()
            && s.vm.resolve_or_recompile_fast_plan(&bad_env_cl).is_none()
            && s.vm
                .upgrade_closure_fast_plan_in_place(&mut bad_env_cl)
                .is_none()
            && s.vm
                .upgrade_closure_fast_plan_in_place(&mut valid_cl)
                .is_some()
            && s.vm
                .upgrade_closure_fast_plan_in_place(&mut stale_cl)
                .is_some()
            && stale_cl.fast_plan.is_some(),
        "resolve_or_recompile_fast_plan and upgrade_closure_fast_plan_in_place branches",
    )
}

/// Verifies synthetic `LoadUpvalue`, `StoreUpvalue`, and out-of-bounds `CallGeneric` plans.
///
/// # Arguments
/// * `s` - Active [`RSession`].
/// * `child_env` - Allocated child environment ID.
/// * `eval_body` - Ineligible `eval(quote(1L))` body [`RVal`].
///
/// # Returns
/// Synthetic [`ClosureVal`] handle reusable for synthetic PIC tests.
///
/// # Errors
/// Propagates assertion failures.
fn verify_recompile_helpers_and_synthetic_upvalue_ops(
    s: &mut RSession,
    child_env: u32,
    eval_body: RVal,
) -> RookResult<Rc<ClosureVal>> {
    verify_recompile_and_upgrade_in_place_helpers(s, eval_body)?;
    let r0 = RegIdx::from_raw(0);
    let base = empty_one_reg_plan(s.vm.base_guard_epoch());
    let syn_plan_bad_load = Rc::new(CompiledClosurePlan {
        ops: vec![
            FastRegOp::LoadUpvalue {
                dst: r0,
                upval: UpvalueIdx::from_raw(99),
            },
            FastRegOp::Return { src: r0 },
        ],
        ..base.clone()
    });
    let syn_cl = Rc::new(ClosureVal {
        id: 779,
        params: vec![],
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(syn_plan_bad_load.clone()),
        attrs: RAttrs::default(),
    });
    ensure(
        s.vm.exec_fast_plan(&syn_cl, &syn_plan_bad_load, vec![], Vm::GLOBAL_ENV, None)
            .is_err(),
        "out-of-bounds LoadUpvalue raises clean error",
    )?;

    let up_slot = |slot, generation, sym_idx| UpvalueSlot {
        env_gen: EnvGenId::new(slot, generation),
        sym_idx,
    };
    let store_up = |idx| FastRegOp::StoreUpvalue {
        upval: UpvalueIdx::from_raw(idx),
        src: r0,
        dst: Some(r0),
    };
    let syn_plan_stores = Rc::new(CompiledClosurePlan {
        upvalues: vec![
            up_slot(Vm::BASE_ENV, 0, 0),
            up_slot(Vm::EMPTY_ENV, 0, 0),
            up_slot(child_env, 999, 0),
            up_slot(child_env, 999, 1),
        ],
        consts: vec![RVal::scalar_int(RInteger::ONE)],
        symbols: vec!["syn_up".to_owned(), "abs".to_owned()],
        ops: vec![
            FastRegOp::LoadUpvalue {
                dst: r0,
                upval: UpvalueIdx::from_raw(3),
            },
            FastRegOp::LoadConst {
                dst: r0,
                const_idx: 0,
                visible: true,
            },
            store_up(99),
            store_up(0),
            store_up(1),
            store_up(2),
            FastRegOp::CallGeneric {
                dst: r0,
                pic: PicSlotIdx::from_raw(99),
                sym_idx: 1,
                raw_args: Box::from([(None, RVal::scalar_int(RInteger::from_raw_abi(-5)))]),
            },
            FastRegOp::Return { src: r0 },
        ],
        ..base
    });
    let syn_res =
        s.vm.exec_fast_plan(&syn_cl, &syn_plan_stores, vec![], Vm::GLOBAL_ENV, None);
    ensure(
        syn_res.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(5))),
        "synthetic StoreUpvalue and CallGeneric fallback paths succeed",
    )?;
    Ok(syn_cl)
}

/// Evaluates 4-way S3/S4 `CallGeneric` PIC loops and receiver-expression guards in `pic_session`.
///
/// # Arguments
/// * `pic_session` - Target [`RSession`].
///
/// # Returns
/// `Ok(())` when all S3/S4 PIC loops and receiver guard assertions print `TRUE`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn eval_call_generic_s3_s4_pic_loops(pic_session: &mut RSession) -> RookResult<()> {
    let _ = pic_session.eval_source(
        FileId::MIN,
        r#"
        g <- function(x) UseMethod("g")
        g.c1 <- function(x) 9L + 1L; g.c2 <- function(x) 20L; g.c3 <- function(x) 30L
        g.c4 <- function(x) 40L; g.c5 <- function(x) 50L; g.matrix <- function(x) 60L
        g.array <- function(x) 70L; g.default <- function(x) 80L
        items <- list(
            structure(1.0, class = "c1"), structure(1.0, class = "c2"),
            structure(1.0, class = "c3"), structure(1.0, class = "c4"),
            structure(1.0, class = "c5"), matrix(1.0, 2L, 2L),
            array(1.0, c(2L, 2L, 2L)), 99.0, structure(1.0, class = c("c1", "c2"))
        )
        run_s3_pic <- function(lst, n) {
            acc <- 0L
            for (r in 1L:2L) { for (i in 1L:n) { acc <- acc + g(lst[[i]]) } }
            acc
        }
        print(run_s3_pic(items, 4L) == 200L); print(run_s3_pic(items, 9L) == 740L)

        id_fn <- function(z) z
        run_recv_guards <- function(v, cl_v, lst, init_flag) {
            if (init_flag) { maybe_local <- 1.0 }
            a1 <- g((v[1L])); a2 <- g(maybe_local); a3 <- g(id_fn(v)); a5 <- g(id_fn(lst)[[1L]])
            a6 <- g(cl_v[1L]); a7 <- g(v[id_fn(1L)]); loc_g <- g; a9 <- loc_g(v)
            a1 + a2 + a3 + a5 + a6 + a7 + a9
        }
        v_arg <- c(1.0, 2.0); cl_vec <- structure(v_arg, class = "c1")
        print(run_recv_guards(v_arg, cl_vec, items, TRUE) > 0L)
        uninit_recv_fn <- function(flag) { if (flag) { u <- 1.0 }; g(u) }
        bad_sub_fn <- function(lst) g(lst[[99L]])
        bad_single_sub_fn <- function(v) g(v[1.0 + 2.0i])

        g_multi <- function(x) UseMethod("g_multi"); g_multi.default <- function(x, extra = 5L) x + extra
        call_g_multi <- function(v) g_multi(v); print(call_g_multi(10L) == 15L)

        setClass("S4BoxA", slots = c(v = "numeric")); setClass("S4BoxB", slots = c(v = "numeric"))
        setGeneric("s4_pic_fn", function(x) standardGeneric("s4_pic_fn"))
        setMethod("s4_pic_fn", "S4BoxA", function(x) x@v * 2.0)
        setMethod("s4_pic_fn", "S4BoxB", function(x) x@v + 10.0)
        s4_list <- list(new("S4BoxA", v = 3.0), new("S4BoxB", v = 4.0))
        run_s4_pic <- function(lst) {
            s <- 0.0; for (k in 1L:3L) { s <- s + s4_pic_fn(lst[[1L]]) + s4_pic_fn(lst[[2L]]) }; s
        }
        print(run_s4_pic(s4_list) == 60.0)
        setMethod("s4_pic_fn", "S4BoxA", function(x) x@v * 10.0)
        print(run_s4_pic(s4_list) == 132.0)
    "#,
    )?;
    ensure(
        !pic_session.take_stdout().contains("FALSE"),
        "4-way S3/S4 CallGeneric PIC and receiver guards pass",
    )
}

/// Verifies lexical upvalues (`LoadUpvalue`/`StoreUpvalue`), lazy epoch recompilation,
/// `CallGeneric` 4-way S3/S4 PIC loops, and warm-PIC primitive-shadowing deoptimization.
///
/// # Returns
/// `Ok(())` when all lexical upvalue, recompilation, and `CallGeneric` PIC checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase2_lexical_upvalues_lazy_recompilation_and_call_generic_cover_all_branches() -> RookResult<()>
{
    verify_upvalue_collection_and_super_assign_eligibility()?;

    let mut s = RSession::default();
    let child_env = s.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    let (_, eval_body) = lower_fn_parts("function() eval(quote(1L))")?;
    let (_, base_and_unbound_body) = lower_fn_parts("function() pi + never_bound_sym")?;
    let resolved_up =
        s.vm.resolve_lexical_upvalues(child_env, &[], &base_and_unbound_body);
    ensure(
        !s.vm.is_any_guarded_sym_shadowed(Vm::GLOBAL_ENV, &[])
            && !s
                .vm
                .is_any_guarded_sym_shadowed(Vm::EMPTY_ENV, &["+".to_owned()])
            && !s.vm.is_any_guarded_sym_shadowed(999_999, &["+".to_owned()])
            && s.vm
                .resolve_lexical_upvalues(Vm::GLOBAL_ENV, &[], &RVal::Symbol("u".to_owned()))
                .is_empty()
            && s.vm
                .resolve_lexical_upvalues(child_env, &[], &eval_body)
                .is_empty()
            && s.vm
                .resolve_lexical_upvalues(999_999, &[], &RVal::Symbol("u".to_owned()))
                .is_empty()
            && resolved_up.len() == 2
            && resolved_up.iter().all(|(_, g)| g.slot == child_env),
        "is_any_guarded_sym_shadowed and resolve_lexical_upvalues edge cases",
    )?;

    verify_lexical_upvalues_and_lazy_recompilation_in_session(&mut s)?;
    let syn_cl = verify_recompile_helpers_and_synthetic_upvalue_ops(&mut s, child_env, eval_body)?;

    let mut pic_session = RSession::default();
    eval_call_generic_s3_s4_pic_loops(&mut pic_session)?;
    verify_warm_pic_shadowing_and_sub3_fallback(&mut pic_session, &syn_cl)
}

/// Verifies 3-arg `[` receiver `CallGeneric` fallback and warm-PIC primitive-shadowing deoptimization.
///
/// # Arguments
/// * `pic_session` - Session with `g` and `g.c1`..`g.default` defined.
/// * `syn_cl` - Synthetic [`ClosureVal`] handle.
///
/// # Returns
/// `Ok(())` when 3-arg `[` fallback, error receivers, and warm-PIC `+` shadowing checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_warm_pic_shadowing_and_sub3_fallback(
    pic_session: &mut RSession,
    syn_cl: &Rc<ClosureVal>,
) -> RookResult<()> {
    let r0 = RegIdx::from_raw(0);
    let syn_sub3_plan = Rc::new(CompiledClosurePlan {
        pics: PicTable::with_count(1),
        symbols: vec!["g".to_owned()],
        ops: vec![
            FastRegOp::CallGeneric {
                dst: r0,
                pic: PicSlotIdx::from_raw(0),
                sym_idx: 0,
                raw_args: Box::from([(
                    None,
                    RVal::make_call(
                        RVal::Symbol("[".to_owned()),
                        vec![
                            (None, RVal::dbl_vec(vec![RDouble::ONE])),
                            (None, RVal::scalar_int(RInteger::ONE)),
                            (Some("drop".to_owned()), RVal::scalar_bool(false)),
                        ],
                    ),
                )]),
            },
            FastRegOp::Return { src: r0 },
        ],
        ..empty_one_reg_plan(pic_session.vm.base_guard_epoch())
    });
    let syn_sub3_res =
        pic_session
            .vm
            .exec_fast_plan(syn_cl, &syn_sub3_plan, vec![], Vm::GLOBAL_ENV, None);
    ensure(
        syn_sub3_res.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(80))),
        "3-arg `[` receiver falls back to dynamic generic call cleanly",
    )?;
    assert_in_session_errs(
        pic_session,
        &[
            "bad_sub_fn(items)\n",
            "bad_single_sub_fn(v_arg)\n",
            "uninit_recv_fn(FALSE)\n",
        ],
    )?;
    verify_warm_pic_plus_shadowing(pic_session)
}

/// Verifies warm-PIC entry and mid-loop primitive-shadowing deoptimization on `pic_session`.
///
/// # Arguments
/// * `pic_session` - Session with `g` and `g.c1` defined.
///
/// # Returns
/// `Ok(())` when warm-PIC `+` shadowing deoptimizes both direct and mid-loop calls to `8L`.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_warm_pic_plus_shadowing(pic_session: &mut RSession) -> RookResult<()> {
    let call_c1_out = pic_session.eval_source(FileId::MIN, "function(o) g(o)\n")?;
    let c1_val = pic_session
        .eval_source(FileId::MIN, "structure(1.0, class = 'c1')\n")?
        .value;
    if let RVal::Closure(cl_warm) = call_c1_out.value
        && let Some(ref plan_warm) = cl_warm.fast_plan
    {
        let r1 = pic_session.vm.exec_fast_plan(
            &cl_warm,
            plan_warm,
            vec![c1_val.clone()],
            Vm::GLOBAL_ENV,
            None,
        );
        ensure(
            r1.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(10))),
            "warm PIC initial call returns 10L",
        )?;
        let _ = pic_session.eval_source(FileId::MIN, "`+` <- function(a, b) a - b\n")?;
        let r2 =
            pic_session
                .vm
                .exec_fast_plan(&cl_warm, plan_warm, vec![c1_val], Vm::GLOBAL_ENV, None);
        ensure(
            r2.is_ok_and(|o| o.value == RVal::scalar_int(RInteger::from_raw_abi(8))),
            "warm PIC hit with shadowed `+` deoptimizes target method to 8L",
        )?;
        let _ = pic_session.eval_source(FileId::MIN, "rm('+')\n")?;
    }

    let _ = pic_session.eval_source(
        FileId::MIN,
        r#"
        c1_obj <- structure(1.0, class = "c1")
        shadow_plus_on_1 <- function(step) { if (step == 1L) { `+` <<- function(a, b) a - b }; 0L }
        loop_deopt_pic <- function(o) {
            last_v <- 0L
            for (k in 1L:2L) { last_v <- g(o); ign <- shadow_plus_on_1(k) }
            last_v
        }
        print(loop_deopt_pic(c1_obj) == 8L)
        run_epoch_sub <- function(v) g(v[1L]); print(run_epoch_sub(v_arg) == 80L); rm("+")
    "#,
    )?;
    ensure(
        !pic_session.take_stdout().contains("FALSE"),
        "mid-loop PIC deopt and non-initial epoch receiver guard pass",
    )
}

/// Verifies R 4.6 `Map`, `Reduce`, and `Filter` builtins plus `FastPlan` compilation for `\(x)` lambdas.
///
/// # Returns
/// `Ok(())` when all higher-order `Map`/`Reduce`/`Filter` and lambda assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase2_higher_order_map_reduce_filter_and_inline_lambdas_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        print(sum(unlist(lapply(1L:4L, \(x) x * x))) == 30L)
        print(sum(vapply(1L:4L, \(x) x + 1L, 0L)) == 14L)
        print(sum(sapply(1L:3L, \(x, bonus = 10L) x + bonus)) == 36L)
        print(sum(sapply(1L:3L, \(x) eval(quote(x)))) == 6L)
        print(sum(sapply(c(-1L, -2L, 3L), "abs")) == 6L)
        m <- matrix(as.numeric(1L:4L), 2L, 2L)
        print(sum(apply(m, 1L, \(row) sum(row))) == 10.0)

        print(length(Map(\() 1L)) == 0L)
        print(length(Map(\(a, b) a + b, integer(0), 1L:3L)) == 0L)
        m_named <- Map(f = \(a, b) a + b, c(u = 10L, v = 20L), 5L)
        print(names(m_named)[1L] == "u" && m_named[[2L]] == 25L)
        m_tag_first <- Map(x = c(1L, 2L), f = \(a) a + 10L)
        print(m_tag_first[[1L]] == 11L && m_tag_first[[2L]] == 12L)
        m_recycled <- Map(\(a, b) a * b, c(only = 2L), c(3L, 4L))
        print(is.null(names(m_recycled)) && m_recycled[[1L]] == 6L && m_recycled[[2L]] == 8L)

        print(is.null(Reduce(`+`, integer(0)))); print(Reduce(`+`, integer(0), init = 99L) == 99L)
        print(Reduce(`+`, 42L) == 42L); print(Reduce(\(a, b) a + b, 42L, init = 8L) == 50L)
        print(Reduce(\(a, b) a * 10L + b, c(1L, 2L, 3L)) == 123L)
        acc_l <- Reduce(\(a, b) a + b, c(1L, 2L, 3L), accumulate = TRUE)
        print(length(acc_l) == 3L && acc_l[[3L]] == 6L)
        print(Reduce(\(el, acc) el - acc, c(1L, 2L, 3L), right = TRUE) == 2L)
        print(Reduce(\(el, acc) el + acc, c(1L, 2L), init = 10L, right = TRUE) == 13L)
        acc_r <- Reduce(\(el, acc) el + acc, c(1L, 2L, 3L), right = TRUE, accumulate = TRUE)
        print(length(acc_r) == 3L && acc_r[[1L]] == 6L && acc_r[[3L]] == 3L)

        evens <- Filter(\(x) (x %% 2L) == 0L, 1L:6L)
        print(length(evens) == 3L && evens[3L] == 6L)
        na_filt <- Filter(\(x) if (x == 2L) NA else x > 1L, c(1L, 2L, 3L))
        print(length(na_filt) == 1L && na_filt[1L] == 3L)

        `+` <- function(a, b) a - b
        uses_plus_lambda <- \(x) x + 1L
        print(Filter(\(x) x > 0L, unlist(Map(uses_plus_lambda, c(1L, 5L)))) == 4L)
    "#,
    )?;
    ensure(
        !s.take_stdout().contains("FALSE"),
        "Map, Reduce, Filter, and lambda checks pass",
    )?;

    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "astro_seq".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 5_000_000_000)?,
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
    );
    assert_in_session_errs(
        &mut s,
        &[
            "Map()\n",
            "Map('no_such_fn', 1L:2L)\n",
            "Map(\\(x) x, astro_seq)\n",
            "Map(\\(x) x + 'bad', 1L:2L)\n",
            "Map(\\(x) stop('dyn_boom'), 1L:2L)\n",
            "Reduce()\n",
            "Reduce('no_such_fn', 1L:2L)\n",
            "Reduce(`+`, astro_seq)\n",
            "Reduce(\\(a, b) a + 'bad', 1L:2L)\n",
            "Reduce(\\(a, b) a + 'bad', 1L:2L, right = TRUE)\n",
            "Reduce(`+`, 1L:3L, right = NA)\n",
            "Reduce(`+`, 1L:3L, accumulate = NA)\n",
            "Filter()\n",
            "Filter('no_such_fn', 1L:2L)\n",
            "Filter(\\(x) TRUE, astro_seq)\n",
            "Filter(\\(x) x + 'bad', 1L:2L)\n",
            "Filter(\\(x) .GlobalEnv, 1L:2L)\n",
        ],
    )
}
