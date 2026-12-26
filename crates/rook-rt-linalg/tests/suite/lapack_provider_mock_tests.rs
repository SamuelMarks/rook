// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Fault-injection and C-ABI mock tests for `ExternalLapackProvider`.

use core::sync::atomic::{AtomicI32, Ordering};
use rook_core::RDouble;
use rook_error::{RookResult, ensure};
use rook_rt_linalg::linalg::{
    CompactQr, DenseMatrix, ExternalLapackProvider, LapackBackend, default_lapack_backend, matmul,
    qr_with_backend,
};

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
/// * `m`, `n`, `a`, `lda`, `ipiv`, `info` - Dimensions, matrix buffer, stride, pivots, and `INFO`.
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
        for idx in 0..dim {
            *ipiv.add(idx) = i32::try_from(idx.saturating_add(1)).unwrap_or(1);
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
/// * `trans`, `n`, `nrhs`, `a`, `lda`, `ipiv`, `b`, `ldb`, `info` - `LAPACK` `dgetrs_` arguments.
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
/// * `norm`, `n`, `a`, `lda`, `anorm`, `rcond`, `work`, `iwork`, `info` - `LAPACK` `dgecon_` arguments.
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
                for idx in 0..dim {
                    *a.add(idx.saturating_mul(dim).saturating_add(idx)) = 0.0;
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
/// * `jobz`, `rows_m`, `cols_n`, `mat_a`, `lda`, `sing_s`, `left_u`, `ldu` - Matrix and `U` pointers.
/// * `vt`, `ldvt`, `work`, `lwork`, `int_work`, `info` - `V^T`, workspace, and `INFO` pointers.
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
/// * `jobu`, `jobvt`, `rows_m`, `cols_n`, `mat_a`, `lda`, `sing_s` - Mode, matrix, and singular values.
/// * `left_u`, `ldu`, `vt`, `ldvt`, `work`, `lwork`, `info` - `U`, `V^T`, workspace, and `INFO`.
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
/// Returns [`rook_error::RookError`] on assertion failure.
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
        mock.lu_det(&diag2)?.abs() <= 1e-15,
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
/// Returns [`rook_error::RookError`] on assertion failure.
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

/// Verifies `MOCK_MODE` `1..=8` `LU`/`Cholesky` FFI error and fallback branches.
///
/// # Arguments
/// * `mock` - Mock-backed [`ExternalLapackProvider`].
/// * `spd2` - Sample `2 x 2` SPD matrix.
/// * `asym2` - Sample `2 x 2` asymmetric matrix.
/// * `rhs2` - Sample `2 x 1` RHS vector.
///
/// # Returns
/// `Ok(())` when all `LU` and `Cholesky` fault modes behave as specified.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_external_lu_chol_fault_modes(
    mock: &ExternalLapackProvider,
    spd2: &DenseMatrix,
    asym2: &DenseMatrix,
    rhs2: &DenseMatrix,
) -> RookResult<()> {
    set_mock_mode(0);
    ensure(mock.solve_linear(asym2, rhs2).is_ok(), "mock LU ok")?;
    set_mock_mode(1);
    ensure(
        mock.solve_linear(asym2, rhs2).is_err() && mock.lu_det(asym2).is_err(),
        "dgetrf INFO < 0",
    )?;
    set_mock_mode(2);
    ensure(mock.solve_linear(asym2, rhs2).is_err(), "dgetrf INFO > 0")?;
    set_mock_mode(3);
    ensure(mock.solve_linear(asym2, rhs2).is_err(), "dgecon INFO < 0")?;
    set_mock_mode(4);
    ensure(mock.solve_linear(asym2, rhs2).is_err(), "dgecon NaN rcond")?;
    set_mock_mode(5);
    ensure(mock.solve_linear(asym2, rhs2).is_err(), "dgetrs INFO < 0")?;
    set_mock_mode(6);
    ensure(mock.cholesky_upper(spd2).is_err(), "dpotrf INFO < 0")?;
    set_mock_mode(7);
    ensure(
        mock.solve_linear(spd2, rhs2).is_ok(),
        "dpotrf ill-conditioned min/max <= 1e-8 falls through to LU",
    )?;
    set_mock_mode(8);
    ensure(
        mock.solve_linear(spd2, rhs2).is_ok(),
        "dpotrf max_diag == 0 falls through to LU",
    )
}

/// Exercises fault-injecting `ExternalLapackProvider` across all `INFO < 0`, `INFO > 0`, `rcond`,
/// workspace query, and `dgesdd` -> `dgesvd` fallback paths.
///
/// # Returns
/// `Ok(())` when all fault-injected error and fallback paths hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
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
    verify_external_lu_chol_fault_modes(&mock, &spd2, &asym2, &rhs2)?;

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
