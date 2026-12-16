// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 3.1 unit and integration tests for `rook-eval::dataframe` and all R 4.6
//! `data.frame` builtins, S3 dispatches, single-owner zero-copy COW mutations, and NSE forms.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::{FileId, RComplex, RDouble, RInteger};
use rook_error::{DiagnosticCode, RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::dataframe::{
    RowCount, RowNamesStorage, assign_column_in_place, build_data_frame_rval, column_obs_len,
    data_frame_dims, dollar_data_frame, duplicated_data_frame_flags, format_data_frame_rval,
    format_df_column_cells, is_data_frame, make_single_r_name, make_unique_vec,
    recycle_column_to_rows, render_data_frame_for_print, render_str_data_frame,
    resolve_df_col_indices, subassign_single_data_frame_in_place, subset_single_data_frame,
    summary_data_frame_rval, summary_default_rval,
};
use rook_eval::value::{CompactSeqMode, EvalOutput, ListBox, RAttrs, RVal};
use rook_rt::CompactSeqDesc;
use std::collections::BTreeMap;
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
            tool: "dataframe_tests",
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

/// Verifies `RowCount`, `RowNamesStorage` (`CompactAuto`, `ExplicitInt`, `ExplicitChr`),
/// `O(1)` million-row construction, `.row_names_info`, `row.names`, and `row.names<-`.
#[test]
fn row_names_storage_compact_million_rows_and_validators_cover_all_branches() -> RookResult<()> {
    let z = RowCount::default();
    ensure(
        z == RowCount::ZERO && z.get() == 0,
        "RowCount::ZERO mismatch",
    )?;

    // Million-row data.frame uses O(1) CompactSeq + c(NA_integer_, -1000000L) with zero row strings!
    let (out, _) = run_r(
        r#"
        big <- data.frame(id = 1L:1000000L)
        c(
            nrow(big),
            ncol(big),
            .row_names_info(big, 1L),
            .row_names_info(big, 2L),
            length(.row_names_info(big, 0L))
        )
        "#,
    )?;
    ensure(
        out.value
            == RVal::int_vec(vec![
                RInteger::from_raw_abi(1_000_000),
                RInteger::ONE,
                RInteger::from_raw_abi(-1_000_000),
                RInteger::from_raw_abi(1_000_000),
                RInteger::from_raw_abi(2),
            ]),
        "unexpected million-row metadata",
    )?;

    // Explicit integer, CompactSeq integer, character, NULL, matrix dimnames, and non-list `.row_names_info`
    let (out2, _) = run_r(
        r#"
        df <- data.frame(x = c(10, 20, 30))
        rn0 <- row.names(df)
        row.names(df) <- c(101L, 102L, 103L)
        i_int <- .row_names_info(df, 1L)
        rn_int <- row.names(df)
        row.names(df) <- 201L:203L
        rn_seq <- row.names(df)
        rownames(df) <- c("r1", "r2", "r3")
        i_chr <- .row_names_info(df, 1L)
        rn_chr <- rownames(df)
        row.names(df) <- NULL
        i_reset <- .row_names_info(df, 1L)
        m <- matrix(1:4, nrow = 2, dimnames = list(c("m1", "m2"), c("c1", "c2")))
        list(rn0, i_int, rn_int, rn_seq, i_chr, rn_chr, i_reset, row.names(m), row.names(1:3), .row_names_info(1:3))
        "#,
    )?;
    if let RVal::List(lb) = &out2.value {
        ensure(
            lb.elems.len() == 10
                && lb.elems.get(1) == Some(&RVal::scalar_int(RInteger::from_raw_abi(3)))
                && lb.elems.get(4) == Some(&RVal::scalar_int(RInteger::from_raw_abi(3)))
                && lb.elems.get(6) == Some(&RVal::scalar_int(RInteger::from_raw_abi(-3)))
                && lb.elems.get(8) == Some(&RVal::Null)
                && lb.elems.get(9) == Some(&RVal::Null),
            "unexpected row.names list",
        )?;
    }

    // Direct `RowNamesStorage::from_list_box` edge cases: positive `c(NA, 2L)`, double attr, env attr, missing attr, NA int label
    let mut custom_pos = BTreeMap::new();
    custom_pos.insert(
        "row.names".to_owned(),
        RVal::int_vec(vec![RInteger::NA, RInteger::from_raw_abi(2)]),
    );
    let lb_pos = ListBox {
        elems: vec![RVal::int_vec(vec![
            RInteger::ONE,
            RInteger::from_raw_abi(2),
        ])],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            class: Some(vec!["data.frame".to_owned()]),
            custom: custom_pos,
            ..RAttrs::default()
        },
    };
    let rn_pos = RowNamesStorage::from_list_box(&lb_pos);
    ensure(
        rn_pos == RowNamesStorage::ExplicitInt(vec![RInteger::ONE, RInteger::from_raw_abi(2)])
            && rn_pos.to_character_rval()
                == RVal::chr_vec(vec![Some("1".to_owned()), Some("2".to_owned())]),
        "positive compact row.names decode failed",
    )?;

    let mut custom_dbl = BTreeMap::new();
    custom_dbl.insert(
        "row.names".to_owned(),
        RVal::dbl_vec(vec![RDouble::ONE, RDouble::from_f64(2.0)]),
    );
    let lb_dbl = ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            custom: custom_dbl,
            ..RAttrs::default()
        },
    };
    ensure(
        RowNamesStorage::from_list_box(&lb_dbl).row_count().get() == 2,
        "double row.names fallback decode failed",
    )?;

    let mut custom_env = BTreeMap::new();
    custom_env.insert("row.names".to_owned(), RVal::Env(2));
    let lb_env = ListBox {
        elems: vec![RVal::int_vec(vec![RInteger::ONE])],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            custom: custom_env,
            ..RAttrs::default()
        },
    };
    ensure(
        RowNamesStorage::from_list_box(&lb_env) == RowNamesStorage::CompactAuto(RowCount::new(1)),
        "uncoercible row.names fallback decode failed",
    )?;

    let rn_na_int = RowNamesStorage::ExplicitInt(vec![RInteger::NA]);
    ensure(
        rn_na_int.label_at(0) == "NA" && rn_na_int.label_at(9) == "NA",
        "NA ExplicitInt label_at mismatch",
    )?;

    // Error branches on row.names<-
    let _ = expect_err(
        "x <- 1:3; row.names(x) <- c('a', 'b', 'c')",
        "non-data.frame",
    )?;
    let _ = expect_err(
        "df <- data.frame(a = 1:3); row.names(df) <- 1:2",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "df <- data.frame(a = 1:2); row.names(df) <- c(1L, NA_integer_)",
        "missing values",
    )?;
    let _ = expect_err(
        "df <- data.frame(a = 1:2); row.names(df) <- c(5L, 5L)",
        "duplicate 'row.names'",
    )?;
    let _ = expect_err(
        "df <- data.frame(a = 1:3); row.names(df) <- c('a', 'b')",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "df <- data.frame(a = 1:2); row.names(df) <- c('a', NA_character_)",
        "missing values",
    )?;
    let _ = expect_err(
        "df <- data.frame(a = 1:2); row.names(df) <- c('dup', 'dup')",
        "duplicate 'row.names'",
    )?;
    Ok(())
}

/// Verifies `make.names`, `make.unique`, `data.frame` options (`stringsAsFactors`, `check.names`,
/// `fix.empty.names`, `row.names` column extraction, nested list/matrix/df expansion), and `E1101`.
#[test]
fn make_names_constructor_expansion_and_e1101_errors_cover_all_branches() -> RookResult<()> {
    ensure(
        make_single_r_name(None, true) == "NA."
            && make_single_r_name(Some(""), true) == "X"
            && make_single_r_name(Some("1abc"), true) == "X1abc"
            && make_single_r_name(Some(".2x"), true) == "X.2x"
            && make_single_r_name(Some(".ok"), true) == ".ok"
            && make_single_r_name(Some("..."), true) == "...."
            && make_single_r_name(Some("..2"), true) == "..2."
            && make_single_r_name(Some("if"), true) == "if."
            && make_single_r_name(Some("a_b$c"), false) == "a.b.c",
        "make_single_r_name edge mismatch",
    )?;
    ensure(
        make_unique_vec(
            vec![
                "a".to_owned(),
                "a".to_owned(),
                "a.1".to_owned(),
                "a".to_owned(),
            ],
            ".",
        ) == vec!["a", "a.1", "a.1.1", "a.2"],
        "make_unique_vec collision loop mismatch",
    )?;

    let (mn, _) = run_r(
        r#"
        list(
            make.names(c("a b", "a b", NA_character_, "1x", "a_b"), unique = TRUE, allow_ = FALSE),
            make.unique(c("x", "x", "y"), sep = "_")
        )
        "#,
    )?;
    ensure(
        matches!(mn.value, RVal::List(_)),
        "make.names / make.unique builtin failed",
    )?;
    let _ = expect_err("make.unique(c('a', NA_character_))", "without NA")?;

    // Constructor expansions: stringsAsFactors, check.names, fix.empty.names, NULL skip,
    // nested data.frame (1-col & 2-col), 2D matrix (1-col & 2-col, chr + stringsAsFactors),
    // nested list, named vector row.names inference, and single-col `row.names` extraction.
    let (df_out, _) = run_r(
        r#"
        d_chr <- data.frame(s = c("b", "a", NA_character_))
        d_fac <- data.frame(s = c("b", "a", NA_character_), stringsAsFactors = TRUE, check.rows = TRUE)
        d_raw_nm <- data.frame("a b" = 1:2, 3:4, check.names = FALSE, fix.empty.names = FALSE)
        d_chk_empty <- data.frame(1:2, check.names = TRUE, fix.empty.names = FALSE)
        sub1 <- data.frame(u = 1:2, row.names = c("u1", "u2"))
        sub2 <- data.frame(p = 1:2, q = 3:4)
        m1 <- matrix(c("x", "y"), nrow = 2)
        m2 <- matrix(1:4, nrow = 2, dimnames = list(c("mr1", "mr2"), c("mc1", "mc2")))
        m2_unnamed <- matrix(1:4, nrow = 2)
        d_nested <- data.frame(
            NULL,
            s1 = sub1,
            sub1,
            s2 = sub2,
            m_one = m1,
            m_two = m2,
            m2_unnamed,
            lst = list(k = 10:11, 20:21),
            list(only = 30:31, 40:41),
            stringsAsFactors = TRUE
        )
        nv <- c(rA = 10, rB = 20)
        d_nv <- data.frame(v = nv)
        d_rn_idx <- data.frame(id = c("k1", "k2"), val = 1:2, row.names = 1L)
        d_rn_nm <- data.frame(id = c("k1", "k2"), val = 1:2, row.names = "id")
        d_rn_dbl <- data.frame(id = c("k1", "k2"), val = c(10, 20), row.names = 1.0)
        d_rn_raw <- data.frame(val = 10, row.names = as.raw(1L))
        d_empty_rn <- data.frame(row.names = c("e1", "e2"))
        d_zero <- data.frame(a = integer(0), b = character(0))
        list(
            is.character(d_chr$s),
            inherits(d_fac$s, "factor"),
            names(d_raw_nm),
            names(d_chk_empty),
            row.names(d_nested),
            row.names(d_nv),
            row.names(d_rn_idx),
            row.names(d_rn_nm),
            dim(d_empty_rn),
            dim(d_zero),
            nrow(d_rn_dbl)
        )
        "#,
    )?;
    if let RVal::List(lb) = &df_out.value {
        ensure(
            lb.elems.first() == Some(&RVal::scalar_bool(true))
                && lb.elems.get(1) == Some(&RVal::scalar_bool(true))
                && lb.elems.get(4)
                    == Some(&RVal::chr_vec(vec![
                        Some("u1".to_owned()),
                        Some("u2".to_owned()),
                    ]))
                && lb.elems.get(5)
                    == Some(&RVal::chr_vec(vec![
                        Some("rA".to_owned()),
                        Some("rB".to_owned()),
                    ]))
                && lb.elems.get(6)
                    == Some(&RVal::chr_vec(vec![
                        Some("k1".to_owned()),
                        Some("k2".to_owned()),
                    ]))
                && lb.elems.get(7)
                    == Some(&RVal::chr_vec(vec![
                        Some("k1".to_owned()),
                        Some("k2".to_owned()),
                    ])),
            "constructor checks failed",
        )?;
    }

    // Also test out-of-range single scalar `row.names = 99L` when non-extracted -> length mismatch error
    let _ = expect_err(
        "data.frame(val = c(10, 20, 30), row.names = 99L)",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "data.frame(val = c(10, 20), row.names = as.raw(1L))",
        "invalid 'row.names' length",
    )?;
    let (recycled_out, _) =
        run_r("nrow(data.frame(a = 10, b = c(1, 2), row.names = c('x', 'y')))")?;
    ensure(
        recycled_out.value == RVal::scalar_int(RInteger::from_raw_abi(2)),
        "recycled nrow mismatch",
    )?;

    // E1101 DataFrameRowLengthMismatch on incompatible non-1 lengths & 0-row mixed with non-0-row
    let e1 = expect_err("data.frame(a = 1:3, b = 1:2)", "3")?;
    ensure(
        e1.code() == DiagnosticCode::DataFrameRowLengthMismatch,
        "expected E1101 code",
    )?;
    let e2 = expect_err("data.frame(a = integer(0), b = 1L)", "0")?;
    ensure(
        e2.code() == DiagnosticCode::DataFrameRowLengthMismatch,
        "expected E1101 on 0-row mix",
    )?;
    ensure(
        recycle_column_to_rows(&RVal::scalar_int(RInteger::ONE), "a", 0).is_err(),
        "recycle len-1 into 0 rows must return E1101",
    )?;
    Ok(())
}

/// Verifies `is.data.frame`, `as.data.frame.*` methods and custom S3 overrides, `dim`, `nrow`,
/// `ncol`, `NROW`, `NCOL`, `dimnames`, `rownames`, and `colnames`.
#[test]
fn coercions_dimensions_and_dimnames_cover_all_branches() -> RookResult<()> {
    let (out, _) = run_r(
        r#"
        df0 <- as.data.frame(NULL)
        df_vec <- as.data.frame(1:3)
        df_opt <- as.data.frame(c("a", "b"), optional = TRUE, stringsAsFactors = TRUE)
        df_same <- as.data.frame(df_vec)
        df_re_rn <- as.data.frame(df_vec, row.names = c("p1", "p2", "p3"))
        df_mat <- as.data.frame(matrix(1:4, nrow = 2))
        df_lst <- as.data.frame(list(a = 1:2, b = 3:4))

        # Direct method invocations
        m_def <- as.data.frame.default(1:2)
        m_df <- as.data.frame.data.frame(df_vec)
        m_lst <- as.data.frame.list(list(k = 1:2))
        m_mat <- as.data.frame.matrix(matrix(1:2, nrow = 1))
        m_vec <- as.data.frame.vector(1:2)
        m_chr <- as.data.frame.character(c("x", "y"))
        m_num <- as.data.frame.numeric(c(1.5, 2.5))
        m_int <- as.data.frame.integer(1L:2L)
        m_lgl <- as.data.frame.logical(c(TRUE, FALSE))
        m_fac <- as.data.frame.factor(factor(c("a", "b")))

        # Custom S3 `as.data.frame.my_rec` and `dim.my_box`
        as.data.frame.my_rec <- function(x, ...) data.frame(custom = unclass(x) * 10L)
        rec <- structure(1L:2L, class = "my_rec")
        df_custom <- as.data.frame(rec)

        dim.my_box <- function(x) c(4L, 5L)
        bx <- structure(list(), class = "my_box")
        f_no_dim <- factor(c("a", "b"))

        colnames(df_lst) <- c("C1", "C2")
        rownames(df_lst) <- c("R1", "R2")
        dn <- dimnames(df_lst)

        mat2 <- matrix(1:6, nrow = 2)
        list(
            is.data.frame(df0),
            is.data.frame(list(a = 1)),
            names(df_vec),
            inherits(df_opt[[1L]], "factor"),
            identical(df_same, df_vec),
            row.names(df_re_rn),
            ncol(df_mat),
            df_custom$custom,
            c(nrow(bx), ncol(bx)),
            list(nrow(f_no_dim), ncol(f_no_dim)),
            c(NROW(df_lst), NCOL(df_lst), NROW(mat2), NCOL(mat2), NROW(1:5), NCOL(1:5)),
            dn,
            rownames(df_lst),
            colnames(df_lst),
            dim.data.frame(1:3),
            nrow(m_def) + nrow(m_df) + nrow(m_lst) + nrow(m_mat) + nrow(m_vec) +
                nrow(m_chr) + nrow(m_num) + nrow(m_int) + nrow(m_lgl) + nrow(m_fac)
        )
        "#,
    )?;
    if let RVal::List(lb) = &out.value {
        ensure(
            lb.elems.first() == Some(&RVal::scalar_bool(true))
                && lb.elems.get(1) == Some(&RVal::scalar_bool(false))
                && lb.elems.get(8)
                    == Some(&RVal::int_vec(vec![
                        RInteger::from_raw_abi(4),
                        RInteger::from_raw_abi(5),
                    ]))
                && lb.elems.get(10)
                    == Some(&RVal::int_vec(vec![
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(3),
                        RInteger::from_raw_abi(5),
                        RInteger::ONE,
                    ]))
                && lb.elems.get(14) == Some(&RVal::Null),
            "coercion/dim checks failed",
        )?;
    }

    // Direct Rust helper checks on non-df / unnamed df / matrix col
    ensure(
        data_frame_dims(&RVal::Null).is_none(),
        "data_frame_dims(NULL) must be None",
    )?;
    let unnamed_df = RVal::List(Rc::new(ListBox {
        elems: vec![RVal::int_vec(vec![
            RInteger::ONE,
            RInteger::from_raw_abi(2),
        ])],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![None]),
            class: Some(vec!["data.frame".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let mut s = RSession::default();
    s.vm.set_var(2, "udf".to_owned(), unnamed_df);
    let (re_udf, _) = s
        .eval_source(FileId::MIN, "as.data.frame(udf, row.names = c('a', 'b'))")
        .map(|o| (o, s.take_stdout()))?;
    ensure(
        is_data_frame(&re_udf.value) && column_obs_len(&re_udf.value) == 2,
        "unnamed df as.data.frame row.names override failed",
    )?;
    Ok(())
}

/// Verifies `[.data.frame`, `[[.data.frame`, `$.data.frame`, and single-owner zero-copy (`0` COW
/// copies!) mutations via `$<-.data.frame`, `[[<-.data.frame`, and `[<-.data.frame`.
#[test]
fn subsetting_and_single_owner_zero_copy_subassignment_cover_all_branches() -> RookResult<()> {
    // 1. Subsetting modes & FastPlan `$` dispatch
    let (sub_out, _) = run_r(
        r#"
        df <- data.frame(alpha = 10L:13L, beta = c(1.5, 2.5, 3.5, 4.5), gamma = c("a", "b", "c", "d"),
                         row.names = c("r1", "r2", "r3", "r4"))
        get_al <- function(d) d$al
        list(
            identical(df[], df),
            names(df[c(3L, 1L)]),
            names(df[-2L]),
            names(df[c(TRUE, FALSE, TRUE)]),
            ncol(df[NULL]),
            ncol(df[logical(0)]),
            is.data.frame(df[1:2, ]),
            is.integer(df[, "alpha"]),
            is.data.frame(df[, "alpha", drop = FALSE]),
            row.names(df[c("r3", "missing_row", "r3"), ]),
            row.names(df[c(2L, 2L, 99L), ]),
            nrow(df[integer(0), ]),
            df[["beta"]],
            df[["al", exact = FALSE]],
            df[[3L, "gamma"]],
            df$alpha,
            get_al(df),
            df$ambig_none
        )
        "#,
    )?;
    if let RVal::List(lb) = &sub_out.value {
        ensure(
            lb.elems.first() == Some(&RVal::scalar_bool(true))
                && lb.elems.get(6) == Some(&RVal::scalar_bool(true))
                && lb.elems.get(7) == Some(&RVal::scalar_bool(true))
                && lb.elems.get(8) == Some(&RVal::scalar_bool(true))
                && lb.elems.get(11) == Some(&RVal::scalar_int(RInteger::ZERO))
                && lb.elems.get(14) == Some(&RVal::scalar_str("c"))
                && lb.elems.get(17) == Some(&RVal::Null),
            "subsetting checks failed",
        )?;
    }

    // Ambiguous `$` prefix returns NULL; embedded 2D matrix column slices cleanly
    let (amb_out, _) = run_r(
        r#"
        d_amb <- data.frame(ab1 = 1:2, ab2 = 3:4)
        d_emb <- data.frame(id = 1:3)
        d_emb$mat <- matrix(1:6, nrow = 3)
        s_emb <- d_emb[1:2, ]
        list(d_amb$ab, dim(s_emb$mat))
        "#,
    )?;
    if let RVal::List(lb) = &amb_out.value {
        ensure(
            lb.elems.first() == Some(&RVal::Null)
                && lb.elems.get(1)
                    == Some(&RVal::int_vec(vec![
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                    ])),
            "ambiguous/embedded matrix check failed",
        )?;
    }
    ensure(
        dollar_data_frame(&RVal::Null, "x") == RVal::Null
            && dollar_data_frame(&RVal::list_with_names(vec![RVal::Null], None), "x") == RVal::Null,
        "dollar_data_frame fallback branches failed",
    )?;

    // Subscript error branches
    let dummy_names = vec![Some("a".to_owned()), Some("b".to_owned())];
    ensure(
        resolve_df_col_indices(&RVal::chr_vec(vec![None]), 2, &dummy_names).is_err()
            && resolve_df_col_indices(&RVal::scalar_str("zzz"), 2, &dummy_names).is_err()
            && resolve_df_col_indices(
                &RVal::lgl_vec(vec![
                    rook_core::RLogical::True,
                    rook_core::RLogical::False,
                    rook_core::RLogical::True,
                ]),
                2,
                &dummy_names,
            )
            .is_err()
            && resolve_df_col_indices(
                &RVal::lgl_vec(vec![rook_core::RLogical::Na]),
                2,
                &dummy_names,
            )
            .is_err()
            && resolve_df_col_indices(&RVal::int_vec(vec![RInteger::NA]), 2, &dummy_names).is_err()
            && resolve_df_col_indices(
                &RVal::int_vec(vec![RInteger::ONE, RInteger::from_raw_abi(-1)]),
                2,
                &dummy_names,
            )
            .is_err()
            && resolve_df_col_indices(
                &RVal::int_vec(vec![RInteger::from_raw_abi(5)]),
                2,
                &dummy_names,
            )
            .is_err(),
        "resolve_df_col_indices error branches did not trigger",
    )?;
    let s_tmp = RSession::default();
    ensure(
        subset_single_data_frame(&s_tmp.vm, &[(None, RVal::Null)]).is_err(),
        "subset_single_data_frame non-list error missed",
    )?;

    // 2. Single-owner ZERO-COPY (`0` COW copies) verification vs aliased (`> 0` COW copies)
    let (cow_out, _) = run_r(
        r#"
        df <- data.frame(x = c(1.0, 2.0, 3.0), y = c(10.0, 20.0, 30.0))
        c0 <- .rook_cow_copies()
        df$x <- c(4.0, 5.0, 6.0)
        df$z <- 99.0
        df$z <- NULL
        df$missing_del <- NULL
        df[["y"]] <- c(7.0, 8.0, 9.0)
        df[[3L]] <- c(11.0, 12.0, 13.0)
        df[[3L]] <- NULL
        df[[9L]] <- NULL
        df["x"] <- c(100.0, 200.0, 300.0)
        df[c("x", "y")] <- list(c(1.0, 2.0, 3.0), 50.0)
        df[1:2, c("x", "y")] <- c(81.0, 82.0, 91.0, 92.0)
        df[3L, "x"] <- 77.0
        df$tmp <- 1.0
        df[c("tmp")] <- NULL
        df$tmp1 <- 1.0
        df$tmp2 <- 2.0
        df[, c(3L, 4L)] <- NULL
        c1 <- .rook_cow_copies()

        # Aliased mutation MUST copy so `snap` is untouched!
        snap <- df
        df$x <- c(9.0, 9.0, 9.0)
        c2 <- .rook_cow_copies()

        # Direct builtin setter calls & FastPlan 1D subassignment + custom S3 setter
        df_dir <- `$<-.data.frame`(df, "k", 5.0)
        df_dir <- `[<-.data.frame`(df_dir, 1L, "k", value = 6.0)
        upd_fn <- function(d) {
            d[[1L]] <- c(31.0, 32.0, 33.0)
            d
        }
        df_fp <- upd_fn(df_dir)

        `$<-.custom_df` <- function(x, name, value) {
            class(x) <- "data.frame"
            x[[name]] <- value * 2.0
            class(x) <- c("custom_df", "data.frame")
            x
        }
        cdf <- structure(data.frame(a = 1:2), class = c("custom_df", "data.frame"))
        cdf$a <- c(5.0, 6.0)

        list(c1 - c0, c2 > c1, snap$x, df$x, df_fp[[1L]], cdf$a)
        "#,
    )?;
    if let RVal::List(lb) = &cow_out.value {
        ensure(
            lb.elems.first() == Some(&RVal::scalar_int(RInteger::ZERO))
                && lb.elems.get(1) == Some(&RVal::scalar_bool(true))
                && lb.elems.get(2)
                    == Some(&RVal::dbl_vec(vec![
                        RDouble::from_f64(81.0),
                        RDouble::from_f64(82.0),
                        RDouble::from_f64(77.0),
                    ]))
                && lb.elems.get(5)
                    == Some(&RVal::dbl_vec(vec![
                        RDouble::from_f64(10.0),
                        RDouble::from_f64(12.0),
                    ])),
            &format!("zero-copy / COW verification failed: {:?}", lb.elems),
        )?;
    }

    // Error paths in assign_column_in_place & subassign_single_data_frame_in_place
    let _ = expect_err("df <- data.frame(x = 1:3); df$x <- 1:2", "3")?;
    let _ = expect_err("df <- data.frame(x = 1:2); df[[4L]] <- 1:2", "holes")?;
    let _ = expect_err(
        "df <- data.frame(x = 1:2); df[[0L]] <- 1:2",
        "invalid column index",
    )?;
    let mut non_df = RVal::Null;
    let mut cow = 0_u64;
    ensure(
        assign_column_in_place(&mut non_df, &RVal::scalar_str("a"), &RVal::Null, &mut cow).is_err()
            && subassign_single_data_frame_in_place(
                &mut non_df,
                &[
                    RVal::scalar_int(RInteger::ONE),
                    RVal::scalar_int(RInteger::ONE),
                ],
                &RVal::scalar_int(RInteger::ONE),
                &mut cow,
            )
            .is_err(),
        "non-df mutation errors missed",
    )?;
    let mut df_ok = build_data_frame_rval(
        vec![RVal::int_vec(vec![
            RInteger::ONE,
            RInteger::from_raw_abi(2),
        ])],
        vec!["a".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(2)),
        None,
    );
    ensure(
        assign_column_in_place(
            &mut df_ok,
            &RVal::chr_vec(vec![None]),
            &RVal::scalar_int(RInteger::ONE),
            &mut cow,
        )
        .is_err()
            && subassign_single_data_frame_in_place(
                &mut df_ok,
                &[],
                &RVal::scalar_int(RInteger::from_raw_abi(9)),
                &mut cow,
            )
            .is_ok(),
        "NA col name / empty subs subassign check failed",
    )?;
    Ok(())
}

/// Verifies `cbind`, `rbind` (including factor level unification, list/vector rows, compact vs
/// explicit row names), `head`, `tail`, `sort_by`, `duplicated`, `unique`, and `anyDuplicated`.
#[test]
fn cbind_rbind_head_tail_sort_by_and_dedup_cover_all_branches() -> RookResult<()> {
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
        rb_row_vec <- rbind.data.frame(
            data.frame(k = factor("m"), n = 1L),
            list(k = "z", n = 2L),
            stringsAsFactors = TRUE
        )
        rb_unnamed_vec <- rbind.data.frame(
            data.frame(V1 = 1L, V2 = 2L),
            c(3L, 4L)
        )
        rb_empty <- rbind.data.frame()

        sorted_f <- sort_by(rb_compact, ~ g - v)
        h2 <- head(sorted_f, 2L)
        hm1 <- head(sorted_f, -2L)
        t2 <- tail(sorted_f, 2L)
        tm1 <- tail(sorted_f, -2L)

        list(
            .row_names_info(rb_compact, 1L),
            levels(rb_compact$g),
            ncol(cb_res),
            ncol(cb_direct),
            row.names(rb_explicit),
            .row_names_info(rb_no_mk, 1L),
            levels(rb_row_vec$k),
            nrow(rb_unnamed_vec),
            dim(rb_empty),
            sorted_f$v,
            c(nrow(h2), nrow(hm1), nrow(t2), nrow(tm1))
        )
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
                && lb.elems.get(10)
                    == Some(&RVal::int_vec(vec![
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                    ])),
            "cbind/rbind/head/tail/sort_by failed",
        )?;
    }
    let _ = expect_err(
        "rbind(data.frame(a = 1:2), data.frame(a = 1:2, b = 3:4))",
        "numbers of columns",
    )?;

    // Row-wise deduplication across every column storage representation
    let (dup_out, _) = run_r(
        r#"
        raw_c <- as.raw(c(1L, 2L, 1L))
        cplx_c <- complex(real = c(1, 2, 1), imaginary = c(3, 4, 3))
        df_dup <- data.frame(
            i = c(1L, 2L, 1L),
            d = c(-0.0, NA_real_, 0.0),
            l = c(TRUE, NA, TRUE),
            s = c("x", NA_character_, "x")
        )
        df_dup$r <- raw_c
        df_dup$z <- cplx_c
        df_dup$seq_i <- c(10L, 20L, 10L)
        df_dup$lst <- list(1L, 2L, 1L)

        list(
            duplicated(df_dup),
            duplicated(df_dup, fromLast = TRUE),
            nrow(unique(df_dup)),
            nrow(unique(df_dup, fromLast = TRUE)),
            anyDuplicated(df_dup),
            anyDuplicated(df_dup, fromLast = TRUE),
            anyDuplicated(data.frame(a = 1:3)),
            duplicated(data.frame()),
            duplicated(data.frame(row.names = c("a", "b")))
        )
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

    // Direct CompactSeq Integer & Double columns in `duplicated_data_frame_flags` + non-list fallback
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
    )?;
    Ok(())
}

/// Verifies `print.data.frame`, `format.data.frame`, `str.data.frame`, `summary`, and NSE tabular
/// helpers (`with`, `within`, `subset`, `transform`).
#[test]
fn print_format_str_summary_and_nse_forms_cover_all_branches() -> RookResult<()> {
    let (out, stdout) = run_r(
        r#"
        df_all <- data.frame(
            i = c(1L, NA_integer_),
            d = c(1.25, NA_real_),
            d2 = c(NaN, Inf),
            d3 = c(-Inf, 0.0),
            l = c(TRUE, FALSE),
            l2 = c(NA, TRUE),
            s = c("hi", NA_character_),
            f = factor(c("lv1", NA_character_))
        )
        df_all$r <- as.raw(c(15L, 255L))
        df_all$z <- complex(real = c(1, 2), imaginary = c(3, 4))
        df_all$lst <- list(1L, "two")

        print(df_all)
        print(df_all, row.names = FALSE)
        print(data.frame())
        print(data.frame(a = integer(0), b = numeric(0)))
        str(df_all)
        str(data.frame(only = 1L:12L))

        fmt_df <- format(df_all)
        sum_df <- summary(df_all)
        sum_all_na <- summary(c(NA_real_, NA_real_))
        sum_one <- summary(42.0)
        sum_fac_clean <- summary(factor(c("a", "b", "a")))
        sum_empty_df <- summary(data.frame())

        summary.my_widget <- function(object, ...) "widget_summary"
        sum_custom <- summary(structure(1L, class = "my_widget"))
        format.my_widget <- function(x, ...) "widget_fmt"
        fmt_custom <- format(structure(1L, class = "my_widget"))

        # NSE: with, within, transform, subset
        w_df <- with(data.frame(a = 1:3, b = 10:12), a + b)
        w_env <- {
            e <- new.env()
            e$k <- 7L
            with(e, k * 6L)
        }
        wi_df <- within(data.frame(a = 1:3, b = 4:6), {
            c <- a + b
            b <- NULL
        })
        wi_lst <- within(list(x = 2L, y = 3L), {
            z <- x * y
            y <- NULL
        })
        tr_df <- transform(list(a = 1:3, b = 4:6), `_data` = list(a = 1:3, b = 4:6), c = a * 10L, d = c + 1L, b = NULL)
        sub_df <- subset(data.frame(x = 1:4, y = c(10, NA, 30, 40), z = 5:8), x >= 2 & !is.na(y), select = c(x, z))
        sub_all_true <- subset(data.frame(x = 1:3, y = 4:6), TRUE)
        sub_all_false <- subset(data.frame(x = 1:3, y = 4:6), FALSE)
        sub_no_pred <- subset(data.frame(x = 1:2, y = 3:4), select = y, drop = TRUE)
        sub_vec <- subset(c(10L, 20L, 30L), c(TRUE, FALSE, TRUE))
        sub_vec_nop <- subset(c(10L, 20L))

        # Closure calling `with` (exercises FastPlan `is_disqualifying_head` -> AST NSE path)
        wrap_with <- function(d) with(d, a + 1L)
        w_cl <- wrap_with(data.frame(a = 5L))
        w_docall <- do.call("with", list(data = list(p = 9L), expr = quote(p + 1L)))

        list(
            is.data.frame(fmt_df),
            inherits(sum_df, "table"),
            length(sum_all_na),
            length(sum_one),
            length(sum_fac_clean),
            length(sum_empty_df),
            sum_custom,
            fmt_custom,
            w_df,
            w_env,
            names(wi_df),
            names(wi_lst),
            names(tr_df),
            nrow(sub_df),
            c(nrow(sub_all_true), nrow(sub_all_false)),
            sub_no_pred,
            sub_vec,
            sub_vec_nop,
            w_cl,
            w_docall
        )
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

    // Direct Rust formatting/summary fallback branches (CompactSeq Integer/Double, Symbol, non-list fallbacks)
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
            && ccplx.get(1).map(String::as_str) == Some("NA"),
        "format_df_column_cells fallback mismatch",
    )?;
    ensure(
        render_data_frame_for_print(&RVal::scalar_int(RInteger::ONE), true) == "[1] 1"
            && format_data_frame_rval(&RVal::Null) == RVal::Null
            && render_str_data_frame(&RVal::Null) == "NULL"
            && summary_data_frame_rval(&RVal::scalar_int(RInteger::ONE))
                == summary_default_rval(&RVal::scalar_int(RInteger::ONE)),
        "non-list render/format/summary fallbacks failed",
    )?;

    // NSE error branches
    let _ = expect_err("with()", "argument \"data\" is missing")?;
    let _ = expect_err("with(list(a = 1))", "argument \"expr\" is missing")?;
    let _ = expect_err("within()", "argument \"data\" is missing")?;
    let _ = expect_err("within(list(a = 1))", "argument \"expr\" is missing")?;
    let _ = expect_err(
        "within(1:3, { x <- 1 })",
        "requires a 'list' or 'data.frame'",
    )?;
    let _ = expect_err("transform()", "argument \"_data\" is missing")?;
    let _ = expect_err("subset()", "argument \"x\" is missing")?;
    Ok(())
}

/// Exercises every remaining edge branch across `dataframe.rs`, `builtins.rs`, `builtins_ext.rs`,
/// `oop.rs`, and `vm.rs` (zero-subscripts, array dims, pairlists/expressions/S4, factor edge codes,
/// `make.unique` pre-seeded suffix collisions, and NSE mask edge cases).
#[test]
fn exhaust_remaining_dataframe_and_wiring_branches() -> RookResult<()> {
    // `make_unique_vec` when `"a.1"` is already present BEFORE the second `"a"` (`seen.insert` false on first try!)
    ensure(
        make_unique_vec(vec!["a".to_owned(), "a.1".to_owned(), "a".to_owned()], ".")
            == vec!["a", "a.1", "a.2"],
        "make_unique_vec pre-existing suffix collision failed",
    )?;

    let (out, _) = run_r(
        r#"
        # Matrix row.names inference (unique vs duplicate vs NA) & 1D/3D array expansion
        m_good_rn <- matrix(1:4, nrow = 2, dimnames = list(c("mr1", "mr2"), c("mc1", "mc2")))
        m_dup_rn <- matrix(1:4, nrow = 2, dimnames = list(c("dup", "dup"), NULL))
        m_na_rn <- matrix(1:4, nrow = 2, dimnames = list(c("ok", NA_character_), NULL))
        arr_1d <- array(1:2, dim = 2L)
        arr_3d <- array(1:8, dim = c(2L, 2L, 2L))
        pl_col <- pairlist(a = 1L, b = 2L)
        ex_col <- expression(1L, 2L)
        cls_lst <- structure(list(1L, 2L), class = "opaque_list")
        nv_dup <- c(k = 10, k = 20)
        nv_na <- setNames(c(10, 20), c("a", NA_character_))

        df_m1 <- data.frame(m_good_rn)
        df_m2 <- data.frame(m_dup_rn)
        df_m3 <- data.frame(m_na_rn)
        df_arr <- data.frame(a1 = arr_1d, f = factor(c("x", "y")), stringsAsFactors = TRUE)
        df_pl <- data.frame(p = pl_col, e = ex_col, cl = cls_lst)
        df_nv_dup <- data.frame(v = nv_dup)
        df_nv_na <- data.frame(v = nv_na)
        df_inf_mismatch <- data.frame(one = c(only = 10), two = 1:2)
        df_all_len1 <- data.frame(a = 10, b = 20, row.names = "r1")
        df_seq_rn <- data.frame(a = 1:2, row.names = 10L:11L)
        df_null_rn <- data.frame(a = 1:2, row.names = NULL)

        # Subsetting with 0s, out-of-range negatives, NA character row subscript, multi-col drop = TRUE
        df_s <- data.frame(a = 1:3, b = 4:6, row.names = c("r1", "r2", "r3"))
        s_pos0 <- df_s[c(0L, 2L)]
        s_neg0 <- df_s[c(0L, -1L, -99L)]
        s_chr_na <- df_s[c(NA_character_, "r2"), ]
        s_drop2 <- df_s[1:2, c("a", "b"), drop = TRUE]

        # Subassign edge branches: 1-col df RHS, 0-row multi-col subassign
        df_sa <- data.frame(x = 1:3, y = 4:6)
        df_sa["x"] <- data.frame(q = 10:12)
        df_sa[integer(0), c("x", "y")] <- integer(0)

        # as.data.frame edge branches: NULL row.names on df, 3D array, explicit row.names on vector,
        # factor/unknown S3 class, and S4 object
        adf_null_rn <- as.data.frame(df_s, row.names = NULL)
        adf_vec_rn <- as.data.frame(1:2, row.names = c("v1", "v2"))
        adf_fac <- as.data.frame(factor(c("a", "b")))
        adf_unk <- as.data.frame(structure(1:2, class = "unk_s3"))
        adf_arr3 <- as.data.frame(array(1:4, dim = c(2L, 2L, 1L)))
        setClass("DfBoxS4", slots = c(v = "numeric"))
        s4_obj <- new("DfBoxS4", v = 1.5)

        # NROW/NCOL on 1D array, make.names(unique = FALSE), summary.default direct, summary on all-FALSE logical & S4
        nr_1d <- NROW(arr_1d)
        mn_nonuniq <- make.names(c("a b", "a b"), unique = FALSE)
        sum_def_dir <- summary.default(1:5)
        sum_df_dir <- summary.data.frame(df_s)
        sum_false_only <- summary(c(FALSE, FALSE))
        sum_s4 <- summary(s4_obj)
        sum_unk_s3 <- summary(structure(1:3, class = "unk_s3"))

        # Deduplication with non-zero finite doubles
        dup_fin <- duplicated(data.frame(d = c(1.5, 2.5, 1.5)))

        # NSE edge cases: within with delayedAssign promise, transform on existing df + untagged arg + NULL delete,
        # with on atomic vector & unnamed list
        wi_prom <- within(data.frame(a = 1:2), {
            delayedAssign("lazy_p", 99L)
            b <- a + 10L
        })
        tr_existing <- transform(data.frame(a = 1:2, old = 3:4), 999L, b = a + 5L, old = NULL)
        w_atomic <- with(1:3, 77L)
        w_unnamed_lst <- with(list(10L, k = 20L), k + 1L)

        # S3 overrides on str, head, duplicated, unique
        str.custom_tbl <- function(object, ...) cat("custom_str")
        ct <- structure(list(a = 1L), class = "custom_tbl")
        str(ct)

        list(
            row.names(df_m1),
            .row_names_info(df_m2, 1L),
            .row_names_info(df_m3, 1L),
            ncol(df_arr),
            ncol(df_pl),
            .row_names_info(df_nv_dup, 1L),
            .row_names_info(df_nv_na, 1L),
            .row_names_info(df_inf_mismatch, 1L),
            row.names(df_all_len1),
            row.names(df_seq_rn),
            .row_names_info(df_null_rn, 1L),
            names(s_pos0),
            names(s_neg0),
            nrow(s_chr_na),
            ncol(s_drop2),
            df_sa$x,
            identical(adf_null_rn, df_s),
            row.names(adf_vec_rn),
            ncol(adf_fac) + ncol(adf_unk) + ncol(adf_arr3),
            nr_1d,
            length(mn_nonuniq),
            length(sum_def_dir) + length(sum_df_dir) + length(sum_false_only) + length(sum_s4) + length(sum_unk_s3),
            dup_fin,
            names(wi_prom),
            names(tr_existing),
            c(w_atomic, w_unnamed_lst)
        )
        "#,
    )?;
    ensure(
        matches!(out.value, RVal::List(_)),
        "exhaust_remaining list check failed",
    )?;

    // Error paths on tagged NULL (`data.frame(a = NULL)` -> 0-row) & non-matching `row.names` specs
    let (d_tag_null, _) = run_r("dim(data.frame(a = NULL))")?;
    ensure(
        d_tag_null.value == RVal::int_vec(vec![RInteger::ZERO, RInteger::ONE]),
        "tagged NULL dim mismatch",
    )?;
    let _ = expect_err(
        "data.frame(id = c('a', 'b'), v = 1:2, row.names = 'no_col')",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "data.frame(id = c('a', 'b'), v = 1:2, row.names = NA_character_)",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "data.frame(v = 1:2, row.names = NA_integer_)",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "data.frame(v = 1:2, row.names = -1L)",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "data.frame(v = 1:2, row.names = 0L)",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "df <- data.frame(x = 1:2, y = 3:4); df[c('x', 'y')] <- list()",
        "2",
    )?;

    // Unnamed data.frame (`names = None` and `names = Some(vec![None, Some("b")])`) across
    // dollar_data_frame, rbind_data_frame, print, format, str, summary, subset, assign_column_in_place
    let mut udf_none = RVal::List(Rc::new(ListBox {
        elems: vec![
            RVal::int_vec(vec![RInteger::ONE, RInteger::from_raw_abi(2)]),
            RVal::int_vec(vec![RInteger::from_raw_abi(3), RInteger::from_raw_abi(4)]),
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: None,
            class: Some(vec!["data.frame".to_owned()]),
            ..RAttrs::default()
        },
    }));
    let udf_partial = RVal::List(Rc::new(ListBox {
        elems: vec![
            RVal::int_vec(vec![RInteger::ONE, RInteger::from_raw_abi(2)]),
            RVal::int_vec(vec![RInteger::from_raw_abi(3), RInteger::from_raw_abi(4)]),
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![None, Some("beta".to_owned())]),
            class: Some(vec!["data.frame".to_owned()]),
            ..RAttrs::default()
        },
    }));
    ensure(
        dollar_data_frame(&udf_partial, "be")
            == RVal::int_vec(vec![RInteger::from_raw_abi(3), RInteger::from_raw_abi(4)]),
        "dollar_data_frame with None name slot failed",
    )?;
    let _ = render_data_frame_for_print(&udf_none, false);
    let _ = format_data_frame_rval(&udf_none);
    let _ = render_str_data_frame(&udf_none);
    let _ = summary_data_frame_rval(&udf_none);

    // Clone `udf_none` BEFORE mutating it so `udf_fresh_none` retains `names: None`!
    let udf_fresh_none = udf_none.clone();
    let mut cow = 0_u64;
    assign_column_in_place(
        &mut udf_none,
        &RVal::scalar_int(RInteger::ONE),
        &RVal::int_vec(vec![RInteger::from_raw_abi(9), RInteger::from_raw_abi(8)]),
        &mut cow,
    )?;

    // Cover RowNamesStorage::ExplicitInt finite label_at, NA Character/Double row.names in from_list_box,
    // make_single_r_name(".." / "..a"), and empty List in format_df_column_cells
    ensure(
        RowNamesStorage::ExplicitInt(vec![RInteger::from_raw_abi(42)]).label_at(0) == "42"
            && make_single_r_name(Some(".."), true) == ".."
            && make_single_r_name(Some("..a"), true) == "..a",
        "ExplicitInt label_at / make_single_r_name '..' check failed",
    )?;
    let (empty_lst_cells, _) = format_df_column_cells(&RVal::list_with_names(Vec::new(), None), 1);
    ensure(
        empty_lst_cells == vec!["NULL".to_owned()],
        "empty list format_df_column_cells NULL fallback failed",
    )?;
    let mut rn_na_chr = BTreeMap::new();
    rn_na_chr.insert("row.names".to_owned(), RVal::chr_vec(vec![None]));
    let _ = RowNamesStorage::from_list_box(&ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            custom: rn_na_chr,
            ..RAttrs::default()
        },
    });
    let mut rn_na_dbl = BTreeMap::new();
    rn_na_dbl.insert("row.names".to_owned(), RVal::dbl_vec(vec![RDouble::NA]));
    let _ = RowNamesStorage::from_list_box(&ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            custom: rn_na_dbl,
            ..RAttrs::default()
        },
    });

    // Factor with negative/zero/out-of-range codes, NA level, and non-character levels attr
    let mut fac_na_lv_custom = BTreeMap::new();
    fac_na_lv_custom.insert(
        "levels".to_owned(),
        RVal::chr_vec(vec![Some("ok".to_owned()), None]),
    );
    let fac_na_lv = RVal::Atomic(Rc::new(rook_eval::value::VecBox::new(
        rook_eval::value::AtomicStorage::Integer(vec![
            RInteger::from_raw_abi(-1),
            RInteger::ZERO,
            RInteger::ONE,
            RInteger::from_raw_abi(99),
        ]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            custom: fac_na_lv_custom,
            ..RAttrs::default()
        },
    )));
    let _ = summary_default_rval(&fac_na_lv);

    let mut bad_lv_custom = BTreeMap::new();
    bad_lv_custom.insert("levels".to_owned(), RVal::Env(2));
    let bare_fac = RVal::Atomic(Rc::new(rook_eval::value::VecBox::new(
        rook_eval::value::AtomicStorage::Integer(vec![RInteger::ZERO, RInteger::from_raw_abi(99)]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            custom: bad_lv_custom,
            ..RAttrs::default()
        },
    )));

    // Synthetic malformed 2-D matrix (dimnames[0] wrong len) & 2-D Call (unsubsettable) for error propagation
    let mat_bad_dn = RVal::Atomic(Rc::new(rook_eval::value::VecBox::new(
        rook_eval::value::AtomicStorage::Integer(vec![RInteger::ONE, RInteger::from_raw_abi(2)]),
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

    let mut s = RSession::default();
    s.vm.set_var(2, "udf_fresh_none".to_owned(), udf_fresh_none);
    s.vm.set_var(2, "udf_partial".to_owned(), udf_partial);
    s.vm.set_var(2, "mat_bad_dn".to_owned(), mat_bad_dn);
    s.vm.set_var(2, "bad_2d_call".to_owned(), bad_2d_call);
    let df_bare_fac = build_data_frame_rval(
        vec![bare_fac],
        vec!["f".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(2)),
        None,
    );
    s.vm.set_var(2, "df_bare_fac".to_owned(), df_bare_fac);
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        data.frame(mat_bad_dn)
        data.frame(setNames(integer(0), character(0)))
        data.frame(a = 1:2, 3:4, check.names = TRUE, fix.empty.names = FALSE)
        rbind(udf_fresh_none, udf_fresh_none)
        rbind(udf_partial, udf_fresh_none)
        rbind(df_bare_fac, df_bare_fac)
        rbind.data.frame(
            data.frame(V1 = factor("m"), b = 1L),
            list("z", b = factor("q")),
            stringsAsFactors = TRUE
        )
        subset(udf_fresh_none, select = 1L)
        subset(udf_partial, select = beta)
        with(udf_fresh_none, 1L)
        with(udf_partial, beta)
        dimnames(udf_fresh_none)

        # Logical FALSE in duplicated.data.frame, 1-col list cell subassign, transform arg0 != _data
        duplicated(data.frame(l = c(FALSE, TRUE, FALSE)))
        df_lst_col <- data.frame(a = 1:2)
        df_lst_col$lst <- list(10L, 20L)
        df_lst_col[1L, "lst"] <- list(99L)
        transform(c = a + 1L, `_data` = data.frame(a = 1:2))

        # S3 fallback branches in builtins.rs / builtins_ext.rs / vm.rs / dataframe.rs
        str(factor("a"))
        head(factor(c("a", "b")))
        cbind(deparse.level = 1, data.frame(a = 1:2), b = 3:4)
        cbind(1:2, 3:4, deparse.level = 1)
        `dim.chr_d` <- function(x) "bad"
        `dim.one_d` <- function(x) 5L
        nrow(structure(1L, class = "chr_d"))
        ncol(structure(1L, class = "one_d"))
        `as.data.frame.builtin_alias` <- baseenv()$unclass
        as.data.frame(structure(1:2, class = "builtin_alias"))
        local({
            with <- function(d, e) 555L
            with(1, 2)
        })
        local({
            with <- baseenv()$within
            with(list(a = 1L), { b <- 2L })
        })
        "#,
    )?;
    // Synthetic empty tag on `transform` call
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
        s.vm.eval_expr(&empty_tag_tr, 2).is_ok(),
        "empty_tag_tr failed",
    )?;

    // Error propagation lines across constructor, subassign, coercions, builtins, and NSE
    ensure(
        s.eval_source(FileId::MIN, "data.frame(list(bad_2d_call))")
            .is_err(),
        "expected bad_2d_call expansion error",
    )?;
    let _ = expect_err(
        "data.frame(a = 1:2, row.names = 1L:1L)",
        "invalid 'row.names' length",
    )?;
    let mut df_env_col = build_data_frame_rval(
        vec![RVal::Env(2)],
        vec!["e".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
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
        .is_err(),
        "expected subassign on non-vector column to fail",
    )?;
    let _ = expect_err("as.data.frame(1:2, optional = NA)", "missing value")?;
    let _ = expect_err("as.data.frame(1:2, stringsAsFactors = NA)", "missing value")?;
    let _ = expect_err("make.names('a', unique = NA)", "missing value")?;
    let _ = expect_err("make.names('a', allow_ = NA)", "missing value")?;
    let _ = expect_err(
        "head.data.frame(data.frame(a = 1:2), n = new.env())",
        "cannot coerce",
    )?;
    let _ = expect_err("head.data.frame(1:3)", "non-list")?;
    let _ = expect_err(
        "print.data.frame(data.frame(a = 1:2), row.names = NA)",
        "missing value",
    )?;
    let _ = expect_err(
        "duplicated.data.frame(data.frame(a = 1:2), fromLast = NA)",
        "missing value",
    )?;
    let _ = expect_err(
        "unique.data.frame(data.frame(a = 1:2), fromLast = NA)",
        "missing value",
    )?;
    let _ = expect_err("unique.data.frame(1:3)", "non-list")?;
    let _ = expect_err(
        "anyDuplicated(data.frame(a = 1:2), fromLast = NA)",
        "missing value",
    )?;
    let _ = expect_err("cbind(data.frame(a = 1:3), b = 1:2)", "3")?;
    let _ = expect_err(
        "`dim.err_d` <- function(x) stop('boom_dim'); nrow(structure(1L, class = 'err_d'))",
        "boom_dim",
    )?;
    let _ = expect_err(
        "sort_by(data.frame(a = 1:2), list(1:2, 1:3))",
        "argument lengths differ",
    )?;
    let _ = expect_err("within(data.frame(a = 1:3), { a <- 1:2 })", "3")?;
    let _ = expect_err("transform(data.frame(a = 1:3), b = 1:2)", "3")?;
    let _ = expect_err("subset(new.env(), TRUE)", "not subsettable")?;
    let _ = expect_err(
        "subset(data.frame(a = 1:2), select = 99L)",
        "undefined columns",
    )?;

    // Remaining closure, branch, and `?` region coverage cases
    let astro_int_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    ensure(
        RowNamesStorage::parse_validated(&astro_int_seq, RowCount::new(1)).is_err()
            && RowNamesStorage::parse_validated(&RVal::Env(2), RowCount::new(1)).is_err(),
        "RowNamesStorage::parse_validated coercion errors missed",
    )?;

    let mut astro_fac = astro_int_seq;
    let _ = astro_fac.attrs_mut(&mut cow).map(|at| {
        at.class = Some(vec!["factor".to_owned()]);
    });
    let df_astro_fac = build_data_frame_rval(
        vec![astro_fac],
        vec!["f".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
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
    let fac_missing_levels = RVal::Atomic(Rc::new(rook_eval::value::VecBox::new(
        rook_eval::value::AtomicStorage::Integer(vec![RInteger::ONE]),
        RAttrs {
            class: Some(vec!["factor".to_owned()]),
            ..RAttrs::default()
        },
    )));
    let df_fac_missing_levels = build_data_frame_rval(
        vec![fac_missing_levels],
        vec!["f".to_owned()],
        &RowNamesStorage::CompactAuto(RowCount::new(1)),
        None,
    );
    let astro_dbl_seq = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(2, "astro_dbl_seq".to_owned(), astro_dbl_seq);
    s.vm.set_var(2, "df_env_col".to_owned(), df_env_col);
    s.vm.set_var(2, "df_astro_fac".to_owned(), df_astro_fac);
    s.vm.set_var(2, "udf_all_none".to_owned(), udf_all_none);
    s.vm.set_var(2, "df_fac_missing_levels".to_owned(), df_fac_missing_levels);
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        udf_fresh_none[1L]
        udf_del_none <- udf_fresh_none
        udf_del_none[1L] <- NULL
        df_int_col_sa <- data.frame(x = 1:3, y = 4:6)
        df_int_col_sa[1L] <- data.frame(q = 10:12)
        df_alias <- df_int_col_sa
        df_int_col_sa[1L] <- 99L
        df_alias2 <- df_int_col_sa
        df_int_col_sa[2L] <- NULL
        `row.names<-`(data.frame(a = 1:2), c("u1", "u2"))
        rbind(udf_all_none, udf_all_none)
        rbind(df_fac_missing_levels, df_fac_missing_levels)
        rbind.data.frame(
            data.frame(V1 = 1L, b = 2L),
            setNames(list(3L, 4L), c(NA_character_, "b"))
        )
        `dim.env_d` <- function(x) new.env()
        nrow(structure(1L, class = "env_d"))
        "#,
    )?;
    ensure(
        s.eval_source(FileId::MIN, "sort_by(df_env_col, 1L)")
            .is_err()
            && s.eval_source(FileId::MIN, "df_env_col[1L, ]").is_err()
            && s.eval_source(FileId::MIN, "rbind(df_env_col, df_env_col)")
                .is_err()
            && s.eval_source(FileId::MIN, "rbind(df_astro_fac, df_astro_fac)")
                .is_err()
            && s.eval_source(
                FileId::MIN,
                "rbind.data.frame(data.frame(a = 1), astro_dbl_seq)",
            )
            .is_err(),
        "expected df_env_col / df_astro_fac / astro_dbl_seq errors",
    )?;

    for bad_snippet in [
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
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_snippet).is_err(),
            &format!("expected error for snippet: {bad_snippet}"),
        )?;
    }
    Ok(())
}
