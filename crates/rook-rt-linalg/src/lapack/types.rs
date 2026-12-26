// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `LAPACK` status, transpose, triangle, `CompactQr`, and `LapackBackend` port types.

use crate::linalg::{DenseMatrix, EigenSymmetric, SvdDecomposition};
use rook_error::{RookError, RookResult};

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
