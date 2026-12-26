// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Targeted 100% branch and region coverage tests for `rook-eval-fast` (`bundle`, `fast_plan`, `fast_scalar`).

use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::bundle::{AotBundle, OptLevelTag};
use rook_eval::fast_plan::{
    BaseGuardEpoch, BoolRegIdx, ClosurePurityTier, CompiledClosurePlan, F64RegIdx, FastRegOp,
    I32RegIdx, LocalSlotIdx, PicSlotIdx, RegIdx, SmallVecSlotIdx,
};
use rook_eval::oop::PicTable;
use rook_eval::ports::FastPlanExecReq;
use rook_eval::value::{ClosureVal, FormalSpec, RAttrs, RVal, rt_err};
use rook_eval::vm::{EnvGenId, Vm};
use std::rc::Rc;

/// Builds a synthetic [`ClosureVal`] and [`CompiledClosurePlan`] for direct interpreter edge testing.
///
/// # Arguments
/// * `slot_names` - Ordered formal and local slot names.
/// * `param_count` - Number of formal parameters (`0..=slot_names.len()`).
/// * `ops` - Bytecode instruction stream.
///
/// # Returns
/// `(Rc<ClosureVal>, Rc<CompiledClosurePlan>)` ready for `EvalFastPort::exec_fast_plan`.
fn mk_synthetic_fast_closure(
    slot_names: Vec<String>,
    param_count: usize,
    ops: Vec<FastRegOp>,
) -> (Rc<ClosureVal>, Rc<CompiledClosurePlan>) {
    let params: Vec<FormalSpec> = slot_names
        .iter()
        .take(param_count)
        .map(|nm| FormalSpec {
            name: nm.clone(),
            default_expr: None,
            is_dots: false,
        })
        .collect();
    let plan = Rc::new(CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names,
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: PicTable::with_count(1),
        param_count,
        reg_count: 4,
        f64_reg_count: 4,
        i32_reg_count: 4,
        bool_reg_count: 2,
        small_vec_count: 3,
        entry_f64_formals: Vec::new(),
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: vec![RVal::scalar_dbl(RDouble::from_f64(99.0))],
        symbols: vec!["id_gen".to_owned()],
        ops,
    });
    let cl = Rc::new(ClosureVal {
        id: 7777,
        params,
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: Some(plan.clone()),
        attrs: RAttrs::default(),
    });
    (cl, plan)
}

/// Executes a synthetic [`CompiledClosurePlan`] through `EvalFastPort::exec_fast_plan`.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
/// * `cl` - Synthetic [`ClosureVal`].
/// * `plan` - Synthetic [`CompiledClosurePlan`].
/// * `matched_args` - Matched positional formal arguments.
///
/// # Returns
/// Evaluated [`RVal`].
///
/// # Errors
/// Propagates runtime evaluation errors.
fn run_synthetic_plan(
    sess: &mut RSession,
    cl: &Rc<ClosureVal>,
    plan: &Rc<CompiledClosurePlan>,
    matched_args: Vec<RVal>,
) -> RookResult<RVal> {
    let fp = sess.vm.domain_ports.fast;
    let out = fp
        .exec_fast_plan(
            &mut sess.vm,
            FastPlanExecReq {
                cl,
                plan,
                matched_args,
                caller_env: Vm::GLOBAL_ENV,
                s3_ctx: None,
            },
        )
        .map_err(|_| rt_err("synthetic fast_plan failed"))?;
    Ok(out.value)
}

/// Exercises `v1_codec` `EligibleFastPlan` closure decoding and burst/scalar spilled opcode edges.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all v1 bundle and synthetic burst/scalar opcode paths succeed.
///
/// # Errors
/// Propagates bundle or evaluation errors.
fn verify_v1_bundle_and_synthetic_burst_edges(sess: &mut RSession) -> RookResult<()> {
    let cl_val = sess.eval_source(FileId::MIN, "function(x) x + 1L")?.value;
    let v1_bytes = AotBundle::new(OptLevelTag::O2, vec![cl_val]).encode_v1();
    let decoded = AotBundle::decode(&v1_bytes)?;
    ensure(
        matches!(
            decoded.statements.first(),
            Some(RVal::Closure(c)) if c.fast_plan.is_some()
        ),
        "v1_codec compiles EligibleFastPlan closure on decode",
    )?;

    // 1. Burst `MoveF64`, empty-stack `ForRangeStep { write_var: false }` (burst + main), and `ForIntRangeStep`.
    let (cl1, pl1) = mk_synthetic_fast_closure(
        vec!["k".to_owned()],
        0,
        vec![
            FastRegOp::LoadConstF64 {
                dst: F64RegIdx::from_raw(0),
                bits: 3.5_f64.to_bits(),
            },
            FastRegOp::MoveF64 {
                dst: F64RegIdx::from_raw(1),
                src: F64RegIdx::from_raw(0),
            },
            FastRegOp::ForRangeStep {
                var_slot: LocalSlotIdx::from_raw(0),
                write_var: false,
                body_pc: 0,
                exit_pc: 3,
            },
            FastRegOp::ForIntRangeStep {
                body_pc: 0,
                exit_pc: 4,
            },
            FastRegOp::BoxF64 {
                dst: RegIdx::from_raw(0),
                src: F64RegIdx::from_raw(1),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
        ],
    );
    ensure(
        run_synthetic_plan(sess, &cl1, &pl1, Vec::new())?
            == RVal::scalar_dbl(RDouble::from_f64(3.5)),
        "MoveF64 + empty ForRangeStep + empty ForIntRangeStep",
    )?;

    // 2. Spilled `VecSubPairF64`, spilled `VecAddScaledProdInPlace` (`m_inline == None`),
    //    spilled `VecGetF64ByI32`, and unique in-place spilled `VecSetF64ByI32InPlace`.
    let (cl2, pl2) = mk_synthetic_fast_closure(
        vec!["v".to_owned(), "m".to_owned()],
        2,
        vec![
            FastRegOp::LoadConstI32 {
                dst: I32RegIdx::from_raw(0),
                raw: 1,
            },
            FastRegOp::LoadConstI32 {
                dst: I32RegIdx::from_raw(1),
                raw: 2,
            },
            FastRegOp::VecSubPairF64 {
                dst: F64RegIdx::from_raw(0),
                base_slot: LocalSlotIdx::from_raw(0),
                sv: SmallVecSlotIdx::from_raw(0),
                idx_a: I32RegIdx::from_raw(0),
                idx_b: I32RegIdx::from_raw(1),
            },
            FastRegOp::LoadConstF64 {
                dst: F64RegIdx::from_raw(1),
                bits: 2.0_f64.to_bits(),
            },
            FastRegOp::VecAddScaledProdInPlace {
                slot: LocalSlotIdx::from_raw(0),
                sv: SmallVecSlotIdx::from_raw(0),
                idx: I32RegIdx::from_raw(0),
                m_slot: LocalSlotIdx::from_raw(1),
                m_sv: SmallVecSlotIdx::from_raw(1),
                m_idx: I32RegIdx::from_raw(0),
                a: F64RegIdx::from_raw(0),
                b: F64RegIdx::from_raw(1),
                negate: false,
            },
            FastRegOp::VecSetF64ByI32InPlace {
                slot: LocalSlotIdx::from_raw(0),
                sv: SmallVecSlotIdx::from_raw(0),
                idx: I32RegIdx::from_raw(1),
                val: F64RegIdx::from_raw(0),
                dst: None,
            },
            FastRegOp::VecGetF64ByI32 {
                dst: F64RegIdx::from_raw(2),
                base_slot: LocalSlotIdx::from_raw(0),
                sv: SmallVecSlotIdx::from_raw(0),
                idx: I32RegIdx::from_raw(1),
            },
            FastRegOp::BoxF64 {
                dst: RegIdx::from_raw(0),
                src: F64RegIdx::from_raw(2),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
        ],
    );
    let v_in = RVal::dbl_vec(vec![RDouble::from_f64(10.0), RDouble::from_f64(4.0)]);
    let m_in = RVal::dbl_vec(vec![RDouble::from_f64(3.0), RDouble::from_f64(1.0)]);
    ensure(
        run_synthetic_plan(sess, &cl2, &pl2, vec![v_in, m_in])?
            == RVal::scalar_dbl(RDouble::from_f64(6.0)),
        "spilled VecSubPair / ScaledProd / VecSet / VecGet",
    )?;
    verify_synthetic_count_subassign_and_desc_loop(sess)?;

    verify_synthetic_axpy_unbox_and_pic_edges(sess)
}

/// Exercises synthetic `CountLeF64` masked fallback, `SubassignLocal1D` with `dst: Some`, and descending `ForIntRangeInit`.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all three synthetic opcode sequences succeed.
///
/// # Errors
/// Propagates runtime evaluation errors.
fn verify_synthetic_count_subassign_and_desc_loop(sess: &mut RSession) -> RookResult<()> {
    for (masked_non_nan, expected) in [(true, RInteger::ONE), (false, RInteger::NA)] {
        let (cl_cnt, pl_cnt) = mk_synthetic_fast_closure(
            vec!["v".to_owned(), "lim".to_owned()],
            2,
            vec![
                FastRegOp::LoadLocal {
                    dst: RegIdx::from_raw(0),
                    slot: LocalSlotIdx::from_raw(0),
                },
                FastRegOp::LoadLocal {
                    dst: RegIdx::from_raw(1),
                    slot: LocalSlotIdx::from_raw(1),
                },
                FastRegOp::CountLeF64 {
                    dst: RegIdx::from_raw(2),
                    vec_reg: RegIdx::from_raw(0),
                    lim_reg: RegIdx::from_raw(1),
                    masked_non_nan,
                },
                FastRegOp::Return {
                    src: RegIdx::from_raw(2),
                },
            ],
        );
        let iv = RVal::int_vec(vec![RInteger::ONE, RInteger::NA]);
        ensure(
            run_synthetic_plan(
                sess,
                &cl_cnt,
                &pl_cnt,
                vec![iv.clone(), RVal::scalar_dbl(RDouble::from_f64(2.0))],
            )? == RVal::scalar_int(expected)
                && run_synthetic_plan(sess, &cl_cnt, &pl_cnt, vec![iv, RVal::Env(Vm::GLOBAL_ENV)])
                    .is_err(),
            "CountLeF64 masked/unmasked fallback ok + error",
        )?;
    }

    let (cl_sub, pl_sub) = mk_synthetic_fast_closure(
        vec!["arr".to_owned()],
        1,
        vec![
            FastRegOp::LoadConst {
                dst: RegIdx::from_raw(0),
                const_idx: 0,
                visible: true,
            },
            FastRegOp::LoadConstI32 {
                dst: I32RegIdx::from_raw(0),
                raw: 1,
            },
            FastRegOp::BoxI32 {
                dst: RegIdx::from_raw(1),
                src: I32RegIdx::from_raw(0),
            },
            FastRegOp::SubassignLocal1D {
                slot: LocalSlotIdx::from_raw(0),
                is_double_bracket: false,
                index: RegIdx::from_raw(1),
                value: RegIdx::from_raw(0),
                dst: Some(RegIdx::from_raw(2)),
            },
            FastRegOp::LoadConstI32 {
                dst: I32RegIdx::from_raw(1),
                raw: 3,
            },
            FastRegOp::LoadConstI32 {
                dst: I32RegIdx::from_raw(2),
                raw: 1,
            },
            FastRegOp::ForIntRangeInit {
                iv: I32RegIdx::from_raw(3),
                start: I32RegIdx::from_raw(1),
                end: I32RegIdx::from_raw(2),
            },
            FastRegOp::ForIntRangeStep {
                body_pc: 7,
                exit_pc: 8,
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(2),
            },
        ],
    );
    ensure(
        run_synthetic_plan(
            sess,
            &cl_sub,
            &pl_sub,
            vec![RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])],
        )? == RVal::scalar_dbl(RDouble::from_f64(99.0)),
        "SubassignLocal1D dst: Some + descending ForIntRangeInit",
    )
}

/// Constructs the 3-arg `(a, x, y)` guarded `SmallF64AxpyLocal` + `UnboxF64Guard` + `CallGeneric` fixture.
///
/// # Returns
/// `(Rc<ClosureVal>, Rc<CompiledClosurePlan>, CompiledClosurePlan)` fixture tuple.
fn build_guarded_axpy_closure_fixture()
-> (Rc<ClosureVal>, Rc<CompiledClosurePlan>, CompiledClosurePlan) {
    let mut cl_mut = ClosureVal {
        id: 7778,
        params: ["a", "x", "y"]
            .into_iter()
            .map(|nm| FormalSpec {
                name: nm.to_owned(),
                default_expr: None,
                is_dots: false,
            })
            .collect(),
        body: RVal::Null,
        env_id: Vm::GLOBAL_ENV,
        purity_tier: ClosurePurityTier::EligibleFastPlan,
        fast_plan: None,
        attrs: RAttrs::default(),
    };
    let plan_mut = CompiledClosurePlan {
        compiled_epoch: BaseGuardEpoch::INITIAL,
        enclosing_env: EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name: None,
        slot_names: vec!["a".to_owned(), "x".to_owned(), "y".to_owned()],
        upvalues: Vec::new(),
        guarded_syms: Vec::new(),
        pics: PicTable::with_count(1),
        param_count: 3,
        reg_count: 4,
        f64_reg_count: 2,
        i32_reg_count: 1,
        bool_reg_count: 1,
        small_vec_count: 3,
        entry_f64_formals: vec![(
            LocalSlotIdx::from_raw(0),
            F64RegIdx::from_raw(0),
            BoolRegIdx::from_raw(0),
        )],
        slot_unboxed_sync: Vec::new(),
        unboxed_self_prog: None,
        consts: vec![RVal::scalar_int(RInteger::ONE)],
        symbols: vec!["id_gen".to_owned()],
        ops: vec![
            FastRegOp::SmallF64AxpyLocal {
                dst_slot: LocalSlotIdx::from_raw(1),
                dst_sv: SmallVecSlotIdx::from_raw(1),
                x_slot: LocalSlotIdx::from_raw(1),
                x_sv: SmallVecSlotIdx::from_raw(1),
                alpha: F64RegIdx::from_raw(0),
                y_slot: LocalSlotIdx::from_raw(2),
                y_sv: SmallVecSlotIdx::from_raw(2),
                negate_term: false,
                guard_bool: Some((BoolRegIdx::from_raw(0), 2)),
                dst: Some(RegIdx::from_raw(0)),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
            FastRegOp::LoadLocal {
                dst: RegIdx::from_raw(1),
                slot: LocalSlotIdx::from_raw(0),
            },
            FastRegOp::UnboxF64Guard {
                dst: F64RegIdx::from_raw(1),
                src: RegIdx::from_raw(1),
                deopt_pc: 6,
            },
            FastRegOp::BoxF64 {
                dst: RegIdx::from_raw(0),
                src: F64RegIdx::from_raw(1),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
            FastRegOp::CallGeneric {
                dst: RegIdx::from_raw(0),
                pic: PicSlotIdx::from_raw(0),
                sym_idx: 0,
                raw_args: Box::new([]),
            },
            FastRegOp::Return {
                src: RegIdx::from_raw(0),
            },
        ],
    };
    let plan_rc = Rc::new(plan_mut.clone());
    cl_mut.fast_plan = Some(plan_rc.clone());
    (Rc::new(cl_mut), plan_rc, plan_mut)
}

/// Exercises `entry_f64_formals` failure, `AxpyGuardFailed`, spilled `SmallF64AxpyLocal` (`dst: Some`
/// and `> 8` lanes `+`), `UnboxF64Guard` (`i32` + deopt), and 0-arg `CallGeneric` fallback.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all synthetic guard and fallback paths succeed.
///
/// # Errors
/// Propagates runtime evaluation errors.
fn verify_synthetic_axpy_unbox_and_pic_edges(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        "id_gen <- function(x) UseMethod('id_gen'); id_gen.default <- function(x = 1L) 77L",
    )?;
    let (cl_rc, plan_rc, mut plan_mut) = build_guarded_axpy_closure_fixture();

    // A: Non-numeric `a` -> `entry_f64_formals` `else { false }`, `AxpyGuardFailed`, `UnboxF64Guard` deopt, 0-arg `CallGeneric`.
    let v3 = RVal::dbl_vec(vec![RDouble::ONE; 3]);
    ensure(
        run_synthetic_plan(
            sess,
            &cl_rc,
            &plan_rc,
            vec![RVal::scalar_str("bad"), v3.clone(), v3.clone()],
        )
        .is_err(),
        "AxpyGuardFailed -> UnboxF64Guard deopt -> 0-arg CallGeneric missing receiver",
    )?;

    // B: Numeric `a` with spilled 3-lane vectors -> `exec_spilled_small_axpy` (`exec_small_f64_axpy_slots == true` + `dst: Some`).
    let ok3 = run_synthetic_plan(
        sess,
        &cl_rc,
        &plan_rc,
        vec![RVal::scalar_dbl(RDouble::from_f64(2.0)), v3.clone(), v3],
    )?;
    ensure(ok3.r_len_u64() == 3, "spilled 3-lane axpy with dst: Some")?;

    // C: Numeric `a` with spilled 9-lane vectors -> `exec_small_f64_axpy_slots == false` (`> 8` lanes) + `negate_term == false` (`"+"`).
    let v9 = RVal::dbl_vec(vec![RDouble::ONE; 9]);
    let ok9 = run_synthetic_plan(
        sess,
        &cl_rc,
        &plan_rc,
        vec![RVal::scalar_dbl(RDouble::from_f64(2.0)), v9.clone(), v9],
    )?;
    ensure(ok9.r_len_u64() == 9, "spilled 9-lane axpy '+' fallback")?;

    // D: `UnboxF64Guard` on `integer` scalar (`literal_finite_i32` `.or_else` branch).
    plan_mut.entry_f64_formals.clear();
    plan_mut.ops = vec![
        FastRegOp::LoadLocal {
            dst: RegIdx::from_raw(0),
            slot: LocalSlotIdx::from_raw(0),
        },
        FastRegOp::UnboxF64Guard {
            dst: F64RegIdx::from_raw(0),
            src: RegIdx::from_raw(0),
            deopt_pc: 3,
        },
        FastRegOp::BoxF64 {
            dst: RegIdx::from_raw(1),
            src: F64RegIdx::from_raw(0),
        },
        FastRegOp::Return {
            src: RegIdx::from_raw(1),
        },
    ];
    let p_int = Rc::new(plan_mut);
    ensure(
        run_synthetic_plan(
            sess,
            &cl_rc,
            &p_int,
            vec![RVal::scalar_int(RInteger::from_raw_abi(5))],
        )? == RVal::scalar_dbl(RDouble::from_f64(5.0)),
        "UnboxF64Guard integer scalar unboxing",
    )
}

/// Exercises all R-level `rook-eval-fast` interpreter, PIC, S3 `Ops`, and `i32` overflow deopt edges.
///
/// # Returns
/// `Ok(())` when every `rook-eval-fast` edge path evaluates accurately.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn fast_plan_and_scalar_edge_paths_reach_100_percent_coverage() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_v1_bundle_and_synthetic_burst_edges(&mut sess)?;

    let script = r#"
        nf_leaf <- function(...) sys.nframe()
        rec_nf <- function(n) {
            if (n > 1L) 0L + rec_nf(n - 1L) else { leaf_only <- "hi"; nf_leaf() }
        }
        outer_nf <- function(...) rec_nf(3L)
        nf_res <- outer_nf()
        eval_nf <- (function(...) eval(quote(rec_nf(2L)), envir = .GlobalEnv))()

        Ops.mybox <- function(e1, e2) TRUE
        `[.mybox` <- function(x, i) 42.0
        bx <- structure(2.0, class = "mybox")
        no_ops <- structure(1.0, class = "plain_no_ops")
        ops_fn <- function(a, b) list(a + b, a < b, a | b, a & b)
        ops_res <- ops_fn(1.0, bx)
        ops_no_res <- ops_fn(1.0, no_ops)
        sub_obj <- (function(x) x[1L])(bx)
        or_plain <- (function(a, b) a | b)(TRUE, FALSE)

        sub_val_fn <- function() { x <- c(10.0, 20.0); y <- (x[1L] <- 99.0); y + x[2L] }
        sv_res <- sub_val_fn()

        sc_or <- function(a, b) a || b
        or_res <- c(sc_or(TRUE, FALSE), sc_or(FALSE, TRUE), sc_or(NA, FALSE))

        pop_rec <- function(n) {
            if (n == 2L) return(1L + pop_rec(1L))
            for (k in 1:3) { if (k == 1L) return(8L) }
            0L
        }
        pop_res <- pop_rec(2L)

        cmp_no_ops <- (function(x) if (x < 2.0) 1L else 0L)(no_ops)

        dlr_fn <- function(x) x$missing_field
        empty_e <- new.env(parent = emptyenv())
        dlr_null <- is.null(dlr_fn(NULL)) && is.null(dlr_fn(empty_e))

        sink_pure <- function(z) z
        impure <- function() 5.0
        pure_caller <- function(x, y) {
            list(
                sink_pure(-x),
                sink_pure(x + y),
                sink_pure(y + x),
                sink_pure(-(impure())),
                sink_pure(impure() + 1.0),
                sink_pure(1.0 + impure())
            )
        }
        pc1 <- pure_caller(1.0, 2.0)
        pc2 <- pure_caller(no_ops, 2.0)

        i32_min_rec <- function(n, a) if (n <= 0L) 0L - a - 1L else i32_min_rec(n - 1L, a)
        ovf_res <- i32_min_rec(1L, 2147483647L)

        all(
            nf_res >= 3L,
            eval_nf >= 2L,
            length(ops_res) == 4L,
            length(ops_no_res) == 4L,
            sub_obj == 42.0,
            or_plain,
            sv_res == 119.0,
            identical(or_res, c(TRUE, TRUE, NA)),
            pop_res == 9L,
            cmp_no_ops == 1L,
            dlr_null,
            length(pc1) == 6L,
            length(pc2) == 6L,
            is.na(ovf_res)
        )
    "#;
    let out = sess.eval_source(FileId::MIN, script)?;
    ensure(
        out.value == RVal::scalar_bool(true),
        "fast_plan R edge script returned TRUE",
    )
}
