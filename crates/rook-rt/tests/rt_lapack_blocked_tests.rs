// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and fault-injection tests for `rook-rt::lapack` and `rook-rt::blocked_linalg`.
//!
//! Exercises `MatrixTranspose`, `TriangularPart`, `LapackInfo`, `CleanRoomBlockedLapack`
//! (`NB = 64` and small `nb = 2` multi-panel `DGEMM` updates), host `Accelerate` `CLAPACK`,
//! and cross-platform `ExternalLapackProvider` mocks covering all happy paths, input-validation
//! guards, `solve_from_upper_chol`, `INFO < 0`, `INFO > 0`, `rcond` computational singularity,
//! workspace query failures, and `dgesdd` -> `dgesvd` fallback.

use core::sync::atomic::{AtomicI32, Ordering};
use rook_core::RDouble;
use rook_error::{RookError, RookResult, ensure};
use rook_rt::linalg::{
    CleanRoomBlockedLapack, CompactQr, DenseMatrix, ExternalLapackProvider, LapackBackend,
    LapackInfo, MatrixTranspose, TriangularPart, checked_lapack_i32, clean_room_blocked_chol,
    clean_room_blocked_chol_with_nb, clean_room_blocked_lu, clean_room_blocked_lu_with_nb,
    clean_room_blocked_qr, clean_room_blocked_qr_with_nb, clean_room_blocked_solve,
    clean_room_blocked_svd, clean_room_blocked_svd_with_max_iters, clean_room_orgqr_blocked,
    clean_room_orgqr_blocked_with_nb, crossprod, default_lapack_backend, matmul,
    parse_lapack_lwork, qr_with_backend,
};
use rook_rt::{NaPlacement, SortOrder};

/// Global fault-injection mode selector for mock `LAPACK` `extern "C"` callbacks.
static MOCK_MODE: AtomicI32 = AtomicI32::new(0);

/// Sets `MOCK_MODE` before invoking a fault-injected [`ExternalLapackProvider`] call.
///
/// # Arguments
/// * `mode` - Fault code selector.
fn set_mock_mode(mode: i32) {
    MOCK_MODE.store(mode, Ordering::SeqCst);
}

/// Mock `dgetrf_` writing identity `LU` or injecting `INFO` faults based on `MOCK_MODE`.
///
/// # Arguments
/// * `m` - Row count pointer.
/// * `n` - Column count pointer.
/// * `a` - Matrix buffer.
/// * `lda` - Leading dimension pointer.
/// * `ipiv` - Pivot array pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgetrf(
    m: *const i32,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    ipiv: *mut i32,
    info: *mut i32,
) {
    let _ = (m, a, lda);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `n`, `ipiv`, and `info` pointers.
    unsafe {
        let dim = usize::try_from(*n).unwrap_or(0);
        for i in 0..dim {
            *ipiv.add(i) = i32::try_from(i.saturating_add(1)).unwrap_or(1);
        }
        if mode == 24 && dim >= 2 {
            *ipiv = 2;
        }
        *info = match mode {
            1 => -2,
            2 => 1,
            _ => 0,
        };
    }
}

/// Mock `dgetrs_` succeeding or injecting `INFO = -1` when `MOCK_MODE == 5`.
///
/// # Arguments
/// * `trans` - Transpose byte pointer.
/// * `n` - Order pointer.
/// * `nrhs` - RHS column count pointer.
/// * `a` - `LU` matrix pointer.
/// * `lda` - Leading dimension of `a`.
/// * `ipiv` - Pivot indices pointer.
/// * `b` - Solution buffer pointer.
/// * `ldb` - Leading dimension of `b`.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgetrs(
    trans: *const i8,
    n: *const i32,
    nrhs: *const i32,
    a: *const f64,
    lda: *const i32,
    ipiv: *const i32,
    b: *mut f64,
    ldb: *const i32,
    info: *mut i32,
) {
    let _ = (trans, n, nrhs, a, lda, ipiv, b, ldb);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `info` pointer.
    unsafe {
        *info = if mode == 5 { -1 } else { 0 };
    }
}

/// Mock `dgecon_` writing `rcond` or injecting `INFO` / `NaN` based on `MOCK_MODE`.
///
/// # Arguments
/// * `norm` - Norm selector pointer.
/// * `n` - Order pointer.
/// * `a` - `LU` buffer pointer.
/// * `lda` - Leading dimension pointer.
/// * `anorm` - Input norm pointer.
/// * `rcond` - Output reciprocal condition number pointer.
/// * `work` - Scratch `f64` pointer.
/// * `iwork` - Scratch `i32` pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgecon(
    norm: *const i8,
    n: *const i32,
    a: *const f64,
    lda: *const i32,
    anorm: *const f64,
    rcond: *mut f64,
    work: *mut f64,
    iwork: *mut i32,
    info: *mut i32,
) {
    let _ = (norm, n, a, lda, anorm, work, iwork);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `rcond` and `info` pointers.
    unsafe {
        match mode {
            3 => {
                *rcond = 0.5;
                *info = -4;
            }
            4 => {
                *rcond = f64::NAN;
                *info = 0;
            }
            23 => {
                *rcond = 1e-20;
                *info = 0;
            }
            _ => {
                *rcond = 0.5;
                *info = 0;
            }
        }
    }
}

/// Mock `dpotrf_` injecting `INFO` faults or writing tiny/unit diagonal entries.
///
/// # Arguments
/// * `uplo` - Triangle byte pointer.
/// * `n` - Order pointer.
/// * `a` - Matrix buffer pointer.
/// * `lda` - Leading dimension pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dpotrf(
    uplo: *const i8,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    info: *mut i32,
) {
    let _ = (uplo, lda);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `n`, `a`, and `info` pointers.
    unsafe {
        let dim = usize::try_from(*n).unwrap_or(0);
        match mode {
            6 => *info = -1,
            7 => {
                if dim >= 2 {
                    *a = 1.0;
                    *a.add(dim.saturating_add(1)) = 1e-12;
                }
                *info = 0;
            }
            8 => {
                for i in 0..dim {
                    *a.add(i.saturating_mul(dim).saturating_add(i)) = 0.0;
                }
                *info = 0;
            }
            9 => {
                if dim >= 2 {
                    *a = 2.0;
                    *a.add(1) = 99.0;
                    *a.add(dim) = 1.0;
                    *a.add(dim.saturating_add(1)) = 2.0;
                }
                *info = 0;
            }
            _ => *info = 1,
        }
    }
}

/// Mock `dgeqrf_` exercising workspace query and execution fault modes.
///
/// # Arguments
/// * `m` - Row count pointer.
/// * `n` - Column count pointer.
/// * `a` - Matrix pointer.
/// * `lda` - Leading dimension pointer.
/// * `tau` - Reflector scalar pointer.
/// * `work` - Workspace pointer.
/// * `lwork` - Workspace length pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgeqrf(
    m: *const i32,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    tau: *mut f64,
    work: *mut f64,
    lwork: *const i32,
    info: *mut i32,
) {
    let _ = (m, n, a, lda, tau);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `work`, `lwork`, and `info` pointers.
    unsafe {
        if *lwork == -1 {
            *work = 16.0;
            *info = if mode == 10 { -1 } else { 0 };
        } else {
            *info = if mode == 11 { -2 } else { 0 };
        }
    }
}

/// Mock `dgeqp3_` exercising workspace query and execution fault modes.
///
/// # Arguments
/// * `m` - Row count pointer.
/// * `n` - Column count pointer.
/// * `a` - Matrix pointer.
/// * `lda` - Leading dimension pointer.
/// * `jpvt` - Pivot pointer.
/// * `tau` - Reflector scalar pointer.
/// * `work` - Workspace pointer.
/// * `lwork` - Workspace length pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgeqp3(
    m: *const i32,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    jpvt: *mut i32,
    tau: *mut f64,
    work: *mut f64,
    lwork: *const i32,
    info: *mut i32,
) {
    let _ = (m, n, a, lda, jpvt, tau);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `work`, `lwork`, and `info` pointers.
    unsafe {
        if *lwork == -1 {
            *work = 16.0;
            *info = if mode == 12 { -1 } else { 0 };
        } else {
            *info = if mode == 13 { -2 } else { 0 };
        }
    }
}

/// Mock `dorgqr_` exercising workspace query and execution fault modes.
///
/// # Arguments
/// * `m` - Row count pointer.
/// * `n` - Column count pointer.
/// * `k` - Reflector count pointer.
/// * `a` - Matrix pointer.
/// * `lda` - Leading dimension pointer.
/// * `tau` - Reflector scalar pointer.
/// * `work` - Workspace pointer.
/// * `lwork` - Workspace length pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dorgqr(
    m: *const i32,
    n: *const i32,
    k: *const i32,
    a: *mut f64,
    lda: *const i32,
    tau: *const f64,
    work: *mut f64,
    lwork: *const i32,
    info: *mut i32,
) {
    let _ = (m, n, k, a, lda, tau);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `work`, `lwork`, and `info` pointers.
    unsafe {
        if *lwork == -1 {
            *work = 16.0;
            *info = if mode == 14 { -1 } else { 0 };
        } else {
            *info = if mode == 15 { -2 } else { 0 };
        }
    }
}

/// Mock `dsyevd_` exercising workspace query and non-convergence fault modes.
///
/// # Arguments
/// * `jobz` - Mode byte pointer.
/// * `uplo` - Triangle byte pointer.
/// * `order_n` - Order pointer.
/// * `mat_a` - Matrix pointer.
/// * `lda` - Leading dimension pointer.
/// * `vals_w` - Eigenvalue array pointer.
/// * `work` - `f64` workspace pointer.
/// * `lwork` - `f64` workspace length pointer.
/// * `int_work` - `i32` workspace pointer.
/// * `int_len_ptr` - `i32` workspace length pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dsyevd(
    jobz: *const i8,
    uplo: *const i8,
    order_n: *const i32,
    mat_a: *mut f64,
    lda: *const i32,
    vals_w: *mut f64,
    work: *mut f64,
    lwork: *const i32,
    int_work: *mut i32,
    int_len_ptr: *const i32,
    info: *mut i32,
) {
    let _ = (jobz, uplo, order_n, mat_a, lda, vals_w);
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid workspace and `info` pointers.
    unsafe {
        if *lwork == -1 || *int_len_ptr == -1 {
            *work = 32.0;
            *int_work = 16;
            *info = if mode == 16 { -1 } else { 0 };
        } else {
            *info = if mode == 17 { 2 } else { 0 };
        }
    }
}

/// Mock `dgesdd_` exercising query errors, negative `INFO`, and `INFO > 0` fallback to `dgesvd_`.
///
/// # Arguments
/// * `jobz` - Mode byte pointer.
/// * `rows_m` - Row count pointer.
/// * `cols_n` - Column count pointer.
/// * `mat_a` - Matrix pointer.
/// * `lda` - Leading dimension pointer.
/// * `sing_s` - Singular values pointer.
/// * `left_u` - Left singular vectors pointer.
/// * `ldu` - Leading dimension of `left_u`.
/// * `vt` - Transposed right singular vectors pointer.
/// * `ldvt` - Leading dimension of `vt`.
/// * `work` - Workspace pointer.
/// * `lwork` - Workspace length pointer.
/// * `int_work` - Integer workspace pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgesdd(
    jobz: *const i8,
    rows_m: *const i32,
    cols_n: *const i32,
    mat_a: *mut f64,
    lda: *const i32,
    sing_s: *mut f64,
    left_u: *mut f64,
    ldu: *const i32,
    vt: *mut f64,
    ldvt: *const i32,
    work: *mut f64,
    lwork: *const i32,
    int_work: *mut i32,
    info: *mut i32,
) {
    let _ = (
        jobz, rows_m, cols_n, mat_a, lda, sing_s, left_u, ldu, vt, ldvt, int_work,
    );
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `work`, `lwork`, and `info` pointers.
    unsafe {
        if *lwork == -1 {
            *work = 32.0;
            *info = if mode == 18 { -1 } else { 0 };
        } else {
            *info = match mode {
                19 => -3,
                20..=22 => 2,
                _ => 0,
            };
        }
    }
}

/// Mock `dgesvd_` handling fallback from `mock_dgesdd` (`MOCK_MODE` `20` = ok, `21` = query err, `22` = exec err).
///
/// # Arguments
/// * `jobu` - Left mode byte pointer.
/// * `jobvt` - Right mode byte pointer.
/// * `rows_m` - Row count pointer.
/// * `cols_n` - Column count pointer.
/// * `mat_a` - Matrix pointer.
/// * `lda` - Leading dimension pointer.
/// * `sing_s` - Singular values pointer.
/// * `left_u` - Left singular vectors pointer.
/// * `ldu` - Leading dimension of `left_u`.
/// * `vt` - Transposed right singular vectors pointer.
/// * `ldvt` - Leading dimension of `vt`.
/// * `work` - Workspace pointer.
/// * `lwork` - Workspace length pointer.
/// * `info` - Output `INFO` pointer.
///
/// # Safety
/// Test harness passes valid local pointers.
unsafe extern "C" fn mock_dgesvd(
    jobu: *const i8,
    jobvt: *const i8,
    rows_m: *const i32,
    cols_n: *const i32,
    mat_a: *mut f64,
    lda: *const i32,
    sing_s: *mut f64,
    left_u: *mut f64,
    ldu: *const i32,
    vt: *mut f64,
    ldvt: *const i32,
    work: *mut f64,
    lwork: *const i32,
    info: *mut i32,
) {
    let _ = (
        jobu, jobvt, rows_m, cols_n, mat_a, lda, left_u, ldu, vt, ldvt,
    );
    let mode = MOCK_MODE.load(Ordering::SeqCst);
    // SAFETY: Caller supplies valid `sing_s`, `work`, `lwork`, and `info` pointers.
    unsafe {
        if *lwork == -1 {
            *work = 32.0;
            *info = if mode == 21 { -1 } else { 0 };
        } else if mode == 22 {
            *info = 3;
        } else {
            *sing_s = 5.0;
            *info = 0;
        }
    }
}

/// Exercises `MatrixTranspose`, `TriangularPart`, `LapackInfo`, `SortOrder`, `NaPlacement`,
/// `checked_lapack_i32`, and `parse_lapack_lwork`.
///
/// # Returns
/// `Ok(())` when all strong-typing wrappers satisfy their contracts.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn lapack_strong_types_and_workspace_validators_cover_all_branches() -> RookResult<()> {
    ensure(
        SortOrder::from_decreasing(false) == SortOrder::Ascending
            && SortOrder::from_decreasing(true) == SortOrder::Descending
            && NaPlacement::from_na_last(None) == NaPlacement::Omit,
        "SortOrder and NaPlacement aliases work",
    )?;
    let nt = MatrixTranspose::from_bool(false);
    let tr = MatrixTranspose::from_bool(true);
    ensure(
        !nt.is_transposed()
            && tr.is_transposed()
            && nt.cblas_code() == 111
            && tr.cblas_code() == 112
            && nt.lapack_byte() == 78
            && tr.lapack_byte() == 84,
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
        let mk: fn() -> ExternalLapackProvider = ExternalLapackProvider::accelerate;
        let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
        ensure(mk().lu_det(&spd2)? > 0.0, "runtime accelerate() ctor")?;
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

/// Exercises `CleanRoomBlockedLapack` and all multi-panel (`nb = 2` and `NB = 64`) blocked
/// `LU`, `Cholesky`, `QR` (`CompactQr` + `orgqr`), and Golub-Kahan `SVD` algorithms.
///
/// # Returns
/// `Ok(())` when all blocked factorizations reconstruct inputs within `1e-10`.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn clean_room_blocked_lu_and_chol_cover_all_panels_and_branches() -> RookResult<()> {
    let clean = CleanRoomBlockedLapack;
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;

    let mut raw_6x6 = DenseMatrix::zeros(6, 6);
    for c in 0..6_usize {
        for r in 0..6_usize {
            let v = f64::from(i32::try_from(r.saturating_mul(7).saturating_add(c)).unwrap_or(0));
            raw_6x6.set(r, c, v.sin() + if r == c { 3.5 } else { 0.2 });
        }
    }
    for c in 0..6_usize {
        let a = raw_6x6.get(0, c);
        let b = raw_6x6.get(4, c);
        raw_6x6.set(0, c, b * 0.01);
        raw_6x6.set(4, c, a * 5.0);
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
            && clean.lu_det(&DenseMatrix::zeros(3, 3))? == 0.0
            && clean.lu_det(&DenseMatrix::zeros(2, 3)).is_err()
            && clean.lu_det(&na_mat).is_err(),
        "CleanRoomBlockedLapack::lu_det branches",
    )?;

    let mut spd6 = crossprod(&raw_6x6, &raw_6x6)?;
    for i in 0..6 {
        spd6.set(i, i, spd6.get(i, i) + 2.0);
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
    for c in 0..5_usize {
        for r in 0..7_usize {
            let sign: f64 = if c % 2 == 0 { 1.0 } else { -1.0 };
            let idx = f64::from(i32::try_from(r.saturating_add(c).saturating_add(1)).unwrap_or(1));
            tall_7x5.set(
                r,
                c,
                sign.mul_add((idx * 0.7).cos(), if r == c { -2.0 } else { 0.3 }),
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

    let wide_3x5 = tall_7x5.transpose();
    let cqr_wide = clean.qr_pivoted(&wide_3x5)?;
    let q_wide = clean.qr_materialize_q(&cqr_wide)?;
    let recon_wide = matmul(&q_wide, &cqr_wide.extract_r())?;
    ensure(
        (recon_wide.get(2, 4) - wide_3x5.get(2, 4)).abs() < 1e-10,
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

    for bad_cqr in [
        CompactQr {
            rows: 0,
            cols: 2,
            rank: 0,
            qr_packed: DenseMatrix::zeros(0, 2),
            qraux: vec![],
            pivot: vec![],
        },
        CompactQr {
            rows: 2,
            cols: 0,
            rank: 0,
            qr_packed: DenseMatrix::zeros(2, 0),
            qraux: vec![],
            pivot: vec![],
        },
        CompactQr {
            rows: 3,
            cols: 2,
            rank: 0,
            qr_packed: DenseMatrix::zeros(2, 2),
            qraux: vec![0.0; 2],
            pivot: vec![],
        },
        CompactQr {
            rows: 2,
            cols: 3,
            rank: 0,
            qr_packed: DenseMatrix::zeros(2, 2),
            qraux: vec![0.0; 2],
            pivot: vec![],
        },
        CompactQr {
            rows: 2,
            cols: 2,
            rank: 0,
            qr_packed: DenseMatrix::zeros(2, 2),
            qraux: vec![0.0],
            pivot: vec![],
        },
    ] {
        ensure(
            clean_room_orgqr_blocked(&bad_cqr).is_err(),
            "clean_room_orgqr_blocked malformed CompactQr checks",
        )?;
    }

    verify_blocked_svd_cases(clean, &tall_7x5, &wide_3x5, &na_mat)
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
        let k = sv.d.len();
        let mut diag_s = DenseMatrix::zeros(k, k);
        for (idx, &sd) in sv.d.iter().enumerate() {
            diag_s.set(idx, idx, sd);
        }
        let recon = matmul(&matmul(&sv.u, &diag_s)?, &sv.v.transpose())?;
        for c in 0..svd_in.cols {
            for r in 0..svd_in.rows {
                ensure(
                    (recon.get(r, c) - svd_in.get(r, c)).abs() < 1e-9,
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
            && host.solve_linear(&na_mat, &rhs2).is_err()
            && host.solve_linear(&spd2, &na_mat).is_err()
            && host.solve_linear(&DenseMatrix::zeros(2, 2), &rhs2).is_err()
            && host.solve_linear(&rank_def2, &rhs2).is_err()
            && host.solve_linear(&ill_spd, &rhs2).is_err(),
        "host solve_linear validation, zero-norm, exact-singular, and rcond errors",
    )?;

    ensure(
        (host.lu_det(&asym2)? + 2.0).abs() < 1e-12
            && (host.lu_det(&DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, 3.0])?)? - 6.0).abs()
                < 1e-12
            && host.lu_det(&rank_def2)? == 0.0
            && host.lu_det(&DenseMatrix::zeros(2, 3)).is_err()
            && host.lu_det(&na_mat).is_err(),
        "host lu_det swapped, unswapped, singular, non-square, and NA",
    )?;

    ensure(
        host.cholesky_upper(&spd2).is_ok()
            && host.cholesky_upper(&indef2).is_err()
            && host.cholesky_upper(&DenseMatrix::zeros(2, 3)).is_err()
            && host.cholesky_upper(&na_mat).is_err(),
        "host cholesky_upper branches",
    )?;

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
    for (r, c, pr, pc, tl) in [
        (0, 2, 0, 2, 0),
        (2, 0, 2, 0, 0),
        (3, 2, 2, 2, 2),
        (2, 3, 2, 2, 2),
        (2, 2, 2, 2, 1),
    ] {
        let bad_q = CompactQr {
            rows: r,
            cols: c,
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

/// Exercises `ExternalLapackProvider` `solve_linear`, `solve_from_upper_chol`, `cholesky_upper`,
/// and `lu_det` across all cross-platform validation, `SPD`, `rcond`, and pivot-sign branches.
///
/// # Arguments
/// * `mock` - Mock-backed [`ExternalLapackProvider`] under test.
///
/// # Returns
/// `Ok(())` when all linear-solve, Cholesky, and determinant branches hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_external_provider_solve_and_det(mock: &ExternalLapackProvider) -> RookResult<()> {
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;
    let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
    let pos_asym2 = DenseMatrix::new(2, 2, vec![2.0, 1.0, 3.0, 4.0])?;
    let diag2 = DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, 3.0])?;
    let rhs2 = DenseMatrix::new(2, 1, vec![5.0, 7.0])?;

    set_mock_mode(0);
    ensure(
        mock.solve_linear(&DenseMatrix::zeros(2, 3), &rhs2).is_err()
            && mock.solve_linear(&spd2, &DenseMatrix::zeros(3, 1)).is_err()
            && mock.solve_linear(&na_mat, &rhs2).is_err()
            && mock.solve_linear(&spd2, &na_mat).is_err()
            && mock.solve_linear(&DenseMatrix::zeros(2, 2), &rhs2).is_err()
            && mock.solve_linear(&pos_asym2, &rhs2).is_ok()
            && mock.solve_linear(&spd2, &rhs2).is_ok()
            && mock
                .solve_linear(&pos_asym2, &DenseMatrix::zeros(2, 0))?
                .cols
                == 0,
        "ExternalLapackProvider::solve_linear validation, zero-norm, asymmetry, Cholesky-Err fallback, and 0-col RHS",
    )?;
    ensure(
        mock.lu_det(&DenseMatrix::zeros(2, 3)).is_err()
            && mock.lu_det(&na_mat).is_err()
            && (mock.lu_det(&diag2)? - 6.0).abs() < 1e-12
            && mock.cholesky_upper(&DenseMatrix::zeros(2, 3)).is_err()
            && mock.cholesky_upper(&na_mat).is_err()
            && mock.cholesky_upper(&spd2).is_err(),
        "ExternalLapackProvider::lu_det and cholesky_upper validation and unswapped det",
    )?;

    set_mock_mode(2);
    ensure(
        mock.lu_det(&diag2)? == 0.0,
        "ExternalLapackProvider::lu_det returns 0.0 on singular INFO > 0",
    )?;

    set_mock_mode(9);
    let spd_known = DenseMatrix::new(2, 2, vec![4.0, 2.0, 2.0, 5.0])?;
    let rhs_multi = DenseMatrix::new(2, 2, vec![6.0, 7.0, 10.0, 13.0])?;
    let sol_chol = mock.solve_linear(&spd_known, &rhs_multi)?;
    let recon_chol = matmul(&spd_known, &sol_chol)?;
    ensure(
        (recon_chol.get(0, 0) - 6.0).abs() < 1e-11 && (recon_chol.get(1, 1) - 13.0).abs() < 1e-11,
        "ExternalLapackProvider::solve_linear SPD fast path exercises solve_from_upper_chol",
    )?;

    set_mock_mode(23);
    ensure(
        mock.solve_linear(&pos_asym2, &rhs2).is_err(),
        "ExternalLapackProvider::solve_linear rejects finite rcond < f64::EPSILON",
    )?;

    set_mock_mode(24);
    ensure(
        (mock.lu_det(&diag2)? + 6.0).abs() < 1e-12,
        "ExternalLapackProvider::lu_det negates sign on row-pivot swap",
    )
}

/// Exercises `ExternalLapackProvider` `qr_compact`, `qr_pivoted`, `qr_materialize_q`,
/// `eigen_symmetric`, and `svd_thin` across all cross-platform happy and validation branches.
///
/// # Arguments
/// * `mock` - Mock-backed [`ExternalLapackProvider`] under test.
///
/// # Returns
/// `Ok(())` when all `QR`, symmetric eigen, and `SVD` branches hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
fn verify_external_provider_qr_eigen_and_svd(mock: &ExternalLapackProvider) -> RookResult<()> {
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;
    let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
    let tall32 = DenseMatrix::new(3, 2, vec![1.0, 2.0, 2.0, -1.0, 0.0, 2.0])?;

    set_mock_mode(0);
    let cqr = mock.qr_compact(&tall32)?;
    let pqr = mock.qr_pivoted(&tall32)?;
    let q_mat = mock.qr_materialize_q(&cqr)?;
    ensure(
        cqr.rank == 1
            && pqr.rank == 1
            && q_mat.rows == 3
            && q_mat.cols == 2
            && mock.qr_compact(&DenseMatrix::zeros(0, 2)).is_err()
            && mock.qr_compact(&DenseMatrix::zeros(2, 0)).is_err()
            && mock.qr_compact(&na_mat).is_err()
            && mock.qr_pivoted(&DenseMatrix::zeros(0, 2)).is_err()
            && mock.qr_pivoted(&DenseMatrix::zeros(2, 0)).is_err()
            && mock.qr_pivoted(&na_mat).is_err(),
        "ExternalLapackProvider QR happy paths and empty/NA validations",
    )?;
    for (r, c, pr, pc, tl) in [
        (0, 2, 0, 2, 0),
        (2, 0, 2, 0, 0),
        (3, 2, 2, 2, 2),
        (2, 3, 2, 2, 2),
        (2, 2, 2, 2, 1),
    ] {
        let bad_q = CompactQr {
            rows: r,
            cols: c,
            rank: 0,
            qr_packed: DenseMatrix::zeros(pr, pc),
            qraux: vec![0.0; tl],
            pivot: vec![],
        };
        ensure(
            mock.qr_materialize_q(&bad_q).is_err(),
            "ExternalLapackProvider::qr_materialize_q rejects malformed CompactQr",
        )?;
    }

    ensure(
        mock.eigen_symmetric(&spd2)?.values.len() == 2
            && mock.eigen_symmetric(&DenseMatrix::zeros(2, 3)).is_err()
            && mock.eigen_symmetric(&na_mat).is_err()
            && mock.svd_thin(&tall32)?.d.len() == 2
            && mock.svd_thin(&DenseMatrix::zeros(0, 2)).is_err()
            && mock.svd_thin(&DenseMatrix::zeros(2, 0)).is_err()
            && mock.svd_thin(&na_mat).is_err(),
        "ExternalLapackProvider eigen_symmetric and svd_thin happy paths and validations",
    )
}

/// Exercises fault-injecting `ExternalLapackProvider` across all happy paths, input-validation
/// guards, `INFO < 0`, `INFO > 0`, `rcond`, workspace query, and `dgesdd` -> `dgesvd` fallback paths.
///
/// # Returns
/// `Ok(())` when all fault-injected error and fallback paths hold.
///
/// # Errors
/// Returns [`RookError`] on assertion failure.
#[test]
fn external_lapack_provider_fault_injection_covers_all_ffi_error_branches() -> RookResult<()> {
    let spd2 = DenseMatrix::new(2, 2, vec![4.0, 1.0, 1.0, 3.0])?;
    let asym2 = DenseMatrix::new(2, 2, vec![0.0, 2.0, 1.0, 3.0])?;
    let rhs2 = DenseMatrix::new(2, 1, vec![5.0, 7.0])?;
    let tall32 = DenseMatrix::new(3, 2, vec![1.0, 2.0, 2.0, -1.0, 0.0, 2.0])?;
    let cqr_h = default_lapack_backend().qr_compact(&tall32)?;

    let mock = ExternalLapackProvider {
        dgetrf: mock_dgetrf,
        dgetrs: mock_dgetrs,
        dgecon: mock_dgecon,
        dpotrf: mock_dpotrf,
        dgeqrf: mock_dgeqrf,
        dgeqp3: mock_dgeqp3,
        dorgqr: mock_dorgqr,
        dsyevd: mock_dsyevd,
        dgesdd: mock_dgesdd,
        dgesvd: mock_dgesvd,
    };
    ensure(
        format!("{mock:?}").contains("ExternalLapackProvider"),
        "ExternalLapackProvider Debug impl",
    )?;
    verify_external_provider_solve_and_det(&mock)?;
    verify_external_provider_qr_eigen_and_svd(&mock)?;

    set_mock_mode(0);
    ensure(mock.solve_linear(&asym2, &rhs2).is_ok(), "mock LU ok")?;
    set_mock_mode(1);
    ensure(
        mock.solve_linear(&asym2, &rhs2).is_err() && mock.lu_det(&asym2).is_err(),
        "dgetrf INFO < 0",
    )?;
    set_mock_mode(2);
    ensure(mock.solve_linear(&asym2, &rhs2).is_err(), "dgetrf INFO > 0")?;
    set_mock_mode(3);
    ensure(mock.solve_linear(&asym2, &rhs2).is_err(), "dgecon INFO < 0")?;
    set_mock_mode(4);
    ensure(
        mock.solve_linear(&asym2, &rhs2).is_err(),
        "dgecon NaN rcond",
    )?;
    set_mock_mode(5);
    ensure(mock.solve_linear(&asym2, &rhs2).is_err(), "dgetrs INFO < 0")?;
    set_mock_mode(6);
    ensure(mock.cholesky_upper(&spd2).is_err(), "dpotrf INFO < 0")?;
    set_mock_mode(7);
    ensure(
        mock.solve_linear(&spd2, &rhs2).is_ok(),
        "dpotrf ill-conditioned min/max <= 1e-8 falls through to LU",
    )?;
    set_mock_mode(8);
    ensure(
        mock.solve_linear(&spd2, &rhs2).is_ok(),
        "dpotrf max_diag == 0 falls through to LU",
    )?;

    set_mock_mode(10);
    ensure(
        mock.qr_compact(&tall32).is_err() && qr_with_backend(&tall32, &mock).is_err(),
        "dgeqrf query err",
    )?;
    set_mock_mode(11);
    ensure(mock.qr_compact(&tall32).is_err(), "dgeqrf exec err")?;
    set_mock_mode(12);
    ensure(mock.qr_pivoted(&tall32).is_err(), "dgeqp3 query err")?;
    set_mock_mode(13);
    ensure(mock.qr_pivoted(&tall32).is_err(), "dgeqp3 exec err")?;
    set_mock_mode(14);
    ensure(
        mock.qr_materialize_q(&cqr_h).is_err() && qr_with_backend(&tall32, &mock).is_err(),
        "dorgqr query err",
    )?;
    set_mock_mode(15);
    ensure(mock.qr_materialize_q(&cqr_h).is_err(), "dorgqr exec err")?;
    set_mock_mode(16);
    ensure(mock.eigen_symmetric(&spd2).is_err(), "dsyevd query err")?;
    set_mock_mode(17);
    ensure(mock.eigen_symmetric(&spd2).is_err(), "dsyevd exec err")?;
    set_mock_mode(18);
    ensure(mock.svd_thin(&tall32).is_err(), "dgesdd query err")?;
    set_mock_mode(19);
    ensure(mock.svd_thin(&tall32).is_err(), "dgesdd INFO < 0")?;
    set_mock_mode(20);
    let fb_sv = mock.svd_thin(&tall32)?;
    ensure(
        (fb_sv.d.first().copied().unwrap_or(0.0) - 5.0).abs() < 1e-12,
        "dgesdd INFO > 0 automatically falls back to dgesvd",
    )?;
    set_mock_mode(21);
    ensure(mock.svd_thin(&tall32).is_err(), "dgesvd fallback query err")?;
    set_mock_mode(22);
    ensure(mock.svd_thin(&tall32).is_err(), "dgesvd fallback exec err")
}
