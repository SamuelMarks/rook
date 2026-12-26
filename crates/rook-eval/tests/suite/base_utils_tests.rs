// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 3.4 unit and integration tests for `rook-eval::base_utils` functional combinators,
//! set/vector/grid/combination utilities, 32-bit `bitw*` intrinsics, and R 4.6 runtime metadata.

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::base_utils::{
    build_platform_list_for_target, build_r_version_list_for_standard, build_r_version_list_rval,
    simplify_list_to_array,
};
use rook_eval::value::{CompactSeqMode, EvalOutput, RAttrs, RVal};
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Evaluates `src` in a fresh [`RSession`] and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source code.
///
/// # Returns
/// `(EvalOutput, stdout)` pair.
///
/// # Errors
/// Propagates evaluation errors.
fn run_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut s = RSession::default();
    let out = s.eval_source(FileId::MIN, src)?;
    let stdout = s.take_stdout();
    Ok((out, stdout))
}

/// Evaluates `src` (returning a named `list` of `logical(1)` checks) and verifies all are `TRUE`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of boolean checks.
///
/// # Returns
/// Captured stdout `String`.
///
/// # Errors
/// Names the first failing check if any element is not `TRUE`.
fn assert_checks(src: &str) -> RookResult<String> {
    let (out, stdout) = run_r(src)?;
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "base_utils_tests",
            message: format!("expected RVal::List, got {:?}", out.value),
        });
    };
    let names = lb.attrs.names.clone().unwrap_or_default();
    for (i, el) in lb.elems.iter().enumerate() {
        if *el != RVal::scalar_bool(true) {
            let nm = names
                .get(i)
                .and_then(Option::as_deref)
                .unwrap_or("<unnamed>");
            return Err(RookError::ToolQualityGate {
                tool: "base_utils_tests",
                message: format!("check '{nm}' (#{i}) failed: got {el:?}"),
            });
        }
    }
    Ok(stdout)
}

/// Asserts that evaluating `src` (with synthetic oversized `astro` bound in `.GlobalEnv`)
/// fails with an error containing `expected_substr`.
///
/// # Arguments
/// * `src` - R snippet expected to fail.
/// * `expected_substr` - Required diagnostic substring.
///
/// # Returns
/// `Ok(())` when the expected error is observed.
///
/// # Errors
/// Returns a quality-gate error if `src` succeeds or misses `expected_substr`.
fn expect_err(src: &str, expected_substr: &str) -> RookResult<()> {
    let mut s = RSession::default();
    let astro = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    );
    let astro_dbl = RVal::CompactSeq(
        CompactSeqDesc::colon(1, 5_000_000_000)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    );
    s.vm.set_var(rook_eval::vm::Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    s.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "astro_dbl".to_owned(),
        astro_dbl,
    );
    match s.eval_source(FileId::MIN, src) {
        Ok(v) => Err(RookError::ToolQualityGate {
            tool: "base_utils_tests",
            message: format!(
                "expected error '{expected_substr}' for `{src}`, got {:?}",
                v.value
            ),
        }),
        Err(e) => {
            let msg = e.to_string();
            ensure(
                msg.contains(expected_substr),
                &format!("expected '{expected_substr}' in '{msg}' for `{src}`"),
            )
        }
    }
}

/// Runs [`expect_err`] over every `(src, expected_substr)` pair in `cases`.
///
/// # Arguments
/// * `cases` - Slice of `(src, expected_substr)` pairs.
///
/// # Returns
/// `Ok(())` when every snippet fails with its expected substring.
///
/// # Errors
/// Propagates the first unexpected success or diagnostic mismatch.
fn expect_all_errs(cases: &[(&str, &str)]) -> RookResult<()> {
    for &(src, msg) in cases {
        expect_err(src, msg)?;
    }
    Ok(())
}

/// Verifies `simplify2array`, `match.fun`, `mapply`, and `eapply` across all R 4.6 modes.
///
/// # Returns
/// `Ok(())` when all `simplify2array`, `match.fun`, `mapply`, and `eapply` checks pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn simplify2array_match_fun_mapply_and_eapply_cover_all_branches() -> RookResult<()> {
    let mut warns = Vec::new();
    ensure(
        simplify_list_to_array(&RVal::Null, true, &mut warns)? == RVal::Null,
        "simplify_list_to_array on non-list must return unchanged value",
    )?;

    let _ = assert_checks(
        r#"
        s_empty <- simplify2array(list())
        s_hetero_type <- simplify2array(list(1L, list(2L)))
        s_hetero_len <- simplify2array(list(1:2, 1:3))
        s_zero_len <- simplify2array(list(integer(0), integer(0)))
        s_vec <- simplify2array(list(a = 1L, b = 2L))
        s_mat <- simplify2array(list(c1 = c(r1 = 10, r2 = 20), c2 = c(r1 = 30, r2 = 40)))
        s_arr3 <- simplify2array(list(s1 = matrix(1:4, 2L, 2L, dimnames = list(c("r1", "r2"), c("c1", "c2"))), s2 = matrix(5:8, 2L, 2L)), higher = TRUE)
        s_arr_no_dn <- simplify2array(list(matrix(1:4, 2L, 2L), matrix(5:8, 2L, 2L)), higher = TRUE)
        s_arr_1d <- simplify2array(list(array(1:2, dim = 2L), array(3:4, dim = 2L)), higher = TRUE)
        s_arr_mismatch_dim <- simplify2array(list(matrix(1:4, 2L, 2L), matrix(5:8, 1L, 4L)), higher = TRUE)
        s_mat_flat <- simplify2array(list(matrix(1:4, 2L, 2L), matrix(5:8, 2L, 2L)), higher = FALSE)
        mf1 <- match.fun("sum"); mf2 <- match.fun(sum)
        m_no_dots <- mapply(FUN = sum)
        m_fast <- mapply(function(x, y) x + y, 1:3, c(10L, 20L, 30L))
        m_chr_nms <- mapply(nchar, c("ab", "cde"))
        m_named_first <- mapply(function(x, y) x * y, c(p = 2, q = 3), 10)
        m_more <- mapply(function(a, b, k) (a - b) * k, b = 1:2, a = c(10, 20), MoreArgs = list(k = 5), SIMPLIFY = FALSE, USE.NAMES = FALSE)
        m_more_pos <- mapply(function(a, k) a + k, 1:2, MoreArgs = list(10L))
        m_arr <- mapply(function(x) c(x, x + 1L), 1:3, SIMPLIFY = "array")
        m_not_arr <- mapply(function(x) x + 1L, 1:3, SIMPLIFY = "none")
        m_empty_chr <- mapply(nchar, character(0))
        m_empty_nmd <- mapply(function(x) x, structure(integer(0), names = character(0)))
        m_empty_plain <- mapply(function(x) x, integer(0), USE.NAMES = FALSE)
        env_t <- new.env(parent = emptyenv()); env_t$a <- 10; env_t$b <- 20; env_t$.hidden <- 30
        ea_vis <- eapply(env_t, function(v) v * 2)
        ea_all <- eapply(FUN = function(v, add) v + add, env = env_t, 5, all.names = TRUE, USE.NAMES = FALSE)
        ea_frame <- (function(miss, ok = 7L, ...) eapply(environment(), function(v) v))(, ok = 8L, 99L)

        list(
            simp_ok = length(s_empty) == 0L && is.list(s_hetero_type) && is.list(s_hetero_len) &&
                is.list(s_zero_len) && identical(s_vec, c(a = 1L, b = 2L)) &&
                identical(dim(s_mat), c(2L, 2L)) && identical(rownames(s_mat), c("r1", "r2")) &&
                identical(colnames(s_mat), c("c1", "c2")) &&
                identical(dim(s_arr3), c(2L, 2L, 2L)) && identical(dim(s_arr_no_dn), c(2L, 2L, 2L)) &&
                identical(dim(s_arr_1d), c(2L, 2L)) && identical(dim(s_arr_mismatch_dim), c(4L, 2L)) &&
                identical(dim(s_mat_flat), c(4L, 2L)) && mf1(1:3) == 6L && mf2(1:3) == 6L,
            mapply_ok = length(m_no_dots) == 0L && identical(m_fast, c(11L, 22L, 33L)) &&
                identical(m_chr_nms, c(ab = 2L, cde = 3L)) && identical(m_named_first, c(p = 20, q = 30)) &&
                identical(m_more, list(45, 90)) && identical(m_more_pos, c(11L, 12L)) &&
                identical(dim(m_arr), c(2L, 3L)) &&
                is.list(m_not_arr) && identical(names(m_empty_chr), character(0)) &&
                identical(names(m_empty_nmd), character(0)) && is.null(names(m_empty_plain)),
            eapply_ok = length(ea_vis) == 2L && ea_vis$a == 20 && ea_vis$b == 40 &&
                length(ea_all) == 3L && is.null(names(ea_all)) && identical(ea_frame$ok, 8L)
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `rapply`, `Find`, `Position`, `Negate`, and `Vectorize` across all combinator modes.
///
/// # Returns
/// `Ok(())` when all `rapply`, `Find`, `Position`, `Negate`, and `Vectorize` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn rapply_find_position_negate_and_vectorize_cover_all_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        env_t <- new.env(parent = emptyenv()); env_t$a <- 10
        tree <- list(
            a = 1:2,
            b = list(c = "hi", d = 3.5, e = TRUE, f = 1+2i, g = as.raw(7L), h = sum, env = env_t, nl = NULL, lg = quote(x + 1)),
            m2 = matrix(1:4, 2L, 2L), a3 = array(1:8, c(2L, 2L, 2L)),
            dt = as.Date("2026-01-01"), df = data.frame(u = 1L), ex = expression(1 + 1)
        )
        ra_unlist <- rapply(tree, function(x, k) x + k, classes = "numeric", deflt = -1, how = "unlist", k = 10)
        ra_replace <- rapply(object = tree, f = toupper, classes = "character", how = "replace")
        ra_list <- rapply(tree, length, classes = c("Date", "matrix", "array", "logical", "complex", "raw", "function", "environment", "NULL", "language"), deflt = 0L, how = "list")
        ra_any <- rapply(list(x = 1L, y = 2L), function(z, d) z + d, 1L)
        vals <- list(1L, 4L, 6L, 3L, 8L); is_even <- function(z) if (z == 4L) NA else (z %% 2L == 0L)
        f_left <- Find(is_even, vals); f_right <- Find(is_even, vals, right = TRUE)
        f_miss <- Find(function(z) z > 100L, vals, nomatch = -99L)
        p_left <- Position(is_even, vals); p_right <- Position(is_even, vals, right = TRUE)
        p_miss <- Position(function(z) z > 100L, vals)
        is_odd_strict <- Negate(function(z) z %% 2L == 0L); odd_keep <- Filter(is_odd_strict, 1:6)
        v_fn <- Vectorize(function(x, y, scale = 2, ...) (x + y) * scale + sum(c(...)), vectorize.args = c("x", "y"))
        v_res1 <- v_fn(c(a = 1, b = 2), c(10, 20)); v_res2 <- v_fn(1:2, 3:4, scale = 10, 5)
        v_all <- Vectorize(function(u, v) u * v, SIMPLIFY = FALSE, USE.NAMES = FALSE)(2:3, 4:5)
        v_builtin <- Vectorize(abs)(-2:2); v_def <- Vectorize(function(x = 1:2, k = 10L) x + k)()
        v_opt_miss <- Vectorize(function(x, y) if (missing(y)) x * 10L else x + y)(1:2)

        list(
            rapply_ok = is.double(ra_unlist) && identical(ra_replace$b$c, "HI") &&
                is.list(ra_list) && identical(ra_any, c(x = 2L, y = 3L)),
            fpnv_ok = identical(f_left, 6L) && identical(f_right, 8L) && identical(f_miss, -99L) &&
                identical(p_left, 3L) && identical(p_right, 5L) && is.na(p_miss) &&
                identical(odd_keep, c(1L, 3L, 5L)) &&
                identical(v_res1, c(a = 22, b = 44)) && identical(v_res2, c(45, 65)) &&
                identical(v_all, list(8L, 15L)) && identical(v_builtin, c(2L, 1L, 0L, 1L, 2L)) &&
                identical(v_def, c(11L, 12L)) && identical(v_opt_miss, c(10L, 20L))
        )
        "#,
    )?;
    Ok(())
}

/// Verifies set operations (`union`, `intersect`, `setdiff`, `setequal`, `is.element`),
/// `append`, `replace`, and `rle` / `print.rle` / `inverse.rle`.
///
/// # Returns
/// `Ok(())` when all set, `append`/`replace`, and `rle` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn set_ops_append_replace_and_rle_cover_all_branches() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        u1 <- union(c(1L, 2L, 2L, NA), c(2L, 3L, NA))
        u_date <- union(as.Date("2026-01-01"), as.Date("2026-01-02")); u_null <- union(NULL, NULL)
        i1 <- intersect(c(1L, 2L, 2L, 4L), c(2L, 4L, 5L)); i_null <- intersect(NULL, 1:3)
        sd1 <- setdiff(c(1L, 2L, 3L, 2L), c(2L)); sd_empty_y <- setdiff(c(1L, 1L, 2L), integer(0)); sd_null <- setdiff(NULL, 1:2)
        se_t <- setequal(c(1L, 2L, 2L), c(2L, 1L)); se_f <- setequal(c(1L, 2L), c(1L, 2L, 3L)); se_f_lhs <- setequal(c(1L, 2L, 3L), c(1L, 2L))
        ie <- is.element(c("a", "z"), c("z", "b"))
        ap_end <- append(1:3, 4:5); ap_front <- append(1:3, 99L, after = 0L)
        ap_mid <- append(1:4, c(10L, 20L), after = 2L); ap_past <- append(1:2, 9L, after = 10L)
        rp <- replace(c(10L, 20L, 30L), c(1L, 3L), c(100L, 300L))

        r_int <- rle(c(1L, 1L, 2L, NA_integer_, NA_integer_, 2L))
        r_cseq_i <- rle(1:3); r_cseq_d <- rle(1.5:3.5)
        r_dbl <- rle(c(1.5, 1.5, 2.5, NA_real_, NA_real_, 2.0)); r_lgl <- rle(c(TRUE, TRUE, FALSE, NA, NA))
        r_chr <- rle(c("a", "a", "b", NA_character_, NA_character_, "c"))
        r_cplx <- rle(c(1+2i, 1+2i, 1+5i, 9+2i, complex(real = NA_real_, imaginary = 0), complex(real = NA_real_, imaginary = 0)))
        r_raw <- rle(as.raw(c(5L, 5L, 9L))); r_empty <- rle(integer(0))
        print(r_int); print.rle(NULL)
        inv_int <- inverse.rle(r_int); inv_empty <- inverse.rle(r_empty)

        list(
            sets_ok = identical(u1, c(1L, 2L, NA, 3L)) && inherits(u_date, "Date") && is.null(u_null) &&
                identical(i1, c(2L, 4L)) && is.null(i_null) &&
                identical(sd1, c(1L, 3L)) && identical(sd_empty_y, c(1L, 2L)) && is.null(sd_null) &&
                se_t && !se_f && !se_f_lhs && identical(ie, c(FALSE, TRUE)),
            ap_rp_ok = identical(ap_end, 1:5) && identical(ap_front, c(99L, 1L, 2L, 3L)) &&
                identical(ap_mid, c(1L, 2L, 10L, 20L, 3L, 4L)) && identical(ap_past, c(1L, 2L, 9L)) &&
                identical(rp, c(100L, 20L, 300L)),
            rle_ok = identical(r_int$lengths, c(2L, 1L, 1L, 1L, 1L)) && identical(inv_int, c(1L, 1L, 2L, NA, NA, 2L)) &&
                length(r_cseq_i$lengths) == 3L && length(r_cseq_d$lengths) == 3L &&
                length(r_dbl$lengths) == 5L && length(r_lgl$lengths) == 4L &&
                length(r_chr$lengths) == 5L && length(r_cplx$lengths) == 5L &&
                identical(r_raw$lengths, c(2L, 1L)) && length(inv_empty) == 0L
        )
        "#,
    )?;
    ensure(
        stdout.contains("Run Length Encoding") && stdout.contains("lengths:"),
        "print.rle stdout check failed",
    )
}

/// Verifies `diff` (`.default`, `.Date`, `.POSIXt`, and S3 dispatch) and `scale` matrix centering.
///
/// # Returns
/// `Ok(())` when all `diff` and `scale` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn diff_and_scale_cover_all_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        d_int <- diff(c(1L, 4L, 9L, 16L)); d_int_na <- diff(c(1L, NA_integer_, 5L))
        d_int2 <- diff(c(1L, 4L, 9L, 16L), differences = 2L); d_int_short <- diff(1:2, lag = 5L)
        d_overflow <- suppressWarnings(diff(c(-2000000000L, 2000000000L)))
        d_dbl <- diff(c(1.0, 2.5, 6.0), lag = 2L); d_dbl_short <- diff(c(1.0, 2.0), lag = 3L)
        d_cplx <- diff(c(1+1i, 3+4i, 6+2i)); d_cplx_short <- diff(c(1+1i), lag = 2L)
        d_mat_i <- diff(matrix(1:6, 3L, 2L, dimnames = list(NULL, c("c1", "c2"))))
        d_mat_i_short <- diff(matrix(1:4, 2L, 2L), lag = 2L)
        d_mat_d <- diff(matrix(c(1.0, 3.0, 6.0, 2.0, 5.0, 9.0), 3L, 2L, dimnames = list(NULL, c("x", "y"))))
        d_mat_d_short <- diff(matrix(c(1.0, 2.0), 1L, 2L), lag = 1L)
        d_mat_z <- diff(matrix(c(1+1i, 2+3i, 4+0i, 5+2i), 2L, 2L)); d_arr3 <- diff(array(1:8, c(2L, 2L, 2L)))
        d_date <- diff(as.Date(c("2026-01-01", "2026-01-04", "2026-01-10"))); d_date_short <- diff(as.Date("2026-01-01"))
        d_posix <- diff(as.POSIXct(c("2026-01-01 00:00:00", "2026-01-01 00:01:30"), tz = "UTC"))
        d_unk_s3 <- diff(structure(c(1L, 3L, 6L), class = "unknown_no_diff_cls"))
        `diff.my_diff_cls` <- function(x, ...) 777L; d_cust <- diff(structure(1:3, class = "my_diff_cls"))
        m_sc <- matrix(c(1, 2, 3, 10, 20, 30), 3L, 2L, dimnames = list(NULL, c("A", "B")))
        sc_def <- scale(m_sc); sc_nocenter <- scale(m_sc, center = FALSE, scale = TRUE)
        sc_noscale <- scale(m_sc, center = TRUE, scale = FALSE)
        sc_custom <- scale(m_sc, center = c(1, 10), scale = c(2, 5))
        sc_na_col <- scale(matrix(c(NA_real_, NA_real_, 5.0, NA_real_), 2L, 2L))

        list(
            diff_ok = identical(d_int, c(3L, 5L, 7L)) && all(is.na(d_int_na)) && identical(d_int2, c(2L, 2L)) &&
                length(d_int_short) == 0L && is.na(d_overflow) &&
                identical(d_dbl, c(5.0)) && length(d_dbl_short) == 0L &&
                length(d_cplx) == 2L && length(d_cplx_short) == 0L &&
                identical(dim(d_mat_i), c(2L, 2L)) && identical(dim(d_mat_i_short), c(0L, 2L)) &&
                identical(dim(d_mat_d), c(2L, 2L)) && identical(dim(d_mat_d_short), c(0L, 2L)) &&
                identical(dim(d_mat_z), c(1L, 2L)) && length(d_arr3) == 7L &&
                inherits(d_date, "difftime") && identical(as.numeric(d_date), c(3, 6)) &&
                length(d_date_short) == 0L && inherits(d_posix, "difftime") &&
                as.numeric(d_posix) == 90 && identical(d_unk_s3, c(2L, 3L)) && identical(d_cust, 777L),
            scale_ok = identical(as.numeric(attr(sc_def, "scaled:center")), c(2, 20)) &&
                identical(as.numeric(attr(sc_def, "scaled:scale")), c(1, 10)) &&
                is.null(attr(sc_nocenter, "scaled:center")) && is.null(attr(sc_noscale, "scaled:scale")) &&
                identical(dim(sc_custom), c(3L, 2L)) && is.nan(attr(sc_na_col, "scaled:center")[1L]) &&
                is.na(attr(sc_na_col, "scaled:scale")[2L])
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `expand.grid`, `combn`, `max.col`, `row`, `col`, and `slice.index` across all modes.
///
/// # Returns
/// `Ok(())` when all grid, combination, and array-index utility assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn expand_grid_combn_maxcol_and_slice_index_cover_all_branches() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        eg_def <- expand.grid(x = 1:2, c("a", "b"))
        eg_fac <- expand.grid(list(c("u", "v", NA), n = 1:2), KEEP.OUT.ATTRS = FALSE, stringsAsFactors = TRUE)
        eg_s3_chr <- expand.grid(structure(c("a", "b"), class = "my_chr_cls"), stringsAsFactors = TRUE)
        eg_s3_lst <- expand.grid(structure(list(1L, 2L), class = "my_lst_cls"))
        eg_zero <- expand.grid(a = 1:3, b = integer(0), c = NULL)
        eg_empty <- expand.grid()

        cb_n <- combn(x = 4L, m = 2L)
        cb_seq <- combn(1:3, 2L)
        cb_date <- combn(as.Date("2026-01-01"), 1L)
        cb_na <- combn(NA_integer_, 1L)
        cb_neg <- combn(-5L, 1L)
        cb_vec <- combn(c("a", "b", "c"), 2L)
        cb_fun <- combn(4L, 2L, FUN = sum)
        cb_pos5 <- combn(3L, 2L, function(v, k) sum(v) + k, TRUE, 10L)
        cb_fun_extra <- combn(3L, 2L, FUN = function(v, k) sum(v) * k, simplify = FALSE, k = 10L)
        cb_m0_mat <- combn(3L, 0L)
        cb_m0_list <- combn(3L, 0L, simplify = FALSE)
        cb_m0_fun <- combn(3L, 0L, FUN = length)
        cb_m0_fun_extra <- combn(3L, 0L, FUN = function(v, b) length(v) + b, b = 5L)

        mc_mat <- rbind(c(1, 5, 5), c(9, 2, 9), c(1, NA, 3))
        mc_first <- max.col(mc_mat, ties.method = "first")
        mc_last <- max.col(mc_mat, ties.method = "last")
        mc_rand <- max.col(mc_mat, ties.method = "random")
        mc_rand_many <- max.col(matrix(1, 10L, 3L), ties.method = "random")
        mc_empty_c <- max.col(matrix(numeric(0), 2L, 0L))

        rc_m <- matrix(0, 2L, 3L, dimnames = list(c("R1", "R2"), c("C1", "C2", "C3")))
        rw_int <- row(rc_m)
        cl_int <- col(rc_m)
        rw_fac <- row(rc_m, as.factor = TRUE)
        cl_fac_nodn <- col(matrix(0, 2L, 2L), as.factor = TRUE)

        arr_si <- array(1:12, dim = c(2L, 3L, 2L))
        si_1 <- slice.index(arr_si, 2L)
        si_multi <- slice.index(arr_si, c(1L, 3L, 1L))
        si_vec <- slice.index(c(a = 10, b = 20, c = 30), 1L)
        si_empty_m <- slice.index(arr_si, integer(0))

        list(
            grid_ok = nrow(eg_def) == 4L && identical(eg_def$x, c(1L, 2L, 1L, 2L)) &&
                is.character(eg_def$Var2) && !is.null(attr(eg_def, "out.attrs")) &&
                nrow(eg_fac) == 6L && is.factor(eg_fac$Var1) && is.null(attr(eg_fac, "out.attrs")) &&
                nrow(eg_s3_chr) == 2L && nrow(eg_s3_lst) == 2L &&
                nrow(eg_zero) == 0L && ncol(eg_zero) == 3L && nrow(eg_empty) == 0L && ncol(eg_empty) == 0L,
            combn_ok = identical(dim(cb_n), c(2L, 6L)) && identical(dim(cb_seq), c(2L, 3L)) &&
                identical(dim(cb_date), c(1L, 1L)) && is.na(cb_na[1L, 1L]) && identical(cb_neg[1L, 1L], -5L) &&
                identical(dim(cb_vec), c(2L, 3L)) &&
                identical(cb_fun, c(3L, 4L, 5L, 5L, 6L, 7L)) && identical(cb_pos5, c(13L, 14L, 15L)) &&
                identical(cb_fun_extra, list(30L, 40L, 50L)) &&
                identical(dim(cb_m0_mat), c(0L, 1L)) && length(cb_m0_list) == 1L &&
                identical(cb_m0_fun, 0L) && identical(cb_m0_fun_extra, 5L),
            idx_ok = identical(mc_first, c(2L, 1L, NA)) && identical(mc_last, c(3L, 3L, NA)) &&
                (mc_rand[1L] %in% c(2L, 3L)) && is.na(mc_rand[3L]) && length(mc_rand_many) == 10L &&
                identical(mc_empty_c, c(NA_integer_, NA_integer_)) &&
                identical(as.integer(rw_int), c(1L, 2L, 1L, 2L, 1L, 2L)) &&
                identical(as.integer(cl_int), c(1L, 1L, 2L, 2L, 3L, 3L)) &&
                is.factor(rw_fac) && identical(levels(rw_fac), c("R1", "R2")) &&
                is.factor(cl_fac_nodn) && identical(levels(cl_fac_nodn), c("1", "2")) &&
                identical(dim(si_1), c(2L, 3L, 2L)) && max(si_multi) == 4L &&
                identical(names(si_vec), c("a", "b", "c")) && length(si_empty_m) == 0L
        )
        "#,
    )?;
    Ok(())
}

/// Verifies 32-bit bitwise integer intrinsics (`bitwNot`, `bitwAnd`, `bitwOr`, `bitwXor`,
/// `bitwShiftL`, `bitwShiftR`) and R 4.6 `options`/`.Platform`/`R.version`/`capabilities` metadata.
///
/// # Returns
/// `Ok(())` when all bitwise and metadata assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn bitwise_intrinsics_and_r46_options_platform_version_metadata_cover_all_branches()
-> RookResult<()> {
    let p_mac = build_platform_list_for_target("macos", false, false);
    let p_lin_be = build_platform_list_for_target("linux", false, true);
    let p_win = build_platform_list_for_target("windows", true, false);
    ensure(
        matches!(p_mac, RVal::List(_))
            && matches!(p_lin_be, RVal::List(_))
            && matches!(p_win, RVal::List(_)),
        "build_platform_list_for_target must return RVal::List for all targets",
    )?;

    let stdout = assert_checks(
        r#"
        bn <- bitwNot(c(0L, -1L, 2147483647L, NA_integer_))
        ba <- bitwAnd(c(15L, 7L, NA_integer_), c(6L, 3L, 1L))
        bo <- bitwOr(c(8L, 1L), 4L)
        bx <- bitwXor(c(12L, 10L), c(10L, 10L))
        bsl <- bitwShiftL(c(1L, 1L, 1L, 1L, 1L, NA_integer_), c(0L, 4L, 31L, 32L, -1L, 2L))
        bsr <- bitwShiftR(c(-1L, 16L, 16L, 16L), c(1L, 2L, -1L, 40L))
        b_empty_l <- bitwAnd(integer(0), 1L)
        b_empty_r <- bitwAnd(1L, integer(0))

        all_opts <- options()
        d_init <- getOption("digits")
        missing_def <- getOption("nonexistent_opt", default = 42L)
        prev <- options(digits = 4L, custom_fn = local({ secret <- 99L; function(x) x + secret }))
        q_two <- options("digits", "nonexistent_opt")
        fn_res <- getOption("custom_fn")(1L)
        prev_del <- options(custom_fn = NULL)
        after_del <- getOption("custom_fn")
        let_restore <- options(prev)
        let_empty_list <- options(list())

        rv <- R.Version()
        print(R.version)
        print.simple.list(NULL)
        cap_all <- capabilities()
        cap_sub <- capabilities(c("ICU", "iconv", "unknown_cap", NA_character_))
        ext_v <- extSoftVersion()

        list(
            bitw_ok = identical(bn[1:2], c(-1L, 0L)) && is.na(bn[3L]) && is.na(bn[4L]) &&
                identical(ba, c(6L, 3L, NA_integer_)) && identical(bo, c(12L, 5L)) &&
                identical(bx, c(6L, 0L)) &&
                identical(bsl[1:2], c(1L, 16L)) && all(is.na(bsl[3:6])) &&
                identical(bsr[1:2], c(2147483647L, 4L)) && is.na(bsr[3L]) && is.na(bsr[4L]) &&
                length(b_empty_l) == 0L && length(b_empty_r) == 0L,
            opts_ok = is.list(all_opts) && identical(d_init, 7L) && identical(missing_def, 42L) &&
                identical(prev$digits, 7L) && is.null(prev$custom_fn) &&
                identical(q_two$digits, 4L) && is.null(q_two$nonexistent_opt) &&
                identical(fn_res, 100L) && is.function(prev_del$custom_fn) && is.null(after_del) &&
                identical(getOption("digits"), 7L) && length(let_empty_list) == 0L,
            meta_ok = is.list(.Platform) && identical(.Platform$file.sep, "/") &&
                identical(R.version$major, "4") && identical(R.version$minor, "6.0") &&
                identical(rv$version.string, R.version.string) && grepl("4\\.6\\.0", R.version.string) &&
                is.logical(cap_all) && cap_all[["ICU"]] && cap_all[["iconv"]] &&
                identical(as.logical(cap_sub[1:2]), c(TRUE, TRUE)) && is.na(cap_sub[3L]) && is.na(cap_sub[4L]) &&
                is.character(ext_v) && !is.na(ext_v[["BLAS"]]) && !is.na(ext_v[["ICU"]])
        )
        "#,
    )?;
    ensure(
        stdout.contains("Rook Clean-Room") && stdout.contains("4.6.0"),
        "print.simple.list on R.version failed",
    )
}

/// Verifies GC retention of closure-valued `options(...)` and functional/set/vector error paths.
///
/// # Returns
/// `Ok(())` when GC retention holds and every invalid call raises its expected diagnostic.
///
/// # Errors
/// Propagates unexpected successes or mismatched error substrings.
#[test]
fn exhaust_functional_and_set_error_branches() -> RookResult<()> {
    let mut s = RSession::default();
    let _ = s.eval_source(
        FileId::MIN,
        "options(my_gc_hook = local({ k <- 123L; function() k }))",
    )?;
    s.vm.collect_garbage(&[]);
    let hooked = s.eval_source(FileId::MIN, "getOption('my_gc_hook')()")?;
    ensure(
        hooked.value == RVal::scalar_int(rook_core::RInteger::from_raw_abi(123)),
        "GC swept closure stored in Vm::options",
    )?;

    expect_all_errs(&[
        ("simplify2array(list(1L), higher = NA)", "missing value"),
        ("simplify2array(list(astro, astro))", "too large"),
        ("match.fun()", "argument \"FUN\" is missing"),
        ("match.fun('nonexistent_fn_xyz')", "not found"),
        ("mapply()", "argument \"FUN\" is missing"),
        ("mapply('nonexistent_fn_xyz', 1:2)", "not found"),
        (
            "mapply(sum, 1:2, MoreArgs = 123L)",
            "'MoreArgs' must be a list",
        ),
        ("mapply(sum, 1:2, SIMPLIFY = NA)", "missing value"),
        ("mapply(sum, 1:2, USE.NAMES = NA)", "missing value"),
        ("mapply(sum, new.env())", "invalid"),
        ("mapply(sum, astro)", "sequence too"),
        (
            "mapply(function(a, k) stop('m_cb_err'), a = 1:2, MoreArgs = list(k = 1L))",
            "m_cb_err",
        ),
        ("mapply(function(x) astro, 1:2)", "too large"),
        ("eapply()", "argument \"env\" is missing"),
        ("eapply(123L, sum)", "must be an environment"),
        ("eapply(new.env())", "argument \"FUN\" is missing"),
        ("eapply(new.env(), 'nonexistent_fn_xyz')", "not found"),
        ("eapply(new.env(), sum, all.names = NA)", "missing value"),
        ("eapply(new.env(), sum, USE.NAMES = NA)", "missing value"),
        (
            "(function(bad = stop('ea_prom')) eapply(environment(), function(v) v))()",
            "ea_prom",
        ),
        (
            "local({ e <- new.env(); e$a <- 1L; eapply(e, function(v) stop('ea_pos')) })",
            "ea_pos",
        ),
        (
            "local({ e <- new.env(); e$a <- 1L; eapply(e, function(v, k) stop('ea_ext'), 5L) })",
            "ea_ext",
        ),
    ])?;
    verify_rapply_find_negate_and_vectorize_errors()
}

/// Verifies `rapply`, `Find`, `Position`, `Negate`, and `Vectorize` validation and callback errors.
///
/// # Returns
/// `Ok(())` when every invalid combinator call raises its expected diagnostic.
///
/// # Errors
/// Propagates unexpected successes or mismatched error substrings.
fn verify_rapply_find_negate_and_vectorize_errors() -> RookResult<()> {
    expect_all_errs(&[
        ("rapply()", "argument \"object\" is missing"),
        ("rapply(1:3, sum)", "'object' must be a list"),
        ("rapply(list(1))", "argument \"f\" is missing"),
        ("rapply(list(1), 'nonexistent_fn_xyz')", "not found"),
        ("rapply(list(1), sum, classes = new.env())", "cannot coerce"),
        ("rapply(list(1), sum, how = new.env())", "cannot coerce"),
        ("rapply(list(1), sum, how = '')", "should be one of"),
        ("rapply(list(1), sum, how = 'bogus')", "should be one of"),
        (
            "rapply(list(list(1L)), function(x) stop('ra_pos'))",
            "ra_pos",
        ),
        (
            "rapply(list(1L), function(x, k) stop('ra_ext'), k = 1L)",
            "ra_ext",
        ),
        (
            "rapply(list(1L), function(x) astro, how = 'unlist')",
            "too large",
        ),
        ("Find()", "argument \"f\" is missing"),
        ("Find('nonexistent_fn_xyz', 1:3)", "not found"),
        ("Find(function(x) stop('find_cb_err'), 1:3)", "find_cb_err"),
        ("Find(function(x) c(TRUE, FALSE), 1:3)", "length 1"),
        ("Find(function(x) new.env(), 1:3)", "cannot coerce"),
        ("Position(is.na, 1:3, right = NA)", "missing value"),
        ("Position(is.na, astro)", "sequence too"),
        ("Negate()", "argument \"f\" is missing"),
        ("Negate('nonexistent_fn_xyz')", "not found"),
        ("Vectorize()", "argument \"FUN\" is missing"),
        ("Vectorize('nonexistent_fn_xyz')", "not found"),
        (
            "Vectorize(function(x, ...) x, vectorize.args = '...')",
            "cannot be vectorized",
        ),
        (
            "Vectorize(function(x) x, vectorize.args = character(0))",
            "formal argument names",
        ),
        (
            "Vectorize(function(x) x, vectorize.args = 'unknown')",
            "formal argument names",
        ),
        (
            "Vectorize(function(x) x, vectorize.args = new.env())",
            "cannot coerce",
        ),
        ("Vectorize(function(x) x, SIMPLIFY = NA)", "missing value"),
        ("Vectorize(function(x) x, USE.NAMES = NA)", "missing value"),
        (".rook_vectorize_exec()", "not found"),
        (
            "Vectorize(function(x, k = 1, ...) x + k)(stop('v_vec_err'))",
            "v_vec_err",
        ),
        (
            "Vectorize(function(x, k = 1, ...) x + k, vectorize.args = 'x')(1L, k = stop('v_more_err'))",
            "v_more_err",
        ),
        (
            "Vectorize(function(x, ...) x, vectorize.args = 'x')(1L, stop('v_dots_err'))",
            "v_dots_err",
        ),
    ])
}

/// Verifies set, `append`, `replace`, `rle`, and `diff` validation and overflow error paths.
///
/// # Returns
/// `Ok(())` when every invalid invocation produces its expected diagnostic.
///
/// # Errors
/// Propagates unexpected successes or mismatched error substrings.
#[test]
fn exhaust_set_append_rle_and_diff_error_branches() -> RookResult<()> {
    expect_all_errs(&[
        ("union()", "argument \"x\" is missing"),
        ("union(1:2)", "argument \"y\" is missing"),
        ("union(astro, 1L)", "too large"),
        (
            "local({ `c.my_uerr` <- function(...) structure(1:2, class = 'my_uerr'); `unique.my_uerr` <- function(x, ...) stop('u_s3_err'); union(structure(1L, class = 'my_uerr'), 2L) })",
            "u_s3_err",
        ),
        ("intersect(new.env(), 1L)", "not subsettable"),
        ("intersect(1L, new.env())", "cannot coerce"),
        ("setdiff(new.env(), 1L)", "not subsettable"),
        ("setdiff(1L, new.env())", "cannot coerce"),
        ("setequal(new.env(), 1L)", "cannot coerce"),
        ("setequal(1L, astro)", "sequence too"),
        ("is.element(1L)", "argument \"set\" is missing"),
        ("is.element(new.env(), 1L)", "cannot coerce"),
        ("append()", "argument \"x\" is missing"),
        ("append(1:2)", "argument \"values\" is missing"),
        ("append(astro, 1L)", "sequence too large"),
        ("append(1:2, 3L, after = NA_integer_)", "invalid 'after'"),
        ("append(1:2, 3L, after = new.env())", "cannot coerce"),
        ("append(1:2, astro, after = 0L)", "too large"),
        ("append(1:2, astro)", "too large"),
        ("append(1:3, astro, after = 1L)", "too large"),
        ("replace()", "argument \"x\" is missing"),
        ("replace(1:2)", "argument \"list\" is missing"),
        ("replace(1:2, 1L)", "argument \"values\" is missing"),
        ("replace(1:2, -2:1, 9L)", "0's may be mixed"),
        ("rle()", "argument \"x\" is missing"),
        ("rle(list(1, 2))", "vector of an atomic type"),
        ("rle(factor('a'))", "vector of an atomic type"),
        ("rle(matrix(1:4, 2L, 2L))", "vector of an atomic type"),
        ("rle(astro)", "sequence too"),
        ("rle(astro_dbl)", "sequence too"),
        ("inverse.rle(1:3)", "invalid 'rle'"),
        ("inverse.rle(list(a = 1L, b = 2L))", "invalid 'rle'"),
        (
            "inverse.rle(list(lengths = c(1L, 2L), values = 1L))",
            "invalid 'rle'",
        ),
        (
            "inverse.rle(list(lengths = -1L, values = 1L))",
            "invalid 'rle'",
        ),
        (
            "inverse.rle(list(lengths = new.env(), values = 1L))",
            "cannot coerce",
        ),
        (
            "inverse.rle(list(lengths = 200000000L, values = as.raw(1L)))",
            "too long",
        ),
        ("diff()", "argument \"x\" is missing"),
        ("diff(1:5, lag = 0L)", "integers >= 1"),
        ("diff(1:5, differences = -1L)", "integers >= 1"),
        ("diff(1:5, lag = new.env())", "cannot coerce"),
        ("diff(1:5, differences = new.env())", "cannot coerce"),
        ("diff(new.env())", "cannot coerce"),
        ("diff(astro)", "sequence too"),
        (
            "diff.Date(structure(astro, class = 'Date'))",
            "sequence too",
        ),
        ("diff.POSIXt('not-a-timestamp')", "standard unambiguous"),
        (
            "withCallingHandlers(diff(c(-2000000000L, 2000000000L)), warning = function(w) stop('warn_escalated'))",
            "warn_escalated",
        ),
    ])
}

/// Verifies `scale`, `expand.grid`, `combn`, `max.col`, `row`, `slice.index`, `bitw*`, and `options` errors.
///
/// # Returns
/// `Ok(())` when every invalid invocation produces its expected diagnostic.
///
/// # Errors
/// Propagates unexpected successes or mismatched error substrings.
#[test]
fn exhaust_scale_grid_combn_index_bitwise_and_options_error_branches() -> RookResult<()> {
    expect_all_errs(&[
        ("scale()", "argument \"x\" is missing"),
        ("scale(new.env())", "cannot coerce"),
        ("scale(matrix(1:4, 2L, 2L), center = NA)", "missing value"),
        ("scale(matrix(1:4, 2L, 2L), scale = NA)", "missing value"),
        (
            "scale(matrix(1:4, 2L, 2L), center = 1:5)",
            "length of 'center'",
        ),
        (
            "scale(matrix(1:4, 2L, 2L), scale = 1:5)",
            "length of 'scale'",
        ),
        (
            "scale(matrix(1:4, 2L, 2L), center = new.env())",
            "cannot coerce",
        ),
        (
            "scale(matrix(1:4, 2L, 2L), scale = new.env())",
            "cannot coerce",
        ),
        ("expand.grid(1:2, KEEP.OUT.ATTRS = NA)", "missing value"),
        ("expand.grid(1:2, stringsAsFactors = NA)", "missing value"),
        ("expand.grid(1:100000, 1:100000)", "too many elements"),
        (
            "expand.grid(1:100000, 1:100000, 1:100000, 1:100000, 1:100000)",
            "too many elements",
        ),
        ("expand.grid(new.env(), 1:2)", "not subsettable"),
        ("combn()", "argument \"x\" is missing"),
        ("combn(4L)", "argument \"m\" is missing"),
        ("combn(4L, new.env())", "cannot coerce"),
        ("combn(4L, c(1L, 2L))", "single non-negative integer"),
        ("combn(4L, -1L)", "m < 0"),
        ("combn(2L, 5L)", "n < m"),
        ("combn(3L, 2L, simplify = NA)", "missing value"),
        ("combn(3L, 2L, FUN = 'nonexistent_fn_xyz')", "not found"),
        ("combn(new.env(), 0L)", "invalid or oversized"),
        ("combn(astro, 1L)", "invalid or oversized"),
        (
            "combn(3L, 0L, FUN = function(v) stop('cb0_err'))",
            "cb0_err",
        ),
        (
            "combn(3L, 0L, FUN = function(v, k) stop('cb0_ext'), k = 1L)",
            "cb0_ext",
        ),
        ("combn(3L, 0L, FUN = function(v) astro)", "too large"),
        ("combn(3L, 2L, FUN = function(v) stop('cb_err'))", "cb_err"),
        (
            "combn(3L, 2L, FUN = function(v, k) stop('cb_ext'), k = 1L)",
            "cb_ext",
        ),
        ("combn(2L, 1L, FUN = function(v) astro)", "too large"),
    ])?;
    verify_index_bitwise_and_options_errors()
}

/// Verifies `max.col`, `row`, `slice.index`, `bitw*`, `options`, and `capabilities` error paths.
///
/// # Returns
/// `Ok(())` when every invalid invocation produces its expected diagnostic.
///
/// # Errors
/// Propagates unexpected successes or mismatched error substrings.
fn verify_index_bitwise_and_options_errors() -> RookResult<()> {
    expect_all_errs(&[
        ("max.col()", "argument \"m\" is missing"),
        ("max.col(new.env())", "cannot coerce"),
        (
            "max.col(matrix(1:4, 2L, 2L), ties.method = new.env())",
            "cannot coerce",
        ),
        (
            "max.col(matrix(1:4, 2L, 2L), ties.method = 'bogus')",
            "should be one of",
        ),
        ("row()", "argument \"x\" is missing"),
        ("row(1:4)", "matrix-like object"),
        ("row(matrix(1:4, 2L, 2L), as.factor = NA)", "missing value"),
        (
            "slice.index(matrix(1:4, 2L, 2L))",
            "argument \"MARGIN\" is missing",
        ),
        (
            "slice.index(matrix(1:4, 2L, 2L), new.env())",
            "cannot coerce",
        ),
        (
            "slice.index(matrix(1:4, 2L, 2L), 5L)",
            "incorrect value for 'MARGIN'",
        ),
        ("bitwNot()", "argument \"a\" is missing"),
        ("bitwNot(new.env())", "cannot coerce"),
        ("bitwAnd(1L)", "argument \"b\" is missing"),
        ("bitwShiftL(1L)", "argument \"n\" is missing"),
        ("bitwAnd(1L, new.env())", "cannot coerce"),
        ("options(123L)", "invalid unnamed argument"),
        ("options(NA_character_)", "invalid NA option name"),
        ("options(list(1L, 2L))", "unnamed elements in list"),
        (
            "options(structure(list(1L, 2L), names = c('a', '')))",
            "unnamed elements in list",
        ),
        ("options(a = 1L, 'b')", "all arguments must be named"),
        ("getOption()", "argument \"x\" is missing"),
        ("getOption(123L)", "must be a character string"),
        ("getOption(c('a', 'b'))", "length 1"),
        ("getOption(NA_character_)", "length 1"),
        ("capabilities(123L)", "must be a character vector"),
    ])
}

/// Verifies `RSession::set_language_version` metadata and runtime standard gates across R 4.0..R 4.6.
///
/// # Returns
/// `Ok(())` when all language-tier metadata and feature-gating assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn language_version_metadata_and_runtime_standard_gates_cover_all_tiers() -> RookResult<()> {
    for tier in rook_core::RLanguageVersion::ALL {
        let mut ver_sess = RSession::default();
        ver_sess.set_language_version(tier);
        ensure(
            ver_sess.language_version() == tier,
            "RSession::language_version reflects configured tier",
        )?;
        let out = ver_sess.eval_source(
            FileId::MIN,
            "identical(R.version$minor, R.Version()$minor) && identical(R.version.string, R.Version()$version.string)",
        )?;
        ensure(
            out.value == RVal::scalar_bool(true),
            "R.version and R.Version() match configured tier",
        )?;
    }

    ensure(
        build_r_version_list_rval()
            == build_r_version_list_for_standard(rook_core::RLanguageVersion::R4_6),
        "build_r_version_list_rval defaults to R 4.6 metadata",
    )?;
    let mut sess_latest = RSession::default();
    let nc_ok = sess_latest.eval_source(
        FileId::MIN,
        "identical(NULL %||% 99L, 99L) && identical(7L %||% stop('lazy'), 7L) && identical(do.call('%||%', list(NULL, 5L)), 5L) && identical(do.call('%||%', list(3L, 5L)), 3L)",
    )?;
    ensure(
        nc_ok.value == RVal::scalar_bool(true),
        "%||% canonical R 4.4+ null-coalescing evaluation",
    )?;
    let shadowed_nc = sess_latest.eval_source(
        FileId::MIN,
        "`%||%` <- function(a, b) 42L; identical(NULL %||% 9L, 42L)",
    )?;
    ensure(
        shadowed_nc.value == RVal::scalar_bool(true),
        "user-defined `%||%` closure shadows base special form",
    )?;

    let mut sess_oldest = RSession::default();
    sess_oldest.set_language_version(rook_core::RLanguageVersion::R4_0);
    sess_oldest.vm.set_var(
        rook_eval::vm::Vm::GLOBAL_ENV,
        "keep.source".to_owned(),
        RVal::scalar_bool(true),
    );
    let _ = sess_oldest.eval_source(FileId::MIN, "options(keep.source = TRUE)")?;
    ensure(
        sess_oldest
            .eval_source(FileId::MIN, "1L |> identity()")
            .is_err(),
        "R 4.0 keep.source rejects |>",
    )?;

    let mut sess_pre_coalesce = RSession::default();
    sess_pre_coalesce.set_language_version(rook_core::RLanguageVersion::R4_3);
    for r44_expr in [
        "NULL %||% 1L",
        "do.call('%||%', list(NULL, 1L))",
        "f <- function(n) Tailcall(f, n); f(1L)",
        "sort_by(c(2L, 1L), c(2L, 1L))",
    ] {
        ensure(
            sess_pre_coalesce
                .eval_source(FileId::MIN, r44_expr)
                .is_err(),
            "R 4.3 runtime rejects R 4.4 base features",
        )?;
    }

    let mut sess_pre_use = RSession::default();
    sess_pre_use.set_language_version(rook_core::RLanguageVersion::R4_4);
    for r45_expr in [
        r#"use("stats", "sd")"#,
        r#"grepv("^a", c("apple", "pear"))"#,
    ] {
        ensure(
            sess_pre_use.eval_source(FileId::MIN, r45_expr).is_err(),
            "R 4.4 runtime rejects R 4.5 use() and grepv()",
        )?;
    }
    Ok(())
}
