// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `F`, `beta`, `logis`, discrete/nonparametric `d/p/q/r`, Tukey, and `p.adjust` tests.

use rook_core::{ProbScale, RDouble, TailSide};
use rook_error::{RookResult, ensure};
use rook_rt_stats::{
    PAdjustMethod, SessionRng, dbeta, dbinom, df_dist, dgeom, dhyper, dlogis, dmultinom, dnbinom,
    dpois, dsignrank, dwilcox, p_adjust, pbeta, pbinom, pf_dist, pgeom, phyper, plogis, pnbinom,
    ppois, psignrank, ptukey, pwilcox, qbeta, qbinom, qf_dist, qgeom, qhyper, qlogis, qnbinom,
    qpois, qsignrank, qtukey, qwilcox, rbeta, rbinom, rf_dist, rgeom, rhyper, rlogis, rmultinom,
    rnbinom, rpois, rsignrank, rwilcox,
};

/// Verifies central and non-central Snedecor `df_dist` and `pf_dist`.
#[test]
fn df_and_pf_central_and_noncentral_cover_all_branches() -> RookResult<()> {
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
            && pf_dist(1.5, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear) > 0.0,
        "pf_dist",
    )?;
    Ok(())
}

/// Verifies central and non-central `qf_dist`.
#[test]
fn qf_central_and_noncentral_cover_all_branches() -> RookResult<()> {
    let pf_nc = pf_dist(2.0, 3.0, 8.0, Some(2.5), TailSide::Lower, ProbScale::Linear);
    ensure(
        (qf_dist(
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
            && qf_dist(0.5, 3.0, 5.0, None, TailSide::Lower, ProbScale::Linear) > 0.0,
        "qf_dist",
    )?;
    Ok(())
}

/// Verifies `rf_dist` and central/non-central `beta` (`dbeta`/`pbeta`/`qbeta`/`rbeta`) on seed 88.
#[test]
fn rf_and_beta_family_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(88);
    ensure(
        rf_dist(&mut rng, 0.0, 5.0, None).is_nan()
            && rf_dist(&mut rng, 3.0, f64::INFINITY, None) > 0.0
            && rf_dist(&mut rng, 3.0, 5.0, Some(1.0)) > 0.0,
        "rf_dist",
    )?;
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
    Ok(())
}

/// Verifies logistic `dlogis`, `plogis`, `qlogis`, and `rlogis` branches.
#[test]
fn logistic_distribution_covers_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(88);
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

/// Verifies binomial and Poisson `d/p/q` branches.
#[test]
fn binom_and_pois_dpq_cover_all_branches() -> RookResult<()> {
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
            && qbinom(0.0, 20.0, 0.5, TailSide::Lower, ProbScale::Linear).abs() < 1e-16,
        "binom dpq",
    )?;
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
                < 1e-15,
        "pois dpq",
    )?;
    Ok(())
}

/// Verifies geometric and negative-binomial `d/p/q` branches.
#[test]
fn geom_and_nbinom_dpq_cover_all_branches() -> RookResult<()> {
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
            && qgeom(0.25, 0.5, TailSide::Upper, ProbScale::Linear) >= 1.0,
        "geom dpq",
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
                < 1e-15,
        "nbinom dpq",
    )?;
    Ok(())
}

/// Verifies hypergeometric `d/p/q`, `dmultinom`, and exact/normal `wilcox` and `signrank` `d/p/q`.
#[test]
fn hyper_multinom_wilcox_and_signrank_dpq_cover_all_branches() -> RookResult<()> {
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
                < 1e-15,
        "hyper dpq",
    )?;
    ensure(
        dmultinom(&[], None, &[], ProbScale::Linear).is_err()
            && dmultinom(&[-1.0, 2.0], None, &[0.5, 0.5], ProbScale::Linear).is_err()
            && dmultinom(&[1.0, 2.0], Some(5.0), &[0.5, 0.5], ProbScale::Linear).is_err()
            && dmultinom(&[1.0, 2.0], None, &[0.0, 0.0], ProbScale::Linear).is_err()
            && dmultinom(&[1.0, 2.0], None, &[-0.5, 1.0], ProbScale::Linear).is_err()
            && dmultinom(&[1.0, 0.0], Some(1.0), &[0.0, 1.0], ProbScale::Linear)?.abs() < 1e-16
            && (dmultinom(&[2.0, 1.0], Some(3.0), &[1.0, 1.0], ProbScale::Linear)? - 0.375).abs()
                < 1e-14
            && (dmultinom(&[2.0, 0.0], None, &[1.0, 1.0], ProbScale::Linear)? - 0.25).abs() < 1e-14,
        "dmultinom",
    )?;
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
            && (qwilcox(0.6, 2.0, 3.0, TailSide::Lower, ProbScale::Linear) - 3.0).abs() < 1e-15,
        "wilcox dpq",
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
            && (qsignrank(0.625, 3.0, TailSide::Lower, ProbScale::Linear) - 3.0).abs() < 1e-15,
        "signrank dpq",
    )?;
    Ok(())
}

/// Verifies all 8 discrete/nonparametric random variate generators in exact seed-2026 draw order.
#[test]
fn discrete_random_variate_generators_cover_all_branches() -> RookResult<()> {
    let mut rng = SessionRng::new_with_seed(2026);
    ensure(
        rbinom(&mut rng, -1.0, 0.5).is_nan()
            && rbinom(&mut rng, 10.0, 0.0).abs() < 1e-16
            && (rbinom(&mut rng, 10.0, 1.0) - 10.0).abs() < 1e-16
            && (0.0..=10.0).contains(&rbinom(&mut rng, 10.0, 0.4))
            && (0.0..=500.0).contains(&rbinom(&mut rng, 500.0, 0.3))
            && rpois(&mut rng, -1.0).is_nan()
            && rpois(&mut rng, 0.0).abs() < 1e-16
            && rpois(&mut rng, 4.0) >= 0.0,
        "rbinom and rpois small",
    )?;
    for _ in 0..25 {
        ensure(
            rpois(&mut rng, 200.0) >= 0.0,
            "rpois large splitting both branches",
        )?;
    }
    ensure(
        rgeom(&mut rng, 0.0).is_nan()
            && rgeom(&mut rng, 1.0).abs() < 1e-16
            && rgeom(&mut rng, 0.3) >= 0.0
            && rnbinom(&mut rng, 0.0, 0.5).is_nan()
            && rnbinom(&mut rng, 3.0, 1.0).abs() < 1e-16
            && rnbinom(&mut rng, 3.5, 0.4) >= 0.0
            && rhyper(&mut rng, 3.0, 3.0, 10.0).is_nan()
            && (0.0..=10.0).contains(&rhyper(&mut rng, 15.0, 5.0, 10.0))
            && (0.0..=80.0).contains(&rhyper(&mut rng, 100.0, 100.0, 80.0)),
        "rgeom, rnbinom, and rhyper",
    )?;
    let mult_draws = rmultinom(&mut rng, 5, 10, &[0.0, 2.0, 3.0])?;
    ensure(
        mult_draws.len() == 15
            && rmultinom(&mut rng, 1, 5, &[]).is_err()
            && rwilcox(&mut rng, 0.0, 3.0).is_nan()
            && (0.0..=12.0).contains(&rwilcox(&mut rng, 3.0, 4.0))
            && rwilcox(&mut rng, 6_000.0, 6_000.0) >= 0.0
            && rsignrank(&mut rng, 0.0).is_nan()
            && (0.0..=15.0).contains(&rsignrank(&mut rng, 5.0)),
        "rmultinom, rwilcox, and rsignrank",
    )?;
    Ok(())
}

/// Verifies Studentized range `ptukey`/`qtukey` and all 8 `p_adjust` correction methods.
#[test]
fn tukey_and_p_adjust_cover_all_branches() -> RookResult<()> {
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
    ensure(
        PAdjustMethod::ALL_R_NAMES.len() == 8 && PAdjustMethod::from_r_str("bad").is_err(),
        "8 p.adjust methods",
    )?;
    let raw_p = [
        RDouble::from_f64(0.01),
        RDouble::NA,
        RDouble::from_f64(0.04),
        RDouble::from_f64(0.03),
        RDouble::from_f64(0.20),
    ];
    ensure(
        p_adjust(&raw_p, PAdjustMethod::Bonferroni, 2).is_err()
            && p_adjust(&[RDouble::NA], PAdjustMethod::Holm, 1)?.len() == 1,
        "p_adjust length and all-NA checks",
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
