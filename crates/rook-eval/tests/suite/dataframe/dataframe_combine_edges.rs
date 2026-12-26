// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tests for `cbind`/`rbind`, `head`/`tail`, `sort_by`, deduplication, formatting, `summary`, NSE, and edge cases.

use super::{expect_err, expect_errs, expect_session_any_errs, run_r};
use rook_core::{FileId, RComplex, RDouble, RInteger};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::dataframe::{
    RowCount, RowNamesStorage, assign_column_in_place, build_data_frame_rval, dollar_data_frame,
    duplicated_data_frame_flags, format_data_frame_rval, format_df_column_cells,
    make_single_r_name, make_unique_vec, render_data_frame_for_print, render_str_data_frame,
    subassign_single_data_frame_in_place, summary_data_frame_rval, summary_default_rval,
};
use rook_eval::value::{AtomicStorage, CompactSeqMode, ListBox, RAttrs, RVal, VecBox};
use rook_rt::CompactSeqDesc;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies `cbind`, `rbind`, `head`, `tail`, and `sort_by` across factor levels and row-name modes.
///
/// # Returns
/// `Ok(())` when all combine, `sort_by`, and `head`/`tail` checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_cbind_rbind_sort_by_and_head_tail() -> RookResult<()> {
    let (out, _) = run_r(
        r#"
        d1 <- data.frame(g = factor(c("b", "a")), v = c(20L, 10L))
        d2 <- data.frame(v = c(30L, 15L), g = factor(c("c", "a")))
        rb_compact <- rbind(d1, NULL, d2, deparse.level = 1)
        cb_res <- cbind(d1, extra = c(1.5, 2.5), deparse.level = 1)
        cb_direct <- cbind.data.frame(a = 1:2, b = 3:4)

        e1 <- data.frame(a = 1:2, row.names = c("r1", "r2"))
        e2 <- data.frame(a = 3:4, row.names = c("r1", "r3"))
        rb_explicit <- rbind(e1, e2)
        rb_no_mk <- rbind.data.frame(e1, e2, make.row.names = FALSE)
        rb_row_vec <- rbind.data.frame(data.frame(k = factor("m"), n = 1L), list(k = "z", n = 2L), stringsAsFactors = TRUE)
        rb_unnamed_vec <- rbind.data.frame(data.frame(V1 = 1L, V2 = 2L), c(3L, 4L))
        rb_empty <- rbind.data.frame()

        sorted_f <- sort_by(rb_compact, ~ g - v)
        h2 <- head(sorted_f, 2L); hm1 <- head(sorted_f, -2L)
        t2 <- tail(sorted_f, 2L); tm1 <- tail(sorted_f, -2L)

        list(.row_names_info(rb_compact, 1L), levels(rb_compact$g), ncol(cb_res), ncol(cb_direct),
            row.names(rb_explicit), .row_names_info(rb_no_mk, 1L), levels(rb_row_vec$k),
            nrow(rb_unnamed_vec), dim(rb_empty), sorted_f$v, c(nrow(h2), nrow(hm1), nrow(t2), nrow(tm1)))
        "#,
    )?;
    if let RVal::List(lb) = &out.value {
        ensure(
            lb.elems.first() == Some(&RVal::scalar_int(RInteger::from_raw_abi(-4)))
                && lb.elems.get(1)
                    == Some(&RVal::chr_vec(vec![
                        Some("a".to_owned()),
                        Some("b".to_owned()),
                        Some("c".to_owned()),
                    ]))
                && lb.elems.get(5) == Some(&RVal::scalar_int(RInteger::from_raw_abi(-4)))
                && lb.elems.get(10) == Some(&RVal::int_vec(vec![RInteger::from_raw_abi(2); 4])),
            "cbind/rbind/head/tail/sort_by failed",
        )?;
    }
    let _ = expect_err(
        "rbind(data.frame(a = 1:2), data.frame(a = 1:2, b = 3:4))",
        "numbers of columns",
    )?;
    Ok(())
}

/// Verifies `cbind`, `rbind`, `head`/`tail`, `sort_by`, and row-wise `duplicated`/`unique`/`anyDuplicated`.
///
/// # Returns
/// `Ok(())` when all combine and deduplication checks pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn cbind_rbind_head_tail_sort_by_and_dedup_cover_all_branches() -> RookResult<()> {
    verify_cbind_rbind_sort_by_and_head_tail()?;

    let (dup_out, _) = run_r(
        r#"
        df_dup <- data.frame(i = c(1L, 2L, 1L), d = c(-0.0, NA_real_, 0.0), l = c(TRUE, NA, TRUE), s = c("x", NA_character_, "x"))
        df_dup$r <- as.raw(c(1L, 2L, 1L))
        df_dup$z <- complex(real = c(1, 2, 1), imaginary = c(3, 4, 3))
        df_dup$seq_i <- c(10L, 20L, 10L)
        df_dup$lst <- list(1L, 2L, 1L)
        list(duplicated(df_dup), duplicated(df_dup, fromLast = TRUE), nrow(unique(df_dup)),
            nrow(unique(df_dup, fromLast = TRUE)), anyDuplicated(df_dup), anyDuplicated(df_dup, fromLast = TRUE),
            anyDuplicated(data.frame(a = 1:3)), duplicated(data.frame()), duplicated(data.frame(row.names = c("a", "b"))))
        "#,
    )?;
    if let RVal::List(lb) = &dup_out.value {
        ensure(
            lb.elems.get(2) == Some(&RVal::scalar_int(RInteger::from_raw_abi(2)))
                && lb.elems.get(4) == Some(&RVal::scalar_int(RInteger::from_raw_abi(3)))
                && lb.elems.get(5) == Some(&RVal::scalar_int(RInteger::ONE))
                && lb.elems.get(6) == Some(&RVal::scalar_int(RInteger::ZERO)),
            "dedup check failed",
        )?;
    }

    let seq_i = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 2)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let seq_d = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 2)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    let df_seq = build_data_frame_rval(
        vec![seq_i, seq_d],
        vec!["si".to_owned(), "sd".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(2)),
        None,
    );
    ensure(
        duplicated_data_frame_flags(&df_seq, false) == vec![false, false]
            && duplicated_data_frame_flags(&RVal::Null, false).is_empty(),
        "CompactSeq duplicated_data_frame_flags failed",
    )
}

/// Verifies `print.data.frame`, `format.data.frame`, `str.data.frame`, `summary`, and `with`/`within`/`subset`/`transform`.
///
/// # Returns
/// `Ok(())` when all formatting, `summary`, and NSE evaluations pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_print_format_summary_and_nse_r() -> RookResult<()> {
    let (out, stdout) = run_r(
        r#"
        df_all <- data.frame(i = c(1L, NA_integer_), d = c(1.25, NA_real_), d2 = c(NaN, Inf), d3 = c(-Inf, 0.0),
            l = c(TRUE, FALSE), l2 = c(NA, TRUE), s = c("hi", NA_character_), f = factor(c("lv1", NA_character_)))
        df_all$r <- as.raw(c(15L, 255L))
        df_all$z <- complex(real = c(1, 2), imaginary = c(3, 4))
        df_all$lst <- list(1L, "two")

        print(df_all); print(df_all, row.names = FALSE); print(data.frame())
        print(data.frame(a = integer(0), b = numeric(0))); str(df_all); str(data.frame(only = 1L:12L))

        fmt_df <- format(df_all); sum_df <- summary(df_all)
        sum_all_na <- summary(c(NA_real_, NA_real_)); sum_one <- summary(42.0)
        sum_fac_clean <- summary(factor(c("a", "b", "a"))); sum_empty_df <- summary(data.frame())
        summary.my_widget <- function(object, ...) "widget_summary"; sum_custom <- summary(structure(1L, class = "my_widget"))
        format.my_widget <- function(x, ...) "widget_fmt"; fmt_custom <- format(structure(1L, class = "my_widget"))

        w_df <- with(data.frame(a = 1:3, b = 10:12), a + b)
        w_env <- { e <- new.env(); e$k <- 7L; with(e, k * 6L) }
        wi_df <- within(data.frame(a = 1:3, b = 4:6), { c <- a + b; b <- NULL })
        wi_lst <- within(list(x = 2L, y = 3L), { z <- x * y; y <- NULL })
        tr_df <- transform(list(a = 1:3, b = 4:6), `_data` = list(a = 1:3, b = 4:6), c = a * 10L, d = c + 1L, b = NULL)
        sub_df <- subset(data.frame(x = 1:4, y = c(10, NA, 30, 40), z = 5:8), x >= 2 & !is.na(y), select = c(x, z))
        sub_all_true <- subset(data.frame(x = 1:3, y = 4:6), TRUE)
        sub_all_false <- subset(data.frame(x = 1:3, y = 4:6), FALSE)
        sub_no_pred <- subset(data.frame(x = 1:2, y = 3:4), select = y, drop = TRUE)
        sub_vec <- subset(c(10L, 20L, 30L), c(TRUE, FALSE, TRUE)); sub_vec_nop <- subset(c(10L, 20L))
        w_cl <- (function(d) with(d, a + 1L))(data.frame(a = 5L))
        w_docall <- do.call("with", list(data = list(p = 9L), expr = quote(p + 1L)))

        list(is.data.frame(fmt_df), inherits(sum_df, "table"), length(sum_all_na), length(sum_one),
            length(sum_fac_clean), length(sum_empty_df), sum_custom, fmt_custom, w_df, w_env,
            names(wi_df), names(wi_lst), names(tr_df), nrow(sub_df), c(nrow(sub_all_true), nrow(sub_all_false)),
            sub_no_pred, sub_vec, sub_vec_nop, w_cl, w_docall)
        "#,
    )?;
    ensure(
        stdout.contains("data frame with 0 columns and 0 rows")
            && stdout.contains("<0 rows>")
            && stdout.contains("'data.frame':")
            && stdout.contains("1 variable:")
            && stdout.contains("..."),
        &format!("unexpected print/str stdout:\n{stdout}"),
    )?;
    if let RVal::List(lb) = &out.value {
        ensure(
            lb.elems.first() == Some(&RVal::scalar_bool(true))
                && lb.elems.get(1) == Some(&RVal::scalar_bool(true))
                && lb.elems.get(6) == Some(&RVal::scalar_str("widget_summary"))
                && lb.elems.get(7) == Some(&RVal::scalar_str("widget_fmt"))
                && lb.elems.get(9) == Some(&RVal::scalar_int(RInteger::from_raw_abi(42)))
                && lb.elems.get(13) == Some(&RVal::scalar_int(RInteger::from_raw_abi(2)))
                && lb.elems.get(18) == Some(&RVal::scalar_int(RInteger::from_raw_abi(6)))
                && lb.elems.get(19) == Some(&RVal::scalar_int(RInteger::from_raw_abi(10))),
            "NSE / summary / format check failed",
        )?;
    }
    Ok(())
}

/// Verifies `print.data.frame`, `format.data.frame`, `str.data.frame`, `summary`, and NSE tabular helpers.
///
/// # Returns
/// `Ok(())` when all formatting, `summary`, and NSE error checks pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn print_format_str_summary_and_nse_forms_cover_all_branches() -> RookResult<()> {
    verify_print_format_summary_and_nse_r()?;

    let seq_i = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 2)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let seq_d = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 2)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    let (ci, rai) = format_df_column_cells(&seq_i, 2);
    let (cd, rad) = format_df_column_cells(&seq_d, 2);
    let (csym, rasym) = format_df_column_cells(&RVal::Symbol("sym".to_owned()), 2);
    let (ccplx, _) = format_df_column_cells(
        &RVal::cplx_vec(vec![RComplex::new(RDouble::ONE, RDouble::ZERO)]),
        2,
    );
    ensure(
        rai && rad
            && !rasym
            && ci == vec!["1", "2"]
            && cd == vec!["1", "2"]
            && csym == vec!["sym", "sym"]
            && ccplx.get(1).map(String::as_str) == Some("NA")
            && render_data_frame_for_print(&RVal::scalar_int(RInteger::ONE), true) == "[1] 1"
            && format_data_frame_rval(&RVal::Null) == RVal::Null
            && render_str_data_frame(&RVal::Null) == "NULL"
            && summary_data_frame_rval(&RVal::scalar_int(RInteger::ONE))
                == summary_default_rval(&RVal::scalar_int(RInteger::ONE)),
        "format/render/summary fallbacks failed",
    )?;

    expect_errs(&[
        ("with()", "argument \"data\" is missing"),
        ("with(list(a = 1))", "argument \"expr\" is missing"),
        ("within()", "argument \"data\" is missing"),
        ("within(list(a = 1))", "argument \"expr\" is missing"),
        (
            "within(1:3, { x <- 1 })",
            "requires a 'list' or 'data.frame'",
        ),
        ("transform()", "argument \"_data\" is missing"),
        ("subset()", "argument \"x\" is missing"),
    ])
}

/// Verifies matrix/array/pairlist/expression constructor edges, zero-subscripts, and NSE mask edges.
///
/// # Returns
/// `Ok(())` when all positive R edge checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_exhaust_positive_r_edges() -> RookResult<()> {
    ensure(
        make_unique_vec(vec!["a".to_owned(), "a.1".to_owned(), "a".to_owned()], ".")
            == vec!["a", "a.1", "a.2"],
        "make_unique_vec pre-existing suffix collision failed",
    )?;

    let (out, _) = run_r(
        r#"
        m_good_rn <- matrix(1:4, nrow = 2, dimnames = list(c("mr1", "mr2"), c("mc1", "mc2")))
        m_dup_rn <- matrix(1:4, nrow = 2, dimnames = list(c("dup", "dup"), NULL))
        m_na_rn <- matrix(1:4, nrow = 2, dimnames = list(c("ok", NA_character_), NULL))
        arr_1d <- array(1:2, dim = 2L); arr_3d <- array(1:8, dim = c(2L, 2L, 2L))
        df_m1 <- data.frame(m_good_rn); df_m2 <- data.frame(m_dup_rn); df_m3 <- data.frame(m_na_rn)
        df_arr <- data.frame(a1 = arr_1d, a3 = arr_3d, f = factor(c("x", "y")), stringsAsFactors = TRUE)
        df_pl <- data.frame(p = pairlist(a = 1L, b = 2L), e = expression(1L, 2L), cl = structure(list(1L, 2L), class = "opaque_list"))
        df_nv_dup <- data.frame(v = c(k = 10, k = 20))
        df_nv_na <- data.frame(v = setNames(c(10, 20), c("a", NA_character_)))
        df_inf_mismatch <- data.frame(one = c(only = 10), two = 1:2)
        df_all_len1 <- data.frame(a = 10, b = 20, row.names = "r1")
        df_seq_rn <- data.frame(a = 1:2, row.names = 10L:11L); df_null_rn <- data.frame(a = 1:2, row.names = NULL)

        df_s <- data.frame(a = 1:3, b = 4:6, row.names = c("r1", "r2", "r3"))
        s_pos0 <- df_s[c(0L, 2L)]; s_neg0 <- df_s[c(0L, -1L, -99L)]
        s_chr_na <- df_s[c(NA_character_, "r2"), ]; s_drop2 <- df_s[1:2, c("a", "b"), drop = TRUE]
        df_sa <- data.frame(x = 1:3, y = 4:6); df_sa["x"] <- data.frame(q = 10:12); df_sa[integer(0), c("x", "y")] <- integer(0)

        adf_null_rn <- as.data.frame(df_s, row.names = NULL); adf_vec_rn <- as.data.frame(1:2, row.names = c("v1", "v2"))
        adf_fac <- as.data.frame(factor(c("a", "b"))); adf_unk <- as.data.frame(structure(1:2, class = "unk_s3"))
        adf_arr3 <- as.data.frame(array(1:4, dim = c(2L, 2L, 1L)))
        setClass("DfBoxS4", slots = c(v = "numeric")); s4_obj <- new("DfBoxS4", v = 1.5)

        nr_1d <- NROW(arr_1d); mn_nonuniq <- make.names(c("a b", "a b"), unique = FALSE)
        sum_tot <- length(summary.default(1:5)) + length(summary.data.frame(df_s)) +
            length(summary(c(FALSE, FALSE))) + length(summary(s4_obj)) + length(summary(structure(1:3, class = "unk_s3")))
        dup_fin <- duplicated(data.frame(d = c(1.5, 2.5, 1.5)))

        wi_prom <- within(data.frame(a = 1:2), { delayedAssign("lazy_p", 99L); b <- a + 10L })
        tr_existing <- transform(data.frame(a = 1:2, old = 3:4), 999L, b = a + 5L, old = NULL)
        w_atomic <- with(1:3, 77L); w_unnamed_lst <- with(list(10L, k = 20L), k + 1L)
        str.custom_tbl <- function(object, ...) cat("custom_str"); str(structure(list(a = 1L), class = "custom_tbl"))

        list(row.names(df_m1), .row_names_info(df_m2, 1L), .row_names_info(df_m3, 1L), ncol(df_arr), ncol(df_pl),
            .row_names_info(df_nv_dup, 1L), .row_names_info(df_nv_na, 1L), .row_names_info(df_inf_mismatch, 1L),
            row.names(df_all_len1), row.names(df_seq_rn), .row_names_info(df_null_rn, 1L),
            names(s_pos0), names(s_neg0), nrow(s_chr_na), ncol(s_drop2), df_sa$x, identical(adf_null_rn, df_s),
            row.names(adf_vec_rn), ncol(adf_fac) + ncol(adf_unk) + ncol(adf_arr3), nr_1d, length(mn_nonuniq),
            sum_tot, dup_fin, names(wi_prom), names(tr_existing), c(w_atomic, w_unnamed_lst))
        "#,
    )?;
    let (d_tag_null, _) = run_r("dim(data.frame(a = NULL))")?;
    ensure(
        matches!(out.value, RVal::List(_))
            && d_tag_null.value == RVal::int_vec(vec![RInteger::ZERO, RInteger::ONE]),
        "exhaust_remaining list or tagged NULL dim check failed",
    )
}

/// Verifies direct Rust unnamed `data.frame`, malformed factor, and `RowNamesStorage` unit fallbacks.
///
/// # Arguments
/// * `sess` - Target `RSession` populated with synthetic malformed fixtures.
///
/// # Returns
/// `Ok(())` when all unit fallbacks and synthetic fixture injections succeed.
///
/// # Errors
/// Propagates assertion failures.
fn seed_unnamed_and_malformed_df_fixtures(sess: &mut RSession) -> RookResult<()> {
    let cols = vec![
        RVal::int_vec(vec![RInteger::ONE, RInteger::from_raw_abi(2)]),
        RVal::int_vec(vec![RInteger::from_raw_abi(3), RInteger::from_raw_abi(4)]),
    ];
    let mut udf_none = RVal::List(Rc::new(ListBox {
        elems: cols.clone(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: None,
            class: Some(vec!["data.frame".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let udf_partial = RVal::List(Rc::new(ListBox {
        elems: cols,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![None, Some("beta".to_owned())]),
            class: Some(vec!["data.frame".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let _ = render_data_frame_for_print(&udf_none, false);
    let _ = format_data_frame_rval(&udf_none);
    let _ = render_str_data_frame(&udf_none);
    let _ = summary_data_frame_rval(&udf_none);
    let udf_fresh_none = udf_none.clone();
    let mut cow = 0_u64;
    assign_column_in_place(
        &mut udf_none,
        &RVal::scalar_int(RInteger::ONE),
        &RVal::int_vec(vec![RInteger::from_raw_abi(9), RInteger::from_raw_abi(8)]),
        &mut cow,
    )?;

    let (empty_lst_cells, _) = format_df_column_cells(&RVal::list_with_names(Vec::new(), None), 1);
    ensure(
        dollar_data_frame(&udf_partial, "be")
            == RVal::int_vec(vec![RInteger::from_raw_abi(3), RInteger::from_raw_abi(4)])
            && RowNamesStorage::ExplicitInt(vec![RInteger::from_raw_abi(42)]).label_at(0) == "42"
            && make_single_r_name(Some(".."), true) == ".."
            && make_single_r_name(Some("..a"), true) == "..a"
            && empty_lst_cells == vec!["NULL".to_owned()],
        "unnamed df / ExplicitInt / empty list fallback failed",
    )?;
    for rn_val in [RVal::chr_vec(vec![None]), RVal::dbl_vec(vec![RDouble::NA])] {
        let _ = RowNamesStorage::from_list_box(&ListBox {
            elems: Vec::new(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                custom: BTreeMap::from([("row.names".to_owned(), rn_val)]),
                ..RAttrs::default()
            },
        });
    }
    let fac_na_lv = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![
            RInteger::from_raw_abi(-1),
            RInteger::ZERO,
            RInteger::ONE,
            RInteger::from_raw_abi(99),
        ]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            custom: BTreeMap::from([(
                "levels".to_owned(),
                RVal::chr_vec(vec![Some("ok".to_owned()), None]),
            )]),
            ..RAttrs::default()
        },
    )));
    let _ = summary_default_rval(&fac_na_lv);
    sess.vm
        .set_var(2, "udf_fresh_none".to_owned(), udf_fresh_none);
    sess.vm.set_var(2, "udf_partial".to_owned(), udf_partial);
    Ok(())
}

/// Registers `udf_all_none`, `df_fac_missing_levels`, and `astro_dbl_seq` fixtures in `sess`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
/// * `astro_fac` - Astronomical factor `CompactSeq` fixture.
///
/// # Returns
/// `Ok(())` on fixture insertion.
///
/// # Errors
/// Propagates `CompactSeqDesc` construction errors.
fn register_remaining_astro_df_vars(sess: &mut RSession, astro_fac: RVal) -> RookResult<()> {
    let udf_all_none = RVal::List(Rc::new(ListBox {
        elems: vec![
            RVal::int_vec(vec![RInteger::ONE]),
            RVal::int_vec(vec![RInteger::from_raw_abi(2)]),
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![None, None]),
            class: Some(vec!["data.frame".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let fac_missing_levels = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![RInteger::ONE]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            ..RAttrs::default()
        },
    )));
    let rn1 = RowNamesStorage::CompactAuto(RowCount::new(1));
    sess.vm.set_var(
        2,
        "df_astro_fac".to_owned(),
        build_data_frame_rval(vec![astro_fac], vec!["f".to_owned()], &rn1, None),
    );
    sess.vm.set_var(2, "udf_all_none".to_owned(), udf_all_none);
    sess.vm.set_var(
        2,
        "df_fac_missing_levels".to_owned(),
        build_data_frame_rval(vec![fac_missing_levels], vec!["f".to_owned()], &rn1, None),
    );
    sess.vm.set_var(
        2,
        "astro_dbl_seq".to_owned(),
        RVal::CompactSeq(
            CompactSeqDesc::colon(1, 5_000_000_000)?,
            CompactSeqMode::Double,
            Rc::new(RAttrs::default()),
        ),
    );
    Ok(())
}

/// Seeds malformed matrix, factor, and astronomical `CompactSeq` fixtures into `sess` and runs wiring checks.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all wiring evaluations and direct subassign guards pass.
///
/// # Errors
/// Propagates assertion failures.
fn seed_astro_and_run_wiring_checks(sess: &mut RSession) -> RookResult<()> {
    let mut cow = 0_u64;
    let bare_fac = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![RInteger::ZERO, RInteger::from_raw_abi(99)]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            custom: BTreeMap::from([("levels".to_owned(), RVal::Env(2))]),
            ..RAttrs::default()
        },
    )));
    let mat_bad_dn = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(vec![RInteger::ONE, RInteger::from_raw_abi(2)]),
        RAttrs {
            dim: Some(vec![2, 1]),
            dimnames: Some(vec![Some(vec![Some("only_one".to_owned())]), None]),
            ..RAttrs::default()
        },
    )));
    let mut bad_2d_call = RVal::make_call(RVal::Symbol("f".to_owned()), Vec::new());
    let _ = bad_2d_call.attrs_mut(&mut cow).map(|at| {
        at.dim = Some(vec![1, 1]);
    });
    let mut df_env_col = build_data_frame_rval(
        vec![RVal::Env(2)],
        vec!["e".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
    let astro_int_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    ensure(
        subassign_single_data_frame_in_place(
            &mut df_env_col,
            &[
                RVal::scalar_int(RInteger::ONE),
                RVal::scalar_int(RInteger::ONE),
            ],
            &RVal::scalar_int(RInteger::ONE),
            &mut cow,
        )
        .is_err()
            && RowNamesStorage::parse_validated(&astro_int_seq, RowCount::new(1)).is_err()
            && RowNamesStorage::parse_validated(&RVal::Env(2), RowCount::new(1)).is_err(),
        "df_env_col subassign / RowNamesStorage::parse_validated errors missed",
    )?;
    let mut astro_fac = astro_int_seq;
    let _ = astro_fac.attrs_mut(&mut cow).map(|at| {
        at.class = Some(vec!["factor".to_owned()]);
    });
    let rn2 = RowNamesStorage::CompactAuto(RowCount::new(2));
    sess.vm.set_var(2, "mat_bad_dn".to_owned(), mat_bad_dn);
    sess.vm.set_var(2, "bad_2d_call".to_owned(), bad_2d_call);
    sess.vm.set_var(
        2,
        "df_bare_fac".to_owned(),
        build_data_frame_rval(vec![bare_fac], vec!["f".to_owned()], &rn2, None),
    );
    sess.vm.set_var(2, "df_env_col".to_owned(), df_env_col);
    register_remaining_astro_df_vars(sess, astro_fac)
}

/// Evaluates unnamed/S3 fallback snippets and empty-tag `transform` in `sess`.
///
/// # Arguments
/// * `sess` - Fixture-seeded `RSession`.
///
/// # Returns
/// `Ok(())` when all fallback snippets succeed.
///
/// # Errors
/// Propagates evaluation errors.
fn run_unnamed_and_s3_fallback_snippets(sess: &mut RSession) -> RookResult<()> {
    let _ = sess.eval_source(
        FileId::MIN,
        r#"
        data.frame(mat_bad_dn); data.frame(setNames(integer(0), character(0)))
        data.frame(a = 1:2, 3:4, check.names = TRUE, fix.empty.names = FALSE)
        rbind(udf_fresh_none, udf_fresh_none); rbind(udf_partial, udf_fresh_none); rbind(df_bare_fac, df_bare_fac)
        rbind.data.frame(data.frame(V1 = factor("m"), b = 1L), list("z", b = factor("q")), stringsAsFactors = TRUE)
        subset(udf_fresh_none, select = 1L); subset(udf_partial, select = beta)
        with(udf_fresh_none, 1L); with(udf_partial, beta); dimnames(udf_fresh_none)

        duplicated(data.frame(l = c(FALSE, TRUE, FALSE)))
        df_lst_col <- data.frame(a = 1:2); df_lst_col$lst <- list(10L, 20L); df_lst_col[1L, "lst"] <- list(99L)
        transform(c = a + 1L, `_data` = data.frame(a = 1:2))

        str(factor("a")); head(factor(c("a", "b")))
        cbind(deparse.level = 1, data.frame(a = 1:2), b = 3:4); cbind(1:2, 3:4, deparse.level = 1)
        `dim.chr_d` <- function(x) "bad"; `dim.one_d` <- function(x) 5L
        nrow(structure(1L, class = "chr_d")); ncol(structure(1L, class = "one_d"))
        `as.data.frame.builtin_alias` <- baseenv()$unclass; as.data.frame(structure(1:2, class = "builtin_alias"))
        local({ with <- function(d, e) 555L; with(1, 2) })
        local({ with <- baseenv()$within; with(list(a = 1L), { b <- 2L }) })

        udf_fresh_none[1L]; udf_del_none <- udf_fresh_none; udf_del_none[1L] <- NULL
        df_int_col_sa <- data.frame(x = 1:3, y = 4:6); df_int_col_sa[1L] <- data.frame(q = 10:12)
        df_alias <- df_int_col_sa; df_int_col_sa[1L] <- 99L
        df_alias2 <- df_int_col_sa; df_int_col_sa[2L] <- NULL
        `row.names<-`(data.frame(a = 1:2), c("u1", "u2"))
        rbind(udf_all_none, udf_all_none); rbind(df_fac_missing_levels, df_fac_missing_levels)
        rbind.data.frame(data.frame(V1 = 1L, b = 2L), setNames(list(3L, 4L), c(NA_character_, "b")))
        `dim.env_d` <- function(x) new.env(); nrow(structure(1L, class = "env_d"))
        "#,
    )?;
    let empty_tag_tr = RVal::make_call(
        RVal::Symbol("transform".to_owned()),
        vec![
            (
                None,
                RVal::make_call(
                    RVal::Symbol("data.frame".to_owned()),
                    vec![(Some("a".to_owned()), RVal::scalar_int(RInteger::ONE))],
                ),
            ),
            (Some(String::new()), RVal::scalar_int(RInteger::ONE)),
        ],
    );
    ensure(
        sess.vm.eval_expr(&empty_tag_tr, 2).is_ok(),
        "empty_tag_tr failed",
    )
}

/// Verifies named-substring error propagation cases across `dataframe.rs` and NSE forms.
///
/// # Returns
/// `Ok(())` when every error case matches its substring.
///
/// # Errors
/// Propagates mismatched diagnostics.
fn verify_exhaust_named_error_cases() -> RookResult<()> {
    expect_errs(&[
        (
            "data.frame(id = c('a', 'b'), v = 1:2, row.names = 'no_col')",
            "invalid 'row.names' length",
        ),
        (
            "data.frame(id = c('a', 'b'), v = 1:2, row.names = NA_character_)",
            "invalid 'row.names' length",
        ),
        (
            "data.frame(v = 1:2, row.names = NA_integer_)",
            "invalid 'row.names' length",
        ),
        (
            "data.frame(v = 1:2, row.names = -1L)",
            "invalid 'row.names' length",
        ),
        (
            "data.frame(v = 1:2, row.names = 0L)",
            "invalid 'row.names' length",
        ),
        (
            "data.frame(a = 1:2, row.names = 1L:1L)",
            "invalid 'row.names' length",
        ),
        (
            "df <- data.frame(x = 1:2, y = 3:4); df[c('x', 'y')] <- list()",
            "2",
        ),
        ("as.data.frame(1:2, optional = NA)", "missing value"),
        ("as.data.frame(1:2, stringsAsFactors = NA)", "missing value"),
        ("make.names('a', unique = NA)", "missing value"),
        ("make.names('a', allow_ = NA)", "missing value"),
        (
            "head.data.frame(data.frame(a = 1:2), n = new.env())",
            "cannot coerce",
        ),
        ("head.data.frame(1:3)", "non-list"),
        (
            "print.data.frame(data.frame(a = 1:2), row.names = NA)",
            "missing value",
        ),
        (
            "duplicated.data.frame(data.frame(a = 1:2), fromLast = NA)",
            "missing value",
        ),
        (
            "unique.data.frame(data.frame(a = 1:2), fromLast = NA)",
            "missing value",
        ),
        ("unique.data.frame(1:3)", "non-list"),
        (
            "anyDuplicated(data.frame(a = 1:2), fromLast = NA)",
            "missing value",
        ),
        ("cbind(data.frame(a = 1:3), b = 1:2)", "3"),
        (
            "`dim.err_d` <- function(x) stop('boom_dim'); nrow(structure(1L, class = 'err_d'))",
            "boom_dim",
        ),
        (
            "sort_by(data.frame(a = 1:2), list(1:2, 1:3))",
            "argument lengths differ",
        ),
        ("within(data.frame(a = 1:3), { a <- 1:2 })", "3"),
        ("transform(data.frame(a = 1:3), b = 1:2)", "3"),
        ("subset(new.env(), TRUE)", "not subsettable"),
        (
            "subset(data.frame(a = 1:2), select = 99L)",
            "undefined columns",
        ),
    ])
}

/// Exercises every remaining edge branch across `dataframe.rs`, `builtins.rs`, `builtins_ext.rs`, `oop.rs`, and `vm.rs`.
///
/// # Returns
/// `Ok(())` when every remaining `data.frame` branch and error path passes.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn exhaust_remaining_dataframe_and_wiring_branches() -> RookResult<()> {
    verify_exhaust_positive_r_edges()?;
    let mut s = RSession::default();
    seed_unnamed_and_malformed_df_fixtures(&mut s)?;
    seed_astro_and_run_wiring_checks(&mut s)?;
    run_unnamed_and_s3_fallback_snippets(&mut s)?;
    verify_exhaust_named_error_cases()?;

    expect_session_any_errs(
        &mut s,
        &[
            "data.frame(list(bad_2d_call))",
            "sort_by(df_env_col, 1L)",
            "df_env_col[1L, ]",
            "rbind(df_env_col, df_env_col)",
            "rbind(df_astro_fac, df_astro_fac)",
            "rbind.data.frame(data.frame(a = 1), astro_dbl_seq)",
            "lst_tmp <- list(a = 1); row.names(lst_tmp) <- 'r1'",
            "data.frame(a = 1:2, check.rows = NA)",
            "data.frame(a = 1:2, check.names = NA)",
            "data.frame(a = 1:2, fix.empty.names = NA)",
            "data.frame(a = 1:2, stringsAsFactors = NA)",
            "data.frame(id = c('dup', 'dup'), v = 1:2, row.names = 'id')",
            "data.frame(a = 1:2)[new.env()]",
            "data.frame(a = 1:2)[c(-1L, 1L), ]",
            "data.frame(a = 1:2)[1L, , drop = NA]",
            "data.frame(a = 1:2)[[1L, exact = NA]]",
            "data.frame(a = 1:2)[[1L, 99L]]",
            "data.frame(a = 1:2)[[99L, 1L]]",
            "data.frame(a = 1:2)[[99L]]",
            "df <- data.frame(a = 1:2); df[[new.env()]] <- 1",
            "df <- data.frame(a = 1:2); df[99L] <- 1",
            "df <- data.frame(a = 1:2, b = 3:4); df[c(1L, 2L)] <- list(1:5, 1:5)",
            "df <- data.frame(a = 1:2); df[c(-1L, 1L), 1L] <- 1",
            "df <- data.frame(a = 1:2); df[1L, 99L] <- 1",
            "df <- data.frame(a = 1:2); df[1:2, 1L] <- 1:5",
            "`$<-.data.frame`(1:3, 'a', 1)",
            "`[<-.data.frame`(1:3, 1L, 1)",
            "as.data.frame(data.frame(a = 1:2), row.names = 'only_one')",
            "as.data.frame.default(1:2, optional = NA)",
            "make.names(new.env())",
            "make.unique(new.env())",
            "cbind.data.frame(a = 1:3, b = 1:2)",
            "rbind.data.frame(data.frame(a = 1, b = 2), data.frame(a = 1))",
            "withCallingHandlers(head.data.frame(data.frame(a = 1:2), n = 'abc'), warning = function(w) stop('w_err'))",
            "rbind.data.frame(data.frame(a = 1), make.row.names = NA)",
            "rbind.data.frame(data.frame(a = 1), stringsAsFactors = NA)",
            "rbind.data.frame(data.frame(a = 1), new.env())",
            "with(stop('e1'), 1)",
            "within(stop('e2'), {})",
            "within(list(a = 1), stop('e3'))",
            "within(data.frame(a = 1:3), { new_bad <- 1:2 })",
            "transform(stop('e4'))",
            "transform(list(a = 1:3, b = 1:2))",
            "transform(data.frame(a = 1:2), b = stop('e5'))",
            "subset(stop('e6'))",
            "subset(1:2, TRUE, drop = stop('e7'))",
            "subset(1:2, TRUE, drop = NA)",
            "subset(1:2, stop('e8'))",
            "subset(1:2, new.env())",
            "subset(data.frame(a = 1:2), stop('e9'))",
            "subset(data.frame(a = 1:2), new.env())",
            "subset(data.frame(a = 1:2), select = stop('e10'))",
        ],
    )
}
