// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit tests for real pivoted `Cholesky`, `chol2inv`, `qr.*`, `MatrixNormKind`, `rcond`, `kappa`, and `real_expm`.

use core::ops::{Add, Mul, Sub};
use rook_error::{RookResult, ensure};
use rook_rt_linalg::linalg::{crossprod, matmul};
use rook_rt_linalg::{
    Complex64, ComplexCompactQr, ComplexMatrix, DenseMatrix, MatrixNormKind, RealCompactQr,
    chol_pivoted, chol2inv, complex_eigen, complex_matmul, complex_matrix_norm, complex_qr,
    complex_qr_apply_q, complex_qr_coef, complex_qr_q, complex_qr_r, complex_rcond, complex_schur,
    complex_schur_with_max_iters, is_numerically_hermitian, real_expm, real_kappa,
    real_matrix_norm, real_qr_apply_q, real_qr_coef, real_qr_fitted, real_qr_pivoted, real_qr_q,
    real_qr_r, real_qr_resid, real_qr_x, real_rcond, real_triangular_solve, slice_get_copy,
};

/// Verifies `NaN`/malformed input guards, `chol_pivoted` (`SPD` and `PSD` rank-deficient), and `chol2inv`.
///
/// # Returns
/// `Ok(())` when all guards and pivoted Cholesky reconstructions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn real_nan_guards_and_pivoted_cholesky_cover_all_branches() -> RookResult<()> {
    let nan_d = DenseMatrix::new(2, 2, vec![f64::NAN, 1.0, 2.0, 3.0])?;
    let fin_d = DenseMatrix::identity(2);
    let qrf_fin = real_qr_pivoted(&fin_d, 1e-7, true)?;
    let bogus_rqr = RealCompactQr {
        rows: 2,
        cols: 2,
        rank: 1,
        qr_packed: DenseMatrix::zeros(2, 2),
        qraux: vec![0.0; 2],
        pivot: vec![1, 2],
        use_lapack: true,
    };
    ensure(
        chol_pivoted(&nan_d, None).is_err()
            && chol2inv(&nan_d, 2).is_err()
            && chol2inv(&DenseMatrix::zeros(2, 2), 2).is_err()
            && real_triangular_solve(&nan_d, &fin_d, 2, true, false).is_err()
            && real_triangular_solve(&fin_d, &nan_d, 2, true, false).is_err()
            && real_qr_pivoted(&nan_d, 1e-7, false).is_err()
            && real_qr_apply_q(&qrf_fin, &nan_d, false).is_err()
            && real_qr_coef(&qrf_fin, &DenseMatrix::zeros(3, 1)).is_err()
            && real_qr_coef(&bogus_rqr, &fin_d).is_err()
            && real_qr_fitted(&qrf_fin, &DenseMatrix::zeros(3, 1), 1).is_err()
            && real_qr_resid(&qrf_fin, &DenseMatrix::zeros(3, 1)).is_err()
            && real_matrix_norm(&nan_d, MatrixNormKind::One).is_err()
            && real_rcond(&nan_d, MatrixNormKind::One, false).is_err()
            && real_kappa(&nan_d, false, MatrixNormKind::One).is_err()
            && real_expm(&nan_d).is_err()
            && chol_pivoted(&DenseMatrix::zeros(2, 3), None).is_err(),
        "non-finite and non-square error guards",
    )?;

    verify_pivoted_chol_and_chol2inv()
}

/// Verifies `chol_pivoted` column-swap cases and `chol2inv` symmetric inversion.
///
/// # Returns
/// `Ok(())` when `R^T R == P^T A P` and `A * chol2inv(R) == I` hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_pivoted_chol_and_chol2inv() -> RookResult<()> {
    let basis_first = [1.0_f64, 1.0, 3.0, 2.0];
    let basis_second = [0.0_f64, 1.0, 0.0, 0.0];
    let mut psd_data = Vec::with_capacity(16);
    for col in 0..4 {
        for row in 0..4 {
            let term2 =
                slice_get_copy(&basis_second, row, 0.0) * slice_get_copy(&basis_second, col, 0.0);
            psd_data.push(
                slice_get_copy(&basis_first, row, 0.0)
                    .mul_add(slice_get_copy(&basis_first, col, 0.0), term2),
            );
        }
    }
    let psd = DenseMatrix::new(4, 4, psd_data)?;
    let cp_auto = chol_pivoted(&psd, None)?;
    let cp_custom = chol_pivoted(&psd, Some(1e-10))?;
    let cp_neg = chol_pivoted(&psd, Some(-1.0))?;
    ensure(
        cp_auto.rank == 2 && cp_custom.rank == 2 && cp_neg.rank == 2,
        "PSD rank 2 across tolerance modes",
    )?;
    let swap_step1 = DenseMatrix::new(3, 3, vec![9.0, 1.0, 1.0, 1.0, 1.0, 0.5, 1.0, 0.5, 5.0])?;
    ensure(chol_pivoted(&swap_step1, None)?.rank == 3, "swap at k=1")?;
    let rt_r = crossprod(&cp_auto.r, &cp_auto.r)?;
    for col in 0..4 {
        let piv_c =
            usize::try_from(slice_get_copy(&cp_auto.pivot, col, 1).saturating_sub(1)).unwrap_or(0);
        for row in 0..4 {
            let piv_r = usize::try_from(slice_get_copy(&cp_auto.pivot, row, 1).saturating_sub(1))
                .unwrap_or(0);
            ensure(
                (rt_r.get(row, col) - psd.get(piv_r, piv_c)).abs() < 1e-10,
                "R^T R == P^T A P",
            )?;
        }
    }

    ensure(
        chol2inv(&psd, 0).is_err() && chol2inv(&psd, 5).is_err(),
        "chol2inv size bounds",
    )?;
    let spd = DenseMatrix::new(2, 2, vec![5.0, 2.0, 2.0, 4.0])?;
    let chol_spd = chol_pivoted(&spd, None)?;
    let spd_inv = chol2inv(&chol_spd.r, 2)?;
    let prod_id = matmul(&spd, &spd_inv)?;
    ensure(
        (prod_id.get(0, 0) - 1.0).abs() < 1e-12
            && (prod_id.get(1, 1) - 1.0).abs() < 1e-12
            && prod_id.get(0, 1).abs() < 1e-12,
        "chol2inv inverse",
    )
}

/// Verifies `real_triangular_solve` and `real_qr_*` (`LAPACK = false` & `true`, collinear, zero).
///
/// # Returns
/// `Ok(())` when all triangular solve and `qr.*` identities hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn real_triangular_solve_and_pivoted_qr_cover_all_branches() -> RookResult<()> {
    let tri = DenseMatrix::new(2, 2, vec![2.0, 1.0, 3.0, 4.0])?;
    let rhs = DenseMatrix::new(2, 1, vec![5.0, 6.0])?;
    ensure(
        real_triangular_solve(&tri, &rhs, 0, true, false).is_err()
            && real_triangular_solve(&tri, &rhs, 3, true, false).is_err()
            && real_triangular_solve(&tri, &DenseMatrix::zeros(1, 1), 2, true, false).is_err(),
        "real_triangular_solve dimension guards",
    )?;
    for (upper, trans) in [(true, false), (true, true), (false, false), (false, true)] {
        ensure(
            real_triangular_solve(&tri, &rhs, 2, upper, trans)?.rows == 2,
            "real tri solve",
        )?;
    }
    let ztri = DenseMatrix::zeros(2, 2);
    ensure(
        real_triangular_solve(&ztri, &rhs, 2, true, false).is_err()
            && real_triangular_solve(&ztri, &rhs, 2, false, false).is_err(),
        "backsolve and forwardsolve zero diag",
    )?;

    let x_mat = DenseMatrix::new(
        4,
        3,
        vec![
            1.0, 2.0, -1.0, 0.5, 2.0, 4.0, -2.0, 1.0, -1.0, 0.0, 3.0, 2.0,
        ],
    )?;
    for use_lapack in [false, true] {
        let qrf = real_qr_pivoted(&x_mat, 1e-7, use_lapack)?;
        ensure(qrf.rank == 2, "collinear rank 2")?;
        ensure(
            real_qr_apply_q(&qrf, &DenseMatrix::zeros(2, 1), false).is_err()
                && real_qr_q(&qrf, false, Some(&[f64::NAN])).is_err(),
            "real qy mismatch and Dvec NaN error",
        )?;
        let q_scaled = real_qr_q(&qrf, false, Some(&[2.0, 3.0, 4.0]))?;
        let q_full = real_qr_q(&qrf, true, None)?;
        let r_full = real_qr_r(&qrf, true);
        ensure(
            q_scaled.cols == 3 && q_full.cols == 4 && r_full.rows == 4,
            "Dvec scaled and complete real QR",
        )?;
        let x_rec = real_qr_x(&qrf, false, None)?;
        for idx in 0..x_mat.data.len() {
            ensure(
                (slice_get_copy(&x_rec.data, idx, 0.0) - slice_get_copy(&x_mat.data, idx, 0.0))
                    .abs()
                    < 1e-10,
                "qr.X reconstructs unpivoted X",
            )?;
        }
        ensure(
            real_qr_x(&qrf, true, Some(4))?.cols == 4,
            "qr.X complete ncol=4",
        )?;

        let y_vec = DenseMatrix::new(4, 1, vec![1.0, 3.0, 2.0, 4.0])?;
        let coef = real_qr_coef(&qrf, &y_vec)?;
        ensure(
            coef.data.iter().any(|val| val.is_nan()) && real_qr_fitted(&qrf, &y_vec, 99).is_err(),
            "rank-def NA coef and k too large",
        )?;
        let fit = real_qr_fitted(&qrf, &y_vec, qrf.rank)?;
        let res = real_qr_resid(&qrf, &y_vec)?;
        for row in 0..4 {
            ensure(
                (fit.get(row, 0) + res.get(row, 0) - y_vec.get(row, 0)).abs() < 1e-11,
                "fitted + resid == y",
            )?;
        }
    }

    let qrf_id = real_qr_pivoted(&DenseMatrix::identity(2), 1e-7, false)?;
    let _ = real_qr_q(&qrf_id, false, None)?;
    let _ = real_qr_x(&qrf_id, false, Some(5))?;
    let zero_col0 = DenseMatrix::new(2, 2, vec![0.0, 0.0, 3.0, 4.0])?;
    let qrf_z = real_qr_pivoted(&DenseMatrix::zeros(2, 2), 1e-7, true)?;
    let coef_z = real_qr_coef(&qrf_z, &DenseMatrix::identity(2))?;
    ensure(
        real_qr_pivoted(&zero_col0, 1e-7, false)?.rank == 1
            && coef_z.data.iter().all(|val| val.is_nan()),
        "zero col0 rotated and zero QR coef NaN",
    )
}

/// Verifies [`MatrixNormKind`], `real_matrix_norm`, `complex_matrix_norm`, `rcond`, `kappa`, and `real_expm`.
///
/// # Returns
/// `Ok(())` when all norms, condition numbers, and matrix exponentials match reference values.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn real_and_complex_norms_rcond_kappa_and_expm_cover_all_branches() -> RookResult<()> {
    for (spec, expected) in [
        ("O", MatrixNormKind::One),
        ("1", MatrixNormKind::One),
        ("", MatrixNormKind::One),
        ("I", MatrixNormKind::Infinity),
        ("F", MatrixNormKind::Frobenius),
        ("E", MatrixNormKind::Frobenius),
        ("M", MatrixNormKind::MaxModulus),
        ("2", MatrixNormKind::Spectral2),
    ] {
        ensure(MatrixNormKind::from_r_str(spec)? == expected, "norm parse")?;
    }
    ensure(
        MatrixNormKind::from_r_str("Z").is_err(),
        "invalid norm spec",
    )?;

    let nm_real = DenseMatrix::new(2, 2, vec![1.0, -2.0, 3.0, 4.0])?;
    let nm_cplx = ComplexMatrix::from_real(&nm_real);
    ensure(
        real_matrix_norm(&DenseMatrix::zeros(0, 2), MatrixNormKind::One)?.abs() <= 1e-15
            && real_matrix_norm(&DenseMatrix::zeros(2, 0), MatrixNormKind::One)?.abs() <= 1e-15
            && complex_matrix_norm(&ComplexMatrix::zeros(0, 2), MatrixNormKind::One)?.abs()
                <= 1e-15
            && complex_matrix_norm(&ComplexMatrix::zeros(2, 0), MatrixNormKind::One)?.abs()
                <= 1e-15,
        "empty matrix norms",
    )?;
    for kind in [
        MatrixNormKind::One,
        MatrixNormKind::Infinity,
        MatrixNormKind::Frobenius,
        MatrixNormKind::MaxModulus,
        MatrixNormKind::Spectral2,
    ] {
        let r_norm = real_matrix_norm(&nm_real, kind)?;
        let c_norm = complex_matrix_norm(&nm_cplx, kind)?;
        ensure(
            (r_norm - c_norm).abs() < 1e-10,
            "real vs complex norm parity",
        )?;
    }

    verify_real_and_complex_rcond()?;
    verify_real_kappa_and_expm()
}

/// Verifies `real_rcond` and `complex_rcond` across rectangular, zero, singular, and overflow cases.
///
/// # Returns
/// `Ok(())` when all reciprocal condition number checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_real_and_complex_rcond() -> RookResult<()> {
    ensure(
        real_rcond(&DenseMatrix::zeros(0, 0), MatrixNormKind::One, false).is_err()
            && real_rcond(&DenseMatrix::zeros(2, 0), MatrixNormKind::One, false).is_err()
            && complex_rcond(&ComplexMatrix::zeros(0, 0), MatrixNormKind::One, false).is_err()
            && complex_rcond(&ComplexMatrix::zeros(2, 0), MatrixNormKind::One, false).is_err(),
        "empty rcond errors",
    )?;
    let tall32 = DenseMatrix::new(3, 2, vec![1.0, 0.0, 0.0, 0.0, 2.0, 0.0])?;
    let wide23 = DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 0.0, 0.0])?;
    let sing22 = DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?;
    let tri_ovf = DenseMatrix::new(3, 3, vec![1.0, 0.0, 0.0, 1e200, 1.0, 0.0, 0.0, 1e200, 1.0])?;
    ensure(
        real_rcond(&tall32, MatrixNormKind::One, false)? > 0.4
            && real_rcond(&wide23, MatrixNormKind::Infinity, false)? > 0.4
            && real_rcond(&DenseMatrix::zeros(2, 2), MatrixNormKind::One, false)?.abs() <= 1e-15
            && real_rcond(&sing22, MatrixNormKind::One, false)?.abs() <= 1e-15
            && real_rcond(
                &DenseMatrix::new(1, 1, vec![1e-310])?,
                MatrixNormKind::One,
                false,
            )?
            .abs()
                <= 1e-15
            && real_rcond(&tri_ovf, MatrixNormKind::One, false)?.abs() <= 1e-15,
        "real_rcond rectangular, zero, singular, and overflow cases",
    )?;
    let sub_cplx = ComplexMatrix::new(1, 1, vec![Complex64::new(1e-310, 0.0)])?;
    ensure(
        complex_rcond(
            &ComplexMatrix::from_real(&tall32),
            MatrixNormKind::One,
            false,
        )? > 0.4
            && complex_rcond(
                &ComplexMatrix::from_real(&wide23),
                MatrixNormKind::One,
                false,
            )? > 0.4
            && complex_rcond(&ComplexMatrix::zeros(2, 2), MatrixNormKind::One, false)?.abs()
                <= 1e-15
            && complex_rcond(
                &ComplexMatrix::from_real(&sing22),
                MatrixNormKind::One,
                false,
            )?
            .abs()
                <= 1e-15
            && complex_rcond(&sub_cplx, MatrixNormKind::One, false)?.abs() <= 1e-15,
        "complex_rcond rectangular, zero, singular, and overflow cases",
    )
}

/// Verifies `real_kappa` and Pade `[6/6]` `real_expm`.
///
/// # Returns
/// `Ok(())` when all condition number and matrix exponential checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_real_kappa_and_expm() -> RookResult<()> {
    let sing22 = DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?;
    ensure(
        real_kappa(&DenseMatrix::zeros(0, 0), true, MatrixNormKind::Spectral2).is_err()
            && real_kappa(&DenseMatrix::zeros(2, 0), true, MatrixNormKind::Spectral2).is_err(),
        "empty kappa errors",
    )?;
    let _ = real_kappa(&DenseMatrix::identity(2), true, MatrixNormKind::One)?;
    let kap_exact = real_kappa(
        &DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, 1.0])?,
        true,
        MatrixNormKind::Spectral2,
    )?;
    ensure(
        (kap_exact - 2.0).abs() < 1e-11
            && real_kappa(&sing22, true, MatrixNormKind::Spectral2)?.is_infinite()
            && real_kappa(&sing22, false, MatrixNormKind::One)?.is_infinite()
            && (real_kappa(&DenseMatrix::identity(2), false, MatrixNormKind::One)? - 1.0).abs()
                < 1e-12,
        "kappa exact and approximate",
    )?;

    ensure(
        real_expm(&DenseMatrix::zeros(2, 3)).is_err()
            && real_expm(&DenseMatrix::zeros(0, 0))?.rows == 0,
        "non-square and 0x0 expm",
    )?;
    let small_a = DenseMatrix::new(2, 2, vec![0.1, 0.0, 0.0, -0.2])?;
    let exp_small = real_expm(&small_a)?;
    ensure(
        (exp_small.get(0, 0) - 0.1_f64.exp()).abs() < 1e-13
            && (exp_small.get(1, 1) - (-0.2_f64).exp()).abs() < 1e-13,
        "small diag expm",
    )?;
    let theta = 3.5_f64;
    let rot_gen = DenseMatrix::new(2, 2, vec![0.0, theta, -theta, 0.0])?;
    let rot = real_expm(&rot_gen)?;
    ensure(
        (rot.get(0, 0) - theta.cos()).abs() < 1e-12
            && (rot.get(1, 0) - theta.sin()).abs() < 1e-12
            && (rot.get(0, 1) + theta.sin()).abs() < 1e-12,
        "skew-symmetric expm == rotation matrix",
    )
}

/// Computes `max |A - B|` between two [`ComplexMatrix`] values.
///
/// # Arguments
/// * `lhs`, `rhs` - Complex matrices to compare.
///
/// # Returns
/// Maximum elementwise modulus difference.
fn cplx_diff(lhs: &ComplexMatrix, rhs: &ComplexMatrix) -> f64 {
    lhs.data
        .iter()
        .zip(&rhs.data)
        .fold(0.0_f64, |acc, (left, right)| {
            acc.max(left.sub(*right).abs())
        })
}

/// Verifies `complex_schur*`, `is_numerically_hermitian`, and Hermitian/general `complex_eigen`.
///
/// # Returns
/// `Ok(())` when all Schur and eigendecomposition identities hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn complex_schur_and_eigen_cover_all_branches() -> RookResult<()> {
    ensure(
        complex_schur(&ComplexMatrix::zeros(0, 0))?
            .values
            .is_empty()
            && complex_eigen(&ComplexMatrix::zeros(0, 0), None)?
                .values
                .is_empty()
            && !is_numerically_hermitian(&ComplexMatrix::zeros(2, 3)),
        "0x0 schur/eigen and non-square hermitian",
    )?;
    let mut bad_diag_herm = ComplexMatrix::identity(2);
    bad_diag_herm.set(0, 0, Complex64::new(1.0, 0.5));
    let mut bad_off_herm = ComplexMatrix::identity(2);
    bad_off_herm.set(1, 0, Complex64::new(2.0, 1.0));
    ensure(
        !is_numerically_hermitian(&bad_diag_herm) && !is_numerically_hermitian(&bad_off_herm),
        "imag diag and off-diag not hermitian",
    )?;

    let herm_desc = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(7.0, 0.0),
            Complex64::new(1.0, -1.0),
            Complex64::new(1.0, 1.0),
            Complex64::new(3.0, 0.0),
        ],
    )?;
    ensure(
        complex_eigen(&herm_desc, Some(true))?.is_hermitian,
        "herm zeta<0",
    )?;

    let herm = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::new(4.0, 0.0),
            Complex64::new(1.0, -2.0),
            Complex64::new(0.0, 1.0),
            Complex64::new(1.0, 2.0),
            Complex64::new(5.0, 0.0),
            Complex64::new(2.0, -1.0),
            Complex64::new(0.0, -1.0),
            Complex64::new(2.0, 1.0),
            Complex64::new(6.0, 0.0),
        ],
    )?;
    ensure(is_numerically_hermitian(&herm), "hermitian detected")?;
    let eig_herm = complex_eigen(&herm, None)?;
    ensure(eig_herm.is_hermitian, "hermitian path used")?;
    for (col, &lam) in eig_herm.values.iter().enumerate() {
        ensure(lam.im.abs() < 1e-12, "real eigenvalue")?;
        for row in 0..3 {
            let mut prod_av = Complex64::ZERO;
            for step_p in 0..3 {
                prod_av = prod_av.add(herm.get(row, step_p).mul(eig_herm.vectors.get(step_p, col)));
            }
            let lam_v = eig_herm.vectors.get(row, col).mul(lam);
            ensure(prod_av.sub(lam_v).abs() < 1e-9, "H * v == lambda * v")?;
        }
    }

    verify_non_hermitian_schur_and_eigen()
}

/// Verifies non-Hermitian `complex_schur` and `complex_eigen` including exceptional shifts and Jordan blocks.
///
/// # Returns
/// `Ok(())` when all non-Hermitian Schur and eigen reconstructions hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_non_hermitian_schur_and_eigen() -> RookResult<()> {
    let non_herm = ComplexMatrix::new(
        4,
        4,
        vec![
            Complex64::new(2.0, 1.0),
            Complex64::ZERO,
            Complex64::new(1.0, -1.0),
            Complex64::new(0.5, 0.25),
            Complex64::new(1.0, 0.0),
            Complex64::new(3.0, -0.5),
            Complex64::ZERO,
            Complex64::new(-1.0, 1.0),
            Complex64::new(0.0, 2.0),
            Complex64::new(1.0, 1.0),
            Complex64::new(-1.0, 2.0),
            Complex64::new(0.5, 0.0),
            Complex64::new(0.25, -0.5),
            Complex64::new(0.0, 1.0),
            Complex64::new(2.0, 0.0),
            Complex64::new(4.0, -1.0),
        ],
    )?;
    let sch = complex_schur(&non_herm)?;
    let _ = complex_schur_with_max_iters(&non_herm, 1)?;
    let hess_second = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::new(8.0, 0.0),
            Complex64::I,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(5.0, 0.0),
            Complex64::new(0.1, 0.0),
            Complex64::ZERO,
            Complex64::new(0.1, 0.0),
            Complex64::new(1.0, 0.0),
        ],
    )?;
    let _ = complex_schur(&hess_second)?;
    let mut big_cycle = ComplexMatrix::zeros(14, 14);
    for idx in 0..14_usize {
        big_cycle.set(
            idx.saturating_add(1).checked_rem(14).unwrap_or(0),
            idx,
            Complex64::ONE,
        );
    }
    let _ = complex_schur(&big_cycle)?;
    let qtq = complex_matmul(&complex_matmul(&sch.q, &sch.t)?, &sch.q.adjoint())?;
    ensure(cplx_diff(&qtq, &non_herm) < 1e-9, "Q * T * Q^H == A")?;
    let eig_general = complex_eigen(&non_herm, Some(false))?;
    ensure(
        !eig_general.is_hermitian && eig_general.values.len() == 4,
        "non-herm eigen",
    )?;
    verify_jordan_and_cycle_schur()
}

/// Verifies repeated-root Jordan `complex_eigen` and cyclic permutation `complex_schur`.
///
/// # Returns
/// `Ok(())` when Jordan eigen and cycle Schur reconstructions hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_jordan_and_cycle_schur() -> RookResult<()> {
    let jordan = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::new(2.0, 0.0),
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(2.0, 0.0),
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(-2.0, 0.0),
        ],
    )?;
    ensure(
        complex_eigen(&jordan, Some(false))?.values.len() == 3,
        "jordan eigen",
    )?;

    let mut perm_cycle = ComplexMatrix::zeros(4, 4);
    perm_cycle.set(1, 0, Complex64::ONE);
    perm_cycle.set(2, 1, Complex64::ONE);
    perm_cycle.set(3, 2, Complex64::ONE);
    perm_cycle.set(0, 3, Complex64::ONE);
    let sch_cycle = complex_schur(&perm_cycle)?;
    let qtq_cycle = complex_matmul(
        &complex_matmul(&sch_cycle.q, &sch_cycle.t)?,
        &sch_cycle.q.adjoint(),
    )?;
    ensure(
        cplx_diff(&qtq_cycle, &perm_cycle) < 1e-8,
        "cycle Schur reconstruction",
    )
}

/// Verifies full-rank `complex_qr*` (`LAPACK = false` & `true`), `Q`/`R` reconstruction, and `qr.coef`.
///
/// # Returns
/// `Ok(())` when all full-rank complex `QR` reconstructions hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn complex_qr_full_rank_reconstructions_cover_all_branches() -> RookResult<()> {
    let mat_a = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(1.0, 2.0),
            Complex64::new(3.0, -1.0),
            Complex64::new(2.0, 0.5),
            Complex64::new(4.0, 1.0),
        ],
    )?;
    let mut nan_mat = mat_a.clone();
    nan_mat.set(0, 0, Complex64::new(f64::NAN, 0.0));
    let qrf_a = complex_qr(&mat_a, 1e-7, true)?;
    let bogus_cqr = ComplexCompactQr {
        rows: 2,
        cols: 2,
        rank: 1,
        qr_packed: ComplexMatrix::zeros(2, 2),
        qraux: vec![Complex64::ZERO; 2],
        tau: vec![Complex64::ZERO; 2],
        pivot: vec![1, 2],
        use_lapack: true,
    };
    ensure(
        complex_qr_apply_q(&qrf_a, &nan_mat, false).is_err()
            && complex_qr_coef(&qrf_a, &ComplexMatrix::zeros(3, 1)).is_err()
            && complex_qr_coef(&bogus_cqr, &mat_a).is_err(),
        "qr_apply_q and qr_coef error guards",
    )?;

    let tall = ComplexMatrix::new(
        3,
        2,
        vec![
            Complex64::ZERO,
            Complex64::new(0.0, 3.0),
            Complex64::new(4.0, 0.0),
            Complex64::new(1.0, 1.0),
            Complex64::new(2.0, -1.0),
            Complex64::new(0.5, 0.5),
        ],
    )?;
    for use_lapack in [false, true] {
        let qrf = complex_qr(&tall, 1e-7, use_lapack)?;
        let q_compact = complex_qr_q(&qrf, false)?;
        let q_complete = complex_qr_q(&qrf, true)?;
        let r_compact = complex_qr_r(&qrf, false);
        let r_complete = complex_qr_r(&qrf, true);
        ensure(
            q_complete.cols == 3 && r_complete.rows == 3,
            "complete QR shapes",
        )?;
        let qr_rec = complex_matmul(&q_compact, &r_compact)?;
        for (piv_col, &piv_one) in qrf.pivot.iter().enumerate() {
            let orig_col = usize::try_from(piv_one.saturating_sub(1)).unwrap_or(0);
            for row in 0..3 {
                ensure(
                    qr_rec.get(row, piv_col).sub(tall.get(row, orig_col)).abs() < 1e-11,
                    "Q * R == A[, pivot]",
                )?;
            }
        }
        let y_rhs = ComplexMatrix::new(
            3,
            1,
            vec![
                Complex64::new(1.0, 0.0),
                Complex64::new(0.0, 2.0),
                Complex64::new(-1.0, 1.0),
            ],
        )?;
        ensure(
            complex_qr_apply_q(&qrf, &ComplexMatrix::zeros(2, 1), false).is_err(),
            "qy mismatch",
        )?;
        let forward_q_y = complex_qr_apply_q(&qrf, &y_rhs, false)?;
        let adjoint_q_y = complex_qr_apply_q(&qrf, &forward_q_y, true)?;
        ensure(cplx_diff(&adjoint_q_y, &y_rhs) < 1e-11, "Q^H (Q y) == y")?;
        let coef = complex_qr_coef(&qrf, &y_rhs)?;
        ensure(
            coef.rows == 2 && coef.data.iter().all(|z| z.is_finite()),
            "qr.coef",
        )?;
    }
    Ok(())
}
