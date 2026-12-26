// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Environment/promise free-list pools, `FastExecStack` pool cap, `max_recursion_depth`,
//! mark-sweep `collect_garbage` root traversal, and exhaustive Stage-1 VM/OOP/subset edge tests.

use super::assert_session_errs;
use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::vm::Vm;

/// Sets up S3/S4 definitions, lexical closures, `flow_may_retain_env` variants, and `...` promises.
///
/// # Arguments
/// * `s_gc` - GC test [`RSession`].
///
/// # Returns
/// `Ok(())` when all GC root fixtures evaluate cleanly.
///
/// # Errors
/// Propagates evaluation failures.
fn setup_mark_sweep_gc_root_fixtures(s_gc: &mut RSession) -> RookResult<()> {
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        setClass("GcPt", slots = c(x = "numeric"))
        setGeneric("gc_s4_gen", function(obj) standardGeneric("gc_s4_gen"))
        setMethod("gc_s4_gen", "GcPt", function(obj) obj@x)
        gc_s3_gen <- function(x) UseMethod("gc_s3_gen")
        gc_s3_impl <- function(x) { inner_dyn <- function(a = 1L, ...) a; inner_dyn() }
        registerS3method("gc_s3_gen", "gc_k", gc_s3_impl)

        make_adder <- function(k) function(v) v + k
        add10 <- make_adder(10L)

        ret_null <- function(x) NULL; ret_sym <- function(x) quote(abc); ret_bi <- function(x) sum
        ret_attr_vec <- function(x) structure(1L, custom_k = 9L)
        ret_attr_seq <- function(x) structure(1:4, custom_k = 9L)
        ret_env <- function(x) new.env(); ret_s4 <- function(x) new("GcPt", x = 3.0)
        invisible(ret_null(c(1L))); invisible(ret_sym(c(1L))); invisible(ret_bi(c(1L)))
        v_av <- ret_attr_vec(c(1L)); v_as <- ret_attr_seq(c(1L))
        v_ev <- ret_env(c(1L)); v_s4 <- ret_s4(c(1L))
        v_al <- structure(list(1L), custom_k = 9L); v_ac <- structure(quote(f(1L)), custom_k = 9L)
        invisible(gc_s4_gen(v_s4))

        dots_fwd <- function(...) list(environment(), (function(...) environment())(...))
        kept_dots <- dots_fwd(10L + 1L, 20L + 2L)
        dots_holder <- function(m_arg, p_eval, p_uneval, ...) { invisible(p_eval); environment() }
        kept_env <- dots_holder(, 1L + 2L, 3L + 4L, 5L, 6L)
    "#,
    )?;
    Ok(())
}

/// Triggers mark-sweep GC across active S3 frames, handlers, restarts, fast stacks, and promises.
///
/// # Arguments
/// * `s_gc` - GC test [`RSession`] initialized by [`setup_mark_sweep_gc_root_fixtures`].
///
/// # Returns
/// `Ok(())` when all mark-sweep GC triggers preserve live roots and sweep dead slots.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_mark_sweep_gc_across_active_flows(s_gc: &mut RSession) -> RookResult<()> {
    for snippet in [
        r#"
        force_under_eval <- function(p) p
        tryCatch(
            withCallingHandlers(
                withRestarts(force_under_eval(gc_s3_gen(structure(1L, class = "gc_k"))), gc_rst = function(z) z),
                warning = function(w) NULL
            ),
            error = function(e) 0L
        )
        "#,
        r#"
        withRestarts(
            {
                jmp_fn <- function(x) {
                    e_a <- new.env(); e_b <- new.env(); e_c <- new.env(); e_d <- new.env()
                    invokeRestart("gc_rst2", 42L)
                }
                jmp_fn(c(1L))
            },
            gc_rst2 = function(z) z
        )
        "#,
        r#"
        tryCatch(
            {
                throw_in_dyn <- function(x) {
                    e_a <- new.env(); e_b <- new.env(); e_c <- new.env(); e_d <- new.env()
                    stop("boom_gc")
                }
                throw_in_dyn(c(1L))
            },
            error = function(e) 99L
        )
        "#,
    ] {
        s_gc.vm.set_next_gc_threshold(4);
        let _ = s_gc.eval_source(FileId::MIN, snippet)?;
    }

    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        uncaught_gc <- function(x) {
            on.exit(1L); e1 <- new.env(); e2 <- new.env(); e3 <- new.env(); e4 <- new.env(); stop("uncaught_gc_err")
        }
        uncaught_gc(c(1L))
        "#,
    );

    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r"
        fp_with_gc <- function(n) {
            mk <- new.env
            10L + { e1 <- mk(parent = mk()); e2 <- mk(parent = mk()); 1L }
        }
        r_fpgc <- fp_with_gc(1L)
        print(add10(5L) == 15L && r_fpgc == 11L)
    ",
    )?;
    ensure(
        s_gc.take_stdout().contains("TRUE") && s_gc.vm.gc_collections() >= 2,
        "mark-sweep GC preserved live closures/envs while collecting dead frames and promises",
    )?;

    s_gc.vm.collect_garbage(&[]);
    let env_count = s_gc.vm.envs.len();
    s_gc.vm.set_next_gc_threshold(env_count.saturating_add(50));
    let _ = s_gc.eval_source(
        FileId::MIN,
        r"
        many_proms <- function(...) ...length()
        for (i in 1:20) {
            invisible(many_proms(a + 1L, b + 1L, c + 1L, d + 1L, e + 1L))
        }
    ",
    )?;
    Ok(())
}

/// Verifies `Vm` environment/promise free-list pools, `FastExecStack` pool cap, `recycle_ephemeral_env`,
/// `max_recursion_depth`, and mark-sweep `collect_garbage` across every root and `RVal` arm.
///
/// # Returns
/// `Ok(())` when all free-list, recursion limit, and GC root assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn env_and_promise_gc_pool_and_stack_limits_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    s.vm.recycle_ephemeral_env(Vm::GLOBAL_ENV);
    let tmp_eid = s.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    s.vm.recycle_ephemeral_env(tmp_eid);
    s.vm.recycle_ephemeral_env(tmp_eid);
    let reused_eid = s.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    ensure(
        reused_eid == tmp_eid,
        "alloc_env reuses recycled free_env_ids slot",
    )?;

    let _ = s.eval_source(
        FileId::MIN,
        r"
        nest_a <- function(n) if (n <= 0L) 1L else nest_b(n - 1L) + 1L
        nest_b <- function(n) if (n <= 0L) 1L else nest_a(n - 1L) + 1L
        print(nest_a(12L) == 13L)
    ",
    )?;
    ensure(
        s.take_stdout().contains("TRUE"),
        "nested fast stacks exceed pool cap cleanly",
    )?;

    let mut s_lim = RSession::default();
    s_lim.vm.set_max_recursion_depth(8);
    let dyn_err = s_lim.eval_source(
        FileId::MIN,
        "dyn_inf <- function(n, ...) dyn_inf(n + 1L) + 1L; dyn_inf(1L)",
    );
    ensure(
        matches!(dyn_err, Err(RookError::RecursionDepthExceeded { .. })),
        "dynamic closure recursion enforces max_recursion_depth",
    )?;

    let mut s_gc = RSession::default();
    setup_mark_sweep_gc_root_fixtures(&mut s_gc)?;
    verify_mark_sweep_gc_across_active_flows(&mut s_gc)
}

/// Evaluates exhaustive arithmetic, coercion, array, `builtins_ext`, and S3/S4 OOP edge scripts.
///
/// # Arguments
/// * `s` - Edge session built by [`super::build_exhaust_edge_session`].
///
/// # Returns
/// `Ok(())` when all Stage-1a scripts succeed.
///
/// # Errors
/// Propagates evaluation failures.
fn eval_exhaust_stage1_arith_arrays_and_oop(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        invisible((0+0i)^(1+1i)); invisible("a" == NA_character_); invisible((1+2i) == (2+2i))
        invisible(exp(1+2i)); invisible(abs(c(-3L, NA_integer_))); invisible(min(c("a", "b"))); invisible(max(c("a", "b")))
        suppressWarnings({
            invisible(as.integer(NULL)); invisible(as.double(NULL)); invisible(as.character(NULL)); invisible(as.list(NULL))
            invisible(as.integer(c("-2147483648", "Inf", "1e20"))); invisible(as.double("nan"))
        })
        invisible(as.character(quote(f(1L)))); invisible(c(quote(sym_a), 1L))
        invisible(c(list(1L), 1:2, raw(1L), TRUE, 1.5, 1+2i)); invisible(c(outer = c(inner = 1L)))
        invisible(1L + matrix(integer(0), 0L, 2L))
        invisible(c(is.logical(TRUE), is.double(1.5), is.complex(1+2i), is.character("a")))
        invisible(is.integer(1.5)); invisible(is.language(list(1L))); invisible(isFALSE(c(TRUE, FALSE)))
        invisible(is.na(NULL)); invisible(is.nan(NULL)); invisible(is.nan(TRUE)); invisible(is.nan(1L))
        invisible(is.nan(cplx_edge)); invisible(is.infinite(cplx_edge)); invisible(is.finite(cplx_edge))
        invisible(as.environment(list(1L, 2L))); invisible(as.environment(setNames(list(1L), "")))
        invisible(complex(real = 2.0)); invisible(complex(imaginary = 3.0)); invisible(complex(, 2.0, 3.0))
        invisible(pairlist(1L, 2L)); invisible(length(i64_small[1L])); invisible(length(astro))
        invisible(range(c(3L, 1L, 5L))); invisible(unname(NULL)); invisible(nrow(1:3))
        invisible(rownames(matrix(1:4, 2L, 2L))); invisible(attributes(matrix(1:4, 2L, 2L)))
        invisible(structure(tag = 1L, .Data = 10L, 99L)); invisible(class(empty_cls)); invisible(oldClass(empty_cls))
        invisible(unclass(sum)); invisible(conditionMessage(msg_oob_list))

        invisible(matrix(1:4, nrow = 2L)); invisible(t(1:3))
        invisible(drop(matrix(1:2, 1L, 2L, dimnames = list("r1", c("c1", "c2")))))
        invisible(matrix(1:4, 2L, 2L, dimnames = list(NULL, c("c1", "c2"))) %*% matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL)))
        invisible(tcrossprod(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(tcrossprod(matrix(1:4, 2L, 2L, dimnames = list(NULL, c("c1", "c2")))))
        invisible(crossprod(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(c(1, 2) %x% matrix(1:4, 2L, 2L))
        invisible(rowSums(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(colSums(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(diag(1:2, ncol = 2L)); invisible(diag(3L, nrow = 2L))
        invisible(seq(5, 1)); invisible(seq(1, 5, by = 1L)); invisible(seq(from = 1L, by = 2L, length.out = 3L))
        invisible(rep_len(1:2, 0L)); invisible(unlist(1:3, use.names = FALSE)); invisible(unlist(expression(1L), use.names = FALSE))
        invisible(order(c(NA_character_, NA_character_, "a"))); invisible(order(c(NA_real_, NA_real_, 1.0)))
        invisible(paste0("a", sep = "-", NULL)); invisible(paste())
        invisible(tryCatch(sprintf("trail%", 1L), error = function(e) NULL))
        invisible(substring(text = "abcdef", first = 2L, last = 4L)); invisible(aperm(matrix(1:4, 2L, 2L), c(2L, 1L)))
        invisible(do.call(sum, list(1L, 2L), envir = globalenv()))
        invisible(match.call(function(a, b, ...) a, quote(f(b = 2L, 1L, 3L, 4L)), expand.dots = FALSE))
        invisible(match.call(function(a, b) a, quote(f(1L)))); invisible(match.call(function(...) 1L, quote(f())))
        invisible((function() parent.frame(99L))()); invisible(environment(function() 1L))
        invisible((function() { loc_v <- 9L; ls() })()); rm("nonexistent_rm_sym", envir = bad_env)
        invisible(names(bad_env)); delayedAssign("da_bad", 1L, bad_env, bad_env)
        delayedAssign("da_pos", 2L, globalenv(), globalenv()); delayedAssign("da_extra", 3L, 1L, 2L, 3L)
        "#,
    )?;
    Ok(())
}

/// Evaluates exhaustive OOP, `identical`/`all.equal`, subset, subassign, and VM special-form scripts.
///
/// # Arguments
/// Evaluates S4 inheritance, `identical`, and `all.equal` Stage-1b scripts on `s`.
///
/// # Arguments
/// * `s` - Edge session continuing from [`eval_exhaust_stage1_arith_arrays_and_oop`].
///
/// # Returns
/// `Ok(())` when all S4 and structural-comparison Stage-1b checks succeed.
///
/// # Errors
/// Propagates evaluation failures.
fn eval_exhaust_stage1_s4_and_identical(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        setClass("S4Base", slots = c(x = "numeric")); setClass("S4Derived", contains = "S4Base")
        d_obj <- new("S4Derived", x = 2.5)
        invisible(inherits(d_obj, "S4Base", which = TRUE)); invisible(inherits(d_obj, "S4Base", which = FALSE))
        setGeneric("s4_ord", function(x) standardGeneric("s4_ord"))
        setMethod("s4_ord", "numeric", function(x) 1L); setMethod("s4_ord", "ANY", function(x) 2L)
        invisible(s4_ord(1.5))
        setClass("S4NoSlotNames", slots = "numeric")
        setClass("S4NaSlotNames", slots = setNames(c("numeric", NA_character_), c("a", NA_character_)))
        setGeneric("s4_prim_gen", sum); setMethod("s4_ord", c(other = "numeric"), function(x) 3L)
        invisible(new(x = 1.0, Class = "S4Base", 99L))
        g_gl <- eval(quote(function(x) UseMethod("g_gl")), new.env(parent = baseenv()))
        g_gl.default <- function(...) 10L; g_gl.c1 <- function(x, ...) NextMethod("g_gl", 99L); g_gl.c2 <- function(x, ...) 20L
        invisible(g_gl(structure(1L, class = c("c1", "c2")))); invisible((function(...) UseMethod("g_gl"))(1L))
        invisible((function() UseMethod("g_gl"))()); invisible(g_gl(empty_cls))
        invisible(sqrt(structure(4.0, class = "no_math_s3"))); invisible(length(d_obj))
        invisible(length(structure(1L, class = "no_len_s3"))); invisible(sum(na.rm = TRUE))

        invisible(identical(seq.int(1L, 5L, 2L), seq.int(1L, 5L, 1L))); invisible(identical(2L:4L, 1L:3L))
        invisible(identical(1:3, c(1.0, 2.0, 3.0))); invisible(identical(c(1.0, 2.0), c(1.0)))
        invisible(identical(c(NA_real_), c(0/0))); invisible(identical(c(0/0), c(1.0))); invisible(identical(c(1.0), c(NA_real_)))
        invisible(identical(as.pairlist(list(1L)), list(1L))); invisible(identical(expression(1L), list(1L)))
        invisible(identical(list(1L), list(1L, 2L))); invisible(identical(list(1L), list(2L)))
        invisible(identical(quote(f(1L)), quote(g(1L)))); invisible(identical(quote(f(1L)), quote(f(1L, 2L))))
        invisible(identical(quote(f(a = 1L)), quote(f(b = 1L)))); invisible(identical(quote(f(a = 1L)), quote(f(a = 2L))))
        invisible(identical(d_obj, new("S4NoSlotNames")))
        setClass("S4Two", slots = c(x = "numeric", y = "numeric")); invisible(identical(d_obj, new("S4Two")))
        invisible(identical(sum, mean)); invisible(identical(matrix(1:4, 2L, 2L), matrix(1:4, 1L, 4L)))
        invisible(identical(matrix(1:4, 2L, 2L, dimnames = list(c("a", "b"), NULL)), matrix(1:4, 2L, 2L)))
        invisible(identical(structure(1L, class = "c1"), structure(1L, class = "c2")))
        invisible(identical(structure(1L, k = 1L), structure(1L, k = 1L, m = 2L)))
        invisible(all.equal(c(1.0, 2.0), c(1.0))); invisible(all.equal(c(NA_real_), c(1.0)))
        invisible(all.equal(c(0/0), c(1.0))); invisible(all.equal(c(1.0), c(NA_real_)))
        "#,
    )?;
    Ok(())
}

/// Evaluates subsetting, subassignment, NSE, and VM-special Stage-1b scripts on `s`.
///
/// # Arguments
/// * `s` - Edge session continuing from [`eval_exhaust_stage1_arith_arrays_and_oop`].
///
/// # Returns
/// `Ok(())` when all Stage-1b scripts succeed.
///
/// # Errors
/// Propagates evaluation failures.
fn eval_exhaust_stage1_identical_subset_and_vm_specials(s: &mut RSession) -> RookResult<()> {
    eval_exhaust_stage1_s4_and_identical(s)?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        m_dn <- matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        invisible(m_dn[NA_character_, 1L]); m_part_dn <- matrix(1:2, 1L, 2L, dimnames = list("r1", NULL))
        invisible(m_part_dn[1L, ]); invisible(NULL[1L]); invisible(NULL[[1L]])
        invisible(m_dn[1L]); invisible(m_dn[array(1L, dim = 1L)])
        s_named <- setNames(1:3, c("a", "b", "c")); invisible(s_named[1L]); invisible(i64_small[1L])
        s_min <- (-2147483647L):(-2147483646L); invisible(match("a", c(NA_character_, "a")))
        l_na_nm <- setNames(list(1L, 2L), c(NA_character_, "beta"))
        invisible(l_na_nm[["be", exact = FALSE]]); invisible(l_na_nm[["", exact = FALSE]])
        for (sc in list(as.raw(5L), TRUE, 2.5, 1+2i, "hi")) { invisible(sc[[1L]]) }
        nested_chr <- list(outer = list(inner = 42L)); invisible(nested_chr[[c("outer", "inner")]])
        invisible((1:3)[[1.0]])
        u_int <- c(1L, 2L); u_int["a"] <- 1L; u_int[c(1L, 2L)] <- c(9L, 8L)
        u_dbl <- c(1.0, 2.0); u_dbl[1L] <- 5.0; u_m <- m_dn; u_m[1L, 1L] <- 99L
        u_l_shr <- list(a = 1L, b = 2L); u_l_al <- u_l_shr; u_l_shr[1L] <- NULL
        u_l_un <- list(1L, 2L); u_l_un[1L] <- NULL; u_all <- c(1L, 2L); u_all[] <- 9L
        u_z <- c(1L, 2L); u_z[0L] <- 9L; u_nl <- setNames(list(1L), "a"); u_nl["b"] <- list(2L)
        u_ls <- list(1L); u_ls_al <- u_ls; u_ls[2L] <- list(2L); u_prom <- TRUE; u_prom[1L] <- 2L
        u_nv <- setNames(c(1L, 2L), c("a", "b")); u_nv["c"] <- 3L
        u_raw <- as.raw(c(1L, 2L)); u_raw[1L] <- as.raw(9L); u_lgl <- c(TRUE, FALSE); u_lgl[1L] <- FALSE
        u_cplx <- c(1+1i, 2+2i); u_cplx[1L] <- 3+3i; cl_u <- quote(f(1L)); cl_u[[1L]] <- quote(g)
        l_rm <- list(a = 1L); l_rm[["missing_k"]] <- NULL; l_rm2 <- list(1L); l_rm2[["a"]] <- NULL
        l_rm3 <- list(1L); l_rm3[[5L]] <- NULL
        l_short <- short_named_list; l_short[[2L]] <- NULL; l_short[["only_first"]] <- NULL
        at_sa <- c(1L, 2L); at_sa[[1L]] <- 99L
        invisible(`[<-`(c(1L, 2L), 1L, 9L)); invisible(`[[<-`(list(a = 1L), "a", 9L))
        invisible(`slot<-`(d_obj, "x", 9.0)); invisible(methods::setClass)
        invisible(NULL$a); invisible(list(1L)$a); invisible(short_named_list[[2L]])
        sup_vec <- c(1L, 2L); (function() { sup_vec[1L] <<- 88L; fresh_sup_vec <- 1L })()
        e_emp <- new.env(parent = emptyenv()); eval(quote({ emp_u <<- 1L }), e_emp)
        (function(p_arg) { p_arg[1L] <- 77L; p_arg })(c(1L, 2L))
        m_emp_idx <- matrix(1:4, 2L, 2L); m_emp_idx[, 1L] <- c(8L, 9L)
        `[<-.s3_sub` <- function(x, ..., value) value
        s3_sv <- structure(1L, class = "s3_sub"); s3_sv[, 1L] <- 5L
        s4_copy <- d_obj; d_obj@x <- 7.5; (function(m_miss) substitute(m_miss))()
        invisible(substitute(x + 1L, bad_env)); invisible(substitute(a + b, list(1L, 2L)))
        invisible(substitute(a, short_named_list)); invisible(substitute(1L, list(a = 2L)))
        (function(...) substitute(f(...), bad_env))(1L)
        invisible(bquote(1L, where = 99L, splice = TRUE, extra = 1L)); invisible(bquote(1L, 99L, TRUE))
        invisible(bquote(f(1L(2L), ..(1L, 2L)), splice = TRUE))
        (function() { on.exit(expr = 1L, add = FALSE, after = TRUE); on.exit(2L, TRUE, TRUE, 99L); on.exit() })()
        invisible(switch(NA_character_, "NA" = 42L)); invisible(tryCatch(expr = 1L, finally = 2L))
        invisible(tryCatch(tryCatch(stop("unmatched_inner"), warning = function(w) 1L), error = function(e) 2L))
        invisible(withCallingHandlers(1L, 2L))
        invisible(tryCatch(withCallingHandlers(stop("no_err_h"), warning = function(w) 1L), error = function(e) 2L))
        invisible(withRestarts(1L, 2L)); invisible(eval(expression(1L, 2L), new.env()))
        invisible(eval(1L, NULL, 99L)); invisible(eval(1L, list(1L)))
        invisible(eval(1L, setNames(list(1L), ""))); invisible(eval(1L, short_named_list))
        (function(f_def = 1L) UseMethod("g_gl"))()
        g_nm_pos <- function(x) UseMethod("g_nm_pos"); g_nm_pos.c1 <- function(x) NextMethod(NULL, 2L)
        g_nm_pos.default <- function(x, ...) 1L; invisible(g_nm_pos(structure(1L, class = "c1")))
        (function(...) (function(a = 1L, b = 2L) a + b)(, ...))(10L)
        f_part_dots <- function(alpha = 1L, ..., beta = 2L) alpha + beta; invisible(f_part_dots(be = 20L, al = 10L))
        (function() { on.exit(return(42L)); 1L })()
        tryCatch((function() { on.exit(stop("exit_boom")); 1L })(), error = function(e) 99L)
        invisible(diag(array(1:8, c(2L, 2L, 2L)))); invisible(do.call('+', list()))
        invisible(1e20:1e20); invisible(substring())
        l_rec <- list(list(1L)); invisible(l_rec[[c('a', 'b')]])
        for (k in list(1L, 2L)) break
        e_unb <- new.env(parent = emptyenv()); invisible(e_unb$missing_k)
        m_se3 <- list(inner = list(a = 1L)); invisible(eval(call('<-', call('$', call('[[', quote(m_se3), 1L)), 2L)))
        delayedAssign('', 1L, assign.env = new.env())
        "#,
    )?;
    Ok(())
}

/// Runs array, colon, and attribute error snippets from the first half of `extra_errs`.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when every error snippet fails cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_exhaust_extra_errs_part1(s: &mut RSession) -> RookResult<()> {
    assert_session_errs(
        s,
        &[
            "u_d <- c(1.0, 2.0); u_d[NA_real_] <- 3.0",
            "u_d <- c(1.0, 2.0); u_d[Inf] <- 4.0",
            "solve(array(1:8, c(2L, 2L, 2L)))",
            "array(1:4, dim = c(2L, 2L), dimnames = 1L)",
            "aperm(structure(quote(f(1L, 2L, 3L)), dim = c(2L, 2L)))",
            "rbind(matrix(1:4, 2L, 2L), matrix(1:6, 2L, 3L))",
            "cbind(i64_mat22, matrix(1L, 2L, 1L))",
            "array(1:8, c(2L, 2L, 2L)) %*% matrix(1:4, 2L, 2L)",
            "matrix(1:4, 2L, 2L) %*% array(1:8, c(2L, 2L, 2L))",
            "c(1, 2) %*% array(1:8, c(2L, 2L, 2L))",
            "tcrossprod(matrix(1:2, 2L, 1L), astro)",
            "rowSums(array(1:2, dim = 2L))",
            "rowSums(structure(list(1L, 2L, 3L, 4L), dim = c(2L, 2L)))",
            "upper.tri(array(1:8, c(2L, 2L, 2L)))",
            "c(list(1L), i64_small)",
            "do.call('sqrt', list())",
            "do.call('Re', list())",
            "NULL:1L",
            "NA_real_:1L",
            "1L:NA_real_",
            "Inf:1L",
            "1L:Inf",
            "1:1e20",
            "1.5:(1e7)",
            "max(sum)",
            "range(sum)",
            "range(1L, sum)",
            "names(sum) <- NULL",
            "names(1L) <- sum",
            "names(sum) <- 'a'",
            "setNames(sum, 'a')",
            "dim(sum) <- NULL",
            "x_d <- 1:4; dim(x_d) <- -1L",
            "dim(sum) <- 1L",
            "x_dn <- 1:4; dimnames(x_dn) <- list()",
            "m_dn2 <- matrix(1:4, 2L, 2L); dimnames(m_dn2) <- 1L",
            "a1d <- array(1:3, dim = 3L); colnames(a1d) <- 'c1'",
            "attr(1L, NULL)",
            "attr(1L, NULL) <- 2L",
            "class(sum) <- 'a'",
            "x_at <- 1:2; attr(x_at, 'names') <- c('a', 'b', 'c')",
            "x_at <- 1:2; attr(x_at, 'dimnames') <- list()",
            "s_at <- sum; attr(s_at, 'class') <- 'a'",
            "`.nonexistent_builtin`",
            "seq_len(-1L)",
            "seq(1L, 5L, 0L)",
            "rep(1:2, times = -1L)",
            "rep(1:2, times = c(1L, -1L))",
            "unique(sum)",
        ],
    )?;
    verify_exhaust_extra_errs_part1b(s)
}

/// Runs `matrix`, `sweep`, `apply`/`lapply`, and S3/S4 registration snippets from `extra_errs`.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when every error snippet fails cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_exhaust_extra_errs_part1b(s: &mut RSession) -> RookResult<()> {
    assert_session_errs(
        s,
        &[
            "matrix(1L, nrow = -1L)",
            "matrix(1L, ncol = -1L)",
            "matrix(1L, byrow = NA)",
            "array(1L, dim = sum)",
            "array(1L, dim = -1L)",
            "aperm(matrix(1:4, 2L, 2L), sum)",
            "aperm(matrix(1:4, 2L, 2L), -1L)",
            "outer(1:2, 1:2, 'no_such_fn')",
            "outer(sum, 1L)",
            "outer(1L, sum)",
            "outer(1:2, 1:2, function(a, b) stop('oboom'))",
            "outer(1:2, 1:2, function(a, b) sum)",
            "diag(1L, nrow = -1L)",
            "diag(1L, ncol = -1L)",
            "`diag<-`(1:3, 1L)",
            "m_dg <- matrix(0, 2L, 2L); diag(m_dg) <- integer(0)",
            "rowSums(matrix(1:4, 2L, 2L), na.rm = NA)",
            "sweep(matrix(1:4, 2L, 2L), NA_integer_, 1L)",
            "sweep(matrix(1:4, 2L, 2L), 1L, 1L, 'no_such_fn')",
            "sweep(matrix(1:4, 2L, 2L), 1L, sum)",
            "sweep(matrix(1:4, 2L, 2L), 2L, sum)",
            "sweep(matrix(1:4, 2L, 2L), 1L, 1L, function(a, b) stop('sboom'))",
            "apply(matrix(1:4, 2L, 2L), NA_integer_, sum)",
            "apply(matrix(1:4, 2L, 2L), 1L)",
            "apply(matrix(1:4, 2L, 2L), 1L, 'no_such_fn')",
            "apply(i64_mat22, 1L, sum)",
            "apply(matrix(1:4, 2L, 2L), 1L, function(r) stop('aboom'))",
            "apply(matrix(1:4, 2L, 2L), 1L, function(r) sum)",
            "lapply(1:2)",
            "lapply(1:2, 'no_such_fn')",
            "lapply(astro, sum)",
            "lapply(1:2, function(e) stop('lboom'))",
            "sapply(1:2, function(e) sum)",
            "apply(matrix(1:4, 2L, 2L), 1L, sum_bad <- 1L)",
            "apply(matrix(1:4, 2L, 2L), 1L, NA_character_)",
            "grep()",
            "sub()",
            "do.call()",
            "do.call(sum)",
            "...elt(-1L)",
            "ls(all.names = NA)",
            "get()",
            "exists('a', inherits = NA)",
            "get('unb_fn_xyz', mode = 'function')",
            "invokeRestart()",
            "registerS3method()",
            "registerS3method('g')",
            "registerS3method('g', 'c')",
            "setClass()",
            "setGeneric()",
            "setGeneric('g')",
            "standardGeneric()",
            "setMethod()",
            "setMethod('g')",
            "setMethod('g', 'numeric')",
            "new()",
        ],
    )
}

/// Runs S3/S4 dispatch, subsetting, and control-flow snippets from the second half of `extra_errs`.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when every error snippet and warning-unwind check passes.
///
/// # Errors
/// Propagates unexpected successes or evaluation failures.
fn verify_exhaust_extra_errs_part2_and_warning_unwinds(s: &mut RSession) -> RookResult<()> {
    assert_session_errs(
        s,
        &[
            "slot(d_obj, 'no_such_slot')",
            "setGeneric('g_rm', function(x) { rm('x'); standardGeneric('g_rm') }); g_rm(1L)",
            "(function(x) { rm('x'); UseMethod('g_gl') })(1L)",
            "(function(x, ...) UseMethod('g_gl', 1L))(1L, stop('dots_boom'))",
            "(function(x, y) { rm('y'); UseMethod('g_gl', 1L) })(1L, 2L)",
            "g_no_def <- function(x) UseMethod('g_no_def'); g_no_def.c1 <- function(x) NextMethod(); g_no_def(structure(1L, class = c('c1', 'c2')))",
            "`+.err_s3` <- function(a, b) stop('s3_ops_err'); structure(1L, class = 'err_s3') + 1L",
            "matrix(1:4, 2L, 2L)[matrix(sum, 1L, 2L)]",
            "structure(list(1L, 2L, 3L, 4L), dim = c(2L, 2L))[matrix(c(1L, 1L), 1L, 2L)]",
            "structure(list(1L, 2L, 3L, 4L), dim = c(2L, 2L))[1L, 1L]",
            "matrix(1:4, 2L, 2L)[sum]",
            "s_tmp <- 1:4; s_tmp[1+2i]",
            "matrix(1:4, 2L, 2L)[[sum, 1L]]",
            "l_rec <- list(list(1L)); l_rec[[i64_small]]",
            "x_m <- matrix(1:4, 2L, 2L); x_m[sum, 1L] <- 1L",
            "x_l <- 1:2; x_l[sum] <- 1L",
            "x_na <- 1:2; x_na[NA] <- 1L",
            "x_na2 <- 1:2; x_na2[NA_integer_] <- 1L",
            "x_sum <- sum; '[<-'(x_sum, 1L, 1L)",
            "x_ch <- 'a'; x_ch[1L] <- astro",
            "cl_e <- quote(f(1L)); cl_e[[NA_integer_]] <- 2L",
            "l_e <- list(1L); l_e[[NA_character_]] <- 2L",
            "l_e <- list(1L); l_e[[NA_integer_]] <- 2L",
            "l_e <- list(1L); l_e[[0L]] <- 2L",
            "eval(quote(..1), bad_env)",
            "eval(quote(..abc), globalenv())",
            "(function(req_p) req_p)()",
            "...",
            "...length()",
            "(function(...) `[[<-`(list(1L), 1L, ...))(stop('dots_err'))",
            "get('')",
            "call('(', quote(stop('p_err'))) |> eval()",
            "if (stop('c_err')) 1L",
            "while (stop('w_err')) 1L",
            "while (NA) 1L",
            "while (TRUE) stop('wb_err')",
            "repeat stop('rb_err')",
            "return(stop('ret_err'))",
            "{ stop('blk_err'); 1L }",
            "eval(call('for', 1L, 1:2, 1L))",
            "for (k in stop('seq_err')) 1L",
            "for (k in 1:2) stop('fb_err')",
            "for (k in list(1L, 2L)) stop('fl_err')",
            "stop('l_err') && TRUE",
            "TRUE && stop('r_err')",
            "eval(call('::', sum, 'a'))",
            "eval(call('::'))",
            "eval(call('::', 'base', sum))",
            "base::no_such_base_sym",
            "eval(call('$', 1L, sum))",
            "eval(call('$', 1L))",
            "eval(call('@', d_obj, sum))",
            "eval(call('@'))",
            "stop('at_err')@x",
        ],
    )?;
    verify_exhaust_extra_errs_part2b_and_warning_unwinds(s)
}

/// Runs assignment, `bquote`, `on.exit`, condition, and `flush_warnings` unwind snippets.
///
/// # Arguments
/// * `s` - Active exhaustive [`RSession`].
///
/// # Returns
/// `Ok(())` when every error snippet and warning-unwind check passes.
///
/// # Errors
/// Propagates unexpected successes or evaluation failures.
fn verify_exhaust_extra_errs_part2b_and_warning_unwinds(s: &mut RSession) -> RookResult<()> {
    assert_session_errs(
        s,
        &[
            "c('a', 'b') <- 1L",
            "eval(call('<-', call(1L, 2L), 3L))",
            "eval(call('<-', call('['), 3L))",
            "eval(call('<-', call('$', list(a = 1L), sum), 3L))",
            "eval(call('<-', call('$', list(a = 1L)), 3L))",
            "x_se <- 1:2; x_se[stop('sub_e')] <- 1L",
            "m_se <- list(inner = list(a = 1L)); m_se[[1L]][stop('n_e')] <- 2L",
            "m_se2 <- list(inner = list(a = 1L)); eval(call('<-', call('$', call('[[', quote(m_se2), 1L), sum), 2L))",
            "`foo<-` <- function(x, ..., value) value; v_f <- 1L; foo(v_f, , stop('fe')) <- 2L",
            "eval(call('<-', 1L, 2L))",
            "eval(quote(unb_x[1L] <- 2L), bad_env)",
            "substitute(1L, stop('sub_env_err'))",
            "eval(call('bquote'))",
            "bquote(1L, stop('bq_err'))",
            "bquote(1L, splice = stop('sp_err'))",
            "bquote(1L, globalenv(), stop('sp_err2'))",
            "bquote(.(stop('dot_err')))",
            "bquote(f(..(stop('spliced_err'))), splice = TRUE)",
            "bquote(f(..(astro)), splice = TRUE)",
            "bquote(f(a = .(stop('arg_err'))))",
            "eval(quote(missing(x)), bad_env)",
            "(function() on.exit(1L, add = stop('add_e')))()",
            "(function() on.exit(1L, add = NA))()",
            "(function() on.exit(1L, after = stop('aft_e')))()",
            "(function() on.exit(1L, after = NA))()",
            "(function() on.exit(1L, stop('p_add_e')))()",
            "(function() on.exit(1L, TRUE, NA))()",
            "(function() on.exit(1L, FALSE, stop('p_aft_e')))()",
            "(function() on.exit(1L, FALSE, NA))()",
            "switch()",
            "switch(stop('sw_e'), 1L)",
            "switch(sum, 1L)",
            "tryCatch(1L, error = stop('he'))",
            "tryCatch(1L, finally = stop('fe'))",
            "withCallingHandlers(1L, error = stop('whe'))",
            "withCallingHandlers(stop('e1'), error = function(e) stop('e2'))",
            "withRestarts(1L, r1 = stop('re'))",
            "eval(1L, stop('ee'))",
            "eval(1L, globalenv(), stop('ence'))",
            "local(1L, stop('le'))",
            "delayedAssign()",
            "delayedAssign(stop('de'), 1L)",
            "delayedAssign(sum, 1L)",
            "delayedAssign('x', 1L, stop('dee'))",
            "eval(expression(stop('exe')), new.env())",
            "UseMethod()",
            "UseMethod(sum)",
            "UseMethod('g_gl', stop('ume'))",
            "NextMethod(stop('nme'))",
            "NextMethod(sum)",
            "g_nm_e <- function(x) UseMethod('g_nm_e'); g_nm_e.c1 <- function(x) NextMethod('g_nm_e', stop('ov_e')); g_nm_e(structure(1L, class = 'c1'))",
            "sum(...)",
            "(d_obj)(1L)",
            "(function(...) sum(...))(stop('b_dots_e'))",
            "(function(a, b) a + b)(1L, 2L, 3L)",
        ],
    )?;

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        cw <- function(expr) tryCatch(expr, warning = function(w) "caught", error = function(e) "caught_err")
        cw(`[<-`(c(1L, 2L), 1:2, 1:3)); cw(`[[<-`(list(1L), 1+2i, 2L)); cw(c(as.raw(255L), as.raw(1L)))
        cw(sin(-1.0) + log(-1.0)); cw(rep(c(1L, 2L), times = c("1", "bad"))); cw(rep(c(1L, 2L), times = "bad"))
        cw(unlist(list(as.raw(1L), 1L))); cw((function() parent.frame("bad"))()); cw(signature(as.raw(1L), 1L))
        "#,
    )?;
    Ok(())
}

/// Executes Stage 1 of the exhaustive evaluator branch suite on `s`.
///
/// # Arguments
/// * `s` - Edge session built by [`super::build_exhaust_edge_session`].
///
/// # Returns
/// `Ok(())` when all Stage-1 scripts, error checks, and warning unwinds pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
pub(super) fn run_exhaust_eval_stage1_scripts_and_extra_errs(s: &mut RSession) -> RookResult<()> {
    eval_exhaust_stage1_arith_arrays_and_oop(s)?;
    eval_exhaust_stage1_identical_subset_and_vm_specials(s)?;
    verify_exhaust_extra_errs_part1(s)?;
    verify_exhaust_extra_errs_part2_and_warning_unwinds(s)
}
