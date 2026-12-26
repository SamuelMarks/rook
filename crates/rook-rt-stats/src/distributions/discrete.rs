// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Count discrete `d/p/q/r` families: `binom`, `pois`, `geom`, `nbinom`, and `hyper`.

use super::{invert_discrete_cdf, is_non_neg_int, rbeta, rgamma, rgamma_unit_ge1, zero_density};
use crate::rng::{SessionRng, u64_to_f64_exact_53};
use crate::special_math::{
    extract_target_prob, lchoose_fn, lgamma_fn, pbeta_reg, pgamma_reg, project_tail_prob,
};
use rook_core::{ProbScale, TailSide};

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

/// Draws a binomial variate `rbinom(size, prob)`.
///
/// Uses direct Bernoulli trials for `size <= 32` and exact recursive Beta-order-statistic
/// splitting in `O(log size)` steps for large `size`.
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

/// Draws a Poisson variate `rpois(lambda)`.
///
/// Uses Knuth's exponential sum for `lambda < 16` and exact Gamma-waiting-time recursive
/// splitting in `O(log lambda)` for large `lambda`.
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

/// Evaluates hypergeometric PMF `dhyper(x, m, n, k, log)` (`m` white, `n` black, `k` drawn).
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

/// Draws a hypergeometric variate `rhyper(nn = m_white, m = n_black, k = k_draw)`.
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
