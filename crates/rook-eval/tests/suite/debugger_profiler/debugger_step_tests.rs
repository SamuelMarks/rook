// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Interactive `browser()`, `debug`/`debugonce`/`undebug`/`isdebugged`, and non-blocking
//! `rook-eval::step_checkpoint` (`NonBlockingStepProbe`, `VmPeriodicCheckpoint`) tests.

use super::{assert_session_errs, ensure, run_loop_fuel_probe_case};
use rook_core::FileId;
use rook_error::{DiagnosticCode, RookError, RookResult};
use rook_eval::{
    NonBlockingStepProbe, RSession, StepYieldReason, StepYieldRule,
    debugger::{AutoContinueDebugPort, BrowserCommand, DebugInputPort as _, parse_browser_command},
    ffi_eval::eval_flow_to_rook_error,
    hooks_srcref::parse_and_lower_r_with_srcref,
    step_checkpoint::{compact_print_preview, is_nonempty_brace_block, summarize_rval_cow},
    value::{EvalFlow, RVal},
    vm::{VarSlot, Vm},
};
use std::collections::BTreeSet;

/// Builds the scripted interactive browser command queue for `debug`, `debugonce`, and nested `Q`.
///
/// # Returns
/// Ordered list of browser input lines.
fn build_interactive_step_commands() -> Vec<String> {
    [
        ":help",
        ":invalid_cmd",
        "where",
        "browserText(1L)",
        "browserCondition(1L)",
        "helper_step(2L)",
        "1 + *",
        "unknown_var_zzz",
        "return(99L)",
        "x <- x + 5L",
        "x",
        "n",
        "",
        "n",
        "f",
        "s",
        "where",
        "f",
        "cont",
        "next",
        "step",
        "finish",
        "c",
        "where",
        "browser(text = 'inner_b')",
        "Q",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

/// Runs interactive `debug`, `debugonce`, and nested `browser()` `Q` abort checks on a session.
///
/// # Returns
/// `Ok(())` when all stepping, frame mutation, and top-level `Q` abort checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_interactive_debug_and_nested_q_abort() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    sess.set_debug_commands(build_interactive_step_commands());
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        helper_step <- function(v) {
            y <- v * 2L
            y + 1L
        }
        outer_step <- function(x) {
            acc <- 0L
            for (i in 1:4) {
                acc <- acc + helper_step(i)
            }
            res <- helper_step(x)
            res + acc
        }
        stopifnot(!isdebugged(outer_step))
        debug("outer_step", text = "dbg_tag", condition = list(code = 7L))
        stopifnot(isdebugged("outer_step"))
        ans <- outer_step(10L)
        stopifnot(identical(ans, 55L))
        undebug(outer_step)
        stopifnot(!isdebugged(outer_step))
        suppressWarnings(undebug(outer_step))

        options(keep.source = FALSE)
        once_helper <- function(z) {
            a <- z + 1L
            a
        }
        once_fn <- function(z) {
            b <- once_helper(z)
            b + 1L
        }
        debugonce(once_fn)
        stopifnot(isdebugged(once_fn))
        r_once1 <- once_fn(5L)
        stopifnot(!isdebugged(once_fn))
        r_once2 <- once_fn(5L)
        stopifnot(identical(r_once1, 7L), identical(r_once2, 7L))
        "#,
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        "before_q <- TRUE\nbrowser(skipCalls = 5L)\nafter_q_ran <- TRUE\n",
    )?;
    let check_q = sess.eval_source(
        FileId::MIN,
        "before_q && !exists('after_q_ran', inherits = FALSE)",
    )?;
    ensure(
        check_q.value == RVal::scalar_bool(true),
        "Q inside browser() aborted cleanly via EvalFlow::AbortToTopLevel",
    )?;
    let out_txt = sess.take_stdout();
    ensure(
        out_txt.contains("debugging in: outer_step(10L)")
            && out_txt.contains("Error [E1601]")
            && out_txt.contains("where 1")
            && out_txt.contains("dbg_tag"),
        "browser output contains debugging banner, E1601 message, where stack, and browserText",
    )
}

/// Verifies `AutoContinueDebugPort`, `parse_browser_command`, FFI `AbortToTopLevel`, and auto-skip.
///
/// # Returns
/// `Ok(())` when all parser and non-interactive browser checks pass.
///
/// # Errors
/// Propagates parser, evaluation, or assertion failures.
#[test]
fn browser_parser_auto_port_and_noninteractive_guards_cover_all_branches() -> RookResult<()> {
    let mut auto_port = AutoContinueDebugPort;
    ensure(
        auto_port.read_debug_line("Browse[1]> ").is_none(),
        "AutoContinueDebugPort returns None",
    )?;
    ensure(
        parse_browser_command("   ", true)? == BrowserCommand::Next,
        "empty browser command in step mode -> Next",
    )?;
    ensure(
        parse_browser_command("", false)? == BrowserCommand::Continue,
        "empty browser command in normal mode -> Continue",
    )?;
    ensure(
        parse_browser_command(":help", false)? == BrowserCommand::Help,
        ":help directive",
    )?;
    let bad_cmd_err = parse_browser_command(":bogus", false);
    ensure(
        bad_cmd_err
            .as_ref()
            .is_err_and(|e| e.code() == DiagnosticCode::DebuggerCommandInvalid),
        "E1601 raised on unknown :directive",
    )?;
    ensure(
        eval_flow_to_rook_error(EvalFlow::AbortToTopLevel)
            .to_string()
            .contains("FFI"),
        "AbortToTopLevel rejected across C FFI boundary",
    )?;
    ensure(
        Vm::closure_id_of_rval(&RVal::Null).is_none(),
        "closure_id_of_rval(Null) is None",
    )?;

    let mut non_inter = RSession::with_in_memory_io(Vec::new());
    let _ = non_inter.eval_source(
        FileId::MIN,
        r#"
        browser(expr = FALSE)
        browser(text = "auto_skip", condition = 123L, skipCalls = 0L)
        bt_out <- browserText()
        bc_out <- browserCondition()
        stopifnot(identical(bt_out, ""), is.null(bc_out))
        "#,
    )?;
    assert_session_errs(
        &mut non_inter,
        &[
            "browserText(0L)",
            "browserText(new.env())",
            "browser(expr = NA)",
            "browser(text = new.env())",
            "browser(skipCalls = new.env())",
        ],
    )
}

/// Verifies interactive browser stepping, strict `E1601`, loop-return `Finish`, and `debug` entry `Q`.
///
/// # Returns
/// `Ok(())` when all interactive stepping, strict mode, and entry-abort checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn browser_stepping_debug_debugonce_and_abort_to_toplevel_cover_all_branches() -> RookResult<()> {
    verify_interactive_debug_and_nested_q_abort()?;

    let mut strict_sess = RSession::with_in_memory_io(Vec::new());
    strict_sess.set_debug_commands(vec![":bad_strict".to_owned()]);
    let strict_err = strict_sess.eval_source(
        FileId::MIN,
        "options(rook.browser.strict = TRUE); browser()",
    );
    ensure(
        strict_err.is_err_and(|e| e.code() == DiagnosticCode::DebuggerCommandInvalid),
        "strict browser mode propagates E1601 RookError",
    )?;

    let mut fin_ret_sess = RSession::with_in_memory_io(Vec::new());
    fin_ret_sess.set_debug_commands(vec![
        "n".to_owned(),
        "n".to_owned(),
        "f".to_owned(),
        "c".to_owned(),
    ]);
    let _ = fin_ret_sess.eval_source(
        FileId::MIN,
        r"
        inner_loop_ret <- function() {
            for (i in 1:3) {
                if (i == 1L) return(77L)
            }
            0L
        }
        outer_caller <- function() {
            v <- inner_loop_ret()
            v + 1L
        }
        debug(inner_loop_ret)
        stopifnot(identical(outer_caller(), 78L))
        ",
    )?;

    let mut q_entry_sess = RSession::with_in_memory_io(Vec::new());
    q_entry_sess.set_debug_commands(vec!["Q".to_owned()]);
    let _ = q_entry_sess.eval_source(
        FileId::MIN,
        r#"
        w_cnt <- 0L
        while (w_cnt < 2L) { w_cnt <- w_cnt + 1L }
        r_cnt <- 0L
        repeat { r_cnt <- r_cnt + 1L; if (r_cnt >= 2L) break }
        f_q <- function() { stop("never_reached") }
        debug(f_q)
        f_q()
        "#,
    )?;
    assert_session_errs(
        &mut q_entry_sess,
        &[
            "debug()",
            "debug(sum)",
            "debug(42L)",
            "debug(function(x) x, text = new.env())",
            "undebug(sum)",
            "isdebugged(123L)",
        ],
    )
}

/// Verifies [`NonBlockingStepProbe::new`] fuel clamping and [`NonBlockingStepProbe::should_pause`] rules.
///
/// # Returns
/// `Ok(())` when every `StepYieldRule` pause decision matches specification.
///
/// # Errors
/// Propagates assertion failures.
fn verify_step_probe_pause_rules() -> RookResult<()> {
    let p_zero_fuel = NonBlockingStepProbe::new(BTreeSet::new(), StepYieldRule::StepInto, 2, 0, 0);
    ensure(
        p_zero_fuel.remaining_fuel == 1
            && !p_zero_fuel.should_pause(1, Some(1), 0, 0)
            && p_zero_fuel.should_pause(2, None, 0, 0),
        "fuel=0 clamp and StepInto min_trigger_ordinal",
    )?;

    let mut bps = BTreeSet::new();
    let _ = bps.insert(10);
    let p_replay = NonBlockingStepProbe::new(
        bps.clone(),
        StepYieldRule::ReplayToOrdinal { target_ordinal: 5 },
        0,
        0,
        100,
    );
    ensure(
        !p_replay.should_pause(3, Some(10), 0, 0) && p_replay.should_pause(5, None, 0, 0),
        "ReplayToOrdinal ignores breakpoints before target and pauses at target",
    )?;

    let p_cont = NonBlockingStepProbe::new(bps.clone(), StepYieldRule::Continue, 0, 0, 100);
    ensure(
        !p_cont.should_pause(0, None, 0, 0)
            && !p_cont.should_pause(0, Some(9), 0, 0)
            && p_cont.should_pause(0, Some(10), 0, 0),
        "Continue breakpoint line rules",
    )?;

    let p_over = NonBlockingStepProbe::new(
        bps.clone(),
        StepYieldRule::StepOver { max_call_depth: 1 },
        0,
        0,
        100,
    );
    ensure(
        p_over.should_pause(0, None, 1, 0)
            && !p_over.should_pause(0, Some(9), 2, 0)
            && p_over.should_pause(0, Some(10), 2, 0),
        "StepOver call_depth and breakpoint rules",
    )?;

    let p_out_fn = NonBlockingStepProbe::new(
        bps.clone(),
        StepYieldRule::StepOut {
            origin_call_depth: 2,
            target_loop_depth: None,
        },
        0,
        0,
        100,
    );
    ensure(
        !p_out_fn.should_pause(0, None, 2, 0)
            && p_out_fn.should_pause(0, Some(10), 2, 0)
            && p_out_fn.should_pause(0, None, 1, 0),
        "StepOut function rules",
    )?;

    let p_out_loop = NonBlockingStepProbe::new(
        bps,
        StepYieldRule::StepOut {
            origin_call_depth: 1,
            target_loop_depth: Some(0),
        },
        0,
        0,
        100,
    );
    ensure(
        p_out_loop.should_pause(0, None, 0, 2)
            && !p_out_loop.should_pause(0, None, 2, 0)
            && !p_out_loop.should_pause(0, None, 1, 1)
            && p_out_loop.should_pause(0, None, 1, 0),
        "StepOut loop rules",
    )
}

/// Verifies `is_nonempty_brace_block`, `compact_print_preview`, and `summarize_rval_cow` unit cases.
///
/// # Returns
/// `Ok(())` when all helper branches pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn step_probe_rules_and_cow_preview_helpers_cover_all_branches() -> RookResult<()> {
    verify_step_probe_pause_rules()?;
    ensure(
        !is_nonempty_brace_block(&RVal::Null)
            && !is_nonempty_brace_block(&RVal::make_call(RVal::Null, Vec::new()))
            && !is_nonempty_brace_block(&RVal::make_call(
                RVal::Symbol("f".to_owned()),
                vec![(None, RVal::Null)],
            ))
            && !is_nonempty_brace_block(&RVal::make_call(RVal::Symbol("{".to_owned()), Vec::new()))
            && is_nonempty_brace_block(&RVal::make_call(
                RVal::Symbol("{".to_owned()),
                vec![(None, RVal::Null)],
            )),
        "is_nonempty_brace_block covers all branches",
    )?;
    ensure(
        compact_print_preview("  [1]   42 \n") == "[1] 42"
            && compact_print_preview(&"x".repeat(120)).ends_with("..."),
        "compact_print_preview whitespace collapse and ellipsis truncation",
    )?;

    let uniq_atom = RVal::scalar_str("hello");
    ensure(
        summarize_rval_cow(&uniq_atom) == "unique (rc=1)",
        "unique atomic rc=1",
    )?;
    let shared_atom = uniq_atom.clone();
    ensure(
        summarize_rval_cow(&uniq_atom) == "shared (rc=2)"
            && summarize_rval_cow(&shared_atom) == "shared (rc=2)",
        "shared atomic rc=2",
    )?;
    let uniq_list = RVal::list_with_names(vec![RVal::Null], None);
    ensure(
        summarize_rval_cow(&uniq_list) == "unique (rc=1)",
        "unique list rc=1",
    )?;
    let _shared_list = uniq_list.clone();
    ensure(
        summarize_rval_cow(&uniq_list) == "shared (rc=2)"
            && summarize_rval_cow(&RVal::Null) == "immediate",
        "shared list rc=2 and immediate Null",
    )
}

/// Populates `.GlobalEnv` with diverse R types and verifies `summarize_rval_cow` & `summarize_env_bindings`.
///
/// # Arguments
/// * `sess` - Mutable [`RSession`] to populate and inspect.
///
/// # Returns
/// `Ok(())` when all COW tags and `.GlobalEnv` binding summaries match.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_global_env_binding_summaries(sess: &mut RSession) -> RookResult<()> {
    ensure(
        sess.vm.summarize_env_bindings(u32::MAX).is_empty(),
        "out-of-bounds env_id returns empty bindings",
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        setClass("DbgPt", slots = c(x = "numeric"))
        df_v <- data.frame(a = 1:2, b = c(3, 4))
        fac_v <- factor(c("lo", "hi"))
        s4_v <- new("DbgPt", x = 2.5)
        mat_v <- matrix(1:4, nrow = 2L, ncol = 2L)
        seq_v <- 1:10
        alt_v <- rep(7L, 2048L)
        call_v <- quote(a + b)
        fn_v <- function(a, b = a + 1L, c, ...) { a }
        makeActiveBinding("act_v", function() 99L, .GlobalEnv)
        .Last.value <- 123L
        "#,
    )?;
    let alt_val = sess.eval_source(FileId::MIN, "alt_v")?.value;
    let seq_val = sess.eval_source(FileId::MIN, "1:10")?.value;
    let call_val = sess.eval_source(FileId::MIN, "call_v")?.value;
    let s4_val = sess.eval_source(FileId::MIN, "s4_v")?.value;
    let fn_val = sess.eval_source(FileId::MIN, "fn_v")?.value;
    ensure(
        summarize_rval_cow(&alt_val).starts_with("altrep")
            && summarize_rval_cow(&seq_val) == "compact_seq (O(1))"
            && summarize_rval_cow(&call_val).starts_with("call")
            && summarize_rval_cow(&s4_val).starts_with("s4")
            && summarize_rval_cow(&fn_val).starts_with("closure"),
        "summarize_rval_cow tags AltRep, CompactSeq, Call, S4, and Closure",
    )?;

    let g_summaries = sess.vm.summarize_env_bindings(Vm::GLOBAL_ENV);
    ensure(
        !g_summaries
            .iter()
            .any(|b| b.name == ".Last.value" || b.name == ".Random.seed")
            && g_summaries.iter().any(|b| {
                b.name == "df_v" && b.type_tag == "data.frame" && b.dims == Some(vec![2, 2])
            })
            && g_summaries
                .iter()
                .any(|b| b.name == "fac_v" && b.type_tag == "factor")
            && g_summaries
                .iter()
                .any(|b| b.name == "s4_v" && b.type_tag == "S4(DbgPt)")
            && g_summaries
                .iter()
                .any(|b| b.name == "mat_v" && b.dims == Some(vec![2, 2]))
            && g_summaries
                .iter()
                .any(|b| b.name == "act_v" && b.type_tag == "active_binding"),
        "summarize_env_bindings filters internals and summarizes data.frame/factor/S4/matrix/active",
    )
}

/// Verifies invalid promise PID summarization, disabled/suspended step hooks, and `None`-srcref captures.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all invalid-promise and guard-hook checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_invalid_promise_and_probe_guard_hooks(sess: &mut RSession) -> RookResult<()> {
    let scratch_env = sess.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    if let Ok(eidx) = usize::try_from(scratch_env)
        && let Some(slot) = sess.vm.envs.get_mut(eidx)
    {
        let _ = slot.bindings.insert(
            "bad_prom".to_owned(),
            VarSlot::Promise {
                pid: u32::MAX,
                is_default: false,
            },
        );
    }
    ensure(
        sess.vm
            .summarize_env_bindings(scratch_env)
            .iter()
            .any(|b| b.name == "bad_prom" && b.cow_summary == "invalid promise"),
        "out-of-range promise pid summarized safely",
    )?;
    ensure(
        sess.vm.on_step_probe_boundary(None, Vm::GLOBAL_ENV).is_ok()
            && sess
                .vm
                .on_loop_body_step_probe(&RVal::Null, Vm::GLOBAL_ENV)
                .is_ok(),
        "step probe hooks ok when step_probe is None",
    )?;
    sess.vm.debugger.suspended_hooks = true;
    ensure(
        sess.vm.on_step_probe_boundary(None, Vm::GLOBAL_ENV).is_ok()
            && sess
                .vm
                .on_loop_body_step_probe(&RVal::Null, Vm::GLOBAL_ENV)
                .is_ok(),
        "step probe hooks no-op while suspended_hooks is true",
    )?;
    sess.vm.debugger.suspended_hooks = false;
    let cap_no_sr =
        sess.vm
            .build_paused_vm_capture(StepYieldReason::Paused, 0, None, Vm::GLOBAL_ENV);
    ensure(
        cap_no_sr.source_line.is_none() && cap_no_sr.frame_bindings.is_empty(),
        "top-level capture without srcref has None source_line and empty frame_bindings",
    )
}

/// Verifies paused closure-frame binding capture, corrupt promise slots, and step-probe guard hooks.
///
/// # Returns
/// `Ok(())` when all binding summary and paused capture checks pass.
///
/// # Errors
/// Propagates lowering, evaluation, or assertion failures.
#[test]
fn step_probe_binding_summaries_and_paused_frame_captures_cover_all_branches() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_global_env_binding_summaries(&mut sess)?;

    let (fn_stmts, srcfile_pin, fn_top_srs) = parse_and_lower_r_with_srcref(
        &mut sess.vm,
        FileId::MIN,
        "dbg.R",
        "probe_fn <- function(e_arg, lazy_arg, miss_arg, ...) {\n  forced <- e_arg + 1L\n  forced\n}\nprobe_fn(identity(10L), identity(50L), , d1 = 1L, d2 = 2L)\n",
    )?;
    sess.vm.gc_pinned_rvals.push(srcfile_pin);
    let _ = sess
        .eval_single_top_statement(fn_stmts.first().unwrap_or(&RVal::Null), fn_top_srs.first())?;
    sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::ReplayToOrdinal { target_ordinal: 2 },
        0,
        0,
        100,
    ));
    let paused_res =
        sess.eval_single_top_statement(fn_stmts.get(1).unwrap_or(&RVal::Null), fn_top_srs.get(1))?;
    ensure(paused_res.is_none(), "probe_fn yielded at ordinal 2")?;
    let cap = sess
        .vm
        .debugger
        .step_probe
        .as_ref()
        .and_then(|p| p.captured.clone())
        .ok_or_else(|| RookError::ToolQualityGate {
            tool: "step_checkpoint_test",
            message: "expected captured PausedVmCapture".to_owned(),
        })?;
    ensure(
        cap.reason == StepYieldReason::Paused
            && cap.source_file.as_deref() == Some("dbg.R")
            && cap.source_line == Some(3)
            && cap
                .frame_bindings
                .iter()
                .any(|b| b.name == "e_arg" && b.type_tag == "integer")
            && cap
                .frame_bindings
                .iter()
                .any(|b| b.name == "lazy_arg" && b.type_tag == "promise")
            && cap
                .frame_bindings
                .iter()
                .any(|b| b.name == "miss_arg" && b.type_tag == "missing")
            && cap
                .frame_bindings
                .iter()
                .any(|b| b.name == "..." && b.type_tag == "dots"),
        "frame_bindings captures source location, evaluated/lazy promises, missing, and dots",
    )?;
    sess.vm.debugger.step_probe = None;
    verify_invalid_promise_and_probe_guard_hooks(&mut sess)
}

/// Exercises single-expression closure yields (with and without `srcref`) and `on.exit` suppression.
///
/// # Arguments
/// * `cp_sess` - Session initialized with `counter`, `add_one`, `bare_fn`, and traced `with_cleanup`.
///
/// # Returns
/// `Ok(())` when all single-expression, `on.exit`-suppressed, and brace-block step yields pass.
///
/// # Errors
/// Propagates lowering, evaluation, or assertion failures.
fn verify_periodic_checkpoint_yield_modes(cp_sess: &mut RSession) -> RookResult<()> {
    let (call_stmts, call_pin, call_srs) = parse_and_lower_r_with_srcref(
        &mut cp_sess.vm,
        FileId::MIN,
        "run.R",
        "add_one(counter)\nbare_fn(counter)\nwith_cleanup(counter)\n{ a <- 10L; b <- 20L }\n1L + 2L\n",
    )?;
    cp_sess.vm.gc_pinned_rvals.push(call_pin);

    for (stmt_idx, min_ord, expect_some, rule) in [
        (0_usize, 0_u64, false, StepYieldRule::StepInto),
        (0, 1, false, StepYieldRule::StepInto),
        (0, 0, true, StepYieldRule::Continue),
        (1, 1, false, StepYieldRule::StepInto),
        (
            2,
            0,
            false,
            StepYieldRule::ReplayToOrdinal { target_ordinal: 2 },
        ),
        (
            3,
            0,
            false,
            StepYieldRule::ReplayToOrdinal { target_ordinal: 1 },
        ),
    ] {
        cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
            BTreeSet::new(),
            rule,
            min_ord,
            0,
            100,
        ));
        let res = cp_sess.eval_single_top_statement(
            call_stmts.get(stmt_idx).unwrap_or(&RVal::Null),
            call_srs.get(stmt_idx),
        )?;
        ensure(res.is_some() == expect_some, "step yield expectation")?;
    }

    let bare_call = rook_eval::lower_ast::parse_and_lower_r(FileId::MIN, "bare_fn(3L)")?;
    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::StepInto,
        1,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(bare_call.first().unwrap_or(&RVal::Null), None)?
            .is_none(),
        "paused inside bare_fn with no srcrefs anywhere",
    )?;

    cp_sess.vm.debugger.step_probe = None;
    let counter_val = cp_sess.eval_source(FileId::MIN, "counter")?.value;
    ensure(
        rook_eval::format::format_rval_for_print(&counter_val).trim() == "[1] 1",
        "on.exit and exit trace suppressed when step probe yields",
    )?;
    let vis_out = cp_sess
        .eval_single_top_statement(call_stmts.get(4).unwrap_or(&RVal::Null), call_srs.get(4))?;
    ensure(
        vis_out.is_some() && cp_sess.take_stdout().contains("[1] 3"),
        "visible top-level statement auto-printed",
    )
}

/// Verifies `VmPeriodicCheckpoint` capture/restore, loop fuel exhaustion, and top-statement errors.
///
/// # Returns
/// `Ok(())` when periodic restore, loop fuel probes, and `eval_single_top_statement` edge branches pass.
///
/// # Errors
/// Propagates lowering, evaluation, or assertion failures.
#[test]
fn periodic_checkpoint_restore_loop_fuel_and_top_stmt_errors_cover_all_branches() -> RookResult<()>
{
    let mut cp_sess = RSession::with_in_memory_io(Vec::new());
    let (cp_stmts, cp_pin, cp_srs) = parse_and_lower_r_with_srcref(
        &mut cp_sess.vm,
        FileId::MIN,
        "cp.R",
        "counter <- 1L\nadd_one <- function(v) v + 1L\nwith_cleanup <- function(v) {\n  on.exit(counter <<- 999L)\n  step_a <- v + 2L\n  step_a\n}\n",
    )?;
    cp_sess.vm.gc_pinned_rvals.push(cp_pin);
    for (st, sr) in cp_stmts.iter().zip(cp_srs.iter()) {
        ensure(
            cp_sess.eval_single_top_statement(st, Some(sr))?.is_some(),
            "definition statement completed",
        )?;
    }
    let _ = cp_sess.eval_source(FileId::MIN, "bare_fn <- function(z) z * 2L")?;
    let _ = cp_sess.eval_source(
        FileId::MIN,
        r#"trace("with_cleanup", exit = quote(counter <<- 888L), print = FALSE)"#,
    )?;

    let saved_cp = cp_sess.vm.capture_periodic_checkpoint();
    verify_periodic_checkpoint_yield_modes(&mut cp_sess)?;

    let _ = cp_sess.eval_source(FileId::MIN, "counter <- 500L; extra_var <- 42L")?;
    cp_sess.vm.restore_periodic_checkpoint(&saved_cp);
    ensure(
        cp_sess
            .eval_source(FileId::MIN, "exists('extra_var', inherits = FALSE)")?
            .value
            == RVal::scalar_bool(false),
        "restore_periodic_checkpoint rolled back extra_var",
    )?;

    for (snippet, fuel, expect_yield) in [
        ("i <- 0L; while (i < 3L) i <- i + 1L", 100_u64, false),
        ("while (TRUE) 1L", 3, true),
        ("i <- 0L; while (i < 2L) { i <- i + 1L }", 100, false),
        ("while (TRUE) { 1L }", 2, true),
        ("while (TRUE) { 1L }", 1, true),
        (
            "i <- 0L; repeat { i <- i + 1L; if (i >= 2L) break }",
            100,
            false,
        ),
        ("repeat 1L", 2, true),
        ("s <- 0L; for (k in 1:3) s <- s + k", 100, false),
        ("for (k in 1:10) k", 2, true),
        (" out <- ''; for (ch in c('a', 'b')) out <- ch", 100, false),
        ("for (ch in c('a', 'b', 'c', 'd')) ch", 2, true),
    ] {
        run_loop_fuel_probe_case(snippet, fuel, expect_yield)?;
    }

    let mut err_sess = RSession::with_in_memory_io(Vec::new());
    let boom_stmts = rook_eval::lower_ast::parse_and_lower_r(FileId::MIN, "stop('top_boom')")?;
    ensure(
        err_sess
            .eval_single_top_statement(boom_stmts.first().unwrap_or(&RVal::Null), None)
            .is_err(),
        "runtime error in eval_single_top_statement propagates",
    )?;
    let _ = err_sess.eval_source(
        FileId::MIN,
        r#"print.bad_vis_cls <- function(x, ...) stop("print_boom")"#,
    )?;
    let bad_vis_stmts = rook_eval::lower_ast::parse_and_lower_r(
        FileId::MIN,
        r#"structure(1L, class = "bad_vis_cls")"#,
    )?;
    ensure(
        err_sess
            .eval_single_top_statement(bad_vis_stmts.first().unwrap_or(&RVal::Null), None)
            .is_err(),
        "auto-print error in eval_single_top_statement propagates",
    )?;
    err_sess.set_debug_commands(vec!["Q".to_owned()]);
    let q_stmts = rook_eval::lower_ast::parse_and_lower_r(FileId::MIN, "browser()")?;
    ensure(
        err_sess
            .eval_single_top_statement(q_stmts.first().unwrap_or(&RVal::Null), None)?
            .is_some(),
        "browser Q without step_probe unwinds cleanly via unwrap_top_flow",
    )
}
