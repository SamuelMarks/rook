// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Continuous distribution tests (`norm`, `unif`, `exp`, `gamma`, `chisq`, `t`, `lnorm`, `weibull`, `cauchy`).

use rook_core::{ProbScale, TailSide};
use rook_error::{RookResult, ensure};
use rook_rt_stats::{
    SessionRng, dcauchy, dchisq, dexp, dgamma, dlnorm, dnorm, dt_dist, dunif, dweibull, pcauchy,
    pchisq, pexp, pgamma, plnorm, pnorm, pt_dist, punif, pweibull, qcauchy, qchisq, qexp, qgamma,
    qlnorm, qnorm, qt_dist, qunif, qweibull, rcauchy, rchisq, rexp, rgamma, rlnorm, rnorm, rt_dist,
    runif, rweibull,
};

/// Verifies `dnorm` and `pnorm` finite, infinite, degenerate, and deep log-tail branches.
#[test]
fn dnorm_and_pnorm_cover_all_branches() -> RookResult<()> {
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
    Ok(())
}

/// Verifies `qnorm`, `dunif`/`punif`/`qunif`, and `dexp`/`pexp`/`qexp` across all boundary branches.
#[test]
fn qnorm_unif_and_exp_dpq_cover_all_branches() -> RookResult<()> {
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
            && (qunif(0.25, 1.0, 5.0, TailSide::Lower, ProbScale::Linear) - 2.0).abs() < 1e-15,
        "unif dpq",
    )?;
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
                < 1e-14,
        "exp dpq",
    )?;
    Ok(())
}

/// Verifies `dgamma`/`pgamma`/`qgamma` and central/non-central `dchisq`/`pchisq`/`qchisq`.
#[test]
fn gamma_and_chisq_dpq_cover_all_branches() -> RookResult<()> {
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
                < 1e-11,
        "gamma dpq",
    )?;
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
            && qchisq(1.0, 4.0, Some(1.0), TailSide::Lower, ProbScale::Linear) == f64::INFINITY,
        "pchisq and qchisq",
    )?;
    Ok(())
}

/// Verifies central and non-central Student's `dt_dist` and non-central `pt_dist`.
#[test]
fn dt_and_noncentral_pt_cover_all_branches() -> RookResult<()> {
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
            && pt_dist(1.5, 6.0, Some(1.2), TailSide::Lower, ProbScale::Linear) > pt_nc,
        "pt_dist noncentral",
    )?;
    Ok(())
}

/// Verifies central `pt_dist` and central/non-central `qt_dist`.
#[test]
fn central_pt_and_qt_cover_all_branches() -> RookResult<()> {
    let pt_nc = pt_dist(-0.5, 6.0, Some(1.2), TailSide::Lower, ProbScale::Linear);
    ensure(
        (pt_dist(0.0, f64::INFINITY, None, TailSide::Lower, ProbScale::Linear) - 0.5).abs() < 1e-15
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
        "pt_dist central",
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
            && qt_dist(0.9, 5.0, None, TailSide::Lower, ProbScale::Linear) > 0.0,
        "qt_dist",
    )?;
    Ok(())
}

/// Verifies `rnorm`, `runif`, `rexp`, `rgamma`, `rchisq`, and `rt_dist` in exact seed-77 draw order.
#[test]
fn continuous_core_random_generators_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(77);
    ensure(
        rnorm(&mut rng, 0.0, -1.0).is_nan()
            && (rnorm(&mut rng, 5.0, 0.0) - 5.0).abs() < 1e-16
            && rnorm(&mut rng, 2.0, 1.5).is_finite(),
        "rnorm",
    )?;
    ensure(
        runif(&mut rng, 2.0, 1.0).is_nan()
            && (runif(&mut rng, 3.0, 3.0) - 3.0).abs() < 1e-16
            && (1.0..3.0).contains(&runif(&mut rng, 1.0, 3.0))
            && rexp(&mut rng, 0.0).is_nan()
            && rexp(&mut rng, 2.0) > 0.0,
        "runif and rexp",
    )?;
    ensure(
        rgamma(&mut rng, -1.0, 1.0).is_nan()
            && rgamma(&mut rng, 0.0, 1.0).abs() < 1e-16
            && rgamma(&mut rng, 0.4, 2.0) > 0.0,
        "rgamma < 1",
    )?;
    for _ in 0..500 {
        ensure(
            rgamma(&mut rng, 1.0, 1.5) > 0.0,
            "rgamma >= 1 squeeze & rejection retry",
        )?;
    }
    ensure(
        rchisq(&mut rng, 4.0, None) > 0.0
            && rchisq(&mut rng, -1.0, Some(1.0)).is_nan()
            && rchisq(&mut rng, 4.0, Some(0.0)) > 0.0
            && rchisq(&mut rng, 4.0, Some(3.0)) > 0.0
            && rt_dist(&mut rng, 0.0, None).is_nan()
            && rt_dist(&mut rng, 5.0, Some(f64::NAN)).is_nan()
            && rt_dist(&mut rng, f64::INFINITY, Some(1.0)).is_finite()
            && rt_dist(&mut rng, 5.0, None).is_finite(),
        "rchisq and rt_dist",
    )?;
    Ok(())
}

/// Verifies `lnorm`, `weibull`, and `cauchy` `d/p/q/r` branches.
#[test]
fn lnorm_weibull_and_cauchy_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(88);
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
    Ok(())
}
