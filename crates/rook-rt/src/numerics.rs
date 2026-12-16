// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room descriptive statistics, `FFT`, quadrature, splines, and numerical optimization.
//!
//! Designed from published mathematical and numerical-analysis literature (`Hyndman & Fan 1996`,
//! `Cooley & Tukey 1965`, `Bluestein 1970`, `Brent 1973`, `Aberth 1973`, `Piessens et al. 1983`,
//! `Fritsch & Carlson 1980`, `Nelder & Mead 1965`, `Broyden-Fletcher-Goldfarb-Shanno 1970`,
//! `Byrd et al. 1995`, `Belisle 1992`) under `Apache-2.0 WITH LLVM-exception`.

use rook_core::{RComplex, RDouble};
use rook_error::{RookError, RookResult};

use crate::blocked_linalg::clean_room_blocked_solve;
use crate::linalg::DenseMatrix;
use crate::rng::{SessionRng, u64_to_f64_exact_53};
use crate::special_math::{cospi_fn, sinpi_fn};

/// Converts a `usize` count into `f64` without lossy `as` casts.
///
/// # Arguments
/// * `val` - Non-negative integer value.
///
/// # Returns
/// IEEE-754 `f64` representation.
#[inline]
#[must_use]
fn usize_to_f64(val: usize) -> f64 {
    u64_to_f64_exact_53(u64::try_from(val).unwrap_or(0))
}

/// Converts a non-negative integer-valued `f64` in `0..=usize::MAX` into `usize`.
///
/// # Arguments
/// * `val` - Non-negative finite `f64`.
///
/// # Returns
/// Rounded `usize` index.
#[inline]
#[must_use]
fn non_neg_f64_to_usize(val: f64) -> usize {
    format!("{:.0}", val.max(0.0)).parse::<usize>().unwrap_or(0)
}

// ============================================================================
// 1. Quantiles (All 9 Hyndman-Fan Types), Robust Summaries, Covariance, & Dist
// ============================================================================

/// Hyndman & Fan (1996) sample quantile definition (`type = 1..9` in R's `quantile()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum QuantileType {
    /// Type 1: inverse of empirical distribution function (discontinuous).
    Type1,
    /// Type 2: inverse empirical CDF with averaging at discontinuities.
    Type2,
    /// Type 3: nearest even order statistic (`SAS` definition).
    Type3,
    /// Type 4: linear interpolation of empirical CDF (`m = 0`).
    Type4,
    /// Type 5: piecewise linear midpoint (`Hazen`, `m = 0.5`).
    Type5,
    /// Type 6: `Weibull` / `SPSS` expectation (`m = p`).
    Type6,
    /// Type 7: R default (`S` mode-based, `m = 1 - p`).
    Type7,
    /// Type 8: median-unbiased (`m = (p + 1) / 3`).
    Type8,
    /// Type 9: normal-quantile approximately unbiased (`m = p / 4 + 3 / 8`).
    Type9,
}

impl QuantileType {
    /// Parses an integer `1..=9` into [`QuantileType`].
    ///
    /// # Arguments
    /// * `code` - Hyndman-Fan type number (`1..=9`).
    ///
    /// # Returns
    /// Corresponding [`QuantileType`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] (`E1202`) if `code` is outside `1..=9`.
    pub fn from_i32(code: i32) -> RookResult<Self> {
        match code {
            1 => Ok(Self::Type1),
            2 => Ok(Self::Type2),
            3 => Ok(Self::Type3),
            4 => Ok(Self::Type4),
            5 => Ok(Self::Type5),
            6 => Ok(Self::Type6),
            7 => Ok(Self::Type7),
            8 => Ok(Self::Type8),
            9 => Ok(Self::Type9),
            other => Err(RookError::DistributionDomainError {
                distribution: "quantile",
                detail: format!("'type' must be an integer between 1 and 9, got {other}"),
            }),
        }
    }
}

/// Filters or rejects `NA`/`NaN` entries according to `na_rm`, returning finite/infinite sorted `f64`s.
///
/// # Arguments
/// * `xs` - Input [`RDouble`] slice.
/// * `na_rm` - Whether to drop `NA`/`NaN` values (`false` errors when `err_on_na` is true).
/// * `err_on_na` - Whether `NA`/`NaN` with `na_rm == false` raises an error (as in `quantile`).
///
/// # Returns
/// `Ok(None)` when `NA` propagates (`!na_rm && !err_on_na`), or `Ok(Some(sorted_vec))`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] when `err_on_na && !na_rm` and `xs` contains `NA`/`NaN`.
fn collect_sorted_non_na(
    xs: &[RDouble],
    na_rm: bool,
    err_on_na: bool,
) -> RookResult<Option<Vec<f64>>> {
    let mut clean = Vec::with_capacity(xs.len());
    for &item in xs {
        if item.is_na_or_nan() {
            if !na_rm {
                if err_on_na {
                    return Err(RookError::DistributionDomainError {
                        distribution: "quantile",
                        detail: "missing values and NaN's not allowed if 'na.rm' is FALSE"
                            .to_owned(),
                    });
                }
                return Ok(None);
            }
        } else {
            clean.push(item.to_f64());
        }
    }
    clean.sort_by(f64::total_cmp);
    Ok(Some(clean))
}

/// Evaluates a single quantile on a non-empty sorted `f64` slice under `qtype`.
///
/// # Arguments
/// * `sorted` - Non-empty ascending `f64` slice.
/// * `prob` - Target probability in `[0.0, 1.0]`.
/// * `qtype` - [`QuantileType`] (`Type1`..`Type9`).
///
/// # Returns
/// Sample quantile value.
#[must_use]
fn eval_sorted_quantile(sorted: &[f64], prob: f64, qtype: QuantileType) -> f64 {
    let n = sorted.len();
    let n_f = usize_to_f64(n);
    let first = sorted.first().copied().unwrap_or(f64::NAN);
    let last = sorted.last().copied().unwrap_or(f64::NAN);
    match qtype {
        QuantileType::Type1 => {
            if prob <= 0.0 {
                return first;
            }
            let idx1 = (n_f * prob).ceil().clamp(1.0, n_f);
            let idx0 = non_neg_f64_to_usize(idx1).saturating_sub(1);
            sorted.get(idx0).copied().unwrap_or(last)
        }
        QuantileType::Type2 => {
            if prob <= 0.0 {
                return first;
            }
            if prob >= 1.0 {
                return last;
            }
            let np = n_f * prob;
            let j_f = np.floor();
            let g = np - j_f;
            let j_idx = non_neg_f64_to_usize(j_f);
            let right = sorted.get(j_idx).copied().unwrap_or(last);
            if g == 0.0 {
                let left = sorted
                    .get(j_idx.saturating_sub(1))
                    .copied()
                    .unwrap_or(first);
                f64::midpoint(left, right)
            } else {
                right
            }
        }
        QuantileType::Type3 => {
            let npm = n_f.mul_add(prob, -0.5);
            let j_f = npm.floor();
            let g = npm - j_f;
            let is_even = (j_f * 0.5).fract() == 0.0;
            let one_based = if [g == 0.0, is_even].into_iter().all(|b| b) {
                j_f
            } else {
                j_f + 1.0
            }
            .clamp(1.0, n_f);
            let idx0 = non_neg_f64_to_usize(one_based).saturating_sub(1);
            sorted.get(idx0).copied().unwrap_or(last)
        }
        QuantileType::Type4
        | QuantileType::Type5
        | QuantileType::Type6
        | QuantileType::Type7
        | QuantileType::Type8
        | QuantileType::Type9 => {
            let m_shift = match qtype {
                QuantileType::Type4 => 0.0,
                QuantileType::Type5 => 0.5,
                QuantileType::Type6 => prob,
                QuantileType::Type7 => 1.0 - prob,
                QuantileType::Type8 => (prob + 1.0) / 3.0,
                QuantileType::Type9
                | QuantileType::Type1
                | QuantileType::Type2
                | QuantileType::Type3 => 0.25_f64.mul_add(prob, 0.375),
            };
            let pos = n_f.mul_add(prob, m_shift);
            if pos <= 1.0 {
                return first;
            }
            if pos >= n_f {
                return last;
            }
            let j_f = pos.floor();
            let g = pos - j_f;
            let idx0 = non_neg_f64_to_usize(j_f).saturating_sub(1);
            let lo = sorted.get(idx0).copied().unwrap_or(first);
            let hi = sorted.get(idx0.saturating_add(1)).copied().unwrap_or(last);
            g.mul_add(hi - lo, lo)
        }
    }
}

/// Evaluates `quantile(x, probs, na.rm, type)` across all 9 Hyndman-Fan definitions.
///
/// # Arguments
/// * `xs` - Sample data slice.
/// * `probs` - Requested probabilities (`[0, 1]` or `NA_real_`).
/// * `na_rm` - Whether to discard `NA`/`NaN` values from `xs`.
/// * `qtype` - [`QuantileType`] (`Type1`..`Type9`).
///
/// # Returns
/// Vector of sample quantiles matching `probs.len()`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `!na_rm` with `NA` in `xs`, or if any finite
/// `prob` lies outside `[0, 1]`.
pub fn quantile_r(
    xs: &[RDouble],
    probs: &[RDouble],
    na_rm: bool,
    qtype: QuantileType,
) -> RookResult<Vec<RDouble>> {
    for &pr in probs {
        if !pr.is_na_or_nan() && !(0.0..=1.0).contains(&pr.to_f64()) {
            return Err(RookError::DistributionDomainError {
                distribution: "quantile",
                detail: "'probs' outside [0,1]".to_owned(),
            });
        }
    }
    let sorted = collect_sorted_non_na(xs, na_rm, true)?.unwrap_or_default();
    if sorted.is_empty() {
        return Ok(vec![RDouble::NA; probs.len()]);
    }
    let mut out = Vec::with_capacity(probs.len());
    for &pr in probs {
        if pr.is_na_or_nan() {
            out.push(RDouble::NA);
        } else {
            out.push(RDouble::from_f64(eval_sorted_quantile(
                &sorted,
                pr.to_f64(),
                qtype,
            )));
        }
    }
    Ok(out)
}

/// Evaluates `median(x, na.rm)`.
///
/// # Arguments
/// * `xs` - Sample slice.
/// * `na_rm` - Whether to ignore `NA`/`NaN` entries.
///
/// # Returns
/// Sample median (`NA_real_` on empty input or unremoved `NA`).
#[must_use]
pub fn median_r(xs: &[RDouble], na_rm: bool) -> RDouble {
    let Some(sorted) = collect_sorted_non_na(xs, na_rm, false).ok().flatten() else {
        return RDouble::NA;
    };
    if sorted.is_empty() {
        return RDouble::NA;
    }
    let mid = sorted.len() >> 1;
    if (sorted.len() & 1) == 1 {
        RDouble::from_f64(sorted.get(mid).copied().unwrap_or(f64::NAN))
    } else {
        let lo = sorted
            .get(mid.saturating_sub(1))
            .copied()
            .unwrap_or(f64::NAN);
        let hi = sorted.get(mid).copied().unwrap_or(f64::NAN);
        RDouble::from_f64(f64::midpoint(lo, hi))
    }
}

/// Evaluates interquartile range `IQR(x, na.rm, type) = Q(0.75) - Q(0.25)`.
///
/// # Arguments
/// * `xs` - Sample slice.
/// * `na_rm` - Whether to discard `NA`/`NaN`.
/// * `qtype` - [`QuantileType`].
///
/// # Returns
/// Interquartile range [`RDouble`].
///
/// # Errors
/// Propagates [`quantile_r`] errors when `!na_rm` and `xs` contains `NA`/`NaN`.
pub fn iqr_r(xs: &[RDouble], na_rm: bool, qtype: QuantileType) -> RookResult<RDouble> {
    let qs = quantile_r(
        xs,
        &[RDouble::from_f64(0.25), RDouble::from_f64(0.75)],
        na_rm,
        qtype,
    )?;
    let q25 = qs.first().copied().unwrap_or(RDouble::NA);
    let q75 = qs.get(1).copied().unwrap_or(RDouble::NA);
    Ok(q75.r_sub(q25))
}

/// Evaluates median absolute deviation `mad(x, center, constant = 1.4826, na.rm, low, high)`.
///
/// # Arguments
/// * `xs` - Sample slice.
/// * `center_opt` - Optional explicit center (`None` uses `median(x)`).
/// * `constant` - Consistency scale factor (`1.4826` for normal distribution).
/// * `na_rm` - Whether to discard `NA`/`NaN`.
/// * `low` - Use low order-statistic median on even `n`.
/// * `high` - Use high order-statistic median on even `n`.
///
/// # Returns
/// Scaled median absolute deviation.
#[must_use]
pub fn mad_r(
    xs: &[RDouble],
    center_opt: Option<f64>,
    constant: f64,
    na_rm: bool,
    low: bool,
    high: bool,
) -> RDouble {
    let Some(sorted) = collect_sorted_non_na(xs, na_rm, false).ok().flatten() else {
        return RDouble::NA;
    };
    if sorted.is_empty() {
        return RDouble::NA;
    }
    let center = center_opt.unwrap_or_else(|| order_stat_median(&sorted, false, false));
    let mut devs: Vec<f64> = sorted.into_iter().map(|v| (v - center).abs()).collect();
    devs.sort_by(f64::total_cmp);
    RDouble::from_f64(constant * order_stat_median(&devs, low, high))
}

/// Computes median of a non-empty sorted slice supporting `low` / `high` even-length tie breaking.
///
/// # Arguments
/// * `sorted` - Non-empty sorted `f64` slice.
/// * `low` - Choose lower middle element when even.
/// * `high` - Choose upper middle element when even.
///
/// # Returns
/// Median `f64`.
#[must_use]
fn order_stat_median(sorted: &[f64], low: bool, high: bool) -> f64 {
    let n = sorted.len();
    let mid = n >> 1;
    let even = (n & 1) == 0;
    if !even {
        sorted.get(mid).copied().unwrap_or(f64::NAN)
    } else if [low, !high].into_iter().all(|b| b) {
        sorted
            .get(mid.saturating_sub(1))
            .copied()
            .unwrap_or(f64::NAN)
    } else if [high, !low].into_iter().all(|b| b) {
        sorted.get(mid).copied().unwrap_or(f64::NAN)
    } else {
        let lo = sorted
            .get(mid.saturating_sub(1))
            .copied()
            .unwrap_or(f64::NAN);
        let hi = sorted.get(mid).copied().unwrap_or(f64::NAN);
        f64::midpoint(lo, hi)
    }
}

/// Evaluates Tukey's five-number summary `fivenum(x, na.rm)` (`min`, lower hinge, median, upper hinge, `max`).
///
/// # Arguments
/// * `xs` - Sample slice.
/// * `na_rm` - Whether to drop `NA`/`NaN`.
///
/// # Returns
/// 5-element vector (or `[NA; 5]` on empty / unremoved `NA`).
#[must_use]
pub fn fivenum_r(xs: &[RDouble], na_rm: bool) -> Vec<RDouble> {
    let Some(sorted) = collect_sorted_non_na(xs, na_rm, false).ok().flatten() else {
        return vec![RDouble::NA; 5];
    };
    if sorted.is_empty() {
        return vec![RDouble::NA; 5];
    }
    let n_f = usize_to_f64(sorted.len());
    // R's exact half-step Tukey indices `n4 = floor((n + 3) / 2) / 2` (1-based).
    let half_step = (n_f + 3.0).floor();
    let half_floor = (0.5 * half_step).floor();
    let n4 = 0.5_f64.mul_add(2.0_f64.mul_add(-half_floor, half_step), half_floor);
    let positions = [1.0, n4, f64::midpoint(n_f, 1.0), n_f + 1.0 - n4, n_f];
    positions
        .into_iter()
        .map(|pos| {
            let lo_idx = non_neg_f64_to_usize(pos.floor()).saturating_sub(1);
            let hi_idx = non_neg_f64_to_usize(pos.ceil()).saturating_sub(1);
            let a = sorted.get(lo_idx).copied().unwrap_or(f64::NAN);
            let b = sorted.get(hi_idx).copied().unwrap_or(f64::NAN);
            RDouble::from_f64(f64::midpoint(a, b))
        })
        .collect()
}

/// Evaluates `weighted.mean(x, w, na.rm)`.
///
/// # Arguments
/// * `xs` - Data slice.
/// * `weights_opt` - Optional weight slice (`None` computes unweighted mean).
/// * `na_rm` - Whether to omit pairs where `x` is `NA` (zero-weight `x` is always omitted like R).
///
/// # Returns
/// Weighted mean [`RDouble`].
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `weights` length differs from `xs.len()`.
pub fn weighted_mean_r(
    xs: &[RDouble],
    weights_opt: Option<&[RDouble]>,
    na_rm: bool,
) -> RookResult<RDouble> {
    let Some(ws) = weights_opt else {
        let Some(clean) = collect_sorted_non_na(xs, na_rm, false).ok().flatten() else {
            return Ok(RDouble::NA);
        };
        if clean.is_empty() {
            return Ok(RDouble::from_f64(f64::NAN));
        }
        let sum: f64 = clean.iter().copied().sum();
        return Ok(RDouble::from_f64(sum / usize_to_f64(clean.len())));
    };
    if ws.len() != xs.len() {
        return Err(RookError::DistributionDomainError {
            distribution: "weighted.mean",
            detail: "'x' and 'w' must have the same length".to_owned(),
        });
    }
    let mut num = 0.0_f64;
    let mut den = 0.0_f64;
    for (&x_val, &w_val) in xs.iter().zip(ws.iter()) {
        if w_val.is_na_or_nan() {
            if !na_rm {
                return Ok(RDouble::NA);
            }
            continue;
        }
        let w = w_val.to_f64();
        if w == 0.0 {
            continue;
        }
        if x_val.is_na_or_nan() {
            if !na_rm {
                return Ok(RDouble::NA);
            }
            continue;
        }
        num = w.mul_add(x_val.to_f64(), num);
        den += w;
    }
    Ok(RDouble::from_f64(num / den))
}

/// Evaluates sample variance `var(x, na.rm)` with Bessel `n - 1` correction via two-pass centering.
///
/// # Arguments
/// * `xs` - Data slice.
/// * `na_rm` - Whether to discard `NA`/`NaN`.
///
/// # Returns
/// Sample variance (`NA_real_` if fewer than 2 non-`NA` observations).
#[must_use]
pub fn var_1d(xs: &[RDouble], na_rm: bool) -> RDouble {
    let mut vals = Vec::with_capacity(xs.len());
    for &item in xs {
        if item.is_na_or_nan() {
            if !na_rm {
                return RDouble::NA;
            }
        } else {
            vals.push(item.to_f64());
        }
    }
    if vals.len() < 2 {
        return RDouble::NA;
    }
    let n_f = usize_to_f64(vals.len());
    let mean = vals.iter().copied().sum::<f64>() / n_f;
    let ss: f64 = vals
        .iter()
        .map(|&v| {
            let d = v - mean;
            d * d
        })
        .sum();
    RDouble::from_f64(ss / (n_f - 1.0))
}

/// Evaluates sample standard deviation `sd(x, na.rm) = sqrt(var(x, na.rm))`.
///
/// # Arguments
/// * `xs` - Data slice.
/// * `na_rm` - Whether to discard `NA`/`NaN`.
///
/// # Returns
/// Sample standard deviation [`RDouble`].
#[must_use]
pub fn sd_1d(xs: &[RDouble], na_rm: bool) -> RDouble {
    let v = var_1d(xs, na_rm);
    if v.is_na_real() {
        RDouble::NA
    } else {
        RDouble::from_f64(v.to_f64().sqrt())
    }
}

/// Correlation / covariance estimator method (`method = c("pearson", "kendall", "spearman")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CorMethod {
    /// Linear product-moment covariance/correlation.
    Pearson,
    /// Kendall's tie-adjusted rank correlation `tau-b`.
    Kendall,
    /// Spearman's average-tie rank covariance/correlation.
    Spearman,
}

impl CorMethod {
    /// Parses an R `method` string into [`CorMethod`].
    ///
    /// # Arguments
    /// * `s` - `"pearson"`, `"kendall"`, or `"spearman"`.
    ///
    /// # Returns
    /// Parsed [`CorMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "pearson" => Ok(Self::Pearson),
            "kendall" => Ok(Self::Kendall),
            "spearman" => Ok(Self::Spearman),
            other => Err(RookError::DistributionDomainError {
                distribution: "cor",
                detail: format!("invalid 'method' argument: '{other}'"),
            }),
        }
    }
}

/// Missing-value handling policy in `cov` and `cor`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NaUsePolicy {
    /// `"everything"`: propagate `NA` per column pair containing any `NA`.
    Everything,
    /// `"all.obs"`: error immediately if any `NA` is present.
    AllObs,
    /// `"complete.obs"`: filter to rows with zero `NA`s across all columns (error if none remain).
    CompleteObs,
    /// `"na.or.complete"`: filter to complete rows, returning `NA` matrix if fewer than 2 remain.
    NaOrComplete,
    /// `"pairwise.complete.obs"`: drop `NA` rows independently for each `(col_i, col_j)` pair.
    PairwiseCompleteObs,
}

impl NaUsePolicy {
    /// Parses an R `use` string (supporting unambiguous prefix matching) into [`NaUsePolicy`].
    ///
    /// # Arguments
    /// * `s` - Policy name.
    ///
    /// # Returns
    /// Parsed [`NaUsePolicy`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown policy names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "everything" => Ok(Self::Everything),
            "all.obs" => Ok(Self::AllObs),
            "complete.obs" => Ok(Self::CompleteObs),
            "na.or.complete" => Ok(Self::NaOrComplete),
            "pairwise.complete.obs" | "pairwise" => Ok(Self::PairwiseCompleteObs),
            other => Err(RookError::DistributionDomainError {
                distribution: "cor",
                detail: format!("invalid 'use' argument: '{other}'"),
            }),
        }
    }
}

/// Computes 1-based average ranks for a finite `f64` slice (for Spearman rank correlation).
///
/// # Arguments
/// * `vals` - Finite `f64` slice.
///
/// # Returns
/// Vector of 1-based tie-averaged ranks.
#[must_use]
pub fn average_ranks_finite(vals: &[f64]) -> Vec<f64> {
    let n = vals.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&i, &j| {
        let a = vals.get(i).copied().unwrap_or(0.0);
        let b = vals.get(j).copied().unwrap_or(0.0);
        a.total_cmp(&b)
    });
    let mut ranks = vec![0.0_f64; n];
    let mut start = 0_usize;
    while start < n {
        let v0 = vals
            .get(order.get(start).copied().unwrap_or(0))
            .copied()
            .unwrap_or(0.0);
        let mut end = start.saturating_add(1);
        while end < n {
            let vk = vals
                .get(order.get(end).copied().unwrap_or(0))
                .copied()
                .unwrap_or(0.0);
            if (vk - v0).abs() != 0.0 {
                break;
            }
            end = end.saturating_add(1);
        }
        // 1-based average rank of positions `start+1 ..= end` is `(start + 1 + end) / 2`.
        let avg_rank = 0.5 * usize_to_f64(start.saturating_add(1).saturating_add(end));
        for pos in start..end {
            let orig_idx = order.get(pos).copied().unwrap_or(0);
            let _ = ranks
                .get_mut(orig_idx)
                .map(|s| core::mem::replace(s, avg_rank));
        }
        start = end;
    }
    ranks
}

/// Computes pairwise covariance or correlation between two equal-length clean `f64` slices.
///
/// # Arguments
/// * `xs` - First clean `f64` slice (`len >= 2`).
/// * `ys` - Second clean `f64` slice (`len == xs.len()`).
/// * `method` - [`CorMethod`].
/// * `is_cor` - `true` for correlation, `false` for covariance.
///
/// # Returns
/// Scalar covariance or correlation (`NA_real_` on zero variance in `cor` or `< 2` points).
#[must_use]
fn pair_cov_or_cor(xs: &[f64], ys: &[f64], method: CorMethod, is_cor: bool) -> RDouble {
    let n = xs.len();
    if n < 2 {
        return RDouble::NA;
    }
    match method {
        CorMethod::Pearson => pearson_clean_pair(xs, ys, is_cor),
        CorMethod::Spearman => {
            let rx = average_ranks_finite(xs);
            let ry = average_ranks_finite(ys);
            pearson_clean_pair(&rx, &ry, is_cor)
        }
        CorMethod::Kendall => kendall_clean_pair(xs, ys, is_cor),
    }
}

/// Evaluates Pearson covariance or correlation on two clean `f64` slices (`len >= 2`).
///
/// # Arguments
/// * `xs` - First slice.
/// * `ys` - Second slice.
/// * `is_cor` - Whether to normalize by `sd(xs) * sd(ys)`.
///
/// # Returns
/// Covariance or correlation (`NA_real_` if `is_cor` and either variance is `0`).
#[must_use]
fn pearson_clean_pair(xs: &[f64], ys: &[f64], is_cor: bool) -> RDouble {
    let n_f = usize_to_f64(xs.len());
    let mx = xs.iter().copied().sum::<f64>() / n_f;
    let my = ys.iter().copied().sum::<f64>() / n_f;
    let mut sxx = 0.0_f64;
    let mut syy = 0.0_f64;
    let mut sxy = 0.0_f64;
    for (&xv, &yv) in xs.iter().zip(ys.iter()) {
        let dx = xv - mx;
        let dy = yv - my;
        sxx = dx.mul_add(dx, sxx);
        syy = dy.mul_add(dy, syy);
        sxy = dx.mul_add(dy, sxy);
    }
    if !is_cor {
        return RDouble::from_f64(sxy / (n_f - 1.0));
    }
    let denom = (sxx * syy).sqrt();
    if denom == 0.0 {
        RDouble::NA
    } else {
        RDouble::from_f64((sxy / denom).clamp(-1.0, 1.0))
    }
}

/// Evaluates Kendall's `tau-b` correlation (or unnormalized sign-covariance when `!is_cor`).
///
/// # Arguments
/// * `xs` - First clean slice (`len >= 2`).
/// * `ys` - Second clean slice (`len == xs.len()`).
/// * `is_cor` - `true` for `tau-b`, `false` for R's Kendall covariance `sum_{i<j} sign(dx)*sign(dy) * 2`.
///
/// # Returns
/// Kendall statistic (`NA_real_` if all pairs are tied under `is_cor`).
#[must_use]
fn kendall_clean_pair(xs: &[f64], ys: &[f64], is_cor: bool) -> RDouble {
    let n = xs.len();
    let mut concordant_minus_discordant = 0.0_f64;
    let mut non_tied_x = 0.0_f64;
    let mut non_tied_y = 0.0_f64;
    for i in 0..n {
        let xi = xs.get(i).copied().unwrap_or(0.0);
        let yi = ys.get(i).copied().unwrap_or(0.0);
        for j in i.saturating_add(1)..n {
            let dx = xi - xs.get(j).copied().unwrap_or(0.0);
            let dy = yi - ys.get(j).copied().unwrap_or(0.0);
            let sx: f64 = if dx > 0.0 {
                1.0
            } else if dx < 0.0 {
                -1.0
            } else {
                0.0
            };
            let sy: f64 = if dy > 0.0 {
                1.0
            } else if dy < 0.0 {
                -1.0
            } else {
                0.0
            };
            concordant_minus_discordant = sx.mul_add(sy, concordant_minus_discordant);
            non_tied_x += sx.abs();
            non_tied_y += sy.abs();
        }
    }
    if !is_cor {
        return RDouble::from_f64(2.0 * concordant_minus_discordant);
    }
    let denom = (non_tied_x * non_tied_y).sqrt();
    if denom == 0.0 {
        RDouble::NA
    } else {
        RDouble::from_f64((concordant_minus_discordant / denom).clamp(-1.0, 1.0))
    }
}

/// Evaluates column-major `cov(x, y, use, method)` or `cor(x, y, use, method)`.
///
/// # Arguments
/// * `x_cols` - Column-major `nrows x px` data slice.
/// * `nrows` - Observation count.
/// * `px` - Number of columns in `x` (`>= 1`).
/// * `y_opt` - Optional `(y_cols, py)` column-major `nrows x py` matrix (`None` uses `y = x`).
/// * `use_policy` - [`NaUsePolicy`].
/// * `method` - [`CorMethod`].
/// * `is_cor` - `true` for `cor`, `false` for `cov`.
///
/// # Returns
/// Column-major `(px, py, Vec<RDouble>)` covariance or correlation matrix.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on incompatible dimensions, `AllObs` with `NA`,
/// or `CompleteObs` with zero complete observations.
pub fn cov_or_cor_matrix(
    x_cols: &[RDouble],
    nrows: usize,
    px: usize,
    y_opt: Option<(&[RDouble], usize)>,
    use_policy: NaUsePolicy,
    method: CorMethod,
    is_cor: bool,
) -> RookResult<(usize, usize, Vec<RDouble>)> {
    let (y_cols, py) = y_opt.unwrap_or((x_cols, px));
    if [
        px == 0,
        py == 0,
        x_cols.len() != nrows.saturating_mul(px),
        y_cols.len() != nrows.saturating_mul(py),
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "cov",
            detail: "incompatible matrix dimensions in cov/cor".to_owned(),
        });
    }
    if use_policy == NaUsePolicy::AllObs
        && [
            x_cols.iter().any(|v| v.is_na_or_nan()),
            y_cols.iter().any(|v| v.is_na_or_nan()),
        ]
        .into_iter()
        .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "cov",
            detail: "missing observations in cov/cor with use = 'all.obs'".to_owned(),
        });
    }
    let complete_rows: Option<Vec<usize>> = match use_policy {
        NaUsePolicy::CompleteObs | NaUsePolicy::NaOrComplete => {
            let mut rows = Vec::with_capacity(nrows);
            for r in 0..nrows {
                let x_ok = (0..px).all(|c| {
                    !x_cols
                        .get(c.saturating_mul(nrows).saturating_add(r))
                        .copied()
                        .unwrap_or(RDouble::NA)
                        .is_na_or_nan()
                });
                let y_ok = (0..py).all(|c| {
                    !y_cols
                        .get(c.saturating_mul(nrows).saturating_add(r))
                        .copied()
                        .unwrap_or(RDouble::NA)
                        .is_na_or_nan()
                });
                if [x_ok, y_ok].into_iter().all(|b| b) {
                    rows.push(r);
                }
            }
            if use_policy == NaUsePolicy::CompleteObs && rows.is_empty() {
                return Err(RookError::DistributionDomainError {
                    distribution: "cov",
                    detail: "no complete element pairs".to_owned(),
                });
            }
            Some(rows)
        }
        NaUsePolicy::Everything | NaUsePolicy::AllObs | NaUsePolicy::PairwiseCompleteObs => None,
    };

    let mut out = vec![RDouble::NA; px.saturating_mul(py)];
    for cj in 0..py {
        for ci in 0..px {
            let val = eval_matrix_col_pair(
                x_cols,
                y_cols,
                nrows,
                ci,
                cj,
                use_policy,
                complete_rows.as_deref(),
                method,
                is_cor,
            );
            let idx = cj.saturating_mul(px).saturating_add(ci);
            let _ = out.get_mut(idx).map(|s| core::mem::replace(s, val));
        }
    }
    Ok((px, py, out))
}

/// Evaluates `(col_i, col_j)` covariance/correlation under `use_policy`.
///
/// # Arguments
/// * `x_cols` - Column-major left matrix buffer.
/// * `y_cols` - Column-major right matrix buffer.
/// * `nrows` - Number of rows.
/// * `ci` - Left column index.
/// * `cj` - Right column index.
/// * `use_policy` - Missing-value policy.
/// * `complete_rows` - Precomputed complete-row index slice when applicable.
/// * `method` - Correlation/covariance method.
/// * `is_cor` - `true` for correlation, `false` for covariance.
///
/// # Returns
/// Pairwise covariance or correlation [`RDouble`].
#[expect(
    clippy::too_many_arguments,
    reason = "internal column-pair helper threading precomputed complete-row indices without allocation"
)]
#[must_use]
fn eval_matrix_col_pair(
    x_cols: &[RDouble],
    y_cols: &[RDouble],
    nrows: usize,
    ci: usize,
    cj: usize,
    use_policy: NaUsePolicy,
    complete_rows: Option<&[usize]>,
    method: CorMethod,
    is_cor: bool,
) -> RDouble {
    let x_base = ci.saturating_mul(nrows);
    let y_base = cj.saturating_mul(nrows);
    let mut xs = Vec::with_capacity(nrows);
    let mut ys = Vec::with_capacity(nrows);
    if let Some(rows) = complete_rows {
        for &r in rows {
            let xv = x_cols
                .get(x_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            let yv = y_cols
                .get(y_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            xs.push(xv.to_f64());
            ys.push(yv.to_f64());
        }
    } else {
        for r in 0..nrows {
            let xv = x_cols
                .get(x_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            let yv = y_cols
                .get(y_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            if [xv.is_na_or_nan(), yv.is_na_or_nan()]
                .into_iter()
                .any(|b| b)
            {
                if use_policy != NaUsePolicy::PairwiseCompleteObs {
                    return RDouble::NA;
                }
            } else {
                xs.push(xv.to_f64());
                ys.push(yv.to_f64());
            }
        }
    }
    pair_cov_or_cor(&xs, &ys, method, is_cor)
}

/// Scales a square covariance matrix into a correlation matrix `cov2cor(V)` with unit diagonal.
///
/// # Arguments
/// * `cov` - Square covariance [`DenseMatrix`].
///
/// # Returns
/// Scaled correlation [`DenseMatrix`] (setting entries with non-positive/zero diagonal variance to `NaN`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `cov` is not a non-empty square matrix.
pub fn cov2cor_matrix(cov: &DenseMatrix) -> RookResult<DenseMatrix> {
    let n = cov.ensure_nonempty_square("cov2cor")?;
    let mut inv_sd = Vec::with_capacity(n);
    for i in 0..n {
        let diag = cov.get(i, i);
        if [!diag.is_finite(), diag <= 0.0].into_iter().any(|b| b) {
            inv_sd.push(f64::NAN);
        } else {
            inv_sd.push(1.0 / diag.sqrt());
        }
    }
    let mut out = DenseMatrix::zeros(n, n);
    for c in 0..n {
        let sc = inv_sd.get(c).copied().unwrap_or(f64::NAN);
        for r in 0..n {
            let sr = inv_sd.get(r).copied().unwrap_or(f64::NAN);
            let val = if r == c && sc.is_finite() {
                1.0
            } else {
                cov.get(r, c) * sr * sc
            };
            out.set(r, c, val);
        }
    }
    Ok(out)
}

/// Evaluates squared Mahalanobis distances `mahalanobis(x, center, cov, inverted)` for each row of `x`.
///
/// # Arguments
/// * `x_mat` - `n x p` observation matrix.
/// * `center` - Length-`p` mean vector.
/// * `cov_mat` - `p x p` covariance matrix (or precision matrix `Sigma^-1` when `inverted == true`).
/// * `inverted` - Whether `cov_mat` is already inverted.
///
/// # Returns
/// Vector of `n` squared Mahalanobis distances `(x_i - center)^T Sigma^-1 (x_i - center)`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on dimension mismatch or [`RookError::Runtime`]
/// if `cov_mat` is singular when `!inverted`.
pub fn mahalanobis_sq(
    x_mat: &DenseMatrix,
    center: &[f64],
    cov_mat: &DenseMatrix,
    inverted: bool,
) -> RookResult<Vec<f64>> {
    let p = x_mat.cols;
    if [
        p == 0,
        center.len() != p,
        cov_mat.rows != p,
        cov_mat.cols != p,
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "mahalanobis",
            detail: "non-conformable arguments in mahalanobis()".to_owned(),
        });
    }
    let n = x_mat.rows;
    // Build `p x n` centered transpose `D[:, i] = x_i - center`.
    let mut diff_t = DenseMatrix::zeros(p, n);
    for i in 0..n {
        for j in 0..p {
            let mu = center.get(j).copied().unwrap_or(0.0);
            diff_t.set(j, i, x_mat.get(i, j) - mu);
        }
    }
    let solved = if inverted {
        let mut prod = DenseMatrix::zeros(p, n);
        for i in 0..n {
            for r in 0..p {
                let mut acc = 0.0_f64;
                for k in 0..p {
                    acc = cov_mat.get(r, k).mul_add(diff_t.get(k, i), acc);
                }
                prod.set(r, i, acc);
            }
        }
        prod
    } else {
        clean_room_blocked_solve(cov_mat, &diff_t)?
    };
    let mut dists = Vec::with_capacity(n);
    for i in 0..n {
        let mut sq = 0.0_f64;
        for j in 0..p {
            sq = diff_t.get(j, i).mul_add(solved.get(j, i), sq);
        }
        dists.push(sq);
    }
    Ok(dists)
}

/// Pairwise distance metric for R's `dist(x, method, p)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DistMetric {
    /// `sqrt(sum_k (x_k - y_k)^2)`.
    Euclidean,
    /// `max_k |x_k - y_k|`.
    Maximum,
    /// `sum_k |x_k - y_k|`.
    Manhattan,
    /// `sum_k |x_k - y_k| / (|x_k| + |y_k|)`.
    Canberra,
    /// Jaccard asymmetric binary distance (`proportion of non-zero bits where only one is non-zero`).
    Binary,
    /// `(sum_k |x_k - y_k|^p)^(1/p)` for `p >= 1`.
    Minkowski(
        /// Minkowski exponent `p`.
        f64,
    ),
}

impl DistMetric {
    /// Parses an R `dist` method name and Minkowski power `p` into [`DistMetric`].
    ///
    /// # Arguments
    /// * `name` - `"euclidean"`, `"maximum"`, `"manhattan"`, `"canberra"`, `"binary"`, or `"minkowski"`.
    /// * `p` - Minkowski power (`> 0`).
    ///
    /// # Returns
    /// Parsed [`DistMetric`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown metric names or `p <= 0`.
    pub fn from_r_str(name: &str, p: f64) -> RookResult<Self> {
        match name {
            "euclidean" => Ok(Self::Euclidean),
            "maximum" => Ok(Self::Maximum),
            "manhattan" => Ok(Self::Manhattan),
            "canberra" => Ok(Self::Canberra),
            "binary" => Ok(Self::Binary),
            "minkowski" => {
                if [!p.is_finite(), p <= 0.0].into_iter().any(|b| b) {
                    return Err(RookError::DistributionDomainError {
                        distribution: "dist",
                        detail: "minkowski power 'p' must be positive and finite".to_owned(),
                    });
                }
                Ok(Self::Minkowski(p))
            }
            other => Err(RookError::DistributionDomainError {
                distribution: "dist",
                detail: format!("invalid distance method '{other}'"),
            }),
        }
    }
}

/// Computes the `n * (n - 1) / 2` lower-triangle pairwise row distances of `x_cols` (`nrows x ncols`),
/// scaling missing-value pairs by `ncols / present_count` per R's `dist()` specification.
///
/// # Arguments
/// * `x_cols` - Column-major `nrows x ncols` [`RDouble`] data.
/// * `nrows` - Number of rows.
/// * `ncols` - Number of columns.
/// * `metric` - [`DistMetric`].
///
/// # Returns
/// Vector of length `nrows * (nrows - 1) / 2` ordered `(2,1), (3,1), ..., (n,1), (3,2), ...`.
#[must_use]
pub fn dist_lower_triangle(
    x_cols: &[RDouble],
    nrows: usize,
    ncols: usize,
    metric: DistMetric,
) -> Vec<RDouble> {
    if [nrows < 2, ncols == 0].into_iter().any(|b| b) {
        return Vec::new();
    }
    let pair_count = nrows.saturating_mul(nrows.saturating_sub(1)) >> 1;
    let mut out = Vec::with_capacity(pair_count);
    for i in 0..nrows {
        for j in i.saturating_add(1)..nrows {
            out.push(eval_row_pair_dist(x_cols, nrows, ncols, i, j, metric));
        }
    }
    out
}

/// Evaluates pairwise distance between rows `row_i` and `row_j` of `x_cols`.
///
/// # Arguments
/// * `x_cols` - Column-major `nrows x ncols` data slice.
/// * `nrows` - Row count.
/// * `ncols` - Column count.
/// * `row_i` - First row index.
/// * `row_j` - Second row index.
/// * `metric` - [`DistMetric`].
///
/// # Returns
/// Pairwise row distance [`RDouble`].
#[must_use]
fn eval_row_pair_dist(
    x_cols: &[RDouble],
    nrows: usize,
    ncols: usize,
    row_i: usize,
    row_j: usize,
    metric: DistMetric,
) -> RDouble {
    let mut acc = 0.0_f64;
    let mut count = 0_usize;
    let mut bin_total = 0_usize;
    let mut bin_diff = 0_usize;
    for col in 0..ncols {
        let base = col.saturating_mul(nrows);
        let a = x_cols
            .get(base.saturating_add(row_i))
            .copied()
            .unwrap_or(RDouble::NA);
        let b = x_cols
            .get(base.saturating_add(row_j))
            .copied()
            .unwrap_or(RDouble::NA);
        if [a.is_na_or_nan(), b.is_na_or_nan()]
            .into_iter()
            .any(|cond| cond)
        {
            continue;
        }
        let av = a.to_f64();
        let bv = b.to_f64();
        count = count.saturating_add(1);
        match metric {
            DistMetric::Euclidean => {
                let d = av - bv;
                acc = d.mul_add(d, acc);
            }
            DistMetric::Maximum => acc = acc.max((av - bv).abs()),
            DistMetric::Manhattan => acc += (av - bv).abs(),
            DistMetric::Canberra => {
                let den = av.abs() + bv.abs();
                if den > 0.0 {
                    acc += (av - bv).abs() / den;
                }
            }
            DistMetric::Binary => {
                let nz_a = av != 0.0;
                let nz_b = bv != 0.0;
                if [nz_a, nz_b].into_iter().any(|cond| cond) {
                    bin_total = bin_total.saturating_add(1);
                    if nz_a != nz_b {
                        bin_diff = bin_diff.saturating_add(1);
                    }
                }
            }
            DistMetric::Minkowski(p) => acc += (av - bv).abs().powf(p),
        }
    }
    if count == 0 {
        return RDouble::NA;
    }
    let scale = usize_to_f64(ncols) / usize_to_f64(count);
    let dist = match metric {
        DistMetric::Euclidean => (acc * scale).sqrt(),
        DistMetric::Maximum => acc,
        DistMetric::Manhattan | DistMetric::Canberra => acc * scale,
        DistMetric::Binary => {
            if bin_total == 0 {
                0.0
            } else {
                usize_to_f64(bin_diff) / usize_to_f64(bin_total)
            }
        }
        DistMetric::Minkowski(p) => (acc * scale).powf(1.0 / p),
    };
    RDouble::from_f64(dist)
}

// ============================================================================
// 2. Fast Fourier Transform (`fft`, `mvfft`), `convolve`, `filter`, & `acf`/`ccf`
// ============================================================================

/// Internal finite double-precision complex pair `(re, im)` for high-throughput `FFT` and `polyroot`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Cpx {
    /// Real part.
    re: f64,
    /// Imaginary part.
    im: f64,
}

impl Cpx {
    /// Additive identity `0 + 0i`.
    const ZERO: Self = Self { re: 0.0, im: 0.0 };
    /// Multiplicative identity `1 + 0i`.
    const ONE: Self = Self { re: 1.0, im: 0.0 };

    /// Constructs a [`Cpx`] from `(re, im)`.
    ///
    /// # Arguments
    /// * `re` - Real part.
    /// * `im` - Imaginary part.
    ///
    /// # Returns
    /// Constructed [`Cpx`].
    #[inline]
    #[must_use]
    const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    /// Complex sum `self + rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex summand.
    ///
    /// # Returns
    /// Complex sum.
    #[inline]
    #[must_use]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.re + rhs.re, self.im + rhs.im)
    }

    /// Complex difference `self - rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex subtrahend.
    ///
    /// # Returns
    /// Complex difference.
    #[inline]
    #[must_use]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.re - rhs.re, self.im - rhs.im)
    }

    /// Complex product `self * rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex multiplier.
    ///
    /// # Returns
    /// Complex product.
    #[inline]
    #[must_use]
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.re.mul_add(rhs.re, -(self.im * rhs.im)),
            self.re.mul_add(rhs.im, self.im * rhs.re),
        )
    }

    /// Complex conjugate `re - im*i`.
    ///
    /// # Returns
    /// Conjugated [`Cpx`].
    #[inline]
    #[must_use]
    const fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    /// Scalar multiplication `factor * self`.
    ///
    /// # Arguments
    /// * `factor` - Real scalar multiplier.
    ///
    /// # Returns
    /// Scaled [`Cpx`].
    #[inline]
    #[must_use]
    fn scale(self, factor: f64) -> Self {
        Self::new(self.re * factor, self.im * factor)
    }

    /// Euclidean modulus `hypot(re, im)`.
    ///
    /// # Returns
    /// Complex modulus.
    #[inline]
    #[must_use]
    fn norm(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Overflow-safe Smith's complex quotient `self / rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Complex divisor.
    ///
    /// # Returns
    /// Complex quotient.
    #[inline]
    #[must_use]
    fn div(self, rhs: Self) -> Self {
        if rhs.re.abs() >= rhs.im.abs() {
            let ratio = rhs.im / rhs.re;
            let denom = rhs.im.mul_add(ratio, rhs.re);
            Self::new(
                self.im.mul_add(ratio, self.re) / denom,
                self.re.mul_add(-ratio, self.im) / denom,
            )
        } else {
            let ratio = rhs.re / rhs.im;
            let denom = rhs.re.mul_add(ratio, rhs.im);
            Self::new(
                self.re.mul_add(ratio, self.im) / denom,
                self.im.mul_add(ratio, -self.re) / denom,
            )
        }
    }
}

/// In-place power-of-two Cooley-Tukey radix-2 `FFT` (`n.is_power_of_two() && n >= 1`).
///
/// Computes unnormalized `sum_{k=0}^{n-1} z_k * exp(sign * 2*pi*i*j*k/n)` where `sign = -1`
/// for forward and `sign = +1` for `inverse == true`.
///
/// # Arguments
/// * `buf` - Mutable complex buffer of power-of-two length.
/// * `inverse` - `false` for forward DFT, `true` for unnormalized inverse DFT.
fn fft_radix2_in_place(buf: &mut [Cpx], inverse: bool) {
    let n_len = buf.len();
    // Bit-reversal permutation.
    let mut rev_idx = 0_usize;
    for idx in 1..n_len {
        let mut bit = n_len >> 1;
        while (rev_idx & bit) != 0 {
            rev_idx ^= bit;
            bit >>= 1;
        }
        rev_idx ^= bit;
        if idx < rev_idx {
            let left_val = buf.get(idx).copied().unwrap_or(Cpx::ZERO);
            let right_val = buf.get(rev_idx).copied().unwrap_or(Cpx::ZERO);
            let _ = buf.get_mut(idx).map(|s| core::mem::replace(s, right_val));
            let _ = buf
                .get_mut(rev_idx)
                .map(|s| core::mem::replace(s, left_val));
        }
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let mut stage_len = 2_usize;
    while stage_len <= n_len {
        let half = stage_len >> 1;
        let angle_unit = 2.0 / usize_to_f64(stage_len);
        let mut base = 0_usize;
        while base < n_len {
            for step_k in 0..half {
                let frac_pi = sign * angle_unit * usize_to_f64(step_k);
                let twiddle = Cpx::new(cospi_fn(frac_pi), sinpi_fn(frac_pi));
                let i_even = base.saturating_add(step_k);
                let i_odd = i_even.saturating_add(half);
                let even_val = buf.get(i_even).copied().unwrap_or(Cpx::ZERO);
                let odd_val = buf.get(i_odd).copied().unwrap_or(Cpx::ZERO).mul(twiddle);
                let _ = buf
                    .get_mut(i_even)
                    .map(|s| core::mem::replace(s, even_val.add(odd_val)));
                let _ = buf
                    .get_mut(i_odd)
                    .map(|s| core::mem::replace(s, even_val.sub(odd_val)));
            }
            base = base.saturating_add(stage_len);
        }
        stage_len <<= 1;
    }
}

/// Arbitrary-length exact `O(n log n)` Bluestein chirp-`z` transform for non-power-of-two `n >= 2`.
///
/// # Arguments
/// * `input` - Input complex slice (`len >= 2`).
/// * `inverse` - `false` for forward DFT, `true` for unnormalized inverse DFT.
///
/// # Returns
/// Unnormalized DFT vector of length `input.len()`.
#[must_use]
fn fft_bluestein(input: &[Cpx], inverse: bool) -> Vec<Cpx> {
    let n = input.len();
    let min_m = n.saturating_mul(2).saturating_sub(1);
    let mut m = 1_usize;
    while m < min_m {
        m <<= 1;
    }
    let sign = if inverse { 1.0 } else { -1.0 };
    let two_n = n.saturating_mul(2);
    let n_f = usize_to_f64(n);
    let mut chirps = Vec::with_capacity(n);
    for k in 0..n {
        let sq_mod = k.wrapping_mul(k).checked_rem(two_n).unwrap_or(0);
        let frac_pi = sign * (usize_to_f64(sq_mod) / n_f);
        chirps.push(Cpx::new(cospi_fn(frac_pi), sinpi_fn(frac_pi)));
    }
    let mut a_buf = vec![Cpx::ZERO; m];
    let mut b_buf = vec![Cpx::ZERO; m];
    for k in 0..n {
        let wk = chirps.get(k).copied().unwrap_or(Cpx::ONE);
        let zk = input.get(k).copied().unwrap_or(Cpx::ZERO);
        let _ = a_buf.get_mut(k).map(|s| core::mem::replace(s, zk.mul(wk)));
        let _ = b_buf.get_mut(k).map(|s| core::mem::replace(s, wk.conj()));
        if k > 0 {
            let wrap = m.saturating_sub(k);
            let _ = b_buf
                .get_mut(wrap)
                .map(|s| core::mem::replace(s, wk.conj()));
        }
    }
    fft_radix2_in_place(&mut a_buf, false);
    fft_radix2_in_place(&mut b_buf, false);
    for idx in 0..m {
        let av = a_buf.get(idx).copied().unwrap_or(Cpx::ZERO);
        let bv = b_buf.get(idx).copied().unwrap_or(Cpx::ZERO);
        let _ = a_buf
            .get_mut(idx)
            .map(|s| core::mem::replace(s, av.mul(bv)));
    }
    fft_radix2_in_place(&mut a_buf, true);
    let inv_m = 1.0 / usize_to_f64(m);
    let mut out = Vec::with_capacity(n);
    for j in 0..n {
        let wj = chirps.get(j).copied().unwrap_or(Cpx::ONE);
        let conv_j = a_buf.get(j).copied().unwrap_or(Cpx::ZERO).scale(inv_m);
        out.push(conv_j.mul(wj));
    }
    out
}

/// Evaluates 1-D discrete Fourier transform `fft(z, inverse)` matching R's unnormalized convention.
///
/// # Arguments
/// * `z` - Complex input slice.
/// * `inverse` - `false` for forward DFT (`exp(-2*pi*i*j*k/n)`), `true` for unnormalized inverse DFT.
///
/// # Returns
/// Transformed [`RComplex`] vector of length `z.len()`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `z` contains `NA`, `NaN`, or infinite components.
pub fn fft_1d(z: &[RComplex], inverse: bool) -> RookResult<Vec<RComplex>> {
    if z.is_empty() {
        return Ok(Vec::new());
    }
    let mut cpx = Vec::with_capacity(z.len());
    for &item in z {
        let re = item.re.to_f64();
        let im = item.im.to_f64();
        if [!re.is_finite(), !im.is_finite()].into_iter().any(|b| b) {
            return Err(RookError::DistributionDomainError {
                distribution: "fft",
                detail: "non-finite or NA values in 'fft'".to_owned(),
            });
        }
        cpx.push(Cpx::new(re, im));
    }
    let res = if cpx.len().is_power_of_two() {
        fft_radix2_in_place(&mut cpx, inverse);
        cpx
    } else {
        fft_bluestein(&cpx, inverse)
    };
    Ok(res
        .into_iter()
        .map(|c| RComplex::from_f64_pair(c.re, c.im))
        .collect())
}

/// Evaluates column-wise multivariate discrete Fourier transform `mvfft(z, inverse)` on a column-major
/// `nrows x ncols` complex matrix.
///
/// # Arguments
/// * `mat_cols` - Column-major complex slice of length `nrows * ncols`.
/// * `nrows` - Row count.
/// * `ncols` - Column count.
/// * `inverse` - `false` for forward, `true` for unnormalized inverse.
///
/// # Returns
/// Column-major transformed [`RComplex`] vector.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on dimension mismatch or non-finite values.
pub fn mvfft_cols(
    mat_cols: &[RComplex],
    nrows: usize,
    ncols: usize,
    inverse: bool,
) -> RookResult<Vec<RComplex>> {
    if mat_cols.len() != nrows.saturating_mul(ncols) {
        return Err(RookError::DistributionDomainError {
            distribution: "mvfft",
            detail: "matrix length does not match nrows * ncols".to_owned(),
        });
    }
    if [nrows == 0, ncols == 0].into_iter().any(|b| b) {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(mat_cols.len());
    for c in 0..ncols {
        let start = c.saturating_mul(nrows);
        let col = mat_cols
            .get(start..start.saturating_add(nrows))
            .unwrap_or(&[]);
        let tf = fft_1d(col, inverse)?;
        out.extend(tf);
    }
    Ok(out)
}

/// Convolution mode for R's `convolve(x, y, conj, type)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConvolveType {
    /// `"circular"`: circular convolution of equal-length sequences (`fft(fft(x) * Conj(fft(y)), inv) / n`).
    Circular,
    /// `"open"`: full linear convolution of length `nx + ny - 1`.
    Open,
    /// `"filter"`: valid interior linear filter slice of length `nx - ny + 1` (`nx >= ny`).
    Filter,
}

impl ConvolveType {
    /// Parses an R `convolve` `type` string.
    ///
    /// # Arguments
    /// * `s` - `"circular"`, `"open"`, or `"filter"`.
    ///
    /// # Returns
    /// Parsed [`ConvolveType`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "circular" => Ok(Self::Circular),
            "open" => Ok(Self::Open),
            "filter" => Ok(Self::Filter),
            other => Err(RookError::DistributionDomainError {
                distribution: "convolve",
                detail: format!("invalid convolve type '{other}'"),
            }),
        }
    }
}

/// Evaluates `FFT`-accelerated 1-D convolution `convolve(x, y, conj, type)`.
///
/// Follows R's convention where `conj = true` cross-correlates (`Conj(fft(y))`), while R's `"open"`
/// and `"filter"` modes reverse `y` before zero-padding so `convolve(x, rev(y), type = "open")`
/// produces polynomial multiplication.
///
/// # Arguments
/// * `xs` - Real signal slice `x`.
/// * `ys` - Real kernel slice `y`.
/// * `conj` - Whether to conjugate `fft(y)` (`TRUE` by default in R).
/// * `ctype` - [`ConvolveType`].
///
/// # Returns
/// Real convolution output vector.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on empty inputs, mismatched `"circular"` lengths,
/// `nx < ny` in `"filter"`, or non-finite entries.
pub fn convolve_1d(
    xs: &[f64],
    ys: &[f64],
    conj: bool,
    ctype: ConvolveType,
) -> RookResult<Vec<f64>> {
    let nx = xs.len();
    let ny = ys.len();
    if [nx == 0, ny == 0].into_iter().any(|b| b) {
        return Err(RookError::DistributionDomainError {
            distribution: "convolve",
            detail: "'x' and 'y' must be non-empty".to_owned(),
        });
    }
    match ctype {
        ConvolveType::Circular => {
            if nx != ny {
                return Err(RookError::DistributionDomainError {
                    distribution: "convolve",
                    detail: "circular convolve requires length(x) == length(y)".to_owned(),
                });
            }
            convolve_padded_fft(xs, ys, nx, conj)
        }
        ConvolveType::Open | ConvolveType::Filter => {
            if ctype == ConvolveType::Filter && nx < ny {
                return Err(RookError::DistributionDomainError {
                    distribution: "convolve",
                    detail: "filter convolve requires length(x) >= length(y)".to_owned(),
                });
            }
            let n_open = nx.saturating_add(ny).saturating_sub(1);
            let fft_len = n_open.checked_next_power_of_two().unwrap_or(n_open);
            // Pad `x` with leading `ny - 1` zeros as in R's `c(rep(0, ny - 1), x)` and `y` with trailing zeros.
            let mut x_pad = vec![0.0_f64; fft_len];
            let offset = ny.saturating_sub(1);
            for (idx, &v) in xs.iter().enumerate() {
                let _ = x_pad
                    .get_mut(offset.saturating_add(idx))
                    .map(|s| core::mem::replace(s, v));
            }
            let mut y_pad = vec![0.0_f64; fft_len];
            for (idx, &v) in ys.iter().enumerate() {
                let _ = y_pad.get_mut(idx).map(|s| core::mem::replace(s, v));
            }
            let raw = convolve_padded_fft(&x_pad, &y_pad, fft_len, conj)?;
            match ctype {
                ConvolveType::Open | ConvolveType::Circular => {
                    Ok(raw.get(..n_open).unwrap_or(&[]).to_vec())
                }
                ConvolveType::Filter => {
                    let valid_len = nx.saturating_sub(ny).saturating_add(1);
                    Ok(raw
                        .get(offset..offset.saturating_add(valid_len))
                        .unwrap_or(&[])
                        .to_vec())
                }
            }
        }
    }
}

/// Evaluates circular real convolution of equal-length slices `xs` and `ys` via [`fft_1d`].
///
/// # Arguments
/// * `xs` - Left real signal slice.
/// * `ys` - Right real kernel slice.
/// * `n` - Transform length (`== xs.len() == ys.len()`).
/// * `conj` - Conjugate `fft(ys)` before pointwise multiplication.
///
/// # Returns
/// Circular convolution real vector of length `n`.
///
/// # Errors
/// Propagates [`fft_1d`] non-finite value errors.
fn convolve_padded_fft(xs: &[f64], ys: &[f64], n: usize, conj: bool) -> RookResult<Vec<f64>> {
    let zx: Vec<RComplex> = xs
        .iter()
        .map(|&v| RComplex::from_f64_pair(v, 0.0))
        .collect();
    let zy: Vec<RComplex> = ys
        .iter()
        .map(|&v| RComplex::from_f64_pair(v, 0.0))
        .collect();
    let fx = fft_1d(&zx, false)?;
    let fy = fft_1d(&zy, false)?;
    let mut prod = Vec::with_capacity(n);
    for (&a, &b) in fx.iter().zip(fy.iter()) {
        let ca = Cpx::new(a.re.to_f64(), a.im.to_f64());
        let cb = Cpx::new(b.re.to_f64(), b.im.to_f64());
        let p = ca.mul(if conj { cb.conj() } else { cb });
        prod.push(RComplex::from_f64_pair(p.re, p.im));
    }
    let inv = fft_1d(&prod, true)?;
    let scale = 1.0 / usize_to_f64(n);
    Ok(inv.into_iter().map(|z| z.re.to_f64() * scale).collect())
}

/// Linear time-series filter method (`stats::filter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterMethod {
    /// Moving-average (`MA`) convolution (`y_t = sum_k f_k x_{t - k}`).
    Convolution,
    /// Autoregressive (`AR`) recursive filter (`y_t = x_t + sum_{k=1}^p f_k y_{t - k}`).
    Recursive,
}

/// Applies R's `stats::filter(x, filter, method, sides, circular, init)` to a 1-D series.
///
/// # Arguments
/// * `xs` - Input [`RDouble`] time series.
/// * `filt` - Filter coefficients (`len >= 1`, finite).
/// * `method` - [`FilterMethod::Convolution`] or [`FilterMethod::Recursive`].
/// * `two_sided` - `true` when `sides == 2`, `false` when `sides == 1` (causal).
/// * `circular` - Wrap around series boundaries (`Convolution` only).
/// * `init_opt` - Optional reversed initial values of length `filt.len()` (`Recursive` only).
///
/// # Returns
/// Filtered [`RDouble`] vector of length `xs.len()`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `filt` is empty/non-finite or `init` length mismatches.
pub fn time_series_filter(
    xs: &[RDouble],
    filt: &[f64],
    method: FilterMethod,
    two_sided: bool,
    circular: bool,
    init_opt: Option<&[f64]>,
) -> RookResult<Vec<RDouble>> {
    let nf = filt.len();
    if [nf == 0, filt.iter().any(|v| !v.is_finite())]
        .into_iter()
        .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "filter",
            detail: "'filter' must be non-empty and finite".to_owned(),
        });
    }
    let n = xs.len();
    match method {
        FilterMethod::Convolution => {
            let shift = if two_sided { nf >> 1 } else { 0 };
            let mut out = Vec::with_capacity(n);
            for t in 0..n {
                let mut sum = 0.0_f64;
                let mut has_na = false;
                for (k, &fk) in filt.iter().enumerate() {
                    let pos_signed = isize::try_from(t.saturating_add(shift))
                        .unwrap_or(0)
                        .wrapping_sub(isize::try_from(k).unwrap_or(0));
                    let elem = if [
                        pos_signed >= 0,
                        pos_signed < isize::try_from(n).unwrap_or(0),
                    ]
                    .into_iter()
                    .all(|b| b)
                    {
                        let idx = usize::try_from(pos_signed).unwrap_or(0);
                        xs.get(idx).copied().unwrap_or(RDouble::NA)
                    } else if [circular, n > 0].into_iter().all(|b| b) {
                        let n_i = isize::try_from(n).unwrap_or(1);
                        let wrapped = pos_signed.rem_euclid(n_i);
                        let idx = usize::try_from(wrapped).unwrap_or(0);
                        xs.get(idx).copied().unwrap_or(RDouble::NA)
                    } else {
                        RDouble::NA
                    };
                    if elem.is_na_or_nan() {
                        has_na = true;
                        break;
                    }
                    sum = fk.mul_add(elem.to_f64(), sum);
                }
                out.push(if has_na {
                    RDouble::NA
                } else {
                    RDouble::from_f64(sum)
                });
            }
            Ok(out)
        }
        FilterMethod::Recursive => {
            let init = match init_opt {
                None => vec![0.0_f64; nf],
                Some(slice) if slice.len() == nf => slice.to_vec(),
                Some(_) => {
                    return Err(RookError::DistributionDomainError {
                        distribution: "filter",
                        detail: "length of 'init' must equal length of 'filter'".to_owned(),
                    });
                }
            };
            // `hist` stores `[y_{-1}, y_{-2}, ..., y_{-nf}]` initially = `init`.
            let mut hist: Vec<RDouble> = init.into_iter().map(RDouble::from_f64).collect();
            let mut out = Vec::with_capacity(n);
            for &xt in xs {
                let yt = if xt.is_na_or_nan() {
                    RDouble::NA
                } else {
                    let mut acc = xt.to_f64();
                    let mut na = false;
                    for (k, &fk) in filt.iter().enumerate() {
                        let prev = hist.get(k).copied().unwrap_or(RDouble::NA);
                        if prev.is_na_or_nan() {
                            na = true;
                            break;
                        }
                        acc = fk.mul_add(prev.to_f64(), acc);
                    }
                    if na {
                        RDouble::NA
                    } else {
                        RDouble::from_f64(acc)
                    }
                };
                out.push(yt);
                hist.insert(0, yt);
                hist.truncate(nf);
            }
            Ok(out)
        }
    }
}

/// Output mode for `acf` / `pacf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AcfType {
    /// Normalized autocorrelation `gamma(k) / gamma(0)` for lags `0..=lag_max`.
    Correlation,
    /// Autocovariance `gamma(k) = (1/n) sum_{t=1}^{n-k} (x_t - mu)(x_{t+k} - mu)` for `0..=lag_max`.
    Covariance,
    /// Partial autocorrelation `pacf` via Levinson-Durbin recursion for lags `1..=lag_max`.
    Partial,
}

/// Evaluates `acf(x, lag.max, type, demean)` and `pacf(x, lag.max)`.
///
/// # Arguments
/// * `xs` - Finite real series (`len >= 2`).
/// * `lag_max_opt` - Optional maximum lag (`None` uses R's default `floor(10 * log10(n))` clamped to `n - 1`).
/// * `acf_type` - [`AcfType`].
/// * `demean` - Subtract sample mean before computing autocovariances.
///
/// # Returns
/// `(lags, values)` vector pair.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `xs.len() < 2` or `xs` contains non-finite values.
pub fn acf_1d(
    xs: &[f64],
    lag_max_opt: Option<usize>,
    acf_type: AcfType,
    demean: bool,
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let n = xs.len();
    if [n < 2, xs.iter().any(|v| !v.is_finite())]
        .into_iter()
        .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "acf",
            detail: "'x' must contain at least 2 finite observations".to_owned(),
        });
    }
    let default_lag = non_neg_f64_to_usize((10.0 * usize_to_f64(n).log10()).floor());
    let lag_max = lag_max_opt
        .unwrap_or(default_lag)
        .min(n.saturating_sub(1))
        .max(1);
    let n_f = usize_to_f64(n);
    let mean = if demean {
        xs.iter().copied().sum::<f64>() / n_f
    } else {
        0.0
    };
    let centered: Vec<f64> = xs.iter().map(|&v| v - mean).collect();
    let mut gamma = Vec::with_capacity(lag_max.saturating_add(1));
    for lag in 0..=lag_max {
        let mut s = 0.0_f64;
        for t in 0..n.saturating_sub(lag) {
            let a = centered.get(t).copied().unwrap_or(0.0);
            let b = centered.get(t.saturating_add(lag)).copied().unwrap_or(0.0);
            s = a.mul_add(b, s);
        }
        gamma.push(s / n_f);
    }
    let g0 = gamma.first().copied().unwrap_or(0.0);
    match acf_type {
        AcfType::Covariance => {
            let lags = (0..=lag_max).map(usize_to_f64).collect();
            Ok((lags, gamma))
        }
        AcfType::Correlation => {
            let lags = (0..=lag_max).map(usize_to_f64).collect();
            let cors = gamma
                .into_iter()
                .enumerate()
                .map(|(k, gk)| {
                    if k == 0 {
                        1.0
                    } else if g0 > 0.0 {
                        (gk / g0).clamp(-1.0, 1.0)
                    } else {
                        f64::NAN
                    }
                })
                .collect();
            Ok((lags, cors))
        }
        AcfType::Partial => {
            // Levinson-Durbin recursion on normalized autocorrelations `r_0..r_{lag_max}`.
            let r: Vec<f64> = gamma
                .into_iter()
                .map(|gk| if g0 > 0.0 { gk / g0 } else { 0.0 })
                .collect();
            let mut phi_prev: Vec<f64> = Vec::with_capacity(lag_max);
            let mut pacf = Vec::with_capacity(lag_max);
            let mut var_k = 1.0_f64;
            for k in 1..=lag_max {
                let rk = r.get(k).copied().unwrap_or(0.0);
                let mut num = rk;
                for j in 1..k {
                    let p_prev = phi_prev.get(j.saturating_sub(1)).copied().unwrap_or(0.0);
                    let r_kj = r.get(k.saturating_sub(j)).copied().unwrap_or(0.0);
                    num = p_prev.mul_add(-r_kj, num);
                }
                let phi_kk = (num / var_k.max(1e-15)).clamp(-1.0, 1.0);
                pacf.push(phi_kk);
                let mut phi_cur = vec![0.0_f64; k];
                for j in 1..k {
                    let pj = phi_prev.get(j.saturating_sub(1)).copied().unwrap_or(0.0);
                    let pkj = phi_prev
                        .get(k.saturating_sub(j).saturating_sub(1))
                        .copied()
                        .unwrap_or(0.0);
                    let _ = phi_cur
                        .get_mut(j.saturating_sub(1))
                        .map(|s| core::mem::replace(s, phi_kk.mul_add(-pkj, pj)));
                }
                let _ = phi_cur
                    .get_mut(k.saturating_sub(1))
                    .map(|s| core::mem::replace(s, phi_kk));
                var_k *= phi_kk.mul_add(-phi_kk, 1.0).max(0.0);
                phi_prev = phi_cur;
            }
            let lags = (1..=lag_max).map(usize_to_f64).collect();
            Ok((lags, pacf))
        }
    }
}

/// Evaluates cross-covariance / cross-correlation `ccf(x, y, lag.max, type)` over lags `-lag_max..=lag_max`.
///
/// # Arguments
/// * `xs` - First finite real series (`len >= 2`).
/// * `ys` - Second finite real series (`len == xs.len()`).
/// * `lag_max_opt` - Optional maximum lag.
/// * `correlation` - `true` for correlation, `false` for covariance.
///
/// # Returns
/// `(lags, values)` where `lags` runs from `-lag_max` to `+lag_max`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on length mismatch, `< 2` observations, or non-finite values.
pub fn ccf_1d(
    xs: &[f64],
    ys: &[f64],
    lag_max_opt: Option<usize>,
    correlation: bool,
) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let n = xs.len();
    if [
        n < 2,
        ys.len() != n,
        xs.iter().any(|v| !v.is_finite()),
        ys.iter().any(|v| !v.is_finite()),
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "ccf",
            detail: "'x' and 'y' must have equal length >= 2 and finite values".to_owned(),
        });
    }
    let default_lag = non_neg_f64_to_usize((10.0 * usize_to_f64(n).log10()).floor());
    let lag_max = lag_max_opt
        .unwrap_or(default_lag)
        .min(n.saturating_sub(1))
        .max(1);
    let n_f = usize_to_f64(n);
    let mx = xs.iter().copied().sum::<f64>() / n_f;
    let my = ys.iter().copied().sum::<f64>() / n_f;
    let cx: Vec<f64> = xs.iter().map(|&v| v - mx).collect();
    let cy: Vec<f64> = ys.iter().map(|&v| v - my).collect();
    let vx: f64 = cx.iter().map(|&v| v * v).sum::<f64>() / n_f;
    let vy: f64 = cy.iter().map(|&v| v * v).sum::<f64>() / n_f;
    let denom = if correlation { (vx * vy).sqrt() } else { 1.0 };

    let mut lags = Vec::with_capacity(lag_max.saturating_mul(2).saturating_add(1));
    let mut vals = Vec::with_capacity(lag_max.saturating_mul(2).saturating_add(1));
    // Negative lags `-k` (`k = lag_max ..= 1`): `cov(x_{t}, y_{t + k})` (R's `ccf(x, y)` lag `k` is `cor(x[t+k], y[t])`).
    for neg_k in (1..=lag_max).rev() {
        lags.push(-usize_to_f64(neg_k));
        let mut s = 0.0_f64;
        for t in 0..n.saturating_sub(neg_k) {
            let xv = cx.get(t).copied().unwrap_or(0.0);
            let yv = cy.get(t.saturating_add(neg_k)).copied().unwrap_or(0.0);
            s = xv.mul_add(yv, s);
        }
        let c_val = (s / n_f) / denom;
        vals.push(c_val);
    }
    for pos_k in 0..=lag_max {
        lags.push(usize_to_f64(pos_k));
        let mut s = 0.0_f64;
        for t in 0..n.saturating_sub(pos_k) {
            let xv = cx.get(t.saturating_add(pos_k)).copied().unwrap_or(0.0);
            let yv = cy.get(t).copied().unwrap_or(0.0);
            s = xv.mul_add(yv, s);
        }
        let c_val = (s / n_f) / denom;
        vals.push(c_val);
    }
    Ok((lags, vals))
}

// ============================================================================
// 3. Root-Finding (`uniroot`, `polyroot`), Quadrature (`integrate`), & Splines
// ============================================================================

/// Interval expansion mode for R's `uniroot(..., extendInt = ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExtendInt {
    /// `"no"`: require opposite signs at `[lower, upper]` immediately.
    No,
    /// `"yes"`: expand `[lower, upper]` in both directions until a sign change is bracketed.
    Yes,
    /// `"downX"`: expand assuming `f` is decreasing (`f > 0` pushes `upper` right, `f < 0` pushes `lower` left).
    DownX,
    /// `"upX"`: expand assuming `f` is increasing (`f > 0` pushes `lower` left, `f < 0` pushes `upper` right).
    UpX,
}

impl ExtendInt {
    /// Parses an R `extendInt` string into [`ExtendInt`].
    ///
    /// # Arguments
    /// * `s` - `"no"`, `"yes"`, `"downX"`, or `"upX"`.
    ///
    /// # Returns
    /// Parsed [`ExtendInt`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown mode strings.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "no" => Ok(Self::No),
            "yes" => Ok(Self::Yes),
            "downX" => Ok(Self::DownX),
            "upX" => Ok(Self::UpX),
            other => Err(RookError::DistributionDomainError {
                distribution: "uniroot",
                detail: format!("invalid 'extendInt' value '{other}'"),
            }),
        }
    }
}

/// Result of 1-D Brent-Dekker root finding (`uniroot`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnirootResult {
    /// Approximate root `x*`.
    pub root: f64,
    /// Function value `f(x*)`.
    pub f_root: f64,
    /// Number of Brent iterations executed.
    pub iter: u32,
    /// Estimated final bracket half-width precision.
    pub estim_prec: f64,
}

/// Scalar real callback `f(x) -> RookResult<f64>` used by 1-D root finders, quadrature, and 1-D optimizers.
pub type ScalarCallback<'a> = &'a mut dyn FnMut(f64) -> RookResult<f64>;

/// Multivariate objective callback `f(par) -> RookResult<f64>` used by `optim`, `nlminb`, and `nlm`.
pub type MultivariateObj<'a> = &'a mut dyn FnMut(&[f64]) -> RookResult<f64>;

/// Multivariate gradient callback `gr(par) -> RookResult<Vec<f64>>` used by `optim` and `nlminb`.
pub type MultivariateGrad<'a> = &'a mut dyn FnMut(&[f64]) -> RookResult<Vec<f64>>;

/// Finds a root of `f(x) == 0` in `[lower, upper]` via Brent-Dekker inverse quadratic / secant / bisection.
///
/// # Arguments
/// * `func` - Fallible real scalar objective `f(x)`.
/// * `lower` - Finite lower bracket endpoint.
/// * `upper` - Finite upper bracket endpoint (`lower < upper`).
/// * `tol` - Convergence tolerance (`> 0`).
/// * `maxiter` - Maximum iteration budget (`>= 1`).
/// * `extend_int` - [`ExtendInt`] bracket-extension mode.
///
/// # Returns
/// Converged [`UnirootResult`].
///
/// # Errors
/// Propagates callback errors, [`RookError::DistributionDomainError`] on invalid interval/same-sign
/// endpoints (when `extend_int == ExtendInt::No`), or [`RookError::OptimizerNonConvergence`] (`E1203`).
pub fn uniroot_brent(
    func: ScalarCallback<'_>,
    lower: f64,
    upper: f64,
    tol: f64,
    maxiter: u32,
    extend_int: ExtendInt,
) -> RookResult<UnirootResult> {
    if [
        !lower.is_finite(),
        !upper.is_finite(),
        lower >= upper,
        !tol.is_finite(),
        tol <= 0.0,
        maxiter == 0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "uniroot",
            detail: "invalid interval or tolerance in uniroot()".to_owned(),
        });
    }
    let (mut pt_a, mut pt_b, mut fa, mut fb) =
        bracket_uniroot_endpoints(func, lower, upper, maxiter, extend_int)?;
    if [fa == 0.0, fb == 0.0].into_iter().any(|b| b) {
        return Ok(UnirootResult {
            root: if fa == 0.0 { pt_a } else { pt_b },
            f_root: 0.0,
            iter: 0,
            estim_prec: 0.0,
        });
    }
    let mut pt_c = pt_a;
    let mut fc = fa;
    let mut d_step = pt_b - pt_a;
    let mut e_step = d_step;

    for iter in 1..=maxiter {
        if fb.signum() == fc.signum() {
            pt_c = pt_a;
            fc = fa;
            d_step = pt_b - pt_a;
            e_step = d_step;
        }
        if fc.abs() < fb.abs() {
            pt_a = pt_b;
            pt_b = pt_c;
            pt_c = pt_a;
            fa = fb;
            fb = fc;
            fc = fa;
        }
        let tol1 = (2.0 * f64::EPSILON).mul_add(pt_b.abs(), 0.5 * tol);
        let xm = 0.5 * (pt_c - pt_b);
        if [xm.abs() <= tol1, fb == 0.0].into_iter().any(|cond| cond) {
            return Ok(UnirootResult {
                root: pt_b,
                f_root: fb,
                iter,
                estim_prec: xm.abs(),
            });
        }
        (d_step, e_step) = brent_iq_step(pt_a, pt_b, pt_c, fa, fb, fc, xm, tol1, d_step, e_step);
        pt_a = pt_b;
        fa = fb;
        pt_b += if d_step.abs() > tol1 {
            d_step
        } else {
            tol1.copysign(xm)
        };
        fb = func(pt_b)?;
    }
    Err(RookError::OptimizerNonConvergence {
        method: "uniroot",
        iterations: maxiter,
        detail: format!(
            "did not converge within {maxiter} iterations; last bracket width {}",
            (pt_c - pt_b).abs()
        ),
    })
}

/// Computes one Brent-Dekker inverse-quadratic / secant / bisection step `(d_step, e_step)`.
///
/// # Arguments
/// * `pt_a` - Previous iterate abscissa.
/// * `pt_b` - Best current iterate abscissa.
/// * `pt_c` - Opposite-sign bracket abscissa.
/// * `fa` - `f(pt_a)`.
/// * `fb` - `f(pt_b)`.
/// * `fc` - `f(pt_c)`.
/// * `xm` - Bisection half-step `0.5 * (pt_c - pt_b)`.
/// * `tol1` - Effective local tolerance.
/// * `d_prev` - Previous accepted step.
/// * `e_prev` - Penultimate step bound.
///
/// # Returns
/// Updated `(d_step, e_step)` pair.
#[expect(
    clippy::too_many_arguments,
    reason = "scalar state tuple for Brent-Dekker inverse-quadratic interpolation step"
)]
#[must_use]
fn brent_iq_step(
    pt_a: f64,
    pt_b: f64,
    pt_c: f64,
    fa: f64,
    fb: f64,
    fc: f64,
    xm: f64,
    tol1: f64,
    d_prev: f64,
    e_prev: f64,
) -> (f64, f64) {
    if ![e_prev.abs() >= tol1, fa.abs() > fb.abs()]
        .into_iter()
        .all(|cond| cond)
    {
        return (xm, xm);
    }
    let ratio_s = fb / fa;
    let (mut p_num, mut q_den) = if (pt_a - pt_c).abs() == 0.0 {
        (2.0 * xm * ratio_s, 1.0 - ratio_s)
    } else {
        let q0 = fa / fc;
        let r0 = fb / fc;
        (
            ratio_s * ((2.0 * xm * q0).mul_add(q0 - r0, -(pt_b - pt_a) * (r0 - 1.0))),
            (q0 - 1.0) * (r0 - 1.0) * (ratio_s - 1.0),
        )
    };
    if p_num > 0.0 {
        q_den = -q_den;
    }
    p_num = p_num.abs();
    let bound1 = 3.0_f64.mul_add(xm * q_den, -(tol1 * q_den).abs());
    let bound2 = (e_prev * q_den).abs();
    if 2.0 * p_num < bound1.min(bound2) {
        (p_num / q_den, d_prev)
    } else {
        (xm, xm)
    }
}

/// Validates or expands `[a, b]` until `f(a)` and `f(b)` have opposite signs (or hit `0.0`).
///
/// # Arguments
/// * `func` - Mutable objective callback.
/// * `a` - Initial lower bound.
/// * `b` - Initial upper bound.
/// * `maxiter` - Expansion step limit.
/// * `extend_int` - [`ExtendInt`] mode.
///
/// # Returns
/// `(a, b, f(a), f(b))` with opposite signs or exact root.
///
/// # Errors
/// Propagates callback errors, [`RookError::DistributionDomainError`] when `extend_int == ExtendInt::No`,
/// or [`RookError::OptimizerNonConvergence`] if expansion exhausts `maxiter`.
fn bracket_uniroot_endpoints(
    func: ScalarCallback<'_>,
    mut a: f64,
    mut b: f64,
    maxiter: u32,
    extend_int: ExtendInt,
) -> RookResult<(f64, f64, f64, f64)> {
    let mut fa = func(a)?;
    let mut fb = func(b)?;
    if [fa == 0.0, fb == 0.0, fa.signum() != fb.signum()]
        .into_iter()
        .any(|cond| cond)
    {
        return Ok((a, b, fa, fb));
    }
    if extend_int == ExtendInt::No {
        return Err(RookError::DistributionDomainError {
            distribution: "uniroot",
            detail: "f() values at end points not of opposite sign".to_owned(),
        });
    }
    let mut delta = (b - a).max(1e-7);
    for _ in 0..maxiter {
        let expand_left = match extend_int {
            ExtendInt::Yes | ExtendInt::No => true,
            ExtendInt::UpX => fa > 0.0,
            ExtendInt::DownX => fa < 0.0,
        };
        let expand_right = match extend_int {
            ExtendInt::Yes | ExtendInt::No => true,
            ExtendInt::UpX => fb < 0.0,
            ExtendInt::DownX => fb > 0.0,
        };
        if expand_left {
            a -= delta;
            fa = func(a)?;
        }
        if expand_right {
            b += delta;
            fb = func(b)?;
        }
        if [fa == 0.0, fb == 0.0, fa.signum() != fb.signum()]
            .into_iter()
            .any(|cond| cond)
        {
            return Ok((a, b, fa, fb));
        }
        delta *= 2.0;
    }
    Err(RookError::OptimizerNonConvergence {
        method: "uniroot",
        iterations: maxiter,
        detail: "failed to extend interval to opposite-sign endpoints".to_owned(),
    })
}

/// Finds all complex roots of `c_0 + c_1*z + ... + c_d*z^d = 0` (`polyroot(z)`) via simultaneous
/// cubic-convergence Aberth-Ehrlich iteration.
///
/// # Arguments
/// * `coeffs` - Ascending-degree polynomial coefficients `[c_0, c_1, ..., c_d]`.
///
/// # Returns
/// Vector of `d` complex roots (after stripping trailing zero leading coefficients).
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `coeffs` contains `NA`/`NaN`/`Inf` or exceeds
/// R's polynomial degree limit.
pub fn polyroot_aberth(coeffs: &[RComplex]) -> RookResult<Vec<RComplex>> {
    let mut cpx = Vec::with_capacity(coeffs.len());
    for &item in coeffs {
        let re = item.re.to_f64();
        let im = item.im.to_f64();
        if [!re.is_finite(), !im.is_finite()].into_iter().any(|b| b) {
            return Err(RookError::DistributionDomainError {
                distribution: "polyroot",
                detail: "invalid polynomial coefficient in polyroot()".to_owned(),
            });
        }
        cpx.push(Cpx::new(re, im));
    }
    while cpx.last().is_some_and(|c| c.norm() == 0.0) {
        let _ = cpx.pop();
    }
    if cpx.len() <= 1 {
        return Ok(Vec::new());
    }
    // Peel exact zero roots `c_0 == 0`.
    let mut zero_count = 0_usize;
    while cpx.first().is_some_and(|c| c.norm() == 0.0) {
        zero_count = zero_count.saturating_add(1);
        let _ = cpx.remove(0);
    }
    let mut roots = vec![RComplex::from_f64_pair(0.0, 0.0); zero_count];
    let deg = cpx.len().saturating_sub(1);
    if deg == 0 {
        return Ok(roots);
    }
    let lead = cpx.last().copied().unwrap_or(Cpx::ONE);
    let monic: Vec<Cpx> = cpx.into_iter().map(|c| c.div(lead)).collect();
    if deg == 1 {
        let c0 = monic.first().copied().unwrap_or(Cpx::ZERO);
        roots.push(RComplex::from_f64_pair(-c0.re, -c0.im));
        return Ok(roots);
    }
    let max_mod = monic
        .get(..deg)
        .unwrap_or(&[])
        .iter()
        .fold(0.0_f64, |acc, c| acc.max(c.norm()));
    let radius = (1.0 + max_mod).min(1e12);
    let deg_f = usize_to_f64(deg);
    let mut z_cur: Vec<Cpx> = (0..deg)
        .map(|k| {
            // Slightly asymmetric angles & radii break real/conjugate symmetry saddles.
            let frac_pi = 2.0 * (usize_to_f64(k) + 0.137) / deg_f;
            let r_k = radius * 0.05_f64.mul_add(usize_to_f64(k) / deg_f, 0.85);
            Cpx::new(r_k * cospi_fn(frac_pi), r_k * sinpi_fn(frac_pi))
        })
        .collect();

    for _ in 0..250 {
        let mut max_step = 0.0_f64;
        for k in 0..deg {
            let zk = z_cur.get(k).copied().unwrap_or(Cpx::ZERO);
            // Horner evaluation of `p(zk)` and `p'(zk)`.
            let mut p_val = Cpx::ONE;
            let mut dp_val = Cpx::ZERO;
            for idx in (0..deg).rev() {
                dp_val = dp_val.mul(zk).add(p_val);
                let ck = monic.get(idx).copied().unwrap_or(Cpx::ZERO);
                p_val = p_val.mul(zk).add(ck);
            }
            if p_val.norm() <= 1e-14 * (1.0 + zk.norm().powi(i32::try_from(deg).unwrap_or(2))) {
                continue;
            }
            let safe_dp = Cpx::new(dp_val.re.abs().max(1e-300).copysign(dp_val.re), dp_val.im);
            let newton = p_val.div(safe_dp);
            let mut repel = Cpx::ZERO;
            for j in 0..deg {
                if j != k {
                    let diff = zk.sub(z_cur.get(j).copied().unwrap_or(Cpx::ZERO));
                    let safe_diff = Cpx::new(diff.re.abs().max(1e-300).copysign(diff.re), diff.im);
                    repel = repel.add(Cpx::ONE.div(safe_diff));
                }
            }
            let denom = Cpx::ONE.sub(newton.mul(repel));
            let safe_denom = Cpx::new(denom.re.abs().max(1e-300).copysign(denom.re), denom.im);
            let step = newton.div(safe_denom);
            max_step = max_step.max(step.norm());
            let _ = z_cur
                .get_mut(k)
                .map(|s| core::mem::replace(s, zk.sub(step)));
        }
        if max_step <= 1e-14 {
            break;
        }
    }
    for z in z_cur {
        roots.push(RComplex::from_f64_pair(z.re, z.im));
    }
    Ok(roots)
}

/// Adaptive 1-D Gauss-Kronrod quadrature result (`integrate`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntegrateResult {
    /// Estimated integral value.
    pub value: f64,
    /// Estimated absolute error bound.
    pub abs_error: f64,
    /// Number of subintervals evaluated.
    pub subdivisions: usize,
}

/// Positive abscissae of the 15-point Gauss-Kronrod rule on `[-1, 1]` (`0` plus 7 symmetric pairs).
const GK15_X: [f64; 8] = [
    0.0,
    0.207_784_955_007_898_48,
    0.405_845_151_377_397_2,
    0.586_087_235_467_691_1,
    0.741_531_185_599_394_5,
    0.864_864_423_359_769_1,
    0.949_107_912_342_758_5,
    0.991_455_371_120_812_6,
];

/// Kronrod 15-point weights corresponding to [`GK15_X`].
const GK15_WK: [f64; 8] = [
    0.209_482_141_084_727_82,
    0.204_432_940_075_298_89,
    0.190_350_578_064_785_42,
    0.169_004_726_639_267_9,
    0.140_653_259_715_525_92,
    0.104_790_010_322_250_19,
    0.063_092_092_629_978_56,
    0.022_935_322_010_529_225,
];

/// Embedded 7-point Gauss weights at even indices `(0, 2, 4, 6)` of [`GK15_X`].
const GK15_WG_EVEN: [f64; 4] = [
    0.417_959_183_673_469_4,
    0.381_830_050_505_118_9,
    0.279_705_391_489_276_64,
    0.129_484_966_168_869_7,
];

/// Evaluates a single 15-point Gauss-Kronrod panel `(kronrod_integral, abs_error)` over `[a, b]`.
///
/// # Arguments
/// * `func` - Mutable integrand callback.
/// * `a` - Panel left endpoint.
/// * `b` - Panel right endpoint.
///
/// # Returns
/// `(kronrod_15_value, estimated_abs_error)`.
///
/// # Errors
/// Propagates integrand callback errors or [`RookError::DistributionDomainError`] on non-finite values.
fn gk15_panel(func: ScalarCallback<'_>, a: f64, b: f64) -> RookResult<(f64, f64)> {
    let center = f64::midpoint(a, b);
    let half = 0.5 * (b - a);
    let f_center = func(center)?;
    if !f_center.is_finite() {
        return Err(RookError::DistributionDomainError {
            distribution: "integrate",
            detail: "non-finite function value in integrate()".to_owned(),
        });
    }
    let mut sum_k = GK15_WK.first().copied().unwrap_or(0.0) * f_center;
    let mut sum_g = GK15_WG_EVEN.first().copied().unwrap_or(0.0) * f_center;
    for idx in 1..8 {
        let dx = half * GK15_X.get(idx).copied().unwrap_or(0.0);
        let fl = func(center - dx)?;
        let fr = func(center + dx)?;
        if [!fl.is_finite(), !fr.is_finite()]
            .into_iter()
            .any(|cond| cond)
        {
            return Err(RookError::DistributionDomainError {
                distribution: "integrate",
                detail: "non-finite function value in integrate()".to_owned(),
            });
        }
        let pair_sum = fl + fr;
        let wk = GK15_WK.get(idx).copied().unwrap_or(0.0);
        sum_k = wk.mul_add(pair_sum, sum_k);
        if (idx & 1) == 0 {
            let wg = GK15_WG_EVEN.get(idx >> 1).copied().unwrap_or(0.0);
            sum_g = wg.mul_add(pair_sum, sum_g);
        }
    }
    let val_k = sum_k * half;
    let val_g = sum_g * half;
    let raw_err = (val_k - val_g).abs();
    // Quadpack-style superlinear error scaling `(200 * |K15 - G7|)^1.5` capped at `|K15 - G7| * 10 + eps`.
    let err = (200.0 * raw_err).powf(1.5).max(raw_err);
    Ok((val_k, err))
}

/// Integrates `f(x)` over finite or infinite `[lower, upper]` via adaptive 15-point Gauss-Kronrod quadrature.
///
/// Supports finite `[a, b]` (including `b < a` with flipped sign), `[a, +inf)`, `(-inf, b]`, and `(-inf, +inf)`.
///
/// # Arguments
/// * `func` - Fallible integrand `f(x)`.
/// * `lower` - Lower integration limit (finite or `-inf`).
/// * `upper` - Upper integration limit (finite or `+inf`).
/// * `max_subdivisions` - Maximum allowed subinterval count (`>= 1`).
/// * `rel_tol` - Relative accuracy tolerance (`> 0`).
/// * `abs_tol` - Absolute accuracy tolerance (`> 0`).
///
/// # Returns
/// Converged [`IntegrateResult`].
///
/// # Errors
/// Propagates integrand errors, [`RookError::DistributionDomainError`] on `NaN` limits or non-finite
/// integrand evaluations, or [`RookError::OptimizerNonConvergence`] (`E1203`) when `max_subdivisions`
/// is exhausted before reaching tolerance.
pub fn integrate_gk15(
    func: ScalarCallback<'_>,
    lower: f64,
    upper: f64,
    max_subdivisions: usize,
    rel_tol: f64,
    abs_tol: f64,
) -> RookResult<IntegrateResult> {
    if [
        lower.is_nan(),
        upper.is_nan(),
        max_subdivisions == 0,
        rel_tol <= 0.0,
        abs_tol <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "integrate",
            detail: "invalid integration limits or tolerances".to_owned(),
        });
    }
    if (lower - upper).abs() == 0.0 {
        return Ok(IntegrateResult {
            value: 0.0,
            abs_error: 0.0,
            subdivisions: 0,
        });
    }
    let (sign, lo, hi) = if lower < upper {
        (1.0, lower, upper)
    } else {
        (-1.0, upper, lower)
    };
    let res = match (lo.is_finite(), hi.is_finite()) {
        (true, true) => integrate_finite_gk15(func, lo, hi, max_subdivisions, rel_tol, abs_tol)?,
        (true, false) => {
            // Map `t in (0, 1) -> x = lo + (1 - t) / t`, `dx/dt = -1 / t^2`.
            integrate_finite_gk15(
                &mut |t| {
                    let x = lo + (1.0 - t) / t;
                    Ok(func(x)? / (t * t))
                },
                0.0,
                1.0,
                max_subdivisions,
                rel_tol,
                abs_tol,
            )?
        }
        (false, true) => {
            // Map `t in (0, 1) -> x = hi - (1 - t) / t`, `dx/dt = +1 / t^2`.
            integrate_finite_gk15(
                &mut |t| {
                    let x = hi - (1.0 - t) / t;
                    Ok(func(x)? / (t * t))
                },
                0.0,
                1.0,
                max_subdivisions,
                rel_tol,
                abs_tol,
            )?
        }
        (false, false) => {
            // Map `t in (-1, 1) -> x = t / (1 - t^2)`, `dx/dt = (1 + t^2) / (1 - t^2)^2`.
            integrate_finite_gk15(
                &mut |t| {
                    let one_minus_t2 = t.mul_add(-t, 1.0);
                    let x = t / one_minus_t2;
                    let jac = t.mul_add(t, 1.0) / (one_minus_t2 * one_minus_t2);
                    Ok(func(x)? * jac)
                },
                -1.0,
                1.0,
                max_subdivisions,
                rel_tol,
                abs_tol,
            )?
        }
    };
    Ok(IntegrateResult {
        value: sign * res.value,
        abs_error: res.abs_error,
        subdivisions: res.subdivisions,
    })
}

/// Adaptive bisection driver over finite `[a, b]` choosing the highest-error subinterval at each step.
///
/// # Arguments
/// * `func` - Mutable integrand callback.
/// * `a` - Finite lower limit.
/// * `b` - Finite upper limit (`a < b`).
/// * `max_subdivisions` - Maximum panel count.
/// * `rel_tol` - Relative tolerance.
/// * `abs_tol` - Absolute tolerance.
///
/// # Returns
/// Converged [`IntegrateResult`].
///
/// # Errors
/// Propagates callback errors or [`RookError::OptimizerNonConvergence`] when `max_subdivisions` is exhausted.
fn integrate_finite_gk15(
    func: ScalarCallback<'_>,
    a: f64,
    b: f64,
    max_subdivisions: usize,
    rel_tol: f64,
    abs_tol: f64,
) -> RookResult<IntegrateResult> {
    let (v0, e0) = gk15_panel(func, a, b)?;
    let mut panels: Vec<(f64, f64, f64, f64)> = Vec::with_capacity(max_subdivisions);
    panels.push((a, b, v0, e0));
    let mut total_val = v0;
    let mut total_err = e0;

    for _ in 0..=max_subdivisions {
        if total_err <= abs_tol.max(rel_tol * total_val.abs()) {
            return Ok(IntegrateResult {
                value: total_val,
                abs_error: total_err,
                subdivisions: panels.len(),
            });
        }
        if panels.len() >= max_subdivisions {
            break;
        }
        // Pop the panel with maximum estimated error.
        let mut worst_idx = 0_usize;
        let mut worst_err = -1.0_f64;
        for (idx, &(_, _, _, err)) in panels.iter().enumerate() {
            if err > worst_err {
                worst_err = err;
                worst_idx = idx;
            }
        }
        let (pa, pb, pv, pe) = panels.swap_remove(worst_idx);
        let mid = f64::midpoint(pa, pb);
        let (vl, el) = gk15_panel(func, pa, mid)?;
        let (vr, er) = gk15_panel(func, mid, pb)?;
        total_val += (vl + vr) - pv;
        total_err += (el + er) - pe;
        panels.push((pa, mid, vl, el));
        panels.push((mid, pb, vr, er));
    }
    Err(RookError::OptimizerNonConvergence {
        method: "integrate",
        iterations: u32::try_from(max_subdivisions).unwrap_or(u32::MAX),
        detail: format!("maximum number of subdivisions ({max_subdivisions}) reached"),
    })
}

/// Interpolation mode for `approx` / `approxfun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApproxMethod {
    /// Piecewise linear interpolation (`method = "linear"`).
    Linear,
    /// Step-function interpolation (`method = "constant"` weighted by `f in [0, 1]`).
    Constant,
}

/// Extrapolation rule outside `[min(x), max(x)]` in `approx` / `approxfun`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ApproxRule {
    /// `rule = 1`: return `NA_real_` outside the knot domain.
    NaOutside,
    /// `rule = 2`: clamp to nearest boundary value (`y[1]` or `y[n]`).
    ClampOutside,
}

/// Deduplicates and sorts finite `(x, y)` knots (averaging `y` on tied `x`, dropping `NA` pairs).
///
/// # Arguments
/// * `xs` - Knot abscissae slice.
/// * `ys` - Knot ordinates slice.
///
/// # Returns
/// `(sorted_unique_x, averaged_y)` vector pair.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `xs.len() != ys.len()`.
fn prepare_sorted_knots(xs: &[RDouble], ys: &[RDouble]) -> RookResult<(Vec<f64>, Vec<f64>)> {
    if xs.len() != ys.len() {
        return Err(RookError::DistributionDomainError {
            distribution: "approx",
            detail: "'x' and 'y' lengths differ".to_owned(),
        });
    }
    let mut pairs = Vec::with_capacity(xs.len());
    for (&xv, &yv) in xs.iter().zip(ys.iter()) {
        if [!xv.is_na_or_nan(), !yv.is_na_or_nan()]
            .into_iter()
            .all(|b| b)
        {
            pairs.push((xv.to_f64(), yv.to_f64()));
        }
    }
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kx = Vec::with_capacity(pairs.len());
    let mut ky = Vec::with_capacity(pairs.len());
    let mut idx = 0_usize;
    while idx < pairs.len() {
        let (x0, mut y_sum) = pairs.get(idx).copied().unwrap_or((0.0, 0.0));
        let mut count = 1_usize;
        let mut next = idx.saturating_add(1);
        while next < pairs.len() {
            let (xn, yn) = pairs.get(next).copied().unwrap_or((0.0, 0.0));
            if (xn - x0).abs() != 0.0 {
                break;
            }
            y_sum += yn;
            count = count.saturating_add(1);
            next = next.saturating_add(1);
        }
        kx.push(x0);
        ky.push(y_sum / usize_to_f64(count));
        idx = next;
    }
    Ok((kx, ky))
}

/// Validated 1-D piecewise linear / step interpolant (`approx` and `approxfun`).
#[derive(Debug, Clone, PartialEq)]
pub struct ApproxInterpolant {
    /// Strictly increasing knot abscissae `x_0 < x_1 < ... < x_{m-1}`.
    pub knots_x: Vec<f64>,
    /// Aggregated knot ordinates `y_0, ..., y_{m-1}`.
    pub knots_y: Vec<f64>,
    /// Linear vs step-constant interpolation method.
    pub method: ApproxMethod,
    /// Left extrapolation rule (`x < x_0`).
    pub rule_left: ApproxRule,
    /// Right extrapolation rule (`x > x_{m-1}`).
    pub rule_right: ApproxRule,
    /// Step weight `f in [0, 1]` used when `method == ApproxMethod::Constant`.
    pub f_weight: f64,
}

impl ApproxInterpolant {
    /// Fits an [`ApproxInterpolant`] from `(xs, ys)` knots.
    ///
    /// # Arguments
    /// * `xs` - Knot abscissae.
    /// * `ys` - Knot ordinates.
    /// * `method` - [`ApproxMethod`].
    /// * `rule_left` - Left boundary [`ApproxRule`].
    /// * `rule_right` - Right boundary [`ApproxRule`].
    /// * `f_weight` - Constant-step weight in `[0, 1]`.
    ///
    /// # Returns
    /// Constructed [`ApproxInterpolant`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on length mismatch, invalid `f_weight`, or
    /// insufficient unique non-`NA` points (`< 2` for `Linear`, `< 1` for `Constant`).
    pub fn fit(
        xs: &[RDouble],
        ys: &[RDouble],
        method: ApproxMethod,
        rule_left: ApproxRule,
        rule_right: ApproxRule,
        f_weight: f64,
    ) -> RookResult<Self> {
        if [!f_weight.is_finite(), !(0.0..=1.0).contains(&f_weight)]
            .into_iter()
            .any(|b| b)
        {
            return Err(RookError::DistributionDomainError {
                distribution: "approx",
                detail: "approx(): invalid f value".to_owned(),
            });
        }
        let (knots_x, knots_y) = prepare_sorted_knots(xs, ys)?;
        let min_pts = match method {
            ApproxMethod::Linear => 2,
            ApproxMethod::Constant => 1,
        };
        if knots_x.len() < min_pts {
            return Err(RookError::DistributionDomainError {
                distribution: "approx",
                detail: format!("need at least {min_pts} non-NA values to interpolate"),
            });
        }
        Ok(Self {
            knots_x,
            knots_y,
            method,
            rule_left,
            rule_right,
            f_weight,
        })
    }

    /// Evaluates the interpolant at a single point `x` (`NA_real_` propagates to `NA_real_`).
    ///
    /// # Arguments
    /// * `x_val` - Query abscissa.
    ///
    /// # Returns
    /// Interpolated [`RDouble`].
    #[must_use]
    pub fn eval_one(&self, x_val: RDouble) -> RDouble {
        if x_val.is_na_or_nan() {
            return RDouble::NA;
        }
        let x = x_val.to_f64();
        let first_x = self.knots_x.first().copied().unwrap_or(0.0);
        let last_x = self.knots_x.last().copied().unwrap_or(0.0);
        let first_y = self.knots_y.first().copied().unwrap_or(0.0);
        let last_y = self.knots_y.last().copied().unwrap_or(0.0);
        if x < first_x {
            return match self.rule_left {
                ApproxRule::NaOutside => RDouble::NA,
                ApproxRule::ClampOutside => RDouble::from_f64(first_y),
            };
        }
        if x > last_x {
            return match self.rule_right {
                ApproxRule::NaOutside => RDouble::NA,
                ApproxRule::ClampOutside => RDouble::from_f64(last_y),
            };
        }
        if (x - last_x).abs() == 0.0 {
            return RDouble::from_f64(last_y);
        }
        // Binary search `i` with `knots_x[i] <= x < knots_x[i + 1]`.
        let pos = self.knots_x.partition_point(|&kx| kx <= x);
        let idx = pos.saturating_sub(1);
        let x0 = self.knots_x.get(idx).copied().unwrap_or(first_x);
        let x1 = self
            .knots_x
            .get(idx.saturating_add(1))
            .copied()
            .unwrap_or(last_x);
        let y0 = self.knots_y.get(idx).copied().unwrap_or(first_y);
        let y1 = self
            .knots_y
            .get(idx.saturating_add(1))
            .copied()
            .unwrap_or(last_y);
        if (x - x0).abs() == 0.0 {
            return RDouble::from_f64(y0);
        }
        let val = match self.method {
            ApproxMethod::Linear => {
                let t = (x - x0) / (x1 - x0);
                t.mul_add(y1 - y0, y0)
            }
            ApproxMethod::Constant => (1.0 - self.f_weight).mul_add(y0, self.f_weight * y1),
        };
        RDouble::from_f64(val)
    }

    /// Evaluates the interpolant over a slice of query points `xout`.
    ///
    /// # Arguments
    /// * `xout` - Query slice.
    ///
    /// # Returns
    /// Vector of interpolated [`RDouble`] values.
    #[must_use]
    pub fn eval_slice(&self, xout: &[RDouble]) -> Vec<RDouble> {
        xout.iter().map(|&x| self.eval_one(x)).collect()
    }
}

/// Cubic spline boundary / monotonicity method (`spline` & `splinefun`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplineMethod {
    /// `"fmm"`: Forsythe, Malcolm & Moler exact cubic polynomial end conditions.
    Fmm,
    /// `"natural"`: Natural cubic spline (`S''(x_1) = S''(x_n) = 0`).
    Natural,
    /// `"periodic"`: Periodic cubic spline (`y_1 == y_n`, matching `S'` and `S''` at endpoints).
    Periodic,
    /// `"monoH.FC"`: Fritsch & Carlson (1980) monotone piecewise cubic Hermite interpolant.
    MonoHFC,
}

impl SplineMethod {
    /// Parses an R `spline` / `splinefun` method name into [`SplineMethod`].
    ///
    /// # Arguments
    /// * `s` - `"fmm"`, `"natural"`, `"periodic"`, or `"monoH.FC"`.
    ///
    /// # Returns
    /// Parsed [`SplineMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "fmm" => Ok(Self::Fmm),
            "natural" => Ok(Self::Natural),
            "periodic" => Ok(Self::Periodic),
            "monoH.FC" => Ok(Self::MonoHFC),
            other => Err(RookError::DistributionDomainError {
                distribution: "spline",
                detail: format!("invalid spline method '{other}'"),
            }),
        }
    }
}

/// Fitted piecewise cubic polynomial `S_i(x) = y_i + b_i dx + c_i dx^2 + d_i dx^3` (`dx = x - x_i`).
#[derive(Debug, Clone, PartialEq)]
pub struct CubicSplineModel {
    /// Strictly increasing knot abscissae (`len == n >= 2`).
    pub knots_x: Vec<f64>,
    /// Knot ordinates `y_i` (`len == n`).
    pub knots_y: Vec<f64>,
    /// First-derivative coefficients `b_i = S'(x_i)` (`len == n`).
    pub coef_b: Vec<f64>,
    /// Quadratic coefficients `c_i = S''(x_i) / 2` (`len == n`).
    pub coef_c: Vec<f64>,
    /// Cubic coefficients `d_i = S'''(x_i+) / 6` (`len == n`).
    pub coef_d: Vec<f64>,
    /// Spline construction method (controls periodic wrap-around & natural linear extrapolation).
    pub method: SplineMethod,
}

impl CubicSplineModel {
    /// Fits a [`CubicSplineModel`] to `(xs, ys)` under `method`.
    ///
    /// # Arguments
    /// * `xs` - Knot abscissae.
    /// * `ys` - Knot ordinates.
    /// * `method` - [`SplineMethod`].
    ///
    /// # Returns
    /// Fitted [`CubicSplineModel`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] if fewer than 2 unique non-`NA` knots exist,
    /// or if `method == SplineMethod::Periodic` and `y[0] != y[n - 1]`.
    pub fn fit(xs: &[RDouble], ys: &[RDouble], method: SplineMethod) -> RookResult<Self> {
        let (kx, ky) = prepare_sorted_knots(xs, ys)?;
        let n = kx.len();
        if n < 2 {
            return Err(RookError::DistributionDomainError {
                distribution: "spline",
                detail: "need at least 2 unique non-NA points for spline()".to_owned(),
            });
        }
        if method == SplineMethod::Periodic {
            let y_first = ky.first().copied().unwrap_or(0.0);
            let y_last = ky.last().copied().unwrap_or(0.0);
            if (y_first - y_last).abs() > 1e-12 * (1.0 + y_first.abs().max(y_last.abs())) {
                return Err(RookError::DistributionDomainError {
                    distribution: "spline",
                    detail: "spline: first and last y values must be equal for 'periodic'"
                        .to_owned(),
                });
            }
        }
        if n == 2 {
            let h = kx.get(1).copied().unwrap_or(1.0) - kx.first().copied().unwrap_or(0.0);
            let slope = if method == SplineMethod::Periodic {
                0.0
            } else {
                (ky.get(1).copied().unwrap_or(0.0) - ky.first().copied().unwrap_or(0.0)) / h
            };
            return Ok(Self {
                knots_x: kx,
                knots_y: ky,
                coef_b: vec![slope, slope],
                coef_c: vec![0.0, 0.0],
                coef_d: vec![0.0, 0.0],
                method,
            });
        }
        match method {
            SplineMethod::Natural | SplineMethod::Fmm => {
                Ok(fit_natural_or_fmm_spline(kx, ky, method))
            }
            SplineMethod::Periodic => Ok(fit_periodic_spline(kx, ky)),
            SplineMethod::MonoHFC => Ok(fit_fritsch_carlson_spline(kx, ky)),
        }
    }

    /// Evaluates the fitted cubic spline (or derivative `deriv` in `0..=3`) at `x_val`.
    ///
    /// # Arguments
    /// * `x_val` - Query abscissa.
    /// * `deriv` - Derivative order (`0` = value, `1` = `S'`, `2` = `S''`, `3` = `S'''`).
    ///
    /// # Returns
    /// Evaluated [`RDouble`] (`0.0` for `deriv > 3`, `NA_real_` for `NA` input).
    #[must_use]
    pub fn eval_one(&self, x_val: RDouble, deriv: usize) -> RDouble {
        if x_val.is_na_or_nan() {
            return RDouble::NA;
        }
        if deriv > 3 {
            return RDouble::ZERO;
        }
        let n_knots = self.knots_x.len();
        let x_first = self.knots_x.first().copied().unwrap_or(0.0);
        let x_last = self.knots_x.last().copied().unwrap_or(0.0);
        let mut x_pt = x_val.to_f64();
        if self.method == SplineMethod::Periodic {
            let period = x_last - x_first;
            x_pt = x_first + (x_pt - x_first).rem_euclid(period);
        }
        // Natural splines extrapolate linearly outside `[x_0, x_{n-1}]` (`c = d = 0` outside).
        if self.method == SplineMethod::Natural
            && ![x_pt >= x_first, x_pt <= x_last].into_iter().all(|b| b)
        {
            let (xb, yb, bb) = if x_pt < x_first {
                (
                    x_first,
                    self.knots_y.first().copied().unwrap_or(0.0),
                    self.coef_b.first().copied().unwrap_or(0.0),
                )
            } else {
                (
                    x_last,
                    self.knots_y.last().copied().unwrap_or(0.0),
                    self.coef_b.last().copied().unwrap_or(0.0),
                )
            };
            let dx = x_pt - xb;
            let res = match deriv {
                0 => bb.mul_add(dx, yb),
                1 => bb,
                _ => 0.0,
            };
            return RDouble::from_f64(res);
        }
        let seg = if x_pt <= x_first {
            0
        } else if x_pt >= x_last {
            n_knots.saturating_sub(2)
        } else {
            self.knots_x
                .partition_point(|&kx| kx <= x_pt)
                .saturating_sub(1)
                .min(n_knots.saturating_sub(2))
        };
        let dx = x_pt - self.knots_x.get(seg).copied().unwrap_or(0.0);
        let y_seg = self.knots_y.get(seg).copied().unwrap_or(0.0);
        let b_seg = self.coef_b.get(seg).copied().unwrap_or(0.0);
        let c_seg = self.coef_c.get(seg).copied().unwrap_or(0.0);
        let d_seg = self.coef_d.get(seg).copied().unwrap_or(0.0);
        let val = match deriv {
            0 => dx.mul_add(dx.mul_add(d_seg.mul_add(dx, c_seg), b_seg), y_seg),
            1 => dx.mul_add((3.0 * d_seg).mul_add(dx, 2.0 * c_seg), b_seg),
            2 => (6.0 * d_seg).mul_add(dx, 2.0 * c_seg),
            _ => 6.0 * d_seg,
        };
        RDouble::from_f64(val)
    }

    /// Evaluates the spline (or `deriv`-th derivative) over a slice `xout`.
    ///
    /// # Arguments
    /// * `xout` - Query abscissae.
    /// * `deriv` - Derivative order (`0..=3`).
    ///
    /// # Returns
    /// Vector of evaluated [`RDouble`] values.
    #[must_use]
    pub fn eval_slice(&self, xout: &[RDouble], deriv: usize) -> Vec<RDouble> {
        xout.iter().map(|&x| self.eval_one(x, deriv)).collect()
    }
}

/// Solves a symmetric/general tridiagonal linear system `l_i x_{i-1} + diag_i x_i + u_i x_{i+1} = rhs_i`.
///
/// # Arguments
/// * `lower` - Subdiagonal entries of length `m - 1`.
/// * `diag` - Main diagonal entries of length `m`.
/// * `upper` - Superdiagonal entries of length `m - 1`.
/// * `rhs` - Right-hand side vector of length `m`.
///
/// # Returns
/// Solution vector of length `m`.
#[must_use]
fn solve_tridiagonal(
    lower: &[f64],
    mut diag: Vec<f64>,
    upper: &[f64],
    mut rhs: Vec<f64>,
) -> Vec<f64> {
    let m = diag.len();
    for i in 1..m {
        let prev_d = diag.get(i.saturating_sub(1)).copied().unwrap_or(1.0);
        let factor = lower.get(i.saturating_sub(1)).copied().unwrap_or(0.0) / prev_d;
        let prev_u = upper.get(i.saturating_sub(1)).copied().unwrap_or(0.0);
        let cur_d = diag.get(i).copied().unwrap_or(1.0);
        let _ = diag
            .get_mut(i)
            .map(|s| core::mem::replace(s, factor.mul_add(-prev_u, cur_d)));
        let prev_r = rhs.get(i.saturating_sub(1)).copied().unwrap_or(0.0);
        let cur_r = rhs.get(i).copied().unwrap_or(0.0);
        let _ = rhs
            .get_mut(i)
            .map(|s| core::mem::replace(s, factor.mul_add(-prev_r, cur_r)));
    }
    let mut sol = vec![0.0_f64; m];
    let last = m.saturating_sub(1);
    let last_val = rhs.get(last).copied().unwrap_or(0.0) / diag.get(last).copied().unwrap_or(1.0);
    let _ = sol.get_mut(last).map(|s| core::mem::replace(s, last_val));
    for i in (0..last).rev() {
        let r_i = rhs.get(i).copied().unwrap_or(0.0);
        let u_i = upper.get(i).copied().unwrap_or(0.0);
        let next_x = sol.get(i.saturating_add(1)).copied().unwrap_or(0.0);
        let d_i = diag.get(i).copied().unwrap_or(1.0);
        let val = u_i.mul_add(-next_x, r_i) / d_i;
        let _ = sol.get_mut(i).map(|s| core::mem::replace(s, val));
    }
    sol
}

/// Fits `"natural"` or `"fmm"` (not-a-knot third-derivative continuity at `x_1` and `x_{n-2}`) cubic spline.
///
/// # Arguments
/// * `kx` - Strictly increasing knot abscissae (`len >= 3`).
/// * `ky` - Knot ordinates.
/// * `method` - [`SplineMethod::Natural`] or [`SplineMethod::Fmm`].
///
/// # Returns
/// Fitted [`CubicSplineModel`].
#[must_use]
fn fit_natural_or_fmm_spline(kx: Vec<f64>, ky: Vec<f64>, method: SplineMethod) -> CubicSplineModel {
    let n = kx.len();
    let segs = n.saturating_sub(1);
    let mut h = Vec::with_capacity(segs);
    let mut slope = Vec::with_capacity(segs);
    for i in 0..segs {
        let hi =
            kx.get(i.saturating_add(1)).copied().unwrap_or(0.0) - kx.get(i).copied().unwrap_or(0.0);
        let si = (ky.get(i.saturating_add(1)).copied().unwrap_or(0.0)
            - ky.get(i).copied().unwrap_or(0.0))
            / hi;
        h.push(hi);
        slope.push(si);
    }
    let c_vec = if [n == 3, method == SplineMethod::Fmm].into_iter().all(|b| b) {
        // Exact single cubic passing through all 3 points!
        let h0 = h.first().copied().unwrap_or(1.0);
        let h1 = h.get(1).copied().unwrap_or(1.0);
        let c_const = (slope.get(1).copied().unwrap_or(0.0)
            - slope.first().copied().unwrap_or(0.0))
            / (h0 + h1);
        vec![c_const, c_const, c_const]
    } else if method == SplineMethod::Natural {
        let m = n.saturating_sub(2);
        let mut lower = Vec::with_capacity(m.saturating_sub(1));
        let mut diag = Vec::with_capacity(m);
        let mut upper = Vec::with_capacity(m.saturating_sub(1));
        let mut rhs = Vec::with_capacity(m);
        for i in 1..segs {
            let hm1 = h.get(i.saturating_sub(1)).copied().unwrap_or(1.0);
            let hi = h.get(i).copied().unwrap_or(1.0);
            diag.push(2.0 * (hm1 + hi));
            rhs.push(
                3.0 * (slope.get(i).copied().unwrap_or(0.0)
                    - slope.get(i.saturating_sub(1)).copied().unwrap_or(0.0)),
            );
            if i < segs.saturating_sub(1) {
                lower.push(hi);
                upper.push(hi);
            }
        }
        let interior = solve_tridiagonal(&lower, diag, &upper, rhs);
        let mut all_c = Vec::with_capacity(n);
        all_c.push(0.0);
        all_c.extend(interior);
        all_c.push(0.0);
        all_c
    } else {
        // Forsythe-Malcolm-Moler (`n >= 4`) not-a-knot boundary conditions (`d_0 == d_1`, `d_{n-3} == d_{n-2}`).
        let mut mat = DenseMatrix::zeros(n, n);
        let mut rhs = DenseMatrix::zeros(n, 1);
        let h0 = h.first().copied().unwrap_or(1.0);
        let h1 = h.get(1).copied().unwrap_or(1.0);
        mat.set(0, 0, h1);
        mat.set(0, 1, -(h0 + h1));
        mat.set(0, 2, h0);
        for i in 1..segs {
            let hm1 = h.get(i.saturating_sub(1)).copied().unwrap_or(1.0);
            let hi = h.get(i).copied().unwrap_or(1.0);
            mat.set(i, i.saturating_sub(1), hm1);
            mat.set(i, i, 2.0 * (hm1 + hi));
            mat.set(i, i.saturating_add(1), hi);
            rhs.set(
                i,
                0,
                3.0 * (slope.get(i).copied().unwrap_or(0.0)
                    - slope.get(i.saturating_sub(1)).copied().unwrap_or(0.0)),
            );
        }
        let hn2 = h.get(segs.saturating_sub(2)).copied().unwrap_or(1.0);
        let hn1 = h.get(segs.saturating_sub(1)).copied().unwrap_or(1.0);
        mat.set(segs, n.saturating_sub(3), hn1);
        mat.set(segs, n.saturating_sub(2), -(hn2 + hn1));
        mat.set(segs, segs, hn2);
        clean_room_blocked_solve(&mat, &rhs).map_or_default(|sol| sol.data)
    };
    build_spline_from_c(kx, ky, &h, &slope, c_vec, method)
}

/// Fits a `"periodic"` cubic spline via cyclic system solve (`n >= 3`).
///
/// # Arguments
/// * `kx` - Strictly increasing knot abscissae (`len >= 3`).
/// * `ky` - Knot ordinates (`ky[0] == ky[n - 1]`).
///
/// # Returns
/// Fitted periodic [`CubicSplineModel`].
#[must_use]
fn fit_periodic_spline(kx: Vec<f64>, ky: Vec<f64>) -> CubicSplineModel {
    let n = kx.len();
    let m = n.saturating_sub(1);
    let mut h = Vec::with_capacity(m);
    let mut slope = Vec::with_capacity(m);
    for i in 0..m {
        let hi =
            kx.get(i.saturating_add(1)).copied().unwrap_or(0.0) - kx.get(i).copied().unwrap_or(0.0);
        let si = (ky.get(i.saturating_add(1)).copied().unwrap_or(0.0)
            - ky.get(i).copied().unwrap_or(0.0))
            / hi;
        h.push(hi);
        slope.push(si);
    }
    let mut mat = DenseMatrix::zeros(m, m);
    let mut rhs = DenseMatrix::zeros(m, 1);
    for i in 0..m {
        let prev = if i == 0 {
            m.saturating_sub(1)
        } else {
            i.saturating_sub(1)
        };
        let next = (i.saturating_add(1)).checked_rem(m).unwrap_or(0);
        let h_prev = h.get(prev).copied().unwrap_or(1.0);
        let h_cur = h.get(i).copied().unwrap_or(1.0);
        mat.set(i, prev, h_prev);
        mat.set(i, i, 2.0 * (h_prev + h_cur));
        mat.set(i, next, mat.get(i, next) + h_cur);
        let s_cur = slope.get(i).copied().unwrap_or(0.0);
        let s_prev = slope.get(prev).copied().unwrap_or(0.0);
        rhs.set(i, 0, 3.0 * (s_cur - s_prev));
    }
    let mut c_vec = clean_room_blocked_solve(&mat, &rhs).map_or_default(|sol| sol.data);
    let c0 = c_vec.first().copied().unwrap_or(0.0);
    c_vec.push(c0);
    build_spline_from_c(kx, ky, &h, &slope, c_vec, SplineMethod::Periodic)
}

/// Recovers `(b_i, c_i, d_i)` from `c_i = S''(x_i) / 2` across all `n` knots.
///
/// # Arguments
/// * `kx` - Knot abscissae.
/// * `ky` - Knot ordinates.
/// * `h` - Knot spacings `x_{i+1} - x_i`.
/// * `slope` - Secant slopes `(y_{i+1} - y_i) / h_i`.
/// * `c_vec` - Quadratic coefficients `c_i`.
/// * `method` - [`SplineMethod`].
///
/// # Returns
/// Constructed [`CubicSplineModel`].
#[must_use]
fn build_spline_from_c(
    kx: Vec<f64>,
    ky: Vec<f64>,
    h: &[f64],
    slope: &[f64],
    c_vec: Vec<f64>,
    method: SplineMethod,
) -> CubicSplineModel {
    let n = kx.len();
    let segs = n.saturating_sub(1);
    let mut coef_b = vec![0.0_f64; n];
    let mut coef_d = vec![0.0_f64; n];
    for i in 0..segs {
        let hi = h.get(i).copied().unwrap_or(1.0);
        let si = slope.get(i).copied().unwrap_or(0.0);
        let ci = c_vec.get(i).copied().unwrap_or(0.0);
        let ci1 = c_vec.get(i.saturating_add(1)).copied().unwrap_or(0.0);
        let bi = (hi / 3.0).mul_add(-2.0_f64.mul_add(ci, ci1), si);
        let di = (ci1 - ci) / (3.0 * hi);
        let _ = coef_b.get_mut(i).map(|s| core::mem::replace(s, bi));
        let _ = coef_d.get_mut(i).map(|s| core::mem::replace(s, di));
    }
    // Endpoint slope `S'(x_{n-1})` from last segment.
    let last_seg = segs.saturating_sub(1);
    let h_last = h.get(last_seg).copied().unwrap_or(1.0);
    let b_prev = coef_b.get(last_seg).copied().unwrap_or(0.0);
    let c_prev = c_vec.get(last_seg).copied().unwrap_or(0.0);
    let d_prev = coef_d.get(last_seg).copied().unwrap_or(0.0);
    let b_end = h_last.mul_add((3.0 * d_prev).mul_add(h_last, 2.0 * c_prev), b_prev);
    let _ = coef_b.get_mut(segs).map(|s| core::mem::replace(s, b_end));
    CubicSplineModel {
        knots_x: kx,
        knots_y: ky,
        coef_b,
        coef_c: c_vec,
        coef_d,
        method,
    }
}

/// Fits Fritsch & Carlson (1980) monotone piecewise cubic Hermite spline (`"monoH.FC"`, `n >= 3`).
///
/// # Arguments
/// * `kx` - Strictly increasing knot abscissae (`len >= 3`).
/// * `ky` - Knot ordinates.
///
/// # Returns
/// Monotone [`CubicSplineModel`].
#[must_use]
fn fit_fritsch_carlson_spline(kx: Vec<f64>, ky: Vec<f64>) -> CubicSplineModel {
    let n = kx.len();
    let segs = n.saturating_sub(1);
    let mut h = Vec::with_capacity(segs);
    let mut delta = Vec::with_capacity(segs);
    for i in 0..segs {
        let hi =
            kx.get(i.saturating_add(1)).copied().unwrap_or(0.0) - kx.get(i).copied().unwrap_or(0.0);
        let di = (ky.get(i.saturating_add(1)).copied().unwrap_or(0.0)
            - ky.get(i).copied().unwrap_or(0.0))
            / hi;
        h.push(hi);
        delta.push(di);
    }
    let mut m_slopes = vec![0.0_f64; n];
    let d0 = delta.first().copied().unwrap_or(0.0);
    let dn = delta.last().copied().unwrap_or(0.0);
    let _ = m_slopes.get_mut(0).map(|s| core::mem::replace(s, d0));
    let _ = m_slopes.get_mut(segs).map(|s| core::mem::replace(s, dn));
    for i in 1..segs {
        let dm1 = delta.get(i.saturating_sub(1)).copied().unwrap_or(0.0);
        let di = delta.get(i).copied().unwrap_or(0.0);
        let mi = if dm1 * di <= 0.0 {
            0.0
        } else {
            f64::midpoint(dm1, di)
        };
        let _ = m_slopes.get_mut(i).map(|s| core::mem::replace(s, mi));
    }
    // Fritsch-Carlson circle clamping `alpha^2 + beta^2 <= 9`.
    for i in 0..segs {
        let di = delta.get(i).copied().unwrap_or(0.0);
        if di == 0.0 {
            let _ = m_slopes.get_mut(i).map(|s| core::mem::replace(s, 0.0));
            let _ = m_slopes
                .get_mut(i.saturating_add(1))
                .map(|s| core::mem::replace(s, 0.0));
        } else {
            let alpha = m_slopes.get(i).copied().unwrap_or(0.0) / di;
            let beta = m_slopes.get(i.saturating_add(1)).copied().unwrap_or(0.0) / di;
            let rad = alpha.hypot(beta);
            if rad > 3.0 {
                let tau = 3.0 / rad;
                let _ = m_slopes
                    .get_mut(i)
                    .map(|s| core::mem::replace(s, tau * alpha * di));
                let _ = m_slopes
                    .get_mut(i.saturating_add(1))
                    .map(|s| core::mem::replace(s, tau * beta * di));
            }
        }
    }
    let mut coef_c = vec![0.0_f64; n];
    let mut coef_d = vec![0.0_f64; n];
    for i in 0..segs {
        let hi = h.get(i).copied().unwrap_or(1.0);
        let di = delta.get(i).copied().unwrap_or(0.0);
        let b0 = m_slopes.get(i).copied().unwrap_or(0.0);
        let b1 = m_slopes.get(i.saturating_add(1)).copied().unwrap_or(0.0);
        let ci = (3.0_f64.mul_add(di, -2.0 * b0) - b1) / hi;
        let d_cubic = 2.0_f64.mul_add(-di, b0 + b1) / (hi * hi);
        let _ = coef_c.get_mut(i).map(|s| core::mem::replace(s, ci));
        let _ = coef_d.get_mut(i).map(|s| core::mem::replace(s, d_cubic));
    }
    CubicSplineModel {
        knots_x: kx,
        knots_y: ky,
        coef_b: m_slopes,
        coef_c,
        coef_d,
        method: SplineMethod::MonoHFC,
    }
}

// ============================================================================
// 4. Numerical Optimization (`optimize`, `optim`, `nlminb`, `nlm`)
// ============================================================================

/// Result of 1-D Brent optimization (`optimize` / `optimise`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Optimize1dResult {
    /// Optimizer location (`$minimum` or `$maximum`).
    pub location: f64,
    /// Objective value at `location` (`$objective`).
    pub objective: f64,
}

/// Minimizes (or maximizes when `maximum == true`) a 1-D function on `[lower, upper]` via Brent's
/// golden-section + parabolic interpolation method (`Brent 1973`).
///
/// # Arguments
/// * `func` - Fallible scalar objective `f(x)`.
/// * `lower` - Finite lower interval bound.
/// * `upper` - Finite upper interval bound (`lower < upper`).
/// * `maximum` - `true` to maximize `func`, `false` to minimize `func`.
/// * `tol` - Convergence tolerance (`> 0`).
///
/// # Returns
/// Converged [`Optimize1dResult`].
///
/// # Errors
/// Propagates objective errors or [`RookError::DistributionDomainError`] on invalid bounds/tolerance.
pub fn optimize_1d_brent(
    func: ScalarCallback<'_>,
    lower: f64,
    upper: f64,
    maximum: bool,
    tol: f64,
) -> RookResult<Optimize1dResult> {
    if [
        !lower.is_finite(),
        !upper.is_finite(),
        lower >= upper,
        !tol.is_finite(),
        tol <= 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "optimize",
            detail: "invalid interval or tolerance in optimize()".to_owned(),
        });
    }
    let sign = if maximum { -1.0 } else { 1.0 };
    // Squared inverse golden ratio `(3 - sqrt(5)) / 2`.
    let golden_c = 0.381_966_011_250_105_15_f64;
    let sqrt_eps = f64::EPSILON.sqrt();

    let mut lo_a = lower;
    let mut hi_b = upper;
    let mut best_x = golden_c.mul_add(hi_b - lo_a, lo_a);
    let mut sec_w = best_x;
    let mut third_v = best_x;
    let mut fx = sign * func(best_x)?;
    let mut fw = fx;
    let mut fv = fx;
    let mut d_step = 0.0_f64;
    let mut e_step = 0.0_f64;

    for _ in 0..200 {
        let xm = f64::midpoint(lo_a, hi_b);
        let tol1 = sqrt_eps.mul_add(best_x.abs(), tol / 3.0);
        let tol2 = 2.0 * tol1;
        if (best_x - xm).abs() <= 0.5_f64.mul_add(-(hi_b - lo_a), tol2) {
            break;
        }
        (d_step, e_step) = brent_min_step(
            lo_a, hi_b, best_x, sec_w, third_v, fx, fw, fv, xm, tol1, tol2, golden_c, d_step,
            e_step,
        );
        let cand_u = if d_step.abs() >= tol1 {
            best_x + d_step
        } else {
            best_x + tol1.copysign(d_step)
        };
        let fu = sign * func(cand_u)?;
        if fu <= fx {
            if cand_u >= best_x {
                lo_a = best_x;
            } else {
                hi_b = best_x;
            }
            third_v = sec_w;
            fv = fw;
            sec_w = best_x;
            fw = fx;
            best_x = cand_u;
            fx = fu;
        } else {
            if cand_u < best_x {
                lo_a = cand_u;
            } else {
                hi_b = cand_u;
            }
            if [fu <= fw, (sec_w - best_x).abs() == 0.0]
                .into_iter()
                .any(|cond| cond)
            {
                third_v = sec_w;
                fv = fw;
                sec_w = cand_u;
                fw = fu;
            } else if [
                fu <= fv,
                (third_v - best_x).abs() == 0.0,
                (third_v - sec_w).abs() == 0.0,
            ]
            .into_iter()
            .any(|cond| cond)
            {
                third_v = cand_u;
                fv = fu;
            }
        }
    }
    Ok(Optimize1dResult {
        location: best_x,
        objective: sign * fx,
    })
}

/// Computes one parabolic or golden-section step `(d_step, e_step)` in [`optimize_1d_brent`].
///
/// # Arguments
/// * `lo_a` - Active bracket lower bound.
/// * `hi_b` - Active bracket upper bound.
/// * `best_x` - Best abscissa so far.
/// * `sec_w` - Second-best abscissa.
/// * `third_v` - Previous value of `sec_w`.
/// * `fx` - Objective at `best_x`.
/// * `fw` - Objective at `sec_w`.
/// * `fv` - Objective at `third_v`.
/// * `xm` - Midpoint of `[lo_a, hi_b]`.
/// * `tol1` - Primary tolerance.
/// * `tol2` - `2 * tol1`.
/// * `golden_c` - Squared inverse golden ratio.
/// * `d_prev` - Previous step `d`.
/// * `e_prev` - Penultimate step `e`.
///
/// # Returns
/// `(d_step, e_step)` pair.
#[expect(
    clippy::too_many_arguments,
    reason = "scalar state tuple for Brent 1-D parabolic/golden-section step"
)]
#[must_use]
fn brent_min_step(
    lo_a: f64,
    hi_b: f64,
    best_x: f64,
    sec_w: f64,
    third_v: f64,
    fx: f64,
    fw: f64,
    fv: f64,
    xm: f64,
    tol1: f64,
    tol2: f64,
    golden_c: f64,
    d_prev: f64,
    e_prev: f64,
) -> (f64, f64) {
    if e_prev.abs() > tol1 {
        let r_term = (best_x - sec_w) * (fx - fv);
        let mut q_den = (best_x - third_v) * (fx - fw);
        let mut p_num = (best_x - third_v).mul_add(q_den, -(best_x - sec_w) * r_term);
        q_den = 2.0 * (q_den - r_term);
        if q_den > 0.0 {
            p_num = -p_num;
        } else {
            q_den = -q_den;
        }
        if [
            p_num.abs() < (0.5 * q_den * e_prev).abs(),
            p_num > q_den * (lo_a - best_x),
            p_num < q_den * (hi_b - best_x),
        ]
        .into_iter()
        .all(|cond| cond)
        {
            let mut d_new = p_num / q_den;
            let u_cand = best_x + d_new;
            if [u_cand - lo_a < tol2, hi_b - u_cand < tol2]
                .into_iter()
                .any(|cond| cond)
            {
                d_new = tol1.copysign(xm - best_x);
            }
            return (d_new, d_prev);
        }
    }
    let e_gold = if best_x >= xm {
        lo_a - best_x
    } else {
        hi_b - best_x
    };
    (golden_c * e_gold, e_gold)
}

/// Multivariate optimization algorithm for R's `optim(par, fn, gr, method, ...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptimMethod {
    /// `"Nelder-Mead"`: derivative-free downhill simplex.
    NelderMead,
    /// `"BFGS"`: quasi-Newton inverse-Hessian update with Armijo line search.
    Bfgs,
    /// `"CG"`: Polak-Ribiere+ nonlinear conjugate gradient.
    Cg,
    /// `"L-BFGS-B"`: box-constrained limited-memory quasi-Newton (`lower <= x <= upper`).
    LBfgsB,
    /// `"SANN"`: Belisle (1992) simulated annealing with [`SessionRng`] Gaussian proposals.
    Sann,
}

impl OptimMethod {
    /// Parses an R `optim` `method` name into [`OptimMethod`].
    ///
    /// # Arguments
    /// * `s` - `"Nelder-Mead"`, `"BFGS"`, `"CG"`, `"L-BFGS-B"`, or `"SANN"`.
    ///
    /// # Returns
    /// Parsed [`OptimMethod`].
    ///
    /// # Errors
    /// Returns [`RookError::DistributionDomainError`] on unknown method names.
    pub fn from_r_str(s: &str) -> RookResult<Self> {
        match s {
            "Nelder-Mead" => Ok(Self::NelderMead),
            "BFGS" => Ok(Self::Bfgs),
            "CG" => Ok(Self::Cg),
            "L-BFGS-B" => Ok(Self::LBfgsB),
            "SANN" => Ok(Self::Sann),
            other => Err(RookError::DistributionDomainError {
                distribution: "optim",
                detail: format!("unknown 'optim' method '{other}'"),
            }),
        }
    }
}

/// Control configuration for [`optim_multivariate`].
#[derive(Debug, Clone, PartialEq)]
pub struct OptimConfig {
    /// Selected optimization algorithm.
    pub method: OptimMethod,
    /// Maximum iterations (`default: 500` for `NelderMead`, `1000` for `SANN`, `100` for gradient methods).
    pub maxit: usize,
    /// Relative convergence tolerance (`default: 1e-8`).
    pub reltol: f64,
    /// Absolute function convergence tolerance (`default: -inf`).
    pub abstol: f64,
    /// Objective scaling factor (`< 0` maximizes!).
    pub fnscale: f64,
    /// Finite-difference step size (`default: 1e-3`).
    pub ndeps: f64,
    /// Optional component-wise lower bounds (`L-BFGS-B`).
    pub lower: Vec<f64>,
    /// Optional component-wise upper bounds (`L-BFGS-B`).
    pub upper: Vec<f64>,
    /// Initial `SANN` temperature (`default: 10.0`).
    pub temp: f64,
    /// Evaluations per temperature plateau in `SANN` (`default: 10`).
    pub tmax: usize,
    /// Whether to compute the `n x n` central finite-difference Hessian at the solution.
    pub compute_hessian: bool,
}

impl Default for OptimConfig {
    /// Returns R's default [`OptimConfig`] (`NelderMead`, `maxit = 500`, `reltol = 1e-8`).
    ///
    /// # Returns
    /// Default [`OptimConfig`].
    fn default() -> Self {
        Self {
            method: OptimMethod::NelderMead,
            maxit: 500,
            reltol: 1e-8,
            abstol: f64::NEG_INFINITY,
            fnscale: 1.0,
            ndeps: 1e-3,
            lower: Vec::new(),
            upper: Vec::new(),
            temp: 10.0,
            tmax: 10,
            compute_hessian: false,
        }
    }
}

/// Result returned by [`optim_multivariate`] matching R's `optim()` named list.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimResult {
    /// Optimal parameter vector (`$par`).
    pub par: Vec<f64>,
    /// Unscaled objective value at `par` (`$value`).
    pub value: f64,
    /// Function evaluation count (`$counts["function"]`).
    pub fn_counts: usize,
    /// Gradient evaluation count (`$counts["gradient"]`, `None` for `NelderMead` / `Sann`).
    pub gr_counts: Option<usize>,
    /// Convergence code (`0` = converged, `1` = `maxit` reached).
    pub convergence: i32,
    /// Diagnostic message string (`$message`).
    pub message: String,
    /// Optional numerical Hessian matrix (`$hessian`, unscaled).
    pub hessian: Option<DenseMatrix>,
}

/// Mutable evaluation counter pair `(fn_counts, gr_counts)` shared across optimizer steps.
struct EvalCounters {
    /// Objective evaluation count.
    fn_counts: usize,
    /// Gradient evaluation count.
    gr_counts: usize,
}

/// Evaluates analytical or central finite-difference gradient of `func` at `x`.
///
/// # Arguments
/// * `x` - Current parameter vector.
/// * `cfg` - Active [`OptimConfig`] (`fnscale`, `ndeps`).
/// * `bounds` - Optional `(lower, upper)` box bounds.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional analytical gradient callback.
/// * `counts` - Mutable [`EvalCounters`].
///
/// # Returns
/// Scaled gradient vector of length `x.len()`.
///
/// # Errors
/// Propagates callback errors or [`RookError::DistributionDomainError`] if `grad_fn` returns wrong length.
fn eval_grad_or_fd(
    x: &[f64],
    cfg: &OptimConfig,
    bounds: Option<(&[f64], &[f64])>,
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    counts: &mut EvalCounters,
) -> RookResult<Vec<f64>> {
    counts.gr_counts = counts.gr_counts.saturating_add(1);
    if let Some(g_cb) = grad_fn.as_deref_mut() {
        let raw_g = g_cb(x)?;
        if raw_g.len() != x.len() {
            return Err(RookError::DistributionDomainError {
                distribution: "optim",
                detail: format!(
                    "gradient in optim evaluated to length {}, expected {}",
                    raw_g.len(),
                    x.len()
                ),
            });
        }
        return Ok(raw_g.into_iter().map(|v| v / cfg.fnscale).collect());
    }
    let n = x.len();
    let mut grad = Vec::with_capacity(n);
    let mut probe = x.to_vec();
    let eps_base = cfg.ndeps.max(1e-8);
    for i in 0..n {
        let xi = x.get(i).copied().unwrap_or(0.0);
        let h = eps_base * xi.abs().max(1.0);
        let (xp, xm) = if let Some((lo_s, hi_s)) = bounds {
            let lo = lo_s.get(i).copied().unwrap_or(f64::NEG_INFINITY);
            let hi = hi_s.get(i).copied().unwrap_or(f64::INFINITY);
            ((xi + h).min(hi), (xi - h).max(lo))
        } else {
            (xi + h, xi - h)
        };
        let span = xp - xm;
        if span <= 0.0 {
            grad.push(0.0);
            continue;
        }
        let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xp));
        counts.fn_counts = counts.fn_counts.saturating_add(1);
        let fp = func(&probe)? / cfg.fnscale;
        let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xm));
        counts.fn_counts = counts.fn_counts.saturating_add(1);
        let fm = func(&probe)? / cfg.fnscale;
        let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi));
        grad.push((fp - fm) / span);
    }
    Ok(grad)
}

/// Computes the `n x n` symmetric central finite-difference Hessian of `func` at `par`.
///
/// # Arguments
/// * `func` - Objective callback.
/// * `par` - Evaluation point.
/// * `ndeps` - Step scale (`> 0`).
///
/// # Returns
/// Symmetric [`DenseMatrix`] Hessian.
///
/// # Errors
/// Propagates objective callback errors.
pub fn numerical_hessian(
    func: MultivariateObj<'_>,
    par: &[f64],
    ndeps: f64,
) -> RookResult<DenseMatrix> {
    let n = par.len();
    let mut hess = DenseMatrix::zeros(n, n);
    let f0 = func(par)?;
    let mut probe = par.to_vec();
    let step_scale = ndeps.max(1e-4);
    for i in 0..n {
        let xi = par.get(i).copied().unwrap_or(0.0);
        let hi = step_scale * xi.abs().max(1.0);
        let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi + hi));
        let fp = func(&probe)?;
        let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi - hi));
        let fm = func(&probe)?;
        let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi));
        hess.set(i, i, (2.0_f64.mul_add(-f0, fp) + fm) / (hi * hi));

        for j in i.saturating_add(1)..n {
            let xj = par.get(j).copied().unwrap_or(0.0);
            let hj = step_scale * xj.abs().max(1.0);
            let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi + hi));
            let _ = probe.get_mut(j).map(|s| core::mem::replace(s, xj + hj));
            let fpp = func(&probe)?;
            let _ = probe.get_mut(j).map(|s| core::mem::replace(s, xj - hj));
            let fpm = func(&probe)?;
            let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi - hi));
            let fmm = func(&probe)?;
            let _ = probe.get_mut(j).map(|s| core::mem::replace(s, xj + hj));
            let fmp = func(&probe)?;
            let _ = probe.get_mut(i).map(|s| core::mem::replace(s, xi));
            let _ = probe.get_mut(j).map(|s| core::mem::replace(s, xj));
            let hij = (fpp - fpm - fmp + fmm) / (4.0 * hi * hj);
            hess.set(i, j, hij);
            hess.set(j, i, hij);
        }
    }
    Ok(hess)
}

/// Runs multivariate optimization (`optim`) across all 5 standard R methods.
///
/// # Arguments
/// * `init_par` - Initial parameter vector (`len >= 1`, finite).
/// * `func` - Objective callback `fn(x)`.
/// * `grad_fn` - Optional analytical gradient callback `gr(x)`.
/// * `cfg` - [`OptimConfig`] control parameters.
/// * `rng_opt` - Optional [`SessionRng`] (used by [`OptimMethod::Sann`]).
///
/// # Returns
/// [`OptimResult`] containing `$par`, `$value`, `$counts`, `$convergence`, `$message`, and optional `$hessian`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] on empty/non-finite `init_par`, invalid `fnscale == 0`,
/// or invalid `L-BFGS-B` bounds (`lower > upper`), and propagates objective/gradient callback errors.
pub fn optim_multivariate(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    mut grad_fn: Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
    rng_opt: Option<&mut SessionRng>,
) -> RookResult<OptimResult> {
    if [
        init_par.is_empty(),
        init_par.iter().any(|v| !v.is_finite()),
        !cfg.fnscale.is_finite(),
        cfg.fnscale == 0.0,
    ]
    .into_iter()
    .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "optim",
            detail: "initial parameters and fnscale must be non-empty and finite (fnscale != 0)"
                .to_owned(),
        });
    }
    let mut res = match cfg.method {
        OptimMethod::NelderMead => optim_nelder_mead(init_par, func, cfg)?,
        OptimMethod::Bfgs => optim_bfgs(init_par, func, &mut grad_fn, cfg)?,
        OptimMethod::Cg => optim_cg(init_par, func, &mut grad_fn, cfg)?,
        OptimMethod::LBfgsB => optim_lbfgsb(init_par, func, &mut grad_fn, cfg)?,
        OptimMethod::Sann => optim_sann(init_par, func, cfg, rng_opt)?,
    };
    if cfg.compute_hessian {
        res.hessian = Some(numerical_hessian(func, &res.par, cfg.ndeps)?);
    }
    Ok(res)
}

/// Downhill simplex Nelder-Mead optimizer (`alpha = 1`, `gamma = 2`, `beta = 0.5`, `sigma = 0.5`).
///
/// # Arguments
/// * `init_par` - Initial parameter slice.
/// * `func` - Mutable objective callback.
/// * `cfg` - [`OptimConfig`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective callback errors.
fn optim_nelder_mead(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    if n == 1 {
        let x0 = init_par.first().copied().unwrap_or(0.0);
        let span = x0.abs().max(1.0) * 10.0;
        let mut fn_counts = 0_usize;
        let brent = optimize_1d_brent(
            &mut |x| {
                fn_counts = fn_counts.saturating_add(1);
                Ok(func(&[x])? / cfg.fnscale)
            },
            x0 - span,
            x0 + span,
            false,
            cfg.reltol.max(1e-10),
        )?;
        return Ok(OptimResult {
            par: vec![brent.location],
            value: brent.objective * cfg.fnscale,
            fn_counts,
            gr_counts: None,
            convergence: 0,
            message: "CONVERGED".to_owned(),
            hessian: None,
        });
    }
    let mut simplex: Vec<(Vec<f64>, f64)> = Vec::with_capacity(n.saturating_add(1));
    let mut fn_counts = 1_usize;
    let f0 = func(init_par)? / cfg.fnscale;
    simplex.push((init_par.to_vec(), f0));
    let max_abs = init_par.iter().fold(0.0_f64, |a, &v| a.max(v.abs()));
    let step = if max_abs == 0.0 { 0.1 } else { 0.1 * max_abs };
    for i in 0..n {
        let mut vert = init_par.to_vec();
        let cur = vert.get(i).copied().unwrap_or(0.0);
        let _ = vert.get_mut(i).map(|s| core::mem::replace(s, cur + step));
        fn_counts = fn_counts.saturating_add(1);
        let fv = func(&vert)? / cfg.fnscale;
        simplex.push((vert, fv));
    }
    let mut converged = false;
    for _ in 0..cfg.maxit {
        simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
        let f_best = simplex.first().map_or(0.0, |v| v.1);
        let f_worst = simplex.last().map_or(0.0, |v| v.1);
        if [
            f_best <= cfg.abstol,
            (f_worst - f_best).abs() <= cfg.reltol * (f_best.abs() + cfg.reltol),
        ]
        .into_iter()
        .any(|b| b)
        {
            converged = true;
            break;
        }
        nelder_mead_simplex_step(&mut simplex, n, cfg.fnscale, func, &mut fn_counts)?;
    }
    simplex.sort_by(|a, b| a.1.total_cmp(&b.1));
    let (best_par, best_f) = simplex.into_iter().next().unwrap_or_default();
    Ok(OptimResult {
        par: best_par,
        value: best_f * cfg.fnscale,
        fn_counts,
        gr_counts: None,
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED".to_owned()
        } else {
            "MAXIT_REACHED".to_owned()
        },
        hessian: None,
    })
}

/// Executes one reflection / expansion / contraction / shrink step on a sorted `(n + 1)` simplex.
///
/// # Arguments
/// * `simplex` - Sorted simplex vertices `(par, f_val)`.
/// * `n` - Parameter dimension (`>= 2`).
/// * `fnscale` - Objective scale factor.
/// * `func` - Mutable objective callback.
/// * `fn_counts` - Mutable evaluation counter.
///
/// # Returns
/// `Ok(())` after updating `simplex`.
///
/// # Errors
/// Propagates objective callback errors.
fn nelder_mead_simplex_step(
    simplex: &mut [(Vec<f64>, f64)],
    n: usize,
    fnscale: f64,
    func: MultivariateObj<'_>,
    fn_counts: &mut usize,
) -> RookResult<()> {
    let n_f = usize_to_f64(n);
    let f_best = simplex.first().map_or(0.0, |v| v.1);
    let f_worst = simplex.last().map_or(0.0, |v| v.1);
    let f_second_worst = simplex.get(n.saturating_sub(1)).map_or(f_worst, |v| v.1);
    let mut centroid = vec![0.0_f64; n];
    for (v, _) in simplex.iter().take(n) {
        for (c_slot, &vj) in centroid.iter_mut().zip(v.iter()) {
            *c_slot += vj / n_f;
        }
    }
    let worst_pt = simplex.last().map_or_else(Vec::new, |v| v.0.clone());
    let reflected: Vec<f64> = centroid
        .iter()
        .zip(worst_pt.iter())
        .map(|(&c, &w)| 2.0_f64.mul_add(c, -w))
        .collect();
    *fn_counts = fn_counts.saturating_add(1);
    let f_refl = func(&reflected)? / fnscale;
    if f_refl < f_best {
        let expanded: Vec<f64> = centroid
            .iter()
            .zip(reflected.iter())
            .map(|(&c, &r)| 2.0_f64.mul_add(r - c, c))
            .collect();
        *fn_counts = fn_counts.saturating_add(1);
        let f_exp = func(&expanded)? / fnscale;
        let chosen = if f_exp < f_refl {
            (expanded, f_exp)
        } else {
            (reflected, f_refl)
        };
        let _ = simplex.get_mut(n).map(|s| core::mem::replace(s, chosen));
    } else if f_refl < f_second_worst {
        let _ = simplex
            .get_mut(n)
            .map(|s| core::mem::replace(s, (reflected, f_refl)));
    } else {
        let base_pt = if f_refl < f_worst {
            &reflected
        } else {
            &worst_pt
        };
        let contracted: Vec<f64> = centroid
            .iter()
            .zip(base_pt.iter())
            .map(|(&c, &w)| f64::midpoint(c, w))
            .collect();
        *fn_counts = fn_counts.saturating_add(1);
        let f_cont = func(&contracted)? / fnscale;
        if f_cont < f_worst.min(f_refl) {
            let _ = simplex
                .get_mut(n)
                .map(|s| core::mem::replace(s, (contracted, f_cont)));
        } else {
            let best_pt = simplex.first().map_or_else(Vec::new, |v| v.0.clone());
            for idx in 1..=n {
                let shrunk: Vec<f64> = best_pt
                    .iter()
                    .zip(simplex.get(idx).map_or(&[][..], |v| v.0.as_slice()).iter())
                    .map(|(&b, &v)| f64::midpoint(b, v))
                    .collect();
                *fn_counts = fn_counts.saturating_add(1);
                let fs = func(&shrunk)? / fnscale;
                let _ = simplex
                    .get_mut(idx)
                    .map(|s| core::mem::replace(s, (shrunk, fs)));
            }
        }
    }
    Ok(())
}

/// Armijo backtracking line search along descent direction (with optional box projection).
///
/// # Arguments
/// * `step_state` - `(x, fx, grad, dir)` current iterate, scaled value, gradient, and direction.
/// * `bounds` - Optional `(lower, upper)` box bounds.
/// * `fnscale` - Objective scale factor.
/// * `func` - Mutable objective callback.
/// * `counts` - Mutable evaluation counters.
///
/// # Returns
/// `(x_next, f_next)` satisfying sufficient decrease (or `(x, fx)` if step underflows).
///
/// # Errors
/// Propagates objective callback errors.
fn armijo_backtrack(
    step_state: (&[f64], f64, &[f64], &[f64]),
    bounds: Option<(&[f64], &[f64])>,
    fnscale: f64,
    func: MultivariateObj<'_>,
    counts: &mut EvalCounters,
) -> RookResult<(Vec<f64>, f64)> {
    let (x, fx, grad, dir) = step_state;
    let mut alpha = 1.0_f64;
    let c1 = 1e-4_f64;
    for _ in 0..28 {
        let cand: Vec<f64> = x
            .iter()
            .zip(dir.iter())
            .enumerate()
            .map(|(i, (&xi, &di))| {
                let raw = alpha.mul_add(di, xi);
                if let Some((lo_s, hi_s)) = bounds {
                    let lo = lo_s.get(i).copied().unwrap_or(f64::NEG_INFINITY);
                    let hi = hi_s.get(i).copied().unwrap_or(f64::INFINITY);
                    raw.clamp(lo, hi)
                } else {
                    raw
                }
            })
            .collect();
        let pred_drop: f64 = grad
            .iter()
            .zip(cand.iter().zip(x.iter()))
            .map(|(&gi, (&ci, &xi))| gi * (ci - xi))
            .sum();
        counts.fn_counts = counts.fn_counts.saturating_add(1);
        let f_cand = func(&cand)? / fnscale;
        if [f_cand.is_finite(), f_cand <= c1.mul_add(pred_drop, fx)]
            .into_iter()
            .all(|b| b)
        {
            return Ok((cand, f_cand));
        }
        alpha *= 0.5;
    }
    Ok((x.to_vec(), fx))
}

/// Applies the rank-2 `BFGS` inverse-Hessian update `H <- (I - rho s y^T) H (I - rho y s^T) + rho s s^T`.
///
/// # Arguments
/// * `inv_h` - Mutable `n x n` inverse-Hessian approximation.
/// * `s_vec` - Parameter step `x_{k+1} - x_k`.
/// * `y_vec` - Gradient difference `g_{k+1} - g_k`.
fn update_bfgs_inv_hessian(inv_h: &mut DenseMatrix, s_vec: &[f64], y_vec: &[f64]) {
    let sty: f64 = s_vec.iter().zip(y_vec.iter()).map(|(&s, &y)| s * y).sum();
    if sty <= 1e-14 {
        return;
    }
    let n = s_vec.len();
    let rho = 1.0 / sty;
    let mut hy = vec![0.0_f64; n];
    for i in 0..n {
        let mut acc = 0.0_f64;
        for j in 0..n {
            acc = inv_h
                .get(i, j)
                .mul_add(y_vec.get(j).copied().unwrap_or(0.0), acc);
        }
        let _ = hy.get_mut(i).map(|s| core::mem::replace(s, acc));
    }
    let ythy: f64 = y_vec.iter().zip(hy.iter()).map(|(&y, &h)| y * h).sum();
    let scale_ss = rho * rho.mul_add(ythy, 1.0);
    for i in 0..n {
        let si = s_vec.get(i).copied().unwrap_or(0.0);
        let hyi = hy.get(i).copied().unwrap_or(0.0);
        for j in 0..n {
            let sj = s_vec.get(j).copied().unwrap_or(0.0);
            let hyj = hy.get(j).copied().unwrap_or(0.0);
            let cross = si.mul_add(hyj, hyi * sj);
            let base = rho.mul_add(-cross, inv_h.get(i, j));
            inv_h.set(i, j, (scale_ss * si).mul_add(sj, base));
        }
    }
}

/// Inverse-Hessian `BFGS` quasi-Newton optimizer.
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `cfg` - [`OptimConfig`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective and gradient callback errors.
fn optim_bfgs(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    let mut x = init_par.to_vec();
    let mut counts = EvalCounters {
        fn_counts: 1,
        gr_counts: 0,
    };
    let mut fx = func(&x)? / cfg.fnscale;
    let mut grad = eval_grad_or_fd(&x, cfg, None, func, grad_fn, &mut counts)?;
    let mut inv_h = DenseMatrix::identity(n);
    let mut converged = false;

    for _ in 0..cfg.maxit {
        let g_norm = grad.iter().map(|&g| g * g).sum::<f64>().sqrt();
        if [fx <= cfg.abstol, g_norm <= cfg.reltol.max(1e-10)]
            .into_iter()
            .any(|b| b)
        {
            converged = true;
            break;
        }
        let mut dir = vec![0.0_f64; n];
        for i in 0..n {
            let mut acc = 0.0_f64;
            for j in 0..n {
                acc = inv_h
                    .get(i, j)
                    .mul_add(grad.get(j).copied().unwrap_or(0.0), acc);
            }
            let _ = dir.get_mut(i).map(|s| core::mem::replace(s, -acc));
        }
        let (x_next, f_next) =
            armijo_backtrack((&x, fx, &grad, &dir), None, cfg.fnscale, func, &mut counts)?;
        let s_vec: Vec<f64> = x_next
            .iter()
            .zip(x.iter())
            .map(|(&xn, &xc)| xn - xc)
            .collect();
        let s_norm = s_vec.iter().map(|&s| s * s).sum::<f64>().sqrt();
        let small_f_and_g = [
            (fx - f_next).abs() <= cfg.reltol * (fx.abs() + cfg.reltol),
            g_norm <= cfg.reltol.sqrt(),
        ]
        .into_iter()
        .all(|b| b);
        if [small_f_and_g, s_norm <= 1e-14].into_iter().any(|b| b) {
            x = x_next;
            fx = f_next;
            converged = true;
            break;
        }
        let grad_next = eval_grad_or_fd(&x_next, cfg, None, func, grad_fn, &mut counts)?;
        let y_vec: Vec<f64> = grad_next
            .iter()
            .zip(grad.iter())
            .map(|(&gn, &gc)| gn - gc)
            .collect();
        update_bfgs_inv_hessian(&mut inv_h, &s_vec, &y_vec);
        x = x_next;
        fx = f_next;
        grad = grad_next;
    }
    Ok(OptimResult {
        par: x,
        value: fx * cfg.fnscale,
        fn_counts: counts.fn_counts,
        gr_counts: Some(counts.gr_counts),
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED".to_owned()
        } else {
            "MAXIT_REACHED".to_owned()
        },
        hessian: None,
    })
}

/// Polak-Ribiere+ nonlinear Conjugate Gradient (`CG`) optimizer.
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `cfg` - [`OptimConfig`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective and gradient callback errors.
fn optim_cg(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    let mut x = init_par.to_vec();
    let mut counts = EvalCounters {
        fn_counts: 1,
        gr_counts: 0,
    };
    let mut fx = func(&x)? / cfg.fnscale;
    let mut grad = eval_grad_or_fd(&x, cfg, None, func, grad_fn, &mut counts)?;
    let mut dir: Vec<f64> = grad.iter().map(|&g| -g).collect();
    let mut converged = false;

    for iter in 0..cfg.maxit {
        let g_sq: f64 = grad.iter().map(|&g| g * g).sum();
        if [fx <= cfg.abstol, g_sq.sqrt() <= cfg.reltol.max(1e-10)]
            .into_iter()
            .any(|b| b)
        {
            converged = true;
            break;
        }
        let slope: f64 = grad.iter().zip(dir.iter()).map(|(&g, &d)| g * d).sum();
        if slope >= 0.0 {
            dir = grad.iter().map(|&g| -g).collect();
        }
        let (x_next, f_next) =
            armijo_backtrack((&x, fx, &grad, &dir), None, cfg.fnscale, func, &mut counts)?;
        if [
            (fx - f_next).abs() <= cfg.reltol * (fx.abs() + cfg.reltol),
            g_sq.sqrt() <= cfg.reltol.sqrt(),
        ]
        .into_iter()
        .all(|b| b)
        {
            x = x_next;
            fx = f_next;
            converged = true;
            break;
        }
        let grad_next = eval_grad_or_fd(&x_next, cfg, None, func, grad_fn, &mut counts)?;
        let pr_num: f64 = grad_next
            .iter()
            .zip(grad.iter())
            .map(|(&gn, &gc)| gn * (gn - gc))
            .sum();
        let beta = if iter.saturating_add(1).checked_rem(n.max(1)) == Some(0) {
            0.0
        } else {
            (pr_num / g_sq.max(1e-30)).max(0.0)
        };
        dir = grad_next
            .iter()
            .zip(dir.iter())
            .map(|(&gn, &d)| beta.mul_add(d, -gn))
            .collect();
        x = x_next;
        fx = f_next;
        grad = grad_next;
    }
    Ok(OptimResult {
        par: x,
        value: fx * cfg.fnscale,
        fn_counts: counts.fn_counts,
        gr_counts: Some(counts.gr_counts),
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED".to_owned()
        } else {
            "MAXIT_REACHED".to_owned()
        },
        hessian: None,
    })
}

/// Computes the masked two-loop `L-BFGS-B` quasi-Newton search direction.
///
/// # Arguments
/// * `x` - Current feasible iterate.
/// * `grad` - Current scaled gradient.
/// * `lower` - Lower box bounds.
/// * `upper` - Upper box bounds.
/// * `history` - Stored `(s_k, y_k, rho_k)` curvature pairs.
///
/// # Returns
/// Descent direction vector masking active bound coordinates.
#[must_use]
fn lbfgsb_search_direction(
    x: &[f64],
    grad: &[f64],
    lower: &[f64],
    upper: &[f64],
    history: &[(Vec<f64>, Vec<f64>, f64)],
) -> Vec<f64> {
    let active_mask: Vec<bool> = x
        .iter()
        .zip(grad.iter())
        .enumerate()
        .map(|(i, (&xi, &gi))| {
            let lo = lower.get(i).copied().unwrap_or(f64::NEG_INFINITY);
            let hi = upper.get(i).copied().unwrap_or(f64::INFINITY);
            let stuck_lo = [(xi - lo).abs() <= 1e-14, gi >= 0.0].into_iter().all(|b| b);
            let stuck_hi = [(hi - xi).abs() <= 1e-14, gi <= 0.0].into_iter().all(|b| b);
            [stuck_lo, stuck_hi].into_iter().any(|b| b)
        })
        .collect();

    let mut q_vec: Vec<f64> = grad
        .iter()
        .zip(active_mask.iter())
        .map(|(&g, &act)| if act { 0.0 } else { g })
        .collect();
    let q_norm = q_vec.iter().map(|&q| q * q).sum::<f64>().sqrt();
    let mut alphas = vec![0.0_f64; history.len()];
    for (idx, (s_h, y_h, rho)) in history.iter().enumerate().rev() {
        let sq: f64 = s_h
            .iter()
            .zip(q_vec.iter())
            .zip(active_mask.iter())
            .map(|((&s, &qv), &act)| if act { 0.0 } else { s * qv })
            .sum();
        let a_i = rho * sq;
        let _ = alphas
            .get_mut(idx)
            .map(|slot| core::mem::replace(slot, a_i));
        for ((qv, &yv), &act) in q_vec.iter_mut().zip(y_h.iter()).zip(active_mask.iter()) {
            if !act {
                *qv = a_i.mul_add(-yv, *qv);
            }
        }
    }
    let gamma_scale = history.last().map_or_else(
        || 1.0 / q_norm.max(1.0),
        |(s_last, y_last, _)| {
            let sy: f64 = s_last.iter().zip(y_last.iter()).map(|(&s, &y)| s * y).sum();
            let yy: f64 = y_last.iter().map(|&y| y * y).sum();
            (sy / yy.max(1e-30)).max(1e-6)
        },
    );
    for qv in &mut q_vec {
        *qv *= gamma_scale;
    }
    for (idx, (s_h, y_h, rho)) in history.iter().enumerate() {
        let yq: f64 = y_h
            .iter()
            .zip(q_vec.iter())
            .zip(active_mask.iter())
            .map(|((&y, &qv), &act)| if act { 0.0 } else { y * qv })
            .sum();
        let beta = rho * yq;
        let a_i = alphas.get(idx).copied().unwrap_or(0.0);
        for ((qv, &sv), &act) in q_vec.iter_mut().zip(s_h.iter()).zip(active_mask.iter()) {
            if !act {
                *qv = (a_i - beta).mul_add(sv, *qv);
            }
        }
    }
    q_vec
        .into_iter()
        .zip(active_mask.iter())
        .map(|(qv, &act)| if act { 0.0 } else { -qv })
        .collect()
}

/// Expands and validates per-coordinate `(lower, upper)` box bounds of length `n`.
///
/// # Arguments
/// * `n` - Parameter dimension.
/// * `cfg` - [`OptimConfig`] carrying `lower` and `upper` bound vectors.
///
/// # Returns
/// `(lower, upper)` validated bound vectors of length `n`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if any bound is `NaN` or `lower[i] > upper[i]`.
fn expand_box_bounds(n: usize, cfg: &OptimConfig) -> RookResult<(Vec<f64>, Vec<f64>)> {
    let lower: Vec<f64> = (0..n)
        .map(|i| {
            cfg.lower
                .get(i)
                .or_else(|| cfg.lower.first())
                .copied()
                .unwrap_or(f64::NEG_INFINITY)
        })
        .collect();
    let upper: Vec<f64> = (0..n)
        .map(|i| {
            cfg.upper
                .get(i)
                .or_else(|| cfg.upper.first())
                .copied()
                .unwrap_or(f64::INFINITY)
        })
        .collect();
    for (&lo, &hi) in lower.iter().zip(upper.iter()) {
        if [lo.is_nan(), hi.is_nan(), lo > hi].into_iter().any(|b| b) {
            return Err(RookError::DistributionDomainError {
                distribution: "optim",
                detail: "'lower' cannot exceed 'upper' in L-BFGS-B".to_owned(),
            });
        }
    }
    Ok((lower, upper))
}

/// Box-constrained two-loop `L-BFGS-B` optimizer (`lower <= x <= upper`).
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `cfg` - [`OptimConfig`] (`lower`, `upper`, `maxit`, `reltol`).
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `lower > upper`, and propagates callback errors.
fn optim_lbfgsb(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: &mut Option<MultivariateGrad<'_>>,
    cfg: &OptimConfig,
) -> RookResult<OptimResult> {
    let n = init_par.len();
    let (lower, upper) = expand_box_bounds(n, cfg)?;
    let mut x: Vec<f64> = init_par
        .iter()
        .enumerate()
        .map(|(i, &v)| {
            v.clamp(
                lower.get(i).copied().unwrap_or(f64::NEG_INFINITY),
                upper.get(i).copied().unwrap_or(f64::INFINITY),
            )
        })
        .collect();
    let mut counts = EvalCounters {
        fn_counts: 1,
        gr_counts: 0,
    };
    let mut fx = func(&x)? / cfg.fnscale;
    let mut grad = eval_grad_or_fd(&x, cfg, Some((&lower, &upper)), func, grad_fn, &mut counts)?;
    let mut history: Vec<(Vec<f64>, Vec<f64>, f64)> = Vec::with_capacity(5);
    let mut converged = false;

    for _ in 0..cfg.maxit {
        let pg_inf = x
            .iter()
            .zip(grad.iter())
            .enumerate()
            .fold(0.0_f64, |acc, (i, (&xi, &gi))| {
                let lo = lower.get(i).copied().unwrap_or(f64::NEG_INFINITY);
                let hi = upper.get(i).copied().unwrap_or(f64::INFINITY);
                acc.max(((xi - gi).clamp(lo, hi) - xi).abs())
            });
        if [fx <= cfg.abstol, pg_inf <= cfg.reltol.max(1e-10)]
            .into_iter()
            .any(|b| b)
        {
            converged = true;
            break;
        }
        let dir = lbfgsb_search_direction(&x, &grad, &lower, &upper, &history);
        let (x_next, f_next) = armijo_backtrack(
            (&x, fx, &grad, &dir),
            Some((&lower, &upper)),
            cfg.fnscale,
            func,
            &mut counts,
        )?;
        let s_vec: Vec<f64> = x_next
            .iter()
            .zip(x.iter())
            .map(|(&xn, &xc)| xn - xc)
            .collect();
        let s_norm = s_vec.iter().map(|&s| s * s).sum::<f64>().sqrt();
        let small_f_and_pg = [
            (fx - f_next).abs() <= cfg.reltol * (fx.abs() + cfg.reltol),
            pg_inf <= cfg.reltol.sqrt(),
        ]
        .into_iter()
        .all(|b| b);
        if [small_f_and_pg, s_norm <= 1e-14].into_iter().any(|b| b) {
            x = x_next;
            fx = f_next;
            converged = true;
            break;
        }
        let grad_next = eval_grad_or_fd(
            &x_next,
            cfg,
            Some((&lower, &upper)),
            func,
            grad_fn,
            &mut counts,
        )?;
        let y_vec: Vec<f64> = grad_next
            .iter()
            .zip(grad.iter())
            .map(|(&gn, &gc)| gn - gc)
            .collect();
        let sty: f64 = s_vec.iter().zip(y_vec.iter()).map(|(&s, &y)| s * y).sum();
        if sty > 1e-14 {
            if history.len() >= 5 {
                let _ = history.remove(0);
            }
            history.push((s_vec, y_vec, 1.0 / sty));
        }
        x = x_next;
        fx = f_next;
        grad = grad_next;
    }
    Ok(OptimResult {
        par: x,
        value: fx * cfg.fnscale,
        fn_counts: counts.fn_counts,
        gr_counts: Some(counts.gr_counts),
        convergence: i32::from(!converged),
        message: if converged {
            "CONVERGED: REL_REDUCTION_OF_F <= FACTR*EPSMCH".to_owned()
        } else {
            "ERROR: TOTAL NO. of ITERATIONS REACHED LIMIT".to_owned()
        },
        hessian: None,
    })
}

/// Belisle (1992) Simulated Annealing (`SANN`) optimizer with logarithmic cooling schedule.
///
/// # Arguments
/// * `init_par` - Initial parameter vector.
/// * `func` - Mutable objective callback.
/// * `cfg` - [`OptimConfig`] (`temp`, `tmax`, `maxit`).
/// * `rng_opt` - Optional external [`SessionRng`].
///
/// # Returns
/// [`OptimResult`].
///
/// # Errors
/// Propagates objective callback errors.
fn optim_sann(
    init_par: &[f64],
    func: MultivariateObj<'_>,
    cfg: &OptimConfig,
    rng_opt: Option<&mut SessionRng>,
) -> RookResult<OptimResult> {
    let mut local_rng = SessionRng::new_with_seed(12345);
    let rng = rng_opt.unwrap_or(&mut local_rng);
    let mut cur_x = init_par.to_vec();
    let mut cur_f = func(&cur_x)? / cfg.fnscale;
    let mut best_x = cur_x.clone();
    let mut best_f = cur_f;
    let mut fn_counts = 1_usize;
    let tmax = cfg.tmax.max(1);
    let temp0 = cfg.temp.max(1e-6);

    for step in 0..cfg.maxit {
        let plateau = step.checked_div(tmax).unwrap_or(0).saturating_mul(tmax);
        let t_cur = temp0 / (usize_to_f64(plateau) + core::f64::consts::E).ln();
        let scale = t_cur.sqrt().max(1e-3);
        let cand: Vec<f64> = cur_x
            .iter()
            .map(|&xi| scale.mul_add(rng.next_standard_normal(), xi))
            .collect();
        fn_counts = fn_counts.saturating_add(1);
        let f_cand = func(&cand)? / cfg.fnscale;
        let diff = f_cand - cur_f;
        let accept = if diff <= 0.0 {
            true
        } else {
            rng.next_unit_open_f64() < (-diff / t_cur).exp()
        };
        if accept {
            cur_x = cand;
            cur_f = f_cand;
            if cur_f < best_f {
                best_x.clone_from(&cur_x);
                best_f = cur_f;
            }
        }
    }
    Ok(OptimResult {
        par: best_x,
        value: best_f * cfg.fnscale,
        fn_counts,
        gr_counts: None,
        convergence: 0,
        message: "SANN completed".to_owned(),
        hessian: None,
    })
}

/// Result returned by [`nlminb_box`] (`stats::nlminb`).
#[derive(Debug, Clone, PartialEq)]
pub struct NlminbResult {
    /// Optimal parameter vector (`$par`).
    pub par: Vec<f64>,
    /// Minimum objective value (`$objective`).
    pub objective: f64,
    /// Convergence code (`0` = converged, `1` = iteration limit).
    pub convergence: i32,
    /// Iteration count (`$iterations`).
    pub iterations: usize,
    /// `(function_evals, gradient_evals)` (`$evaluations`).
    pub evaluations: (usize, usize),
    /// Status message (`$message`).
    pub message: String,
}

/// Box-constrained quasi-Newton minimizer `nlminb(start, objective, gradient, lower, upper)`.
///
/// # Arguments
/// * `start` - Initial parameter vector.
/// * `func` - Objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `lower` - Lower box bounds.
/// * `upper` - Upper box bounds.
/// * `max_iter` - Iteration budget.
/// * `rel_tol` - Relative convergence tolerance.
///
/// # Returns
/// [`NlminbResult`].
///
/// # Errors
/// Propagates [`optim_multivariate`] domain or callback errors.
pub fn nlminb_box(
    start: &[f64],
    func: MultivariateObj<'_>,
    grad_fn: Option<MultivariateGrad<'_>>,
    lower: &[f64],
    upper: &[f64],
    max_iter: usize,
    rel_tol: f64,
) -> RookResult<NlminbResult> {
    let cfg = OptimConfig {
        method: OptimMethod::LBfgsB,
        maxit: max_iter,
        reltol: rel_tol,
        lower: lower.to_vec(),
        upper: upper.to_vec(),
        ..OptimConfig::default()
    };
    let opt = optim_multivariate(start, func, grad_fn, &cfg, None)?;
    let gr_evals = opt.gr_counts.unwrap_or(0);
    Ok(NlminbResult {
        par: opt.par,
        objective: opt.value,
        convergence: opt.convergence,
        iterations: gr_evals.saturating_sub(1),
        evaluations: (opt.fn_counts, gr_evals),
        message: opt.message,
    })
}

/// Result returned by [`nlm_unconstrained`] (`stats::nlm`).
#[derive(Debug, Clone, PartialEq)]
pub struct NlmResult {
    /// Minimum objective value (`$minimum`).
    pub minimum: f64,
    /// Minimizer vector (`$estimate`).
    pub estimate: Vec<f64>,
    /// Final gradient vector (`$gradient`).
    pub gradient: Vec<f64>,
    /// Optional numerical Hessian at `$estimate` (`$hessian`).
    pub hessian: Option<DenseMatrix>,
    /// R `nlm` termination code (`1` = gradient close to zero, `2` = successive iterates within `steptol`, `4` = `iterlim` exceeded).
    pub code: i32,
    /// Number of iterations executed (`$iterations`).
    pub iterations: usize,
}

/// Unconstrained Newton-type / quasi-Newton minimizer `nlm(f, p, hessian, gradtol, steptol, iterlim)`.
///
/// # Arguments
/// * `func` - Objective callback.
/// * `start` - Initial parameter estimate `p`.
/// * `gradtol` - Gradient norm tolerance (`default: 1e-6`).
/// * `steptol` - Step tolerance (`default: 1e-6`).
/// * `iterlim` - Iteration limit (`default: 100`).
/// * `compute_hessian` - Whether to compute `$hessian` at `$estimate`.
///
/// # Returns
/// [`NlmResult`].
///
/// # Errors
/// Propagates domain or callback errors.
pub fn nlm_unconstrained(
    func: MultivariateObj<'_>,
    start: &[f64],
    gradtol: f64,
    steptol: f64,
    iterlim: usize,
    compute_hessian: bool,
) -> RookResult<NlmResult> {
    let cfg = OptimConfig {
        method: OptimMethod::Bfgs,
        maxit: iterlim,
        reltol: gradtol.min(steptol).max(1e-12),
        ndeps: 1e-4,
        compute_hessian,
        ..OptimConfig::default()
    };
    let opt = optim_multivariate(start, func, None, &cfg, None)?;
    let mut counts = EvalCounters {
        fn_counts: 0,
        gr_counts: 0,
    };
    let mut no_g: Option<MultivariateGrad<'_>> = None;
    let final_grad = eval_grad_or_fd(&opt.par, &cfg, None, func, &mut no_g, &mut counts)?;
    let g_max = final_grad.iter().fold(0.0_f64, |a, &g| a.max(g.abs()));
    let code = if opt.convergence != 0 {
        4
    } else if g_max <= gradtol {
        1
    } else {
        2
    };
    Ok(NlmResult {
        minimum: opt.value,
        estimate: opt.par,
        gradient: final_grad,
        hessian: opt.hessian,
        code,
        iterations: opt.gr_counts.unwrap_or(1).saturating_sub(1),
    })
}
