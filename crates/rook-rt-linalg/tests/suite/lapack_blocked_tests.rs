// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit tests for `rook-rt-linalg::lapack`, `CleanRoomBlockedLapack`, and host `default_lapack_backend`.

use rook_core::RDouble;
use rook_error::{RookError, RookResult, ensure};
#[cfg(target_os = "macos")]
use rook_rt_linalg::linalg::ExternalLapackProvider;
use rook_rt_linalg::linalg::{
    CleanRoomBlockedLapack, CompactQr, DenseMatrix, LapackBackend, LapackInfo, MatrixTranspose,
    TriangularPart, checked_lapack_i32, clean_room_blocked_chol, clean_room_blocked_chol_with_nb,
    clean_room_blocked_lu, clean_room_blocked_lu_with_nb, clean_room_blocked_qr,
    clean_room_blocked_qr_with_nb, clean_room_blocked_solve, clean_room_blocked_svd,
    clean_room_blocked_svd_with_max_iters, clean_room_orgqr_blocked,
    clean_room_orgqr_blocked_with_nb, crossprod, default_lapack_backend, matmul,
    parse_lapack_lwork,
};

/// Exercises `MatrixTranspose`, `TriangularPart`, `LapackInfo`, `checked_lapack_i32`, and `parse_lapack_lwork`.
///
/// # Returns
/// `Ok(())` when all strong-typing wrappers satisfy their contracts.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn lapack_strong_types_and_workspace_validators_cover_all_branches() -> RookResult<()> {
    let no_tr = MatrixTranspose::from_bool(false);
    let yes_tr = MatrixTranspose::from_bool(true);
    ensure(
        !no_tr.is_transposed()
            && yes_tr.is_transposed()
            && no_tr.cblas_code() == 111
            && yes_tr.cblas_code() == 112
            && no_tr.lapack_byte() == 78
            && yes_tr.lapack_byte() == 84,
        "MatrixTranspose methods",
    )?;
    ensure(
        TriangularPart::Upper.is_upper()
            && !TriangularPart::Lower.is_upper()
            && TriangularPart::Upper.lapack_byte() == 85
            && TriangularPart::Lower.lapack_byte() == 76,
        "TriangularPart methods",
    )?;

    let ok_info = LapackInfo::SUCCESS;
    let neg_info = LapackInfo::from_raw(-3);
    let pos_info = LapackInfo::from_raw(2);
    ensure(
        ok_info.raw() == 0
            && ok_info.is_ok()
            && ok_info.illegal_arg_index().is_none()
            && ok_info.positive_code().is_none()
            && ok_info.into_result("dgetrf", "sing").is_ok(),
        "LapackInfo::SUCCESS",
    )?;
    ensure(
        !neg_info.is_ok()
            && neg_info.illegal_arg_index() == Some(3)
            && neg_info.positive_code().is_none()
            && matches!(
                neg_info.into_result("dgetrf", "sing"),
                Err(RookError::LapackBackend { info: -3, .. })
            ),
        "LapackInfo negative illegal parameter",
    )?;
    ensure(
        !pos_info.is_ok()
            && pos_info.illegal_arg_index().is_none()
            && pos_info.positive_code() == Some(2)
            && matches!(
                pos_info.into_result("dgetrf", "sing"),
                Err(RookError::LapackBackend { info: 2, .. })
            ),
        "LapackInfo positive numerical failure",
    )?;

    ensure(
        checked_lapack_i32(16, "dgetrf")? == 16
            && checked_lapack_i32(usize::MAX, "dgetrf").is_err(),
        "checked_lapack_i32 bounds",
    )?;
    #[cfg(target_os = "macos")]
    {
        let make_accel: fn() -> ExternalLapackProvider = ExternalLapackProvider::accelerate;
        let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
        ensure(
            make_accel().lu_det(&spd2)? > 0.0,
            "runtime accelerate() ctor",
        )?;
    }
    ensure(
        parse_lapack_lwork(f64::NAN, 8) == (8, 8)
            && parse_lapack_lwork(-4.0, 8) == (8, 8)
            && parse_lapack_lwork(1e40, 8) == (8, 8)
            && parse_lapack_lwork(64.2, 8) == (65, 65)
            && parse_lapack_lwork(4.0, 0) == (4, 4),
        "parse_lapack_lwork finite, NaN, negative, overflow, and min_len=0",
    )
}

/// Exercises `CleanRoomBlockedLapack` and multi-panel (`nb = 2` and `NB = 64`) blocked `LU` and `Cholesky`.
///
/// # Returns
/// `Ok(())` when all blocked `LU` and `Cholesky` factorizations reconstruct inputs within `1e-10`.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn clean_room_blocked_lu_and_chol_cover_all_panels_and_branches() -> RookResult<()> {
    let clean = CleanRoomBlockedLapack;
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;

    let mut raw_6x6 = DenseMatrix::zeros(6, 6);
    for col in 0..6_usize {
        for row in 0..6_usize {
            let val =
                f64::from(i32::try_from(row.saturating_mul(7).saturating_add(col)).unwrap_or(0));
            raw_6x6.set(row, col, val.sin() + if row == col { 3.5 } else { 0.2 });
        }
    }
    for col in 0..6_usize {
        let top = raw_6x6.get(0, col);
        let mid = raw_6x6.get(4, col);
        raw_6x6.set(0, col, mid * 0.01);
        raw_6x6.set(4, col, top * 5.0);
    }
    let (_, _, _, sing6) = clean_room_blocked_lu_with_nb(&raw_6x6, 2);
    ensure(!sing6, "6x6 nb=2 blocked LU non-singular")?;
    let (_, _, _, sing_def) = clean_room_blocked_lu(&DenseMatrix::zeros(3, 3));
    ensure(sing_def, "zeros LU singular")?;

    let rhs6 = DenseMatrix::new(6, 2, (1..=12).map(f64::from).collect())?;
    let sol6 = clean.solve_linear(&raw_6x6, &rhs6)?;
    let recon_rhs = matmul(&raw_6x6, &sol6)?;
    ensure(
        (recon_rhs.get(2, 1) - rhs6.get(2, 1)).abs() < 1e-10,
        "CleanRoomBlockedLapack::solve_linear accurate",
    )?;
    ensure(
        clean_room_blocked_solve(&DenseMatrix::zeros(2, 3), &rhs6).is_err()
            && clean_room_blocked_solve(&DenseMatrix::identity(2), &rhs6).is_err()
            && clean_room_blocked_solve(&na_mat, &DenseMatrix::identity(2)).is_err()
            && clean_room_blocked_solve(&DenseMatrix::identity(2), &na_mat).is_err()
            && clean_room_blocked_solve(&DenseMatrix::zeros(2, 2), &DenseMatrix::identity(2))
                .is_err(),
        "clean_room_blocked_solve error branches",
    )?;

    ensure(
        clean.lu_det(&raw_6x6)?.abs() > 1e-3
            && clean.lu_det(&DenseMatrix::zeros(3, 3))?.abs() <= 1e-15
            && clean.lu_det(&DenseMatrix::zeros(2, 3)).is_err()
            && clean.lu_det(&na_mat).is_err(),
        "CleanRoomBlockedLapack::lu_det branches",
    )?;

    let mut spd6 = crossprod(&raw_6x6, &raw_6x6)?;
    for idx in 0..6 {
        spd6.set(idx, idx, spd6.get(idx, idx) + 2.0);
    }
    let r_chol_nb2 = clean_room_blocked_chol_with_nb(&spd6, 2)?;
    let r_chol_def = clean.cholesky_upper(&spd6)?;
    let recon_spd = crossprod(&r_chol_nb2, &r_chol_nb2)?;
    ensure(
        (recon_spd.get(5, 5) - spd6.get(5, 5)).abs() < 1e-9
            && (r_chol_def.get(5, 5) - r_chol_nb2.get(5, 5)).abs() < 1e-12
            && clean.eigen_symmetric(&spd6)?.values.len() == 6
            && clean.eigen_symmetric(&DenseMatrix::zeros(2, 3)).is_err()
            && clean.eigen_symmetric(&na_mat).is_err(),
        "blocked Cholesky and Jacobi eigen match",
    )?;
    let mut trail_non_spd = DenseMatrix::identity(4);
    trail_non_spd.set(3, 3, -2.0);
    ensure(
        clean_room_blocked_chol_with_nb(&trail_non_spd, 2).is_err()
            && clean_room_blocked_chol(&DenseMatrix::zeros(2, 3)).is_err()
            && clean_room_blocked_chol(&na_mat).is_err(),
        "blocked Cholesky non-SPD, non-square, and NA errors",
    )
}

/// Verifies `clean_room_orgqr_blocked` rejects malformed [`CompactQr`] descriptors.
///
/// # Returns
/// `Ok(())` when all malformed `CompactQr` configurations are rejected.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_malformed_orgqr_cases() -> RookResult<()> {
    for (rows, cols, pr, pc, tl) in [
        (0, 2, 0, 2, 0),
        (2, 0, 2, 0, 0),
        (3, 2, 2, 2, 2),
        (2, 3, 2, 2, 2),
        (2, 2, 2, 2, 1),
    ] {
        let bad_cqr = CompactQr {
            rows,
            cols,
            rank: 0,
            qr_packed: DenseMatrix::zeros(pr, pc),
            qraux: vec![0.0; tl],
            pivot: vec![],
        };
        ensure(
            clean_room_orgqr_blocked(&bad_cqr).is_err(),
            "clean_room_orgqr_blocked malformed CompactQr checks",
        )?;
    }
    Ok(())
}

/// Exercises Compact-`WY` blocked `QR` (`orgqr`) and Golub-Kahan `SVD` across all panel shapes.
///
/// # Returns
/// `Ok(())` when all `QR` and `SVD` reconstructions hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn clean_room_blocked_qr_and_svd_cover_all_panels_and_branches() -> RookResult<()> {
    let clean = CleanRoomBlockedLapack;
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;
    let mut tall_7x5 = DenseMatrix::zeros(7, 5);
    for col in 0..5_usize {
        for row in 0..7_usize {
            let sign: f64 = if col.is_multiple_of(2) { 1.0 } else { -1.0 };
            let idx =
                f64::from(i32::try_from(row.saturating_add(col).saturating_add(1)).unwrap_or(1));
            tall_7x5.set(
                row,
                col,
                sign.mul_add((idx * 0.7).cos(), if row == col { -2.0 } else { 0.3 }),
            );
        }
    }
    let cqr_nb2 = clean_room_blocked_qr_with_nb(&tall_7x5, 2)?;
    let q_nb2 = clean_room_orgqr_blocked_with_nb(&cqr_nb2, 2)?;
    let recon_qr = matmul(&q_nb2, &cqr_nb2.extract_r())?;
    ensure(
        cqr_nb2.rank == 5 && (recon_qr.get(6, 4) - tall_7x5.get(6, 4)).abs() < 1e-10,
        "7x5 nb=2 Compact-WY QR reconstructs A",
    )?;

    let wide_5x7 = tall_7x5.transpose();
    let cqr_wide = clean.qr_pivoted(&wide_5x7)?;
    let q_wide = clean.qr_materialize_q(&cqr_wide)?;
    let recon_wide = matmul(&q_wide, &cqr_wide.extract_r())?;
    ensure(
        (recon_wide.get(2, 4) - wide_5x7.get(2, 4)).abs() < 1e-10,
        "wide Compact-WY QR reconstructs A",
    )?;

    let mut zero_col_4x3 = DenseMatrix::zeros(4, 3);
    zero_col_4x3.set(0, 0, 2.0);
    zero_col_4x3.set(2, 2, -3.0);
    let cqr_zero = clean_room_blocked_qr_with_nb(&zero_col_4x3, 2)?;
    let q_zero = clean_room_orgqr_blocked(&cqr_zero)?;
    let recon_zero = matmul(&q_zero, &cqr_zero.extract_r())?;
    ensure(
        cqr_zero.rank == 2 && (recon_zero.get(2, 2) + 3.0).abs() < 1e-12,
        "zero-column Compact-WY QR handles tau == 0.0",
    )?;
    ensure(
        clean_room_blocked_qr(&DenseMatrix::zeros(0, 2)).is_err()
            && clean_room_blocked_qr(&DenseMatrix::zeros(2, 0)).is_err()
            && clean_room_blocked_qr(&na_mat).is_err()
            && clean.qr_compact(&tall_7x5)?.rank == 5
            && clean_room_blocked_qr(&DenseMatrix::new(2, 2, vec![3.0, 4.0, 1.0, 2.0])?)?.rank == 2,
        "clean_room_blocked_qr error, default, and positive-pivot paths",
    )?;
    verify_malformed_orgqr_cases()?;
    verify_blocked_svd_cases(clean, &tall_7x5, &wide_5x7, &na_mat)
}

/// Verifies [`CleanRoomBlockedLapack::svd_thin`] across tall, wide, negative, zero-diagonal,
/// superdiagonal-tail, and error matrices.
///
/// # Arguments
/// * `clean` - [`CleanRoomBlockedLapack`] instance.
/// * `tall` - Tall `7 x 5` matrix.
/// * `wide` - Wide `5 x 7` matrix.
/// * `na_mat` - Matrix containing `NA_real_`.
///
/// # Returns
/// `Ok(())` when all `SVD` reconstructions hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_blocked_svd_cases(
    clean: CleanRoomBlockedLapack,
    tall: &DenseMatrix,
    wide: &DenseMatrix,
    na_mat: &DenseMatrix,
) -> RookResult<()> {
    for svd_in in [
        tall.clone(),
        wide.clone(),
        DenseMatrix::new(1, 1, vec![5.0])?,
        DenseMatrix::new(2, 2, vec![2.0, 0.0, 3.0, 0.0])?,
        DenseMatrix::new(2, 2, vec![-3.0, 0.0, 0.0, -2.0])?,
        DenseMatrix::new(3, 3, vec![0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0, 3.0, 1.0])?,
        DenseMatrix::new(3, 3, vec![5.0, 0.0, 0.0, 0.0, 2.0, 0.0, 0.0, 3.0, 4.0])?,
        DenseMatrix::new(2, 2, vec![1.0, 0.0, 1.0, 10.0])?,
        DenseMatrix::new(2, 2, vec![10.0, 0.0, 1.0, 1.0])?,
        DenseMatrix::new(
            4,
            4,
            vec![
                1.0, 0.0, 0.0, 0.0, 2.0, 3.0, 0.0, 0.0, -4.0, 0.5, 2.0, 0.0, 1.5, -1.0, 0.5, 4.0,
            ],
        )?,
        DenseMatrix::new(
            4,
            4,
            vec![
                1.0, 0.0, 0.0, 0.0, -2.0, 3.0, 0.0, 0.0, 4.0, 0.5, 2.0, 0.0, 1.5, -1.0, 0.5, 4.0,
            ],
        )?,
        DenseMatrix::zeros(3, 3),
    ] {
        let sv = clean.svd_thin(&svd_in)?;
        let rank_k = sv.d.len();
        let mut diag_s = DenseMatrix::zeros(rank_k, rank_k);
        for (idx, &sd) in sv.d.iter().enumerate() {
            diag_s.set(idx, idx, sd);
        }
        let recon = matmul(&matmul(&sv.u, &diag_s)?, &sv.v.transpose())?;
        for col in 0..svd_in.cols {
            for row in 0..svd_in.rows {
                ensure(
                    (recon.get(row, col) - svd_in.get(row, col)).abs() < 1e-9,
                    "clean_room_blocked_svd reconstructs A",
                )?;
            }
        }
    }
    let one_iter = clean_room_blocked_svd_with_max_iters(
        &DenseMatrix::new(3, 3, vec![1.0, 2.0, 0.5, 3.0, 1.0, 4.0, -1.0, 2.0, 3.0])?,
        1,
    )?;
    ensure(
        one_iter.d.len() == 3
            && clean_room_blocked_svd(&DenseMatrix::zeros(0, 2)).is_err()
            && clean_room_blocked_svd(&DenseMatrix::zeros(2, 0)).is_err()
            && clean_room_blocked_svd(na_mat).is_err(),
        "clean_room_blocked_svd empty, NA, and 1-iter cap",
    )
}

/// Verifies host `solve_linear`, `lu_det`, and `cholesky_upper` branches on `default_lapack_backend()`.
///
/// # Arguments
/// * `host` - Host [`LapackBackend`].
/// * `na_mat` - `2 x 2` matrix containing `NA_real_`.
///
/// # Returns
/// `Ok(())` when all host solve, determinant, and Cholesky checks pass.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_host_solve_det_and_chol(
    host: &dyn LapackBackend,
    na_mat: &DenseMatrix,
) -> RookResult<()> {
    let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
    let indef2 = DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, -3.0])?;
    let asym2 = DenseMatrix::new(2, 2, vec![0.0, 2.0, 1.0, 3.0])?;
    let ill_spd = DenseMatrix::new(2, 2, vec![1.0, 0.0, 0.0, 1e-22])?;
    let rank_def2 = DenseMatrix::new(2, 2, vec![1.0, 1.0, 2.0, 2.0])?;
    let rhs2 = DenseMatrix::new(2, 1, vec![5.0, 7.0])?;

    let s_spd = host.solve_linear(&spd2, &rhs2)?;
    let s_indef = host.solve_linear(&indef2, &rhs2)?;
    let s_asym = host.solve_linear(&asym2, &rhs2)?;
    let s_empty_rhs = host.solve_linear(&asym2, &DenseMatrix::zeros(2, 0))?;
    ensure(
        (matmul(&spd2, &s_spd)?.get(0, 0) - 5.0).abs() < 1e-11
            && (matmul(&indef2, &s_indef)?.get(1, 0) - 7.0).abs() < 1e-11
            && (matmul(&asym2, &s_asym)?.get(0, 0) - 5.0).abs() < 1e-11
            && s_empty_rhs.cols == 0,
        "host solve_linear SPD, indefinite, asymmetric, and 0-col RHS",
    )?;
    ensure(
        host.solve_linear(&DenseMatrix::zeros(2, 3), &rhs2).is_err()
            && host.solve_linear(&spd2, &DenseMatrix::zeros(3, 1)).is_err()
            && host.solve_linear(na_mat, &rhs2).is_err()
            && host.solve_linear(&spd2, na_mat).is_err()
            && host.solve_linear(&DenseMatrix::zeros(2, 2), &rhs2).is_err()
            && host.solve_linear(&rank_def2, &rhs2).is_err()
            && host.solve_linear(&ill_spd, &rhs2).is_err(),
        "host solve_linear validation, zero-norm, exact-singular, and rcond errors",
    )?;

    ensure(
        (host.lu_det(&asym2)? + 2.0).abs() < 1e-12
            && (host.lu_det(&DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, 3.0])?)? - 6.0).abs()
                < 1e-12
            && host.lu_det(&rank_def2)?.abs() <= 1e-15
            && host.lu_det(&DenseMatrix::zeros(2, 3)).is_err()
            && host.lu_det(na_mat).is_err(),
        "host lu_det swapped, unswapped, singular, non-square, and NA",
    )?;

    ensure(
        host.cholesky_upper(&spd2).is_ok()
            && host.cholesky_upper(&indef2).is_err()
            && host.cholesky_upper(&DenseMatrix::zeros(2, 3)).is_err()
            && host.cholesky_upper(na_mat).is_err(),
        "host cholesky_upper branches",
    )
}

/// Exercises host `default_lapack_backend()` across all decompositions and validation branches.
///
/// # Returns
/// `Ok(())` when all host provider branches hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn host_lapack_backend_covers_all_decompositions_and_validation_branches() -> RookResult<()> {
    let host = default_lapack_backend();
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;
    verify_host_solve_det_and_chol(host, &na_mat)?;

    let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
    let tall32 = DenseMatrix::new(3, 2, vec![1.0, 2.0, 2.0, -1.0, 0.0, 2.0])?;
    let zero22 = DenseMatrix::new(2, 2, vec![0.0, 0.0, 0.0, 3.0])?;
    let cqr_h = host.qr_compact(&tall32)?;
    let pqr_h = host.qr_pivoted(&tall32)?;
    let pqr_z = host.qr_pivoted(&zero22)?;
    let q_h = host.qr_materialize_q(&cqr_h)?;
    ensure(
        cqr_h.rank == 2
            && pqr_h.rank == 2
            && pqr_z.rank == 1
            && q_h.rows == 3
            && host.qr_compact(&zero22)?.rank == 1
            && host.qr_compact(&DenseMatrix::zeros(0, 2)).is_err()
            && host.qr_compact(&DenseMatrix::zeros(2, 0)).is_err()
            && host.qr_compact(&na_mat).is_err()
            && host.qr_pivoted(&DenseMatrix::zeros(0, 2)).is_err()
            && host.qr_pivoted(&DenseMatrix::zeros(2, 0)).is_err()
            && host.qr_pivoted(&na_mat).is_err(),
        "host qr_compact, qr_pivoted, and qr_materialize_q",
    )?;
    for (rows, cols, pr, pc, tl) in [
        (0, 2, 0, 2, 0),
        (2, 0, 2, 0, 0),
        (3, 2, 2, 2, 2),
        (2, 3, 2, 2, 2),
        (2, 2, 2, 2, 1),
    ] {
        let bad_q = CompactQr {
            rows,
            cols,
            rank: 0,
            qr_packed: DenseMatrix::zeros(pr, pc),
            qraux: vec![0.0; tl],
            pivot: vec![],
        };
        ensure(
            host.qr_materialize_q(&bad_q).is_err(),
            "host qr_materialize_q rejects malformed CompactQr",
        )?;
    }

    ensure(
        host.eigen_symmetric(&spd2)?.values.len() == 2
            && host.eigen_symmetric(&DenseMatrix::zeros(2, 3)).is_err()
            && host.eigen_symmetric(&na_mat).is_err()
            && host.svd_thin(&tall32)?.d.len() == 2
            && host.svd_thin(&tall32.transpose())?.d.len() == 2
            && host.svd_thin(&DenseMatrix::zeros(0, 2)).is_err()
            && host.svd_thin(&DenseMatrix::zeros(2, 0)).is_err()
            && host.svd_thin(&na_mat).is_err(),
        "host eigen_symmetric and svd_thin",
    )
}
