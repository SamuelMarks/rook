// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Gamma, Beta, Chi-Squared, and Snedecor `F` central and non-central `d/p/q/r` families.

use super::{invert_monotone_continuous_cdf, rgamma_unit_ge1, rpois, zero_density};
use crate::rng::SessionRng;
use crate::special_math::{
    extract_target_prob, lbeta_fn, lgamma_fn, pbeta_reg, pgamma_reg, project_tail_prob, qbeta_reg,
    qgamma_reg,
};
use core::cmp::Ordering;
use rook_core::{ProbScale, TailSide};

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

/// Draws a Gamma variate `rgamma(shape, rate)` via Marsaglia & Tsang's (2000) squeeze rejection.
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
