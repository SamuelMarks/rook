// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Phase 5.1–5.3 integration tests for deterministic `PRNG`, `sample`, special math, and 20 distributions.

use super::{assert_checks, assert_err_cases, assert_session_checks};
use rook_error::RookResult;
use rook_eval::RSession;

/// Verifies Phase 5.1 deterministic `PRNG`, `.Random.seed` round-tripping, `RNGkind`, `RNGversion`, and `sample`.
///
/// # Returns
/// `Ok(())` when all `PRNG` and sampling checks succeed.
///
/// # Errors
/// Propagates assertion or evaluation failures.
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

    assert_err_cases(&[
        (
            ".Random.seed <- 'bad'; runif(1)",
            ".Random.seed is not an integer vector",
        ),
        (
            ".Random.seed <- list(1L); runif(1)",
            ".Random.seed is not an integer vector",
        ),
        (
            "delayedAssign('.Random.seed', 1L); runif(1)",
            ".Random.seed is not an integer vector",
        ),
        ("set.seed()", "missing"),
        ("set.seed(NA_integer_)", "not a valid integer"),
        ("RNGversion()", "missing"),
        ("sample()", "missing"),
        ("sample.int(-3)", "invalid first argument"),
        ("sample.int(5, -1)", "invalid 'size' argument"),
        ("sample.int(5, 2, prob = c(1, NA, 1, 1, 1))", "NA"),
    ])
}

/// Verifies Phase 5.2 unary S3 `Math` special functions and multi-argument special functions.
///
/// # Returns
/// `Ok(())` when all special math assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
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

    assert_err_cases(&[
        ("psigamma()", "missing"),
        ("besselI()", "missing"),
        ("beta(1)", "missing"),
        ("beta()", "missing"),
    ])
}

/// Verifies continuous distribution families (`norm`, `unif`, `exp`, `gamma`, `chisq`, `t`, `f`, `beta`, `lnorm`, `weibull`, `cauchy`, `logis`).
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all continuous family roundtrips pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_continuous_distributions(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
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
            mat_preserve = all(dim(dn_mat) == c(1L, 2L)),
            na_warns = all(is.na(na_rng1)) && all(is.na(na_rng2)) && all(is.na(na_rng3)) && is.nan(bad_gam_sc) && is.nan(bad_nb_mu) && w_seen >= 3L
        )
        "#,
    )?;
    Ok(())
}

/// Verifies discrete/nonparametric distributions (`binom`, `pois`, `geom`, `nbinom`, `hyper`, `wilcox`, `signrank`, `multinom`, `tukey`, `p.adjust`).
///
/// # Arguments
/// * `sess` - Active `RSession`.
///
/// # Returns
/// `Ok(())` when all discrete family roundtrips pass.
///
/// # Errors
/// Propagates assertion failures.
fn verify_discrete_distributions(sess: &mut RSession) -> RookResult<()> {
    let _ = assert_session_checks(
        sess,
        r#"
        # Big binomial draw exceeding i32::MAX exercises `fits_i32 = false` fallback to double!
        big_bin <- rbinom(2L, size = 5e9, prob = 0.9)

        rm_named <- rmultinom(3L, size = 10L, prob = c(a = 0.2, b = 0.3, c = 0.5))
        padj <- p.adjust(c(p1 = 0.01, p2 = 0.04, p3 = 0.20), method = "BH", n = 4L)

        list(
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
            padj_rt = length(p.adjust.methods) == 8L && all(names(padj) == c("p1", "p2", "p3")) && padj[1L] < padj[3L]
        )
        "#,
    )?;
    Ok(())
}

/// Verifies Phase 5.3 all 20 `d/p/q/r` distribution families, `ptukey`/`qtukey`, `p.adjust`, and `stats::*`.
///
/// # Returns
/// `Ok(())` when all distribution checks and error assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn phase5_3_all_twenty_distributions_suite() -> RookResult<()> {
    let mut sess = RSession::default();
    verify_continuous_distributions(&mut sess)?;
    verify_discrete_distributions(&mut sess)?;

    assert_err_cases(&[
        ("dgamma(1, shape = 2, rate = 1, scale = 1)", "not both"),
        ("dnbinom(1, size = 2, prob = 0.5, mu = 2)", "both specified"),
        ("dnbinom(1, size = 2)", "missing"),
        ("rnorm(-1)", "invalid arguments"),
        ("dnorm()", "missing"),
        ("pnorm()", "missing"),
        ("rnorm()", "missing"),
        ("rmultinom()", "missing"),
        ("rmultinom(2)", "missing"),
        ("rmultinom(2, -1, c(0.5, 0.5))", "invalid 'size'"),
        ("rmultinom(2, 5)", "missing"),
        ("rmultinom(2, 5, c(0.5, NA))", "finite and non-negative"),
        ("p.adjust()", "missing"),
        ("p.adjust(c(0.1, 0.2), n = -1)", "invalid 'n'"),
    ])
}

/// Verifies `PRNG`, `RNGkind`, `sample`, and special-math coercion/validation error paths.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates failed error assertions.
fn verify_prng_and_special_math_edge_errors() -> RookResult<()> {
    assert_err_cases(&[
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
    ])
}

/// Verifies distribution, `multinom`, `ptukey`, and `p.adjust` coercion/validation error paths.
///
/// # Returns
/// `Ok(())` when every error case matches.
///
/// # Errors
/// Propagates failed error assertions.
fn verify_distribution_edge_errors() -> RookResult<()> {
    assert_err_cases(&[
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
    ])
}

/// Exhaustive edge, warning, and error-path tests for `identity`, `PRNG`, special math, and all 20 distributions.
///
/// # Returns
/// `Ok(())` when all edge checks and error paths pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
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

    verify_prng_and_special_math_edge_errors()?;
    verify_distribution_edge_errors()
}
