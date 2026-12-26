// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sample quantiles (`Type1`..`Type9`), robust summaries, covariance/correlation, and `dist`.

use super::{CorMethod, DistMetric, NaUsePolicy, QuantileType, non_neg_f64_to_usize, usize_to_f64};
use rook_core::RDouble;
use rook_error::{RookError, RookResult};
use rook_rt_linalg::blocked_linalg::clean_room_blocked_solve;
use rook_rt_linalg::linalg::DenseMatrix;

/// Filters or rejects `NA`/`NaN` entries according to `na_rm`, returning sorted `f64` values.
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

/// Evaluates continuous Hyndman-Fan (`Type4`..`Type9`) linear order-statistic interpolation.
///
/// # Arguments
/// * `sorted` - Non-empty ascending `f64` slice.
/// * `prob` - Target probability in `[0.0, 1.0]`.
/// * `m_shift` - Hyndman-Fan shift `m`.
///
/// # Returns
/// Interpolated quantile scalar.
#[must_use]
fn eval_linear_quantile(sorted: &[f64], prob: f64, m_shift: f64) -> f64 {
    let n_f = usize_to_f64(sorted.len());
    let first = sorted.first().copied().unwrap_or(f64::NAN);
    let last = sorted.last().copied().unwrap_or(f64::NAN);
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
    let n_f = usize_to_f64(sorted.len());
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
        QuantileType::Type4 => eval_linear_quantile(sorted, prob, 0.0),
        QuantileType::Type5 => eval_linear_quantile(sorted, prob, 0.5),
        QuantileType::Type6 => eval_linear_quantile(sorted, prob, prob),
        QuantileType::Type7 => eval_linear_quantile(sorted, prob, 1.0 - prob),
        QuantileType::Type8 => eval_linear_quantile(sorted, prob, (prob + 1.0) / 3.0),
        QuantileType::Type9 => eval_linear_quantile(sorted, prob, 0.25_f64.mul_add(prob, 0.375)),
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

/// Evaluates Tukey's five-number summary `fivenum(x, na.rm)` (`min`, hinges, median, `max`).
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
/// * `na_rm` - Whether to omit pairs where `x` is `NA` (zero-weight `x` is always omitted).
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

/// Shared column-pair evaluation context for [`cov_or_cor_matrix`].
struct MatrixPairSpec<'a> {
    /// Column-major left matrix buffer.
    x_cols: &'a [RDouble],
    /// Column-major right matrix buffer.
    y_cols: &'a [RDouble],
    /// Number of rows.
    nrows: usize,
    /// Missing-value policy.
    use_policy: NaUsePolicy,
    /// Precomputed complete-row index slice when applicable.
    complete_rows: Option<&'a [usize]>,
    /// Correlation/covariance method.
    method: CorMethod,
    /// `true` for correlation, `false` for covariance.
    is_cor: bool,
}

/// Evaluates column-major `cov(x, y, use, method)` or `cor(x, y, use, method)`.
///
/// # Arguments
/// * `x_mat` - `(x_cols, nrows, px)` column-major `nrows x px` data slice and dimensions (`px >= 1`).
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
    x_mat: (&[RDouble], usize, usize),
    y_opt: Option<(&[RDouble], usize)>,
    use_policy: NaUsePolicy,
    method: CorMethod,
    is_cor: bool,
) -> RookResult<(usize, usize, Vec<RDouble>)> {
    let (x_cols, nrows, px) = x_mat;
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

    let spec = MatrixPairSpec {
        x_cols,
        y_cols,
        nrows,
        use_policy,
        complete_rows: complete_rows.as_deref(),
        method,
        is_cor,
    };
    let mut out = vec![RDouble::NA; px.saturating_mul(py)];
    for cj in 0..py {
        for ci in 0..px {
            let val = eval_matrix_col_pair(&spec, ci, cj);
            let idx = cj.saturating_mul(px).saturating_add(ci);
            let _ = out.get_mut(idx).map(|s| core::mem::replace(s, val));
        }
    }
    Ok((px, py, out))
}

/// Evaluates `(col_i, col_j)` covariance/correlation under `spec`.
///
/// # Arguments
/// * `spec` - Shared [`MatrixPairSpec`] context.
/// * `ci` - Left column index.
/// * `cj` - Right column index.
///
/// # Returns
/// Pairwise covariance or correlation [`RDouble`].
#[must_use]
fn eval_matrix_col_pair(spec: &MatrixPairSpec<'_>, ci: usize, cj: usize) -> RDouble {
    let x_base = ci.saturating_mul(spec.nrows);
    let y_base = cj.saturating_mul(spec.nrows);
    let mut xs = Vec::with_capacity(spec.nrows);
    let mut ys = Vec::with_capacity(spec.nrows);
    if let Some(rows) = spec.complete_rows {
        for &r in rows {
            let xv = spec
                .x_cols
                .get(x_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            let yv = spec
                .y_cols
                .get(y_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            xs.push(xv.to_f64());
            ys.push(yv.to_f64());
        }
    } else {
        for r in 0..spec.nrows {
            let xv = spec
                .x_cols
                .get(x_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            let yv = spec
                .y_cols
                .get(y_base.saturating_add(r))
                .copied()
                .unwrap_or(RDouble::NA);
            if [xv.is_na_or_nan(), yv.is_na_or_nan()]
                .into_iter()
                .any(|b| b)
            {
                if spec.use_policy != NaUsePolicy::PairwiseCompleteObs {
                    return RDouble::NA;
                }
            } else {
                xs.push(xv.to_f64());
                ys.push(yv.to_f64());
            }
        }
    }
    pair_cov_or_cor(&xs, &ys, spec.method, spec.is_cor)
}

/// Evaluates squared Mahalanobis distances `mahalanobis(x, center, cov, inverted)` per row of `x`.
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

/// Computes the `n * (n - 1) / 2` lower-triangle pairwise row distances of `x_cols` (`nrows x ncols`).
///
/// Scales missing-value pairs by `ncols / present_count` per R's `dist()` specification.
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
