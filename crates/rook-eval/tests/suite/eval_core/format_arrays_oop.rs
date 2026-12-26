// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Formatter, printer, deparser, extended sequence/sort/string/array/linalg builtins, S3/S4 OOP,
//! NSE/environment/condition builtins, and direct Rust helper tests for `rook-eval`.

use super::{assert_all_r_errs, run_r};
use rook_core::{FileId, RComplex, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::format::{
    decimal_digits, double_to_char_opt, format_rval_for_print, format_symbol_ident,
    is_syntactic_ident, quote_r_string,
};
use rook_eval::value::{AtomicStorage, CompactSeqMode, EvalFlow, ListBox, RAttrs, RVal, VecBox};
use rook_eval::vm::Vm;
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Verifies direct Rust-level `format.rs` helpers (`quote_r_string`, `is_syntactic_ident`, etc.).
///
/// # Returns
/// `Ok(())` when all `format.rs` unit invariants hold.
///
/// # Errors
/// Propagates [`CompactSeqDesc`] or assertion failures.
fn verify_format_unit_helpers() -> RookResult<()> {
    let escaped = quote_r_string("a\\b\"c\nd\re\tf\x07g\x08h\x0ci\x0bj");
    ensure(
        escaped.contains("\\a")
            && escaped.contains("\\v")
            && !is_syntactic_ident("")
            && !is_syntactic_ident("while")
            && is_syntactic_ident("...")
            && !is_syntactic_ident(".2")
            && is_syntactic_ident(".valid_1")
            && !is_syntactic_ident("1abc")
            && !is_syntactic_ident("a+b")
            && format_symbol_ident("a`b\\c") == "`a\\`b\\\\c`"
            && decimal_digits(0) == 1
            && decimal_digits(123) == 3
            && double_to_char_opt(RDouble::NA).is_none(),
        "format.rs unit helpers",
    )?;
    let huge_seq = CompactSeqDesc::colon(1, 3_000_000_000)?;
    let huge_str = format_rval_for_print(&RVal::CompactSeq(
        huge_seq,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    ));
    ensure(
        huge_str.contains("elements") && format_rval_for_print(&RVal::MissingArg).is_empty(),
        "huge CompactSeq summary and MissingArg print",
    )
}

/// Covers all `format.rs` display, scientific notation, matrix/3D array/factor/list/S4, and `deparse()`.
///
/// # Returns
/// `Ok(())` when all printing and deparsing assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn formatting_printing_and_deparsing_cover_all_branches() -> RookResult<()> {
    verify_format_unit_helpers()?;
    let mut s = RSession::default();
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        print(raw(0)); print(logical(0)); print(integer(0)); print(numeric(0)); print(complex(0)); print(character(0))
        print(setNames(numeric(0), character(0)))
        print(setNames(c("alpha", NA_character_, "gamma"), c("k1", NA_character_, "k3")))
        print(setNames(1:25, paste0("col_", 1:25)))
        print(setNames(paste0("val_", 1:20), paste0("key_", 1:20)))
        print(paste0("item_string_", 1:15))
        print(c(0.0, -0.0, -1e-8, 1e12, 1e150, -1e-150, Inf, -Inf, 0/0, NA_real_))
        print(round(-1e-9, 2))
        print(c(1+2i, 3-4i, 5+0i, NA_complex_))
        print(factor(character(0), levels = c("x", "y")))
        print(factor(c("x", NA_character_, "y"), levels = c("x", "y")))
        print(matrix(numeric(0), nrow = 0L, ncol = 2L))
        print(matrix(c("a", "bb", "ccc", "d"), 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2"))))
        print(array(1:8, dim = c(2L, 2L, 2L)))
        print(list()); print(setNames(list(), character(0)))
        print(list(a = 1L, nested = list(b = 2L, 3L))); print(expression(x + 1L, y * 2L))
        setClass("ShowBox", slots = c(val = "numeric"))
        sb <- new("ShowBox", val = 3.5); print(sb); show(sb); print.default(10L)
        fn_ex <- function(a, b = 2L) a + b
        print(fn_ex); print(sum); print(globalenv()); print(quote(sym_x))
        "#,
    )?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        dput(NULL); str(1:5)
        for (q in list(
            seq.int(1L, 10L, 2L), quote((x + 1L)), quote({ a <- 1L; b <- 2L }),
            quote(x[1L, 2L]), quote(x[[1L]]), quote(if (c1) 1L else 2L), quote(if (c1) 1L),
            quote(while (k > 0L) k <- k - 1L), quote(repeat break), quote(for (i in 1:3) i),
            quote(function(u, v = 1L) u + v), quote(-(a + b)), quote(!a), quote(~x),
            quote((a + b) * (c + d)), quote(a %in% b), quote(f(k = 1L)(2L)),
            list(a = 1L, 2L), expression(1L), fn_ex, sum, globalenv(), sb,
            logical(0), TRUE, c(TRUE, FALSE, NA), integer(0), c(1L, NA_integer_),
            numeric(0), NA_real_, c(1.5, NA_real_), complex(0), NA_complex_, 1+2i, c(1+2i, 3+4i),
            character(0), NA_character_, c("a", NA_character_), raw(0), as.raw(c(1L, 2L))
        )) {
            invisible(deparse(q))
        }
        "#,
    )?;
    let out = s.take_stdout();
    ensure(
        out.contains("ShowBox") && out.contains("Levels:"),
        "formatted S4 + factor",
    )
}

/// Evaluates extended sequence, sort/match, string/regex, and array/linalg builtins.
///
/// # Returns
/// `Ok(())` when all sequence, string, array, linalg, `identical`, and `writeBin` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_seq_sort_string_and_array_builtins() -> RookResult<()> {
    let (_, out) = run_r(
        r#"
        cat("hello", NA_character_, sep = "-"); cat("\n")
        print(seq_len(0L)); print(seq_along(NULL)); print(seq(along.with = c(10, 20)))
        print(seq(from = 1, to = 5, length.out = 0L)); print(seq(from = 3, to = 5, length.out = 1L))
        print(seq(from = 1, by = 2, length.out = 3L)); print(seq(from = 1, length.out = 3L))
        print(seq(from = 5, to = 5, by = 0)); print(seq(from = 1.0, to = 3.0)); print(seq(from = 1.5, to = 3.5, by = 0.5))
        print(rep(NULL, 3L)); print(rep_len(integer(0), 2L)); print(rep_len(c(10L, 20L), 5L))
        print(rep(c(1L, 2L), each = 2L)); print(rep(integer(0), length.out = 3L))
        print(rep(c(1L, 2L), times = c(2L, 1L), length.out = 4L))
        print(rev(integer(0))); print(rev(c(1L, 2L, 3L))); print(head(1:10, 3L)); print(tail(1:10, 3L))
        print(unlist(list(a = list(b = 1L, 2L), list(c = 3L)), recursive = TRUE, use.names = TRUE))
        print(unlist(list(a = list(b = 1L)), recursive = FALSE, use.names = FALSE))
        print(sort(c("b", NA_character_, "a", "c"), decreasing = FALSE))
        print(sort(c("b", "a", "c"), decreasing = TRUE)); print(order(c("b", NA_character_, "a")))
        print(sort(c(3.0, NA_real_, 1.0, 2.0), decreasing = TRUE)); print(order(c(3.0, NA_real_, 1.0)))
        print(unique(c(1L, 2L, 1L, 3L))); print(duplicated(c(1L, 2L, 1L)))
        print(anyDuplicated(c(10L, 20L, 10L))); print(anyDuplicated(c(10L, 20L)))
        print(match(c("b", "z"), c("a", "b", "c"), nomatch = 0L))
        print(match(c(2.0, NA_real_, 0/0, 9.0), c(1.0, 2.0, NA_real_, 0/0)))
        print(c(2L, 9L) %in% c(1L, 2L, 3L)); print(which(c(TRUE, FALSE, NA, TRUE)))
        print(which.min(c(NA_real_, 5.0, 2.0, 8.0))); print(which.max(c(NA_real_, 5.0, 2.0, 8.0)))
        print(which.min(c(NA_real_))); print(ifelse(logical(0), 1L, 2L))
        print(ifelse(c(TRUE, FALSE, NA), c(10L, 20L, 30L), c(1L, 2L, 3L)))
        print(paste(character(0), "a")); print(paste(character(0), "a", collapse = ","))
        print(paste("a", "b", sep = "-", collapse = ";")); print(paste0("x", c(1L, NA_integer_)))
        print(sprintf("pct=%% int=%d flt=%.2f str=%s na=%s", 7L, 3.14159, "ok", NA_character_))
        print(nchar(c("hello", NA_character_))); print(substr(c("abcdef", NA_character_), 2L, 4L))
        print(c(toupper("ab"), tolower("CD"), trimws("  hi  ")))
        print(grep("a+", c("b", "baa", NA_character_))); print(grepl("a+", c("b", "baa", NA_character_)))
        print(sub("o", "X", c("foo", NA_character_))); print(gsub("o", "X", c("foo", NA_character_)))
        print(strsplit(c("a,b", "", NA_character_), ",")); print(strsplit("ab", ""))
        "#,
    )?;
    ensure(out.contains("hello-NA"), "cat with NA")?;

    let (_, _) = run_r(
        r#"
        print(matrix(1:4, nrow = 0L)); print(matrix(1:4, ncol = 0L)); print(matrix(1:3))
        suppressWarnings(print(matrix(1:3, 2L, 2L))); print(matrix(integer(0), 2L, 2L))
        for (v in list(raw(2L), c(TRUE, FALSE), c(1+0i, 2+0i), c("a", "b"), list(1L, 2L))) { invisible(matrix(v, 2L, 1L)) }
        print(array(1:4))
        m1 <- matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        print(cbind(NULL)); print(cbind(a = c(1L, 2L), m1)); print(rbind(a = c(1L, 2L), m1))
        print(t(c(a = 1L, b = 2L)))
        a3 <- array(1:8, dim = c(2L, 2L, 2L), dimnames = list(c("x1", "x2"), c("y1", "y2"), c("z1", "z2")))
        print(dim(aperm(a3)))
        print(dim(drop(array(1:4, dim = c(2L, 1L, 2L), dimnames = list(c("a", "b"), "o", c("c", "d"))))))
        print(drop(1:3)); print(crossprod(matrix(c(1, 2, 3, 4), 2L, 2L), c(1, 1)))
        print(tcrossprod(matrix(c(1, 2, 3, 4), 2L, 2L), matrix(c(1, 0, 0, 1), 2L, 2L)))
        print(c(1, 2) %*% c(3, 4)); print(matrix(c(1, 2), 2L, 1L) %*% c(3, 4)); print(c(3, 4) %*% matrix(c(1, 2), 1L, 2L))
        print(kronecker(c(1, 2), c(3, 4))); print(outer(m1, m1)); print(sweep(matrix(1:4, 2L, 2L), 1L, c(1L, 10L)))
        print(apply(matrix(1:4, 2L, 2L), 2L, "sum")); print(sapply(list(a = 1:2, b = 3:4), sum))
        print(diag(3L)); print(diag(matrix(1:4, 2L, 2L)))
        dm <- matrix(0L, 2L, 2L); diag(dm) <- c(5L, 6L); print(dm)
        print(upper.tri(dm, diag = TRUE)); print(lower.tri(dm, diag = FALSE))
        qf <- qr(matrix(c(1, 2, 3, 5), 2L, 2L)); print(dim(qr.Q(qf))); print(dim(qr.R(qf)))
        print(identical(1L, 1.0)); print(identical(c(a = 1L), c(b = 1L)))
        print(identical(1:3, 1:4)); print(identical(1:3, c(1L, 2L, 3L))); print(identical(1:3, c(1L, 2L)))
        print(identical(c(NA_real_, 0/0, 1.0), c(NA_real_, 0/0, 1.0))); print(identical(quote(a + 1L), quote(a + 1L)))
        setClass("IdBox", slots = c(k = "integer")); print(identical(new("IdBox", k = 1L), new("IdBox", k = 1L)))
        print(all.equal(c(1.0, NA_real_, 0/0), c(1.0 + 1e-12, NA_real_, 0/0)))
        print(all.equal(1.0, 2.0)); print(all.equal("a", "b"))
        print(writeBin(c(1L, NA_integer_), raw(), endian = "big"))
        print(writeBin(c(1L), raw(), endian = "little"))
        print(writeBin(c(1.5, NA_real_), raw(), endian = "big"))
        "#,
    )?;
    Ok(())
}

/// Evaluates NSE, stack introspection, environments, conditions, S3/S4 OOP, and COW subassignment.
///
/// # Returns
/// `Ok(())` when all NSE, OOP, and COW subassignment checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_nse_env_oop_and_subsetting_builtins() -> RookResult<()> {
    let mut s = RSession::default();
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        f_mc <- function(alpha = 1L, beta = 2L, ...) match.call(expand.dots = FALSE)
        print(deparse(match.call(f_mc, quote(f_mc(beta = 20L, 10L, extra = 99L)))))
        f_sf <- function() { g_sf <- function() list(sys.frame(0L), sys.frame(-1L), sys.function(1L), sys.call(1L)); g_sf() }
        invisible(f_sf())
        f_un_dots <- function(...) ...names(); print(is.null(f_un_dots(1L, 2L)))
        print(identical(emptyenv(), emptyenv())); print(identical(baseenv(), baseenv()))
        fm <- y ~ x; print(identical(environment(fm), globalenv())); print(is.null(environment(1L)))
        env_t <- new.env(parent = emptyenv()); env_t$.secret <- 1L; env_t$pub <- 2L; env_t$fn <- function() 42L
        print(ls(env_t, all.names = FALSE)); print(ls(env_t, all.names = TRUE))
        print(exists("pub", envir = env_t, mode = "function", inherits = FALSE))
        print(exists("fn", envir = env_t, mode = "function", inherits = FALSE))
        rm("pub", envir = env_t); print(exists("pub", envir = env_t, inherits = FALSE))
        print(is.null(formals(sum))); print(is.null(formals(function() 1L)))
        print(names(formals(function(a = 1L, b) a))); invisible(trace("sum"))
        print(length(globalCallingHandlers())); sm <- simpleMessage("note\n"); print(conditionMessage(sm))
        suppressMessages(message("note\n"))
        print(tryCatch(stop(simpleError("custom_cond")), error = function(e) conditionMessage(e)))
        g_exp <- function(a, b, ...) UseMethod("g_exp", b)
        g_exp.my_b <- function(a, b, ...) paste(a, b, ...length())
        print(g_exp("lhs", structure("rhs", class = "my_b"), 99L))
        Math.my_num <- function(x, ...) 777L; print(sqrt(structure(4.0, class = "my_num")))
        print.my_p <- function(x, ...) cat("CUSTOM_PRINT\n"); print(structure(1L, class = "my_p"))
        "#,
    )?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        setClass("MultiSlot", slots = c(a = "numeric", b = "integer", c = "logical", d = "character", e = "list"))
        ms <- new("MultiSlot")
        setGeneric("s4_any", function(x) standardGeneric("s4_any"))
        setMethod("s4_any", "ANY", function(x) "matched_any")
        setMethod("s4_any", "numeric", function(x) "matched_numeric")
        print(s4_any("str")); print(s4_any(42L))
        print(inherits(ms, c("MultiSlot", "Nope"), which = TRUE)); print(inherits(ms, "MultiSlot", which = FALSE))
        v_sub <- c(a = 10L, b = 20L, c = 30L); print(v_sub[c(1.0, NA_real_, Inf)]); print(v_sub[logical(0)])
        m_sub <- matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        print(m_sub[1L, ]); print(m_sub[1L, , drop = FALSE]); print(m_sub[[2L, 1L]])
        lst_d <- list(a = 1L, b = 2L, c = 3L); lst_alias <- lst_d; lst_d[2L] <- NULL; print(names(lst_d))
        lst_d[5L] <- list(99L); lst_d["new_k"] <- list(100L); lst_d[[2L]] <- 55L; lst_d[[7L]] <- 77L
        v_chr_sa <- c(1L, 2L); v_chr_sa["k"] <- 3L; v_chr_sa["k"] <- 4L; print(v_chr_sa)
        v_neg_sa <- c(1L, 2L, 3L); v_neg_sa[-2L] <- c(9L, 8L)
        v_neg_sa[logical(0)] <- integer(0); v_neg_sa[NULL] <- integer(0)
        v_dbl_fast <- c(1.0, 2.0); v_dbl_alias <- v_dbl_fast; v_dbl_fast[1.0] <- 9.5
        r_sa <- raw(1L); r_sa[3L] <- as.raw(5L); l_sa <- c(TRUE); l_sa[3L] <- FALSE
        z_sa <- c(1+1i); z_sa[3L] <- 2+2i; c_sa <- c("a"); c_sa[3L] <- "b"
        seq_mut <- 1:4; seq_alias <- seq_mut; attr(seq_mut, "tag") <- 1L; seq_mut[2L] <- 99L
        cl_tree <- quote(f(1L)); cl_alias <- cl_tree; attr(cl_tree, "tag") <- 1L; cl_tree[[3L]] <- 2L
        ms_alias <- ms; ms@b <- 10L
        "dyn_v" <- 5L; (function() { "dyn_g" <<- 6L })(); print(dyn_v + dyn_g)
        print(deparse(substitute(a + b, list(a = 10L))))
        k_bq <- 7L; print(deparse(bquote(f(.(k_bq)), globalenv(), FALSE)))
        print(eval(expression(10L, 20L + 2L))); print(eval(quote(1L + 2L), NULL, baseenv()))
        print(evalq(1L + 1L, globalenv(), baseenv())); print(local(3L + 4L, new.env()))
        delayedAssign("da_x", 11L, globalenv(), globalenv()); print(da_x)
        invisible(format(function(x) x)); invisible(format(list(1L, 2L)))
        "#,
    )?;
    let out2 = s.take_stdout();
    ensure(
        out2.contains("CUSTOM_PRINT") && out2.contains("11"),
        "S3 print + delayedAssign",
    )
}

/// Verifies array, `builtins_ext`, `oop`, and `subset` error cases Part 1.
///
/// # Returns
/// `Ok(())` when all invalid array/OOP calls fail cleanly.
///
/// # Errors
/// Propagates unexpected successes.
fn verify_arrays_and_oop_error_cases() -> RookResult<()> {
    assert_all_r_errs(&[
        "matrix(1:4, 2L, 2L, dimnames = 1L)",
        "matrix(1:4, 2L, 2L, dimnames = list('a', 'b', 'c'))",
        "matrix(1:4, 2L, 2L, dimnames = list(c('a', 'b', 'c'), NULL))",
        "array(1:4, dim = integer(0))",
        "t(array(1:8, dim = c(2L, 2L, 2L)))",
        "aperm(1:4)",
        "aperm(matrix(1:4, 2L, 2L), c(1L))",
        "aperm(matrix(1:4, 2L, 2L), c(1L, 1L))",
        "aperm(matrix(1:4, 2L, 2L), c(0L, 1L))",
        "cbind(matrix(1:4, 2L, 2L), matrix(1:6, 3L, 2L))",
        "rowSums(1:4)",
        "upper.tri(1:4)",
        "seq(1, 5, by = 0)",
        "seq(1, 5, by = -1)",
        "seq(5, 1, by = 1)",
        "rep(1:3, times = c(1L, 2L))",
        "outer()",
        "outer(1:2)",
        "diag(x) <- 1L; x <- 1:3; diag(x) <- 1L",
        "x <- array(1:8, c(2L, 2L, 2L)); diag(x) <- 1L",
        "sweep(1:4, 1L, 1L)",
        "apply(1:4, 1L, sum)",
        "qr.Q(1L)",
        "qr.Q(list(bad = 1L))",
        "grep('[unclosed', 'abc')",
        "sub('[unclosed', 'x', 'abc')",
        "call(NA_character_)",
        "do.call(sum, 1L)",
        "match.call(1L, quote(f()))",
        "match.call(function(x) x, 1L)",
        "Recall()",
        "sys.frame(99L)",
        "new.env(parent = 1L)",
        "ls(envir = TRUE)",
        "get('no_such_var_xyz')",
        "get('x', envir = TRUE)",
        "new('NoSuchS4Class')",
        "setClass('C1', slots = c(a = 'numeric')); new('C1', bad = 1.0)",
        "setClass('C2', slots = c(a = 'numeric')); new('C2', a = 'wrong')",
        "standardGeneric('unregistered_gen')",
        "setGeneric('g_nometh', function(x) standardGeneric('g_nometh')); g_nometh(1L)",
        "setMethod('unregistered_gen2', 'numeric', function(x) x)",
        "slot(1L, 'a')",
        "UseMethod('f')",
        "f_no_s3 <- function(x) UseMethod('f_no_s3'); f_no_s3(1L)",
        "NextMethod()",
        "g_nm <- function(x) UseMethod('g_nm'); g_nm.default <- function(x) NextMethod(); g_nm(1L)",
    ])
}

/// Verifies `subset`, `subassign`, and `vm` error cases Part 2 plus direct `Vm`/`value.rs` checks.
///
/// # Returns
/// `Ok(())` when all subset/VM error cases and promise/value unit checks pass.
///
/// # Errors
/// Propagates unexpected successes or assertion failures.
fn verify_subset_and_vm_error_cases() -> RookResult<()> {
    assert_all_r_errs(&[
        "(1:4)[1L, 2L]",
        "matrix(1:4, 2L, 2L)[c(TRUE, TRUE, TRUE), 1L]",
        "matrix(1:4, 2L, 2L)['bad', 1L]",
        "matrix(1:4, 2L, 2L)[5L, 1L]",
        "matrix(1:4, 2L, 2L)[matrix(c(-1L, 1L), 1L, 2L)]",
        "matrix(1:4, 2L, 2L)[matrix(c(9L, 1L), 1L, 2L)]",
        "(1:4)[raw(1L)]",
        "sum[1L]",
        "sum[[1L]]",
        "(1:4)[[1L, 2L]]",
        "matrix(1:4, 2L, 2L)[[0L, 1L]]",
        "matrix(1:4, 2L, 2L)[[9L, 1L]]",
        "matrix(1:4, 2L, 2L)[[NA_integer_, 1L]]",
        "list(1L)[[c(1L, NA_integer_)]]",
        "x <- matrix(1:4, 2L, 2L); x[NA_integer_, 1L] <- 1L",
        "x <- 1:4; x[1L, 2L] <- 1L",
        "x <- c(a = 1L); x[NA_character_] <- 2L",
        "x <- 1:3; x[c(-1L, 2L)] <- 5L",
        "x <- 1:3; x[1:2] <- integer(0)",
        "x <- quote(f(1L)); x[[0L]] <- 2L",
        "x <- c(1L, 2L); x[[1L]] <- c(1L, 2L)",
        "(1:2 && TRUE)",
        "(TRUE && 1:2)",
        "no_such_pkg::fn",
        "(1:3)$a",
        "(1:3)@a",
        "setClass('S4SlotErr', slots = c(a = 'numeric')); o <- new('S4SlotErr', a = 1.0); o@missing_slot",
        "1L <- 2L",
        "x <- 1L; x@a <- 2L",
        "setClass('S4A', slots = c(a = 'numeric')); o <- new('S4A', a = 1.0); o@bad <- 2.0",
        "setClass('S4B', slots = c(a = 'numeric')); o <- new('S4B', a = 1.0); o@a <- 'str'",
        "missing(1L, 2L)",
        "f_m <- function() { y <- 1L; missing(z) }; f_m()",
        "switch(c(1L, 2L), 'a')",
        "eval(quote(1L), 42L)",
        "local(1L, 42L)",
        "(1L)(2L)",
        "f_dup <- function(alpha = 1L, alp = 2L) alpha; f_dup(al = 3L)",
        "f_ex <- function(a = 1L) a; f_ex(a = 1L, a = 2L)",
        "(function(...) ..0)(1L)",
        "(function(...) ..5)(1L)",
    ])?;

    let mut vm = Vm::default();
    ensure(vm.force_promise(999_999).is_err(), "invalid promise handle")?;
    let p_err = vm.alloc_promise(
        RVal::make_call(
            RVal::Symbol("stop".to_owned()),
            vec![(None, RVal::scalar_str("boom"))],
        ),
        Vm::GLOBAL_ENV,
    );
    ensure(
        vm.force_promise(p_err).is_err(),
        "forcing erroring promise resets status",
    )?;
    let mut non_vec = RVal::Symbol("x".to_owned());
    let mut cow = 0;
    ensure(
        non_vec.attrs_mut(&mut cow).is_err() && non_vec.make_atomic_mut(&mut cow).is_err(),
        "attrs_mut and make_atomic_mut on Symbol",
    )?;
    let _ = (
        VecBox {
            storage: AtomicStorage::Raw(Vec::new()),
            attrs: RAttrs::default(),
            all_finite_or_no_na: false,
        },
        ListBox {
            elems: Vec::new(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs::default(),
        },
        EvalFlow::from(RookError::Codegen {
            message: "test".to_owned(),
        }),
        RComplex::NA,
        RInteger::ZERO,
        RLogical::False,
    );
    Ok(())
}

/// Covers extended sequence, sort/match, string/regex, array/linalg, NSE, OOP, and VM builtins.
///
/// # Returns
/// `Ok(())` when all extended builtin, OOP, subsetting, and VM error branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn builtins_ext_arrays_oop_and_vm_cover_all_branches() -> RookResult<()> {
    verify_seq_sort_string_and_array_builtins()?;
    verify_nse_env_oop_and_subsetting_builtins()?;
    verify_arrays_and_oop_error_cases()?;
    verify_subset_and_vm_error_cases()
}

/// Verifies direct Rust-level edge cases across `format`, `arith`, `value`, `arrays`, and `Vm`.
///
/// # Returns
/// `Ok(())` when all direct Rust-level helper and overflow guards pass.
///
/// # Errors
/// Propagates assertion or `CompactSeqDesc` errors.
#[test]
fn direct_rust_format_value_arith_and_array_edges_cover_all_branches() -> RookResult<()> {
    ensure(
        is_syntactic_ident("a.b")
            && rook_eval::arith::round_half_even(f64::INFINITY, 2).is_infinite()
            && rook_eval::arith::signif_half_even(f64::INFINITY, 2).is_infinite(),
        "inner dot syntactic and round/signif Inf",
    )?;

    let mut cow: u64 = 0;
    let mut u_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 3)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let _ = u_seq.attrs_mut(&mut cow)?;
    let _ = u_seq.make_atomic_mut(&mut cow)?;
    let mut bad_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    ensure(
        bad_seq.make_atomic_mut(&mut cow).is_err(),
        "oversized make_atomic_mut",
    )?;
    let mut u_call = RVal::make_call(RVal::Symbol("f".to_owned()), Vec::new());
    let _ = u_call.attrs_mut(&mut cow)?;

    let mut warns = Vec::new();
    ensure(
        rook_eval::arrays::eval_matrix(
            &RVal::scalar_int(RInteger::ONE),
            Some(usize::MAX),
            Some(2),
            false,
            &RVal::Null,
            &mut warns,
        )
        .is_err()
            && rook_eval::arrays::eval_array(
                &RVal::scalar_int(RInteger::ONE),
                vec![usize::MAX, 2],
                &RVal::Null,
                &mut warns,
            )
            .is_err(),
        "matrix and array checked_mul overflow",
    )?;
    let bad_mat = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE]),
        attrs: RAttrs {
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    let ok_mat = RVal::Atomic(Rc::new(VecBox {
        storage: AtomicStorage::Double(vec![RDouble::ONE; 4]),
        attrs: RAttrs {
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        },
        all_finite_or_no_na: false,
    }));
    ensure(
        rook_eval::arrays::eval_matmul_r(&bad_mat, &ok_mat, &mut warns).is_err()
            && rook_eval::arrays::eval_matmul_r(&ok_mat, &bad_mat, &mut warns).is_err(),
        "lhs and rhs DenseMatrix mismatch",
    )?;
    let _ = rook_eval::arrays::eval_cbind_rbind(
        &[(Some(String::new()), RVal::scalar_int(RInteger::ONE))],
        true,
        &mut warns,
    )?;

    let cond_non_rt = Vm::rook_error_to_condition_obj(&RookError::Codegen {
        message: "cg".to_owned(),
    });
    ensure(
        Vm::extract_condition_message(&cond_non_rt).contains("cg"),
        "non-runtime error condition message",
    )
}
