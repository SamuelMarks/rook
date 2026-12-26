// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and integration tests for `rook-eval::relational` contingency tables (`table`, `xtabs`,
//! `ftable`, `marginSums`, `proportions`, `addmargins`), hash-join `merge`, `cut`, `findInterval`,
//! and exhaustive relational/wiring error unwinds.

use super::{assert_checks, expect_errs, expect_session_any_errs, make_astro_int_seq, run_r};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use rook_eval::relational::format_ftable_rval;
use rook_eval::value::{CompactSeqMode, RAttrs, RVal};
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Verifies `table`, `.dnn` preservation, `as.table`, `print.table`, `as.data.frame.table`, and `xtabs`.
///
/// # Returns
/// `Ok(())` when all `table` and `xtabs` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_table_and_xtabs_suite() -> RookResult<()> {
    let (out, stdout) = run_r(
        r#"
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

        m_dn <- matrix(1:4, nrow = 2)
        dimnames(m_dn) <- list(Rows = c("r1", "r2"), Cols = c("c1", "c2"))
        dnn_check1 <- names(dimnames(m_dn))
        attrs_keys <- names(attributes(t_no))
        dimnames(m_dn) <- list(c("r1", "r2"), c("c1", "c2"))
        dnn_check2 <- names(dimnames(m_dn))
        dimnames(m_dn) <- NULL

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

        identical(names(dimnames(t_no)), c("Row", "Col")) &&
            identical(names(dimnames(t_ifany)), c("R", "C")) &&
            !(".dnn" %in% attrs_keys) &&
            identical(dnn_check1, c("Rows", "Cols")) && is.null(dnn_check2) &&
            sum(t_exc_null) == 4L && sum(t_exc_val) == 2L && sum(t_exc_keep_na) == 2L &&
            sum(t_df) == 2L && length(t_zero_lv) == 0L &&
            is.table(t_no) && is.table(at_28) && is.table(at_dbl_seq) && is.table(at_named) && is.table(at_mat) &&
            dimnames(at_28)[[1]][27] == "AA" && dimnames(at_28)[[1]][28] == "AB" &&
            nrow(df_t1) == 4L && identical(names(df_t1), c("Row", "Col", "Freq")) &&
            identical(names(df_t2), c("R", "C", "Count")) && is.character(df_t2$R) &&
            identical(names(df_t_nodn), c("Var1", "Var2", "Freq")) &&
            identical(dim(xt_1), c(2L, 2L)) && sum(xt_dot) == 2L && sum(xt_int) == 10L &&
            sum(xt_dbl) == 4.0 && sum(xt_sub) == 2L && sum(xt_env) == 3L && sum(xt_sub_nodata) == 2L &&
            length(xt_zero_lv) == 0L && length(xt_zero_dbl) == 0L
        "#,
    )?;
    ensure(
        out.value == RVal::scalar_bool(true) && stdout.contains("<NA>"),
        "table / xtabs suite failed",
    )
}

/// Verifies `ftable`, `format.ftable`, `print.ftable`, `marginSums`, `proportions`, and `addmargins`.
///
/// # Returns
/// `Ok(())` when all flat-table, margin, and proportion assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_ftable_margins_and_proportions() -> RookResult<()> {
    let (out, stdout) = run_r(
        r#"
        tab3 <- table(
            A = c("a1", "a1", "a2", "a2"),
            B = c("b1", "b2", "b1", "b2"),
            C = c("c1", "c1", "c2", "c2")
        )
        xt_dbl <- xtabs(
            w_dbl ~ a + b,
            data = data.frame(a = c("a1", "a1", "a2"), b = c("b1", "b2", "b1"), w_dbl = c(1.5, 2.5, NA_real_))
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

        identical(ft_def, ft_idem) &&
            identical(dim(ft_rv_chr), c(2L, 4L)) && identical(dim(ft_cv_int), c(2L, 4L)) &&
            identical(dim(ft_collapse), c(2L, 2L)) && inherits(ft_from_vecs, "ftable") &&
            inherits(ft_1d, "ftable") && inherits(ft_dbl, "ftable") &&
            is.matrix(fmt_q) && is.matrix(fmt_nq) &&
            ms_all == 3L && ms_empty_m == 3L &&
            identical(as.integer(ms_r), c(2L, 1L)) && identical(as.integer(ms_c), c(2L, 1L)) &&
            ms_ovf == 4000000000.0 && is.na(ms_int_na) && is.na(ms_int_na_ax[2]) &&
            ms_dbl_all == 12.0 && identical(as.numeric(ms_dbl_ax), c(4.0, 8.0)) &&
            is.na(ms_dbl_na_all) && is.na(ms_dbl_na_ax[2]) &&
            sum(pr_all) == 1.0 && all(rowSums(pr_ax1) == c(1.0, 1.0)) &&
            all(is.na(pr_na_all)) && is.na(pr_na_ax[2, 1]) &&
            identical(dim(am_def), c(3L, 3L)) && am_def[3, 3] == 3 &&
            identical(rownames(am_mean_str)[3], "mean") && identical(colnames(am_sum_str)[3], "Sum") &&
            identical(rownames(am_list)[3], "Total") && identical(colnames(am_list)[3], "FUN") &&
            identical(dim(am_zero), c(1L, 1L))
        "#,
    )?;
    ensure(
        out.value == RVal::scalar_bool(true) && stdout.contains('A') && stdout.contains("Only"),
        "ftable / margins / proportions suite failed",
    )
}

/// Verifies `table`, `xtabs`, `ftable`, `as.data.frame.table`, `marginSums`, `proportions`, and `addmargins`.
///
/// # Returns
/// `Ok(())` when all contingency-table positive and negative checks pass.
///
/// # Errors
/// Propagates assertion or evaluation errors.
#[test]
fn contingency_tables_xtabs_ftable_margins_and_proportions_cover_all_branches() -> RookResult<()> {
    ensure(
        format_ftable_rval(&RVal::Null, true).is_err(),
        "format_ftable_rval must reject non-ftable",
    )?;
    verify_table_and_xtabs_suite()?;
    verify_ftable_margins_and_proportions()?;
    expect_errs(&[
        ("table()", "nothing to tabulate"),
        ("table(1:2, 1:3)", "all arguments must have the same length"),
        ("table(1:2, useNA = 'bogus')", "invalid 'useNA' value"),
        ("table(1:2, useNA = '')", "invalid 'useNA' value"),
        ("as.table(list(1))", "cannot coerce to a table"),
        ("as.data.frame.table(1:3)", "is not an array/table"),
        ("xtabs()", "argument \"formula\" is missing"),
        ("xtabs(1:3)", "'formula' must be a formula"),
        ("xtabs(quote(a + b))", "'formula' must be a '~' formula"),
        (
            "xtabs(~ ., data = data.frame())",
            "no classifying variables",
        ),
        ("ftable(1:3, row.vars = 'nope')", "unknown variable name"),
        ("ftable(1:3, row.vars = NA_integer_)", "NA in 'row.vars'"),
        ("ftable(1:3, row.vars = 9L)", "incorrect specification"),
        (
            "ftable(table(a = 1:2, b = 1:2), row.vars = 1L, col.vars = 1L)",
            "cannot overlap",
        ),
        ("format.ftable(1:3)", "must be an \"ftable\" object"),
        ("marginSums(1:3)", "'x' is not an array"),
        ("marginSums(matrix(1:4, 2), NA_integer_)", "NA in 'margin'"),
        ("marginSums(matrix(1:4, 2), 3L)", "invalid 'margin'"),
        ("proportions(1:3, 1L)", "'x' is not an array"),
        ("addmargins()", "argument \"A\" is missing"),
        ("addmargins(1:3)", "'A' must be an array or table"),
        ("addmargins(matrix(1:4, 2), NA_integer_)", "NA in 'margin'"),
        ("addmargins(matrix(1:4, 2), 5L)", "invalid 'margin'"),
    ])
}

/// Verifies hash-join `merge` across inner/left/right/outer/cross joins, row-name keys, cross-type keys, and `incomparables`.
///
/// # Returns
/// `Ok(())` when all `merge` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_merge_hash_joins() -> RookResult<()> {
    let _ = assert_checks(
        r#"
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
        m_cross <- merge(data.frame(a = 1:2), data.frame(b = c("u", "v")), by = NULL)
        m_vecs <- merge(1:2, 2:3)

        d_rn1 <- data.frame(v1 = c(10L, 20L), row.names = c("r2", "r1"))
        d_rn2 <- data.frame(v2 = c(30L, 40L), row.names = c("r1", "r3"))
        m_rn0 <- merge(d_rn1, d_rn2, by = 0L, all = TRUE)
        m_rn_chr <- merge(d_rn1, d_rn2, by = "row.names")
        m_idx_nodups <- merge(
            data.frame(k1 = c(1L, 2L), k2 = c(9L, 9L)),
            data.frame(k2 = c(1L, 2L), k1 = c(8L, 8L)),
            by.x = 1L, by.y = 1L, no.dups = TRUE
        )
        m_nodups_false <- merge(dx, dy, by = "id", no.dups = FALSE)

        m_int_dbl <- merge(data.frame(k = c(1L, 2L), a = 1:2), data.frame(k = c(2.0, 3.0), b = 3:4), all = TRUE)
        m_fac <- merge(data.frame(k = factor(c("b", "a")), x = 1:2), data.frame(k = factor(c("a", "c")), y = 3:4), all = TRUE)
        m_ord <- merge(
            data.frame(k = ordered(c("lo", "hi"), levels = c("lo", "hi")), x = 1:2),
            data.frame(k = ordered(c("lo", "hi"), levels = c("lo", "hi")), y = 3:4)
        )
        m_inc_chr <- merge(data.frame(k = c("a", NA, "skip"), x = 1:3), data.frame(k = c("a", NA, "skip"), y = 4:6), incomparables = c(NA, "skip"), all = TRUE)
        m_inc_int <- merge(data.frame(k = c(1L, NA, 0L), x = 1:3), data.frame(k = c(1L, NA, 0L), y = 4:6), incomparables = c(NA, 0L), all = FALSE)
        m_inc_dbl <- merge(data.frame(k = c(1.5, NA, -0.0, 2.5), x = 1:4), data.frame(k = c(1.5, NA, 0.0, 2.5), y = 5:8), incomparables = c(NA, 2.5), all = TRUE)

        list(
            mg_custom = identical(mg_custom, "custom_merge"),
            m_auto_by = identical(m_auto_by$id, 1L),
            m_inner = identical(m_inner$id, c(1L, 2L, 2L)),
            m_nosort = identical(m_nosort$id, c(2L, 2L, 1L)),
            m_outer_cnts = nrow(m_left) == 4L && nrow(m_right) == 4L && nrow(m_full) == 5L,
            m_full_nms = identical(names(m_full), c("id", "val", "shared_L", "score", "shared_R")),
            m_empty = nrow(m_empty) == 0L && nrow(m_empty_mixed) == 0L && is.double(m_empty_mixed$id),
            m_cross = nrow(m_cross) == 4L, m_vecs = identical(m_vecs$x, 2L),
            m_rn = nrow(m_rn0) == 3L && identical(m_rn_chr$Row.names, "r1"),
            m_idx_nodups = identical(names(m_idx_nodups), c("k1", "k2", "k1.y")),
            m_nodups_false = nrow(m_nodups_false) == 3L, m_int_dbl = nrow(m_int_dbl) == 3L,
            m_fac = nrow(m_fac) == 3L && is.factor(m_fac$k), m_ord = is.ordered(m_ord$k),
            m_inc_chr = nrow(m_inc_chr) == 5L, m_inc_int = nrow(m_inc_int) == 1L && m_inc_int$k == 1L,
            m_inc_dbl = nrow(m_inc_dbl) == 6L
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `findInterval` and `cut` (`cut.default`) across numeric breaks, custom labels, scientific ranges, and `dig.lab`.
///
/// # Returns
/// `Ok(())` when all `findInterval` and `cut` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_cut_and_find_interval() -> RookResult<()> {
    let _ = assert_checks(
        r#"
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
    Ok(())
}

/// Verifies `merge` (`merge.default`, `merge.data.frame`), `findInterval`, and `cut` (`cut.default`).
///
/// # Returns
/// `Ok(())` when all `merge`, `findInterval`, and `cut` checks pass.
///
/// # Errors
/// Propagates assertion or evaluation errors.
#[test]
fn merge_hash_joins_and_cut_find_interval_cover_all_branches() -> RookResult<()> {
    verify_merge_hash_joins()?;
    verify_cut_and_find_interval()?;
    expect_errs(&[
        ("merge()", "argument \"x\" is missing"),
        ("merge(data.frame(a = 1))", "argument \"y\" is missing"),
        (
            "merge(data.frame(a = 1, b = 2), data.frame(a = 1, b = 2), by.x = 'a', by.y = c('a', 'b'))",
            "different numbers of columns",
        ),
        (
            "merge(data.frame(a = 1), data.frame(a = 1), by = 'nope')",
            "uniquely valid column",
        ),
        (
            "merge(data.frame(a = 1), data.frame(a = 1), by = NA_integer_)",
            "cannot contain NA",
        ),
        (
            "merge(data.frame(a = 1), data.frame(a = 1), by = 5L)",
            "index out of bounds",
        ),
        (
            "merge(data.frame(a = 1), data.frame(a = 1), suffixes = 'only_one')",
            "'suffixes' must have length 2",
        ),
        ("findInterval()", "argument \"x\" is missing"),
        ("findInterval(1:3)", "argument \"vec\" is missing"),
        (
            "findInterval(1:3, c(5, 2))",
            "sorted non-decreasingly and not contain NAs",
        ),
        ("cut()", "argument \"x\" is missing"),
        ("cut('abc', 2)", "'x' must be numeric"),
        ("cut(1:3)", "argument \"breaks\" is missing"),
        ("cut(1:3, 1L)", "invalid number of intervals"),
        ("cut(c(NA_real_, Inf), 2L)", "contains no finite values"),
        ("cut(1:3, numeric(0))", "at least two values"),
        ("cut(1:3, c(0, NA, 5))", "cannot contain NA/NaN"),
        ("cut(1:3, c(0, 2, 2, 5))", "'breaks' are not unique"),
        (
            "cut(1:3, c(0, 5, 10), labels = 'only_one')",
            "lengths of 'breaks' and 'labels' differ",
        ),
    ])
}

/// Verifies remaining positive relational and `vm.rs` `subset=` shadowing branches (part 1: factors/split/aggregate).
///
/// # Returns
/// `Ok(())` when all factor, split, `tapply`, `by`, `ave`, and `aggregate` edge cases pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_relational_positive_edges_part1() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        sh_clos <- local({
            xtabs <- function(formula, subset) 77L
            xtabs(~ g, subset = non_existent_var)
        })
        sh_blt <- local({
            xtabs <- baseenv()$list
            xtabs(~ g, subset = 1L)
        })

        ord_null <- ordered(c("b", "a"), levels = NULL, labels = NULL)
        int_one <- interaction(factor(c("a", "b")))
        sp_rec_drop <- split(1:4, factor(c("a", "a"), levels = c("a", "b")), drop = TRUE)
        sp_s3 <- split(structure(1:2, class = "plain_s3"), 1:2)
        unsp_diff_lv <- unsplit(list(factor("a", levels = c("a", "b")), factor("x", levels = c("x", "y"))), 1:2)
        unsp_partial_df <- unsplit(list(a = data.frame(x = 10L)), factor(c("a", "b"), levels = c("a", "b")))

        tap_zero <- tapply(1:2, factor(c(NA, NA)), sum)
        tap_na <- tapply(1:3, c("a", NA, "b"), sum)
        tap_unnamed <- tapply(1:2, list(c("a", "b")), sum)
        tap_empty_nm <- tapply(1:2, setNames(list(c("a", "b")), ""), sum)
        by_s3 <- by(structure(1:2, class = "plain_s3"), 1:2, sum)
        ave_tagged <- ave(g1 = c(1L, 1L), x = c(2.0, 4.0))

        agg_s3 <- aggregate(structure(1:2, class = "plain_s3"), list(1:2), sum)
        agg_raw_form <- aggregate(quote(y ~ g), data = data.frame(y = 1:3, g = c("a", "a", "b")), FUN = sum)
        agg_expr_lhs <- aggregate((y1 + y2) ~ g, data = data.frame(y1 = 1:2, y2 = 3:4, g = c("a", "b")), FUN = sum)
        agg_rhs_calls <- aggregate(y ~ as.character(g) + (+h), data = data.frame(y = c(1, 2), g = c("a", "b"), h = c(1, 2)), FUN = sum)
        agg_form_nosimp <- aggregate(
            y ~ g, data = data.frame(y = 1:2, g = factor(c("a", "a"), levels = c("a", "b"))),
            FUN = function(z) list(z), simplify = FALSE, drop = FALSE
        )

        list(
            sh = identical(sh_clos, 77L) && is.list(sh_blt) && is.factor(int_one),
            ord_null = is.ordered(ord_null) && length(sp_rec_drop) == 1L && length(sp_s3) == 2L,
            unsp = length(unsp_diff_lv) == 2L && nrow(unsp_partial_df) == 2L,
            tap = length(tap_zero) == 0L && length(tap_na) == 2L && length(tap_unnamed) == 2L && length(tap_empty_nm) == 2L,
            by_ave = length(by_s3) == 2L && identical(ave_tagged, c(3.0, 3.0)),
            agg = nrow(agg_s3) == 2L && nrow(agg_raw_form) == 2L &&
                nrow(agg_expr_lhs) == 2L && nrow(agg_rhs_calls) == 2L && nrow(agg_form_nosimp) == 2L
        )
        "#,
    )?;
    Ok(())
}

/// Verifies remaining positive relational branches (part 2: tables, `ftable`, `addmargins`, `merge`, `cut`).
///
/// # Returns
/// `Ok(())` when all table, `ftable`, `addmargins`, `merge`, and `cut` edge cases pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_relational_positive_edges_part2() -> RookResult<()> {
    let _ = assert_checks(
        r#"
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

        m_s3 <- merge(structure(1:2, class = "plain_s3"), 1:2)
        m_int_chr <- merge(data.frame(k = 1:2), data.frame(k = c("1", "2")))
        m_chr_fac <- merge(data.frame(k = c("a", "b")), data.frame(k = factor(c("a", "b"))))
        m_ord_unord <- merge(data.frame(k = ordered("a")), data.frame(k = factor("a")))
        m_na_plain <- merge(data.frame(k = c("a", NA)), data.frame(k = c("a", NA)))
        m_na_skip <- merge(data.frame(k = c("a", NA)), data.frame(k = c("a", NA)), incomparables = "skip")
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
            tab = identical(names(dimnames(tab_outer_tag)), "grp") && length(tab_null_dnn) == 2L &&
                sum(xt_raw_form) == 2L && sum(xt_w_dot_na) == 2L && is.character(adf_na_tab$Var1) && is.table(at_dbl_seq),
            ft = inherits(ft_nodn, "ftable") && inherits(ft_from_ft_rv, "ftable") &&
                inherits(ft_from_ft_cv, "ftable") && inherits(ft_dup_nm, "ftable") && is.matrix(fmt_bare_ft),
            am = identical(rownames(am_sym)[3], "Sum") && identical(rownames(am_blt)[3], "mean") &&
                identical(dim(am_zero_row), c(1L, 2L)),
            mg = nrow(m_s3) == 2L && nrow(m_int_chr) == 2L && is.factor(m_chr_fac$k) &&
                !is.ordered(m_ord_unord$k) && nrow(m_na_plain) == 2L && nrow(m_na_skip) == 2L &&
                identical(names(m_rn_dup_t), c("Row.names", "Row.names.x", "v")) &&
                identical(names(m_rn_dup_f), c("Row.names", "Row.names", "v")) && nrow(m_empty_chr) == 4L,
            ct = identical(levels(c_def_int), c("(0,100]", "(100,200]")) && is.factor(c_s3) &&
                identical(levels(c_left_noinc)[2], "[2.5,4)") && is.factor(c_lbl_null) &&
                is.factor(c_lbl_na) && is.factor(c_lbl_lgl2)
        )
        "#,
    )?;
    Ok(())
}

/// Builds an [`RSession`] pre-populated with astronomical sequences and non-subsettable column fixtures.
///
/// # Returns
/// Configured [`RSession`] for relational `?`-unwind error tests.
///
/// # Errors
/// Propagates sequence construction or session evaluation errors.
fn build_relational_error_fixture_session() -> RookResult<RSession> {
    let mut s = RSession::default();
    let astro_int_seq = make_astro_int_seq()?;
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
    let astro_int_ft = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs {
            dim: Some(vec![1, 1]),
            class: Some(vec!["ftable".to_owned()]),
            ..RAttrs::default()
        }),
    );
    let rn1 = RowNamesStorage::CompactAuto(RowCount::new(1));
    let df_env_col = build_data_frame_rval(vec![RVal::Env(2)], vec!["e".to_owned()], &rn1, None);
    let df_env_k = build_data_frame_rval(vec![RVal::Env(2)], vec!["k".to_owned()], &rn1, None);
    let df_key_and_env = build_data_frame_rval(
        vec![RVal::int_vec(vec![RInteger::ONE]), RVal::Env(2)],
        vec!["k".to_owned(), "e".to_owned()],
        &rn1,
        None,
    );
    let df_astro_int = build_data_frame_rval(
        vec![astro_int_seq.clone()],
        vec!["k".to_owned()],
        &rn1,
        None,
    );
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
    for (name, val) in [
        ("astro_int_seq", astro_int_seq),
        ("astro_dbl_seq", astro_dbl_seq),
        ("astro_int_mat", astro_int_mat),
        ("astro_int_ft", astro_int_ft),
        ("df_env_col", df_env_col),
        ("df_env_k", df_env_k),
        ("df_key_and_env", df_key_and_env),
        ("df_astro_int", df_astro_int),
        ("df_list_key", df_list_key),
    ] {
        s.vm.set_var(2, name.to_owned(), val);
    }
    let _ = s.eval_source(
        FileId::MIN,
        "`as.data.frame.bad_df_cls` <- function(x, ...) 123L",
    )?;
    Ok(s)
}

/// Verifies error unwinds for `factor`/`interaction`/`split`/`unsplit`/`tapply`/`by`/`ave`/`aggregate`.
///
/// # Arguments
/// * `s` - Pre-configured [`RSession`] with astronomical and env-column fixtures.
///
/// # Returns
/// `Ok(())` when every snippet fails as expected.
///
/// # Errors
/// Returns an error if any snippet unexpectedly succeeds.
fn verify_relational_unwind_errors_part1(s: &mut RSession) -> RookResult<()> {
    expect_session_any_errs(
        s,
        &[
            "xtabs(stop('e_vm1'), subset = TRUE)",
            "xtabs(~ g, data = data.frame(g = 1:2), subset = stop('e_vm2'))",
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
        ],
    )
}

/// Unwind error snippets for `table`/`xtabs`/`ftable`/`margins`/`addmargins`/`merge`/`findInterval`/`cut`.
const RELATIONAL_UNWIND_ERRS_PART2: &[&str] = &[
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
];

/// Verifies error unwinds for `table`/`xtabs`/`ftable`/`margins`/`addmargins`/`merge`/`findInterval`/`cut`.
///
/// # Arguments
/// * `s` - Pre-configured [`RSession`] with astronomical and env-column fixtures.
///
/// # Returns
/// `Ok(())` when every snippet fails as expected.
///
/// # Errors
/// Returns an error if any snippet unexpectedly succeeds.
fn verify_relational_unwind_errors_part2(s: &mut RSession) -> RookResult<()> {
    expect_session_any_errs(s, RELATIONAL_UNWIND_ERRS_PART2)
}

/// Exhausts all remaining edge-case branches, S3 fallbacks, `vm.rs` `subset =` intercepts,
/// warning-promotion unwinds, and coercion/subsetting `?` error paths across `relational.rs`.
///
/// # Returns
/// `Ok(())` when every edge and error branch behaves as expected.
///
/// # Errors
/// Propagates assertion or evaluation errors.
#[test]
fn exhaust_remaining_relational_and_wiring_branches() -> RookResult<()> {
    verify_relational_positive_edges_part1()?;
    verify_relational_positive_edges_part2()?;
    let mut s = build_relational_error_fixture_session()?;
    verify_relational_unwind_errors_part1(&mut s)?;
    verify_relational_unwind_errors_part2(&mut s)?;
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        bad_env_mask <- new.env()
        delayedAssign("boom", stop("e_delayed"), assign.env = bad_env_mask)
        df_ab <- data.frame(a = 1:2, g = 1:2)
        "#,
    )?;
    Ok(())
}
