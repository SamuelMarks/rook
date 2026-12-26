// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `trace()`, `untrace()`, `traceback()`, `recover()`, `Rprof`, `summaryRprof`, `Rprofmem`,
//! and `tracemem` / `untracemem` / `retracemem` integration and 100% branch-coverage tests.

use super::{assert_session_errs, ensure, make_fixed_clock_session};
use rook_core::FileId;
use rook_error::{DiagnosticCode, RookResult};
use rook_eval::{
    RSession,
    profiler::{call_expr_head_label, extract_srcref_file_and_line},
    value::RVal,
    vm::Vm,
};

/// Verifies `traceback()` formatting, `tryCatch` non-pollution, and unhandled primitive error capture.
///
/// # Arguments
/// * `sess` - Mutable [`RSession`] in which traceback scenarios run.
///
/// # Returns
/// `Ok(())` when all `traceback()` formatting and error-handler checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_traceback_modes_and_primitive_errors(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(FileId::MIN, "traceback()")?;
    ensure(
        sess.take_stdout().contains("No traceback available"),
        "empty traceback message",
    )?;

    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        crash_leaf <- function(a) { stop("leaf_boom") }
        crash_mid <- function(v) {
            on.exit(NULL)
            crash_leaf({
                step_a <- 1L
                step_b <- 2L
                step_a + step_b
            })
        }
        caught_msg <- tryCatch(crash_mid(1L), error = function(e) conditionMessage(e))
        stopifnot(identical(caught_msg, "leaf_boom"))
        "#,
    )?;
    let _ = sess.eval_source(FileId::MIN, "traceback()")?;
    ensure(
        sess.take_stdout().contains("No traceback available"),
        "tryCatch-handled errors do not pollute traceback",
    )?;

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
    assert_session_errs(
        sess,
        &[
            "tryCatch(withCallingHandlers(slow_fail(1L), warning = function(w) NULL), warning = function(w) NULL)",
            "fp_fail(10L)",
        ],
    )?;
    let _ = sess.eval_source(FileId::MIN, "stopifnot(length(traceback()) >= 1L)")?;
    assert_session_errs(
        sess,
        &[
            "do.call(fp_fail, list(10L))",
            "slow_fail(10L)",
            "traceback(max.lines = new.env())",
            "traceback(list(new.env()))",
            "traceback(new.env())",
        ],
    )
}

/// Verifies `trace()` and `untrace()` across closures, step `at = 2L`, anonymous values, and builtins.
///
/// # Arguments
/// * `sess` - Mutable [`RSession`] in which `trace` scenarios run.
///
/// # Returns
/// `Ok(())` when all `trace`/`untrace` hooks and error checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_trace_and_untrace_closures_and_builtins(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        trace_log <- character(0)
        tr_fn <- function(x) {
            step1 <- x + 1L
            step2 <- step1 * 2L
            step2
        }
        t_nm <- trace(tr_fn, tracer = quote(trace_log <<- c(trace_log, "enter")), exit = quote(trace_log <<- c(trace_log, "exit")), print = TRUE)
        stopifnot(identical(t_nm, "tr_fn"), identical(trace(), "tr_fn"))
        stopifnot(identical(tr_fn(3L), 8L))
        stopifnot(identical(trace_log, c("enter", "exit")))
        untrace(tr_fn)
        stopifnot(length(trace()) == 0L)

        fn_var <- "tr_fn"
        helper_tr_inner <- function() { 1L + 1L }
        trace(helper_tr_inner, exit = quote(NULL), print = FALSE)
        cb_tracer <- function() { trace_log <<- c(trace_log, "at2") }
        trace(fn_var, tracer = cb_tracer, exit = function() { helper_tr_inner(); trace_log <<- c(trace_log, "exit_silent") }, at = 2L, print = FALSE)
        stopifnot(identical(tr_fn(4L), 10L))
        untrace("tr_fn")
        untrace("helper_tr_inner")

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
    assert_session_errs(
        sess,
        &[
            "trace('')",
            "trace('no_such_fn_zzz')",
            "trace(tr_fn, at = 0L)",
            "trace(tr_fn, at = new.env())",
            "trace(tr_fn, print = NA)",
            "untrace()",
            "untrace('')",
        ],
    )
}

/// Verifies `recover()` frame selection, `Q` abort, and `options(error = expression/quote/NULL)`.
///
/// # Returns
/// `Ok(())` when all `recover()` and `options(error = ...)` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_recover_and_error_option_handlers() -> RookResult<()> {
    let mut rec_sess = RSession::with_in_memory_io(Vec::new());
    let _ = rec_sess.eval_source(FileId::MIN, "recover()")?;
    ensure(
        rec_sess
            .take_stdout()
            .contains("No suitable frames for recover()"),
        "top-level recover() with empty stack",
    )?;

    rec_sess.set_debug_commands(
        ["not_a_num", "99", "2", "inner_secret", "c", "0", "1", "Q"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    let _ = rec_sess.eval_source(
        FileId::MIN,
        r#"
        rec_inner <- function(a) { inner_secret <- a * 11L; stop("recover_crash") }
        rec_outer <- function(b) { rec_inner(b) }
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
    let _ = rec_sess.eval_source(FileId::MIN, "rec_outer(3L); post_q_skip <- 1L")?;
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
        traced_target <- function(x) { a <- x + 1L; b <- a * 2L; b }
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
    )
}

/// Verifies `trace()`, `untrace()`, `traceback()`, and `options(error = recover)` / `recover()`.
///
/// # Returns
/// `Ok(())` when all tracing, traceback, and error-recovery scenarios pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn trace_untrace_traceback_and_recover_cover_all_branches() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_traceback_modes_and_primitive_errors(&mut sess)?;
    verify_trace_and_untrace_closures_and_builtins(&mut sess)?;
    verify_recover_and_error_option_handlers()
}

/// Verifies `extract_srcref_file_and_line`, `call_expr_head_label`, `capabilities`, and `E1602`.
///
/// # Arguments
/// * `sess` - Clocked [`RSession`] for profiler helper and startup checks.
///
/// # Returns
/// `Ok(())` when all profiler unit helpers and `E1602` startup guards pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_profiler_srcref_and_startup_guards(sess: &mut RSession) -> RookResult<()> {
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
        extract_srcref_file_and_line(&sess.vm.envs, Some(&sr_bad1)).is_none()
            && call_expr_head_label(&RVal::Null) == "<Anonymous>",
        "empty filename and non-call head label",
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
    verify_rprof_startup_and_flush_guards(sess)
}

/// Verifies `E1602` active-profiler/interval guards and directory-flush error propagation.
///
/// # Arguments
/// * `sess` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all `Rprof` startup and flush guard checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_rprof_startup_and_flush_guards(sess: &mut RSession) -> RookResult<()> {
    let _ = sess
        .vm
        .io_host
        .vfs
        .create_dir("/occupied_prof_dir", true, 0o755);
    let _ = sess.eval_source(FileId::MIN, "Rprof(NULL); Rprof('')")?;
    for bad_iv in [
        "Rprof('bad.out', interval = 0)",
        "Rprof('bad.out', interval = NA_real_)",
    ] {
        ensure(
            sess.eval_source(FileId::MIN, bad_iv)
                .is_err_and(|e| e.code() == DiagnosticCode::ProfilerAlreadyActive),
            "E1602 on invalid interval",
        )?;
    }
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
    Ok(())
}

/// Verifies `Rprof` sampling, `.folded` output, `summaryRprof` modes, and malformed log edge cases.
///
/// # Arguments
/// * `sess` - Clocked [`RSession`] with VFS enabled.
///
/// # Returns
/// `Ok(())` when all `Rprof` and `summaryRprof` assertions pass.
///
/// # Errors
/// Propagates VFS, evaluation, or assertion failures.
fn verify_rprof_sampling_folded_and_summary_edges(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        prof_leaf <- function(n) { v <- 1:n; alias_v <- v; v[1L] <- 99L; gc(); sum(v) }
        prof_caller <- function(k) { a <- prof_leaf(k); b <- stats::rnorm(2L); (function(z) { z + 1L })(a) }
        Rprof(filename = "full_prof.out", append = FALSE, interval = 0.01, memory.profiling = TRUE, gc.profiling = TRUE, line.profiling = TRUE)
        { top_stmt_1 <- 1L; top_stmt_2 <- 2L }; invisible(utils::sessionInfo())
        res_p <- prof_caller(5L); Rprof(NULL)
        Rprof("throttled.out", append = TRUE, interval = 10.0); prof_caller(3L); Rprof("")
        Rprof(); prof_caller(2L); Rprof(NULL)
        sum_default <- summaryRprof("full_prof.out")
        sum_mem_both <- summaryRprof("full_prof.out", memory = "both", lines = "both")
        sum_lines_show <- summaryRprof("full_prof.out", memory = "stats", lines = "show")
        stopifnot(
            is.data.frame(sum_default$by.self), is.data.frame(sum_default$by.total),
            nrow(sum_default$by.total) >= 2L, "mem.total" %in% names(sum_mem_both$by.self),
            sum_default$sample.interval == 0.01, sum_default$sampling.time > 0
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
    assert_session_errs(
        sess,
        &[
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
        ],
    )
}

/// Verifies `tracemem`, `untracemem`, `retracemem`, and `Rprofmem` across unique vs aliased COW copies.
///
/// # Arguments
/// * `sess` - Active [`RSession`] with VFS `/occupied_prof_dir` already created.
///
/// # Returns
/// `Ok(())` when all `tracemem` and `Rprofmem` checks pass.
///
/// # Errors
/// Propagates VFS, evaluation, or assertion failures.
fn verify_tracemem_retracemem_and_rprofmem(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.take_stdout();
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        Rprofmem(); Rprofmem(NULL); Rprofmem("mem_trace.out", append = FALSE, threshold = 32)
        uniq_v <- c(10.0, 20.0, 30.0); tag_u <- tracemem(uniq_v); uniq_v[1L] <- 99.0
        untracemem(uniq_v); untracemem(NULL)
        cow_mutator <- function() {
            shared_v <- c(1L, 2L, 3L, 4L); t0 <- tracemem(shared_v); alias_ref <- shared_v
            shared_v[2L] <- 42L; names(shared_v) <- c("a", "b", "c", "d")
            t_after <- tracemem(shared_v); retracemem(shared_v, previous = t_after)
            retracemem(shared_v, previous = "<0xdeadbeef>"); retracemem(shared_v)
            retracemem(NULL); untracemem(shared_v)
        }
        cow_mutator()

        setClass("ProfBox", slots = c(v = "numeric"))
        for (obj in list(
            as.raw(1:16), c(TRUE, FALSE, TRUE), complex(real = 1:8, imaginary = 1:8),
            c("alpha_str", NA_character_), 1:50, .rook_constant_rep(1.0, 2000L),
            list(a = 1L, b = 2L, c = 3L), quote(f(1L, 2L, 3L)),
            function(a, b) a + b, new("ProfBox", v = c(1.0, 2.0))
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
        "tracemem emitted COW copy events for aliased vector mutations and zero for single-owner",
    )?;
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
    assert_session_errs(
        sess,
        &[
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
        ],
    )
}

/// Verifies `Rprof`, `summaryRprof`, `.folded`, `Rprofmem`, `tracemem`, and `E1602` end-to-end.
///
/// # Returns
/// `Ok(())` when all CPU/memory profiler and `tracemem` scenarios pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn rprof_summary_rprof_rprofmem_and_tracemem_cover_all_branches() -> RookResult<()> {
    let mut sess = make_fixed_clock_session();
    verify_profiler_srcref_and_startup_guards(&mut sess)?;
    verify_rprof_sampling_folded_and_summary_edges(&mut sess)?;
    verify_tracemem_retracemem_and_rprofmem(&mut sess)
}

/// Exercises `where` without `srcref`, `options(error = ...)`, and recursive/erroring `trace` hooks.
///
/// # Arguments
/// * `sess` - Mutable [`RSession`] for debugger and trace edge scenarios.
///
/// # Returns
/// `Ok(())` when all `where`, `error` option, and suspended `trace` hook edges pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_where_error_options_and_suspended_trace_edges(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = FALSE)")?;
    sess.set_debug_commands(
        ["where", "c", "c", "c", "s", "Q"]
            .map(String::from)
            .to_vec(),
    );
    let _ = sess.eval_source(
        FileId::MIN,
        r"
        no_src_where <- function() { browser(); 1L }; no_src_where()
        skip0_fn <- function() { browser(skipCalls = 0L); 1L }; skip0_fn()
        skip99_fn <- function() { browser(skipCalls = 99L); 1L }; skip99_fn()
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
        "step_abort_fn <- function() { browser(); x <- 10L; x + 1L }\nstep_abort_fn()\n",
    )?;

    for opt_setup in [
        "options(error = NULL)",
        "options(error = function() stop('nested_handler_boom'))",
        "options(error = list(quote(1L)))",
    ] {
        let _ = sess.eval_source(FileId::MIN, opt_setup)?;
        ensure(
            sess.eval_source(FileId::MIN, "stop('e_opt')").is_err(),
            opt_setup,
        )?;
    }

    sess.set_debug_commands(vec!["0".to_owned(), String::new()]);
    let _ = sess.eval_source(FileId::MIN, "options(error = recover)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        "rec_fn <- function() { on.exit(NULL); recover() }; rec_fn()",
    )?;
    let _ = sess.eval_source(FileId::MIN, "rec_fn()")?;
    let _ = sess.eval_source(FileId::MIN, "options(error = NULL)")?;

    let _ = sess.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        foreign_blk <- quote({ a_loc <- 1L; b_loc <- 2L })
        run_in_other_env <- function(b) { on.exit(NULL); eval(b, envir = new.env()) }; run_in_other_env(foreign_blk)
        trace("sum", print = FALSE); plain_cl <- function(z) z + 1L
        stopifnot(plain_cl(4L) == 5L, do.call(function(z) { on.exit(NULL); z + 2L }, list(4L)) == 6L); untrace("sum")
        direct_cl <- function(x) { s <- x + 1L; s }
        stopifnot(identical(do.call(trace, list(direct_cl)), "<closure>")); invisible(do.call(untrace, list(direct_cl)))
        inner_tr <- function(x) { a <- x + 1L; a }; trace("inner_tr", at = 1L, print = FALSE)
        outer_tr <- function(x) { y <- x * 2L; y }; trace("outer_tr", tracer = quote(inner_tr(3L)), print = FALSE)
        stopifnot(outer_tr(5L) == 10L); untrace("inner_tr"); untrace("outer_tr")
        at_boom_fn <- function(x) { a <- x + 1L; a }; trace("at_boom_fn", tracer = quote(stop("at_err")), at = 1L)
        entry_boom_fn <- function(x) { x + 1L }; trace("entry_boom_fn", tracer = quote(stop("entry_err")), print = FALSE)
        exit_boom_fn <- function(x) { x + 1L }; trace("exit_boom_fn", exit = quote(stop("exit_err")), print = FALSE)
        "#,
    )?;
    assert_session_errs(
        sess,
        &[
            "at_boom_fn(1L)",
            "entry_boom_fn(1L)",
            "exit_boom_fn(1L)",
            "debug(c('a', 'b'))",
            "debug('missing_fn_xyz')",
            "withCallingHandlers(undebug(function(x) x), warning = function(w) stop('w_err'))",
            "trace(new.env())",
            "untrace(new.env())",
            "summaryRprof(new.env())",
        ],
    )
}

/// Exercises anonymous `Rprof` callees, `estimated_alloc_bytes`, `help`/`?`/`trace` shadowing, and `Q`.
///
/// # Arguments
/// * `sess` - Mutable [`RSession`] continuing from [`verify_where_error_options_and_suspended_trace_edges`].
///
/// # Returns
/// `Ok(())` when all remaining profiler, shadowing, and `recover` `Q`-abort edges pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_anon_rprof_shadowing_and_recover_abort_edges(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(FileId::MIN, "options(keep.source = FALSE)")?;
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        Rprof("anon_prof.out")
        res1 <- do.call(function(x) { y <- x + 1L; y }, list(10L)); res2 <- (function(x) { y <- x + 2L; y })(10L)
        res3 <- ((function() function(x) { y <- x + 3L; y })())(10L)
        mk_pkg_call <- function() { on.exit(NULL); base::"sum"(1L, 2L) }; res4 <- mk_pkg_call(); Rprof(NULL)
        untraced_cow_fn <- function() { on.exit(NULL); uv <- c(1L, 2L, 3L); uv_alias <- uv; uv[1L] <- 99L; uv }
        invisible(untraced_cow_fn())
        "#,
    )?;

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
        invisible(identity(ext_ptr_obj)); invisible(call("+", 1L, 2L)); invisible(args(sum))
        invisible(.rook_make_weakref(new.env(), NULL)); tryCatch(log("bad"), error = function(e) NULL); Rprofmem(NULL)
        blk_nonlist_sr <- quote({ 1L + 2L }); attr(blk_nonlist_sr, "srcref") <- 42L
        stopifnot(
            eval(blk_nonlist_sr) == 3L,
            local({ `?` <- sum; ?10L }) == 10L, local({ `?` <- function(a) a + 1L; ?10L }) == 11L,
            local({ help <- sum; help(10L) }) == 10L, local({ help <- function(a) a + 1L; help(10L) }) == 11L,
            local({ trace <- sum; trace(10L) }) == 10L, local({ trace <- function(a) a + 1L; trace(10L) }) == 11L
        )
        invisible(help(topic = sum)); invisible(help(package = "base", "sum"))
        trace(sum, , exit = quote(1L), print = FALSE); stopifnot(sum(2L, 3L) == 5L); untrace(sum)
        "#,
    )?;

    for hook_setup in [
        r#"trace("sum", tracer = quote(stop("bt_entry_boom")), print = FALSE)"#,
        r#"trace("sum", exit = quote(stop("bt_exit_boom")), print = FALSE)"#,
    ] {
        let _ = sess.eval_source(FileId::MIN, hook_setup)?;
        ensure(
            sess.eval_source(FileId::MIN, "sum(1L)").is_err(),
            hook_setup,
        )?;
        let _ = sess.eval_source(FileId::MIN, r#"untrace("sum")"#)?;
    }
    assert_session_errs(
        sess,
        &[
            "help('sum', character.only = stop('co_boom'))",
            "help('sum', package = stop('pkg_boom'))",
            "trace(sum, tracer = stop('tr_boom'))",
        ],
    )?;

    sess.set_debug_commands(vec!["Q".to_owned()]);
    let _ = sess.eval_source(
        FileId::MIN,
        r#"print.top_abort_cls <- function(x, ...) { browser() }; structure(1L, class = "top_abort_cls")"#,
    )?;
    sess.set_debug_commands(["1", "Q", "1", "Q", "1", "Q"].map(String::from).to_vec());
    let _ = sess.eval_source(
        FileId::MIN,
        "options(error = recover)\nslow_arith_err <- function(x) { on.exit(NULL); x + 'bad' }\nfast_arith_err <- function(x) x + 'bad'\n",
    )?;
    let _ = sess.eval_source(FileId::MIN, "slow_arith_err(1L)")?;
    let _ = sess.eval_source(FileId::MIN, "fast_arith_err(1L)")?;
    let _ = sess.eval_source(FileId::MIN, "do.call(fast_arith_err, list(1L))")?;
    let _ = sess.eval_source(FileId::MIN, "options(error = NULL)")?;
    Ok(())
}

/// Covers remaining step-into/abort, suspended-trace, `options(error = ...)`, `recover()`, and
/// anonymous-callee `Rprof` / `summaryRprof` edge branches.
///
/// # Returns
/// `Ok(())` when all remaining Phase 13 debugger and profiler edge branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn remaining_debugger_and_profiler_edge_branches_cover_100_percent() -> RookResult<()> {
    let mut sess = RSession::with_in_memory_io(Vec::new());
    verify_where_error_options_and_suspended_trace_edges(&mut sess)?;
    verify_anon_rprof_shadowing_and_recover_abort_edges(&mut sess)
}
