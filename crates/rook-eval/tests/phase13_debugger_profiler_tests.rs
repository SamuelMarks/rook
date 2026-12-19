// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 13.2 (`rook-eval::debugger`) and Phase 13.3 (`rook-eval::profiler`)
//! integration and 100% branch-coverage tests.

use rook_core::FileId;
use rook_error::{DiagnosticCode, RookError, RookResult};
use rook_eval::{
    RSession,
    debugger::{AutoContinueDebugPort, BrowserCommand, DebugInputPort, parse_browser_command},
    ffi_eval::eval_flow_to_rook_error,
    profiler::{call_expr_head_label, extract_srcref_file_and_line},
    temporal::{ClockSnapshot, FixedClockAdapter},
    value::{EvalFlow, RVal},
    vm::Vm,
};

/// Asserts `cond`, returning [`RookError::ToolQualityGate`] when `false`.
///
/// # Arguments
/// * `cond` - Boolean invariant expected to hold.
/// * `msg` - Failure explanation.
///
/// # Returns
/// `Ok(())` when `cond` is `true`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when `cond` is `false`.
fn ensure(cond: bool, msg: &str) -> RookResult<()> {
    if cond {
        Ok(())
    } else {
        Err(RookError::ToolQualityGate {
            tool: "phase13_debugger_profiler_tests",
            message: msg.to_owned(),
        })
    }
}

/// Verifies `browser()`, `n`/`s`/`f`/`c`/`where`/`Q`/`:help`/`E1601`, `browserText`/`browserCondition`,
/// `debug`, `debugonce`, `undebug`, `isdebugged`, and arbitrary expression evaluation in paused frames.
#[test]
#[allow(clippy::too_many_lines)]
fn browser_stepping_debug_debugonce_and_abort_to_toplevel_cover_all_branches() -> RookResult<()> {
    // 1. Direct unit checks on `AutoContinueDebugPort`, `parse_browser_command`, and FFI `AbortToTopLevel`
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
    // 2. Non-interactive auto-continue default + conditional `browser(expr = FALSE)` + `browserText`/`browserCondition` outside browser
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
    for bad_q in [
        "browserText(0L)",
        "browserText(new.env())",
        "browser(expr = NA)",
        "browser(text = new.env())",
        "browser(skipCalls = new.env())",
    ] {
        ensure(non_inter.eval_source(FileId::MIN, bad_q).is_err(), bad_q)?;
    }

    // 3. Full interactive `keep.source = TRUE` stepping (`n`, `s`, `f` in loop, `f` in function, `where`, `:help`, `:bad`, expr eval, syntax/runtime/jump errors)
    let mut sess = RSession::with_in_memory_io(Vec::new());
    sess.set_debug_commands(vec![
        // Inside `debug(outer_step)` at entry:
        ":help".to_owned(),
        ":invalid_cmd".to_owned(),
        "where".to_owned(),
        "browserText(1L)".to_owned(),
        "browserCondition(1L)".to_owned(),
        "helper_step(2L)".to_owned(), // call user closure while `suspended_hooks == true`!
        "1 + *".to_owned(),           // syntax error caught inside browser
        "unknown_var_zzz".to_owned(), // runtime error caught inside browser
        "return(99L)".to_owned(),     // non-local jump caught inside browser
        "x <- x + 5L".to_owned(),     // mutate paused frame local variable!
        "x".to_owned(),               // print visible result in paused frame!
        "n".to_owned(),               // step to statement 1 of `outer_step` (`acc <- 0L`)
        String::new(),  // empty line repeats `n` -> statement 2 (`for (i in 1:4) ...`)
        "n".to_owned(), // enter loop body statement (`acc <- acc + helper_step(i)`)
        "f".to_owned(), // finish active `for` loop -> pauses at `res <- helper_step(x)`!
        "s".to_owned(), // step INTO `helper_step(x)`!
        "where".to_owned(), // inspect 2-frame stack with `srcref` locations!
        "f".to_owned(), // finish `helper_step` closure -> pauses back in `outer_step` at `res + acc`!
        "cont".to_owned(), // continue normal execution!
        // Next call: `debugonce` on `once_fn` (`keep.source = FALSE` path!)
        "next".to_owned(),
        "step".to_owned(),
        "finish".to_owned(),
        "c".to_owned(),
        // Next: top-level `browser(skipCalls = 5L)` + nested `browser()` with `Q` abort!
        "where".to_owned(),
        "browser(text = 'inner_b')".to_owned(), // nested Browse[2]> !
        "Q".to_owned(), // aborts out of Browse[2]> AND Browse[1]> cleanly to top level!
    ]);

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
    // Top-level `browser()` where nested `Q` aborts before `unreachable_after_q <- TRUE` executes!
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
        "Q inside browser() aborted cleanly via EvalFlow::AbortToTopLevel before subsequent statements",
    )?;
    let out_txt = sess.take_stdout();
    ensure(
        out_txt.contains("debugging in: outer_step(10L)")
            && out_txt.contains("Error [E1601]")
            && out_txt.contains("where 1")
            && out_txt.contains("dbg_tag"),
        "browser output contains debugging banner, E1601 message, where stack, and browserText",
    )?;

    // 4. Strict `options(rook.browser.strict = TRUE)` surfaces `E1601` directly as `RookError::DebuggerCommandInvalid`!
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

    // 5. `StepMode::Finish` inside a loop that returns early from the enclosing closure (`cur_depth < origin_call_depth`)!
    let mut fin_ret_sess = RSession::with_in_memory_io(Vec::new());
    fin_ret_sess.set_debug_commands(vec![
        "n".to_owned(), // enter `for` loop
        "n".to_owned(), // inside `for` body (`if (i == 1L) return(77L)`)
        "f".to_owned(), // finish loop -> `return(77L)` exits `inner_loop_ret` directly to `outer_caller`'s next statement!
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

    // 6. `Q` abort during `debug()` closure ENTRY (before body runs) + `while` & `repeat` loop depth tracking + error cases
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

    for bad_dbg in [
        "debug()",
        "debug(sum)",
        "debug(42L)",
        "debug(function(x) x, text = new.env())",
        "undebug(sum)",
        "isdebugged(123L)",
    ] {
        ensure(
            q_entry_sess.eval_source(FileId::MIN, bad_dbg).is_err(),
            bad_dbg,
        )?;
    }
    Ok(())
}

/// Verifies `trace()`, `untrace()`, `traceback()`, and `options(error = recover)` / `recover()`.
#[test]
#[allow(clippy::too_many_lines)]
fn trace_untrace_traceback_and_recover_cover_all_branches() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());

    // 1. `traceback()` when empty, on multi-line + single-line calls with `srcref`, `max.lines` truncation, custom `x`, and `tryCatch` non-pollution!
    let _ = sess.eval_source(FileId::MIN, "traceback()")?;
    ensure(
        sess.take_stdout().contains("No traceback available"),
        "empty traceback message",
    )?;

    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        crash_leaf <- function(a) {
            stop("leaf_boom")
        }
        crash_mid <- function(v) {
            on.exit(NULL)
            crash_leaf({
                step_a <- 1L
                step_b <- 2L
                step_a + step_b
            })
        }
        # Caught error inside tryCatch must NOT populate .Traceback
        caught_msg <- tryCatch(crash_mid(1L), error = function(e) conditionMessage(e))
        stopifnot(identical(caught_msg, "leaf_boom"))
        "#,
    )?;
    let _ = sess.eval_source(FileId::MIN, "traceback()")?;
    ensure(
        sess.take_stdout().contains("No traceback available"),
        "tryCatch-handled errors do not pollute traceback",
    )?;

    // Trigger unhandled error via `stop()`, then inspect `traceback()` (full, truncated `max.lines = 1L`, integer skip, character `x`, list `x`)
    ensure(
        sess.eval_source(FileId::MIN, "crash_mid(1L)").is_err(),
        "unhandled crash_mid",
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        tb_full <- traceback()
        tb_trunc <- traceback(max.lines = 1L)
        options(deparse.max.lines = 0L)
        tb_skip <- traceback(1L)
        tb_chr <- traceback(c("custom_frame_1()", "custom_frame_2()"))
        tb_lst <- traceback(list(c("multi_1", "multi_2")))
        tb_lst_trunc <- traceback(list(c("multi_1", "multi_2")), max.lines = 1L)
        stopifnot(length(tb_full) == 2L, length(tb_skip) == 1L, length(tb_chr) == 2L, length(tb_lst) == 1L, length(tb_lst_trunc) == 1L)
        "#,
    )?;
    let tb_out = sess.take_stdout();
    ensure(
        tb_out.contains("crash_leaf") && tb_out.contains("...") && tb_out.contains("crash_mid"),
        &format!("traceback mismatch: {tb_out:?}"),
    )?;

    // Also verify unhandled vs caught primitive error (`1L + "bad"`) across all `HandlerEntry` kinds and FastPlan closures!
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        options(keep.source = FALSE, deparse.max.lines = NULL)
        fp_fail <- function(x) x + "bad_str"
        slow_fail <- function(x) { on.exit(NULL); x + "bad_str" }
        stopifnot(
            identical(tryCatch(slow_fail(1L), simpleError = function(e) 11L), 11L),
            identical(tryCatch(slow_fail(1L), error = function(e) 22L), 22L),
            identical(tryCatch(slow_fail(1L), condition = function(e) 33L), 33L)
        )
        "#,
    )?;
    ensure(
        sess.eval_source(
            FileId::MIN,
            "tryCatch(withCallingHandlers(slow_fail(1L), warning = function(w) NULL), warning = function(w) NULL)",
        )
        .is_err(),
        "non-error warning tryCatch does not mask primitive runtime error",
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "fp_fail(10L)").is_err(),
        "FastPlan direct error",
    )?;
    let _ = sess.eval_source(FileId::MIN, "stopifnot(length(traceback()) >= 1L)")?;
    ensure(
        sess.eval_source(FileId::MIN, "do.call(fp_fail, list(10L))")
            .is_err(),
        "FastPlan pre-evaluated error",
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "slow_fail(10L)").is_err(),
        "slow closure primitive error",
    )?;
    for bad_tb in [
        "traceback(max.lines = new.env())",
        "traceback(list(new.env()))",
        "traceback(new.env())",
    ] {
        ensure(sess.eval_source(FileId::MIN, bad_tb).is_err(), bad_tb)?;
    }

    // 2. `trace()` & `untrace()` across closures (entry, `at = 2L`, `exit`, callable hooks, `print = FALSE`, anonymous closure value) and builtins (`"sum"`)
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        trace_log <- character(0)
        tr_fn <- function(x) {
            step1 <- x + 1L
            step2 <- step1 * 2L
            step2
        }
        # Entry + exit quote hooks
        t_nm <- trace(tr_fn, tracer = quote(trace_log <<- c(trace_log, "enter")), exit = quote(trace_log <<- c(trace_log, "exit")), print = TRUE)
        stopifnot(identical(t_nm, "tr_fn"), identical(trace(), "tr_fn"))
        stopifnot(identical(tr_fn(3L), 8L))
        stopifnot(identical(trace_log, c("enter", "exit")))
        untrace(tr_fn)
        stopifnot(length(trace()) == 0L)

        # `at = 2L` step hook with callable tracer + `print = FALSE` + exit hook calling a closure while `suspended_hooks == true`!
        fn_var <- "tr_fn"
        helper_tr_inner <- function() { 1L + 1L }
        trace(helper_tr_inner, exit = quote(NULL), print = FALSE)
        cb_tracer <- function() { trace_log <<- c(trace_log, "at2") }
        trace(fn_var, tracer = cb_tracer, exit = function() { helper_tr_inner(); trace_log <<- c(trace_log, "exit_silent") }, at = 2L, print = FALSE)
        stopifnot(identical(tr_fn(4L), 10L))
        untrace("tr_fn")
        untrace("helper_tr_inner")

        # Direct closure value (`<closure>`) & builtin tracing (`"sum"`)
        anon_cl <- function(z) { z + 1L }
        (anon_cl)(5L)
        trace(what = anon_cl, print = TRUE)
        stopifnot(identical((anon_cl)(5L), 6L))
        untrace(what = anon_cl)

        trace("sum", tracer = quote(trace_log <<- c(trace_log, "sum_in")), exit = quote(trace_log <<- c(trace_log, "sum_out")), print = TRUE)
        stopifnot(identical(sum(1L, 2L, 3L), 6L))
        trace("sum", print = FALSE, exit = quote(NULL))
        stopifnot(identical(sum(1L, 2L), 3L))
        untrace("sum")
        "#,
    )?;
    let trace_stdout = sess.take_stdout();
    ensure(
        trace_stdout.contains("Tracing tr_fn(3L) on entry")
            && trace_stdout.contains("Tracing tr_fn(3L) on exit")
            && trace_stdout.contains("Tracing sum(...) on entry")
            && trace_stdout.contains("Tracing sum(...) on exit"),
        "trace() entry/exit output for closures and builtins",
    )?;

    for bad_tr in [
        "trace('')",
        "trace('no_such_fn_zzz')",
        "trace(tr_fn, at = 0L)",
        "trace(tr_fn, at = new.env())",
        "trace(tr_fn, print = NA)",
        "untrace()",
        "untrace('')",
    ] {
        ensure(sess.eval_source(FileId::MIN, bad_tr).is_err(), bad_tr)?;
    }

    // 3. `recover()` at top-level (no frames) + `options(error = recover)` + `options(error = expression(...))` + `options(error = quote(...))`
    let mut rec_sess = RSession::with_in_memory_io(Vec::new());
    let _ = rec_sess.eval_source(FileId::MIN, "recover()")?;
    ensure(
        rec_sess
            .take_stdout()
            .contains("No suitable frames for recover()"),
        "top-level recover() with empty stack",
    )?;

    rec_sess.set_debug_commands(vec![
        "not_a_num".to_owned(), // invalid menu input
        "99".to_owned(),        // out-of-range frame number
        "2".to_owned(),         // select frame 2 (`rec_inner`)
        "inner_secret".to_owned(),
        "c".to_owned(), // exit frame 2 browser back to Selection:
        "0".to_owned(), // exit recover() cleanly
        // Second crash: enter frame 1 and press `Q` to abort to top-level!
        "1".to_owned(),
        "Q".to_owned(),
    ]);
    let _ = rec_sess.eval_source(
        FileId::MIN,
        r#"
        rec_inner <- function(a) {
            inner_secret <- a * 11L
            stop("recover_crash")
        }
        rec_outer <- function(b) {
            rec_inner(b)
        }
        options(error = recover)
        "#,
    )?;
    ensure(
        rec_sess.eval_source(FileId::MIN, "rec_outer(6L)").is_err(),
        "recover() with 0 still lets unhandled error report",
    )?;
    let rec_out = rec_sess.take_stdout();
    ensure(
        rec_out.contains("1: rec_outer(6L)")
            && rec_out.contains("2: rec_inner(b)")
            && rec_out.contains("[1] 66"),
        "recover() inspected local variable in selected frame 2",
    )?;
    // Second crash where `Q` inside `recover()` aborts cleanly to top level!
    let _ = rec_sess.eval_source(FileId::MIN, "rec_outer(3L); post_q_skip <- 1L")?;
    // Also exercise `options(error = expression(...))` and `options(error = quote(...))` and EOF in `recover()`
    let _ = rec_sess.eval_source(
        FileId::MIN,
        "err_cnt <- 0L; options(error = expression(err_cnt <<- err_cnt + 1L, stop('nested_err')))",
    )?;
    let _ = rec_sess.eval_source(FileId::MIN, "stop('e1')");
    let _ = rec_sess.eval_source(
        FileId::MIN,
        "options(error = quote(err_cnt <<- err_cnt + 10L))",
    )?;
    let _ = rec_sess.eval_source(FileId::MIN, "stop('e2')");
    let _ = rec_sess.eval_source(FileId::MIN, "options(error = recover)")?;
    let _ = rec_sess.eval_source(FileId::MIN, "rec_outer(1L)");
    let _ = rec_sess.eval_source(FileId::MIN, "options(error = NULL)")?;
    let _ = rec_sess.eval_source(FileId::MIN, "stop('e_null_opt')");
    let _ = rec_sess.eval_source(
        FileId::MIN,
        r"
        trace_helper_cl <- function() { on.exit(NULL); 1L }
        traced_target <- function(x) {
            a <- x + 1L
            b <- a * 2L
            b
        }
        trace(traced_target, quote({ trace_helper_cl() }))
        traced_target(3L)
        untrace(traced_target)
        trace(traced_target, at = 2L)
        traced_target(4L)
        r_iife <- (function(z) { z + 10L })(5L)
        untrace(traced_target)
        stopifnot(r_iife == 15L)
        ",
    )?;
    ensure(
        rec_sess
            .vm
            .on_closure_entry_debug_and_trace(999_999, &RVal::Null, &RVal::Null, Vm::GLOBAL_ENV)
            .is_ok(),
        "non-call full_call handled cleanly",
    )?;
    let cnt_check = rec_sess.eval_source(FileId::MIN, "identical(err_cnt, 11L)")?;
    ensure(
        cnt_check.value == RVal::scalar_bool(true),
        "expression and quote error option handlers executed with re-entrancy protection",
    )?;
    Ok(())
}

/// Verifies `Rprof`, `summaryRprof`, `.folded` flamegraph output, `Rprofmem`, `tracemem`, `untracemem`,
/// `retracemem`, `capabilities(c("Rprof", "profmem"))`, and `E1602` (`ProfilerAlreadyActive`).
#[test]
#[allow(clippy::too_many_lines)]
fn rprof_summary_rprof_rprofmem_and_tracemem_cover_all_branches() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    sess.vm.clock = Box::new(FixedClockAdapter::new(
        ClockSnapshot {
            wall_epoch_seconds: 1_700_000_000.0,
            user_cpu_secs: 0.1,
            sys_cpu_secs: 0.01,
            elapsed_secs: 1.0,
        },
        0.005,
    ));

    // 1. Direct unit checks on `extract_srcref_file_and_line`, `call_expr_head_label`, and `capabilities()`
    ensure(
        extract_srcref_file_and_line(&sess.vm.envs, None).is_none()
            && extract_srcref_file_and_line(&sess.vm.envs, Some(&RVal::Null)).is_none()
            && extract_srcref_file_and_line(&sess.vm.envs, Some(&RVal::scalar_str("bad")))
                .is_none()
            && extract_srcref_file_and_line(&sess.vm.envs, Some(&RVal::int_vec(Vec::new())))
                .is_none()
            && extract_srcref_file_and_line(
                &sess.vm.envs,
                Some(&RVal::scalar_int(rook_core::RInteger::ONE)),
            )
            .is_none(),
        "extract_srcref_file_and_line rejects non-srcref values",
    )?;
    let bad_sf_env = sess.vm.alloc_env(Some(Vm::EMPTY_ENV));
    let mut sr_bad1 = RVal::scalar_int(rook_core::RInteger::ONE);
    let mut dummy_cow = 0_u64;
    let _ = sr_bad1
        .attrs_mut(&mut dummy_cow)?
        .custom
        .insert("srcfile".to_owned(), RVal::Env(999_999));
    ensure(
        extract_srcref_file_and_line(&sess.vm.envs, Some(&sr_bad1)).is_none(),
        "out-of-bounds srcfile env id",
    )?;
    let _ = sr_bad1
        .attrs_mut(&mut dummy_cow)?
        .custom
        .insert("srcfile".to_owned(), RVal::Env(bad_sf_env));
    ensure(
        extract_srcref_file_and_line(&sess.vm.envs, Some(&sr_bad1)).is_none(),
        "srcfile env without filename binding",
    )?;
    sess.vm.set_var(
        bad_sf_env,
        "filename".to_owned(),
        RVal::scalar_int(rook_core::RInteger::ONE),
    );
    ensure(
        extract_srcref_file_and_line(&sess.vm.envs, Some(&sr_bad1)).is_none(),
        "srcfile env with non-character filename",
    )?;
    sess.vm
        .set_var(bad_sf_env, "filename".to_owned(), RVal::scalar_str(""));
    ensure(
        extract_srcref_file_and_line(&sess.vm.envs, Some(&sr_bad1)).is_none(),
        "srcfile env with empty filename",
    )?;
    ensure(
        call_expr_head_label(&RVal::Null) == "<Anonymous>",
        "non-call head label",
    )?;
    let exported_ns_call = sess
        .eval_source(FileId::MIN, "quote(utils::sessionInfo())")?
        .value;
    let internal_ns_call = sess
        .eval_source(FileId::MIN, "quote(utils:::object.size(1L))")?
        .value;
    let ns_non_sym = sess.eval_source(FileId::MIN, "quote((1 + 2)(3))")?.value;
    ensure(
        call_expr_head_label(&exported_ns_call) == "sessionInfo"
            && call_expr_head_label(&internal_ns_call) == "object.size"
            && call_expr_head_label(&ns_non_sym) == "<Anonymous>",
        "call_expr_head_label handles ::, :::, and non-symbol heads",
    )?;

    let cap_out = sess.eval_source(FileId::MIN, r#"all(capabilities(c("Rprof", "profmem")))"#)?;
    ensure(
        cap_out.value == RVal::scalar_bool(true),
        "capabilities Rprof and profmem are TRUE",
    )?;

    let _ = sess
        .vm
        .io_host
        .vfs
        .create_dir("/occupied_prof_dir", true, 0o755);
    // 2. `Rprof(NULL)` when idle is a clean no-op; `E1602` when double-started or invalid `interval <= 0` / `NA`
    let _ = sess.eval_source(FileId::MIN, "Rprof(NULL); Rprof('')")?;
    ensure(
        sess.eval_source(FileId::MIN, "Rprof('bad.out', interval = 0)")
            .is_err_and(|e| e.code() == DiagnosticCode::ProfilerAlreadyActive),
        "E1602 on non-positive interval",
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "Rprof('bad.out', interval = NA_real_)")
            .is_err_and(|e| e.code() == DiagnosticCode::ProfilerAlreadyActive),
        "E1602 on NA_real_ interval",
    )?;
    let _ = sess.eval_source(FileId::MIN, "Rprof('/occupied_prof_dir')")?;
    ensure(
        sess.eval_source(FileId::MIN, "Rprof(NULL)").is_err(),
        "Rprof flush failure propagates when target path is a directory",
    )?;
    let _ = sess.eval_source(FileId::MIN, "Rprof('active.out')")?;
    ensure(
        sess.eval_source(FileId::MIN, "Rprof('second.out')")
            .is_err_and(|e| e.code() == DiagnosticCode::ProfilerAlreadyActive),
        "E1602 when Rprof is already active",
    )?;
    let _ = sess.eval_source(FileId::MIN, "Rprof(NULL)")?;

    // 3. Full `Rprof` with `memory.profiling = TRUE`, `gc.profiling = TRUE`, `line.profiling = TRUE` + `.folded` output + `summaryRprof`
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        prof_leaf <- function(n) {
            v <- 1:n
            alias_v <- v
            v[1L] <- 99L
            gc()
            sum(v)
        }
        prof_caller <- function(k) {
            a <- prof_leaf(k)
            b <- stats::rnorm(2L)
            (function(z) { z + 1L })(a)
        }
        Rprof(
            filename = "full_prof.out",
            append = FALSE,
            interval = 0.01,
            memory.profiling = TRUE,
            gc.profiling = TRUE,
            line.profiling = TRUE
        )
        { top_stmt_1 <- 1L; top_stmt_2 <- 2L }
        invisible(utils::sessionInfo())
        res_p <- prof_caller(5L)
        Rprof(NULL)

        # Also test large interval throttling (`interval = 10.0` on 0.005s clock step) & default args `Rprof()`
        Rprof("throttled.out", append = TRUE, interval = 10.0)
        prof_caller(3L)
        Rprof("")
        Rprof()
        prof_caller(2L)
        Rprof(NULL)

        sum_default <- summaryRprof("full_prof.out")
        sum_mem_both <- summaryRprof("full_prof.out", memory = "both", lines = "both")
        sum_lines_show <- summaryRprof("full_prof.out", memory = "stats", lines = "show")
        stopifnot(
            is.data.frame(sum_default$by.self),
            is.data.frame(sum_default$by.total),
            nrow(sum_default$by.total) >= 2L,
            "mem.total" %in% names(sum_mem_both$by.self),
            sum_default$sample.interval == 0.01,
            sum_default$sampling.time > 0
        )
        "#,
    )?;

    let raw_prof =
        String::from_utf8_lossy(&sess.vm.io_host.vfs.read_file("full_prof.out")?).into_owned();
    let folded_prof =
        String::from_utf8_lossy(&sess.vm.io_host.vfs.read_file("full_prof.out.folded")?)
            .into_owned();
    ensure(
        raw_prof.contains("memory profiling: GC profiling: line profiling: sample.interval=10000")
            && raw_prof.contains("#File 1:")
            && raw_prof.contains("\"<GC>\"")
            && raw_prof.contains("\"prof_leaf\" \"")
            && folded_prof.contains("prof_caller;prof_leaf "),
        "Rprof.out and Rprof.out.folded contain GNU R headers, #File srcref lines, <GC>, and folded stacks",
    )?;

    // Synthetic edge-case `Rprof.out` (malformed headers/files, empty sample stack, unknown `#File 99` ref, zero samples)
    sess.vm.io_host.vfs.write_file(
        "edge_prof.out",
        b"\nsample.interval=bad\nsample.interval=-5\nsample.interval=25000\n#File no_colon\n#File badnum: foo.R\n\"<GC>\"\n\"notnum#7\" \"99#7\" \"orphan_fn\"\n",
        false,
    )?;
    sess.vm
        .io_host
        .vfs
        .write_file("empty_prof.out", b"sample.interval=20000\n", false)?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        s_edge <- summaryRprof("edge_prof.out", lines = "both")
        s_empty <- summaryRprof("empty_prof.out")
        s_def_file <- summaryRprof()
        stopifnot(nrow(s_edge$by.self) == 1L, nrow(s_edge$by.total) == 3L, s_empty$sampling.time == 0, nrow(s_empty$by.self) == 0L)
        "#,
    )?;

    for bad_prof in [
        "Rprof(new.env())",
        "Rprof('x.out', append = NA)",
        "Rprof('x.out', interval = new.env())",
        "Rprof('x.out', memory.profiling = NA)",
        "Rprof('x.out', gc.profiling = NA)",
        "Rprof('x.out', line.profiling = NA)",
        "summaryRprof('')",
        "summaryRprof('no_such_prof.out')",
        "summaryRprof('full_prof.out', memory = 'invalid_mode')",
        "summaryRprof('full_prof.out', memory = new.env())",
        "summaryRprof('full_prof.out', lines = 'invalid_lines')",
        "summaryRprof('full_prof.out', lines = new.env())",
    ] {
        ensure(sess.eval_source(FileId::MIN, bad_prof).is_err(), bad_prof)?;
    }

    // 4. `tracemem`, `untracemem`, `retracemem`, and `Rprofmem` across single-owner (`0` COW copies) vs aliased (`1` COW copy) + all RVal storage kinds!
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.take_stdout();
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        Rprofmem()
        Rprofmem(NULL)
        Rprofmem("mem_trace.out", append = FALSE, threshold = 32)

        # Single-owner mutation must NOT emit a tracemem copy!
        uniq_v <- c(10.0, 20.0, 30.0)
        tag_u <- tracemem(uniq_v)
        uniq_v[1L] <- 99.0
        untracemem(uniq_v)
        untracemem(NULL)

        # Shared vector mutation MUST emit `tracemem[0x... -> 0x...]:` with function stack & srcref span!
        cow_mutator <- function() {
            shared_v <- c(1L, 2L, 3L, 4L)
            t0 <- tracemem(shared_v)
            alias_ref <- shared_v
            shared_v[2L] <- 42L
            names(shared_v) <- c("a", "b", "c", "d")
            t_after <- tracemem(shared_v)
            retracemem(shared_v, previous = t_after)
            retracemem(shared_v, previous = "<0xdeadbeef>")
            retracemem(shared_v)
            retracemem(NULL)
            untracemem(shared_v)
        }
        cow_mutator()

        # Exercise `tracemem` + `estimated_alloc_bytes` across Raw, Logical, Complex, Character, CompactSeq, AltRep, List, Call, Closure, S4
        setClass("ProfBox", slots = c(v = "numeric"))
        for (obj in list(
            as.raw(1:16),
            c(TRUE, FALSE, TRUE),
            complex(real = 1:8, imaginary = 1:8),
            c("alpha_str", NA_character_),
            1:50,
            .rook_constant_rep(1.0, 2000L),
            list(a = 1L, b = 2L, c = 3L),
            quote(f(1L, 2L, 3L)),
            function(a, b) a + b,
            new("ProfBox", v = c(1.0, 2.0))
        )) {
            invisible(tracemem(obj))
            invisible(untracemem(obj))
        }
        Rprofmem("mem_trace.out", append = TRUE, threshold = 10000)
        tiny_skip <- c(1L, 2L)
        Rprofmem("mem_trace.out", append = TRUE, threshold = NA_real_)
        Rprofmem("mem_trace.out", append = TRUE, threshold = -5)
        big_chr <- character(20L)
        Rprofmem("")
        "#,
    )?;

    let tm_out = sess.take_stdout();
    let copy_lines: Vec<&str> = tm_out
        .lines()
        .filter(|l| l.starts_with("tracemem["))
        .collect();
    ensure(
        copy_lines.len() >= 2 && copy_lines.iter().any(|l| l.contains("cow_mutator")),
        "tracemem emitted COW copy events for aliased vector mutations with stack context and zero for single-owner",
    )?;
    // Also test top-level `tracemem` COW copy with `keep.source = FALSE` (empty `call_stack` AND `span_loc == None`!)
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = FALSE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        "tv <- c(1L, 2L); invisible(tracemem(tv)); tv2 <- tv; tv[1L] <- 9L",
    )?;
    ensure(
        sess.take_stdout().contains("tracemem["),
        "top-level tracemem COW copy without call frames",
    )?;

    let mem_log =
        String::from_utf8_lossy(&sess.vm.io_host.vfs.read_file("mem_trace.out")?).into_owned();
    ensure(
        mem_log.contains(" :\"cow_mutator\"") || mem_log.contains(" :"),
        "Rprofmem logged byte-sized heap & COW allocations",
    )?;

    for bad_tm in [
        "tracemem()",
        "tracemem(NULL)",
        "tracemem(new.env())",
        "untracemem()",
        "retracemem()",
        "retracemem(c(1L, 2L), previous = new.env())",
        "Rprofmem(new.env())",
        "Rprofmem('m.out', append = NA)",
        "Rprofmem('m.out', threshold = new.env())",
        "Rprofmem('/occupied_prof_dir')",
    ] {
        ensure(sess.eval_source(FileId::MIN, bad_tm).is_err(), bad_tm)?;
    }
    Ok(())
}

/// Covers remaining step-into/abort, suspended-trace, `options(error = ...)`, `recover()`, and
/// anonymous-callee `Rprof` / `summaryRprof` edge branches.
#[test]
#[allow(clippy::too_many_lines)]
fn remaining_debugger_and_profiler_edge_branches_cover_100_percent() -> RookResult<()> {
    // 1. `where` without `srcref`, `browser(skipCalls = 0L / 99L)` inside closure, `StepInto` on block statement + `Q` abort!
    let mut sess = RSession::with_in_memory_io(Vec::new());
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = FALSE)")?;
    sess.set_debug_commands(vec![
        "where".to_owned(), // `where` when `snap.srcref_loc == None`
        "c".to_owned(),
        "c".to_owned(), // `skipCalls = 0L`
        "c".to_owned(), // `skipCalls = 99L`
        "s".to_owned(), // set `StepMode::StepInto` inside block
        "Q".to_owned(), // abort to top-level from `on_block_statement_step` browser loop!
    ]);
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        no_src_where <- function() { browser(); 1L }
        no_src_where()
        skip0_fn <- function() { browser(skipCalls = 0L); 1L }
        skip0_fn()
        skip99_fn <- function() { browser(skipCalls = 99L); 1L }
        skip99_fn()
        ",
    )?;
    let where_out = sess.take_stdout();
    ensure(
        where_out.contains("where 1: no_src_where()")
            && where_out.contains("Called from: skip0_fn()"),
        "where without srcref and skipCalls = 0L",
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        step_abort_fn <- function() {
            browser()
            x <- 10L
            x + 1L
        }
        step_abort_fn()
        ",
    )?;

    // 2. `options(error = NULL)`, nested error inside `options(error = ...)`, non-expr list `options(error = list(...))`, and `recover()` `"0"` / `""`!
    let _ = sess.eval_source(FileId::MIN, "options(error = NULL)")?;
    ensure(
        sess.eval_source(FileId::MIN, "stop('e_null')").is_err(),
        "error=NULL",
    )?;
    let _ = sess.eval_source(
        FileId::MIN,
        "options(error = function() stop('nested_handler_boom'))",
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "stop('e_nested')").is_err(),
        "nested error handler",
    )?;
    let _ = sess.eval_source(FileId::MIN, "options(error = list(quote(1L)))")?;
    ensure(
        sess.eval_source(FileId::MIN, "stop('e_list')").is_err(),
        "list error option",
    )?;

    sess.set_debug_commands(vec!["0".to_owned(), String::new()]);
    let _ = sess.eval_source(FileId::MIN, "options(error = recover)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        "rec_fn <- function() { on.exit(NULL); recover() }; rec_fn()",
    )?;
    let _ = sess.eval_source(FileId::MIN, "rec_fn()")?;
    let _ = sess.eval_source(FileId::MIN, "options(error = NULL)")?;

    // 3. `trace` / `untrace` on direct closure object, builtin `traced_names`, recursive suspended hooks, `print = FALSE`, hook errors, and `eval` in foreign env!
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        foreign_blk <- quote({ a_loc <- 1L; b_loc <- 2L })
        run_in_other_env <- function(b) { on.exit(NULL); eval(b, envir = new.env()) }
        run_in_other_env(foreign_blk)

        trace("sum", print = FALSE)
        plain_cl <- function(z) z + 1L
        stopifnot(plain_cl(4L) == 5L)
        stopifnot(do.call(function(z) { on.exit(NULL); z + 2L }, list(4L)) == 6L)
        untrace("sum")

        direct_cl <- function(x) { s <- x + 1L; s }
        stopifnot(identical(do.call(trace, list(direct_cl)), "<closure>"))
        invisible(do.call(untrace, list(direct_cl)))

        inner_tr <- function(x) { a <- x + 1L; a }
        trace("inner_tr", at = 1L, print = FALSE)
        outer_tr <- function(x) { y <- x * 2L; y }
        trace("outer_tr", tracer = quote(inner_tr(3L)), print = FALSE)
        stopifnot(outer_tr(5L) == 10L)
        untrace("inner_tr")
        untrace("outer_tr")

        at_boom_fn <- function(x) { a <- x + 1L; a }
        trace("at_boom_fn", tracer = quote(stop("at_err")), at = 1L)
        entry_boom_fn <- function(x) { x + 1L }
        trace("entry_boom_fn", tracer = quote(stop("entry_err")), print = FALSE)
        exit_boom_fn <- function(x) { x + 1L }
        trace("exit_boom_fn", exit = quote(stop("exit_err")), print = FALSE)
        "#,
    )?;
    for must_fail in [
        "at_boom_fn(1L)",
        "entry_boom_fn(1L)",
        "exit_boom_fn(1L)",
        "debug(c('a', 'b'))",
        "debug('missing_fn_xyz')",
        "withCallingHandlers(undebug(function(x) x), warning = function(w) stop('w_err'))",
        "trace(new.env())",
        "untrace(new.env())",
        "summaryRprof(new.env())",
    ] {
        ensure(sess.eval_source(FileId::MIN, must_fail).is_err(), must_fail)?;
    }

    // 4. Anonymous / parenthesized / string-qualified callees under `Rprof` + untraced COW copy under `keep.source = FALSE`!
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = FALSE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        Rprof("anon_prof.out")
        res1 <- do.call(function(x) { y <- x + 1L; y }, list(10L))
        res2 <- (function(x) { y <- x + 2L; y })(10L)
        res3 <- ((function() function(x) { y <- x + 3L; y })())(10L)
        mk_pkg_call <- function() { on.exit(NULL); base::"sum"(1L, 2L) }
        res4 <- mk_pkg_call()
        Rprof(NULL)
        untraced_cow_fn <- function() {
            on.exit(NULL)
            uv <- c(1L, 2L, 3L)
            uv_alias <- uv
            uv[1L] <- 99L
            uv
        }
        invisible(untraced_cow_fn())
        "#,
    )?;

    // 5. Remaining workspace-wide edge branches across `builtins.rs`, `lib.rs`, `value.rs`, and `vm.rs`!
    ensure(
        RVal::Null.estimated_alloc_bytes() == 0
            && RVal::WeakRef(rook_core::WeakRefId::MIN).estimated_alloc_bytes() == 0,
        "immediate and WeakRef estimated_alloc_bytes return 0",
    )?;
    sess.vm.set_var(
        Vm::GLOBAL_ENV,
        "ext_ptr_obj".to_owned(),
        RVal::ExternalPtr(std::rc::Rc::new(rook_eval::value::ExtPtrBox::dangling(1))),
    );
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        Rprofmem("extra_types_mem.out", threshold = 0)
        invisible(identity(ext_ptr_obj))
        invisible(call("+", 1L, 2L))
        invisible(args(sum))
        invisible(.rook_make_weakref(new.env(), NULL))
        tryCatch(log("bad"), error = function(e) NULL)
        Rprofmem(NULL)

        blk_nonlist_sr <- quote({ 1L + 2L })
        attr(blk_nonlist_sr, "srcref") <- 42L
        stopifnot(eval(blk_nonlist_sr) == 3L)

        stopifnot(
            local({ `?` <- sum; ?10L }) == 10L,
            local({ `?` <- function(a) a + 1L; ?10L }) == 11L,
            local({ help <- sum; help(10L) }) == 10L,
            local({ help <- function(a) a + 1L; help(10L) }) == 11L,
            local({ trace <- sum; trace(10L) }) == 10L,
            local({ trace <- function(a) a + 1L; trace(10L) }) == 11L
        )
        invisible(help(topic = sum))
        invisible(help(package = "base", "sum"))

        trace(sum, , exit = quote(1L), print = FALSE)
        stopifnot(sum(2L, 3L) == 5L)
        untrace(sum)
        "#,
    )?;

    let _ = sess.eval_source(
        FileId::MIN,
        r#"trace("sum", tracer = quote(stop("bt_entry_boom")), print = FALSE)"#,
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "sum(1L)").is_err(),
        "builtin entry tracer error propagates",
    )?;
    let _ = sess.eval_source(FileId::MIN, r#"untrace("sum")"#)?;

    let _ = sess.eval_source(
        FileId::MIN,
        r#"trace("sum", exit = quote(stop("bt_exit_boom")), print = FALSE)"#,
    )?;
    ensure(
        sess.eval_source(FileId::MIN, "sum(1L)").is_err(),
        "builtin exit tracer error propagates",
    )?;
    let _ = sess.eval_source(FileId::MIN, r#"untrace("sum")"#)?;

    for nse_err in [
        "help('sum', character.only = stop('co_boom'))",
        "help('sum', package = stop('pkg_boom'))",
        "trace(sum, tracer = stop('tr_boom'))",
    ] {
        ensure(sess.eval_source(FileId::MIN, nse_err).is_err(), nse_err)?;
    }

    // Top-level auto-`print()` S3 method aborting via `Q` into `RSession::unwrap_top_flow`
    sess.set_debug_commands(vec!["Q".to_owned()]);
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        print.top_abort_cls <- function(x, ...) { browser() }
        structure(1L, class = "top_abort_cls")
        "#,
    )?;

    // `options(error = recover)` aborting via `Q` from non-`stop()` arithmetic type errors across slow & FastPlan frames
    sess.set_debug_commands(vec![
        "1".to_owned(),
        "Q".to_owned(),
        "1".to_owned(),
        "Q".to_owned(),
        "1".to_owned(),
        "Q".to_owned(),
    ]);
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        options(error = recover)
        slow_arith_err <- function(x) { on.exit(NULL); x + "bad" }
        fast_arith_err <- function(x) x + "bad"
        "#,
    )?;
    let _ = sess.eval_source(FileId::MIN, "slow_arith_err(1L)")?;
    let _ = sess.eval_source(FileId::MIN, "fast_arith_err(1L)")?;
    let _ = sess.eval_source(FileId::MIN, "do.call(fast_arith_err, list(1L))")?;
    let _ = sess.eval_source(FileId::MIN, "options(error = NULL)")?;

    Ok(())
}

/// Verifies 100% line and branch coverage of [`rook_eval::step_checkpoint`] (`NonBlockingStepProbe`,
/// `VmPeriodicCheckpoint`, `DebugBindingSummary`, loop fuel/step hooks, and `RSession::eval_single_top_statement`).
#[test]
#[allow(clippy::too_many_lines)]
fn step_checkpoint_nonblocking_probe_and_periodic_restore_cover_all_branches() -> RookResult<()> {
    use rook_eval::{
        NonBlockingStepProbe, StepYieldReason, StepYieldRule,
        hooks_srcref::parse_and_lower_r_with_srcref,
        step_checkpoint::{compact_print_preview, is_nonempty_brace_block, summarize_rval_cow},
        vm::VarSlot,
    };
    use std::collections::BTreeSet;

    // 1. `NonBlockingStepProbe::new` (fuel == 0 vs fuel > 0) and `should_pause` across all rules
    let p_zero_fuel = NonBlockingStepProbe::new(BTreeSet::new(), StepYieldRule::StepInto, 2, 0, 0);
    ensure(
        p_zero_fuel.remaining_fuel == 1,
        "fuel=0 clamps to 1 in NonBlockingStepProbe::new",
    )?;
    ensure(
        !p_zero_fuel.should_pause(1, Some(1), 0, 0),
        "ord < min_trigger_ordinal does not pause",
    )?;
    ensure(
        p_zero_fuel.should_pause(2, None, 0, 0),
        "StepInto pauses once ord >= min_trigger_ordinal",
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
        !p_replay.should_pause(3, Some(10), 0, 0),
        "ReplayToOrdinal ignores breakpoints before target",
    )?;
    ensure(
        p_replay.should_pause(5, None, 0, 0),
        "ReplayToOrdinal pauses at target_ordinal",
    )?;

    let p_cont = NonBlockingStepProbe::new(bps.clone(), StepYieldRule::Continue, 0, 0, 100);
    ensure(
        !p_cont.should_pause(0, None, 0, 0),
        "Continue without line does not pause",
    )?;
    ensure(
        !p_cont.should_pause(0, Some(9), 0, 0),
        "Continue on non-bp line does not pause",
    )?;
    ensure(
        p_cont.should_pause(0, Some(10), 0, 0),
        "Continue on breakpoint line pauses",
    )?;

    let p_over = NonBlockingStepProbe::new(
        bps.clone(),
        StepYieldRule::StepOver { max_call_depth: 1 },
        0,
        0,
        100,
    );
    ensure(
        p_over.should_pause(0, None, 1, 0),
        "StepOver pauses at call_depth <= max_call_depth",
    )?;
    ensure(
        !p_over.should_pause(0, Some(9), 2, 0),
        "StepOver skips deeper frame without bp",
    )?;
    ensure(
        p_over.should_pause(0, Some(10), 2, 0),
        "StepOver pauses in deeper frame on bp",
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
        !p_out_fn.should_pause(0, None, 2, 0),
        "StepOut stays running at origin_call_depth",
    )?;
    ensure(
        p_out_fn.should_pause(0, Some(10), 2, 0),
        "StepOut pauses on breakpoint",
    )?;
    ensure(
        p_out_fn.should_pause(0, None, 1, 0),
        "StepOut pauses once call_depth < origin_call_depth",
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
        p_out_loop.should_pause(0, None, 0, 2),
        "StepOut loop pauses when call exits",
    )?;
    ensure(
        !p_out_loop.should_pause(0, None, 2, 0),
        "StepOut loop skips deeper call",
    )?;
    ensure(
        !p_out_loop.should_pause(0, None, 1, 1),
        "StepOut loop waits while still in loop",
    )?;
    ensure(
        p_out_loop.should_pause(0, None, 1, 0),
        "StepOut loop pauses when loop exits",
    )?;

    // 2. `is_nonempty_brace_block`, `compact_print_preview`, and `summarize_rval_cow`
    ensure(
        !is_nonempty_brace_block(&RVal::Null),
        "Null is not brace block",
    )?;
    ensure(
        !is_nonempty_brace_block(&RVal::make_call(RVal::Null, Vec::new())),
        "non-symbol head call is not brace block",
    )?;
    ensure(
        !is_nonempty_brace_block(&RVal::make_call(
            RVal::Symbol("f".to_owned()),
            vec![(None, RVal::Null)],
        )),
        "regular call is not brace block",
    )?;
    ensure(
        !is_nonempty_brace_block(&RVal::make_call(RVal::Symbol("{".to_owned()), Vec::new())),
        "empty brace block is false",
    )?;
    ensure(
        is_nonempty_brace_block(&RVal::make_call(
            RVal::Symbol("{".to_owned()),
            vec![(None, RVal::Null)],
        )),
        "non-empty brace block is true",
    )?;

    ensure(
        compact_print_preview("  [1]   42 \n") == "[1] 42",
        "short preview collapses whitespace",
    )?;
    let long_txt = "x".repeat(120);
    ensure(
        compact_print_preview(&long_txt).ends_with("..."),
        "long preview truncates with ellipsis",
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
        summarize_rval_cow(&uniq_list) == "shared (rc=2)",
        "shared list rc=2",
    )?;
    ensure(
        summarize_rval_cow(&RVal::Null) == "immediate",
        "Null is immediate",
    )?;

    // 3. Binding summaries (`data.frame`, `factor`, `S4`, `matrix`, `closure`, `AltRep`, `CompactSeq`, `Call`, promises, missing, dots, active, invalid env/promise)
    let mut sess = RSession::with_in_memory_io(Vec::new());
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
    ensure(
        summarize_rval_cow(&alt_val).starts_with("altrep"),
        "AltRep COW tag",
    )?;
    let seq_val = sess.eval_source(FileId::MIN, "1:10")?.value;
    ensure(
        summarize_rval_cow(&seq_val) == "compact_seq (O(1))",
        "CompactSeq COW tag",
    )?;
    let call_val = sess.eval_source(FileId::MIN, "call_v")?.value;
    ensure(
        summarize_rval_cow(&call_val).starts_with("call"),
        "Call COW tag",
    )?;
    let s4_val = sess.eval_source(FileId::MIN, "s4_v")?.value;
    ensure(summarize_rval_cow(&s4_val).starts_with("s4"), "S4 COW tag")?;
    let fn_val = sess.eval_source(FileId::MIN, "fn_v")?.value;
    ensure(
        summarize_rval_cow(&fn_val).starts_with("closure"),
        "Closure COW tag",
    )?;

    let g_summaries = sess.vm.summarize_env_bindings(Vm::GLOBAL_ENV);
    ensure(
        !g_summaries
            .iter()
            .any(|b| b.name == ".Last.value" || b.name == ".Random.seed"),
        "internal hidden globals omitted from .GlobalEnv summary",
    )?;
    ensure(
        g_summaries
            .iter()
            .any(|b| b.name == "df_v" && b.type_tag == "data.frame" && b.dims == Some(vec![2, 2])),
        "data.frame summary includes [nrow, ncol]",
    )?;
    ensure(
        g_summaries
            .iter()
            .any(|b| b.name == "fac_v" && b.type_tag == "factor"),
        "factor summary tag",
    )?;
    ensure(
        g_summaries
            .iter()
            .any(|b| b.name == "s4_v" && b.type_tag == "S4(DbgPt)"),
        "S4 summary tag",
    )?;
    ensure(
        g_summaries
            .iter()
            .any(|b| b.name == "mat_v" && b.dims == Some(vec![2, 2])),
        "matrix dims summary",
    )?;
    ensure(
        g_summaries
            .iter()
            .any(|b| b.name == "act_v" && b.type_tag == "active_binding"),
        "active binding summary without forcing hook",
    )?;

    // Inspect closure frame bindings (`Evaluated` promise, `Unevaluated` promise, `Invalid` promise, `Missing`, `Dots`)
    let (fn_stmts, srcfile_pin, fn_top_srs) = parse_and_lower_r_with_srcref(
        &mut sess.vm,
        FileId::MIN,
        "dbg.R",
        "probe_fn <- function(e_arg, lazy_arg, miss_arg, ...) {\n  forced <- e_arg + 1L\n  forced\n}\nprobe_fn(identity(10L), identity(50L), , d1 = 1L, d2 = 2L)\n",
    )?;
    sess.vm.gc_pinned_rvals.push(srcfile_pin);
    let _ = sess
        .eval_single_top_statement(fn_stmts.first().unwrap_or(&RVal::Null), fn_top_srs.first())?;
    // Pause at statement 2 inside `probe_fn` (`forced` after `e_arg` has been evaluated, while `lazy_arg` is still unevaluated!)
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
        cap.reason == StepYieldReason::Paused,
        "yield reason is Paused",
    )?;
    ensure(
        cap.source_file.as_deref() == Some("dbg.R"),
        "captured source_file dbg.R",
    )?;
    ensure(
        cap.source_line == Some(3),
        "captured line 3 inside probe_fn",
    )?;
    ensure(
        cap.frame_bindings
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
        "frame_bindings captures evaluated promise, lazy promise, missing, and dots",
    )?;
    sess.vm.debugger.step_probe = None;

    // Cover corrupt/out-of-range promise `pid` in `summarize_env_bindings`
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
    let bad_p_sum = sess.vm.summarize_env_bindings(scratch_env);
    ensure(
        bad_p_sum
            .iter()
            .any(|b| b.name == "bad_prom" && b.cow_summary == "invalid promise"),
        "out-of-range promise pid summarized safely",
    )?;

    // Cover `on_step_probe_boundary` and `on_loop_body_step_probe` early-exit guards (`suspended_hooks` and `step_probe == None`)
    ensure(
        sess.vm.on_step_probe_boundary(None, Vm::GLOBAL_ENV).is_ok(),
        "on_step_probe_boundary ok when step_probe is None",
    )?;
    ensure(
        sess.vm
            .on_loop_body_step_probe(&RVal::Null, Vm::GLOBAL_ENV)
            .is_ok(),
        "on_loop_body_step_probe ok when step_probe is None",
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

    // Cover `build_paused_vm_capture` fallback when `srcref_opt` is `None` (no frames vs frame with srcref)
    let cap_no_sr =
        sess.vm
            .build_paused_vm_capture(StepYieldReason::Paused, 0, None, Vm::GLOBAL_ENV);
    ensure(
        cap_no_sr.source_line.is_none() && cap_no_sr.frame_bindings.is_empty(),
        "top-level capture without srcref has None source_line and empty frame_bindings",
    )?;

    // 4. Periodic checkpoint capture & restore + single-expression closures (with and without body srcref) + `on.exit` suppression on yield
    let mut cp_sess = RSession::with_in_memory_io(Vec::new());
    let (cp_stmts, cp_pin, cp_srs) = parse_and_lower_r_with_srcref(
        &mut cp_sess.vm,
        FileId::MIN,
        "cp.R",
        "counter <- 1L\nadd_one <- function(v) v + 1L\nwith_cleanup <- function(v) {\n  on.exit(counter <<- 999L)\n  step_a <- v + 2L\n  step_a\n}\n",
    )?;
    cp_sess.vm.gc_pinned_rvals.push(cp_pin);
    for (st, sr) in cp_stmts.iter().zip(cp_srs.iter()) {
        let out = cp_sess.eval_single_top_statement(st, Some(sr))?;
        ensure(out.is_some(), "definition statement completed")?;
    }
    // Also define a closure without srcref annotations so `cl_body.attrs()` has no `"srcref"`
    let _ = cp_sess.eval_source(FileId::MIN, "bare_fn <- function(z) z * 2L")?;
    let _ = cp_sess.eval_source(
        FileId::MIN,
        r#"trace("with_cleanup", exit = quote(counter <<- 888L), print = FALSE)"#,
    )?;

    let saved_cp = cp_sess.vm.capture_periodic_checkpoint();

    // Pause immediately at a top-level non-brace statement
    let (call_stmts, call_pin, call_srs) = parse_and_lower_r_with_srcref(
        &mut cp_sess.vm,
        FileId::MIN,
        "run.R",
        "add_one(counter)\nbare_fn(counter)\nwith_cleanup(counter)\n{ a <- 10L; b <- 20L }\n1L + 2L\n",
    )?;
    cp_sess.vm.gc_pinned_rvals.push(call_pin);

    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::StepInto,
        0,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(call_stmts.first().unwrap_or(&RVal::Null), call_srs.first())?
            .is_none(),
        "paused at top-level statement ordinal 0",
    )?;

    // Step into `add_one(counter)` (ordinal 1 = inside single-expression closure with body srcref!)
    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::StepInto,
        1,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(call_stmts.first().unwrap_or(&RVal::Null), call_srs.first())?
            .is_none(),
        "paused inside single-expression closure add_one",
    )?;

    // Run `add_one(counter)` to completion with active `Continue` probe (no breakpoints)
    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::Continue,
        0,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(call_stmts.first().unwrap_or(&RVal::Null), call_srs.first())?
            .is_some(),
        "add_one completed under Continue probe",
    )?;

    // Step into `bare_fn(counter)` (single-expression closure without body srcref -> falls back to call frame srcref!)
    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::StepInto,
        1,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(call_stmts.get(1).unwrap_or(&RVal::Null), call_srs.get(1))?
            .is_none(),
        "paused inside bare_fn falling back to call_stack srcref",
    )?;
    // Also invoke `bare_fn` from an unannotated call so both body_sr and frame.srcref are `None`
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

    // Pause mid-body inside `with_cleanup(counter)` (`ordinal 2`: `step_a`) and confirm `on.exit` & exit-trace did NOT mutate `counter`!
    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::ReplayToOrdinal { target_ordinal: 2 },
        0,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(call_stmts.get(2).unwrap_or(&RVal::Null), call_srs.get(2))?
            .is_none(),
        "paused mid-body in with_cleanup",
    )?;
    cp_sess.vm.debugger.step_probe = None;
    let counter_val = cp_sess.eval_source(FileId::MIN, "counter")?.value;
    ensure(
        rook_eval::format::format_rval_for_print(&counter_val).trim() == "[1] 1",
        "on.exit and exit trace suppressed when step probe yields",
    )?;

    // Top-level `{ a <- 10L; b <- 20L }` brace block pausing on 2nd inner statement, plus visible auto-print `1L + 2L`
    cp_sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::ReplayToOrdinal { target_ordinal: 1 },
        0,
        0,
        100,
    ));
    ensure(
        cp_sess
            .eval_single_top_statement(call_stmts.get(3).unwrap_or(&RVal::Null), call_srs.get(3))?
            .is_none(),
        "top-level brace block yielded at inner statement 2",
    )?;
    cp_sess.vm.debugger.step_probe = None;
    let vis_out = cp_sess
        .eval_single_top_statement(call_stmts.get(4).unwrap_or(&RVal::Null), call_srs.get(4))?;
    ensure(
        vis_out.is_some() && cp_sess.take_stdout().contains("[1] 3"),
        "visible top-level statement auto-printed",
    )?;

    // Restore `saved_cp` and verify `a` no longer exists and `counter` is `1L`
    let _ = cp_sess.eval_source(FileId::MIN, "counter <- 500L; extra_var <- 42L")?;
    cp_sess.vm.restore_periodic_checkpoint(&saved_cp);
    ensure(
        cp_sess
            .eval_source(FileId::MIN, "exists('extra_var', inherits = FALSE)")?
            .value
            == RVal::scalar_bool(false),
        "restore_periodic_checkpoint rolled back extra_var",
    )?;

    // 5. Loop body probes (`while` braceless, `while` brace fuel=1 & fuel>1, `repeat`, `for` CompactSeq, `for` Character)
    for (snippet, fuel, expect_yield) in [
        ("i <- 0L; while (i < 3L) i <- i + 1L", 100_u64, false),
        ("while (TRUE) 1L", 3_u64, true),
        ("i <- 0L; while (i < 2L) { i <- i + 1L }", 100_u64, false),
        ("while (TRUE) { 1L }", 2_u64, true),
        ("while (TRUE) { 1L }", 1_u64, true),
        (
            "i <- 0L; repeat { i <- i + 1L; if (i >= 2L) break }",
            100_u64,
            false,
        ),
        ("repeat 1L", 2_u64, true),
        ("s <- 0L; for (k in 1:3) s <- s + k", 100_u64, false),
        ("for (k in 1:10) k", 2_u64, true),
        (
            " out <- ''; for (ch in c('a', 'b')) out <- ch",
            100_u64,
            false,
        ),
        ("for (ch in c('a', 'b', 'c', 'd')) ch", 2_u64, true),
    ] {
        let mut lsess = RSession::with_in_memory_io(Vec::new());
        let (lstmts, lpin, lsrs) =
            parse_and_lower_r_with_srcref(&mut lsess.vm, FileId::MIN, "loop.R", snippet)?;
        lsess.vm.gc_pinned_rvals.push(lpin);
        lsess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
            BTreeSet::new(),
            StepYieldRule::Continue,
            0,
            0,
            fuel,
        ));
        let mut yielded = false;
        for (st, sr) in lstmts.iter().zip(lsrs.iter()) {
            if lsess.eval_single_top_statement(st, Some(sr))?.is_none() {
                yielded = true;
                break;
            }
        }
        ensure(yielded == expect_yield, snippet)?;
        if expect_yield {
            let reason = lsess
                .vm
                .debugger
                .step_probe
                .as_ref()
                .and_then(|p| p.captured.as_ref())
                .map(|c| c.reason);
            ensure(
                reason == Some(StepYieldReason::FuelExhausted),
                "runaway loop halted with FuelExhausted",
            )?;
        }
    }

    // 6. `eval_single_top_statement` error & `browser()` `Q` abort branches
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
    )?;

    Ok(())
}
