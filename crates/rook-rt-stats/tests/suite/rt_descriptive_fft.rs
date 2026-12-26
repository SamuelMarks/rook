// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Descriptive statistics, covariance/distance, `FFT`/signal, `polyroot`, `integrate`, and `approx` tests.

use rook_core::{RComplex, RDouble};
use rook_error::{RookResult, ensure};
use rook_rt_linalg::DenseMatrix;
use rook_rt_stats::numerics::{
    AcfType, ApproxInterpolant, ApproxMethod, ApproxRule, ConvolveType, CorMethod, DistMetric,
    FilterMethod, NaUsePolicy, QuantileType, acf_1d, ccf_1d, convolve_1d, cov_or_cor_matrix,
    cov2cor_matrix, dist_lower_triangle, fft_1d, fivenum_r, integrate_gk15, iqr_r, mad_r,
    mahalanobis_sq, median_r, mvfft_cols, polyroot_aberth, quantile_r, sd_1d, time_series_filter,
    var_1d, weighted_mean_r,
};

/// Converts a slice of `f64` values into a `Vec<RDouble>`.
///
/// # Arguments
/// * `vals` - Raw `f64` slice.
///
/// # Returns
/// Vector of [`RDouble`] elements.
#[must_use]
fn rd_vec(vals: &[f64]) -> Vec<RDouble> {
    vals.iter().copied().map(RDouble::from_f64).collect()
}

/// Verifies all 9 Hyndman-Fan `QuantileType` definitions and `quantile_r` boundary/NA handling.
#[test]
fn hyndman_fan_quantiles_cover_all_nine_types_and_errors() -> RookResult<()> {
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
    let with_na = [RDouble::from_f64(1.0), RDouble::NA, RDouble::from_f64(3.0)];
    ensure(
        quantile_r(&sample_even, &rd_vec(&[-0.1]), false, QuantileType::Type7).is_err()
            && quantile_r(&sample_even, &rd_vec(&[1.1]), false, QuantileType::Type7).is_err()
            && quantile_r(&with_na, &rd_vec(&[0.5]), false, QuantileType::Type7).is_err()
            && (quantile_r(&with_na, &rd_vec(&[0.5]), true, QuantileType::Type7)?
                .first()
                .map_or(0.0, |d| d.to_f64())
                - 2.0)
                .abs()
                < 1e-13
            && quantile_r(&[], &rd_vec(&[0.5]), true, QuantileType::Type7)?
                .first()
                .is_some_and(|d| d.is_na_real()),
        "quantile bounds, NA handling, and empty input",
    )?;
    Ok(())
}

/// Verifies `median_r`, `iqr_r`, `mad_r`, `fivenum_r`, `weighted_mean_r`, `var_1d`, and `sd_1d`.
#[test]
fn robust_summaries_weighted_mean_var_and_sd_cover_all_branches() -> RookResult<()> {
    let sample_even = rd_vec(&[10.0, 20.0, 30.0, 40.0]);
    let with_na = [RDouble::from_f64(1.0), RDouble::NA, RDouble::from_f64(3.0)];
    ensure(
        median_r(&[], true).is_na_real()
            && median_r(&with_na, false).is_na_real()
            && (median_r(&with_na, true).to_f64() - 2.0).abs() < 1e-13
            && (median_r(&rd_vec(&[1.0, 5.0, 2.0]), false).to_f64() - 2.0).abs() < 1e-13
            && (median_r(&sample_even, false).to_f64() - 25.0).abs() < 1e-13
            && (iqr_r(&sample_even, false, QuantileType::Type7)?.to_f64() - 15.0).abs() < 1e-13
            && iqr_r(&with_na, false, QuantileType::Type7).is_err(),
        "median_r and iqr_r",
    )?;
    ensure(
        mad_r(&[], None, 1.4826, true, false, false).is_na_real()
            && mad_r(&with_na, None, 1.4826, false, false, false).is_na_real()
            && mad_r(&sample_even, None, 1.0, false, false, false).to_f64() > 0.0
            && mad_r(&sample_even, Some(25.0), 1.0, false, true, false).to_f64() > 0.0
            && mad_r(&sample_even, Some(25.0), 1.0, false, false, true).to_f64() > 0.0
            && mad_r(&rd_vec(&[1.0, 2.0, 4.0]), None, 1.0, false, false, false).to_f64() > 0.0
            && fivenum_r(&[], true).iter().all(|d| d.is_na_real())
            && fivenum_r(&with_na, false).iter().all(|d| d.is_na_real())
            && fivenum_r(&rd_vec(&[1.0, 2.0, 3.0, 4.0, 5.0]), false).len() == 5,
        "mad_r and fivenum_r",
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
    Ok(())
}

/// Verifies `cov_or_cor_matrix` across Pearson/Kendall/Spearman and all 5 `NaUsePolicy` modes.
#[test]
fn covariance_and_correlation_matrices_cover_all_methods_and_na_policies() -> RookResult<()> {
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
            (&[], 0, 0),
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
            cov_or_cor_matrix((&mat_clean, 4, 2), None, NaUsePolicy::AllObs, method, false)?;
        let (_, _, cor_values) =
            cov_or_cor_matrix((&mat_clean, 4, 2), None, NaUsePolicy::AllObs, method, true)?;
        ensure(
            cov_out.len() == 4 && cor_values.len() == 4,
            "cov and cor 2x2",
        )?;
    }
    // Constant column -> NA correlation in Pearson & Kendall.
    let const_col = rd_vec(&[5.0, 5.0, 5.0]);
    ensure(
        cov_or_cor_matrix(
            (&const_col, 3, 1),
            None,
            NaUsePolicy::AllObs,
            CorMethod::Pearson,
            true,
        )?
        .2
        .first()
        .is_some_and(|d| d.is_na_real())
            && cov_or_cor_matrix(
                (&const_col, 3, 1),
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
    Ok(())
}

/// Verifies `cov_or_cor_matrix` across all 5 `NaUsePolicy` missing-value modes.
#[test]
fn covariance_and_correlation_na_policies_cover_all_branches() -> RookResult<()> {
    let mat_clean = rd_vec(&[1.0, 2.0, 2.0, 4.0, 10.0, 20.0, 15.0, 30.0]);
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
            (&mat_na, 4, 2),
            None,
            NaUsePolicy::AllObs,
            CorMethod::Pearson,
            true,
        )
        .is_err()
            && cov_or_cor_matrix(
                (&[RDouble::NA, RDouble::NA], 2, 1),
                None,
                NaUsePolicy::CompleteObs,
                CorMethod::Pearson,
                true,
            )
            .is_err()
            && cov_or_cor_matrix(
                (&[RDouble::NA, RDouble::ONE], 2, 1),
                None,
                NaUsePolicy::NaOrComplete,
                CorMethod::Pearson,
                true,
            )?
            .2
            .first()
            .is_some_and(|d| d.is_na_real()),
        "AllObs, CompleteObs, and NaOrComplete NA policies",
    )?;
    let _ = cov_or_cor_matrix(
        (&mat_na, 4, 2),
        Some((&mat_clean, 2)),
        NaUsePolicy::CompleteObs,
        CorMethod::Pearson,
        true,
    )?;
    let _ = cov_or_cor_matrix(
        (&mat_na, 4, 2),
        None,
        NaUsePolicy::Everything,
        CorMethod::Pearson,
        true,
    )?;
    let _ = cov_or_cor_matrix(
        (&mat_na, 4, 2),
        None,
        NaUsePolicy::PairwiseCompleteObs,
        CorMethod::Pearson,
        true,
    )?;
    Ok(())
}

/// Verifies `cov2cor_matrix`, `mahalanobis_sq`, and all 6 `DistMetric` modes in `dist_lower_triangle`.
#[test]
fn cov2cor_mahalanobis_and_dist_metrics_cover_all_branches() -> RookResult<()> {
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

    ensure(
        DistMetric::from_r_str("bad", 2.0).is_err()
            && DistMetric::from_r_str("minkowski", 0.0).is_err()
            && dist_lower_triangle(&rd_vec(&[1.0, 2.0]), 1, 2, DistMetric::Euclidean).is_empty(),
        "dist metric validation and 1-row empty",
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

/// Verifies `fft_1d` (Cooley-Tukey radix-2 and Bluestein prime), `mvfft_cols`, and `convolve_1d`.
#[test]
fn fft_mvfft_and_convolve_cover_all_branches() -> RookResult<()> {
    ensure(
        fft_1d(&[], false)?.is_empty() && fft_1d(&[RComplex::NA], false).is_err(),
        "empty and NA fft",
    )?;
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
        mvfft_cols(&[RComplex::NA], 2, 2, false).is_err()
            && mvfft_cols(&[RComplex::NA, RComplex::NA], 2, 1, false).is_err()
            && mvfft_cols(&[], 0, 2, false)?.is_empty(),
        "mvfft error and empty checks",
    )?;
    let mat_z = vec![
        RComplex::from_f64_pair(1.0, 0.0),
        RComplex::from_f64_pair(2.0, 0.0),
        RComplex::from_f64_pair(3.0, 0.0),
        RComplex::from_f64_pair(4.0, 0.0),
    ];
    let mv_f = mvfft_cols(&mat_z, 2, 2, false)?;
    let mv_i = mvfft_cols(&mv_f, 2, 2, true)?;
    ensure(
        (mv_i.first().map_or(0.0, |z| z.re.to_f64()) / 2.0 - 1.0).abs() < 1e-13
            && ConvolveType::from_r_str("bad").is_err(),
        "mvfft round-trip and bad ConvolveType",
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
    Ok(())
}

/// Verifies `time_series_filter` (`Convolution` & `Recursive`), `acf_1d`/`pacf`, and `ccf_1d`.
#[test]
fn time_series_filter_acf_pacf_and_ccf_cover_all_branches() -> RookResult<()> {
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
    ensure(
        acf_1d(&[1.0], None, AcfType::Correlation, true).is_err()
            && ccf_1d(&[1.0], &[1.0], None, true).is_err(),
        "short acf and ccf errors",
    )?;
    let series = [1.0, 2.0, 4.0, 7.0, 11.0, 16.0, 22.0, 29.0];
    let (_, acf_c) = acf_1d(&series, None, AcfType::Correlation, true)?;
    let (_, acf_v) = acf_1d(&series, Some(3), AcfType::Covariance, false)?;
    let (_, pacf_v) = acf_1d(&series, Some(3), AcfType::Partial, true)?;
    let (_, acf_const) = acf_1d(&[3.0, 3.0, 3.0, 3.0], Some(2), AcfType::Correlation, true)?;
    let (_, pacf_const) = acf_1d(&[3.0, 3.0, 3.0, 3.0], Some(2), AcfType::Partial, true)?;
    let (ccf_lags, ccf_normalized) = ccf_1d(&series, &series, Some(2), true)?;
    let (_, ccf_unscaled) = ccf_1d(&series, &series, None, false)?;
    ensure(
        (acf_c.first().copied().unwrap_or(0.0) - 1.0).abs() < 1e-14
            && acf_v.len() == 4
            && pacf_v.len() == 3
            && acf_const.get(1).is_some_and(|v| v.is_nan())
            && pacf_const.len() == 2
            && ccf_lags.len() == 5
            && (ccf_normalized.get(2).copied().unwrap_or(0.0) - 1.0).abs() < 1e-13
            && !ccf_unscaled.is_empty(),
        "acf, pacf, and ccf_1d",
    )?;
    Ok(())
}

/// Verifies `polyroot_aberth` across `NA`, degree-0, zero-peeling, monomial, and cubic inputs.
#[test]
fn polyroot_aberth_covers_all_branches() -> RookResult<()> {
    ensure(
        polyroot_aberth(&[RComplex::NA]).is_err()
            && polyroot_aberth(&[
                RComplex::from_f64_pair(5.0, 0.0),
                RComplex::from_f64_pair(0.0, 0.0),
            ])?
            .is_empty(),
        "polyroot NA and degree 0",
    )?;
    let deg1_peel = polyroot_aberth(&[
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(0.0, -4.0),
        RComplex::from_f64_pair(0.0, 2.0),
    ])?;
    let cube_roots = polyroot_aberth(&[
        RComplex::from_f64_pair(-1.0, 0.0),
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(0.0, 0.0),
        RComplex::from_f64_pair(1.0, 0.0),
    ])?;
    ensure(
        deg1_peel.len() == 3
            && polyroot_aberth(&[
                RComplex::from_f64_pair(0.0, 0.0),
                RComplex::from_f64_pair(0.0, 0.0),
                RComplex::from_f64_pair(1.0, 0.0),
            ])?
            .len()
                == 2
            && cube_roots
                .iter()
                .all(|z| (z.re.to_f64().hypot(z.im.to_f64()) - 1.0).abs() < 1e-11),
        "polyroot zero peel, monomial, and cube roots",
    )?;
    Ok(())
}

/// Verifies adaptive `integrate_gk15` over finite, semi-infinite, and doubly-infinite intervals.
#[test]
fn integrate_gk15_covers_all_branches() -> RookResult<()> {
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
            .is_err()
            && integrate_gk15(&mut |x| Ok(x), 2.0, 2.0, 10, 1e-8, 1e-8)?
                .value
                .abs()
                < 1e-16,
        "integrate domain, non-finite, and zero-width checks",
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
    Ok(())
}

/// Verifies `ApproxInterpolant` linear and constant interpolation across rules 1 and 2.
#[test]
fn approx_interpolant_linear_and_constant_cover_all_branches() -> RookResult<()> {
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
    Ok(())
}
