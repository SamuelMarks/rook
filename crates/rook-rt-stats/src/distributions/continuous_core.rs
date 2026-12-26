// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core continuous `d/p/q/r` families: `norm`, `unif`, `exp`, `lnorm`, `weibull`, `cauchy`, `logis`.

use super::{HALF_LN_2PI, LN_HALF, std_normal_cdf, unbounded_quantile_endpoint, zero_density};
use crate::rng::{SessionRng, inv_std_normal_wichura};
use crate::special_math::{extract_target_prob, project_tail_prob, tanpi_fn};
use core::cmp::Ordering;
use rook_core::{ProbScale, TailSide};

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

/// Evaluates exponential density `dexp(x, rate, log)`.
///
/// # Arguments
/// * `x` - Evaluation point.
/// * `rate` - Non-negative rate (`lambda > 0`; `rate <= 0` -> `NaN`).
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
