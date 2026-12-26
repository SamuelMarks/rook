// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R statistical runtime (`rook-rt-stats`): `PRNG`s, special math, distributions, and numerics.
//!
//! Provides:
//! - [`rng`]: Deterministic `PRNG` engines (`MT19937`, `L'Ecuyer-CMRG`, `Xoshiro256++`, `SplitMix64`) and `sample`.
//! - [`special_math`]: High-accuracy clean-room `gamma`, `beta`, `erf`, `bessel*`, `pgamma_reg`, and `pbeta_reg`.
//! - [`distributions`]: All 20 standard `d/p/q/r` probability distribution families, `ptukey`/`qtukey`, and `p.adjust`.
//! - [`numerics`]: Descriptive statistics, `FFT`, signal filtering, quadrature, root-finding, splines, and `optim`.

/// All 20 standard `d/p/q/r` probability distribution families, `ptukey`/`qtukey`, and `p.adjust`.
///
pub mod distributions;
/// Descriptive statistics, `FFT`, signal filtering, quadrature, root-finding, splines, and `optim`.
///
pub mod numerics;
/// Deterministic `PRNG` engines and discrete sampling (`sample`, `AliasTable`).
///
pub mod rng;
/// High-accuracy clean-room special mathematical functions (`gamma`, `beta`, `erf`, `bessel*`, `pgamma`, `pbeta`).
///
pub mod special_math;

pub use distributions::{
    PAdjustMethod, dbeta, dbinom, dcauchy, dchisq, dexp, df_dist, dgamma, dgeom, dhyper, dlnorm,
    dlogis, dmultinom, dnbinom, dnorm, dpois, dsignrank, dt_dist, dunif, dweibull, dwilcox,
    p_adjust, pbeta, pbinom, pcauchy, pchisq, pexp, pf_dist, pgamma, pgeom, phyper, plnorm, plogis,
    pnbinom, pnorm, ppois, psignrank, pt_dist, ptukey, punif, pweibull, pwilcox, qbeta, qbinom,
    qcauchy, qchisq, qexp, qf_dist, qgamma, qgeom, qhyper, qlnorm, qlogis, qnbinom, qnorm, qpois,
    qsignrank, qt_dist, qtukey, qunif, qweibull, qwilcox, rbeta, rbinom, rcauchy, rchisq, rexp,
    rf_dist, rgamma, rgeom, rhyper, rlnorm, rlogis, rmultinom, rnbinom, rnorm, rpois, rsignrank,
    rt_dist, runif, rweibull, rwilcox, std_normal_cdf,
};
pub use numerics::{
    AcfType, ApproxInterpolant, ApproxMethod, ApproxRule, ConvolveType, CorMethod,
    CubicSplineModel, DistMetric, ExtendInt, FilterMethod, IntegrateResult, MultivariateGrad,
    MultivariateObj, NaUsePolicy, NlmResult, NlminbResult, OptimConfig, OptimMethod, OptimResult,
    Optimize1dResult, QuantileType, ScalarCallback, SplineMethod, UnirootResult, acf_1d,
    average_ranks_finite, ccf_1d, convolve_1d, cov_or_cor_matrix, cov2cor_matrix,
    dist_lower_triangle, fft_1d, fivenum_r, integrate_gk15, iqr_r, mad_r, mahalanobis_sq, median_r,
    mvfft_cols, nlm_unconstrained, nlminb_box, numerical_hessian, optim_multivariate,
    optimize_1d_brent, polyroot_aberth, quantile_r, sd_1d, time_series_filter, uniroot_brent,
    var_1d, weighted_mean_r,
};
pub use rng::{
    AliasTable, DEFAULT_INITIAL_SEED, LEcuyerCmrgState, Mt19937State, NormalKind, RngAlgorithm,
    RngCoreState, SampleKind, SessionRng, SplitMix64State, Xoshiro256PlusPlusState,
    inv_std_normal_wichura, u64_to_f64_exact_53, u64_to_unit_open_f64,
};
pub use special_math::{
    acosh_fn, asinh_fn, atan2_fn, atanh_fn, bessel_i, bessel_j, bessel_k, bessel_y, beta_fn,
    choose_fn, cosh_fn, cospi_fn, digamma_fn, erf_fn, erfc_fn, erfcx_fn, extract_target_prob,
    factorial_fn, gamma_fn, lbeta_fn, lchoose_fn, lfactorial_fn, lgamma_fn, pbeta_reg, pgamma_reg,
    project_tail_prob, psigamma_fn, qbeta_reg, qgamma_reg, sinh_fn, sinpi_fn, tanh_fn, tanpi_fn,
    trigamma_fn,
};
