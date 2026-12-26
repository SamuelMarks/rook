// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tests for `RowNamesStorage`, `make.names`, `data.frame` construction, coercions, subsetting, and zero-copy COW.

use super::{expect_err, expect_errs, run_r};
use rook_core::{FileId, RDouble, RInteger, RLogical};
use rook_error::{DiagnosticCode, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::dataframe::{
    RowCount, RowNamesStorage, assign_column_in_place, build_data_frame_rval, column_obs_len,
    data_frame_dims, dollar_data_frame, is_data_frame, make_single_r_name, make_unique_vec,
    recycle_column_to_rows, resolve_df_col_indices, subassign_single_data_frame_in_place,
    subset_single_data_frame,
};
use rook_eval::value::{ListBox, RAttrs, RVal};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Verifies `O(1)` million-row `CompactAuto` metadata, `.row_names_info`, `row.names`, and `row.names<-` in R.
///
/// # Returns
/// `Ok(())` when million-row and `row.names` R evaluations pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_row_names_r_roundtrips() -> RookResult<()> {
    let z = RowCount::default();
    ensure(
        z == RowCount::ZERO && z.get() == 0,
        "RowCount::ZERO mismatch",
    )?;

    let (out, _) = run_r(
        r"
        big <- data.frame(id = 1L:1000000L)
        c(nrow(big), ncol(big), .row_names_info(big, 1L), .row_names_info(big, 2L), length(.row_names_info(big, 0L)))
        ",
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

    let (out2, _) = run_r(
        r#"
        df <- data.frame(x = c(10, 20, 30))
        rn0 <- row.names(df)
        row.names(df) <- c(101L, 102L, 103L)
        i_int <- .row_names_info(df, 1L); rn_int <- row.names(df)
        row.names(df) <- 201L:203L; rn_seq <- row.names(df)
        rownames(df) <- c("r1", "r2", "r3")
        i_chr <- .row_names_info(df, 1L); rn_chr <- rownames(df)
        row.names(df) <- NULL; i_reset <- .row_names_info(df, 1L)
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
    Ok(())
}

/// Error cases for `row.names<-` on non-data.frame, mismatched lengths, `NA`, and duplicates.
const ROWNAMES_ASSIGN_ERR_CASES: &[(&str, &str)] = &[
    (
        "x <- 1:3; row.names(x) <- c('a', 'b', 'c')",
        "non-data.frame",
    ),
    (
        "df <- data.frame(a = 1:3); row.names(df) <- 1:2",
        "invalid 'row.names' length",
    ),
    (
        "df <- data.frame(a = 1:2); row.names(df) <- c(1L, NA_integer_)",
        "missing values",
    ),
    (
        "df <- data.frame(a = 1:2); row.names(df) <- c(5L, 5L)",
        "duplicate 'row.names'",
    ),
    (
        "df <- data.frame(a = 1:3); row.names(df) <- c('a', 'b')",
        "invalid 'row.names' length",
    ),
    (
        "df <- data.frame(a = 1:2); row.names(df) <- c('a', NA_character_)",
        "missing values",
    ),
    (
        "df <- data.frame(a = 1:2); row.names(df) <- c('dup', 'dup')",
        "duplicate 'row.names'",
    ),
];

/// Verifies `RowNamesStorage::from_list_box` edge cases and `row.names<-` validation errors.
///
/// # Returns
/// `Ok(())` when all `RowNamesStorage` unit and error branches pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_row_names_storage_decode_and_errors() -> RookResult<()> {
    let lb_pos = ListBox {
        elems: vec![RVal::int_vec(vec![
            RInteger::ONE,
            RInteger::from_raw_abi(2),
        ])],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            class: Some(vec!["data.frame".to_owned()]),
            custom: BTreeMap::from([(
                "row.names".to_owned(),
                RVal::int_vec(vec![RInteger::NA, RInteger::from_raw_abi(2)]),
            )]),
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

    let lb_dbl = ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            custom: BTreeMap::from([(
                "row.names".to_owned(),
                RVal::dbl_vec(vec![RDouble::ONE, RDouble::from_f64(2.0)]),
            )]),
            ..RAttrs::default()
        },
    };
    let lb_env = ListBox {
        elems: vec![RVal::int_vec(vec![RInteger::ONE])],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            custom: BTreeMap::from([("row.names".to_owned(), RVal::Env(2))]),
            ..RAttrs::default()
        },
    };
    let rn_na_int = RowNamesStorage::ExplicitInt(vec![RInteger::NA]);
    ensure(
        RowNamesStorage::from_list_box(&lb_dbl).row_count().get() == 2
            && RowNamesStorage::from_list_box(&lb_env)
                == RowNamesStorage::CompactAuto(RowCount::new(1))
            && rn_na_int.label_at(0) == "NA"
            && rn_na_int.label_at(9) == "NA",
        "RowNamesStorage fallback decode or label_at mismatch",
    )?;
    expect_errs(ROWNAMES_ASSIGN_ERR_CASES)
}

/// Verifies `RowCount`, `RowNamesStorage`, `O(1)` million-row construction, `.row_names_info`, and `row.names<-`.
///
/// # Returns
/// `Ok(())` when all `RowNamesStorage` branches pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn row_names_storage_compact_million_rows_and_validators_cover_all_branches() -> RookResult<()> {
    verify_row_names_r_roundtrips()?;
    verify_row_names_storage_decode_and_errors()
}

/// Verifies `make_single_r_name`, `make_unique_vec`, `make.names`, `make.unique`, and `E1101` length errors.
///
/// # Returns
/// `Ok(())` when name sanitization and `E1101` checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_make_names_and_e1101_errors() -> RookResult<()> {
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
    let _ = expect_err(
        "data.frame(val = c(10, 20, 30), row.names = 99L)",
        "invalid 'row.names' length",
    )?;
    let _ = expect_err(
        "data.frame(val = c(10, 20), row.names = as.raw(1L))",
        "invalid 'row.names' length",
    )?;

    let e1 = expect_err("data.frame(a = 1:3, b = 1:2)", "3")?;
    let e2 = expect_err("data.frame(a = integer(0), b = 1L)", "0")?;
    ensure(
        e1.code() == DiagnosticCode::DataFrameRowLengthMismatch
            && e2.code() == DiagnosticCode::DataFrameRowLengthMismatch
            && recycle_column_to_rows(&RVal::scalar_int(RInteger::ONE), "a", 0).is_err(),
        "expected E1101 DataFrameRowLengthMismatch",
    )
}

/// Verifies `data.frame` constructor options, nested list/matrix/df expansion, and `E1101` errors.
///
/// # Returns
/// `Ok(())` when all constructor and expansion branches pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn make_names_constructor_expansion_and_e1101_errors_cover_all_branches() -> RookResult<()> {
    verify_make_names_and_e1101_errors()?;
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
        d_nested <- data.frame(NULL, s1 = sub1, sub1, s2 = sub2, m_one = m1, m_two = m2, m2_unnamed,
            lst = list(k = 10:11, 20:21), list(only = 30:31, 40:41), stringsAsFactors = TRUE)
        d_nv <- data.frame(v = c(rA = 10, rB = 20))
        d_rn_idx <- data.frame(id = c("k1", "k2"), val = 1:2, row.names = 1L)
        d_rn_nm <- data.frame(id = c("k1", "k2"), val = 1:2, row.names = "id")
        d_rn_dbl <- data.frame(id = c("k1", "k2"), val = c(10, 20), row.names = 1.0)
        d_rn_raw <- data.frame(val = 10, row.names = as.raw(1L))
        d_empty_rn <- data.frame(row.names = c("e1", "e2"))
        d_zero <- data.frame(a = integer(0), b = character(0))
        list(is.character(d_chr$s), inherits(d_fac$s, "factor"), names(d_raw_nm), names(d_chk_empty),
            row.names(d_nested), row.names(d_nv), row.names(d_rn_idx), row.names(d_rn_nm),
            dim(d_empty_rn), dim(d_zero), nrow(d_rn_dbl) + nrow(d_rn_raw))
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
    let (recycled_out, _) =
        run_r("nrow(data.frame(a = 10, b = c(1, 2), row.names = c('x', 'y')))")?;
    ensure(
        recycled_out.value == RVal::scalar_int(RInteger::from_raw_abi(2)),
        "recycled nrow mismatch",
    )
}

/// Verifies `is.data.frame`, `as.data.frame.*` methods and S3 overrides, `dim`/`nrow`/`ncol`/`NROW`/`NCOL`, and `dimnames`.
///
/// # Returns
/// `Ok(())` when all coercion and dimension assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn coercions_dimensions_and_dimnames_cover_all_branches() -> RookResult<()> {
    let (out, _) = run_r(
        r#"
        df0 <- as.data.frame(NULL); df_vec <- as.data.frame(1:3)
        df_opt <- as.data.frame(c("a", "b"), optional = TRUE, stringsAsFactors = TRUE)
        df_same <- as.data.frame(df_vec); df_re_rn <- as.data.frame(df_vec, row.names = c("p1", "p2", "p3"))
        df_mat <- as.data.frame(matrix(1:4, nrow = 2)); df_lst <- as.data.frame(list(a = 1:2, b = 3:4))

        m_sum <- nrow(as.data.frame.default(1:2)) + nrow(as.data.frame.data.frame(df_vec)) +
            nrow(as.data.frame.list(list(k = 1:2))) + nrow(as.data.frame.matrix(matrix(1:2, nrow = 1))) +
            nrow(as.data.frame.vector(1:2)) + nrow(as.data.frame.character(c("x", "y"))) +
            nrow(as.data.frame.numeric(c(1.5, 2.5))) + nrow(as.data.frame.integer(1L:2L)) +
            nrow(as.data.frame.logical(c(TRUE, FALSE))) + nrow(as.data.frame.factor(factor(c("a", "b"))))

        as.data.frame.my_rec <- function(x, ...) data.frame(custom = unclass(x) * 10L)
        df_custom <- as.data.frame(structure(1L:2L, class = "my_rec"))
        dim.my_box <- function(x) c(4L, 5L); bx <- structure(list(), class = "my_box")
        f_no_dim <- factor(c("a", "b"))
        colnames(df_lst) <- c("C1", "C2"); rownames(df_lst) <- c("R1", "R2"); dn <- dimnames(df_lst)
        mat2 <- matrix(1:6, nrow = 2)

        list(is.data.frame(df0), is.data.frame(list(a = 1)), names(df_vec), inherits(df_opt[[1L]], "factor"),
            identical(df_same, df_vec), row.names(df_re_rn), ncol(df_mat), df_custom$custom,
            c(nrow(bx), ncol(bx)), list(nrow(f_no_dim), ncol(f_no_dim)),
            c(NROW(df_lst), NCOL(df_lst), NROW(mat2), NCOL(mat2), NROW(1:5), NCOL(1:5)),
            dn, rownames(df_lst), colnames(df_lst), dim.data.frame(1:3), m_sum)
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
    let re_udf = s.eval_source(FileId::MIN, "as.data.frame(udf, row.names = c('a', 'b'))")?;
    ensure(
        is_data_frame(&re_udf.value) && column_obs_len(&re_udf.value) == 2,
        "unnamed df as.data.frame row.names override failed",
    )
}

/// Verifies `[.data.frame`, `[[.data.frame`, `$.data.frame`, and `resolve_df_col_indices` subscript errors.
///
/// # Returns
/// `Ok(())` when all subsetting and subscript error checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_dataframe_subsetting_and_index_errors() -> RookResult<()> {
    let (sub_out, _) = run_r(
        r#"
        df <- data.frame(alpha = 10L:13L, beta = c(1.5, 2.5, 3.5, 4.5), gamma = c("a", "b", "c", "d"),
                         row.names = c("r1", "r2", "r3", "r4"))
        get_al <- function(d) d$al
        d_amb <- data.frame(ab1 = 1:2, ab2 = 3:4)
        d_emb <- data.frame(id = 1:3); d_emb$mat <- matrix(1:6, nrow = 3); s_emb <- d_emb[1:2, ]
        list(
            identical(df[], df), names(df[c(3L, 1L)]), names(df[-2L]), names(df[c(TRUE, FALSE, TRUE)]),
            ncol(df[NULL]), ncol(df[logical(0)]), is.data.frame(df[1:2, ]), is.integer(df[, "alpha"]),
            is.data.frame(df[, "alpha", drop = FALSE]), row.names(df[c("r3", "missing_row", "r3"), ]),
            row.names(df[c(2L, 2L, 99L), ]), nrow(df[integer(0), ]), df[["beta"]], df[["al", exact = FALSE]],
            df[[3L, "gamma"]], df$alpha, get_al(df), df$ambig_none, d_amb$ab, dim(s_emb$mat)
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
                && lb.elems.get(17) == Some(&RVal::Null)
                && lb.elems.get(18) == Some(&RVal::Null)
                && lb.elems.get(19)
                    == Some(&RVal::int_vec(vec![
                        RInteger::from_raw_abi(2),
                        RInteger::from_raw_abi(2),
                    ])),
            "subsetting checks failed",
        )?;
    }

    let dummy_names = vec![Some("a".to_owned()), Some("b".to_owned())];
    let s_tmp = RSession::default();
    ensure(
        dollar_data_frame(&RVal::Null, "x") == RVal::Null
            && dollar_data_frame(&RVal::list_with_names(vec![RVal::Null], None), "x") == RVal::Null
            && resolve_df_col_indices(&RVal::chr_vec(vec![None]), 2, &dummy_names).is_err()
            && resolve_df_col_indices(&RVal::scalar_str("zzz"), 2, &dummy_names).is_err()
            && resolve_df_col_indices(
                &RVal::lgl_vec(vec![RLogical::True, RLogical::False, RLogical::True]),
                2,
                &dummy_names,
            )
            .is_err()
            && resolve_df_col_indices(&RVal::lgl_vec(vec![RLogical::Na]), 2, &dummy_names).is_err()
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
            .is_err()
            && subset_single_data_frame(&s_tmp.vm, &[(None, RVal::Null)]).is_err(),
        "resolve_df_col_indices or dollar_data_frame error branches missed",
    )
}

/// Verifies direct Rust `assign_column_in_place` and `subassign_single_data_frame_in_place` error guards.
///
/// # Returns
/// `Ok(())` when all subassignment error guards behave as expected.
///
/// # Errors
/// Propagates assertion failures.
fn verify_subassign_direct_unit_guards() -> RookResult<()> {
    expect_errs(&[
        ("df <- data.frame(x = 1:3); df$x <- 1:2", "3"),
        ("df <- data.frame(x = 1:2); df[[4L]] <- 1:2", "holes"),
        (
            "df <- data.frame(x = 1:2); df[[0L]] <- 1:2",
            "invalid column index",
        ),
    ])?;
    let mut non_df = RVal::Null;
    let mut cow = 0_u64;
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
            .is_err()
            && assign_column_in_place(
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
        "subassign unit error checks failed",
    )
}

/// Verifies single-owner zero-copy (`0` COW copies) vs aliased subassignment across `$<-`, `[[<-`, and `[<-`.
///
/// # Returns
/// `Ok(())` when zero-copy COW and subassignment error checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_zero_copy_cow_subassignment() -> RookResult<()> {
    let (cow_out, _) = run_r(
        r#"
        df <- data.frame(x = c(1.0, 2.0, 3.0), y = c(10.0, 20.0, 30.0))
        c0 <- .rook_cow_copies()
        df$x <- c(4.0, 5.0, 6.0); df$z <- 99.0; df$z <- NULL; df$missing_del <- NULL
        df[["y"]] <- c(7.0, 8.0, 9.0); df[[3L]] <- c(11.0, 12.0, 13.0); df[[3L]] <- NULL; df[[9L]] <- NULL
        df["x"] <- c(100.0, 200.0, 300.0); df[c("x", "y")] <- list(c(1.0, 2.0, 3.0), 50.0)
        df[1:2, c("x", "y")] <- c(81.0, 82.0, 91.0, 92.0); df[3L, "x"] <- 77.0
        df$tmp <- 1.0; df[c("tmp")] <- NULL
        df$tmp1 <- 1.0; df$tmp2 <- 2.0; df[, c(3L, 4L)] <- NULL
        c1 <- .rook_cow_copies()

        snap <- df; df$x <- c(9.0, 9.0, 9.0); c2 <- .rook_cow_copies()
        df_dir <- `$<-.data.frame`(df, "k", 5.0); df_dir <- `[<-.data.frame`(df_dir, 1L, "k", value = 6.0)
        df_fp <- (function(d) { d[[1L]] <- c(31.0, 32.0, 33.0); d })(df_dir)

        `$<-.custom_df` <- function(x, name, value) {
            class(x) <- "data.frame"; x[[name]] <- value * 2.0; class(x) <- c("custom_df", "data.frame"); x
        }
        cdf <- structure(data.frame(a = 1:2), class = c("custom_df", "data.frame")); cdf$a <- c(5.0, 6.0)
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
    verify_subassign_direct_unit_guards()
}

/// Verifies `[.data.frame`, `[[.data.frame`, `$.data.frame`, and single-owner zero-copy (`0` COW) mutations.
///
/// # Returns
/// `Ok(())` when all subsetting and zero-copy COW checks pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn subsetting_and_single_owner_zero_copy_subassignment_cover_all_branches() -> RookResult<()> {
    verify_dataframe_subsetting_and_index_errors()?;
    verify_zero_copy_cow_subassignment()
}
