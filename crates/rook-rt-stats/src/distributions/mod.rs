// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room probability distribution families (`d/p/q/r`), Tukey Studentized range, and `p.adjust`.
//!
//! Implements all 20 standard R 4.6 continuous and discrete probability distribution families
//! (`norm`, `unif`, `exp`, `gamma`, `chisq`, `t`, `f`, `beta`, `lnorm`, `weibull`, `cauchy`,
//! `logis`, `binom`, `pois`, `geom`, `hyper`, `nbinom`, `multinom`, `wilcox`, `signrank`),
//! including non-central `ncp` variants, `ptukey`/`qtukey`, and all 8 `p.adjust` multiple-testing
//! corrections using `ProbScale` and `TailSide`.

/// Core continuous `d/p/q/r` families: `norm`, `unif`, `exp`, `lnorm`, `weibull`, `cauchy`, `logis`.
///
mod continuous_core;
/// Count discrete `d/p/q/r` families: `binom`, `pois`, `geom`, `nbinom`, and `hyper`.
///
mod discrete;
/// Gamma, Beta, Chi-Squared, and Snedecor `F` central and non-central `d/p/q/r` families.
///
mod gamma_beta_chi;
/// Student's `t`, Wilcoxon rank-sum/signed-rank (`wilcox`, `signrank`), and Tukey Studentized range.
///
mod nonparametric_tukey;

pub use continuous_core::{
    dcauchy, dexp, dlnorm, dlogis, dnorm, dunif, dweibull, pcauchy, pexp, plnorm, plogis, pnorm,
    punif, pweibull, qcauchy, qexp, qlnorm, qlogis, qnorm, qunif, qweibull, rcauchy, rexp, rlnorm,
    rlogis, rnorm, runif, rweibull,
};
pub use discrete::{
    dbinom, dgeom, dhyper, dnbinom, dpois, pbinom, pgeom, phyper, pnbinom, ppois, qbinom, qgeom,
    qhyper, qnbinom, qpois, rbinom, rgeom, rhyper, rnbinom, rpois,
};
pub use gamma_beta_chi::{
    dbeta, dchisq, df_dist, dgamma, pbeta, pchisq, pf_dist, pgamma, qbeta, qchisq, qf_dist, qgamma,
    rbeta, rchisq, rf_dist, rgamma,
};
pub use nonparametric_tukey::{
    dsignrank, dt_dist, dwilcox, psignrank, pt_dist, ptukey, pwilcox, qsignrank, qt_dist, qtukey,
    qwilcox, rsignrank, rt_dist, rwilcox,
};

use crate::rng::{SessionRng, u64_to_f64_exact_53};
use crate::special_math::{erfc_fn, erfcx_fn, lgamma_fn, project_tail_prob};
use rook_core::{ProbScale, RDouble, RInteger, TailSide};
use rook_error::{RookError, RookResult};

/// Half of `ln(2 * pi)`.
pub(super) const HALF_LN_2PI: f64 = 0.918_938_533_204_672_7;

/// `ln(0.5) = -ln(2)`.
pub(super) const LN_HALF: f64 = -core::f64::consts::LN_2;

/// Returns `0.0` for [`ProbScale::Linear`] or `-Inf` for [`ProbScale::Log`].
///
/// # Arguments
/// * `scale` - Requested [`ProbScale`].
///
/// # Returns
/// Zero density representation in `scale`.
#[must_use]
pub(super) const fn zero_density(scale: ProbScale) -> f64 {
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
pub(super) fn is_non_neg_int(x: f64) -> bool {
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
pub(super) fn invert_monotone_continuous_cdf(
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

/// Checks whether `p` represents exact tail probability `0` or `1` on `(-inf, +inf)`.
///
/// Avoids treating finite log-probabilities whose `exp(p)` underflows `f64` as `-inf`.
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
pub(super) fn unbounded_quantile_endpoint(p: f64, tail: TailSide, scale: ProbScale) -> Option<f64> {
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
pub(super) fn invert_discrete_cdf(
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

/// Marsaglia & Tsang (2000) unit-rate `Gamma(a, 1)` sampler for `shape_a >= 1.0`.
///
/// # Arguments
/// * `rng` - Active [`SessionRng`].
/// * `shape_a` - Shape `>= 1.0`.
///
/// # Returns
/// Unit-rate `Gamma(a, 1)` draw.
pub(super) fn rgamma_unit_ge1(rng: &mut SessionRng, shape_a: f64) -> f64 {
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

/// Standard R `p.adjust` multiple-comparison adjustment methods (`p.adjust.methods`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PAdjustMethod {
    /// Holm (1979) step-down `FWER` adjustment (`"holm"`).
    Holm,
    /// Hochberg (1988) step-up `FWER` adjustment (`"hochberg"`).
    Hochberg,
    /// Hommel (1988) / Wright (1992) closed-testing `FWER` adjustment (`"hommel"`).
    Hommel,
    /// Bonferroni single-step `FWER` adjustment (`"bonferroni"`).
    Bonferroni,
    /// Benjamini & Hochberg (1995) false discovery rate (`"BH"` / `"fdr"`).
    Bh,
    /// Benjamini & Yekutieli (2001) dependent-test `FDR` (`"BY"`).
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

/// Adjusts a slice of [`RDouble`] `p`-values for multiple comparisons (`p.adjust(p, method, n)`).
///
/// Preserves `NA`/`NaN` positions untouched while clamping finite adjusted values to `[0, 1]`.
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
