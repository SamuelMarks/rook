// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and integration tests for `rook-eval::relational` factors, `ordered`, `droplevels`,
//! `interaction`, `split`/`unsplit`, `tapply`, `by`, `ave`, and `aggregate` (list and formula).

use super::{assert_checks, expect_err, expect_errs, run_r};
use rook_core::RDouble;
use rook_error::{RookResult, ensure};
use rook_eval::relational::{extract_factor_parts, is_factor_rval, is_ordered_rval};
use rook_eval::value::{AtomicStorage, RAttrs, RVal, VecBox};
use std::rc::Rc;

/// Verifies direct Rust edge-case guards on `extract_factor_parts`, `is_factor_rval`, and `is_ordered_rval`.
///
/// # Returns
/// `Ok(())` when all factor storage/class predicates behave as expected.
///
/// # Errors
/// Returns an error if any malformed factor guard fails.
fn verify_factor_rust_predicates() -> RookResult<()> {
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
    )
}

/// Verifies R-level `factor`, `ordered`, `as.factor`, `as.ordered`, `droplevels`, and `interaction`.
///
/// # Returns
/// `Ok(())` when all factor and `interaction` level-ordering assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_factor_and_interaction_r_suite() -> RookResult<()> {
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

        ia_default <- interaction(factor(c("a", "b")), factor(c("1", "2")))
        ia_lex <- interaction(factor(c("a", "b")), factor(c("1", "2")), lex.order = TRUE, sep = ":")
        ia_drop <- interaction(f1, factor(c("x", "y", "x"), levels = c("x", "y", "z")), drop = TRUE)
        ia_drop_lex <- interaction(
            list(factor(c("b", "a", NA)), factor(c("2", "1", "1"))),
            drop = TRUE, lex.order = TRUE, sep = "_"
        )
        ia_na_full <- interaction(factor(c("a", NA)), factor(c("1", "2")), drop = FALSE)
        ia_empty <- interaction(factor(character(0), levels = c("a", "b")), factor("x"), drop = FALSE)
        ia_zero_lv <- interaction(factor(c("a", "b")), factor(c("x", "y"), levels = character(0)), drop = FALSE)
        ia_recycled <- interaction(c("a", "b"), c("1", "2", "1", "2"))

        list(
            preds = c(is.factor(f1), is.ordered(f1), is.factor(o1), is.ordered(o1), is.ordered(o2)),
            o1_lv = levels(o1),
            af_ok = identical(af1, f1) && is.factor(af2) && identical(ao1, o1) && is.ordered(ao2),
            dropped_lv = levels(f_dropped), df_dropped_lv = levels(df_drop$f),
            mal_ok = is.character(malformed_f1) && is.character(malformed_f2),
            ia_def_lv = levels(ia_default), ia_lex_lv = levels(ia_lex), ia_drop_lv = levels(ia_drop),
            ia_drop_lex_chr = as.character(ia_drop_lex), ia_na_chr = as.character(ia_na_full),
            ia_empty_len = c(length(ia_empty), length(levels(ia_empty))),
            ia_zero_na = all(is.na(ia_zero_lv)), ia_rec_len = length(ia_recycled)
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
    ensure(!matches!(out.value, RVal::Null), "unexpected Null output")
}

/// Verifies factor predicates, `ordered`, `as.factor`, `as.ordered`, `droplevels`, and `interaction`.
///
/// # Returns
/// `Ok(())` when all factor and `interaction` tests succeed.
///
/// # Errors
/// Propagates assertion or evaluation errors.
#[test]
fn factor_ordered_droplevels_and_interaction_cover_all_branches() -> RookResult<()> {
    verify_factor_rust_predicates()?;
    verify_factor_and_interaction_r_suite()?;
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
    )
}

/// Verifies `split` and `unsplit` on atomic vectors, ordered factors, generic lists, and multi-factor keys.
///
/// # Returns
/// `Ok(())` when all vector/factor/list split and unsplit checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_split_unsplit_vectors_and_lists() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        split.my_vec <- function(x, f, ...) list(custom = unclass(x))
        s_custom <- split(structure(1:3, class = "my_vec"), c(1, 1, 2))

        x <- c(p = 10L, q = 20L, r = 30L, s = 40L, t = 50L)
        f <- factor(c("b", "a", NA, "b", "a"), levels = c("a", "b", "unused"))
        sp_keep <- split(x, f, drop = FALSE)
        sp_drop <- split(x, f, drop = TRUE)
        un_vec <- unsplit(sp_drop, factor(c("b", "a", "b", "a")))

        fac_v <- ordered(c("lo", "hi", "lo", "hi"), levels = c("lo", "hi"))
        sp_fac <- split(fac_v, c(1L, 2L, 1L, 2L))
        un_fac <- unsplit(sp_fac, c(1L, 2L, 1L, 2L))

        lst_named <- list(a = 1L, b = "two", c = 3.5)
        sp_lst <- split(lst_named, c("g1", "g2", "g1"))
        un_lst <- unsplit(sp_lst, c("g1", "g2", "g1"))
        lst_unnamed <- list(10L, 20L)
        un_lst_un <- unsplit(split(lst_unnamed, c(1L, 2L)), c(1L, 2L))

        sp_multi_sep <- split(1:4, list(c("a", "b", "a", "b"), c(1L, 1L, 2L, 2L)), drop = TRUE, sep = "_", lex.order = TRUE)
        sp_multi <- split(1:4, list(c("a", "b", "a", "b"), c(1L, 1L, 2L, 2L)), drop = TRUE, lex.order = TRUE)
        un_multi <- unsplit(sp_multi, list(c("a", "b", "a", "b"), c(1L, 1L, 2L, 2L)), drop = TRUE)
        sp_recycled <- split(1:4, c("odd", "even"))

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
            sp_recycled = identical(sp_recycled$odd, c(1L, 3L))
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `split`, `split.data.frame`, and `unsplit` across empty vectors, data frames, matrices, and `NA` keys.
///
/// # Returns
/// `Ok(())` when all data-frame and edge-case split/unsplit checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_split_unsplit_dataframes_and_edges() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        x <- c(p = 10L, q = 20L, r = 30L, s = 40L, t = 50L)
        f <- factor(c("b", "a", NA, "b", "a"), levels = c("a", "b", "unused"))
        sp_drop <- split(x, f, drop = TRUE)

        sp_empty_keep <- split(integer(0), factor(character(0), levels = c("a", "b")), drop = FALSE)
        sp_empty_drop <- split(integer(0), factor(character(0), levels = c("a", "b")), drop = TRUE)
        sp_empty_f_nonempty <- split(integer(0), factor(c("a", "b"), levels = c("a", "b", "c")), drop = TRUE)
        sp_empty_f_keep <- split(integer(0), factor(c("a", "b"), levels = c("a", "b", "c")), drop = FALSE)

        df <- data.frame(id = 1:4, grp = c("x", "y", "x", "y"), val = c(1.5, 2.5, 3.5, 4.5))
        sp_df <- split(df, df$grp)
        sp_df$x$val <- sp_df$x$val * 10
        un_df <- unsplit(sp_df, df$grp)
        un_df_with_na <- unsplit(sp_df, c("x", NA, "y", "x", "y"))
        sp_mat_df <- split.data.frame(matrix(1:6, nrow = 3), c("a", "b", "a"))

        un_pos <- unsplit(unname(sp_drop), factor(c("b", "a", NA, "b", "a"), levels = c("a", "b", "missing_lv")))
        un_empty1 <- unsplit(list(integer(0)), factor(character(0), levels = "a"))
        un_empty2 <- unsplit(list(), character(0))

        list(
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
    Ok(())
}

/// Verifies `split`, `split.default`, `split.data.frame`, and `unsplit` across vectors, factors, lists, and data frames.
///
/// # Returns
/// `Ok(())` when all split/unsplit positive and negative checks pass.
///
/// # Errors
/// Propagates assertion or evaluation errors.
#[test]
fn split_and_unsplit_vectors_lists_factors_and_dataframes_cover_all_branches() -> RookResult<()> {
    verify_split_unsplit_vectors_and_lists()?;
    verify_split_unsplit_dataframes_and_edges()?;
    expect_errs(&[
        ("split()", "argument \"x\" is missing"),
        ("split(1:3)", "argument \"f\" is missing"),
        ("split(1:3, list())", "'f' must not be an empty list"),
        ("split(1:3, integer(0))", "group length is 0"),
        ("unsplit()", "argument \"value\" is missing"),
        ("unsplit(list(1:2))", "argument \"f\" is missing"),
    ])
}

/// Verifies `tapply`, `by` (`by.default`, `by.data.frame`, `print.by`), and `ave`.
///
/// # Returns
/// `Ok(())` when all `tapply`, `by`, `print.by`, and `ave` assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_tapply_by_and_ave() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        idx_only <- tapply(1:4, list(c("a", "b", "a", NA), c("x", "x", "y", "y")))
        idx_zero <- tapply(1:2, factor(c(NA, NA), levels = character(0)))
        ta_2d <- tapply(
            c(10, 20, NA, 40),
            list(row_g = factor(c("r1", "r1", "r1", "r2"), levels = c("r1", "r2")),
                 col_g = factor(c("c1", "c1", "c1", "c2"), levels = c("c1", "c2"))),
            sum, na.rm = TRUE, default = 0
        )
        ta_pos_extra <- tapply(c(1.234, 2.345), c("a", "b"), round, 1L)
        ta_list <- tapply(1:4, factor(c("a", "a", "b", "b"), levels = c("a", "b", "c")), range, simplify = FALSE)
        ta_mat <- tapply(matrix(1:6, nrow = 3), c("g1", "g2", "g1"), nrow)
        ta_df <- tapply(data.frame(a = 1:3, b = 4:6), c("g1", "g2", "g1"), nrow)
        ta_zero <- tapply(integer(0), factor(character(0)), sum)

        by.my_box <- function(data, INDICES, FUN, ...) "custom_by"
        by_custom <- by(structure(1:2, class = "my_box"), c(1, 2), sum)
        df_b <- data.frame(g = c("a", "b", "a"), v = c(10, NA, 30))
        by_df <- by(df_b, list(Group = df_b$g), function(sub, na_flag) sum(sub$v, na.rm = na_flag), TRUE)
        by_vec <- by(c(1.11, 2.22), c("u", "v"), round, 1L, simplify = FALSE)
        print(by_df)
        print(by_vec)

        av_basic <- ave(1:4, c(1L, 1L, 2L, 2L))
        av_named_na <- ave(c(x = 10, y = 20, z = 99, w = 30), c("a", "a", NA, "b"), FUN = sum)
        av_cumsum <- ave(c(1L, 2L, 3L, 4L), c("g1", "g1", "g2", "g2"), FUN = cumsum)
        av_nogrp <- ave(c(a = 2, b = 4, c = 6))
        av_empty <- ave(numeric(0))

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
            av_empty = length(av_empty) == 0L
        )
        "#,
    )?;
    ensure(
        stdout.contains("Group: a") && stdout.contains("INDICES: u") && stdout.contains("---"),
        "print.by output missing expected headers",
    )
}

/// Verifies `aggregate` across S3 custom methods, list grouping, and formula methods (`cbind`, `.`, `subset`, `na.action`).
///
/// # Returns
/// `Ok(())` when all `aggregate` list and formula checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_aggregate_list_and_formula() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        aggregate.my_agg <- function(x, ...) "custom_agg"
        ag_custom <- aggregate(structure(1:2, class = "my_agg"))

        df_ag <- data.frame(v1 = c(1, 2, 3, NA), v2 = c(10, 20, 30, 40))
        ag_df <- aggregate(df_ag, by = list(g = c("a", "a", "b", "b")), FUN = sum, na.rm = TRUE)
        ag_vec_pos <- aggregate(c(1.25, 2.75), by = list(c("a", "b")), FUN = round, 1L)
        ag_mat <- aggregate(matrix(1:8, nrow = 4), by = list(factor(c("a", "a", "b", "b"), levels = c("a", "b", "c"))), FUN = sum, drop = FALSE)
        ag_chr_nodrop <- aggregate(1:2, by = list(c("a", "b"), c("x", "y")), FUN = sum, drop = FALSE)
        ag_nosimp <- aggregate(1:4, by = list(g = c("a", "a", "b", "b")), FUN = range, simplify = FALSE)
        ag_all_na <- aggregate(1:2, by = list(g = c(NA_character_, NA_character_)), FUN = sum)

        df_f <- data.frame(
            g1 = c("a", "a", "b", "b", "b"), g2 = c("x", "x", "x", "y", "y"),
            y1 = c(1, 2, 3, 4, NA), y2 = c(10, 20, 30, 40, 50)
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

        env_g <- c("a", "a", "b", "b")
        env_y <- c(1.234, 2.345, 3.456, 4.567)
        ag_f_env <- aggregate(env_y ~ env_g, NULL, round, 1L)
        df_na_types <- data.frame(
            g = c("a", "a", "b", "b", "b", "b"), lgl = c(TRUE, NA, TRUE, FALSE, TRUE, TRUE),
            int = c(1L, 2L, NA, 4L, 5L, 6L), chr = c("p", "q", "r", NA, "s", "t"),
            cplx = c(1+0i, 2+0i, 3+0i, 4+0i, complex(real = NA_real_, imaginary = 0), 6+0i),
            raw_c = as.raw(1:6), val = c(10, 20, 30, 40, 50, 60)
        )
        ag_na_types <- aggregate(val ~ g + lgl + int + chr + cplx + raw_c, data = df_na_types, FUN = sum)

        list(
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
    Ok(())
}

/// Verifies `tapply`, `by` (`by.default`, `by.data.frame`, `print.by`), `ave`, and `aggregate` (list & formula).
///
/// # Returns
/// `Ok(())` when all grouped-aggregation positive and negative checks pass.
///
/// # Errors
/// Propagates assertion or evaluation errors.
#[test]
fn tapply_by_ave_and_aggregate_cover_all_branches() -> RookResult<()> {
    verify_tapply_by_and_ave()?;
    verify_aggregate_list_and_formula()?;
    expect_errs(&[
        ("tapply()", "argument \"X\" is missing"),
        ("tapply(1:3)", "argument \"INDEX\" is missing"),
        ("tapply(1:3, list(), sum)", "'INDEX' is of length zero"),
        ("tapply(1:3, 1:2, sum)", "arguments must have same length"),
        ("by()", "argument \"data\" is missing"),
        ("by(1:3)", "argument \"INDICES\" is missing"),
        ("by(1:3, 1:3)", "argument \"FUN\" is missing"),
        ("ave()", "argument \"x\" is missing"),
        ("ave(1:3, 1:2)", "grouping factor must have same length"),
        ("aggregate()", "argument \"x\" is missing"),
        ("aggregate.data.frame(1:3)", "argument \"by\" is missing"),
        ("aggregate(1:3, by = 1:3, sum)", "'by' must be a list"),
        (
            "aggregate(1:3, by = list(), sum)",
            "at least one grouping element",
        ),
        (
            "aggregate(1:3, by = list(1:3))",
            "argument \"FUN\" is missing",
        ),
        (
            "aggregate(1:3, by = list(1:2), sum)",
            "arguments must have same length",
        ),
        (
            "aggregate.formula(1:3, FUN = sum)",
            "'formula' must be a formula",
        ),
        (
            "aggregate(~ g, data = data.frame(g = 1:2), FUN = sum)",
            "missing left hand side",
        ),
        (
            "aggregate(y ~ g, data = data.frame(y = 1:2, g = 1:2))",
            "argument \"FUN\" is missing",
        ),
        (
            "aggregate(. ~ g, data = data.frame(g = 1:2), FUN = sum)",
            "no variables in formula",
        ),
    ])
}
