// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `FFT` (`Cooley-Tukey` & `Bluestein`), convolution, `filter`, `acf`/`ccf`, `GK15`, and `nlminb`.

use super::{
    AcfType, ConvolveType, Cpx, FilterMethod, IntegrateResult, MultivariateGrad, MultivariateObj,
    NlminbResult, OptimConfig, OptimMethod, ScalarCallback, f64_at, non_neg_f64_to_usize,
    optim_multivariate, set_at, usize_to_f64,
};
use crate::special_math::{cospi_fn, sinpi_fn};
use rook_core::{RComplex, RDouble};
use rook_error::{RookError, RookResult};
use rook_rt_linalg::linalg::DenseMatrix;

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

/// In-place power-of-two Cooley-Tukey radix-2 `FFT` (`n.is_power_of_two() && n >= 1`).
///
/// # Arguments
/// * `buf` - Mutable complex buffer of power-of-two length.
/// * `inverse` - `false` for forward DFT, `true` for unnormalized inverse DFT.
fn fft_radix2_in_place(buf: &mut [Cpx], inverse: bool) {
    let n_len = buf.len();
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
            set_at(buf, idx, right_val);
            set_at(buf, rev_idx, left_val);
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
                set_at(buf, i_even, even_val.add(odd_val));
                set_at(buf, i_odd, even_val.sub(odd_val));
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
        set_at(&mut a_buf, k, zk.mul(wk));
        set_at(&mut b_buf, k, wk.conj());
        if k > 0 {
            set_at(&mut b_buf, m.saturating_sub(k), wk.conj());
        }
    }
    fft_radix2_in_place(&mut a_buf, false);
    fft_radix2_in_place(&mut b_buf, false);
    for idx in 0..m {
        let av = a_buf.get(idx).copied().unwrap_or(Cpx::ZERO);
        let bv = b_buf.get(idx).copied().unwrap_or(Cpx::ZERO);
        set_at(&mut a_buf, idx, av.mul(bv));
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

/// Evaluates column-wise multivariate discrete Fourier transform `mvfft(z, inverse)`.
///
/// Operates on a column-major `nrows x ncols` complex matrix.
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

/// Evaluates `FFT`-accelerated 1-D convolution `convolve(x, y, conj, type)`.
///
/// Follows R's convention where `conj = true` cross-correlates (`Conj(fft(y))`), while `"open"`
/// and `"filter"` modes zero-pad `x` with leading `ny - 1` zeros.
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
            let mut x_pad = vec![0.0_f64; fft_len];
            let offset = ny.saturating_sub(1);
            for (idx, &v) in xs.iter().enumerate() {
                set_at(&mut x_pad, offset.saturating_add(idx), v);
            }
            let mut y_pad = vec![0.0_f64; fft_len];
            for (idx, &v) in ys.iter().enumerate() {
                set_at(&mut y_pad, idx, v);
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

/// Applies moving-average (`MA`) convolution filtering to `xs`.
///
/// # Arguments
/// * `xs` - Input [`RDouble`] time series.
/// * `filt` - Validated non-empty finite filter coefficients.
/// * `two_sided` - `true` when `sides == 2`, `false` when `sides == 1`.
/// * `circular` - Whether to wrap around series boundaries.
///
/// # Returns
/// Filtered [`RDouble`] vector of length `xs.len()`.
#[must_use]
fn filter_convolution(
    xs: &[RDouble],
    filt: &[f64],
    two_sided: bool,
    circular: bool,
) -> Vec<RDouble> {
    let n = xs.len();
    let shift = if two_sided { filt.len() >> 1 } else { 0 };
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
    out
}

/// Applies autoregressive (`AR`) recursive filtering to `xs`.
///
/// # Arguments
/// * `xs` - Input [`RDouble`] time series.
/// * `filt` - Validated non-empty finite filter coefficients.
/// * `init_opt` - Optional reversed initial values of length `filt.len()`.
///
/// # Returns
/// Filtered [`RDouble`] vector of length `xs.len()`.
///
/// # Errors
/// Returns [`RookError::DistributionDomainError`] if `init_opt` length differs from `filt.len()`.
fn filter_recursive(
    xs: &[RDouble],
    filt: &[f64],
    init_opt: Option<&[f64]>,
) -> RookResult<Vec<RDouble>> {
    let nf = filt.len();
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
    let mut hist: Vec<RDouble> = init.into_iter().map(RDouble::from_f64).collect();
    let mut out = Vec::with_capacity(xs.len());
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
    if [filt.is_empty(), filt.iter().any(|v| !v.is_finite())]
        .into_iter()
        .any(|b| b)
    {
        return Err(RookError::DistributionDomainError {
            distribution: "filter",
            detail: "'filter' must be non-empty and finite".to_owned(),
        });
    }
    match method {
        FilterMethod::Convolution => Ok(filter_convolution(xs, filt, two_sided, circular)),
        FilterMethod::Recursive => filter_recursive(xs, filt, init_opt),
    }
}

/// Computes partial autocorrelations (`pacf`) for lags `1..=lag_max` via Levinson-Durbin recursion.
///
/// # Arguments
/// * `gamma` - Autocovariance slice for lags `0..=lag_max`.
/// * `g0` - Lag-0 autocovariance `gamma[0]`.
/// * `lag_max` - Maximum lag (`>= 1`).
///
/// # Returns
/// `(lags, pacf_values)` vector pair.
#[must_use]
fn acf_partial_levinson_durbin(gamma: &[f64], g0: f64, lag_max: usize) -> (Vec<f64>, Vec<f64>) {
    let r: Vec<f64> = gamma
        .iter()
        .map(|&gk| if g0 > 0.0 { gk / g0 } else { 0.0 })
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
            let pj = f64_at(&phi_prev, j.saturating_sub(1));
            let pkj = f64_at(&phi_prev, k.saturating_sub(j).saturating_sub(1));
            set_at(&mut phi_cur, j.saturating_sub(1), phi_kk.mul_add(-pkj, pj));
        }
        set_at(&mut phi_cur, k.saturating_sub(1), phi_kk);
        var_k *= phi_kk.mul_add(-phi_kk, 1.0).max(0.0);
        phi_prev = phi_cur;
    }
    let lags = (1..=lag_max).map(usize_to_f64).collect();
    (lags, pacf)
}

/// Evaluates `acf(x, lag.max, type, demean)` and `pacf(x, lag.max)`.
///
/// # Arguments
/// * `xs` - Finite real series (`len >= 2`).
/// * `lag_max_opt` - Optional maximum lag (`None` uses `floor(10 * log10(n))` clamped to `n - 1`).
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
        AcfType::Partial => Ok(acf_partial_levinson_durbin(&gamma, g0, lag_max)),
    }
}

/// Evaluates cross-covariance / cross-correlation `ccf(x, y, lag.max, type)` over `-lag_max..=lag_max`.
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
    for neg_k in (1..=lag_max).rev() {
        lags.push(-usize_to_f64(neg_k));
        let mut s = 0.0_f64;
        for t in 0..n.saturating_sub(neg_k) {
            let xv = cx.get(t).copied().unwrap_or(0.0);
            let yv = cy.get(t.saturating_add(neg_k)).copied().unwrap_or(0.0);
            s = xv.mul_add(yv, s);
        }
        vals.push((s / n_f) / denom);
    }
    for pos_k in 0..=lag_max {
        lags.push(usize_to_f64(pos_k));
        let mut s = 0.0_f64;
        for t in 0..n.saturating_sub(pos_k) {
            let xv = cx.get(t.saturating_add(pos_k)).copied().unwrap_or(0.0);
            let yv = cy.get(t).copied().unwrap_or(0.0);
            s = xv.mul_add(yv, s);
        }
        vals.push((s / n_f) / denom);
    }
    Ok((lags, vals))
}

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
        if [!fl.is_finite(), !fr.is_finite()].into_iter().any(|b| b) {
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
    let err = (200.0 * raw_err).powf(1.5).max(raw_err);
    Ok((val_k, err))
}

/// Integrates `f(x)` over finite or infinite `[lower, upper]` via adaptive 15-point Gauss-Kronrod.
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
        (true, false) => integrate_finite_gk15(
            &mut |t| {
                let x = lo + (1.0 - t) / t;
                Ok(func(x)? / (t * t))
            },
            0.0,
            1.0,
            max_subdivisions,
            rel_tol,
            abs_tol,
        )?,
        (false, true) => integrate_finite_gk15(
            &mut |t| {
                let x = hi - (1.0 - t) / t;
                Ok(func(x)? / (t * t))
            },
            0.0,
            1.0,
            max_subdivisions,
            rel_tol,
            abs_tol,
        )?,
        (false, false) => integrate_finite_gk15(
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
        )?,
    };
    Ok(IntegrateResult {
        value: sign * res.value,
        abs_error: res.abs_error,
        subdivisions: res.subdivisions,
    })
}

/// Adaptive bisection driver over finite `[a, b]` splitting the highest-error subinterval at each step.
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
        set_at(&mut probe, i, xi + hi);
        let fp = func(&probe)?;
        set_at(&mut probe, i, xi - hi);
        let fm = func(&probe)?;
        set_at(&mut probe, i, xi);
        hess.set(i, i, (2.0_f64.mul_add(-f0, fp) + fm) / (hi * hi));

        for j in i.saturating_add(1)..n {
            let xj = par.get(j).copied().unwrap_or(0.0);
            let hj = step_scale * xj.abs().max(1.0);
            set_at(&mut probe, i, xi + hi);
            set_at(&mut probe, j, xj + hj);
            let fpp = func(&probe)?;
            set_at(&mut probe, j, xj - hj);
            let fpm = func(&probe)?;
            set_at(&mut probe, i, xi - hi);
            let fmm = func(&probe)?;
            set_at(&mut probe, j, xj + hj);
            let fmp = func(&probe)?;
            set_at(&mut probe, i, xi);
            set_at(&mut probe, j, xj);
            let hij = (fpp - fpm - fmp + fmm) / (4.0 * hi * hj);
            hess.set(i, j, hij);
            hess.set(j, i, hij);
        }
    }
    Ok(hess)
}

/// Box-constrained quasi-Newton minimizer `nlminb(start, objective, gradient, lower, upper)`.
///
/// # Arguments
/// * `start` - Initial parameter vector.
/// * `func` - Objective callback.
/// * `grad_fn` - Optional gradient callback.
/// * `bounds` - `(lower, upper)` lower and upper box bound slices.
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
    bounds: (&[f64], &[f64]),
    max_iter: usize,
    rel_tol: f64,
) -> RookResult<NlminbResult> {
    let (lower, upper) = bounds;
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
