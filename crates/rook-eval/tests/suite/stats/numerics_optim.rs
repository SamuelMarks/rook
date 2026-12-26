// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 5.4 integration tests for descriptive statistics, `dist`, `fft`/signal, quadrature, splines, and `optim`.

use super::{assert_checks, assert_err_cases, assert_session_checks};
use rook_error::{RookError, RookResult};
use rook_eval::RSession;

/// Verifies descriptive statistics, `cov`/`cor`/`mahalanobis`, `dist`, `as.matrix`, `fft`, `filter`, and `acf`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all descriptive and signal-processing checks pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_descriptive_dist_and_signal(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        median.mybag <- function(x, na.rm = FALSE, ...) 42
        s3_med <- median(structure(1:5, class = "mybag"))

        q_all <- vapply(1:9, function(t) quantile(c(1, 2, 4, 8, 16), probs = 0.3, names = FALSE, type = t), 0.0)
        q_frac <- quantile(1:10, probs = c(0, 1/3, NA))

        m2 <- matrix(c(1, 2, 3, 4, 2, 5, 6, 9), ncol = 2L, dimnames = list(c("r1", "r2", "r3", "r4"), c("u", "v")))
        df2 <- data.frame(u = c(1, 2, 3, 4), v = c(2, 5, 6, 9))
        df_chr <- data.frame(a = 1:2, b = c("x", "y"))
        as.matrix.mydf <- function(x, ...) matrix(99, 1L, 1L)

        cv <- cov(m2)
        cr_p <- cor(df2, method = "pearson")
        cr_k <- cor(m2[, 1], m2[, 2], method = "kendall")
        cr_s <- cor(m2, df2, method = "spearman")
        c2c <- cov2cor(cv)
        mh1 <- mahalanobis(m2, colMeans(m2), cv)
        mh2 <- mahalanobis(c(1, 2), FALSE, solve(cv), inverted = TRUE)

        d_obj <- dist(m2, method = "manhattan", diag = TRUE, upper = TRUE)
        print(d_obj)
        dm <- as.matrix(d_obj)

        z <- c(1, 2, 3, 4, 5)
        z_rt <- Re(fft(fft(z), inverse = TRUE)) / length(z)
        mz <- matrix(1:6, nrow = 3L)
        mv_rt <- Re(mvfft(mvfft(mz), inverse = TRUE)) / 3
        conv_o <- convolve(c(1, 2, 1), c(1, 1), type = "open")
        f_ma <- filter(1:6, c(0.5, 0.5), method = "convolution", sides = 1, circular = TRUE)
        f_ar <- filter(mz, c(0.5), method = "recursive", init = c(2))
        ac <- acf(1:10, lag.max = 3L, type = "covariance")
        pc <- pacf(1:10, lag.max = 2L)
        cc <- ccf(1:10, 2:11, lag.max = 2L, type = "correlation")
        print(ac)

        list(
            med_chk = median(c(1, 9, 3, NA), na.rm = TRUE) == 3 && is.na(median(c(1, NA))) && s3_med == 42,
            q_chk = length(q_all) == 9L && all(is.finite(q_all)) && names(q_frac)[2L] == "33.33333%" && is.na(q_frac[3L]),
            iqr_mad_five = IQR(1:9) == 4 && mad(c(1, 2, 3, 4, 5), center = 3) > 0 && is.na(mad(1:5, center = NA)) && length(fivenum(1:9)) == 5L,
            wmean_sd = abs(weighted.mean(c(1, 3), c(1, 3)) - 2.5) < 1e-12 && weighted.mean(c(2, 4)) == 3 && abs(sd(1:5) - sqrt(2.5)) < 1e-12,
            var_cov_cor = var(1:5) == 2.5 && all(dim(var(m2, na.rm = TRUE)) == c(2L, 2L)) && is.finite(var(1:4, 2:5)) &&
                          abs(cr_p[1, 1] - 1) < 1e-12 && cr_k > 0.9 && all(dim(cr_s) == c(2L, 2L)) && abs(c2c[1, 1] - 1) < 1e-12,
            maha_dist = length(mh1) == 4L && all(names(mh1) == c("r1", "r2", "r3", "r4")) && length(mh2) == 1L &&
                        all(dim(dm) == c(4L, 4L)) && dm[2, 1] == 4,
            as_mat = typeof(as.matrix(df_chr)) == "character" && typeof(as.matrix(df2)) == "double" &&
                     as.matrix(structure(1, class = "mydf"))[1, 1] == 99 && all(dim(as.matrix(c(a = 1, b = 2))) == c(2L, 1L)),
            fft_sig = max(abs(z_rt - z)) < 1e-11 && length(fft(numeric(0))) == 0L && max(abs(mv_rt - mz)) < 1e-11 &&
                      length(conv_o) == 4L && length(f_ma) == 6L && all(dim(f_ar) == c(3L, 2L)) &&
                      inherits(ac, "acf") && inherits(pc, "acf") && inherits(cc, "acf")
        )
        "#,
    )?;
    Ok(())
}

/// Verifies root-finding, quadrature, `approx`/`spline`, and `optimize`/`optim`/`nlminb`/`nlm`.
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when quadrature, spline, and optimization checks pass.
///
/// # Errors
/// Propagates assertion failures or missing `print.integrate` output.
fn verify_quadrature_splines_and_optim(sess: &mut RSession) -> RookResult<()> {
    let stdout = assert_session_checks(
        sess,
        r#"
        pr <- polyroot(c(6, -5, 1))
        ur <- uniroot(function(x, shift) x^2 - shift, lower = 0, upper = 3, shift = 2, extendInt = "yes")
        iq <- integrate(function(x, k) k * x^2, 0, 1, k = 3)
        print(iq)

        ap1 <- approx(c(0, 1, 2), c(0, 2, 4), xout = c(-1, 0.5, 3), rule = c(1L, 2L))
        ap_list <- approx(list(x = c(0, 1), y = c(10, 20)), n = 3L)
        ap_ulist <- approx(list(c(0, 1), c(10, 20)), n = 1L)
        ap_mat <- approx(cbind(c(0, 1), c(10, 20)), method = "constant", f = 0.5, n = 2L)
        ap_1arg <- approx(c(10, 20, 30), n = 3L)
        af <- approxfun(c(0, 1), c(2, 5))

        sp_fmm <- spline(c(0, 1, 2, 3), c(0, 1, 8, 27), xout = c(0.5, 1.5))
        sp_grid <- spline(c(0, 1, 2), c(0, 1, 4), n = 5L, method = "natural")
        sf_per <- splinefun(c(0, 1, 2, 3), c(1, 2, 0, 1), method = "periodic")
        sf_mon <- splinefun(c(0, 1, 2, 3), c(0, 1, 3, 4), method = "monoH.FC")

        op1 <- optimize(function(x, a) (x - a)^2 + 1, c(-2, 5), a = 1.5)
        op_max <- optimise(function(x) -(x - 2)^2 + 7, lower = 0, upper = 4, maximum = TRUE)
        rosen <- function(p, sc = 1) sc * ((1 - p[1])^2 + 10 * (p[2] - p[1]^2)^2)
        rosen_g <- function(p, sc = 1) sc * c(-2 * (1 - p[1]) - 40 * p[1] * (p[2] - p[1]^2), 20 * (p[2] - p[1]^2))
        o_nm <- optim(c(a = 0, b = 0), rosen)
        o_bfgs <- optim(c(a = 0, b = 0), rosen, rosen_g, method = "BFGS", hessian = TRUE)
        o_cg <- optim(c(0, 0), function(p) (p[1] - 1)^2 + (p[2] + 2)^2, method = "CG")
        o_box <- optim(c(2, 2), function(p) (p[1] + 1)^2 + (p[2] - 0.5)^2, method = "L-BFGS-B", lower = c(0, 0), upper = c(5, 5))
        set.seed(11L)
        o_sann <- optim(c(0.2), function(p) (p[1] - 0.5)^2, method = "SANN", control = list(maxit = 80, temp = 2, tmax = 5))
        nb1 <- nlminb(c(x = 3, y = -2), function(p) (p[1] - 1)^2 + (p[2] - 2)^2,
                      gradient = function(p) c(2 * (p[1] - 1), 2 * (p[2] - 2)),
                      lower = c(1.5, -5), upper = c(5, 5), control = list(iter.max = 80, rel.tol = 1e-10))
        nb2 <- nlminb(c(0, 0), function(p) (p[1] - 1)^2 + (p[2] + 1)^2)
        nl_m <- nlm(function(p, off) (p[1] - off)^2 + (p[2] + 1)^2, c(0, 0), off = 2, hessian = TRUE)

        early_ret <- withRestarts(
            uniroot(function(x) { if (x > 0) invokeRestart("bail", 777); x }, c(-1, 1)),
            bail = function(v) v
        )
        early_opt_gr <- withRestarts(
            optim(c(1, 1), function(p) sum(p^2), gr = function(p) invokeRestart("bail", 888), method = "BFGS"),
            bail = function(v) v
        )

        list(
            roots_quad = all(abs(sort(Re(pr)) - c(2, 3)) < 1e-10) && abs(ur$root - sqrt(2)) < 1e-5 && abs(iq$value - 1) < 1e-8,
            interp_sp = is.na(ap1$y[1L]) && abs(ap1$y[2L] - 1) < 1e-12 && ap1$y[3L] == 4 &&
                        length(ap_list$x) == 3L && length(ap_ulist$x) == 1L && length(ap_mat$y) == 2L && length(ap_1arg$y) == 3L &&
                        abs(af(0.5) - 3.5) < 1e-12 && abs(sp_fmm$y[2L] - 3.375) < 1e-10 && length(sp_grid$x) == 5L &&
                        abs(sf_per(0) - sf_per(3)) < 1e-12 && abs(sf_per(1, deriv = 1L)) < 20 && sf_mon(1.5) > 1,
            optim_chk = abs(op1$minimum - 1.5) < 1e-4 && abs(op_max$maximum - 2) < 1e-4 &&
                        max(abs(o_nm$par - c(1, 1))) < 1e-2 && max(abs(o_bfgs$par - c(1, 1))) < 1e-4 && all(dim(o_bfgs$hessian) == c(2L, 2L)) &&
                        max(abs(o_cg$par - c(1, -2))) < 1e-3 && abs(o_box$par[1L] - 0) < 1e-6 && abs(o_box$par[2L] - 0.5) < 1e-4 &&
                        is.finite(o_sann$value) && abs(nb1$par[1L] - 1.5) < 1e-5 && abs(nb1$par[2L] - 2) < 1e-5 &&
                        max(abs(nb2$par - c(1, -1))) < 1e-4 && max(abs(nl_m$estimate - c(2, -1))) < 1e-4 && all(dim(nl_m$hessian) == c(2L, 2L)),
            nonlocal_ok = early_ret == 777 && early_opt_gr == 888
        )
        "#,
    )?;
    if !stdout.contains("with absolute error <") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing print.integrate output in `{stdout}`"),
        });
    }
    Ok(())
}

/// Verifies Phase 5.4 descriptive statistics, `dist`/`as.matrix`, `fft`/signal, quadrature/splines, and `optim`.
///
/// # Returns
/// `Ok(())` when all Phase 5.4 checks and error diagnostics pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_4_numerics_fft_splines_and_optim_suite() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_descriptive_dist_and_signal(&mut sess)?;
    verify_quadrature_splines_and_optim(&mut sess)?;

    assert_err_cases(&[
        ("cov(1:4)", "supply both"),
        ("cov(1:4, 1:3)", "incompatible dimensions"),
        ("var(array(1:8, c(2, 2, 2)))", "requires a numeric vector"),
        ("mvfft(array(1:8, c(2, 2, 2)))", "requires a matrix"),
        ("filter(1:5, 1, method = 'bad')", "invalid filter method"),
        ("acf(1:5, type = 'bad')", "invalid acf type"),
        ("ccf(1:5, 1:5, type = 'bad')", "invalid ccf type"),
        ("approx(1:3, 1:3, method = 'bad')", "unknown approx method"),
        ("approx(1:3, 1:3, rule = 9L)", "must be 1 or 2"),
        (
            ".rook_approxfun_eval(999L, 1.0)",
            "invalid approxfun handle",
        ),
        (
            ".rook_splinefun_eval(999L, 1.0, 0L)",
            "invalid splinefun handle",
        ),
        (
            "sf <- splinefun(1:4, 1:4); sf(2, deriv = 5L)",
            "between 0 and 3",
        ),
        ("uniroot(function(x) x, interval = 1)", "length 2"),
        (
            "uniroot(function(x) x, interval = c(1, NA))",
            "missing values",
        ),
        ("uniroot(function(x) c(x, x), c(-1, 1))", "scalar"),
        ("uniroot(function(x) NA_real_, c(-1, 1))", "NA/NaN"),
        (
            "optim(c(0, 0), function(p) sum(p^2), gr = function(p) 1, method = 'BFGS')",
            "evaluated to length 1",
        ),
    ])
}

/// Verifies positive edge cases and non-local restart propagation across `stats_numerics.rs`.
///
/// # Returns
/// `Ok(())` when all positive edge assertions pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_numerics_positive_edges() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        q_def <- quantile(1:5)
        m_def <- mad(1:5)
        v_pair_na <- var(1:4, c(2, 3, 4, NA), na.rm = TRUE)
        m_plain <- matrix(c(1, 2, 4, 2, 5, 9), 3L, 2L)
        df_named <- data.frame(a = c(1, 2, 4), b = c(2, 5, 9))
        cv_nn <- cov(m_plain, m_plain)
        cv_ny <- cov(m_plain, df_named)
        cv_yn <- cov(df_named, m_plain)
        cv_vm <- cov(1:3, m_plain)
        mh_true <- mahalanobis(3, TRUE, matrix(1, 1L, 1L))
        mh_vec_lgl <- mahalanobis(c(1, 2), c(TRUE, FALSE), diag(2))
        d_nolbl <- dist(matrix(1:4, 2L, 2L))
        am_mat <- as.matrix(matrix(1:4, 2L, 2L))
        am_vec <- as.matrix(1:3)
        am_def <- as.matrix.default(1:3)
        am_dist <- as.matrix.dist(d_nolbl)
        am_unh <- as.matrix(structure(1:3, class = "unhandled_am"))
        mv_vec <- mvfft(1:4)
        fl_mat <- filter(matrix(1:6, 3L, 2L), c(0.5, 0.5))
        fl_mat_cn <- filter(matrix(1:6, 3L, 2L, dimnames = list(NULL, c("c1", "c2"))), c(0.5, 0.5))
        iq_sub <- integrate(function(x) x, 0, 1, subdivisions = 20L)
        cc_cov <- ccf(1:8, 2:9, type = "covariance")
        ac_cor <- acf(1:8, type = "correlation")
        ac_par <- acf(1:8, type = "partial")
        ap_n0 <- approx(c(0, 1), c(0, 1), n = 0L)
        ap_1col <- approx(matrix(c(10, 20, 30), 3L, 1L), n = 2L)
        ap_3d <- approx(array(1:8, c(2L, 2L, 2L)), n = 2L)
        print.integrate(NULL)
        print.integrate(list(1))

        o_c1 <- optim(c(1), function(p) p^2, control = 1)
        o_c2 <- optim(c(1), function(p) p^2, control = list(1))
        o_c3 <- optim(c(1), function(p) p^2, control = list(maxit = new.env()))
        o_c4 <- optim(c(1), function(p) p^2, control = list(maxit = NA_real_))
        o_c5 <- optim(c(1), function(p) p^2, control = list(maxit = numeric(0)))
        o_ex1 <- optim(c(1), function(p, sc) sc * (p - 2)^2, sc = 3)
        o_ex2 <- optim(c(1), function(p, sc) sc * (p - 2)^2, NULL, 3)
        nl_no_h <- nlm(function(p) (p[1] - 1)^2, c(0), hessian = FALSE)

        nl_iq <- withRestarts(integrate(function(x) invokeRestart("bail", 101), 0, 1), bail = function(v) v)
        nl_op <- withRestarts(optimize(function(x) invokeRestart("bail", 102), c(0, 1)), bail = function(v) v)
        nl_nb <- withRestarts(nlminb(c(0), function(p) invokeRestart("bail", 103)), bail = function(v) v)
        nl_nlm <- withRestarts(nlm(function(p) invokeRestart("bail", 104), c(0)), bail = function(v) v)
        s3_fall <- median(structure(1:5, class = "unhandled_med"))

        list(
            q_m_ok = length(q_def) == 5L && is.finite(m_def) && is.finite(v_pair_na) && s3_fall == 3,
            cv_dn_ok = is.null(dimnames(cv_nn)) && !is.null(dimnames(cv_ny)) && !is.null(dimnames(cv_yn)) && all(dim(cv_vm) == c(1L, 2L)),
            mh_ok = mh_true == 4 && mh_vec_lgl == 4,
            am_ok = all(dim(am_mat) == c(2L, 2L)) && is.null(dimnames(am_vec)) && all(dim(am_def) == c(3L, 1L)) && all(dim(am_dist) == c(2L, 2L)) && all(dim(am_unh) == c(3L, 1L)),
            sig_ok = all(dim(mv_vec) == c(4L, 1L)) && all(dim(fl_mat) == c(3L, 2L)) && all(colnames(fl_mat_cn) == c("c1", "c2")) && abs(iq_sub$value - 0.5) < 1e-8 && abs(o_c5$par) < 1e-2 && cc_cov$type == "covariance" && ac_cor$type == "correlation" && ac_par$type == "partial",
            ap_ok = length(ap_n0$x) == 0L && length(ap_1col$y) == 2L && length(ap_3d$y) == 2L,
            opt_ok = abs(o_c1$par) < 1e-2 && abs(o_c2$par) < 1e-2 && abs(o_c3$par) < 1e-2 && abs(o_c4$par) < 1e-2 &&
                     abs(o_ex1$par - 2) < 1e-2 && abs(o_ex2$par - 2) < 1e-2 && is.null(nl_no_h$hessian),
            nl_ok = nl_iq == 101 && nl_op == 102 && nl_nb == 103 && nl_nlm == 104
        )
        "#,
    )?;
    Ok(())
}

/// Error cases for descriptive statistics, covariance, `mahalanobis`, `dist`, and `as.matrix`.
const NUMERICS_DESC_DIST_ERR_CASES: &[(&str, &str)] = &[
    (
        "withCallingHandlers(median('abc'), warning = function(w) stop('w_num'))",
        "w_num",
    ),
    (
        ".Random.seed <- 1L; optim(c(0), function(p) p^2, method = 'SANN')",
        ".Random.seed",
    ),
    ("median()", "missing"),
    ("median(new.env())", "cannot coerce"),
    ("median(1:3, na.rm = NA)", "missing value"),
    ("quantile(new.env())", "cannot coerce"),
    ("quantile(1:3, probs = new.env())", "cannot coerce"),
    ("quantile(1:3, na.rm = NA)", "missing value"),
    ("quantile(1:3, names = NA)", "missing value"),
    ("quantile(1:3, type = new.env())", "cannot coerce"),
    ("quantile(1:3, type = 99)", "type"),
    ("quantile(1:3, probs = -0.5)", "probs"),
    ("IQR(new.env())", "cannot coerce"),
    ("IQR(1:3, na.rm = NA)", "missing value"),
    ("IQR(1:3, type = new.env())", "cannot coerce"),
    ("IQR(1:3, type = 99)", "type"),
    ("IQR(c(1, NA), na.rm = FALSE)", "missing values"),
    ("mad(new.env())", "cannot coerce"),
    ("mad(1:3, center = new.env())", "cannot coerce"),
    ("mad(1:3, constant = new.env())", "cannot coerce"),
    ("mad(1:3, na.rm = NA)", "missing value"),
    ("mad(1:3, low = NA)", "missing value"),
    ("mad(1:3, high = NA)", "missing value"),
    ("fivenum(new.env())", "cannot coerce"),
    ("fivenum(1:3, na.rm = NA)", "missing value"),
    ("weighted.mean(new.env())", "cannot coerce"),
    ("weighted.mean(1:3, w = new.env())", "cannot coerce"),
    ("weighted.mean(1:3, 1:3, na.rm = NA)", "missing value"),
    ("weighted.mean(1:3, 1:2)", "same length"),
    ("sd(new.env())", "cannot coerce"),
    ("sd(1:3, na.rm = NA)", "missing value"),
    ("cov2cor()", "missing"),
    ("cov2cor(new.env())", "cannot coerce"),
    ("cov2cor(matrix(1:6, 2, 3))", "square"),
    ("var()", "missing"),
    ("var(1:3, na.rm = NA)", "missing value"),
    ("var(matrix(1:4, 2, 2), na.rm = NA)", "missing value"),
    (
        "cov(matrix(1:4, 2, 2), use = NA_character_)",
        "invalid 'use'",
    ),
    ("cov(matrix(1:4, 2, 2), use = 'bad')", "use"),
    (
        "cor(matrix(1:4, 2, 2), method = NA_character_)",
        "invalid 'method'",
    ),
    ("cor(matrix(1:4, 2, 2), method = 'bad')", "method"),
    ("cov(1:3, new.env())", "cannot coerce"),
    ("cov(data.frame(a = new.env()))", "cannot coerce"),
    (
        "cov(matrix(c(1, NA, 3, 4), 2, 2), use = 'all.obs')",
        "missing",
    ),
    ("cov(1:2, c(1, NA), use = 'all.obs')", "missing"),
    ("mahalanobis()", "missing"),
    ("mahalanobis(1:2)", "missing"),
    ("mahalanobis(1:2, c(0, 0))", "missing"),
    (
        "mahalanobis(1:2, c(0, 0), diag(2), inverted = NA)",
        "missing value",
    ),
    ("mahalanobis(1:2, c(0, 0), new.env())", "cannot coerce"),
    ("mahalanobis(1:2, NA, diag(2))", "missing value"),
    ("mahalanobis(1:2, new.env(), diag(2))", "cannot coerce"),
    ("mahalanobis(new.env(), c(0, 0), diag(2))", "cannot coerce"),
    ("mahalanobis(1:3, c(0, 0), diag(2))", "non-conformable"),
    ("dist()", "missing"),
    (
        "dist(matrix(1:4, 2, 2), method = NA_character_)",
        "invalid 'method'",
    ),
    ("dist(matrix(1:4, 2, 2), method = 'bad')", "distance"),
    ("dist(matrix(1:4, 2, 2), diag = NA)", "missing value"),
    ("dist(matrix(1:4, 2, 2), upper = NA)", "missing value"),
    ("dist(matrix(1:4, 2, 2), p = new.env())", "cannot coerce"),
    ("dist(new.env())", "cannot coerce"),
    (
        "print.dist(structure(1.0, class = 'dist'))",
        "missing 'Size'",
    ),
    ("print.dist(new.env())", "cannot coerce"),
    (
        "print.dist(structure(1.0, class = 'dist', Size = new.env()))",
        "cannot coerce",
    ),
    ("as.matrix.dist()", "missing"),
    (
        "as.matrix.dist(structure(1.0, class = 'dist'))",
        "missing 'Size'",
    ),
    ("as.matrix()", "missing"),
    ("as.matrix.default()", "missing"),
    ("as.matrix(new.env())", "cannot coerce"),
    (
        "as.matrix(structure(list(a = 'x', b = new.env()), class = 'data.frame', row.names = 1L))",
        "cannot coerce",
    ),
];

/// Error cases for `fft`, `convolve`, `filter`, `acf`, `ccf`, `polyroot`, `uniroot`, and `integrate`.
const NUMERICS_SIGNAL_ROOTS_ERR_CASES: &[(&str, &str)] = &[
    ("fft()", "missing"),
    ("fft(new.env())", "cannot coerce"),
    ("fft(1:4, inverse = NA)", "missing value"),
    ("fft(c(1, NA))", "non-finite"),
    ("mvfft()", "missing"),
    ("mvfft(new.env())", "cannot coerce"),
    ("mvfft(1:4, inverse = NA)", "missing value"),
    ("mvfft(c(1, NA))", "non-finite"),
    ("convolve(new.env(), 1:2)", "cannot coerce"),
    ("convolve(1:2, new.env())", "cannot coerce"),
    ("convolve(1:2, 1:2, conj = NA)", "missing value"),
    ("convolve(1:2, 1:2, type = NA_character_)", "invalid 'type'"),
    ("convolve(1:2, 1:2, type = 'bad')", "type"),
    (
        "convolve(1:3, 1:2, type = 'circular')",
        "length(x) == length(y)",
    ),
    ("filter()", "missing"),
    ("filter(1:4, new.env())", "cannot coerce"),
    ("filter(1:4, 1, method = NA_character_)", "invalid 'method'"),
    ("filter(1:4, 1, sides = new.env())", "cannot coerce"),
    ("filter(1:4, 1, circular = NA)", "missing value"),
    ("filter(1:4, 1, init = new.env())", "cannot coerce"),
    ("filter(new.env(), 1)", "cannot coerce"),
    ("filter(1:4, 1, method = 'recursive', init = 1:3)", "init"),
    ("acf(new.env())", "cannot coerce"),
    ("acf(1:5, lag.max = new.env())", "cannot coerce"),
    ("acf(1:5, lag.max = NA_integer_)", "invalid 'lag.max'"),
    ("acf(1:5, lag.max = -1L)", "invalid 'lag.max'"),
    ("acf(1:5, type = NA_character_)", "invalid 'type'"),
    ("acf(1:5, demean = NA)", "missing value"),
    ("acf(numeric(0))", "at least 2"),
    ("ccf(1:5, new.env())", "cannot coerce"),
    ("ccf(1:5, 1:5, type = NA_character_)", "invalid 'type'"),
    ("ccf(1:5, 1:3)", "equal length"),
    ("polyroot()", "missing"),
    ("polyroot(new.env())", "cannot coerce"),
    ("polyroot(c(1, NA))", "invalid polynomial"),
    ("uniroot()", "missing"),
    ("uniroot(123, c(-1, 1))", "not found"),
    ("uniroot(function(x) x)", "missing"),
    ("uniroot(function(x) x, new.env())", "cannot coerce"),
    (
        "uniroot(function(x) x, lower = new.env(), upper = 1)",
        "cannot coerce",
    ),
    (
        "uniroot(function(x) x, lower = 0, upper = new.env())",
        "cannot coerce",
    ),
    (
        "uniroot(function(x) x, c(-1, 1), tol = new.env())",
        "cannot coerce",
    ),
    (
        "uniroot(function(x) x, c(-1, 1), maxiter = new.env())",
        "cannot coerce",
    ),
    (
        "uniroot(function(x) x, c(-1, 1), extendInt = NA_character_)",
        "invalid 'extendInt'",
    ),
    (
        "uniroot(function(x) x, c(-1, 1), extendInt = 'bad')",
        "extendInt",
    ),
    ("uniroot(function(x) stop('u_err'), c(-1, 1))", "u_err"),
    ("uniroot(function(x) new.env(), c(-1, 1))", "cannot coerce"),
    ("integrate()", "missing"),
    ("integrate(123, 0, 1)", "not found"),
    ("integrate(function(x) x, new.env(), 1)", "cannot coerce"),
    ("integrate(function(x) x, 0, new.env())", "cannot coerce"),
    (
        "integrate(function(x) x, 0, 1, subdivisions = new.env())",
        "cannot coerce",
    ),
    (
        "integrate(function(x) x, 0, 1, rel.tol = new.env())",
        "cannot coerce",
    ),
    (
        "integrate(function(x) x, 0, 1, abs.tol = new.env())",
        "cannot coerce",
    ),
    ("integrate(function(x) stop('iq_err'), 0, 1)", "iq_err"),
];

/// Error cases for `approx`, `spline`, `optimize`, `optim`, `nlminb`, and `nlm`.
const NUMERICS_INTERP_OPTIM_ERR_CASES: &[(&str, &str)] = &[
    ("approx()", "missing"),
    ("approx(new.env())", "cannot coerce"),
    ("approx(new.env(), 1:2)", "cannot coerce"),
    ("approx(1:2, new.env())", "cannot coerce"),
    ("approx(list())", "xy.coords"),
    ("approx(list(x = 1:2))", "xy.coords"),
    ("approx(list(a = 1:2))", "xy.coords"),
    ("approx(list(x = new.env(), y = 1:2))", "cannot coerce"),
    ("approx(list(x = 1:2, y = new.env()))", "cannot coerce"),
    (
        "approx(structure(quote(f(1, 2, 3)), dim = c(2L, 2L)))",
        "cannot coerce",
    ),
    (
        "approx(1:3, 1:3, method = NA_character_)",
        "invalid 'method'",
    ),
    ("approx(1:3, 1:3, rule = new.env())", "cannot coerce"),
    ("approx(1:3, 1:3, rule = c(1L, 9L))", "must be 1 or 2"),
    ("approx(1:3, 1:3, f = new.env())", "cannot coerce"),
    ("approx(1, 1)", "at least 2"),
    ("approx(1:3, 1:3, xout = new.env())", "cannot coerce"),
    ("approx(1:3, 1:3, n = new.env())", "cannot coerce"),
    (".rook_approxfun_eval(new.env(), 1)", "cannot coerce"),
    ("af <- approxfun(1:3, 1:3); af(new.env())", "cannot coerce"),
    ("spline(new.env())", "cannot coerce"),
    (
        "spline(1:3, 1:3, method = NA_character_)",
        "invalid 'method'",
    ),
    ("spline(1:3, 1:3, method = 'bad')", "spline"),
    (
        "spline(c(0, 1, 2), c(0, 1, 2), method = 'periodic')",
        "periodic",
    ),
    ("spline(1:3, 1:3, xout = new.env())", "cannot coerce"),
    ("spline(1:3, 1:3, n = new.env())", "cannot coerce"),
    ("spline(1:3, 1:3, xmin = new.env())", "cannot coerce"),
    ("spline(1:3, 1:3, xmax = new.env())", "cannot coerce"),
    (".rook_splinefun_eval(new.env(), 1, 0L)", "cannot coerce"),
    ("sf <- splinefun(1:3, 1:3); sf(new.env())", "cannot coerce"),
    (
        "sf <- splinefun(1:3, 1:3); sf(1, deriv = new.env())",
        "cannot coerce",
    ),
    ("optimize()", "missing"),
    ("optimize(123, c(0, 1))", "not found"),
    ("optimize(function(x) x, new.env())", "cannot coerce"),
    (
        "optimize(function(x) x, c(0, 1), maximum = NA)",
        "missing value",
    ),
    (
        "optimize(function(x) x, c(0, 1), tol = new.env())",
        "cannot coerce",
    ),
    ("optimize(function(x) stop('op_err'), c(0, 1))", "op_err"),
    ("optim()", "missing"),
    ("optim(new.env(), function(p) 0)", "cannot coerce"),
    ("optim(c(0))", "missing"),
    ("optim(c(0), 123)", "not found"),
    ("optim(c(0), function(p) p^2, gr = 123)", "not found"),
    (
        "optim(c(0), function(p) p^2, method = NA_character_)",
        "invalid 'method'",
    ),
    ("optim(c(0), function(p) p^2, method = 'bad')", "method"),
    (
        "optim(c(0), function(p) p^2, lower = new.env())",
        "cannot coerce",
    ),
    (
        "optim(c(0), function(p) p^2, upper = new.env())",
        "cannot coerce",
    ),
    (
        "optim(c(0), function(p) p^2, hessian = NA)",
        "missing value",
    ),
    (
        "optim(c(0), function(p) p^2, gr = function(p) stop('gr_err'), method = 'BFGS')",
        "gr_err",
    ),
    (
        "optim(c(0), function(p) p^2, gr = function(p) new.env(), method = 'BFGS')",
        "cannot coerce",
    ),
    ("nlminb()", "missing"),
    ("nlminb(new.env(), function(p) 0)", "cannot coerce"),
    ("nlminb(c(0))", "missing"),
    ("nlminb(c(0), 123)", "not found"),
    ("nlminb(c(0), function(p) p^2, gradient = 123)", "not found"),
    (
        "nlminb(c(0), function(p) p^2, lower = new.env())",
        "cannot coerce",
    ),
    (
        "nlminb(c(0), function(p) p^2, upper = new.env())",
        "cannot coerce",
    ),
    ("nlminb(c(0), function(p) stop('nb_err'))", "nb_err"),
    ("nlm()", "missing"),
    ("nlm(123, c(0))", "not found"),
    ("nlm(function(p) sum(p^2), new.env())", "cannot coerce"),
    (
        "nlm(function(p) sum(p^2), c(0), hessian = NA)",
        "missing value",
    ),
    (
        "nlm(function(p) sum(p^2), c(0), gradtol = new.env())",
        "cannot coerce",
    ),
    (
        "nlm(function(p) sum(p^2), c(0), steptol = new.env())",
        "cannot coerce",
    ),
    (
        "nlm(function(p) sum(p^2), c(0), iterlim = new.env())",
        "cannot coerce",
    ),
    ("nlm(function(p) stop('nlm_err'), c(0))", "nlm_err"),
];

/// Exhaustive edge, non-local control-flow, and error-path tests for `stats_numerics.rs`.
///
/// # Returns
/// `Ok(())` when all numerics edge and error paths pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_numerics_edge_and_error_coverage() -> RookResult<()> {
    verify_numerics_positive_edges()?;
    assert_err_cases(NUMERICS_DESC_DIST_ERR_CASES)?;
    assert_err_cases(NUMERICS_SIGNAL_ROOTS_ERR_CASES)?;
    assert_err_cases(NUMERICS_INTERP_OPTIM_ERR_CASES)
}
