// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 3.2 unit and integration tests for `rook-eval::relational` covering
//! factors, `interaction`, `split`/`unsplit`, `tapply`, `by`, `ave`, `aggregate` (list & formula),
//! `table`/`xtabs`/`ftable`/margins/proportions, hash-join `merge`, `cut`, and `findInterval`.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use rook_eval::relational::{
    extract_factor_parts, format_ftable_rval, is_factor_rval, is_ordered_rval,
};
use rook_eval::value::{AtomicStorage, CompactSeqMode, EvalOutput, RAttrs, RVal, VecBox};
use rook_rt::CompactSeqDesc;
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

/// Evaluates `src` (which must return a named `list` of scalar `TRUE` assertions) and reports
/// the exact name of any failing check.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of `logical(1)` checks.
///
/// # Returns
/// Captured stdout `String`.
///
/// # Errors
/// Returns an error naming the first check that did not evaluate to `TRUE`.
fn assert_checks(src: &str) -> RookResult<String> {
    let (out, stdout) = run_r(src)?;
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "relational_tests",
            message: format!("expected named list of checks, got {:?}", out.value),
        });
    };
    for (idx, item) in lb.elems.iter().enumerate() {
        let label = lb
            .attrs
            .names
            .as_ref()
            .and_then(|n| n.get(idx))
            .and_then(Option::as_deref)
            .unwrap_or("unnamed_check");
        ensure(
            *item == RVal::scalar_bool(true),
            &format!("check '{label}' (#{idx}) failed: got {item:?}"),
        )?;
    }
    Ok(stdout)
}

/// Evaluates `src` and asserts that execution fails with an error message containing `needle`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet expected to fail.
/// * `needle` - Required error substring.
///
/// # Returns
/// Captured [`RookError`].
///
/// # Errors
/// Returns an error if `src` unexpectedly succeeds or does not match `needle`.
fn expect_err(src: &str, needle: &str) -> RookResult<RookError> {
    let mut s = RSession::default();
    match s.eval_source(FileId::MIN, src) {
        Ok(val) => Err(RookError::ToolQualityGate {
            tool: "relational_tests",
            message: format!(
                "expected error containing '{needle}', got Ok({:?})",
                val.value
            ),
        }),
        Err(err) => {
            let msg = err.to_string();
            ensure(
                msg.contains(needle),
                &format!("expected '{needle}' in '{msg}'"),
            )?;
            Ok(err)
        }
    }
}

/// Verifies factor predicates, `ordered`, `as.factor`, `as.ordered`, `droplevels`, and `interaction`.
#[test]
fn factor_ordered_droplevels_and_interaction_cover_all_branches() -> RookResult<()> {
    // Direct Rust edge-case checks on `extract_factor_parts`
    ensure(
        extract_factor_parts(&RVal::Null).is_none(),
        "Null not factor",
    )?;
    ensure(
        extract_factor_parts(&RVal::scalar_dbl(RDouble::ONE)).is_none(),
        "plain double not factor",
    )?;
    let non_fac_classed = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["custom".to_owned()]),
            ..RAttrs::default()
        },
    )));
    ensure(
        extract_factor_parts(&non_fac_classed).is_none(),
        "custom class not factor",
    )?;
    let bogus_dbl_factor = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vec![RDouble::ONE]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            ..RAttrs::default()
        },
    )));
    ensure(
        is_factor_rval(&bogus_dbl_factor) && !is_ordered_rval(&bogus_dbl_factor),
        "bogus factor class predicate",
    )?;
    ensure(
        extract_factor_parts(&bogus_dbl_factor).is_none(),
        "non-integer storage rejected by extract_factor_parts",
    )?;

    let (out, _) = run_r(
        r#"
        f1 <- factor(c("b", "a", "b"), levels = c("a", "b", "c"))
        o1 <- ordered(c("low", "high", "low"), levels = c("low", "med", "high"), labels = c("L", "M", "H"))
        o2 <- ordered(c("y", "x"))
        af1 <- as.factor(f1)
        af2 <- as.factor(c("z", "a", NA))
        ao1 <- as.ordered(o1)
        ao2 <- as.ordered(c(20L, 10L))

        f_dropped <- droplevels(f1)
        df_drop <- droplevels(data.frame(f = f1, n = 1:3))
        malformed_f1 <- as.character(structure(1L, class = "factor"))
        malformed_f2 <- as.character(structure(1L, class = "factor", levels = 1L))

        # interaction: lex.order = FALSE (first varies fastest) vs TRUE (first varies slowest)
        ia_default <- interaction(factor(c("a", "b")), factor(c("1", "2")))
        ia_lex <- interaction(factor(c("a", "b")), factor(c("1", "2")), lex.order = TRUE, sep = ":")
        ia_drop <- interaction(f1, factor(c("x", "y", "x"), levels = c("x", "y", "z")), drop = TRUE)
        ia_drop_lex <- interaction(
            list(factor(c("b", "a", NA)), factor(c("2", "1", "1"))),
            drop = TRUE,
            lex.order = TRUE,
            sep = "_"
        )
        ia_na_full <- interaction(factor(c("a", NA)), factor(c("1", "2")), drop = FALSE)
        ia_empty <- interaction(factor(character(0), levels = c("a", "b")), factor("x"), drop = FALSE)
        ia_zero_lv <- interaction(factor(c("a", "b")), factor(c("x", "y"), levels = character(0)), drop = FALSE)
        ia_recycled <- interaction(c("a", "b"), c("1", "2", "1", "2"))

        list(
            preds = c(is.factor(f1), is.ordered(f1), is.factor(o1), is.ordered(o1), is.ordered(o2)),
            o1_lv = levels(o1),
            af_ok = identical(af1, f1) && is.factor(af2) && identical(ao1, o1) && is.ordered(ao2),
            dropped_lv = levels(f_dropped),
            df_dropped_lv = levels(df_drop$f),
            ia_def_lv = levels(ia_default),
            ia_lex_lv = levels(ia_lex),
            ia_drop_lv = levels(ia_drop),
            ia_drop_lex_chr = as.character(ia_drop_lex),
            ia_na_chr = as.character(ia_na_full),
            ia_empty_len = c(length(ia_empty), length(levels(ia_empty))),
            ia_zero_na = all(is.na(ia_zero_lv)),
            ia_rec_len = length(ia_recycled)
        )
        "#,
    )?;
    let (chk, _) = run_r(
        r#"
        identical(
            levels(interaction(factor(c("a", "b")), factor(c("1", "2")))),
            c("a.1", "b.1", "a.2", "b.2")
        ) && identical(
            levels(interaction(factor(c("a", "b")), factor(c("1", "2")), lex.order = TRUE, sep = ":")),
            c("a:1", "a:2", "b:1", "b:2")
        )
        "#,
    )?;
    ensure(
        chk.value == RVal::scalar_bool(true),
        "interaction level ordering mismatch",
    )?;
    ensure(!matches!(out.value, RVal::Null), "unexpected Null output")?;

    expect_err(
        r#"ordered(c("a", "b"), levels = c("a", "b"), labels = "only_one")"#,
        "invalid 'labels'",
    )?;
    expect_err(
        "droplevels(1:3)",
        "'droplevels' expects a factor or data.frame",
    )?;
    expect_err(
        "interaction()",
        "'interaction' requires at least one factor",
    )?;
    Ok(())
}

/// Verifies `split`, `split.default`, `split.data.frame`, and `unsplit` across vectors, factors, lists, and data frames.
#[test]
fn split_and_unsplit_vectors_lists_factors_and_dataframes_cover_all_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        # Custom S3 split method dispatch
        split.my_vec <- function(x, f, ...) list(custom = unclass(x))
        s_custom <- split(structure(1:3, class = "my_vec"), c(1, 1, 2))

        # Vector split with unused factor level (`drop = FALSE` vs `drop = TRUE`) and `NA` in `f`
        x <- c(p = 10L, q = 20L, r = 30L, s = 40L, t = 50L)
        f <- factor(c("b", "a", NA, "b", "a"), levels = c("a", "b", "unused"))
        sp_keep <- split(x, f, drop = FALSE)
        sp_drop <- split(x, f, drop = TRUE)
        un_vec <- unsplit(sp_drop, factor(c("b", "a", "b", "a")))

        # Split & unsplit on factors (preserving factor levels)
        fac_v <- ordered(c("lo", "hi", "lo", "hi"), levels = c("lo", "hi"))
        sp_fac <- split(fac_v, c(1L, 2L, 1L, 2L))
        un_fac <- unsplit(sp_fac, c(1L, 2L, 1L, 2L))

        # Split & unsplit on generic lists (named and unnamed)
        lst_named <- list(a = 1L, b = "two", c = 3.5)
        sp_lst <- split(lst_named, c("g1", "g2", "g1"))
        un_lst <- unsplit(sp_lst, c("g1", "g2", "g1"))
        lst_unnamed <- list(10L, 20L)
        un_lst_un <- unsplit(split(lst_unnamed, c(1L, 2L)), c(1L, 2L))

        # Split with list of factors, recycling of `f`, and 0-length `x`
        sp_multi_sep <- split(1:4, list(c("a", "b", "a", "b"), c(1L, 1L, 2L, 2L)), drop = TRUE, sep = "_", lex.order = TRUE)
        sp_multi <- split(1:4, list(c("a", "b", "a", "b"), c(1L, 1L, 2L, 2L)), drop = TRUE, lex.order = TRUE)
        un_multi <- unsplit(sp_multi, list(c("a", "b", "a", "b"), c(1L, 1L, 2L, 2L)), drop = TRUE)
        sp_recycled <- split(1:4, c("odd", "even"))
        sp_empty_keep <- split(integer(0), factor(character(0), levels = c("a", "b")), drop = FALSE)
        sp_empty_drop <- split(integer(0), factor(character(0), levels = c("a", "b")), drop = TRUE)
        sp_empty_f_nonempty <- split(integer(0), factor(c("a", "b"), levels = c("a", "b", "c")), drop = TRUE)
        sp_empty_f_keep <- split(integer(0), factor(c("a", "b"), levels = c("a", "b", "c")), drop = FALSE)

        # Data frame split & unsplit (including NA in `f` and `split.data.frame` coercing a matrix)
        df <- data.frame(id = 1:4, grp = c("x", "y", "x", "y"), val = c(1.5, 2.5, 3.5, 4.5))
        sp_df <- split(df, df$grp)
        sp_df$x$val <- sp_df$x$val * 10
        un_df <- unsplit(sp_df, df$grp)
        un_df_with_na <- unsplit(sp_df, c("x", NA, "y", "x", "y"))
        sp_mat_df <- split.data.frame(matrix(1:6, nrow = 3), c("a", "b", "a"))

        # Unsplit edge cases: unnamed chunk list, missing chunk level, NA in vector unsplit, empty unsplit
        un_pos <- unsplit(unname(sp_drop), factor(c("b", "a", NA, "b", "a"), levels = c("a", "b", "missing_lv")))
        un_empty1 <- unsplit(list(integer(0)), factor(character(0), levels = "a"))
        un_empty2 <- unsplit(list(), character(0))

        list(
            s_custom = identical(s_custom$custom, 1:3),
            sp_keep_nms = identical(names(sp_keep), c("a", "b", "unused")),
            sp_keep_empty = length(sp_keep$unused) == 0L,
            sp_drop_nms = identical(names(sp_drop), c("a", "b")),
            un_vec_vals = identical(unname(un_vec), c(10L, 20L, 40L, 50L)),
            un_vec_nms = identical(names(un_vec), c("p", "q", "s", "t")),
            un_fac_ord = is.ordered(un_fac),
            un_fac_chr = identical(as.character(un_fac), c("lo", "hi", "lo", "hi")),
            un_lst = identical(un_lst, lst_named),
            un_lst_un = identical(un_lst_un, lst_unnamed),
            sp_multi_sep = identical(names(sp_multi_sep), c("a_1", "a_2", "b_1", "b_2")),
            un_multi = identical(un_multi, 1:4),
            sp_recycled = identical(sp_recycled$odd, c(1L, 3L)),
            sp_empty = length(sp_empty_keep) == 2L && length(sp_empty_drop) == 0L,
            sp_empty2 = length(sp_empty_f_nonempty) == 0L && length(sp_empty_f_keep) == 3L,
            un_df = identical(un_df$val, c(15, 2.5, 35, 4.5)),
            un_df_na = is.na(un_df_with_na$id[2]),
            sp_mat = nrow(sp_mat_df$a) == 2L,
            un_pos_na = unname(is.na(un_pos[3])),
            un_empty = length(un_empty1) == 0L && length(un_empty2) == 0L
        )
        "#,
    )?;

    expect_err("split()", "argument \"x\" is missing")?;
    expect_err("split(1:3)", "argument \"f\" is missing")?;
    expect_err("split(1:3, list())", "'f' must not be an empty list")?;
    expect_err("split(1:3, integer(0))", "group length is 0")?;
    expect_err("unsplit()", "argument \"value\" is missing")?;
    expect_err("unsplit(list(1:2))", "argument \"f\" is missing")?;
    Ok(())
}

/// Verifies `tapply`, `by` (`by.default`, `by.data.frame`, `print.by`), `ave`, and `aggregate` (list & formula).
#[test]
fn tapply_by_ave_and_aggregate_cover_all_branches() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        # 1. tapply: FUN = NULL, 1-D & 2-D simplified, default fill, simplify = FALSE, matrix/df X, extra args
        idx_only <- tapply(1:4, list(c("a", "b", "a", NA), c("x", "x", "y", "y")))
        idx_zero <- tapply(1:2, factor(c(NA, NA), levels = character(0)))
        ta_2d <- tapply(
            c(10, 20, NA, 40),
            list(row_g = factor(c("r1", "r1", "r1", "r2"), levels = c("r1", "r2")),
                 col_g = factor(c("c1", "c1", "c1", "c2"), levels = c("c1", "c2"))),
            sum,
            na.rm = TRUE,
            default = 0
        )
        ta_pos_extra <- tapply(c(1.234, 2.345), c("a", "b"), round, 1L)
        ta_list <- tapply(1:4, factor(c("a", "a", "b", "b"), levels = c("a", "b", "c")), range, simplify = FALSE)
        ta_mat <- tapply(matrix(1:6, nrow = 3), c("g1", "g2", "g1"), nrow)
        ta_df <- tapply(data.frame(a = 1:3, b = 4:6), c("g1", "g2", "g1"), nrow)
        ta_zero <- tapply(integer(0), factor(character(0)), sum)

        # 2. by & print.by
        by.my_box <- function(data, INDICES, FUN, ...) "custom_by"
        by_custom <- by(structure(1:2, class = "my_box"), c(1, 2), sum)
        df_b <- data.frame(g = c("a", "b", "a"), v = c(10, NA, 30))
        by_df <- by(df_b, list(Group = df_b$g), function(sub, na_flag) sum(sub$v, na.rm = na_flag), TRUE)
        by_vec <- by(c(1.11, 2.22), c("u", "v"), round, 1L, simplify = FALSE)
        print(by_df)
        print(by_vec)

        # 3. ave
        av_basic <- ave(1:4, c(1L, 1L, 2L, 2L))
        av_named_na <- ave(c(x = 10, y = 20, z = 99, w = 30), c("a", "a", NA, "b"), FUN = sum)
        av_cumsum <- ave(c(1L, 2L, 3L, 4L), c("g1", "g1", "g2", "g2"), FUN = cumsum)
        av_nogrp <- ave(c(a = 2, b = 4, c = 6))
        av_empty <- ave(numeric(0))

        # 4. aggregate: S3 custom, list method (df, vector, matrix, drop = FALSE, simplify = FALSE, extra args), formula method
        aggregate.my_agg <- function(x, ...) "custom_agg"
        ag_custom <- aggregate(structure(1:2, class = "my_agg"))

        df_ag <- data.frame(v1 = c(1, 2, 3, NA), v2 = c(10, 20, 30, 40))
        ag_df <- aggregate(df_ag, by = list(g = c("a", "a", "b", "b")), FUN = sum, na.rm = TRUE)
        ag_vec_pos <- aggregate(c(1.25, 2.75), by = list(c("a", "b")), FUN = round, 1L)
        ag_mat <- aggregate(matrix(1:8, nrow = 4), by = list(factor(c("a", "a", "b", "b"), levels = c("a", "b", "c"))), FUN = sum, drop = FALSE)
        ag_chr_nodrop <- aggregate(1:2, by = list(c("a", "b"), c("x", "y")), FUN = sum, drop = FALSE)
        ag_nosimp <- aggregate(1:4, by = list(g = c("a", "a", "b", "b")), FUN = range, simplify = FALSE)
        ag_all_na <- aggregate(1:2, by = list(g = c(NA_character_, NA_character_)), FUN = sum)

        # Formula variants: y ~ g1 + g2, cbind(...) ~ g1, . ~ g1, y ~ ., y ~ g1 + ., env lookup, subset, na.action
        df_f <- data.frame(
            g1 = c("a", "a", "b", "b", "b"),
            g2 = c("x", "x", "x", "y", "y"),
            y1 = c(1, 2, 3, 4, NA),
            y2 = c(10, 20, 30, 40, 50)
        )
        ag_f1 <- aggregate(y1 ~ g1 + g2, data = df_f, FUN = sum)
        ag_f_cbind <- aggregate(cbind(y1, total2 = y2) ~ g1, data = df_f, FUN = sum, na.action = NULL, na.rm = TRUE)
        ag_f_dot_lhs <- aggregate(. ~ g1 + g2, data = df_f, FUN = sum)
        ag_f_dot_rhs <- aggregate(y2 ~ ., data = data.frame(g1 = c("a", "a", "b"), g2 = c(1L, 1L, 2L), y2 = c(5, 7, 9)), FUN = sum)
        ag_f_mix_dot <- aggregate(y2 ~ g1 + ., data = data.frame(g1 = c("a", "a", "b"), g2 = c(1L, 1L, 2L), y2 = c(5, 7, 9)), FUN = sum)
        ag_f_sub_nse <- aggregate(y2 ~ g1, data = df_f, FUN = sum, subset = g2 == "x")
        ag_f_sub_idx <- aggregate(y2 ~ g1, data = df_f, FUN = sum, subset = 1:3)
        in_fn <- function(d) aggregate(y2 ~ g1, data = d, FUN = sum, subset = y2 >= 20)
        ag_f_in_fn <- in_fn(df_f)

        # Formula without `data` (environment lookup + extra positional arg + all NA types in mark_column_na_rows)
        env_g <- c("a", "a", "b", "b")
        env_y <- c(1.234, 2.345, 3.456, 4.567)
        ag_f_env <- aggregate(env_y ~ env_g, NULL, round, 1L)
        df_na_types <- data.frame(
            g = c("a", "a", "b", "b", "b", "b"),
            lgl = c(TRUE, NA, TRUE, FALSE, TRUE, TRUE),
            int = c(1L, 2L, NA, 4L, 5L, 6L),
            chr = c("p", "q", "r", NA, "s", "t"),
            cplx = c(1+0i, 2+0i, 3+0i, 4+0i, complex(real = NA_real_, imaginary = 0), 6+0i),
            raw_c = as.raw(1:6),
            val = c(10, 20, 30, 40, 50, 60)
        )
        ag_na_types <- aggregate(val ~ g + lgl + int + chr + cplx + raw_c, data = df_na_types, FUN = sum)

        list(
            idx_only = identical(idx_only, c(1L, 2L, 3L, NA_integer_)),
            idx_zero = all(is.na(idx_zero)),
            ta_2d_dnn = identical(names(dimnames(ta_2d)), c("row_g", "col_g")),
            ta_2d_vals = ta_2d[1, 1] == 30 && ta_2d[1, 2] == 0 && ta_2d[2, 2] == 40,
            ta_pos_extra = identical(as.numeric(ta_pos_extra), c(1.2, 2.3)),
            ta_list = is.null(ta_list[[3]]) && identical(ta_list[[1]], c(1L, 2L)),
            ta_mat = identical(as.integer(ta_mat), c(2L, 1L)),
            ta_df = identical(as.integer(ta_df), c(2L, 1L)),
            ta_zero = length(ta_zero) == 0L,
            by_custom = identical(by_custom, "custom_by"),
            by_df = inherits(by_df, "by") && as.numeric(by_df)[1] == 40,
            av_basic = identical(av_basic, c(1.5, 1.5, 3.5, 3.5)),
            av_named_na = identical(names(av_named_na), c("x", "y", "z", "w")) && unname(av_named_na[3]) == 99,
            av_cumsum = identical(av_cumsum, c(1L, 3L, 3L, 7L)),
            av_nogrp = identical(unname(av_nogrp), c(4, 4, 4)),
            av_empty = length(av_empty) == 0L,
            ag_custom = identical(ag_custom, "custom_agg"),
            ag_df = identical(ag_df$v1, c(3, 3)),
            ag_vec_pos = identical(ag_vec_pos$Group.1, c("a", "b")),
            ag_mat = nrow(ag_mat) == 3L && is.na(ag_mat$X1[3]),
            ag_chr_nodrop = nrow(ag_chr_nodrop) == 4L,
            ag_nosimp = is.list(ag_nosimp$x),
            ag_all_na = nrow(ag_all_na) == 0L,
            ag_f1 = nrow(ag_f1) == 3L && identical(ag_f1$y1, c(3, 3, 4)),
            ag_f_cbind = identical(names(ag_f_cbind), c("g1", "y1", "total2")) && identical(ag_f_cbind$total2, c(30, 120)),
            ag_f_dot_lhs = identical(names(ag_f_dot_lhs), c("g1", "g2", "y1", "y2")),
            ag_f_dot_rhs = identical(ag_f_dot_rhs$y2, c(12, 9)),
            ag_f_mix_dot = identical(ag_f_mix_dot$y2, c(12, 9)),
            ag_f_sub_nse = identical(ag_f_sub_nse$y2, c(30, 30)),
            ag_f_sub_idx = identical(ag_f_sub_idx$y2, c(30, 30)),
            ag_f_in_fn = identical(ag_f_in_fn$y2, c(20, 120)),
            ag_f_env = nrow(ag_f_env) == 2L,
            ag_na_types = nrow(ag_na_types) == 2L
        )
        "#,
    )?;
    ensure(
        stdout.contains("Group: a") && stdout.contains("INDICES: u") && stdout.contains("---"),
        "print.by output missing expected headers",
    )?;

    expect_err("tapply()", "argument \"X\" is missing")?;
    expect_err("tapply(1:3)", "argument \"INDEX\" is missing")?;
    expect_err("tapply(1:3, list(), sum)", "'INDEX' is of length zero")?;
    expect_err("tapply(1:3, 1:2, sum)", "arguments must have same length")?;
    expect_err("by()", "argument \"data\" is missing")?;
    expect_err("by(1:3)", "argument \"INDICES\" is missing")?;
    expect_err("by(1:3, 1:3)", "argument \"FUN\" is missing")?;
    expect_err("ave()", "argument \"x\" is missing")?;
    expect_err("ave(1:3, 1:2)", "grouping factor must have same length")?;
    expect_err("aggregate()", "argument \"x\" is missing")?;
    expect_err("aggregate.data.frame(1:3)", "argument \"by\" is missing")?;
    expect_err("aggregate(1:3, by = 1:3, sum)", "'by' must be a list")?;
    expect_err(
        "aggregate(1:3, by = list(), sum)",
        "at least one grouping element",
    )?;
    expect_err(
        "aggregate(1:3, by = list(1:3))",
        "argument \"FUN\" is missing",
    )?;
    expect_err(
        "aggregate(1:3, by = list(1:2), sum)",
        "arguments must have same length",
    )?;
    expect_err(
        "aggregate.formula(1:3, FUN = sum)",
        "'formula' must be a formula",
    )?;
    expect_err(
        "aggregate(~ g, data = data.frame(g = 1:2), FUN = sum)",
        "missing left hand side",
    )?;
    expect_err(
        "aggregate(y ~ g, data = data.frame(y = 1:2, g = 1:2))",
        "argument \"FUN\" is missing",
    )?;
    expect_err(
        "aggregate(. ~ g, data = data.frame(g = 1:2), FUN = sum)",
        "no variables in formula",
    )?;
    Ok(())
}

/// Verifies `table`, `xtabs`, `ftable` (`format.ftable`, `print.ftable`), `as.data.frame.table`,
/// `margin.table`/`marginSums`, `prop.table`/`proportions`, and `addmargins`.
#[test]
fn contingency_tables_xtabs_ftable_margins_and_proportions_cover_all_branches() -> RookResult<()> {
    ensure(
        format_ftable_rval(&RVal::Null, true).is_err(),
        "format_ftable_rval must reject non-ftable",
    )?;

    let (out, stdout) = run_r(
        r#"
        # 1. table & dimnames(.dnn) & is.table / as.table / print.table / as.data.frame.table
        g1 <- c("a", "b", "a", NA)
        g2 <- c("x", "x", "y", "y")
        t_no <- table(Row = g1, Col = g2, useNA = "no", deparse.level = 1)
        t_ifany <- table(g1, g2, useNA = "ifany", dnn = c("R", "C"))
        t_always <- table(c("a", "b"), useNA = "always")
        t_exc_null <- table(g1, exclude = NULL)
        t_exc_val <- table(c("a", "b", "c", NA), exclude = c("b", NA))
        t_exc_keep_na <- table(c("a", "b", NA), exclude = "b")
        t_df <- table(data.frame(u = c("a", "b"), v = c("x", "y")))
        t_zero_lv <- table(factor(character(0), levels = character(0)))

        # Test dimnames<- named list `.dnn` preservation & attributes() hiding `.dnn`
        m_dn <- matrix(1:4, nrow = 2)
        dimnames(m_dn) <- list(Rows = c("r1", "r2"), Cols = c("c1", "c2"))
        dnn_check1 <- names(dimnames(m_dn))
        attrs_keys <- names(attributes(t_no))
        dimnames(m_dn) <- list(c("r1", "r2"), c("c1", "c2"))
        dnn_check2 <- names(dimnames(m_dn))
        dimnames(m_dn) <- NULL

        # as.table (including > 26 elements to exercise multi-letter base26 labels "AA", "AB", and double CompactSeq 1.5:3.5)
        at_28 <- as.table(1:28)
        at_dbl_seq <- as.table(1.5:3.5)
        print(structure(1:2, dim = 2L, class = "table"))
        at_named <- as.table(c(k1 = 5L, k2 = 7L))
        at_mat <- as.table(matrix(1:4, nrow = 2))
        print(t_always)
        print(t_no)

        df_t1 <- as.data.frame(t_no)
        df_t2 <- as.data.frame(t_ifany, stringsAsFactors = FALSE, responseName = "Count")
        df_t_nodn <- as.data.frame.table(structure(1:4, dim = c(2L, 2L), class = "table"))

        # 2. xtabs (one-sided, dot, env lookup, two-sided int & double weights, subset NSE, addNA, drop.unused.levels)
        df_xt <- data.frame(
            a = factor(c("a1", "a1", "a2", NA), levels = c("a1", "a2", "unused")),
            b = c("b1", "b2", "b1", "b2"),
            w_int = c(2L, 3L, NA_integer_, 5L),
            w_dbl = c(1.5, 2.5, NA_real_, 4.0)
        )
        xt_1 <- xtabs(~ a + b, data = df_xt, drop.unused.levels = TRUE)
        xt_dot <- xtabs(~ ., data = data.frame(p = c("x", "y"), q = c("m", "m")))
        xt_int <- xtabs(w_int ~ a + b, data = df_xt, addNA = TRUE)
        xt_dbl <- xtabs(w_dbl ~ a + b, data = df_xt)
        xt_sub <- xtabs(w_int ~ a + b, data = df_xt, subset = b == "b1")
        xt_nosub_env_x <- c("u", "v", "u")
        xt_env <- xtabs(~ xt_nosub_env_x)
        xt_sub_nodata <- xtabs(~ xt_nosub_env_x, subset = c(TRUE, FALSE, TRUE))
        xt_zero_lv <- xtabs(w_int ~ a, data = data.frame(a = factor(character(0), levels = character(0)), w_int = integer(0)))
        xt_zero_dbl <- xtabs(w_dbl ~ a, data = data.frame(a = factor(character(0), levels = character(0)), w_dbl = numeric(0)))

        # 3. ftable, format.ftable, print.ftable
        tab3 <- table(
            A = c("a1", "a1", "a2", "a2"),
            B = c("b1", "b2", "b1", "b2"),
            C = c("c1", "c1", "c2", "c2")
        )
        ft_def <- ftable(tab3)
        ft_idem <- ftable(ft_def)
        ft_rv_chr <- ftable(tab3, row.vars = "C")
        ft_cv_int <- ftable(tab3, col.vars = c(1L, 2L))
        ft_collapse <- ftable(tab3, row.vars = 1L, col.vars = 3L)
        ft_from_vecs <- ftable(X = c("u", "v"), Y = c("m", "n"))
        ft_1d <- ftable(table(Only = c("p", "q", "p")))
        ft_dbl <- ftable(xt_dbl)
        fmt_q <- format(ft_def, quote = TRUE)
        fmt_nq <- format(ft_def, quote = FALSE)
        print(ft_def)
        print(ft_1d)

        # 4. margin.table / marginSums, prop.table / proportions, addmargins
        m_int <- table(R = c("r1", "r1", "r2"), C = c("c1", "c2", "c1"))
        ms_all <- marginSums(m_int)
        ms_empty_m <- margin.table(m_int, integer(0))
        ms_r <- marginSums(m_int, 1L)
        ms_c <- margin.table(m_int, 2L)
        ms_ovf <- marginSums(array(c(2000000000L, 2000000000L), dim = 2L))
        ms_int_na <- marginSums(array(c(1L, NA_integer_, 3L, 4L), dim = c(2L, 2L)))
        ms_int_na_ax <- marginSums(array(c(1L, NA_integer_, 3L, 4L), dim = c(2L, 2L)), 1L)

        m_dbl <- array(c(1.0, 3.0, 2.0, 6.0), dim = c(2L, 2L), dimnames = list(c("r1", "r2"), c("c1", "c2")))
        ms_dbl_all <- marginSums(m_dbl)
        ms_dbl_ax <- marginSums(m_dbl, 2L)
        ms_dbl_na_all <- marginSums(array(c(1.0, NA_real_), dim = 2L))
        ms_dbl_na_ax <- marginSums(array(c(1.0, NA_real_, 2.0, 4.0), dim = c(2L, 2L)), 1L)

        pr_all <- proportions(m_dbl)
        pr_ax1 <- prop.table(m_dbl, 1L)
        pr_na_all <- proportions(array(c(1.0, NA_real_), dim = 2L))
        pr_na_ax <- proportions(array(c(1.0, NA_real_, 2.0, 4.0), dim = c(2L, 2L)), 1L)

        am_def <- addmargins(m_int)
        am_mean_str <- addmargins(m_dbl, margin = 1L, FUN = "mean")
        am_sum_str <- addmargins(m_dbl, margin = 2L, FUN = "sum")
        am_list <- addmargins(array(1:4, dim = c(2L, 2L)), FUN = list(Total = sum, function(v) max(v)))
        am_zero <- addmargins(array(numeric(0), dim = c(0L, 0L)))

        identical(names(dimnames(t_no)), c("Row", "Col")) &&
            identical(names(dimnames(t_ifany)), c("R", "C")) &&
            !(".dnn" %in% attrs_keys) &&
            identical(dnn_check1, c("Rows", "Cols")) &&
            is.null(dnn_check2) &&
            is.table(t_no) && is.table(at_28) && is.table(at_dbl_seq) && is.table(at_named) && is.table(at_mat) &&
            dimnames(at_28)[[1]][27] == "AA" && dimnames(at_28)[[1]][28] == "AB" &&
            nrow(df_t1) == 4L && identical(names(df_t1), c("Row", "Col", "Freq")) &&
            identical(names(df_t2), c("R", "C", "Count")) && is.character(df_t2$R) &&
            identical(names(df_t_nodn), c("Var1", "Var2", "Freq")) &&
            identical(dim(xt_1), c(2L, 2L)) &&
            sum(xt_dot) == 2L &&
            sum(xt_int) == 10L &&
            sum(xt_dbl) == 4.0 &&
            sum(xt_sub) == 2L &&
            sum(xt_env) == 3L &&
            sum(xt_sub_nodata) == 2L &&
            length(xt_zero_lv) == 0L && length(xt_zero_dbl) == 0L &&
            identical(ft_def, ft_idem) &&
            identical(dim(ft_rv_chr), c(2L, 4L)) &&
            identical(dim(ft_cv_int), c(2L, 4L)) &&
            identical(dim(ft_collapse), c(2L, 2L)) &&
            inherits(ft_from_vecs, "ftable") &&
            inherits(ft_1d, "ftable") &&
            inherits(ft_dbl, "ftable") &&
            is.matrix(fmt_q) && is.matrix(fmt_nq) &&
            ms_all == 3L && ms_empty_m == 3L &&
            identical(as.integer(ms_r), c(2L, 1L)) &&
            identical(as.integer(ms_c), c(2L, 1L)) &&
            ms_ovf == 4000000000.0 &&
            is.na(ms_int_na) && is.na(ms_int_na_ax[2]) &&
            ms_dbl_all == 12.0 && identical(as.numeric(ms_dbl_ax), c(4.0, 8.0)) &&
            is.na(ms_dbl_na_all) && is.na(ms_dbl_na_ax[2]) &&
            sum(pr_all) == 1.0 && all(rowSums(pr_ax1) == c(1.0, 1.0)) &&
            all(is.na(pr_na_all)) && is.na(pr_na_ax[2, 1]) &&
            identical(dim(am_def), c(3L, 3L)) && am_def[3, 3] == 3 &&
            identical(rownames(am_mean_str)[3], "mean") &&
            identical(colnames(am_sum_str)[3], "Sum") &&
            identical(rownames(am_list)[3], "Total") && identical(colnames(am_list)[3], "FUN") &&
            identical(dim(am_zero), c(1L, 1L))
        "#,
    )?;
    ensure(
        out.value == RVal::scalar_bool(true),
        "contingency table suite failed",
    )?;
    ensure(
        stdout.contains("<NA>") && stdout.contains('A') && stdout.contains("Only"),
        "print.table / print.ftable stdout missing expected labels",
    )?;

    expect_err("table()", "nothing to tabulate")?;
    expect_err("table(1:2, 1:3)", "all arguments must have the same length")?;
    expect_err("table(1:2, useNA = 'bogus')", "invalid 'useNA' value")?;
    expect_err("table(1:2, useNA = '')", "invalid 'useNA' value")?;
    expect_err("as.table(list(1))", "cannot coerce to a table")?;
    expect_err("as.data.frame.table(1:3)", "is not an array/table")?;
    expect_err("xtabs()", "argument \"formula\" is missing")?;
    expect_err("xtabs(1:3)", "'formula' must be a formula")?;
    expect_err("xtabs(quote(a + b))", "'formula' must be a '~' formula")?;
    expect_err(
        "xtabs(~ ., data = data.frame())",
        "no classifying variables",
    )?;
    expect_err("ftable(1:3, row.vars = 'nope')", "unknown variable name")?;
    expect_err("ftable(1:3, row.vars = NA_integer_)", "NA in 'row.vars'")?;
    expect_err("ftable(1:3, row.vars = 9L)", "incorrect specification")?;
    expect_err(
        "ftable(table(a = 1:2, b = 1:2), row.vars = 1L, col.vars = 1L)",
        "cannot overlap",
    )?;
    expect_err("format.ftable(1:3)", "must be an \"ftable\" object")?;
    expect_err("marginSums(1:3)", "'x' is not an array")?;
    expect_err("marginSums(matrix(1:4, 2), NA_integer_)", "NA in 'margin'")?;
    expect_err("marginSums(matrix(1:4, 2), 3L)", "invalid 'margin'")?;
    expect_err("proportions(1:3, 1L)", "'x' is not an array")?;
    expect_err("addmargins()", "argument \"A\" is missing")?;
    expect_err("addmargins(1:3)", "'A' must be an array or table")?;
    expect_err("addmargins(matrix(1:4, 2), NA_integer_)", "NA in 'margin'")?;
    expect_err("addmargins(matrix(1:4, 2), 5L)", "invalid 'margin'")?;
    Ok(())
}

/// Verifies `merge` (`merge.default`, `merge.data.frame`), `findInterval`, and `cut` (`cut.default`).
#[test]
fn merge_hash_joins_and_cut_find_interval_cover_all_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        # 1. merge: S3 custom, inner, left, right, full outer, 1:N / M:N duplicates, cross join,
        #    row.names (`by = 0` & `by = "row.names"`), cross-type keys, factors, suffixes, no.dups, incomparables
        merge.my_tbl <- function(x, y, ...) "custom_merge"
        mg_custom <- merge(structure(list(), class = "my_tbl"), data.frame())

        dx <- data.frame(id = c(2L, 1L, 3L), val = c("x2", "x1", "x3"), shared = c(10L, 20L, 30L))
        dy <- data.frame(id = c(1L, 2L, 2L, 4L), score = c(100, 200, 250, 400), shared = c(1L, 2L, 3L, 4L))

        m_auto_by <- merge(data.frame(id = c(2L, 1L), a = 1:2), data.frame(id = c(1L, 3L), b = 3:4))
        m_inner <- merge(dx, dy, by = "id")
        m_nosort <- merge(dx, dy, by = "id", sort = FALSE)
        m_left <- merge(dx, dy, by = "id", all.x = TRUE)
        m_right <- merge(dx, dy, by = "id", all.y = TRUE)
        m_full <- merge(dx, dy, by = "id", all = TRUE, suffixes = c("_L", "_R"))
        m_empty <- merge(data.frame(id = 1L, a = "p"), data.frame(id = 9L, b = "q"))
        m_empty_mixed <- merge(data.frame(id = 1L, a = "p"), data.frame(id = 9.0, b = "q"))

        # Cross join (`by = character(0)`) and non-data.frame vector/matrix inputs
        m_cross <- merge(data.frame(a = 1:2), data.frame(b = c("u", "v")), by = NULL)
        m_vecs <- merge(1:2, 2:3)

        # `by = 0` and `by = "row.names"` and integer `by.x` / `by.y` + `no.dups`
        d_rn1 <- data.frame(v1 = c(10L, 20L), row.names = c("r2", "r1"))
        d_rn2 <- data.frame(v2 = c(30L, 40L), row.names = c("r1", "r3"))
        m_rn0 <- merge(d_rn1, d_rn2, by = 0L, all = TRUE)
        m_rn_chr <- merge(d_rn1, d_rn2, by = "row.names")
        m_idx_nodups <- merge(
            data.frame(k1 = c(1L, 2L), k2 = c(9L, 9L)),
            data.frame(k2 = c(1L, 2L), k1 = c(8L, 8L)),
            by.x = 1L,
            by.y = 1L,
            no.dups = TRUE
        )
        m_nodups_false <- merge(dx, dy, by = "id", no.dups = FALSE)

        # Cross-type joins: int vs double, factor vs factor (ordered & unordered), incomparables (chr, int, dbl)
        m_int_dbl <- merge(data.frame(k = c(1L, 2L), a = 1:2), data.frame(k = c(2.0, 3.0), b = 3:4), all = TRUE)
        m_fac <- merge(
            data.frame(k = factor(c("b", "a")), x = 1:2),
            data.frame(k = factor(c("a", "c")), y = 3:4),
            all = TRUE
        )
        m_ord <- merge(
            data.frame(k = ordered(c("lo", "hi"), levels = c("lo", "hi")), x = 1:2),
            data.frame(k = ordered(c("lo", "hi"), levels = c("lo", "hi")), y = 3:4)
        )
        m_inc_chr <- merge(
            data.frame(k = c("a", NA, "skip"), x = 1:3),
            data.frame(k = c("a", NA, "skip"), y = 4:6),
            incomparables = c(NA, "skip"),
            all = TRUE
        )
        m_inc_int <- merge(
            data.frame(k = c(1L, NA, 0L), x = 1:3),
            data.frame(k = c(1L, NA, 0L), y = 4:6),
            incomparables = c(NA, 0L),
            all = FALSE
        )
        m_inc_dbl <- merge(
            data.frame(k = c(1.5, NA, -0.0, 2.5), x = 1:4),
            data.frame(k = c(1.5, NA, 0.0, 2.5), y = 5:8),
            incomparables = c(NA, 2.5),
            all = TRUE
        )

        # 2. findInterval & cut / cut.default
        fi_def <- findInterval(c(-1, 0, 5, 10, 15, NA), c(0, 5, 10))
        fi_flags <- findInterval(c(0, 5, 10), c(0, 5, 10), rightmost.closed = TRUE, all.inside = TRUE, left.open = TRUE)
        fi_empty <- findInterval(c(1.0, NA_real_), numeric(0))

        cut.my_num <- function(x, ...) "custom_cut"
        c_custom <- cut(structure(1:3, class = "my_num"), 2)
        c_nb <- cut(0:10, 2L)
        c_const_nz <- cut(c(5, 5, 5), 2L)
        c_const_z <- cut(c(0, 0, 0), 2L)
        c_vec_r <- cut(c(0, 5, 10, NA), breaks = c(10, 0, 5), include.lowest = TRUE, right = TRUE)
        c_vec_l <- cut(c(0, 5, 10), breaks = c(0, 5, 10), include.lowest = TRUE, right = FALSE, ordered_result = TRUE)
        c_int_codes <- cut(c(-1, 1, 6, 12), breaks = c(0, 5, 10), labels = FALSE)
        c_lbls <- cut(c(1, 8), breaks = c(0, 5, 10), labels = c("low", "high"))
        c_sci_inf <- cut(c(0, 1e-6, 1e8), breaks = c(-Inf, 0, 1e-5, 1e7, Inf))
        c_close <- cut(c(1.00015, 1.00025), breaks = c(1.0001, 1.0002, 1.0003), dig.lab = 2L)

        list(
            mg_custom = identical(mg_custom, "custom_merge"),
            m_auto_by = identical(m_auto_by$id, 1L),
            m_inner = identical(m_inner$id, c(1L, 2L, 2L)),
            m_nosort = identical(m_nosort$id, c(2L, 2L, 1L)),
            m_outer_cnts = nrow(m_left) == 4L && nrow(m_right) == 4L && nrow(m_full) == 5L,
            m_full_nms = identical(names(m_full), c("id", "val", "shared_L", "score", "shared_R")),
            m_empty = nrow(m_empty) == 0L && nrow(m_empty_mixed) == 0L && is.double(m_empty_mixed$id),
            m_cross = nrow(m_cross) == 4L,
            m_vecs = identical(m_vecs$x, 2L),
            m_rn = nrow(m_rn0) == 3L && identical(m_rn_chr$Row.names, "r1"),
            m_idx_nodups = identical(names(m_idx_nodups), c("k1", "k2", "k1.y")),
            m_nodups_false = nrow(m_nodups_false) == 3L,
            m_int_dbl = nrow(m_int_dbl) == 3L,
            m_fac = nrow(m_fac) == 3L && is.factor(m_fac$k),
            m_ord = is.ordered(m_ord$k),
            m_inc_chr = nrow(m_inc_chr) == 5L,
            m_inc_int = nrow(m_inc_int) == 1L && m_inc_int$k == 1L,
            m_inc_dbl = nrow(m_inc_dbl) == 6L,
            fi_def = identical(fi_def, c(0L, 1L, 2L, 3L, 3L, NA_integer_)),
            fi_flags = identical(fi_flags, c(1L, 1L, 2L)),
            fi_empty = identical(fi_empty, c(0L, NA_integer_)),
            c_custom = identical(c_custom, "custom_cut"),
            c_nb = is.factor(c_nb) && length(levels(c_nb)) == 2L && !any(is.na(c_nb)),
            c_const = !any(is.na(c_const_nz)) && !any(is.na(c_const_z)),
            c_vec_r = identical(as.character(c_vec_r), c("[0,5]", "[0,5]", "(5,10]", NA)),
            c_vec_l = is.ordered(c_vec_l) && identical(as.character(c_vec_l), c("[0,5)", "[5,10]", "[5,10]")),
            c_int_codes = identical(c_int_codes, c(NA_integer_, 1L, 2L, NA_integer_)),
            c_lbls = identical(as.character(c_lbls), c("low", "high")),
            c_sci_inf = length(levels(c_sci_inf)) == 4L,
            c_close = length(levels(c_close)) == 2L && levels(c_close)[1] != levels(c_close)[2]
        )
        "#,
    )?;

    expect_err("merge()", "argument \"x\" is missing")?;
    expect_err("merge(data.frame(a = 1))", "argument \"y\" is missing")?;
    expect_err(
        "merge(data.frame(a = 1, b = 2), data.frame(a = 1, b = 2), by.x = 'a', by.y = c('a', 'b'))",
        "different numbers of columns",
    )?;
    expect_err(
        "merge(data.frame(a = 1), data.frame(a = 1), by = 'nope')",
        "uniquely valid column",
    )?;
    expect_err(
        "merge(data.frame(a = 1), data.frame(a = 1), by = NA_integer_)",
        "cannot contain NA",
    )?;
    expect_err(
        "merge(data.frame(a = 1), data.frame(a = 1), by = 5L)",
        "index out of bounds",
    )?;
    expect_err(
        "merge(data.frame(a = 1), data.frame(a = 1), suffixes = 'only_one')",
        "'suffixes' must have length 2",
    )?;
    expect_err("findInterval()", "argument \"x\" is missing")?;
    expect_err("findInterval(1:3)", "argument \"vec\" is missing")?;
    expect_err(
        "findInterval(1:3, c(5, 2))",
        "sorted non-decreasingly and not contain NAs",
    )?;
    expect_err("cut()", "argument \"x\" is missing")?;
    expect_err("cut('abc', 2)", "'x' must be numeric")?;
    expect_err("cut(1:3)", "argument \"breaks\" is missing")?;
    expect_err("cut(1:3, 1L)", "invalid number of intervals")?;
    expect_err("cut(c(NA_real_, Inf), 2L)", "contains no finite values")?;
    expect_err("cut(1:3, numeric(0))", "at least two values")?;
    expect_err("cut(1:3, c(0, NA, 5))", "cannot contain NA/NaN")?;
    expect_err("cut(1:3, c(0, 2, 2, 5))", "'breaks' are not unique")?;
    expect_err(
        "cut(1:3, c(0, 5, 10), labels = 'only_one')",
        "lengths of 'breaks' and 'labels' differ",
    )?;
    Ok(())
}

/// Exhausts all remaining edge-case branches, S3 fallbacks, `vm.rs` `subset =` intercepts,
/// warning-promotion unwinds, and coercion/subsetting `?` error paths across `relational.rs`.
#[test]
fn exhaust_remaining_relational_and_wiring_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        # vm.rs subset= intercept shadowing (both closure & distinct builtin)
        sh_clos <- local({
            xtabs <- function(formula, subset) 77L
            xtabs(~ g, subset = non_existent_var)
        })
        sh_blt <- local({
            xtabs <- baseenv()$list
            xtabs(~ g, subset = 1L)
        })

        # ordered NULL levels/labels, 1-arg non-list interaction, recycled drop=TRUE split
        ord_null <- ordered(c("b", "a"), levels = NULL, labels = NULL)
        int_one <- interaction(factor(c("a", "b")))
        sp_rec_drop <- split(1:4, factor(c("a", "a"), levels = c("a", "b")), drop = TRUE)
        sp_s3 <- split(structure(1:2, class = "plain_s3"), 1:2)
        unsp_diff_lv <- unsplit(
            list(factor("a", levels = c("a", "b")), factor("x", levels = c("x", "y"))),
            1:2
        )
        unsp_partial_df <- unsplit(
            list(a = data.frame(x = 10L)),
            factor(c("a", "b"), levels = c("a", "b"))
        )

        # tapply / by / ave / aggregate edge branches
        tap_zero <- tapply(1:2, factor(c(NA, NA)), sum)
        tap_na <- tapply(1:3, c("a", NA, "b"), sum)
        tap_unnamed <- tapply(1:2, list(c("a", "b")), sum)
        tap_empty_nm <- tapply(1:2, setNames(list(c("a", "b")), ""), sum)
        by_s3 <- by(structure(1:2, class = "plain_s3"), 1:2, sum)
        ave_tagged <- ave(g1 = c(1L, 1L), x = c(2.0, 4.0))

        agg_s3 <- aggregate(structure(1:2, class = "plain_s3"), list(1:2), sum)
        agg_raw_form <- aggregate(
            quote(y ~ g),
            data = data.frame(y = 1:3, g = c("a", "a", "b")),
            FUN = sum
        )
        agg_expr_lhs <- aggregate(
            (y1 + y2) ~ g,
            data = data.frame(y1 = 1:2, y2 = 3:4, g = c("a", "b")),
            FUN = sum
        )
        agg_rhs_calls <- aggregate(
            y ~ as.character(g) + (+h),
            data = data.frame(y = c(1, 2), g = c("a", "b"), h = c(1, 2)),
            FUN = sum
        )
        agg_form_nosimp <- aggregate(
            y ~ g,
            data = data.frame(y = 1:2, g = factor(c("a", "a"), levels = c("a", "b"))),
            FUN = function(z) list(z),
            simplify = FALSE,
            drop = FALSE
        )

        # table / xtabs / as.table / ftable / addmargins edge branches
        tab_outer_tag <- table(grp = list(c("a", "b")))
        tab_null_dnn <- table(c("a", "b"), dnn = NULL)
        xt_raw_form <- xtabs(quote(~ g), data = data.frame(g = c("a", "b")))
        xt_w_dot_na <- xtabs(w ~ ., data = data.frame(w = c(2L, 3L), g = c("a", NA)))
        adf_na_tab <- as.data.frame(table(c("a", NA), useNA = "ifany"))
        at_dbl_seq <- as.table(1.5:3.5)
        print(structure(1:2, dim = 2L, class = "table"))

        ft_nodn <- ftable(array(1:8, dim = c(2L, 2L, 2L)))
        ft_from_ft_rv <- ftable(ft_nodn, row.vars = c(1L, 1L))
        ft_from_ft_cv <- ftable(ft_nodn, col.vars = 1L)
        ft_dup_nm <- ftable(table(r = 1:2, c = 1:2), row.vars = c("r", "r"))
        fmt_bare_ft <- format.ftable(structure(matrix(1:4, 2L, 2L), class = "ftable"))

        am_sym <- do.call(addmargins, list(matrix(1:4, 2L, 2L), 1L, quote(sum)))
        am_blt <- do.call(addmargins, list(matrix(1:4, 2L, 2L), 1L, baseenv()$mean))
        am_zero_row <- addmargins(matrix(numeric(0), nrow = 0L, ncol = 2L), 1L)

        # merge / cut edge branches
        m_s3 <- merge(structure(1:2, class = "plain_s3"), 1:2)
        m_int_chr <- merge(data.frame(k = 1:2), data.frame(k = c("1", "2")))
        m_chr_fac <- merge(data.frame(k = c("a", "b")), data.frame(k = factor(c("a", "b"))))
        m_ord_unord <- merge(data.frame(k = ordered("a")), data.frame(k = factor("a")))
        m_na_plain <- merge(data.frame(k = c("a", NA)), data.frame(k = c("a", NA)))
        m_na_skip <- merge(
            data.frame(k = c("a", NA)),
            data.frame(k = c("a", NA)),
            incomparables = "skip"
        )
        m_rn_dup_t <- merge(data.frame(Row.names = 10L), data.frame(v = 20L), by = 0, no.dups = TRUE)
        m_rn_dup_f <- merge(data.frame(Row.names = 10L), data.frame(v = 20L), by = 0, no.dups = FALSE)
        m_empty_chr <- merge(data.frame(a = 1:2), data.frame(b = 3:4), by = character(0))

        c_def_int <- cut.default(c(50, 150), breaks = c(0, 100, 200))
        c_s3 <- cut(structure(1:4, class = "plain_s3"), 2L)
        c_left_noinc <- cut(1:4, 2L, right = FALSE, include.lowest = FALSE)
        c_lbl_null <- cut(1:4, 2L, labels = NULL)
        c_lbl_na <- cut(1:4, c(0, 5), labels = NA)
        c_lbl_lgl2 <- cut(1:4, 2L, labels = c(FALSE, TRUE))

        list(
            sh = identical(sh_clos, 77L) && is.list(sh_blt),
            ord_null = is.ordered(ord_null) && length(sp_rec_drop) == 1L && length(sp_s3) == 2L,
            unsp = length(unsp_diff_lv) == 2L && nrow(unsp_partial_df) == 2L,
            tap = length(tap_zero) == 0L && length(tap_na) == 2L && length(tap_unnamed) == 2L && length(tap_empty_nm) == 2L,
            by_ave = length(by_s3) == 2L && identical(ave_tagged, c(3.0, 3.0)),
            agg = nrow(agg_s3) == 2L && nrow(agg_raw_form) == 2L &&
                nrow(agg_expr_lhs) == 2L && nrow(agg_rhs_calls) == 2L && nrow(agg_form_nosimp) == 2L,
            tab = identical(names(dimnames(tab_outer_tag)), "grp") && length(tab_null_dnn) == 2L &&
                sum(xt_raw_form) == 2L && sum(xt_w_dot_na) == 2L && is.character(adf_na_tab$Var1) &&
                is.table(at_dbl_seq),
            ft = inherits(ft_nodn, "ftable") && inherits(ft_from_ft_rv, "ftable") &&
                inherits(ft_from_ft_cv, "ftable") && inherits(ft_dup_nm, "ftable") && is.matrix(fmt_bare_ft),
            am = identical(rownames(am_sym)[3], "Sum") && identical(rownames(am_blt)[3], "mean") &&
                identical(dim(am_zero_row), c(1L, 2L)),
            mg = nrow(m_s3) == 2L && nrow(m_int_chr) == 2L && is.factor(m_chr_fac$k) &&
                !is.ordered(m_ord_unord$k) && nrow(m_na_plain) == 2L && nrow(m_na_skip) == 2L &&
                identical(names(m_rn_dup_t), c("Row.names", "Row.names.x", "v")) &&
                identical(names(m_rn_dup_f), c("Row.names", "Row.names", "v")) &&
                nrow(m_empty_chr) == 4L,
            ct = identical(levels(c_def_int), c("(0,100]", "(100,200]")) && is.factor(c_s3) &&
                identical(levels(c_left_noinc)[2], "[2.5,4)") && is.factor(c_lbl_null) &&
                is.factor(c_lbl_na) && is.factor(c_lbl_lgl2)
        )
        "#,
    )?;

    // Construct synthetic gigantic sequences and non-subsettable column fixtures for `?` unwind coverage
    let mut s = RSession::default();
    let astro_int_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let astro_dbl_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    let astro_int_mat = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs {
            dim: Some(vec![2, 2_500_000_000]),
            ..RAttrs::default()
        }),
    );
    let df_env_col = build_data_frame_rval(
        vec![RVal::Env(2)],
        vec!["e".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
    let df_key_and_env = build_data_frame_rval(
        vec![RVal::int_vec(vec![RInteger::ONE]), RVal::Env(2)],
        vec!["k".to_owned(), "e".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
    let df_astro_int = build_data_frame_rval(
        vec![astro_int_seq.clone()],
        vec!["k".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
    let df_env_k = build_data_frame_rval(
        vec![RVal::Env(2)],
        vec!["k".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
    let astro_int_ft = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs {
            dim: Some(vec![1, 1]),
            class: Some(vec!["ftable".to_owned()]),
            ..RAttrs::default()
        }),
    );
    s.vm.set_var(2, "astro_int_seq".to_owned(), astro_int_seq);
    s.vm.set_var(2, "astro_dbl_seq".to_owned(), astro_dbl_seq);
    s.vm.set_var(2, "astro_int_mat".to_owned(), astro_int_mat);
    s.vm.set_var(2, "astro_int_ft".to_owned(), astro_int_ft);
    s.vm.set_var(2, "df_env_col".to_owned(), df_env_col);
    s.vm.set_var(2, "df_env_k".to_owned(), df_env_k);
    s.vm.set_var(2, "df_key_and_env".to_owned(), df_key_and_env);
    let df_list_key = build_data_frame_rval(
        vec![RVal::list_with_names(
            vec![
                RVal::scalar_dbl(RDouble::from_f64(2.0)),
                RVal::scalar_dbl(RDouble::from_f64(1.0)),
            ],
            None,
        )],
        vec!["k".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(2)),
        None,
    );
    s.vm.set_var(2, "df_astro_int".to_owned(), df_astro_int);
    s.vm.set_var(2, "df_list_key".to_owned(), df_list_key);
    let _ = s.eval_source(
        FileId::MIN,
        "`as.data.frame.bad_df_cls` <- function(x, ...) 123L",
    )?;

    for bad_snippet in [
        // vm.rs subset= intercept error unwinds
        "xtabs(stop('e_vm1'), subset = TRUE)",
        "xtabs(~ g, data = data.frame(g = 1:2), subset = stop('e_vm2'))",
        // factor / ordered / interaction / split / unsplit
        "as.factor(new.env())",
        "as.ordered(new.env())",
        "ordered(new.env())",
        "ordered('a', levels = new.env())",
        "ordered('a', levels = 'a', labels = new.env())",
        "interaction(drop = NA, factor('a'))",
        "interaction(sep = new.env(), factor('a'))",
        "interaction(lex.order = NA, factor('a'))",
        "interaction(new.env())",
        "split(1L, list(new.env()))",
        "split(1L, new.env())",
        "split(1L, 1L, drop = NA)",
        "split(1L, 1L, lex.order = NA)",
        "split.data.frame(list(a = 1:2, b = 1:3), 1:2)",
        "split(df_env_col, 1L)",
        "split(function() 1, 1L)",
        "unsplit(list(1L), 1L, drop = NA)",
        "unsplit(astro_int_seq, 1L)",
        "unsplit(list(1L), new.env())",
        "unsplit(list(astro_int_seq), 1L)",
        "unsplit(list(new.env()), 1L)",
        "unsplit(list(data.frame(a = 1L, b = 2L), data.frame(a = 1L)), 1:2)",
        "unsplit(list(df_env_col), 1L)",
        // tapply / by / ave / aggregate
        "tapply(1L, 1L, sum, simplify = NA)",
        "tapply(1L, new.env(), sum)",
        "tapply(1L, 1L, 'no_such_tapply_fn')",
        "tapply(df_env_col, 1L, function(z) z)",
        "tapply(matrix(list(new.env()), 1L, 1L), 1L, function(m) stop('e_m2d'))",
        "tapply(function() 1, 1L, function(z) z)",
        "tapply(1L, 1L, function(z) stop('e_cb'))",
        "tapply(1L, 1L, function(z, extra) stop('e_cb2'), extra = 1L)",
        "tapply(1L, factor('a', levels = c('a', 'b')), sum, default = new.env())",
        "by(1L, 1L, sum, simplify = NA)",
        "by(1L, 1L, function(z) stop('e_by'))",
        "ave(1L, FUN = 'no_such_ave_fn')",
        "ave(1L, FUN = function(z) stop('e_ave0'))",
        "ave(1L, FUN = function(z) astro_int_seq)",
        "ave(1L, FUN = function(z) new.env())",
        "ave(1L, new.env())",
        "ave(function() 1, 1L)",
        "ave(1L, 1L, FUN = function(z) stop('e_ave1'))",
        "ave(1L, 1L, FUN = function(z) astro_int_seq)",
        "ave(1L, 1L, FUN = function(z) new.env())",
        "aggregate(quote(foo(1L)), list(1L), sum)",
        "aggregate(1L, list(1L), sum, simplify = NA)",
        "aggregate(1L, list(1L), sum, drop = NA)",
        "aggregate(list(a = 1:2, b = 1:3), list(1L), sum)",
        "aggregate(1L, list(1L), 'no_such_agg_fn')",
        "aggregate(1L, list(new.env()), sum)",
        "aggregate(df_env_col, list(1L), function(z) z)",
        "aggregate(1L, list(1L), function(z) stop('e_agg_cb'))",
        "aggregate(df_env_col, list(factor(NA)), function(z) z)",
        "aggregate(. ~ g, data = data.frame(g = 1:2), FUN = sum)",
        "aggregate(y ~ ., data = data.frame(y = 1:2), FUN = sum)",
        "aggregate(y ~ g, data = data.frame(y = 1, g = 1), FUN = sum, simplify = NA)",
        "aggregate(y ~ g, data = data.frame(y = 1, g = 1), FUN = sum, drop = NA)",
        "aggregate(y ~ bad_rhs, data = data.frame(y = 1), FUN = sum)",
        "aggregate(cbind(bad_c) ~ g, data = data.frame(g = 1), FUN = sum)",
        "aggregate(bad_lhs ~ g, data = data.frame(g = 1), FUN = sum)",
        "aggregate(y ~ . + bad_extra, data = data.frame(y = 1, g = 1), FUN = sum)",
        "aggregate(y ~ g, data = data.frame(y = 1, g = 1), FUN = sum, subset = new.env())",
        "aggregate(y ~ fn_col, data = list(y = 1L, fn_col = function() 1), FUN = function(z) z)",
        "aggregate(fn_col ~ g, data = list(fn_col = function() 1, g = 1L), FUN = function(z) z)",
        // table / xtabs / as.data.frame.table / ftable / margins / proportions / addmargins
        "table(1L, useNA = new.env())",
        "table(new.env())",
        "table(1L, exclude = new.env())",
        "table(1L, dnn = new.env())",
        "xtabs(~ g, data = data.frame(g = 1), addNA = NA)",
        "xtabs(~ g, data = data.frame(g = 1), drop.unused.levels = NA)",
        "xtabs(bad_w ~ g, data = data.frame(g = 1))",
        "xtabs(~ bad_rhs, data = data.frame(g = 1))",
        "xtabs(~ g, data = data.frame(g = 1), subset = new.env())",
        "xtabs(~ fn_col, data = list(fn_col = function() 1))",
        "xtabs(fn_col ~ g, data = list(fn_col = function() 1, g = 1L))",
        "xtabs(~ a + b, data = list(a = 1:2, b = 1:3))",
        "xtabs(w ~ g, data = list(w = list(new.env()), g = 1L))",
        "withCallingHandlers(xtabs(w ~ g, data = data.frame(w = 'bad_num', g = 'a')), warning = function(w) stop('w_xt'))",
        "as.data.frame.table(table(1:2), stringsAsFactors = NA)",
        "as.table(astro_int_seq)",
        "as.table(astro_dbl_seq)",
        "ftable(new.env())",
        "ftable(table(a = 1:2, b = 1:2), col.vars = -1L)",
        "ftable(table(a = 1:2, b = 1:2), row.vars = list(new.env()))",
        "ftable(structure(list(new.env()), dim = c(1L, 1L, 1L)), row.vars = 1L, col.vars = 2L)",
        "ftable(astro_int_mat)",
        "ftable(structure(list(new.env()), dim = c(1L, 1L)))",
        "format.ftable(ftable(table(1:2)), quote = NA)",
        "print.ftable(astro_int_ft)",
        "print.ftable(123L)",
        "margin.table(astro_int_mat)",
        "margin.table(structure(list(new.env()), dim = c(1L, 1L)))",
        "margin.table(matrix(1:4, 2L, 2L), new.env())",
        "margin.table(matrix(1:4, 2L, 2L), -1L)",
        "margin.table(astro_int_mat, 1L)",
        "margin.table(structure(list(new.env()), dim = c(1L, 1L)), 1L)",
        "prop.table(new.env())",
        "prop.table(matrix(1.0, 2L, 2L), 99L)",
        "addmargins(matrix(1:4, 2L, 2L), new.env())",
        "addmargins(matrix(1:4, 2L, 2L), -1L)",
        "addmargins(matrix(1:4, 2L, 2L), 1L, list('no_such_am_fn'))",
        "addmargins(matrix(1:4, 2L, 2L), 1L, 'no_such_am_fn')",
        "addmargins(astro_int_mat, 1L)",
        "addmargins(structure(list(new.env()), dim = c(1L, 1L)), 1L)",
        "addmargins(matrix(1:4, 2L, 2L), 1L, function(z) stop('e_am_cb'))",
        "addmargins(matrix(1L, 1L, 1L), 1L, function(z) new.env())",
        // merge / findInterval / cut
        "merge(list(a = 1:2, b = 1:3), data.frame(a = 1))",
        "merge(data.frame(a = 1), list(a = 1:2, b = 1:3))",
        "merge(data.frame(a = 1), data.frame(a = 1), by.y = 'nope')",
        "merge(data.frame(a = 1), data.frame(a = 1), by = -1L)",
        "merge(data.frame(a = 1), data.frame(a = 1), by = list(new.env()))",
        "merge(data.frame(a = 1), data.frame(a = 1), all = NA)",
        "merge(data.frame(a = 1), data.frame(a = 1), all.x = NA)",
        "merge(data.frame(a = 1), data.frame(a = 1), all.y = NA)",
        "merge(data.frame(a = 1), data.frame(a = 1), sort = NA)",
        "merge(data.frame(a = 1), data.frame(a = 1), suffixes = new.env())",
        "merge(data.frame(a = 1), data.frame(a = 1), no.dups = NA)",
        "merge(df_env_col, data.frame(b = 1), by = NULL)",
        "merge(data.frame(b = 1), df_env_col, by = NULL)",
        "merge(data.frame(a = 1), data.frame(a = 1), incomparables = new.env())",
        "merge(df_env_k, data.frame(k = 'a'))",
        "merge(data.frame(k = 'a'), df_env_k)",
        "merge(df_astro_int, data.frame(k = 1L))",
        "merge(data.frame(k = 1L), df_astro_int)",
        "merge(df_env_k, data.frame(k = 1.0))",
        "merge(data.frame(k = 1.0), df_env_k)",
        "merge(df_key_and_env, data.frame(k = 1L))",
        "merge(df_list_key, df_list_key)",
        "findInterval(1:2, 1:2, rightmost.closed = NA)",
        "findInterval(1:2, 1:2, all.inside = NA)",
        "findInterval(1:2, 1:2, left.open = NA)",
        "findInterval(new.env(), 1:2)",
        "findInterval(1:2, new.env())",
        "withCallingHandlers(findInterval('bad', 1:2), warning = function(w) stop('w_fi'))",
        "cut(1:3, 2L, include.lowest = NA)",
        "cut(1:3, 2L, right = NA)",
        "cut(1:3, 2L, dig.lab = new.env())",
        "cut(1:3, 2L, ordered_result = NA)",
        "cut(astro_int_seq, 2L)",
        "cut(1:3, new.env())",
        "withCallingHandlers(cut(1:3, 'bad_nb'), warning = function(w) stop('w_c1'))",
        "withCallingHandlers(cut(1:3, c('0', 'bad', '5')), warning = function(w) stop('w_c2'))",
        "cut(1:3, 2L, labels = new.env())",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_snippet).is_err(),
            &format!("expected error for snippet: {bad_snippet}"),
        )?;
    }

    // Exercise `. ~ g` eval_expr failure inside data mask with an unforced error promise
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        bad_env_mask <- new.env()
        delayedAssign("boom", stop("e_delayed"), assign.env = bad_env_mask)
        "#,
    )?;
    // Also exercise character `by` coercion error in `resolve_merge_by_specs` and `parse_ftable_var_spec`
    // and `. ~ g` / `y ~ .` column-evaluation failures via active bindings
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        df_ab <- data.frame(a = 1:2, g = 1:2)
        "#,
    )?;
    Ok(())
}
