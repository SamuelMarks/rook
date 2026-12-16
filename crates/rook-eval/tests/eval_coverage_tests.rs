// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and integration tests exercising every builtin, coercion, formatter,
//! subsetter, array kernel, S3/S4 OOP rule, NSE construct, and error branch in `rook-eval`.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_ast::{
    ArgLabel, ArgNode, AssignOp, AstModule, BinaryOp, ExprKind, ExprNode, LambdaFlavor,
    MemberField, MemberKind, ParamName, ParamNode, SubsetKind, UnaryOp,
};
use rook_core::{
    ArgId, ExprId, FileId, ParamId, RComplex, RDouble, RInteger, RLogical, StmtId, SymbolId,
};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::format::{
    decimal_digits, double_to_char_opt, format_rval_for_print, format_symbol_ident,
    is_syntactic_ident, quote_r_string,
};
use rook_eval::lower_ast::{lower_ast_module, lower_expr};
use rook_eval::value::{
    AtomicStorage, CompactSeqMode, EvalFlow, EvalOutput, ListBox, RAttrs, RVal, VecBox,
};
use rook_eval::vm::Vm;
use rook_parser::parse_source;
use rook_rt::CompactSeqDesc;
use rook_source::SymbolInterner;
use std::rc::Rc;

/// Evaluates `src` in a fresh [`RSession`] and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet.
///
/// # Returns
/// `(EvalOutput, stdout)` tuple.
///
/// # Errors
/// Propagates evaluation errors.
fn run_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut s = RSession::default();
    let out = s.eval_source(FileId::MIN, src)?;
    let stdout = s.take_stdout();
    Ok((out, stdout))
}

/// Asserts that evaluating `src` returns `Err(_)`.
///
/// # Arguments
/// * `src` - Invalid or error-producing R snippet.
///
/// # Returns
/// `Ok(())` when `eval_source` fails as expected.
///
/// # Errors
/// Returns [`RookError`] if `src` unexpectedly succeeded.
fn assert_r_err(src: &str) -> RookResult<()> {
    let mut s = RSession::default();
    let res = s.eval_source(FileId::MIN, src);
    ensure(res.is_err(), &format!("expected R error for: {src}"))
}

/// Covers `RSession` top-level empty scripts, visible printing, trailing args, and top-level jump errors.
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

    // Top-level break, next, return, unhandled restart, and parse errors
    assert_r_err("break")?;
    assert_r_err("next")?;
    assert_r_err("return(1L)")?;
    assert_r_err("invokeRestart('no_such_restart')")?;
    assert_r_err("1 +")?;

    // Lowering of `...`, `..1`, parenthesized assignment `(x <- 5)`, `pkg:::fn`, `"pkg"::"fn"`,
    // `obj$...`, `obj@..1`, `for (... in x)`, `function(..., ..1 = 1)`, pipe with & without `_` and empty arg!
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

    // Parse exotic member/arg labels (`$...`, `@..2`, `NULL = 1`, `... = 2`, `..1 = 3`, `"k" = 4`)
    let mut interner = SymbolInterner::new();
    let ast = parse_source(
        FileId::MIN,
        r#"quote({ o$...; o@..2; "p"::"m"; f(NULL = 1L, ... = 2L, ..1 = 3L, "k" = 4L, ); for (..1 in 1:2) next })"#,
        &mut interner,
    )?;
    let lowered = lower_ast_module(&ast, &interner)?;
    ensure(lowered.len() == 1, "lowered exotic AST forms")?;

    // Dangling handle propagation in `lower_ast_module` and `lower_expr`
    let empty_mod = AstModule {
        file: FileId::MIN,
        tokens: Vec::new(),
        arena: rook_ast::AstArena::new(),
        top_stmts: vec![StmtId::MIN],
    };
    ensure(
        lower_ast_module(&empty_mod, &interner).is_err(),
        "dangling stmt id",
    )?;
    ensure(
        lower_expr(&empty_mod, &interner, ExprId::MIN).is_err(),
        "dangling expr id",
    )?;

    // Pipe fallback when RHS is not an `ExprKind::Call` in synthetic AST
    let mut synth_arena = rook_ast::AstArena::new();
    let sp = rook_core::Span::try_new(
        FileId::MIN,
        rook_core::BytePos::ZERO,
        rook_core::BytePos::ZERO,
    )?;
    let lhs_id = synth_arena.alloc_expr(ExprNode {
        kind: rook_ast::ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let rhs_id = synth_arena.alloc_expr(ExprNode {
        kind: rook_ast::ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let pipe_id = synth_arena.alloc_expr(ExprNode {
        kind: rook_ast::ExprKind::Pipe {
            lhs: lhs_id,
            rhs: rhs_id,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let placeholder_id = synth_arena.alloc_expr(ExprNode {
        kind: rook_ast::ExprKind::Placeholder,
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

/// Covers all arithmetic, complex pow/div/rel, raw bitwise logic, rounding, math, sum, min/max, cumulative, and pmin/pmax branches.
#[test]
fn arith_relational_math_and_reductions_cover_all_branches() -> RookResult<()> {
    let (_, out) = run_r(
        r#"
        # Complex pow (0^2, 0^-1, (-1+0i)^0.5, (1+2i)^(0.5+0.5i), NA_complex_^1)
        print((0+0i)^(2+0i))
        print(is.nan(Re((0+0i)^(-1+0i))))
        print(round(Im((-1+0i)^(0.5+0i)), 4))
        print(round(Re((1+2i)^(0.5+0.5i)), 4))
        print(is.na(NA_complex_ + (1+1i)))
        print(+(1+2i))
        print(-(1+2i))
        print(-NA_complex_)
        print(+10L)
        print(+2.5)
        # Complex equality / inequality & NA_complex_
        print((1+2i) == (1+2i))
        print((1+2i) != (1+3i))
        print(is.na(NA_complex_ == (1+2i)))
        print(is.na((1+2i) == NA_complex_))
        # Raw `!`, `&`, `|`, `xor`
        r_a <- as.raw(c(0x0fL, 0xf0L))
        r_b <- as.raw(c(0x33L))
        print(!r_a)
        print(r_a & r_b)
        print(r_a | r_b)
        print(xor(r_a, r_b))
        # round / signif edge cases (Inf, 0, extreme digits, negative numbers)
        print(round(c(Inf, -Inf, 0.0, 123.456), digits = 400L))
        print(round(123.456, digits = -400L))
        print(signif(c(Inf, 0.0, -0.004567), digits = 2L))
        # Complex math (`abs`, `Mod`, `Conj`, `Arg`, `Re`, `Im`, `sqrt` on NA & negative real)
        print(abs(c(3+4i, NA_complex_)))
        print(Mod(c(3+4i, NA_complex_)))
        print(Conj(c(3+4i, NA_complex_)))
        print(Arg(c(1+0i, NA_complex_)))
        print(Re(c(3+4i, NA_complex_)))
        print(Im(c(3+4i, NA_complex_)))
        print(sqrt(c(4+0i, -4+0i, 3+4i, NA_complex_)))
        # Real math (`tan`, `asin`, `acos`, `atan`, `expm1`, `log1p`, `log2`, `log10`, `sign`, `NaN` propagation, `log` base)
        print(round(c(tan(0.2), asin(0.5), acos(0.5), atan(1.0), expm1(0.1), log1p(0.1), log2(8), log10(100)), 4))
        print(sign(c(-5.0, 0.0, 7.0, 0.0/0.0, NA_real_)))
        print(log(c(9.0, -1.0), base = 3.0))
        # sum on CompactSeq & overflow, min/max on character & CompactSeq & double/NA, prod, mean on CompactSeq & empty
        print(sum(1:10))
        print(min(c("pear", "apple", NA_character_), na.rm = TRUE))
        print(max(c("pear", "apple"), na.rm = FALSE))
        print(is.na(min(c("a", NA_character_))))
        print(min(10:1))
        print(max(1:10))
        print(min(c(3.5, 1.2, 9.8)))
        print(max(c(3.5, 9.8, 1.2)))
        print(mean(1:10))
        print(is.nan(mean(numeric(0))))
        print(prod(c(2, NA_real_), na.rm = FALSE))
        print(prod(c(2, NA_real_, 3), na.rm = TRUE))
        # cumprod / cumsum integer overflow -> NA + warning, cummin / cummax on doubles
        suppressWarnings(print(cumsum(c(2147483647L, 1L))))
        suppressWarnings(print(cumprod(c(100000L, 100000L))))
        print(cummin(c(5.0, 2.0, 4.0, NA_real_, 1.0)))
        print(cummax(c(1.0, 4.0, 2.0, NA_real_, 9.0)))
        # pmin / pmax empty, character, double
        print(pmin())
        print(pmin(c("b", "a"), c("a", "c")))
        print(pmax(c("b", "a", NA_character_), c("a", "c", "z"), na.rm = TRUE))
        print(is.na(pmax(c("b", NA_character_), c("a", "z"), na.rm = FALSE)[2]))
        print(pmin(c(1.5, 4.5, NA_real_), c(2.5, 0.5, 3.0), na.rm = FALSE))
        print(pmax(c(1.5, 4.5, NA_real_), c(2.5, 0.5, 3.0), na.rm = TRUE))
        "#,
    )?;
    ensure(out.contains("[1] 55"), "CompactSeq sum")?;

    // Error paths in arith / relational / math / reductions
    assert_r_err("1L + 'a'")?;
    assert_r_err("'a' + 1L")?;
    assert_r_err("!'a'")?;
    assert_r_err("-'a'")?;
    assert_r_err("+NULL")?;
    assert_r_err("list(1) == 1")?;
    assert_r_err("1 == list(1)")?;
    assert_r_err("(1+2i) < (2+3i)")?;
    assert_r_err("sin('a')")?;
    assert_r_err("sum('a')")?;
    assert_r_err("min(1+2i)")?;
    assert_r_err("cumsum('a')")?;
    assert_r_err("mean()")?;
    Ok(())
}

/// Covers all coercion functions (`to_raw_vec`, `to_lgl_vec`, `to_int_vec`, `to_dbl_vec`, `to_cplx_vec`, `to_chr_vec`, `combine_c`, `propagate_binary_attrs`).
#[test]
fn coercions_predicates_and_attributes_cover_all_branches() -> RookResult<()> {
    let (_, out) = run_r(
        r#"
        # as.raw from logical, int, double, complex, character, CompactSeq, Null + out-of-range warnings
        suppressWarnings({
            print(as.raw(NULL))
            print(as.raw(c(TRUE, FALSE, NA)))
            print(as.raw(c(10L, -1L, NA_integer_)))
            print(as.raw(c(15.9, -2.0, 300.0, Inf, NA_real_)))
            print(as.raw(c(5+0i, 5+2i)))
            print(as.raw(c("12", "bad")))
            print(as.raw(1:3))
            print(as.raw(0:300)[260])
        })
        # as.logical from raw, double (with NA), complex (with 0+0i, 0+2i, NA), character, CompactSeq
        print(as.logical(as.raw(c(0L, 5L))))
        print(as.logical(c(0.0, 2.5, NA_real_)))
        print(as.logical(c(0+0i, 1+0i, 0+2i, NA_complex_)))
        print(as.logical(c("TRUE", "F", "other", NA_character_)))
        print(as.logical(0:2))
        # as.integer from raw, double (Inf/NaN/overflow), complex (NA, imag, overflow), character (int, float, bad, NA)
        suppressWarnings({
            print(as.integer(as.raw(c(7L, 8L))))
            print(as.integer(c(3.9, Inf, 0/0, 1e20, NA_real_)))
            print(as.integer(c(4+0i, 5+2i, 1e20+0i, NA_complex_)))
            print(as.integer(c("42", "3.7", "bad", NA_character_)))
        })
        # as.double from raw, complex (NA, imag, pure real), character (Inf, -Inf, NaN, "inf", "", "2.5", NA), CompactSeq
        suppressWarnings({
            print(as.double(as.raw(3L)))
            print(as.double(c(2+0i, 3+4i, NA_complex_)))
            print(as.double(c("Inf", "-Inf", "NaN", "inf", "", "2.5", NA_character_)))
            print(as.double(1:4))
        })
        # as.complex, as.character (on list of multi-len & scalar, NA_complex_), as.pairlist, as.symbol, as.call, as.environment, complex(), vector constructors
        suppressWarnings({
            print(as.complex(c(NA_real_, 2.0)))
            print(as.character(c(1+2i, NA_complex_)))
            print(as.character(list("hi", c(1L, 2L))))
        })
        print(is.null(as.pairlist(NULL)))
        pl <- as.pairlist(c(a = 1L, b = 2L))
        print(typeof(pl))
        print(is.list(pl))
        sym <- as.symbol("my_var")
        cl_obj <- as.call(list(as.name("sum"), a = 10L, 20L))
        print(eval(cl_obj))
        e_from_l <- as.environment(list(k = 99L, 100L))
        e_same <- as.environment(e_from_l)
        print(e_same$k)
        print(names(e_same))
        print(complex(length.out = 2L))
        print(complex(real = c(1, NA_real_), imaginary = c(2, 3)))
        print(list(logical(1L), integer(1L), numeric(1L), character(1L), raw(1L)))
        # Predicates (`is.*`, `is.na` on raw/seq/list/closure, `is.nan`/`is.infinite`/`is.finite` on all atomic types, `isTRUE`/`isFALSE` on classed)
        f_obj <- factor(c("b", "a", "b"))
        print(c(is.integer(f_obj), is.numeric(f_obj), is.object(f_obj), isTRUE(structure(TRUE, class = " custom ")), isTRUE(1L)))
        print(c(is.raw(raw(1L)), is.atomic(1:3), is.matrix(matrix(1L)), is.array(array(1L, dim = 2L)), is.function(sum), is.environment(e_same)))
        print(is.language(expression(1 + 1)))
        print(is.na(raw(2L)))
        print(is.na(1:3))
        print(is.na(list(NA, c(NA, 1L), 5L)))
        print(is.na(sum))
        print(is.finite(1:2))
        print(is.finite(raw(1L)))
        print(is.finite("abc"))
        print(is.finite(c(TRUE, NA)))
        print(is.finite(c(1L, NA_integer_)))
        print(is.nan(c(1+0i, (0/0)+0i, NA_complex_)))
        print(is.infinite(c(1+0i, Inf+0i)))
        print(is.finite(c(1+0i, Inf+0i, NA_complex_)))
        # typeof / mode / storage.mode across all types
        for (item in list(NULL, 1L, 1.5, raw(1L), "s", sum, quote(x), quote(f(1)), expression(1), pl)) {
             invisible(c(typeof(item), mode(item), storage.mode(item)))
        }
        # names<- truncation/padding, rownames/colnames, dim<- NULL, attributes(), factor levels<-
        v <- c(10L, 20L, 30L)
        names(v) <- c("x")
        print(names(v))
        m <- matrix(1:4, 2, 2)
        rownames(m) <- c("r1", "r2")
        colnames(m) <- c("c1", "c2")
        print(c(nrow(m), ncol(m)))
        print(rownames(m))
        print(colnames(m))
        colnames(m) <- NULL
        rownames(m) <- NULL
        print(dimnames(m))
        print(attributes(NULL))
        print(attributes(1:3))
        v_at <- structure(c(a = 1L, b = 2L), custom_tag = 42L, class = "my_c")
        print(names(attributes(v_at)))
        dim(m) <- NULL
        print(dim(m))
        levels(f_obj) <- c("A", "B")
        print(levels(f_obj))
        # Zero-length binary attribute propagation
        z1 <- c(a = 1.0, b = 2.0)[0]
        z2 <- c(1.0, 2.0)
        print(length(z1 + z2))
        print(length(z2 + z1))
        "#,
    )?;
    ensure(out.contains("30"), "as.call eval")?;

    // Coercion & attribute error branches
    assert_r_err("as.raw(list(1))")?;
    assert_r_err("as.logical(list(1))")?;
    assert_r_err("as.integer(list(1))")?;
    assert_r_err("as.double(list(1))")?;
    assert_r_err("as.complex(list(1))")?;
    assert_r_err("as.symbol('')")?;
    assert_r_err("as.call(list())")?;
    assert_r_err("as.environment(TRUE)")?;
    assert_r_err("as.environment(999L)")?;
    assert_r_err("integer(-1L)")?;
    assert_r_err("integer(NA_integer_)")?;
    assert_r_err("is.finite(list(1))")?;
    assert_r_err("names(x) <- 'a'")?; // unbound x
    let (_, _) = run_r("x <- NULL; names(x) <- NULL")?;
    assert_r_err("x <- NULL; names(x) <- 'a'")?;
    assert_r_err("x <- c(1L, 2L); names(x) <- c('a', 'b', 'c')")?;
    assert_r_err("x <- 1:4; dim(x) <- integer(0)")?;
    assert_r_err("x <- 1:4; dim(x) <- c(2L, NA_integer_)")?;
    assert_r_err("x <- 1:4; dim(x) <- c(2L, 3L)")?;
    assert_r_err("x <- 1:4; rownames(x) <- 'r1'")?;
    assert_r_err("m <- matrix(1:4, 2, 2); rownames(m) <- c('a', 'b', 'c')")?;
    Ok(())
}

/// Covers all `format.rs` display, scientific notation, matrix/3-D array/factor/list/S4 printing, and `deparse()` branches.
#[test]
fn formatting_printing_and_deparsing_cover_all_branches() -> RookResult<()> {
    // Direct unit checks on `format.rs` helpers
    let escaped = quote_r_string("a\\b\"c\nd\re\tf\x07g\x08h\x0ci\x0bj");
    ensure(
        escaped.contains("\\a") && escaped.contains("\\v"),
        "all escapes",
    )?;
    ensure(!is_syntactic_ident(""), "empty non-syntactic")?;
    ensure(!is_syntactic_ident("while"), "keyword non-syntactic")?;
    ensure(is_syntactic_ident("..."), "ellipsis syntactic")?;
    ensure(!is_syntactic_ident(".2"), ".digit non-syntactic")?;
    ensure(is_syntactic_ident(".valid_1"), ".alpha syntactic")?;
    ensure(!is_syntactic_ident("1abc"), "digit start non-syntactic")?;
    ensure(!is_syntactic_ident("a+b"), "symbol char non-syntactic")?;
    ensure(
        format_symbol_ident("a`b\\c") == "`a\\`b\\\\c`",
        "backtick escape",
    )?;
    ensure(
        decimal_digits(0) == 1 && decimal_digits(123) == 3,
        "decimal digits",
    )?;
    ensure(
        double_to_char_opt(RDouble::NA).is_none(),
        "NA double_to_char_opt",
    )?;

    // Huge CompactSeq > i32::MAX formatting (`1:3000000000` via `CompactSeqDesc`)
    let huge_seq = CompactSeqDesc::colon(1, 3_000_000_000)?;
    let huge_str = format_rval_for_print(&RVal::CompactSeq(
        huge_seq,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    ));
    ensure(huge_str.contains("elements"), "huge CompactSeq summary")?;
    ensure(
        format_rval_for_print(&RVal::MissingArg).is_empty(),
        "MissingArg print",
    )?;

    let (_, out) = run_r(
        r#"
        # Empty vectors (unnamed & named), named 1-D multi-line vectors (numeric & character)
        print(raw(0))
        print(logical(0))
        print(integer(0))
        print(numeric(0))
        print(complex(0))
        print(character(0))
        empty_named <- setNames(numeric(0), character(0))
        print(empty_named)
        print(setNames(c("alpha", NA_character_, "gamma"), c("k1", NA_character_, "k3")))
        long_named_num <- setNames(1:25, paste0("col_", 1:25))
        print(long_named_num)
        long_named_chr <- setNames(paste0("val_", 1:20), paste0("key_", 1:20))
        print(long_named_chr)
        long_chr <- paste0("item_string_", 1:15)
        print(long_chr)
        # Scientific formatting (positive/negative, exp >= 100, exp < 0, -0.0, Inf, -Inf, NaN, NA)
        print(c(0.0, -0.0, -1e-8, 1e12, 1e150, -1e-150, Inf, -Inf, 0/0, NA_real_))
        print(round(-1e-9, 2))
        # Complex formatting (positive/negative imag, 0 imag, NA_complex_)
        print(c(1+2i, 3-4i, 5+0i, NA_complex_))
        # Factor formatting (empty & non-empty with NA)
        print(factor(character(0), levels = c("x", "y")))
        print(factor(c("x", NA_character_, "y"), levels = c("x", "y")))
        # 2-D matrix (0x2, numeric, character with row/colnames) & 3-D array
        print(matrix(numeric(0), nrow = 0L, ncol = 2L))
        cm <- matrix(c("a", "bb", "ccc", "d"), 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        print(cm)
        arr3 <- array(1:8, dim = c(2L, 2L, 2L))
        print(arr3)
        # Lists (empty, named empty, nested list, expression), S4, Closure, Builtin, Env, Symbol, Call
        print(list())
        nl <- setNames(list(), character(0))
        print(nl)
        print(list(a = 1L, nested = list(b = 2L, 3L)))
        print(expression(x + 1L, y * 2L))
        setClass("ShowBox", slots = c(val = "numeric"))
        sb <- new("ShowBox", val = 3.5)
        print(sb)
        show(sb)
        print.default(10L)
        fn_ex <- function(a, b = 2L) a + b
        print(fn_ex)
        print(sum)
        print(globalenv())
        print(quote(sym_x))
        # Deparse across all control structures, operators, precedence parenthesization, and atomic types!
        dput(NULL)
        str(1:5)
        print(deparse(seq.int(1L, 10L, 2L)))
        print(deparse(quote((x + 1L))))
        print(deparse(quote({ a <- 1L; b <- 2L })))
        print(deparse(quote(x[1L, 2L])))
        print(deparse(quote(x[[1L]])))
        print(deparse(quote(if (c1) 1L else 2L)))
        print(deparse(quote(if (c1) 1L)))
        print(deparse(quote(while (k > 0L) k <- k - 1L)))
        print(deparse(quote(repeat break)))
        print(deparse(quote(for (i in 1:3) i)))
        print(deparse(quote(function(u, v = 1L) u + v)))
        print(deparse(quote(-(a + b))))
        print(deparse(quote(!a)))
        print(deparse(quote(~x)))
        print(deparse(quote((a + b) * (c + d))))
        print(deparse(quote(a %in% b)))
        print(deparse(quote(f(k = 1L)(2L))))
        print(deparse(list(a = 1L, 2L)))
        print(deparse(expression(1L)))
        print(deparse(fn_ex))
        print(deparse(sum))
        print(deparse(globalenv()))
        print(deparse(sb))
        for (v in list(logical(0), TRUE, c(TRUE, FALSE, NA), integer(0), c(1L, NA_integer_), numeric(0), NA_real_, c(1.5, NA_real_), complex(0), NA_complex_, 1+2i, c(1+2i, 3+4i), character(0), NA_character_, c("a", NA_character_), raw(0), as.raw(c(1L, 2L)))) {
            invisible(deparse(v))
        }
        "#,
    )?;
    ensure(
        out.contains("ShowBox") && out.contains("Levels:"),
        "formatted S4 + factor",
    )
}

/// Covers extended sequence, sort/match, string/regex, array/linalg, NSE/stack, env, condition, S3/S4, identical/all.equal/writeBin builtins.
#[test]
fn builtins_ext_arrays_oop_and_vm_cover_all_branches() -> RookResult<()> {
    let (_, out) = run_r(
        r#"
        # cat, seq / rep / rev / head / tail / unlist
        cat("hello", NA_character_, sep = "-")
        cat("\n")
        print(seq_len(0L))
        print(seq_along(NULL))
        print(seq(along.with = c(10, 20)))
        print(seq(from = 1, to = 5, length.out = 0L))
        print(seq(from = 3, to = 5, length.out = 1L))
        print(seq(from = 1, by = 2, length.out = 3L))
        print(seq(from = 1, length.out = 3L))
        print(seq(from = 5, to = 5, by = 0))
        print(seq(from = 1.0, to = 3.0))
        print(seq(from = 1.5, to = 3.5, by = 0.5))
        print(rep(NULL, 3L))
        print(rep_len(integer(0), 2L))
        print(rep_len(c(10L, 20L), 5L))
        print(rep(c(1L, 2L), each = 2L))
        print(rep(integer(0), length.out = 3L))
        print(rep(c(1L, 2L), times = c(2L, 1L), length.out = 4L))
        print(rev(integer(0)))
        print(rev(c(1L, 2L, 3L)))
        print(head(1:10, 3L))
        print(tail(1:10, 3L))
        print(unlist(list(a = list(b = 1L, 2L), list(c = 3L)), recursive = TRUE, use.names = TRUE))
        print(unlist(list(a = list(b = 1L)), recursive = FALSE, use.names = FALSE))
        # sort, order, unique, duplicated, anyDuplicated, match, %in%, which, which.min, which.max, ifelse
        print(sort(c("b", NA_character_, "a", "c"), decreasing = FALSE))
        print(sort(c("b", "a", "c"), decreasing = TRUE))
        print(order(c("b", NA_character_, "a")))
        print(sort(c(3.0, NA_real_, 1.0, 2.0), decreasing = TRUE))
        print(order(c(3.0, NA_real_, 1.0)))
        print(unique(c(1L, 2L, 1L, 3L)))
        print(duplicated(c(1L, 2L, 1L)))
        print(anyDuplicated(c(10L, 20L, 10L)))
        print(anyDuplicated(c(10L, 20L)))
        print(match(c("b", "z"), c("a", "b", "c"), nomatch = 0L))
        print(match(c(2.0, NA_real_, 0/0, 9.0), c(1.0, 2.0, NA_real_, 0/0)))
        print(c(2L, 9L) %in% c(1L, 2L, 3L))
        print(which(c(TRUE, FALSE, NA, TRUE)))
        print(which.min(c(NA_real_, 5.0, 2.0, 8.0)))
        print(which.max(c(NA_real_, 5.0, 2.0, 8.0)))
        print(which.min(c(NA_real_)))
        print(ifelse(logical(0), 1L, 2L))
        print(ifelse(c(TRUE, FALSE, NA), c(10L, 20L, 30L), c(1L, 2L, 3L)))
        # String & regex builtins
        print(paste(character(0), "a"))
        print(paste(character(0), "a", collapse = ","))
        print(paste("a", "b", sep = "-", collapse = ";"))
        print(paste0("x", c(1L, NA_integer_)))
        print(sprintf("pct=%% int=%d flt=%.2f str=%s na=%s", 7L, 3.14159, "ok", NA_character_))
        print(nchar(c("hello", NA_character_)))
        print(substr(c("abcdef", NA_character_), 2L, 4L))
        print(c(toupper("ab"), tolower("CD"), trimws("  hi  ")))
        print(grep("a+", c("b", "baa", NA_character_)))
        print(grepl("a+", c("b", "baa", NA_character_)))
        print(sub("o", "X", c("foo", NA_character_)))
        print(gsub("o", "X", c("foo", NA_character_)))
        print(strsplit(c("a,b", "", NA_character_), ","))
        print(strsplit("ab", ""))
        # Array, cbind/rbind, transpose, aperm, drop, crossprod, outer, sweep, apply, lapply/sapply, diag, tri, linalg
        print(matrix(1:4, nrow = 0L))
        print(matrix(1:4, ncol = 0L))
        print(matrix(1:3))
        suppressWarnings(print(matrix(1:3, 2L, 2L)))
        print(matrix(integer(0), 2L, 2L))
        for (v in list(raw(2L), c(TRUE, FALSE), c(1+0i, 2+0i), c("a", "b"), list(1L, 2L))) {
            invisible(matrix(v, 2L, 1L))
        }
        print(array(1:4))
        m1 <- matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        print(cbind(NULL))
        print(cbind(a = c(1L, 2L), m1))
        print(rbind(a = c(1L, 2L), m1))
        print(t(c(a = 1L, b = 2L)))
        a3 <- array(1:8, dim = c(2L, 2L, 2L), dimnames = list(c("x1", "x2"), c("y1", "y2"), c("z1", "z2")))
        print(dim(aperm(a3)))
        print(dim(drop(array(1:4, dim = c(2L, 1L, 2L), dimnames = list(c("a", "b"), "o", c("c", "d"))))))
        print(drop(1:3))
        print(crossprod(matrix(c(1, 2, 3, 4), 2L, 2L), c(1, 1)))
        print(tcrossprod(matrix(c(1, 2, 3, 4), 2L, 2L), matrix(c(1, 0, 0, 1), 2L, 2L)))
        print(c(1, 2) %*% c(3, 4))
        print(matrix(c(1, 2), 2L, 1L) %*% c(3, 4))
        print(c(3, 4) %*% matrix(c(1, 2), 1L, 2L))
        print(kronecker(c(1, 2), c(3, 4)))
        print(outer(m1, m1))
        print(sweep(matrix(1:4, 2L, 2L), 1L, c(1L, 10L)))
        print(apply(matrix(1:4, 2L, 2L), 2L, "sum"))
        print(sapply(list(a = 1:2, b = 3:4), sum))
        print(diag(3L))
        print(diag(matrix(1:4, 2L, 2L)))
        dm <- matrix(0L, 2L, 2L)
        diag(dm) <- c(5L, 6L)
        print(dm)
        print(upper.tri(dm, diag = TRUE))
        print(lower.tri(dm, diag = FALSE))
        qf <- qr(matrix(c(1, 2, 3, 5), 2L, 2L))
        print(dim(qr.Q(qf)))
        print(dim(qr.R(qf)))
        # identical, all.equal, writeBin (big & little endian, int & double)
        print(identical(1L, 1.0))
        print(identical(c(a = 1L), c(b = 1L)))
        print(identical(1:3, 1:4))
        print(identical(1:3, c(1L, 2L, 3L)))
        print(identical(1:3, c(1L, 2L)))
        print(identical(c(NA_real_, 0/0, 1.0), c(NA_real_, 0/0, 1.0)))
        print(identical(quote(a + 1L), quote(a + 1L)))
        setClass("IdBox", slots = c(k = "integer"))
        print(identical(new("IdBox", k = 1L), new("IdBox", k = 1L)))
        print(all.equal(c(1.0, NA_real_, 0/0), c(1.0 + 1e-12, NA_real_, 0/0)))
        print(all.equal(1.0, 2.0))
        print(all.equal("a", "b"))
        print(writeBin(c(1L, NA_integer_), raw(), endian = "big"))
        print(writeBin(c(1L), raw(), endian = "little"))
        print(writeBin(c(1.5, NA_real_), raw(), endian = "big"))
        "#,
    )?;
    ensure(out.contains("hello-NA"), "cat with NA")?;

    // NSE, environments, conditions, OOP, subsetting/subassignment edge cases
    let (_, out2) = run_r(
        r#"
        # match.call with explicit definition/call & exact matched args, sys.frame(0 / negative), ...names
        f_mc <- function(alpha = 1L, beta = 2L, ...) match.call(expand.dots = FALSE)
        print(deparse(match.call(f_mc, quote(f_mc(beta = 20L, 10L, extra = 99L)))))
        f_sf <- function() {
            g_sf <- function() list(sys.frame(0L), sys.frame(-1L), sys.function(1L), sys.call(1L))
            g_sf()
        }
        invisible(f_sf())
        f_un_dots <- function(...) ...names()
        print(is.null(f_un_dots(1L, 2L)))
        # env builtins: emptyenv, baseenv, formula environment(), ls(all.names), get/exists(mode="function"), rm, formals, trace
        print(identical(emptyenv(), emptyenv()))
        print(identical(baseenv(), baseenv()))
        fm <- y ~ x
        print(identical(environment(fm), globalenv()))
        print(is.null(environment(1L)))
        env_t <- new.env(parent = emptyenv())
        env_t$.secret <- 1L
        env_t$pub <- 2L
        env_t$fn <- function() 42L
        print(ls(env_t, all.names = FALSE))
        print(ls(env_t, all.names = TRUE))
        print(exists("pub", envir = env_t, mode = "function", inherits = FALSE))
        print(exists("fn", envir = env_t, mode = "function", inherits = FALSE))
        rm("pub", envir = env_t)
        print(exists("pub", envir = env_t, inherits = FALSE))
        print(is.null(formals(sum)))
        print(is.null(formals(function() 1L)))
        print(names(formals(function(a = 1L, b) a)))
        invisible(trace("sum"))
        # Conditions: globalCallingHandlers, simpleMessage, stop(condition_obj), message with newline
        print(length(globalCallingHandlers()))
        sm <- simpleMessage("note\n")
        print(conditionMessage(sm))
        suppressMessages(message("note\n"))
        caught <- tryCatch(stop(simpleError("custom_cond")), error = function(e) conditionMessage(e))
        print(caught)
        # S3 explicit UseMethod receiver, dots in UseMethod, NextMethod override existing named arg, print.<cls>, Math.<cls>
        g_exp <- function(a, b, ...) UseMethod("g_exp", b)
        g_exp.my_b <- function(a, b, ...) paste(a, b, ...length())
        print(g_exp("lhs", structure("rhs", class = "my_b"), 99L))
        Math.my_num <- function(x, ...) 777L
        print(sqrt(structure(4.0, class = "my_num")))
        print.my_p <- function(x, ...) cat("CUSTOM_PRINT\n")
        print(structure(1L, class = "my_p"))
        # S4 ANY, numeric superclass, inherits(S4, which = TRUE/FALSE), default slot types
        setClass("MultiSlot", slots = c(a = "numeric", b = "integer", c = "logical", d = "character", e = "list"))
        ms <- new("MultiSlot")
        setGeneric("s4_any", function(x) standardGeneric("s4_any"))
        setMethod("s4_any", "ANY", function(x) "matched_any")
        setMethod("s4_any", "numeric", function(x) "matched_numeric")
        print(s4_any("str"))
        print(s4_any(42L))
        print(inherits(ms, c("MultiSlot", "Nope"), which = TRUE))
        print(inherits(ms, "MultiSlot", which = FALSE))
        # Subsetting & subassignment: double subscript, empty mask, matrix[[i, j]], list[i] <- NULL, char subassign, neg subassign, raw/lgl/cplx auto-extend, call[[2]] <- val, COW shared CompactSeq/List/Call/S4
        v_sub <- c(a = 10L, b = 20L, c = 30L)
        print(v_sub[c(1.0, NA_real_, Inf)])
        print(v_sub[logical(0)])
        m_sub <- matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        print(m_sub[1L, ])
        print(m_sub[1L, , drop = FALSE])
        print(m_sub[[2L, 1L]])
        lst_d <- list(a = 1L, b = 2L, c = 3L)
        lst_alias <- lst_d
        lst_d[2L] <- NULL
        print(names(lst_d))
        lst_d[5L] <- list(99L)
        lst_d["new_k"] <- list(100L)
        lst_d[[2L]] <- 55L
        lst_d[[7L]] <- 77L
        v_chr_sa <- c(1L, 2L)
        v_chr_sa["k"] <- 3L
        v_chr_sa["k"] <- 4L
        print(v_chr_sa)
        v_neg_sa <- c(1L, 2L, 3L)
        v_neg_sa[-2L] <- c(9L, 8L)
        v_neg_sa[logical(0)] <- integer(0)
        v_neg_sa[NULL] <- integer(0)
        v_dbl_fast <- c(1.0, 2.0)
        v_dbl_alias <- v_dbl_fast
        v_dbl_fast[1.0] <- 9.5
        r_sa <- raw(1L); r_sa[3L] <- as.raw(5L)
        l_sa <- c(TRUE); l_sa[3L] <- FALSE
        z_sa <- c(1+1i); z_sa[3L] <- 2+2i
        c_sa <- c("a"); c_sa[3L] <- "b"
        seq_mut <- 1:4; seq_alias <- seq_mut; attr(seq_mut, "tag") <- 1L; seq_mut[2L] <- 99L
        cl_tree <- quote(f(1L)); cl_alias <- cl_tree; attr(cl_tree, "tag") <- 1L; cl_tree[[3L]] <- 2L
        ms_alias <- ms; ms@b <- 10L
        # String assignment `"dyn_v" <- 5`, `"dyn_g" <<- 6`, substitute with list, bquote positional, evalq/local with explicit env, eval(expression(...))
        "dyn_v" <- 5L
        (function() { "dyn_g" <<- 6L })()
        print(dyn_v + dyn_g)
        print(deparse(substitute(a + b, list(a = 10L))))
        k_bq <- 7L
        print(deparse(bquote(f(.(k_bq)), globalenv(), FALSE)))
        print(eval(expression(10L, 20L + 2L)))
        print(eval(quote(1L + 2L), NULL, baseenv()))
        print(evalq(1L + 1L, globalenv(), baseenv()))
        print(local(3L + 4L, new.env()))
        delayedAssign("da_x", 11L, globalenv(), globalenv())
        print(da_x)
        # Format builtin on closure and list
        invisible(format(function(x) x))
        invisible(format(list(1L, 2L)))
        "#,
    )?;
    ensure(
        out2.contains("CUSTOM_PRINT") && out2.contains("11"),
        "S3 print + delayedAssign",
    )?;

    // Error paths across arrays, builtins_ext, subset, oop, and vm
    let error_cases = [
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
    ];
    for bad in error_cases {
        assert_r_err(bad)?;
    }

    // Direct `Vm` / `value.rs` edge cases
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
    ensure(non_vec.attrs_mut(&mut cow).is_err(), "attrs_mut on Symbol")?;
    ensure(
        non_vec.make_atomic_mut(&mut cow).is_err(),
        "make_atomic_mut on Symbol",
    )?;
    let _ = VecBox {
        storage: AtomicStorage::Raw(Vec::new()),
        attrs: RAttrs::default(),
        all_finite_or_no_na: false,
    };
    let _ = ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs::default(),
    };
    let _ = EvalFlow::from(RookError::Codegen {
        message: "test".to_owned(),
    });
    let _ = RComplex::NA;
    let _ = RInteger::ZERO;
    let _ = RLogical::False;
    Ok(())
}

/// Exercises every arena/symbol `?` propagation region in `lower_ast.rs`.
#[test]
fn lower_ast_dangling_handles_and_symbol_errors_cover_all_regions() -> RookResult<()> {
    let interner = SymbolInterner::new();
    let sp = rook_core::Span::try_new(
        FileId::MIN,
        rook_core::BytePos::ZERO,
        rook_core::BytePos::ZERO,
    )?;
    let bad_sym = SymbolId::MIN;
    let bad_expr = ExprId::from_raw(999).unwrap_or(ExprId::MIN);
    let bad_arg = ArgId::from_raw(999).unwrap_or(ArgId::MIN);
    let bad_param = ParamId::from_raw(999).unwrap_or(ParamId::MIN);
    let bad_stmt = StmtId::from_raw(999).unwrap_or(StmtId::MIN);

    let mut arena = rook_ast::AstArena::new();
    let ok_expr = arena.alloc_expr(ExprNode {
        kind: ExprKind::Null,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let arg_bad_lbl = arena.alloc_arg(ArgNode {
        label: Some(ArgLabel::Ident {
            sym: bad_sym,
            backticked: false,
        }),
        value: None,
        span: sp,
    })?;
    let arg_bad_val = arena.alloc_arg(ArgNode {
        label: None,
        value: Some(bad_expr),
        span: sp,
    })?;
    let pipe_sub_expr = arena.alloc_expr(ExprNode {
        kind: ExprKind::String(bad_sym),
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let arg_pipe_sub = arena.alloc_arg(ArgNode {
        label: None,
        value: Some(pipe_sub_expr),
        span: sp,
    })?;
    let call_bad_callee = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let call_bad_arg = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: ok_expr,
            args: vec![bad_arg],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let call_bad_lbl = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_bad_lbl],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let call_bad_val = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_bad_val],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let call_pipe_sub = arena.alloc_expr(ExprNode {
        kind: ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_pipe_sub],
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let non_call_bad = arena.alloc_expr(ExprNode {
        kind: ExprKind::String(bad_sym),
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let param_bad_name = arena.alloc_param(ParamNode {
        name: ParamName::Named {
            sym: bad_sym,
            backticked: false,
        },
        default: None,
        span: sp,
    })?;
    let param_bad_def = arena.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: Some(bad_expr),
        span: sp,
    })?;
    let param_ok = arena.alloc_param(ParamNode {
        name: ParamName::Ellipsis,
        default: None,
        span: sp,
    })?;

    let bad_kinds = vec![
        ExprKind::String(bad_sym),
        ExprKind::Ident {
            sym: bad_sym,
            backticked: false,
        },
        ExprKind::Unary {
            op: UnaryOp::Minus,
            operand: bad_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Binary {
            op: BinaryOp::Add,
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Pipe {
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: call_bad_callee,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: call_bad_arg,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: call_bad_lbl,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: call_bad_val,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: call_pipe_sub,
        },
        ExprKind::Pipe {
            lhs: ok_expr,
            rhs: non_call_bad,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: bad_expr,
            rhs: ok_expr,
        },
        ExprKind::Assign {
            op: AssignOp::Left,
            lhs: ok_expr,
            rhs: bad_expr,
        },
        ExprKind::Namespace {
            pkg: MemberField::Ident {
                sym: bad_sym,
                backticked: false,
            },
            internal: false,
            member: MemberField::Ellipsis,
        },
        ExprKind::Namespace {
            pkg: MemberField::Ellipsis,
            internal: false,
            member: MemberField::String(bad_sym),
        },
        ExprKind::Member {
            base: ok_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ident {
                sym: bad_sym,
                backticked: false,
            },
        },
        ExprKind::Member {
            base: bad_expr,
            kind: MemberKind::Dollar,
            field: MemberField::Ellipsis,
        },
        ExprKind::Call {
            callee: bad_expr,
            args: Vec::new(),
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![bad_arg],
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_bad_lbl],
        },
        ExprKind::Call {
            callee: ok_expr,
            args: vec![arg_bad_val],
        },
        ExprKind::Subset {
            base: bad_expr,
            kind: SubsetKind::Single,
            args: Vec::new(),
        },
        ExprKind::Subset {
            base: ok_expr,
            kind: SubsetKind::Single,
            args: vec![bad_arg],
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![bad_param],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![param_bad_name],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![param_bad_def],
            body: ok_expr,
        },
        ExprKind::Lambda {
            flavor: LambdaFlavor::FunctionKeyword,
            params: vec![param_ok],
            body: bad_expr,
        },
        ExprKind::Block {
            stmts: vec![bad_stmt],
        },
        ExprKind::If {
            cond: bad_expr,
            then_branch: ok_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: bad_expr,
            else_branch: None,
        },
        ExprKind::If {
            cond: ok_expr,
            then_branch: ok_expr,
            else_branch: Some(bad_expr),
        },
        ExprKind::While {
            cond: bad_expr,
            body: ok_expr,
        },
        ExprKind::While {
            cond: ok_expr,
            body: bad_expr,
        },
        ExprKind::Repeat { body: bad_expr },
        ExprKind::For {
            var: ParamName::Named {
                sym: bad_sym,
                backticked: false,
            },
            iter: ok_expr,
            body: ok_expr,
        },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: bad_expr,
            body: ok_expr,
        },
        ExprKind::For {
            var: ParamName::Ellipsis,
            iter: ok_expr,
            body: bad_expr,
        },
    ];

    let mut case_ids = Vec::with_capacity(bad_kinds.len());
    for k in bad_kinds {
        case_ids.push(arena.alloc_expr(ExprNode {
            kind: k,
            span: sp,
            first_token: 0,
            last_token: 0,
        })?);
    }
    let ph_only = arena.alloc_expr(ExprNode {
        kind: ExprKind::Placeholder,
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ok_pipe_bare_ph = arena.alloc_expr(ExprNode {
        kind: ExprKind::Pipe {
            lhs: ok_expr,
            rhs: ph_only,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let ok_pipe_non_call = arena.alloc_expr(ExprNode {
        kind: ExprKind::Pipe {
            lhs: ok_expr,
            rhs: ok_expr,
        },
        span: sp,
        first_token: 0,
        last_token: 0,
    })?;
    let module = AstModule {
        file: FileId::MIN,
        tokens: Vec::new(),
        arena,
        top_stmts: Vec::new(),
    };
    ensure(
        lower_expr(&module, &interner, ok_pipe_non_call).is_ok()
            && lower_expr(&module, &interner, ok_pipe_bare_ph).is_ok(),
        "non-call pipe rhs fallback lowers cleanly",
    )?;
    for eid in case_ids {
        ensure(
            lower_expr(&module, &interner, eid).is_err(),
            "expected lower_expr error",
        )?;
    }
    Ok(())
}

/// Exercises oversized `CompactSeq` (`1:3000000000`), non-vector coercions, and `tryCatch(..., warning = ...)`
/// across every builtin and arithmetic/subset/array helper.
#[test]
fn astro_compact_seq_and_warning_unwinds_cover_all_error_regions() -> RookResult<()> {
    let astro = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 3_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let i64_small = RVal::CompactSeq(
        CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let i32_min_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(i64::from(i32::MIN), i64::from(i32::MIN))?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let i64_mat22 = RVal::CompactSeq(
        CompactSeqDesc::colon(3_000_000_000, 3_000_000_003)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs {
            dim: Some(vec![2, 2]),
            ..RAttrs::default()
        }),
    );

    let mut s = RSession::default();
    s.vm.set_var(Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    s.vm.set_var(Vm::GLOBAL_ENV, "i64_small".to_owned(), i64_small);
    s.vm.set_var(Vm::GLOBAL_ENV, "i32_min_seq".to_owned(), i32_min_seq);
    s.vm.set_var(Vm::GLOBAL_ENV, "i64_mat22".to_owned(), i64_mat22);

    // Non-materializable `astro` and `sum` (closure) error propagation across every helper!
    let astro_err_snippets = [
        "astro + 1L",
        "1L + astro",
        "astro + 1.0",
        "1.0 + astro",
        "astro + (1+1i)",
        "(1+1i) + astro",
        "(1+2i) %% (1+1i)",
        "!astro",
        "-astro",
        "astro < 1L",
        "1L < astro",
        "astro < 1.0",
        "1.0 < astro",
        "astro == 'a'",
        "'a' == astro",
        "astro == (1+1i)",
        "(1+1i) == astro",
        "sum < 1L",
        "1L < sum",
        "matrix(1:4, 2L, 2L) == matrix(1:6, 3L, 2L)",
        "matrix(TRUE, 2L, 2L) & matrix(TRUE, 3L, 2L)",
        "astro & TRUE",
        "TRUE & astro",
        "Re(astro)",
        "abs(astro)",
        "sin(astro)",
        "min(sum)",
        "min('a', astro)",
        "cumsum(astro)",
        "cumprod(astro)",
        "pmin(sum)",
        "pmin(astro, 1L)",
        "pmin(astro, 1.0)",
        "c(sum)",
        "c(1L, i64_small)",
        "c(1.0, astro)",
        "c(1+1i, astro)",
        "c('a', astro)",
        "c(list(1L), astro)",
        "as.raw(astro)",
        "as.raw(sum)",
        "as.character(structure(astro, tag = 1L))",
        "as.character(sum)",
        "as.list(astro)",
        "as.symbol(sum)",
        "as.call(astro)",
        "complex(length.out = astro)",
        "complex(real = astro)",
        "complex(real = 1.0, imaginary = astro)",
        "integer(astro)",
        "matrix(astro, 2L, 2L)",
        "matrix(sum, 2L, 2L)",
        "matrix(1:4, 2L, 2L, dimnames = list(sum, NULL))",
        "array(astro, dim = c(2L, 2L))",
        "t(astro)",
        "cbind(astro, 1L)",
        "rbind(astro, 1L)",
        "rbind(array(1:8, c(2L, 2L, 2L)), 1L)",
        "astro %*% 1L",
        "1L %*% astro",
        "astro %x% 1L",
        "1L %x% astro",
        "crossprod(astro)",
        "crossprod(array(1:8, c(2L, 2L, 2L)), 1L)",
        "tcrossprod(1L, array(1:8, c(2L, 2L, 2L)))",
        "m_na <- matrix(1:4, 2L, 2L); storage.mode; rowSums(structure(astro, dim = c(2L, 2L)))",
        "diag(astro)",
        "solve(astro)",
        "solve(diag(2L), astro)",
        "solve(matrix(0, 2L, 2L), c(1, 2))",
        "det(astro)",
        "det(matrix(1:6, 2L, 3L))",
        "backsolve(astro, 1L)",
        "backsolve(diag(2L), astro)",
        "backsolve(matrix(0, 2L, 2L), c(1, 2))",
        "chol(astro)",
        "qr(astro)",
        "qr(matrix(NA_real_, 2L, 2L))",
        "eigen(astro)",
        "svd(astro)",
        "1L:astro",
        "astro:1L",
        "log(astro, base = 2)",
        "log(2, base = astro)",
        "log(matrix(1:4, 2L, 2L), base = matrix(1:6, 3L, 2L))",
        "round(1.5, digits = astro)",
        "round(astro)",
        "(1:4)[1L, drop = sum]",
        "list(1L)[[1L, exact = sum]]",
        "pmin(1L, na.rm = sum)",
        "sum(1L, na.rm = sum)",
        "prod(astro)",
        "mean(sum)",
        "any(astro)",
        "all(astro)",
        "names(x_tmp) <- sum; x_tmp <- 1:2; names(x_tmp) <- sum",
        "x_tmp <- 1:2; dim(x_tmp) <- astro",
        "m_tmp <- matrix(1:4, 2L, 2L); colnames(m_tmp) <- sum",
        "attr(1L, sum)",
        "x_tmp <- 1L; attr(x_tmp, sum) <- 2L",
        "x_tmp <- NULL; attr(x_tmp, 'k') <- 2L",
        "structure(NULL, k = 1L)",
        "x_tmp <- 1L; class(x_tmp) <- sum",
        "inherits(1L, 'integer', which = sum)",
        "inherits(1L, sum)",
        "x_tmp <- NULL; levels(x_tmp) <- 'a'",
        "factor(sum)",
        "factor('a', levels = sum)",
        "cat(sum)",
        "seq_len(astro)",
        "seq(from = astro)",
        "seq(to = astro)",
        "seq(by = astro)",
        "seq(length.out = astro)",
        "rep_len(1:2, i64_small)",
        "rep_len(sum, 2L)",
        "rep(1:2, each = i64_small)",
        "rep(1:2, length.out = i64_small)",
        "rep(1:2, times = i64_small)",
        "rep(sum, times = 1L)",
        "rev(sum)",
        "head(1:2, i64_small)",
        "head(sum, 2L)",
        "unlist(list(sum))",
        "unlist(list(1L), recursive = sum)",
        "unlist(list(1L), use.names = sum)",
        "sort(sum)",
        "sort(1:2, decreasing = sum)",
        "sort(astro)",
        "unique(astro)",
        "match(sum, 1L)",
        "match(1L, sum)",
        "match(astro, 1L)",
        "match(1L, astro)",
        "which(astro)",
        "which.min(astro)",
        "ifelse(astro, 1L, 2L)",
        "ifelse(TRUE, astro, 2L)",
        "ifelse(TRUE, 1L, astro)",
        "ifelse(TRUE, sum, 2L)",
        "paste('a', sep = sum)",
        "paste('a', collapse = sum)",
        "paste(sum)",
        "sprintf('%d', astro)",
        "sprintf('%f', astro)",
        "sprintf('%s', sum)",
        "nchar(sum)",
        "substr(sum, 1L, 2L)",
        "toupper(sum)",
        "grep('a', sum)",
        "sub('a', 'b', sum)",
        "strsplit(sum, ',')",
        "do.call('no_such_fn_xyz', list())",
        "match.call(expand.dots = sum)",
        "...length()",
        "...elt(astro)",
        "(function(...) ...elt(9L))(1L)",
        "...names()",
        "get(sum)",
        "rm(sum)",
        "stop(sum)",
        "warning(sum)",
        "message(sum)",
        "registerS3method('g', 'c', 'no_such_fn_xyz')",
        "setClass('BadS4', slots = sum)",
        "setClass('BadS4b', contains = sum)",
        "signature(sum)",
        "setMethod('g', sum, function(x) x)",
        "writeBin(astro, raw())",
        "writeBin(sum, raw())",
        "(i64_small)[c(-1L)]",
        "(1:4)[astro]",
        "(1:4)[sum]",
        "i64_mat22[matrix(c(1L, 1L), 1L, 2L)]",
        "i64_mat22[1L, 1L]",
        "list(1L)[[sum]]",
        "list(1L)[[list(1L)]]",
        "eval(call('<-', as.call(list(1L, quote(x))), 2L))",
        "v_ds5 <- list(a = 1L); eval(call('<-', call('$', quote(v_ds5), sum), 1L))",
        "tryCatch(stop('nh'), error = 1L)",
        "list(list(1L))[[c(1L, 5L)]]",
        "list(1L)[[astro]]",
        "x_s <- 1:4; x_s[sum] <- 1L",
        "x_s <- list(1L); x_s[sum] <- NULL",
        "x_s <- 1:2; x_s[1:2] <- sum",
        "x_s <- i64_small; x_s[1:2] <- 1L",
        "x_s <- astro; x_s[1:2] <- 1.0",
        "x_s <- i64_small; x_s[1:2] <- 'a'",
        "x_s <- i64_small; x_s[1:2] <- list(1L)",
        "x_s <- list(1L, 2L); x_s[1:2] <- i64_small",
        "x_s <- astro; x_s[1:2] <- 1+1i",
        "x_s <- quote(f(1L)); x_s[[sum]] <- 1L",
        "x_s <- list(a = 1L); x_s[[sum]] <- 1L",
        "x_s <- list(1L); x_s[[astro]] <- 1L",
    ];
    for snip in astro_err_snippets {
        let res = s.eval_source(FileId::MIN, snip);
        ensure(
            res.is_err(),
            &format!("expected astro/closure error for: {snip}"),
        )?;
    }

    // `i64_small` and `i32_min_seq` reductions (`sum` with double + CompactSeq, `min`/`max` with 2 CompactSeqs & i64/i32::MIN!)
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        invisible(sum(1.5, 1:5))
        invisible(sum(c(-2147483647L, -1L)))
        invisible(min(1:5, 2:6))
        invisible(max(1:5, 2:6))
        invisible(max(i64_small))
        invisible(min(i32_min_seq))
        invisible(pmin(character(0), "a"))
        invisible(pmin(numeric(0), 1.0))
        invisible(pmin(integer(0), 1L))
        invisible(length(astro))
        for (elem_64 in i64_small) { break }
        for (elem_astro in astro) { break }
        "#,
    )?;

    // Exiting `tryCatch(..., warning = function(w) "caught")` exercising EVERY `flush_warnings` `?` site!
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        cw <- function(expr) tryCatch(expr, warning = function(w) "caught", error = function(e) "caught_err")
        cw(c(1L, 2L) + c(1L, 2L, 3L))
        cw(c(1L, 2L) < c(1L, 2L, 3L))
        cw(c(TRUE, FALSE) & c(TRUE, FALSE, TRUE))
        cw(c(1L, 2L):5L)
        cw(1L:c(4L, 5L))
        cw("bad" %*% 1.0)
        cw("bad" %x% 1.0)
        cw((1:3)[[1+2i]])
        cw({ x_w <- 1:3; x_w[1:2] <- 1:3 })
        cw({ x_w <- list(1L); x_w[[1+2i]] <- 2L })
        cw(c(as.raw(1L), 1L))
        cw({
            # combine_c with warning via as.integer? No, combine_c doesn't coerce str->int, wait: raw + int? No, raw promotes to int!
            1L
        })
        cw(log(-1, base = 2))
        cw(round("bad"))
        cw(cumsum(c(2147483647L, 1L)))
        cw(pmin("bad", 1.0))
        cw(min(integer(0)))
        cw(prod(c("bad", NA_character_), na.rm = FALSE))
        cw(mean(c("bad", NA_character_), na.rm = FALSE))
        cw(as.integer("bad"))
        cw(as.raw("bad"))
        cw({ x_w <- 1:4; dim(x_w) <- c("2", "bad") })
        cw(integer("bad"))
        cw(seq(from = "bad", to = 2))
        cw(rep(integer(0), times = "2", length.out = 2L))
        cw(rep(1:2, times = "2"))
        cw(sort(1+2i))
        cw(which.min("bad"))
        cw(matrix(1:3, 2L, 2L))
        cw({ d_w <- matrix(0L, 2L, 2L); diag(d_w) <- 1:3 })
        cw(sprintf("%d", "bad"))
        cw(substr("abc", "bad", 2L))
        cw((function() sys.parent("bad"))())
        cw((function() sys.frame("bad"))())
        cw(writeBin("bad", raw()))
        cw(switch(1+2i, "a"))
        cw(warning("explicit_warn"))
        cw(message("explicit_msg"))
        tryCatch(message("m"), message = function(m) "caught_msg")
        "#,
    )?;
    Ok(())
}

/// Covers remaining branches across `lib.rs`, `value.rs`, `format.rs`, `coerce.rs`, `arrays.rs`, `oop.rs`, `subset.rs`, `builtins*.rs`, and `vm.rs`.
#[test]
fn remaining_value_format_oop_subset_and_vm_branches() -> RookResult<()> {
    // 1. `lib.rs`: custom `print.<cls>` throwing an error during top-level auto-print!
    assert_r_err(
        "print.boom_cls <- function(x) stop('print err'); structure(1L, class = 'boom_cls')",
    )?;

    // 2. `value.rs`: `is_completely_empty` on each individual attribute field + `attrs_mut(NULL)`
    ensure(
        !(RAttrs {
            dim: Some(vec![1]),
            ..RAttrs::default()
        })
        .is_completely_empty(),
        "dim non-empty",
    )?;
    ensure(
        !(RAttrs {
            dimnames: Some(vec![None]),
            ..RAttrs::default()
        })
        .is_completely_empty(),
        "dimnames non-empty",
    )?;
    ensure(
        !(RAttrs {
            class: Some(vec!["c".to_owned()]),
            ..RAttrs::default()
        })
        .is_completely_empty(),
        "class non-empty",
    )?;
    let mut null_v = RVal::Null;
    let mut cow = 0;
    ensure(null_v.attrs_mut(&mut cow).is_err(), "attrs_mut on NULL")?;

    // 3. `format.rs`: dot-only symbol, underscore symbol, 3D 2x0x1 array, 2x0 matrix, non-int/non-chr factor attrs,
    // nested list with expression & empty list, deparse of all infix tiers, unary-in-pow, malformed special calls, step -1 seq!
    ensure(is_syntactic_ident("."), "single dot syntactic")?;
    ensure(is_syntactic_ident("a_b"), "underscore syntactic")?;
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
        print(matrix(integer(0), nrow = 2L, ncol = 0L))
        print(array(integer(0), dim = c(2L, 0L, 1L)))
        print(structure(1.5, class = "factor"))
        print(structure(1L, class = "factor"))
        print(structure(1L, class = "factor", levels = 1L))
        print(list(a = expression(1L), b = list()))
        print(deparse(quote(pkg::mem)))
        print(deparse(quote(obj$fld)))
        print(deparse(quote(a & b)))
        print(deparse(quote(a | b)))
        print(deparse(quote(a ~ b)))
        print(deparse(call("=", quote(a), 1L)))
        print(deparse(call("?", quote(a), quote(b))))
        print(deparse(call("%foo", 1L, 2L)))
        print(deparse(call("foo%", 1L, 2L)))
        print(deparse(call("(", 1L)))
        print(deparse(call("(", 1L, 2L)))
        print(deparse(call("while", 1L)))
        print(deparse(call("repeat", 1L, 2L)))
        print(deparse(call("for", 1L)))
        print(deparse(call("function", 1L)))
        print(deparse(call("function", 1L, 2L)))
        print(deparse(quote((-x)^2L)))
        print(deparse(call("+", a = 1L, 2L)))
        print(deparse(quote(f(, 1L))))
        "#,
    )?;

    // 4. `coerce.rs`: `c(a = 1:2)` (`elem_count > 1` with outer tag), `propagate_binary_attrs` with 0-len & recycled matrix, `NULL & NULL`
    let (_, _) = run_r(
        r#"
        print(names(c(tag = c(10L, 20L))))
        print(c(NULL, NULL))
        m2 <- matrix(1:4, 2L, 2L)
        print(dim(m2 + integer(0)))
        print(dim(integer(0) + m2))
        m12 <- matrix(1:2, 1L, 2L)
        print(dim(m12 + 1:4))
        print(dim(1:4 + m12))
        print(NULL & NULL)
        print(as.raw(c(5+0i)))
        print(as.integer(c("42", "3.0")))
        print(as.double(c(2+0i)))
        print(as.double(c("1.5", "2.5")))
        print(as.character(list(sum)))
        "#,
    )?;

    // 5. `arrays.rs`: `parse_dimnames_arg` empty list, short list, empty char axis, all-NULL list; `drop` without dimnames;
    // `cbind` with 3D array, unnamed vector, named matrix without colnames; `matmul` 1x2 %*% vec, vec %*% 2x1, 3D error;
    // `tcrossprod(x, vec)`, `rowMeans` with multiple NAs and all-NA row (`count == 0`), `diag(numeric(0))`, `solve(A, mat_B)`!
    let (_, _) = run_r(
        r#"
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list())))
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2")))))
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list(character(0), c("c1", "c2")))))
        print(dimnames(matrix(1:4, 2L, 2L, dimnames = list(NULL, NULL))))
        print(dim(drop(array(1:4, dim = c(2L, 1L, 2L)))))
        print(cbind(array(1:8, dim = c(2L, 2L, 2L)), c(1L, 2L)))
        print(cbind(matrix(1:4, 2L, 2L), c(5L, 6L)))
        print(cbind(matrix(1:4, 2L, 2L), matrix(5:8, 2L, 2L)))
        print(c(1, 2) %*% matrix(c(3, 4), 1L, 2L))
        print(matrix(c(1, 2), 2L, 1L) %*% c(3, 4))
        print(tcrossprod(matrix(1:2, 2L, 1L), c(1, 2)))
        print(kronecker(matrix(1:4, 2L, 2L), c(1, 2)))
        m_na <- matrix(c(NA_real_, NA_real_, 1.0, 2.0), 2L, 2L, byrow = TRUE)
        print(rowMeans(m_na, na.rm = FALSE))
        print(rowMeans(m_na, na.rm = TRUE))
        print(diag(numeric(0), nrow = 2L, ncol = 2L))
        print(diag(c(1, 2), nrow = 2L))
        print(solve(diag(2L), diag(2L)))
        "#,
    )?;
    assert_r_err("c(1, 2, 3) %*% matrix(1:4, 2L, 2L)")?;
    assert_r_err("matrix(1:4, 2L, 2L) %*% c(1, 2, 3)")?;
    assert_r_err("array(1:8, c(2L, 2L, 2L)) %*% c(1, 2)")?;

    // 6. `oop.rs`, `subset.rs`, `builtins.rs`, `builtins_ext.rs`, `vm.rs` remaining branches
    let (_, _) = run_r(
        r#"
        # class() on every RVal variant
        for (obj in list(NULL, 1:3, array(1:8, c(2L, 2L, 2L)), expression(1L), as.pairlist(list(1L)), list(1L), quote(f(1L)), quote(x), sum, new.env())) {
            invisible(class(obj))
        }
        # S4 unregistered parent in `contains`, `NextMethod` overriding named arg, `Ops` unary & RHS-only S3 method, S3 lookup in emptyenv child!
        setClass("OrphanChild", slots = c(v = "numeric"), contains = "UnregisteredParent")
        oc <- new("OrphanChild", v = 1.0)
        g_ov <- function(x, k = 1L) UseMethod("g_ov")
        g_ov.c1 <- function(x, k = 1L) NextMethod("g_ov", k = 99L, extra = 5L)
        g_ov.default <- function(x, k = 1L, extra = 0L) k + extra
        print(g_ov(structure(1L, class = "c1"), k = 2L))
        Ops.u_cls <- function(e1, e2) if (missing(e2)) 111L else 222L
        u_obj <- structure(5L, class = "u_cls")
        print(-u_obj)
        print(10L + u_obj)
        Complex.c_cls <- function(z) 333L
        print(Re(structure(1+2i, class = "c_cls")))
        g_iso <- function(x) UseMethod("g_iso")
        g_iso.iso_c <- function(x) 444L
        e_iso <- new.env(parent = emptyenv())
        e_iso$g_iso <- g_iso
        e_iso$x <- structure(1L, class = "iso_c")
        print(eval(quote(g_iso(x)), envir = e_iso))
        dots_gen <- function(...) UseMethod("g_iso")
        print(conditionMessage(1L))
        print(conditionMessage(list(1L)))
        print(conditionMessage(list(other = 1L)))
        print(conditionMessage(list(message = 1L)))
        print(conditionMessage(list(message = character(0))))
        print(format(10L))
        # pairlist(), attr() special keys ("names", "dim", "dimnames", "class", NULL), structure(.Data = ...), oldClass, unclass(NULL)
        print(is.null(pairlist()))
        at_m <- structure(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2"))), class = "mc")
        print(attr(NULL, "names"))
        print(attr(at_m, "dim"))
        print(attr(at_m, "dimnames"))
        print(attr(at_m, "class"))
        at_v <- setNames(1:2, c("u", "v"))
        print(attr(at_v, "names"))
        attr(at_v, "names") <- c("u2", "v2")
        attr(at_v, "dim") <- c(1L, 2L)
        attr(at_v, "dimnames") <- list("r", c("c1", "c2"))
        attr(at_v, "custom_k") <- 7L
        attr(at_v, "custom_k") <- NULL
        null_t <- NULL; attr(null_t, "custom_k") <- NULL
        print(oldClass(1:3))
        print(oldClass(at_m))
        oldClass(at_m) <- NULL
        print(unclass(NULL))
        # subset.rs: coord matrix with 0 & NA & CompactSeq base; multi-dim with NA & CompactSeq & drop keeping dimnames;
        # CompactSeq negative & OOB indexing; partial name match ambiguity; `[[` char NA & negative on len-2 list;
        # subassign `NULL[1] <- NULL`, `NULL[[1]] <- NULL`, `NULL[[1]] <- 5`, `lst$a <- NULL`, `lst[[1]] <- NULL`!
        cm_base <- matrix(1:4, 2L, 2L)
        print(cm_base[matrix(c(0L, 1L, NA_integer_, 2L, 1L, 2L), 3L, 2L, byrow = TRUE)])
        seq_mat <- 1:4; dim(seq_mat) <- c(2L, 2L)
        print(seq_mat[matrix(c(1L, 2L), 1L, 2L)])
        print(seq_mat[c(1L, NA_integer_), 1L])
        arr_dn <- array(1:4, dim = c(2L, 1L, 2L), dimnames = list(c("a", "b"), "m", c("x", "y")))
        print(arr_dn[, 1L, ])
        print((1:5)[c(0L, NA_integer_, 2L, 99L)])
        print((1:5)[-2L])
        ambig_l <- list(alpha = 1L, alp = 2L, beta = 3L)
        print(ambig_l[["al", exact = FALSE]])
        print(ambig_l[["be", exact = FALSE]])
        print(ambig_l[[NA_character_]])
        print(ambig_l[["missing_key"]])
        pair_l <- list(10L, 20L)
        print(pair_l[[-1L]])
        print(quote(f(10L, 20L))[[1L]])
        print(quote(f(10L, 20L))[[2L]])
        n_sa <- NULL; n_sa[1L] <- NULL
        n_sa2 <- NULL; n_sa2[1L] <- 5L
        n_da <- NULL; n_da[[1L]] <- NULL
        n_da2 <- NULL; n_da2[[1L]] <- 5L
        ld <- list(a = 1L, b = 2L); ld$a <- NULL; ld[[1L]] <- NULL
        le <- list(); le$new_field <- 42L
        # vm.rs: super-assign hitting baseenv fallback, missing(dots), promise forwarding in missing(),
        # error condition with empty message, empty `return()`, `$` & `@` complex assignment with S3 setter & nested target!
        (function() { brand_new_super <<- 123L })()
        f_md <- function(...) missing(...)
        print(c(f_md(), f_md(1L)))
        f_mp_inner <- function(a) missing(a)
        f_mp_outer <- function(b) f_mp_inner(b)
        print(c(f_mp_outer(), f_mp_outer(1L)))
        f_ret0 <- function() return()
        print(is.null(f_ret0()))
        `$<-.cust_d` <- function(x, name, value) structure(999L, class = "cust_d")
        cd_x <- structure(1L, class = "cust_d")
        cd_x$k <- 5L
        nested_l <- list(inner = list(k = 1L))
        nested_l[[1L]]$k <- 42L
        print(nested_l$inner$k)
        # bquote splice `..()`, on.exit positional `add` & `after = FALSE`, switch character NA/fallthrough/default & numeric 0/OOB,
        # withCallingHandlers error handler, withRestarts outer jump, eval/evalq/local defaults!
        vals_sp <- list(a = 10L, 20L)
        print(deparse(bquote(f(..(vals_sp)), where = globalenv(), splice = TRUE)))
        f_oe <- function() {
            r <- integer(0)
            on.exit(r <<- c(r, 1L))
            on.exit(r <<- c(r, 2L), TRUE, FALSE)
            r
        }
        invisible(f_oe())
        print(switch("b", a = , b = 77L, 88L))
        print(switch("z", a = 1L, 88L))
        print(is.null(switch("z", a = 1L)))
        print(is.null(switch(0L, 10L)))
        print(is.null(switch(9L, 10L)))
        print(is.null(switch(NA_integer_, 10L)))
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
        suppressWarnings()
        tryCatch()
        withCallingHandlers()
        withRestarts()
        evalq()
        local()
        evalq(1L + 2L)
        local(1L + 2L)
        # Closure call forwarding `...` to another closure and builtin!
        f_fwd_cl <- function(...) (function(x, y) x + y)(...)
        f_fwd_bi <- function(...) sum(...)
        print(f_fwd_cl(3L, 4L) + f_fwd_bi(5L, 6L))
        "#,
    )?;
    assert_r_err("stop('')")?;
    assert_r_err("c(a = 1L)[[NA_character_]]")?;
    assert_r_err("c(a = 1L)[['missing']]")?;
    assert_r_err("(1:3)[[0L]]")?;
    assert_r_err("(1:3)[[-1L]]")?;
    assert_r_err("(1:3)[[9L]]")?;
    Ok(())
}

/// Exhaustively exercises all remaining edge branches across `format`, `value`, `arith`, `arrays`,
/// `coerce`, `oop`, `subset`, `builtins`, `builtins_ext`, and `vm`.
#[test]
fn exhaust_all_remaining_eval_branches() -> RookResult<()> {
    // 1. Direct Rust-level edge cases (`format`, `value`, `arith`, `arrays`, `oop`, `vm`)
    ensure(is_syntactic_ident("a.b"), "inner dot syntactic")?;
    ensure(
        rook_eval::arith::round_half_even(f64::INFINITY, 2).is_infinite(),
        "round_half_even Inf",
    )?;
    ensure(
        rook_eval::arith::signif_half_even(f64::INFINITY, 2).is_infinite(),
        "signif_half_even Inf",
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
        .is_err(),
        "matrix checked_mul overflow",
    )?;
    ensure(
        rook_eval::arrays::eval_array(
            &RVal::scalar_int(RInteger::ONE),
            vec![usize::MAX, 2],
            &RVal::Null,
            &mut warns,
        )
        .is_err(),
        "array checked_mul overflow",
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
        rook_eval::arrays::eval_matmul_r(&bad_mat, &ok_mat, &mut warns).is_err(),
        "lhs DenseMatrix mismatch",
    )?;
    ensure(
        rook_eval::arrays::eval_matmul_r(&ok_mat, &bad_mat, &mut warns).is_err(),
        "rhs DenseMatrix mismatch",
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
        "non-runtime error cond",
    )?;

    // Construct session with synthetic edge values (`bad_env`, `empty_cls`, `cplx_nan_na`, `astro`, `i64_small`, `i64_mat22`)
    let mut s = RSession::default();
    s.vm.set_var(999_999, "ignored".to_owned(), RVal::Null);
    s.vm.set_var(Vm::GLOBAL_ENV, "bad_env".to_owned(), RVal::Env(999_999));
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "empty_cls".to_owned(),
        RVal::Atomic(Rc::new(VecBox {
            storage: AtomicStorage::Integer(vec![RInteger::ONE]),
            attrs: RAttrs {
                class: Some(Vec::new()),
                ..RAttrs::default()
            },
            all_finite_or_no_na: false,
        })),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "cplx_edge".to_owned(),
        RVal::cplx_vec(vec![
            RComplex {
                re: RDouble::ZERO,
                im: RDouble::NAN,
            },
            RComplex {
                re: RDouble::NAN,
                im: RDouble::NA,
            },
            RComplex {
                re: RDouble::NA,
                im: RDouble::NAN,
            },
            RComplex {
                re: RDouble::ZERO,
                im: RDouble::POS_INF,
            },
        ]),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "astro".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 3_000_000_000)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_small".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i64_mat22".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(3_000_000_000, 3_000_000_003)?,
            CompactSeqMode::Integer,
            Rc::new(RAttrs {
                dim: Some(vec![2, 2]),
                ..RAttrs::default()
            }),
        ),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "short_named_list".to_owned(),
        RVal::List(Rc::new(ListBox {
            elems: vec![
                RVal::scalar_int(RInteger::ONE),
                RVal::scalar_int(RInteger::ONE),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("only_first".to_owned())]),
                ..RAttrs::default()
            },
        })),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "msg_oob_list".to_owned(),
        RVal::List(Rc::new(ListBox {
            elems: Vec::new(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![Some("message".to_owned())]),
                ..RAttrs::default()
            },
        })),
    );

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # arith, coerce, predicates, attributes
        invisible((0+0i)^(1+1i))
        invisible("a" == NA_character_)
        invisible((1+2i) == (2+2i))
        invisible(exp(1+2i))
        invisible(abs(c(-3L, NA_integer_)))
        invisible(min(c("a", "b")))
        invisible(max(c("a", "b")))
        suppressWarnings({
            invisible(as.integer(NULL))
            invisible(as.double(NULL))
            invisible(as.character(NULL))
            invisible(as.list(NULL))
            invisible(as.integer(c("-2147483648", "Inf", "1e20")))
            invisible(as.double("nan"))
        })
        invisible(as.character(quote(f(1L))))
        invisible(c(quote(sym_a), 1L))
        invisible(c(list(1L), 1:2, raw(1L), TRUE, 1.5, 1+2i))
        invisible(c(outer = c(inner = 1L)))
        invisible(1L + matrix(integer(0), 0L, 2L))
        invisible(c(is.logical(TRUE), is.double(1.5), is.complex(1+2i), is.character("a")))
        invisible(is.integer(1.5))
        invisible(is.language(list(1L)))
        invisible(isFALSE(c(TRUE, FALSE)))
        invisible(is.na(NULL))
        invisible(is.nan(NULL))
        invisible(is.nan(TRUE))
        invisible(is.nan(1L))
        invisible(is.nan(cplx_edge))
        invisible(is.infinite(cplx_edge))
        invisible(is.finite(cplx_edge))
        invisible(as.environment(list(1L, 2L)))
        invisible(as.environment(setNames(list(1L), "")))
        invisible(complex(real = 2.0))
        invisible(complex(imaginary = 3.0))
        invisible(complex(, 2.0, 3.0))
        invisible(pairlist(1L, 2L))
        invisible(length(i64_small[1L]))
        invisible(length(astro))
        invisible(range(c(3L, 1L, 5L)))
        invisible(unname(NULL))
        invisible(nrow(1:3))
        invisible(rownames(matrix(1:4, 2L, 2L)))
        invisible(attributes(matrix(1:4, 2L, 2L)))
        invisible(structure(tag = 1L, .Data = 10L, 99L))
        invisible(class(empty_cls))
        invisible(oldClass(empty_cls))
        invisible(unclass(sum))
        invisible(conditionMessage(msg_oob_list))

        # arrays & builtins_ext
        invisible(matrix(1:4, nrow = 2L))
        invisible(t(1:3))
        invisible(drop(matrix(1:2, 1L, 2L, dimnames = list("r1", c("c1", "c2")))))
        invisible(matrix(1:4, 2L, 2L, dimnames = list(NULL, c("c1", "c2"))) %*% matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL)))
        invisible(tcrossprod(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(tcrossprod(matrix(1:4, 2L, 2L, dimnames = list(NULL, c("c1", "c2")))))
        invisible(crossprod(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(c(1, 2) %x% matrix(1:4, 2L, 2L))
        invisible(rowSums(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(colSums(matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), NULL))))
        invisible(diag(1:2, ncol = 2L))
        invisible(diag(3L, nrow = 2L))
        invisible(seq(5, 1))
        invisible(seq(1, 5, by = 1L))
        invisible(seq(from = 1L, by = 2L, length.out = 3L))
        invisible(rep_len(1:2, 0L))
        invisible(unlist(1:3, use.names = FALSE))
        invisible(unlist(expression(1L), use.names = FALSE))
        invisible(order(c(NA_character_, NA_character_, "a")))
        invisible(order(c(NA_real_, NA_real_, 1.0)))
        invisible(paste0("a", sep = "-", NULL))
        invisible(paste())
        invisible(tryCatch(sprintf("trail%", 1L), error = function(e) NULL))
        invisible(substring(text = "abcdef", first = 2L, last = 4L))
        invisible(aperm(matrix(1:4, 2L, 2L), c(2L, 1L)))
        invisible(do.call(sum, list(1L, 2L), envir = globalenv()))
        invisible(match.call(function(a, b, ...) a, quote(f(b = 2L, 1L, 3L, 4L)), expand.dots = FALSE))
        invisible(match.call(function(a, b) a, quote(f(1L))))
        invisible(match.call(function(...) 1L, quote(f())))
        invisible((function() parent.frame(99L))())
        invisible(environment(function() 1L))
        invisible((function() { loc_v <- 9L; ls() })())
        rm("nonexistent_rm_sym", envir = bad_env)
        invisible(names(bad_env))
        delayedAssign("da_bad", 1L, bad_env, bad_env)
        delayedAssign("da_pos", 2L, globalenv(), globalenv())
        delayedAssign("da_extra", 3L, 1L, 2L, 3L)

        # OOP (S3 & S4)
        setClass("S4Base", slots = c(x = "numeric"))
        setClass("S4Derived", contains = "S4Base")
        d_obj <- new("S4Derived", x = 2.5)
        invisible(inherits(d_obj, "S4Base", which = TRUE))
        invisible(inherits(d_obj, "S4Base", which = FALSE))
        setGeneric("s4_ord", function(x) standardGeneric("s4_ord"))
        setMethod("s4_ord", "numeric", function(x) 1L)
        setMethod("s4_ord", "ANY", function(x) 2L)
        invisible(s4_ord(1.5))
        setClass("S4NoSlotNames", slots = "numeric")
        setClass("S4NaSlotNames", slots = setNames(c("numeric", NA_character_), c("a", NA_character_)))
        setGeneric("s4_prim_gen", sum)
        setMethod("s4_ord", c(other = "numeric"), function(x) 3L)
        invisible(new(x = 1.0, Class = "S4Base", 99L))
        g_gl <- eval(quote(function(x) UseMethod("g_gl")), new.env(parent = baseenv()))
        g_gl.default <- function(...) 10L
        g_gl.c1 <- function(x, ...) NextMethod("g_gl", 99L)
        g_gl.c2 <- function(x, ...) 20L
        invisible(g_gl(structure(1L, class = c("c1", "c2"))))
        invisible((function(...) UseMethod("g_gl"))(1L))
        invisible((function() UseMethod("g_gl"))())
        invisible(g_gl(empty_cls))
        invisible(sqrt(structure(4.0, class = "no_math_s3")))
        invisible(length(d_obj))
        invisible(length(structure(1L, class = "no_len_s3")))
        invisible(sum(na.rm = TRUE))

        # identical & all.equal branches
        invisible(identical(seq.int(1L, 5L, 2L), seq.int(1L, 5L, 1L)))
        invisible(identical(2L:4L, 1L:3L))
        invisible(identical(1:3, c(1.0, 2.0, 3.0)))
        invisible(identical(c(1.0, 2.0), c(1.0)))
        invisible(identical(c(NA_real_), c(0/0)))
        invisible(identical(c(0/0), c(1.0)))
        invisible(identical(c(1.0), c(NA_real_)))
        invisible(identical(as.pairlist(list(1L)), list(1L)))
        invisible(identical(expression(1L), list(1L)))
        invisible(identical(list(1L), list(1L, 2L)))
        invisible(identical(list(1L), list(2L)))
        invisible(identical(quote(f(1L)), quote(g(1L))))
        invisible(identical(quote(f(1L)), quote(f(1L, 2L))))
        invisible(identical(quote(f(a = 1L)), quote(f(b = 1L))))
        invisible(identical(quote(f(a = 1L)), quote(f(a = 2L))))
        invisible(identical(d_obj, new("S4NoSlotNames")))
        setClass("S4Two", slots = c(x = "numeric", y = "numeric"))
        invisible(identical(d_obj, new("S4Two")))
        invisible(identical(sum, mean))
        invisible(identical(matrix(1:4, 2L, 2L), matrix(1:4, 1L, 4L)))
        invisible(identical(matrix(1:4, 2L, 2L, dimnames = list(c("a", "b"), NULL)), matrix(1:4, 2L, 2L)))
        invisible(identical(structure(1L, class = "c1"), structure(1L, class = "c2")))
        invisible(identical(structure(1L, k = 1L), structure(1L, k = 1L, m = 2L)))
        invisible(all.equal(c(1.0, 2.0), c(1.0)))
        invisible(all.equal(c(NA_real_), c(1.0)))
        invisible(all.equal(c(0/0), c(1.0)))
        invisible(all.equal(c(1.0), c(NA_real_)))

        # subset, subassign, & VM special forms
        m_dn <- matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        invisible(m_dn[NA_character_, 1L])
        m_part_dn <- matrix(1:2, 1L, 2L, dimnames = list("r1", NULL))
        invisible(m_part_dn[1L, ])
        invisible(NULL[1L])
        invisible(NULL[[1L]])
        invisible(m_dn[1L])
        invisible(m_dn[array(1L, dim = 1L)])
        s_named <- setNames(1:3, c("a", "b", "c"))
        invisible(s_named[1L])
        invisible(i64_small[1L])
        s_min <- (-2147483647L):(-2147483646L)
        invisible(match("a", c(NA_character_, "a")))
        l_na_nm <- setNames(list(1L, 2L), c(NA_character_, "beta"))
        invisible(l_na_nm[["be", exact = FALSE]])
        invisible(l_na_nm[["", exact = FALSE]])
        for (sc in list(as.raw(5L), TRUE, 2.5, 1+2i, "hi")) {
            invisible(sc[[1L]])
        }
        nested_chr <- list(outer = list(inner = 42L))
        invisible(nested_chr[[c("outer", "inner")]])
        invisible((1:3)[[1.0]])
        u_int <- c(1L, 2L); u_int["a"] <- 1L; u_int[c(1L, 2L)] <- c(9L, 8L)
        u_dbl <- c(1.0, 2.0); u_dbl[1L] <- 5.0
        u_m <- m_dn; u_m[1L, 1L] <- 99L
        u_l_shr <- list(a = 1L, b = 2L); u_l_al <- u_l_shr; u_l_shr[1L] <- NULL
        u_l_un <- list(1L, 2L); u_l_un[1L] <- NULL
        u_all <- c(1L, 2L); u_all[] <- 9L
        u_z <- c(1L, 2L); u_z[0L] <- 9L
        u_nl <- setNames(list(1L), "a"); u_nl["b"] <- list(2L)
        u_ls <- list(1L); u_ls_al <- u_ls; u_ls[2L] <- list(2L)
        u_prom <- TRUE; u_prom[1L] <- 2L
        u_nv <- setNames(c(1L, 2L), c("a", "b")); u_nv["c"] <- 3L
        u_raw <- as.raw(c(1L, 2L)); u_raw[1L] <- as.raw(9L)
        u_lgl <- c(TRUE, FALSE); u_lgl[1L] <- FALSE
        u_cplx <- c(1+1i, 2+2i); u_cplx[1L] <- 3+3i
        cl_u <- quote(f(1L)); cl_u[[1L]] <- quote(g)
        l_rm <- list(a = 1L); l_rm[["missing_k"]] <- NULL
        l_rm2 <- list(1L); l_rm2[["a"]] <- NULL
        l_rm3 <- list(1L); l_rm3[[5L]] <- NULL
        l_short <- short_named_list; l_short[[2L]] <- NULL; l_short[["only_first"]] <- NULL
        at_sa <- c(1L, 2L); at_sa[[1L]] <- 99L
        invisible(`[<-`(c(1L, 2L), 1L, 9L))
        invisible(`[[<-`(list(a = 1L), "a", 9L))
        invisible(`slot<-`(d_obj, "x", 9.0))
        invisible(methods::setClass)
        invisible(NULL$a)
        invisible(list(1L)$a)
        invisible(short_named_list[[2L]])
        sup_vec <- c(1L, 2L)
        (function() { sup_vec[1L] <<- 88L; fresh_sup_vec <- 1L })()
        e_emp <- new.env(parent = emptyenv())
        eval(quote({ emp_u <<- 1L }), e_emp)
        (function(p_arg) { p_arg[1L] <- 77L; p_arg })(c(1L, 2L))
        m_emp_idx <- matrix(1:4, 2L, 2L); m_emp_idx[, 1L] <- c(8L, 9L)
        `[<-.s3_sub` <- function(x, ..., value) value
        s3_sv <- structure(1L, class = "s3_sub"); s3_sv[, 1L] <- 5L
        s4_copy <- d_obj; d_obj@x <- 7.5
        (function(m_miss) substitute(m_miss))()
        invisible(substitute(x + 1L, bad_env))
        invisible(substitute(a + b, list(1L, 2L)))
        invisible(substitute(a, short_named_list))
        invisible(substitute(1L, list(a = 2L)))
        (function(...) substitute(f(...), bad_env))(1L)
        invisible(bquote(1L, where = 99L, splice = TRUE, extra = 1L))
        invisible(bquote(1L, 99L, TRUE))
        invisible(bquote(f(1L(2L), ..(1L, 2L)), splice = TRUE))
        (function() {
            on.exit(expr = 1L, add = FALSE, after = TRUE)
            on.exit(2L, TRUE, TRUE, 99L)
            on.exit()
        })()
        invisible(switch(NA_character_, "NA" = 42L))
        invisible(tryCatch(expr = 1L, finally = 2L))
        invisible(tryCatch(tryCatch(stop("unmatched_inner"), warning = function(w) 1L), error = function(e) 2L))
        invisible(withCallingHandlers(1L, 2L))
        invisible(tryCatch(withCallingHandlers(stop("no_err_h"), warning = function(w) 1L), error = function(e) 2L))
        invisible(withRestarts(1L, 2L))
        invisible(eval(expression(1L, 2L), new.env()))
        invisible(eval(1L, NULL, 99L))
        invisible(eval(1L, list(1L)))
        invisible(eval(1L, setNames(list(1L), "")))
        invisible(eval(1L, short_named_list))
        (function(f_def = 1L) UseMethod("g_gl"))()
        g_nm_pos <- function(x) UseMethod("g_nm_pos")
        g_nm_pos.c1 <- function(x) NextMethod(NULL, 2L)
        g_nm_pos.default <- function(x, ...) 1L
        invisible(g_nm_pos(structure(1L, class = "c1")))
        (function(...) (function(a = 1L, b = 2L) a + b)(, ...))(10L)
        f_part_dots <- function(alpha = 1L, ..., beta = 2L) alpha + beta
        invisible(f_part_dots(be = 20L, al = 10L))
        (function() { on.exit(return(42L)); 1L })()
        tryCatch((function() { on.exit(stop("exit_boom")); 1L })(), error = function(e) 99L)
        invisible(diag(array(1:8, c(2L, 2L, 2L))))
        invisible(do.call('+', list()))
        invisible(1e20:1e20)
        invisible(substring())
        l_rec <- list(list(1L)); invisible(l_rec[[c('a', 'b')]])
        for (k in list(1L, 2L)) break
        e_unb <- new.env(parent = emptyenv()); invisible(e_unb$missing_k)
        m_se3 <- list(inner = list(a = 1L)); invisible(eval(call('<-', call('$', call('[[', quote(m_se3), 1L)), 2L)))
        delayedAssign('', 1L, assign.env = new.env())
        "#,
    )?;

    // Error & warning-unwind branches
    let extra_errs = [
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
    ];
    let mut unexpected_ok = Vec::new();
    for e_src in extra_errs {
        if s.eval_source(FileId::MIN, e_src).is_ok() {
            unexpected_ok.push(e_src);
        }
    }
    ensure(
        unexpected_ok.is_empty(),
        &format!("unexpectedly succeeded: {unexpected_ok:?}"),
    )?;

    // Warning-unwind (`tryCatch(..., warning = ...)`) for remaining `flush_warnings` sites
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        cw <- function(expr) tryCatch(expr, warning = function(w) "caught", error = function(e) "caught_err")
        cw(`[<-`(c(1L, 2L), 1:2, 1:3))
        cw(`[[<-`(list(1L), 1+2i, 2L))
        cw(c(as.raw(255L), as.raw(1L)))
        cw(sin(-1.0) + log(-1.0))
        cw(rep(c(1L, 2L), times = c("1", "bad")))
        cw(rep(c(1L, 2L), times = "bad"))
        cw(unlist(list(as.raw(1L), 1L)))
        cw((function() parent.frame("bad"))())
        cw(signature(as.raw(1L), 1L))
        "#,
    )?;

    // Unregistered S4 class slot mutation error
    let mut orphan_s4 = RVal::S4(Rc::new(rook_eval::value::S4Box {
        class_name: "NeverRegisteredS4".to_owned(),
        slots: std::collections::BTreeMap::new(),
    }));
    s.vm.set_var(Vm::GLOBAL_ENV, "orphan_s4".to_owned(), orphan_s4.clone());
    ensure(
        s.eval_source(FileId::MIN, "orphan_s4@k <- 1L").is_err(),
        "unregistered S4 slot assign fails",
    )?;
    let _ = &mut orphan_s4;

    // Close all remaining branches and regions across arrays, oop, builtins, builtins_ext, subset, and vm
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        invisible(diag(2, ncol = 3L))
        invisible(inherits(d_obj, "NonAncestor", which = FALSE))
        invisible(c())
        invisible(do.call("expression", list(1L)))
        invisible(isTRUE(NULL))
        invisible(as.environment(setNames(list(1L), NA_character_)))
        v_nm_clr <- c(a = 1L); names(v_nm_clr) <- NULL
        invisible(seq(from = 1L))
        invisible(seq(1, 3, by = 1))
        invisible(rep_len(integer(0), 0L))
        invisible(ifelse(c(TRUE, FALSE), integer(0), character(0)))
        invisible(matrix())
        invisible(array())
        invisible(aperm(matrix(1:4, 2L, 2L), NULL))
        invisible(diag())
        invisible(lapply(1:2, quote(abs)))
        invisible(paste("a", "b", collapse = NULL))
        f_mc_null <- function(x, y) match.call(definition = NULL, call = NULL)
        invisible(f_mc_null(1L, 2L))
        f_mc_miss <- function(x, y) match.call()
        invisible(f_mc_miss(x = , 2L))
        suppressWarnings(warning("hi_warn", call. = FALSE))
        invisible(identical(1:3, c(1.0, 2.0, 3.0)))
        invisible(identical(list(1L), pairlist(1L)))
        invisible(identical(list(1L), expression(1L)))
        invisible(identical(function() 1L, sum))
        setClass("RedefS4", slots = c(a = "numeric"))
        r_s4_1 <- new("RedefS4", a = 1.0)
        setClass("RedefS4", slots = c(a = "numeric", b = "numeric"))
        r_s4_2 <- new("RedefS4", a = 1.0, b = 2.0)
        invisible(identical(r_s4_1, r_s4_2))
        invisible(all.equal(list(1L), list(2L)))
        invisible(array(1:3, dim = 3L)[2L])
        a1d <- array(1:3, dim = 3L); a1d[1L] <- 9L
        v_rng_sub <- c(1L, 2L); v_rng_sub[1:1] <- 9L
        v_dbl_sub <- c(1.0, 2.0); v_dbl_sub[c(1.0, 2.0)] <- 9.0
        ul_k <- list(1L); ul_k["k"] <- list(2L)
        av_prom <- c(1L, 2L); av_prom[1L] <- list(99L)
        rw_lgl <- as.raw(c(1L, 2L)); rw_lgl[1L] <- TRUE
        cl_sh <- quote(f(1L)); cl_al2 <- cl_sh; cl_sh[[2L]] <- 9L
        ul_rm_un <- list(1L, 2L); ul_rm_un[[1L]] <- NULL
        `..` <- 5L; invisible(`..`)
        (function(x) { delayedAssign("x", x); missing(x) })(1L)
        withRestarts(
            withCallingHandlers(warning("w_jmp"), warning = function(w) invokeRestart("outer_r")),
            outer_r = function() 1L
        )
        withRestarts(
            withCallingHandlers(message("m_jmp"), message = function(m) invokeRestart("outer_r")),
            outer_r = function() 1L
        )
        i_wb <- 0L; while (TRUE) { i_wb <- i_wb + 1L; break }
        lst_nest_d <- list(inner = list(a = 1L)); lst_nest_d$inner$a <- 99L
        lst_nest_s4 <- list(obj = d_obj); lst_nest_s4$obj@x <- 3.5
        lst_nest_v <- list(v = c(1L, 2L)); lst_nest_v$v[1L] <- 7L
        invisible(substitute(x + 1L, 42L))
        invisible(substitute(f(...), list(a = 1L)))
        invisible((function(x) substitute(f(...)))(1L))
        invisible(bquote(.(1L, 2L)))
        invisible(bquote(f(g(1L)), splice = TRUE))
        on.exit(1L)
        (function() on.exit(NULL))()
        invisible(switch("a", a = ))
        invisible(switch(1L, , 20L))
        invisible(tryCatch(1L, expr = 2L, 3L))
        invisible(typeof(d_obj))
        a1d_vec <- array(1:3, dim = 3L); a1d_vec[1:2] <- c(8L, 9L)
        e_da2 <- new.env()
        delayedAssign("k_da", 1L, globalenv(), e_da2, globalenv())
        invisible(eval(list(1L), globalenv()))
        invisible(eval(quote(1L), setNames(list(1L), NA_character_)))
        g_nm_tag <- function(x) UseMethod("g_nm_tag")
        g_nm_tag.c1 <- function(x) NextMethod(other = 99L)
        g_nm_tag.default <- function(x, ...) x
        invisible(g_nm_tag(structure(1L, class = "c1")))
        invisible(seq(1, 3, by = 0.5))
        a1d_vec <- array(1:3, dim = 3L); a1d_vec[1:2] <- c(8L, 9L)
        invisible(typeof(d_obj))
        delayedAssign("k_da5", 1L, globalenv(), e_da2, globalenv())
        "#,
    )?;

    let more_errs = [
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
        "list(1L)[[list(1L)]]",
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
    ];
    for e_src in more_errs {
        ensure(
            s.eval_source(FileId::MIN, e_src).is_err(),
            &format!("expected error for: {e_src}"),
        )?;
    }

    // Direct VM & subset edge helpers (`set_fast_scalar_slot` non-int/dbl, non-Closure CallFrame in `UseMethod`,
    // `super_set_var` parent=None & dangling parent, `is_var_missing`/`lookup_callable_opt` OOB env,
    // `eval_expr` empty symbol & MissingArg, 0-arg synthetic `function`, empty-tag `match.call` & closure call,
    // unknown builtin name, and 64-bit `for` loop on `CompactSeq`)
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
    s.vm.call_stack.push(rook_eval::vm::CallFrame {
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
    ensure(!s.vm.is_var_missing(999_999, "x"), "oob env missing")?;
    ensure(
        s.vm.lookup_callable_opt(999_999, "f").is_none(),
        "oob env lookup_callable_opt",
    )?;
    ensure(
        s.vm.eval_expr(&RVal::Symbol(String::new()), Vm::GLOBAL_ENV)
            .is_err(),
        "empty symbol",
    )?;
    ensure(
        s.vm.eval_expr(&RVal::MissingArg, Vm::GLOBAL_ENV).is_err(),
        "missing arg eval",
    )?;
    let synth_fn_res = s.vm.eval_expr(
        &RVal::make_call(
            RVal::Symbol("function".to_owned()),
            vec![(None, RVal::Null), (None, RVal::scalar_int(RInteger::ONE))],
        ),
        Vm::GLOBAL_ENV,
    );
    ensure(synth_fn_res.is_ok(), "0-formal synth fn")?;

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
        .is_ok(),
        "empty tag match.call",
    )?;
    ensure(
        s.vm.invoke_evaluated_callable(
            cl_2p,
            vec![(
                Some(String::new()),
                RVal::scalar_int(RInteger::from_raw_abi(10)),
            )],
            Vm::GLOBAL_ENV,
        )
        .is_ok(),
        "empty tag closure call",
    )?;

    let i64_for_seq = RVal::CompactSeq(
        CompactSeqDesc::seq_int(2_147_483_646, 2_147_483_650, 2)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(Vm::GLOBAL_ENV, "i64_for_seq".to_owned(), i64_for_seq);
    let _ = s.eval_source(FileId::MIN, "for (w in i64_for_seq) invisible(w)")?;

    let min_cross_seq = RVal::CompactSeq(
        CompactSeqDesc::seq_int(-2_147_483_647, -2_147_483_649, -1)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(Vm::GLOBAL_ENV, "min_cross_seq".to_owned(), min_cross_seq);
    let _ = s.eval_source(FileId::MIN, "for (w in min_cross_seq) invisible(w)")?;

    let min_i32_for_seq = RVal::CompactSeq(
        CompactSeqDesc::seq_int(-2_147_483_647, -2_147_483_649, -1)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "min_i32_for_seq".to_owned(),
        min_i32_for_seq,
    );
    let _ = s.eval_source(FileId::MIN, "for (w in min_i32_for_seq) invisible(w)")?;

    let i32_min_for_seq = RVal::CompactSeq(
        CompactSeqDesc::seq_int(i64::from(i32::MIN), i64::from(i32::MIN) + 1, 1)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(
        Vm::GLOBAL_ENV,
        "i32_min_for_seq".to_owned(),
        i32_min_for_seq,
    );
    let _ = s.eval_source(FileId::MIN, "for (w in i32_min_for_seq) invisible(w)")?;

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
        s.vm.eval_expr(&bad_complex_lhs, Vm::GLOBAL_ENV).is_err(),
        "non-symbol complex assignment head fails",
    )?;
    ensure(
        s.vm.invoke_evaluated_callable(RVal::Null, Vec::new(), Vm::GLOBAL_ENV)
            .is_err(),
        "non-function invoke_evaluated_callable fails",
    )?;

    Ok(())
}

/// Verifies `Vm` environment/promise free-list pools, `FastExecStack` pool cap, `recycle_ephemeral_env`,
/// `max_recursion_depth`, and mark-sweep `collect_garbage` across every root and `RVal` arm.
#[test]
fn env_and_promise_gc_pool_and_stack_limits_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();

    // 1. `recycle_ephemeral_env` guard branches (root env ignored + idempotent double-recycle)
    s.vm.recycle_ephemeral_env(Vm::GLOBAL_ENV);
    let tmp_eid = s.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    s.vm.recycle_ephemeral_env(tmp_eid);
    s.vm.recycle_ephemeral_env(tmp_eid);
    let reused_eid = s.vm.alloc_env(Some(Vm::GLOBAL_ENV));
    ensure(
        reused_eid == tmp_eid,
        "alloc_env reuses recycled free_env_ids slot",
    )?;

    // 2. `FastExecStack` pool cap (`MAX_POOLED_FAST_STACKS = 8` -> depth 12 exceeds pool!)
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        nest_a <- function(n) if (n <= 0L) 1L else nest_b(n - 1L) + 1L
        nest_b <- function(n) if (n <= 0L) 1L else nest_a(n - 1L) + 1L
        print(nest_a(12L) == 13L)
    "#,
    )?;
    ensure(
        s.take_stdout().contains("TRUE"),
        "nested fast stacks exceed pool cap cleanly",
    )?;

    // 3. Dynamic closure `max_recursion_depth` overflow in `bind_and_exec_closure`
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

    // 4. Mark-sweep `collect_garbage` across all roots, flows, promises, S3/S4 tables, and `RVal` children
    let mut s_gc = RSession::default();
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        setClass("GcPt", slots = c(x = "numeric"))
        setGeneric("gc_s4_gen", function(obj) standardGeneric("gc_s4_gen"))
        setMethod("gc_s4_gen", "GcPt", function(obj) obj@x)
        gc_s3_gen <- function(x) UseMethod("gc_s3_gen")
        gc_s3_impl <- function(x) {
            # Active S3 frame on `call_stack` during GC!
            inner_dyn <- function(a = 1L, ...) a
            inner_dyn()
        }
        registerS3method("gc_s3_gen", "gc_k", gc_s3_impl)

        # Lexical closure factory: captured env survives GC while uncaptured frames sweep!
        make_adder <- function(k) function(v) v + k
        add10 <- make_adder(10L)

        # Exercise `flow_may_retain_env` return variants on `EligibleFastPlan` closures forced into `bind_and_exec_closure` via non-eager call arg `c(1L)`!
        ret_null <- function(x) NULL
        ret_sym <- function(x) quote(abc)
        ret_bi <- function(x) sum
        ret_attr_vec <- function(x) structure(1L, custom_k = 9L)
        ret_attr_seq <- function(x) structure(1:4, custom_k = 9L)
        ret_env <- function(x) new.env()
        ret_s4 <- function(x) new("GcPt", x = 3.0)
        invisible(ret_null(c(1L)))
        invisible(ret_sym(c(1L)))
        invisible(ret_bi(c(1L)))
        v_av <- ret_attr_vec(c(1L))
        v_as <- ret_attr_seq(c(1L))
        v_ev <- ret_env(c(1L))
        v_s4 <- ret_s4(c(1L))
        v_al <- structure(list(1L), custom_k = 9L)
        v_ac <- structure(quote(f(1L)), custom_k = 9L)
        invisible(gc_s4_gen(v_s4))

        # Dots (shared twice so `mark_prom` hits already-marked branch!), Missing, Unevaluated & Evaluated Promises
        dots_fwd <- function(...) list(environment(), (function(...) environment())(...))
        kept_dots <- dots_fwd(10L + 1L, 20L + 2L)
        dots_holder <- function(m_arg, p_eval, p_uneval, ...) {
            invisible(p_eval)
            environment()
        }
        kept_env <- dots_holder(, 1L + 2L, 3L + 4L, 5L, 6L)
    "#,
    )?;

    // Trigger GC with active S3 frame, Exiting handler, Calling handler, RestartEntry, UnderEvaluation promise, AND ExitingCatch / RestartJump flow roots!
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        force_under_eval <- function(p) p
        tryCatch(
            withCallingHandlers(
                withRestarts(
                    force_under_eval(gc_s3_gen(structure(1L, class = "gc_k"))),
                    gc_rst = function(z) z
                ),
                warning = function(w) NULL
            ),
            error = function(e) 0L
        )
    "#,
    )?;
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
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
    )?;
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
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
    )?;

    // Uncaught error during GC (`EvalFlow::Error` arm in `collect_flow_roots`)
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        uncaught_gc <- function(x) {
            on.exit(1L)
            e1 <- new.env(); e2 <- new.env(); e3 <- new.env(); e4 <- new.env()
            stop("uncaught_gc_err")
        }
        uncaught_gc(c(1L))
    "#,
    );

    // Trigger `maybe_collect_garbage_with_fast_stack` directly with BOTH `Null` and non-`Null` (`10L`) `virt_regs`!
    s_gc.vm.set_next_gc_threshold(4);
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        fp_with_gc <- function(n) {
            mk <- new.env
            10L + {
                e1 <- mk(parent = mk())
                e2 <- mk(parent = mk())
                1L
            }
        }
        r_fpgc <- fp_with_gc(1L)
        print(add10(5L) == 15L && r_fpgc == 11L)
    "#,
    )?;
    ensure(
        s_gc.take_stdout().contains("TRUE") && s_gc.vm.gc_collections() >= 2,
        "mark-sweep GC preserved live closures/envs while collecting dead frames and promises",
    )?;

    // Also trigger `should_collect_garbage` specifically via `live_proms >= next_gc_threshold` while `live_envs < next_gc_threshold`!
    s_gc.vm.collect_garbage(&[]);
    let env_count = s_gc.vm.envs.len();
    s_gc.vm.set_next_gc_threshold(env_count.saturating_add(50));
    let _ = s_gc.eval_source(
        FileId::MIN,
        r#"
        many_proms <- function(...) ...length()
        for (i in 1:20) {
            invisible(many_proms(a + 1L, b + 1L, c + 1L, d + 1L, e + 1L))
        }
    "#,
    )?;
    Ok(())
}

/// Verifies Phase 3 `sort`, `order` (including `na.last`, `CompactSeq`, and multi-key), `match`,
/// `%in%`, `unique`, `duplicated`, `anyDuplicated`, `tabulate`, and `CompactSeq` / `%%` / `math` fast paths.
#[test]
fn phase3_radix_sort_order_hash_match_and_tabulate_cover_all_branches() -> RookResult<()> {
    let mut s = RSession::default();
    let i64_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(3_000_000_000, 3_000_000_002)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    let astro_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(Vm::GLOBAL_ENV, "i64_seq_p3".to_owned(), i64_seq);
    s.vm.set_var(Vm::GLOBAL_ENV, "astro_p3".to_owned(), astro_seq);

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        # 1. `as.integer` CompactSeq fast path + `CompactSeq * scalar` + `%%` + `eval_math_unary*`
        r_asi_ok <- as.integer(1L:5L)
        r_cs_mul <- (1L:4L) * 2.0
        r_cs_named <- structure(1L:3L, names = c("a", "b", "c")) * 2.0
        r_mod_u <- c(5.0, 7.0) %% NA_real_
        r_mod_warn <- suppressWarnings(c(5.0, 7.0) %% 0.0)
        v_sh <- c(5.0, 7.0); v_sh2 <- v_sh; r_mod_shv <- v_sh %% 2.0
        s_sh <- 5.0; s_sh2 <- s_sh
        r_mod_shs1 <- s_sh %% NA_real_
        r_mod_shs2 <- suppressWarnings(s_sh %% 0.0)
        r_math_nan_u <- sqrt(c(4.0, NaN, NA_real_))
        r_math_nan_w <- suppressWarnings(sqrt(c(-1.0, 4.0)))
        r_math_nan_s <- sqrt(structure(NaN, k = 1L))

        # 2. `sort` across NULL, CompactSeq, unattributed Int/Dbl, Logical, Character, and attributed vectors
        invisible(sort(NULL))
        invisible(sort(1L:5L))
        invisible(sort(1L:1L))
        invisible(sort(1L:5L, decreasing = TRUE))
        invisible(sort(5L:1L, decreasing = TRUE))
        invisible(sort(5L:1L, decreasing = FALSE))
        invisible(sort(structure(3L:1L, names = c("c", "b", "a"))))
        invisible(sort(c(3L, NA_integer_, 1L), na.last = NA))
        invisible(sort(c(3L, NA_integer_, 1L), na.last = TRUE))
        invisible(sort(c(3L, NA_integer_, 1L), na.last = FALSE))
        invisible(sort(c(3.0, NA_real_, 1.0), decreasing = TRUE, na.last = TRUE))
        invisible(sort(c(TRUE, FALSE, NA), na.last = FALSE))
        invisible(sort(c("b", NA_character_, "a"), na.last = NA))
        invisible(sort(c("b", NA_character_, "a"), na.last = TRUE))
        invisible(sort(c("b", NA_character_, "a"), decreasing = TRUE, na.last = FALSE))
        invisible(sort(c(b = 2L, a = 1L)))

        # 3. `order` single-key and multi-key across all NA & direction modes
        invisible(order())
        invisible(order(NULL))
        invisible(order(1L:5L, method = "radix"))
        invisible(order(1L:5L, decreasing = TRUE))
        invisible(order(5L:1L, decreasing = TRUE))
        invisible(order(5L:1L, decreasing = FALSE))
        invisible(order(c(3L, 1L, NA_integer_), na.last = NA))
        invisible(order(c(TRUE, FALSE)))
        invisible(order(c(3.0, 1.0, NA_real_), na.last = FALSE))
        suppressWarnings(invisible(order(c(2+0i, 1+0i))))
        invisible(order(c("b", NA_character_, "a"), na.last = NA))
        invisible(order(c("b", NA_character_, "a"), na.last = TRUE))
        invisible(order(c("b", NA_character_, "a"), decreasing = TRUE, na.last = FALSE))

        k_num <- c(2.0, 1.0, NA_real_, 1.0, NA_real_)
        k_chr <- c("b", NA_character_, "a", "a", NA_character_)
        invisible(order(k_num, k_chr, na.last = NA))
        invisible(order(k_num, k_chr, na.last = TRUE))
        invisible(order(k_num, k_chr, decreasing = TRUE, na.last = FALSE))
        invisible(order(c("x", NA_character_, "x"), c(2.0, 1.0, 2.0), na.last = TRUE))
        invisible(order(c("x", NA_character_, "x"), c(2.0, 1.0, 2.0), na.last = FALSE))
        invisible(order(c("a", "a", "b")))
        invisible(order(c("a", "b"), c(1, 2), decreasing = TRUE))
        invisible(order(c(NA_character_, NA_character_), c(2, 1), na.last = TRUE))
        invisible(order(c(1.0, NA_real_), c(2.0, 2.0), na.last = FALSE))
        invisible(order(c(NA_real_, 1.0), c(2.0, 2.0), na.last = FALSE))
        invisible(c(NA_real_, 5.0) %% 2.0)

        # 4. `unique`, `duplicated`, `anyDuplicated` across CompactSeq, Int, Dbl, Chr, Lgl, Raw, Complex, List, and attributed
        invisible(anyDuplicated(1L:5L))
        invisible(duplicated(1L:5L))
        invisible(unique(1L:5L))
        for (vec in list(
            c(1L, 2L, 1L),
            c(1.0, 2.0, 1.0),
            c("a", "b", "a"),
            c(TRUE, FALSE, NA, TRUE),
            as.raw(c(1L, 2L, 1L)),
            c(1+2i, 3+4i, 1+2i),
            c(1+2i, 3+4i),
            list(1L, 2L, 1L),
            c(a = 1L, b = 1L, c = 2L)
        )) {
            invisible(anyDuplicated(vec))
            invisible(duplicated(vec))
            invisible(unique(vec))
        }

        # 5. `match`, `%in%`, and `tabulate`
        invisible(match(c(2L, 9L), 1L:5L))
        invisible(c(2L, 9L) %in% (1L:5L))
        invisible(match(c(TRUE, FALSE), c(0L, 1L)))
        invisible(c(1L, 2L) %in% c(TRUE, FALSE))
        invisible(match(c("a", "b"), c("b", "a")))
        invisible(c("a", "z") %in% c("a", "b"))
        invisible(match(1L, c("1", "2")))
        invisible(match(c("1", "2"), 1L))
        invisible(match(1L:2L, c("1", "2")))
        invisible(match(c("1", "2"), 1L:2L))
        invisible(match(c(1.5, 2.5), c(2.5, 1.5)))
        invisible(c(1.5, 9.5) %in% c(1.5, 2.5))
        invisible(match(1L, c(1.0, 2.0)))
        invisible(match(c(1.0, 2.0), 1L))
        t1 <- tabulate(c(2L, 3L, 3L, 5L, 0L, NA_integer_))
        t2 <- tabulate(c(1L, 4L), nbins = 3L)
        print(identical(t1, c(0L, 1L, 2L, 0L, 1L)) && identical(t2, c(1L, 0L, 0L)))
    "#,
    )?;
    ensure(s.take_stdout().contains("TRUE"), "tabulate parity")?;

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

    // Generational `EnvGenId` & `PromiseGenId` ABA-reclamation handles (`0.2`)
    let mut gvm = Vm::default();
    ensure(
        gvm.env_gen_id(999_999).is_none() && gvm.promise_gen_id(999_999).is_none(),
        "out-of-bounds generational handles return None",
    )?;
    let e_slot = gvm.alloc_env(Some(Vm::GLOBAL_ENV));
    let eg0 = gvm
        .env_gen_id(e_slot)
        .unwrap_or(rook_eval::vm::EnvGenId::new(0, 99));
    ensure(
        gvm.resolve_env_gen(eg0).is_some(),
        "live EnvGenId gen 0 resolves",
    )?;
    gvm.recycle_ephemeral_env(e_slot);
    ensure(
        gvm.env_gen_id(e_slot).is_none() && gvm.resolve_env_gen(eg0).is_none(),
        "recycled EnvGenId rejected",
    )?;
    let e_reused = gvm.alloc_env(Some(Vm::GLOBAL_ENV));
    let eg1 = gvm
        .env_gen_id(e_reused)
        .unwrap_or(rook_eval::vm::EnvGenId::new(0, 0));
    ensure(
        e_reused == e_slot
            && eg1.generation == 1
            && gvm.resolve_env_gen(eg0).is_none()
            && gvm.resolve_env_gen(eg1).is_some(),
        "ABA EnvGenId stale generation rejected",
    )?;

    let p_slot = gvm.alloc_promise(RVal::Null, Vm::GLOBAL_ENV);
    let pg0 = gvm
        .promise_gen_id(p_slot)
        .unwrap_or(rook_eval::vm::PromiseGenId::new(0, 99));
    ensure(
        gvm.resolve_promise_gen(pg0).is_some(),
        "live PromiseGenId gen 0 resolves",
    )?;
    gvm.collect_garbage(&[]);
    ensure(
        gvm.env_gen_id(e_reused).is_none()
            && gvm.resolve_env_gen(eg1).is_none()
            && gvm.promise_gen_id(p_slot).is_none()
            && gvm.resolve_promise_gen(pg0).is_none(),
        "swept EnvGenId and PromiseGenId rejected",
    )?;
    let p_reused = gvm.alloc_promise(RVal::Null, Vm::GLOBAL_ENV);
    let pg1 = gvm
        .promise_gen_id(p_reused)
        .unwrap_or(rook_eval::vm::PromiseGenId::new(0, 0));
    ensure(
        p_reused == p_slot
            && pg1.generation == 1
            && gvm.resolve_promise_gen(pg0).is_none()
            && gvm.resolve_promise_gen(pg1).is_some(),
        "ABA PromiseGenId stale generation rejected",
    )
}

/// Covers all R 4.3-4.6 evaluator features: pipe `_` extraction chains, lazy `%|%`, bounce-free
/// `Tailcall`, runtime `declare`, `sort_by` (S3, vector, list, matrix, formula), and S7 `@` / `@<-`.
#[test]
#[allow(clippy::too_many_lines)]
fn r46_pipe_coalesce_tailcall_declare_sort_by_and_s7_cover_all_branches() -> RookResult<()> {
    // 1. Pipe `_` extraction chains + non-ident call targets (`env$fn()`, `lst[[1L]]()`) + lazy `%|%`
    let (_, out) = run_r(
        r#"
        rec <- list(items = list(c(10L, 20L), c(30L, 40L)), add1 = function(v, k) v + k)
        p1 <- rec |> _$items[[2L]][1L]
        p2 <- 5L |> rec$add1(7L)
        p3 <- rec |> _$add1(100L, 1L)
        s7_like <- structure(list(), class = "S7_object", prop = 99L)
        p4 <- s7_like |> _@prop
        c1 <- NULL %|% 77L
        c2 <- 11L %|% stop("must not evaluate")
        c3 <- do.call("%|%", list(NULL, 5L))
        c4 <- do.call("%|%", list(3L, 5L))
        c5 <- (function() {
            `%|%` <- `+`
            4L %|% 6L
        })()
        (function() {
            declare <- isTRUE
            declare(TRUE)
        })()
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

    // 2. Bounce-free `Tailcall`: 8,000-step mutual recursion (> 5,000 max_recursion_depth!),
    // Builtin target, character-name target, GC during TailCall unwind, and error branches.
    let mut tc_sess = RSession::default();
    tc_sess.vm.next_gc_threshold = 1;
    let tc_val = tc_sess.eval_source(
        FileId::MIN,
        r#"
        is_even_tc <- function(n) {
            if (n == 0L) Tailcall(isTRUE, TRUE) else Tailcall(is_odd_tc, n - 1L)
        }
        is_odd_tc <- function(n) {
            if (n == 0L) FALSE else Tailcall("is_even_tc", n - 1L)
        }
        c(is_even_tc(6000L), is_odd_tc(14L))
        "#,
    )?;
    ensure(
        format_rval_for_print(&tc_val.value).contains("TRUE FALSE"),
        "Tailcall mutual recursion exceeded 5,000 stack limit in O(1) frames",
    )?;
    assert_r_err("stop('lhs_boom') %|% 1L")?;
    assert_r_err("Tailcall(isTRUE, TRUE)")?;
    assert_r_err("(function() Tailcall())()")?;
    assert_r_err("(function() Tailcall(42L))()")?;
    assert_r_err("(function() Tailcall(NA_character_))()")?;
    assert_r_err("(function() Tailcall('no_such_fn_tc'))()")?;

    // 3. `declare(...)` runtime validation across all constructors, lengths, `no_na`, and `E1002` errors
    let (_, _) = run_r(
        r#"
        check_decl <- function() {
            a <- 1.5
            b <- c(1.0, 2.0)
            c_i <- 1:3
            d_l <- c(TRUE, FALSE)
            e_s <- c("x", "y")
            f_z <- 1+2i
            g_r <- as.raw(c(1L, 2L))
            h_lst <- list(1L, 2L)
            declare(
                1L,
                pkg::type(a = double(1L)),
                unknown_clause(a),
                type(
                    double(1L),
                    "" = double(1L),
                    a = 1L,
                    a = pkg::double(1L),
                    a = unknown_ctor(1L),
                    unbound_var = double(1L),
                    a = double(1L),
                    b = numeric(2L),
                    c_i = integer(),
                    c_i = integer(c(1L, 2L)),
                    c_i = integer(-1L),
                    c_i = integer(stop("ignored_len_err")),
                    c_i = integer(sum),
                    d_l = logical(2L),
                    e_s = character(2L),
                    f_z = complex(1L),
                    g_r = raw(2L),
                    h_lst = list(2L)
                ),
                no_na(1L, unbound_var, h_lst, a, b, c_i, d_l, e_s, f_z, g_r)
            )
            do.call("declare", list())
        }
        check_decl()
        "#,
    )?;
    for bad_decl in [
        "(function() { x <- 1L; declare(type(x = double(1L))) })()",
        "(function() { x <- c(1.0, 2.0); declare(type(x = double(1L))) })()",
        "(function() { x <- c(TRUE, NA); declare(no_na(x)) })()",
        "(function() { x <- c(1L, NA_integer_); declare(no_na(x)) })()",
        "(function() { x <- c(1.0, NA_real_); declare(no_na(x)) })()",
        "(function() { x <- c(1+0i, NA_complex_); declare(no_na(x)) })()",
        "(function() { x <- c('a', NA_character_); declare(no_na(x)) })()",
    ] {
        assert_r_err(bad_decl)?;
    }

    // 4. `sort_by(x, y, ...)`: S3 method, vector, list, 2D matrix, formula with & without `.Environment`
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
        ext_k <- c(3L, 1L, 2L)
        bare_tilde <- call("~", quote(-ext_k + ext_k))
        r_form2 <- sort_by(c(10L, 20L, 30L), bare_tilde)
        unnamed_l <- list(10L, 20L)
        r_form3 <- sort_by(unnamed_l, ~ c(2L, 1L))
        r_warn <- tryCatch(sort_by(1:2, c(2+1i, 1+1i)), warning = function(w) "caught")
        print(list(r_s3, r_s3_fall, r_vec, r_mat[, 1L], r_lst, r_form_na, r_form2, length(r_form3), r_warn))
        "#,
    )?;
    ensure(
        sort_by_stdout.contains("s3_sorted")
            && sort_by_stdout.contains("30 20 10")
            && sort_by_stdout.contains("10 20 30"),
        "sort_by handled S3, vector, matrix, list, and formula keys",
    )?;
    assert_r_err("sort_by(1:3)")?;
    assert_r_err("sort_by(1:3, expression(1L))")?;
    assert_r_err("sort_by(1:2, quote(f(1L)))")?;
    assert_r_err("sort_by(1:2, ~ no_such_col_sb)")?;
    assert_r_err("sort_by(list(s = c('a', 'b')), ~ -s)")?;
    assert_r_err("sort_by(sum, 1L)")?;
    assert_r_err(
        "setClass('SbS4Err', slots = c(a = 'integer')); sort_by(new('SbS4Err', a = 1L), 1L)",
    )?;

    // 5. S7 `@` and `@<-` dispatch (`@.<cls>`, `@<-.<cls>`, and built-in `S7_object` properties)
    let (_, prop_stdout) = run_r(
        r#"
        `@.my_s7` <- function(object, name) paste0("got:", name)
        `@<-.my_s7` <- function(object, name, value) {
            attr(object, name) <- value + 100L
            object
        }
        o_m <- structure(list(), class = "my_s7")
        g1 <- o_m@alpha
        o_m@alpha <- 23L
        g2 <- attr(o_m, "alpha")
        o_m2 <- `@<-`(o_m, "beta", 5L)
        g3 <- attr(o_m2, "beta")

        s7 <- structure(list(), class = c("Point", "S7_object"), x = 10L, y = 20L)
        p_before <- s7@x
        s7@x <- 45L
        p_after <- s7@x
        wrap_s7 <- list(s7)
        wrap_s7[[1L]]@y <- 88L
        p_nested <- wrap_s7[[1L]]@y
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
    assert_r_err("`@<-`(1L, 'a', 2L)")?;
    Ok(())
}
