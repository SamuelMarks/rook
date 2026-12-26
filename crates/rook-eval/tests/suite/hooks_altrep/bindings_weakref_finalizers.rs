// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 9.2 active bindings (`makeActiveBinding`, `bindingIsActive`), environment and binding
//! locks (`lockEnvironment`, `lockBinding`, `unlockBinding`), ephemeron `WeakRef`s, first-class
//! `ExternalPtr`s, and deterministic post-sweep / `onexit` `reg.finalizer` tests.

use super::{C_EXTPTR_FIN_CALLS, assert_session_errs, make_test_extptr_kernel};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::{
    RSession,
    hooks_srcref::{extract_binding_sym_arg, extract_env_arg, parse_nonneg_u64_len},
    value::RVal,
    vm::Vm,
};
use rook_rt::ForeignCallable;
use std::sync::atomic::Ordering;

/// Verifies active bindings (`<-`, `<<-`, `$`, `[[`, `[<-`, lexical fast-plan upvalues) and locks.
///
/// # Arguments
/// * `s` - Active [`RSession`] in which binding and lock fixtures are created.
///
/// # Returns
/// `Ok(())` when all active-binding and environment/binding lock assertions pass.
///
/// # Errors
/// Propagates evaluation failures.
fn verify_active_bindings_and_env_locks(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        backing_store <- c(10L, 20L); read_hits <- 0L; write_hits <- 0L
        makeActiveBinding("act_v", function(v) {
            if (missing(v)) { read_hits <<- read_hits + 1L; backing_store }
            else { write_hits <<- write_hits + 1L; backing_store <<- v }
        }, .GlobalEnv)
        stopifnot(bindingIsActive("act_v", .GlobalEnv), identical(act_v, c(10L, 20L)), read_hits == 1L)
        act_v <- c(30L, 40L)
        stopifnot(write_hits == 1L, identical(backing_store, c(30L, 40L)))
        act_v[2L] <- 99L
        stopifnot(identical(act_v, c(30L, 99L)))

        make_outer_active <- function() {
            hidden <- 5L
            makeActiveBinding("up_act", function(v) {
                if (missing(v)) hidden * 2L else hidden <<- v
            }, environment())
            list(get_fn = function() up_act + 1L, set_fn = function(nv) { up_act <<- nv; up_act })
        }
        pair <- make_outer_active()
        stopifnot(pair$get_fn() == 11L, pair$set_fn(20L) == 40L, pair$get_fn() == 41L)

        e_act <- new.env(parent = emptyenv()); e_state <- 1L
        makeActiveBinding(quote(k), function(v) if (missing(v)) e_state else e_state <<- v, e_act)
        stopifnot(e_act$k == 1L, e_act[["k"]] == 1L)
        e_act$k <- 7L; stopifnot(e_state == 7L)
        e_act[["k"]] <- 9L; stopifnot(e_state == 9L)
        makeActiveBinding("k", function(v) 123L, e_act); stopifnot(e_act$k == 123L)

        e_lock <- new.env(parent = emptyenv()); e_lock$a <- 10L; e_lock$b <- 20L
        stopifnot(!environmentIsLocked(e_lock), !bindingIsLocked("a", e_lock), !bindingIsActive("a", e_lock))
        lockBinding("a", e_lock); stopifnot(bindingIsLocked("a", e_lock))
        unlockBinding("a", e_lock); stopifnot(!bindingIsLocked("a", e_lock))
        e_lock$a <- 15L; lockBinding("a", e_lock)
        lockEnvironment(e_lock, bindings = FALSE)
        stopifnot(environmentIsLocked(e_lock), bindingIsLocked("a", e_lock), !bindingIsLocked("b", e_lock))
        e_lock$b <- 25L; stopifnot(e_lock$b == 25L)

        e_lock_all <- new.env(parent = emptyenv()); e_lock_all$x <- 1L
        makeActiveBinding("ax", function(v) 2L, e_lock_all)
        lockEnvironment(e_lock_all, bindings = TRUE)
        stopifnot(bindingIsLocked("x", e_lock_all), bindingIsLocked("ax", e_lock_all))
        "#,
    )?;
    Ok(())
}

/// Verifies ephemeron `WeakRef` collection, post-sweep `reg.finalizer`, and `onexit = TRUE` registration.
///
/// # Arguments
/// * `s` - Active [`RSession`] with `make_test_extptr` registered.
///
/// # Returns
/// `Ok(())` when ephemeron weakrefs sweep and `onexit = TRUE` finalizers are armed.
///
/// # Errors
/// Propagates evaluation failures.
fn verify_ephemeron_weakrefs_and_finalizers(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        fin_log <- character(0L)
        {
            ep_live <- .Call("make_test_extptr")
            stopifnot(typeof(ep_live) == "externalptr", class(ep_live) == "externalptr")
            attr(ep_live, "note") <- "tagged_ep"
            stopifnot(attr(ep_live, "note") == "tagged_ep")

            key_env <- new.env(parent = emptyenv()); key_env$tag <- "ephem_key"
            val_env <- new.env(parent = emptyenv()); val_env$backref <- key_env
            wr <- .rook_make_weakref(
                key_env, val_env,
                function(k) { fin_log <<- c(fin_log, paste0("wr:", k$tag)) },
                FALSE
            )
            stopifnot(
                typeof(wr) == "weakref",
                identical(.rook_weakref_key(wr)$tag, "ephem_key"),
                identical(.rook_weakref_value(wr)$backref$tag, "ephem_key")
            )

            reg.finalizer(key_env, function(e) { fin_log <<- c(fin_log, paste0("env:", e$tag)) }, onexit = FALSE)
            reg.finalizer(ep_live, function(p) { fin_log <<- c(fin_log, paste0("ep:", attr(p, "note"))) }, onexit = FALSE)
            rm("key_env", "val_env", "ep_live")
        }
        gc_mat <- gc(verbose = FALSE, reset = FALSE, full = TRUE)
        stopifnot(
            is.matrix(gc_mat), is.null(.rook_weakref_key(wr)), is.null(.rook_weakref_value(wr)),
            "wr:ephem_key" %in% fin_log, "env:ephem_key" %in% fin_log, "ep:tagged_ep" %in% fin_log
        )

        wr_null <- .rook_make_weakref(NULL, 42L)
        stopifnot(is.null(.rook_weakref_key(wr_null)), is.null(.rook_weakref_value(wr_null)))

        exit_env <- new.env(parent = emptyenv())
        exit_ep <- .Call("make_test_extptr")
        reg.finalizer(exit_env, function(e) cat("EXIT_ENV\n"), onexit = TRUE)
        reg.finalizer(exit_ep, function(p) cat("EXIT_EP\n"), onexit = TRUE)
        exit_wr <- .rook_make_weakref(exit_env, 1L, function(e) cat("EXIT_WR\n"), TRUE)
        "#,
    )?;
    Ok(())
}

/// Exercises Phase 9.2 active bindings, environment/binding locks, ephemeron weak references,
/// first-class `ExternalPtr`s, and post-sweep / `onexit` `reg.finalizer` callbacks.
///
/// # Returns
/// `Ok(())` when all Phase 9.2 binding, lock, weakref, and finalizer assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn phase9_2_active_locked_bindings_weakrefs_extptrs_and_finalizers() -> RookResult<()> {
    C_EXTPTR_FIN_CALLS.store(0, Ordering::Relaxed);
    ensure(
        extract_binding_sym_arg(None).is_err()
            && extract_binding_sym_arg(Some(&RVal::Symbol(String::new()))).is_err()
            && extract_binding_sym_arg(Some(&RVal::Symbol("ok_sym".to_owned())))? == "ok_sym"
            && extract_binding_sym_arg(Some(&RVal::scalar_int(RInteger::ONE))).is_err()
            && extract_binding_sym_arg(Some(&RVal::scalar_str(""))).is_err()
            && extract_env_arg(None, None).is_err()
            && extract_env_arg(Some(&RVal::MissingArg), Some(Vm::GLOBAL_ENV))? == Vm::GLOBAL_ENV
            && extract_env_arg(Some(&RVal::Null), None).is_err()
            && parse_nonneg_u64_len(&RVal::dbl_vec(Vec::new())).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::NA)).is_err()
            && parse_nonneg_u64_len(&RVal::scalar_dbl(RDouble::from_f64(-1.0))).is_err(),
        "hooks_srcref argument validation helpers cover all error branches",
    )?;

    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "make_test_extptr",
        None,
        make_test_extptr_kernel,
    ));
    verify_active_bindings_and_env_locks(&mut s)?;
    verify_ephemeron_weakrefs_and_finalizers(&mut s)?;

    ensure(
        C_EXTPTR_FIN_CALLS.load(Ordering::Relaxed) == 1,
        "ep_live C finalizer ran post-sweep after R finalizer completed",
    )?;

    assert_session_errs(
        &mut s,
        &[
            "makeActiveBinding('x', 123L, .GlobalEnv)",
            "makeActiveBinding('backing_store', function() 1L, .GlobalEnv)",
            "makeActiveBinding('ax', function() 9L, e_lock_all)",
            "makeActiveBinding('new_k', function() 9L, e_lock)",
            "bindingIsActive('no_such_sym', e_lock)",
            "lockBinding('no_such_sym', e_lock)",
            "bindingIsLocked('no_such_sym', e_lock)",
            "e_lock$a <- 99L",
            "e_lock$brand_new <- 1L",
            "rm('b', envir = e_lock)",
            "rm('a', envir = e_lock_all)",
            "reg.finalizer(new.env(), 123L)",
            "reg.finalizer(.GlobalEnv, function(e) NULL)",
            "reg.finalizer(42L, function(e) NULL)",
            ".rook_make_weakref(.GlobalEnv)",
            ".rook_make_weakref(42L)",
            ".rook_make_weakref(new.env(), NULL, 123L)",
            ".rook_weakref_key(42L)",
            ".rook_weakref_value(42L)",
        ],
    )?;

    s.shutdown();
    let out = s.take_stdout();
    ensure(
        out.contains("EXIT_ENV")
            && out.contains("EXIT_EP")
            && out.contains("EXIT_WR")
            && C_EXTPTR_FIN_CALLS.load(Ordering::Relaxed) == 2,
        "RSession::shutdown runs all onexit=TRUE R and C finalizers deterministically",
    )
}

/// Runs active-binding callable lookup, environment RDS round-trip, and live ephemeron propagation.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all active-binding, serialization, and live-ephemeron checks pass.
///
/// # Errors
/// Propagates evaluation failures.
fn verify_exhaustive_env_hooks_and_live_ephemerons(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        e_sub <- new.env(parent = baseenv()); e_sub$present <- 10L
        attr(e_sub, "eat") <- 99L; class(e_sub) <- "my_e"
        e_sub <- unclass(e_sub); let_b <- unclass(emptyenv()); attr(e_sub, "eat") <- NULL
        stopifnot(is.null(e_sub[["missing_k"]]), !is.object(e_sub), is.environment(let_b))

        makeActiveBinding("ab_lk", function() 1L, e_sub)
        lockBinding("ab_lk", e_sub); unlockBinding("ab_lk", e_sub)
        makeActiveBinding("ab_lk", function() 2L, e_sub)
        makeActiveBinding("act_fn", function() function(z) z + 10L, e_sub)
        makeActiveBinding("c", function() 42L, e_sub)
        makeActiveBinding("act_set_err", function(v) if (missing(v)) 1L else stop("set_boom"), e_sub)
        lock_tmp <- new.env(parent = emptyenv()); lockEnvironment(lock_tmp)
        stopifnot(
            environmentIsLocked(lock_tmp),
            bindingIsLocked("rnorm", asNamespace("stats")),
            evalq(act_fn(5L), e_sub) == 15L,
            identical(evalq(c(1L, 2L), e_sub), c(1L, 2L)),
            is.function(eval(call("function", pairlist(), 1L, NULL)))
        )

        attr(e_sub, "meta") <- "saved_env_attr"
        raw_env_rds <- serialize(e_sub, NULL)
        restored_e <- unserialize(raw_env_rds)
        raw_bad_env_rds <- serialize(bad_env, NULL)
        stopifnot(restored_e$ab_lk == 2L, attr(restored_e, "meta") == "saved_env_attr", length(raw_bad_env_rds) > 0L)

        live_k <- new.env(parent = emptyenv())
        ephem_only <- new.env(parent = emptyenv()); ephem_only$marker <- 777L
        wr_ephem_live <- .rook_make_weakref(live_k, ephem_only)
        wr_live_null <- .rook_make_weakref(live_k, NULL)
        rm("ephem_only")

        ep_wk <- .Call("make_plain_extptr"); attr(ep_wk, "ep_tag") <- "alive_then_dead"
        ep_dup_list <- list(ep_wk, ep_wk); ep_fin_seen <- ""
        wr_ep <- .rook_make_weakref(ep_wk, 123L, function(p) { ep_fin_seen <<- attr(p, "ep_tag") }, FALSE)
        dead_nofin <- new.env(parent = emptyenv())
        wr_nofin <- .rook_make_weakref(dead_nofin, 1L, NULL, FALSE); rm("dead_nofin")

        options(keep.source = TRUE)
        live_fin_env <- new.env(parent = emptyenv()); live_fin_ep <- .Call("make_plain_extptr")
        reg.finalizer(live_fin_env, function(e) NULL); reg.finalizer(live_fin_ep, function(p) NULL)
        eval(parse(text = "(function(...) do.call(gc, list()))(1L)", keep.source = TRUE))
        def_alt_fn <- function(first_arg, second_arg) first_arg
        stopifnot(
            length(def_alt_fn(cr_int)) == 4L,
            .rook_weakref_value(wr_ephem_live)$marker == 777L,
            is.null(.rook_weakref_value(wr_live_null)),
            .rook_weakref_value(wr_ep) == 123L,
            is.null(.rook_weakref_key(wr_nofin))
        )
        rm("ep_wk", "ep_dup_list"); gc(); gc()
        stopifnot(ep_fin_seen == "alive_then_dead", is.null(.rook_weakref_key(wr_ep)))
        "#,
    )?;
    Ok(())
}

/// Runs auto-GC threshold unwind, throwing finalizer propagation, and `rds_env_hook_attr` setup.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all GC threshold, throwing finalizer, and `refhook` setup checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
pub(super) fn verify_phase9_exhaustive_hooks_weakrefs_and_gc(s: &mut RSession) -> RookResult<()> {
    verify_exhaustive_env_hooks_and_live_ephemerons(s)?;
    Ok(())
}

/// Exercises automatic GC threshold unwinds, throwing finalizer propagation, and `rds_env_hook_attr`.
///
/// # Arguments
/// * `s` - Active Phase 9 exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when all pending/throwing finalizer and `rds_env_hook_attr` fixtures succeed.
///
/// # Errors
/// Propagates evaluation or assertion failures.
pub(super) fn verify_phase9_auto_gc_and_throwing_finalizers(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        auto_gc_hits <- 0L
        bump_auto_gc <- function(e) { auto_gc_hits <<- auto_gc_hits + 1L }
        arm_dying_fin <- function() {
            d <- new.env(parent = emptyenv())
            reg.finalizer(d, bump_auto_gc)
            rm("d")
            NULL
        }
        arm_dying_fin()
        "#,
    )?;
    s.vm.next_gc_threshold = 1;
    ensure(
        s.eval_source(FileId::MIN, "(function(...) stop('unwind_at_gc'))()")
            .is_err(),
        "closure error unwind with next_gc_threshold=1 queues pending finalizer without draining on Err",
    )?;
    s.vm.collect_garbage(&[]);
    let _ = s.eval_source(FileId::MIN, "arm_dying_fin()")?;
    s.vm.next_gc_threshold = 1;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        ret_alt <- (function(...) {
            a <- .rook_constant_rep(1L, 3L); attr(a, "ca") <- 1L; a
        })()
        stopifnot(auto_gc_hits >= 2L)
        d_throw1 <- new.env(parent = emptyenv())
        reg.finalizer(d_throw1, function(e) stop("gc_fin_boom"))
        rm("d_throw1")
        "#,
    )?;
    ensure(
        s.eval_source(FileId::MIN, "gc()").is_err(),
        "throwing finalizer propagates through gc()",
    )?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        d_throw2 <- new.env(parent = emptyenv())
        reg.finalizer(d_throw2, function(e) stop("top_fin_boom"))
        rm("d_throw2")
        "#,
    )?;
    s.vm.collect_garbage(&[]);
    ensure(
        s.eval_source(FileId::MIN, "1L").is_err(),
        "throwing pending finalizer propagates at top of RSession::eval_source",
    )?;

    let rds_env_hook_attr = s
        .eval_source(
            FileId::MIN,
            r#"
            eh <- new.env(parent = emptyenv()); hk_target <- new.env(parent = emptyenv())
            attr(eh, "hk") <- hk_target
            serialize(eh, NULL, refhook = function(e) if (identical(e, hk_target)) "hk_key" else NULL)
            "#,
        )?
        .value;
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "rds_env_hook_attr".to_owned(),
        rds_env_hook_attr,
    );
    Ok(())
}
