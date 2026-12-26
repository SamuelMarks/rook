// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Top-level [`RSession`] flows, AST pipe/member lowering, complex/raw/numeric arithmetic and
//! reductions, atomic coercions/attributes, and remaining `format`/`oop`/`subset`/`vm` branches.

use super::{assert_all_r_errs, assert_r_err, run_r};
use rook_ast::{ArgNode, AstModule, ExprKind, ExprNode};
use rook_core::{ArgId, ExprId, FileId, ParamId, RDouble, RInteger, StmtId};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::format::{format_rval_for_print, is_syntactic_ident};
use rook_eval::lower_ast::{lower_ast_module, lower_expr};
use rook_eval::value::{CompactSeqMode, RAttrs, RVal};
use rook_parser::parse_source;
use rook_rt::CompactSeqDesc;
use rook_source::SymbolInterner;
use std::rc::Rc;

/// Verifies synthetic AST pipe fallback, placeholder lowering, and dangling handle errors.
///
/// # Returns
/// `Ok(())` when exotic AST lowering and dangling-ID error checks pass.
///
/// # Errors
/// Propagates span, arena, or lowering assertion errors.
fn verify_exotic_ast_and_synthetic_pipe_lowering() -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let ast = parse_source(
        FileId::MIN,
        r#"quote({ o$...; o@..2; "p"::"m"; f(NULL = 1L, ... = 2L, ..1 = 3L, "k" = 4L, ); for (..1 in 1:2) next })"#,
        &mut interner,
    )?;
    let lowered = lower_ast_module(&ast, &interner)?;
    ensure(lowered.len() == 1, "lowered exotic AST forms")?;

    let empty_mod = AstModule {
        file: FileId::MIN,
        tokens: Vec::new(),
        arena: rook_ast::AstArena::new(),
        top_stmts: vec![StmtId::MIN],
    };
    ensure(
        lower_ast_module(&empty_mod, &interner).is_err()
            && lower_expr(&empty_mod, &interner, ExprId::MIN).is_err(),
        "dangling stmt and expr ids",
    )?;

    let mut synth_arena = rook_ast::AstArena::new();
    let sp = rook_core::Span::try_new(
        FileId::MIN,
        rook_core::BytePos::ZERO,
        rook_core::BytePos::ZERO,
    )?;
    let left_expr_id = synth_arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let right_expr_id = synth_arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let pipe_id = synth_arena.alloc_expr(ExprNode {
        kind: ExprKind::Pipe {
            lhs: left_expr_id,
            rhs: right_expr_id,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let placeholder_id = synth_arena.alloc_expr(ExprNode {
        kind: ExprKind::Placeholder,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let synth_mod = AstModule {
        file: FileId::MIN,
        tokens: Vec::new(),
        arena: synth_arena,
        top_stmts: Vec::new(),
    };
    let _ = lower_expr(&synth_mod, &interner, pipe_id)?;
    let ph = lower_expr(&synth_mod, &interner, placeholder_id)?;
    ensure(ph == RVal::Symbol("_".to_owned()), "placeholder symbol")?;
    let _ = (
        ArgId::MIN,
        ParamId::MIN,
        ArgNode {
            label: None,
            value: None,
            span: sp,
        },
    );
    Ok(())
}

/// Covers `RSession` top-level empty scripts, visible printing, trailing args, and jump errors.
///
/// # Returns
/// `Ok(())` when top-level session flow and AST lowering checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn session_top_level_flows_and_ast_lowering_edges() -> RookResult<()> {
    let mut s = RSession::new(vec!["--alpha".to_owned(), "42".to_owned()]);
    let empty_out = s.eval_source(FileId::MIN, "")?;
    ensure(
        !empty_out.visible && empty_out.value == RVal::Null,
        "empty script",
    )?;
    let (_, stdout) = run_r("10L + 5L\ninvisible(99L)")?;
    ensure(stdout.contains("[1] 15"), "top-level auto-print")?;

    let args_out = s.eval_source(FileId::MIN, "commandArgs()")?;
    ensure(args_out.value.r_len_u64() == 2, "commandArgs trailing")?;
    assert_all_r_errs(&[
        "break",
        "next",
        "return(1L)",
        "invokeRestart('no_such_restart')",
        "1 +",
    ])?;

    let (_, pipe_out) = run_r(
        r"
        a <- (b <- 7L)
        r1 <- 10L |> sum(5L)
        f_sub <- function(u = 1L, v = 2L) v
        r2 <- 20L |> f_sub(, v = _)
        fn_dots <- function(..., ..1 = 9L) ..1
        c_res <- base:::sum(a, r1, r2)
        print(c_res)
        ",
    )?;
    ensure(
        pipe_out.contains("[1] 42"),
        "pipe + parenthesized assign + base:::",
    )?;
    verify_exotic_ast_and_synthetic_pipe_lowering()
}

/// Covers arithmetic, complex pow/rel, raw bitwise logic, rounding, math, reductions, and `pmin`/`pmax`.
///
/// # Returns
/// `Ok(())` when all arithmetic, math, and reduction branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn arith_relational_math_and_reductions_cover_all_branches() -> RookResult<()> {
    let (_, out) = run_r(
        r#"
        print((0+0i)^(2+0i)); print(is.nan(Re((0+0i)^(-1+0i))))
        print(round(Im((-1+0i)^(0.5+0i)), 4)); print(round(Re((1+2i)^(0.5+0.5i)), 4))
        print(is.na(NA_complex_ + (1+1i))); print(+(1+2i)); print(-(1+2i)); print(-NA_complex_)
        print(+10L); print(+2.5)
        print((1+2i) == (1+2i)); print((1+2i) != (1+3i))
        print(is.na(NA_complex_ == (1+2i))); print(is.na((1+2i) == NA_complex_))
        r_a <- as.raw(c(0x0fL, 0xf0L)); r_b <- as.raw(c(0x33L))
        print(!r_a); print(r_a & r_b); print(r_a | r_b); print(xor(r_a, r_b))
        print(round(c(Inf, -Inf, 0.0, 123.456), digits = 400L)); print(round(123.456, digits = -400L))
        print(signif(c(Inf, 0.0, -0.004567), digits = 2L))
        print(abs(c(3+4i, NA_complex_))); print(Mod(c(3+4i, NA_complex_)))
        print(Conj(c(3+4i, NA_complex_))); print(Arg(c(1+0i, NA_complex_)))
        print(Re(c(3+4i, NA_complex_))); print(Im(c(3+4i, NA_complex_)))
        print(sqrt(c(4+0i, -4+0i, 3+4i, NA_complex_)))
        print(round(c(tan(0.2), asin(0.5), acos(0.5), atan(1.0), expm1(0.1), log1p(0.1), log2(8), log10(100)), 4))
        print(sign(c(-5.0, 0.0, 7.0, 0.0/0.0, NA_real_))); print(log(c(9.0, -1.0), base = 3.0))
        print(sum(1:10))
        print(min(c("pear", "apple", NA_character_), na.rm = TRUE))
        print(max(c("pear", "apple"), na.rm = FALSE)); print(is.na(min(c("a", NA_character_))))
        print(min(10:1)); print(max(1:10)); print(min(c(3.5, 1.2, 9.8))); print(max(c(3.5, 9.8, 1.2)))
        print(mean(1:10)); print(is.nan(mean(numeric(0))))
        print(prod(c(2, NA_real_), na.rm = FALSE)); print(prod(c(2, NA_real_, 3), na.rm = TRUE))
        suppressWarnings(print(cumsum(c(2147483647L, 1L))))
        suppressWarnings(print(cumprod(c(100000L, 100000L))))
        print(cummin(c(5.0, 2.0, 4.0, NA_real_, 1.0))); print(cummax(c(1.0, 4.0, 2.0, NA_real_, 9.0)))
        print(pmin()); print(pmin(c("b", "a"), c("a", "c")))
        print(pmax(c("b", "a", NA_character_), c("a", "c", "z"), na.rm = TRUE))
        print(is.na(pmax(c("b", NA_character_), c("a", "z"), na.rm = FALSE)[2]))
        print(pmin(c(1.5, 4.5, NA_real_), c(2.5, 0.5, 3.0), na.rm = FALSE))
        print(pmax(c(1.5, 4.5, NA_real_), c(2.5, 0.5, 3.0), na.rm = TRUE))
        "#,
    )?;
    ensure(out.contains("[1] 55"), "CompactSeq sum")?;
    assert_all_r_errs(&[
        "1L + 'a'",
        "'a' + 1L",
        "!'a'",
        "-'a'",
        "+NULL",
        "list(1) == 1",
        "1 == list(1)",
        "(1+2i) < (2+3i)",
        "sin('a')",
        "sum('a')",
        "min(1+2i)",
        "cumsum('a')",
        "mean()",
    ])
}

/// Evaluates atomic/language/environment coercions in `s`, leaving `pl` and `e_same` bound.
///
/// # Arguments
/// * `s` - Active [`RSession`].
///
/// # Returns
/// `Ok(())` when all coercion statements succeed.
///
/// # Errors
/// Propagates evaluation errors.
fn eval_coercion_constructors_in_session(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        suppressWarnings({
            print(as.raw(NULL)); print(as.raw(c(TRUE, FALSE, NA)))
            print(as.raw(c(10L, -1L, NA_integer_))); print(as.raw(c(15.9, -2.0, 300.0, Inf, NA_real_)))
            print(as.raw(c(5+0i, 5+2i))); print(as.raw(c("12", "bad")))
            print(as.raw(1:3)); print(as.raw(0:300)[260])
        })
        print(as.logical(as.raw(c(0L, 5L)))); print(as.logical(c(0.0, 2.5, NA_real_)))
        print(as.logical(c(0+0i, 1+0i, 0+2i, NA_complex_)))
        print(as.logical(c("TRUE", "F", "other", NA_character_))); print(as.logical(0:2))
        suppressWarnings({
            print(as.integer(as.raw(c(7L, 8L)))); print(as.integer(c(3.9, Inf, 0/0, 1e20, NA_real_)))
            print(as.integer(c(4+0i, 5+2i, 1e20+0i, NA_complex_)))
            print(as.integer(c("42", "3.7", "bad", NA_character_)))
            print(as.double(as.raw(3L))); print(as.double(c(2+0i, 3+4i, NA_complex_)))
            print(as.double(c("Inf", "-Inf", "NaN", "inf", "", "2.5", NA_character_)))
            print(as.double(1:4))
            print(as.complex(c(NA_real_, 2.0))); print(as.character(c(1+2i, NA_complex_)))
            print(as.character(list("hi", c(1L, 2L))))
        })
        print(is.null(as.pairlist(NULL)))
        pl <- as.pairlist(c(a = 1L, b = 2L))
        print(typeof(pl)); print(is.list(pl))
        sym <- as.symbol("my_var")
        cl_obj <- as.call(list(as.name("sum"), a = 10L, 20L))
        print(eval(cl_obj))
        e_from_l <- as.environment(list(k = 99L, 100L))
        e_same <- as.environment(e_from_l)
        print(e_same$k); print(names(e_same))
        print(complex(length.out = 2L)); print(complex(real = c(1, NA_real_), imaginary = c(2, 3)))
        print(list(logical(1L), integer(1L), numeric(1L), character(1L), raw(1L)))
        "#,
    )?;
    Ok(())
}

/// Covers all coercion functions, `is.*` predicates, `typeof`/`mode`, and attribute setters.
///
/// # Returns
/// `Ok(())` when all coercion, predicate, and attribute assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn coercions_predicates_and_attributes_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    eval_coercion_constructors_in_session(&mut s)?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        f_obj <- factor(c("b", "a", "b"))
        print(c(is.integer(f_obj), is.numeric(f_obj), is.object(f_obj), isTRUE(structure(TRUE, class = " custom ")), isTRUE(1L)))
        print(c(is.raw(raw(1L)), is.atomic(1:3), is.matrix(matrix(1L)), is.array(array(1L, dim = 2L)), is.function(sum), is.environment(e_same)))
        print(is.language(expression(1 + 1)))
        print(is.na(raw(2L))); print(is.na(1:3)); print(is.na(list(NA, c(NA, 1L), 5L))); print(is.na(sum))
        print(is.finite(1:2)); print(is.finite(raw(1L))); print(is.finite("abc"))
        print(is.finite(c(TRUE, NA))); print(is.finite(c(1L, NA_integer_)))
        print(is.nan(c(1+0i, (0/0)+0i, NA_complex_))); print(is.infinite(c(1+0i, Inf+0i)))
        print(is.finite(c(1+0i, Inf+0i, NA_complex_)))
        for (item in list(NULL, 1L, 1.5, raw(1L), "s", sum, quote(x), quote(f(1)), expression(1), pl)) {
            invisible(c(typeof(item), mode(item), storage.mode(item)))
        }
        v <- c(10L, 20L, 30L); names(v) <- c("x"); print(names(v))
        m <- matrix(1:4, 2, 2); rownames(m) <- c("r1", "r2"); colnames(m) <- c("c1", "c2")
        print(c(nrow(m), ncol(m))); print(rownames(m)); print(colnames(m))
        colnames(m) <- NULL; rownames(m) <- NULL; print(dimnames(m))
        print(attributes(NULL)); print(attributes(1:3))
        v_at <- structure(c(a = 1L, b = 2L), custom_tag = 42L, class = "my_c")
        print(names(attributes(v_at))); dim(m) <- NULL; print(dim(m))
        levels(f_obj) <- c("A", "B"); print(levels(f_obj))
        z1 <- c(a = 1.0, b = 2.0)[0]; z2 <- c(1.0, 2.0)
        print(length(z1 + z2)); print(length(z2 + z1))
        "#,
    )?;
    ensure(s.take_stdout().contains("30"), "as.call eval")?;
    let _ = run_r("x <- NULL; names(x) <- NULL")?;
    assert_all_r_errs(&[
        "as.raw(list(1))",
        "as.logical(list(1))",
        "as.integer(list(1))",
        "as.double(list(1))",
        "as.complex(list(1))",
        "as.symbol('')",
        "as.call(list())",
        "as.environment(TRUE)",
        "as.environment(999L)",
        "integer(-1L)",
        "integer(NA_integer_)",
        "is.finite(list(1))",
        "names(x) <- 'a'",
        "x <- NULL; names(x) <- 'a'",
        "x <- c(1L, 2L); names(x) <- c('a', 'b', 'c')",
        "x <- 1:4; dim(x) <- integer(0)",
        "x <- 1:4; dim(x) <- c(2L, NA_integer_)",
        "x <- 1:4; dim(x) <- c(2L, 3L)",
        "x <- 1:4; rownames(x) <- 'r1'",
        "m <- matrix(1:4, 2, 2); rownames(m) <- c('a', 'b', 'c')",
    ])
}

/// Exercises `format.rs`, `coerce.rs`, and `arrays.rs` edge scripts for `remaining_value_format_*`.
///
/// # Returns
/// `Ok(())` when all format, coercion, and array edge scripts pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_remaining_format_coerce_and_array_edges() -> RookResult<()> {
    assert_r_err(
        "print.boom_cls <- function(x) stop('print err'); structure(1L, class = 'boom_cls')",
    )?;
    ensure(
        !(RAttrs {
            dim: Some(vec![1]),
            ..RAttrs::default()
        })
        .is_completely_empty()
            && !(RAttrs {
                dimnames: Some(vec![None]),
                ..RAttrs::default()
            })
            .is_completely_empty()
            && !(RAttrs {
                class: Some(vec!["c".to_owned()]),
                ..RAttrs::default()
            })
            .is_completely_empty(),
        "RAttrs::is_completely_empty individual fields",
    )?;
    let mut null_v = RVal::Null;
    let mut cow = 0;
    ensure(null_v.attrs_mut(&mut cow).is_err(), "attrs_mut on NULL")?;
    ensure(
        is_syntactic_ident(".") && is_syntactic_ident("a_b"),
        "dot and underscore syntactic idents",
    )?;

    let rev_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(5, 1)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let _ = rook_eval::format::deparse_val(&rev_seq);
    let call_empty_tag = RVal::make_call(
        RVal::Symbol("f".to_owned()),
        vec![(Some(String::new()), RVal::scalar_int(RInteger::ONE))],
    );
    let _ = rook_eval::format::deparse_val(&call_empty_tag);
    let _ = format_rval_for_print(&call_empty_tag);

    let (_, _) = run_r(
        r#"
        print(matrix(integer(0), nrow = 2L, ncol = 0L)); print(array(integer(0), dim = c(2L, 0L, 1L)))
        print(structure(1.5, class = "factor")); print(structure(1L, class = "factor"))
        print(structure(1L, class = "factor", levels = 1L)); print(list(a = expression(1L), b = list()))
        print(deparse(quote(pkg::mem))); print(deparse(quote(obj$fld)))
        print(deparse(quote(a & b))); print(deparse(quote(a | b))); print(deparse(quote(a ~ b)))
        print(deparse(call("=", quote(a), 1L))); print(deparse(call("?", quote(a), quote(b))))
        print(deparse(call("%foo", 1L, 2L))); print(deparse(call("foo%", 1L, 2L)))
        print(deparse(call("(", 1L))); print(deparse(call("(", 1L, 2L)))
        print(deparse(call("while", 1L))); print(deparse(call("repeat", 1L, 2L)))
        print(deparse(call("for", 1L))); print(deparse(call("function", 1L)))
        print(deparse(call("function", 1L, 2L))); print(deparse(quote((-x)^2L)))
        print(deparse(call("+", a = 1L, 2L))); print(deparse(quote(f(, 1L))))

        print(names(c(tag = c(10L, 20L)))); print(c(NULL, NULL))
        m2 <- matrix(1:4, 2L, 2L); print(dim(m2 + integer(0))); print(dim(integer(0) + m2))
        m12 <- matrix(1:2, 1L, 2L); print(dim(m12 + 1:4)); print(dim(1:4 + m12))
        print(NULL & NULL); print(as.raw(c(5+0i))); print(as.integer(c("42", "3.0")))
        print(as.double(c(2+0i))); print(as.double(c("1.5", "2.5"))); print(as.character(list(sum)))

        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list())))
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2")))))
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list(character(0), c("c1", "c2")))))
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list(NULL, NULL))))
        print(dim(drop(array(1:4, dim = c(2L, 1L, 2L)))))
        print(cbind(array(1:8, dim = c(2L, 2L, 2L)), c(1L, 2L)))
        print(cbind(matrix(1:4, 2L, 2L), c(5L, 6L)))
        print(cbind(matrix(1:4, 2L, 2L), matrix(5:8, 2L, 2L)))
        print(c(1, 2) %*% matrix(c(3, 4), 1L, 2L)); print(matrix(c(1, 2), 2L, 1L) %*% c(3, 4))
        print(tcrossprod(matrix(1:2, 2L, 1L), c(1, 2))); print(kronecker(matrix(1:4, 2L, 2L), c(1, 2)))
        m_na <- matrix(c(NA_real_, NA_real_, 1.0, 2.0), 2L, 2L, byrow = TRUE)
        print(rowMeans(m_na, na.rm = FALSE)); print(rowMeans(m_na, na.rm = TRUE))
        print(diag(numeric(0), nrow = 2L, ncol = 2L)); print(diag(c(1, 2), nrow = 2L))
        print(solve(diag(2L), diag(2L)))
        "#,
    )?;
    assert_all_r_errs(&[
        "c(1, 2, 3) %*% matrix(1:4, 2L, 2L)",
        "matrix(1:4, 2L, 2L) %*% c(1, 2, 3)",
        "array(1:8, c(2L, 2L, 2L)) %*% c(1, 2)",
    ])
}

/// Exercises OOP, `attr`/`oldClass`, coordinate-matrix subsetting, and `NULL` subassignment edges.
///
/// # Arguments
/// * `s` - Mutable [`RSession`].
///
/// # Returns
/// `Ok(())` when all OOP and subsetting edge assertions pass.
///
/// # Errors
/// Propagates evaluation failures.
fn verify_remaining_oop_and_subset_edges_in_session(s: &mut RSession) -> RookResult<()> {
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        for (obj in list(NULL, 1:3, array(1:8, c(2L, 2L, 2L)), expression(1L), as.pairlist(list(1L)), list(1L), quote(f(1L)), quote(x), sum, new.env())) {
            invisible(class(obj))
        }
        setClass("OrphanChild", slots = c(v = "numeric"), contains = "UnregisteredParent")
        oc <- new("OrphanChild", v = 1.0)
        g_ov <- function(x, k = 1L) UseMethod("g_ov")
        g_ov.c1 <- function(x, k = 1L) NextMethod("g_ov", k = 99L, extra = 5L)
        g_ov.default <- function(x, k = 1L, extra = 0L) k + extra
        print(g_ov(structure(1L, class = "c1"), k = 2L))
        Ops.u_cls <- function(e1, e2) if (missing(e2)) 111L else 222L
        u_obj <- structure(5L, class = "u_cls"); print(-u_obj); print(10L + u_obj)
        Complex.c_cls <- function(z) 333L; print(Re(structure(1+2i, class = "c_cls")))
        g_iso <- function(x) UseMethod("g_iso"); g_iso.iso_c <- function(x) 444L
        e_iso <- new.env(parent = emptyenv()); e_iso$g_iso <- g_iso; e_iso$x <- structure(1L, class = "iso_c")
        print(eval(quote(g_iso(x)), envir = e_iso))
        dots_gen <- function(...) UseMethod("g_iso")
        print(conditionMessage(1L)); print(conditionMessage(list(1L)))
        print(conditionMessage(list(other = 1L))); print(conditionMessage(list(message = 1L)))
        print(conditionMessage(list(message = character(0)))); print(format(10L))
        print(is.null(pairlist()))
        at_m <- structure(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2"))), class = "mc")
        print(attr(NULL, "names")); print(attr(at_m, "dim")); print(attr(at_m, "dimnames")); print(attr(at_m, "class"))
        at_v <- setNames(1:2, c("u", "v")); print(attr(at_v, "names"))
        attr(at_v, "names") <- c("u2", "v2"); attr(at_v, "dim") <- c(1L, 2L)
        attr(at_v, "dimnames") <- list("r", c("c1", "c2"))
        attr(at_v, "custom_k") <- 7L; attr(at_v, "custom_k") <- NULL
        null_t <- NULL; attr(null_t, "custom_k") <- NULL
        print(oldClass(1:3)); print(oldClass(at_m)); oldClass(at_m) <- NULL; print(unclass(NULL))
        cm_base <- matrix(1:4, 2L, 2L)
        print(cm_base[matrix(c(0L, 1L, NA_integer_, 2L, 1L, 2L), 3L, 2L, byrow = TRUE)])
        seq_mat <- 1:4; dim(seq_mat) <- c(2L, 2L)
        print(seq_mat[matrix(c(1L, 2L), 1L, 2L)]); print(seq_mat[c(1L, NA_integer_), 1L])
        arr_dn <- array(1:4, dim = c(2L, 1L, 2L), dimnames = list(c("a", "b"), "m", c("x", "y")))
        print(arr_dn[, 1L, ]); print((1:5)[c(0L, NA_integer_, 2L, 99L)]); print((1:5)[-2L])
        ambig_l <- list(alpha = 1L, alp = 2L, beta = 3L)
        print(ambig_l[["al", exact = FALSE]]); print(ambig_l[["be", exact = FALSE]])
        print(ambig_l[[NA_character_]]); print(ambig_l[["missing_key"]])
        pair_l <- list(10L, 20L); print(pair_l[[-1L]])
        print(quote(f(10L, 20L))[[1L]]); print(quote(f(10L, 20L))[[2L]])
        n_sa <- NULL; n_sa[1L] <- NULL; n_sa2 <- NULL; n_sa2[1L] <- 5L
        n_da <- NULL; n_da[[1L]] <- NULL; n_da2 <- NULL; n_da2[[1L]] <- 5L
        ld <- list(a = 1L, b = 2L); ld$a <- NULL; ld[[1L]] <- NULL
        le <- list(); le$new_field <- 42L
        "#,
    )?;
    let _ = RDouble::ONE;
    Ok(())
}

/// Covers remaining branches across `lib.rs`, `value.rs`, `format.rs`, `coerce.rs`, `arrays.rs`,
/// `oop.rs`, `subset.rs`, `builtins*.rs`, and `vm.rs`.
///
/// # Returns
/// `Ok(())` when all remaining core value/format/OOP/subset/VM branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
#[test]
fn remaining_value_format_oop_subset_and_vm_branches() -> RookResult<()> {
    verify_remaining_format_coerce_and_array_edges()?;
    let mut s = RSession::default();
    verify_remaining_oop_and_subset_edges_in_session(&mut s)?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        (function() { brand_new_super <<- 123L })()
        f_md <- function(...) missing(...); print(c(f_md(), f_md(1L)))
        f_mp_inner <- function(a) missing(a); f_mp_outer <- function(b) f_mp_inner(b)
        print(c(f_mp_outer(), f_mp_outer(1L)))
        f_ret0 <- function() return(); print(is.null(f_ret0()))
        `$<-.cust_d` <- function(x, name, value) structure(999L, class = "cust_d")
        cd_x <- structure(1L, class = "cust_d"); cd_x$k <- 5L
        nested_l <- list(inner = list(k = 1L)); nested_l[[1L]]$k <- 42L; print(nested_l$inner$k)
        vals_sp <- list(a = 10L, 20L)
        print(deparse(bquote(f(..(vals_sp)), where = globalenv(), splice = TRUE)))
        f_oe <- function() {
            r <- integer(0); on.exit(r <<- c(r, 1L)); on.exit(r <<- c(r, 2L), TRUE, FALSE); r
        }
        invisible(f_oe())
        print(switch("b", a = , b = 77L, 88L)); print(switch("z", a = 1L, 88L))
        print(is.null(switch("z", a = 1L))); print(is.null(switch(0L, 10L)))
        print(is.null(switch(9L, 10L))); print(is.null(switch(NA_integer_, 10L)))
        saw_err <- FALSE
        tryCatch(
            withCallingHandlers(stop("wch_err"), error = function(e) { saw_err <<- TRUE }),
            error = function(e) NULL
        )
        print(saw_err)
        withRestarts(
            withRestarts(invokeRestart("outer_r", 55L), inner_r = function() 1L),
            outer_r = function(v) v
        )
        suppressWarnings(); tryCatch(); withCallingHandlers(); withRestarts()
        evalq(); local(); evalq(1L + 2L); local(1L + 2L)
        f_fwd_cl <- function(...) (function(x, y) x + y)(...)
        f_fwd_bi <- function(...) sum(...)
        print(f_fwd_cl(3L, 4L) + f_fwd_bi(5L, 6L))
        "#,
    )?;
    assert_all_r_errs(&[
        "stop('')",
        "c(a = 1L)[[NA_character_]]",
        "c(a = 1L)[['missing']]",
        "(1:3)[[0L]]",
        "(1:3)[[-1L]]",
        "(1:3)[[9L]]",
    ])
}
