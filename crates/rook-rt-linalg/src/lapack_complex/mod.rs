// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex and extended real `LAPACK` kernels (`rook-rt-linalg::lapack_complex`).
//!
//! Provides [`Complex64`], [`ComplexMatrix`], [`ExternalComplexLapackProvider`], [`CleanRoomComplexLapack`],
//! complex decompositions (`LU`, `QR`, `SVD`, `Schur`, `eigen`), pivoted `Cholesky`/`QR`, norms, and `real_expm`.

/// Complex Schur, Hermitian/general eigendecomposition, and one-sided Hestenes-Jacobi `SVD`.
///
mod complex_eigen_svd;
/// Complex `ZGEMM`, partial-pivoted `LU`, triangular solve, Householder `QR`, and `rcond`.
///
mod complex_lu_qr;
/// Pivoted Cholesky, `chol2inv`, real pivoted `QR` (`qr.*`), `rcond`, and `expm`.
///
mod real_pivoted_expm;

pub use complex_eigen_svd::{
    ComplexEigen, ComplexSchur, ComplexSvd, complex_eigen, complex_matrix_norm, complex_schur,
    complex_schur_with_max_iters, complex_svd, is_numerically_hermitian, real_kappa,
};
pub use complex_lu_qr::{
    CleanRoomComplexLapack, ComplexCompactQr, clean_room_complex_lu, clean_room_complex_lu_solve,
    clean_room_zgemm_finite, complex_crossprod, complex_det, complex_invert, complex_matmul,
    complex_qr, complex_qr_apply_q, complex_qr_coef, complex_qr_q, complex_qr_r, complex_rcond,
    complex_solve, complex_tcrossprod, complex_triangular_solve,
};
pub use real_pivoted_expm::{
    PivotedCholesky, RealCompactQr, chol_pivoted, chol2inv, real_expm, real_matrix_norm,
    real_qr_apply_q, real_qr_coef, real_qr_fitted, real_qr_pivoted, real_qr_q, real_qr_r,
    real_qr_resid, real_qr_x, real_rcond, real_triangular_solve,
};

use crate::lapack::checked_lapack_i32;
use crate::linalg::DenseMatrix;
use rook_core::{RComplex, fast_contract_fma_f64};
use rook_error::{RookError, RookResult};

#[cfg(target_os = "macos")]
#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    /// Apple `Accelerate` `CBLAS` double-complex general matrix multiply (`C := alpha*op(A)*op(B) + beta*C`).
    ///
    /// # Arguments
    /// * `order`, `trans_a`, `trans_b` - Storage layout (`102`) and transpose flags.
    /// * `m`, `n`, `k` - Output rows, output columns, and shared contraction dimension.
    /// * `alpha`, `a`, `lda`, `b`, `ldb` - Scalar `alpha` and input matrix buffers/strides.
    /// * `beta`, `c`, `ldc` - Scalar `beta` and mutable output buffer/stride.
    ///
    /// # Safety
    /// All pointers must be valid, aligned, non-aliasing for `c`, and match `(m, n, k, lda, ldb, ldc)`.
    fn cblas_zgemm(
        order: i32,
        trans_a: i32,
        trans_b: i32,
        m: i32,
        n: i32,
        k: i32,
        alpha: *const Complex64,
        a: *const Complex64,
        lda: i32,
        b: *const Complex64,
        ldb: i32,
        beta: *const Complex64,
        c: *mut Complex64,
        ldc: i32,
    );

    /// Apple `Accelerate` `LAPACK` double-complex `LU` factorization with partial pivoting.
    ///
    /// # Arguments
    /// * `m`, `n`, `a`, `lda`, `ipiv`, `info` - Dimensions, matrix buffer, leading stride, pivots, and `INFO`.
    ///
    /// # Safety
    /// All pointers must reference valid buffers matching `(m, n, lda)`.
    fn zgetrf_(
        m: *const i32,
        n: *const i32,
        a: *mut Complex64,
        lda: *const i32,
        ipiv: *mut i32,
        info: *mut i32,
    );

    /// Apple `Accelerate` `LAPACK` double-complex linear solve from `zgetrf_` factors.
    ///
    /// # Arguments
    /// * `trans`, `n`, `nrhs` - Transpose byte (`'N'`/`'T'`/`'C'`), order, and RHS columns.
    /// * `a`, `lda`, `ipiv`, `b`, `ldb`, `info` - Factored `LU`, pivots, RHS/solution buffer, and `INFO`.
    ///
    /// # Safety
    /// All pointers must reference valid buffers matching `(n, nrhs, lda, ldb)`.
    fn zgetrs_(
        trans: *const i8,
        n: *const i32,
        nrhs: *const i32,
        a: *const Complex64,
        lda: *const i32,
        ipiv: *const i32,
        b: *mut Complex64,
        ldb: *const i32,
        info: *mut i32,
    );
}

/// `CBLAS` column-major storage order (`102`).
const CBLAS_COL_MAJOR: i32 = 102;
/// `CBLAS` non-transposed selector (`111`).
const CBLAS_NO_TRANS: i32 = 111;
/// `CBLAS` unconjugated transpose selector (`112`).
const CBLAS_TRANS: i32 = 112;

/// Foreign `cblas_zgemm` function-pointer signature.
pub type CblasZgemmFn = unsafe extern "C" fn(
    order: i32,
    trans_a: i32,
    trans_b: i32,
    m: i32,
    n: i32,
    k: i32,
    alpha: *const Complex64,
    a: *const Complex64,
    lda: i32,
    b: *const Complex64,
    ldb: i32,
    beta: *const Complex64,
    c: *mut Complex64,
    ldc: i32,
);

/// Foreign `zgetrf_` function-pointer signature.
pub type ZgetrfFn = unsafe extern "C" fn(
    m: *const i32,
    n: *const i32,
    a: *mut Complex64,
    lda: *const i32,
    ipiv: *mut i32,
    info: *mut i32,
);

/// Foreign `zgetrs_` function-pointer signature.
pub type ZgetrsFn = unsafe extern "C" fn(
    trans: *const i8,
    n: *const i32,
    nrhs: *const i32,
    a: *const Complex64,
    lda: *const i32,
    ipiv: *const i32,
    b: *mut Complex64,
    ldb: *const i32,
    info: *mut i32,
);

/// Constructs a runtime [`RookError::Runtime`] without source span.
///
/// # Arguments
/// * `msg` - Diagnostic message string.
///
/// # Returns
/// [`RookError::Runtime`].
pub(super) fn rt_err(msg: impl Into<String>) -> RookError {
    RookError::Runtime {
        message: msg.into(),
        span: None,
    }
}

/// Converts a `usize` index into `f64` losslessly for small matrix dimensions.
///
/// # Arguments
/// * `n` - Unsigned dimension or count.
///
/// # Returns
/// `f64` representation of `n`.
#[must_use]
pub fn usize_to_f64(n: usize) -> f64 {
    u32::try_from(n).map_or_else(|_| n.to_string().parse::<f64>().unwrap_or(0.0), f64::from)
}

/// `#[repr(C)]` IEEE-754 double-precision complex scalar ABI-compatible with Fortran `COMPLEX*16`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Complex64 {
    /// Real part.
    pub re: f64,
    /// Imaginary part.
    pub im: f64,
}

impl Complex64 {
    /// Additive identity `0 + 0i`.
    pub const ZERO: Self = Self { re: 0.0, im: 0.0 };
    /// Multiplicative identity `1 + 0i`.
    pub const ONE: Self = Self { re: 1.0, im: 0.0 };
    /// Imaginary unit `0 + 1i`.
    pub const I: Self = Self { re: 0.0, im: 1.0 };

    /// Constructs a [`Complex64`] from `(re, im)`.
    ///
    /// # Arguments
    /// * `re` - Real component.
    /// * `im` - Imaginary component.
    ///
    /// # Returns
    /// Constructed [`Complex64`].
    #[must_use]
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    /// Converts an [`RComplex`] scalar into [`Complex64`].
    ///
    /// # Arguments
    /// * `z` - R complex scalar.
    ///
    /// # Returns
    /// Corresponding [`Complex64`].
    #[must_use]
    pub const fn from_rcomplex(z: RComplex) -> Self {
        Self {
            re: z.re.to_f64(),
            im: z.im.to_f64(),
        }
    }

    /// Converts `self` back into an [`RComplex`] wrapping `(self.re, self.im)`.
    ///
    /// # Returns
    /// [`RComplex`] scalar.
    #[must_use]
    pub const fn to_rcomplex(self) -> RComplex {
        RComplex::from_f64_pair(self.re, self.im)
    }

    /// Returns `true` when both `re` and `im` are finite IEEE-754 numbers.
    ///
    /// # Returns
    /// `true` iff `self.re.is_finite() && self.im.is_finite()`.
    #[must_use]
    pub const fn is_finite(self) -> bool {
        self.re.is_finite() && self.im.is_finite()
    }

    /// Returns the complex conjugate $\bar{z} = \text{re} - i\,\text{im}$.
    ///
    /// # Returns
    /// Conjugated [`Complex64`].
    #[must_use]
    pub const fn conj(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    /// Computes overflow-safe modulus $|z| = \text{hypot}(\text{re}, \text{im})$.
    ///
    /// # Returns
    /// Non-negative Euclidean modulus.
    #[must_use]
    pub fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Computes squared modulus $|z|^2 = \text{re}^2 + \text{im}^2$.
    ///
    /// # Returns
    /// Non-negative squared magnitude.
    #[must_use]
    pub fn abs_sq(self) -> f64 {
        fast_contract_fma_f64(self.re, self.re, self.im * self.im)
    }

    /// Scales `self` by real factor `s`.
    ///
    /// # Arguments
    /// * `s` - Real multiplier.
    ///
    /// # Returns
    /// Scaled [`Complex64`].
    #[must_use]
    pub fn scale(self, s: f64) -> Self {
        Self {
            re: self.re * s,
            im: self.im * s,
        }
    }

    /// Computes the principal complex square root $\sqrt{z}$ with $\operatorname{Re}(\sqrt{z}) \ge 0$.
    ///
    /// # Returns
    /// Principal square root [`Complex64`].
    #[must_use]
    pub fn sqrt(self) -> Self {
        let m = self.abs();
        if m == 0.0 {
            return Self::ZERO;
        }
        if self.re >= 0.0 {
            let u = f64::midpoint(m, self.re).sqrt();
            Self::new(u, self.im / (2.0 * u))
        } else {
            let v_mag = (0.5 * (m - self.re)).sqrt();
            let v = if self.im < 0.0 { -v_mag } else { v_mag };
            Self::new(self.im / (2.0 * v), v)
        }
    }
}

impl core::ops::Add for Complex64 {
    /// Resulting complex sum.
    type Output = Self;

    /// Adds `self + rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex addend.
    fn add(self, rhs: Self) -> Self::Output {
        Self {
            re: self.re + rhs.re,
            im: self.im + rhs.im,
        }
    }
}

impl core::ops::Sub for Complex64 {
    /// Resulting complex difference.
    type Output = Self;

    /// Subtracts `self - rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Subtrahend.
    fn sub(self, rhs: Self) -> Self::Output {
        Self {
            re: self.re - rhs.re,
            im: self.im - rhs.im,
        }
    }
}

impl core::ops::Neg for Complex64 {
    /// Resulting negated complex scalar.
    type Output = Self;

    /// Negates `-self`.
    fn neg(self) -> Self::Output {
        Self {
            re: -self.re,
            im: -self.im,
        }
    }
}

impl core::ops::Mul for Complex64 {
    /// Resulting complex product.
    type Output = Self;

    /// Multiplies `self * rhs` using fused multiply-add.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex factor.
    fn mul(self, rhs: Self) -> Self::Output {
        Self {
            re: fast_contract_fma_f64(self.re, rhs.re, -(self.im * rhs.im)),
            im: fast_contract_fma_f64(self.re, rhs.im, self.im * rhs.re),
        }
    }
}

impl core::ops::Div for Complex64 {
    /// Resulting complex quotient.
    type Output = Self;

    /// Divides `self / rhs` using Smith's overflow-resistant algorithm.
    ///
    /// # Arguments
    /// * `rhs` - Complex divisor.
    fn div(self, rhs: Self) -> Self::Output {
        if rhs.re.abs() >= rhs.im.abs() {
            if rhs.re == 0.0 {
                return Self::new(f64::NAN, f64::NAN);
            }
            let r = rhs.im / rhs.re;
            let denom = fast_contract_fma_f64(rhs.im, r, rhs.re);
            Self {
                re: fast_contract_fma_f64(self.im, r, self.re) / denom,
                im: fast_contract_fma_f64(-self.re, r, self.im) / denom,
            }
        } else {
            let r = rhs.re / rhs.im;
            let denom = fast_contract_fma_f64(rhs.re, r, rhs.im);
            Self {
                re: fast_contract_fma_f64(self.re, r, self.im) / denom,
                im: fast_contract_fma_f64(self.im, r, -self.re) / denom,
            }
        }
    }
}

/// Column-major 2-D complex matrix (`elem(r, c) == data[c * rows + r]`).
#[derive(Debug, Clone, PartialEq)]
pub struct ComplexMatrix {
    /// Row count (`nrow`).
    pub rows: usize,
    /// Column count (`ncol`).
    pub cols: usize,
    /// Column-major payload of length `rows * cols`.
    pub data: Vec<Complex64>,
}

impl ComplexMatrix {
    /// Constructs a validated column-major [`ComplexMatrix`].
    ///
    /// # Arguments
    /// * `rows` - Row count.
    /// * `cols` - Column count.
    /// * `data` - Column-major elements of length `rows * cols`.
    ///
    /// # Returns
    /// Validated [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on dimension overflow or mismatched `data.len()`.
    pub fn new(rows: usize, cols: usize, data: Vec<Complex64>) -> RookResult<Self> {
        let expected = rows
            .checked_mul(cols)
            .ok_or_else(|| rt_err("complex matrix dimensions overflow"))?;
        if expected != data.len() {
            return Err(rt_err(format!(
                "complex matrix length {} does not match {rows}x{cols}",
                data.len()
            )));
        }
        Ok(Self { rows, cols, data })
    }

    /// Allocates an `rows x cols` zero-filled [`ComplexMatrix`].
    ///
    /// # Arguments
    /// * `rows` - Row count.
    /// * `cols` - Column count.
    ///
    /// # Returns
    /// Zero-initialized [`ComplexMatrix`].
    #[must_use]
    pub fn zeros(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            data: vec![Complex64::ZERO; rows.saturating_mul(cols)],
        }
    }

    /// Allocates an `n x n` complex identity matrix.
    ///
    /// # Arguments
    /// * `n` - Matrix order.
    ///
    /// # Returns
    /// Identity [`ComplexMatrix`].
    #[must_use]
    pub fn identity(n: usize) -> Self {
        let mut m = Self::zeros(n, n);
        for i in 0..n {
            m.set(i, i, Complex64::ONE);
        }
        m
    }

    /// Embeds a real [`DenseMatrix`] into a [`ComplexMatrix`] with zero imaginary parts.
    ///
    /// # Arguments
    /// * `dm` - Source real matrix.
    ///
    /// # Returns
    /// Complex matrix with `im == 0.0`.
    #[must_use]
    pub fn from_real(dm: &DenseMatrix) -> Self {
        Self {
            rows: dm.rows,
            cols: dm.cols,
            data: dm.data.iter().map(|&x| Complex64::new(x, 0.0)).collect(),
        }
    }

    /// Reads entry `(r, c)` (`Complex64::ZERO` if out of bounds).
    ///
    /// # Arguments
    /// * `r` - Zero-based row index.
    /// * `c` - Zero-based column index.
    ///
    /// # Returns
    /// Matrix element `A[r, c]`.
    #[must_use]
    pub fn get(&self, r: usize, c: usize) -> Complex64 {
        let idx = c.saturating_mul(self.rows).saturating_add(r);
        self.data.get(idx).copied().unwrap_or(Complex64::ZERO)
    }

    /// Writes `val` into `(r, c)`.
    ///
    /// # Arguments
    /// * `r` - Zero-based row index.
    /// * `c` - Zero-based column index.
    /// * `val` - Complex value to store.
    pub fn set(&mut self, r: usize, c: usize, val: Complex64) {
        let idx = c.saturating_mul(self.rows).saturating_add(r);
        let _ = self.data.get_mut(idx).map(|slot| *slot = val);
    }

    /// Returns the unconjugated transpose $A^T$ (`cols x rows`).
    ///
    /// # Returns
    /// Unconjugated transposed [`ComplexMatrix`].
    #[must_use]
    pub fn transpose(&self) -> Self {
        let mut out = Self::zeros(self.cols, self.rows);
        for c in 0..self.cols {
            for r in 0..self.rows {
                out.set(c, r, self.get(r, c));
            }
        }
        out
    }

    /// Returns the Hermitian conjugate transpose $A^H = \overline{A^T}$ (`cols x rows`).
    ///
    /// # Returns
    /// Conjugate-transposed [`ComplexMatrix`].
    #[must_use]
    pub fn adjoint(&self) -> Self {
        let mut out = Self::zeros(self.cols, self.rows);
        for c in 0..self.cols {
            for r in 0..self.rows {
                out.set(c, r, self.get(r, c).conj());
            }
        }
        out
    }

    /// Validates that every entry of `self` is finite (`!NaN && !Inf`).
    ///
    /// # Arguments
    /// * `op_name` - Operation name for R-compatible error messages.
    ///
    /// # Returns
    /// `Ok(())` when all entries are finite.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when any entry has `NaN`, `NA`, or `Inf`.
    pub fn ensure_all_finite(&self, op_name: &str) -> RookResult<()> {
        if self.data.iter().any(|z| !z.is_finite()) {
            return Err(rt_err(format!("infinite or missing values in '{op_name}'")));
        }
        Ok(())
    }

    /// Checks whether `self` is square and returns its dimension `n`.
    ///
    /// # Arguments
    /// * `op_name` - Operation name for error reporting.
    ///
    /// # Returns
    /// Square matrix order `n`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.rows != self.cols`.
    pub fn ensure_square(&self, op_name: &str) -> RookResult<usize> {
        if self.rows != self.cols {
            return Err(rt_err(format!("'{op_name}' requires a square matrix")));
        }
        Ok(self.rows)
    }
}

/// Hexagonal backend port for complex `BLAS`/`LAPACK` factorizations.
pub trait ComplexLapackBackend {
    /// Multiplies finite non-empty complex matrices `op(lhs) * op(rhs)` (`trans_a`/`trans_b` unconjugated).
    ///
    /// # Arguments
    /// * `lhs`, `trans_a`, `rhs`, `trans_b` - Complex operands and unconjugated transpose flags.
    fn zgemm_finite(
        &self,
        lhs: &ComplexMatrix,
        trans_a: bool,
        rhs: &ComplexMatrix,
        trans_b: bool,
    ) -> ComplexMatrix;

    /// Solves `A * X = B` for square finite complex `A` (`n x n`) and `B` (`n x nrhs`).
    ///
    /// # Arguments
    /// * `coef`, `rhs` - Square coefficient matrix and right-hand side [`ComplexMatrix`].
    ///
    /// # Returns
    /// Solution [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `coef` is singular or `LAPACK` reports illegal arguments.
    fn zsolve_square(&self, coef: &ComplexMatrix, rhs: &ComplexMatrix)
    -> RookResult<ComplexMatrix>;
}

/// Configurable external `CBLAS`/`LAPACK` complex provider (`Accelerate` / `OpenBLAS`).
#[derive(Debug, Clone, Copy)]
pub struct ExternalComplexLapackProvider {
    /// `cblas_zgemm` entrypoint.
    pub zgemm: CblasZgemmFn,
    /// `zgetrf_` entrypoint.
    pub zgetrf: ZgetrfFn,
    /// `zgetrs_` entrypoint.
    pub zgetrs: ZgetrsFn,
}

impl ExternalComplexLapackProvider {
    /// Constructs a provider from explicit `extern "C"` complex `BLAS`/`LAPACK` entrypoints.
    ///
    /// # Arguments
    /// * `zgemm_fn`, `lu_factor_fn`, `lu_solve_fn` - Foreign `cblas_zgemm`, `zgetrf_`, and `zgetrs_` pointers.
    ///
    /// # Returns
    /// Configured [`ExternalComplexLapackProvider`].
    #[must_use]
    pub const fn new(
        zgemm_fn: CblasZgemmFn,
        lu_factor_fn: ZgetrfFn,
        lu_solve_fn: ZgetrsFn,
    ) -> Self {
        Self {
            zgemm: zgemm_fn,
            zgetrf: lu_factor_fn,
            zgetrs: lu_solve_fn,
        }
    }

    /// Constructs the platform Apple `Accelerate` provider on `macOS`.
    ///
    /// # Returns
    /// Apple `Accelerate` [`ExternalComplexLapackProvider`].
    #[cfg(target_os = "macos")]
    #[must_use]
    pub const fn macos_accelerate() -> Self {
        Self::new(cblas_zgemm, zgetrf_, zgetrs_)
    }
}

/// Verifies that factored `n x n` complex `LU` buffer `lu_buf` has no near-zero diagonal pivot.
///
/// # Arguments
/// * `lu_buf`, `dim_n` - Column-major `n x n` factored `LU` slice and matrix order.
///
/// # Returns
/// `Ok(())` when `min_diag > eps * max_diag`.
///
/// # Errors
/// Returns [`RookError::Runtime`] when computationally singular.
fn ensure_well_conditioned_complex_lu(lu_buf: &[Complex64], dim_n: usize) -> RookResult<()> {
    let mut max_diag: f64 = 0.0;
    let mut min_diag = f64::INFINITY;
    for idx in 0..dim_n {
        let diag_abs = lu_buf
            .get(idx.saturating_mul(dim_n).saturating_add(idx))
            .copied()
            .unwrap_or(Complex64::ZERO)
            .abs();
        max_diag = max_diag.max(diag_abs);
        min_diag = min_diag.min(diag_abs);
    }
    if min_diag <= f64::EPSILON * max_diag {
        return Err(rt_err(
            "system is computationally singular: reciprocal condition number ~ 0",
        ));
    }
    Ok(())
}

impl ComplexLapackBackend for ExternalComplexLapackProvider {
    /// Multiplies finite complex matrices `op(lhs) * op(rhs)` via foreign `cblas_zgemm`.
    ///
    /// # Arguments
    /// * `lhs`, `trans_a`, `rhs`, `trans_b` - Complex operands and unconjugated transpose flags.
    fn zgemm_finite(
        &self,
        lhs: &ComplexMatrix,
        trans_a: bool,
        rhs: &ComplexMatrix,
        trans_b: bool,
    ) -> ComplexMatrix {
        let out_rows = if trans_a { lhs.cols } else { lhs.rows };
        let inner_dim = if trans_a { lhs.rows } else { lhs.cols };
        let out_cols = if trans_b { rhs.rows } else { rhs.cols };
        let rows_i32 = i32::try_from(out_rows).unwrap_or(0);
        let cols_i32 = i32::try_from(out_cols).unwrap_or(0);
        let inner_i32 = i32::try_from(inner_dim).unwrap_or(0);
        if rows_i32 <= 0 || cols_i32 <= 0 || inner_i32 <= 0 {
            return ComplexMatrix::zeros(out_rows, out_cols);
        }
        let lda = i32::try_from(lhs.rows.max(1)).unwrap_or(1);
        let ldb = i32::try_from(rhs.rows.max(1)).unwrap_or(1);
        let ldc = i32::try_from(out_rows.max(1)).unwrap_or(1);
        let flag_a = if trans_a { CBLAS_TRANS } else { CBLAS_NO_TRANS };
        let flag_b = if trans_b { CBLAS_TRANS } else { CBLAS_NO_TRANS };
        let alpha = Complex64::ONE;
        let beta = Complex64::ZERO;
        let mut out = ComplexMatrix::zeros(out_rows, out_cols);
        // SAFETY: `lhs.data`, `rhs.data`, and `out.data` are contiguous column-major `#[repr(C)]`
        // `Complex64` buffers matching `(rows_i32, cols_i32, inner_i32, lda, ldb, ldc)`.
        unsafe {
            (self.zgemm)(
                CBLAS_COL_MAJOR,
                flag_a,
                flag_b,
                rows_i32,
                cols_i32,
                inner_i32,
                &raw const alpha,
                lhs.data.as_ptr(),
                lda,
                rhs.data.as_ptr(),
                ldb,
                &raw const beta,
                out.data.as_mut_ptr(),
                ldc,
            );
        }
        out
    }

    /// Solves `A * X = B` via foreign `zgetrf_` and `zgetrs_`.
    ///
    /// # Arguments
    /// * `coef` - Square coefficient [`ComplexMatrix`].
    /// * `rhs` - Right-hand side [`ComplexMatrix`].
    ///
    /// # Returns
    /// Solution [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError`] on dimension overflow, illegal `LAPACK` parameter, or singularity.
    fn zsolve_square(
        &self,
        coef: &ComplexMatrix,
        rhs: &ComplexMatrix,
    ) -> RookResult<ComplexMatrix> {
        let dim_n = coef.rows;
        if dim_n == 0 || rhs.cols == 0 {
            return Ok(ComplexMatrix::zeros(dim_n, rhs.cols));
        }
        let n_i32 = checked_lapack_i32(dim_n, "zgetrf")?;
        let nrhs_i32 = checked_lapack_i32(rhs.cols, "zgetrs")?;
        let mut lu_buf = coef.data.clone();
        let mut ipiv = vec![0_i32; dim_n];
        let mut info: i32 = 0;
        // SAFETY: `lu_buf` has `dim_n * dim_n` elements and `ipiv` has `dim_n` elements.
        unsafe {
            (self.zgetrf)(
                &raw const n_i32,
                &raw const n_i32,
                lu_buf.as_mut_ptr(),
                &raw const n_i32,
                ipiv.as_mut_ptr(),
                &raw mut info,
            );
        }
        if info < 0 {
            return Err(rt_err(format!("LAPACK zgetrf illegal argument ({info})")));
        }
        if info > 0 {
            return Err(rt_err("Lapack routine zgesv: system is exactly singular"));
        }
        ensure_well_conditioned_complex_lu(&lu_buf, dim_n)?;
        let mut sol = rhs.clone();
        let trans_n: i8 = 78;
        // SAFETY: `lu_buf` (`dim_n x dim_n`), `ipiv` (`dim_n`), and `sol.data` (`dim_n x nrhs`) match `zgetrs_` contract.
        unsafe {
            (self.zgetrs)(
                &raw const trans_n,
                &raw const n_i32,
                &raw const nrhs_i32,
                lu_buf.as_ptr(),
                &raw const n_i32,
                ipiv.as_ptr(),
                sol.data.as_mut_ptr(),
                &raw const n_i32,
                &raw mut info,
            );
        }
        if info != 0 {
            return Err(rt_err(format!("LAPACK zgetrs failed ({info})")));
        }
        Ok(sol)
    }
}

/// Matrix norm selector for `base::norm`, `rcond`, and `kappa`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatrixNormKind {
    /// `"O"` / `"1"`: maximum absolute column sum $\|A\|_1$.
    One,
    /// `"I"`: maximum absolute row sum $\|A\|_\infty$.
    Infinity,
    /// `"F"` / `"E"`: Euclidean / Frobenius norm $\sqrt{\sum |a_{ij}|^2}$.
    Frobenius,
    /// `"M"`: maximum element modulus $\max_{i,j} |a_{ij}|$.
    MaxModulus,
    /// `"2"`: spectral norm $\sigma_{\max}(A)$.
    Spectral2,
}

impl MatrixNormKind {
    /// Parses R's `type` / `norm` character specification (`"O"`, `"1"`, `"I"`, `"F"`, `"M"`, `"2"`).
    ///
    /// # Arguments
    /// * `spec` - Norm type string.
    ///
    /// # Returns
    /// Parsed [`MatrixNormKind`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on unrecognized norm designator.
    pub fn from_r_str(spec: &str) -> RookResult<Self> {
        match spec.trim() {
            "O" | "o" | "1" | "" => Ok(Self::One),
            "I" | "i" => Ok(Self::Infinity),
            "F" | "f" | "E" | "e" => Ok(Self::Frobenius),
            "M" | "m" => Ok(Self::MaxModulus),
            "2" => Ok(Self::Spectral2),
            other => Err(rt_err(format!(
                "invalid 'type' / 'norm' specification: '{other}'"
            ))),
        }
    }
}

/// Dispatches finite complex `op(lhs) * op(rhs)` to the active platform backend.
///
/// # Arguments
/// * `lhs`, `trans_a`, `rhs`, `trans_b` - Complex operands and unconjugated transpose flags.
///
/// # Returns
/// Product [`ComplexMatrix`].
pub(super) fn default_zgemm_finite(
    lhs: &ComplexMatrix,
    trans_a: bool,
    rhs: &ComplexMatrix,
    trans_b: bool,
) -> ComplexMatrix {
    #[cfg(target_os = "macos")]
    {
        ExternalComplexLapackProvider::macos_accelerate().zgemm_finite(lhs, trans_a, rhs, trans_b)
    }
    #[cfg(not(target_os = "macos"))]
    {
        CleanRoomComplexLapack.zgemm_finite(lhs, trans_a, rhs, trans_b)
    }
}

/// Solves square complex `A * X = B` using the active platform backend.
///
/// # Arguments
/// * `coef`, `rhs` - Square coefficient matrix and right-hand side [`ComplexMatrix`].
///
/// # Returns
/// Solution [`ComplexMatrix`].
///
/// # Errors
/// Propagates singularity or `LAPACK` errors.
pub(super) fn default_zsolve_square(
    coef: &ComplexMatrix,
    rhs: &ComplexMatrix,
) -> RookResult<ComplexMatrix> {
    #[cfg(target_os = "macos")]
    {
        ExternalComplexLapackProvider::macos_accelerate().zsolve_square(coef, rhs)
    }
    #[cfg(not(target_os = "macos"))]
    {
        CleanRoomComplexLapack.zsolve_square(coef, rhs)
    }
}
