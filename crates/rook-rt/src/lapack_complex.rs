// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex and extended real `LAPACK` kernels (`rook-rt::lapack_complex`).
//!
//! Implements:
//! - [`Complex64`] (`#[repr(C)]` C99/Fortran `COMPLEX*16`-compatible scalar with overflow-safe
//!   Smith division, `hypot` modulus, principal square root, and FMA accumulation) and
//!   column-major [`ComplexMatrix`].
//! - Platform Apple `Accelerate` (`cblas_zgemm`, `zgetrf_`, `zgetrs_`) bindings via
//!   [`ExternalComplexLapackProvider`] alongside pure-Rust [`CleanRoomComplexLapack`] fallbacks
//!   for complex `%*%`, `crossprod`, `tcrossprod`, `solve`, `invert`, `det`, `qr`, `svd`,
//!   Hermitian and general non-symmetric `eigen`, and `Schur` factorizations.
//! - Rank-revealing pivoted Cholesky ([`chol_pivoted`], [`chol2inv`]), LINPACK/LAPACK
//!   column-pivoted `QR` ([`real_qr_pivoted`]) and full `qr.*` helpers (`qr.Q`, `qr.R`, `qr.X`,
//!   `qr.qy`, `qr.qty`, `qr.coef`, `qr.fitted`, `qr.resid`), triangular [`real_triangular_solve`]
//!   (`forwardsolve` / `backsolve`), [`MatrixNormKind`] (`"O"`, `"I"`, `"F"`, `"M"`, `"2"`),
//!   [`real_rcond`] / [`complex_rcond`], [`real_kappa`], and Padé scaling-and-squaring [`real_expm`].

use crate::lapack::checked_lapack_i32;
use crate::linalg::DenseMatrix;
use rook_core::{RComplex, fast_contract_fma_f64};
use rook_error::{RookError, RookResult};

#[cfg(target_os = "macos")]
#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    /// Apple `Accelerate` `CBLAS` double-complex general matrix multiply (`C := alpha*op(A)*op(B) + beta*C`).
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
    fn zgetrf_(
        m: *const i32,
        n: *const i32,
        a: *mut Complex64,
        lda: *const i32,
        ipiv: *mut i32,
        info: *mut i32,
    );

    /// Apple `Accelerate` `LAPACK` double-complex linear solve from `zgetrf_` factors.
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
fn rt_err(msg: impl Into<String>) -> RookError {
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

    /// Adds `self + rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex addend.
    ///
    /// # Returns
    /// Sum [`Complex64`].
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn add(self, rhs: Self) -> Self {
        Self {
            re: self.re + rhs.re,
            im: self.im + rhs.im,
        }
    }

    /// Subtracts `self - rhs`.
    ///
    /// # Arguments
    /// * `rhs` - Subtrahend.
    ///
    /// # Returns
    /// Difference [`Complex64`].
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn sub(self, rhs: Self) -> Self {
        Self {
            re: self.re - rhs.re,
            im: self.im - rhs.im,
        }
    }

    /// Negates `-self`.
    ///
    /// # Returns
    /// Negated [`Complex64`].
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub const fn neg(self) -> Self {
        Self {
            re: -self.re,
            im: -self.im,
        }
    }

    /// Multiplies `self * rhs` using fused multiply-add.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand complex factor.
    ///
    /// # Returns
    /// Product [`Complex64`].
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn mul(self, rhs: Self) -> Self {
        Self {
            re: fast_contract_fma_f64(self.re, rhs.re, -(self.im * rhs.im)),
            im: fast_contract_fma_f64(self.re, rhs.im, self.im * rhs.re),
        }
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

    /// Divides `self / rhs` using Smith's overflow-resistant algorithm.
    ///
    /// # Arguments
    /// * `rhs` - Complex divisor.
    ///
    /// # Returns
    /// Quotient [`Complex64`].
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn div(self, rhs: Self) -> Self {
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
    /// Multiplies finite non-empty complex matrices `op(a) * op(b)` (`trans_a`/`trans_b` unconjugated).
    ///
    /// # Arguments
    /// * `a` - Left [`ComplexMatrix`].
    /// * `trans_a` - Unconjugated transpose flag on `a`.
    /// * `b` - Right [`ComplexMatrix`].
    /// * `trans_b` - Unconjugated transpose flag on `b`.
    ///
    /// # Returns
    /// Product [`ComplexMatrix`].
    fn zgemm_finite(
        &self,
        a: &ComplexMatrix,
        trans_a: bool,
        b: &ComplexMatrix,
        trans_b: bool,
    ) -> ComplexMatrix;

    /// Solves `A * X = B` for square finite complex `A` (`n x n`) and `B` (`n x nrhs`).
    ///
    /// # Arguments
    /// * `a` - Square coefficient [`ComplexMatrix`].
    /// * `b` - Right-hand side [`ComplexMatrix`].
    ///
    /// # Returns
    /// Solution [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `a` is singular or `LAPACK` reports illegal arguments.
    fn zsolve_square(&self, a: &ComplexMatrix, b: &ComplexMatrix) -> RookResult<ComplexMatrix>;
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
    /// * `zgemm` - `cblas_zgemm` function pointer.
    /// * `zgetrf` - `zgetrf_` function pointer.
    /// * `zgetrs` - `zgetrs_` function pointer.
    ///
    /// # Returns
    /// Configured [`ExternalComplexLapackProvider`].
    #[must_use]
    #[allow(clippy::similar_names)]
    pub const fn new(zgemm: CblasZgemmFn, zgetrf: ZgetrfFn, zgetrs: ZgetrsFn) -> Self {
        Self {
            zgemm,
            zgetrf,
            zgetrs,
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

impl ComplexLapackBackend for ExternalComplexLapackProvider {
    /// Multiplies finite complex matrices `op(a) * op(b)` via foreign `cblas_zgemm`.
    ///
    /// # Arguments
    /// * `a` - Left [`ComplexMatrix`].
    /// * `trans_a` - Unconjugated transpose flag on `a`.
    /// * `b` - Right [`ComplexMatrix`].
    /// * `trans_b` - Unconjugated transpose flag on `b`.
    ///
    /// # Returns
    /// Product [`ComplexMatrix`].
    #[allow(clippy::many_single_char_names)]
    fn zgemm_finite(
        &self,
        a: &ComplexMatrix,
        trans_a: bool,
        b: &ComplexMatrix,
        trans_b: bool,
    ) -> ComplexMatrix {
        let m = if trans_a { a.cols } else { a.rows };
        let k = if trans_a { a.rows } else { a.cols };
        let n = if trans_b { b.rows } else { b.cols };
        let m_i = i32::try_from(m).unwrap_or(0);
        let n_i = i32::try_from(n).unwrap_or(0);
        let k_i = i32::try_from(k).unwrap_or(0);
        if m_i <= 0 || n_i <= 0 || k_i <= 0 {
            return ComplexMatrix::zeros(m, n);
        }
        let lda = i32::try_from(a.rows.max(1)).unwrap_or(1);
        let ldb = i32::try_from(b.rows.max(1)).unwrap_or(1);
        let ldc = i32::try_from(m.max(1)).unwrap_or(1);
        let ta = if trans_a { CBLAS_TRANS } else { CBLAS_NO_TRANS };
        let tb = if trans_b { CBLAS_TRANS } else { CBLAS_NO_TRANS };
        let alpha = Complex64::ONE;
        let beta = Complex64::ZERO;
        let mut out = ComplexMatrix::zeros(m, n);
        // SAFETY: `a.data`, `b.data`, and `out.data` are contiguous column-major `#[repr(C)]`
        // `Complex64` buffers matching `(m_i, n_i, k_i, lda, ldb, ldc)`.
        unsafe {
            (self.zgemm)(
                CBLAS_COL_MAJOR,
                ta,
                tb,
                m_i,
                n_i,
                k_i,
                &raw const alpha,
                a.data.as_ptr(),
                lda,
                b.data.as_ptr(),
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
    /// * `a` - Square coefficient [`ComplexMatrix`].
    /// * `b` - Right-hand side [`ComplexMatrix`].
    ///
    /// # Returns
    /// Solution [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError`] on dimension overflow, illegal `LAPACK` parameter, or singularity.
    fn zsolve_square(&self, a: &ComplexMatrix, b: &ComplexMatrix) -> RookResult<ComplexMatrix> {
        let n = a.rows;
        if n == 0 || b.cols == 0 {
            return Ok(ComplexMatrix::zeros(n, b.cols));
        }
        let n_i = checked_lapack_i32(n, "zgetrf")?;
        let nrhs_i = checked_lapack_i32(b.cols, "zgetrs")?;
        let mut lu = a.data.clone();
        let mut ipiv = vec![0_i32; n];
        let mut info: i32 = 0;
        // SAFETY: `lu` has `n * n` elements and `ipiv` has `n` elements.
        unsafe {
            (self.zgetrf)(
                &raw const n_i,
                &raw const n_i,
                lu.as_mut_ptr(),
                &raw const n_i,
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
        // Guard against near-singular pivots (`rcond < eps`) matching R's `solve.default` tolerance
        let mut max_diag: f64 = 0.0;
        let mut min_diag = f64::INFINITY;
        for i in 0..n {
            let d = lu
                .get(i.saturating_mul(n).saturating_add(i))
                .copied()
                .unwrap_or(Complex64::ZERO)
                .abs();
            max_diag = max_diag.max(d);
            min_diag = min_diag.min(d);
        }
        if min_diag <= f64::EPSILON * max_diag {
            return Err(rt_err(
                "system is computationally singular: reciprocal condition number ~ 0",
            ));
        }
        let mut sol = b.clone();
        let trans_n: i8 = 78; // b'N'
        // SAFETY: `lu` (`n x n`), `ipiv` (`n`), and `sol.data` (`n x nrhs`) match `zgetrs_` contract.
        unsafe {
            (self.zgetrs)(
                &raw const trans_n,
                &raw const n_i,
                &raw const nrhs_i,
                lu.as_ptr(),
                &raw const n_i,
                ipiv.as_ptr(),
                sol.data.as_mut_ptr(),
                &raw const n_i,
                &raw mut info,
            );
        }
        if info != 0 {
            return Err(rt_err(format!("LAPACK zgetrs failed ({info})")));
        }
        Ok(sol)
    }
}

/// Pure-Rust blocked complex `BLAS`/`LAPACK` backend used on non-`macOS` and WebAssembly targets.
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanRoomComplexLapack;

impl ComplexLapackBackend for CleanRoomComplexLapack {
    /// Multiplies finite complex matrices `op(a) * op(b)` using [`clean_room_zgemm_finite`].
    ///
    /// # Arguments
    /// * `a` - Left [`ComplexMatrix`].
    /// * `trans_a` - Unconjugated transpose flag on `a`.
    /// * `b` - Right [`ComplexMatrix`].
    /// * `trans_b` - Unconjugated transpose flag on `b`.
    ///
    /// # Returns
    /// Product [`ComplexMatrix`].
    fn zgemm_finite(
        &self,
        a: &ComplexMatrix,
        trans_a: bool,
        b: &ComplexMatrix,
        trans_b: bool,
    ) -> ComplexMatrix {
        clean_room_zgemm_finite(a, trans_a, b, trans_b)
    }

    /// Solves `A * X = B` using [`clean_room_complex_lu_solve`].
    ///
    /// # Arguments
    /// * `a` - Square coefficient [`ComplexMatrix`].
    /// * `b` - Right-hand side [`ComplexMatrix`].
    ///
    /// # Returns
    /// Solution [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `a` is singular or non-conformable.
    fn zsolve_square(&self, a: &ComplexMatrix, b: &ComplexMatrix) -> RookResult<ComplexMatrix> {
        clean_room_complex_lu_solve(a, b)
    }
}

/// Dispatches finite complex `op(a) * op(b)` to Apple `Accelerate` on `macOS`.
///
/// # Arguments
/// * `a` - Left [`ComplexMatrix`].
/// * `trans_a` - Unconjugated transpose flag on `a`.
/// * `b` - Right [`ComplexMatrix`].
/// * `trans_b` - Unconjugated transpose flag on `b`.
///
/// # Returns
/// Product [`ComplexMatrix`].
#[cfg(target_os = "macos")]
fn default_zgemm_finite(
    a: &ComplexMatrix,
    trans_a: bool,
    b: &ComplexMatrix,
    trans_b: bool,
) -> ComplexMatrix {
    ExternalComplexLapackProvider::macos_accelerate().zgemm_finite(a, trans_a, b, trans_b)
}

/// Dispatches finite complex `op(a) * op(b)` to [`CleanRoomComplexLapack`] on non-`macOS` targets.
///
/// # Arguments
/// * `a` - Left [`ComplexMatrix`].
/// * `trans_a` - Unconjugated transpose flag on `a`.
/// * `b` - Right [`ComplexMatrix`].
/// * `trans_b` - Unconjugated transpose flag on `b`.
///
/// # Returns
/// Product [`ComplexMatrix`].
#[cfg(not(target_os = "macos"))]
fn default_zgemm_finite(
    a: &ComplexMatrix,
    trans_a: bool,
    b: &ComplexMatrix,
    trans_b: bool,
) -> ComplexMatrix {
    CleanRoomComplexLapack.zgemm_finite(a, trans_a, b, trans_b)
}

/// Solves square complex `A * X = B` using Apple `Accelerate` on `macOS`.
///
/// # Arguments
/// * `a` - Square coefficient [`ComplexMatrix`].
/// * `b` - Right-hand side [`ComplexMatrix`].
///
/// # Returns
/// Solution [`ComplexMatrix`].
///
/// # Errors
/// Propagates singularity or `LAPACK` errors.
#[cfg(target_os = "macos")]
fn default_zsolve_square(a: &ComplexMatrix, b: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    ExternalComplexLapackProvider::macos_accelerate().zsolve_square(a, b)
}

/// Solves square complex `A * X = B` using [`CleanRoomComplexLapack`] on non-`macOS` targets.
///
/// # Arguments
/// * `a` - Square coefficient [`ComplexMatrix`].
/// * `b` - Right-hand side [`ComplexMatrix`].
///
/// # Returns
/// Solution [`ComplexMatrix`].
///
/// # Errors
/// Propagates singularity errors.
#[cfg(not(target_os = "macos"))]
fn default_zsolve_square(a: &ComplexMatrix, b: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    CleanRoomComplexLapack.zsolve_square(a, b)
}

/// Pure-Rust cache-friendly column-major `op(a) * op(b)` on finite complex matrices.
///
/// # Arguments
/// * `a` - Left [`ComplexMatrix`].
/// * `trans_a` - Whether `a` is unconjugated-transposed.
/// * `b` - Right [`ComplexMatrix`].
/// * `trans_b` - Whether `b` is unconjugated-transposed.
///
/// # Returns
/// Product [`ComplexMatrix`].
#[must_use]
pub fn clean_room_zgemm_finite(
    a: &ComplexMatrix,
    trans_a: bool,
    b: &ComplexMatrix,
    trans_b: bool,
) -> ComplexMatrix {
    let lhs = if trans_a { a.transpose() } else { a.clone() };
    let rhs = if trans_b { b.transpose() } else { b.clone() };
    let m = lhs.rows;
    let k_dim = lhs.cols;
    let n = rhs.cols;
    let mut out = ComplexMatrix::zeros(m, n);
    for j in 0..n {
        for p in 0..k_dim {
            let bpj = rhs.get(p, j);
            if bpj == Complex64::ZERO {
                continue;
            }
            for i in 0..m {
                let cur = out.get(i, j);
                out.set(i, j, cur.add(lhs.get(i, p).mul(bpj)));
            }
        }
    }
    out
}

/// Multiplies complex matrices `lhs %*% rhs`, preserving R `NA`/`NaN`/`Inf` propagation when non-finite.
///
/// # Arguments
/// * `lhs` - Left `m x k` [`ComplexMatrix`].
/// * `rhs` - Right `k x n` [`ComplexMatrix`].
///
/// # Returns
/// `m x n` product [`ComplexMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] (`"non-conformable arguments"`) when `lhs.cols != rhs.rows`.
pub fn complex_matmul(lhs: &ComplexMatrix, rhs: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    if lhs.cols != rhs.rows {
        return Err(rt_err("non-conformable arguments"));
    }
    if lhs.data.iter().all(|z| z.is_finite()) && rhs.data.iter().all(|z| z.is_finite()) {
        return Ok(default_zgemm_finite(lhs, false, rhs, false));
    }
    let mut out = ComplexMatrix::zeros(lhs.rows, rhs.cols);
    for j in 0..rhs.cols {
        for i in 0..lhs.rows {
            let mut acc = Complex64::ZERO;
            for p in 0..lhs.cols {
                acc = acc.add(lhs.get(i, p).mul(rhs.get(p, j)));
            }
            out.set(i, j, acc);
        }
    }
    Ok(out)
}

/// Evaluates R's unconjugated `crossprod(lhs, rhs) = t(lhs) %*% rhs` on complex matrices.
///
/// # Arguments
/// * `lhs` - Left `k x m` [`ComplexMatrix`].
/// * `rhs` - Right `k x n` [`ComplexMatrix`].
///
/// # Returns
/// `m x n` product [`ComplexMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] when `lhs.rows != rhs.rows`.
pub fn complex_crossprod(lhs: &ComplexMatrix, rhs: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    if lhs.rows != rhs.rows {
        return Err(rt_err("non-conformable arguments"));
    }
    if lhs.data.iter().all(|z| z.is_finite()) && rhs.data.iter().all(|z| z.is_finite()) {
        return Ok(default_zgemm_finite(lhs, true, rhs, false));
    }
    complex_matmul(&lhs.transpose(), rhs)
}

/// Evaluates R's unconjugated `tcrossprod(lhs, rhs) = lhs %*% t(rhs)` on complex matrices.
///
/// # Arguments
/// * `lhs` - Left `m x k` [`ComplexMatrix`].
/// * `rhs` - Right `n x k` [`ComplexMatrix`].
///
/// # Returns
/// `m x n` product [`ComplexMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] when `lhs.cols != rhs.cols`.
pub fn complex_tcrossprod(lhs: &ComplexMatrix, rhs: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    if lhs.cols != rhs.cols {
        return Err(rt_err("non-conformable arguments"));
    }
    if lhs.data.iter().all(|z| z.is_finite()) && rhs.data.iter().all(|z| z.is_finite()) {
        return Ok(default_zgemm_finite(lhs, false, rhs, true));
    }
    complex_matmul(lhs, &rhs.transpose())
}

/// Pure-Rust partial-pivoted complex `LU` factorization $P A = L U$ on a pre-validated square finite matrix.
///
/// # Arguments
/// * `a` - Square finite [`ComplexMatrix`].
///
/// # Returns
/// `(lu_packed, perm_0based, sign)` where `sign` is `+1`, `-1`, or `0` (singular).
fn complex_lu_finite_square(a: &ComplexMatrix) -> (ComplexMatrix, Vec<usize>, i32) {
    let n = a.rows;
    let mut lu = a.clone();
    let mut perm: Vec<usize> = (0..n).collect();
    let mut sign: i32 = 1;
    for k in 0..n {
        let mut piv_row = k;
        let mut piv_abs = lu.get(k, k).abs();
        for i in k.saturating_add(1)..n {
            let cand = lu.get(i, k).abs();
            if cand > piv_abs {
                piv_abs = cand;
                piv_row = i;
            }
        }
        if piv_abs == 0.0 {
            return (lu, perm, 0);
        }
        if piv_row != k {
            perm.swap(k, piv_row);
            sign = sign.wrapping_neg();
            for c in 0..n {
                let tmp = lu.get(k, c);
                lu.set(k, c, lu.get(piv_row, c));
                lu.set(piv_row, c, tmp);
            }
        }
        let diag = lu.get(k, k);
        for i in k.saturating_add(1)..n {
            let mult = lu.get(i, k).div(diag);
            lu.set(i, k, mult);
            for j in k.saturating_add(1)..n {
                let cur = lu.get(i, j);
                lu.set(i, j, cur.sub(mult.mul(lu.get(k, j))));
            }
        }
    }
    (lu, perm, sign)
}

/// Pure-Rust partial-pivoted complex `LU` factorization $P A = L U$.
///
/// # Arguments
/// * `a` - Square finite [`ComplexMatrix`].
///
/// # Returns
/// `(lu_packed, perm_0based, sign)` where `sign` is `+1`, `-1`, or `0` (singular).
///
/// # Errors
/// Propagates non-square or non-finite input errors.
pub fn clean_room_complex_lu(a: &ComplexMatrix) -> RookResult<(ComplexMatrix, Vec<usize>, i32)> {
    let _ = a.ensure_square("LU")?;
    a.ensure_all_finite("LU")?;
    Ok(complex_lu_finite_square(a))
}

/// Pure-Rust complex `LU` linear solver (`A * X = B`).
///
/// # Arguments
/// * `a` - Square coefficient [`ComplexMatrix`].
/// * `b` - Right-hand side [`ComplexMatrix`].
///
/// # Returns
/// Solution [`ComplexMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] on singular or non-conformable inputs.
pub fn clean_room_complex_lu_solve(
    a: &ComplexMatrix,
    b: &ComplexMatrix,
) -> RookResult<ComplexMatrix> {
    let n = a.ensure_square("solve")?;
    a.ensure_all_finite("solve")?;
    b.ensure_all_finite("solve")?;
    if b.rows != n {
        return Err(rt_err("non-conformable arguments in complex solve"));
    }
    if n == 0 || b.cols == 0 {
        return Ok(ComplexMatrix::zeros(n, b.cols));
    }
    let (lu, perm, sign) = complex_lu_finite_square(a);
    if sign == 0 {
        return Err(rt_err("Lapack routine zgesv: system is exactly singular"));
    }
    let mut max_d: f64 = 0.0;
    let mut min_d = f64::INFINITY;
    for i in 0..n {
        let d = lu.get(i, i).abs();
        max_d = max_d.max(d);
        min_d = min_d.min(d);
    }
    if min_d <= f64::EPSILON * max_d {
        return Err(rt_err(
            "system is computationally singular: reciprocal condition number ~ 0",
        ));
    }
    let mut x = ComplexMatrix::zeros(n, b.cols);
    for rhs_col in 0..b.cols {
        for i in 0..n {
            let src_r = perm.get(i).copied().unwrap_or(i);
            let mut sum = b.get(src_r, rhs_col);
            for j in 0..i {
                sum = sum.sub(lu.get(i, j).mul(x.get(j, rhs_col)));
            }
            x.set(i, rhs_col, sum);
        }
        let mut ii = n;
        while ii > 0 {
            ii = ii.saturating_sub(1);
            let mut sum = x.get(ii, rhs_col);
            for j in ii.saturating_add(1)..n {
                sum = sum.sub(lu.get(ii, j).mul(x.get(j, rhs_col)));
            }
            x.set(ii, rhs_col, sum.div(lu.get(ii, ii)));
        }
    }
    Ok(x)
}

/// Solves `A * X = B` for square complex `A` via the active [`ComplexLapackBackend`].
///
/// # Arguments
/// * `a` - Square `n x n` [`ComplexMatrix`].
/// * `b` - Right-hand side `n x nrhs` [`ComplexMatrix`].
///
/// # Returns
/// Solution `n x nrhs` [`ComplexMatrix`].
///
/// # Errors
/// Propagates non-square, non-conformable, non-finite, or singular system errors.
pub fn complex_solve(a: &ComplexMatrix, b: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    let n = a.ensure_square("solve")?;
    a.ensure_all_finite("solve")?;
    b.ensure_all_finite("solve")?;
    if b.rows != n {
        return Err(rt_err("non-conformable arguments in 'solve'"));
    }
    default_zsolve_square(a, b)
}

/// Computes the matrix inverse $A^{-1}$ of square complex matrix `a`.
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
///
/// # Returns
/// Inverse [`ComplexMatrix`].
///
/// # Errors
/// Propagates non-square, non-finite, or singular errors.
pub fn complex_invert(a: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    let n = a.ensure_square("solve")?;
    complex_solve(a, &ComplexMatrix::identity(n))
}

/// Computes the complex determinant $\det(A)$ of a square [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
///
/// # Returns
/// Complex determinant (`Complex64::ONE` for `0 x 0`, `Complex64::ZERO` if singular).
///
/// # Errors
/// Propagates non-square or non-finite errors.
pub fn complex_det(a: &ComplexMatrix) -> RookResult<Complex64> {
    let n = a.ensure_square("det")?;
    a.ensure_all_finite("det")?;
    let (lu, _, sign) = complex_lu_finite_square(a);
    if sign == 0 {
        return Ok(Complex64::ZERO);
    }
    let mut prod = Complex64::new(f64::from(sign), 0.0);
    for i in 0..n {
        prod = prod.mul(lu.get(i, i));
    }
    Ok(prod)
}

/// Solves a complex triangular system (`backsolve` / `forwardsolve`) on leading `k x k` submatrix.
///
/// # Arguments
/// * `tri` - Coefficient matrix containing the triangular factor.
/// * `b` - Right-hand side `k x nrhs` [`ComplexMatrix`].
/// * `k` - Leading system order (`1 <= k <= min(tri.rows, tri.cols)`).
/// * `upper_tri` - `true` to read the upper triangle of `tri`, `false` for lower triangle.
/// * `transpose` - `true` to solve $T^T X = B$ (unconjugated transpose per R's `backsolve`), `false` for $T X = B$.
///
/// # Returns
/// `k x b.cols` solution [`ComplexMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] on invalid `k`, non-conformable `b`, or zero diagonal pivot.
pub fn complex_triangular_solve(
    tri: &ComplexMatrix,
    b: &ComplexMatrix,
    k: usize,
    upper_tri: bool,
    transpose: bool,
) -> RookResult<ComplexMatrix> {
    if k == 0 || k > tri.rows.min(tri.cols) || b.rows < k {
        return Err(rt_err(
            "invalid 'k' or non-conformable 'x' in triangular solve",
        ));
    }
    tri.ensure_all_finite("backsolve")?;
    b.ensure_all_finite("backsolve")?;
    let effective_upper = upper_tri ^ transpose;
    let elem = |r: usize, c: usize| -> Complex64 {
        if transpose {
            tri.get(c, r)
        } else {
            tri.get(r, c)
        }
    };
    let mut x = ComplexMatrix::zeros(k, b.cols);
    for col in 0..b.cols {
        if effective_upper {
            let mut ii = k;
            while ii > 0 {
                ii = ii.saturating_sub(1);
                let diag = elem(ii, ii);
                if diag.abs() == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'backsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(ii, col);
                for j in ii.saturating_add(1)..k {
                    sum = sum.sub(elem(ii, j).mul(x.get(j, col)));
                }
                x.set(ii, col, sum.div(diag));
            }
        } else {
            for i in 0..k {
                let diag = elem(i, i);
                if diag.abs() == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'forwardsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(i, col);
                for j in 0..i {
                    sum = sum.sub(elem(i, j).mul(x.get(j, col)));
                }
                x.set(i, col, sum.div(diag));
            }
        }
    }
    Ok(x)
}

/// Compact Householder `QR` factorization of a complex matrix ($A P = Q R$).
#[derive(Debug, Clone, PartialEq)]
pub struct ComplexCompactQr {
    /// Original row count `m`.
    pub rows: usize,
    /// Original column count `n`.
    pub cols: usize,
    /// Numerical column rank.
    pub rank: usize,
    /// Packed `R` (upper triangle) and scaled Householder vectors (strictly below diagonal).
    pub qr_packed: ComplexMatrix,
    /// R-compatible `$qraux` vector of length `min(m, n)` (first Householder component / reflector metadata).
    pub qraux: Vec<Complex64>,
    /// Householder scalar factors `tau_k` (`H_k = I - tau_k * v_k * v_k^H` with `v_k[k] = 1`).
    pub tau: Vec<Complex64>,
    /// `1`-based column permutation indices of length `n`.
    pub pivot: Vec<i32>,
    /// Whether `LAPACK = TRUE` pivoting mode was requested.
    pub use_lapack: bool,
}

/// Computes column-pivoted complex Householder `QR` factorization $A P = Q R$.
///
/// # Arguments
/// * `a` - Input `m x n` [`ComplexMatrix`].
/// * `tol` - Rank-detection tolerance (`1e-7` in R's `qr.default`).
/// * `use_lapack` - `true` for full max-norm column pivoting (`LAPACK = TRUE`), `false` for tolerance-gated pivoting.
///
/// # Returns
/// [`ComplexCompactQr`] storing `R`, normalized reflectors (`v_k[k] = 1`), `tau`, `qraux`, `pivot`, and `rank`.
///
/// # Errors
/// Propagates non-finite input errors.
/// Computes column-pivoted complex Householder `QR` on a pre-validated finite [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Finite `m x n` [`ComplexMatrix`].
/// * `tol` - Rank-detection tolerance.
/// * `use_lapack` - `true` for full max-norm column pivoting, `false` for LINPACK tolerance rotation.
///
/// # Returns
/// [`ComplexCompactQr`].
#[allow(clippy::too_many_lines)]
fn complex_qr_finite(a: &ComplexMatrix, tol: f64, use_lapack: bool) -> ComplexCompactQr {
    let m = a.rows;
    let n = a.cols;
    let k_lim = m.min(n);
    let mut work = a.clone();
    let mut pivot: Vec<i32> = (1..=n).map(|j| i32::try_from(j).unwrap_or(1)).collect();
    let mut orig_norms = vec![0.0_f64; n];
    for c in 0..n {
        let mut s = 0.0_f64;
        for r in 0..m {
            s = s.hypot(work.get(r, c).abs());
        }
        crate::sparse::slice_set_copy(&mut orig_norms, c, s);
    }
    let mut tau = vec![Complex64::ZERO; k_lim];
    let mut qraux = vec![Complex64::ZERO; k_lim];
    let mut active_cols = n;
    let mut k: usize = 0;
    while k < k_lim && k < active_cols {
        if use_lapack {
            let mut best_c = k;
            let mut best_norm = -1.0_f64;
            for c in k..n {
                let mut cn = 0.0_f64;
                for r in k..m {
                    cn = cn.hypot(work.get(r, c).abs());
                }
                if cn > best_norm {
                    best_norm = cn;
                    best_c = c;
                }
            }
            if best_c != k {
                pivot.swap(k, best_c);
                orig_norms.swap(k, best_c);
                for r in 0..m {
                    let tmp = work.get(r, k);
                    work.set(r, k, work.get(r, best_c));
                    work.set(r, best_c, tmp);
                }
            }
        } else {
            // LINPACK-style deferred rotation of negligible columns to the right
            loop {
                let mut cn = 0.0_f64;
                for r in k..m {
                    cn = cn.hypot(work.get(r, k).abs());
                }
                let on = orig_norms.get(k).copied().unwrap_or(0.0);
                if k.saturating_add(1) < active_cols && (on == 0.0 || cn < tol * on) {
                    // Cyclic left shift columns `k..active_cols`
                    let saved_piv = pivot.get(k).copied().unwrap_or(1);
                    let saved_on = on;
                    let saved_col: Vec<Complex64> = (0..m).map(|r| work.get(r, k)).collect();
                    for c in k..active_cols.saturating_sub(1) {
                        let next_c = c.saturating_add(1);
                        let np = pivot.get(next_c).copied().unwrap_or(1);
                        let no = orig_norms.get(next_c).copied().unwrap_or(0.0);
                        let _ = pivot.get_mut(c).map(|s| *s = np);
                        let _ = orig_norms.get_mut(c).map(|s| *s = no);
                        for r in 0..m {
                            work.set(r, c, work.get(r, next_c));
                        }
                    }
                    let last = active_cols.saturating_sub(1);
                    let _ = pivot.get_mut(last).map(|s| *s = saved_piv);
                    let _ = orig_norms.get_mut(last).map(|s| *s = saved_on);
                    for (r, &sv) in saved_col.iter().enumerate() {
                        work.set(r, last, sv);
                    }
                    active_cols = last;
                } else {
                    break;
                }
            }
        }

        // Form complex Householder reflector on `work[k..m, k]` so `(I - tau * v * v^H) x = beta * e_1`
        let alpha = work.get(k, k);
        let mut tail_norm = 0.0_f64;
        for r in k.saturating_add(1)..m {
            tail_norm = tail_norm.hypot(work.get(r, k).abs());
        }
        let full_norm = alpha.abs().hypot(tail_norm);
        if tail_norm == 0.0 && alpha.im == 0.0 {
            let _ = tau.get_mut(k).map(|s| *s = Complex64::ZERO);
            let _ = qraux.get_mut(k).map(|s| *s = Complex64::ZERO);
        } else {
            let phase = if alpha.abs() == 0.0 {
                Complex64::ONE
            } else {
                alpha.scale(1.0 / alpha.abs())
            };
            let beta = phase.scale(-full_norm);
            let v0 = alpha.sub(beta);
            let tau_k = v0.div(beta.neg());
            for r in k.saturating_add(1)..m {
                work.set(r, k, work.get(r, k).div(v0));
            }
            work.set(k, k, beta);
            let _ = tau.get_mut(k).map(|s| *s = tau_k);
            let _ = qraux.get_mut(k).map(|s| *s = tau_k);

            // Apply `I - tau_k * v * v^H` to trailing columns `k+1..n`
            for c in k.saturating_add(1)..n {
                let mut dot = work.get(k, c);
                for r in k.saturating_add(1)..m {
                    dot = dot.add(work.get(r, k).conj().mul(work.get(r, c)));
                }
                let scaled = tau_k.conj().mul(dot);
                work.set(k, c, work.get(k, c).sub(scaled));
                for r in k.saturating_add(1)..m {
                    let cur = work.get(r, c);
                    work.set(r, c, cur.sub(work.get(r, k).mul(scaled)));
                }
            }
        }
        k = k.saturating_add(1);
    }

    let r00 = work.get(0, 0).abs();
    let thresh = if r00 > 0.0 {
        tol.max(f64::EPSILON) * r00
    } else {
        0.0
    };
    let mut rank: usize = 0;
    for i in 0..k_lim {
        if work.get(i, i).abs() > thresh {
            rank = rank.saturating_add(1);
        } else if !use_lapack {
            break;
        }
    }
    ComplexCompactQr {
        rows: m,
        cols: n,
        rank,
        qr_packed: work,
        qraux,
        tau,
        pivot,
        use_lapack,
    }
}

/// Computes column-pivoted complex Householder `QR` factorization $A P = Q R$.
///
/// # Arguments
/// * `a` - Input `m x n` [`ComplexMatrix`].
/// * `tol` - Rank-detection tolerance (`1e-7` in R's `qr.default`).
/// * `use_lapack` - `true` for full max-norm column pivoting (`LAPACK = TRUE`), `false` for tolerance-gated pivoting.
///
/// # Returns
/// [`ComplexCompactQr`] storing `R`, normalized reflectors (`v_k[k] = 1`), `tau`, `qraux`, `pivot`, and `rank`.
///
/// # Errors
/// Propagates non-finite input errors.
pub fn complex_qr(a: &ComplexMatrix, tol: f64, use_lapack: bool) -> RookResult<ComplexCompactQr> {
    a.ensure_all_finite("qr")?;
    Ok(complex_qr_finite(a, tol, use_lapack))
}

/// Applies $Q y$ (`adjoint = false`) or $Q^H y$ (`adjoint = true`) on conformable finite `y`.
///
/// # Arguments
/// * `qr` - Complex `QR` decomposition.
/// * `y` - Finite `qr.rows x nrhs` [`ComplexMatrix`].
/// * `adjoint` - `true` for $Q^H y$, `false` for $Q y$.
///
/// # Returns
/// Transformed [`ComplexMatrix`].
fn complex_qr_apply_q_finite(
    qr: &ComplexCompactQr,
    y: &ComplexMatrix,
    adjoint: bool,
) -> ComplexMatrix {
    let m = qr.rows;
    let k_lim = qr.tau.len().min(m.min(qr.cols));
    let mut out = y.clone();
    let steps: Vec<usize> = if adjoint {
        (0..k_lim).collect()
    } else {
        (0..k_lim).rev().collect()
    };
    for k in steps {
        let tau_k = qr.tau.get(k).copied().unwrap_or(Complex64::ZERO);
        if tau_k == Complex64::ZERO {
            continue;
        }
        let eff_tau = if adjoint { tau_k.conj() } else { tau_k };
        for col in 0..out.cols {
            let mut dot = out.get(k, col);
            for r in k.saturating_add(1)..m {
                dot = dot.add(qr.qr_packed.get(r, k).conj().mul(out.get(r, col)));
            }
            let scaled = eff_tau.mul(dot);
            out.set(k, col, out.get(k, col).sub(scaled));
            for r in k.saturating_add(1)..m {
                let cur = out.get(r, col);
                out.set(r, col, cur.sub(qr.qr_packed.get(r, k).mul(scaled)));
            }
        }
    }
    out
}

/// Applies $Q y$ (`adjoint = false`) or $Q^H y$ (`adjoint = true`) for a [`ComplexCompactQr`].
///
/// # Arguments
/// * `qr` - Complex `QR` decomposition.
/// * `y` - Right-hand side `m x nrhs` [`ComplexMatrix`].
/// * `adjoint` - `true` for `qr.qty` ($Q^H y$), `false` for `qr.qy` ($Q y$).
///
/// # Returns
/// Transformed `m x nrhs` [`ComplexMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `y.rows != qr.rows` or `y` is non-finite.
pub fn complex_qr_apply_q(
    qr: &ComplexCompactQr,
    y: &ComplexMatrix,
    adjoint: bool,
) -> RookResult<ComplexMatrix> {
    if y.rows != qr.rows {
        return Err(rt_err("'qr' and 'y' must have the same number of rows"));
    }
    y.ensure_all_finite("qr.qy")?;
    Ok(complex_qr_apply_q_finite(qr, y, adjoint))
}

/// Materializes unitary factor `Q` (`m x m` when `complete = true`, else `m x min(m, n)`).
///
/// # Arguments
/// * `qr` - Complex `QR` decomposition.
/// * `complete` - Whether to return all `m` columns.
///
/// # Returns
/// Unitary `Q` [`ComplexMatrix`].
///
/// # Errors
/// Propagates internal dimension errors.
pub fn complex_qr_q(qr: &ComplexCompactQr, complete: bool) -> RookResult<ComplexMatrix> {
    let q_cols = if complete {
        qr.rows
    } else {
        qr.rows.min(qr.cols)
    };
    let mut seed = ComplexMatrix::zeros(qr.rows, q_cols);
    for i in 0..q_cols.min(qr.rows) {
        seed.set(i, i, Complex64::ONE);
    }
    Ok(complex_qr_apply_q_finite(qr, &seed, false))
}

/// Extracts upper-triangular factor `R` (`m x n` when `complete = true`, else `min(m, n) x n`).
///
/// # Arguments
/// * `qr` - Complex `QR` decomposition.
/// * `complete` - Whether to pad `R` to `m` rows when `m > n`.
///
/// # Returns
/// Upper-triangular `R` [`ComplexMatrix`].
#[must_use]
pub fn complex_qr_r(qr: &ComplexCompactQr, complete: bool) -> ComplexMatrix {
    let r_rows = if complete {
        qr.rows
    } else {
        qr.rows.min(qr.cols)
    };
    let mut r_mat = ComplexMatrix::zeros(r_rows, qr.cols);
    for c in 0..qr.cols {
        for r in 0..r_rows.min(c.saturating_add(1)) {
            r_mat.set(r, c, qr.qr_packed.get(r, c));
        }
    }
    r_mat
}

/// Computes least-squares coefficients `qr.coef(qr, y)` for a [`ComplexCompactQr`].
///
/// # Arguments
/// * `qr` - Complex `QR` decomposition.
/// * `y` - Right-hand side `m x nrhs` [`ComplexMatrix`].
///
/// # Returns
/// `n x nrhs` coefficient [`ComplexMatrix`] (with `NaN` markers for rank-deficient unestimated slots).
///
/// # Errors
/// Propagates row-count mismatch or zero-pivot errors.
pub fn complex_qr_coef(qr: &ComplexCompactQr, y: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    let qty = complex_qr_apply_q(qr, y, true)?;
    let r_eff = qr.rank.min(qr.rows.min(qr.cols));
    let mut piv_sol = ComplexMatrix::zeros(qr.cols, y.cols);
    if r_eff > 0 {
        let sub = complex_triangular_solve(&qr.qr_packed, &qty, r_eff, true, false)?;
        for col in 0..y.cols {
            for r in 0..r_eff {
                piv_sol.set(r, col, sub.get(r, col));
            }
        }
    }
    for col in 0..y.cols {
        for r in r_eff..qr.cols {
            piv_sol.set(r, col, Complex64::new(f64::NAN, f64::NAN));
        }
    }
    let mut out = ComplexMatrix::zeros(qr.cols, y.cols);
    for j in 0..qr.cols {
        let orig_idx = qr
            .pivot
            .get(j)
            .and_then(|&p| usize::try_from(p.saturating_sub(1)).ok())
            .unwrap_or(j);
        for col in 0..y.cols {
            out.set(orig_idx, col, piv_sol.get(j, col));
        }
    }
    Ok(out)
}

/// Complex Singular Value Decomposition ($A = U \operatorname{diag}(d) V^H$).
#[derive(Debug, Clone, PartialEq)]
pub struct ComplexSvd {
    /// Non-negative real singular values sorted in descending order (`min(m, n)`).
    pub d: Vec<f64>,
    /// Left singular vectors `U` (`m x min(m, n)`).
    pub u: ComplexMatrix,
    /// Right singular vectors `V` (`n x min(m, n)`).
    pub v: ComplexMatrix,
}

/// Computes clean-room complex SVD ($A = U \operatorname{diag}(d) V^H$) via one-sided Hestenes-Jacobi rotations.
///
/// # Arguments
/// * `a` - Input `m x n` [`ComplexMatrix`].
///
/// # Returns
/// [`ComplexSvd`] with descending singular values `d` and unitary `u`, `v`.
///
/// # Errors
/// Propagates non-finite input errors.
/// Computes clean-room complex SVD on a pre-validated finite [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Finite `m x n` [`ComplexMatrix`].
///
/// # Returns
/// [`ComplexSvd`] with descending singular values `d` and unitary `u`, `v`.
#[allow(
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines
)]
fn complex_svd_finite(a: &ComplexMatrix) -> ComplexSvd {
    let m = a.rows;
    let n = a.cols;
    let k = m.min(n);
    if k == 0 {
        return ComplexSvd {
            d: Vec::new(),
            u: ComplexMatrix::zeros(m, 0),
            v: ComplexMatrix::zeros(n, 0),
        };
    }
    if m < n {
        let adj_svd = complex_svd_finite(&a.adjoint());
        return ComplexSvd {
            d: adj_svd.d,
            u: adj_svd.v,
            v: adj_svd.u,
        };
    }

    let mut w = a.clone();
    let mut v = ComplexMatrix::identity(n);
    let max_sweeps: usize = 80;
    for _ in 0..max_sweeps {
        let mut converged = true;
        for p in 0..n {
            for q in p.saturating_add(1)..n {
                let mut g_pp = 0.0_f64;
                let mut g_qq = 0.0_f64;
                let mut g_pq = Complex64::ZERO;
                for r in 0..m {
                    let wp = w.get(r, p);
                    let wq = w.get(r, q);
                    g_pp += wp.abs_sq();
                    g_qq += wq.abs_sq();
                    g_pq = g_pq.add(wp.conj().mul(wq));
                }
                let off = g_pq.abs();
                if off <= 1e-14 * (g_pp * g_qq).sqrt() {
                    continue;
                }
                converged = false;
                let phase = g_pq.scale(1.0 / off);
                let zeta = (g_qq - g_pp) / (2.0 * off);
                let t = if zeta >= 0.0 {
                    1.0 / (zeta + 1.0_f64.hypot(zeta))
                } else {
                    -1.0 / (-zeta + 1.0_f64.hypot(zeta))
                };
                let c = 1.0 / 1.0_f64.hypot(t);
                let s = c * t;
                // Unitary rotation `[c, s * phase; -s * conj(phase), c]` orthogonalizes columns `p, q`
                let sp = phase.scale(s);
                let sm = phase.conj().scale(-s);
                for r in 0..m {
                    let wp = w.get(r, p);
                    let wq = w.get(r, q);
                    w.set(r, p, wp.scale(c).add(wq.mul(sm)));
                    w.set(r, q, wp.mul(sp).add(wq.scale(c)));
                }
                for r in 0..n {
                    let vp = v.get(r, p);
                    let vq = v.get(r, q);
                    v.set(r, p, vp.scale(c).add(vq.mul(sm)));
                    v.set(r, q, vp.mul(sp).add(vq.scale(c)));
                }
            }
        }
        if converged {
            break;
        }
    }

    let mut col_norms: Vec<(usize, f64)> = (0..n)
        .map(|c| {
            let mut nm = 0.0_f64;
            for r in 0..m {
                nm = nm.hypot(w.get(r, c).abs());
            }
            (c, nm)
        })
        .collect();
    col_norms.sort_by(|a_pair, b_pair| b_pair.1.total_cmp(&a_pair.1));

    let mut d = Vec::with_capacity(k);
    let mut u = ComplexMatrix::zeros(m, k);
    let mut v_sorted = ComplexMatrix::zeros(n, k);
    for (out_c, &(src_c, sigma)) in col_norms.iter().take(k).enumerate() {
        d.push(sigma);
        for r in 0..n {
            v_sorted.set(r, out_c, v.get(r, src_c));
        }
        if sigma > 0.0 {
            let inv_s = 1.0 / sigma;
            for r in 0..m {
                u.set(r, out_c, w.get(r, src_c).scale(inv_s));
            }
        } else {
            u.set(out_c, out_c, Complex64::ONE);
        }
    }
    ComplexSvd { d, u, v: v_sorted }
}

/// Computes clean-room complex SVD ($A = U \operatorname{diag}(d) V^H$) via one-sided Hestenes-Jacobi rotations.
///
/// # Arguments
/// * `a` - Input `m x n` [`ComplexMatrix`].
///
/// # Returns
/// [`ComplexSvd`] with descending singular values `d` and unitary `u`, `v`.
///
/// # Errors
/// Propagates non-finite input errors.
pub fn complex_svd(a: &ComplexMatrix) -> RookResult<ComplexSvd> {
    a.ensure_all_finite("svd")?;
    Ok(complex_svd_finite(a))
}

/// Complex Schur decomposition ($A = Q T Q^H$ with upper-triangular $T$ and unitary $Q$).
#[derive(Debug, Clone, PartialEq)]
pub struct ComplexSchur {
    /// Upper-triangular Schur form $T$.
    pub t: ComplexMatrix,
    /// Unitary Schur vectors $Q$.
    pub q: ComplexMatrix,
    /// Eigenvalues along the diagonal of $T$.
    pub values: Vec<Complex64>,
}

/// Computes complex Schur decomposition $A = Q T Q^H$ via unitary Hessenberg reduction and
/// Wilkinson-shifted `QR` iteration.
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
///
/// # Returns
/// [`ComplexSchur`] `(T, Q, values)`.
///
/// # Errors
/// Propagates non-square or non-finite input errors.
/// Computes complex Schur decomposition on a pre-validated square finite [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Square finite [`ComplexMatrix`].
/// * `max_total` - Maximum total Wilkinson `QR` sweep count.
///
/// # Returns
/// [`ComplexSchur`] `(T, Q, values)`.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
fn complex_schur_finite_square(a: &ComplexMatrix, max_total: usize) -> ComplexSchur {
    let n = a.rows;
    if n == 0 {
        return ComplexSchur {
            t: ComplexMatrix::zeros(0, 0),
            q: ComplexMatrix::zeros(0, 0),
            values: Vec::new(),
        };
    }
    let mut h = a.clone();
    let mut q = ComplexMatrix::identity(n);

    // 1. Unitary Householder reduction to upper Hessenberg form `H = Q^H A Q`
    for k in 0..n.saturating_sub(2) {
        let k1 = k.saturating_add(1);
        let alpha = h.get(k1, k);
        let mut tail_norm = 0.0_f64;
        for r in k.saturating_add(2)..n {
            tail_norm = tail_norm.hypot(h.get(r, k).abs());
        }
        if tail_norm == 0.0 && alpha.im == 0.0 {
            continue;
        }
        let full_norm = alpha.abs().hypot(tail_norm);
        let phase = if alpha.abs() == 0.0 {
            Complex64::ONE
        } else {
            alpha.scale(1.0 / alpha.abs())
        };
        let beta = phase.scale(-full_norm);
        let v0 = alpha.sub(beta);
        let tau = v0.div(beta.neg());
        let mut v = vec![Complex64::ZERO; n.saturating_sub(k1)];
        let _ = v.get_mut(0).map(|s| *s = Complex64::ONE);
        for (idx, r) in (k.saturating_add(2)..n).enumerate() {
            let _ = v
                .get_mut(idx.saturating_add(1))
                .map(|s| *s = h.get(r, k).div(v0));
        }

        // Left reflection `H[k1..n, k..n] -= conj(tau) * v * (v^H * H[k1..n, k..n])`
        for c in k..n {
            let mut dot = Complex64::ZERO;
            for (vi, &vv) in v.iter().enumerate() {
                dot = dot.add(vv.conj().mul(h.get(k1.saturating_add(vi), c)));
            }
            let scaled = tau.conj().mul(dot);
            for (vi, &vv) in v.iter().enumerate() {
                let row = k1.saturating_add(vi);
                h.set(row, c, h.get(row, c).sub(vv.mul(scaled)));
            }
        }
        for r in k.saturating_add(2)..n {
            h.set(r, k, Complex64::ZERO);
        }
        // Right reflection `H[0..n, k1..n] -= (H[0..n, k1..n] * v) * (tau * v^H)`
        for r in 0..n {
            let mut dot = Complex64::ZERO;
            for (vi, &vv) in v.iter().enumerate() {
                dot = dot.add(h.get(r, k1.saturating_add(vi)).mul(vv));
            }
            let scaled = dot.mul(tau);
            for (vi, &vv) in v.iter().enumerate() {
                let col = k1.saturating_add(vi);
                h.set(r, col, h.get(r, col).sub(scaled.mul(vv.conj())));
            }
        }
        // Accumulate into `Q[0..n, k1..n]`
        for r in 0..n {
            let mut dot = Complex64::ZERO;
            for (vi, &vv) in v.iter().enumerate() {
                dot = dot.add(q.get(r, k1.saturating_add(vi)).mul(vv));
            }
            let scaled = dot.mul(tau);
            for (vi, &vv) in v.iter().enumerate() {
                let col = k1.saturating_add(vi);
                q.set(r, col, q.get(r, col).sub(scaled.mul(vv.conj())));
            }
        }
    }

    // 2. Single-shift complex Wilkinson Givens `QR` sweeps on active Hessenberg window `0..=hi`
    let mut hi = n.saturating_sub(1);
    let mut iter_on_hi: usize = 0;
    let mut total_iters: usize = 0;
    while hi > 0 && total_iters < max_total {
        total_iters = total_iters.saturating_add(1);
        // Deflate converged subdiagonals
        let mut lo = hi;
        while lo > 0 {
            let prev = lo.saturating_sub(1);
            let sub = h.get(lo, prev).abs();
            let scale = (h.get(prev, prev).abs() + h.get(lo, lo).abs()).max(1e-30);
            if sub <= 1e-13 * scale {
                h.set(lo, prev, Complex64::ZERO);
                break;
            }
            lo = prev;
        }
        if lo == hi {
            hi = hi.saturating_sub(1);
            iter_on_hi = 0;
            continue;
        }

        iter_on_hi = iter_on_hi.saturating_add(1);
        let shift = if iter_on_hi.is_multiple_of(10) {
            // Exceptional shift breaking symmetry cycles (e.g. permutation / companion matrices)
            let prev = hi.saturating_sub(1);
            Complex64::new(
                h.get(hi, prev).abs() * 0.75,
                h.get(hi, prev).abs() * -0.4375,
            )
        } else {
            // Complex Wilkinson 2x2 trailing eigenvalue closest to `H[hi, hi]`
            let p = hi.saturating_sub(1);
            let a11 = h.get(p, p);
            let a12 = h.get(p, hi);
            let a21 = h.get(hi, p);
            let a22 = h.get(hi, hi);
            let half_diff = a11.sub(a22).scale(0.5);
            let disc = half_diff.mul(half_diff).add(a12.mul(a21)).sqrt();
            let l1 = a11.add(a22).scale(0.5).add(disc);
            let l2 = a11.add(a22).scale(0.5).sub(disc);
            if l1.sub(a22).abs() <= l2.sub(a22).abs() {
                l1
            } else {
                l2
            }
        };

        // Shifted QR step `H - shift * I = U * R; H := R * U + shift * I` on `lo..=hi`
        let mut cs_list: Vec<(usize, f64, Complex64)> = Vec::with_capacity(hi.saturating_sub(lo));
        for i in lo..=hi {
            h.set(i, i, h.get(i, i).sub(shift));
        }
        for i in lo..hi {
            let i1 = i.saturating_add(1);
            let f = h.get(i, i);
            let g = h.get(i1, i);
            let r_norm = f.abs().hypot(g.abs());
            // Choose unitary `G` with `G * [f; g] = [r_phase * r_norm; 0]` (`g != 0` on active unreduced `lo..hi`)
            let f_phase = if f.abs() == 0.0 {
                Complex64::ONE
            } else {
                f.scale(1.0 / f.abs())
            };
            let c = f.abs() / r_norm;
            let s = f_phase.mul(g.conj()).scale(1.0 / r_norm);
            cs_list.push((i, c, s));

            for col in i..n {
                let top = h.get(i, col);
                let bot = h.get(i1, col);
                h.set(i, col, top.scale(c).add(s.mul(bot)));
                h.set(i1, col, s.conj().neg().mul(top).add(bot.scale(c)));
            }
            h.set(i1, i, Complex64::ZERO);
        }
        // Right-multiply by `G^H` (`[c, -s; conj(s), c]`)
        for &(i, c, s) in &cs_list {
            let i1 = i.saturating_add(1);
            for row in 0..=i1 {
                let left = h.get(row, i);
                let right = h.get(row, i1);
                h.set(row, i, left.scale(c).add(right.mul(s.conj())));
                h.set(row, i1, left.mul(s.neg()).add(right.scale(c)));
            }
            for row in 0..n {
                let ql = q.get(row, i);
                let qr_v = q.get(row, i1);
                q.set(row, i, ql.scale(c).add(qr_v.mul(s.conj())));
                q.set(row, i1, ql.mul(s.neg()).add(qr_v.scale(c)));
            }
        }
        for i in lo..=hi {
            h.set(i, i, h.get(i, i).add(shift));
        }
    }

    // Zero strict lower triangle numerical noise
    for c in 0..n {
        for r in c.saturating_add(1)..n {
            h.set(r, c, Complex64::ZERO);
        }
    }
    let values: Vec<Complex64> = (0..n).map(|i| h.get(i, i)).collect();
    ComplexSchur { t: h, q, values }
}

/// Computes complex Schur decomposition with a caller-specified sweep budget `max_iters`.
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
/// * `max_iters` - Maximum Wilkinson `QR` sweep iterations.
///
/// # Returns
/// [`ComplexSchur`] `(T, Q, values)`.
///
/// # Errors
/// Propagates non-square or non-finite input errors.
pub fn complex_schur_with_max_iters(
    a: &ComplexMatrix,
    max_iters: usize,
) -> RookResult<ComplexSchur> {
    let _ = a.ensure_square("Schur")?;
    a.ensure_all_finite("Schur")?;
    Ok(complex_schur_finite_square(a, max_iters))
}

/// Computes complex Schur decomposition $A = Q T Q^H$ via unitary Hessenberg reduction and
/// Wilkinson-shifted `QR` iteration.
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
///
/// # Returns
/// [`ComplexSchur`] `(T, Q, values)`.
///
/// # Errors
/// Propagates non-square or non-finite input errors.
pub fn complex_schur(a: &ComplexMatrix) -> RookResult<ComplexSchur> {
    let budget = a.rows.saturating_mul(120).max(120);
    complex_schur_with_max_iters(a, budget)
}

/// Complex eigenvalue/eigenvector decomposition (`A * V = V * diag(values)`).
#[derive(Debug, Clone, PartialEq)]
pub struct ComplexEigen {
    /// Eigenvalues (real imaginary-zero sorted descending when Hermitian, else sorted by descending modulus).
    pub values: Vec<Complex64>,
    /// Normalized eigenvector columns (`n x n`).
    pub vectors: ComplexMatrix,
    /// Whether the matrix was solved via the Hermitian path (allowing real eigenvalue reporting when appropriate).
    pub is_hermitian: bool,
}

/// Returns `true` when square [`ComplexMatrix`] `a` satisfies $A = A^H$ within $100 \varepsilon \|A\|_F$.
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
///
/// # Returns
/// `true` iff `a` is numerically Hermitian.
#[must_use]
pub fn is_numerically_hermitian(a: &ComplexMatrix) -> bool {
    if a.rows != a.cols {
        return false;
    }
    let n = a.rows;
    let mut frob = 0.0_f64;
    for z in &a.data {
        frob = frob.hypot(z.abs());
    }
    let tol = 100.0 * f64::EPSILON * frob.max(1.0);
    for c in 0..n {
        if a.get(c, c).im.abs() > tol {
            return false;
        }
        for r in c.saturating_add(1)..n {
            if a.get(r, c).sub(a.get(c, r).conj()).abs() > tol {
                return false;
            }
        }
    }
    true
}

/// Computes eigenvalues and eigenvectors of a Hermitian or general non-symmetric [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Square [`ComplexMatrix`].
/// * `symmetric_hint` - Optional explicit `symmetric` flag (`None` auto-detects Hermitian structure).
///
/// # Returns
/// [`ComplexEigen`] with sorted eigenvalues and unit-norm eigenvectors.
///
/// # Errors
/// Propagates non-square or non-finite input errors.
pub fn complex_eigen(a: &ComplexMatrix, symmetric_hint: Option<bool>) -> RookResult<ComplexEigen> {
    let n = a.ensure_square("eigen")?;
    a.ensure_all_finite("eigen")?;
    if n == 0 {
        return Ok(ComplexEigen {
            values: Vec::new(),
            vectors: ComplexMatrix::zeros(0, 0),
            is_hermitian: symmetric_hint.unwrap_or(true),
        });
    }
    let use_herm = symmetric_hint.unwrap_or_else(|| is_numerically_hermitian(a));
    if use_herm {
        return Ok(complex_hermitian_jacobi(a));
    }

    let schur = complex_schur_finite_square(a, n.saturating_mul(120).max(120));
    // Solve `(T - lambda_k I) w = 0` for each upper-triangular Schur column `k` and back-transform `v = Q * w`
    let mut t_vecs = ComplexMatrix::zeros(n, n);
    let mut frob_t = 0.0_f64;
    for z in &schur.t.data {
        frob_t = frob_t.hypot(z.abs());
    }
    let min_sep = f64::EPSILON * frob_t.max(1.0);
    for k in 0..n {
        let lambda = schur.t.get(k, k);
        t_vecs.set(k, k, Complex64::ONE);
        let mut ii = k;
        while ii > 0 {
            ii = ii.saturating_sub(1);
            let mut sum = Complex64::ZERO;
            for j in ii.saturating_add(1)..=k {
                sum = sum.add(schur.t.get(ii, j).mul(t_vecs.get(j, k)));
            }
            let mut denom = schur.t.get(ii, ii).sub(lambda);
            if denom.abs() < min_sep {
                denom = Complex64::new(min_sep, 0.0);
            }
            t_vecs.set(ii, k, sum.neg().div(denom));
        }
    }
    let raw_vecs = default_zgemm_finite(&schur.q, false, &t_vecs, false);

    // Normalize columns and sort by descending `|lambda|` (tie-breaking on real part) matching R's `eigen()`
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&ia, &ib| {
        let va = schur.values.get(ia).copied().unwrap_or(Complex64::ZERO);
        let vb = schur.values.get(ib).copied().unwrap_or(Complex64::ZERO);
        vb.abs()
            .total_cmp(&va.abs())
            .then_with(|| vb.re.total_cmp(&va.re))
    });

    let mut values = Vec::with_capacity(n);
    let mut vectors = ComplexMatrix::zeros(n, n);
    for (out_c, &src_c) in order.iter().enumerate() {
        values.push(schur.values.get(src_c).copied().unwrap_or(Complex64::ZERO));
        let mut col_norm = 0.0_f64;
        for r in 0..n {
            col_norm = col_norm.hypot(raw_vecs.get(r, src_c).abs());
        }
        let inv = 1.0 / col_norm;
        for r in 0..n {
            vectors.set(r, out_c, raw_vecs.get(r, src_c).scale(inv));
        }
    }
    Ok(ComplexEigen {
        values,
        vectors,
        is_hermitian: false,
    })
}

/// Two-sided unitary Jacobi eigensolver for square Hermitian complex matrices ($A = V \Lambda V^H$).
///
/// # Arguments
/// * `a` - Square Hermitian [`ComplexMatrix`] (using lower triangle per R's `eigen(x, symmetric = TRUE)`).
///
/// # Returns
/// [`ComplexEigen`] with real eigenvalues sorted descending and unitary eigenvectors.
#[allow(clippy::many_single_char_names)]
fn complex_hermitian_jacobi(a: &ComplexMatrix) -> ComplexEigen {
    let n = a.rows;
    let mut h = ComplexMatrix::zeros(n, n);
    // Symmetrize from lower triangle (`R` uses lower triangle when `symmetric = TRUE`)
    for c in 0..n {
        h.set(c, c, Complex64::new(a.get(c, c).re, 0.0));
        for r in c.saturating_add(1)..n {
            let val = a.get(r, c);
            h.set(r, c, val);
            h.set(c, r, val.conj());
        }
    }
    let mut v = ComplexMatrix::identity(n);
    for _ in 0..80_usize {
        let mut max_off = 0.0_f64;
        for p in 0..n {
            for q in p.saturating_add(1)..n {
                let hpq = h.get(p, q);
                let off = hpq.abs();
                max_off = max_off.max(off);
                let app = h.get(p, p).re;
                let aqq = h.get(q, q).re;
                if off <= 1e-14 * (app.abs() + aqq.abs()).max(1.0) {
                    continue;
                }
                let phase = hpq.scale(1.0 / off);
                let zeta = (aqq - app) / (2.0 * off);
                let t = if zeta >= 0.0 {
                    1.0 / (zeta + 1.0_f64.hypot(zeta))
                } else {
                    -1.0 / (-zeta + 1.0_f64.hypot(zeta))
                };
                let c = 1.0 / 1.0_f64.hypot(t);
                let s = c * t;
                let sp = phase.scale(s);
                let sm = phase.conj().scale(-s);
                // Similarity `H := G^H * H * G` where `G_{pp} = c, G_{pq} = s*phase, G_{qp} = -s*conj(phase), G_{qq} = c`
                for r in 0..n {
                    let hrp = h.get(r, p);
                    let hrq = h.get(r, q);
                    h.set(r, p, hrp.scale(c).add(hrq.mul(sm)));
                    h.set(r, q, hrp.mul(sp).add(hrq.scale(c)));
                }
                for col in 0..n {
                    let hpc = h.get(p, col);
                    let hqc = h.get(q, col);
                    h.set(p, col, hpc.scale(c).add(sm.conj().mul(hqc)));
                    h.set(q, col, sp.conj().mul(hpc).add(hqc.scale(c)));
                }
                h.set(p, q, Complex64::ZERO);
                h.set(q, p, Complex64::ZERO);
                h.set(p, p, Complex64::new(h.get(p, p).re, 0.0));
                h.set(q, q, Complex64::new(h.get(q, q).re, 0.0));
                for r in 0..n {
                    let vp = v.get(r, p);
                    let vq = v.get(r, q);
                    v.set(r, p, vp.scale(c).add(vq.mul(sm)));
                    v.set(r, q, vp.mul(sp).add(vq.scale(c)));
                }
            }
        }
        if max_off <= 1e-14 {
            break;
        }
    }

    let mut idx_vals: Vec<(usize, f64)> = (0..n).map(|i| (i, h.get(i, i).re)).collect();
    idx_vals.sort_by(|x, y| y.1.total_cmp(&x.1));
    let mut values = Vec::with_capacity(n);
    let mut vectors = ComplexMatrix::zeros(n, n);
    for (out_c, &(src_c, ev)) in idx_vals.iter().enumerate() {
        values.push(Complex64::new(ev, 0.0));
        for r in 0..n {
            vectors.set(r, out_c, v.get(r, src_c));
        }
    }
    ComplexEigen {
        values,
        vectors,
        is_hermitian: true,
    }
}

// =============================================================================
// Phase 11.2 Real Matrix Extensions: Pivoted Cholesky, `chol2inv`, `qr.*`,
// `forwardsolve`, `norm`, `rcond`, `kappa`, `Schur`, and `expm`
// =============================================================================

/// Result of rank-revealing pivoted Cholesky factorization $P^T A P = R^T R$ (`chol(x, pivot = TRUE)`).
#[derive(Debug, Clone, PartialEq)]
pub struct PivotedCholesky {
    /// Upper-triangular Cholesky factor `R` (`n x n`, zeroed in rows `rank..n`).
    pub r: DenseMatrix,
    /// `1`-based pivot permutation of length `n`.
    pub pivot: Vec<i32>,
    /// Numerical positive-semidefinite rank.
    pub rank: usize,
}

/// Computes diagonal-pivoted Cholesky factorization `chol(x, pivot = TRUE, tol)` for SPD / PSD matrices.
///
/// # Arguments
/// * `a` - Square symmetric [`DenseMatrix`].
/// * `tol` - Optional custom pivot tolerance (`None` or `< 0.0` uses `n * eps * max_diag`).
///
/// # Returns
/// [`PivotedCholesky`] carrying `r`, `pivot`, and `rank`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is non-square or contains non-finite entries.
#[allow(clippy::similar_names)]
pub fn chol_pivoted(a: &DenseMatrix, tol: Option<f64>) -> RookResult<PivotedCholesky> {
    if a.rows != a.cols {
        return Err(rt_err("non-square matrix in 'chol'"));
    }
    a.ensure_all_finite("chol")?;
    let n = a.rows;
    let mut r = DenseMatrix::zeros(n, n);
    for c in 0..n {
        for row in 0..=c {
            r.set(row, c, a.get(row, c));
        }
    }
    let mut diag: Vec<f64> = (0..n).map(|i| a.get(i, i)).collect();
    let max_diag = diag.iter().copied().fold(0.0_f64, f64::max);
    let eff_tol = match tol {
        Some(t) if t >= 0.0 => t,
        _ => usize_to_f64(n) * f64::EPSILON * max_diag.max(0.0),
    };
    let mut pivot: Vec<i32> = (1..=n).map(|j| i32::try_from(j).unwrap_or(1)).collect();
    let mut rank: usize = 0;

    for k in 0..n {
        let mut q = k;
        let mut max_d = diag.get(k).copied().unwrap_or(0.0);
        for j in k.saturating_add(1)..n {
            let dj = diag.get(j).copied().unwrap_or(0.0);
            if dj > max_d {
                max_d = dj;
                q = j;
            }
        }
        if max_d <= eff_tol {
            for col in k..n {
                for row in k..=col {
                    r.set(row, col, 0.0);
                }
            }
            break;
        }
        rank = rank.saturating_add(1);
        if q != k {
            pivot.swap(k, q);
            diag.swap(k, q);
            // Swap previous Cholesky columns `0..k`
            for row in 0..k {
                let tmp = r.get(row, k);
                r.set(row, k, r.get(row, q));
                r.set(row, q, tmp);
            }
            // Swap symmetric upper-triangle elements between `k` and `q`
            let r_qq = r.get(q, q);
            let r_kk = r.get(k, k);
            r.set(k, k, r_qq);
            r.set(q, q, r_kk);
            for j in k.saturating_add(1)..q {
                let tmp = r.get(k, j);
                r.set(k, j, r.get(j, q));
                r.set(j, q, tmp);
            }
            for j in q.saturating_add(1)..n {
                let tmp = r.get(k, j);
                r.set(k, j, r.get(q, j));
                r.set(q, j, tmp);
            }
        }

        let r_kk = max_d.sqrt();
        r.set(k, k, r_kk);
        for j in k.saturating_add(1)..n {
            let mut sum = r.get(k, j);
            for p in 0..k {
                sum = fast_contract_fma_f64(-r.get(p, k), r.get(p, j), sum);
            }
            let r_kj = sum / r_kk;
            r.set(k, j, r_kj);
            let old_dj = crate::sparse::slice_get_copy(&diag, j, 0.0);
            crate::sparse::slice_set_copy(&mut diag, j, fast_contract_fma_f64(-r_kj, r_kj, old_dj));
        }
        for row in k.saturating_add(1)..n {
            r.set(row, k, 0.0);
        }
    }
    Ok(PivotedCholesky { r, pivot, rank })
}

/// Computes `chol2inv(x, size)` returning $(R^T R)^{-1}$ from the leading `size x size` upper triangle of `x`.
///
/// # Arguments
/// * `x` - Matrix containing upper-triangular Cholesky factor `R`.
/// * `size` - Leading submatrix order (`1 <= size <= ncol(x)`).
///
/// # Returns
/// `size x size` symmetric inverse [`DenseMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `size == 0`, `size > min(rows, cols)`, or `R` has a zero diagonal.
pub fn chol2inv(x: &DenseMatrix, size: usize) -> RookResult<DenseMatrix> {
    if size == 0 || size > x.rows.min(x.cols) {
        return Err(rt_err("'size' cannot exceed ncol(x) in 'chol2inv'"));
    }
    x.ensure_all_finite("chol2inv")?;
    let r_inv = real_triangular_solve(x, &DenseMatrix::identity(size), size, true, false)?;
    // `(R^T * R)^-1 = R^-1 * (R^-1)^T`
    let mut out = DenseMatrix::zeros(size, size);
    for c in 0..size {
        for r in 0..=c {
            let mut s = 0.0_f64;
            for p in c..size {
                s = fast_contract_fma_f64(r_inv.get(r, p), r_inv.get(c, p), s);
            }
            out.set(r, c, s);
            out.set(c, r, s);
        }
    }
    Ok(out)
}

/// Solves a real triangular linear system (`backsolve` / `forwardsolve`) on leading `k x k` submatrix.
///
/// # Arguments
/// * `tri` - Triangular coefficient matrix.
/// * `b` - Right-hand side `b.rows x b.cols` (`b.rows >= k`).
/// * `k` - Leading system size (`1 <= k <= min(tri.rows, tri.cols)`).
/// * `upper_tri` - `true` for upper triangle (`backsolve` default), `false` for lower triangle (`forwardsolve` default).
/// * `transpose` - `true` to solve $T^T X = B$, `false` for $T X = B$.
///
/// # Returns
/// `k x b.cols` solution [`DenseMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] on invalid `k`, non-conformable `b`, non-finite values, or zero diagonal.
pub fn real_triangular_solve(
    tri: &DenseMatrix,
    b: &DenseMatrix,
    k: usize,
    upper_tri: bool,
    transpose: bool,
) -> RookResult<DenseMatrix> {
    if k == 0 || k > tri.rows.min(tri.cols) || b.rows < k {
        return Err(rt_err(
            "invalid 'k' or non-conformable 'x' in triangular solve",
        ));
    }
    tri.ensure_all_finite("backsolve")?;
    b.ensure_all_finite("backsolve")?;
    let effective_upper = upper_tri ^ transpose;
    let elem = |r: usize, c: usize| -> f64 {
        if transpose {
            tri.get(c, r)
        } else {
            tri.get(r, c)
        }
    };
    let mut x = DenseMatrix::zeros(k, b.cols);
    for col in 0..b.cols {
        if effective_upper {
            let mut ii = k;
            while ii > 0 {
                ii = ii.saturating_sub(1);
                let diag = elem(ii, ii);
                if diag == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'backsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(ii, col);
                for j in ii.saturating_add(1)..k {
                    sum = fast_contract_fma_f64(-elem(ii, j), x.get(j, col), sum);
                }
                x.set(ii, col, sum / diag);
            }
        } else {
            for i in 0..k {
                let diag = elem(i, i);
                if diag == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'forwardsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(i, col);
                for j in 0..i {
                    sum = fast_contract_fma_f64(-elem(i, j), x.get(j, col), sum);
                }
                x.set(i, col, sum / diag);
            }
        }
    }
    Ok(x)
}

/// Real column-pivoted compact `QR` factorization (`qr(x, LAPACK = ...)`).
///
/// Supports both LINPACK (`LAPACK = FALSE`) and LAPACK (`LAPACK = TRUE`) conventions
/// (`H_k = I - tau_k * v_k * v_k^T` with `v_k[k] = 1`).
#[derive(Debug, Clone, PartialEq)]
pub struct RealCompactQr {
    /// Row count `m`.
    pub rows: usize,
    /// Column count `n`.
    pub cols: usize,
    /// Numerical column rank.
    pub rank: usize,
    /// Packed `R` (upper triangle) and unit-head Householder vectors (strictly below diagonal).
    pub qr_packed: DenseMatrix,
    /// Reflector scalar factors `tau` (`qraux`).
    pub qraux: Vec<f64>,
    /// `1`-based column permutation of length `n`.
    pub pivot: Vec<i32>,
    /// Whether `LAPACK = TRUE` was used.
    pub use_lapack: bool,
}

/// Computes real Householder `QR` factorization `qr(x, tol, LAPACK)`.
///
/// # Arguments
/// * `a` - Input `m x n` [`DenseMatrix`].
/// * `tol` - Rank / column-rotation tolerance (`1e-7` default).
/// * `use_lapack` - `true` for max-norm `dgeqp3` pivoting (`LAPACK = TRUE`), `false` for tolerance-gated column order (`LAPACK = FALSE`).
///
/// # Returns
/// [`RealCompactQr`].
///
/// # Errors
/// Propagates non-finite input errors.
/// Computes real Householder `QR` on a pre-validated finite [`DenseMatrix`].
///
/// # Arguments
/// * `a` - Finite `m x n` [`DenseMatrix`].
/// * `tol` - Rank / column-rotation tolerance.
/// * `use_lapack` - `true` for max-norm pivoting, `false` for tolerance-gated column order.
///
/// # Returns
/// [`RealCompactQr`].
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
fn real_qr_pivoted_finite(a: &DenseMatrix, tol: f64, use_lapack: bool) -> RealCompactQr {
    let m = a.rows;
    let n = a.cols;
    let k_lim = m.min(n);
    let mut work = a.clone();
    let mut pivot: Vec<i32> = (1..=n).map(|j| i32::try_from(j).unwrap_or(1)).collect();
    let mut orig_norms = vec![0.0_f64; n];
    for c in 0..n {
        let mut s = 0.0_f64;
        for r in 0..m {
            s = s.hypot(work.get(r, c));
        }
        let _ = orig_norms.get_mut(c).map(|slot| *slot = s);
    }
    let mut qraux = vec![0.0_f64; k_lim];
    let mut active_cols = n;
    let mut k: usize = 0;

    while k < k_lim && k < active_cols {
        if use_lapack {
            let mut best_c = k;
            let mut best_norm = -1.0_f64;
            for c in k..n {
                let mut cn = 0.0_f64;
                for r in k..m {
                    cn = cn.hypot(work.get(r, c));
                }
                if cn > best_norm {
                    best_norm = cn;
                    best_c = c;
                }
            }
            if best_c != k {
                pivot.swap(k, best_c);
                orig_norms.swap(k, best_c);
                for r in 0..m {
                    let tmp = work.get(r, k);
                    work.set(r, k, work.get(r, best_c));
                    work.set(r, best_c, tmp);
                }
            }
        } else {
            loop {
                let mut cn = 0.0_f64;
                for r in k..m {
                    cn = cn.hypot(work.get(r, k));
                }
                let on = orig_norms.get(k).copied().unwrap_or(0.0);
                if k.saturating_add(1) < active_cols && (on == 0.0 || cn < tol * on) {
                    let saved_piv = pivot.get(k).copied().unwrap_or(1);
                    let saved_on = on;
                    let saved_col: Vec<f64> = (0..m).map(|r| work.get(r, k)).collect();
                    for c in k..active_cols.saturating_sub(1) {
                        let next_c = c.saturating_add(1);
                        let np = pivot.get(next_c).copied().unwrap_or(1);
                        let no = orig_norms.get(next_c).copied().unwrap_or(0.0);
                        let _ = pivot.get_mut(c).map(|s| *s = np);
                        let _ = orig_norms.get_mut(c).map(|s| *s = no);
                        for r in 0..m {
                            work.set(r, c, work.get(r, next_c));
                        }
                    }
                    let last = active_cols.saturating_sub(1);
                    let _ = pivot.get_mut(last).map(|s| *s = saved_piv);
                    let _ = orig_norms.get_mut(last).map(|s| *s = saved_on);
                    for (r, &sv) in saved_col.iter().enumerate() {
                        work.set(r, last, sv);
                    }
                    active_cols = last;
                } else {
                    break;
                }
            }
        }

        let alpha = work.get(k, k);
        let mut tail_sq = 0.0_f64;
        for r in k.saturating_add(1)..m {
            let v = work.get(r, k);
            tail_sq = fast_contract_fma_f64(v, v, tail_sq);
        }
        if tail_sq == 0.0 {
            let _ = qraux.get_mut(k).map(|s| *s = 0.0);
        } else {
            let norm = alpha.hypot(tail_sq.sqrt());
            let beta = if alpha <= 0.0 { norm } else { -norm };
            let v0 = alpha - beta;
            let tau_k = -v0 / beta;
            for r in k.saturating_add(1)..m {
                work.set(r, k, work.get(r, k) / v0);
            }
            work.set(k, k, beta);
            let _ = qraux.get_mut(k).map(|s| *s = tau_k);

            for c in k.saturating_add(1)..n {
                let mut dot = work.get(k, c);
                for r in k.saturating_add(1)..m {
                    dot = fast_contract_fma_f64(work.get(r, k), work.get(r, c), dot);
                }
                let scaled = tau_k * dot;
                work.set(k, c, work.get(k, c) - scaled);
                for r in k.saturating_add(1)..m {
                    work.set(
                        r,
                        c,
                        fast_contract_fma_f64(-work.get(r, k), scaled, work.get(r, c)),
                    );
                }
            }
        }
        k = k.saturating_add(1);
    }

    let r00 = work.get(0, 0).abs();
    let thresh = if r00 > 0.0 {
        tol.max(f64::EPSILON) * r00
    } else {
        0.0
    };
    let mut rank: usize = 0;
    for i in 0..k_lim {
        if work.get(i, i).abs() > thresh {
            rank = rank.saturating_add(1);
        } else if !use_lapack {
            break;
        }
    }
    RealCompactQr {
        rows: m,
        cols: n,
        rank,
        qr_packed: work,
        qraux,
        pivot,
        use_lapack,
    }
}

/// Computes real Householder `QR` factorization `qr(x, tol, LAPACK)`.
///
/// # Arguments
/// * `a` - Input `m x n` [`DenseMatrix`].
/// * `tol` - Rank / column-rotation tolerance (`1e-7` default).
/// * `use_lapack` - `true` for max-norm pivoting, `false` for LINPACK column order.
///
/// # Returns
/// [`RealCompactQr`].
///
/// # Errors
/// Propagates non-finite input errors.
pub fn real_qr_pivoted(a: &DenseMatrix, tol: f64, use_lapack: bool) -> RookResult<RealCompactQr> {
    a.ensure_all_finite("qr")?;
    Ok(real_qr_pivoted_finite(a, tol, use_lapack))
}

/// Applies $Q y$ or $Q^T y$ on a conformable finite `y`.
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `y` - Finite `qr.rows x nrhs` [`DenseMatrix`].
/// * `transpose` - `true` for $Q^T y$, `false` for $Q y$.
///
/// # Returns
/// Transformed [`DenseMatrix`].
fn real_qr_apply_q_finite(qr: &RealCompactQr, y: &DenseMatrix, transpose: bool) -> DenseMatrix {
    let m = qr.rows;
    let k_lim = qr.qraux.len().min(m.min(qr.cols));
    let mut out = y.clone();
    let steps: Vec<usize> = if transpose {
        (0..k_lim).collect()
    } else {
        (0..k_lim).rev().collect()
    };
    for k in steps {
        let tau_k = qr.qraux.get(k).copied().unwrap_or(0.0);
        if tau_k == 0.0 {
            continue;
        }
        for col in 0..out.cols {
            let mut dot = out.get(k, col);
            for r in k.saturating_add(1)..m {
                dot = fast_contract_fma_f64(qr.qr_packed.get(r, k), out.get(r, col), dot);
            }
            let scaled = tau_k * dot;
            out.set(k, col, out.get(k, col) - scaled);
            for r in k.saturating_add(1)..m {
                out.set(
                    r,
                    col,
                    fast_contract_fma_f64(-qr.qr_packed.get(r, k), scaled, out.get(r, col)),
                );
            }
        }
    }
    out
}

/// Applies $Q y$ (`transpose = false`, `qr.qy`) or $Q^T y$ (`transpose = true`, `qr.qty`) for a [`RealCompactQr`].
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `y` - Right-hand side `m x nrhs` [`DenseMatrix`].
/// * `transpose` - `true` for $Q^T y$, `false` for $Q y$.
///
/// # Returns
/// Transformed `m x nrhs` [`DenseMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `y.rows != qr.rows` or `y` contains non-finite values.
pub fn real_qr_apply_q(
    qr: &RealCompactQr,
    y: &DenseMatrix,
    transpose: bool,
) -> RookResult<DenseMatrix> {
    if y.rows != qr.rows {
        return Err(rt_err("'qr' and 'y' must have the same number of rows"));
    }
    y.ensure_all_finite("qr.qy")?;
    Ok(real_qr_apply_q_finite(qr, y, transpose))
}

/// Materializes orthogonal factor `Q` (`qr.Q(qr, complete, Dvec)`).
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `complete` - `true` for `m x m`, `false` for `m x min(m, n)`.
/// * `dvec_opt` - Optional diagonal scaling slice applied before `Q`.
///
/// # Returns
/// Orthogonal (or `Dvec`-scaled) [`DenseMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `dvec_opt` contains non-finite entries.
pub fn real_qr_q(
    qr: &RealCompactQr,
    complete: bool,
    dvec_opt: Option<&[f64]>,
) -> RookResult<DenseMatrix> {
    if let Some(dv) = dvec_opt
        && dv.iter().any(|x| !x.is_finite())
    {
        return Err(rt_err("infinite or missing values in 'Dvec'"));
    }
    let q_cols = if complete {
        qr.rows
    } else {
        qr.rows.min(qr.cols)
    };
    let mut seed = DenseMatrix::zeros(qr.rows, q_cols);
    for i in 0..q_cols.min(qr.rows) {
        let diag_v = dvec_opt.and_then(|dv| dv.get(i).copied()).unwrap_or(1.0);
        seed.set(i, i, diag_v);
    }
    Ok(real_qr_apply_q_finite(qr, &seed, false))
}

/// Extracts upper-triangular factor `R` (`qr.R(qr, complete)`).
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `complete` - `true` for `m x n`, `false` for `min(m, n) x n`.
///
/// # Returns
/// Upper-triangular [`DenseMatrix`].
#[must_use]
pub fn real_qr_r(qr: &RealCompactQr, complete: bool) -> DenseMatrix {
    let r_rows = if complete {
        qr.rows
    } else {
        qr.rows.min(qr.cols)
    };
    let mut r_mat = DenseMatrix::zeros(r_rows, qr.cols);
    for c in 0..qr.cols {
        for r in 0..r_rows.min(c.saturating_add(1)) {
            r_mat.set(r, c, qr.qr_packed.get(r, c));
        }
    }
    r_mat
}

/// Reconstructs the original matrix `X` (`qr.X(qr, complete, ncol)`), unpermuting pivoted columns.
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `complete` - Whether to default `ncol` to `qr.rows` (`true`) or `qr.cols` (`false`).
/// * `ncol_opt` - Optional explicit output column count.
///
/// # Returns
/// Reconstructed `qr.rows x ncol` [`DenseMatrix`].
///
/// # Errors
/// Propagates errors if `ncol` is incompatible.
pub fn real_qr_x(
    qr: &RealCompactQr,
    complete: bool,
    ncol_opt: Option<usize>,
) -> RookResult<DenseMatrix> {
    let default_ncol = if complete {
        qr.rows.max(qr.cols)
    } else {
        qr.cols
    };
    let target_ncol = ncol_opt.unwrap_or(default_ncol);
    let need_complete = target_ncol > qr.rows.min(qr.cols);
    let q_cols = if need_complete {
        qr.rows
    } else {
        qr.rows.min(qr.cols)
    };
    let mut seed = DenseMatrix::zeros(qr.rows, q_cols);
    for i in 0..q_cols.min(qr.rows) {
        seed.set(i, i, 1.0);
    }
    let q_mat = real_qr_apply_q_finite(qr, &seed, false);
    let r_base = real_qr_r(qr, need_complete);
    let mut r_ext = DenseMatrix::zeros(q_mat.cols, target_ncol);
    for c in 0..target_ncol.min(r_base.cols) {
        for r in 0..r_base.rows.min(q_mat.cols) {
            r_ext.set(r, c, r_base.get(r, c));
        }
    }
    for c in r_base.cols..target_ncol {
        if c < q_mat.cols {
            r_ext.set(c, c, 1.0);
        }
    }
    let prod = crate::linalg::clean_room_tiled_dgemm_finite(&q_mat, false, &r_ext, false);
    if target_ncol == qr.cols {
        let mut unpiv = DenseMatrix::zeros(qr.rows, qr.cols);
        for j in 0..qr.cols {
            let orig_c = qr
                .pivot
                .get(j)
                .and_then(|&p| usize::try_from(p.saturating_sub(1)).ok())
                .unwrap_or(j);
            for r in 0..qr.rows {
                unpiv.set(r, orig_c, prod.get(r, j));
            }
        }
        return Ok(unpiv);
    }
    Ok(prod)
}

/// Computes least-squares coefficients `qr.coef(qr, y)` (`NA`/`NaN` on rank-deficient columns).
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `y` - Right-hand side `m x nrhs` [`DenseMatrix`].
///
/// # Returns
/// `n x nrhs` coefficient [`DenseMatrix`].
///
/// # Errors
/// Propagates row mismatch or singular pivot errors.
pub fn real_qr_coef(qr: &RealCompactQr, y: &DenseMatrix) -> RookResult<DenseMatrix> {
    let qty = real_qr_apply_q(qr, y, true)?;
    let r_eff = qr.rank.min(qr.rows.min(qr.cols));
    let mut piv_sol = DenseMatrix::zeros(qr.cols, y.cols);
    if r_eff > 0 {
        let sub = real_triangular_solve(&qr.qr_packed, &qty, r_eff, true, false)?;
        for col in 0..y.cols {
            for r in 0..r_eff {
                piv_sol.set(r, col, sub.get(r, col));
            }
        }
    }
    for col in 0..y.cols {
        for r in r_eff..qr.cols {
            piv_sol.set(r, col, f64::NAN);
        }
    }
    let mut out = DenseMatrix::zeros(qr.cols, y.cols);
    for j in 0..qr.cols {
        let orig_c = qr
            .pivot
            .get(j)
            .and_then(|&p| usize::try_from(p.saturating_sub(1)).ok())
            .unwrap_or(j);
        for col in 0..y.cols {
            out.set(orig_c, col, piv_sol.get(j, col));
        }
    }
    Ok(out)
}

/// Computes fitted values `qr.fitted(qr, y, k)` ($Q_{1..k} (Q^T y)_{1..k}$).
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `y` - Response `m x nrhs` [`DenseMatrix`].
/// * `k` - Effective rank (`0 <= k <= min(m, n)`).
///
/// # Returns
/// Fitted `m x nrhs` [`DenseMatrix`].
///
/// # Errors
/// Propagates row mismatch or invalid `k` errors.
pub fn real_qr_fitted(qr: &RealCompactQr, y: &DenseMatrix, k: usize) -> RookResult<DenseMatrix> {
    let k_max = qr.rows.min(qr.cols);
    if k > k_max {
        return Err(rt_err("'k' is too large in 'qr.fitted'"));
    }
    let mut qty = real_qr_apply_q(qr, y, true)?;
    for col in 0..qty.cols {
        for r in k..qty.rows {
            qty.set(r, col, 0.0);
        }
    }
    Ok(real_qr_apply_q_finite(qr, &qty, false))
}

/// Computes residuals `qr.resid(qr, y)` ($y - \text{qr.fitted}(qr, y, \text{rank})$).
///
/// # Arguments
/// * `qr` - Real `QR` decomposition.
/// * `y` - Response `m x nrhs` [`DenseMatrix`].
///
/// # Returns
/// Residual `m x nrhs` [`DenseMatrix`].
///
/// # Errors
/// Propagates row mismatch errors.
pub fn real_qr_resid(qr: &RealCompactQr, y: &DenseMatrix) -> RookResult<DenseMatrix> {
    let fit = real_qr_fitted(qr, y, qr.rank.min(qr.rows.min(qr.cols)))?;
    let data = y
        .data
        .iter()
        .zip(&fit.data)
        .map(|(&yv, &fv)| yv - fv)
        .collect();
    Ok(DenseMatrix {
        rows: y.rows,
        cols: y.cols,
        data,
    })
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

/// Computes `norm(x, type)` on a pre-validated finite [`DenseMatrix`].
///
/// # Arguments
/// * `a` - Finite real matrix.
/// * `kind` - Requested [`MatrixNormKind`].
///
/// # Returns
/// Non-negative matrix norm (`0.0` for empty matrices).
fn real_matrix_norm_finite(a: &DenseMatrix, kind: MatrixNormKind) -> f64 {
    if a.rows == 0 || a.cols == 0 {
        return 0.0;
    }
    match kind {
        MatrixNormKind::One => {
            let mut best = 0.0_f64;
            for c in 0..a.cols {
                let mut col_sum = 0.0_f64;
                for r in 0..a.rows {
                    col_sum += a.get(r, c).abs();
                }
                best = best.max(col_sum);
            }
            best
        }
        MatrixNormKind::Infinity => {
            let mut best = 0.0_f64;
            for r in 0..a.rows {
                let mut row_sum = 0.0_f64;
                for c in 0..a.cols {
                    row_sum += a.get(r, c).abs();
                }
                best = best.max(row_sum);
            }
            best
        }
        MatrixNormKind::Frobenius => {
            let mut acc = 0.0_f64;
            for &v in &a.data {
                acc = acc.hypot(v);
            }
            acc
        }
        MatrixNormKind::MaxModulus => a.data.iter().fold(0.0_f64, |acc, &v| acc.max(v.abs())),
        MatrixNormKind::Spectral2 => {
            let sv = complex_svd_finite(&ComplexMatrix::from_real(a));
            sv.d.first().copied().unwrap_or(0.0)
        }
    }
}

/// Evaluates `norm(x, type)` on a real [`DenseMatrix`].
///
/// # Arguments
/// * `a` - Input real matrix.
/// * `kind` - Requested [`MatrixNormKind`].
///
/// # Returns
/// Non-negative matrix norm (`0.0` for empty matrices).
///
/// # Errors
/// Propagates non-finite input errors.
pub fn real_matrix_norm(a: &DenseMatrix, kind: MatrixNormKind) -> RookResult<f64> {
    a.ensure_all_finite("norm")?;
    Ok(real_matrix_norm_finite(a, kind))
}

/// Computes `norm(x, type)` on a pre-validated finite [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Finite complex matrix.
/// * `kind` - Requested [`MatrixNormKind`].
///
/// # Returns
/// Non-negative matrix norm (`0.0` for empty matrices).
fn complex_matrix_norm_finite(a: &ComplexMatrix, kind: MatrixNormKind) -> f64 {
    if a.rows == 0 || a.cols == 0 {
        return 0.0;
    }
    match kind {
        MatrixNormKind::One => {
            let mut best = 0.0_f64;
            for c in 0..a.cols {
                let mut col_sum = 0.0_f64;
                for r in 0..a.rows {
                    col_sum += a.get(r, c).abs();
                }
                best = best.max(col_sum);
            }
            best
        }
        MatrixNormKind::Infinity => {
            let mut best = 0.0_f64;
            for r in 0..a.rows {
                let mut row_sum = 0.0_f64;
                for c in 0..a.cols {
                    row_sum += a.get(r, c).abs();
                }
                best = best.max(row_sum);
            }
            best
        }
        MatrixNormKind::Frobenius => {
            let mut acc = 0.0_f64;
            for z in &a.data {
                acc = acc.hypot(z.abs());
            }
            acc
        }
        MatrixNormKind::MaxModulus => a.data.iter().fold(0.0_f64, |acc, z| acc.max(z.abs())),
        MatrixNormKind::Spectral2 => {
            let sv = complex_svd_finite(a);
            sv.d.first().copied().unwrap_or(0.0)
        }
    }
}

/// Evaluates `norm(x, type)` on a [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Input complex matrix.
/// * `kind` - Requested [`MatrixNormKind`].
///
/// # Returns
/// Non-negative matrix norm.
///
/// # Errors
/// Propagates non-finite input errors.
pub fn complex_matrix_norm(a: &ComplexMatrix, kind: MatrixNormKind) -> RookResult<f64> {
    a.ensure_all_finite("norm")?;
    Ok(complex_matrix_norm_finite(a, kind))
}

/// Computes reciprocal condition number `rcond(x, norm)` on a real [`DenseMatrix`].
///
/// Supports rectangular matrices via `QR` triangular `R` factor per R's `rcond()`.
///
/// # Arguments
/// * `a` - Input real matrix (`rows >= cols` or general).
/// * `kind` - [`MatrixNormKind::One`] or [`MatrixNormKind::Infinity`] (or general norm).
/// * `triangular` - When `true`, zeros strict lower triangle of `a` before computing `rcond`.
///
/// # Returns
/// Reciprocal condition number in `[0.0, 1.0]` (`0.0` when singular).
///
/// # Errors
/// Propagates empty or non-finite input errors.
pub fn real_rcond(a: &DenseMatrix, kind: MatrixNormKind, triangular: bool) -> RookResult<f64> {
    a.ensure_all_finite("rcond")?;
    if a.rows == 0 || a.cols == 0 {
        return Err(rt_err("'rcond' requires a non-empty matrix"));
    }
    if a.rows != a.cols {
        let target = if a.rows < a.cols {
            a.transpose()
        } else {
            a.clone()
        };
        let qrf = real_qr_pivoted_finite(&target, 1e-12, true);
        let r_tri = real_qr_r(&qrf, false);
        return real_rcond(&r_tri, kind, true);
    }
    let work = if triangular {
        let mut u = DenseMatrix::zeros(a.rows, a.cols);
        for c in 0..a.cols {
            for r in 0..=c {
                u.set(r, c, a.get(r, c));
            }
        }
        u
    } else {
        a.clone()
    };
    let anorm = real_matrix_norm_finite(&work, kind);
    if anorm == 0.0 {
        return Ok(0.0);
    }
    let Ok(inv) = crate::linalg::invert(&work) else {
        return Ok(0.0);
    };
    let inv_norm = real_matrix_norm_finite(&inv, kind);
    if !inv_norm.is_finite() {
        return Ok(0.0);
    }
    Ok(1.0 / (anorm * inv_norm))
}

/// Computes reciprocal condition number `rcond(x, norm)` on a [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Input complex matrix.
/// * `kind` - Requested [`MatrixNormKind`].
/// * `triangular` - When `true`, restricts `a` to its upper triangle.
///
/// # Returns
/// Reciprocal condition number in `[0.0, 1.0]`.
///
/// # Errors
/// Propagates empty or non-finite input errors.
pub fn complex_rcond(a: &ComplexMatrix, kind: MatrixNormKind, triangular: bool) -> RookResult<f64> {
    a.ensure_all_finite("rcond")?;
    if a.rows == 0 || a.cols == 0 {
        return Err(rt_err("'rcond' requires a non-empty matrix"));
    }
    if a.rows != a.cols {
        let target = if a.rows < a.cols {
            a.adjoint()
        } else {
            a.clone()
        };
        let qrf = complex_qr_finite(&target, 1e-12, true);
        let r_tri = complex_qr_r(&qrf, false);
        return complex_rcond(&r_tri, kind, true);
    }
    let work = if triangular {
        let mut u = ComplexMatrix::zeros(a.rows, a.cols);
        for c in 0..a.cols {
            for r in 0..=c {
                u.set(r, c, a.get(r, c));
            }
        }
        u
    } else {
        a.clone()
    };
    let anorm = complex_matrix_norm_finite(&work, kind);
    if anorm == 0.0 {
        return Ok(0.0);
    }
    let Ok(inv) = complex_invert(&work) else {
        return Ok(0.0);
    };
    let inv_norm = complex_matrix_norm_finite(&inv, kind);
    if !inv_norm.is_finite() {
        return Ok(0.0);
    }
    Ok(1.0 / (anorm * inv_norm))
}

/// Computes condition number `kappa(z, exact, norm)` (`f64::INFINITY` on rank-deficient matrices).
///
/// # Arguments
/// * `a` - Input real [`DenseMatrix`].
/// * `exact` - When `true` and `kind == Spectral2`, computes exact $\sigma_{\max} / \sigma_{\min}$ via `SVD`.
/// * `kind` - Requested [`MatrixNormKind`].
///
/// # Returns
/// Condition number in `[1.0, Inf]`.
///
/// # Errors
/// Propagates empty or non-finite errors.
pub fn real_kappa(a: &DenseMatrix, exact: bool, kind: MatrixNormKind) -> RookResult<f64> {
    a.ensure_all_finite("kappa")?;
    if a.rows == 0 || a.cols == 0 {
        return Err(rt_err("'kappa' requires a non-empty matrix"));
    }
    if exact && kind == MatrixNormKind::Spectral2 {
        let sv = complex_svd_finite(&ComplexMatrix::from_real(a));
        let s_max = sv.d.first().copied().unwrap_or(0.0);
        let s_min = sv.d.last().copied().unwrap_or(0.0);
        if s_min <= f64::EPSILON * s_max {
            return Ok(f64::INFINITY);
        }
        return Ok(s_max / s_min);
    }
    let rc = real_rcond(a, kind, false).unwrap_or(0.0);
    if rc == 0.0 {
        Ok(f64::INFINITY)
    } else {
        Ok(1.0 / rc)
    }
}

/// Computes the matrix exponential $\exp(A)$ via Higham (2005) scaling-and-squaring `[6/6]` Padé approximation.
///
/// # Arguments
/// * `a` - Square real [`DenseMatrix`].
///
/// # Returns
/// Matrix exponential $\exp(A)$ [`DenseMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is non-square or non-finite.
#[allow(clippy::suboptimal_flops, clippy::while_float)]
pub fn real_expm(a: &DenseMatrix) -> RookResult<DenseMatrix> {
    // Exact `[6/6]` Padé integer-scaled coefficients `b_k`:
    const B0: f64 = 665_280.0;
    const B1: f64 = 332_640.0;
    const B2: f64 = 75_600.0;
    const B3: f64 = 10_080.0;
    const B4: f64 = 840.0;
    const B5: f64 = 42.0;
    const B6: f64 = 1.0;

    if a.rows != a.cols {
        return Err(rt_err("'expm' requires a square matrix"));
    }
    a.ensure_all_finite("expm")?;
    let n = a.rows;
    if n == 0 {
        return Ok(DenseMatrix::zeros(0, 0));
    }
    let mut norm1 = 0.0_f64;
    for col in 0..n {
        let mut col_sum = 0.0_f64;
        for row in 0..n {
            col_sum += a.get(row, col).abs();
        }
        norm1 = norm1.max(col_sum);
    }
    // Scale by `2^s` so `||A / 2^s||_1 <= 0.5` where `[6/6]` Padé truncation error < `1e-16`
    let mut s: u32 = 0;
    let mut scaled_norm = norm1;
    while scaled_norm > 0.5 {
        scaled_norm *= 0.5;
        s = s.saturating_add(1);
    }
    let scale_factor = 0.5_f64.powi(i32::try_from(s).unwrap_or(0));
    let a_s = DenseMatrix {
        rows: n,
        cols: n,
        data: a.data.iter().map(|&v| v * scale_factor).collect(),
    };

    let id = DenseMatrix::identity(n);
    let a2 = crate::linalg::clean_room_tiled_dgemm_finite(&a_s, false, &a_s, false);
    let a4 = crate::linalg::clean_room_tiled_dgemm_finite(&a2, false, &a2, false);
    let a6 = crate::linalg::clean_room_tiled_dgemm_finite(&a4, false, &a2, false);

    let len = n.saturating_mul(n);
    // Even part `V = B6 A^6 + B4 A^4 + B2 A^2 + B0 I`
    // Odd part `U = A * (B5 A^4 + B3 A^2 + B1 I)`
    let mut v_even = Vec::with_capacity(len);
    let mut u_inner = Vec::with_capacity(len);
    for idx in 0..len {
        let i_v = crate::sparse::slice_get_copy(&id.data, idx, 0.0);
        let a2_v = crate::sparse::slice_get_copy(&a2.data, idx, 0.0);
        let a4_v = crate::sparse::slice_get_copy(&a4.data, idx, 0.0);
        let a6_v = crate::sparse::slice_get_copy(&a6.data, idx, 0.0);
        v_even.push(B6 * a6_v + B4 * a4_v + B2 * a2_v + B0 * i_v);
        u_inner.push(B5 * a4_v + B3 * a2_v + B1 * i_v);
    }
    let u_mat = crate::linalg::clean_room_tiled_dgemm_finite(
        &a_s,
        false,
        &DenseMatrix {
            rows: n,
            cols: n,
            data: u_inner,
        },
        false,
    );
    let mut numer = Vec::with_capacity(len);
    let mut denom = Vec::with_capacity(len);
    for idx in 0..len {
        let ev = crate::sparse::slice_get_copy(&v_even, idx, 0.0);
        let od = crate::sparse::slice_get_copy(&u_mat.data, idx, 0.0);
        numer.push(ev + od);
        denom.push(ev - od);
    }
    let res_init = crate::linalg::solve(
        &DenseMatrix {
            rows: n,
            cols: n,
            data: denom,
        },
        &DenseMatrix {
            rows: n,
            cols: n,
            data: numer,
        },
    );
    let mut res = res_init.unwrap_or(id);
    for _ in 0..s {
        res = crate::linalg::clean_room_tiled_dgemm_finite(&res, false, &res, false);
    }
    Ok(res)
}
