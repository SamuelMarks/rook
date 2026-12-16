// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and 100% branch-coverage tests for `rook-rt::numerics` (Phase 5.4).
#![allow(clippy::too_many_lines)]

use rook_core::{RComplex, RDouble};
use rook_error::{RookError, RookResult};
use rook_rt::linalg::DenseMatrix;
use rook_rt::numerics::{
    AcfType, ApproxInterpolant, ApproxMethod, ApproxRule, ConvolveType, CorMethod,
    CubicSplineModel, DistMetric, ExtendInt, FilterMethod, NaUsePolicy, OptimConfig, OptimMethod,
    QuantileType, SplineMethod, acf_1d, ccf_1d, convolve_1d, cov_or_cor_matrix, cov2cor_matrix,
    dist_lower_triangle, fft_1d, fivenum_r, integrate_gk15, iqr_r, mad_r, mahalanobis_sq, median_r,
    mvfft_cols, nlm_unconstrained, nlminb_box, numerical_hessian, optim_multivariate,
    optimize_1d_brent, polyroot_aberth, quantile_r, sd_1d, time_series_filter, uniroot_brent,
    var_1d, weighted_mean_r,
};
use rook_rt::rng::SessionRng;

/// Helper assertion returning a `RookError` instead of panicking.
///
/// # Arguments
/// * `cond` - Condition expected to hold.
/// * `msg` - Failure description.
///
/// # Returns
/// `Ok(())` when `cond` is `true`.
///
/// # Errors
/// Returns [`RookError::Runtime`] when `cond` is `false`.
fn ensure(cond: bool, msg: &str) -> RookResult<()> {
    if cond {
        Ok(())
    } else {
        Err(RookError::Runtime {
            message: msg.to_owned(),
            span: None,
        })
    }
}

/// Converts a slice of `f64` into `Vec<RDouble>`.
///
/// # Arguments
/// * `vals` - Raw `f64` slice.
///
/// # Returns
/// Vector of [`RDouble`] values.
fn rd_vec(vals: &[f64]) -> Vec<RDouble> {
    vals.iter().copied().map(RDouble::from_f64).collect()
}

/// Verifies all 9 Hyndman-Fan quantile definitions, robust summaries, `cov`/`cor`, `cov2cor`,
/// `mahalanobis`, and all 6 `dist` metrics.
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected runtime errors.
#[test]
fn quantiles_summaries_covariance_and_distances_cover_all_branches() -> RookResult<()> {
    ensure(QuantileType::from_i32(0).is_err(), "qtype 0 err")?;
    ensure(QuantileType::from_i32(10).is_err(), "qtype 10 err")?;

    let sample_even = rd_vec(&[10.0, 20.0, 30.0, 40.0]);
    let probs = [
        RDouble::from_f64(0.0),
        RDouble::from_f64(0.1),
        RDouble::from_f64(0.25),
        RDouble::from_f64(0.5),
        RDouble::from_f64(0.625),
        RDouble::from_f64(0.75),
        RDouble::from_f64(0.95),
        RDouble::from_f64(1.0),
        RDouble::NA,
    ];
    for code in 1..=9 {
        let qt = QuantileType::from_i32(code)?;
        let res = quantile_r(&sample_even, &probs, false, qt)?;
        ensure(
            res.len() == probs.len()
                && (res.first().map_or(0.0, |d| d.to_f64()) - 10.0).abs() < 1e-12
                && (res.get(7).map_or(0.0, |d| d.to_f64()) - 40.0).abs() < 1e-12
                && res.get(8).is_some_and(|d| d.is_na_real()),
            "all 9 quantile types endpoints and NA prob",
        )?;
    }
    // Check Type 7 exact quartile on [10, 20, 30, 40]: 1 + 3*0.25 = 1.75 -> 17.5.
    let q7 = quantile_r(
        &sample_even,
        &rd_vec(&[0.25, 0.75]),
        false,
        QuantileType::Type7,
    )?;
    ensure(
        (q7.first().map_or(0.0, |d| d.to_f64()) - 17.5).abs() < 1e-13
            && (q7.get(1).map_or(0.0, |d| d.to_f64()) - 32.5).abs() < 1e-13,
        "Type 7 exact quartiles",
    )?;
    // Type 3 odd-j exact `g == 0` (`n = 4, p = 0.875 -> npm = 3.0`, odd j = 3 -> x_(4) = 40).
    let q3 = quantile_r(
        &sample_even,
        &rd_vec(&[0.625, 0.875]),
        false,
        QuantileType::Type3,
    )?;
    ensure(
        (q3.first().map_or(0.0, |d| d.to_f64()) - 20.0).abs() < 1e-13
            && (q3.get(1).map_or(0.0, |d| d.to_f64()) - 40.0).abs() < 1e-13,
        "Type 3 even vs odd ties",
    )?;
    ensure(
        quantile_r(&sample_even, &rd_vec(&[-0.1]), false, QuantileType::Type7).is_err()
            && quantile_r(&sample_even, &rd_vec(&[1.1]), false, QuantileType::Type7).is_err(),
        "probs outside [0, 1]",
    )?;
    let with_na = [RDouble::from_f64(1.0), RDouble::NA, RDouble::from_f64(3.0)];
    ensure(
        quantile_r(&with_na, &rd_vec(&[0.5]), false, QuantileType::Type7).is_err(),
        "quantile NA with na_rm = false errors",
    )?;
    ensure(
        (quantile_r(&with_na, &rd_vec(&[0.5]), true, QuantileType::Type7)?
            .first()
            .map_or(0.0, |d| d.to_f64())
            - 2.0)
            .abs()
            < 1e-13,
        "quantile NA with na_rm = true",
    )?;
    ensure(
        quantile_r(&[], &rd_vec(&[0.5]), true, QuantileType::Type7)?
            .first()
            .is_some_and(|d| d.is_na_real()),
        "empty quantile returns NA",
    )?;

    // median, IQR, mad, fivenum, weighted.mean, var, sd
    ensure(
        median_r(&[], true).is_na_real()
            && median_r(&with_na, false).is_na_real()
            && (median_r(&with_na, true).to_f64() - 2.0).abs() < 1e-13
            && (median_r(&rd_vec(&[1.0, 5.0, 2.0]), false).to_f64() - 2.0).abs() < 1e-13
            && (median_r(&sample_even, false).to_f64() - 25.0).abs() < 1e-13,
        "median_r",
    )?;
    ensure(
        (iqr_r(&sample_even, false, QuantileType::Type7)?.to_f64() - 15.0).abs() < 1e-13
            && iqr_r(&with_na, false, QuantileType::Type7).is_err(),
        "iqr_r",
    )?;
    ensure(
        mad_r(&[], None, 1.4826, true, false, false).is_na_real()
            && mad_r(&with_na, None, 1.4826, false, false, false).is_na_real()
            && mad_r(&sample_even, None, 1.0, false, false, false).to_f64() > 0.0
            && mad_r(&sample_even, Some(25.0), 1.0, false, true, false).to_f64() > 0.0
            && mad_r(&sample_even, Some(25.0), 1.0, false, false, true).to_f64() > 0.0
            && mad_r(&rd_vec(&[1.0, 2.0, 4.0]), None, 1.0, false, false, false).to_f64() > 0.0,
        "mad_r",
    )?;
    ensure(
        fivenum_r(&[], true).iter().all(|d| d.is_na_real())
            && fivenum_r(&with_na, false).iter().all(|d| d.is_na_real())
            && fivenum_r(&rd_vec(&[1.0, 2.0, 3.0, 4.0, 5.0]), false).len() == 5,
        "fivenum_r",
    )?;
    ensure(
        weighted_mean_r(&[], None, true)?.to_f64().is_nan()
            && weighted_mean_r(&with_na, None, false)?.is_na_real()
            && (weighted_mean_r(&rd_vec(&[2.0, 4.0]), None, false)?.to_f64() - 3.0).abs() < 1e-13
            && weighted_mean_r(&rd_vec(&[1.0, 2.0]), Some(&rd_vec(&[1.0])), false).is_err()
            && weighted_mean_r(
                &with_na,
                Some(&[RDouble::ONE, RDouble::NA, RDouble::ONE]),
                false,
            )?
            .is_na_real()
            && weighted_mean_r(
                &with_na,
                Some(&[RDouble::ONE, RDouble::ONE, RDouble::ONE]),
                false,
            )?
            .is_na_real()
            && (weighted_mean_r(
                &[
                    RDouble::from_f64(2.0),
                    RDouble::NA,
                    RDouble::from_f64(6.0),
                    RDouble::NA,
                    RDouble::NA,
                ],
                Some(&[
                    RDouble::ONE,
                    RDouble::ZERO,
                    RDouble::from_f64(3.0),
                    RDouble::NA,
                    RDouble::ONE,
                ]),
                true,
            )?
            .to_f64()
                - 5.0)
                .abs()
                < 1e-13,
        "weighted_mean_r",
    )?;
    ensure(
        var_1d(&rd_vec(&[1.0]), true).is_na_real()
            && var_1d(&with_na, false).is_na_real()
            && (var_1d(&with_na, true).to_f64() - 2.0).abs() < 1e-13
            && (var_1d(&rd_vec(&[1.0, 2.0, 3.0]), false).to_f64() - 1.0).abs() < 1e-13
            && sd_1d(&with_na, false).is_na_real()
            && (sd_1d(&rd_vec(&[1.0, 2.0, 3.0]), false).to_f64() - 1.0).abs() < 1e-13,
        "var_1d and sd_1d",
    )?;

    // CorMethod, NaUsePolicy, cov_or_cor_matrix, cov2cor, mahalanobis, dist
    ensure(CorMethod::from_r_str("bad").is_err(), "bad cor method")?;
    ensure(NaUsePolicy::from_r_str("bad").is_err(), "bad use policy")?;
    for m in ["pearson", "kendall", "spearman"] {
        let _ = CorMethod::from_r_str(m)?;
    }
    for u in [
        "everything",
        "all.obs",
        "complete.obs",
        "na.or.complete",
        "pairwise.complete.obs",
    ] {
        let _ = NaUsePolicy::from_r_str(u)?;
    }
    ensure(
        cov_or_cor_matrix(
            &[],
            0,
            0,
            None,
            NaUsePolicy::Everything,
            CorMethod::Pearson,
            false,
        )
        .is_err(),
        "px == 0 err",
    )?;
    let mat_clean = rd_vec(&[1.0, 2.0, 2.0, 4.0, 10.0, 20.0, 15.0, 30.0]);
    for method in [CorMethod::Pearson, CorMethod::Spearman, CorMethod::Kendall] {
        let (_, _, cov_out) =
            cov_or_cor_matrix(&mat_clean, 4, 2, None, NaUsePolicy::AllObs, method, false)?;
        let (_, _, cor_values) =
            cov_or_cor_matrix(&mat_clean, 4, 2, None, NaUsePolicy::AllObs, method, true)?;
        ensure(
            cov_out.len() == 4 && cor_values.len() == 4,
            "cov and cor 2x2",
        )?;
    }
    // Constant column -> NA correlation in Pearson & Kendall.
    let const_col = rd_vec(&[5.0, 5.0, 5.0]);
    ensure(
        cov_or_cor_matrix(
            &const_col,
            3,
            1,
            None,
            NaUsePolicy::AllObs,
            CorMethod::Pearson,
            true,
        )?
        .2
        .first()
        .is_some_and(|d| d.is_na_real())
            && cov_or_cor_matrix(
                &const_col,
                3,
                1,
                None,
                NaUsePolicy::AllObs,
                CorMethod::Kendall,
                true,
            )?
            .2
            .first()
            .is_some_and(|d| d.is_na_real()),
        "zero variance correlation -> NA",
    )?;
    // Missing values across all 5 policies.
    let mat_na = [
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
        RDouble::NA,
        RDouble::from_f64(2.0),
        RDouble::from_f64(4.0),
        RDouble::from_f64(6.0),
        RDouble::from_f64(8.0),
    ];
    ensure(
        cov_or_cor_matrix(
            &mat_na,
            4,
            2,
            None,
            NaUsePolicy::AllObs,
            CorMethod::Pearson,
            true,
        )
        .is_err(),
        "AllObs with NA errors",
    )?;
    ensure(
        cov_or_cor_matrix(
            &[RDouble::NA, RDouble::NA],
            2,
            1,
            None,
            NaUsePolicy::CompleteObs,
            CorMethod::Pearson,
            true,
        )
        .is_err(),
        "CompleteObs with 0 complete rows errors",
    )?;
    ensure(
        cov_or_cor_matrix(
            &[RDouble::NA, RDouble::ONE],
            2,
            1,
            None,
            NaUsePolicy::NaOrComplete,
            CorMethod::Pearson,
            true,
        )?
        .2
        .first()
        .is_some_and(|d| d.is_na_real()),
        "NaOrComplete with 1 complete row returns NA",
    )?;
    let _ = cov_or_cor_matrix(
        &mat_na,
        4,
        2,
        Some((&mat_clean, 2)),
        NaUsePolicy::CompleteObs,
        CorMethod::Pearson,
        true,
    )?;
    let _ = cov_or_cor_matrix(
        &mat_na,
        4,
        2,
        None,
        NaUsePolicy::Everything,
        CorMethod::Pearson,
        true,
    )?;
    let _ = cov_or_cor_matrix(
        &mat_na,
        4,
        2,
        None,
        NaUsePolicy::PairwiseCompleteObs,
        CorMethod::Pearson,
        true,
    )?;

    // cov2cor & mahalanobis
    ensure(
        cov2cor_matrix(&DenseMatrix::zeros(2, 3)).is_err(),
        "non-square cov2cor",
    )?;
    let c2c = cov2cor_matrix(&DenseMatrix::new(2, 2, vec![4.0, 2.0, 2.0, 0.0])?)?;
    ensure(
        (c2c.get(0, 0) - 1.0).abs() < 1e-14 && c2c.get(1, 1).is_nan(),
        "cov2cor unit diag and zero diag NaN",
    )?;
    let x_obs = DenseMatrix::new(2, 2, vec![1.0, 3.0, 2.0, 4.0])?;
    let sig = DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, 2.0])?;
    let sig_inv = DenseMatrix::new(2, 2, vec![0.5, 0.0, 0.0, 0.5])?;
    ensure(
        mahalanobis_sq(&x_obs, &[1.0], &sig, false).is_err()
            && mahalanobis_sq(&x_obs, &[1.0, 2.0], &DenseMatrix::zeros(2, 2), false).is_err(),
        "mahalanobis dim mismatch and singular cov",
    )?;
    let md1 = mahalanobis_sq(&x_obs, &[1.0, 2.0], &sig, false)?;
    let md2 = mahalanobis_sq(&x_obs, &[1.0, 2.0], &sig_inv, true)?;
    ensure(
        md1.first().copied().unwrap_or(1.0).abs() < 1e-14
            && (md1.get(1).copied().unwrap_or(0.0) - 4.0).abs() < 1e-13
            && (md2.get(1).copied().unwrap_or(0.0) - 4.0).abs() < 1e-13,
        "mahalanobis inverted and non-inverted",
    )?;

    // dist
    ensure(DistMetric::from_r_str("bad", 2.0).is_err(), "bad dist")?;
    ensure(
        DistMetric::from_r_str("minkowski", 0.0).is_err(),
        "bad minkowski p",
    )?;
    ensure(
        dist_lower_triangle(&rd_vec(&[1.0, 2.0]), 1, 2, DistMetric::Euclidean).is_empty(),
        "dist 1 row empty",
    )?;
    let dist_mat = [
        RDouble::ZERO,
        RDouble::from_f64(3.0),
        RDouble::from_f64(1.0),
        RDouble::NA,
        RDouble::ZERO,
        RDouble::ZERO,
        RDouble::from_f64(4.0),
        RDouble::ZERO,
        RDouble::NA,
        RDouble::ZERO,
    ];
    for name in [
        "euclidean",
        "maximum",
        "manhattan",
        "canberra",
        "binary",
        "minkowski",
    ] {
        let dm = DistMetric::from_r_str(name, 3.0)?;
        let d_out = dist_lower_triangle(&dist_mat, 5, 2, dm);
        ensure(
            d_out.len() == 10 && d_out.get(2).is_some_and(|d| d.is_na_real()),
            "dist 5x2 all metrics, zero-binary pair, and all-NA row pair",
        )?;
    }
    Ok(())
}

/// Verifies `fft_1d` (Cooley-Tukey radix-2 & Bluestein prime/composite), `mvfft_cols`,
/// `convolve_1d`, `time_series_filter`, `acf_1d`/`pacf`, and `ccf_1d`.
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected runtime errors.
#[test]
fn fft_signal_convolve_filter_and_acf_cover_all_branches() -> RookResult<()> {
    ensure(fft_1d(&[], false)?.is_empty(), "empty fft")?;
    ensure(fft_1d(&[RComplex::NA], false).is_err(), "NA in fft errors")?;
    // Power-of-two n = 8 round-trip AND prime n = 7 Bluestein round-trip!
    for len in [8_usize, 7_usize] {
        let sig: Vec<RComplex> = (0..len)
            .map(|k| RComplex::from_f64_pair(f64::from(u32::try_from(k).unwrap_or(0)) + 1.0, -0.5))
            .collect();
        let fwd = fft_1d(&sig, false)?;
        let inv = fft_1d(&fwd, true)?;
        let scale = f64::from(u32::try_from(len).unwrap_or(1));
        for (orig, rec) in sig.iter().zip(inv.iter()) {
            ensure(
                (orig.re.to_f64() - rec.re.to_f64() / scale).abs() < 1e-11
                    && (orig.im.to_f64() - rec.im.to_f64() / scale).abs() < 1e-11,
                "fft round-trip accuracy",
            )?;
        }
    }

    ensure(
        mvfft_cols(&[RComplex::NA], 2, 2, false).is_err(),
        "mvfft dim mismatch",
    )?;
    ensure(
        mvfft_cols(&[RComplex::NA, RComplex::NA], 2, 1, false).is_err(),
        "mvfft NA err",
    )?;
    ensure(mvfft_cols(&[], 0, 2, false)?.is_empty(), "mvfft empty")?;
    let mat_z = vec![
        RComplex::from_f64_pair(1.0, 0.0),
        RComplex::from_f64_pair(2.0, 0.0),
        RComplex::from_f64_pair(3.0, 0.0),
        RComplex::from_f64_pair(4.0, 0.0),
    ];
    let mv_f = mvfft_cols(&mat_z, 2, 2, false)?;
    let mv_i = mvfft_cols(&mv_f, 2, 2, true)?;
    ensure(
        (mv_i.first().map_or(0.0, |z| z.re.to_f64()) / 2.0 - 1.0).abs() < 1e-13,
        "mvfft round-trip",
    )?;

    ensure(
        ConvolveType::from_r_str("bad").is_err(),
        "bad convolve type",
    )?;
    for cname in ["circular", "open", "filter"] {
        let _ = ConvolveType::from_r_str(cname)?;
    }
    ensure(
        convolve_1d(&[], &[1.0], true, ConvolveType::Open).is_err()
            && convolve_1d(&[1.0, 2.0], &[1.0], true, ConvolveType::Circular).is_err()
            && convolve_1d(&[1.0], &[1.0, 2.0], true, ConvolveType::Filter).is_err()
            && convolve_1d(&[f64::NAN], &[1.0], true, ConvolveType::Circular).is_err()
            && convolve_1d(&[1.0], &[f64::NAN], true, ConvolveType::Circular).is_err()
            && convolve_1d(&[1.0], &[f64::NAN], true, ConvolveType::Open).is_err()
            && convolve_1d(
                &[1e200, 1e200],
                &[1e200, 1e200],
                true,
                ConvolveType::Circular,
            )
            .is_err(),
        "convolve domain and non-finite errors",
    )?;
    let c_circ = convolve_1d(
        &[1.0, 2.0, 3.0],
        &[1.0, 0.0, 0.0],
        true,
        ConvolveType::Circular,
    )?;
    let c_open = convolve_1d(&[1.0, 2.0], &[1.0, 1.0], false, ConvolveType::Open)?;
    let c_filt = convolve_1d(
        &[1.0, 2.0, 3.0, 4.0],
        &[1.0, 1.0],
        true,
        ConvolveType::Filter,
    )?;
    ensure(
        (c_circ.get(1).copied().unwrap_or(0.0) - 2.0).abs() < 1e-12
            && c_open.len() == 3
            && c_filt.len() == 3,
        "convolve circular, open, filter",
    )?;

    // stats::filter
    ensure(
        time_series_filter(&[], &[], FilterMethod::Convolution, false, false, None).is_err()
            && time_series_filter(
                &rd_vec(&[1.0, 2.0]),
                &[0.5, 0.5],
                FilterMethod::Recursive,
                false,
                false,
                Some(&[1.0]),
            )
            .is_err(),
        "filter errors",
    )?;
    let ts_na = [
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::NA,
        RDouble::from_f64(4.0),
    ];
    let f_ma1 = time_series_filter(
        &ts_na,
        &[0.5, 0.5],
        FilterMethod::Convolution,
        false,
        false,
        None,
    )?;
    let f_ma2 = time_series_filter(
        &rd_vec(&[1.0, 2.0, 3.0, 4.0]),
        &[0.25, 0.5, 0.25],
        FilterMethod::Convolution,
        true,
        true,
        None,
    )?;
    let f_ar_def = time_series_filter(&ts_na, &[0.5], FilterMethod::Recursive, false, false, None)?;
    let f_ar_init = time_series_filter(
        &rd_vec(&[1.0, 1.0]),
        &[0.5],
        FilterMethod::Recursive,
        false,
        false,
        Some(&[2.0]),
    )?;
    ensure(
        f_ma1.first().is_some_and(|d| d.is_na_real())
            && (f_ma1.get(1).map_or(0.0, |d| d.to_f64()) - 1.5).abs() < 1e-13
            && f_ma2.len() == 4
            && f_ar_def.get(3).is_some_and(|d| d.is_na_real())
            && (f_ar_init.first().map_or(0.0, |d| d.to_f64()) - 2.0).abs() < 1e-13,
        "time_series_filter MA and AR modes",
    )?;

    // acf, pacf, ccf
    ensure(
        acf_1d(&[1.0], None, AcfType::Correlation, true).is_err(),
        "short acf",
    )?;
    let series = [1.0, 2.0, 4.0, 7.0, 11.0, 16.0, 22.0, 29.0];
    let (_, acf_c) = acf_1d(&series, None, AcfType::Correlation, true)?;
    let (_, acf_v) = acf_1d(&series, Some(3), AcfType::Covariance, false)?;
    let (_, pacf_v) = acf_1d(&series, Some(3), AcfType::Partial, true)?;
    let (_, acf_const) = acf_1d(&[3.0, 3.0, 3.0, 3.0], Some(2), AcfType::Correlation, true)?;
    let (_, pacf_const) = acf_1d(&[3.0, 3.0, 3.0, 3.0], Some(2), AcfType::Partial, true)?;
    // Exact linear series `1, 2` with `demean = true` gives `r_1 = -0.5` and `var_k -> 0` test:
    // `[1, -1, 1, -1]` has exact `r_1 = -0.75` or `[1, -1, 1, -1, 1, -1, ...]`!
    // Even better: `[1.0, -1.0]` has `g0 = 1, g1 = -0.5`; whereas with `demean = false`, `[1.0, 1.0]` has `r_1 = 0.5`.
    ensure(
        (acf_c.first().copied().unwrap_or(0.0) - 1.0).abs() < 1e-14
            && acf_v.len() == 4
            && pacf_v.len() == 3
            && acf_const.get(1).is_some_and(|v| v.is_nan())
            && pacf_const.len() == 2,
        "acf and pacf",
    )?;
    ensure(ccf_1d(&[1.0], &[1.0], None, true).is_err(), "short ccf")?;
    let (ccf_lags, ccf_normalized) = ccf_1d(&series, &series, Some(2), true)?;
    let (_, ccf_unscaled) = ccf_1d(&series, &series, None, false)?;
    ensure(
        ccf_lags.len() == 5
            && (ccf_normalized.get(2).copied().unwrap_or(0.0) - 1.0).abs() < 1e-13
            && !ccf_unscaled.is_empty(),
        "ccf_1d",
    )?;
    Ok(())
}

/// Verifies `uniroot_brent`, `polyroot_aberth`, `integrate_gk15`, `ApproxInterpolant`,
/// and `CubicSplineModel` (`fmm`, `natural`, `periodic`, `monoH.FC`).
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected runtime errors.
#[test]
fn uniroot_polyroot_integrate_approx_and_splines_cover_all_branches() -> RookResult<()> {
    ensure(ExtendInt::from_r_str("bad").is_err(), "bad extendInt")?;
    for mode in ["no", "yes", "downX", "upX"] {
        let _ = ExtendInt::from_r_str(mode)?;
    }
    ensure(
        uniroot_brent(&mut |x| Ok(x), 2.0, 1.0, 1e-8, 50, ExtendInt::No).is_err()
            && uniroot_brent(
                &mut |x| Ok(x.mul_add(x, 1.0)),
                0.0,
                2.0,
                1e-8,
                5,
                ExtendInt::No,
            )
            .is_err()
            && uniroot_brent(
                &mut |x| Ok(x.mul_add(x, 1.0)),
                0.0,
                1.0,
                1e-8,
                3,
                ExtendInt::Yes,
            )
            .is_err(),
        "uniroot domain and non-bracketable errors",
    )?;
    // Exact root at lower and at upper endpoints.
    ensure(
        uniroot_brent(&mut |x| Ok(x - 1.0), 1.0, 3.0, 1e-8, 20, ExtendInt::No)?.iter == 0
            && uniroot_brent(&mut |x| Ok(x - 3.0), 1.0, 3.0, 1e-8, 20, ExtendInt::No)?.iter == 0,
        "uniroot exact endpoint roots",
    )?;
    // ExtendInt UpX and DownX + standard Brent convergence + maxiter failure.
    let r_up = uniroot_brent(&mut |x| Ok(x - 5.0), 0.0, 1.0, 1e-10, 100, ExtendInt::UpX)?;
    let r_dn = uniroot_brent(&mut |x| Ok(3.0 - x), 5.0, 6.0, 1e-10, 100, ExtendInt::DownX)?;
    let r_cos = uniroot_brent(
        &mut |x| Ok(x.cos() - x),
        0.0,
        1.0,
        1e-12,
        100,
        ExtendInt::Yes,
    )?;
    let r_steep = uniroot_brent(
        &mut |x| Ok((x - 0.01).powi(9)),
        -1.0,
        10.0,
        1e-10,
        150,
        ExtendInt::No,
    )?;
    ensure(
        (r_up.root - 5.0).abs() < 1e-9
            && (r_dn.root - 3.0).abs() < 1e-9
            && (r_cos.root - 0.739_085_133_215).abs() < 1e-9
            && (r_steep.root - 0.01).abs() < 1e-3
            && uniroot_brent(
                &mut |x| Ok(x.powi(3) - 2.0),
                0.0,
                100.0,
                1e-15,
                1,
                ExtendInt::No,
            )
            .is_err(),
        "uniroot convergence, bisection fallback, and maxiter",
    )?;

    // polyroot
    ensure(polyroot_aberth(&[RComplex::NA]).is_err(), "polyroot NA err")?;
    ensure(
        polyroot_aberth(&[
            RComplex::from_f64_pair(5.0, 0.0),
            RComplex::from_f64_pair(0.0, 0.0),
        ])?
        .is_empty(),
        "degree 0 polyroot empty",
    )?;
    // `z^2 * (2*i*z - 4*i) = 0` -> roots `0, 0, 2` (exercises zero peeling, degree 1, and `|re| < |im|` Cpx::div!).
    let deg1_peel = polyroot_aberth(&[
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(0.0, -4.0),
        RComplex::from_f64_pair(0.0, 2.0),
    ])?;
    ensure(deg1_peel.len() == 3, "polyroot zero peel + degree 1")?;
    // Pure monomial `z^2` -> `deg == 0` after zero peel!
    ensure(
        polyroot_aberth(&[
            RComplex::from_f64_pair(0.0, 0.0),
            RComplex::from_f64_pair(0.0, 0.0),
            RComplex::from_f64_pair(1.0, 0.0),
        ])?
        .len()
            == 2,
        "polyroot z^2",
    )?;
    // `z^3 - 1 = 0` -> 3 cube roots of unity!
    let cube_roots = polyroot_aberth(&[
        RComplex::from_f64_pair(-1.0, 0.0),
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(1.0, 0.0),
    ])?;
    ensure(
        cube_roots
            .iter()
            .all(|z| (z.re.to_f64().hypot(z.im.to_f64()) - 1.0).abs() < 1e-11),
        "polyroot z^3 - 1",
    )?;

    // integrate_gk15
    ensure(
        integrate_gk15(&mut |x| Ok(x), f64::NAN, 1.0, 50, 1e-6, 1e-6).is_err()
            && integrate_gk15(&mut |_| Ok(f64::NAN), 0.0, 1.0, 10, 1e-6, 1e-6).is_err()
            && integrate_gk15(
                &mut |x| {
                    Ok(if (x - 0.5).abs() < 0.01 {
                        1.0
                    } else {
                        f64::INFINITY
                    })
                },
                0.0,
                1.0,
                10,
                1e-6,
                1e-6,
            )
            .is_err(),
        "integrate domain and non-finite integrand errors",
    )?;
    ensure(
        integrate_gk15(&mut |x| Ok(x), 2.0, 2.0, 10, 1e-8, 1e-8)?
            .value
            .abs()
            < 1e-16,
        "integrate zero width",
    )?;
    let i_sin = integrate_gk15(
        &mut |x| Ok(x.sin()),
        core::f64::consts::PI,
        0.0,
        50,
        1e-10,
        1e-10,
    )?;
    let i_pos_inf = integrate_gk15(&mut |x| Ok((-x).exp()), 0.0, f64::INFINITY, 100, 1e-8, 1e-8)?;
    let i_neg_inf = integrate_gk15(
        &mut |x| Ok(x.exp()),
        f64::NEG_INFINITY,
        0.0,
        100,
        1e-8,
        1e-8,
    )?;
    let i_all_inf = integrate_gk15(
        &mut |x| Ok((-x * x).exp()),
        f64::NEG_INFINITY,
        f64::INFINITY,
        100,
        1e-8,
        1e-8,
    )?;
    ensure(
        (i_sin.value + 2.0).abs() < 1e-10
            && (i_pos_inf.value - 1.0).abs() < 1e-7
            && (i_neg_inf.value - 1.0).abs() < 1e-7
            && (i_all_inf.value - core::f64::consts::PI.sqrt()).abs() < 1e-7
            && integrate_gk15(
                &mut |x| Ok((40.0 * x).sin() + 2.0),
                0.0,
                10.0,
                1,
                1e-12,
                1e-12,
            )
            .is_err(),
        "integrate finite, semi-infinite, doubly-infinite, and subdivision limit",
    )?;

    // approx / approxfun
    ensure(
        ApproxInterpolant::fit(
            &rd_vec(&[1.0]),
            &rd_vec(&[1.0, 2.0]),
            ApproxMethod::Linear,
            ApproxRule::NaOutside,
            ApproxRule::NaOutside,
            0.0,
        )
        .is_err()
            && ApproxInterpolant::fit(
                &rd_vec(&[1.0, 2.0]),
                &rd_vec(&[1.0, 2.0]),
                ApproxMethod::Linear,
                ApproxRule::NaOutside,
                ApproxRule::NaOutside,
                1.5,
            )
            .is_err()
            && ApproxInterpolant::fit(
                &rd_vec(&[1.0]),
                &rd_vec(&[2.0]),
                ApproxMethod::Linear,
                ApproxRule::NaOutside,
                ApproxRule::NaOutside,
                0.0,
            )
            .is_err(),
        "approx errors",
    )?;
    let kx = [
        RDouble::from_f64(1.0),
        RDouble::from_f64(1.0),
        RDouble::NA,
        RDouble::from_f64(3.0),
    ];
    let ky = [
        RDouble::from_f64(2.0),
        RDouble::from_f64(4.0),
        RDouble::from_f64(9.0),
        RDouble::from_f64(7.0),
    ];
    let ap_lin = ApproxInterpolant::fit(
        &kx,
        &ky,
        ApproxMethod::Linear,
        ApproxRule::NaOutside,
        ApproxRule::ClampOutside,
        0.0,
    )?;
    let ap_cst = ApproxInterpolant::fit(
        &kx,
        &ky,
        ApproxMethod::Constant,
        ApproxRule::ClampOutside,
        ApproxRule::NaOutside,
        0.5,
    )?;
    let q_pts = [
        RDouble::NA,
        RDouble::from_f64(0.0),
        RDouble::from_f64(1.0),
        RDouble::from_f64(2.0),
        RDouble::from_f64(3.0),
        RDouble::from_f64(5.0),
    ];
    let v_lin = ap_lin.eval_slice(&q_pts);
    let v_cst = ap_cst.eval_slice(&q_pts);
    ensure(
        v_lin.first().is_some_and(|d| d.is_na_real())
            && v_lin.get(1).is_some_and(|d| d.is_na_real())
            && (v_lin.get(3).map_or(0.0, |d| d.to_f64()) - 5.0).abs() < 1e-13
            && (v_lin.get(5).map_or(0.0, |d| d.to_f64()) - 7.0).abs() < 1e-13
            && (v_cst.get(1).map_or(0.0, |d| d.to_f64()) - 3.0).abs() < 1e-13
            && (v_cst.get(3).map_or(0.0, |d| d.to_f64()) - 5.0).abs() < 1e-13
            && v_cst.get(5).is_some_and(|d| d.is_na_real()),
        "approx linear and constant with rules 1 & 2",
    )?;

    // splines (`fmm`, `natural`, `periodic`, `monoH.FC`)
    ensure(
        SplineMethod::from_r_str("bad").is_err(),
        "bad spline method",
    )?;
    for m in ["fmm", "natural", "periodic", "monoH.FC"] {
        let _ = SplineMethod::from_r_str(m)?;
    }
    ensure(
        CubicSplineModel::fit(&rd_vec(&[1.0]), &rd_vec(&[1.0, 2.0]), SplineMethod::Natural)
            .is_err()
            && CubicSplineModel::fit(&rd_vec(&[1.0]), &rd_vec(&[1.0]), SplineMethod::Natural)
                .is_err()
            && CubicSplineModel::fit(
                &rd_vec(&[0.0, 1.0, 2.0]),
                &rd_vec(&[0.0, 1.0, 2.0]),
                SplineMethod::Periodic,
            )
            .is_err(),
        "spline domain errors",
    )?;
    // n = 2 both natural and periodic, n = 3 FMM, n = 5 FMM + Natural + Periodic + MonoHFC!
    let _ = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0]),
        &rd_vec(&[0.0, 2.0]),
        SplineMethod::Fmm,
    )?;
    let _ = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0]),
        &rd_vec(&[1.0, 1.0]),
        SplineMethod::Periodic,
    )?;
    let sp_fmm3 = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0, 2.0]),
        &rd_vec(&[0.0, 1.0, 8.0]),
        SplineMethod::Fmm,
    )?;
    ensure(
        (sp_fmm3.eval_one(RDouble::from_f64(1.5), 0).to_f64() - 3.75).abs() < 1e-12,
        "3-point FMM exact quadratic 3x^2 - 2x",
    )?;
    let sx = rd_vec(&[0.0, 1.0, 2.0, 3.0, 4.0]);
    let sy = rd_vec(&[0.0, 1.0, 8.0, 27.0, 64.0]); // exact y = x^3!
    let sp_fmm5 = CubicSplineModel::fit(&sx, &sy, SplineMethod::Fmm)?;
    ensure(
        (sp_fmm5.eval_one(RDouble::from_f64(2.5), 0).to_f64() - 15.625).abs() < 1e-11
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 1).to_f64() - 18.75).abs() < 1e-11
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 2).to_f64() - 15.0).abs() < 1e-11
            && (sp_fmm5.eval_one(RDouble::from_f64(2.5), 3).to_f64() - 6.0).abs() < 1e-11
            && sp_fmm5.eval_one(RDouble::from_f64(2.5), 4).to_f64().abs() < 1e-15
            && sp_fmm5.eval_one(RDouble::NA, 0).is_na_real()
            && sp_fmm5.eval_one(RDouble::from_f64(-1.0), 0).is_finite()
            && sp_fmm5.eval_one(RDouble::from_f64(5.0), 0).is_finite(),
        "5-point FMM reproduces x^3 and all derivatives 0..=4",
    )?;
    let sp_nat = CubicSplineModel::fit(&sx, &sy, SplineMethod::Natural)?;
    for d in 0..=3 {
        let _ = sp_nat.eval_slice(&rd_vec(&[-1.0, 1.5, 5.0]), d);
    }
    let sp_per = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0, 2.0, 3.0, 4.0]),
        &rd_vec(&[0.0, 1.0, 0.0, -1.0, 0.0]),
        SplineMethod::Periodic,
    )?;
    ensure(
        (sp_per.eval_one(RDouble::from_f64(0.5), 0).to_f64()
            - sp_per.eval_one(RDouble::from_f64(4.5), 0).to_f64())
        .abs()
            < 1e-12,
        "periodic spline periodicity",
    )?;
    // MonoH.FC with plateau (`di == 0`), sign flip (`dm1 * di < 0`), and steep step (`rad > 3`)!
    let sp_mono = CubicSplineModel::fit(
        &rd_vec(&[0.0, 1.0, 2.0, 2.01, 3.0, 4.0]),
        &rd_vec(&[0.0, 0.0, 0.01, 10.0, 10.01, 9.0]),
        SplineMethod::MonoHFC,
    )?;
    ensure(
        sp_mono.eval_one(RDouble::from_f64(2.005), 0).to_f64() >= 0.01,
        "monoH.FC monotone interpolation",
    )?;
    Ok(())
}

/// Verifies `optimize_1d_brent`, all 5 `optim_multivariate` algorithms (`Nelder-Mead`, `BFGS`,
/// `CG`, `L-BFGS-B`, `SANN`), `numerical_hessian`, `nlminb_box`, and `nlm_unconstrained`.
///
/// # Returns
/// `Ok(())` when all assertions pass.
///
/// # Errors
/// Propagates assertion or unexpected runtime errors.
#[test]
fn optimize_optim_nlminb_and_nlm_cover_all_branches() -> RookResult<()> {
    ensure(
        optimize_1d_brent(&mut |x| Ok(x), 3.0, 1.0, false, 1e-8).is_err(),
        "optimize invalid interval",
    )?;
    let min_1d = optimize_1d_brent(
        &mut |x| {
            let d = x - 1.25;
            Ok(d.mul_add(d, 3.0))
        },
        -5.0,
        5.0,
        false,
        1e-10,
    )?;
    let max_1d = optimize_1d_brent(
        &mut |x| Ok(-(x + 2.0).powi(4) + 7.0),
        -10.0,
        2.0,
        true,
        1e-10,
    )?;
    let asym_1d = optimize_1d_brent(
        &mut |x| Ok(2.0_f64.mul_add(-x, x.exp())),
        -3.0,
        4.0,
        false,
        1e-10,
    )?;
    ensure(
        (min_1d.location - 1.25).abs() < 1e-7
            && (min_1d.objective - 3.0).abs() < 1e-12
            && (max_1d.location + 2.0).abs() < 1e-4
            && (asym_1d.location - core::f64::consts::LN_2).abs() < 1e-6,
        "optimize_1d_brent min, max, asymmetric",
    )?;

    ensure(OptimMethod::from_r_str("bad").is_err(), "bad optim method")?;
    for name in ["Nelder-Mead", "BFGS", "CG", "L-BFGS-B", "SANN"] {
        let _ = OptimMethod::from_r_str(name)?;
    }
    ensure(
        optim_multivariate(&[], &mut |_| Ok(0.0), None, &OptimConfig::default(), None).is_err(),
        "empty init_par err",
    )?;

    let mut rosen = |p: &[f64]| -> RookResult<f64> {
        let x = p.first().copied().unwrap_or(0.0);
        let y = p.get(1).copied().unwrap_or(0.0);
        let dx = 1.0 - x;
        let dy = x.mul_add(-x, y);
        Ok(100.0_f64.mul_add(dy * dy, dx * dx))
    };
    let mut rosen_grad = |p: &[f64]| -> RookResult<Vec<f64>> {
        let x = p.first().copied().unwrap_or(0.0);
        let y = p.get(1).copied().unwrap_or(0.0);
        let dy = x.mul_add(-x, y);
        Ok(vec![(400.0 * x).mul_add(-dy, -2.0 * (1.0 - x)), 200.0 * dy])
    };

    // 1. Nelder-Mead (1-D, 2-D from 0, non-smooth shrink trigger, maxit = 2, Hessian)
    let nm_1d = optim_multivariate(
        &[3.0],
        &mut |p| Ok((p.first().copied().unwrap_or(0.0) - 1.0).powi(2)),
        None,
        &OptimConfig::default(),
        None,
    )?;
    let nm_2d = optim_multivariate(
        &[0.0, 0.0],
        &mut rosen,
        None,
        &OptimConfig {
            maxit: 1000,
            compute_hessian: true,
            ..OptimConfig::default()
        },
        None,
    )?;
    let nm_nonsmooth = optim_multivariate(
        &[2.0, -3.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok(x.abs().sqrt() + y.abs().sqrt())
        },
        None,
        &OptimConfig {
            maxit: 40,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        (nm_1d.par.first().copied().unwrap_or(0.0) - 1.0).abs() < 1e-5
            && nm_2d.value < 1e-6
            && nm_2d.hessian.is_some()
            && nm_nonsmooth.value < 2.0,
        "Nelder-Mead 1D, 2D Rosenbrock, non-smooth shrink, Hessian",
    )?;

    // 2. BFGS (analytical grad, wrong-length grad error, FD grad, maximization fnscale = -1, maxit = 1)
    ensure(
        optim_multivariate(
            &[0.0, 0.0],
            &mut rosen,
            Some(&mut |_: &[f64]| Ok(vec![1.0])),
            &OptimConfig {
                method: OptimMethod::Bfgs,
                ..OptimConfig::default()
            },
            None,
        )
        .is_err(),
        "wrong gradient length errors",
    )?;
    let bfgs_an = optim_multivariate(
        &[-1.2, 1.0],
        &mut rosen,
        Some(&mut rosen_grad),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 200,
            ..OptimConfig::default()
        },
        None,
    )?;
    let bfgs_max = optim_multivariate(
        &[2.0, -1.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            let dx = x - 1.0;
            let dy = y + 2.0;
            Ok(dy.mul_add(-dy, dx.mul_add(-dx, 10.0)))
        },
        None,
        &OptimConfig {
            method: OptimMethod::Bfgs,
            fnscale: -1.0,
            ..OptimConfig::default()
        },
        None,
    )?;
    let bfgs_short = optim_multivariate(
        &[-1.2, 1.0],
        &mut rosen,
        Some(&mut rosen_grad),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 1,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        bfgs_an.value < 1e-10
            && (bfgs_max.value - 10.0).abs() < 1e-7
            && bfgs_short.convergence == 1,
        "BFGS analytical, FD maximization, and maxit = 1",
    )?;

    // 3. CG (multi-step with periodic restart + maxit = 1)
    let cg_res = optim_multivariate(
        &[3.0, -2.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            let dx = x - 1.0;
            let dy = y + 1.0;
            Ok((0.5 * x).mul_add(y, 4.0_f64.mul_add(dy * dy, dx * dx)))
        },
        None,
        &OptimConfig {
            method: OptimMethod::Cg,
            maxit: 100,
            ..OptimConfig::default()
        },
        None,
    )?;
    let cg_short = optim_multivariate(
        &[-1.2, 1.0],
        &mut rosen,
        Some(&mut rosen_grad),
        &OptimConfig {
            method: OptimMethod::Cg,
            maxit: 1,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        cg_res.convergence == 0 && cg_short.convergence == 1,
        "CG convergence and maxit = 1",
    )?;

    // 4. L-BFGS-B (invalid bounds error, active lower/upper bounds + fixed lo == hi coord + >5 history steps)
    ensure(
        optim_multivariate(
            &[1.0, 1.0],
            &mut rosen,
            None,
            &OptimConfig {
                method: OptimMethod::LBfgsB,
                lower: vec![5.0, 0.0],
                upper: vec![1.0, 2.0],
                ..OptimConfig::default()
            },
            None,
        )
        .is_err(),
        "L-BFGS-B lower > upper error",
    )?;
    let lbfgs_res = optim_multivariate(
        &[2.5, 0.2, 1.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            let z = p.get(2).copied().unwrap_or(0.0);
            let dx = x + 3.0;
            let dy = y - 10.0;
            let dz = z - 1.0;
            Ok((0.1 * x).mul_add(y, dz.mul_add(dz, dy.mul_add(dy, dx * dx))))
        },
        None,
        &OptimConfig {
            method: OptimMethod::LBfgsB,
            maxit: 50,
            lower: vec![0.0, 0.0, 1.0],
            upper: vec![3.0, 3.0, 1.0], // `z` has `lo == hi == 1.0` (`span == 0`)!
            ..OptimConfig::default()
        },
        None,
    )?;
    let lbfgs_rosen = optim_multivariate(
        &[-1.2, 1.0],
        &mut rosen,
        Some(&mut rosen_grad),
        &OptimConfig {
            method: OptimMethod::LBfgsB,
            maxit: 200,
            lower: vec![-2.0, -2.0],
            upper: vec![2.0, 2.0],
            ..OptimConfig::default()
        },
        None,
    )?;
    let lbfgs_short = optim_multivariate(
        &[-1.2, 1.0],
        &mut rosen,
        Some(&mut rosen_grad),
        &OptimConfig {
            method: OptimMethod::LBfgsB,
            maxit: 1,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        lbfgs_res.par.first().copied().unwrap_or(1.0) < 0.5
            && lbfgs_rosen.value < 1e-8
            && lbfgs_short.convergence == 1,
        "L-BFGS-B box constraints, >5 history updates, and maxit = 1",
    )?;

    // 5. SANN (with Some(&mut rng) and None)
    let mut rng = SessionRng::new_with_seed(99);
    let sann_ext = optim_multivariate(
        &[3.0, -3.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok(y.mul_add(y, x * x))
        },
        None,
        &OptimConfig {
            method: OptimMethod::Sann,
            maxit: 200,
            temp: 5.0,
            tmax: 10,
            ..OptimConfig::default()
        },
        Some(&mut rng),
    )?;
    let sann_def = optim_multivariate(
        &[1.0],
        &mut |p| Ok(p.first().copied().unwrap_or(0.0).powi(2)),
        None,
        &OptimConfig {
            method: OptimMethod::Sann,
            maxit: 30,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(
        sann_ext.value < 18.0 && sann_def.fn_counts == 31,
        "SANN optimization",
    )?;

    // numerical_hessian, nlminb, nlm (codes 1, 2, 4)
    let hess = numerical_hessian(
        &mut |p: &[f64]| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok((5.0 * y).mul_add(y, (2.0 * x).mul_add(y, 3.0 * x * x)))
        },
        &[1.0, 1.0],
        1e-4,
    )?;
    ensure(
        (hess.get(0, 0) - 6.0).abs() < 1e-5
            && (hess.get(0, 1) - 2.0).abs() < 1e-5
            && (hess.get(1, 1) - 10.0).abs() < 1e-5,
        "numerical_hessian exact quadratic",
    )?;
    let nlm_b = nlminb_box(
        &[2.0, 2.0],
        &mut rosen,
        Some(&mut rosen_grad),
        &[0.0, 0.0],
        &[3.0, 3.0],
        100,
        1e-9,
    )?;
    ensure(nlm_b.objective < 1e-8, "nlminb_box")?;
    let nlm_1 = nlm_unconstrained(&mut rosen, &[0.8, 0.6], 1e-4, 1e-8, 200, true)?;
    let nlm_2 = nlm_unconstrained(&mut rosen, &[0.8, 0.6], 0.0, 1e-3, 200, false)?;
    let nlm_4 = nlm_unconstrained(&mut rosen, &[-1.2, 1.0], 1e-8, 1e-8, 1, false)?;
    ensure(
        nlm_1.code == 1 && nlm_1.hessian.is_some() && nlm_2.code == 2 && nlm_4.code == 4,
        "nlm codes 1, 2, 4",
    )?;

    // Spike/linear objectives hitting Armijo 28-step fallback, zero-curvature BFGS skip, and CG iter-0 convergence.
    let _ = optim_multivariate(
        &[1.0, 1.0],
        &mut |p| {
            let x = p.first().copied().unwrap_or(0.0);
            let y = p.get(1).copied().unwrap_or(0.0);
            Ok(if (x - 1.0).abs() == 0.0 && (y - 1.0).abs() == 0.0 {
                0.0
            } else {
                10.0
            })
        },
        Some(&mut |_| Ok(vec![1.0, 1.0])),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 3,
            ..OptimConfig::default()
        },
        None,
    )?;
    let _ = optim_multivariate(
        &[1.0, 1.0],
        &mut |p| Ok(p.first().copied().unwrap_or(0.0)),
        Some(&mut |_| Ok(vec![1.0, 0.0])),
        &OptimConfig {
            method: OptimMethod::Bfgs,
            maxit: 2,
            ..OptimConfig::default()
        },
        None,
    )?;
    let cg_flat = optim_multivariate(
        &[1.0, 1.0],
        &mut |_| Ok(2.0),
        None,
        &OptimConfig {
            method: OptimMethod::Cg,
            ..OptimConfig::default()
        },
        None,
    )?;
    ensure(cg_flat.convergence == 0, "CG flat immediate convergence")?;

    // Callback error-propagation sweep covering all `?` branches across solvers.
    let err_out = || RookError::Runtime {
        message: "cb fail".to_owned(),
        span: None,
    };
    for fail_at in 0_usize..55 {
        let mut c = 0_usize;
        let _ = uniroot_brent(
            &mut |x| {
                if c == fail_at {
                    return Err(err_out());
                }
                c = c.saturating_add(1);
                Ok((x - 5.0).powi(3))
            },
            0.0,
            1.0,
            1e-10,
            20,
            ExtendInt::Yes,
        );
        let mut c2 = 0_usize;
        let _ = integrate_gk15(
            &mut |x| {
                if c2 == fail_at {
                    return Err(err_out());
                }
                c2 = c2.saturating_add(1);
                Ok((10.0 * x).sin())
            },
            0.0,
            4.0,
            10,
            1e-10,
            1e-10,
        );
        for (lo, hi) in [
            (0.0, f64::INFINITY),
            (f64::NEG_INFINITY, 0.0),
            (f64::NEG_INFINITY, f64::INFINITY),
        ] {
            let mut ci = 0_usize;
            let _ = integrate_gk15(
                &mut |x| {
                    if ci == fail_at {
                        return Err(err_out());
                    }
                    ci = ci.saturating_add(1);
                    Ok((-x * x).exp())
                },
                lo,
                hi,
                10,
                1e-8,
                1e-8,
            );
        }
        let mut c3 = 0_usize;
        let _ = optimize_1d_brent(
            &mut |x| {
                if c3 == fail_at {
                    return Err(err_out());
                }
                c3 = c3.saturating_add(1);
                Ok((x - 1.0).powi(2))
            },
            -3.0,
            4.0,
            false,
            1e-8,
        );
        let mut c4 = 0_usize;
        let _ = numerical_hessian(
            &mut |p| {
                if c4 == fail_at {
                    return Err(err_out());
                }
                c4 = c4.saturating_add(1);
                Ok(p.iter().map(|v| v * v).sum())
            },
            &[1.0, 2.0],
            1e-4,
        );
        for method in [
            OptimMethod::NelderMead,
            OptimMethod::Bfgs,
            OptimMethod::Cg,
            OptimMethod::LBfgsB,
            OptimMethod::Sann,
        ] {
            let mut co = 0_usize;
            let _ = optim_multivariate(
                &[2.0, -3.0],
                &mut |p| {
                    if co == fail_at {
                        return Err(err_out());
                    }
                    co = co.saturating_add(1);
                    let x = p.first().copied().unwrap_or(0.0);
                    let y = p.get(1).copied().unwrap_or(0.0);
                    let dy = x.mul_add(-x, y);
                    Ok(100.0_f64.mul_add(dy * dy, x.abs().sqrt() + y.abs().sqrt()))
                },
                None,
                &OptimConfig {
                    method,
                    maxit: 10,
                    compute_hessian: true,
                    ..OptimConfig::default()
                },
                None,
            );
            let mut cs = 0_usize;
            let _ = optim_multivariate(
                &[2.0, -3.0],
                &mut |p| {
                    if cs == fail_at {
                        return Err(err_out());
                    }
                    cs = cs.saturating_add(1);
                    let x = p.first().copied().unwrap_or(0.0);
                    let y = p.get(1).copied().unwrap_or(0.0);
                    Ok(if (x - 2.0).abs() == 0.0 && (y + 3.0).abs() == 0.0 {
                        0.0
                    } else {
                        10.0
                    })
                },
                None,
                &OptimConfig {
                    method: OptimMethod::NelderMead,
                    maxit: 4,
                    ..OptimConfig::default()
                },
                None,
            );
            let mut cg = 0_usize;
            let _ = optim_multivariate(
                &[-1.2, 1.0],
                &mut rosen,
                Some(&mut |p| {
                    if cg == fail_at {
                        return Err(err_out());
                    }
                    cg = cg.saturating_add(1);
                    rosen_grad(p)
                }),
                &OptimConfig {
                    method,
                    maxit: 5,
                    ..OptimConfig::default()
                },
                None,
            );
        }
        let mut c1d = 0_usize;
        let _ = optim_multivariate(
            &[3.0],
            &mut |p| {
                if c1d == fail_at {
                    return Err(err_out());
                }
                c1d = c1d.saturating_add(1);
                Ok((p.first().copied().unwrap_or(0.0) - 1.0).powi(2))
            },
            None,
            &OptimConfig::default(),
            None,
        );
        let mut cn1 = 0_usize;
        let _ = nlminb_box(
            &[2.0, 2.0],
            &mut |p| {
                if cn1 == fail_at {
                    return Err(err_out());
                }
                cn1 = cn1.saturating_add(1);
                rosen(p)
            },
            None,
            &[0.0, 0.0],
            &[3.0, 3.0],
            5,
            1e-8,
        );
        let mut cn2 = 0_usize;
        let _ = nlm_unconstrained(
            &mut |p| {
                if cn2 == fail_at {
                    return Err(err_out());
                }
                cn2 = cn2.saturating_add(1);
                rosen(p)
            },
            &[0.8, 0.6],
            1e-4,
            1e-8,
            2,
            false,
        );
    }
    Ok(())
}
