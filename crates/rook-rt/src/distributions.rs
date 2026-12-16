// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room probability distribution families (`d/p/q/r`), Tukey Studentized range, and `p.adjust`.
//!
//! Implements all 20 standard R 4.6 continuous and discrete probability distribution families
//! (`norm`, `unif`, `exp`, `gamma`, `chisq`, `t`, `f`, `beta`, `lnorm`, `weibull`, `cauchy`,
//! `logis`, `binom`, `pois`, `geom`, `hyper`, `nbinom`, `multinom`, `wilcox`, `signrank`),
//! including non-central `ncp` variants, `ptukey`/`qtukey`, and all 8 `p.adjust` multiple-testing
//! corrections using `ProbScale` and `TailSide`.

use crate::rng::{SessionRng, inv_std_normal_wichura, u64_to_f64_exact_53};
use crate::special_math::{
    erfc_fn, erfcx_fn, extract_target_prob, lbeta_fn, lchoose_fn, lgamma_fn, pbeta_reg, pgamma_reg,
    project_tail_prob, qbeta_reg, qgamma_reg, tanpi_fn,
};
use core::cmp::Ordering;
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::{RookError, RookResult};

/// Half of `ln(2 * pi)`.
const HALF_LN_2PI: f64 = 0.918_938_533_204_672_7;

/// `ln(0.5) = -ln(2)`.
const LN_HALF: f64 = -core::f64::consts::LN_2;

/// 16-point Gauss-Legendre abscissas on `[-1, 1]` for `ptukey` quadrature.
const GL16_NODES: [f64; 16] = [
    -0.989_400_934_991_649_9,
    -0.944_575_023_073_232_6,
    -0.865_631_202_387_831_8,
    -0.755_404_408_355_003,
    -0.617_876_244_402_643_8,
    -0.458_016_777_657_227_37,
    -0.281_603_550_779_258_9,
    -0.095_012_509_837_637_44,
    0.095_012_509_837_637_44,
    0.281_603_550_779_258_9,
    0.458_016_777_657_227_37,
    0.617_876_244_402_643_8,
    0.755_404_408_355_003,
    0.865_631_202_387_831_8,
    0.944_575_023_073_232_6,
    0.989_400_934_991_649_9,
];

/// 16-point Gauss-Legendre weights on `[-1, 1]` for `ptukey` quadrature.
const GL16_WEIGHTS: [f64; 16] = [
    0.027_152_459_411_754_095,
    0.062_253_523_938_647_894,
    0.095_158_511_682_492_78,
    0.124_628_971_255_533_87,
    0.149_595_988_816_576_73,
    0.169_156_519_395_002_54,
    0.182_603_415_044_923_58,
    0.189_450_610_455_068_5,
    0.189_450_610_455_068_5,
    0.182_603_415_044_923_58,
    0.169_156_519_395_002_54,
    0.149_595_988_816_576_73,
    0.124_628_971_255_533_87,
    0.095_158_511_682_492_78,
    0.062_253_523_938_647_894,
    0.027_152_459_411_754_095,
];

/// Returns `0.0` for [`ProbScale::Linear`] or `-Inf` for [`ProbScale::Log`].
///
/// # Arguments
/// * `scale` - Requested [`ProbScale`].
///
/// # Returns
/// Zero density representation in `scale`.
#[must_use]
const fn zero_density(scale: ProbScale) -> f64 {
    match scale {
        ProbScale::Linear => 0.0,
        ProbScale::Log => f64::NEG_INFINITY,
    }
}

/// Returns `true` when `x` is a finite non-negative integer (`x >= 0` and `x.fract() == 0`).
///
/// # Arguments
/// * `x` - Candidate point.
///
/// # Returns
/// `true` if `x` is a finite non-negative integer.
#[must_use]
fn is_non_neg_int(x: f64) -> bool {
    [x.is_finite(), x >= 0.0, x.fract() == 0.0]
        .into_iter()
        .all(|b| b)
}

/// Bracketed monotone continuous CDF inverter (`secant` + `bisection` safeguard).
///
/// # Arguments
/// * `target_lower` - Target lower-tail probability in `(0, 1)`.
/// * `min_domain` - Hard lower domain bound (e.g. `0.0` or `-Inf`).
/// * `max_domain` - Hard upper domain bound (e.g. `1.0` or `+Inf`).
/// * `seed` - Initial finite quantile guess.
/// * `cdf_lower` - Monotone non-decreasing lower-tail CDF `F(x)`.
///
/// # Returns
/// Quantile `x` satisfying `F(x) == target_lower`.
#[must_use]
fn invert_monotone_continuous_cdf(
    target_lower: f64,
    min_domain: f64,
    max_domain: f64,
    seed: f64,
    cdf_lower: &dyn Fn(f64) -> f64,
) -> f64 {
    let mut lo = if min_domain.is_finite() {
        min_domain
    } else {
        seed - 1.0
    };
    let mut hi = if max_domain.is_finite() {
        max_domain
    } else {
        seed + 1.0
    };
    let mut step = 1.0_f64;
    if !min_domain.is_finite() {
        for _ in 0..60 {
            if cdf_lower(lo) <= target_lower {
                break;
            }
            hi = lo;
            lo -= step;
            step *= 2.0;
        }
    }
    step = 1.0;
    if !max_domain.is_finite() {
        hi = hi.max(lo + 1.0);
        for _ in 0..60 {
            if cdf_lower(hi) >= target_lower {
                break;
            }
            lo = hi;
            hi += step;
            step *= 2.0;
        }
    }
    let mut x_prev = lo;
    let mut f_prev = cdf_lower(lo) - target_lower;
    let mut x_cur = seed.clamp(lo, hi);
    for _ in 0..64 {
        let f_cur = cdf_lower(x_cur) - target_lower;
        if [
            f_cur.abs() <= 1e-13,
            (hi - lo).abs() <= 1e-13 * x_cur.abs().max(1.0),
        ]
        .into_iter()
        .any(|b| b)
        {
            break;
        }
        if f_cur > 0.0 {
            hi = x_cur;
        } else {
            lo = x_cur;
        }
        let denom = f_cur - f_prev;
        let secant = x_cur - f_cur * (x_cur - x_prev) / denom;
        let next_x = if [denom.abs() > 1e-15, secant > lo, secant < hi]
            .into_iter()
            .all(|b| b)
        {
            secant
        } else {
            f64::midpoint(lo, hi)
        };
        x_prev = x_cur;
        f_prev = f_cur;
        x_cur = next_x;
    }
    x_cur
}

/// Returns `Some(-inf)` or `Some(+inf)` when `p` represents exact tail probability `0` or `1`
/// for a distribution supported on `(-inf, +inf)`, without treating finite log-probabilities
/// whose `exp(p)` underflows `f64` as `-inf`.
///
/// # Arguments
/// * `p` - Input probability or log-probability (already validated in domain).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// `Some(+-inf)` at exact probability boundaries, otherwise `None`.
#[inline]
#[must_use]
fn unbounded_quantile_endpoint(p: f64, tail: TailSide, scale: ProbScale) -> Option<f64> {
    let (is_zero, is_one) = match scale {
        ProbScale::Linear => (p == 0.0, (p - 1.0).abs() == 0.0),
        ProbScale::Log => (!p.is_finite(), p == 0.0),
    };
    let sign = match tail {
        TailSide::Lower => 1.0,
        TailSide::Upper => -1.0,
    };
    if is_zero {
        return Some(-sign * f64::INFINITY);
    }
    if is_one {
        return Some(sign * f64::INFINITY);
    }
    None
}

/// Exact integer binary-search quantile inverter finding `inf { k >= min_k : F(k) >= target_lower }`.
///
/// # Arguments
/// * `target_lower` - Target lower-tail probability in `[0, 1]`.
/// * `min_k` - Minimum support integer (typically `0.0`).
/// * `max_k` - Optional finite maximum support integer (e.g. `Some(n)` for `binom`).
/// * `seed_k` - Initial approximate integer guess.
/// * `cdf_lower` - Monotone discrete CDF `P(X <= k)`.
///
/// # Returns
/// Exact integer-valued quantile `f64` (or `+Inf` when `target_lower == 1.0` and `max_k.is_none()`).
#[must_use]
fn invert_discrete_cdf(
    target_lower: f64,
    min_k: f64,
    max_k: Option<f64>,
    seed_k: f64,
    cdf_lower: &dyn Fn(f64) -> f64,
) -> f64 {
    if target_lower <= 0.0 {
        return min_k;
    }
    if target_lower >= 1.0 {
        return max_k.unwrap_or(f64::INFINITY);
    }
    let cap = max_k.unwrap_or(9_007_199_254_740_991.0);
    let mut cur = seed_k.round().clamp(min_k, cap);
    let mut step = 1.0_f64;
    let (mut lo, mut hi) = if cdf_lower(cur) >= target_lower {
        let mut high = cur;
        let mut low = (cur - step).max(min_k);
        for _ in 0..54 {
            if low <= min_k || cdf_lower(low) < target_lower {
                break;
            }
            high = low;
            step *= 2.0;
            low = (high - step).max(min_k);
        }
        (low, high)
    } else {
        let mut low = cur;
        let mut high = (cur + step).min(cap);
        for _ in 0..54 {
            if [high >= cap, cdf_lower(high) >= target_lower]
                .into_iter()
                .any(|b| b)
            {
                break;
            }
            low = high;
            step *= 2.0;
            high = (low + step).min(cap);
        }
        (low, high)
    };
    if cdf_lower(lo) >= target_lower {
        return lo;
    }
    for _ in 0..60 {
        if hi - lo <= 1.0 {
            break;
        }
        cur = f64::midpoint(lo, hi).floor();
        if cdf_lower(cur) >= target_lower {
            hi = cur;
        } else {
            lo = cur;
        }
    }
    hi
}

// ============================================================================
// 1. Normal (`dnorm`, `pnorm`, `qnorm`, `rnorm`)
// ============================================================================

/// Evaluates normal density `dnorm(x, mean, sd, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `mean` - Location parameter.
/// * `sd` - Non-negative standard deviation.
/// * `scale` - [`ProbScale::Linear`] or [`ProbScale::Log`].
///
/// # Returns
/// Density or log-density.
#[must_use]
pub fn dnorm(x: f64, mean: f64, sd: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), mean.is_nan(), sd.is_nan(), sd < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if !sd.is_finite() {
        return zero_density(scale);
    }
    if sd == 0.0 {
        return if (x - mean).abs() == 0.0 {
            f64::INFINITY
        } else {
            zero_density(scale)
        };
    }
    if !x.is_finite() {
        return if [!mean.is_finite(), x.signum() == mean.signum()]
            .into_iter()
            .all(|b| b)
        {
            f64::NAN
        } else {
            zero_density(scale)
        };
    }
    if !mean.is_finite() {
        return zero_density(scale);
    }
    let z = (x - mean) / sd;
    let log_d = (-0.5 * z).mul_add(z, -HALF_LN_2PI - sd.ln());
    scale.project_from_log_density(log_d)
}

/// Evaluates normal cumulative distribution `pnorm(q, mean, sd, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `mean` - Location parameter.
/// * `sd` - Non-negative standard deviation.
/// * `tail` - [`TailSide::Lower`] or [`TailSide::Upper`].
/// * `scale` - [`ProbScale::Linear`] or [`ProbScale::Log`].
///
/// # Returns
/// Cumulative probability or log-probability.
#[must_use]
pub fn pnorm(q: f64, mean: f64, sd: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), mean.is_nan(), sd.is_nan(), sd < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if [
        !q.is_finite(),
        !mean.is_finite(),
        q.signum() == mean.signum(),
    ]
    .into_iter()
    .all(|b| b)
    {
        return f64::NAN;
    }
    if sd == 0.0 {
        return if q < mean {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        } else {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        };
    }
    if !sd.is_finite() {
        return if [q.is_finite(), mean.is_finite()].into_iter().all(|b| b) {
            project_tail_prob(0.5, 0.5, LN_HALF, LN_HALF, tail, scale)
        } else {
            f64::NAN
        };
    }
    let z = (q - mean) / sd;
    std_normal_cdf(z, tail, scale)
}

/// Evaluates standard normal `Phi(z)` / `1 - Phi(z)` with extreme log-tail `erfcx` precision.
///
/// # Arguments
/// * `z` - Standard normal deviate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Tail probability or log-probability.
#[must_use]
pub fn std_normal_cdf(z: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if !z.is_finite() {
        return if z > 0.0 {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        } else {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        };
    }
    let signed_z = match tail {
        TailSide::Lower => z,
        TailSide::Upper => -z,
    };
    let u = -signed_z * core::f64::consts::FRAC_1_SQRT_2;
    match scale {
        ProbScale::Linear => (0.5 * erfc_fn(u)).clamp(0.0, 1.0),
        ProbScale::Log => {
            if u <= 0.0 {
                let c = (0.5 * erfc_fn(-u)).clamp(0.0, 1.0);
                (-c).ln_1p()
            } else {
                (-u).mul_add(u, LN_HALF + erfcx_fn(u).ln())
            }
        }
    }
}

/// Evaluates normal quantile `qnorm(p, mean, sd, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `mean` - Location parameter.
/// * `sd` - Non-negative standard deviation.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Normal quantile.
#[must_use]
pub fn qnorm(p: f64, mean: f64, sd: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), mean.is_nan(), sd.is_nan(), sd < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if sd == 0.0 {
        return mean;
    }
    if let Some(inf_end) = unbounded_quantile_endpoint(p, tail, scale) {
        return inf_end;
    }
    let z = if [scale == ProbScale::Log, p < -35.0].into_iter().all(|b| b) {
        // Extreme log-tail asymptotic inversion `Phi(-z) ~ exp(-z^2/2) / (z * sqrt(2*pi))` + Newton step.
        let two_neg_lp = -2.0 * p;
        let mut mag = (two_neg_lp - (core::f64::consts::TAU * two_neg_lp).ln()).sqrt();
        for _ in 0..3 {
            let lp_est = std_normal_cdf(-mag, TailSide::Lower, ProbScale::Log);
            let log_pdf = (-0.5 * mag).mul_add(mag, -HALF_LN_2PI);
            let d_lp_d_mag = -(log_pdf - lp_est).exp();
            mag -= (lp_est - p) / d_lp_d_mag;
        }
        match tail {
            TailSide::Lower => -mag,
            TailSide::Upper => mag,
        }
    } else if lower_p <= upper_p {
        inv_std_normal_wichura(lower_p)
    } else {
        -inv_std_normal_wichura(upper_p)
    };
    sd.mul_add(z, mean)
}

/// Draws a normal variate `rnorm(mean, sd)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `mean` - Location parameter.
/// * `sd` - Non-negative standard deviation.
///
/// # Returns
/// Sampled `N(mean, sd^2)` value (`NaN` on invalid parameters).
pub fn rnorm(rng: &mut SessionRng, mean: f64, sd: f64) -> f64 {
    if [!mean.is_finite(), !sd.is_finite(), sd < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if sd == 0.0 {
        return mean;
    }
    sd.mul_add(rng.next_standard_normal(), mean)
}

// ============================================================================
// 2. Uniform (`dunif`, `punif`, `qunif`, `runif`)
// ============================================================================

/// Evaluates continuous uniform density `dunif(x, min, max, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `min_v` - Lower endpoint.
/// * `max_v` - Upper endpoint (`>= min_v`).
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Uniform density or log-density.
#[must_use]
pub fn dunif(x: f64, min_v: f64, max_v: f64, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        !min_v.is_finite(),
        !max_v.is_finite(),
        max_v < min_v,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if (max_v - min_v).abs() == 0.0 {
        return zero_density(scale);
    }
    if (min_v..=max_v).contains(&x) {
        let width = max_v - min_v;
        match scale {
            ProbScale::Linear => 1.0 / width,
            ProbScale::Log => -width.ln(),
        }
    } else {
        zero_density(scale)
    }
}

/// Evaluates uniform CDF `punif(q, min, max, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `min_v` - Lower endpoint.
/// * `max_v` - Upper endpoint (`>= min_v`).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Uniform tail probability or log-probability.
#[must_use]
pub fn punif(q: f64, min_v: f64, max_v: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        q.is_nan(),
        !min_v.is_finite(),
        !max_v.is_finite(),
        max_v < min_v,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if q >= max_v {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if q <= min_v {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    let width = max_v - min_v;
    let lower = (q - min_v) / width;
    let upper = (max_v - q) / width;
    project_tail_prob(lower, upper, lower.ln(), upper.ln(), tail, scale)
}

/// Evaluates uniform quantile `qunif(p, min, max, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `min_v` - Lower endpoint.
/// * `max_v` - Upper endpoint (`>= min_v`).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Uniform quantile in `[min_v, max_v]`.
#[must_use]
pub fn qunif(p: f64, min_v: f64, max_v: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        p.is_nan(),
        !min_v.is_finite(),
        !max_v.is_finite(),
        max_v < min_v,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, _)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    (max_v - min_v).mul_add(lower_p, min_v)
}

/// Draws a uniform variate `runif(min, max)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `min_v` - Lower endpoint.
/// * `max_v` - Upper endpoint (`>= min_v`).
///
/// # Returns
/// Sampled `Uniform(min_v, max_v)` value.
pub fn runif(rng: &mut SessionRng, min_v: f64, max_v: f64) -> f64 {
    if [!min_v.is_finite(), !max_v.is_finite(), max_v < min_v]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if (max_v - min_v).abs() == 0.0 {
        return min_v;
    }
    (max_v - min_v).mul_add(rng.next_unit_open_f64(), min_v)
}

// ============================================================================
// 3. Exponential (`dexp`, `pexp`, `qexp`, `rexp`)
// ============================================================================

/// Evaluates exponential density `dexp(x, rate, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `rate` - Non-negative rate (`lambda > 0`; `rate <= 0` -> `NaN` in R when `<= 0`).
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Exponential density or log-density.
#[must_use]
pub fn dexp(x: f64, rate: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), rate.is_nan(), rate <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if [x < 0.0, !rate.is_finite()].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    let log_d = (-rate).mul_add(x, rate.ln());
    scale.project_from_log_density(log_d)
}

/// Evaluates exponential CDF `pexp(q, rate, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `rate` - Positive rate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Exponential tail probability or log-probability.
#[must_use]
pub fn pexp(q: f64, rate: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), rate.is_nan(), rate <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if q <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    let neg_rx = -rate * q;
    let upper = neg_rx.exp();
    let lower = -neg_rx.exp_m1();
    let log_l = if upper < 0.5 {
        (-upper).ln_1p()
    } else {
        lower.ln()
    };
    project_tail_prob(lower, upper, log_l, neg_rx, tail, scale)
}

/// Evaluates exponential quantile `qexp(p, rate, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `rate` - Positive rate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Exponential quantile `>= 0`.
#[must_use]
pub fn qexp(p: f64, rate: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), rate.is_nan(), rate <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if lower_p == 0.0 {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    let log_surv = match (tail, scale) {
        (TailSide::Upper, ProbScale::Log) => p,
        (TailSide::Lower, ProbScale::Linear) => (-lower_p).ln_1p(),
        (TailSide::Upper, ProbScale::Linear) | (TailSide::Lower, ProbScale::Log) => upper_p.ln(),
    };
    -log_surv / rate
}

/// Draws an exponential variate `rexp(rate)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `rate` - Positive finite rate.
///
/// # Returns
/// Sampled `Exp(rate)` value.
pub fn rexp(rng: &mut SessionRng, rate: f64) -> f64 {
    if [!rate.is_finite(), rate <= 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    rng.next_standard_exp() / rate
}

// ============================================================================
// 4. Gamma (`dgamma`, `pgamma`, `qgamma`, `rgamma`)
// ============================================================================

/// Evaluates Gamma density `dgamma(x, shape, rate, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `shape` - Non-negative shape parameter.
/// * `rate` - Positive rate (`1 / scale`).
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Gamma density or log-density.
#[must_use]
pub fn dgamma(x: f64, shape: f64, rate: f64, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        shape.is_nan(),
        rate.is_nan(),
        shape < 0.0,
        rate <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if x < 0.0 {
        return zero_density(scale);
    }
    if shape == 0.0 {
        return if x == 0.0 {
            f64::INFINITY
        } else {
            zero_density(scale)
        };
    }
    if x == 0.0 {
        return match shape.partial_cmp(&1.0) {
            Some(Ordering::Less) => f64::INFINITY,
            Some(Ordering::Equal) => scale.project_from_log_density(rate.ln()),
            Some(Ordering::Greater) | None => zero_density(scale),
        };
    }
    if [!x.is_finite(), !rate.is_finite()].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    let rx = rate * x;
    let log_d = (shape - 1.0).mul_add(rx.ln(), rate.ln() - rx - lgamma_fn(shape));
    scale.project_from_log_density(log_d)
}

/// Evaluates Gamma CDF `pgamma(q, shape, rate, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `shape` - Non-negative shape parameter.
/// * `rate` - Positive rate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Gamma tail probability or log-probability.
#[must_use]
pub fn pgamma(q: f64, shape: f64, rate: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        q.is_nan(),
        shape.is_nan(),
        rate.is_nan(),
        shape < 0.0,
        rate <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if q <= 0.0 {
        return if [shape == 0.0, q == 0.0].into_iter().all(|b| b) {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        } else {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        };
    }
    pgamma_reg(rate * q, shape, tail, scale)
}

/// Evaluates Gamma quantile `qgamma(p, shape, rate, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `shape` - Non-negative shape parameter.
/// * `rate` - Positive rate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Gamma quantile `>= 0`.
#[must_use]
pub fn qgamma(p: f64, shape: f64, rate: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        p.is_nan(),
        shape.is_nan(),
        rate.is_nan(),
        shape < 0.0,
        rate <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    qgamma_reg(p, shape, tail, scale) / rate
}

/// Draws a Gamma variate `rgamma(shape, rate)` via Marsaglia & Tsang's (2000) exact squeeze rejection.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `shape` - Non-negative finite shape parameter.
/// * `rate` - Positive finite rate parameter.
///
/// # Returns
/// Sampled `Gamma(shape, rate)` value.
pub fn rgamma(rng: &mut SessionRng, shape: f64, rate: f64) -> f64 {
    if [
        !shape.is_finite(),
        !rate.is_finite(),
        shape < 0.0,
        rate <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if shape == 0.0 {
        return 0.0;
    }
    if shape < 1.0 {
        let u = rng.next_unit_open_f64();
        return rgamma_unit_ge1(rng, shape + 1.0) * u.powf(1.0 / shape) / rate;
    }
    rgamma_unit_ge1(rng, shape) / rate
}

/// Marsaglia & Tsang (2000) unit-rate `Gamma(a, 1)` sampler for `shape_a >= 1.0`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `shape_a` - Shape `>= 1.0`.
///
/// # Returns
/// Unit-rate `Gamma(a, 1)` draw.
fn rgamma_unit_ge1(rng: &mut SessionRng, shape_a: f64) -> f64 {
    let shift_d = shape_a - 1.0 / 3.0;
    let scale_c = 1.0 / (9.0 * shift_d).sqrt();
    loop {
        let z_norm = rng.next_standard_normal();
        let one_plus_cz = scale_c.mul_add(z_norm, 1.0);
        if one_plus_cz <= 0.0 {
            continue;
        }
        let cube_v = one_plus_cz * one_plus_cz * one_plus_cz;
        let u_unif = rng.next_unit_open_f64();
        let z2 = z_norm * z_norm;
        if u_unif < (0.0331 * z2).mul_add(-z2, 1.0)
            || u_unif.ln() < 0.5_f64.mul_add(z2, shift_d * (1.0 - cube_v + cube_v.ln()))
        {
            return shift_d * cube_v;
        }
    }
}

// ============================================================================
// 5. Chi-Squared (`dchisq`, `pchisq`, `qchisq`, `rchisq`, central & `ncp`)
// ============================================================================

/// Evaluates central or non-central Chi-Squared density `dchisq(x, df, ncp, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `df` - Non-negative degrees of freedom.
/// * `ncp` - Optional non-centrality parameter (`>= 0`).
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Chi-squared density or log-density.
#[must_use]
pub fn dchisq(x: f64, df: f64, ncp: Option<f64>, scale: ProbScale) -> f64 {
    let Some(lam) = ncp else {
        return dgamma(x, 0.5 * df, 0.5, scale);
    };
    if [x.is_nan(), df.is_nan(), lam.is_nan(), df < 0.0, lam < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if lam == 0.0 {
        return dgamma(x, 0.5 * df, 0.5, scale);
    }
    if [x < 0.0, !x.is_finite(), !lam.is_finite()]
        .into_iter()
        .any(|b| b)
    {
        return zero_density(scale);
    }
    if x == 0.0 {
        return if df < 2.0 {
            f64::INFINITY
        } else if (df - 2.0).abs() == 0.0 {
            scale.project_from_log_density((-0.5_f64).mul_add(lam, -core::f64::consts::LN_2))
        } else {
            zero_density(scale)
        };
    }
    let half_lam = 0.5 * lam;
    let j_peak = half_lam.floor().max(0.0);
    let log_w_peak = j_peak.mul_add(half_lam.ln(), -half_lam) - lgamma_fn(j_peak + 1.0);
    let mut sum_d =
        log_w_peak.exp() * dgamma(x, 0.5_f64.mul_add(df, j_peak), 0.5, ProbScale::Linear);
    let mut w_up = log_w_peak.exp();
    for step in 1_u32..=500 {
        let j = j_peak + f64::from(step);
        w_up *= half_lam / j;
        let term = w_up * dgamma(x, 0.5_f64.mul_add(df, j), 0.5, ProbScale::Linear);
        sum_d += term;
        if [w_up < 1e-16, term <= sum_d * 1e-16].into_iter().all(|b| b) {
            break;
        }
    }
    let mut w_dn = log_w_peak.exp();
    let max_dn = format!("{j_peak:.0}").parse::<u32>().unwrap_or(0);
    for step in 0..max_dn {
        let j_cur = j_peak - f64::from(step);
        w_dn *= j_cur / half_lam;
        let j_next = j_cur - 1.0;
        let shape = 0.5_f64.mul_add(df, j_next);
        if shape > 0.0 {
            let term = w_dn * dgamma(x, shape, 0.5, ProbScale::Linear);
            sum_d += term;
            if [w_dn < 1e-16, term <= sum_d * 1e-16].into_iter().all(|b| b) {
                break;
            }
        }
    }
    match scale {
        ProbScale::Linear => sum_d,
        ProbScale::Log => sum_d.ln(),
    }
}

/// Evaluates central or non-central Chi-Squared CDF `pchisq(q, df, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `df` - Non-negative degrees of freedom.
/// * `ncp` - Optional non-centrality parameter (`>= 0`).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Chi-squared tail probability or log-probability.
#[must_use]
pub fn pchisq(q: f64, df: f64, ncp: Option<f64>, tail: TailSide, scale: ProbScale) -> f64 {
    let Some(lam) = ncp else {
        return pgamma(q, 0.5 * df, 0.5, tail, scale);
    };
    if [q.is_nan(), df.is_nan(), lam.is_nan(), df < 0.0, lam < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if lam == 0.0 {
        return pgamma(q, 0.5 * df, 0.5, tail, scale);
    }
    if q < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if q == 0.0 {
        return if df == 0.0 {
            let p0 = (-0.5 * lam).exp();
            let u0 = -(-0.5 * lam).exp_m1();
            project_tail_prob(p0, u0, -0.5 * lam, u0.ln(), tail, scale)
        } else {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        };
    }
    if !q.is_finite() {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let half_lam = 0.5 * lam;
    let j_peak = half_lam.floor().max(0.0);
    let w_peak = (j_peak.mul_add(half_lam.ln(), -half_lam) - lgamma_fn(j_peak + 1.0)).exp();
    let eval_term = |j: f64, side: TailSide| -> f64 {
        let shape = 0.5_f64.mul_add(df, j);
        if shape == 0.0 {
            match side {
                TailSide::Lower => 1.0,
                TailSide::Upper => 0.0,
            }
        } else {
            pgamma_reg(0.5 * q, shape, side, ProbScale::Linear)
        }
    };
    let mut sum_l = w_peak * eval_term(j_peak, TailSide::Lower);
    let mut sum_u = w_peak * eval_term(j_peak, TailSide::Upper);
    let mut w_up = w_peak;
    for step in 1_u32..=600 {
        let j = j_peak + f64::from(step);
        w_up *= half_lam / j;
        sum_l = w_up.mul_add(eval_term(j, TailSide::Lower), sum_l);
        sum_u = w_up.mul_add(eval_term(j, TailSide::Upper), sum_u);
        if w_up < 1e-16 {
            break;
        }
    }
    let mut w_dn = w_peak;
    let max_dn = format!("{j_peak:.0}").parse::<u32>().unwrap_or(0);
    for step in 0..max_dn {
        let j_cur = j_peak - f64::from(step);
        w_dn *= j_cur / half_lam;
        let j_next = j_cur - 1.0;
        sum_l = w_dn.mul_add(eval_term(j_next, TailSide::Lower), sum_l);
        sum_u = w_dn.mul_add(eval_term(j_next, TailSide::Upper), sum_u);
        if w_dn < 1e-16 {
            break;
        }
    }
    let lower = sum_l.clamp(0.0, 1.0);
    let upper = sum_u.clamp(0.0, 1.0);
    project_tail_prob(lower, upper, lower.ln(), upper.ln(), tail, scale)
}

/// Evaluates central or non-central Chi-Squared quantile `qchisq(p, df, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `df` - Non-negative degrees of freedom.
/// * `ncp` - Optional non-centrality parameter (`>= 0`).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Chi-squared quantile `>= 0`.
#[must_use]
pub fn qchisq(p: f64, df: f64, ncp: Option<f64>, tail: TailSide, scale: ProbScale) -> f64 {
    let Some(lam) = ncp else {
        return qgamma(p, 0.5 * df, 0.5, tail, scale);
    };
    if [p.is_nan(), df.is_nan(), lam.is_nan(), df < 0.0, lam < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if lam == 0.0 {
        return qgamma(p, 0.5 * df, 0.5, tail, scale);
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    let zero_atom = [df == 0.0, lower_p <= (-0.5 * lam).exp()]
        .into_iter()
        .all(|b| b);
    if [lower_p == 0.0, zero_atom].into_iter().any(|b| b) {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    let mean = (df + lam).max(0.5);
    invert_monotone_continuous_cdf(lower_p, 0.0, f64::INFINITY, mean, &|x| {
        pchisq(x, df, Some(lam), TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a central or non-central Chi-Squared variate `rchisq(df, ncp)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `df` - Non-negative degrees of freedom.
/// * `ncp` - Optional non-centrality parameter (`>= 0`).
///
/// # Returns
/// Sampled Chi-squared value.
pub fn rchisq(rng: &mut SessionRng, df: f64, ncp: Option<f64>) -> f64 {
    let Some(lam) = ncp else {
        return rgamma(rng, 0.5 * df, 0.5);
    };
    if [!df.is_finite(), !lam.is_finite(), df < 0.0, lam < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let pois_k = if lam == 0.0 {
        0.0
    } else {
        rpois(rng, 0.5 * lam)
    };
    rgamma(rng, 0.5_f64.mul_add(df, pois_k), 0.5)
}

// ============================================================================
// 6. Student's t (`dt_dist`, `pt_dist`, `qt_dist`, `rt_dist`, central & `ncp`)
// ============================================================================

/// Evaluates central or non-central Student's `t` density `dt(x, df, ncp, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `df` - Positive degrees of freedom.
/// * `ncp` - Optional non-centrality parameter `delta`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Student `t` density or log-density.
#[must_use]
pub fn dt_dist(x: f64, df: f64, ncp: Option<f64>, scale: ProbScale) -> f64 {
    if [x.is_nan(), df.is_nan(), df <= 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    if let Some(delta) = ncp {
        if !delta.is_finite() {
            return if delta.is_nan() {
                f64::NAN
            } else {
                zero_density(scale)
            };
        }
        if delta != 0.0 {
            if !df.is_finite() {
                return dnorm(x, delta, 1.0, scale);
            }
            if !x.is_finite() {
                return zero_density(scale);
            }
            let h = 1e-6 * x.abs().max(1.0);
            let deriv = 0.5
                * (pt_dist(x + h, df, Some(delta), TailSide::Lower, ProbScale::Linear)
                    - pt_dist(x - h, df, Some(delta), TailSide::Lower, ProbScale::Linear))
                / h;
            let clamped = deriv.max(0.0);
            return match scale {
                ProbScale::Linear => clamped,
                ProbScale::Log => clamped.ln(),
            };
        }
    }
    if !df.is_finite() {
        return dnorm(x, 0.0, 1.0, scale);
    }
    if !x.is_finite() {
        return zero_density(scale);
    }
    let half_df = 0.5 * df;
    let norm_const = 0.5_f64.mul_add(
        -(core::f64::consts::PI * df).ln(),
        lgamma_fn(half_df + 0.5) - lgamma_fn(half_df),
    );
    let log_d = (half_df + 0.5).mul_add(-(x * x / df).ln_1p(), norm_const);
    scale.project_from_log_density(log_d)
}

/// Evaluates central or non-central Student's `t` CDF `pt(q, df, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `df` - Positive degrees of freedom.
/// * `ncp` - Optional non-centrality parameter `delta`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Student `t` tail probability or log-probability.
#[must_use]
pub fn pt_dist(q: f64, df: f64, ncp: Option<f64>, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), df.is_nan(), df <= 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    if let Some(delta) = ncp {
        if delta.is_nan() {
            return f64::NAN;
        }
        if delta != 0.0 {
            if !df.is_finite() {
                return pnorm(q, delta, 1.0, tail, scale);
            }
            return pt_noncentral(q, df, delta, tail, scale);
        }
    }
    if !df.is_finite() {
        return std_normal_cdf(q, tail, scale);
    }
    if !q.is_finite() {
        return if q > 0.0 {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        } else {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        };
    }
    if q == 0.0 {
        return project_tail_prob(0.5, 0.5, LN_HALF, LN_HALF, tail, scale);
    }
    let u = df / q.mul_add(q, df);
    let half_tail = 0.5 * pbeta_reg(u, 0.5 * df, 0.5, TailSide::Lower, ProbScale::Linear);
    let log_half_tail = LN_HALF + pbeta_reg(u, 0.5 * df, 0.5, TailSide::Lower, ProbScale::Log);
    let comp = (1.0 - half_tail).clamp(0.0, 1.0);
    let log_comp = (-half_tail).ln_1p();
    if q < 0.0 {
        project_tail_prob(half_tail, comp, log_half_tail, log_comp, tail, scale)
    } else {
        project_tail_prob(comp, half_tail, log_comp, log_half_tail, tail, scale)
    }
}

/// Evaluates non-central Student's `t` CDF via Lenth's (1989) `Algorithm AS 243` incomplete-beta series.
///
/// # Arguments
/// * `t_val` - Finite or infinite `t` evaluation point.
/// * `df` - Finite positive degrees of freedom.
/// * `delta` - Non-zero non-centrality parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Non-central `t` tail probability or log-probability.
#[must_use]
fn pt_noncentral(t_val: f64, df: f64, delta: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if !delta.is_finite() {
        return if delta > 0.0 {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        } else {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        };
    }
    if !t_val.is_finite() {
        return if t_val > 0.0 {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        } else {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        };
    }
    if t_val == 0.0 {
        return std_normal_cdf(-delta, tail, scale);
    }
    let neg_t = t_val < 0.0;
    let eff_del = if neg_t { -delta } else { delta };
    let y = (t_val * t_val) / t_val.mul_add(t_val, df);
    let half_d2 = 0.5 * eff_del * eff_del;
    let mut p_pois = (-half_d2).exp();
    let mut q_odd = INV_SQRT_2_OVER_PI * p_pois * eff_del;
    let mut sum = 0.0_f64;
    for j in 0_u32..400 {
        let jf = f64::from(j);
        let ib_even = pbeta_reg(y, jf + 0.5, 0.5 * df, TailSide::Lower, ProbScale::Linear);
        let ib_odd = pbeta_reg(y, jf + 1.0, 0.5 * df, TailSide::Lower, ProbScale::Linear);
        let term = 0.5 * (p_pois.mul_add(ib_even, q_odd * ib_odd));
        sum += term;
        p_pois *= half_d2 / (jf + 1.0);
        q_odd *= half_d2 / (jf + 1.5);
        if [term.abs() < 1e-16, jf > half_d2].into_iter().all(|b| b) {
            break;
        }
    }
    let base = std_normal_cdf(-eff_del, TailSide::Lower, ProbScale::Linear) + sum;
    let lower = if neg_t { 1.0 - base } else { base }.clamp(0.0, 1.0);
    let upper = (1.0 - lower).clamp(0.0, 1.0);
    project_tail_prob(lower, upper, lower.ln(), upper.ln(), tail, scale)
}

/// `sqrt(2 / pi)` prefactor used in Lenth's AS 243 odd-Poisson weights.
const INV_SQRT_2_OVER_PI: f64 = 0.797_884_560_802_865_4;

/// Evaluates central or non-central Student's `t` quantile `qt(p, df, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `df` - Positive degrees of freedom.
/// * `ncp` - Optional non-centrality parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Student `t` quantile.
#[must_use]
pub fn qt_dist(p: f64, df: f64, ncp: Option<f64>, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), df.is_nan(), df <= 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    if let Some(delta) = ncp {
        if !delta.is_finite() {
            return f64::NAN;
        }
        if delta != 0.0 {
            if !df.is_finite() {
                return qnorm(p, delta, 1.0, tail, scale);
            }
            let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
                return f64::NAN;
            };
            if lower_p == 0.0 {
                return f64::NEG_INFINITY;
            }
            if upper_p == 0.0 {
                return f64::INFINITY;
            }
            let z0 = qnorm(lower_p, delta, 1.0, TailSide::Lower, ProbScale::Linear);
            return invert_monotone_continuous_cdf(
                lower_p,
                f64::NEG_INFINITY,
                f64::INFINITY,
                z0,
                &|x| pt_dist(x, df, Some(delta), TailSide::Lower, ProbScale::Linear),
            );
        }
    }
    if !df.is_finite() {
        return qnorm(p, 0.0, 1.0, tail, scale);
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if lower_p == 0.0 {
        return f64::NEG_INFINITY;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    if (lower_p - 0.5).abs() == 0.0 {
        return 0.0;
    }
    let min_tail = lower_p.min(upper_p);
    let u = qbeta_reg(
        2.0 * min_tail,
        0.5 * df,
        0.5,
        TailSide::Lower,
        ProbScale::Linear,
    );
    let mag = (df * (1.0 - u) / u.max(1e-300)).sqrt();
    if lower_p < 0.5 { -mag } else { mag }
}

/// Draws a central or non-central Student's `t` variate `rt(df, ncp)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `df` - Positive degrees of freedom.
/// * `ncp` - Optional non-centrality parameter.
///
/// # Returns
/// Sampled Student `t` value.
pub fn rt_dist(rng: &mut SessionRng, df: f64, ncp: Option<f64>) -> f64 {
    if [df.is_nan(), df <= 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    let shift = match ncp {
        None => 0.0,
        Some(d) if d.is_finite() => d,
        Some(_) => return f64::NAN,
    };
    let z = rng.next_standard_normal() + shift;
    if !df.is_finite() {
        return z;
    }
    let chi = rchisq(rng, df, None);
    z / (chi / df).sqrt()
}

// ============================================================================
// 7. Snedecor's F (`df_dist`, `pf_dist`, `qf_dist`, `rf_dist`, central & `ncp`)
// ============================================================================

/// Evaluates central or non-central `F` density `df(x, df1, df2, ncp, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `df1` - Positive numerator degrees of freedom.
/// * `df2` - Positive denominator degrees of freedom.
/// * `ncp` - Optional non-negative non-centrality parameter.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// `F` density or log-density.
#[must_use]
pub fn df_dist(x: f64, df1: f64, df2: f64, ncp: Option<f64>, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        df1.is_nan(),
        df2.is_nan(),
        df1 <= 0.0,
        df2 <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if let Some(lam) = ncp {
        if [lam.is_nan(), lam < 0.0].into_iter().any(|b| b) {
            return f64::NAN;
        }
        if lam > 0.0 {
            if !df2.is_finite() {
                let d_chi = dchisq(df1 * x, df1, Some(lam), ProbScale::Linear);
                let val = df1 * d_chi;
                return match scale {
                    ProbScale::Linear => val,
                    ProbScale::Log => val.ln(),
                };
            }
            if [x <= 0.0, !x.is_finite(), !lam.is_finite()]
                .into_iter()
                .any(|b| b)
            {
                return if [x == 0.0, df1 < 2.0].into_iter().all(|b| b) {
                    f64::INFINITY
                } else {
                    zero_density(scale)
                };
            }
            let half_lam = 0.5 * lam;
            let denom_f = df1.mul_add(x, df2);
            let u = (df1 * x) / denom_f;
            let du_dx = (df1 * df2) / denom_f.powi(2);
            let mut w = (-half_lam).exp();
            let mut sum = 0.0_f64;
            for j in 0_u32..500 {
                let jf = f64::from(j);
                let term = w * dbeta(
                    u,
                    0.5_f64.mul_add(df1, jf),
                    0.5 * df2,
                    None,
                    ProbScale::Linear,
                );
                sum += term;
                w *= half_lam / (jf + 1.0);
                if [w < 1e-16, jf > half_lam].into_iter().all(|b| b) {
                    break;
                }
            }
            let dens = sum * du_dx;
            return match scale {
                ProbScale::Linear => dens,
                ProbScale::Log => dens.ln(),
            };
        }
    }
    if !df2.is_finite() {
        let log_chi = dchisq(df1 * x, df1, None, ProbScale::Log);
        return scale.project_from_log_density(log_chi + df1.ln());
    }
    if [x < 0.0, !x.is_finite()].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    if x == 0.0 {
        return match df1.partial_cmp(&2.0) {
            Some(Ordering::Less) => f64::INFINITY,
            Some(Ordering::Equal) => scale.project_from_log_density(0.0),
            Some(Ordering::Greater) | None => zero_density(scale),
        };
    }
    let a = 0.5 * df1;
    let b = 0.5 * df2;
    let u = (df1 * x) / df1.mul_add(x, df2);
    let log_d = a.mul_add(u.ln(), b * (1.0 - u).ln()) - x.ln() - lbeta_fn(a, b);
    scale.project_from_log_density(log_d)
}

/// Evaluates central or non-central `F` CDF `pf(q, df1, df2, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `df1` - Positive numerator degrees of freedom.
/// * `df2` - Positive denominator degrees of freedom.
/// * `ncp` - Optional non-negative non-centrality parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// `F` tail probability or log-probability.
#[must_use]
pub fn pf_dist(
    q: f64,
    df1: f64,
    df2: f64,
    ncp: Option<f64>,
    tail: TailSide,
    scale: ProbScale,
) -> f64 {
    if [
        q.is_nan(),
        df1.is_nan(),
        df2.is_nan(),
        df1 <= 0.0,
        df2 <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if let Some(lam) = ncp {
        if [lam.is_nan(), lam < 0.0].into_iter().any(|b| b) {
            return f64::NAN;
        }
        if lam > 0.0 {
            if !df2.is_finite() {
                return pchisq(df1 * q, df1, Some(lam), tail, scale);
            }
            if q <= 0.0 {
                return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
            }
            if !q.is_finite() {
                return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
            }
            let u = (df1 * q) / df1.mul_add(q, df2);
            return pbeta(u, 0.5 * df1, 0.5 * df2, Some(lam), tail, scale);
        }
    }
    if !df2.is_finite() {
        return pchisq(df1 * q, df1, None, tail, scale);
    }
    if q <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if !q.is_finite() {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let u = (df1 * q) / df1.mul_add(q, df2);
    pbeta_reg(u, 0.5 * df1, 0.5 * df2, tail, scale)
}

/// Evaluates central or non-central `F` quantile `qf(p, df1, df2, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `df1` - Positive numerator degrees of freedom.
/// * `df2` - Positive denominator degrees of freedom.
/// * `ncp` - Optional non-negative non-centrality parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// `F` quantile `>= 0`.
#[must_use]
pub fn qf_dist(
    p: f64,
    df1: f64,
    df2: f64,
    ncp: Option<f64>,
    tail: TailSide,
    scale: ProbScale,
) -> f64 {
    if [
        p.is_nan(),
        df1.is_nan(),
        df2.is_nan(),
        df1 <= 0.0,
        df2 <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if let Some(lam) = ncp {
        if [!lam.is_finite(), lam < 0.0].into_iter().any(|b| b) {
            return f64::NAN;
        }
        if lam > 0.0 {
            if !df2.is_finite() {
                return qchisq(p, df1, Some(lam), tail, scale) / df1;
            }
            let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
                return f64::NAN;
            };
            if lower_p == 0.0 {
                return 0.0;
            }
            if upper_p == 0.0 {
                return f64::INFINITY;
            }
            let seed = (df1 + lam) / df1;
            return invert_monotone_continuous_cdf(lower_p, 0.0, f64::INFINITY, seed, &|x| {
                pf_dist(x, df1, df2, Some(lam), TailSide::Lower, ProbScale::Linear)
            });
        }
    }
    if !df2.is_finite() {
        return qchisq(p, df1, None, tail, scale) / df1;
    }
    let u = qbeta_reg(p, 0.5 * df1, 0.5 * df2, tail, scale);
    if u.is_nan() {
        return f64::NAN;
    }
    if u >= 1.0 {
        return f64::INFINITY;
    }
    (df2 / df1) * (u / (1.0 - u))
}

/// Draws a central or non-central `F` variate `rf(df1, df2, ncp)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `df1` - Positive numerator degrees of freedom.
/// * `df2` - Positive denominator degrees of freedom.
/// * `ncp` - Optional non-negative non-centrality parameter.
///
/// # Returns
/// Sampled `F` value.
pub fn rf_dist(rng: &mut SessionRng, df1: f64, df2: f64, ncp: Option<f64>) -> f64 {
    if [df1.is_nan(), df2.is_nan(), df1 <= 0.0, df2 <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let num = rchisq(rng, df1, ncp) / df1;
    if !df2.is_finite() {
        return num;
    }
    let den = rchisq(rng, df2, None) / df2;
    num / den
}

// ============================================================================
// 8. Beta (`dbeta`, `pbeta`, `qbeta`, `rbeta`, central & `ncp`)
// ============================================================================

/// Evaluates Beta density `dbeta(x, shape1, shape2, ncp, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `a` - Positive first shape (`shape1`).
/// * `b` - Positive second shape (`shape2`).
/// * `ncp` - Optional non-negative non-centrality parameter.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Beta density or log-density.
#[must_use]
pub fn dbeta(x: f64, a: f64, b: f64, ncp: Option<f64>, scale: ProbScale) -> f64 {
    if [x.is_nan(), a.is_nan(), b.is_nan(), a <= 0.0, b <= 0.0]
        .into_iter()
        .any(|cond| cond)
    {
        return f64::NAN;
    }
    if let Some(lam) = ncp {
        if [!lam.is_finite(), lam < 0.0].into_iter().any(|b| b) {
            return f64::NAN;
        }
        if lam > 0.0 {
            if !(0.0..=1.0).contains(&x) {
                return zero_density(scale);
            }
            let half_lam = 0.5 * lam;
            let mut w = (-half_lam).exp();
            let mut sum = 0.0_f64;
            for j in 0_u32..500 {
                let jf = f64::from(j);
                let term = w * dbeta(x, a + jf, b, None, ProbScale::Linear);
                sum += term;
                w *= half_lam / (jf + 1.0);
                if [w < 1e-16, jf > half_lam].into_iter().all(|b| b) {
                    break;
                }
            }
            return match scale {
                ProbScale::Linear => sum,
                ProbScale::Log => sum.ln(),
            };
        }
    }
    if !(0.0..=1.0).contains(&x) {
        return zero_density(scale);
    }
    if x == 0.0 {
        return match a.partial_cmp(&1.0) {
            Some(Ordering::Less) => f64::INFINITY,
            Some(Ordering::Equal) => scale.project_from_log_density(b.ln()),
            Some(Ordering::Greater) | None => zero_density(scale),
        };
    }
    if (x - 1.0).abs() == 0.0 {
        return match b.partial_cmp(&1.0) {
            Some(Ordering::Less) => f64::INFINITY,
            Some(Ordering::Equal) => scale.project_from_log_density(a.ln()),
            Some(Ordering::Greater) | None => zero_density(scale),
        };
    }
    let log_d = (a - 1.0).mul_add(x.ln(), (b - 1.0) * (-x).ln_1p()) - lbeta_fn(a, b);
    scale.project_from_log_density(log_d)
}

/// Evaluates Beta CDF `pbeta(q, shape1, shape2, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `a` - Positive first shape.
/// * `b` - Positive second shape.
/// * `ncp` - Optional non-negative non-centrality parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Beta tail probability or log-probability.
#[must_use]
pub fn pbeta(q: f64, a: f64, b: f64, ncp: Option<f64>, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), a.is_nan(), b.is_nan(), a <= 0.0, b <= 0.0]
        .into_iter()
        .any(|cond| cond)
    {
        return f64::NAN;
    }
    let Some(lam) = ncp else {
        return pbeta_reg(q, a, b, tail, scale);
    };
    if [!lam.is_finite(), lam < 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    if lam == 0.0 {
        return pbeta_reg(q, a, b, tail, scale);
    }
    if q <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if q >= 1.0 {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let half_lam = 0.5 * lam;
    let mut w = (-half_lam).exp();
    let mut sum_l = 0.0_f64;
    let mut sum_u = 0.0_f64;
    for j in 0_u32..500 {
        let jf = f64::from(j);
        sum_l = w.mul_add(
            pbeta_reg(q, a + jf, b, TailSide::Lower, ProbScale::Linear),
            sum_l,
        );
        sum_u = w.mul_add(
            pbeta_reg(q, a + jf, b, TailSide::Upper, ProbScale::Linear),
            sum_u,
        );
        w *= half_lam / (jf + 1.0);
        if [w < 1e-16, jf > half_lam].into_iter().all(|b| b) {
            break;
        }
    }
    let lower = sum_l.clamp(0.0, 1.0);
    let upper = sum_u.clamp(0.0, 1.0);
    project_tail_prob(lower, upper, lower.ln(), upper.ln(), tail, scale)
}

/// Evaluates Beta quantile `qbeta(p, shape1, shape2, ncp, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `a` - Positive first shape.
/// * `b` - Positive second shape.
/// * `ncp` - Optional non-negative non-centrality parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Beta quantile in `[0, 1]`.
#[must_use]
pub fn qbeta(p: f64, a: f64, b: f64, ncp: Option<f64>, tail: TailSide, scale: ProbScale) -> f64 {
    let Some(lam) = ncp else {
        return qbeta_reg(p, a, b, tail, scale);
    };
    if [
        p.is_nan(),
        a.is_nan(),
        b.is_nan(),
        !lam.is_finite(),
        a <= 0.0,
        b <= 0.0,
        lam < 0.0,
    ]
    .into_iter()
    .any(|cond| cond)
    {
        return f64::NAN;
    }
    if lam == 0.0 {
        return qbeta_reg(p, a, b, tail, scale);
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if lower_p == 0.0 {
        return 0.0;
    }
    if upper_p == 0.0 {
        return 1.0;
    }
    let shifted_a = 0.5_f64.mul_add(lam, a);
    let seed = shifted_a / (shifted_a + b);
    invert_monotone_continuous_cdf(lower_p, 0.0, 1.0, seed, &|x| {
        pbeta(x, a, b, Some(lam), TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a Beta variate `rbeta(shape1, shape2, ncp)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `a` - Positive first shape.
/// * `b` - Positive second shape.
/// * `ncp` - Optional non-negative non-centrality parameter.
///
/// # Returns
/// Sampled `Beta` value in `[0, 1]`.
pub fn rbeta(rng: &mut SessionRng, a: f64, b: f64, ncp: Option<f64>) -> f64 {
    if [!a.is_finite(), !b.is_finite(), a <= 0.0, b <= 0.0]
        .into_iter()
        .any(|cond| cond)
    {
        return f64::NAN;
    }
    let eff_a = match ncp {
        None => a,
        Some(lam) if lam.is_finite() && lam >= 0.0 => {
            if lam == 0.0 {
                a
            } else {
                a + rpois(rng, 0.5 * lam)
            }
        }
        Some(_) => return f64::NAN,
    };
    let g1 = rgamma(rng, eff_a, 1.0);
    let g2 = rgamma(rng, b, 1.0);
    let sum = g1 + g2;
    if sum <= 0.0 { 0.5 } else { g1 / sum }
}

// ============================================================================
// 9. Log-Normal (`dlnorm`, `plnorm`, `qlnorm`, `rlnorm`)
// ============================================================================

/// Evaluates log-normal density `dlnorm(x, meanlog, sdlog, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `meanlog` - Log-scale mean.
/// * `sdlog` - Non-negative log-scale standard deviation.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Log-normal density or log-density.
#[must_use]
pub fn dlnorm(x: f64, meanlog: f64, sdlog: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), meanlog.is_nan(), sdlog.is_nan(), sdlog < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if [x <= 0.0, !x.is_finite()].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    let lx = x.ln();
    let log_d = dnorm(lx, meanlog, sdlog, ProbScale::Log) - lx;
    scale.project_from_log_density(log_d)
}

/// Evaluates log-normal CDF `plnorm(q, meanlog, sdlog, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `meanlog` - Log-scale mean.
/// * `sdlog` - Non-negative log-scale standard deviation.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Log-normal tail probability or log-probability.
#[must_use]
pub fn plnorm(q: f64, meanlog: f64, sdlog: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), meanlog.is_nan(), sdlog.is_nan(), sdlog < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if q <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    pnorm(q.ln(), meanlog, sdlog, tail, scale)
}

/// Evaluates log-normal quantile `qlnorm(p, meanlog, sdlog, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `meanlog` - Log-scale mean.
/// * `sdlog` - Non-negative log-scale standard deviation.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Log-normal quantile `>= 0`.
#[must_use]
pub fn qlnorm(p: f64, meanlog: f64, sdlog: f64, tail: TailSide, scale: ProbScale) -> f64 {
    qnorm(p, meanlog, sdlog, tail, scale).exp()
}

/// Draws a log-normal variate `rlnorm(meanlog, sdlog)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `meanlog` - Log-scale mean.
/// * `sdlog` - Non-negative log-scale standard deviation.
///
/// # Returns
/// Sampled log-normal value.
pub fn rlnorm(rng: &mut SessionRng, meanlog: f64, sdlog: f64) -> f64 {
    rnorm(rng, meanlog, sdlog).exp()
}

// ============================================================================
// 10. Weibull (`dweibull`, `pweibull`, `qweibull`, `rweibull`)
// ============================================================================

/// Evaluates Weibull density `dweibull(x, shape, scale, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `shape` - Positive Weibull shape.
/// * `w_scale` - Positive Weibull scale.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Weibull density or log-density.
#[must_use]
pub fn dweibull(x: f64, shape: f64, w_scale: f64, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        shape.is_nan(),
        w_scale.is_nan(),
        shape <= 0.0,
        w_scale <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if [x < 0.0, !x.is_finite()].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    if x == 0.0 {
        return match shape.partial_cmp(&1.0) {
            Some(Ordering::Less) => f64::INFINITY,
            Some(Ordering::Equal) => scale.project_from_log_density(-w_scale.ln()),
            Some(Ordering::Greater) | None => zero_density(scale),
        };
    }
    let ratio = x / w_scale;
    let log_d = (shape - 1.0).mul_add(ratio.ln(), (shape / w_scale).ln() - ratio.powf(shape));
    scale.project_from_log_density(log_d)
}

/// Evaluates Weibull CDF `pweibull(q, shape, scale, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `shape` - Positive Weibull shape.
/// * `w_scale` - Positive Weibull scale.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Weibull tail probability or log-probability.
#[must_use]
pub fn pweibull(q: f64, shape: f64, w_scale: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        q.is_nan(),
        shape.is_nan(),
        w_scale.is_nan(),
        shape <= 0.0,
        w_scale <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if q <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    let neg_pow = -(q / w_scale).powf(shape);
    let upper = neg_pow.exp();
    let lower = -neg_pow.exp_m1();
    let log_l = (-upper).ln_1p();
    project_tail_prob(lower, upper, log_l, neg_pow, tail, scale)
}

/// Evaluates Weibull quantile `qweibull(p, shape, scale, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `shape` - Positive Weibull shape.
/// * `w_scale` - Positive Weibull scale.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Weibull quantile `>= 0`.
#[must_use]
pub fn qweibull(p: f64, shape: f64, w_scale: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        p.is_nan(),
        shape.is_nan(),
        w_scale.is_nan(),
        shape <= 0.0,
        w_scale <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let unit_exp = qexp(p, 1.0, tail, scale);
    if unit_exp.is_nan() {
        return f64::NAN;
    }
    w_scale * unit_exp.powf(1.0 / shape)
}

/// Draws a Weibull variate `rweibull(shape, scale)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `shape` - Positive finite Weibull shape.
/// * `w_scale` - Positive finite Weibull scale.
///
/// # Returns
/// Sampled Weibull value.
pub fn rweibull(rng: &mut SessionRng, shape: f64, w_scale: f64) -> f64 {
    if [
        !shape.is_finite(),
        !w_scale.is_finite(),
        shape <= 0.0,
        w_scale <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    w_scale * rng.next_standard_exp().powf(1.0 / shape)
}

// ============================================================================
// 11. Cauchy (`dcauchy`, `pcauchy`, `qcauchy`, `rcauchy`)
// ============================================================================

/// Evaluates Cauchy density `dcauchy(x, location, scale, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `loc` - Location parameter.
/// * `c_scale` - Positive scale parameter (`0` gives point mass).
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Cauchy density or log-density.
#[must_use]
pub fn dcauchy(x: f64, loc: f64, c_scale: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), loc.is_nan(), c_scale.is_nan(), c_scale < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if c_scale == 0.0 {
        return if (x - loc).abs() == 0.0 {
            f64::INFINITY
        } else {
            zero_density(scale)
        };
    }
    if [!x.is_finite(), !c_scale.is_finite()]
        .into_iter()
        .any(|b| b)
    {
        return zero_density(scale);
    }
    let z = (x - loc) / c_scale;
    let log_d = -(core::f64::consts::PI * c_scale).ln() - (z * z).ln_1p();
    scale.project_from_log_density(log_d)
}

/// Evaluates Cauchy CDF `pcauchy(q, location, scale, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `loc` - Location parameter.
/// * `c_scale` - Non-negative scale parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Cauchy tail probability or log-probability.
#[must_use]
pub fn pcauchy(q: f64, loc: f64, c_scale: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), loc.is_nan(), c_scale.is_nan(), c_scale < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if c_scale == 0.0 {
        return if q < loc {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        } else {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        };
    }
    if !q.is_finite() {
        return if q > 0.0 {
            project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale)
        } else {
            project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale)
        };
    }
    let z = (q - loc) / c_scale;
    let signed_z = match tail {
        TailSide::Lower => z,
        TailSide::Upper => -z,
    };
    let lin = if signed_z < -1.0 {
        (-1.0 / signed_z).atan() / core::f64::consts::PI
    } else {
        0.5 + signed_z.atan() / core::f64::consts::PI
    }
    .clamp(0.0, 1.0);
    match scale {
        ProbScale::Linear => lin,
        ProbScale::Log => lin.ln(),
    }
}

/// Evaluates Cauchy quantile `qcauchy(p, location, scale, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `loc` - Location parameter.
/// * `c_scale` - Non-negative scale parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Cauchy quantile.
#[must_use]
pub fn qcauchy(p: f64, loc: f64, c_scale: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), loc.is_nan(), c_scale.is_nan(), c_scale < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if lower_p == 0.0 {
        return f64::NEG_INFINITY;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    let z = if lower_p <= upper_p {
        -1.0 / tanpi_fn(lower_p)
    } else {
        1.0 / tanpi_fn(upper_p)
    };
    if (lower_p - 0.5).abs() == 0.0 {
        loc
    } else {
        c_scale.mul_add(z, loc)
    }
}

/// Draws a Cauchy variate `rcauchy(location, scale)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `loc` - Finite location parameter.
/// * `c_scale` - Finite non-negative scale parameter.
///
/// # Returns
/// Sampled Cauchy value.
pub fn rcauchy(rng: &mut SessionRng, loc: f64, c_scale: f64) -> f64 {
    if [!loc.is_finite(), !c_scale.is_finite(), c_scale < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    c_scale.mul_add(tanpi_fn(rng.next_unit_open_f64() - 0.5), loc)
}

// ============================================================================
// 12. Logistic (`dlogis`, `plogis`, `qlogis`, `rlogis`)
// ============================================================================

/// Evaluates logistic density `dlogis(x, location, scale, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `loc` - Location parameter.
/// * `l_scale` - Positive scale parameter.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Logistic density or log-density.
#[must_use]
pub fn dlogis(x: f64, loc: f64, l_scale: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), loc.is_nan(), l_scale.is_nan(), l_scale <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if [!x.is_finite(), !l_scale.is_finite()]
        .into_iter()
        .any(|b| b)
    {
        return zero_density(scale);
    }
    let az = ((x - loc) / l_scale).abs();
    let log_d = 2.0_f64.mul_add(-(-az).exp().ln_1p(), -az - l_scale.ln());
    scale.project_from_log_density(log_d)
}

/// Evaluates logistic CDF `plogis(q, location, scale, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile point.
/// * `loc` - Location parameter.
/// * `l_scale` - Positive scale parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Logistic tail probability or log-probability.
#[must_use]
pub fn plogis(q: f64, loc: f64, l_scale: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), loc.is_nan(), l_scale.is_nan(), l_scale <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let z = (q - loc) / l_scale;
    let signed_z = match tail {
        TailSide::Lower => z,
        TailSide::Upper => -z,
    };
    let log_p = if signed_z >= 0.0 {
        -(-signed_z).exp().ln_1p()
    } else {
        signed_z - signed_z.exp().ln_1p()
    };
    match scale {
        ProbScale::Linear => log_p.exp(),
        ProbScale::Log => log_p,
    }
}

/// Evaluates logistic quantile `qlogis(p, location, scale, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `loc` - Location parameter.
/// * `l_scale` - Positive scale parameter.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Logistic quantile.
#[must_use]
pub fn qlogis(p: f64, loc: f64, l_scale: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), loc.is_nan(), l_scale.is_nan(), l_scale <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if let Some(inf_end) = unbounded_quantile_endpoint(p, tail, scale) {
        return inf_end;
    }
    let logit = match (tail, scale) {
        (TailSide::Lower, ProbScale::Log) => p - (-p.exp_m1()).ln(),
        (TailSide::Upper, ProbScale::Log) => (-p.exp_m1()).ln() - p,
        (TailSide::Lower | TailSide::Upper, ProbScale::Linear) => (lower_p / upper_p).ln(),
    };
    l_scale.mul_add(logit, loc)
}

/// Draws a logistic variate `rlogis(location, scale)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `loc` - Finite location parameter.
/// * `l_scale` - Finite positive scale parameter.
///
/// # Returns
/// Sampled logistic value.
pub fn rlogis(rng: &mut SessionRng, loc: f64, l_scale: f64) -> f64 {
    if [!loc.is_finite(), !l_scale.is_finite(), l_scale <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let u = rng.next_unit_open_f64();
    l_scale.mul_add((u / (1.0 - u)).ln(), loc)
}

// ============================================================================
// 13. Binomial (`dbinom`, `pbinom`, `qbinom`, `rbinom`)
// ============================================================================

/// Evaluates binomial PMF `dbinom(x, size, prob, log)`.
///
/// # Arguments
/// * `x` - Evaluation count.
/// * `size` - Non-negative integer trial count.
/// * `prob` - Success probability in `[0, 1]`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Binomial probability mass or log-mass.
#[must_use]
pub fn dbinom(x: f64, size: f64, prob: f64, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        !is_non_neg_int(size),
        prob.is_nan(),
        !(0.0..=1.0).contains(&prob),
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if [!is_non_neg_int(x), x > size].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    if prob == 0.0 {
        return if x == 0.0 {
            scale.project_from_log_density(0.0)
        } else {
            zero_density(scale)
        };
    }
    if (prob - 1.0).abs() == 0.0 {
        return if (x - size).abs() == 0.0 {
            scale.project_from_log_density(0.0)
        } else {
            zero_density(scale)
        };
    }
    let (lc, _) = lchoose_fn(size, x);
    let log_d = x.mul_add(prob.ln(), (size - x).mul_add((-prob).ln_1p(), lc));
    scale.project_from_log_density(log_d)
}

/// Evaluates binomial CDF `pbinom(q, size, prob, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile count.
/// * `size` - Non-negative integer trial count.
/// * `prob` - Success probability in `[0, 1]`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Binomial tail probability or log-probability.
#[must_use]
pub fn pbinom(q: f64, size: f64, prob: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        q.is_nan(),
        !is_non_neg_int(size),
        prob.is_nan(),
        !(0.0..=1.0).contains(&prob),
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let k = q.floor();
    if k < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if k >= size {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if prob == 0.0 {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if (prob - 1.0).abs() == 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    pbeta_reg(1.0 - prob, size - k, k + 1.0, tail, scale)
}

/// Evaluates binomial quantile `qbinom(p, size, prob, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `size` - Non-negative integer trial count.
/// * `prob` - Success probability in `[0, 1]`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Integer-valued binomial quantile in `0..=size`.
#[must_use]
pub fn qbinom(p: f64, size: f64, prob: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        p.is_nan(),
        !is_non_neg_int(size),
        prob.is_nan(),
        !(0.0..=1.0).contains(&prob),
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, _)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if [size == 0.0, prob == 0.0].into_iter().any(|b| b) {
        return 0.0;
    }
    if (prob - 1.0).abs() == 0.0 {
        return if lower_p <= 0.0 { 0.0 } else { size };
    }
    let seed = size * prob;
    invert_discrete_cdf(lower_p, 0.0, Some(size), seed, &|k| {
        pbinom(k, size, prob, TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a binomial variate `rbinom(size, prob)` using direct Bernoulli trials for small `size`
/// and exact recursive Beta-order-statistic splitting in `O(log size)` steps for large `size`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `size` - Non-negative integer trial count.
/// * `prob` - Success probability in `[0, 1]`.
///
/// # Returns
/// Sampled binomial count.
pub fn rbinom(rng: &mut SessionRng, size: f64, prob: f64) -> f64 {
    if [
        !is_non_neg_int(size),
        prob.is_nan(),
        !(0.0..=1.0).contains(&prob),
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let mut n_rem = size;
    let mut p_rem = prob;
    let mut acc = 0.0_f64;
    for _ in 0..64 {
        if [n_rem <= 0.0, p_rem <= 0.0].into_iter().any(|b| b) {
            break;
        }
        if p_rem >= 1.0 {
            acc += n_rem;
            break;
        }
        if n_rem <= 32.0 {
            let trials = format!("{n_rem:.0}").parse::<usize>().unwrap_or(0);
            let mut hits = 0_u32;
            for _ in 0..trials {
                if rng.next_unit_open_f64() < p_rem {
                    hits = hits.saturating_add(1);
                }
            }
            acc += f64::from(hits);
            break;
        }
        let mid = f64::midpoint(n_rem, 1.0).floor();
        let beta_draw = rbeta(rng, mid, n_rem - mid + 1.0, None);
        if beta_draw <= p_rem {
            acc += mid;
            n_rem -= mid;
            p_rem = (p_rem - beta_draw) / (1.0 - beta_draw).max(1e-300);
        } else {
            n_rem = mid - 1.0;
            p_rem /= beta_draw.max(1e-300);
        }
    }
    acc
}

// ============================================================================
// 14. Poisson (`dpois`, `ppois`, `qpois`, `rpois`)
// ============================================================================

/// Evaluates Poisson PMF `dpois(x, lambda, log)`.
///
/// # Arguments
/// * `x` - Evaluation count.
/// * `lambda` - Non-negative rate.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Poisson probability mass or log-mass.
#[must_use]
pub fn dpois(x: f64, lambda: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), lambda.is_nan(), lambda < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if [!is_non_neg_int(x), !lambda.is_finite()]
        .into_iter()
        .any(|b| b)
    {
        return zero_density(scale);
    }
    if lambda == 0.0 {
        return if x == 0.0 {
            scale.project_from_log_density(0.0)
        } else {
            zero_density(scale)
        };
    }
    let log_d = x.mul_add(lambda.ln(), -lambda - lgamma_fn(x + 1.0));
    scale.project_from_log_density(log_d)
}

/// Evaluates Poisson CDF `ppois(q, lambda, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile count.
/// * `lambda` - Non-negative rate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Poisson tail probability or log-probability.
#[must_use]
pub fn ppois(q: f64, lambda: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), lambda.is_nan(), lambda < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let k = q.floor();
    if k < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if [!k.is_finite(), lambda == 0.0].into_iter().any(|b| b) {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if !lambda.is_finite() {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    pgamma_reg(lambda, k + 1.0, tail.opposite(), scale)
}

/// Evaluates Poisson quantile `qpois(p, lambda, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `lambda` - Non-negative rate.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Integer-valued Poisson quantile `>= 0`.
#[must_use]
pub fn qpois(p: f64, lambda: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), !lambda.is_finite(), lambda < 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if [lambda == 0.0, lower_p == 0.0].into_iter().any(|b| b) {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    invert_discrete_cdf(lower_p, 0.0, None, lambda, &|k| {
        ppois(k, lambda, TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a Poisson variate `rpois(lambda)` using Knuth's exponential sum for `lambda < 16`
/// and exact Gamma-waiting-time recursive splitting in `O(log lambda)` for large `lambda`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `lambda` - Non-negative finite rate.
///
/// # Returns
/// Sampled Poisson integer-valued `f64`.
pub fn rpois(rng: &mut SessionRng, lambda: f64) -> f64 {
    if [!lambda.is_finite(), lambda < 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    let mut rem = lambda;
    let mut acc = 0.0_f64;
    'split: for _ in 0..64 {
        if rem <= 0.0 {
            break;
        }
        if rem < 16.0 {
            let mut exp_sum = 0.0_f64;
            let mut k = 0_u32;
            loop {
                exp_sum += rng.next_standard_exp();
                if exp_sum > rem {
                    acc += f64::from(k);
                    break 'split;
                }
                k = k.saturating_add(1);
            }
        }
        let m = (0.875 * rem).floor();
        let wait = rgamma_unit_ge1(rng, m);
        if wait <= rem {
            acc += m;
            rem -= wait;
        } else {
            acc += rbinom(rng, m - 1.0, rem / wait);
            break;
        }
    }
    acc
}

// ============================================================================
// 15. Geometric (`dgeom`, `pgeom`, `qgeom`, `rgeom`)
// ============================================================================

/// Evaluates geometric PMF `dgeom(x, prob, log)` (failures `0, 1, 2, ...` before first success).
///
/// # Arguments
/// * `x` - Number of failures.
/// * `prob` - Success probability in `(0, 1]`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Geometric probability mass or log-mass.
#[must_use]
pub fn dgeom(x: f64, prob: f64, scale: ProbScale) -> f64 {
    if [x.is_nan(), prob.is_nan(), prob <= 0.0, prob > 1.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if !is_non_neg_int(x) {
        return zero_density(scale);
    }
    if (prob - 1.0).abs() == 0.0 {
        return if x == 0.0 {
            scale.project_from_log_density(0.0)
        } else {
            zero_density(scale)
        };
    }
    let log_d = x.mul_add((-prob).ln_1p(), prob.ln());
    scale.project_from_log_density(log_d)
}

/// Evaluates geometric CDF `pgeom(q, prob, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile failure count.
/// * `prob` - Success probability in `(0, 1]`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Geometric tail probability or log-probability.
#[must_use]
pub fn pgeom(q: f64, prob: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [q.is_nan(), prob.is_nan(), prob <= 0.0, prob > 1.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let k = q.floor();
    if k < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if [!k.is_finite(), (prob - 1.0).abs() == 0.0]
        .into_iter()
        .any(|b| b)
    {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let log_u = (k + 1.0) * (-prob).ln_1p();
    let upper = log_u.exp();
    let lower = -log_u.exp_m1();
    let log_l = (-upper).ln_1p();
    project_tail_prob(lower, upper, log_l, log_u, tail, scale)
}

/// Evaluates geometric quantile `qgeom(p, prob, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `prob` - Success probability in `(0, 1]`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Geometric integer quantile `>= 0`.
#[must_use]
pub fn qgeom(p: f64, prob: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [p.is_nan(), prob.is_nan(), prob <= 0.0, prob > 1.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if [lower_p == 0.0, (prob - 1.0).abs() == 0.0]
        .into_iter()
        .any(|b| b)
    {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    let log_surv = match (tail, scale) {
        (TailSide::Upper, ProbScale::Log) => p,
        (TailSide::Lower, ProbScale::Linear) => (-lower_p).ln_1p(),
        (TailSide::Upper, ProbScale::Linear) | (TailSide::Lower, ProbScale::Log) => upper_p.ln(),
    };
    ((log_surv / (-prob).ln_1p()).ceil() - 1.0).max(0.0)
}

/// Draws a geometric variate `rgeom(prob)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `prob` - Success probability in `(0, 1]`.
///
/// # Returns
/// Sampled geometric count.
pub fn rgeom(rng: &mut SessionRng, prob: f64) -> f64 {
    if [prob.is_nan(), prob <= 0.0, prob > 1.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if (prob - 1.0).abs() == 0.0 {
        return 0.0;
    }
    let exp_draw = rng.next_standard_exp();
    rpois(rng, exp_draw * ((1.0 - prob) / prob))
}

// ============================================================================
// 16. Negative Binomial (`dnbinom`, `pnbinom`, `qnbinom`, `rnbinom`)
// ============================================================================

/// Evaluates negative binomial PMF `dnbinom(x, size, prob, log)`.
///
/// # Arguments
/// * `x` - Failure count.
/// * `size` - Positive dispersion / target success count (`> 0`).
/// * `prob` - Success probability in `(0, 1]`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Negative binomial mass or log-mass.
#[must_use]
pub fn dnbinom(x: f64, size: f64, prob: f64, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        size.is_nan(),
        prob.is_nan(),
        size <= 0.0,
        prob <= 0.0,
        prob > 1.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if !is_non_neg_int(x) {
        return zero_density(scale);
    }
    if (prob - 1.0).abs() == 0.0 {
        return if x == 0.0 {
            scale.project_from_log_density(0.0)
        } else {
            zero_density(scale)
        };
    }
    if !size.is_finite() {
        return zero_density(scale);
    }
    let log_coef = lgamma_fn(size + x) - lgamma_fn(size) - lgamma_fn(x + 1.0);
    let log_d = size.mul_add(prob.ln(), x.mul_add((-prob).ln_1p(), log_coef));
    scale.project_from_log_density(log_d)
}

/// Evaluates negative binomial CDF `pnbinom(q, size, prob, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile count.
/// * `size` - Positive dispersion (`> 0`).
/// * `prob` - Success probability in `(0, 1]`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Negative binomial tail probability or log-probability.
#[must_use]
pub fn pnbinom(q: f64, size: f64, prob: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        q.is_nan(),
        size.is_nan(),
        prob.is_nan(),
        size <= 0.0,
        prob <= 0.0,
        prob > 1.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let k = q.floor();
    if k < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if [!k.is_finite(), (prob - 1.0).abs() == 0.0]
        .into_iter()
        .any(|b| b)
    {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    pbeta_reg(prob, size, k + 1.0, tail, scale)
}

/// Evaluates negative binomial quantile `qnbinom(p, size, prob, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `size` - Positive finite dispersion.
/// * `prob` - Success probability in `(0, 1]`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Negative binomial integer quantile `>= 0`.
#[must_use]
pub fn qnbinom(p: f64, size: f64, prob: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        p.is_nan(),
        !size.is_finite(),
        prob.is_nan(),
        size <= 0.0,
        prob <= 0.0,
        prob > 1.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if [lower_p == 0.0, (prob - 1.0).abs() == 0.0]
        .into_iter()
        .any(|b| b)
    {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    let mean = size * (1.0 - prob) / prob;
    invert_discrete_cdf(lower_p, 0.0, None, mean, &|k| {
        pnbinom(k, size, prob, TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a negative binomial variate `rnbinom(size, prob)` via exact Gamma-Poisson compounding.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `size` - Positive finite dispersion.
/// * `prob` - Success probability in `(0, 1]`.
///
/// # Returns
/// Sampled negative binomial count.
pub fn rnbinom(rng: &mut SessionRng, size: f64, prob: f64) -> f64 {
    if [
        !size.is_finite(),
        prob.is_nan(),
        size <= 0.0,
        prob <= 0.0,
        prob > 1.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if (prob - 1.0).abs() == 0.0 {
        return 0.0;
    }
    let gamma_rate = prob / (1.0 - prob);
    let lam = rgamma(rng, size, gamma_rate);
    rpois(rng, lam)
}

// ============================================================================
// 17. Hypergeometric (`dhyper`, `phyper`, `qhyper`, `rhyper`)
// ============================================================================

/// Evaluates hypergeometric PMF `dhyper(x, m, n, k, log)` (`m` white balls, `n` black balls, `k` drawn).
///
/// # Arguments
/// * `x` - Drawn white ball count.
/// * `m_white` - Non-negative integer white ball count in urn.
/// * `n_black` - Non-negative integer black ball count in urn.
/// * `k_draw` - Drawn count in `0..=(m + n)`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Hypergeometric mass or log-mass.
#[must_use]
pub fn dhyper(x: f64, m_white: f64, n_black: f64, k_draw: f64, scale: ProbScale) -> f64 {
    if [
        x.is_nan(),
        !is_non_neg_int(m_white),
        !is_non_neg_int(n_black),
        !is_non_neg_int(k_draw),
        k_draw > m_white + n_black,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let min_x = (k_draw - n_black).max(0.0);
    let max_x = k_draw.min(m_white);
    if [!is_non_neg_int(x), x < min_x, x > max_x]
        .into_iter()
        .any(|b| b)
    {
        return zero_density(scale);
    }
    let log_d = lchoose_fn(m_white, x).0 + lchoose_fn(n_black, k_draw - x).0
        - lchoose_fn(m_white + n_black, k_draw).0;
    scale.project_from_log_density(log_d)
}

/// Evaluates hypergeometric CDF `phyper(q, m, n, k, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile white ball count.
/// * `m_white` - Non-negative integer white ball count.
/// * `n_black` - Non-negative integer black ball count.
/// * `k_draw` - Drawn count in `0..=(m + n)`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Hypergeometric tail probability or log-probability.
#[must_use]
pub fn phyper(
    q: f64,
    m_white: f64,
    n_black: f64,
    k_draw: f64,
    tail: TailSide,
    scale: ProbScale,
) -> f64 {
    if [
        q.is_nan(),
        !is_non_neg_int(m_white),
        !is_non_neg_int(n_black),
        !is_non_neg_int(k_draw),
        k_draw > m_white + n_black,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let x = q.floor();
    let min_x = (k_draw - n_black).max(0.0);
    let max_x = k_draw.min(m_white);
    if x < min_x {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if x >= max_x {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let mut sum_l = 0.0_f64;
    let steps = format!("{:.0}", x - min_x).parse::<usize>().unwrap_or(0);
    for idx in 0..=steps {
        let cur = min_x + u64_to_f64_exact_53(u64::try_from(idx).unwrap_or(0));
        sum_l += dhyper(cur, m_white, n_black, k_draw, ProbScale::Linear);
    }
    let mut sum_u = 0.0_f64;
    let u_steps = format!("{:.0}", max_x - x).parse::<usize>().unwrap_or(0);
    for idx in 1..=u_steps {
        let cur = x + u64_to_f64_exact_53(u64::try_from(idx).unwrap_or(1));
        sum_u += dhyper(cur, m_white, n_black, k_draw, ProbScale::Linear);
    }
    let lower = sum_l.clamp(0.0, 1.0);
    let upper = sum_u.clamp(0.0, 1.0);
    project_tail_prob(lower, upper, lower.ln(), upper.ln(), tail, scale)
}

/// Evaluates hypergeometric quantile `qhyper(p, m, n, k, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `m_white` - Non-negative integer white ball count.
/// * `n_black` - Non-negative integer black ball count.
/// * `k_draw` - Drawn count in `0..=(m + n)`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Hypergeometric integer quantile in `[max(0, k - n), min(k, m)]`.
#[must_use]
pub fn qhyper(
    p: f64,
    m_white: f64,
    n_black: f64,
    k_draw: f64,
    tail: TailSide,
    scale: ProbScale,
) -> f64 {
    if [
        p.is_nan(),
        !is_non_neg_int(m_white),
        !is_non_neg_int(n_black),
        !is_non_neg_int(k_draw),
        k_draw > m_white + n_black,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, _)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    let min_x = (k_draw - n_black).max(0.0);
    let max_x = k_draw.min(m_white);
    if (min_x - max_x).abs() == 0.0 {
        return min_x;
    }
    let mean = k_draw * m_white / (m_white + n_black);
    invert_discrete_cdf(lower_p, min_x, Some(max_x), mean, &|x| {
        phyper(
            x,
            m_white,
            n_black,
            k_draw,
            TailSide::Lower,
            ProbScale::Linear,
        )
    })
}

/// Draws a hypergeometric variate `rhyper(nn = m, m = n_black, k)` (`m_white` white, `n_black` black, `k_draw` drawn).
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `m_white` - Non-negative integer white ball count.
/// * `n_black` - Non-negative integer black ball count.
/// * `k_draw` - Drawn count in `0..=(m + n)`.
///
/// # Returns
/// Sampled white ball count.
pub fn rhyper(rng: &mut SessionRng, m_white: f64, n_black: f64, k_draw: f64) -> f64 {
    if [
        !is_non_neg_int(m_white),
        !is_non_neg_int(n_black),
        !is_non_neg_int(k_draw),
        k_draw > m_white + n_black,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if k_draw <= 64.0 {
        let draws = format!("{k_draw:.0}").parse::<usize>().unwrap_or(0);
        let mut rem_w = m_white;
        let mut rem_tot = m_white + n_black;
        let mut white_drawn = 0_u32;
        for _ in 0..draws {
            if rng.next_unit_open_f64() * rem_tot < rem_w {
                white_drawn = white_drawn.saturating_add(1);
                rem_w -= 1.0;
            }
            rem_tot -= 1.0;
        }
        return f64::from(white_drawn);
    }
    qhyper(
        rng.next_unit_open_f64(),
        m_white,
        n_black,
        k_draw,
        TailSide::Lower,
        ProbScale::Linear,
    )
}

// ============================================================================
// 18. Multinomial (`dmultinom`, `rmultinom`)
// ============================================================================

/// Evaluates multinomial PMF / log-PMF `dmultinom(x, size, prob, log)`.
///
/// # Arguments
/// * `counts` - Category count vector (`>= 1` categories, non-negative integers).
/// * `size_opt` - Optional explicit total trial count (`None` defaults to `sum(counts)`).
/// * `probs` - Unnormalized non-negative category weights (`len == counts.len()`, `sum > 0`).
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Multinomial mass or log-mass.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] (`E1202`) on empty inputs, length mismatch,
/// negative/non-integer counts, `sum(counts) != size`, or invalid `probs`.
pub fn dmultinom(
    counts: &[f64],
    size_opt: Option<f64>,
    probs: &[f64],
    scale: ProbScale,
) -> RookResult<f64> {
    if [counts.is_empty(), counts.len() != probs.len()]
        .into_iter()
        .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "multinom",
            detail: "x and prob must have equal non-zero lengths".to_owned(),
        });
    }
    if counts.iter().any(|&c| !is_non_neg_int(c)) {
        return Err(RookError::DistributionDomainError {
            distribution: "multinom",
            detail: "x must contain finite non-negative integers".to_owned(),
        });
    }
    let total_p = validate_multinom_probs(probs)?;
    let sum_counts: f64 = counts.iter().copied().sum();
    if let Some(sz) = size_opt
        && [!is_non_neg_int(sz), (sz - sum_counts).abs() != 0.0]
            .into_iter()
            .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "multinom",
            detail: format!("sum(x) = {sum_counts} must equal size = {sz}"),
        });
    }
    let mut log_d = lgamma_fn(sum_counts + 1.0);
    for (&c, &w) in counts.iter().zip(probs.iter()) {
        let p = w / total_p;
        if c > 0.0 {
            if p == 0.0 {
                return Ok(zero_density(scale));
            }
            log_d += c.mul_add(p.ln(), -lgamma_fn(c + 1.0));
        }
    }
    Ok(scale.project_from_log_density(log_d))
}

/// Draws `n_draws` independent `Multinomial(size, probs)` column vectors (`k x n_draws` column-major).
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `n_draws` - Number of independent multinomial draws (`ncol`).
/// * `size` - Non-negative integer trial count per draw.
/// * `probs` - Unnormalized non-negative category weights (`nrow >= 1`, `sum > 0`).
///
/// # Returns
/// Column-major `Vec<RInteger>` of length `probs.len() * n_draws`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] (`E1202`) on invalid `probs` or `size`.
pub fn rmultinom(
    rng: &mut SessionRng,
    n_draws: usize,
    size: usize,
    probs: &[f64],
) -> RookResult<Vec<RInteger>> {
    let total_p = validate_multinom_probs(probs)?;
    let k = probs.len();
    let mut out = Vec::with_capacity(k.saturating_mul(n_draws));
    let size_f = u64_to_f64_exact_53(u64::try_from(size).unwrap_or(0));
    for _ in 0..n_draws {
        let mut n_rem = size_f;
        let mut p_rem = total_p;
        for (idx, &w) in probs.iter().enumerate() {
            let drawn = if [n_rem <= 0.0, w <= 0.0].into_iter().any(|b| b) {
                0.0
            } else if [idx.saturating_add(1) == k, w >= p_rem]
                .into_iter()
                .any(|b| b)
            {
                n_rem
            } else {
                rbinom(rng, n_rem, (w / p_rem).clamp(0.0, 1.0))
            };
            n_rem = (n_rem - drawn).max(0.0);
            p_rem = (p_rem - w).max(0.0);
            let int_c = format!("{drawn:.0}").parse::<i32>().unwrap_or(0);
            out.push(RInteger::from_raw_abi(int_c));
        }
    }
    Ok(out)
}

/// Validates multinomial probability weights, returning their positive sum.
///
/// # Arguments
/// * `probs` - Candidate weight slice.
///
/// # Returns
/// Positive sum of `probs`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `probs` is empty, has negative/non-finite
/// entries, or sums to `0`.
fn validate_multinom_probs(probs: &[f64]) -> RookResult<f64> {
    let invalid = probs
        .iter()
        .any(|&w| [!w.is_finite(), w < 0.0].into_iter().any(|b| b));
    if [probs.is_empty(), invalid].into_iter().any(|b| b) {
        return Err(RookError::DistributionDomainError {
            distribution: "multinom",
            detail: "probabilities must be finite and non-negative".to_owned(),
        });
    }
    let sum: f64 = probs.iter().copied().sum();
    if sum <= 0.0 {
        return Err(RookError::DistributionDomainError {
            distribution: "multinom",
            detail: "at least one probability must be positive".to_owned(),
        });
    }
    Ok(sum)
}

// ============================================================================
// 19. Wilcoxon Rank-Sum / Mann-Whitney U (`dwilcox`, `pwilcox`, `qwilcox`, `rwilcox`)
// ============================================================================

/// Computes the exact Mann-Whitney partition count table `counts[0..=m*n]` for `m * n <= 2_500`.
///
/// Uses the Gaussian `q`-binomial recurrence `c(u; i, j) = c(u; i, j - 1) + c(u - j; i - 1, j)`.
///
/// # Arguments
/// * `m` - First sample size (`>= 1`).
/// * `n` - Second sample size (`>= 1`).
///
/// # Returns
/// Normalized PMF vector over `u = 0 ..= m * n`.
#[must_use]
fn wilcox_exact_pmf(m: usize, n: usize) -> Vec<f64> {
    let max_u = m.saturating_mul(n);
    let cols = max_u.saturating_add(1);
    let mut table = vec![0.0_f64; (m.saturating_add(1)).saturating_mul(cols)];
    for i in 0..=m {
        let _ = table
            .get_mut(i.saturating_mul(cols))
            .map(|s| core::mem::replace(s, 1.0));
    }
    for j in 1..=n {
        for i in 1..=m {
            let limit = i.saturating_mul(j);
            let row_base = i.saturating_mul(cols);
            let prev_base = i.saturating_sub(1).saturating_mul(cols);
            for u in j..=limit {
                let from_prev_i = table
                    .get(prev_base.saturating_add(u.saturating_sub(j)))
                    .copied()
                    .unwrap_or(0.0);
                let cur = table
                    .get(row_base.saturating_add(u))
                    .copied()
                    .unwrap_or(0.0);
                let _ = table
                    .get_mut(row_base.saturating_add(u))
                    .map(|s| core::mem::replace(s, cur + from_prev_i));
            }
        }
    }
    let final_base = m.saturating_mul(cols);
    let slice = table
        .get(final_base..final_base.saturating_add(cols))
        .unwrap_or(&[]);
    let total: f64 = slice.iter().copied().sum();
    slice.iter().map(|&c| c / total).collect()
}

/// Evaluates Wilcoxon rank-sum PMF `dwilcox(x, m, n, log)`.
///
/// # Arguments
/// * `x` - Mann-Whitney `U` statistic.
/// * `m_f` - Positive integer sample size `m`.
/// * `n_f` - Positive integer sample size `n`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Wilcoxon rank-sum mass or log-mass.
#[must_use]
pub fn dwilcox(x: f64, m_f: f64, n_f: f64, scale: ProbScale) -> f64 {
    let m_r = m_f.round();
    let n_r = n_f.round();
    if [
        x.is_nan(),
        !m_r.is_finite(),
        !n_r.is_finite(),
        m_r <= 0.0,
        n_r <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let max_u = m_r * n_r;
    if [!is_non_neg_int(x), x > max_u].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    if max_u <= 2_500.0 {
        let m = format!("{m_r:.0}").parse::<usize>().unwrap_or(1);
        let n = format!("{n_r:.0}").parse::<usize>().unwrap_or(1);
        let idx = format!("{x:.0}").parse::<usize>().unwrap_or(0);
        let pmf = wilcox_exact_pmf(m, n);
        let p = pmf.get(idx).copied().unwrap_or(0.0);
        return match scale {
            ProbScale::Linear => p,
            ProbScale::Log => p.ln(),
        };
    }
    let mean = 0.5 * max_u;
    let sd = (max_u * (m_r + n_r + 1.0) / 12.0).sqrt();
    dnorm(x, mean, sd, scale)
}

/// Evaluates Wilcoxon rank-sum CDF `pwilcox(q, m, n, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile `U` statistic.
/// * `m_f` - Positive integer sample size `m`.
/// * `n_f` - Positive integer sample size `n`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Wilcoxon rank-sum tail probability or log-probability.
#[must_use]
pub fn pwilcox(q: f64, m_f: f64, n_f: f64, tail: TailSide, scale: ProbScale) -> f64 {
    let m_r = m_f.round();
    let n_r = n_f.round();
    if [
        q.is_nan(),
        !m_r.is_finite(),
        !n_r.is_finite(),
        m_r <= 0.0,
        n_r <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let k = q.floor();
    let max_u = m_r * n_r;
    if k < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if k >= max_u {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if max_u <= 2_500.0 {
        let m = format!("{m_r:.0}").parse::<usize>().unwrap_or(1);
        let n = format!("{n_r:.0}").parse::<usize>().unwrap_or(1);
        let idx = format!("{k:.0}").parse::<usize>().unwrap_or(0);
        let pmf = wilcox_exact_pmf(m, n);
        let lower: f64 = pmf.get(..=idx).unwrap_or(&[]).iter().copied().sum();
        let upper: f64 = pmf
            .get(idx.saturating_add(1)..)
            .unwrap_or(&[])
            .iter()
            .copied()
            .sum();
        let cl = lower.clamp(0.0, 1.0);
        let cu = upper.clamp(0.0, 1.0);
        return project_tail_prob(cl, cu, cl.ln(), cu.ln(), tail, scale);
    }
    let mean = 0.5 * max_u;
    let sd = (max_u * (m_r + n_r + 1.0) / 12.0).sqrt();
    pnorm(k + 0.5, mean, sd, tail, scale)
}

/// Evaluates Wilcoxon rank-sum quantile `qwilcox(p, m, n, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `m_f` - Positive integer sample size `m`.
/// * `n_f` - Positive integer sample size `n`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Wilcoxon rank-sum integer quantile in `0..=(m * n)`.
#[must_use]
pub fn qwilcox(p: f64, m_f: f64, n_f: f64, tail: TailSide, scale: ProbScale) -> f64 {
    let m_r = m_f.round();
    let n_r = n_f.round();
    if [
        p.is_nan(),
        !m_r.is_finite(),
        !n_r.is_finite(),
        m_r <= 0.0,
        n_r <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, _)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    let max_u = m_r * n_r;
    invert_discrete_cdf(lower_p, 0.0, Some(max_u), 0.5 * max_u, &|k| {
        pwilcox(k, m_r, n_r, TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a Wilcoxon rank-sum variate `rwilcox(m, n)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `m_f` - Positive integer sample size `m`.
/// * `n_f` - Positive integer sample size `n`.
///
/// # Returns
/// Sampled Mann-Whitney `U` statistic.
pub fn rwilcox(rng: &mut SessionRng, m_f: f64, n_f: f64) -> f64 {
    let m_r = m_f.round();
    let n_r = n_f.round();
    if [!m_r.is_finite(), !n_r.is_finite(), m_r <= 0.0, n_r <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    if m_r + n_r > 10_000.0 {
        return qwilcox(
            rng.next_unit_open_f64(),
            m_r,
            n_r,
            TailSide::Lower,
            ProbScale::Linear,
        );
    }
    let m = format!("{m_r:.0}").parse::<usize>().unwrap_or(1);
    let total = format!("{:.0}", m_r + n_r).parse::<usize>().unwrap_or(2);
    let ranks = rng
        .sample_int_1based(total, m, false, None, None)
        .unwrap_or_default();
    let rank_sum: usize = ranks.into_iter().sum();
    let sum_f = u64_to_f64_exact_53(u64::try_from(rank_sum).unwrap_or(0));
    (0.5 * m_r).mul_add(-(m_r + 1.0), sum_f)
}

// ============================================================================
// 20. Wilcoxon Signed-Rank (`dsignrank`, `psignrank`, `qsignrank`, `rsignrank`)
// ============================================================================

/// Computes the exact Wilcoxon signed-rank PMF over `w = 0 ..= n*(n+1)/2` for `n <= 120`.
///
/// # Arguments
/// * `n` - Sample size (`>= 1`, `<= 120`).
///
/// # Returns
/// Normalized PMF vector over `0 ..= n*(n+1)/2`.
#[must_use]
fn signrank_exact_pmf(n: usize) -> Vec<f64> {
    let max_w = n.saturating_mul(n.saturating_add(1)) >> 1;
    let mut dp = vec![0.0_f64; max_w.saturating_add(1)];
    let _ = dp.get_mut(0).map(|s| core::mem::replace(s, 1.0));
    let mut cur_max = 0_usize;
    for rank in 1..=n {
        cur_max = cur_max.saturating_add(rank);
        for w in (rank..=cur_max).rev() {
            let prev = dp.get(w.saturating_sub(rank)).copied().unwrap_or(0.0);
            let cur = dp.get(w).copied().unwrap_or(0.0);
            let _ = dp
                .get_mut(w)
                .map(|s| core::mem::replace(s, f64::midpoint(cur, prev)));
        }
        for w in 0..rank {
            let cur = dp.get(w).copied().unwrap_or(0.0);
            let _ = dp.get_mut(w).map(|s| core::mem::replace(s, 0.5 * cur));
        }
    }
    dp
}

/// Evaluates Wilcoxon signed-rank PMF `dsignrank(x, n, log)`.
///
/// # Arguments
/// * `x` - Signed-rank `W+` statistic.
/// * `n_f` - Positive integer sample size `n`.
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Signed-rank mass or log-mass.
#[must_use]
pub fn dsignrank(x: f64, n_f: f64, scale: ProbScale) -> f64 {
    let n_r = n_f.round();
    if [x.is_nan(), !n_r.is_finite(), n_r <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let max_w = 0.5 * n_r * (n_r + 1.0);
    if [!is_non_neg_int(x), x > max_w].into_iter().any(|b| b) {
        return zero_density(scale);
    }
    if n_r <= 120.0 {
        let n = format!("{n_r:.0}").parse::<usize>().unwrap_or(1);
        let idx = format!("{x:.0}").parse::<usize>().unwrap_or(0);
        let pmf = signrank_exact_pmf(n);
        let p = pmf.get(idx).copied().unwrap_or(0.0);
        return match scale {
            ProbScale::Linear => p,
            ProbScale::Log => p.ln(),
        };
    }
    let mean = 0.25 * n_r * (n_r + 1.0);
    let sd = (n_r * (n_r + 1.0) * 2.0_f64.mul_add(n_r, 1.0) / 24.0).sqrt();
    dnorm(x, mean, sd, scale)
}

/// Evaluates Wilcoxon signed-rank CDF `psignrank(q, n, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Quantile `W+` statistic.
/// * `n_f` - Positive integer sample size `n`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Signed-rank tail probability or log-probability.
#[must_use]
pub fn psignrank(q: f64, n_f: f64, tail: TailSide, scale: ProbScale) -> f64 {
    let n_r = n_f.round();
    if [q.is_nan(), !n_r.is_finite(), n_r <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let k = q.floor();
    let max_w = 0.5 * n_r * (n_r + 1.0);
    if k < 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if k >= max_w {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    if n_r <= 120.0 {
        let n = format!("{n_r:.0}").parse::<usize>().unwrap_or(1);
        let idx = format!("{k:.0}").parse::<usize>().unwrap_or(0);
        let pmf = signrank_exact_pmf(n);
        let lower: f64 = pmf.get(..=idx).unwrap_or(&[]).iter().copied().sum();
        let upper: f64 = pmf
            .get(idx.saturating_add(1)..)
            .unwrap_or(&[])
            .iter()
            .copied()
            .sum();
        let cl = lower.clamp(0.0, 1.0);
        let cu = upper.clamp(0.0, 1.0);
        return project_tail_prob(cl, cu, cl.ln(), cu.ln(), tail, scale);
    }
    let mean = 0.25 * n_r * (n_r + 1.0);
    let sd = (n_r * (n_r + 1.0) * 2.0_f64.mul_add(n_r, 1.0) / 24.0).sqrt();
    pnorm(k + 0.5, mean, sd, tail, scale)
}

/// Evaluates Wilcoxon signed-rank quantile `qsignrank(p, n, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `n_f` - Positive integer sample size `n`.
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Signed-rank integer quantile in `0..=n*(n+1)/2`.
#[must_use]
pub fn qsignrank(p: f64, n_f: f64, tail: TailSide, scale: ProbScale) -> f64 {
    let n_r = n_f.round();
    if [p.is_nan(), !n_r.is_finite(), n_r <= 0.0]
        .into_iter()
        .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, _)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    let max_w = 0.5 * n_r * (n_r + 1.0);
    invert_discrete_cdf(lower_p, 0.0, Some(max_w), 0.5 * max_w, &|k| {
        psignrank(k, n_r, TailSide::Lower, ProbScale::Linear)
    })
}

/// Draws a Wilcoxon signed-rank variate `rsignrank(n)`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `n_f` - Positive integer sample size `n`.
///
/// # Returns
/// Sampled signed-rank `W+` statistic.
pub fn rsignrank(rng: &mut SessionRng, n_f: f64) -> f64 {
    let n_r = n_f.round();
    if [!n_r.is_finite(), n_r <= 0.0].into_iter().any(|b| b) {
        return f64::NAN;
    }
    let n = format!("{n_r:.0}").parse::<usize>().unwrap_or(0);
    let mut sum = 0_usize;
    for rank in 1..=n {
        if (rng.next_u64() & 1) == 1 {
            sum = sum.saturating_add(rank);
        }
    }
    u64_to_f64_exact_53(u64::try_from(sum).unwrap_or(0))
}

// ============================================================================
// 21. Tukey Studentized Range (`ptukey`, `qtukey`) & `p.adjust`
// ============================================================================

/// Evaluates the normal range distribution `H(w; k) = P(max_{1..k} Z_i - min_{1..k} Z_i <= w)`
/// via 16-point Gauss-Legendre quadrature over `[-8, 8]`.
///
/// # Arguments
/// * `w` - Non-negative normal range threshold.
/// * `nmeans` - Group count `k >= 2.0`.
///
/// # Returns
/// Probability in `[0, 1]`.
#[must_use]
fn normal_range_cdf(w: f64, nmeans: f64) -> f64 {
    if w > 24.0 {
        return 1.0;
    }
    let half_panel = 3.0_f64;
    let mut integral = 0.0_f64;
    for center in [-3.0_f64, 3.0_f64] {
        for (&node, &weight) in GL16_NODES.iter().zip(GL16_WEIGHTS.iter()) {
            let z = half_panel.mul_add(node, center);
            let phi_z = dnorm(z, 0.0, 1.0, ProbScale::Linear);
            let diff_cdf = (std_normal_cdf(z + w, TailSide::Lower, ProbScale::Linear)
                - std_normal_cdf(z, TailSide::Lower, ProbScale::Linear))
            .clamp(0.0, 1.0);
            integral = weight.mul_add(phi_z * diff_cdf.powf(nmeans - 1.0), integral);
        }
    }
    (half_panel * nmeans * integral).clamp(0.0, 1.0)
}

/// Evaluates Studentized range CDF `ptukey(q, nmeans, df, nranges, lower.tail, log.p)`.
///
/// # Arguments
/// * `q` - Studentized range threshold.
/// * `nmeans` - Number of means per range (`>= 2`).
/// * `df` - Residual degrees of freedom (`> 0`, may be `+Inf`).
/// * `nranges` - Number of independent ranges (`>= 1`).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Studentized range tail probability or log-probability.
#[must_use]
pub fn ptukey(q: f64, nmeans: f64, df: f64, nranges: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        q.is_nan(),
        !nmeans.is_finite(),
        df.is_nan(),
        !nranges.is_finite(),
        nmeans < 2.0,
        df <= 0.0,
        nranges < 1.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    if q <= 0.0 {
        return project_tail_prob(0.0, 1.0, f64::NEG_INFINITY, 0.0, tail, scale);
    }
    if !q.is_finite() {
        return project_tail_prob(1.0, 0.0, 0.0, f64::NEG_INFINITY, tail, scale);
    }
    let lower = if [!df.is_finite(), df > 25_000.0].into_iter().any(|b| b) {
        normal_range_cdf(q, nmeans).powf(nranges)
    } else {
        // Integrate `[H(q * s; nmeans)]^nranges` against `s = sqrt(chi^2_df / df)` over quantile `[0, 1]`.
        let mut acc = 0.0_f64;
        for (&node, &weight) in GL16_NODES.iter().zip(GL16_WEIGHTS.iter()) {
            let u_prob = 0.5_f64.mul_add(node, 0.5);
            let chi_val = qgamma_reg(u_prob, 0.5 * df, TailSide::Lower, ProbScale::Linear) * 2.0;
            let s_scale = (chi_val / df).sqrt();
            let h_val = normal_range_cdf(q * s_scale, nmeans).powf(nranges);
            acc = weight.mul_add(h_val, acc);
        }
        (0.5 * acc).clamp(0.0, 1.0)
    };
    let upper = (1.0 - lower).clamp(0.0, 1.0);
    project_tail_prob(lower, upper, lower.ln(), upper.ln(), tail, scale)
}

/// Evaluates Studentized range quantile `qtukey(p, nmeans, df, nranges, lower.tail, log.p)`.
///
/// # Arguments
/// * `p` - Probability or log-probability.
/// * `nmeans` - Number of means (`>= 2`).
/// * `df` - Degrees of freedom (`> 0`).
/// * `nranges` - Number of ranges (`>= 1`).
/// * `tail` - [`TailSide`].
/// * `scale` - [`ProbScale`].
///
/// # Returns
/// Studentized range quantile `>= 0`.
#[must_use]
pub fn qtukey(p: f64, nmeans: f64, df: f64, nranges: f64, tail: TailSide, scale: ProbScale) -> f64 {
    if [
        p.is_nan(),
        !nmeans.is_finite(),
        df.is_nan(),
        !nranges.is_finite(),
        nmeans < 2.0,
        df <= 0.0,
        nranges < 1.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return f64::NAN;
    }
    let Some((lower_p, upper_p)) = extract_target_prob(p, tail, scale) else {
        return f64::NAN;
    };
    if lower_p == 0.0 {
        return 0.0;
    }
    if upper_p == 0.0 {
        return f64::INFINITY;
    }
    invert_monotone_continuous_cdf(lower_p, 0.0, f64::INFINITY, 3.0, &|q| {
        ptukey(q, nmeans, df, nranges, TailSide::Lower, ProbScale::Linear)
    })
}

/// Standard R `p.adjust` multiple-comparison adjustment methods (`p.adjust.methods`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PAdjustMethod {
    /// Holm (1979) step-down FWER adjustment (`"holm"`).
    Holm,
    /// Hochberg (1988) step-up FWER adjustment (`"hochberg"`).
    Hochberg,
    /// Hommel (1988) / Wright (1992) closed-testing FWER adjustment (`"hommel"`).
    Hommel,
    /// Bonferroni single-step FWER adjustment (`"bonferroni"`).
    Bonferroni,
    /// Benjamini & Hochberg (1995) false discovery rate (`"BH"` / `"fdr"`).
    Bh,
    /// Benjamini & Yekutieli (2001) dependent-test FDR (`"BY"`).
    By,
    /// Identity pass-through (`"none"`).
    None,
}

impl PAdjustMethod {
    /// Canonical list of `p.adjust.methods` reported by R 4.6.
    pub const ALL_R_NAMES: [&'static str; 8] = [
        "holm",
        "hochberg",
        "hommel",
        "bonferroni",
        "BH",
        "BY",
        "fdr",
        "none",
    ];

    /// Parses an R `method` string into a [`PAdjustMethod`].
    ///
    /// # Arguments
    /// * `label` - Method identifier (`"holm"`, `"BH"`, `"fdr"`, `"bonferroni"`, etc.).
    ///
    /// # Returns
    /// Parsed [`PAdjustMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unrecognized method names.
    pub fn from_r_str(label: &str) -> RookResult<Self> {
        match label {
            "holm" => Ok(Self::Holm),
            "hochberg" => Ok(Self::Hochberg),
            "hommel" => Ok(Self::Hommel),
            "bonferroni" => Ok(Self::Bonferroni),
            "BH" | "fdr" => Ok(Self::Bh),
            "BY" => Ok(Self::By),
            "none" => Ok(Self::None),
            other => Err(RookError::Runtime {
                message: format!("invalid p.adjust 'method' argument '{other}'"),
                span: None,
            }),
        }
    }
}

/// Adjusts a slice of [`RDouble`] `p`-values for multiple comparisons (`p.adjust(p, method, n)`),
/// preserving `NA`/`NaN` positions untouched.
///
/// # Arguments
/// * `p_vals` - Input `p`-value slice (`NA`/`NaN` entries are skipped during ranking and preserved).
/// * `method` - Selected [`PAdjustMethod`].
/// * `n_total` - Total number of comparisons (`>= non_na_count`).
///
/// # Returns
/// Adjusted [`RDouble`] vector clamped to `[0, 1]` on finite elements.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `n_total < non_na_count`.
pub fn p_adjust(
    p_vals: &[RDouble],
    method: PAdjustMethod,
    n_total: usize,
) -> RookResult<Vec<RDouble>> {
    let mut valid: Vec<(usize, f64)> = Vec::new();
    for (idx, &d) in p_vals.iter().enumerate() {
        if !d.is_na_or_nan() {
            valid.push((idx, d.to_f64()));
        }
    }
    let m = valid.len();
    if n_total < m {
        return Err(RookError::Runtime {
            message: "n >= length(p) is required in p.adjust".to_owned(),
            span: None,
        });
    }
    if m == 0 {
        return Ok(p_vals.to_vec());
    }
    let adj_valid = adjust_finite_p(&valid, method, n_total);
    let mut out = p_vals.to_vec();
    for ((orig_idx, _), adj) in valid.into_iter().zip(adj_valid) {
        let _ = out
            .get_mut(orig_idx)
            .map(|slot| core::mem::replace(slot, RDouble::from_f64(adj.clamp(0.0, 1.0))));
    }
    Ok(out)
}

/// Computes adjusted `p`-values for the non-`NA` `(orig_idx, p)` slice of length `m >= 1`.
///
/// # Arguments
/// * `valid` - Non-`NA` `(orig_idx, p)` pairs.
/// * `method` - Selected [`PAdjustMethod`].
/// * `n_total` - Total comparison count (`>= valid.len()`).
///
/// # Returns
/// Adjusted `f64` vector aligned with `valid`.
#[must_use]
fn adjust_finite_p(valid: &[(usize, f64)], method: PAdjustMethod, n_total: usize) -> Vec<f64> {
    let m = valid.len();
    let n_f = u64_to_f64_exact_53(u64::try_from(n_total).unwrap_or(1));
    match method {
        PAdjustMethod::None => valid.iter().map(|&(_, p)| p).collect(),
        PAdjustMethod::Bonferroni => valid.iter().map(|&(_, p)| p * n_f).collect(),
        PAdjustMethod::Holm => {
            let order = sorted_p_order(valid, false);
            let mut running_max = 0.0_f64;
            let mut res = vec![0.0_f64; m];
            for (rank, &pos) in order.iter().enumerate() {
                let p = valid.get(pos).map_or(0.0, |&(_, v)| v);
                let mult =
                    u64_to_f64_exact_53(u64::try_from(n_total.saturating_sub(rank)).unwrap_or(1));
                running_max = running_max.max(p * mult);
                let _ = res.get_mut(pos).map(|s| core::mem::replace(s, running_max));
            }
            res
        }
        PAdjustMethod::Hochberg => {
            let order = sorted_p_order(valid, true);
            let mut running_min = 1.0_f64;
            let mut res = vec![0.0_f64; m];
            for (rev_idx, &pos) in order.iter().enumerate() {
                let p = valid.get(pos).map_or(0.0, |&(_, v)| v);
                let mult = u64_to_f64_exact_53(
                    u64::try_from(
                        n_total
                            .saturating_sub(m)
                            .saturating_add(rev_idx)
                            .saturating_add(1),
                    )
                    .unwrap_or(1),
                );
                running_min = running_min.min(p * mult);
                let _ = res.get_mut(pos).map(|s| core::mem::replace(s, running_min));
            }
            res
        }
        PAdjustMethod::Bh | PAdjustMethod::By => {
            let harmonic = if method == PAdjustMethod::By {
                (1..=n_total)
                    .map(|k| 1.0 / u64_to_f64_exact_53(u64::try_from(k).unwrap_or(1)))
                    .sum::<f64>()
            } else {
                1.0
            };
            let order = sorted_p_order(valid, true);
            let mut running_min = 1.0_f64;
            let mut res = vec![0.0_f64; m];
            for (rev_idx, &pos) in order.iter().enumerate() {
                let p = valid.get(pos).map_or(0.0, |&(_, v)| v);
                let rank_1 = m.saturating_sub(rev_idx);
                let rank_f = u64_to_f64_exact_53(u64::try_from(rank_1).unwrap_or(1));
                running_min = running_min.min(p * (n_f * harmonic / rank_f));
                let _ = res.get_mut(pos).map(|s| core::mem::replace(s, running_min));
            }
            res
        }
        PAdjustMethod::Hommel => adjust_hommel(valid, n_total),
    }
}

/// Wright's (1992) clean-room `O(n^2)` Hommel closed-testing adjustment (`p.adjust(..., "hommel")`).
///
/// # Arguments
/// * `valid` - Non-`NA` `(orig_idx, p)` pairs.
/// * `n_total` - Total comparison count (`>= valid.len()`).
///
/// # Returns
/// Hommel-adjusted `f64` vector aligned with `valid`.
#[must_use]
fn adjust_hommel(valid: &[(usize, f64)], n_total: usize) -> Vec<f64> {
    let m = valid.len();
    // Pad with `n_total - m` synthetic `1.0` values as in R's `p.adjust(..., n = n_total)` Hommel rule.
    let mut padded: Vec<f64> = valid.iter().map(|&(_, p)| p).collect();
    padded.resize(n_total, 1.0);
    let mut order: Vec<usize> = (0..n_total).collect();
    order.sort_by(|&a, &b| {
        let pa = padded.get(a).copied().unwrap_or(1.0);
        let pb = padded.get(b).copied().unwrap_or(1.0);
        pa.total_cmp(&pb)
    });
    let sorted_p: Vec<f64> = order
        .iter()
        .map(|&idx| padded.get(idx).copied().unwrap_or(1.0))
        .collect();
    let n_f = u64_to_f64_exact_53(u64::try_from(n_total).unwrap_or(1));
    let mut q_min = f64::INFINITY;
    for (idx, &sp) in sorted_p.iter().enumerate() {
        let rank_f = u64_to_f64_exact_53(u64::try_from(idx.saturating_add(1)).unwrap_or(1));
        q_min = q_min.min(n_f * sp / rank_f);
    }
    let mut pa = vec![q_min; n_total];
    let mut q = vec![q_min; n_total];
    for j in (2..n_total).rev() {
        let j_f = u64_to_f64_exact_53(u64::try_from(j).unwrap_or(2));
        let split = n_total.saturating_sub(j).saturating_add(1);
        let mut cmin = f64::INFINITY;
        for i2 in 2..=j {
            let pos = n_total
                .saturating_sub(j)
                .saturating_add(i2)
                .saturating_sub(1);
            let p_val = sorted_p.get(pos).copied().unwrap_or(1.0);
            let i2_f = u64_to_f64_exact_53(u64::try_from(i2).unwrap_or(2));
            cmin = cmin.min(j_f * p_val / i2_f);
        }
        for idx in 0..split {
            let sp = sorted_p.get(idx).copied().unwrap_or(1.0);
            let val = (j_f * sp).min(cmin);
            let _ = q.get_mut(idx).map(|s| core::mem::replace(s, val));
        }
        for idx in split..n_total {
            let prev_q = q.get(split.saturating_sub(1)).copied().unwrap_or(cmin);
            let _ = q.get_mut(idx).map(|s| core::mem::replace(s, prev_q));
        }
        for idx in 0..n_total {
            let cur_pa = pa.get(idx).copied().unwrap_or(0.0);
            let cur_q = q.get(idx).copied().unwrap_or(0.0);
            let _ = pa
                .get_mut(idx)
                .map(|s| core::mem::replace(s, cur_pa.max(cur_q)));
        }
    }
    let mut unsort = vec![0.0_f64; n_total];
    for (rank, &orig_pos) in order.iter().enumerate() {
        let adj_v = pa.get(rank).copied().unwrap_or(0.0);
        let base_p = padded.get(orig_pos).copied().unwrap_or(0.0);
        let _ = unsort
            .get_mut(orig_pos)
            .map(|s| core::mem::replace(s, adj_v.max(base_p)));
    }
    unsort.truncate(m);
    unsort
}

/// Returns index permutation sorting `valid` in ascending or descending `p`-value order.
///
/// # Arguments
/// * `valid` - `(orig_idx, p)` slice.
/// * `descending` - `true` for descending order, `false` for ascending order.
///
/// # Returns
/// Sorted index vector into `valid`.
#[must_use]
fn sorted_p_order(valid: &[(usize, f64)], descending: bool) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..valid.len()).collect();
    idx.sort_by(|&a, &b| {
        let pa = valid.get(a).map_or(0.0, |&(_, v)| v);
        let pb = valid.get(b).map_or(0.0, |&(_, v)| v);
        if descending {
            pb.total_cmp(&pa)
        } else {
            pa.total_cmp(&pb)
        }
    });
    idx
}
