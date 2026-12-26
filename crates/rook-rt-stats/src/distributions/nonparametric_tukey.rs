// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Student's `t`, Wilcoxon rank-sum/signed-rank (`wilcox`, `signrank`), and Tukey Studentized range.

use super::{
    LN_HALF, dnorm, invert_discrete_cdf, invert_monotone_continuous_cdf, is_non_neg_int, pnorm,
    qnorm, rchisq, std_normal_cdf, zero_density,
};
use crate::rng::{SessionRng, u64_to_f64_exact_53};
use crate::special_math::{
    extract_target_prob, lgamma_fn, pbeta_reg, project_tail_prob, qbeta_reg, qgamma_reg,
};
use rook_core::{ProbScale, TailSide};

/// `sqrt(2 / pi)` prefactor used in Lenth's `AS 243` odd-Poisson weights.
const INV_SQRT_2_OVER_PI: f64 = 0.797_884_560_802_865_4;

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

/// Evaluates non-central Student's `t` CDF via Lenth's (1989) `Algorithm AS 243` series.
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

/// Evaluates the normal range CDF `H(w; k) = P(max_{1..k} Z_i - min_{1..k} Z_i <= w)`.
///
/// Integrates via 16-point Gauss-Legendre quadrature over two panels covering `[-6, 6]`.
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
