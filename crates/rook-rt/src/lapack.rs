// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal `LapackBackend` port and vendor `CLAPACK` bindings (`rook-rt::lapack`).
//!
//! Binds Apple's `Accelerate` framework (`dgetrf_`, `dgetrs_`, `dgecon_`, `dpotrf_`, `dgeqrf_`,
//! `dgeqp3_`, `dorgqr_`, `dsyevd_`, `dgesdd_`, `dgesvd_`) on `macOS` and exposes
//! [`ExternalLapackProvider`] + [`CleanRoomBlockedLapack`] so every `INFO < 0`, `INFO > 0`,
//! `rcond` singularity, workspace query, and `dgesdd` -> `dgesvd` fallback path is 100%
//! deterministically unit-tested without dead platform branches.

use crate::blocked_linalg::{
    clean_room_blocked_chol, clean_room_blocked_lu, clean_room_blocked_qr,
    clean_room_blocked_solve, clean_room_blocked_svd, clean_room_orgqr_blocked,
};
use crate::linalg::{DenseMatrix, EigenSymmetric, SvdDecomposition, eigen_symmetric_jacobi};
use rook_core::fast_contract_fma_f64;
use rook_error::{RookError, RookResult};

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

/// Strongly-typed matrix transpose selector replacing raw `bool` / `i32` / `char` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MatrixTranspose {
    /// Non-transposed operand (`op(A) = A`, `'N'`, `CblasNoTrans = 111`).
    NoTranspose,
    /// Transposed operand (`op(A) = A^T`, `'T'`, `CblasTrans = 112`).
    Transpose,
}

impl MatrixTranspose {
    /// Converts a boolean `transposed` flag into a [`MatrixTranspose`].
    ///
    /// # Arguments
    /// * `transposed` - `true` for [`Self::Transpose`], `false` for [`Self::NoTranspose`].
    ///
    /// # Returns
    /// Corresponding [`MatrixTranspose`].
    #[must_use]
    pub const fn from_bool(transposed: bool) -> Self {
        if transposed {
            Self::Transpose
        } else {
            Self::NoTranspose
        }
    }

    /// Returns `true` when `self` is [`Self::Transpose`].
    ///
    /// # Returns
    /// `true` if transposed.
    #[must_use]
    pub const fn is_transposed(self) -> bool {
        matches!(self, Self::Transpose)
    }

    /// Returns the `CBLAS` integer constant (`111` or `112`).
    ///
    /// # Returns
    /// `CBLAS_NO_TRANS` (`111`) or `CBLAS_TRANS` (`112`).
    #[must_use]
    pub const fn cblas_code(self) -> i32 {
        match self {
            Self::NoTranspose => 111,
            Self::Transpose => 112,
        }
    }

    /// Returns the Fortran `LAPACK` single-character ASCII byte (`'N'` = `78`, `'T'` = `84`).
    ///
    /// # Returns
    /// Signed ASCII character byte for `LAPACK` `TRANS` arguments.
    #[must_use]
    pub const fn lapack_byte(self) -> i8 {
        match self {
            Self::NoTranspose => 78,
            Self::Transpose => 84,
        }
    }
}

/// Strongly-typed triangular matrix selector (`'U'` vs `'L'`) for `LAPACK` routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriangularPart {
    /// Upper triangle (`'U'` = `85`).
    Upper,
    /// Lower triangle (`'L'` = `76`).
    Lower,
}

impl TriangularPart {
    /// Returns `true` when `self` is [`Self::Upper`].
    ///
    /// # Returns
    /// `true` for upper triangle.
    #[must_use]
    pub const fn is_upper(self) -> bool {
        matches!(self, Self::Upper)
    }

    /// Returns the Fortran `LAPACK` single-character ASCII byte (`'U'` = `85`, `'L'` = `76`).
    ///
    /// # Returns
    /// Signed ASCII character byte for `LAPACK` `UPLO` arguments.
    #[must_use]
    pub const fn lapack_byte(self) -> i8 {
        match self {
            Self::Upper => 85,
            Self::Lower => 76,
        }
    }
}

/// Strongly-typed Fortran `LAPACK` `INFO` status wrapper.
///
/// Encodes `0` for success, `< 0` for an illegal argument, and `> 0` for numerical failure.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LapackInfo(
    /// Raw signed Fortran `INFO` status integer.
    i32,
);

impl LapackInfo {
    /// Successful `LAPACK` return code (`INFO == 0`).
    pub const SUCCESS: Self = Self(0);

    /// Wraps a raw `i32` Fortran `INFO` code.
    ///
    /// # Arguments
    /// * `raw` - Raw `INFO` output written by `LAPACK`.
    ///
    /// # Returns
    /// Typed [`LapackInfo`].
    #[must_use]
    pub const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    /// Returns the underlying `i32` `INFO` code.
    ///
    /// # Returns
    /// Raw signed `INFO` integer.
    #[must_use]
    pub const fn raw(self) -> i32 {
        self.0
    }

    /// Returns `true` when `INFO == 0`.
    ///
    /// # Returns
    /// `true` on success.
    #[must_use]
    pub const fn is_ok(self) -> bool {
        self.0 == 0
    }

    /// Returns `Some(param_idx)` (`1`-based) when `INFO < 0` indicates an illegal parameter.
    ///
    /// # Returns
    /// `Some(u32)` when `INFO < 0`, else `None`.
    #[must_use]
    pub const fn illegal_arg_index(self) -> Option<u32> {
        if self.0 < 0 {
            Some(self.0.unsigned_abs())
        } else {
            None
        }
    }

    /// Returns `Some(code)` when `INFO > 0` indicates a singular factor, non-SPD minor, or non-convergence.
    ///
    /// # Returns
    /// `Some(u32)` when `INFO > 0`, else `None`.
    #[must_use]
    pub fn positive_code(self) -> Option<u32> {
        if self.0 > 0 {
            u32::try_from(self.0).ok()
        } else {
            None
        }
    }

    /// Converts `self` into `RookResult<()>`, mapping `< 0` and `> 0` codes to [`RookError::LapackBackend`].
    ///
    /// # Arguments
    /// * `routine` - `LAPACK` routine identifier.
    /// * `positive_detail` - Numerical failure description used when `INFO > 0`.
    ///
    /// # Returns
    /// `Ok(())` when `INFO == 0`.
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] when `INFO != 0`.
    pub fn into_result(self, routine: &'static str, positive_detail: &str) -> RookResult<()> {
        if let Some(arg_idx) = self.illegal_arg_index() {
            return Err(RookError::LapackBackend {
                routine,
                info: self.0,
                detail: format!("illegal value for parameter {arg_idx}"),
            });
        }
        if self.0 > 0 {
            return Err(RookError::LapackBackend {
                routine,
                info: self.0,
                detail: positive_detail.to_owned(),
            });
        }
        Ok(())
    }
}

/// Compact lazy Householder `QR` representation matching R's `"qr"` S3 list layout.
#[derive(Debug, Clone, PartialEq)]
pub struct CompactQr {
    /// Original row count `m`.
    pub rows: usize,
    /// Original column count `n`.
    pub cols: usize,
    /// Numerical column rank (`|R[i, i]| > 1e-10`).
    pub rank: usize,
    /// Packed `m x n` matrix holding `R` on/above the diagonal and scaled Householder tails strictly below.
    pub qr_packed: DenseMatrix,
    /// Reflector scalar factors `tau` of length `min(m, n)`.
    pub qraux: Vec<f64>,
    /// `1`-based column pivot indices (`1..=n` for unpivoted `dgeqrf_`).
    pub pivot: Vec<i32>,
}

impl CompactQr {
    /// Extracts the upper-triangular `min(m, n) x n` factor `R` (`qr.R(qf)`) without touching `Q`.
    ///
    /// # Returns
    /// Upper-triangular `min(m, n) x n` [`DenseMatrix`].
    #[must_use]
    pub fn extract_r(&self) -> DenseMatrix {
        let k = self.rows.min(self.cols);
        let mut r_mat = DenseMatrix::zeros(k, self.cols);
        for c in 0..self.cols {
            let row_lim = c.saturating_add(1).min(k);
            for r in 0..row_lim {
                r_mat.set(r, c, self.qr_packed.get(r, c));
            }
        }
        r_mat
    }
}

/// Foreign `extern "C"` `dgetrf_` entrypoint type.
pub type DgetrfFn = unsafe extern "C" fn(
    m: *const i32,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    ipiv: *mut i32,
    info: *mut i32,
);

/// Foreign `extern "C"` `dgetrs_` entrypoint type.
pub type DgetrsFn = unsafe extern "C" fn(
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

/// Foreign `extern "C"` `dgecon_` entrypoint type.
pub type DgeconFn = unsafe extern "C" fn(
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

/// Foreign `extern "C"` `dpotrf_` entrypoint type.
pub type DpotrfFn = unsafe extern "C" fn(
    uplo: *const i8,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    info: *mut i32,
);

/// Foreign `extern "C"` `dgeqrf_` entrypoint type.
pub type DgeqrfFn = unsafe extern "C" fn(
    m: *const i32,
    n: *const i32,
    a: *mut f64,
    lda: *const i32,
    tau: *mut f64,
    work: *mut f64,
    lwork: *const i32,
    info: *mut i32,
);

/// Foreign `extern "C"` `dgeqp3_` entrypoint type.
pub type Dgeqp3Fn = unsafe extern "C" fn(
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

/// Foreign `extern "C"` `dorgqr_` entrypoint type.
pub type DorgqrFn = unsafe extern "C" fn(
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

/// Foreign `extern "C"` `dsyevd_` entrypoint type.
pub type DsyevdFn = unsafe extern "C" fn(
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

/// Foreign `extern "C"` `dgesdd_` entrypoint type.
pub type DgesddFn = unsafe extern "C" fn(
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

/// Foreign `extern "C"` `dgesvd_` entrypoint type.
pub type DgesvdFn = unsafe extern "C" fn(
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

/// Hexagonal port abstracting vendor `LAPACK` (`Accelerate`, `OpenBLAS`, `oneMKL`) and
/// blocked pure-Rust fallback decompositions.
pub trait LapackBackend {
    /// Solves `coef %*% sol == rhs` (`solve(coef, rhs)`).
    ///
    /// # Arguments
    /// * `coef` - Square `n x n` coefficient [`DenseMatrix`].
    /// * `rhs` - Right-hand side `n x nrhs` [`DenseMatrix`].
    ///
    /// # Returns
    /// Solution [`DenseMatrix`] (`n x nrhs`).
    ///
    /// # Errors
    /// Returns [`RookError`] on non-square/empty inputs, non-finite values, or singular matrices.
    fn solve_linear(&self, coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix>;

    /// Evaluates determinant `det(mat)` (`0.0` when singular).
    ///
    /// # Arguments
    /// * `mat` - Square `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Determinant scalar `f64`.
    ///
    /// # Errors
    /// Returns [`RookError`] on non-square/empty or non-finite inputs.
    fn lu_det(&self, mat: &DenseMatrix) -> RookResult<f64>;

    /// Computes upper-triangular Cholesky factor `R` (`t(R) %*% R == mat`).
    ///
    /// # Arguments
    /// * `mat` - Symmetric positive-definite `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Upper-triangular [`DenseMatrix`] `R`.
    ///
    /// # Errors
    /// Returns [`RookError`] on non-square, non-finite, or non-SPD inputs.
    fn cholesky_upper(&self, mat: &DenseMatrix) -> RookResult<DenseMatrix>;

    /// Computes compact unpivoted Householder `QR` factorization (`dgeqrf`).
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`] without materializing `Q`.
    ///
    /// # Errors
    /// Returns [`RookError`] on empty or non-finite inputs.
    fn qr_compact(&self, mat: &DenseMatrix) -> RookResult<CompactQr>;

    /// Computes column-pivoted Householder `QR` factorization (`dgeqp3`).
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`] with `1`-based column permutation `pivot`.
    ///
    /// # Errors
    /// Returns [`RookError`] on empty or non-finite inputs.
    fn qr_pivoted(&self, mat: &DenseMatrix) -> RookResult<CompactQr>;

    /// Materializes thin `m x min(m, n)` orthogonal factor `Q` (`dorgqr`) from `compact`.
    ///
    /// # Arguments
    /// * `compact` - Packed [`CompactQr`] factorization.
    ///
    /// # Returns
    /// Orthogonal `m x min(m, n)` [`DenseMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError`] on malformed [`CompactQr`] dimensions or `LAPACK` failure.
    fn qr_materialize_q(&self, compact: &CompactQr) -> RookResult<DenseMatrix>;

    /// Computes real symmetric eigendecomposition (`eigen(mat, symmetric = TRUE)`), sorted descending.
    ///
    /// # Arguments
    /// * `mat` - Square symmetric `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`EigenSymmetric`] with descending `values` and orthonormal `vectors`.
    ///
    /// # Errors
    /// Returns [`RookError`] on non-square/empty, non-finite, or non-convergent inputs.
    fn eigen_symmetric(&self, mat: &DenseMatrix) -> RookResult<EigenSymmetric>;

    /// Computes thin Singular Value Decomposition (`svd(mat)`), falling back from `dgesdd` to `dgesvd` on `INFO > 0`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`] (`mat == u %*% diag(d) %*% t(v)`).
    ///
    /// # Errors
    /// Returns [`RookError`] on empty, non-finite, or non-convergent inputs.
    fn svd_thin(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition>;
}

/// Validates that `dim` fits inside a signed 32-bit Fortran `LAPACK` integer.
///
/// # Arguments
/// * `dim` - Matrix extent in `usize`.
/// * `routine` - Calling `LAPACK` routine name.
///
/// # Returns
/// Validated `i32` dimension.
///
/// # Errors
/// Returns [`RookError::LapackBackend`] if `dim > i32::MAX`.
pub fn checked_lapack_i32(dim: usize, routine: &'static str) -> RookResult<i32> {
    i32::try_from(dim).map_err(|_| RookError::LapackBackend {
        routine,
        info: -1,
        detail: format!("dimension {dim} exceeds LP64 32-bit LAPACK integer limit"),
    })
}

/// Converts a `LAPACK` `lwork = -1` workspace query float `queried` into a bounded `(usize, i32)` pair.
///
/// # Arguments
/// * `queried` - Optimal workspace size written to `work[0]` by `LAPACK`.
/// * `min_len` - Minimum safe workspace length required by the `LAPACK` specification.
///
/// # Returns
/// Validated `(alloc_len, lwork_i32)` pair (`>= min_len`).
#[must_use]
pub fn parse_lapack_lwork(queried: f64, min_len: usize) -> (usize, i32) {
    let floor_min = min_len.max(1);
    let parsed = if queried.is_finite() && queried >= 1.0 {
        format!("{:.0}", queried.ceil())
            .parse::<usize>()
            .unwrap_or(floor_min)
            .max(floor_min)
    } else {
        floor_min
    };
    let clamped_i32 = i32::try_from(parsed).unwrap_or(i32::MAX);
    let final_len = usize::try_from(clamped_i32).unwrap_or(floor_min);
    (final_len, clamped_i32)
}

/// Computes the matrix 1-norm (`max_j sum_i |A[i, j]|`) of `mat`.
///
/// # Arguments
/// * `mat` - Input [`DenseMatrix`].
///
/// # Returns
/// Maximum column absolute sum.
#[must_use]
fn matrix_one_norm(mat: &DenseMatrix) -> f64 {
    let mut best = 0.0_f64;
    for c in 0..mat.cols {
        let off = c.saturating_mul(mat.rows);
        let mut col_sum = 0.0_f64;
        for r in 0..mat.rows {
            col_sum += mat
                .data
                .get(off.saturating_add(r))
                .copied()
                .unwrap_or(0.0)
                .abs();
        }
        best = best.max(col_sum);
    }
    best
}

/// Returns `true` when square matrix `mat` is exactly symmetric (`mat[r, c] == mat[c, r]`) with positive diagonal.
///
/// # Arguments
/// * `mat` - Square `n x n` [`DenseMatrix`].
///
/// # Returns
/// `true` when symmetric with strictly positive diagonal entries.
#[must_use]
fn is_spd_candidate(mat: &DenseMatrix) -> bool {
    let n = mat.rows;
    for c in 0..n {
        if mat.get(c, c) <= 0.0 {
            return false;
        }
        for r in 0..c {
            if (mat.get(r, c) - mat.get(c, r)).abs() > 0.0 {
                return false;
            }
        }
    }
    true
}

/// Solves `R^T * R * X = B` given upper-triangular Cholesky factor `r_fac` (`n x n`).
///
/// # Arguments
/// * `r_fac` - Upper-triangular Cholesky factor.
/// * `rhs` - Right-hand side `n x nrhs` matrix.
///
/// # Returns
/// Solution `n x nrhs` [`DenseMatrix`].
#[must_use]
fn solve_from_upper_chol(r_fac: &DenseMatrix, rhs: &DenseMatrix) -> DenseMatrix {
    let n = r_fac.rows;
    let mut sol = rhs.clone();
    for col in 0..rhs.cols {
        for i in 0..n {
            let mut sum = sol.get(i, col);
            for k in 0..i {
                sum = fast_contract_fma_f64(r_fac.get(k, i), -sol.get(k, col), sum);
            }
            sol.set(i, col, sum / r_fac.get(i, i));
        }
        for rev in 0..n {
            let i = n.saturating_sub(1).saturating_sub(rev);
            let mut sum = sol.get(i, col);
            for k in i.saturating_add(1)..n {
                sum = fast_contract_fma_f64(r_fac.get(i, k), -sol.get(k, col), sum);
            }
            sol.set(i, col, sum / r_fac.get(i, i));
        }
    }
    sol
}

/// Configurable external `LAPACK` provider wrapping validated Fortran/`CLAPACK` entrypoints.
#[derive(Clone, Copy)]
pub struct ExternalLapackProvider {
    /// `dgetrf_` entrypoint.
    pub dgetrf: DgetrfFn,
    /// `dgetrs_` entrypoint.
    pub dgetrs: DgetrsFn,
    /// `dgecon_` entrypoint.
    pub dgecon: DgeconFn,
    /// `dpotrf_` entrypoint.
    pub dpotrf: DpotrfFn,
    /// `dgeqrf_` entrypoint.
    pub dgeqrf: DgeqrfFn,
    /// `dgeqp3_` entrypoint.
    pub dgeqp3: Dgeqp3Fn,
    /// `dorgqr_` entrypoint.
    pub dorgqr: DorgqrFn,
    /// `dsyevd_` entrypoint.
    pub dsyevd: DsyevdFn,
    /// `dgesdd_` entrypoint.
    pub dgesdd: DgesddFn,
    /// `dgesvd_` fallback entrypoint.
    pub dgesvd: DgesvdFn,
}

impl core::fmt::Debug for ExternalLapackProvider {
    /// Formats a non-exhaustive debug descriptor for [`ExternalLapackProvider`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ExternalLapackProvider")
            .finish_non_exhaustive()
    }
}

impl ExternalLapackProvider {
    /// Constructs Apple `Accelerate` `CLAPACK` provider on `macOS`.
    ///
    /// # Returns
    /// Host `Accelerate`-backed [`ExternalLapackProvider`].
    #[cfg(target_os = "macos")]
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
    fn solve_general_lu(
        &self,
        coef: &DenseMatrix,
        rhs: &DenseMatrix,
        ni: i32,
        nrhs: i32,
    ) -> RookResult<DenseMatrix> {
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

    /// Executes thin `SVD` via `self.dgesvd` (`QR` iteration fallback when `dgesdd_` reports `INFO > 0`).
    ///
    /// # Arguments
    /// * `mat` - Validated finite non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`].
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] if `dgesvd` workspace query or factorization fails.
    fn svd_via_dgesvd(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition> {
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let ki = i32::try_from(k).unwrap_or(i32::MAX);
        let job_s: i8 = 83;
        let mut a_work = mat.data.clone();
        let mut s_vals = vec![0.0_f64; k];
        let mut u_mat = DenseMatrix::zeros(m, k);
        let mut vt_mat = DenseMatrix::zeros(k, n);
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: All pointers reference valid local buffers matching `(m, n, k)` extents; `lwork = -1` only writes `q_work`.
        unsafe {
            (self.dgesvd)(
                &raw const job_s,
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgesvd", "workspace query failed")?;
        let min_lw = k
            .saturating_mul(5)
            .max(k.saturating_mul(3).saturating_add(m.max(n)))
            .max(1);
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, min_lw);
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `a_work` (`m*n`), `s_vals` (`k`), `u_mat` (`m*k`), `vt_mat` (`k*n`), and `work` (`lw_len`) match validated extents.
        unsafe {
            (self.dgesvd)(
                &raw const job_s,
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dgesvd", "SVD QR iteration failed to converge")?;
        Ok(SvdDecomposition {
            d: s_vals,
            u: u_mat,
            v: vt_mat.transpose(),
        })
    }
}

impl LapackBackend for ExternalLapackProvider {
    /// Solves `coef %*% sol == rhs` via fast `dpotrf_` Cholesky when SPD or `dgetrf_` + `dgecon_` + `dgetrs_`.
    ///
    /// # Arguments
    /// * `coef` - Square `n x n` coefficient [`DenseMatrix`].
    /// * `rhs` - Right-hand side `n x nrhs` [`DenseMatrix`].
    ///
    /// # Returns
    /// Solution [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-conformable, non-finite, or singular [`RookError`].
    fn solve_linear(&self, coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        let n = coef.ensure_nonempty_square("solve")?;
        if rhs.rows != n {
            return Err(RookError::Runtime {
                message: "non-conformable arguments in 'solve'".to_owned(),
                span: None,
            });
        }
        coef.ensure_all_finite("solve")?;
        rhs.ensure_all_finite("solve")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let nrhs = i32::try_from(rhs.cols).unwrap_or(i32::MAX);

        if is_spd_candidate(coef)
            && let Ok(r_chol) = self.cholesky_upper(coef)
        {
            let min_diag = (0..n).fold(f64::INFINITY, |acc, i| acc.min(r_chol.get(i, i)));
            let max_diag = (0..n).fold(0.0_f64, |acc, i| acc.max(r_chol.get(i, i)));
            if max_diag > 0.0 && min_diag / max_diag > 1e-8 {
                return Ok(solve_from_upper_chol(&r_chol, rhs));
            }
        }
        self.solve_general_lu(coef, rhs, ni, nrhs)
    }

    /// Evaluates determinant `det(mat)` via `dgetrf_`.
    ///
    /// # Arguments
    /// * `mat` - Square `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Determinant scalar (`0.0` when singular).
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or negative `INFO` [`RookError`].
    fn lu_det(&self, mat: &DenseMatrix) -> RookResult<f64> {
        let n = mat.ensure_nonempty_square("det")?;
        mat.ensure_all_finite("det")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut lu = mat.clone();
        let mut ipiv = vec![0_i32; n];
        let mut info: i32 = 0;
        // SAFETY: `lu.data` has `n * n` elements and `ipiv` has `n` elements.
        unsafe {
            (self.dgetrf)(
                &raw const ni,
                &raw const ni,
                lu.data.as_mut_ptr(),
                &raw const ni,
                ipiv.as_mut_ptr(),
                &raw mut info,
            );
        }
        let li = LapackInfo::from_raw(info);
        if li.positive_code().is_some() {
            return Ok(0.0);
        }
        li.into_result("dgetrf", "singular matrix")?;
        let mut det_val = 1.0_f64;
        for (idx, &piv_1based) in ipiv.iter().enumerate() {
            let expected = i32::try_from(idx.saturating_add(1)).unwrap_or(0);
            if piv_1based != expected {
                det_val = -det_val;
            }
            det_val *= lu.get(idx, idx);
        }
        Ok(det_val)
    }

    /// Computes upper-triangular Cholesky factor `R` via `dpotrf_`.
    ///
    /// # Arguments
    /// * `mat` - Symmetric positive-definite `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Upper-triangular [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or non-SPD [`RookError`].
    fn cholesky_upper(&self, mat: &DenseMatrix) -> RookResult<DenseMatrix> {
        let n = mat.ensure_nonempty_square("chol")?;
        mat.ensure_all_finite("chol")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let uplo = TriangularPart::Upper.lapack_byte();
        let mut r_mat = mat.clone();
        let mut info: i32 = 0;
        // SAFETY: `r_mat.data` has `n * n` finite `f64` elements (`lda = n`).
        unsafe {
            (self.dpotrf)(
                &raw const uplo,
                &raw const ni,
                r_mat.data.as_mut_ptr(),
                &raw const ni,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info)
            .into_result("dpotrf", "the leading minor is not positive definite")?;
        for c in 0..n {
            for r in c.saturating_add(1)..n {
                r_mat.set(r, c, 0.0);
            }
        }
        Ok(r_mat)
    }

    /// Computes unpivoted Householder `QR` factorization via `dgeqrf_`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`].
    ///
    /// # Errors
    /// Propagates empty, non-finite, or `LAPACK` failure [`RookError`].
    fn qr_compact(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        if mat.rows == 0 || mat.cols == 0 {
            return Err(RookError::Runtime {
                message: "'qr' requires non-empty matrix".to_owned(),
                span: None,
            });
        }
        mat.ensure_all_finite("qr")?;
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut qr_packed = mat.clone();
        let mut qraux = vec![0.0_f64; k];
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dgeqrf)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                qraux.as_mut_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgeqrf", "workspace query failed")?;
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, n.max(1));
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `qr_packed` (`m*n`), `qraux` (`k`), and `work` (`lw_len >= n`) match `(mi, ni)`.
        unsafe {
            (self.dgeqrf)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                qraux.as_mut_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dgeqrf", "QR factorization failed")?;
        let mut rank: usize = 0;
        for i in 0..k {
            if qr_packed.get(i, i).abs() > 1e-10 {
                rank = rank.saturating_add(1);
            }
        }
        let pivot = (1..=n)
            .map(|j| i32::try_from(j).unwrap_or(i32::MAX))
            .collect();
        Ok(CompactQr {
            rows: m,
            cols: n,
            rank,
            qr_packed,
            qraux,
            pivot,
        })
    }

    /// Computes column-pivoted Householder `QR` factorization via `dgeqp3_`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`] with `jpvt` `1`-based column pivots.
    ///
    /// # Errors
    /// Propagates empty, non-finite, or `LAPACK` failure [`RookError`].
    fn qr_pivoted(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        if mat.rows == 0 || mat.cols == 0 {
            return Err(RookError::Runtime {
                message: "'qr' requires non-empty matrix".to_owned(),
                span: None,
            });
        }
        mat.ensure_all_finite("qr")?;
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut qr_packed = mat.clone();
        let mut jpvt = vec![0_i32; n];
        let mut qraux = vec![0.0_f64; k];
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dgeqp3)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                jpvt.as_mut_ptr(),
                qraux.as_mut_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgeqp3", "workspace query failed")?;
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, n.saturating_mul(3).saturating_add(1));
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `qr_packed` (`m*n`), `jpvt` (`n`), `qraux` (`k`), and `work` (`lw_len`) match `(mi, ni)`.
        unsafe {
            (self.dgeqp3)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                jpvt.as_mut_ptr(),
                qraux.as_mut_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dgeqp3", "pivoted QR factorization failed")?;
        let mut rank: usize = 0;
        for i in 0..k {
            if qr_packed.get(i, i).abs() > 1e-10 {
                rank = rank.saturating_add(1);
            }
        }
        Ok(CompactQr {
            rows: m,
            cols: n,
            rank,
            qr_packed,
            qraux,
            pivot: jpvt,
        })
    }

    /// Materializes thin `m x min(m, n)` orthogonal factor `Q` via `dorgqr_`.
    ///
    /// # Arguments
    /// * `compact` - Packed [`CompactQr`] factorization.
    ///
    /// # Returns
    /// Orthogonal `m x min(m, n)` [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates malformed `compact` or `LAPACK` failure [`RookError`].
    fn qr_materialize_q(&self, compact: &CompactQr) -> RookResult<DenseMatrix> {
        let m = compact.rows;
        let n = compact.cols;
        let k = m.min(n);
        if m == 0
            || n == 0
            || compact.qr_packed.rows != m
            || compact.qr_packed.cols != n
            || compact.qraux.len() < k
        {
            return Err(RookError::Runtime {
                message: "malformed QR object".to_owned(),
                span: None,
            });
        }
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ki = i32::try_from(k).unwrap_or(i32::MAX);
        let mut q_mat = DenseMatrix::zeros(m, k);
        for c in 0..k {
            for r in 0..m {
                q_mat.set(r, c, compact.qr_packed.get(r, c));
            }
        }
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dorgqr)(
                &raw const mi,
                &raw const ki,
                &raw const ki,
                q_mat.data.as_mut_ptr(),
                &raw const mi,
                compact.qraux.as_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dorgqr", "workspace query failed")?;
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, k.max(1));
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `q_mat` (`m * k`, `lda = m`), `qraux` (`>= k`), and `work` (`lw_len >= k`) match `(mi, ki)`.
        unsafe {
            (self.dorgqr)(
                &raw const mi,
                &raw const ki,
                &raw const ki,
                q_mat.data.as_mut_ptr(),
                &raw const mi,
                compact.qraux.as_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dorgqr", "orthogonal Q generation failed")?;
        Ok(q_mat)
    }

    /// Computes real symmetric eigendecomposition via divide-and-conquer `dsyevd_`.
    ///
    /// # Arguments
    /// * `mat` - Square symmetric `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`EigenSymmetric`] with descending `values` and orthonormal `vectors`.
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or `dsyevd_` failure [`RookError`].
    fn eigen_symmetric(&self, mat: &DenseMatrix) -> RookResult<EigenSymmetric> {
        let n = mat.ensure_nonempty_square("eigen")?;
        mat.ensure_all_finite("eigen")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut sym = DenseMatrix::zeros(n, n);
        for c in 0..n {
            for r in 0..n {
                sym.set(r, c, f64::midpoint(mat.get(r, c), mat.get(c, r)));
            }
        }
        let job_v: i8 = 86;
        let uplo = TriangularPart::Upper.lapack_byte();
        let mut w_asc = vec![0.0_f64; n];
        let mut q_work = 0.0_f64;
        let mut int_query: i32 = 0;
        let lwork_q: i32 = -1;
        let int_flag_neg: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` and `liwork = -1` workspace query writes only `q_work`, `int_query`, and `info_q`.
        unsafe {
            (self.dsyevd)(
                &raw const job_v,
                &raw const uplo,
                &raw const ni,
                sym.data.as_mut_ptr(),
                &raw const ni,
                w_asc.as_mut_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut int_query,
                &raw const int_flag_neg,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dsyevd", "workspace query failed")?;
        let min_lw = n
            .saturating_mul(n)
            .saturating_mul(2)
            .saturating_add(n.saturating_mul(6))
            .saturating_add(1);
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, min_lw);
        let int_floor = n.saturating_mul(5).saturating_add(3);
        let int_cap = int_query.max(i32::try_from(int_floor).unwrap_or(i32::MAX));
        let int_len = usize::try_from(int_cap).unwrap_or(int_floor);
        let mut work = vec![0.0_f64; lw_len];
        let mut iwork = vec![0_i32; int_len];
        let mut info: i32 = 0;
        // SAFETY: `sym.data` (`n*n`), `w_asc` (`n`), `work` (`lw_len`), and `iwork` (`int_len`) match `(ni, lw_i32, int_cap)`.
        unsafe {
            (self.dsyevd)(
                &raw const job_v,
                &raw const uplo,
                &raw const ni,
                sym.data.as_mut_ptr(),
                &raw const ni,
                w_asc.as_mut_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                iwork.as_mut_ptr(),
                &raw const int_cap,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info)
            .into_result("dsyevd", "symmetric eigensolver failed to converge")?;

        let mut values = Vec::with_capacity(n);
        let mut vectors = DenseMatrix::zeros(n, n);
        for (dst_c, src_c) in (0..n).rev().enumerate() {
            values.push(w_asc.get(src_c).copied().unwrap_or(0.0));
            for r in 0..n {
                vectors.set(r, dst_c, sym.get(r, src_c));
            }
        }
        Ok(EigenSymmetric { values, vectors })
    }

    /// Computes thin Singular Value Decomposition via `dgesdd_` with automatic fallback to `dgesvd_`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`].
    ///
    /// # Errors
    /// Propagates empty, non-finite, or `dgesdd_`/`dgesvd_` failure [`RookError`].
    fn svd_thin(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition> {
        if mat.rows == 0 || mat.cols == 0 {
            return Err(RookError::Runtime {
                message: "'svd' requires non-empty matrix".to_owned(),
                span: None,
            });
        }
        mat.ensure_all_finite("svd")?;
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let ki = i32::try_from(k).unwrap_or(i32::MAX);
        let job_s: i8 = 83;
        let mut a_work = mat.data.clone();
        let mut s_vals = vec![0.0_f64; k];
        let mut u_mat = DenseMatrix::zeros(m, k);
        let mut vt_mat = DenseMatrix::zeros(k, n);
        let mut iwork = vec![0_i32; k.saturating_mul(8)];
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dgesdd)(
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                &raw mut q_work,
                &raw const lwork_q,
                iwork.as_mut_ptr(),
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgesdd", "workspace query failed")?;
        let min_lw = k
            .saturating_mul(k)
            .saturating_mul(4)
            .saturating_add(k.saturating_mul(7))
            .saturating_add(m.max(n));
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, min_lw);
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `a_work` (`m*n`), `s_vals` (`k`), `u_mat` (`m*k`), `vt_mat` (`k*n`), `work` (`lw_len`), and `iwork` (`8*k`) match extents.
        unsafe {
            (self.dgesdd)(
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                work.as_mut_ptr(),
                &raw const lw_i32,
                iwork.as_mut_ptr(),
                &raw mut info,
            );
        }
        let li = LapackInfo::from_raw(info);
        if li.positive_code().is_some() {
            return self.svd_via_dgesvd(mat);
        }
        li.into_result("dgesdd", "SVD divide-and-conquer failed")?;
        Ok(SvdDecomposition {
            d: s_vals,
            u: u_mat,
            v: vt_mat.transpose(),
        })
    }
}

/// Pure-Rust `DGEMM`-accelerated blocked [`LapackBackend`] (`NB = 64`) used on targets without
/// external `LAPACK` and verified directly in cross-platform unit tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanRoomBlockedLapack;

impl LapackBackend for CleanRoomBlockedLapack {
    /// Solves `coef %*% sol == rhs` via [`clean_room_blocked_solve`].
    ///
    /// # Arguments
    /// * `coef` - Square `n x n` coefficient [`DenseMatrix`].
    /// * `rhs` - Right-hand side `n x nrhs` [`DenseMatrix`].
    ///
    /// # Returns
    /// Solution [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-conformable, non-finite, or singular [`RookError`].
    fn solve_linear(&self, coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        clean_room_blocked_solve(coef, rhs)
    }

    /// Evaluates determinant `det(mat)` via [`clean_room_blocked_lu`].
    ///
    /// # Arguments
    /// * `mat` - Square `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Determinant scalar (`0.0` when singular).
    ///
    /// # Errors
    /// Propagates non-square or non-finite [`RookError`].
    fn lu_det(&self, mat: &DenseMatrix) -> RookResult<f64> {
        let n = mat.ensure_nonempty_square("det")?;
        mat.ensure_all_finite("det")?;
        let (lu, _, sign, singular) = clean_room_blocked_lu(mat);
        if singular {
            return Ok(0.0);
        }
        let mut prod = sign;
        for i in 0..n {
            prod *= lu.get(i, i);
        }
        Ok(prod)
    }

    /// Computes upper-triangular Cholesky factor `R` via [`clean_room_blocked_chol`].
    ///
    /// # Arguments
    /// * `mat` - Symmetric positive-definite `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Upper-triangular [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or non-SPD [`RookError`].
    fn cholesky_upper(&self, mat: &DenseMatrix) -> RookResult<DenseMatrix> {
        clean_room_blocked_chol(mat)
    }

    /// Computes blocked Compact-`WY` Householder `QR` via [`clean_room_blocked_qr`].
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`].
    ///
    /// # Errors
    /// Propagates empty or non-finite [`RookError`].
    fn qr_compact(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        clean_room_blocked_qr(mat)
    }

    /// Computes Householder `QR` with identity pivot map via [`clean_room_blocked_qr`].
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`].
    ///
    /// # Errors
    /// Propagates empty or non-finite [`RookError`].
    fn qr_pivoted(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        clean_room_blocked_qr(mat)
    }

    /// Materializes `Q` from `compact` via [`clean_room_orgqr_blocked`].
    ///
    /// # Arguments
    /// * `compact` - Packed [`CompactQr`] factorization.
    ///
    /// # Returns
    /// Orthogonal `m x min(m, n)` [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates malformed `compact` [`RookError`].
    fn qr_materialize_q(&self, compact: &CompactQr) -> RookResult<DenseMatrix> {
        clean_room_orgqr_blocked(compact)
    }

    /// Computes symmetric eigendecomposition via [`eigen_symmetric_jacobi`].
    ///
    /// # Arguments
    /// * `mat` - Square symmetric `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`EigenSymmetric`].
    ///
    /// # Errors
    /// Propagates non-square or non-finite [`RookError`].
    fn eigen_symmetric(&self, mat: &DenseMatrix) -> RookResult<EigenSymmetric> {
        let _ = mat.ensure_nonempty_square("eigen")?;
        mat.ensure_all_finite("eigen")?;
        Ok(eigen_symmetric_jacobi(mat))
    }

    /// Computes thin `SVD` via [`clean_room_blocked_svd`].
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`].
    ///
    /// # Errors
    /// Propagates empty or non-finite [`RookError`].
    fn svd_thin(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition> {
        clean_room_blocked_svd(mat)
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
