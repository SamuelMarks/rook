// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 5 integration tests for PRNG, distributions, numerics, `lm`/`glm`, and `"htest"`.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::FileId;
use rook_error::{RookError, RookResult};
use rook_eval::RSession;
use rook_eval::value::{EvalOutput, RVal};

/// Evaluates `src` in a fresh [`RSession`] and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source snippet.
///
/// # Returns
/// `(EvalOutput, captured_stdout)`.
///
/// # Errors
/// Propagates lexical, parse, or runtime errors.
fn run_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut session = RSession::default();
    let out = session.eval_source(FileId::MIN, src)?;
    let stdout = session.take_stdout();
    Ok((out, stdout))
}

/// Evaluates an R snippet returning a named `list` of `logical(1)` assertions and verifies all are `TRUE`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of boolean assertions.
///
/// # Returns
/// Captured stdout string.
///
/// # Errors
/// Names the first failing check if any element is not `TRUE`.
fn assert_checks(src: &str) -> RookResult<String> {
    let (out, stdout) = run_r(src)?;
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("expected RVal::List, got {:?}", out.value),
        });
    };
    let names = lb.attrs.names.clone().unwrap_or_default();
    for (idx, elem) in lb.elems.iter().enumerate() {
        if *elem != RVal::scalar_bool(true) {
            let nm = names
                .get(idx)
                .and_then(Option::as_deref)
                .unwrap_or("<unnamed>");
            return Err(RookError::ToolQualityGate {
                tool: "phase5_stats_tests",
                message: format!("check '{nm}' (#{idx}) failed: got {elem:?}"),
            });
        }
    }
    Ok(stdout)
}

/// Verifies that evaluating `src` fails with an error message containing `expected_substr`.
///
/// # Arguments
/// * `src` - R snippet expected to raise a runtime error.
/// * `expected_substr` - Substring expected in the error diagnostic.
///
/// # Returns
/// `Ok(())` when the expected error occurs.
///
/// # Errors
/// Fails if `src` succeeds or raises an unrelated error.
fn assert_err(src: &str, expected_substr: &str) -> RookResult<()> {
    let mut session = RSession::default();
    match session.eval_source(FileId::MIN, src) {
        Ok(val) => Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("expected error '{expected_substr}' for `{src}`, got {val:?}"),
        }),
        Err(err) => {
            let msg = err.to_string();
            if msg.contains(expected_substr) {
                Ok(())
            } else {
                Err(RookError::ToolQualityGate {
                    tool: "phase5_stats_tests",
                    message: format!("expected '{expected_substr}' in `{msg}` for `{src}`"),
                })
            }
        }
    }
}

/// Verifies Phase 5.1 deterministic PRNG, `.Random.seed` round-tripping, `RNGkind`, `RNGversion`, and `sample`.
#[test]
fn phase5_1_prng_and_sampling_suite() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        k0 <- RNGkind()
        set.seed(12345L)
        saved <- .Random.seed
        a1 <- runif(4L)
        n1 <- rnorm(4L)
        .Random.seed <- saved
        a2 <- runif(4L)
        n2 <- rnorm(4L)

        prev_k <- RNGkind("L'Ecuyer-CMRG", "Box-Muller", "Rounding")
        set.seed(99L)
        le1 <- rnorm(3L)
        set.seed(99L)
        le2 <- rnorm(3L)

        prev_v <- RNGversion("4.6.0")
        set.seed(NULL)
        u_null <- runif(2L)

        set.seed(77L, kind = "Xoshiro256++", normal.kind = "Inversion", sample.kind = "Rejection")
        s_num1 <- sample(6L, 4L)
        s_flt <- sample(0.5)
        cls_one <- structure(5L, class = "myint")
        s_cls <- sample(cls_one, 1L)
        s_chr <- sample(c("a", "b", "c", "d"), size = 10L, replace = TRUE, prob = c(0.1, 0.2, 0.3, 0.4))
        s_no_rep_p <- sample.int(8L, size = 4L, replace = FALSE, prob = c(1, 2, 3, 4, 5, 6, 7, 8))
        s_hash_t <- sample.int(1000L, size = 5L, replace = FALSE, useHash = TRUE)
        s_hash_f <- sample.int(20L, size = 5L, replace = FALSE, useHash = FALSE)
        s_def_sz <- sample.int(5L)

        list(
            k0_len = length(k0) == 3L,
            seed_repro_u = all(a1 == a2),
            seed_repro_n = all(n1 == n2),
            prev_k_mt = prev_k[1L] == "Mersenne-Twister",
            lecuyer_repro = all(le1 == le2),
            prev_v_ok = prev_v[1L] == "L'Ecuyer-CMRG",
            null_seed_ok = length(u_null) == 2L && all(u_null >= 0 & u_null <= 1),
            s_num1_ok = length(s_num1) == 4L && all(s_num1 >= 1L & s_num1 <= 6L),
            s_flt_empty = s_flt == 0.5 && length(sample(numeric(0))) == 0L,
            s_cls_val = unclass(s_cls) == 5L,
            s_chr_len = length(s_chr) == 10L,
            s_no_rep_p_len = length(unique(s_no_rep_p)) == 4L,
            s_hash_t_len = length(unique(s_hash_t)) == 5L,
            s_hash_f_len = length(unique(s_hash_f)) == 5L,
            s_def_perm = all(sort(s_def_sz) == 1:5)
        )
        "#,
    )?;

    assert_err(
        ".Random.seed <- 'bad'; runif(1)",
        ".Random.seed is not an integer vector",
    )?;
    assert_err(
        ".Random.seed <- list(1L); runif(1)",
        ".Random.seed is not an integer vector",
    )?;
    assert_err(
        "delayedAssign('.Random.seed', 1L); runif(1)",
        ".Random.seed is not an integer vector",
    )?;
    assert_err("set.seed()", "missing")?;
    assert_err("set.seed(NA_integer_)", "not a valid integer")?;
    assert_err("RNGversion()", "missing")?;
    assert_err("sample()", "missing")?;
    assert_err("sample.int(-3)", "invalid first argument")?;
    assert_err("sample.int(5, -1)", "invalid 'size' argument")?;
    assert_err("sample.int(5, 2, prob = c(1, NA, 1, 1, 1))", "NA")?;
    Ok(())
}

/// Verifies Phase 5.2 unary S3 `Math` special functions and multi-argument special functions (`bessel*`, `choose`, `psigamma`).
#[test]
fn phase5_2_special_math_suite() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        w_cnt <- 0L
        withCallingHandlers({
            bad_acosh <- acosh(0.5)
            bad_atanh <- atanh(2.0)
            bad_gam <- gamma(-1.0)
            non_int_ch <- choose(5, 2.5)
            non_int_lch <- lchoose(5, 2.5)
            rec_beta <- beta(c(1, 2, 3), c(2, 3))
        }, warning = function(w) {
            w_cnt <<- w_cnt + 1L
            invokeRestart("muffleWarning")
        })

        Math.myvec <- function(x, ...) structure(get(.Generic)(unclass(x)) * 10, class = "myvec")
        mv <- structure(0, class = "myvec")
        s3_res <- cosh(mv)

        m_a <- matrix(c(1, 2, 3, 4), nrow = 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
        mb <- beta(m_a, 2)

        list(
            hyp = abs(cosh(1)^2 - sinh(1)^2 - 1) < 1e-12 && abs(tanh(0.5) - sinh(0.5)/cosh(0.5)) < 1e-12,
            invhyp = abs(acosh(cosh(1.3)) - 1.3) < 1e-12 && abs(asinh(sinh(-0.7)) + 0.7) < 1e-12 && abs(atanh(tanh(0.4)) - 0.4) < 1e-12,
            trigpi = cospi(1) == -1 && sinpi(0.5) == 1 && abs(tanpi(0.25) - 1) < 1e-12 && is.nan(tanpi(0.5)),
            gam_fam = abs(gamma(5) - 24) < 1e-11 && abs(lgamma(5) - log(24)) < 1e-12 && abs(factorial(5) - 120) < 1e-10 && abs(lfactorial(5) - log(120)) < 1e-12,
            poly_gam = abs(digamma(1) + 0.5772156649015329) < 1e-12 && abs(trigamma(1) - pi^2 / 6) < 1e-12 && abs(psigamma(2, 1) - (pi^2 / 6 - 1)) < 1e-11,
            erf_chk = abs(erf(0)) < 1e-15 && abs(erf(0.8) + erfc(0.8) - 1) < 1e-14,
            beta_chk = abs(beta(2, 3) - 1/12) < 1e-13 && abs(lbeta(2, 3) - log(1/12)) < 1e-13,
            choose_chk = choose(6, 2) == 15 && abs(lchoose(6, 2) - log(15)) < 1e-13,
            atan2_chk = abs(atan2(1, 1) - pi / 4) < 1e-14,
            bessel_chk = besselJ(0, 0) == 1 && besselI(1.5, 0, expon.scaled = TRUE) < besselI(1.5, 0, expon.scaled = FALSE) &&
                         besselK(1.5, 1, expon.scaled = TRUE) > besselK(1.5, 1, expon.scaled = FALSE) && is.finite(besselY(2.0, 1)),
            na_vs_nan = is.na(beta(NA_real_, 2)) && !is.nan(beta(NA_real_, 2)) && is.nan(beta(NaN, 2)),
            empty_ok = length(beta(numeric(0), 2)) == 0L,
            mat_dims = all(dim(mb) == c(2L, 2L)) && all(rownames(mb) == c("r1", "r2")),
            s3_math = unclass(s3_res) == 10,
            warnings_seen = is.nan(bad_acosh) && is.nan(bad_atanh) && is.nan(bad_gam) && is.finite(non_int_ch) && is.finite(non_int_lch) && length(rec_beta) == 3L && w_cnt >= 4L
        )
        "#,
    )?;

    assert_err("psigamma()", "missing")?;
    assert_err("besselI()", "missing")?;
    assert_err("beta(1)", "missing")?;
    assert_err("beta()", "missing")?;
    Ok(())
}

/// Verifies Phase 5.3 all 20 `d/p/q/r` distribution families, `ptukey`/`qtukey`, `p.adjust`, and `stats::*`.
#[test]
fn phase5_3_all_twenty_distributions_suite() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        set.seed(2026L)
        m_in <- matrix(c(0.2, 0.7), nrow = 1L)
        dn_mat <- stats::dnorm(m_in)

        w_seen <- 0L
        withCallingHandlers({
            na_rng1 <- rnorm(2L, mean = numeric(0))
            na_rng2 <- rnorm(2L, mean = NA_real_)
            na_rng3 <- rbinom(2L, size = 5L, prob = -0.2)
            bad_gam_sc <- dgamma(1, shape = 2, scale = -1)
            bad_nb_mu <- dnbinom(1, size = -1, mu = 2)
        }, warning = function(w) {
            w_seen <<- w_seen + 1L
            invokeRestart("muffleWarning")
        })

        # Big binomial draw exceeding i32::MAX exercises `fits_i32 = false` fallback to double!
        big_bin <- rbinom(2L, size = 5e9, prob = 0.9)

        rm_named <- rmultinom(3L, size = 10L, prob = c(a = 0.2, b = 0.3, c = 0.5))
        padj <- p.adjust(c(p1 = 0.01, p2 = 0.04, p3 = 0.20), method = "BH", n = 4L)

        list(
            norm_rt = abs(qnorm(pnorm(1.25, 1, 2), 1, 2) - 1.25) < 1e-11 && length(rnorm(c(10, 20, 30))) == 3L && length(rnorm(0L)) == 0L,
            norm_upper_log = abs(qnorm(pnorm(1.5, lower.tail = FALSE, log.p = TRUE), lower.tail = FALSE, log.p = TRUE) - 1.5) < 1e-11,
            unif_rt = dunif(0.5, 0, 2) == 0.5 && abs(qunif(punif(0.7, 0, 2), 0, 2) - 0.7) < 1e-12 && length(runif(3L)) == 3L,
            exp_rt = abs(dexp(1, 2) - 2 * exp(-2)) < 1e-13 && abs(qexp(pexp(1.3, 2), 2) - 1.3) < 1e-12 && length(rexp(3L, 2)) == 3L,
            gamma_rt = abs(dgamma(2, shape = 3, scale = 0.5) - dgamma(2, shape = 3, rate = 2)) < 1e-13 &&
                       is.na(dgamma(2, shape = 3, scale = NA_real_)) &&
                       abs(qgamma(pgamma(2.1, 3, rate = 1.5), 3, rate = 1.5) - 2.1) < 1e-10 && length(rgamma(3L, 2, scale = 2)) == 3L,
            chisq_rt = dchisq(2, 4) > 0 && dchisq(2, 4, ncp = 1.5) > 0 &&
                       abs(qchisq(pchisq(3.2, 4), 4) - 3.2) < 1e-10 &&
                       abs(qchisq(pchisq(3.2, 4, ncp = 1.2), 4, ncp = 1.2) - 3.2) < 1e-7 &&
                       length(rchisq(2L, 4)) == 2L && length(rchisq(2L, 4, ncp = 1.5)) == 2L,
            t_rt = dt(0.5, 5) > 0 && dt(0.5, 5, ncp = 1.0) > 0 &&
                   abs(qt(pt(0.8, 5), 5) - 0.8) < 1e-10 &&
                   abs(qt(pt(0.8, 5, ncp = 1.0), 5, ncp = 1.0) - 0.8) < 1e-7 &&
                   length(rt(2L, 5)) == 2L && length(rt(2L, 5, ncp = 1.0)) == 2L,
            f_rt = df(1.2, 3, 5) > 0 && df(1.2, 3, 5, ncp = 1.0) > 0 &&
                   abs(qf(pf(1.4, 3, 5), 3, 5) - 1.4) < 1e-9 &&
                   abs(qf(pf(1.4, 3, 5, ncp = 1.0), 3, 5, ncp = 1.0) - 1.4) < 1e-6 &&
                   length(rf(2L, 3, 5)) == 2L && length(rf(2L, 3, 5, ncp = 1.0)) == 2L,
            beta_rt = dbeta(0.4, 2, 3) > 0 && dbeta(0.4, 2, 3, ncp = 1.0) > 0 &&
                      abs(qbeta(pbeta(0.4, 2, 3), 2, 3) - 0.4) < 1e-10 &&
                      abs(qbeta(pbeta(0.4, 2, 3, ncp = 1.0), 2, 3, ncp = 1.0) - 0.4) < 1e-6 &&
                      length(rbeta(2L, 2, 3)) == 2L && length(rbeta(2L, 2, 3, ncp = 1.0)) == 2L,
            lnorm_rt = dlnorm(1.5, 0, 1) > 0 && abs(qlnorm(plnorm(1.5, 0.2, 0.5), 0.2, 0.5) - 1.5) < 1e-11 && length(rlnorm(2L)) == 2L,
            weibull_rt = dweibull(1.2, 2, 1.5) > 0 && abs(qweibull(pweibull(1.2, 2, 1.5), 2, 1.5) - 1.2) < 1e-11 && length(rweibull(2L, 2)) == 2L,
            cauchy_rt = dcauchy(0.5) > 0 && abs(qcauchy(pcauchy(0.5)) - 0.5) < 1e-12 && length(rcauchy(2L)) == 2L,
            logis_rt = dlogis(0.5) > 0 && abs(qlogis(plogis(0.5)) - 0.5) < 1e-12 && length(rlogis(2L)) == 2L,
            binom_rt = abs(dbinom(2, 5, 0.4) - 10 * 0.4^2 * 0.6^3) < 1e-13 &&
                       qbinom(pbinom(2, 5, 0.4), 5, 0.4) == 2 &&
                       typeof(rbinom(3L, 5, 0.4)) == "integer" && length(rbinom(0L, 5, 0.4)) == 0L &&
                       typeof(big_bin) == "double",
            pois_rt = dpois(3, 2.5) > 0 && qpois(ppois(3, 2.5), 2.5) == 3 && typeof(rpois(3L, 2.5)) == "integer",
            geom_rt = dgeom(2, 0.3) > 0 && qgeom(pgeom(2, 0.3), 0.3) == 2 && typeof(rgeom(3L, 0.3)) == "integer",
            nbinom_rt = abs(dnbinom(3, size = 4, mu = 6) - dnbinom(3, size = 4, prob = 4/10)) < 1e-13 &&
                        dnbinom(0, size = 4, mu = 0) == 1 &&
                        is.na(dnbinom(1, size = NA_real_, mu = 2)) && is.nan(dnbinom(1, size = NaN, mu = 2)) &&
                        length(dnbinom(1, size = numeric(0), mu = 2)) == 0L &&
                        qnbinom(pnbinom(3, size = 4, prob = 0.4), size = 4, prob = 0.4) == 3 &&
                        typeof(rnbinom(3L, size = 4, mu = 2)) == "integer",
            hyper_rt = dhyper(2, 10, 15, 5) > 0 && qhyper(phyper(2, 10, 15, 5), 10, 15, 5) == 2 && typeof(rhyper(3L, 10, 15, 5)) == "integer",
            wilcox_rt = dwilcox(4, 3, 4) > 0 && qwilcox(pwilcox(4, 3, 4), 3, 4) == 4 && typeof(rwilcox(nn = 3L, m = 3, n = 4)) == "double",
            signrank_rt = dsignrank(3, 4) > 0 && qsignrank(psignrank(3, 4), 4) == 3 && typeof(rsignrank(nn = 3L, n = 4)) == "double",
            multinom_rt = abs(dmultinom(c(1, 2), size = 3, prob = c(1, 1)) - 0.375) < 1e-13 &&
                          abs(exp(dmultinom(c(1, 2), prob = c(0.5, 0.5), log = TRUE)) - 0.375) < 1e-13 &&
                          is.na(dmultinom(c(1, NA), prob = c(0.5, 0.5))) &&
                          is.nan(dmultinom(c(1, 2), size = NaN, prob = c(0.5, 0.5))) &&
                          all(dim(rm_named) == c(3L, 3L)) && all(colSums(rm_named) == 10L) && all(rownames(rm_named) == c("a", "b", "c")),
            tukey_rt = abs(qtukey(ptukey(3.5, nmeans = 4, df = 12), nmeans = 4, df = 12) - 3.5) < 1e-4,
            padj_rt = length(p.adjust.methods) == 8L && all(names(padj) == c("p1", "p2", "p3")) && padj[1L] < padj[3L],
            mat_preserve = all(dim(dn_mat) == c(1L, 2L)),
            na_warns = all(is.na(na_rng1)) && all(is.na(na_rng2)) && all(is.na(na_rng3)) && is.nan(bad_gam_sc) && is.nan(bad_nb_mu) && w_seen >= 3L
        )
        "#,
    )?;

    assert_err("dgamma(1, shape = 2, rate = 1, scale = 1)", "not both")?;
    assert_err("dnbinom(1, size = 2, prob = 0.5, mu = 2)", "both specified")?;
    assert_err("dnbinom(1, size = 2)", "missing")?;
    assert_err("rnorm(-1)", "invalid arguments")?;
    assert_err("dnorm()", "missing")?;
    assert_err("pnorm()", "missing")?;
    assert_err("rnorm()", "missing")?;
    assert_err("rmultinom()", "missing")?;
    assert_err("rmultinom(2)", "missing")?;
    assert_err("rmultinom(2, -1, c(0.5, 0.5))", "invalid 'size'")?;
    assert_err("rmultinom(2, 5)", "missing")?;
    assert_err("rmultinom(2, 5, c(0.5, NA))", "finite and non-negative")?;
    assert_err("p.adjust()", "missing")?;
    assert_err("p.adjust(c(0.1, 0.2), n = -1)", "invalid 'n'")?;
    Ok(())
}

/// Verifies Phase 5.4 descriptive statistics, `dist`/`as.matrix`, `fft`/signal, quadrature/splines, and `optim`/`nlminb`/`nlm`.
#[test]
fn phase5_4_numerics_fft_splines_and_optim_suite() -> RookResult<()> {
    let stdout = assert_checks(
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

        # FFT, convolution, filter, acf/pacf/ccf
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

        # Root-finding, quadrature, interpolation, splines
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

        # Optimization suite + non-local control flow preservation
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
                      inherits(ac, "acf") && inherits(pc, "acf") && inherits(cc, "acf"),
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

    assert_err("cov(1:4)", "supply both")?;
    assert_err("cov(1:4, 1:3)", "incompatible dimensions")?;
    assert_err("var(array(1:8, c(2, 2, 2)))", "requires a numeric vector")?;
    assert_err("mvfft(array(1:8, c(2, 2, 2)))", "requires a matrix")?;
    assert_err("filter(1:5, 1, method = 'bad')", "invalid filter method")?;
    assert_err("acf(1:5, type = 'bad')", "invalid acf type")?;
    assert_err("ccf(1:5, 1:5, type = 'bad')", "invalid ccf type")?;
    assert_err("approx(1:3, 1:3, method = 'bad')", "unknown approx method")?;
    assert_err("approx(1:3, 1:3, rule = 9L)", "must be 1 or 2")?;
    assert_err(
        ".rook_approxfun_eval(999L, 1.0)",
        "invalid approxfun handle",
    )?;
    assert_err(
        ".rook_splinefun_eval(999L, 1.0, 0L)",
        "invalid splinefun handle",
    )?;
    assert_err(
        "sf <- splinefun(1:4, 1:4); sf(2, deriv = 5L)",
        "between 0 and 3",
    )?;
    assert_err("uniroot(function(x) x, interval = 1)", "length 2")?;
    assert_err(
        "uniroot(function(x) x, interval = c(1, NA))",
        "missing values",
    )?;
    assert_err("uniroot(function(x) c(x, x), c(-1, 1))", "scalar")?;
    assert_err("uniroot(function(x) NA_real_, c(-1, 1))", "NA/NaN")?;
    assert_err(
        "optim(c(0, 0), function(p) sum(p^2), gr = function(p) 1, method = 'BFGS')",
        "evaluated to length 1",
    )?;
    Ok(())
}

/// Verifies Phase 5.5.1–5.5.2 Wilkinson-Rogers formulas, contrasts, `model.frame`, `model.matrix`, `lm`, `predict.lm`, and `anova.lm`.
#[test]
fn phase5_5_formulas_contrasts_and_lm_suite() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        f_parsed <- as.formula("y ~ (a + b)^2 - a:b + I(a^2) + offset(off) - 1", env = globalenv())
        trm <- terms(f_parsed)
        trm_del <- delete.response(trm)
        f_plus0 <- terms(y ~ a + 0)
        f_plus1 <- terms(y ~ 0 + a + 1)
        f_min0 <- terms(y ~ a - 0)
        f_un <- terms(y ~ +a + (-1) + (-b))
        f_dbl <- terms(y ~ a - 1.0 + 0.0)

        df_na <- data.frame(
            y = c(2, 4, NA, 8, 10),
            x = c(1, 2, 3, 4, 5),
            g = factor(c("a", "b", "a", "b", "a")),
            o = ordered(c("lo", "md", "hi", "lo", "md"), levels = c("lo", "md", "hi")),
            ch = c("p", NA, "q", "p", "q"),
            lg = c(TRUE, FALSE, TRUE, NA, TRUE),
            rw = as.raw(1:5),
            cx = c(1+0i, 2+0i, 3+0i, 4+0i, 5+0i)
        )
        df_na$mat <- cbind(m1 = 1:5, m2 = c(10, 20, 30, 40, 50))
        df_omit <- na.omit(df_na)
        df_pass <- na.pass(df_na)
        v_omit <- na.omit(c(1, NA, 3))
        v_clean <- na.omit(c(1, 2, 3))

        # Contrasts
        ct3 <- contr.treatment(3L)
        ct_id <- contr.treatment(c("a", "b"), contrasts = FALSE)
        cs3 <- contr.sum(3L)
        cs_id <- contr.sum(3L, contrasts = FALSE)
        ch3 <- contr.helmert(3L)
        ch_id <- contr.helmert(3L, contrasts = FALSE)
        cp4 <- contr.poly(5L, scores = c(1, 2, 4, 7, 11))
        cp_id <- contr.poly(3L, contrasts = FALSE)

        fac <- factor(c("a", "b", "c", "a", "b", "c"))
        ord_f <- ordered(c("s", "m", "l"), levels = c("s", "m", "l"))
        c_ord_def <- contrasts(ord_f)
        c_unord_def <- contrasts(fac)
        contrasts(fac) <- "contr.sum"
        c_after <- contrasts(fac)

        df_mod <- data.frame(
            y = c(3.1, 5.0, 7.2, 8.9, 11.1, 13.0, 6.2, 8.1),
            x1 = c(1, 2, 3, 4, 5, 6, 2, 3),
            x2 = c(0, 1, 0, 1, 0, 1, 2, 2),
            g = factor(c("A", "A", "B", "B", "C", "C", "A", "B")),
            w = c(1, 1, 2, 2, 1, 1, 1, 0),
            off = rep(0.5, 8L),
            keep = c(TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, TRUE)
        )
        mf <- model.frame(y ~ x1 + g + offset(off), data = df_mod, weights = w, subset = keep)
        mf_idem <- model.frame(mf)
        mm_noint <- model.matrix(~ g + x1 - 1, data = df_mod)
        mm_inter_only <- model.matrix(~ g:x1 - 1, data = df_mod)
        mm_custom <- model.matrix(~ g + x1, data = df_mod, contrasts.arg = list(g = "contr.helmert"))
        mm_matcol <- model.matrix(~ mat, data = df_omit)

        fit1 <- lm(y ~ x1, data = df_mod)
        fit2 <- lm(y ~ x1 + x2 + g, data = df_mod, x = TRUE)
        fit_dot <- lm(y ~ ., data = df_mod[, c("y", "x1", "x2")])
        fit_w <- lm(y ~ x1 + x2, data = df_mod, weights = w, offset = off)
        fit_noint <- lm(y ~ x1 - 1, data = df_mod)
        # Rank-deficient design (`dup == 2 * x1`)!
        df_alias <- data.frame(y = c(1, 3, 4, 7, 8), x1 = 1:5, dup = 2 * (1:5))
        fit_alias <- lm(y ~ x1 + dup, data = df_alias)

        lf_raw <- lm.fit(cbind(1, 1:5), c(2, 4, 6, 8, 10))
        lwf_raw <- lm.wfit(cbind(1, 1:5), c(3, 5, 7, 9, 11), w = rep(2, 5), offset = rep(1, 5))

        s2 <- summary(fit2)
        s_noint <- summary(fit_noint)
        print(fit2)
        print(s2)

        p_train <- predict(fit2)
        p_se <- predict(fit2, se.fit = TRUE)
        nd <- data.frame(x1 = c(2.5, 4.5), x2 = c(1, 0), g = factor(c("A", "C"), levels = c("A", "B", "C")))
        p_conf <- predict(fit2, newdata = nd, interval = "confidence")
        p_pred <- predict(fit1, newdata = data.frame(x1 = c(2, 4)), interval = "prediction", level = 0.90)

        an_seq <- anova(fit2)
        an_nest <- anova(fit1, fit2)
        print(an_seq)

        ll2 <- logLik(fit2)
        print(ll2)
        aic_one <- AIC(fit1)
        bic_one <- BIC(fit1)
        aic_ll <- AIC(ll2)
        aic_cmp <- AIC(fit1, fit2)
        ci2 <- confint(fit2)
        vc2 <- vcov(fit2)
        hv <- hatvalues(fit2)
        rs <- rstandard(fit2)
        rt_st <- rstudent(fit2)
        cd <- cooks.distance(fit2)

        coef.myobj <- function(object, ...) c(custom = 123)
        s3_coef <- coefficients(structure(list(), class = "myobj"))

        list(
            terms_ok = inherits(trm, "terms") && attr(trm, "intercept") == 0L && attr(trm_del, "response") == 0L &&
                       attr(f_plus0, "intercept") == 0L && attr(f_plus1, "intercept") == 1L && attr(f_min0, "intercept") == 1L &&
                       attr(f_un, "intercept") == 0L && attr(f_dbl, "intercept") == 0L,
            na_ok = nrow(df_omit) == 2L && inherits(attr(df_omit, "na.action"), "omit") && nrow(df_pass) == 5L &&
                    length(v_omit) == 2L && length(v_clean) == 3L && nrow(na.omit(df_omit)) == 2L,
            contr_ok = all(dim(ct3) == c(3L, 2L)) && all(dim(ct_id) == c(2L, 2L)) && all(colSums(cs3) == 0) &&
                       all(dim(cs_id) == c(3L, 3L)) && all(dim(ch3) == c(3L, 2L)) && all(dim(ch_id) == c(3L, 3L)) &&
                       colnames(cp4)[4] == "^4" && all(dim(cp_id) == c(3L, 3L)) &&
                       colnames(c_ord_def)[1] == ".L" && ncol(c_unord_def) == 2L && all(colSums(c_after) == 0),
            mf_mm_ok = identical(mf, mf_idem) && length(model.response(mf)) == 8L && is.null(model.response(model.frame(~ x1, data = df_mod))) &&
                       length(model.weights(mf)) == 8L && length(model.offset(mf)) == 8L &&
                       ncol(mm_noint) == 4L && ncol(mm_inter_only) == 3L && ncol(mm_custom) == 4L && ncol(mm_matcol) == 3L &&
                       all(dim(model.matrix(fit2)) == c(8L, 5L)) && all(dim(model.matrix(fit1)) == c(8L, 2L)),
            lm_fits = abs(coef(lf_raw)[2] - 2) < 1e-12 && abs(coef(lwf_raw)[2] - 2) < 1e-12 &&
                      fit_alias$rank == 2L && is.na(coef(fit_alias)["dup"]) &&
                      length(coef(fit_dot)) == 3L && nobs(fit_w) == 7L && s2$r.squared > 0.95 && s_noint$r.squared > 0.9,
            pred_ok = all(abs(p_train - fitted(fit2)) < 1e-12) && length(p_se$se.fit) == 8L &&
                      all(dim(p_conf) == c(2L, 3L)) && all(p_conf[, "lwr"] < p_conf[, "upr"]) &&
                      all(dim(p_pred) == c(2L, 3L)) && all(p_pred[, "lwr"] < p_pred[, "upr"]),
            anova_ok = nrow(an_seq) == 4L && nrow(an_nest) == 2L && is.finite(an_nest$F[2]),
            diag_ok = is.finite(aic_one) && is.finite(bic_one) && is.finite(aic_ll) && nrow(aic_cmp) == 2L &&
                      all(dim(ci2) == c(5L, 2L)) && all(dim(vc2) == c(5L, 5L)) &&
                      abs(deviance(fit1) - sum(resid(fit1)^2)) < 1e-11 && df.residual(fit2) == 3L &&
                      length(hv) == 8L && length(rs) == 8L && length(rt_st) == 8L && length(cd) == 8L &&
                      abs(sum(hv) - 5) < 1e-10 && s3_coef == 123
        )
        "#,
    )?;
    if !stdout.contains("Multiple R-squared:") || !stdout.contains("'log Lik.'") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing summary.lm / logLik print output in `{stdout}`"),
        });
    }

    assert_err("as.formula(123)", "cannot coerce")?;
    assert_err("as.formula('')", "empty formula")?;
    assert_err("terms(y ~ .)", "no 'data' argument")?;
    assert_err("terms(y ~ (a + b)^0)", "invalid power")?;
    assert_err("na.fail(c(1, NA))", "missing values")?;
    assert_err("na.fail(data.frame(a = c(1, NA)))", "missing values")?;
    assert_err("contr.treatment(0)", "at least 1 level")?;
    assert_err("contr.sum(1)", "not enough degrees of freedom")?;
    assert_err("contr.helmert(1)", "not enough degrees of freedom")?;
    assert_err("contr.poly(3, scores = c(1, 1, 2))", "not all distinct")?;
    assert_err(
        "f <- factor(c('a', 'b')); contrasts(f) <- 'bad'",
        "unknown contrast",
    )?;
    assert_err(
        "f <- factor(c('a', 'b', 'c')); contrasts(f) <- matrix(1, 2, 1)",
        "does not match",
    )?;
    assert_err("lm(~ x, data = data.frame(x = 1:3))", "two-sided formula")?;
    assert_err(
        "f <- lm(y ~ x, data = data.frame(y = 1:4, x = 1:4)); predict(f, interval = 'bad')",
        "invalid 'interval'",
    )?;
    Ok(())
}

/// Verifies Phase 5.5.3 `glm` and `glm.fit` across all 7 families, link functions, residuals, predictions, and `summary.glm`.
#[test]
fn phase5_5_glm_irls_all_families_suite() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        df_g <- data.frame(
            x = c(0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0),
            cnt = c(1, 2, 3, 5, 8, 12, 18, 28),
            cnt_lin = c(4, 6, 7, 9, 11, 13, 14, 16),
            pos = c(2.1, 1.7, 1.3, 1.0, 0.8, 0.6, 0.5, 0.4),
            bin = c(0, 0, 0, 1, 0, 1, 1, 1),
            lgl = c(FALSE, FALSE, FALSE, TRUE, FALSE, TRUE, TRUE, TRUE),
            fac = factor(c("no", "no", "no", "yes", "no", "yes", "yes", "yes")),
            succ = c(1, 2, 3, 5, 6, 8, 9, 10),
            fail = c(9, 8, 7, 5, 4, 2, 1, 0)
        )

        g_gaus <- glm(pos ~ x, family = "gaussian", data = df_g, x = TRUE)
        g_pois_log <- glm(cnt ~ x, family = poisson, data = df_g)
        g_pois_sq <- glm(cnt_lin ~ x, family = poisson(link = "sqrt"), data = df_g)
        g_pois_id <- glm(cnt_lin ~ x, family = poisson(link = identity), data = df_g)
        g_bin_lgt <- glm(bin ~ x, family = binomial(), data = df_g)
        g_bin_prb <- glm(lgl ~ x, family = binomial(link = probit), data = df_g)
        g_bin_cll <- glm(fac ~ x, family = binomial("cloglog"), data = df_g)
        g_bin_mat <- glm(cbind(succ, fail) ~ x, family = binomial, data = df_g)
        g_gam_inv <- glm(pos ~ x, family = Gamma(), data = df_g)
        g_gam_log <- glm(pos ~ x, family = Gamma(link = "log"), data = df_g)
        g_qbin <- glm(cbind(succ, fail) ~ x, family = quasibinomial(), data = df_g)
        g_qpois <- glm(cnt ~ x, family = quasipoisson(), data = df_g)
        g_q0 <- glm(pos ~ x, family = quasi(link = "identity", variance = "constant"), data = df_g)
        g_q1 <- glm(cnt ~ x, family = quasi(link = "log", variance = "mu"), data = df_g)
        g_q2 <- glm(pos ~ x, family = quasi(link = "log", variance = "mu^2"), data = df_g)
        g_q3 <- glm(cbind(succ, fail) ~ x, family = quasi(link = "logit", variance = "mu(1-mu)"), data = df_g)

        gf_raw <- glm.fit(cbind(1, df_g$x), df_g$cnt, family = poisson(), control = glm.control(epsilon = 1e-8, maxit = 30))

        sg_pois <- summary(g_pois_log)
        sg_gam <- summary(g_gam_log)
        sg_disp <- summary(g_qpois, dispersion = 1.5)
        print(g_pois_log)
        print(sg_pois)

        pr_link <- predict(g_bin_mat, type = "link", se.fit = TRUE)
        pr_resp <- predict(g_bin_mat, newdata = data.frame(x = c(1.0, 3.5)), type = "response", se.fit = TRUE)
        r_dev <- residuals(g_pois_log, type = "deviance")
        r_pea <- residuals(g_pois_log, type = "pearson")
        r_wrk <- residuals(g_pois_log, type = "working")
        r_rsp <- residuals.glm(g_pois_log, type = "response")

        vc_g <- vcov(g_pois_log)
        ci_g <- confint(g_pois_log)
        ll_p <- logLik(g_pois_log)
        ll_q <- logLik(g_qpois)
        an_g <- anova(glm(cnt ~ 1, family = poisson, data = df_g), g_pois_log)

        list(
            conv_all = g_gaus$converged && g_pois_log$converged && g_pois_sq$converged && g_pois_id$converged &&
                       g_bin_lgt$converged && g_bin_prb$converged && g_bin_cll$converged && g_bin_mat$converged &&
                       g_gam_inv$converged && g_gam_log$converged && g_qbin$converged && g_qpois$converged &&
                       g_q0$converged && g_q1$converged && g_q2$converged && g_q3$converged && gf_raw$converged,
            coef_match = max(abs(coef(gf_raw) - coef(g_pois_log))) < 1e-10 && coef(g_bin_mat)[2] > 0.5,
            disp_chk = sg_pois$dispersion == 1.0 && sg_gam$dispersion > 0 && sg_disp$dispersion == 1.5,
            pred_chk = length(pr_link$fit) == 8L && all(pr_resp$fit > 0 & pr_resp$fit < 1) && pr_resp$fit[1] < pr_resp$fit[2],
            res_chk = abs(sum(r_dev^2) - deviance(g_pois_log)) < 1e-9 && length(r_pea) == 8L && length(r_wrk) == 8L && length(r_rsp) == 8L,
            ic_chk = is.finite(AIC(g_gaus)) && is.finite(AIC(g_pois_log)) && is.finite(AIC(g_bin_mat)) && is.finite(AIC(g_gam_log)) &&
                     is.na(AIC(g_qpois)) && is.finite(ll_p) && is.na(ll_q) &&
                     all(dim(vc_g) == c(2L, 2L)) && all(dim(ci_g) == c(2L, 2L)) && nobs(g_pois_log) == 8L && nrow(an_g) == 2L
        )
        "#,
    )?;
    if !stdout.contains("Null Deviance:") || !stdout.contains("Residual deviance:") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing glm print output in `{stdout}`"),
        });
    }

    assert_err("poisson(link = 'badlink')", "unrecognized GLM link")?;
    assert_err("quasi(variance = 'badvar')", "unknown quasi variance")?;
    assert_err("glm.control(epsilon = 0)", "invalid 'epsilon'")?;
    assert_err("glm(~ x, data = data.frame(x = 1:3))", "two-sided formula")?;
    assert_err(
        "glm(y ~ x, family = binomial, data = data.frame(y = c(-0.2, 0.5), x = 1:2))",
        "0 <= y <= 1",
    )?;
    assert_err(
        "g <- glm(y ~ x, data = data.frame(y = 1:4, x = 1:4)); predict(g, type = 'bad')",
        "invalid predict.glm type",
    )?;
    assert_err(
        "g <- glm(y ~ x, data = data.frame(y = 1:4, x = 1:4)); residuals(g, type = 'bad')",
        "invalid residuals.glm type",
    )?;
    Ok(())
}

/// Verifies Phase 5.5.4 `"htest"` suite (`t.test`, `wilcox.test`, `chisq.test`, `fisher.test`, `prop.test`,
/// `binom.test`, `ks.test`, `var.test`, `cor.test`, `shapiro.test`) and `kmeans` clustering.
#[test]
fn phase5_5_htest_and_kmeans_suite() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        x1 <- c(2.1, 2.4, 2.8, 3.0, 3.2, 3.5)
        x2 <- c(1.0, 1.2, 1.5, 1.7, 1.9, 2.0)
        df_grp <- data.frame(val = c(x1, x2), grp = factor(rep(c("G1", "G2"), each = 6L)))

        # t.test
        tt_1s <- t.test(x1, mu = 2.0)
        tt_pr <- t.test(x1, x2, paired = TRUE, alternative = "greater")
        tt_wl <- t.test(x1, x2, alternative = "two.sided")
        tt_eq <- t.test(x1, x2, var.equal = TRUE, alternative = "less")
        tt_fm <- t.test(val ~ grp, data = df_grp, var.equal = TRUE)
        print(tt_1s)

        # wilcox.test
        wt_1e <- wilcox.test(x1, mu = 1.5, alternative = "greater")
        wt_1l <- wilcox.test(x1, mu = 4.0, alternative = "less")
        wt_1t <- wilcox.test(c(1, 1, 2, 3, 0), mu = 0, correct = TRUE)
        wt_pr <- wilcox.test(x1, x2, paired = TRUE)
        wt_2e <- wilcox.test(x1, x2)
        wt_2a <- wilcox.test(c(1, 1, 2, 3), c(4, 4, 5, 6), correct = FALSE, alternative = "less")
        wt_fm <- wilcox.test(val ~ grp, data = df_grp)

        # chisq.test & fisher.test
        mat22 <- matrix(c(12, 3, 4, 15), nrow = 2L)
        cq_y <- chisq.test(mat22)
        cq_ny <- chisq.test(mat22, correct = FALSE)
        cq_vec <- chisq.test(c("A", "A", "B", "B", "A", "B"), c("X", "X", "Y", "Y", "X", "Y"))
        cq_1d <- chisq.test(c(25, 25, 25, 25))
        cq_1p <- chisq.test(c(10, 30), p = c(1, 3), rescale.p = TRUE)

        ft_2s <- fisher.test(mat22)
        ft_ls <- fisher.test(mat22, alternative = "less")
        ft_gr <- fisher.test(mat22, alternative = "greater")
        ft_b0 <- fisher.test(matrix(c(0, 5, 5, 0), 2L), conf.int = FALSE)
        ft_b1 <- fisher.test(matrix(c(5, 0, 0, 5), 2L))
        ft_vc <- fisher.test(c(1, 1, 0, 0, 1, 0), c(1, 1, 0, 0, 0, 1))

        # prop.test & binom.test
        pt_1 <- prop.test(18, 20, p = 0.5, alternative = "greater")
        pt_1l <- prop.test(2, 20, p = 0.5, alternative = "less", correct = FALSE)
        pt_1t <- prop.test(10, 20)
        pt_2 <- prop.test(c(18, 5), c(20, 20))
        pt_2l <- prop.test(c(5, 18), c(20, 20), alternative = "less", correct = FALSE)
        pt_3 <- prop.test(cbind(c(10, 20, 30), c(30, 20, 10)))
        bt_1 <- binom.test(18, 20, p = 0.5)
        bt_pair <- binom.test(c(0, 10), alternative = "less")
        bt_all <- binom.test(c(10, 0), alternative = "greater")
        bt_p0 <- binom.test(0, 5, p = 0)
        bt_p1 <- binom.test(5, 5, p = 1)

        # ks.test, var.test, cor.test, shapiro.test
        ks_1 <- ks.test(c(-1.2, -0.4, 0.1, 0.6, 1.3), "pnorm", mean = 0, sd = 1)
        ks_2 <- ks.test(x1, x2)
        ks_g <- ks.test(x1, x2, alternative = "greater")
        ks_l <- ks.test(x1, x2, alternative = "less")
        ks_big <- ks.test(1:100, 201:300)

        vt_2s <- var.test(x1, x2)
        vt_ls <- var.test(x1, x2, alternative = "less")
        vt_gr <- var.test(x1, x2, alternative = "greater")
        vt_fm <- var.test(val ~ grp, data = df_grp)

        ct_p <- cor.test(x1, x2, method = "pearson")
        ct_pl <- cor.test(x1, x2, method = "pearson", alternative = "less")
        ct_pg <- cor.test(x1, x2, method = "pearson", alternative = "greater")
        ct_s <- cor.test(x1, x2, method = "spearman")
        ct_k <- cor.test(x1, x2, method = "kendall")

        sw_3 <- shapiro.test(c(1.0, 2.0, 4.0))
        sw_5 <- shapiro.test(c(1.0, 2.1, 2.9, 4.2, 5.0))
        sw_8 <- shapiro.test(c(-1.5, -0.8, -0.3, 0.0, 0.2, 0.7, 1.1, 1.6))
        sw_20 <- shapiro.test(qnorm((1:20) / 21))

        # kmeans clustering across all 4 algorithms
        pts <- rbind(
            matrix(c(0.0, 0.1, 0.2, 0.0, 0.1, 0.2), ncol = 2L),
            matrix(c(10.0, 10.1, 10.2, 10.0, 10.1, 10.2), ncol = 2L)
        )
        set.seed(42L)
        km_hw <- kmeans(pts, centers = 2L, nstart = 3L, algorithm = "Hartigan-Wong")
        km_ll <- kmeans(pts, centers = rbind(c(0, 10), c(10, 0)), algorithm = "Lloyd")
        km_fg <- kmeans(pts, centers = 2L, algorithm = "Forgy")
        km_mq <- kmeans(pts, centers = rbind(c(0.0, 0.1), c(0.2, 0.0)), algorithm = "MacQueen")
        print(km_hw)

        list(
            tt_ok = tt_1s$p.value < 0.05 && tt_pr$p.value < 0.01 && tt_wl$p.value < 0.01 &&
                    tt_eq$p.value > 0.9 && abs(tt_fm$statistic - tt_eq$statistic) < 1e-12,
            wt_ok = wt_1e$p.value < 0.05 && wt_1l$p.value < 0.05 && is.finite(wt_1t$p.value) &&
                    wt_pr$p.value < 0.05 && wt_2e$p.value < 0.01 && wt_2a$p.value < 0.05 && is.finite(wt_fm$p.value),
            cq_ft_ok = cq_y$p.value < 0.01 && cq_ny$statistic > cq_y$statistic && is.finite(cq_vec$p.value) &&
                       cq_1d$statistic == 0 && cq_1p$statistic == 0 &&
                       ft_2s$p.value < 0.01 && ft_gr$p.value < 0.01 && ft_ls$p.value > 0.99 &&
                       ft_b0$estimate == 0 && is.infinite(ft_b1$estimate) && is.finite(ft_vc$p.value),
            pt_bt_ok = pt_1$p.value < 0.01 && pt_1l$p.value < 0.01 && pt_1t$p.value == 1 &&
                       pt_2$p.value < 0.01 && pt_2l$p.value < 0.01 && pt_3$parameter == 2 &&
                       bt_1$p.value < 0.01 && bt_pair$conf.int[1] == 0 && bt_all$conf.int[2] == 1 &&
                       bt_p0$p.value == 1 && bt_p1$p.value == 1,
            ks_vt_ct_sw = ks_1$p.value > 0.5 && ks_2$statistic == 1 && ks_g$p.value <= 1 && ks_l$p.value < 0.05 && ks_big$p.value == 0 &&
                          is.finite(vt_2s$p.value) && vt_ls$conf.int[1] == 0 && is.infinite(vt_gr$conf.int[2]) && abs(vt_fm$statistic - vt_2s$statistic) < 1e-12 &&
                          ct_p$estimate > 0.95 && is.finite(ct_pl$p.value) && ct_pg$p.value < 0.01 && ct_s$estimate > 0.95 && ct_k$estimate > 0.9 &&
                          sw_3$p.value > 0.1 && sw_5$p.value > 0.5 && sw_8$p.value > 0.5 && sw_20$p.value > 0.8,
            km_ok = km_hw$tot.withinss < 0.2 && km_hw$betweenss > 100 && all(sort(km_hw$size) == c(3L, 3L)) &&
                    is.finite(km_ll$tot.withinss) && is.finite(km_fg$tot.withinss) && is.finite(km_mq$tot.withinss)
        )
        "#,
    )?;
    if !stdout.contains("One Sample t-test") || !stdout.contains("K-means clustering:") {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: format!("missing htest/kmeans print output in `{stdout}`"),
        });
    }

    assert_err("t.test(1:3, alternative = 'bad')", "alternative")?;
    assert_err("t.test(1:3, conf.level = 1.5)", "conf.level")?;
    assert_err("t.test(1)", "not enough")?;
    assert_err("t.test(c(2, 2, 2))", "essentially constant")?;
    assert_err("t.test(1:4, paired = TRUE)", "missing for paired")?;
    assert_err("t.test(1:4, 1:3, paired = TRUE)", "same length")?;
    assert_err(
        "t.test(y ~ g, data = data.frame(y = 1:3, g = factor(c('a', 'b', 'c'))))",
        "exactly 2 levels",
    )?;
    assert_err("wilcox.test(c(0, 0, 0))", "all zero")?;
    assert_err("chisq.test(c(5, 5), p = c(0.2, 0.2))", "sum to 1")?;
    assert_err("fisher.test(matrix(1:6, 2, 3))", "2x2")?;
    assert_err(
        "prop.test(c(1, 2, 3), c(5, 5, 5), alternative = 'less')",
        "more than 2 groups",
    )?;
    assert_err("binom.test(6, 5)", "invalid 'x' or 'n'")?;
    assert_err("ks.test(numeric(0), 'pnorm')", "not enough")?;
    assert_err("var.test(1:4, c(2, 2, 2))", "zero variance")?;
    assert_err("cor.test(1:2, 1:2)", "not enough")?;
    assert_err("shapiro.test(1:2)", "between 3 and 5000")?;
    assert_err("shapiro.test(c(5, 5, 5, 5))", "identical")?;
    assert_err(
        "kmeans(matrix(1:6, 3, 2), centers = 5)",
        "more cluster centers",
    )?;
    assert_err(
        "kmeans(matrix(1:6, 3, 2), centers = 2, algorithm = 'bad')",
        "unknown kmeans",
    )?;
    Ok(())
}

/// Exhaustive edge, warning, and error-path tests for `identity`, PRNG, special math, and all 20 distributions.
#[test]
fn phase5_builtins_and_distributions_edge_coverage() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        id_ok <- identity(42L) == 42L
        w_cnt <- 0L
        withCallingHandlers({
            dn_nan <- dnorm(0, 0, -1)
            dn_rec <- dnorm(0, c(0, 1), 1)
            rp_emp <- rpois(2L, numeric(0))
        }, warning = function(w) {
            w_cnt <<- w_cnt + 1L
            invokeRestart("muffleWarning")
        })
        nb_na <- dnbinom(1, size = c(2, NA_real_), mu = c(NA_real_, 2))
        nb_nan <- dnbinom(1, size = c(2, NaN), mu = c(NaN, 2))
        dm_sz_na <- dmultinom(c(1, 2), size = NA_real_, prob = c(0.5, 0.5))
        dm_p_nan <- dmultinom(c(1, 2), size = 3, prob = c(0.5, NaN))
        s_na <- sample(NA_real_)
        s_inf <- sample(Inf)
        s_tag <- sample(x = 5L, size = 2L)
        pa_def <- p.adjust(c(0.01, 0.04, 0.20))

        list(
            id_ok = id_ok,
            dn_nan_ok = is.nan(dn_nan) && length(dn_rec) == 2L && w_cnt >= 1L,
            rp_emp_ok = typeof(rp_emp) == "integer" && length(rp_emp) == 2L && all(is.na(rp_emp)),
            nb_na_ok = all(is.na(nb_na)) && !any(is.nan(nb_na)) && all(is.nan(nb_nan)),
            dm_na_nan = is.na(dm_sz_na) && !is.nan(dm_sz_na) && is.nan(dm_p_nan),
            samp_edge = is.na(s_na) && is.infinite(s_inf) && length(s_tag) == 2L,
            pa_def_ok = length(pa_def) == 3L && pa_def[1L] <= pa_def[3L]
        )
        "#,
    )?;

    for (code, needle) in [
        ("identity()", "missing"),
        (
            "withCallingHandlers(dnorm(0, 0, -1), warning = function(w) stop('w_prob'))",
            "w_prob",
        ),
        (".Random.seed <- 1L; runif(1)", ".Random.seed"),
        (".Random.seed <- 1L; RNGkind()", ".Random.seed"),
        (".Random.seed <- 1L; RNGversion('4.6.0')", ".Random.seed"),
        (".Random.seed <- 1L; sample.int(5)", ".Random.seed"),
        (
            ".Random.seed <- 1L; rmultinom(1, 2, c(0.5, 0.5))",
            ".Random.seed",
        ),
        ("set.seed(new.env())", "cannot coerce"),
        ("set.seed(1, kind = new.env())", "cannot coerce"),
        ("set.seed(1, kind = NA_character_)", "invalid 'kind'"),
        ("set.seed(1, kind = 'bad')", "unrecognized"),
        (
            "set.seed(1, normal.kind = NA_character_)",
            "invalid 'normal.kind'",
        ),
        ("set.seed(1, normal.kind = 'bad')", "unrecognized"),
        (
            "set.seed(1, sample.kind = NA_character_)",
            "invalid 'sample.kind'",
        ),
        ("set.seed(1, sample.kind = 'bad')", "unrecognized"),
        ("RNGkind(kind = NA_character_)", "invalid 'kind'"),
        ("RNGkind(kind = 'bad')", "unrecognized"),
        (
            "RNGkind(normal.kind = NA_character_)",
            "invalid 'normal.kind'",
        ),
        ("RNGkind(normal.kind = 'bad')", "unrecognized"),
        (
            "RNGkind(sample.kind = NA_character_)",
            "invalid 'sample.kind'",
        ),
        ("RNGkind(sample.kind = 'bad')", "unrecognized"),
        ("RNGversion(NA_character_)", "invalid 'vstr'"),
        ("RNGversion('bad')", "RNGversion"),
        ("sample.int(new.env())", "cannot coerce"),
        ("sample.int(Inf)", "invalid first argument"),
        ("sample.int(1e30, 1)", "invalid first argument"),
        ("sample.int(5, size = new.env())", "cannot coerce"),
        ("sample.int(5, size = NA_integer_)", "invalid 'size'"),
        ("sample.int(5, replace = NA)", "missing value"),
        ("sample.int(5, prob = new.env())", "cannot coerce"),
        ("sample.int(5, useHash = NA)", "missing value"),
        ("sample(1:3, size = -1)", "invalid 'size'"),
        ("sample(new.env())", "not subsettable"),
        ("psigamma(new.env())", "cannot coerce"),
        ("psigamma(1, deriv = new.env())", "cannot coerce"),
        ("besselI(new.env(), 0)", "cannot coerce"),
        ("besselI(1, nu = new.env())", "cannot coerce"),
        ("besselI(1, 0, expon.scaled = NA)", "missing value"),
        ("beta(new.env(), 1)", "cannot coerce"),
        ("beta(1, new.env())", "cannot coerce"),
        (
            "beta(matrix(1:4, 2, 2), matrix(1:6, 2, 3))",
            "non-conformable",
        ),
        ("dmultinom(new.env(), prob = c(0.5, 0.5))", "cannot coerce"),
        (
            "dmultinom(c(1, 2), size = new.env(), prob = c(0.5, 0.5))",
            "cannot coerce",
        ),
        ("dmultinom(c(1, 2), prob = new.env())", "cannot coerce"),
        (
            "dmultinom(c(1, 2), prob = c(0.5, 0.5), log = NA)",
            "missing value",
        ),
        ("dmultinom(c(1, -1), prob = c(0.5, 0.5))", "non-negative"),
        ("rmultinom(new.env(), 5, c(0.5, 0.5))", "cannot coerce"),
        ("rmultinom(2, new.env(), c(0.5, 0.5))", "cannot coerce"),
        ("rmultinom(2, NA_integer_, c(0.5, 0.5))", "invalid 'size'"),
        ("rmultinom(2, 5, new.env())", "cannot coerce"),
        ("ptukey(new.env(), 3, 5)", "cannot coerce"),
        ("ptukey(1, new.env(), 5)", "cannot coerce"),
        ("ptukey(1, 3, new.env())", "cannot coerce"),
        ("ptukey(1, 3, 5, nranges = new.env())", "cannot coerce"),
        ("ptukey(1, 3, 5, lower.tail = NA)", "missing value"),
        ("ptukey(1, 3, 5, log.p = NA)", "missing value"),
        ("p.adjust(new.env())", "cannot coerce"),
        ("p.adjust(0.1, method = NA_character_)", "invalid 'method'"),
        ("p.adjust(0.1, method = 'bad')", "invalid p.adjust"),
        ("p.adjust(0.1, n = new.env())", "cannot coerce"),
        ("p.adjust(0.1, n = NA_integer_)", "invalid 'n'"),
        ("p.adjust(c(0.1, 0.2), n = 1L)", "n >="),
        ("dnorm(new.env())", "cannot coerce"),
        ("dnorm(0, mean = new.env())", "cannot coerce"),
        ("dnorm(0, 0, sd = new.env())", "cannot coerce"),
        ("dnorm(0, log = NA)", "missing value"),
        ("pnorm(new.env())", "cannot coerce"),
        ("pnorm(0, mean = new.env())", "cannot coerce"),
        ("pnorm(0, lower.tail = NA)", "missing value"),
        ("pnorm(0, log.p = NA)", "missing value"),
        ("qnorm(0.5, mean = new.env())", "cannot coerce"),
        ("rnorm(new.env())", "cannot coerce"),
        ("rnorm(integer(0))", "invalid arguments"),
        ("rnorm(1, mean = new.env())", "cannot coerce"),
        ("dexp(1, rate = new.env())", "cannot coerce"),
        ("dgamma(1)", "missing"),
        ("dgamma(1, shape = new.env())", "cannot coerce"),
        ("dgamma(1, shape = 2, scale = new.env())", "cannot coerce"),
        ("dchisq(1, df = new.env())", "cannot coerce"),
        ("dchisq(1, 2, ncp = new.env())", "cannot coerce"),
        ("df(1, df1 = new.env(), df2 = 2)", "cannot coerce"),
        ("df(1, 2, df2 = new.env())", "cannot coerce"),
        ("df(1, 2, 3, ncp = new.env())", "cannot coerce"),
        ("dweibull(1, shape = new.env())", "cannot coerce"),
        ("dweibull(1, 2, scale = new.env())", "cannot coerce"),
        ("dbinom(1, size = new.env(), prob = 0.5)", "cannot coerce"),
        ("dbinom(1, 2, prob = new.env())", "cannot coerce"),
        ("dpois(1, lambda = new.env())", "cannot coerce"),
        ("dnbinom(1, size = new.env(), prob = 0.5)", "cannot coerce"),
        ("dnbinom(1, size = 2, prob = new.env())", "cannot coerce"),
        ("dnbinom(1, size = 2, mu = new.env())", "cannot coerce"),
        ("dhyper(1, m = new.env(), n = 2, k = 1)", "cannot coerce"),
        ("dhyper(1, 2, n = new.env(), k = 1)", "cannot coerce"),
        ("dhyper(1, 2, 3, k = new.env())", "cannot coerce"),
    ] {
        assert_err(code, needle)?;
    }
    Ok(())
}

/// Exhaustive edge, non-local control-flow, and error-path tests for `stats_numerics.rs`.
#[test]
fn phase5_numerics_edge_and_error_coverage() -> RookResult<()> {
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

        nl_iq <- withRestarts(
            integrate(function(x) invokeRestart("bail", 101), 0, 1),
            bail = function(v) v
        )
        nl_op <- withRestarts(
            optimize(function(x) invokeRestart("bail", 102), c(0, 1)),
            bail = function(v) v
        )
        nl_nb <- withRestarts(
            nlminb(c(0), function(p) invokeRestart("bail", 103)),
            bail = function(v) v
        )
        nl_nlm <- withRestarts(
            nlm(function(p) invokeRestart("bail", 104), c(0)),
            bail = function(v) v
        )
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

    for (code, needle) in [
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
    ] {
        assert_err(code, needle)?;
    }
    Ok(())
}

/// Exhaustive branch, asymptotic/exact, and error-path tests for `stats_htest.rs`.
#[test]
fn phase5_htest_and_kmeans_edge_and_error_coverage() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        tt_na_inf <- t.test(c(1, 2, 4, NA, Inf))
        tt_pair_na <- t.test(c(1, NA, 3, Inf, 6, 8), c(0, 2, NA, 5, 2, 3), paired = TRUE)
        ks_zero <- ks.test(1:10, 1:10)

        print.htest(NULL)
        print.htest(list(1))
        print.htest(list(other = 1))

        t.test.myht <- function(x, ...) 77L
        s3_tt <- t.test(structure(1:4, class = "myht"))
        s3_tt_fall <- t.test(structure(c(1, 2, 4, 7), class = "unhandled_ht"))

        y_env <- c(1, 2, 3, 10, 11, 12)
        g_env <- factor(c("a", "a", "a", "b", "b", "b"))
        tt_env <- t.test(y_env ~ g_env)
        df_sub <- data.frame(
            y = c(1, 2, 3, 10, 11, 12, 99),
            g = factor(c("a", "a", "a", "b", "b", NA, "a")),
            keep = c(TRUE, TRUE, TRUE, TRUE, TRUE, TRUE, FALSE)
        )
        tt_sub_na <- t.test(y ~ g, data = df_sub, subset = keep, na.action = "na.pass")

        # Wilcox 1-sample & 2-sample exact/asymptotic/continuity-correction branches
        w1_lo <- wilcox.test(c(-3, -2, -1, 0.5), exact = TRUE)
        w1_ag <- wilcox.test(c(1, 1, 2, 3, 4), alternative = "greater", exact = FALSE, correct = TRUE)
        w1_al <- wilcox.test(c(1, 1, 2, 3, 4), mu = 5, alternative = "less", exact = FALSE, correct = TRUE)
        w1_nc <- wilcox.test(c(1, 2, 3, 4, 5), exact = FALSE, correct = FALSE)
        w2_lo <- wilcox.test(c(1, 2, 3), c(4, 5, 6), exact = TRUE)
        w2_el <- wilcox.test(c(1, 2, 3), c(4, 5, 6), alternative = "less", exact = TRUE)
        w2_eg <- wilcox.test(c(4, 5, 6), c(1, 2, 3), alternative = "greater", exact = TRUE)
        w2_at <- wilcox.test(1:4, 5:8, exact = FALSE, correct = TRUE, alternative = "two.sided")
        w2_ag <- wilcox.test(5:8, 1:4, exact = FALSE, correct = TRUE, alternative = "greater")
        w2_al <- wilcox.test(1:4, 5:8, exact = FALSE, correct = TRUE, alternative = "less")
        w2_big_y <- wilcox.test(1:3, 101:150)
        w2_big_x <- wilcox.test(1:50, 101:103)

        # Chisq, Fisher, Prop, KS, Cor, Kmeans branches
        cq_32 <- chisq.test(matrix(c(10, 20, 30, 15, 25, 35), 3L, 2L))
        cq_1row <- chisq.test(matrix(c(10, 20, 30), 1L, 3L))
        cq_1col <- chisq.test(matrix(c(10, 20, 30), 3L, 1L))
        cq_3d <- chisq.test(array(1:8, c(2L, 2L, 2L)))
        cq_p_ok <- chisq.test(c(10, 30), p = c(0.25, 0.75))
        cq_xtab_na <- chisq.test(c("A", "A", "B", "B", NA), c("X", "X", "Y", "Y", "X"))
        ft_lo_ci <- fisher.test(matrix(c(0, 5, 5, 0), 2L, 2L), conf.int = TRUE)
        pt_mat1 <- prop.test(matrix(c(4, 6), 2L, 1L), c(10, 10))
        pt_3d <- prop.test(array(1:8, c(2L, 2L, 2L)), rep(10, 8L))
        pt_k2_p <- prop.test(c(5, 5), c(10, 10), p = c(0.5, 0.5), correct = TRUE)
        pt_x0 <- prop.test(0, 10)
        pt_xn <- prop.test(10, 10)
        pt_2g <- prop.test(c(9, 2), c(10, 10), alternative = "greater")

        ks_1g <- ks.test(c(0.1, 0.2, 0.3), pnorm, 0, 1, alternative = "greater")
        ks_1l <- ks.test(c(0.1, 0.2, 0.3), pnorm, alternative = "less")
        ct_sl <- cor.test(1:6, 6:1, method = "spearman", alternative = "less")
        ct_sg <- cor.test(1:6, 1:6, method = "spearman", alternative = "greater")
        ct_kl <- cor.test(1:6, 6:1, method = "kendall", alternative = "less")
        ct_kg <- cor.test(1:6, 1:6, method = "kendall", alternative = "greater")
        ct_ktie <- cor.test(c(1, 1, 2, 3), c(1, 2, 3, 4), method = "kendall")

        km_nc <- kmeans(matrix(c(0, 1, 2, 10, 11, 12), 6L, 1L), centers = matrix(c(0, 2), 2L, 1L), iter.max = 1L, algorithm = "Lloyd")
        km_sing_hw <- kmeans(matrix(c(0, 0.1, 10), 3L, 1L), centers = matrix(c(0.05, 10), 2L, 1L), algorithm = "Hartigan-Wong")
        km_sing_mq <- kmeans(matrix(c(0, 0.1, 10), 3L, 1L), centers = matrix(c(0.05, 10), 2L, 1L), algorithm = "MacQueen")
        km_emp <- kmeans(matrix(c(0, 0.1, 0.2), 3L, 1L), centers = matrix(c(0, 100), 2L, 1L), algorithm = "Lloyd")
        set.seed(2L)
        pts_multi <- matrix(c(0, 0.1, 0.2, 10, 10.1, 10.2, 50, 50.1, 50.2), 9L, 1L)
        km_ns <- kmeans(pts_multi, centers = 3L, iter.max = 1L, nstart = 30L, algorithm = "Forgy")

        list(
            tt_ok = is.finite(tt_na_inf$p.value) && is.finite(tt_pair_na$p.value) && ks_zero$p.value == 1 &&
                    s3_tt == 77L && is.finite(s3_tt_fall$p.value) && is.finite(tt_env$p.value) && is.finite(tt_sub_na$p.value),
            wx_ok = is.finite(w1_lo$p.value) && is.finite(w1_ag$p.value) && is.finite(w1_al$p.value) && is.finite(w1_nc$p.value) &&
                    is.finite(w2_lo$p.value) && is.finite(w2_el$p.value) && is.finite(w2_eg$p.value) &&
                    is.finite(w2_at$p.value) && is.finite(w2_ag$p.value) && is.finite(w2_al$p.value) && is.finite(w2_big_y$p.value) && is.finite(w2_big_x$p.value),
            cq_pt_ok = cq_32$parameter == 2 && cq_1row$parameter == 2 && cq_1col$parameter == 2 && cq_3d$parameter == 7 && cq_p_ok$statistic == 0 &&
                       is.finite(cq_xtab_na$p.value) && ft_lo_ci$conf.int[1L] == 0 &&
                       is.finite(pt_mat1$p.value) && pt_3d$parameter == 7 && pt_k2_p$parameter == 2 && pt_x0$conf.int[1L] == 0 && pt_xn$conf.int[2L] == 1 && pt_2g$conf.int[2L] == 1,
            ks_ct_ok = is.finite(ks_1g$p.value) && is.finite(ks_1l$p.value) && ct_sl$p.value < 0.05 && ct_sg$p.value < 0.05 &&
                       ct_kl$estimate < -0.9 && ct_kl$p.value < 0.05 && ct_kg$p.value < 0.05 && is.finite(ct_ktie$p.value),
            km_ok = km_nc$ifault %in% c(0L, 2L) && all(sort(km_sing_hw$size) == c(1L, 2L)) &&
                    all(sort(km_sing_mq$size) == c(1L, 2L)) && any(km_emp$size == 0L) && is.finite(km_ns$tot.withinss)
        )
        "#,
    )?;

    for (code, needle) in [
        (
            "withCallingHandlers(shapiro.test(c('1', '2', '4', 'bad')), warning = function(w) stop('w_ht'))",
            "w_ht",
        ),
        (
            ".Random.seed <- 1L; kmeans(matrix(1:6, 3, 2), 2)",
            ".Random.seed",
        ),
        ("t.test(1:4, alternative = '')", "alternative"),
        ("t.test()", "missing"),
        ("t.test(new.env())", "cannot coerce"),
        ("t.test(new.env(), 1:4)", "cannot coerce"),
        ("t.test(1:4, new.env())", "cannot coerce"),
        ("t.test(1:4, new.env(), paired = TRUE)", "cannot coerce"),
        ("t.test(new.env(), 1:4, paired = TRUE)", "cannot coerce"),
        (
            "t.test(1:4, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("t.test(1:4, mu = new.env())", "cannot coerce"),
        ("t.test(1:4, paired = NA)", "missing value"),
        ("t.test(1:4, var.equal = NA)", "missing value"),
        ("t.test(1:4, conf.level = new.env())", "cannot coerce"),
        ("t.test(1:3, 1)", "not enough"),
        ("t.test(c(2, 2, 2), c(2, 2, 2))", "essentially constant"),
        ("t.test.formula()", "missing"),
        ("t.test.formula(123)", "cannot coerce"),
        ("t.test.formula(y ~ .)", "no 'data'"),
        (
            "t.test(~ x, data = data.frame(x = 1:4))",
            "response ~ group",
        ),
        (
            "t.test(y ~ a + b, data = data.frame(y = 1:4, a = 1:4, b = 1:4))",
            "response ~ group",
        ),
        (
            "df_e <- structure(list(y = list(1, 2), g = c('a', 'b')), class = 'data.frame', row.names = 1:2); t.test(y ~ g, data = df_e)",
            "cannot coerce",
        ),
        (
            "y_e2 <- 1.0; g_e2 <- new.env(); t.test(y_e2 ~ g_e2)",
            "cannot coerce",
        ),
        ("wilcox.test()", "missing"),
        ("wilcox.test(new.env())", "cannot coerce"),
        ("wilcox.test(new.env(), 1:4)", "cannot coerce"),
        ("wilcox.test(1:4, new.env())", "cannot coerce"),
        (
            "wilcox.test(1:4, new.env(), paired = TRUE)",
            "cannot coerce",
        ),
        (
            "wilcox.test(1:4, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("wilcox.test(1:4, alternative = 'bad')", "alternative"),
        ("wilcox.test(1:4, mu = new.env())", "cannot coerce"),
        ("wilcox.test(1:4, paired = NA)", "missing value"),
        ("wilcox.test(1:4, exact = NA)", "missing value"),
        ("wilcox.test(1:4, correct = NA)", "missing value"),
        ("wilcox.test(1:4, paired = TRUE)", "missing for paired"),
        ("wilcox.test(1:3, c(NA_real_))", "not enough"),
        ("chisq.test()", "missing"),
        ("chisq.test(1:3, correct = NA)", "missing value"),
        ("chisq.test(new.env(), 1:3)", "cannot coerce"),
        ("chisq.test(1:3, new.env())", "cannot coerce"),
        ("chisq.test(c('a', 'b'), c('x', 'y', 'z'))", "same length"),
        (
            "chisq.test(c('a', 'a', 'a'), c('x', 'y', 'x'))",
            "at least 2 levels",
        ),
        (
            "chisq.test(structure(list(1, 2, 3, 4), dim = c(2L, 2L)))",
            "cannot coerce",
        ),
        ("chisq.test(matrix(c(1, -1, 2, 3), 2, 2))", "nonnegative"),
        ("chisq.test(matrix(c(1, Inf, 2, 3), 2, 2))", "nonnegative"),
        ("chisq.test(matrix(0, 2, 2))", "positive"),
        ("chisq.test(matrix(c(0, 0, 5, 5), 2, 2))", "zero marginal"),
        ("chisq.test(new.env())", "cannot coerce"),
        ("chisq.test(c(5))", ">= 2"),
        ("chisq.test(c(5, -1))", ">= 2"),
        ("chisq.test(c(5, Inf))", ">= 2"),
        ("chisq.test(c(0, 0))", "positive"),
        ("chisq.test(c(5, 5), p = new.env())", "cannot coerce"),
        (
            "chisq.test(c(5, 5), p = c(0.5, 0.5), rescale.p = NA)",
            "missing value",
        ),
        ("chisq.test(c(5, 5), p = c(1))", "matching length"),
        ("chisq.test(c(5, 5), p = c(0, 1))", "positive probabilities"),
        (
            "chisq.test(c(5, 5), p = c(Inf, 1))",
            "positive probabilities",
        ),
        ("fisher.test()", "missing"),
        ("fisher.test(c('a', 'b'), c('x'))", "same length"),
        ("fisher.test(new.env())", "cannot coerce"),
        (
            "fisher.test(matrix(c(1, -1, 2, 3), 2, 2))",
            "nonnegative integers",
        ),
        (
            "fisher.test(matrix(c(1, 1.5, 2, 3), 2, 2))",
            "nonnegative integers",
        ),
        ("fisher.test(matrix(c(1, 1e30, 2, 3), 2, 2))", "overflow"),
        (
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        (
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), alternative = 'bad')",
            "alternative",
        ),
        (
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), or = new.env())",
            "cannot coerce",
        ),
        (
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), or = 0)",
            "positive finite",
        ),
        (
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), conf.int = NA)",
            "missing value",
        ),
        (
            "fisher.test(matrix(c(5, 2, 2, 5), 2, 2), conf.level = 2)",
            "conf.level",
        ),
        ("prop.test()", "missing"),
        (
            "prop.test(structure(list(1, 2, 3, 4), dim = c(2L, 2L)))",
            "cannot coerce",
        ),
        ("prop.test(new.env(), 10)", "cannot coerce"),
        ("prop.test(5, new.env())", "cannot coerce"),
        ("prop.test(numeric(0), numeric(0))", "invalid counts"),
        ("prop.test(c(1, 2), c(5))", "invalid counts"),
        ("prop.test(-1, 5)", "invalid counts"),
        ("prop.test(6, 5)", "invalid counts"),
        ("prop.test(1, 0)", "invalid counts"),
        ("prop.test(Inf, 5)", "invalid counts"),
        ("prop.test(1, Inf)", "invalid counts"),
        (
            "prop.test(5, 10, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("prop.test(5, 10, alternative = 'bad')", "alternative"),
        ("prop.test(5, 10, conf.level = 2)", "conf.level"),
        ("prop.test(5, 10, correct = NA)", "missing value"),
        ("prop.test(5, 10, p = new.env())", "cannot coerce"),
        ("prop.test(5, 10, p = c(0.5, 0.5))", "matching length"),
        ("prop.test(5, 10, p = 0)", "(0, 1)"),
        ("prop.test(5, 10, p = 1)", "(0, 1)"),
        ("prop.test(5, 10, p = Inf)", "(0, 1)"),
        ("binom.test(new.env(), 5)", "cannot coerce"),
        ("binom.test(2, new.env())", "cannot coerce"),
        ("binom.test(2, 5, p = new.env())", "cannot coerce"),
        ("binom.test(2, 5, p = -0.1)", "between 0 and 1"),
        ("binom.test(2, 5, p = 1.5)", "between 0 and 1"),
        ("binom.test(2, 5, p = Inf)", "between 0 and 1"),
        (
            "binom.test(2, 5, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("binom.test(2, 5, alternative = 'bad')", "alternative"),
        ("binom.test(2, 5, conf.level = 2)", "conf.level"),
        ("ks.test()", "missing"),
        ("ks.test(1:3)", "missing"),
        (
            "ks.test(1:3, 1:3, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("ks.test(1:3, 1:3, alternative = 'bad')", "alternative"),
        ("ks.test(new.env(), 1:3)", "cannot coerce"),
        ("ks.test(1:3, c(NA_real_))", "not enough 'y'"),
        ("ks.test(1:3, 'nonexistent_cdf_fn')", "not found"),
        ("ks.test(1:3, function(x) stop('cdf_err'))", "cdf_err"),
        ("ks.test(1:3, function(x) new.env())", "cannot coerce"),
        ("ks.test(1:3, function(x) 0.5)", "matching length"),
        ("var.test()", "missing"),
        ("var.test(1:3)", "missing"),
        ("var.test(1:3, 1:3, ratio = new.env())", "cannot coerce"),
        ("var.test(1:3, 1:3, ratio = 0)", "positive"),
        (
            "var.test(1:3, 1:3, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("var.test(1:3, 1:3, alternative = 'bad')", "alternative"),
        ("var.test(1:3, 1:3, conf.level = 2)", "conf.level"),
        ("var.test(new.env(), 1:3)", "cannot coerce"),
        ("var.test(1:3, new.env())", "cannot coerce"),
        ("var.test(1:3, 1)", "not enough"),
        ("cor.test()", "missing"),
        ("cor.test(1:4)", "missing"),
        (
            "cor.test(1:4, 1:4, alternative = NA_character_)",
            "invalid 'alternative'",
        ),
        ("cor.test(1:4, 1:4, alternative = 'bad')", "alternative"),
        (
            "cor.test(1:4, 1:4, method = NA_character_)",
            "invalid 'method'",
        ),
        ("cor.test(1:4, 1:4, method = 'bad')", "method"),
        ("cor.test(1:4, 1:4, conf.level = 2)", "conf.level"),
        ("cor.test(new.env(), 1:4)", "cannot coerce"),
        ("shapiro.test()", "missing"),
        ("shapiro.test(new.env())", "cannot coerce"),
        ("kmeans()", "missing"),
        ("kmeans(new.env(), 2)", "cannot coerce"),
        ("kmeans(matrix(c(1, NA, 3, 4), 2, 2), 1)", "missing values"),
        ("kmeans(matrix(1:4, 2, 2))", "missing"),
        (
            "kmeans(matrix(1:4, 2, 2), 1, iter.max = new.env())",
            "cannot coerce",
        ),
        ("kmeans(matrix(1:4, 2, 2), 1, iter.max = 0)", "positive"),
        (
            "kmeans(matrix(1:4, 2, 2), 1, nstart = new.env())",
            "cannot coerce",
        ),
        (
            "kmeans(matrix(1:4, 2, 2), 1, algorithm = NA_character_)",
            "invalid 'algorithm'",
        ),
        ("kmeans(matrix(1:4, 2, 2), new.env())", "cannot coerce"),
        (
            "kmeans(matrix(1:4, 2, 2), NA_integer_)",
            "invalid 'centers'",
        ),
        ("kmeans(matrix(1:4, 2, 2), -1L)", "invalid 'centers'"),
        ("kmeans(matrix(1:4, 2, 2), 0L)", "k == 0"),
        (
            "kmeans(matrix(1:6, 3, 2), structure(list(1, 2), dim = c(1L, 2L)))",
            "cannot coerce",
        ),
        ("kmeans(matrix(1:6, 3, 2), matrix(1:3, 1, 3))", "dimensions"),
    ] {
        assert_err(code, needle)?;
    }
    Ok(())
}

/// Exhaustive formula, contrast, `lm`, `glm`, diagnostics, and `TermsSpec` unit coverage for `stats_models.rs` and `vm.rs`.
#[test]
fn phase5_models_lm_glm_edge_and_error_coverage() -> RookResult<()> {
    use rook_eval::stats_models::{TermsSpec, build_design_matrix_from_frame};

    // Direct Rust unit checks on `TermsSpec::parse_formula` & `build_design_matrix_from_frame`.
    if TermsSpec::parse_formula(&RVal::Null, &[], 0).is_ok() {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected error on non-Call formula".to_owned(),
        });
    }
    let plus_call = RVal::make_call(RVal::Symbol("+".to_owned()), Vec::new());
    if TermsSpec::parse_formula(&plus_call, &[], 0).is_ok() {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected error on non-'~' operator".to_owned(),
        });
    }
    let builtin_head_call = RVal::make_call(RVal::Builtin("~".to_owned()), Vec::new());
    if TermsSpec::parse_formula(&builtin_head_call, &[], 0).is_ok() {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected error on Builtin head".to_owned(),
        });
    }
    let zero_arg_tilde = RVal::make_call(RVal::Symbol("~".to_owned()), Vec::new());
    if TermsSpec::parse_formula(&zero_arg_tilde, &[], 0).is_ok() {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected error on 0-arg '~'".to_owned(),
        });
    }
    let raw_one_sided = RVal::make_call(
        RVal::Symbol("~".to_owned()),
        vec![(None, RVal::Symbol("z".to_owned()))],
    );
    let parsed_spec = TermsSpec::parse_formula(&raw_one_sided, &[], 77)?;
    if parsed_spec.formula_env != 77 {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected fallback_env 77".to_owned(),
        });
    }
    if build_design_matrix_from_frame(&parsed_spec, &RVal::Null, None).is_ok() {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected non-data.frame error".to_owned(),
        });
    }
    let (empty_df, _) = run_r("data.frame(x = 1:2)")?;
    if build_design_matrix_from_frame(&parsed_spec, &empty_df.value, None).is_ok() {
        return Err(RookError::ToolQualityGate {
            tool: "phase5_stats_tests",
            message: "expected missing variable error in build_design_matrix_from_frame".to_owned(),
        });
    }

    let _ = assert_checks(
        r#"
        # vm.rs GLM NSE + shadowed family constructor
        df_v <- data.frame(y = c(1, 2, 3, 99), x = c(1, 2, 3, 4), keep = c(TRUE, TRUE, TRUE, FALSE))
        g_sub <- glm(y ~ x, family = gaussian, data = df_v, subset = keep)
        q_nse <- quasi(link = log, variance = "mu")
        shad_fam <- local({ poisson <- function(link) 99L; poisson(identity) })
        shad_prim <- local({ poisson <- identity; poisson(identity) })
        dc_fam <- do.call(poisson, list(link = identity))

        # Formula algebra & literal_zero_or_one branches
        t_star <- terms(y ~ a * b)
        t_tf <- terms.formula(y ~ a + b)
        t_ivec <- terms(eval(call("~", quote(y), c(1L, 2L))))
        t_dvec <- terms(eval(call("~", quote(y), c(1.0, 2.0))))
        t_dup_off <- terms(y ~ offset(o) + offset(o) + a)
        t_nonsym <- terms(y ~ (function(z) z)(a))
        t_i1 <- terms(y ~ a + 1L)
        t_i0 <- terms(y ~ a + 0L)
        t_i2 <- terms(y ~ a + 2L)
        t_ina <- terms(y ~ a + NA_integer_)
        t_d2 <- terms(y ~ a + 2.5)
        t_dna <- terms(y ~ a + NA_real_)
        t_chr <- terms(y ~ a + "lit")
        f_bad_env <- y ~ x
        attr(f_bad_env, ".Environment") <- 123L
        del_be <- delete.response(f_bad_env)

        # Contrasts & design matrix edge cases
        ct1 <- contr.treatment(1L)
        ct_na_lvl <- contr.treatment(c("a", NA))
        fac3 <- factor(c("a", "b", "c"))
        contrasts(fac3) <- "contr.treatment"
        contrasts(fac3) <- "contr.poly"
        c_no_contr <- contrasts(fac3, contrasts = FALSE)
        contrasts(fac3) <- matrix(c(1, 0, -1, 0, 1, -1), 3L, 2L)
        contrasts(fac3) <- matrix(c(1, 0, -1, 0, 1, -1), 3L, 2L, dimnames = list(NULL, c("u", "v")))
        ord1 <- ordered(c("a", "a"))
        c_ord1 <- contrasts(ord1)
        c_ord_noc <- contrasts(ordered(c("a", "b")), contrasts = FALSE)
        df_ord <- data.frame(
            y = c(1, 3, 6, 2, 5, 9),
            o3 = ordered(c("s", "m", "l", "s", "m", "l"), levels = c("s", "m", "l")),
            o1 = ordered(rep("only", 6L)),
            f_na = factor(c("a", "b", NA, "a", "b", "a"))
        )
        df_ord$m_nocn <- matrix(1:12, 6L, 2L)
        df_ord$arr3 <- array(1:6, c(6L, 1L, 1L))
        mm_ord3 <- model.matrix(~ o3, data = df_ord)
        mm_ord1 <- model.matrix(~ o1, data = df_ord)
        mm_nocn <- model.matrix(~ m_nocn + arr3, data = df_ord)
        mf_na_pass <- model.frame(y ~ f_na, data = df_ord, na.action = na.pass)
        mm_na_fac <- model.matrix(structure(list(model = mf_na_pass), class = "lm"))
        t_from_mf <- terms(mf_na_pass)
        x_env <- 1:4
        mm_env <- model.matrix(~ x_env)
        mf_int_df <- model.frame(~ 1, data = data.frame(a = 1:3))
        mf_int_empty <- model.frame(~ 1)
        mf_same_var <- model.frame(x ~ x, data = data.frame(x = 1:3))
        mm_uncls_lst <- model.matrix(list(terms = ~ x), data = data.frame(x = 1:3))
        mm_other_cls <- model.matrix(structure(list(terms = ~ x), class = "other"), data = data.frame(x = 1:3))
        mm_lm_not_stored <- model.matrix(structure(list(terms = ~ x), class = "lm"), data = data.frame(x = 1:3))
        mm_glm_obj <- model.matrix(g_sub)
        mf_chr_omit <- model.frame(y ~ x, data = data.frame(y = c(1, NA, 3), x = 1:3), na.action = "na.omit")
        mf_null_na <- model.frame(y ~ x, data = data.frame(y = c(1, NA, 3), x = 1:3), na.action = NULL)
        na_lst <- na.omit(list(1, 2))
        mr_empty <- model.response(data.frame())

        # Middle-column rank deficiency (`shift` loop in `solve_pivoted_weighted_qr`) + saturated/1-df/constant `lm`
        lf_mid_alias <- lm.fit(cbind(1, 1:5, 1:5, (1:5)^2), c(1, 3, 7, 13, 21))
        lf_zero_col_norm <- lm.fit(cbind(1, 0, 1:4), 1:4)
        lf_wide <- lm.fit(matrix(c(1, 1, 1, 2, 1, 4), 2L, 3L), c(1, 3))
        df_s <- data.frame(y = c(2, 5, 9, 14), x1 = 1:4, x2 = c(0, 1, 0, 2), keep = c(TRUE, TRUE, TRUE, TRUE))
        fit_unw <- lm(y ~ x1, data = df_s, subset = keep, na.action = "na.omit", contrasts = list())
        fit_wt_s <- lm(y ~ x1, data = df_s, weights = c(1, 2, 1, 0))
        sum_wt_s <- summary(fit_wt_s)
        ll_wt_s <- logLik(fit_wt_s)
        fm_extr <- formula(fit_unw)
        fit_xm <- lm(y ~ x1, data = df_s, model = FALSE, x = TRUE)
        pr_xm <- predict(fit_xm, se.fit = TRUE)
        fit_sat <- lm(y ~ x1, data = data.frame(y = c(1, 3), x1 = c(1, 2)))
        sum_sat <- summary(fit_sat)
        pr_sat <- predict(fit_sat, se.fit = TRUE)
        rs_sat <- rstandard(fit_sat)
        rt_sat <- rstudent(fit_sat)
        cd_sat <- cooks.distance(fit_sat)
        an_sat <- anova(fit_sat)
        fit_df1 <- lm(y ~ x1, data = data.frame(y = c(1, 3.2, 4.9), x1 = c(1, 2, 3)))
        rt_df1 <- rstudent(fit_df1)
        fit_int_only <- lm(y ~ 1, data = df_s)
        sum_int_only <- summary(fit_int_only)
        fit_const_y <- lm(y ~ x1, data = data.frame(y = c(0, 0, 0, 0), x1 = 1:4))
        sum_const_y <- summary(fit_const_y)
        an_const_y <- anova(fit_const_y)
        fit_zero_col <- lm(y ~ 0, data = df_s)
        df_al2 <- data.frame(y = c(1, 3, 5, 8, 10), x1 = 1:5, dup = 2 * (1:5))
        an_alias <- anova(lm(y ~ x1 + dup, data = df_al2))
        an_rev <- anova(lm(y ~ x1 + x2, data = df_s), fit_unw)
        an_two_sat <- anova(lm(y ~ 1, data = data.frame(y = c(0, 0))), fit_sat)

        # GLM zero-weight, zero-count, non-converged, no-intercept, saturated, and custom family
        df_gz <- data.frame(
            x = c(1, 2, 3, 4, 5),
            cnt0 = c(0, 2, 5, 9, 14),
            pos = c(1.2, 1.8, 2.5, 3.1, 4.0),
            w0 = c(1, 1, 1, 1, 0),
            off = rep(0.1, 5L),
            keep = rep(TRUE, 5L)
        )
        g_w0_pois <- glm(cnt0 ~ x, family = poisson, data = df_gz, weights = w0, subset = keep, na.action = "na.omit", offset = off, contrasts = list(), control = list(epsilon = 1e-6, maxit = 25))
        g_w0_gam <- glm(pos ~ x, family = Gamma(link = "log"), data = df_gz, weights = w0)
        g_max1 <- glm(cnt0 ~ x, family = poisson, data = df_gz, control = list(maxit = 1))
        g_noint <- glm(cnt0 ~ x - 1, family = poisson, data = df_gz)
        g_zero_col <- glm(cnt0 ~ 0, family = poisson, data = df_gz)
        g_bin_zero_tot <- glm(cbind(c(0, 3, 7, 9), c(0, 7, 3, 1)) ~ c(1, 2, 3, 4), family = binomial, weights = c(1, 2, 1, 1))
        gf_full <- glm.fit(cbind(1, 1:4), c(0, 1, 0, 1), weights = rep(1, 4), offset = rep(0, 4), family = binomial())
        gf_bin_3d <- glm.fit(cbind(1, 1:3), array(c(0, 1, 0), c(3L, 1L, 1L)), family = binomial())
        gf_bin_1c <- glm.fit(cbind(1, 1:3), matrix(c(0, 1, 0), 3L, 1L), family = binomial())
        gf_w_all0 <- glm.fit(cbind(1, 1:3), c(1, 2, 3), weights = c(0, 0, 0))
        gf_chr_emp_fam <- glm.fit(cbind(1, 1:4), c(1.1, 2.0, 3.1, 4.0), family = character(0))
        gf_null_fam <- glm.fit(cbind(1, 1:4), c(1.1, 2.0, 3.1, 4.0), family = NULL)
        gf_list_fam <- glm.fit(cbind(1, 1:4), c(1.1, 2.0, 3.1, 4.0), family = list(family = "gaussian", link = "identity"))
        g_sat <- glm(y ~ x, family = gaussian, data = data.frame(y = c(1, 3), x = c(1, 2)))
        sg_sat <- summary(g_sat)
        pg_nose <- predict(g_w0_pois, se.fit = FALSE)
        sg_min <- summary.glm(list(coefficients = c(1.0), rank = 1L, df.residual = 1L, family = list(), qr = list(cov.unscaled = matrix(1.0, 1L, 1L))))
        sl_min <- summary.lm(list(coefficients = c(1.0), rank = 1L, df.residual = 1L, residuals = c(0.0, 0.0), fitted.values = c(1.0, 1.0), qr = list(cov.unscaled = matrix(1.0, 1L, 1L))))

        fv_alias <- fitted.values(fit_unw)
        nobs_unw <- nobs(fit_unw)
        pr_uncls <- predict(unclass(fit_unw), newdata = data.frame(x1 = c(2, 3)))
        hv_empty <- hatvalues(list(qr = list()))
        print.lm(NULL)
        print.summary.lm(NULL)
        print.glm(NULL)
        print.summary.glm(NULL)

        list(
            vm_nse_ok = nobs(g_sub) == 3L && q_nse$link == "log" && shad_fam == 99L && is.function(shad_prim) && dc_fam$link == "identity",
            alg_ok = length(attr(t_star, "term.labels")) == 3L && inherits(t_tf, "terms") &&
                     length(attr(t_ivec, "term.labels")) == 1L && length(attr(t_dvec, "term.labels")) == 1L &&
                     attr(t_dup_off, "intercept") == 1L &&
                     length(attr(t_nonsym, "term.labels")) == 1L &&
                     attr(t_i1, "intercept") == 1L && attr(t_i0, "intercept") == 0L &&
                     length(attr(t_i2, "term.labels")) == 2L && length(attr(t_ina, "term.labels")) == 2L &&
                     length(attr(t_d2, "term.labels")) == 2L && length(attr(t_dna, "term.labels")) == 2L &&
                     length(attr(t_chr, "term.labels")) == 2L && attr(del_be, "response") == 0L,
            contr_mm_ok = ncol(ct1) == 1L && nrow(ct_na_lvl) == 2L && ncol(c_no_contr) == 3L && ncol(c_ord1) == 1L && ncol(c_ord_noc) == 2L &&
                          ncol(mm_ord3) == 3L && ncol(mm_ord1) == 2L && ncol(mm_nocn) == 4L && any(is.nan(mm_na_fac)) &&
                          inherits(t_from_mf, "terms") && nrow(mm_env) == 4L && nrow(mf_int_df) == 3L && nrow(mf_int_empty) == 0L && ncol(mf_same_var) == 1L &&
                          nrow(mm_uncls_lst) == 3L && nrow(mm_other_cls) == 3L && nrow(mm_lm_not_stored) == 3L && nrow(mm_glm_obj) == 3L &&
                          nrow(mf_chr_omit) == 2L && nrow(mf_null_na) == 2L && length(na_lst) == 2L && is.null(mr_empty),
            lm_e1 = lf_mid_alias$rank == 3L && lf_zero_col_norm$rank == 2L && lf_wide$rank == 2L && is.finite(sum_wt_s$r.squared) && is.finite(ll_wt_s) &&
                    inherits(fm_extr, "formula") && length(pr_xm$se.fit) == 4L &&
                    gf_bin_3d$converged && gf_bin_1c$converged && gf_w_all0$rank >= 0L && gf_chr_emp_fam$converged,
            lm_e2 = is.na(sum_sat$sigma) && all(is.na(pr_sat$se.fit)),
            lm_e3 = all(is.na(rs_sat)) && all(is.na(rt_sat)) && all(is.na(cd_sat)) && nrow(an_sat) == 2L && all(is.na(rt_df1)),
            lm_e4 = sum_int_only$r.squared == 0 && sum_const_y$r.squared == 0 && is.na(an_const_y[["F value"]][1L]),
            lm_e5a = fit_zero_col$rank == 0L,
            lm_e5b = nrow(an_alias) == 3L,
            lm_e5c = is.na(an_rev$F[2L]),
            lm_e5d = is.na(an_two_sat$F[2L]),
            glm_edge_ok = nobs(g_w0_pois) == 4L && is.finite(AIC(g_w0_gam)) && !g_max1$converged &&
                          length(coef(g_noint)) == 1L && g_zero_col$rank == 0L && g_bin_zero_tot$converged &&
                          gf_full$converged && gf_null_fam$converged && gf_list_fam$converged &&
                          is.na(sg_sat$dispersion) && length(pg_nose) == 5L && inherits(sg_min, "summary.glm") && inherits(sl_min, "summary.lm"),
            gen_ok = length(fv_alias) == 4L && nobs_unw == 4L && length(pr_uncls) == 2L && length(hv_empty) == 0L
        )
        "#,
    )?;

    for (code, needle) in [
        ("quasi(link = log, variance = stop('q_boom'))", "q_boom"),
        (
            "withCallingHandlers(model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), weights = c('1', 'bad')), warning = function(w) stop('w_mf'))",
            "w_mf",
        ),
        (
            "f_w <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); withCallingHandlers(AIC(f_w, k = 'bad'), warning = function(w) stop('w_mod'))",
            "w_mod",
        ),
        ("terms(y ~ (-.))", "no 'data'"),
        ("terms(y ~ . + a)", "no 'data'"),
        ("terms(y ~ a + .)", "no 'data'"),
        ("terms(y ~ . - a)", "no 'data'"),
        ("terms(y ~ a - .)", "no 'data'"),
        ("terms(y ~ . : a)", "no 'data'"),
        ("terms(y ~ a : .)", "no 'data'"),
        ("terms(y ~ . * a)", "no 'data'"),
        ("terms(y ~ a * .)", "no 'data'"),
        ("terms(y ~ (.)^2)", "no 'data'"),
        ("as.formula()", "missing"),
        ("as.formula(NA_character_)", "cannot coerce"),
        ("as.formula('y ~ )')", "unexpected"),
        ("as.formula('1 + 2')", "not a '~' formula"),
        ("as.formula('123')", "not a '~' formula"),
        ("as.formula(quote(a + b))", "cannot coerce"),
        ("as.formula(quote((1)(x)))", "cannot coerce"),
        ("as.formula(list(1))", "cannot coerce"),
        ("as.formula(list(other = 1))", "cannot coerce"),
        ("terms()", "missing"),
        ("terms(123)", "cannot coerce"),
        ("delete.response()", "missing"),
        ("delete.response(123)", "cannot coerce"),
        ("delete.response(~ .)", "no 'data'"),
        ("na.omit()", "missing"),
        (
            "na.omit(structure(list(a = new.env(), b = c(1, NA)), class = 'data.frame', row.names = 1:2))",
            "not subsettable",
        ),
        ("model.frame()", "missing"),
        ("model.frame(123)", "cannot coerce"),
        ("model.frame(data.frame(x = 1:2))", "cannot coerce"),
        (
            "model.frame(structure(data.frame(x = 1:2), terms = 123L))",
            "cannot coerce",
        ),
        (
            "model.frame(structure(data.frame(), terms = ~ .))",
            "no 'data'",
        ),
        ("model.frame(~ .)", "no 'data'"),
        (
            "model.frame(stop('resp_err') ~ x, data = data.frame(x = 1:2))",
            "resp_err",
        ),
        (
            "model.frame(y ~ stop('rhs_err'), data = data.frame(y = 1:2))",
            "rhs_err",
        ),
        (
            "model.frame(y ~ x, data = list(y = 1:3, x = 1:2))",
            "lengths differ",
        ),
        (
            "model.frame(y ~ offset(off), data = list(y = 1:2, off = list(new.env(), new.env())))",
            "cannot coerce",
        ),
        (
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), offset = new.env())",
            "cannot coerce",
        ),
        (
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), offset = 1:3)",
            "offsets",
        ),
        (
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), weights = new.env())",
            "cannot coerce",
        ),
        (
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), weights = 1:3)",
            "weights",
        ),
        (
            "model.frame(y ~ x, data = data.frame(y = 1:2, x = 1:2), subset = new.env())",
            "cannot coerce",
        ),
        (
            "model.frame(y ~ x, data = data.frame(y = c(1, NA), x = 1:2), na.action = 'na.fail')",
            "missing values",
        ),
        ("model.response()", "missing"),
        ("model.response(1:3)", "model.frame"),
        ("contr.treatment()", "missing"),
        ("contr.treatment(new.env())", "cannot coerce"),
        ("contr.treatment(c(1L, 2L))", "invalid 'n'"),
        ("contr.treatment(-1L)", "invalid 'n'"),
        ("contr.treatment(character(0))", "empty levels"),
        ("contr.treatment(3L, base = new.env())", "cannot coerce"),
        (
            "contr.treatment(3L, base = 0)",
            "invalid number of levels or 'base'",
        ),
        ("contr.treatment(3L, contrasts = NA)", "missing value"),
        ("contr.sum()", "missing"),
        ("contr.sum(new.env())", "cannot coerce"),
        ("contr.sum(3L, contrasts = NA)", "missing value"),
        ("contr.poly()", "missing"),
        ("contr.poly(new.env())", "cannot coerce"),
        ("contr.poly(1L)", "invalid levels"),
        ("contr.poly(3L, scores = new.env())", "cannot coerce"),
        ("contr.poly(3L, contrasts = NA)", "missing value"),
        ("contrasts()", "missing"),
        ("contrasts(factor('a'), contrasts = NA)", "missing value"),
        ("contrasts(1:3)", "only to factors"),
        (
            "contrasts(factor(character(0)))",
            "invalid number of levels",
        ),
        (
            "f0 <- factor(character(0)); model.matrix(~ f0)",
            "invalid number of levels",
        ),
        (
            "f0 <- factor(character(0)); model.matrix(~ f0 - 1)",
            "invalid number of levels",
        ),
        (
            "model.matrix(structure(list(model = structure(data.frame(), terms = ~ .)), class = 'lm'))",
            "no 'data'",
        ),
        (
            "model.matrix(structure(list(model = structure(data.frame(x = 1:2), terms = ~ z)), class = 'lm'))",
            "not found in model.frame",
        ),
        (
            "x_nf <- 1:3; contrasts(x_nf) <- 'contr.sum'",
            "only to factors",
        ),
        (
            "f <- factor(c('a', 'b')); contrasts(f) <- new.env()",
            "cannot coerce",
        ),
        ("model.matrix()", "missing"),
        ("model.matrix(123)", "cannot coerce"),
        ("model.matrix(~ .)", "no 'data'"),
        ("x_bad <- new.env(); model.matrix(~ x_bad)", "cannot coerce"),
        (
            "model.matrix(~ f, data = data.frame(f = factor(c('a', 'b'))), contrasts.arg = list(f = 'bad'))",
            "unknown contrast",
        ),
        (
            "model.matrix(structure(list(model = 123), class = 'lm'))",
            "cannot coerce",
        ),
        ("lm.fit()", "missing"),
        ("lm.fit(new.env(), 1:2)", "cannot coerce"),
        ("lm.fit(cbind(1, 1:2), new.env())", "cannot coerce"),
        (
            "lm.wfit(cbind(1, 1:2), 1:2, w = new.env())",
            "cannot coerce",
        ),
        (
            "lm.fit(cbind(1, 1:2), 1:2, offset = new.env())",
            "cannot coerce",
        ),
        (
            "lm.fit(cbind(1, 1:2), 1:2, tol = new.env())",
            "cannot coerce",
        ),
        (
            "lm.fit(matrix(numeric(0), 0, 1), numeric(0))",
            "least-squares QR",
        ),
        ("lm.fit(cbind(1, 1:3), 1:2)", "least-squares QR"),
        ("lm.fit(cbind(1, 1:2), c(1, NA))", "least-squares QR"),
        ("lm.fit(cbind(1, c(1, NA)), 1:2)", "least-squares QR"),
        (
            "lm.wfit(cbind(1, 1:2), 1:2, w = 1:3)",
            "weights must be finite",
        ),
        (
            "lm.wfit(cbind(1, 1:2), 1:2, w = c(1, -1))",
            "weights must be finite",
        ),
        (
            "lm.wfit(cbind(1, 1:2), 1:2, w = c(1, Inf))",
            "weights must be finite",
        ),
        (
            "lm.fit(cbind(1, 1:2), 1:2, offset = 1:3)",
            "offset must be finite",
        ),
        (
            "lm.fit(cbind(1, 1:2), 1:2, offset = c(1, NA))",
            "offset must be finite",
        ),
        ("lm()", "missing"),
        ("lm(123)", "cannot coerce"),
        ("lm(y ~ ., data = NULL)", "no 'data'"),
        (
            "lm(y ~ f, data = data.frame(y = 1:2, f = factor(c('a', 'b'))), contrasts = list(f = 'bad'))",
            "unknown contrast",
        ),
        (
            "y_bad <- new.env(); x_ok <- 1; lm(y_bad ~ x_ok)",
            "cannot coerce",
        ),
        (
            "lm(y ~ x, data = data.frame(y = 1:2, x = 1:2), x = NA)",
            "missing value",
        ),
        (
            "lm(y ~ x, data = data.frame(y = 1:2, x = 1:2), model = NA)",
            "missing value",
        ),
        (
            "lm(y ~ x, data = data.frame(y = c(1, Inf), x = 1:2))",
            "least-squares QR",
        ),
        ("summary.lm()", "missing"),
        ("summary.lm(list())", "missing 'coefficients'"),
        (
            "summary.lm(list(coefficients = new.env()))",
            "cannot coerce",
        ),
        ("summary.lm(list(coefficients = 1))", "missing 'qr'"),
        (
            "summary.lm(list(coefficients = 1, qr = list()))",
            "missing cov.unscaled",
        ),
        (
            "summary.lm(list(coefficients = 1, qr = list(cov.unscaled = new.env())))",
            "cannot coerce",
        ),
        ("predict.lm()", "missing"),
        (
            "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f, se.fit = NA)",
            "missing value",
        ),
        (
            "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f, interval = NA_character_)",
            "invalid 'interval'",
        ),
        (
            "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f, level = new.env())",
            "cannot coerce",
        ),
        (
            "f <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3), model = FALSE, x = FALSE); predict(f, se.fit = TRUE)",
            "lacks 'model' or 'x'",
        ),
        (
            "predict.lm(list(x = new.env()), se.fit = TRUE)",
            "cannot coerce",
        ),
        (
            "predict.lm(list(x = matrix(1, 2, 1)), se.fit = TRUE)",
            "missing coefficients",
        ),
        (
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = new.env()), se.fit = TRUE)",
            "cannot coerce",
        ),
        (
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = 1), se.fit = TRUE)",
            "missing qr",
        ),
        (
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list()), se.fit = TRUE)",
            "missing r11.inv",
        ),
        (
            "predict.lm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list(r11.inv = new.env())), se.fit = TRUE)",
            "cannot coerce",
        ),
        (
            "predict.lm(list(terms = 123), newdata = data.frame(x = 1))",
            "cannot coerce",
        ),
        (
            "f_nd <- lm(y ~ z_missing_var, data = data.frame(y = 1:3, z_missing_var = 1:3)); predict(f_nd, newdata = data.frame(other = 1:2))",
            "not found",
        ),
        (
            "f_nd2 <- lm(y ~ x, data = data.frame(y = 1:3, x = 1:3)); predict(f_nd2, newdata = structure(list(x = list(new.env())), class = 'data.frame', row.names = 1L))",
            "cannot coerce",
        ),
        (
            "predict.lm(list(model = data.frame(x = 1:2), terms = 123L), se.fit = TRUE)",
            "cannot coerce",
        ),
        (
            "predict.lm(list(model = data.frame(), terms = ~ .), se.fit = TRUE)",
            "no 'data'",
        ),
        (
            "predict.lm(list(model = data.frame(x = 1:2), terms = ~ z_missing), se.fit = TRUE)",
            "not found in model.frame",
        ),
        (
            "predict.lm(list(terms = y ~ .), newdata = NULL, se.fit = TRUE)",
            "lacks 'model' or 'x'",
        ),
        ("poisson(link = NA_character_)", "invalid 'link'"),
        ("quasi(link = NA_character_)", "invalid 'link'"),
        ("quasi(variance = NA_character_)", "invalid 'variance'"),
        ("quasi(link = 'badlink')", "unrecognized GLM link"),
        ("glm.control(epsilon = new.env())", "cannot coerce"),
        ("glm.control(maxit = new.env())", "cannot coerce"),
        ("glm.control(trace = NA)", "missing value"),
        ("glm.fit()", "missing"),
        ("glm.fit(new.env(), 1:2)", "cannot coerce"),
        ("glm.fit(cbind(1, 1:2))", "missing"),
        (
            "glm.fit(cbind(1, 1:2), 1:2, weights = new.env())",
            "cannot coerce",
        ),
        (
            "glm.fit(cbind(1, 1:2), 1:2, offset = new.env())",
            "cannot coerce",
        ),
        (
            "glm.fit(cbind(1, 1:2), 1:2, family = 123)",
            "not a valid GLM family",
        ),
        (
            "glm.fit(cbind(1, 1:2), 1:2, family = list(family = 'unknown'))",
            "unknown GLM family",
        ),
        (
            "glm.fit(cbind(1, 1:2), 1:2, family = list(family = 'gaussian', link = 'bad'))",
            "unrecognized GLM link",
        ),
        (
            "glm.fit(cbind(1, 1:2), 1:2, family = 'nonexistent_fam')",
            "not found",
        ),
        (
            "glm.fit(cbind(1, 1:2), 1:2, family = function() stop('fam_cb_err'))",
            "fam_cb_err",
        ),
        (
            "bad_fam_fn <- function() stop('bf_err'); glm.fit(cbind(1, 1:2), 1:2, family = 'bad_fam_fn')",
            "bf_err",
        ),
        ("glm.fit(cbind(1, 1:2), new.env())", "cannot coerce"),
        (
            "glm.fit(cbind(1, 1:2), cbind(c(-1, 2), c(2, 2)), family = binomial())",
            "negative counts",
        ),
        (
            "glm.fit(cbind(1, 1:2), structure(list(1, 2, 3, 4), dim = c(2L, 2L)), family = binomial())",
            "cannot coerce",
        ),
        (
            "glm.fit(cbind(1, 1:2), list(new.env(), new.env()), family = binomial())",
            "cannot coerce",
        ),
        ("glm.fit(cbind(1, 1:2), c(1, Inf))", "least-squares QR"),
        ("glm()", "missing"),
        ("glm(123)", "cannot coerce"),
        (
            "glm(y ~ x, family = 123, data = data.frame(y = 1:2, x = 1:2))",
            "not a valid GLM family",
        ),
        ("glm(y ~ ., data = NULL)", "no 'data'"),
        (
            "glm(y ~ f, data = data.frame(y = 1:2, f = factor(c('a', 'b'))), contrasts = list(f = 'bad'))",
            "unknown contrast",
        ),
        (
            "glm(y ~ x, family = binomial, data = data.frame(y = c(-1, 0.5), x = 1:2))",
            "0 <= y <= 1",
        ),
        (
            "y_bad <- new.env(); x_ok <- 1; glm(y_bad ~ x_ok)",
            "cannot coerce",
        ),
        (
            "glm(y ~ x, data = data.frame(y = 1:2, x = 1:2), x = NA)",
            "missing value",
        ),
        (
            "glm(y ~ x, data = data.frame(y = 1:2, x = 1:2), model = NA)",
            "missing value",
        ),
        (
            "glm(y ~ x, data = data.frame(y = c(1, Inf), x = 1:2))",
            "least-squares QR",
        ),
        ("summary.glm()", "missing"),
        ("summary.glm(list())", "missing coefficients"),
        (
            "summary.glm(list(coefficients = new.env()))",
            "cannot coerce",
        ),
        ("summary.glm(list(coefficients = 1))", "missing family"),
        (
            "summary.glm(list(coefficients = 1, family = gaussian()))",
            "missing qr",
        ),
        (
            "summary.glm(list(coefficients = 1, family = gaussian(), qr = list()))",
            "missing cov.unscaled",
        ),
        (
            "summary.glm(list(coefficients = 1, family = gaussian(), qr = list(cov.unscaled = new.env())))",
            "cannot coerce",
        ),
        ("residuals.glm()", "missing"),
        (
            "residuals.glm(list(), type = NA_character_)",
            "invalid 'type'",
        ),
        (
            "residuals.glm(list(family = 123))",
            "not a valid GLM family",
        ),
        ("vcov.glm()", "missing"),
        ("vcov.glm(list())", "missing coefficients"),
        ("predict.glm()", "missing"),
        (
            "predict.glm(list(), type = NA_character_)",
            "invalid 'type'",
        ),
        ("predict.glm(list(), se.fit = NA)", "missing value"),
        ("predict.glm(list(family = 123))", "not a valid GLM family"),
        ("predict.glm(list())", "lacks 'model' or 'x'"),
        (
            "predict.glm(list(x = matrix(1, 2, 1)))",
            "missing coefficients",
        ),
        (
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = new.env()))",
            "cannot coerce",
        ),
        (
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = 1))",
            "missing qr",
        ),
        (
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list()))",
            "missing r11.inv",
        ),
        (
            "predict.glm(list(x = matrix(1, 2, 1), coefficients = 1, qr = list(r11.inv = new.env())))",
            "cannot coerce",
        ),
        ("vcov(list())", "missing 'coefficients'"),
        ("confint(list(), level = new.env())", "cannot coerce"),
        ("confint(list())", "missing 'coefficients'"),
        (
            "confint(structure(list(), class = 'glm'))",
            "missing coefficients",
        ),
        ("logLik(list())", "not a fitted"),
        ("AIC(list(), k = new.env())", "cannot coerce"),
        ("AIC(list())", "not a fitted"),
        ("AIC(list(), list())", "not a fitted"),
        (
            "AIC(structure(list(new.env()), class = 'logLik'))",
            "cannot coerce",
        ),
        ("hatvalues(list())", "missing qr"),
        ("rstandard(list())", "missing qr"),
        ("anova()", "missing"),
        ("anova(list())", "missing qr"),
        (
            "local({ print.data.frame <- function(x, ...) stop('pa_err'); print.anova(list()) })",
            "pa_err",
        ),
    ] {
        assert_err(code, needle)?;
    }
    Ok(())
}
