// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal `LapackBackend` port and vendor `CLAPACK` bindings (`rook-rt-linalg::lapack`).
//!
//! Binds Apple's `Accelerate` framework (`dgetrf_`, `dgetrs_`, `dgecon_`, `dpotrf_`, `dgeqrf_`,
//! `dgeqp3_`, `dorgqr_`, `dsyevd_`, `dgesdd_`, `dgesvd_`) on `macOS` and exposes
//! [`ExternalLapackProvider`] + [`CleanRoomBlockedLapack`] so every `INFO < 0`, `INFO > 0`,
//! `rcond` singularity, workspace query, and `dgesdd` -> `dgesvd` fallback path is 100%
//! deterministically unit-tested without dead platform branches.

/// Pure-Rust `DGEMM`-accelerated blocked `LapackBackend` and shared numerical helpers.
///
mod clean_room;
/// Strongly-typed `LapackInfo`, `MatrixTranspose`, `TriangularPart`, `CompactQr`, and `LapackBackend` port.
///
mod types;
/// Vendor `CLAPACK` / Fortran `ExternalLapackProvider` `LapackBackend` implementation.
///
mod vendor_bindings;

pub use clean_room::CleanRoomBlockedLapack;
pub use types::{
    CompactQr, DgeconFn, Dgeqp3Fn, DgeqrfFn, DgesddFn, DgesvdFn, DgetrfFn, DgetrsFn, DorgqrFn,
    DpotrfFn, DsyevdFn, ExternalLapackProvider, LapackBackend, LapackInfo, MatrixTranspose,
    TriangularPart, checked_lapack_i32, parse_lapack_lwork,
};

use crate::linalg::DenseMatrix;
use clean_room::matrix_one_norm;
use rook_error::{RookError, RookResult};

impl ExternalLapackProvider {
    /// Factors `coef` with `dgetrf_` and verifies `1`-norm reciprocal condition number via `dgecon_`.
    ///
    /// # Arguments
    /// * `coef` - Validated finite `n x n` [`DenseMatrix`].
    /// * `ni` - Validated `i32` dimension `n`.
    ///
    /// # Returns
    /// Pair `(lu_data, ipiv)` ready for `dgetrs_`.
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] on exact/computational singularity or negative `INFO`.
    fn factor_and_check_rcond_lu(
        &self,
        coef: &DenseMatrix,
        ni: i32,
    ) -> RookResult<(Vec<f64>, Vec<i32>)> {
        let n = coef.rows;
        let anorm = matrix_one_norm(coef);
        if anorm == 0.0 {
            return Err(RookError::LapackBackend {
                routine: "dgesv",
                info: 1,
                detail: "system is exactly singular".to_owned(),
            });
        }
        let mut lu = coef.data.clone();
        let mut ipiv = vec![0_i32; n];
        let mut info_trf: i32 = 0;
        // SAFETY: `lu` has `n * n` elements (`lda = n`), `ipiv` has `n` elements.
        unsafe {
            (self.dgetrf)(
                &raw const ni,
                &raw const ni,
                lu.as_mut_ptr(),
                &raw const ni,
                ipiv.as_mut_ptr(),
                &raw mut info_trf,
            );
        }
        LapackInfo::from_raw(info_trf).into_result("dgetrf", "system is exactly singular")?;

        let norm_one: i8 = 49;
        let mut rcond = 0.0_f64;
        let mut work_con = vec![0.0_f64; n.saturating_mul(4)];
        let mut iwork_con = vec![0_i32; n];
        let mut info_con: i32 = 0;
        // SAFETY: `lu` has `n * n` elements, `work_con` has `4 * n` elements, `iwork_con` has `n` elements.
        unsafe {
            (self.dgecon)(
                &raw const norm_one,
                &raw const ni,
                lu.as_ptr(),
                &raw const ni,
                &raw const anorm,
                &raw mut rcond,
                work_con.as_mut_ptr(),
                iwork_con.as_mut_ptr(),
                &raw mut info_con,
            );
        }
        LapackInfo::from_raw(info_con)
            .into_result("dgecon", "condition number estimation failed")?;
        if !rcond.is_finite() || rcond < f64::EPSILON {
            return Err(RookError::LapackBackend {
                routine: "dgecon",
                info: 1,
                detail: format!(
                    "system is computationally singular: reciprocal condition number = {rcond:e}"
                ),
            });
        }
        Ok((lu, ipiv))
    }

    /// Solves `coef %*% sol == rhs` via general `dgetrf_` + `dgecon_` (`1`-norm `rcond`) + `dgetrs_`.
    ///
    /// # Arguments
    /// * `coef` - Validated finite `n x n` [`DenseMatrix`].
    /// * `rhs` - Validated finite `n x nrhs` [`DenseMatrix`].
    /// * `ni` - Validated `i32` dimension `n`.
    /// * `nrhs` - Validated `i32` column count `rhs.cols`.
    ///
    /// # Returns
    /// Solution [`DenseMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] on exact/computational singularity or negative `INFO`.
    pub(super) fn solve_general_lu(
        &self,
        coef: &DenseMatrix,
        rhs: &DenseMatrix,
        ni: i32,
        nrhs: i32,
    ) -> RookResult<DenseMatrix> {
        let (lu, ipiv) = self.factor_and_check_rcond_lu(coef, ni)?;
        let mut sol = rhs.clone();
        if rhs.cols == 0 {
            return Ok(sol);
        }
        let trans_n = MatrixTranspose::NoTranspose.lapack_byte();
        let mut solve_info: i32 = 0;
        // SAFETY: `lu` (`n * n`), `ipiv` (`n`), and `sol.data` (`n * nrhs`, `ldb = n`) match validated extents.
        unsafe {
            (self.dgetrs)(
                &raw const trans_n,
                &raw const ni,
                &raw const nrhs,
                lu.as_ptr(),
                &raw const ni,
                ipiv.as_ptr(),
                sol.data.as_mut_ptr(),
                &raw const ni,
                &raw mut solve_info,
            );
        }
        LapackInfo::from_raw(solve_info).into_result("dgetrs", "triangular solve failed")?;
        Ok(sol)
    }
}

#[cfg(target_os = "macos")]
#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    /// `LAPACK` double-precision `LU` factorization with partial pivoting (`A = P * L * U`).
    ///
    /// # Arguments
    /// * `m` - Row count pointer.
    /// * `n` - Column count pointer.
    /// * `a` - Mutable column-major matrix buffer.
    /// * `lda` - Leading dimension of `a`.
    /// * `ipiv` - Output `1`-based pivot indices of length `min(m, n)`.
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// All pointers must be valid, properly aligned, and match `(m, n, lda)` extents.
    fn dgetrf_(
        m: *const i32,
        n: *const i32,
        a: *mut f64,
        lda: *const i32,
        ipiv: *mut i32,
        info: *mut i32,
    );

    /// `LAPACK` triangular linear system solve using `dgetrf_` `LU` factors.
    ///
    /// # Arguments
    /// * `trans` - Transpose flag byte pointer (`'N'` or `'T'`).
    /// * `n` - System order pointer.
    /// * `nrhs` - Right-hand-side column count pointer.
    /// * `a` - Factored `LU` buffer.
    /// * `lda` - Leading dimension of `a`.
    /// * `ipiv` - `1`-based pivot array from `dgetrf_`.
    /// * `b` - Right-hand-side / solution buffer (`n x nrhs`).
    /// * `ldb` - Leading dimension of `b`.
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// All pointers must reference initialized buffers matching `(n, nrhs, lda, ldb)`.
    fn dgetrs_(
        trans: *const i8,
        n: *const i32,
        nrhs: *const i32,
        a: *const f64,
        lda: *const i32,
        ipiv: *const i32,
        b: *mut f64,
        ldb: *const i32,
        info: *mut i32,
    );

    /// `LAPACK` reciprocal 1-norm condition number estimator from `LU` factors.
    ///
    /// # Arguments
    /// * `norm` - Norm selector (`'1'` or `'I'`).
    /// * `n` - Matrix order pointer.
    /// * `a` - Factored `LU` buffer.
    /// * `lda` - Leading dimension of `a`.
    /// * `anorm` - Pre-factored matrix norm pointer.
    /// * `rcond` - Output reciprocal condition number pointer.
    /// * `work` - Scratch `f64` buffer of length `4 * n`.
    /// * `iwork` - Scratch `i32` buffer of length `n`.
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// All pointers must reference valid buffers of their documented `LAPACK` lengths.
    fn dgecon_(
        norm: *const i8,
        n: *const i32,
        a: *const f64,
        lda: *const i32,
        anorm: *const f64,
        rcond: *mut f64,
        work: *mut f64,
        iwork: *mut i32,
        info: *mut i32,
    );

    /// `LAPACK` symmetric positive-definite Cholesky factorization (`A = U^T * U` or `L * L^T`).
    ///
    /// # Arguments
    /// * `uplo` - Triangle selector (`'U'` or `'L'`).
    /// * `n` - Matrix order pointer.
    /// * `a` - Mutable `n x n` matrix buffer.
    /// * `lda` - Leading dimension of `a`.
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// `a` must reference at least `lda * n` initialized `f64` elements.
    fn dpotrf_(uplo: *const i8, n: *const i32, a: *mut f64, lda: *const i32, info: *mut i32);

    /// `LAPACK` unpivoted Householder `QR` factorization (`A = Q * R`).
    ///
    /// # Arguments
    /// * `m` - Row count pointer.
    /// * `n` - Column count pointer.
    /// * `a` - Mutable `m x n` matrix buffer.
    /// * `lda` - Leading dimension of `a`.
    /// * `tau` - Output reflector scalar array of length `min(m, n)`.
    /// * `work` - Scratch workspace buffer.
    /// * `lwork` - Workspace length pointer (`-1` for query).
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// Buffers must match `(m, n, lda, lwork)` extents.
    fn dgeqrf_(
        m: *const i32,
        n: *const i32,
        a: *mut f64,
        lda: *const i32,
        tau: *mut f64,
        work: *mut f64,
        lwork: *const i32,
        info: *mut i32,
    );

    /// `LAPACK` column-pivoted Level-3 `BLAS` Householder `QR` factorization (`A * P = Q * R`).
    ///
    /// # Arguments
    /// * `m` - Row count pointer.
    /// * `n` - Column count pointer.
    /// * `a` - Mutable `m x n` matrix buffer.
    /// * `lda` - Leading dimension of `a`.
    /// * `jpvt` - In/out `1`-based column pivot array of length `n`.
    /// * `tau` - Output reflector scalar array of length `min(m, n)`.
    /// * `work` - Scratch workspace buffer.
    /// * `lwork` - Workspace length pointer (`-1` for query).
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// Buffers must match `(m, n, lda, lwork)` extents.
    fn dgeqp3_(
        m: *const i32,
        n: *const i32,
        a: *mut f64,
        lda: *const i32,
        jpvt: *mut i32,
        tau: *mut f64,
        work: *mut f64,
        lwork: *const i32,
        info: *mut i32,
    );

    /// `LAPACK` orthogonal factor `Q` generator from `dgeqrf_` / `dgeqp3_` reflectors.
    ///
    /// # Arguments
    /// * `m` - Row count pointer.
    /// * `n` - Column count pointer (`<= m`).
    /// * `k` - Elementary reflector count pointer (`<= n`).
    /// * `a` - In/out reflector / orthogonal `Q` buffer (`m x n`).
    /// * `lda` - Leading dimension of `a`.
    /// * `tau` - Reflector scalar array of length `k`.
    /// * `work` - Scratch workspace buffer.
    /// * `lwork` - Workspace length pointer (`-1` for query).
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// Buffers must match `(m, n, k, lda, lwork)` extents.
    fn dorgqr_(
        m: *const i32,
        n: *const i32,
        k: *const i32,
        a: *mut f64,
        lda: *const i32,
        tau: *const f64,
        work: *mut f64,
        lwork: *const i32,
        info: *mut i32,
    );

    /// `LAPACK` divide-and-conquer real symmetric eigensolver (`A = V * diag(w) * V^T`).
    ///
    /// # Arguments
    /// * `jobz` - Mode byte (`'V'` for vectors, `'N'` for values only).
    /// * `uplo` - Triangle byte (`'U'` or `'L'`).
    /// * `n` - Matrix order pointer.
    /// * `a` - In/out symmetric matrix / eigenvector buffer (`n x n`).
    /// * `lda` - Leading dimension of `a`.
    /// * `w` - Output ascending eigenvalues array of length `n`.
    /// * `work` - Scratch `f64` workspace buffer.
    /// * `lwork` - `f64` workspace length pointer (`-1` for query).
    /// * `iwork` - Scratch `i32` workspace buffer.
    /// * `liwork` - `i32` workspace length pointer (`-1` for query).
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// Buffers must match `(n, lda, lwork, liwork)` extents.
    fn dsyevd_(
        jobz: *const i8,
        uplo: *const i8,
        n: *const i32,
        a: *mut f64,
        lda: *const i32,
        w: *mut f64,
        work: *mut f64,
        lwork: *const i32,
        iwork: *mut i32,
        liwork: *const i32,
        info: *mut i32,
    );

    /// `LAPACK` divide-and-conquer Singular Value Decomposition (`A = U * diag(s) * V^T`).
    ///
    /// # Arguments
    /// * `jobz` - Mode byte (`'S'` for thin `SVD`).
    /// * `m` - Row count pointer.
    /// * `n` - Column count pointer.
    /// * `a` - Working `m x n` matrix buffer (destroyed on exit).
    /// * `lda` - Leading dimension of `a`.
    /// * `s` - Output descending singular values of length `min(m, n)`.
    /// * `u` - Output left singular vectors (`m x min(m, n)`).
    /// * `ldu` - Leading dimension of `u`.
    /// * `vt` - Output transposed right singular vectors (`min(m, n) x n`).
    /// * `ldvt` - Leading dimension of `vt`.
    /// * `work` - Scratch `f64` workspace buffer.
    /// * `lwork` - Workspace length pointer (`-1` for query).
    /// * `iwork` - Scratch `i32` buffer of length `8 * min(m, n)`.
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// Buffers must match `(m, n, lda, ldu, ldvt, lwork)` extents.
    fn dgesdd_(
        jobz: *const i8,
        m: *const i32,
        n: *const i32,
        a: *mut f64,
        lda: *const i32,
        s: *mut f64,
        u: *mut f64,
        ldu: *const i32,
        vt: *mut f64,
        ldvt: *const i32,
        work: *mut f64,
        lwork: *const i32,
        iwork: *mut i32,
        info: *mut i32,
    );

    /// `LAPACK` QR-iteration Singular Value Decomposition fallback (`A = U * diag(s) * V^T`).
    ///
    /// # Arguments
    /// * `jobu` - Left vector mode (`'S'`).
    /// * `jobvt` - Right vector mode (`'S'`).
    /// * `m` - Row count pointer.
    /// * `n` - Column count pointer.
    /// * `a` - Working `m x n` matrix buffer (destroyed on exit).
    /// * `lda` - Leading dimension of `a`.
    /// * `s` - Output descending singular values of length `min(m, n)`.
    /// * `u` - Output left singular vectors (`m x min(m, n)`).
    /// * `ldu` - Leading dimension of `u`.
    /// * `vt` - Output transposed right singular vectors (`min(m, n) x n`).
    /// * `ldvt` - Leading dimension of `vt`.
    /// * `work` - Scratch `f64` workspace buffer.
    /// * `lwork` - Workspace length pointer (`-1` for query).
    /// * `info` - Output `INFO` status pointer.
    ///
    /// # Safety
    /// Buffers must match `(m, n, lda, ldu, ldvt, lwork)` extents.
    fn dgesvd_(
        jobu: *const i8,
        jobvt: *const i8,
        m: *const i32,
        n: *const i32,
        a: *mut f64,
        lda: *const i32,
        s: *mut f64,
        u: *mut f64,
        ldu: *const i32,
        vt: *mut f64,
        ldvt: *const i32,
        work: *mut f64,
        lwork: *const i32,
        info: *mut i32,
    );
}

#[cfg(target_os = "macos")]
impl ExternalLapackProvider {
    /// Constructs Apple `Accelerate` `CLAPACK` provider on `macOS`.
    ///
    /// # Returns
    /// Host `Accelerate`-backed [`ExternalLapackProvider`].
    #[must_use]
    pub const fn accelerate() -> Self {
        Self {
            dgetrf: dgetrf_,
            dgetrs: dgetrs_,
            dgecon: dgecon_,
            dpotrf: dpotrf_,
            dgeqrf: dgeqrf_,
            dgeqp3: dgeqp3_,
            dorgqr: dorgqr_,
            dsyevd: dsyevd_,
            dgesdd: dgesdd_,
            dgesvd: dgesvd_,
        }
    }
}

/// Returns the active host [`LapackBackend`] (`Accelerate` on `macOS`, [`CleanRoomBlockedLapack`] elsewhere).
///
/// # Returns
/// Static reference to the default host [`LapackBackend`].
#[must_use]
pub fn default_lapack_backend() -> &'static dyn LapackBackend {
    #[cfg(target_os = "macos")]
    {
        static ACCEL: ExternalLapackProvider = ExternalLapackProvider::accelerate();
        &ACCEL
    }

    #[cfg(not(target_os = "macos"))]
    {
        static CLEAN: CleanRoomBlockedLapack = CleanRoomBlockedLapack;
        &CLEAN
    }
}
