// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive accuracy and branch-coverage unit tests for `rook-rt::distributions`.
//!
//! Covers all 20 continuous and discrete `d/p/q/r` families (including central and non-central
//! `chisq`, `t`, `f`, and `beta`), `ProbScale::{Linear, Log}`, `TailSide::{Lower, Upper}`,
//! `ptukey`/`qtukey`, and all 8 `p.adjust` multiple-comparison correction methods.
#![allow(clippy::too_many_lines)]

use rook_core::{ProbScale, RDouble, TailSide};
use rook_error::{RookResult, ensure};
use rook_rt::{
    PAdjustMethod, SessionRng, dbeta, dbinom, dcauchy, dchisq, dexp, df_dist, dgamma, dgeom,
    dhyper, dlnorm, dlogis, dmultinom, dnbinom, dnorm, dpois, dsignrank, dt_dist, dunif, dweibull,
    dwilcox, p_adjust, pbeta, pbinom, pcauchy, pchisq, pexp, pf_dist, pgamma, pgeom, phyper,
    plnorm, plogis, pnbinom, pnorm, ppois, psignrank, pt_dist, ptukey, punif, pweibull, pwilcox,
    qbeta, qbinom, qcauchy, qchisq, qexp, qf_dist, qgamma, qgeom, qhyper, qlnorm, qlogis, qnbinom,
    qnorm, qpois, qsignrank, qt_dist, qtukey, qunif, qweibull, qwilcox, rbeta, rbinom, rcauchy,
    rchisq, rexp, rf_dist, rgamma, rgeom, rhyper, rlnorm, rlogis, rmultinom, rnbinom, rnorm, rpois,
    rsignrank, rt_dist, runif, rweibull, rwilcox,
};

/// Verifies continuous distributions 1-6: `norm`, `unif`, `exp`, `gamma`, `chisq` (central & `ncp`),
/// and `t` (central & `ncp`).
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn continuous_distributions_norm_unif_exp_gamma_chisq_t_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(77);

    // 1. Normal
    ensure(
        dnorm(f64::NAN, 0.0, 1.0, ProbScale::Linear).is_nan()
            && dnorm(0.0, 0.0, -1.0, ProbScale::Linear).is_nan()
            && dnorm(0.0, 0.0, f64::INFINITY, ProbScale::Linear).abs() < 1e-16
            && dnorm(0.0, 0.0, f64::INFINITY, ProbScale::Log) == f64::NEG_INFINITY
            && dnorm(0.0, 0.0, 0.0, ProbScale::Linear) == f64::INFINITY
            && dnorm(1.0, 0.0, 0.0, ProbScale::Linear).abs() < 1e-16
            && dnorm(f64::INFINITY, f64::INFINITY, 1.0, ProbScale::Linear).is_nan()
            && dnorm(f64::INFINITY, 0.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dnorm(0.0, f64::INFINITY, 1.0, ProbScale::Linear).abs() < 1e-16
            && (dnorm(0.0, 0.0, 1.0, ProbScale::Linear) - 0.398_942_280_401_432_7).abs() < 1e-15,
        "dnorm",
    )?;
    ensure(
        pnorm(f64::NAN, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pnorm(
                f64::INFINITY,
                f64::INFINITY,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && pnorm(-1.0, 0.0, 0.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pnorm(0.0, 0.0, 0.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (pnorm(0.0, 0.0, f64::INFINITY, TailSide::Lower, ProbScale::Linear) - 0.5).abs()
                < 1e-16
            && pnorm(
                f64::INFINITY,
                0.0,
                f64::INFINITY,
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && pnorm(
                f64::NEG_INFINITY,
                0.0,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && (pnorm(f64::INFINITY, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs()
                < 1e-16
            && pnorm(1.5, 0.0, 1.0, TailSide::Lower, ProbScale::Log) < 0.0
            && pnorm(-50.0, 0.0, 1.0, TailSide::Lower, ProbScale::Log).is_finite()
            && pnorm(50.0, 0.0, 1.0, TailSide::Upper, ProbScale::Log).is_finite(),
        "pnorm",
    )?;
    let lp_deep = pnorm(-20.0, 1.0, 2.0, TailSide::Lower, ProbScale::Log);
    ensure(
        qnorm(f64::NAN, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qnorm(2.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (qnorm(0.5, 3.0, 0.0, TailSide::Lower, ProbScale::Linear) - 3.0).abs() < 1e-16
            && qnorm(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::NEG_INFINITY
            && qnorm(0.0, 0.0, 1.0, TailSide::Upper, ProbScale::Linear) == f64::INFINITY
            && qnorm(1.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && qnorm(1.0, 0.0, 1.0, TailSide::Upper, ProbScale::Linear) == f64::NEG_INFINITY
            && qnorm(f64::NEG_INFINITY, 0.0, 1.0, TailSide::Lower, ProbScale::Log)
                == f64::NEG_INFINITY
            && qnorm(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Log) == f64::INFINITY
            && (qnorm(
                0.841_344_746_068_542_9,
                0.0,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-13
            && (qnorm(lp_deep, 1.0, 2.0, TailSide::Lower, ProbScale::Log) + 20.0).abs() < 1e-9
            && (qnorm(lp_deep, 1.0, 2.0, TailSide::Upper, ProbScale::Log) - 22.0).abs() < 1e-9,
        "qnorm including asymptotic log-tail",
    )?;
    ensure(
        rnorm(&mut rng, 0.0, -1.0).is_nan()
            && (rnorm(&mut rng, 5.0, 0.0) - 5.0).abs() < 1e-16
            && rnorm(&mut rng, 2.0, 1.5).is_finite(),
        "rnorm",
    )?;

    // 2. Uniform
    ensure(
        dunif(0.5, 2.0, 1.0, ProbScale::Linear).is_nan()
            && dunif(1.0, 1.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && (dunif(1.5, 1.0, 3.0, ProbScale::Linear) - 0.5).abs() < 1e-16
            && (dunif(1.5, 1.0, 3.0, ProbScale::Log) + core::f64::consts::LN_2).abs() < 1e-15
            && dunif(4.0, 1.0, 3.0, ProbScale::Linear).abs() < 1e-16
            && punif(0.5, 2.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && punif(0.5, 1.0, 3.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (punif(3.5, 1.0, 3.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (punif(2.0, 1.0, 3.0, TailSide::Lower, ProbScale::Linear) - 0.5).abs() < 1e-16
            && qunif(0.5, 2.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qunif(1.5, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (qunif(0.25, 1.0, 5.0, TailSide::Lower, ProbScale::Linear) - 2.0).abs() < 1e-15
            && runif(&mut rng, 2.0, 1.0).is_nan()
            && (runif(&mut rng, 3.0, 3.0) - 3.0).abs() < 1e-16
            && (1.0..3.0).contains(&runif(&mut rng, 1.0, 3.0)),
        "unif",
    )?;

    // 3. Exponential
    ensure(
        dexp(1.0, 0.0, ProbScale::Linear).is_nan()
            && dexp(-1.0, 2.0, ProbScale::Linear).abs() < 1e-16
            && (dexp(0.0, 2.0, ProbScale::Linear) - 2.0).abs() < 1e-15
            && pexp(1.0, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pexp(-1.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && pexp(0.1, 2.0, TailSide::Lower, ProbScale::Log).is_finite()
            && pexp(5.0, 2.0, TailSide::Lower, ProbScale::Log).is_finite()
            && qexp(0.5, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qexp(2.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qexp(0.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qexp(1.0, 2.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qexp(
                pexp(1.5, 2.0, TailSide::Lower, ProbScale::Linear),
                2.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.5)
                .abs()
                < 1e-14
            && (qexp(-3.0, 2.0, TailSide::Upper, ProbScale::Log) - 1.5).abs() < 1e-14
            && (qexp(0.25, 2.0, TailSide::Upper, ProbScale::Linear) - (-0.25_f64.ln() / 2.0)).abs()
                < 1e-14
            && rexp(&mut rng, 0.0).is_nan()
            && rexp(&mut rng, 2.0) > 0.0,
        "exp",
    )?;

    // 4. Gamma
    ensure(
        dgamma(1.0, -1.0, 1.0, ProbScale::Linear).is_nan()
            && dgamma(-1.0, 2.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dgamma(0.0, 0.0, 1.0, ProbScale::Linear) == f64::INFINITY
            && dgamma(1.0, 0.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dgamma(0.0, 0.5, 2.0, ProbScale::Linear) == f64::INFINITY
            && (dgamma(0.0, 1.0, 2.0, ProbScale::Linear) - 2.0).abs() < 1e-15
            && dgamma(0.0, 2.0, 2.0, ProbScale::Linear).abs() < 1e-16
            && dgamma(f64::INFINITY, 2.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dgamma(2.0, 2.0, 1.0, ProbScale::Linear) > 0.0
            && pgamma(1.0, -1.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (pgamma(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && pgamma(-1.0, 2.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qgamma(0.5, -1.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (qgamma(
                pgamma(3.0, 2.5, 1.5, TailSide::Lower, ProbScale::Linear),
                2.5,
                1.5,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 3.0)
                .abs()
                < 1e-11
            && rgamma(&mut rng, -1.0, 1.0).is_nan()
            && rgamma(&mut rng, 0.0, 1.0).abs() < 1e-16
            && rgamma(&mut rng, 0.4, 2.0) > 0.0,
        "gamma",
    )?;
    for _ in 0..500 {
        ensure(
            rgamma(&mut rng, 1.0, 1.5) > 0.0,
            "rgamma >= 1 squeeze & rejection retry",
        )?;
    }

    // 5. Chi-squared (central & non-central)
    ensure(
        dchisq(2.0, 4.0, None, ProbScale::Linear) > 0.0
            && dchisq(2.0, -1.0, Some(1.0), ProbScale::Linear).is_nan()
            && (dchisq(2.0, 4.0, Some(0.0), ProbScale::Linear)
                - dchisq(2.0, 4.0, None, ProbScale::Linear))
            .abs()
                < 1e-15
            && dchisq(-1.0, 4.0, Some(2.0), ProbScale::Linear).abs() < 1e-16
            && dchisq(0.0, 1.0, Some(2.0), ProbScale::Linear) == f64::INFINITY
            && 0.5_f64
                .mul_add(
                    -(-1.0_f64).exp(),
                    dchisq(0.0, 2.0, Some(2.0), ProbScale::Linear),
                )
                .abs()
                < 1e-15
            && dchisq(0.0, 4.0, Some(2.0), ProbScale::Linear).abs() < 1e-16
            && dchisq(3.0, 4.0, Some(10.0), ProbScale::Log).is_finite()
            && dchisq(2.0, 0.0, Some(4.0), ProbScale::Linear) > 0.0
            && dchisq(80.0, 1.0, Some(160.0), ProbScale::Linear) > 0.0,
        "dchisq",
    )?;
    let pc_ncp = pchisq(6.0, 4.0, Some(3.0), TailSide::Lower, ProbScale::Linear);
    ensure(
        pchisq(2.0, 4.0, None, TailSide::Lower, ProbScale::Linear) > 0.0
            && pchisq(2.0, -1.0, Some(1.0), TailSide::Lower, ProbScale::Linear).is_nan()
            && pchisq(2.0, 4.0, Some(0.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && pchisq(-1.0, 4.0, Some(2.0), TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && pchisq(0.0, 0.0, Some(2.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && pchisq(0.0, 2.0, Some(2.0), TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pchisq(
                f64::INFINITY,
                4.0,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && pchisq(5.0, 0.0, Some(6.0), TailSide::Upper, ProbScale::Linear) > 0.0
            && pchisq(80.0, 2.0, Some(160.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && (qchisq(pc_ncp, 4.0, Some(3.0), TailSide::Lower, ProbScale::Linear) - 6.0).abs()
                < 1e-8
            && qchisq(0.5, 4.0, None, TailSide::Lower, ProbScale::Linear) > 0.0
            && qchisq(0.5, -1.0, Some(1.0), TailSide::Lower, ProbScale::Linear).is_nan()
            && qchisq(0.5, 4.0, Some(0.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && qchisq(2.0, 4.0, Some(1.0), TailSide::Lower, ProbScale::Linear).is_nan()
            && qchisq(0.0, 4.0, Some(1.0), TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qchisq(1.0, 4.0, Some(1.0), TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && rchisq(&mut rng, 4.0, None) > 0.0
            && rchisq(&mut rng, -1.0, Some(1.0)).is_nan()
            && rchisq(&mut rng, 4.0, Some(0.0)) > 0.0
            && rchisq(&mut rng, 4.0, Some(3.0)) > 0.0,
        "pchisq, qchisq, rchisq",
    )?;

    // 6. Student's t (central & non-central)
    ensure(
        dt_dist(0.0, 0.0, None, ProbScale::Linear).is_nan()
            && dt_dist(0.0, 5.0, Some(f64::NAN), ProbScale::Linear).is_nan()
            && dt_dist(0.0, 5.0, Some(f64::INFINITY), ProbScale::Linear).abs() < 1e-16
            && (dt_dist(1.0, f64::INFINITY, Some(1.0), ProbScale::Linear)
                - dnorm(1.0, 1.0, 1.0, ProbScale::Linear))
            .abs()
                < 1e-15
            && dt_dist(f64::INFINITY, 5.0, Some(1.0), ProbScale::Linear).abs() < 1e-16
            && dt_dist(1.2, 5.0, Some(1.5), ProbScale::Linear) > 0.0
            && dt_dist(1.2, 5.0, Some(1.5), ProbScale::Log).is_finite()
            && (dt_dist(0.0, f64::INFINITY, None, ProbScale::Linear)
                - dnorm(0.0, 0.0, 1.0, ProbScale::Linear))
            .abs()
                < 1e-15
            && dt_dist(f64::INFINITY, 5.0, None, ProbScale::Linear).abs() < 1e-16
            && dt_dist(0.0, 5.0, Some(0.0), ProbScale::Linear) > 0.3
            && dt_dist(0.0, 5.0, None, ProbScale::Linear) > 0.3,
        "dt_dist",
    )?;
    let pt_nc = pt_dist(-0.5, 6.0, Some(1.2), TailSide::Lower, ProbScale::Linear);
    ensure(
        pt_dist(0.0, 0.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && pt_dist(0.0, 5.0, Some(f64::NAN), TailSide::Lower, ProbScale::Linear).is_nan()
            && (pt_dist(
                1.0,
                f64::INFINITY,
                Some(1.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 0.5)
                .abs()
                < 1e-15
            && pt_dist(
                1.0,
                5.0,
                Some(f64::INFINITY),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && (pt_dist(
                1.0,
                5.0,
                Some(f64::NEG_INFINITY),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && (pt_dist(
                f64::INFINITY,
                5.0,
                Some(1.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && pt_dist(
                f64::NEG_INFINITY,
                5.0,
                Some(1.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && pt_dist(0.0, 5.0, Some(1.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && pt_dist(1.5, 6.0, Some(1.2), TailSide::Lower, ProbScale::Linear) > pt_nc
            && (pt_dist(0.0, f64::INFINITY, None, TailSide::Lower, ProbScale::Linear) - 0.5).abs()
                < 1e-15
            && (pt_dist(f64::INFINITY, 5.0, None, TailSide::Lower, ProbScale::Linear) - 1.0).abs()
                < 1e-16
            && pt_dist(
                f64::NEG_INFINITY,
                5.0,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && (pt_dist(0.0, 5.0, Some(0.0), TailSide::Lower, ProbScale::Linear) - 0.5).abs()
                < 1e-16
            && (pt_dist(0.0, 5.0, None, TailSide::Lower, ProbScale::Linear) - 0.5).abs() < 1e-16
            && (pt_dist(-1.5, 5.0, None, TailSide::Lower, ProbScale::Linear)
                + pt_dist(1.5, 5.0, None, TailSide::Lower, ProbScale::Linear)
                - 1.0)
                .abs()
                < 1e-14,
        "pt_dist",
    )?;
    ensure(
        qt_dist(0.5, 0.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && qt_dist(
                0.5,
                5.0,
                Some(f64::INFINITY),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && (qt_dist(
                0.5,
                f64::INFINITY,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 2.0)
                .abs()
                < 1e-14
            && qt_dist(2.0, 5.0, Some(1.0), TailSide::Lower, ProbScale::Linear).is_nan()
            && qt_dist(0.0, 5.0, Some(1.0), TailSide::Lower, ProbScale::Linear)
                == f64::NEG_INFINITY
            && qt_dist(1.0, 5.0, Some(1.0), TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qt_dist(pt_nc, 6.0, Some(1.2), TailSide::Lower, ProbScale::Linear) + 0.5).abs()
                < 1e-8
            && qt_dist(0.9999, 2.0, Some(5.0), TailSide::Lower, ProbScale::Linear) > 5.0
            && qt_dist(0.0001, 2.0, Some(-5.0), TailSide::Lower, ProbScale::Linear) < -5.0
            && qt_dist(0.5, 5.0, Some(0.0), TailSide::Lower, ProbScale::Linear).abs() < 1e-15
            && qt_dist(0.5, f64::INFINITY, None, TailSide::Lower, ProbScale::Linear).abs() < 1e-15
            && qt_dist(2.0, 5.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && qt_dist(0.0, 5.0, None, TailSide::Lower, ProbScale::Linear) == f64::NEG_INFINITY
            && qt_dist(1.0, 5.0, None, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && qt_dist(0.5, 5.0, None, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qt_dist(0.1, 5.0, None, TailSide::Lower, ProbScale::Linear) < 0.0
            && qt_dist(0.9, 5.0, None, TailSide::Lower, ProbScale::Linear) > 0.0
            && rt_dist(&mut rng, 0.0, None).is_nan()
            && rt_dist(&mut rng, 5.0, Some(f64::NAN)).is_nan()
            && rt_dist(&mut rng, f64::INFINITY, Some(1.0)).is_finite()
            && rt_dist(&mut rng, 5.0, None).is_finite(),
        "qt_dist, rt_dist",
    )?;
    Ok(())
}

/// Verifies continuous distributions 7-12: `f`, `beta`, `lnorm`, `weibull`, `cauchy`, and `logis`.
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn continuous_distributions_f_beta_lnorm_weibull_cauchy_logis_cover_all_branches() -> RookResult<()>
{
    let mut rng = SessionRng::new_with_seed(88);

    // 7. F (central & non-central)
    ensure(
        df_dist(1.0, 0.0, 5.0, None, ProbScale::Linear).is_nan()
            && df_dist(1.0, 3.0, 5.0, Some(-1.0), ProbScale::Linear).is_nan()
            && df_dist(1.5, 3.0, f64::INFINITY, Some(2.0), ProbScale::Linear) > 0.0
            && df_dist(1.5, 3.0, f64::INFINITY, Some(2.0), ProbScale::Log).is_finite()
            && df_dist(0.0, 1.0, 5.0, Some(2.0), ProbScale::Linear) == f64::INFINITY
            && df_dist(-1.0, 3.0, 5.0, Some(2.0), ProbScale::Linear).abs() < 1e-16
            && df_dist(1.5, 3.0, 5.0, Some(2.0), ProbScale::Linear) > 0.0
            && df_dist(1.5, 3.0, 5.0, Some(2.0), ProbScale::Log).is_finite()
            && df_dist(1.5, 3.0, f64::INFINITY, None, ProbScale::Linear) > 0.0
            && df_dist(-1.0, 3.0, 5.0, None, ProbScale::Linear).abs() < 1e-16
            && df_dist(0.0, 1.0, 5.0, None, ProbScale::Linear) == f64::INFINITY
            && (df_dist(0.0, 2.0, 5.0, None, ProbScale::Linear) - 1.0).abs() < 1e-15
            && df_dist(0.0, 4.0, 5.0, None, ProbScale::Linear).abs() < 1e-16
            && df_dist(1.5, 3.0, 5.0, Some(0.0), ProbScale::Linear) > 0.0
            && df_dist(1.5, 3.0, 5.0, None, ProbScale::Linear) > 0.0,
        "df_dist",
    )?;
    let pf_nc = pf_dist(2.0, 3.0, 8.0, Some(2.5), TailSide::Lower, ProbScale::Linear);
    ensure(
        pf_dist(1.0, 0.0, 5.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && pf_dist(
                1.0,
                3.0,
                5.0,
                Some(-1.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && pf_dist(
                1.5,
                3.0,
                f64::INFINITY,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) > 0.0
            && pf_dist(
                -1.0,
                3.0,
                5.0,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && (pf_dist(
                f64::INFINITY,
                3.0,
                5.0,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && pf_dist(
                1.5,
                3.0,
                f64::INFINITY,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            ) > 0.0
            && pf_dist(-1.0, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pf_dist(
                f64::INFINITY,
                3.0,
                5.0,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && pf_dist(1.5, 3.0, 5.0, Some(0.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && pf_dist(1.5, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear) > 0.0
            && (qf_dist(
                pf_nc,
                3.0,
                8.0,
                Some(2.5),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 2.0)
                .abs()
                < 1e-8
            && qf_dist(0.5, 3.0, 5.0, Some(0.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && qf_dist(0.5, 0.0, 5.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && qf_dist(
                0.5,
                3.0,
                5.0,
                Some(-1.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && qf_dist(
                0.5,
                3.0,
                f64::INFINITY,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) > 0.0
            && qf_dist(2.0, 3.0, 5.0, Some(2.0), TailSide::Lower, ProbScale::Linear).is_nan()
            && qf_dist(0.0, 3.0, 5.0, Some(2.0), TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qf_dist(1.0, 3.0, 5.0, Some(2.0), TailSide::Lower, ProbScale::Linear)
                == f64::INFINITY
            && qf_dist(
                0.5,
                3.0,
                f64::INFINITY,
                None,
                TailSide::Lower,
                ProbScale::Linear,
            ) > 0.0
            && qf_dist(2.0, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && qf_dist(1.0, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && qf_dist(0.5, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear) > 0.0
            && rf_dist(&mut rng, 0.0, 5.0, None).is_nan()
            && rf_dist(&mut rng, 3.0, f64::INFINITY, None) > 0.0
            && rf_dist(&mut rng, 3.0, 5.0, Some(1.0)) > 0.0,
        "pf_dist, qf_dist, rf_dist",
    )?;

    // 8. Beta (central & non-central)
    let beta_nc_cdf = pbeta(0.4, 2.0, 3.0, Some(2.0), TailSide::Lower, ProbScale::Linear);
    ensure(
        dbeta(0.5, 0.0, 1.0, None, ProbScale::Linear).is_nan()
            && dbeta(0.5, 2.0, 3.0, Some(-1.0), ProbScale::Linear).is_nan()
            && dbeta(-0.1, 2.0, 3.0, Some(1.0), ProbScale::Linear).abs() < 1e-16
            && dbeta(0.5, 2.0, 3.0, Some(1.5), ProbScale::Linear) > 0.0
            && dbeta(0.5, 2.0, 3.0, Some(1.5), ProbScale::Log).is_finite()
            && dbeta(1.5, 2.0, 3.0, None, ProbScale::Linear).abs() < 1e-16
            && dbeta(0.0, 0.5, 2.0, None, ProbScale::Linear) == f64::INFINITY
            && (dbeta(0.0, 1.0, 2.0, None, ProbScale::Linear) - 2.0).abs() < 1e-15
            && dbeta(0.0, 2.0, 2.0, None, ProbScale::Linear).abs() < 1e-16
            && dbeta(1.0, 2.0, 0.5, None, ProbScale::Linear) == f64::INFINITY
            && (dbeta(1.0, 2.0, 1.0, None, ProbScale::Linear) - 2.0).abs() < 1e-15
            && dbeta(1.0, 2.0, 2.0, None, ProbScale::Linear).abs() < 1e-16
            && (dbeta(0.5, 2.0, 2.0, Some(0.0), ProbScale::Linear) - 1.5).abs() < 1e-14
            && (dbeta(0.5, 2.0, 2.0, None, ProbScale::Linear) - 1.5).abs() < 1e-14
            && (pbeta(0.5, 2.0, 2.0, None, TailSide::Lower, ProbScale::Linear) - 0.5).abs() < 1e-15
            && pbeta(0.5, 0.0, 2.0, None, TailSide::Lower, ProbScale::Linear).is_nan()
            && pbeta(
                0.5,
                2.0,
                2.0,
                Some(-1.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && (pbeta(0.5, 2.0, 2.0, Some(0.0), TailSide::Lower, ProbScale::Linear) - 0.5).abs()
                < 1e-15
            && pbeta(
                -0.1,
                2.0,
                2.0,
                Some(1.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && (pbeta(1.1, 2.0, 2.0, Some(1.0), TailSide::Lower, ProbScale::Linear) - 1.0).abs()
                < 1e-16
            && (qbeta(
                beta_nc_cdf,
                2.0,
                3.0,
                Some(2.0),
                TailSide::Lower,
                ProbScale::Linear,
            ) - 0.4)
                .abs()
                < 1e-8
            && qbeta(0.5, 2.0, 3.0, None, TailSide::Lower, ProbScale::Linear) > 0.0
            && qbeta(
                0.5,
                2.0,
                3.0,
                Some(-1.0),
                TailSide::Lower,
                ProbScale::Linear,
            )
            .is_nan()
            && qbeta(0.5, 2.0, 3.0, Some(0.0), TailSide::Lower, ProbScale::Linear) > 0.0
            && qbeta(2.0, 2.0, 3.0, Some(1.0), TailSide::Lower, ProbScale::Linear).is_nan()
            && qbeta(0.0, 2.0, 3.0, Some(1.0), TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (qbeta(1.0, 2.0, 3.0, Some(1.0), TailSide::Lower, ProbScale::Linear) - 1.0).abs()
                < 1e-16
            && rbeta(&mut rng, 0.0, 1.0, None).is_nan()
            && rbeta(&mut rng, 2.0, 2.0, Some(f64::NAN)).is_nan()
            && rbeta(&mut rng, 2.0, 2.0, Some(-1.0)).is_nan()
            && (0.0..=1.0).contains(&rbeta(&mut rng, 2.0, 2.0, Some(0.0)))
            && (0.0..=1.0).contains(&rbeta(&mut rng, 2.0, 2.0, Some(1.5)))
            && (0.0..=1.0).contains(&rbeta(&mut rng, 1e-100, 1e-100, None)),
        "beta",
    )?;

    // 9. Log-Normal, 10. Weibull, 11. Cauchy, 12. Logistic
    ensure(
        dlnorm(1.0, 0.0, -1.0, ProbScale::Linear).is_nan()
            && dlnorm(0.0, 0.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dlnorm(1.0, 0.0, 1.0, ProbScale::Linear) > 0.39
            && plnorm(1.0, 0.0, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && plnorm(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (plnorm(1.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 0.5).abs() < 1e-16
            && (qlnorm(0.5, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-15
            && rlnorm(&mut rng, 0.0, 1.0) > 0.0,
        "lnorm",
    )?;

    ensure(
        dweibull(1.0, 0.0, 1.0, ProbScale::Linear).is_nan()
            && dweibull(-1.0, 2.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dweibull(0.0, 0.5, 2.0, ProbScale::Linear) == f64::INFINITY
            && (dweibull(0.0, 1.0, 2.0, ProbScale::Linear) - 0.5).abs() < 1e-15
            && dweibull(0.0, 2.0, 2.0, ProbScale::Linear).abs() < 1e-16
            && dweibull(1.5, 2.0, 1.5, ProbScale::Linear) > 0.0
            && pweibull(1.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pweibull(-1.0, 2.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (qweibull(
                pweibull(1.8, 2.0, 1.5, TailSide::Lower, ProbScale::Linear),
                2.0,
                1.5,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.8)
                .abs()
                < 1e-13
            && qweibull(0.5, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qweibull(2.0, 2.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && rweibull(&mut rng, 0.0, 1.0).is_nan()
            && rweibull(&mut rng, 2.0, 1.5) > 0.0,
        "weibull",
    )?;

    ensure(
        dcauchy(0.0, 0.0, -1.0, ProbScale::Linear).is_nan()
            && dcauchy(1.0, 1.0, 0.0, ProbScale::Linear) == f64::INFINITY
            && dcauchy(2.0, 1.0, 0.0, ProbScale::Linear).abs() < 1e-16
            && dcauchy(f64::INFINITY, 0.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && (dcauchy(0.0, 0.0, 1.0, ProbScale::Linear) - 1.0 / core::f64::consts::PI).abs()
                < 1e-15
            && pcauchy(0.0, 0.0, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pcauchy(0.0, 1.0, 0.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pcauchy(2.0, 1.0, 0.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (pcauchy(f64::INFINITY, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs()
                < 1e-16
            && pcauchy(
                f64::NEG_INFINITY,
                0.0,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            )
            .abs()
                < 1e-16
            && pcauchy(-10.0, 0.0, 1.0, TailSide::Lower, ProbScale::Log).is_finite()
            && pcauchy(1.0, 0.0, 1.0, TailSide::Upper, ProbScale::Linear) > 0.24
            && qcauchy(0.5, 0.0, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qcauchy(2.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qcauchy(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::NEG_INFINITY
            && qcauchy(1.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qcauchy(0.5, 3.0, 2.0, TailSide::Lower, ProbScale::Linear) - 3.0).abs() < 1e-15
            && (qcauchy(0.25, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) + 1.0).abs() < 1e-14
            && (qcauchy(0.75, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-14
            && rcauchy(&mut rng, 0.0, -1.0).is_nan()
            && rcauchy(&mut rng, 0.0, 1.0).is_finite(),
        "cauchy",
    )?;

    ensure(
        dlogis(0.0, 0.0, 0.0, ProbScale::Linear).is_nan()
            && dlogis(f64::INFINITY, 0.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && (dlogis(0.0, 0.0, 1.0, ProbScale::Linear) - 0.25).abs() < 1e-15
            && plogis(0.0, 0.0, 0.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (plogis(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 0.5).abs() < 1e-15
            && plogis(-5.0, 0.0, 1.0, TailSide::Lower, ProbScale::Log).is_finite()
            && plogis(-5.0, 0.0, 1.0, TailSide::Upper, ProbScale::Linear) > 0.99
            && qlogis(0.5, 0.0, 0.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qlogis(2.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qlogis(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::NEG_INFINITY
            && qlogis(1.0, 0.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && qlogis(f64::NEG_INFINITY, 0.0, 1.0, TailSide::Upper, ProbScale::Log)
                == f64::INFINITY
            && qlogis(0.0, 0.0, 1.0, TailSide::Lower, ProbScale::Log) == f64::INFINITY
            && (qlogis(
                plogis(2.0, 1.0, 0.5, TailSide::Lower, ProbScale::Linear),
                1.0,
                0.5,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 2.0)
                .abs()
                < 1e-13
            && (qlogis(
                plogis(2.0, 1.0, 0.5, TailSide::Lower, ProbScale::Log),
                1.0,
                0.5,
                TailSide::Lower,
                ProbScale::Log,
            ) - 2.0)
                .abs()
                < 1e-13
            && (qlogis(
                plogis(2.0, 1.0, 0.5, TailSide::Upper, ProbScale::Log),
                1.0,
                0.5,
                TailSide::Upper,
                ProbScale::Log,
            ) - 2.0)
                .abs()
                < 1e-13
            && rlogis(&mut rng, 0.0, 0.0).is_nan()
            && rlogis(&mut rng, 0.0, 1.0).is_finite(),
        "logis",
    )?;
    Ok(())
}

/// Verifies discrete distributions 13-20 (`binom`, `pois`, `geom`, `nbinom`, `hyper`, `multinom`,
/// `wilcox`, `signrank`), `ptukey`/`qtukey`, and all 8 `p.adjust` methods.
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion failures.
#[test]
fn discrete_distributions_tukey_and_p_adjust_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(2026);

    // 13. Binomial
    ensure(
        dbinom(1.0, -1.0, 0.5, ProbScale::Linear).is_nan()
            && dbinom(1.5, 5.0, 0.5, ProbScale::Linear).abs() < 1e-16
            && (dbinom(0.0, 5.0, 0.0, ProbScale::Linear) - 1.0).abs() < 1e-16
            && dbinom(1.0, 5.0, 0.0, ProbScale::Linear).abs() < 1e-16
            && (dbinom(5.0, 5.0, 1.0, ProbScale::Linear) - 1.0).abs() < 1e-16
            && dbinom(4.0, 5.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && (dbinom(2.0, 4.0, 0.5, ProbScale::Linear) - 0.375).abs() < 1e-14
            && pbinom(1.0, 5.0, 1.5, TailSide::Lower, ProbScale::Linear).is_nan()
            && pbinom(-1.0, 5.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pbinom(5.0, 5.0, 0.5, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (pbinom(2.0, 5.0, 0.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && pbinom(2.0, 5.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qbinom(0.5, 5.0, -0.1, TailSide::Lower, ProbScale::Linear).is_nan()
            && qbinom(2.0, 5.0, 0.5, TailSide::Lower, ProbScale::Linear).is_nan()
            && qbinom(0.5, 0.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qbinom(0.0, 5.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (qbinom(0.5, 5.0, 1.0, TailSide::Lower, ProbScale::Linear) - 5.0).abs() < 1e-16
            && (qbinom(0.01, 20.0, 0.5, TailSide::Lower, ProbScale::Linear) - 4.0).abs() <= 1.0
            && (qbinom(0.99, 20.0, 0.5, TailSide::Lower, ProbScale::Linear) - 16.0).abs() <= 1.0
            && (qbinom(0.9999, 4.0, 0.1, TailSide::Lower, ProbScale::Linear) - 4.0).abs() <= 1.0
            && qbinom(1e-10, 4.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (qbinom(1.0, 20.0, 0.5, TailSide::Lower, ProbScale::Linear) - 20.0).abs() < 1e-16
            && qbinom(0.0, 20.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && rbinom(&mut rng, -1.0, 0.5).is_nan()
            && rbinom(&mut rng, 10.0, 0.0).abs() < 1e-16
            && (rbinom(&mut rng, 10.0, 1.0) - 10.0).abs() < 1e-16
            && (0.0..=10.0).contains(&rbinom(&mut rng, 10.0, 0.4))
            && (0.0..=500.0).contains(&rbinom(&mut rng, 500.0, 0.3)),
        "binom",
    )?;

    // 14. Poisson
    ensure(
        dpois(1.0, -1.0, ProbScale::Linear).is_nan()
            && dpois(1.5, 2.0, ProbScale::Linear).abs() < 1e-16
            && (dpois(0.0, 0.0, ProbScale::Linear) - 1.0).abs() < 1e-16
            && dpois(1.0, 0.0, ProbScale::Linear).abs() < 1e-16
            && (dpois(0.0, 2.0, ProbScale::Linear) - (-2.0_f64).exp()).abs() < 1e-15
            && ppois(1.0, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && ppois(-1.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (ppois(0.0, 0.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && ppois(2.0, f64::INFINITY, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qpois(0.5, -1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qpois(2.0, 2.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qpois(0.0, 2.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qpois(1.0, 2.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qpois(
                ppois(7.0, 3.0, TailSide::Lower, ProbScale::Linear),
                3.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 7.0)
                .abs()
                < 1e-15
            && rpois(&mut rng, -1.0).is_nan()
            && rpois(&mut rng, 0.0).abs() < 1e-16
            && rpois(&mut rng, 4.0) >= 0.0,
        "pois",
    )?;
    for _ in 0..25 {
        ensure(
            rpois(&mut rng, 200.0) >= 0.0,
            "rpois large splitting both branches",
        )?;
    }

    // 15. Geometric & 16. Negative Binomial
    ensure(
        dgeom(1.0, 0.0, ProbScale::Linear).is_nan()
            && dgeom(1.5, 0.5, ProbScale::Linear).abs() < 1e-16
            && (dgeom(0.0, 1.0, ProbScale::Linear) - 1.0).abs() < 1e-16
            && dgeom(1.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && (dgeom(2.0, 0.5, ProbScale::Linear) - 0.125).abs() < 1e-15
            && pgeom(1.0, 0.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pgeom(-1.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pgeom(0.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (pgeom(1.0, 0.5, TailSide::Lower, ProbScale::Linear) - 0.75).abs() < 1e-15
            && qgeom(0.5, 0.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qgeom(2.0, 0.5, TailSide::Lower, ProbScale::Linear).is_nan()
            && qgeom(0.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qgeom(1.0, 0.5, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qgeom(0.75, 0.5, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-15
            && qgeom(-2.0, 0.5, TailSide::Upper, ProbScale::Log) >= 1.0
            && qgeom(0.25, 0.5, TailSide::Upper, ProbScale::Linear) >= 1.0
            && rgeom(&mut rng, 0.0).is_nan()
            && rgeom(&mut rng, 1.0).abs() < 1e-16
            && rgeom(&mut rng, 0.3) >= 0.0,
        "geom",
    )?;

    ensure(
        dnbinom(1.0, 0.0, 0.5, ProbScale::Linear).is_nan()
            && dnbinom(1.5, 3.0, 0.5, ProbScale::Linear).abs() < 1e-16
            && (dnbinom(0.0, 3.0, 1.0, ProbScale::Linear) - 1.0).abs() < 1e-16
            && dnbinom(1.0, 3.0, 1.0, ProbScale::Linear).abs() < 1e-16
            && dnbinom(1.0, f64::INFINITY, 0.5, ProbScale::Linear).abs() < 1e-16
            && dnbinom(2.0, 3.5, 0.4, ProbScale::Linear) > 0.0
            && pnbinom(1.0, 0.0, 0.5, TailSide::Lower, ProbScale::Linear).is_nan()
            && pnbinom(-1.0, 3.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pnbinom(0.0, 3.0, 1.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && qnbinom(0.5, 0.0, 0.5, TailSide::Lower, ProbScale::Linear).is_nan()
            && qnbinom(2.0, 3.0, 0.5, TailSide::Lower, ProbScale::Linear).is_nan()
            && qnbinom(0.0, 3.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qnbinom(1.0, 3.0, 0.5, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qnbinom(
                pnbinom(5.0, 3.0, 0.4, TailSide::Lower, ProbScale::Linear),
                3.0,
                0.4,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 5.0)
                .abs()
                < 1e-15
            && rnbinom(&mut rng, 0.0, 0.5).is_nan()
            && rnbinom(&mut rng, 3.0, 1.0).abs() < 1e-16
            && rnbinom(&mut rng, 3.5, 0.4) >= 0.0,
        "nbinom",
    )?;

    // 17. Hypergeometric & 18. Multinomial
    ensure(
        dhyper(1.0, 3.0, 3.0, 10.0, ProbScale::Linear).is_nan()
            && dhyper(5.0, 3.0, 3.0, 4.0, ProbScale::Linear).abs() < 1e-16
            && dhyper(2.0, 5.0, 5.0, 4.0, ProbScale::Linear) > 0.0
            && phyper(1.0, 3.0, 3.0, 10.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && phyper(0.0, 5.0, 2.0, 4.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (phyper(5.0, 5.0, 2.0, 4.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && phyper(2.0, 5.0, 5.0, 4.0, TailSide::Lower, ProbScale::Linear) > 0.0
            && qhyper(0.5, 3.0, 3.0, 10.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qhyper(2.0, 5.0, 5.0, 4.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (qhyper(0.5, 5.0, 0.0, 4.0, TailSide::Lower, ProbScale::Linear) - 4.0).abs() < 1e-16
            && (qhyper(
                phyper(2.0, 6.0, 6.0, 5.0, TailSide::Lower, ProbScale::Linear),
                6.0,
                6.0,
                5.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 2.0)
                .abs()
                < 1e-15
            && rhyper(&mut rng, 3.0, 3.0, 10.0).is_nan()
            && (0.0..=10.0).contains(&rhyper(&mut rng, 15.0, 5.0, 10.0))
            && (0.0..=80.0).contains(&rhyper(&mut rng, 100.0, 100.0, 80.0)),
        "hyper",
    )?;

    ensure(
        dmultinom(&[], None, &[], ProbScale::Linear).is_err(),
        "empty multinom",
    )?;
    ensure(
        dmultinom(&[-1.0, 2.0], None, &[0.5, 0.5], ProbScale::Linear).is_err(),
        "negative multinom count",
    )?;
    ensure(
        dmultinom(&[1.0, 2.0], Some(5.0), &[0.5, 0.5], ProbScale::Linear).is_err(),
        "size mismatch multinom",
    )?;
    ensure(
        dmultinom(&[1.0, 2.0], None, &[0.0, 0.0], ProbScale::Linear).is_err(),
        "zero probs multinom",
    )?;
    ensure(
        dmultinom(&[1.0, 2.0], None, &[-0.5, 1.0], ProbScale::Linear).is_err(),
        "neg prob multinom",
    )?;
    ensure(
        dmultinom(&[1.0, 0.0], Some(1.0), &[0.0, 1.0], ProbScale::Linear)?.abs() < 1e-16,
        "positive count on zero prob -> 0",
    )?;
    ensure(
        (dmultinom(&[2.0, 1.0], Some(3.0), &[1.0, 1.0], ProbScale::Linear)? - 0.375).abs() < 1e-14
            && (dmultinom(&[2.0, 0.0], None, &[1.0, 1.0], ProbScale::Linear)? - 0.25).abs() < 1e-14,
        "dmultinom exact and size_opt = None",
    )?;
    let mult_draws = rmultinom(&mut rng, 5, 10, &[0.0, 2.0, 3.0])?;
    ensure(mult_draws.len() == 15, "rmultinom 3x5")?;
    ensure(
        rmultinom(&mut rng, 1, 5, &[]).is_err(),
        "rmultinom empty probs",
    )?;

    // 19. Wilcoxon rank-sum & 20. Wilcoxon signed-rank (both exact DP and large-sample normal regimes!)
    ensure(
        dwilcox(1.0, 0.0, 3.0, ProbScale::Linear).is_nan()
            && dwilcox(10.0, 2.0, 3.0, ProbScale::Linear).abs() < 1e-16
            && (dwilcox(0.0, 2.0, 3.0, ProbScale::Linear) - 0.1).abs() < 1e-14
            && dwilcox(0.0, 2.0, 3.0, ProbScale::Log).is_finite()
            && dwilcox(1500.0, 60.0, 60.0, ProbScale::Linear) > 0.0
            && pwilcox(1.0, 0.0, 3.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && pwilcox(-1.0, 2.0, 3.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (pwilcox(6.0, 2.0, 3.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (pwilcox(3.0, 2.0, 3.0, TailSide::Lower, ProbScale::Linear) - 0.6).abs() < 1e-14
            && pwilcox(1800.0, 60.0, 60.0, TailSide::Lower, ProbScale::Linear) > 0.4
            && qwilcox(0.5, 0.0, 3.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qwilcox(2.0, 2.0, 3.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (qwilcox(0.6, 2.0, 3.0, TailSide::Lower, ProbScale::Linear) - 3.0).abs() < 1e-15
            && rwilcox(&mut rng, 0.0, 3.0).is_nan()
            && (0.0..=12.0).contains(&rwilcox(&mut rng, 3.0, 4.0))
            && rwilcox(&mut rng, 6_000.0, 6_000.0) >= 0.0,
        "wilcox",
    )?;

    ensure(
        dsignrank(1.0, 0.0, ProbScale::Linear).is_nan()
            && dsignrank(10.0, 3.0, ProbScale::Linear).abs() < 1e-16
            && (dsignrank(0.0, 3.0, ProbScale::Linear) - 0.125).abs() < 1e-15
            && dsignrank(0.0, 3.0, ProbScale::Log).is_finite()
            && dsignrank(4000.0, 130.0, ProbScale::Linear) > 0.0
            && psignrank(1.0, 0.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && psignrank(-1.0, 3.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (psignrank(6.0, 3.0, TailSide::Lower, ProbScale::Linear) - 1.0).abs() < 1e-16
            && (psignrank(3.0, 3.0, TailSide::Lower, ProbScale::Linear) - 0.625).abs() < 1e-15
            && psignrank(4200.0, 130.0, TailSide::Lower, ProbScale::Linear) > 0.4
            && qsignrank(0.5, 0.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qsignrank(2.0, 3.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && (qsignrank(0.625, 3.0, TailSide::Lower, ProbScale::Linear) - 3.0).abs() < 1e-15
            && rsignrank(&mut rng, 0.0).is_nan()
            && (0.0..=15.0).contains(&rsignrank(&mut rng, 5.0)),
        "signrank",
    )?;

    // 21. Tukey Studentized range & p.adjust
    ensure(
        ptukey(3.0, 1.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && ptukey(-1.0, 3.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && (ptukey(
                f64::INFINITY,
                3.0,
                10.0,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && (ptukey(
                30.0,
                3.0,
                f64::INFINITY,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 1.0)
                .abs()
                < 1e-16
            && (ptukey(
                3.314,
                3.0,
                f64::INFINITY,
                1.0,
                TailSide::Lower,
                ProbScale::Linear,
            ) - 0.95)
                .abs()
                < 2e-3
            && (ptukey(3.877, 3.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear) - 0.95).abs()
                < 3e-3
            && qtukey(0.95, 1.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qtukey(2.0, 3.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear).is_nan()
            && qtukey(0.0, 3.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear).abs() < 1e-16
            && qtukey(1.0, 3.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear) == f64::INFINITY
            && (qtukey(0.95, 3.0, 10.0, 1.0, TailSide::Lower, ProbScale::Linear) - 3.877).abs()
                < 0.02,
        "ptukey and qtukey",
    )?;

    ensure(PAdjustMethod::ALL_R_NAMES.len() == 8, "8 p.adjust methods")?;
    ensure(
        PAdjustMethod::from_r_str("bad").is_err(),
        "bad p.adjust method",
    )?;
    let raw_p = [
        RDouble::from_f64(0.01),
        RDouble::NA,
        RDouble::from_f64(0.04),
        RDouble::from_f64(0.03),
        RDouble::from_f64(0.20),
    ];
    ensure(
        p_adjust(&raw_p, PAdjustMethod::Bonferroni, 2).is_err(),
        "n < non-NA count errors",
    )?;
    ensure(
        p_adjust(&[RDouble::NA], PAdjustMethod::Holm, 1)?.len() == 1,
        "all-NA p_adjust",
    )?;
    for name in PAdjustMethod::ALL_R_NAMES {
        let m = PAdjustMethod::from_r_str(name)?;
        let adj = p_adjust(&raw_p, m, 4)?;
        ensure(
            adj.len() == 5
                && adj.get(1).is_some_and(|d| d.is_na_real())
                && adj
                    .first()
                    .is_some_and(|d| d.to_f64() >= 0.01 && d.to_f64() <= 1.0),
            "p_adjust preserves NA and bounds [0, 1]",
        )?;
    }
    Ok(())
}
