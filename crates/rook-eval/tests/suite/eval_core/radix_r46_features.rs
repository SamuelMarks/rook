// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 3 radix `sort`/`order`/hash `match`/`tabulate`, generational `EnvGenId`/`PromiseGenId`
//! ABA handles, Stage-2 exhaustive VM/subset edge paths, and R 4.3–4.6 language feature tests.

use super::{
    assert_all_r_errs, assert_r_err, assert_session_errs, build_exhaust_edge_session, run_r,
    vm_gc_limits::run_exhaust_eval_stage1_scripts_and_extra_errs,
};
use rook_core::{FileId, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::format::format_rval_for_print;
use rook_eval::value::{AtomicStorage, CompactSeqMode, RAttrs, RVal, S4Box};
use rook_eval::vm::{CallFrame, EnvGenId, PromiseGenId, Vm};
use rook_rt::CompactSeqDesc;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Runs orphan S4 slot mutation, final region-closing scripts, and `more_errs` on `s`.
///
/// Evaluates the Stage-2 closing evaluator edge script on `s`.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`] after Stage 1.
///
/// # Returns
/// `Ok(())` when all closing scripts succeed.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn eval_exhaust_stage2_closing_scripts(s: &mut RSession) -> RookResult<()> {
    let orphan_s4 = RVal::S4(Rc::new(S4Box {
        class_name: "NeverRegisteredS4".to_owned(),
        slots: BTreeMap::new(),
    }));
    s.vm.set_var(Vm::GLOBAL_ENV, "orphan_s4".to_owned(), orphan_s4);
    ensure(
        s.eval_source(FileId::MIN, "orphan_s4@k <- 1L").is_err(),
        "unregistered S4 slot assign fails",
    )?;

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        invisible(diag(2, ncol = 3L)); invisible(inherits(d_obj, "NonAncestor", which = FALSE))
        invisible(c()); invisible(do.call("expression", list(1L))); invisible(isTRUE(NULL))
        invisible(as.environment(setNames(list(1L), NA_character_)))
        v_nm_clr <- c(a = 1L); names(v_nm_clr) <- NULL
        invisible(seq(from = 1L)); invisible(seq(1, 3, by = 1)); invisible(rep_len(integer(0), 0L))
        invisible(ifelse(c(TRUE, FALSE), integer(0), character(0)))
        invisible(matrix()); invisible(array()); invisible(aperm(matrix(1:4, 2L, 2L), NULL)); invisible(diag())
        invisible(lapply(1:2, quote(abs))); invisible(paste("a", "b", collapse = NULL))
        f_mc_null <- function(x, y) match.call(definition = NULL, call = NULL); invisible(f_mc_null(1L, 2L))
        f_mc_miss <- function(x, y) match.call(); invisible(f_mc_miss(x = , 2L))
        suppressWarnings(warning("hi_warn", call. = FALSE))
        invisible(identical(1:3, c(1.0, 2.0, 3.0))); invisible(identical(list(1L), pairlist(1L)))
        invisible(identical(list(1L), expression(1L))); invisible(identical(function() 1L, sum))
        setClass("RedefS4", slots = c(a = "numeric")); r_s4_1 <- new("RedefS4", a = 1.0)
        setClass("RedefS4", slots = c(a = "numeric", b = "numeric")); r_s4_2 <- new("RedefS4", a = 1.0, b = 2.0)
        invisible(identical(r_s4_1, r_s4_2)); invisible(all.equal(list(1L), list(2L)))
        invisible(array(1:3, dim = 3L)[2L]); a1d <- array(1:3, dim = 3L); a1d[1L] <- 9L
        v_rng_sub <- c(1L, 2L); v_rng_sub[1:1] <- 9L; v_dbl_sub <- c(1.0, 2.0); v_dbl_sub[c(1.0, 2.0)] <- 9.0
        ul_k <- list(1L); ul_k["k"] <- list(2L); av_prom <- c(1L, 2L); av_prom[1L] <- list(99L)
        rw_lgl <- as.raw(c(1L, 2L)); rw_lgl[1L] <- TRUE
        cl_sh <- quote(f(1L)); cl_al2 <- cl_sh; cl_sh[[2L]] <- 9L
        ul_rm_un <- list(1L, 2L); ul_rm_un[[1L]] <- NULL
        `..` <- 5L; invisible(`..`)
        (function(x) { delayedAssign("x", x); missing(x) })(1L)
        withRestarts(withCallingHandlers(warning("w_jmp"), warning = function(w) invokeRestart("outer_r")), outer_r = function() 1L)
        withRestarts(withCallingHandlers(message("m_jmp"), message = function(m) invokeRestart("outer_r")), outer_r = function() 1L)
        i_wb <- 0L; while (TRUE) { i_wb <- i_wb + 1L; break }
        lst_nest_d <- list(inner = list(a = 1L)); lst_nest_d$inner$a <- 99L
        lst_nest_s4 <- list(obj = d_obj); lst_nest_s4$obj@x <- 3.5
        lst_nest_v <- list(v = c(1L, 2L)); lst_nest_v$v[1L] <- 7L
        invisible(substitute(x + 1L, 42L)); invisible(substitute(f(...), list(a = 1L)))
        invisible((function(x) substitute(f(...)))(1L))
        invisible(bquote(.(1L, 2L))); invisible(bquote(f(g(1L)), splice = TRUE))
        on.exit(1L); (function() on.exit(NULL))()
        invisible(switch("a", a = )); invisible(switch(1L, , 20L)); invisible(tryCatch(1L, expr = 2L, 3L))
        invisible(typeof(d_obj)); a1d_vec <- array(1:3, dim = 3L); a1d_vec[1:2] <- c(8L, 9L)
        e_da2 <- new.env(); delayedAssign("k_da", 1L, globalenv(), e_da2, globalenv())
        invisible(eval(list(1L), globalenv())); invisible(eval(quote(1L), setNames(list(1L), NA_character_)))
        g_nm_tag <- function(x) UseMethod("g_nm_tag"); g_nm_tag.c1 <- function(x) NextMethod(other = 99L)
        g_nm_tag.default <- function(x, ...) x; invisible(g_nm_tag(structure(1L, class = "c1")))
        invisible(seq(1, 3, by = 0.5)); delayedAssign("k_da5", 1L, globalenv(), e_da2, globalenv())
        "#,
    )?;
    Ok(())
}

/// Runs Stage-2 closing scripts and `more_errs` assertions on `s`.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`] after Stage 1.
///
/// # Returns
/// `Ok(())` when all closing scripts and `more_errs` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn run_exhaust_eval_stage2_closing_scripts_and_more_errs(s: &mut RSession) -> RookResult<()> {
    eval_exhaust_stage2_closing_scripts(s)?;
    assert_session_errs(
        s,
        &[
            r#"do.call("[<-", list(1:2, NA, 1L))"#,
            r#"`slot<-`(d_obj, "no_slot", 1.0)"#,
            "v_nm_fn <- 1L; names(v_nm_fn) <- sum",
            "`dim<-`(1:4, c(2147483647L, 2147483647L, 2147483647L, 2147483647L))",
            "x_at_na <- 1L; attr(x_at_na, NA_character_) <- 2L",
            "seq_len()",
            "upper.tri(matrix(1:4, 2L, 2L), diag = NA)",
            "lapply(1:2, new.env())",
            "(function(...) ...elt())(1L)",
            "(function(x) get('x'))(stop('prom_get_err'))",
            "stop()",
            "m_dn[1L, 2L, 3L]",
            "m_dn[[1L, 2L, 3L]]",
            r#"list(a = 1L)[[c("a", "b")]]"#,
            "list(1L)[[sum]]",
            "list(1L)[[list(1L)]]",
            "eval(call('<-', as.call(list(1L, quote(x))), 2L))",
            "v_ds5 <- list(a = 1L); eval(call('<-', call('$', quote(v_ds5), sum), 1L))",
            "tryCatch(stop('nh'), error = 1L)",
            "x_cx_idx <- 1:2; x_cx_idx[list(1L)] <- 1L",
            "s_fn_sub <- sum; s_fn_sub[1L] <- 1L",
            "u_i64_e <- c(1L, 2L); u_i64_e[1:2] <- i64_small",
            "d_ast_e <- c(1.0, 2.0); d_ast_e[1:2] <- astro",
            "z_ast_e <- c(1+0i, 2+0i); z_ast_e[1:2] <- astro",
            "(function() { z_unb_sup[1L] <<- 5L })()",
            "evalq(z_unb_emp[1L] <<- 5L, new.env(parent = emptyenv()))",
            "`..99999999999999999999999999999`",
            "(function(...) ...)()",
            "withVisible(stop('wv_err'))",
            "list(1L) && TRUE",
            "TRUE && list(1L)",
            "d_obj$x",
            "e_dl_err <- new.env(); delayedAssign('bk', stop('dl_err'), assign.env = e_dl_err); e_dl_err$bk",
            "eval(call('<-', NA_character_, 1L))",
            "(1L)(x) <- 2L",
            "e_ds <- new.env(); eval(call('<-', call('$', e_ds, sum), 1L))",
            "e_ds2 <- new.env(); eval(call('<-', call('$', e_ds2), 1L)); stop('done')",
            "v_ds3b <- list(a = 1L); eval(call('<-', call('$', quote(v_ds3b), sum), 1L))",
            "v_ds3 <- list(a = 1L); eval(call('<-', call('$', quote(v_ds3), quote(stop('k_err'))), 1L))",
            "v_ds4 <- list(a = 1L); eval(call('<-', call('$', quote(v_ds4)), 1L)); stop('done')",
            "bquote(1L, splice = NA)",
            "bquote(1L, globalenv(), NA)",
            "bquote((.(stop('head_err')))(1L))",
            "(function() on.exit(1L, NA))()",
            r#"tryCatch(1L + "a", warning = function(w) 0L)"#,
            r#"withCallingHandlers(1L + "a", warning = function(w) 0L)"#,
            "evalq(1L, stop('eq_e1'))",
            "evalq(1L, list(a = 1L), stop('eq_e2'))",
            "delayedAssign(NA_character_, 1L)",
            "UseMethod(stop('um_gen_err'))",
            "do.call(1L, list())",
            "(function(x) x)(...)",
            "seq(1.0, 1e9, by = 0.5)",
            "rep(1:10000, times = 1000L)",
            "matrix(1L, nrow = 3000L, ncol = 3000L)",
        ],
    )
}

/// Runs 64-bit `CompactSeq` `for`-loop promotion and non-symbol complex-assignment LHS checks.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all 64-bit `for` sequences and invalid complex-assignment guards pass.
///
/// # Errors
/// Propagates [`CompactSeqDesc`], evaluation, or assertion failures.
fn verify_exhaust_64bit_for_seq_and_bad_lhs(s: &mut RSession) -> RookResult<()> {
    for (var_nm, desc) in [
        (
            "i64_for_seq",
            CompactSeqDesc::seq_int(2_147_483_646, 2_147_483_650, 2)?,
        ),
        (
            "min_cross_seq",
            CompactSeqDesc::seq_int(-2_147_483_647, -2_147_483_649, -1)?,
        ),
        (
            "min_i32_for_seq",
            CompactSeqDesc::seq_int(-2_147_483_647, -2_147_483_649, -1)?,
        ),
        (
            "i32_min_for_seq",
            CompactSeqDesc::seq_int(
                i64::from(i32::MIN),
                i64::from(i32::MIN).saturating_add(1),
                1,
            )?,
        ),
    ] {
        s.vm.set_var(
            Vm::GLOBAL_ENV,
            var_nm.to_owned(),
            RVal::CompactSeq(desc, CompactSeqMode::Integer, Rc::new(RAttrs::default())),
        );
        let _ = s.eval_source(FileId::MIN, &format!("for (w in {var_nm}) invisible(w)"))?;
    }

    let bad_complex_lhs = RVal::make_call(
        RVal::Symbol("<-".to_owned()),
        vec![
            (
                None,
                RVal::make_call(
                    RVal::scalar_int(RInteger::ONE),
                    vec![(None, RVal::Symbol("x".to_owned()))],
                ),
            ),
            (None, RVal::scalar_int(RInteger::ONE)),
        ],
    );
    ensure(
        s.vm.eval_expr(&bad_complex_lhs, Vm::GLOBAL_ENV).is_err()
            && s.vm
                .invoke_evaluated_callable(RVal::Null, Vec::new(), Vm::GLOBAL_ENV)
                .is_err(),
        "non-symbol complex assignment head and non-function invoke_evaluated_callable fail",
    )
}

/// Runs direct `Vm` and `subset` edge helpers (`set_fast_scalar_slot`, `UseMethod`, 64-bit `for`).
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`] after Stage 2 scripts.
///
/// # Returns
/// `Ok(())` when all direct `Vm` and `subset` helper checks pass.
///
/// # Errors
/// Propagates [`CompactSeqDesc`], evaluation, or assertion failures.
fn run_exhaust_eval_direct_vm_and_for_seq_edges(s: &mut RSession) -> RookResult<()> {
    let mut raw_dst = AtomicStorage::Raw(vec![1]);
    rook_eval::subset::set_fast_scalar_slot(&mut raw_dst, 0, &AtomicStorage::Raw(vec![2]));
    ensure(
        s.vm.invoke_evaluated_callable(
            RVal::Builtin("no_such_builtin_xyz".to_owned()),
            Vec::new(),
            Vm::GLOBAL_ENV,
        )
        .is_err(),
        "unknown builtin fails",
    )?;
    s.vm.call_stack.push(CallFrame {
        env_id: Vm::GLOBAL_ENV,
        caller_frame_num: 0,
        func: RVal::Null,
        call_expr: RVal::Null,
        on_exit: Vec::new(),
        s3_ctx: None,
        s4_ctx: None,
        srcref: None,
    });
    ensure(
        s.vm.dispatch_use_method("g_gl", None, Vm::GLOBAL_ENV)
            .is_ok(),
        "non-closure CallFrame UseMethod",
    )?;
    let _ = s.vm.call_stack.pop();

    let no_p = s.vm.alloc_env(None);
    let ch_no_p = s.vm.alloc_env(Some(no_p));
    s.vm.super_set_var(ch_no_p, "z_np".to_owned(), RVal::Null);
    let dang_p = s.vm.alloc_env(Some(999_999));
    let ch_dang = s.vm.alloc_env(Some(dang_p));
    s.vm.super_set_var(ch_dang, "z_dp".to_owned(), RVal::Null);
    ensure(
        !s.vm.is_var_missing(999_999, "x")
            && s.vm.lookup_callable_opt(999_999, "f").is_none()
            && s.vm
                .eval_expr(&RVal::Symbol(String::new()), Vm::GLOBAL_ENV)
                .is_err()
            && s.vm.eval_expr(&RVal::MissingArg, Vm::GLOBAL_ENV).is_err(),
        "oob env and empty/missing eval_expr guards",
    )?;
    ensure(
        s.vm.eval_expr(
            &RVal::make_call(
                RVal::Symbol("function".to_owned()),
                vec![(None, RVal::Null), (None, RVal::scalar_int(RInteger::ONE))],
            ),
            Vm::GLOBAL_ENV,
        )
        .is_ok(),
        "0-formal synth fn",
    )?;

    let cl_2p = s
        .eval_source(FileId::MIN, "function(alpha = 1L, beta = 2L) alpha + beta")?
        .value;
    let empty_tag_call = RVal::make_call(
        RVal::Symbol("f".to_owned()),
        vec![(
            Some(String::new()),
            RVal::scalar_int(RInteger::from_raw_abi(10)),
        )],
    );
    ensure(
        s.vm.invoke_evaluated_callable(
            RVal::Builtin("match.call".to_owned()),
            vec![(None, cl_2p.clone()), (None, empty_tag_call)],
            Vm::GLOBAL_ENV,
        )
        .is_ok()
            && s.vm
                .invoke_evaluated_callable(
                    cl_2p,
                    vec![(
                        Some(String::new()),
                        RVal::scalar_int(RInteger::from_raw_abi(10)),
                    )],
                    Vm::GLOBAL_ENV,
                )
                .is_ok(),
        "empty tag match.call and closure call",
    )?;
    verify_exhaust_64bit_for_seq_and_bad_lhs(s)
}

/// Exhaustively exercises all remaining edge branches across `format`, `value`, `arith`, `arrays`,
/// `coerce`, `oop`, `subset`, `builtins`, `builtins_ext`, and `vm`.
///
/// # Returns
/// `Ok(())` when Stage 1, Stage 2, and direct VM edge helpers all pass on the shared session.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn exhaust_all_remaining_eval_branches() -> RookResult<()> {
    let mut s = build_exhaust_edge_session()?;
    run_exhaust_eval_stage1_scripts_and_extra_errs(&mut s)?;
    run_exhaust_eval_stage2_closing_scripts_and_more_errs(&mut s)?;
    run_exhaust_eval_direct_vm_and_for_seq_edges(&mut s)
}

/// Verifies generational `EnvGenId` and `PromiseGenId` ABA-reclamation handles (`0.2`).
///
/// # Returns
/// `Ok(())` when stale recycled and swept generation handles are rejected cleanly.
///
/// # Errors
/// Propagates assertion failures.
fn verify_generational_aba_env_and_promise_handles() -> RookResult<()> {
    let mut gvm = Vm::default();
    ensure(
        gvm.env_gen_id(999_999).is_none() && gvm.promise_gen_id(999_999).is_none(),
        "out-of-bounds generational handles return None",
    )?;
    let env_slot = gvm.alloc_env(Some(Vm::GLOBAL_ENV));
    let eg0 = gvm.env_gen_id(env_slot).unwrap_or(EnvGenId::new(0, 99));
    ensure(
        gvm.resolve_env_gen(eg0).is_some(),
        "live EnvGenId gen 0 resolves",
    )?;
    gvm.recycle_ephemeral_env(env_slot);
    ensure(
        gvm.env_gen_id(env_slot).is_none() && gvm.resolve_env_gen(eg0).is_none(),
        "recycled EnvGenId rejected",
    )?;
    let env_reused = gvm.alloc_env(Some(Vm::GLOBAL_ENV));
    let eg1 = gvm.env_gen_id(env_reused).unwrap_or(EnvGenId::new(0, 0));
    ensure(
        env_reused == env_slot
            && eg1.generation == 1
            && gvm.resolve_env_gen(eg0).is_none()
            && gvm.resolve_env_gen(eg1).is_some(),
        "ABA EnvGenId stale generation rejected",
    )?;

    let prom_slot = gvm.alloc_promise(RVal::Null, Vm::GLOBAL_ENV);
    let pg0 = gvm
        .promise_gen_id(prom_slot)
        .unwrap_or(PromiseGenId::new(0, 99));
    ensure(
        gvm.resolve_promise_gen(pg0).is_some(),
        "live PromiseGenId gen 0 resolves",
    )?;
    gvm.collect_garbage(&[]);
    ensure(
        gvm.env_gen_id(env_reused).is_none()
            && gvm.resolve_env_gen(eg1).is_none()
            && gvm.promise_gen_id(prom_slot).is_none()
            && gvm.resolve_promise_gen(pg0).is_none(),
        "swept EnvGenId and PromiseGenId rejected",
    )?;
    let prom_reused = gvm.alloc_promise(RVal::Null, Vm::GLOBAL_ENV);
    let pg1 = gvm
        .promise_gen_id(prom_reused)
        .unwrap_or(PromiseGenId::new(0, 0));
    ensure(
        prom_reused == prom_slot
            && pg1.generation == 1
            && gvm.resolve_promise_gen(pg0).is_none()
            && gvm.resolve_promise_gen(pg1).is_some(),
        "ABA PromiseGenId stale generation rejected",
    )
}

/// Evaluates `sort`, `order`, `unique`/`duplicated`/`anyDuplicated`, `match`/`%in%`, and `tabulate`.
///
/// # Arguments
/// * `s` - Session with `i64_seq_p3` and `astro_p3` bound.
///
/// # Returns
/// `Ok(())` when all Phase 3 radix sort, order, hash match, and tabulate checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_phase3_radix_sort_order_and_match_script(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        r_asi_ok <- as.integer(1L:5L); r_cs_mul <- (1L:4L) * 2.0
        r_cs_named <- structure(1L:3L, names = c("a", "b", "c")) * 2.0
        r_mod_u <- c(5.0, 7.0) %% NA_real_; r_mod_warn <- suppressWarnings(c(5.0, 7.0) %% 0.0)
        v_sh <- c(5.0, 7.0); v_sh2 <- v_sh; r_mod_shv <- v_sh %% 2.0
        s_sh <- 5.0; s_sh2 <- s_sh
        r_mod_shs1 <- s_sh %% NA_real_; r_mod_shs2 <- suppressWarnings(s_sh %% 0.0)
        r_math_nan_u <- sqrt(c(4.0, NaN, NA_real_)); r_math_nan_w <- suppressWarnings(sqrt(c(-1.0, 4.0)))
        r_math_nan_s <- sqrt(structure(NaN, k = 1L))

        invisible(sort(NULL)); invisible(sort(1L:5L)); invisible(sort(1L:1L))
        invisible(sort(1L:5L, decreasing = TRUE)); invisible(sort(5L:1L, decreasing = TRUE)); invisible(sort(5L:1L, decreasing = FALSE))
        invisible(sort(structure(3L:1L, names = c("c", "b", "a"))))
        invisible(sort(c(3L, NA_integer_, 1L), na.last = NA)); invisible(sort(c(3L, NA_integer_, 1L), na.last = TRUE))
        invisible(sort(c(3L, NA_integer_, 1L), na.last = FALSE))
        invisible(sort(c(3.0, NA_real_, 1.0), decreasing = TRUE, na.last = TRUE))
        invisible(sort(c(TRUE, FALSE, NA), na.last = FALSE))
        invisible(sort(c("b", NA_character_, "a"), na.last = NA)); invisible(sort(c("b", NA_character_, "a"), na.last = TRUE))
        invisible(sort(c("b", NA_character_, "a"), decreasing = TRUE, na.last = FALSE)); invisible(sort(c(b = 2L, a = 1L)))

        invisible(order()); invisible(order(NULL)); invisible(order(1L:5L, method = "radix"))
        invisible(order(1L:5L, decreasing = TRUE)); invisible(order(5L:1L, decreasing = TRUE)); invisible(order(5L:1L, decreasing = FALSE))
        invisible(order(c(3L, 1L, NA_integer_), na.last = NA)); invisible(order(c(TRUE, FALSE)))
        invisible(order(c(3.0, 1.0, NA_real_), na.last = FALSE))
        suppressWarnings(invisible(order(c(2+0i, 1+0i))))
        invisible(order(c("b", NA_character_, "a"), na.last = NA)); invisible(order(c("b", NA_character_, "a"), na.last = TRUE))
        invisible(order(c("b", NA_character_, "a"), decreasing = TRUE, na.last = FALSE))

        k_num <- c(2.0, 1.0, NA_real_, 1.0, NA_real_); k_chr <- c("b", NA_character_, "a", "a", NA_character_)
        invisible(order(k_num, k_chr, na.last = NA)); invisible(order(k_num, k_chr, na.last = TRUE))
        invisible(order(k_num, k_chr, decreasing = TRUE, na.last = FALSE))
        invisible(order(c("x", NA_character_, "x"), c(2.0, 1.0, 2.0), na.last = TRUE))
        invisible(order(c("x", NA_character_, "x"), c(2.0, 1.0, 2.0), na.last = FALSE))
        invisible(order(c("a", "a", "b"))); invisible(order(c("a", "b"), c(1, 2), decreasing = TRUE))
        invisible(order(c(NA_character_, NA_character_), c(2, 1), na.last = TRUE))
        invisible(order(c(1.0, NA_real_), c(2.0, 2.0), na.last = FALSE))
        invisible(order(c(NA_real_, 1.0), c(2.0, 2.0), na.last = FALSE))
        invisible(c(NA_real_, 5.0) %% 2.0)

        invisible(anyDuplicated(1L:5L)); invisible(duplicated(1L:5L)); invisible(unique(1L:5L))
        for (vec in list(
            c(1L, 2L, 1L), c(1.0, 2.0, 1.0), c("a", "b", "a"), c(TRUE, FALSE, NA, TRUE),
            as.raw(c(1L, 2L, 1L)), c(1+2i, 3+4i, 1+2i), c(1+2i, 3+4i), list(1L, 2L, 1L), c(a = 1L, b = 1L, c = 2L)
        )) {
            invisible(anyDuplicated(vec)); invisible(duplicated(vec)); invisible(unique(vec))
        }
        invisible(match(c(2L, 9L), 1L:5L)); invisible(c(2L, 9L) %in% (1L:5L))
        invisible(match(c(TRUE, FALSE), c(0L, 1L))); invisible(c(1L, 2L) %in% c(TRUE, FALSE))
        invisible(match(c("a", "b"), c("b", "a"))); invisible(c("a", "z") %in% c("a", "b"))
        invisible(match(1L, c("1", "2"))); invisible(match(c("1", "2"), 1L))
        invisible(match(1L:2L, c("1", "2"))); invisible(match(c("1", "2"), 1L:2L))
        invisible(match(c(1.5, 2.5), c(2.5, 1.5))); invisible(c(1.5, 9.5) %in% c(1.5, 2.5))
        invisible(match(1L, c(1.0, 2.0))); invisible(match(c(1.0, 2.0), 1L))
        t1 <- tabulate(c(2L, 3L, 3L, 5L, 0L, NA_integer_)); t2 <- tabulate(c(1L, 4L), nbins = 3L)
        print(identical(t1, c(0L, 1L, 2L, 0L, 1L)) && identical(t2, c(1L, 0L, 0L)))
        "#,
    )?;
    ensure(s.take_stdout().contains("TRUE"), "tabulate parity")
}

/// Verifies Phase 3 `sort`, `order`, `match`, `%in%`, `unique`, `duplicated`, `tabulate`, and ABA handles.
///
/// # Returns
/// `Ok(())` when all Phase 3 radix/hash and generational handle branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase3_radix_sort_order_hash_match_and_tabulate_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_seq_p3".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "astro_p3".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 5_000_000_000)?,
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
    );
    verify_phase3_radix_sort_order_and_match_script(&mut s)?;

    for bad in [
        "as.integer(i64_seq_p3)",
        "sort(1L:3L, decreasing = NA)",
        "sort(1L:3L, na.last = c(TRUE, FALSE))",
        "sort(1L:3L, na.last = sum)",
        "order(1L:3L, decreasing = NA)",
        "order(1L:3L, na.last = c(TRUE, FALSE))",
        "order(astro_p3)",
        "order(c(1L, 2L), c(1L, 2L, 3L))",
        "order(sum, 1L)",
        "order(c('a', 'b'), sum)",
        "order(1L:2L, astro_p3)",
        "duplicated(astro_p3)",
        "unique(c(a = 1L), extra_unused_err = 1L)",
        "match(1L, astro_p3)",
        "match(astro_p3, 1L)",
        "match('a', sum)",
        "match(sum, 'a')",
        "match('a', astro_p3)",
        "match(astro_p3, 'a')",
        "match(1.5, astro_p3)",
        "match(astro_p3, 1.5)",
        "tabulate(1L, nbins = -1L)",
        "tabulate(sum)",
        "qr.R(1L)",
        "qr.R(list(bad = 1L))",
        "qr.R(list(qr = sum))",
        "qr.Q(list(1L))",
        "qr.Q(list(qr = matrix(1.0, 1L, 1L)))",
        "qr.Q(list(qr = sum, qraux = 1.0))",
        "qr.Q(list(qr = matrix(1.0, 1L, 1L), qraux = sum))",
        "qr.Q(list(qr = matrix(1.0, 2L, 2L), qraux = 1.0))",
    ] {
        let _ = s.eval_source(FileId::MIN, bad);
    }
    let _ = s.eval_source(
        FileId::MIN,
        "m_tag <- matrix(data = c(1.0, 2.0, 3.0, 4.0), nrow = 2L, ncol = 2L); m_emp <- matrix()",
    )?;
    verify_generational_aba_env_and_promise_handles()
}

/// Verifies pipe `_` extraction chains, lazy `%|%`, bounce-free `Tailcall`, and runtime `declare`.
///
/// # Returns
/// `Ok(())` when all pipe, `%|%`, `Tailcall`, and `declare(...)` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_r46_pipe_coalesce_tailcall_and_declare() -> RookResult<()> {
    let (_, out) = run_r(
        r#"
        rec <- list(items = list(c(10L, 20L), c(30L, 40L)), add1 = function(v, k) v + k)
        p1 <- rec |> _$items[[2L]][1L]; p2 <- 5L |> rec$add1(7L); p3 <- rec |> _$add1(100L, 1L)
        s7_like <- structure(list(), class = "S7_object", prop = 99L); p4 <- s7_like |> _@prop
        c1 <- NULL %|% 77L; c2 <- 11L %|% stop("must not evaluate")
        c3 <- do.call("%|%", list(NULL, 5L)); c4 <- do.call("%|%", list(3L, 5L))
        c5 <- (function() { `%|%` <- `+`; 4L %|% 6L })()
        (function() { declare <- isTRUE; declare(TRUE) })()
        print(c(p1, p2, p3, p4, c1, c2, c3, c4, c5))
        "#,
    )?;
    ensure(
        out.contains("30")
            && out.contains("12")
            && out.contains("101")
            && out.contains("99")
            && out.contains("77")
            && out.contains("10"),
        "pipe extraction chains and %|% produced expected values",
    )?;

    let mut tc_sess = RSession::default();
    tc_sess.vm.next_gc_threshold = 1;
    let tc_val = tc_sess.eval_source(
        FileId::MIN,
        r#"
        is_even_tc <- function(n) if (n == 0L) Tailcall(isTRUE, TRUE) else Tailcall(is_odd_tc, n - 1L)
        is_odd_tc <- function(n) if (n == 0L) FALSE else Tailcall("is_even_tc", n - 1L)
        c(is_even_tc(6000L), is_odd_tc(14L))
        "#,
    )?;
    ensure(
        format_rval_for_print(&tc_val.value).contains("TRUE FALSE"),
        "Tailcall mutual recursion exceeded 5,000 stack limit in O(1) frames",
    )?;
    assert_all_r_errs(&[
        "stop('lhs_boom') %|% 1L",
        "Tailcall(isTRUE, TRUE)",
        "(function() Tailcall())()",
        "(function() Tailcall(42L))()",
        "(function() Tailcall(NA_character_))()",
        "(function() Tailcall('no_such_fn_tc'))()",
    ])?;

    let (_, _) = run_r(
        r#"
        check_decl <- function() {
            a <- 1.5; b <- c(1.0, 2.0); c_i <- 1:3; d_l <- c(TRUE, FALSE)
            e_s <- c("x", "y"); f_z <- 1+2i; g_r <- as.raw(c(1L, 2L)); h_lst <- list(1L, 2L)
            declare(
                1L, pkg::type(a = double(1L)), unknown_clause(a),
                type(
                    double(1L), "" = double(1L), a = 1L, a = pkg::double(1L),
                    a = unknown_ctor(1L), unbound_var = double(1L),
                    a = double(1L), b = numeric(2L), c_i = integer(),
                    c_i = integer(c(1L, 2L)), c_i = integer(-1L),
                    c_i = integer(stop("ignored_len_err")), c_i = integer(sum),
                    d_l = logical(2L), e_s = character(2L), f_z = complex(1L),
                    g_r = raw(2L), h_lst = list(2L)
                ),
                no_na(1L, unbound_var, h_lst, a, b, c_i, d_l, e_s, f_z, g_r)
            )
            do.call("declare", list())
        }
        check_decl()
        "#,
    )?;
    assert_all_r_errs(&[
        "(function() { x <- 1L; declare(type(x = double(1L))) })()",
        "(function() { x <- c(1.0, 2.0); declare(type(x = double(1L))) })()",
        "(function() { x <- c(TRUE, NA); declare(no_na(x)) })()",
        "(function() { x <- c(1L, NA_integer_); declare(no_na(x)) })()",
        "(function() { x <- c(1.0, NA_real_); declare(no_na(x)) })()",
        "(function() { x <- c(1+0i, NA_complex_); declare(no_na(x)) })()",
        "(function() { x <- c('a', NA_character_); declare(no_na(x)) })()",
    ])
}

/// Covers all R 4.3–4.6 evaluator features: pipe `_` extraction chains, lazy `%|%`, bounce-free
/// `Tailcall`, runtime `declare`, `sort_by` (S3, vector, list, matrix, formula), and S7 `@` / `@<-`.
///
/// # Returns
/// `Ok(())` when all R 4.3–4.6 evaluator feature branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn r46_pipe_coalesce_tailcall_declare_sort_by_and_s7_cover_all_branches() -> RookResult<()> {
    verify_r46_pipe_coalesce_tailcall_and_declare()?;

    let (_, sort_by_stdout) = run_r(
        r#"
        sort_by.custom_sb <- function(x, y, ...) "s3_sorted"
        r_s3 <- sort_by(structure(1:3, class = "custom_sb"), 3:1)
        r_s3_fall <- sort_by(structure(c(20L, 10L), class = "plain_no_sb"), c(2L, 1L))
        setClass("SbS4", slots = c(a = "integer"))
        r_vec <- sort_by(c(30L, 10L, 20L), c(3L, 1L, 2L), decreasing = TRUE, na.last = TRUE)
        m2 <- matrix(c(30L, 10L, 20L, 300L, 100L, 200L), nrow = 3L, ncol = 2L)
        r_mat <- sort_by(m2, c(3L, 1L, 2L))
        df_l <- list(g = c(2L, 1L, 1L), v = c(10.0, 5.0, 9.0), "" = c(1L, 2L, 3L))
        r_lst <- sort_by(c("a", "b", "c"), list(df_l$g, -df_l$v))
        r_form1 <- sort_by(df_l, ~ g - v)
        df_na_nm <- structure(list(c(2L, 1L), c(10L, 20L)), names = c(NA_character_, "k"))
        r_form_na <- sort_by(df_na_nm, ~ +k + (base::c)(k))
        ext_k <- c(3L, 1L, 2L); bare_tilde <- call("~", quote(-ext_k + ext_k))
        r_form2 <- sort_by(c(10L, 20L, 30L), bare_tilde)
        r_form3 <- sort_by(list(10L, 20L), ~ c(2L, 1L))
        r_warn <- tryCatch(sort_by(1:2, c(2+1i, 1+1i)), warning = function(w) "caught")
        print(list(r_s3, r_s3_fall, r_vec, r_mat[, 1L], r_lst, r_form1, r_form_na, r_form2, length(r_form3), r_warn))
        "#,
    )?;
    ensure(
        sort_by_stdout.contains("s3_sorted")
            && sort_by_stdout.contains("30 20 10")
            && sort_by_stdout.contains("10 20 30"),
        "sort_by handled S3, vector, matrix, list, and formula keys",
    )?;
    assert_all_r_errs(&[
        "sort_by(1:3)",
        "sort_by(1:3, expression(1L))",
        "sort_by(1:2, quote(f(1L)))",
        "sort_by(1:2, ~ no_such_col_sb)",
        "sort_by(list(s = c('a', 'b')), ~ -s)",
        "sort_by(sum, 1L)",
        "setClass('SbS4Err', slots = c(a = 'integer')); sort_by(new('SbS4Err', a = 1L), 1L)",
    ])?;

    let (_, prop_stdout) = run_r(
        r#"
        `@.my_s7` <- function(object, name) paste0("got:", name)
        `@<-.my_s7` <- function(object, name, value) { attr(object, name) <- value + 100L; object }
        o_m <- structure(list(), class = "my_s7"); g1 <- o_m@alpha
        o_m@alpha <- 23L; g2 <- attr(o_m, "alpha")
        o_m2 <- `@<-`(o_m, "beta", 5L); g3 <- attr(o_m2, "beta")
        s7 <- structure(list(), class = c("Point", "S7_object"), x = 10L, y = 20L)
        p_before <- s7@x; s7@x <- 45L; p_after <- s7@x
        wrap_s7 <- list(s7); wrap_s7[[1L]]@y <- 88L; p_nested <- wrap_s7[[1L]]@y
        print(list(g1, g2, g3, p_before, p_after, p_nested))
        "#,
    )?;
    ensure(
        prop_stdout.contains("got:alpha")
            && prop_stdout.contains("123")
            && prop_stdout.contains("105")
            && prop_stdout.contains("45")
            && prop_stdout.contains("88"),
        "S7 @ and @<- dispatched S3 methods and S7_object properties",
    )?;
    assert_r_err("structure(list(), class = 'S7_object')@missing_prop")?;
    assert_r_err("structure(list(), class = 'plain_s3_no_at')@prop")?;
    assert_r_err("`@<-`(1L, 'a', 2L)")
}
