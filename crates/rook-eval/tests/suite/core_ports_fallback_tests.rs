// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Direct branch-coverage verification for `rook_eval_core::ports::CORE_FALLBACK_PORTS` and [`VmDomainPorts`].

use rook_core::{FileId, RComplex, RDouble};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::coerce::combine_c;
use rook_eval::fast_ir::ClosurePurityTier;
use rook_eval::ports::{
    CORE_FALLBACK_PORTS, ClosureCompileReq, FastPlanExecReq, S4DirectDispatchReq,
};
use rook_eval::profiler::call_expr_head_label;
use rook_eval::value::{CompactSeqMode, LangCall, RAttrs, RVal, S4Box};
use rook_eval::vm::{CallFrame, EnvGenId, Vm};
use rook_rt::CompactSeqDesc;
use rook_rt::RefCountWord;
use rook_rt::abi::{
    NativeKernelEntry, NativeKernelFn, NativeKernelSig, NativeParamAbi, NativeRetAbi,
};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies `CoreOnlyFallbackAdapter` default methods on `EvalFastPort`, `EvalDataPort`, and `EvalIoPort`.
///
/// # Arguments
/// * `sess` - Active [`RSession`] supplying a real [`Vm`] and compiled closure fixture.
///
/// # Returns
/// `Ok(())` when every fallback method returns its expected core-only sentinel/error.
///
/// # Errors
/// Propagates assertion errors.
fn verify_fast_data_io_fallback_ports(sess: &mut RSession) -> RookResult<()> {
    let out = sess.eval_source(FileId::MIN, "function(x) x + 1L")?;
    let RVal::Closure(mut cl) = out.value else {
        return ensure(false, "expected closure RVal");
    };
    let Some(plan) = cl.fast_plan.clone() else {
        return ensure(false, "expected compiled fast_plan");
    };
    let fp = CORE_FALLBACK_PORTS.fast;
    ensure(
        fp.classify_closure_purity(&[], &RVal::Null) == ClosurePurityTier::DynamicFallbackOnly,
        "fallback classify_closure_purity",
    )?;
    ensure(
        fp.compile_closure_plan_for_env(ClosureCompileReq {
            params: &[],
            body: &RVal::Null,
            epoch: sess.vm.base_guard_epoch,
            enclosing_env: EnvGenId::new(0, 0),
            upvalue_envs: &[],
        })
        .is_none(),
        "fallback compile_closure_plan_for_env",
    )?;
    fp.try_upgrade_self_plan_with_kernels(&mut cl, "f", sess.vm.base_guard_epoch, &BTreeMap::new());
    ensure(
        fp.match_strict_args(&[], Vec::new()).is_none()
            && !fp.is_eager_safe_raw_arg(&RVal::Null, &sess.vm, Vm::GLOBAL_ENV)
            && matches!(
                fp.eval_verified_eager_arg(&sess.vm, &RVal::Null, Vm::GLOBAL_ENV),
                RVal::Null
            )
            && fp
                .try_eval_pure_call_arg(&RVal::Null, &sess.vm, Vm::GLOBAL_ENV)
                .is_none()
            && !fp.can_enter_fast_plan(&sess.vm, &plan, Vm::GLOBAL_ENV),
        "fallback fast eager/enter queries",
    )?;
    ensure(
        fp.exec_fast_plan(
            &mut sess.vm,
            FastPlanExecReq {
                cl: &cl,
                plan: &plan,
                matched_args: Vec::new(),
                caller_env: Vm::GLOBAL_ENV,
                s3_ctx: None,
            },
        )
        .is_err()
            && fp.resolve_or_recompile_fast_plan(&sess.vm, &cl).is_none()
            && fp
                .upgrade_closure_fast_plan_in_place(&sess.vm, &mut cl)
                .is_none()
            && fp
                .resolve_lexical_upvalues(&sess.vm, Vm::GLOBAL_ENV, &[], &RVal::Null)
                .is_empty()
            && !fp.is_any_guarded_sym_shadowed(&sess.vm, Vm::GLOBAL_ENV, &[])
            && fp
                .eval_fast_dollar(&mut sess.vm, RVal::Null, "a", Vm::GLOBAL_ENV)
                .is_err(),
        "fallback fast exec/recompile/dollar methods",
    )?;

    let dp = CORE_FALLBACK_PORTS.data;
    let mut dummy = RVal::Null;
    let mut cow = 0_u64;
    ensure(
        !dp.is_data_builtin("data.frame")
            && dp
                .eval_data_builtin(&mut sess.vm, "data.frame", Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && dp
                .eval_dataframe_nse_special(&mut sess.vm, "with", &[], Vm::GLOBAL_ENV)
                .is_err()
            && dp
                .eval_system_time_special(&mut sess.vm, &[], Vm::GLOBAL_ENV)
                .is_err()
            && dp.populate_data_mask_env(&mut sess.vm, &RVal::Null, Vm::GLOBAL_ENV)
                == Vm::GLOBAL_ENV
            && dp.cbind_data_frame(&sess.vm, &[]).is_err()
            && dp.rbind_data_frame(&sess.vm, &[]).is_err()
            && dp
                .duplicated_data_frame_flags(&RVal::Null, false)
                .is_empty()
            && dp.subset_single_data_frame(&sess.vm, &[]).is_err()
            && dp
                .assign_column_in_place(&mut dummy, &RVal::Null, &RVal::Null, &mut cow)
                .is_err()
            && dp
                .subassign_single_data_frame_in_place(&mut dummy, &[], &RVal::Null, &mut cow)
                .is_err()
            && dp.eval_as_posix(&sess.vm, &[], false).is_err()
            && dp.format_date_vec_default(&RVal::Null).is_none()
            && dp.format_posixt_vec_default(&RVal::Null).is_none(),
        "fallback EvalDataPort methods",
    )?;

    let ip = CORE_FALLBACK_PORTS.io;
    ensure(
        !ip.is_io_builtin("readLines")
            && ip
                .eval_io_builtin(&mut sess.vm, "readLines", &[], Vm::GLOBAL_ENV)
                .is_err()
            && ip
                .eval_capture_output_special(&mut sess.vm, &[], Vm::GLOBAL_ENV)
                .is_err()
            && ip
                .eval_save_special(&mut sess.vm, &[], Vm::GLOBAL_ENV)
                .is_err(),
        "fallback EvalIoPort methods",
    )
}

/// Verifies `CoreOnlyFallbackAdapter` default methods on `EvalStatsPort`, `EvalPkgPort`, and `EvalGraphicsPort`.
///
/// # Arguments
/// * `sess` - Active [`RSession`] supplying a real [`Vm`].
///
/// # Returns
/// `Ok(())` when every fallback method returns its expected core-only sentinel/error.
///
/// # Errors
/// Propagates assertion errors.
fn verify_stats_pkg_graphics_fallback_ports(sess: &mut RSession) -> RookResult<()> {
    let sp = CORE_FALLBACK_PORTS.stats;
    let mut warns = Vec::new();
    let mut dummy = RVal::Null;
    let mut cow = 0_u64;
    let s4 = S4Box {
        class_name: "dgCMatrix".to_owned(),
        slots: BTreeMap::new(),
    };
    ensure(
        !sp.is_stats_builtin("rnorm")
            && sp
                .eval_stats_builtin(&mut sess.vm, "rnorm", Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && !sp.is_complex_rval(&RVal::Null)
            && sp
                .eval_complex_matmul_r(&RVal::Null, &RVal::Null, &mut warns)
                .is_err()
            && sp
                .eval_complex_crossprod_r(&RVal::Null, None, false, &mut warns)
                .is_err()
            && sp
                .eval_complex_solve_r(&RVal::Null, None, &mut warns)
                .is_err()
            && sp.eval_complex_det_r(&RVal::Null, &mut warns).is_err()
            && sp
                .eval_sparse_matmul_r(&RVal::Null, &RVal::Null, &mut warns)
                .is_err()
            && sp
                .eval_sparse_crossprod_r(&RVal::Null, None, false, &mut warns)
                .is_err()
            && sp
                .eval_sparse_solve_r(&RVal::Null, None, &mut warns)
                .is_err()
            && sp.sparse_transpose(&RVal::Null).is_err()
            && sp.sparse_diag_extract(&RVal::Null).is_err()
            && sp
                .sparse_row_col_stat(&RVal::Null, true, false, false)
                .is_err()
            && sp.sparse_as_matrix(&RVal::Null).is_err()
            && sp.format_sparse_s4(&s4).contains("dgCMatrix")
            && sp
                .eval_sparse_subset(&RVal::Null, &[], true, &mut warns)
                .is_err()
            && sp
                .apply_sparse_subassign(&mut dummy, &[], &RVal::Null, &mut cow, &mut warns)
                .is_err(),
        "fallback EvalStatsPort methods",
    )?;
    verify_pkg_and_graphics_fallback_ports(sess)
}

/// Exercises `EvalPkgPort` and `EvalGraphicsPort` default methods on `CoreOnlyFallbackAdapter`.
///
/// # Arguments
/// * `sess` - Active [`RSession`] supplying a real [`Vm`].
///
/// # Returns
/// `Ok(())` when every package, S4, and graphics fallback method returns its expected sentinel/error.
///
/// # Errors
/// Propagates assertion errors.
fn verify_pkg_and_graphics_fallback_ports(sess: &mut RSession) -> RookResult<()> {
    let pp = CORE_FALLBACK_PORTS.pkg;
    pp.init_default_namespaces(&mut sess.vm);
    pp.ensure_attached_std_hydrated(&mut sess.vm, Vm::GLOBAL_ENV);
    let q_call = LangCall {
        head: RVal::Symbol("?".to_owned()),
        args: Vec::new(),
        attrs: RAttrs::default(),
    };
    ensure(
        !pp.is_pkg_builtin("setClass")
            && pp
                .eval_pkg_builtin(&mut sess.vm, "setClass", Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && pp.resolve_env_or_search_arg(&sess.vm, &RVal::Null).is_ok()
            && pp.check_env_mutable(&sess.vm, Vm::GLOBAL_ENV, "x").is_ok()
            && pp.eval_namespace_access(&mut sess.vm, false, &[]).is_err()
            && pp
                .eval_nse_package_call(&mut sess.vm, "library", &[], Vm::GLOBAL_ENV)
                .is_err()
            && pp.find_binding_env_for_super_or_inherits(&sess.vm, Vm::GLOBAL_ENV, "x")
                == Vm::GLOBAL_ENV
            && pp
                .eval_question_help_special(&mut sess.vm, &q_call, Vm::GLOBAL_ENV)
                .is_err()
            && pp.extract_nse_topic_str(None).is_empty()
            && pp
                .eval_is_na_assign(&mut sess.vm, Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && pp
                .eval_length_assign(&mut sess.vm, Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && pp
                .eval_xtfrm_default(&mut sess.vm, &[], Vm::GLOBAL_ENV)
                .is_err(),
        "fallback EvalPkgPort primary methods",
    )?;
    ensure(
        pp.try_dispatch_internal_generic(&mut sess.vm, "length", &[], Vm::GLOBAL_ENV)
            .is_ok_and(|o| o.is_none())
            && pp
                .try_dispatch_s4_direct(
                    &mut sess.vm,
                    S4DirectDispatchReq {
                        generic_name: "show",
                        dispatch_args: &[],
                        forwarded_args: Vec::new(),
                        fallback_fn: None,
                        env_id: Vm::GLOBAL_ENV,
                    },
                )
                .is_ok_and(|o| o.is_none())
            && pp
                .try_oop_group_dispatch(&mut sess.vm, "+", "Ops", &[], Vm::GLOBAL_ENV)
                .is_ok_and(|o| o.is_none())
            && pp
                .try_oop_unary_op(&mut sess.vm, "-", &RVal::Null, Vm::GLOBAL_ENV)
                .is_ok_and(|o| o.is_none())
            && pp
                .try_dispatch_cbind_rbind(&mut sess.vm, "cbind", &[], Vm::GLOBAL_ENV)
                .is_ok_and(|o| o.is_none())
            && pp
                .eval_ref_class_dollar(&mut sess.vm, &RVal::Null, "x")
                .is_err()
            && pp
                .assign_ref_class_field(&mut sess.vm, &RVal::Null, "x", RVal::Null)
                .is_err()
            && !pp.has_s4_method_for_receiver(&sess.vm, "show", &RVal::Null)
            && pp
                .instantiate_ref_class(&mut sess.vm, "Box", Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && pp
                .run_valid_object(&mut sess.vm, &RVal::Null, false, false, Vm::GLOBAL_ENV)
                .is_ok(),
        "fallback EvalPkgPort S4/RefClass methods",
    )?;

    let gp = CORE_FALLBACK_PORTS.graphics;
    ensure(
        !gp.is_graphics_builtin("plot")
            && gp
                .eval_graphics_builtin(&mut sess.vm, "plot", &[], Vm::GLOBAL_ENV)
                .is_err()
            && gp
                .eval_curve_nse_special(&mut sess.vm, &[], Vm::GLOBAL_ENV)
                .is_err()
            && gp.take_wasm_canvas_stream(&mut sess.vm).is_empty(),
        "fallback EvalGraphicsPort methods",
    )
}

/// Exercises all `CoreOnlyFallbackAdapter` default trait methods and [`VmDomainPorts`] `Debug` formatting.
///
/// # Returns
/// `Ok(())` when all fallback trait ports behave deterministically.
///
/// # Errors
/// Propagates assertion errors.
#[test]
fn core_only_fallback_domain_ports_cover_all_default_methods() -> RookResult<()> {
    let dbg = format!("{CORE_FALLBACK_PORTS:?}");
    ensure(
        dbg.contains("VmDomainPorts"),
        "VmDomainPorts Debug formatting",
    )?;
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_fast_data_io_fallback_ports(&mut sess)?;
    verify_stats_pkg_graphics_fallback_ports(&mut sess)
}

/// Pure `f64 -> f64` C-ABI callback used to exercise native kernel dispatch and non-float rejection.
///
/// # Arguments
/// * `x` - Input scalar `f64`.
///
/// # Returns
/// `x * 2.0`.
const extern "C" fn double_scalar_c_kernel(x: f64) -> f64 {
    x * 2.0
}

/// Exercises `Vm` port delegators, profiler frame helpers, and native `(f64) -> f64` kernel guard paths.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all `Vm` delegators and helpers behave as expected.
///
/// # Errors
/// Propagates assertion errors.
fn verify_vm_delegators_and_profiler_helpers(sess: &mut RSession) -> RookResult<()> {
    sess.vm.ensure_attached_std_hydrated(Vm::GLOBAL_ENV);
    ensure(
        sess.vm
            .eval_fast_dollar(RVal::Null, "a", Vm::GLOBAL_ENV)
            .is_ok()
            && sess
                .vm
                .resolve_env_or_search_arg(&RVal::Env(Vm::GLOBAL_ENV))
                .is_ok()
            && sess
                .vm
                .eval_is_na_assign(
                    vec![
                        (None, RVal::dbl_vec(vec![RDouble::ONE])),
                        (None, RVal::scalar_bool(true)),
                    ],
                    Vm::GLOBAL_ENV,
                )
                .is_ok()
            && sess
                .vm
                .eval_length_assign(
                    vec![
                        (None, RVal::dbl_vec(vec![RDouble::ONE, RDouble::ONE])),
                        (None, RVal::dbl_vec(vec![RDouble::ONE])),
                    ],
                    Vm::GLOBAL_ENV,
                )
                .is_ok()
            && sess
                .vm
                .eval_xtfrm_default(&[(None, RVal::dbl_vec(vec![RDouble::ONE]))], Vm::GLOBAL_ENV)
                .is_ok(),
        "Vm fast/env/assign/xtfrm delegators",
    )?;
    ensure(
        sess.vm
            .try_dispatch_internal_generic("length", &[(None, RVal::Null)], Vm::GLOBAL_ENV)
            .is_ok_and(|o| o.is_none())
            && sess
                .vm
                .try_oop_group_dispatch("+", "Ops", &[], Vm::GLOBAL_ENV)
                .is_ok_and(|o| o.is_none())
            && sess
                .vm
                .try_oop_unary_op("-", &RVal::Null, Vm::GLOBAL_ENV)
                .is_ok_and(|o| o.is_none())
            && sess
                .vm
                .try_dispatch_cbind_rbind("cbind", &[], Vm::GLOBAL_ENV)
                .is_ok_and(|o| o.is_none()),
        "Vm OOP dispatch delegators",
    )?;

    let empty_ns = RVal::Call(Rc::new(LangCall {
        head: RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("::".to_owned()),
            args: Vec::new(),
            attrs: RAttrs::default(),
        })),
        args: Vec::new(),
        attrs: RAttrs::default(),
    }));
    let frame = CallFrame {
        env_id: Vm::GLOBAL_ENV,
        caller_frame_num: 0,
        func: RVal::Null,
        call_expr: RVal::Call(Rc::new(LangCall {
            head: RVal::Symbol("demo_fn".to_owned()),
            args: Vec::new(),
            attrs: RAttrs::default(),
        })),
        on_exit: Vec::new(),
        s3_ctx: None,
        s4_ctx: None,
        srcref: None,
    };
    ensure(
        call_expr_head_label(&empty_ns) == "<Anonymous>"
            && Vm::format_frames_quoted_inner_first(&[]).is_empty()
            && Vm::format_frames_quoted_inner_first(&[frame]) == "\"demo_fn\" ",
        "profiler call label & quoted stack formatters",
    )?;

    let _ = sess.eval_source(FileId::MIN, "native_dbl_test <- function(x) x * 2.0")?;
    let sig = NativeKernelSig::new(vec![NativeParamAbi::F64], NativeRetAbi::F64);
    let kid = sess.vm.register_native_kernel(NativeKernelEntry {
        symbol_name: "native_dbl_test".to_owned(),
        fn_ptr: NativeKernelFn::F64Unary(double_scalar_c_kernel).raw_ptr(),
        arity: 1,
        sig_hash: sig.sig_hash(),
        required_base_epoch: 0,
    });
    ensure(
        sess.vm
            .try_invoke_native_kernel(kid, &[RVal::scalar_str("not_f64")])
            .is_none()
            && sess
                .vm
                .try_invoke_native_kernel(kid, &[RVal::scalar_dbl(RDouble::from_f64(3.0))])
                .is_some(),
        "1-arg f64 native kernel guard & execution",
    )
}

/// Exercises `rook-eval-core` and `rook-eval-data` edge branches and unknown-builtin port guards.
///
/// # Returns
/// `Ok(())` when every edge path executes cleanly.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn core_and_data_edge_branches_cover_remaining_paths() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_vm_delegators_and_profiler_helpers(&mut sess)?;

    let dp = sess.vm.domain_ports.data;
    let ip = sess.vm.domain_ports.io;
    let pp = sess.vm.domain_ports.pkg;
    let sp = sess.vm.domain_ports.stats;
    ensure(
        dp.eval_data_builtin(&mut sess.vm, "__unknown__", Vec::new(), Vm::GLOBAL_ENV)
            .is_err()
            && dp
                .eval_data_builtin(
                    &mut sess.vm,
                    "with",
                    vec![(None, RVal::Null), (None, RVal::scalar_bool(true))],
                    Vm::GLOBAL_ENV,
                )
                .is_ok()
            && ip
                .eval_io_builtin(&mut sess.vm, "__unknown__", &[], Vm::GLOBAL_ENV)
                .is_err()
            && pp
                .eval_pkg_builtin(&mut sess.vm, "__unknown__", Vec::new(), Vm::GLOBAL_ENV)
                .is_err()
            && sp
                .eval_stats_builtin(&mut sess.vm, "__unknown__", Vec::new(), Vm::GLOBAL_ENV)
                .is_err(),
        "domain adapters reject unknown builtin names",
    )?;

    let huge_dbl_seq = RVal::CompactSeq(
        CompactSeqDesc {
            start: 1,
            step: 1,
            len: CompactSeqDesc::MAX_MATERIALIZE_LEN.saturating_add(1),
            refcount: RefCountWord::UNIQUE,
        },
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    let mut cw = Vec::new();
    ensure(
        combine_c(&[(None, huge_dbl_seq.clone())], &mut cw).is_err()
            && combine_c(
                &[
                    (None, huge_dbl_seq.clone()),
                    (
                        None,
                        RVal::scalar_cplx(RComplex::new(RDouble::ONE, RDouble::ONE)),
                    ),
                ],
                &mut cw,
            )
            .is_err()
            && combine_c(
                &[(None, huge_dbl_seq), (None, RVal::scalar_str("a"))],
                &mut cw,
            )
            .is_err(),
        "combine_c propagates double/complex/character materialization errors",
    )?;

    let r_script = r#"
        eg <- expand.grid(integer(0), new.env())
        ord_e <- order(integer(0), character(0))
        rep_empty <- rep(1:2, times = 0L, length.out = 2L)
        a1 <- tryCatch(eval(as.call(list(as.symbol("<-"), as.call(list(1, as.symbol("x"))), 2))), error = function(e) "err")
        a2 <- tryCatch(eval(as.call(list(as.symbol("<-"), as.call(list(as.symbol("foo"))), 2))), error = function(e) "err")
        lnk <- "logit"
        v_nm <- "constant"
        fams <- list(binomial(lnk), quasi(identity, variance = v_nm))
        df_na_rn <- tryCatch(data.frame(a = 1:2, row.names = NA_character_), error = function(e) "err")
        sub_dc <- do.call("subset", list(data.frame(a = 1:3)))
        rx <- "abc"
        rm_desc <- list(structure(1L, match.length = NA_integer_))
        regmatches(rx, rm_desc) <- list("z")
        fc_def <- formatC(1.25)
        stopifnot(
            nrow(eg) == 0L,
            length(ord_e) == 0L,
            length(rep_empty) == 2L,
            a1 == "err",
            a2 == "err",
            length(fams) == 2L,
            df_na_rn == "err",
            nrow(sub_dc) == 3L,
            is.na(rx),
            nzchar(fc_def)
        )
        TRUE
    "#;
    let out = sess.eval_source(FileId::MIN, r_script)?;
    ensure(
        out.value == RVal::scalar_bool(true),
        "expected TRUE from core/data edge script",
    )
}
