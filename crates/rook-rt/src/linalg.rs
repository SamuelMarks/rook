// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Dense column-major matrix operations and platform `BLAS`/`LAPACK` wrappers (`rook-rt::linalg`).
//!
//! Links Apple's `Accelerate` framework on `macOS` (`cblas_dgemm`) behind a safe, bounds-validated
//! Rust interface for `%*%`, `crossprod`, and `tcrossprod`, and provides clean-room numerical
//! factorizations (`det`, `solve`, `invert`, `backsolve`, `chol`, `qr`, `eigen_symmetric`, `svd`)
//! enforcing R's exact conformability, `NA`/`NaN`/`Inf`, singularity, and positive-definiteness checks.

use rook_error::{RookError, RookResult};

#[cfg(target_os = "macos")]
#[link(name = "Accelerate", kind = "framework")]
unsafe extern "C" {
    /// Apple `Accelerate` `CBLAS` double-precision general matrix multiply (`C := alpha*op(A)*op(B) + beta*C`).
    fn cblas_dgemm(
        order: i32,
        trans_a: i32,
        trans_b: i32,
        m: i32,
        n: i32,
        k: i32,
        alpha: f64,
        a: *const f64,
        lda: i32,
        b: *const f64,
        ldb: i32,
        beta: f64,
        c: *mut f64,
        ldc: i32,
    );
}

/// `CBLAS` column-major storage constant (`CblasColMajor = 102`, matching R's Fortran layout).
const CBLAS_COL_MAJOR: i32 = 102;
/// `CBLAS` non-transposed constant (`CblasNoTrans = 111`).
const CBLAS_NO_TRANS: i32 = 111;
/// `CBLAS` transposed constant (`CblasTrans = 112`).
const CBLAS_TRANS: i32 = 112;

/// L2 row-panel cache blocking factor (`MC = 96`) for [`clean_room_tiled_dgemm_finite`].
const DGEMM_MC: usize = 96;
/// L1 inner-dimension panel blocking factor (`KC = 256`) for [`clean_room_tiled_dgemm_finite`].
const DGEMM_KC: usize = 256;
/// L2/L3 column-panel blocking factor (`NC = 128`) for [`clean_room_tiled_dgemm_finite`].
const DGEMM_NC: usize = 128;

/// Foreign `extern "C"` `cblas_dgemm` function-pointer signature (`Accelerate`, `OpenBLAS`, `oneMKL`, `BLIS`).
pub type CblasDgemmFn = unsafe extern "C" fn(
    order: i32,
    trans_a: i32,
    trans_b: i32,
    m: i32,
    n: i32,
    k: i32,
    alpha: f64,
    a: *const f64,
    lda: i32,
    b: *const f64,
    ldb: i32,
    beta: f64,
    c: *mut f64,
    ldc: i32,
);

/// Configurable external `CBLAS` backend (`OpenBLAS` / Intel `oneMKL` / `BLIS`) for Windows and Linux hosts.
#[derive(Debug, Clone, Copy)]
pub struct ExternalCblasProvider {
    /// Validated `cblas_dgemm` C-ABI entrypoint pointer.
    pub dgemm: CblasDgemmFn,
}

impl ExternalCblasProvider {
    /// Constructs a new [`ExternalCblasProvider`] wrapping `dgemm`.
    ///
    /// # Arguments
    /// * `dgemm` - External `cblas_dgemm` function pointer.
    ///
    /// # Returns
    /// Configured [`ExternalCblasProvider`].
    #[must_use]
    pub const fn new(dgemm: CblasDgemmFn) -> Self {
        Self { dgemm }
    }

    /// Evaluates column-major `op(lhs_mat) * op(rhs_mat)` on finite non-empty matrices via `self.dgemm`.
    ///
    /// # Arguments
    /// * `lhs_mat` - Left [`DenseMatrix`].
    /// * `trans_a` - Whether `lhs_mat` is transposed.
    /// * `rhs_mat` - Right [`DenseMatrix`].
    /// * `trans_b` - Whether `rhs_mat` is transposed.
    ///
    /// # Returns
    /// Product [`DenseMatrix`].
    #[must_use]
    pub fn gemm_finite(
        &self,
        lhs_mat: &DenseMatrix,
        trans_a: bool,
        rhs_mat: &DenseMatrix,
        trans_b: bool,
    ) -> DenseMatrix {
        invoke_cblas_dgemm(self.dgemm, lhs_mat, trans_a, rhs_mat, trans_b)
    }
}

/// Dense 2-D `f64` matrix stored in column-major order (`elem(r, c) == data[c * rows + r]`).
#[derive(Debug, Clone, PartialEq)]
pub struct DenseMatrix {
    /// Number of rows (`nrow`).
    pub rows: usize,
    /// Number of columns (`ncol`).
    pub cols: usize,
    /// Column-major payload of length `rows * cols`.
    pub data: Vec<f64>,
}

/// Householder `QR` factorization result (`A == Q %*% R`).
#[derive(Debug, Clone, PartialEq)]
pub struct QrDecomposition {
    /// Numerical column rank (`qr(A)$rank`).
    pub rank: usize,
    /// Orthogonal / unitary factor `Q` (`m x k` where `k = min(m, n)`).
    pub q: DenseMatrix,
    /// Upper-triangular factor `R` (`k x n`).
    pub r: DenseMatrix,
}

/// Symmetric eigenvalue decomposition (`A == vectors %*% diag(values) %*% t(vectors)`).
#[derive(Debug, Clone, PartialEq)]
pub struct EigenSymmetric {
    /// Real eigenvalues sorted in non-increasing order.
    pub values: Vec<f64>,
    /// Orthonormal eigenvector columns (`n x n`).
    pub vectors: DenseMatrix,
}

/// Singular Value Decomposition (`A == u %*% diag(d) %*% t(v)`).
#[derive(Debug, Clone, PartialEq)]
pub struct SvdDecomposition {
    /// Non-negative singular values sorted in non-increasing order.
    pub d: Vec<f64>,
    /// Left singular vectors `U` (`m x k`).
    pub u: DenseMatrix,
    /// Right singular vectors `V` (`n x k`).
    pub v: DenseMatrix,
}

impl DenseMatrix {
    /// Constructs a validated column-major [`DenseMatrix`] from `(rows, cols, data)`.
    ///
    /// # Arguments
    /// * `rows` - Row count.
    /// * `cols` - Column count.
    /// * `data` - Column-major `f64` slice of length `rows * cols`.
    ///
    /// # Returns
    /// Validated [`DenseMatrix`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `rows * cols != data.len()`.
    pub fn new(rows: usize, cols: usize, data: Vec<f64>) -> RookResult<Self> {
        let expected = rows.checked_mul(cols).ok_or_else(|| RookError::Runtime {
            message: "matrix dimensions overflow".to_owned(),
            span: None,
        })?;
        if expected != data.len() {
            return Err(RookError::Runtime {
                message: format!("matrix length {} does not match {rows}x{cols}", data.len()),
                span: None,
            });
        }
        Ok(Self { rows, cols, data })
    }

    /// Allocates an `rows x cols` zero-filled [`DenseMatrix`].
    ///
    /// # Arguments
    /// * `rows` - Row count.
    /// * `cols` - Column count.
    ///
    /// # Returns
    /// Zero-initialized [`DenseMatrix`].
    #[must_use]
    pub fn zeros(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            data: vec![0.0; rows.saturating_mul(cols)],
        }
    }

    /// Allocates an `n x n` identity matrix `diag(n)`.
    ///
    /// # Arguments
    /// * `n` - Dimension.
    ///
    /// # Returns
    /// Identity [`DenseMatrix`].
    #[must_use]
    pub fn identity(n: usize) -> Self {
        let mut m = Self::zeros(n, n);
        for i in 0..n {
            m.set(i, i, 1.0);
        }
        m
    }

    /// Reads `(r, c)` (`0.0` if out of bounds).
    ///
    /// # Arguments
    /// * `r` - Zero-based row.
    /// * `c` - Zero-based column.
    ///
    /// # Returns
    /// Matrix entry `A[r, c]`.
    #[must_use]
    pub fn get(&self, r: usize, c: usize) -> f64 {
        let idx = c.saturating_mul(self.rows).saturating_add(r);
        self.data.get(idx).copied().unwrap_or(0.0)
    }

    /// Writes `val` into `(r, c)`.
    ///
    /// # Arguments
    /// * `r` - Zero-based row.
    /// * `c` - Zero-based column.
    /// * `val` - Value to store.
    pub fn set(&mut self, r: usize, c: usize, val: f64) {
        let idx = c.saturating_mul(self.rows).saturating_add(r);
        if let Some(slot) = self.data.get_mut(idx) {
            *slot = val;
        }
    }

    /// Returns the transpose `t(self)` (`cols x rows`).
    ///
    /// # Returns
    /// Transposed [`DenseMatrix`].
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

    /// Verifies that all entries are finite (`!is_nan() && !is_infinite()`).
    ///
    /// # Arguments
    /// * `op_name` - Calling decomposition name (`"svd"`, `"eigen"`, `"solve"`, `"chol"`).
    ///
    /// # Returns
    /// `Ok(())` when every element is finite.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (`"infinite or missing values in 'x'"`) otherwise.
    pub fn ensure_all_finite(&self, op_name: &str) -> RookResult<()> {
        if self.data.iter().any(|v| !v.is_finite()) {
            return Err(RookError::Runtime {
                message: format!("infinite or missing values in '{op_name}'"),
                span: None,
            });
        }
        Ok(())
    }

    /// Verifies that `self.rows == self.cols` and `self.rows > 0`.
    ///
    /// # Arguments
    /// * `op_name` - Operation name.
    ///
    /// # Returns
    /// Square dimension `n`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if non-square or empty.
    pub fn ensure_nonempty_square(&self, op_name: &str) -> RookResult<usize> {
        if self.rows == 0 || self.rows != self.cols {
            return Err(RookError::Runtime {
                message: format!("'{op_name}' requires a non-empty square matrix"),
                span: None,
            });
        }
        Ok(self.rows)
    }
}

/// Evaluates `lhs %*% rhs` via Apple `Accelerate` `cblas_dgemm` when all entries are finite
/// (falling back to deterministic `NA_real_`-preserving inner products when `NA`/`NaN`/`Inf` are present).
///
/// # Arguments
/// * `lhs` - Left matrix (`m x k`).
/// * `rhs` - Right matrix (`k x n`).
///
/// # Returns
/// Product [`DenseMatrix`] (`m x n`).
///
/// # Errors
/// Returns [`RookError::Runtime`] (`"non-conformable arguments"`) if `lhs.cols != rhs.rows`.
pub fn matmul(lhs: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
    if lhs.cols != rhs.rows {
        return Err(RookError::Runtime {
            message: "non-conformable arguments".to_owned(),
            span: None,
        });
    }
    if [lhs.rows, rhs.cols, lhs.cols].contains(&0) {
        return Ok(DenseMatrix::zeros(lhs.rows, rhs.cols));
    }
    if lhs
        .data
        .iter()
        .chain(rhs.data.iter())
        .all(|x| x.is_finite())
    {
        return Ok(blas_gemm_finite(lhs, false, rhs, false));
    }
    Ok(na_preserving_matmul(lhs, rhs))
}

/// Evaluates `crossprod(x, y)` (`t(x) %*% y`).
///
/// # Arguments
/// * `x` - Left matrix (`k x m`).
/// * `y` - Right matrix (`k x n`).
///
/// # Returns
/// Cross-product [`DenseMatrix`] (`m x n`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `x.rows != y.rows`.
pub fn crossprod(x: &DenseMatrix, y: &DenseMatrix) -> RookResult<DenseMatrix> {
    if x.rows != y.rows {
        return Err(RookError::Runtime {
            message: "non-conformable arguments".to_owned(),
            span: None,
        });
    }
    if [x.cols, y.cols, x.rows].contains(&0) {
        return Ok(DenseMatrix::zeros(x.cols, y.cols));
    }
    if x.data.iter().chain(y.data.iter()).all(|v| v.is_finite()) {
        return Ok(blas_gemm_finite(x, true, y, false));
    }
    matmul(&x.transpose(), y)
}

/// Evaluates `tcrossprod(x, y)` (`x %*% t(y)`).
///
/// # Arguments
/// * `x` - Left matrix (`m x k`).
/// * `y` - Right matrix (`n x k`).
///
/// # Returns
/// Transposed cross-product [`DenseMatrix`] (`m x n`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `x.cols != y.cols`.
pub fn tcrossprod(x: &DenseMatrix, y: &DenseMatrix) -> RookResult<DenseMatrix> {
    if x.cols != y.cols {
        return Err(RookError::Runtime {
            message: "non-conformable arguments".to_owned(),
            span: None,
        });
    }
    if [x.rows, y.rows, x.cols].contains(&0) {
        return Ok(DenseMatrix::zeros(x.rows, y.rows));
    }
    if x.data.iter().chain(y.data.iter()).all(|v| v.is_finite()) {
        return Ok(blas_gemm_finite(x, false, y, true));
    }
    matmul(x, &y.transpose())
}

/// Marshals column-major strides and invokes a `cblas_dgemm` function pointer safely on finite matrices.
///
/// # Arguments
/// * `dgemm_fn` - `cblas_dgemm` entrypoint (`Accelerate` or [`ExternalCblasProvider`]).
/// * `lhs_mat` - Matrix `A`.
/// * `trans_a` - Whether to transpose `A`.
/// * `rhs_mat` - Matrix `B`.
/// * `trans_b` - Whether to transpose `B`.
///
/// # Returns
/// Output [`DenseMatrix`].
#[must_use]
fn invoke_cblas_dgemm(
    dgemm_fn: CblasDgemmFn,
    lhs_mat: &DenseMatrix,
    trans_a: bool,
    rhs_mat: &DenseMatrix,
    trans_b: bool,
) -> DenseMatrix {
    let rows_out = if trans_a { lhs_mat.cols } else { lhs_mat.rows };
    let inner_k = if trans_a { lhs_mat.rows } else { lhs_mat.cols };
    let cols_out = if trans_b { rhs_mat.rows } else { rhs_mat.cols };
    let mut out = DenseMatrix::zeros(rows_out, cols_out);
    let mi = i32::try_from(rows_out).unwrap_or(0);
    let ni = i32::try_from(cols_out).unwrap_or(0);
    let ki = i32::try_from(inner_k).unwrap_or(0);
    let lda = i32::try_from(lhs_mat.rows.max(1)).unwrap_or(1);
    let ldb = i32::try_from(rhs_mat.rows.max(1)).unwrap_or(1);
    let ldc = i32::try_from(rows_out.max(1)).unwrap_or(1);
    let ta = if trans_a { CBLAS_TRANS } else { CBLAS_NO_TRANS };
    let tb = if trans_b { CBLAS_TRANS } else { CBLAS_NO_TRANS };
    // SAFETY: `lhs_mat.data` has `lhs_mat.rows * lhs_mat.cols` valid `f64` elements,
    // `rhs_mat.data` has `rhs_mat.rows * rhs_mat.cols` valid `f64` elements, `out.data`
    // is uniquely owned with `rows_out * cols_out` initialized `f64` elements, and leading
    // dimensions `lda`, `ldb`, `ldc` match exact column-major strides validated above.
    unsafe {
        dgemm_fn(
            CBLAS_COL_MAJOR,
            ta,
            tb,
            mi,
            ni,
            ki,
            1.0,
            lhs_mat.data.as_ptr(),
            lda,
            rhs_mat.data.as_ptr(),
            ldb,
            0.0,
            out.data.as_mut_ptr(),
            ldc,
        );
    }
    out
}

/// Reads `op(mat)[row, col]` with zero-padding when `row >= op_rows` or `col >= op_cols`.
///
/// # Arguments
/// * `mat` - Source [`DenseMatrix`].
/// * `transposed` - Whether `op(mat) == t(mat)`.
/// * `op_rows` - Logical row count of `op(mat)`.
/// * `op_cols` - Logical column count of `op(mat)`.
/// * `row` - Logical row index.
/// * `col` - Logical column index.
///
/// # Returns
/// Matrix element `f64`, or `0.0` outside bounds.
#[inline]
#[must_use]
fn read_op_padded(
    mat: &DenseMatrix,
    transposed: bool,
    op_rows: usize,
    op_cols: usize,
    row: usize,
    col: usize,
) -> f64 {
    if row >= op_rows || col >= op_cols {
        return 0.0;
    }
    if transposed {
        mat.get(col, row)
    } else {
        mat.get(row, col)
    }
}

/// Executes a register-tiled `4 x 4` fused-multiply-add (`FMA`) inner product over packed micro-panels.
///
/// Structured over `[f64; 4]` SIMD-width lanes (`256`-bit `AVX2` `YMM` / `2 x 128`-bit `NEON`)
/// with zero bounds checks or heap allocations inside the `KC` reduction loop.
///
/// # Arguments
/// * `a_panel` - Packed `kc x 4` contiguous rows of `op(A)`.
/// * `b_panel` - Packed `kc x 4` contiguous columns of `op(B)`.
///
/// # Returns
/// Accumulated `4 x 4` tile (`tile[row_offset][col_offset]`).
#[inline]
#[must_use]
fn dgemm_fma_microkernel_4x4(a_panel: &[[f64; 4]], b_panel: &[[f64; 4]]) -> [[f64; 4]; 4] {
    let mut r0 = [0.0_f64; 4];
    let mut r1 = [0.0_f64; 4];
    let mut r2 = [0.0_f64; 4];
    let mut r3 = [0.0_f64; 4];
    for (&[a0, a1, a2, a3], &[b0, b1, b2, b3]) in a_panel.iter().zip(b_panel.iter()) {
        let [r00, r01, r02, r03] = r0;
        r0 = [
            a0.mul_add(b0, r00),
            a0.mul_add(b1, r01),
            a0.mul_add(b2, r02),
            a0.mul_add(b3, r03),
        ];
        let [r10, r11, r12, r13] = r1;
        r1 = [
            a1.mul_add(b0, r10),
            a1.mul_add(b1, r11),
            a1.mul_add(b2, r12),
            a1.mul_add(b3, r13),
        ];
        let [r20, r21, r22, r23] = r2;
        r2 = [
            a2.mul_add(b0, r20),
            a2.mul_add(b1, r21),
            a2.mul_add(b2, r22),
            a2.mul_add(b3, r23),
        ];
        let [r30, r31, r32, r33] = r3;
        r3 = [
            a3.mul_add(b0, r30),
            a3.mul_add(b1, r31),
            a3.mul_add(b2, r32),
            a3.mul_add(b3, r33),
        ];
    }
    [r0, r1, r2, r3]
}

/// Packs a `kc x 4` column micro-panel of `op(rhs_mat)` starting at `(pc, col_base)` with zero-padding.
///
/// # Arguments
/// * `rhs_mat` - Right-hand [`DenseMatrix`].
/// * `trans_b` - Whether `op(rhs_mat) == t(rhs_mat)`.
/// * `pc` - Starting inner-dimension offset.
/// * `kc` - Active inner-panel width.
/// * `col_base` - Starting output column index.
/// * `b_strip` - Reusable packed panel destination buffer.
fn pack_b_panel_4(
    rhs_mat: &DenseMatrix,
    trans_b: bool,
    pc: usize,
    kc: usize,
    col_base: usize,
    b_strip: &mut Vec<[f64; 4]>,
) {
    let inner_k = if trans_b { rhs_mat.cols } else { rhs_mat.rows };
    let cols_out = if trans_b { rhs_mat.rows } else { rhs_mat.cols };
    b_strip.clear();
    for p_off in 0..kc {
        let k_idx = pc.saturating_add(p_off);
        b_strip.push([
            read_op_padded(rhs_mat, trans_b, inner_k, cols_out, k_idx, col_base),
            read_op_padded(
                rhs_mat,
                trans_b,
                inner_k,
                cols_out,
                k_idx,
                col_base.saturating_add(1),
            ),
            read_op_padded(
                rhs_mat,
                trans_b,
                inner_k,
                cols_out,
                k_idx,
                col_base.saturating_add(2),
            ),
            read_op_padded(
                rhs_mat,
                trans_b,
                inner_k,
                cols_out,
                k_idx,
                col_base.saturating_add(3),
            ),
        ]);
    }
}

/// Packs a `kc x 4` row micro-panel of `op(lhs_mat)` starting at `(row_base, pc)` with zero-padding.
///
/// # Arguments
/// * `lhs_mat` - Left-hand [`DenseMatrix`].
/// * `trans_a` - Whether `op(lhs_mat) == t(lhs_mat)`.
/// * `row_base` - Starting output row index.
/// * `pc` - Starting inner-dimension offset.
/// * `kc` - Active inner-panel width.
/// * `a_strip` - Reusable packed panel destination buffer.
fn pack_a_panel_4(
    lhs_mat: &DenseMatrix,
    trans_a: bool,
    row_base: usize,
    pc: usize,
    kc: usize,
    a_strip: &mut Vec<[f64; 4]>,
) {
    let rows_out = if trans_a { lhs_mat.cols } else { lhs_mat.rows };
    let inner_k = if trans_a { lhs_mat.rows } else { lhs_mat.cols };
    a_strip.clear();
    for p_off in 0..kc {
        let k_idx = pc.saturating_add(p_off);
        a_strip.push([
            read_op_padded(lhs_mat, trans_a, rows_out, inner_k, row_base, k_idx),
            read_op_padded(
                lhs_mat,
                trans_a,
                rows_out,
                inner_k,
                row_base.saturating_add(1),
                k_idx,
            ),
            read_op_padded(
                lhs_mat,
                trans_a,
                rows_out,
                inner_k,
                row_base.saturating_add(2),
                k_idx,
            ),
            read_op_padded(
                lhs_mat,
                trans_a,
                rows_out,
                inner_k,
                row_base.saturating_add(3),
                k_idx,
            ),
        ]);
    }
}

/// Accumulates a `4 x 4` microkernel tile into `out` at `(row_base, col_base)`, clipping edge remainders.
///
/// # Arguments
/// * `out` - Destination [`DenseMatrix`].
/// * `row_base` - Starting destination row index.
/// * `col_base` - Starting destination column index.
/// * `tile` - `4 x 4` register tile produced by [`dgemm_fma_microkernel_4x4`].
fn accum_tile_4x4(out: &mut DenseMatrix, row_base: usize, col_base: usize, tile: &[[f64; 4]; 4]) {
    for (r_sub, row_vals) in tile.iter().enumerate() {
        let r_abs = row_base.saturating_add(r_sub);
        if r_abs < out.rows {
            for (c_sub, &delta) in row_vals.iter().enumerate() {
                let c_abs = col_base.saturating_add(c_sub);
                if c_abs < out.cols {
                    out.set(r_abs, c_abs, out.get(r_abs, c_abs) + delta);
                }
            }
        }
    }
}

/// Clean-room, zero-transpose-clone, L1/L2 cache-blocked (`MC x KC x NC`), `4 x 4` register-tiled
/// `FMA` `DGEMM` kernel for finite double-precision matrices on Windows `MSVC` and Linux hosts.
///
/// # Arguments
/// * `lhs_mat` - Matrix `A`.
/// * `trans_a` - Whether to transpose `A`.
/// * `rhs_mat` - Matrix `B`.
/// * `trans_b` - Whether to transpose `B`.
///
/// # Returns
/// Product [`DenseMatrix`] (`op(A) * op(B)`).
#[must_use]
pub fn clean_room_tiled_dgemm_finite(
    lhs_mat: &DenseMatrix,
    trans_a: bool,
    rhs_mat: &DenseMatrix,
    trans_b: bool,
) -> DenseMatrix {
    let rows_out = if trans_a { lhs_mat.cols } else { lhs_mat.rows };
    let inner_k = if trans_a { lhs_mat.rows } else { lhs_mat.cols };
    let cols_out = if trans_b { rhs_mat.rows } else { rhs_mat.cols };
    let mut out = DenseMatrix::zeros(rows_out, cols_out);
    let mut b_strip = Vec::with_capacity(DGEMM_KC);
    let mut a_strip = Vec::with_capacity(DGEMM_KC);

    let mut jc: usize = 0;
    while jc < cols_out {
        let nc = cols_out.saturating_sub(jc).min(DGEMM_NC);
        let mut pc: usize = 0;
        while pc < inner_k {
            let kc = inner_k.saturating_sub(pc).min(DGEMM_KC);
            let mut jr: usize = 0;
            while jr < nc {
                let col_base = jc.saturating_add(jr);
                pack_b_panel_4(rhs_mat, trans_b, pc, kc, col_base, &mut b_strip);
                let mut ic: usize = 0;
                while ic < rows_out {
                    let mc = rows_out.saturating_sub(ic).min(DGEMM_MC);
                    let mut ir: usize = 0;
                    while ir < mc {
                        let row_base = ic.saturating_add(ir);
                        pack_a_panel_4(lhs_mat, trans_a, row_base, pc, kc, &mut a_strip);
                        let tile = dgemm_fma_microkernel_4x4(&a_strip, &b_strip);
                        accum_tile_4x4(&mut out, row_base, col_base, &tile);
                        ir = ir.saturating_add(4);
                    }
                    ic = ic.saturating_add(DGEMM_MC);
                }
                jr = jr.saturating_add(4);
            }
            pc = pc.saturating_add(DGEMM_KC);
        }
        jc = jc.saturating_add(DGEMM_NC);
    }
    out
}

/// Invokes `Accelerate` `cblas_dgemm` on macOS or [`clean_room_tiled_dgemm_finite`] on Windows/Linux.
///
/// # Arguments
/// * `lhs_mat` - Matrix `A`.
/// * `trans_a` - Whether to transpose `A`.
/// * `rhs_mat` - Matrix `B`.
/// * `trans_b` - Whether to transpose `B`.
///
/// # Returns
/// Output [`DenseMatrix`].
fn blas_gemm_finite(
    lhs_mat: &DenseMatrix,
    trans_a: bool,
    rhs_mat: &DenseMatrix,
    trans_b: bool,
) -> DenseMatrix {
    #[cfg(target_os = "macos")]
    {
        invoke_cblas_dgemm(cblas_dgemm, lhs_mat, trans_a, rhs_mat, trans_b)
    }

    #[cfg(not(target_os = "macos"))]
    {
        clean_room_tiled_dgemm_finite(lhs_mat, trans_a, rhs_mat, trans_b)
    }
}

/// Deterministic `NA_real_`-preserving matrix multiplication fallback (`RDouble` arithmetic).
///
/// # Arguments
/// * `lhs` - `m x k` matrix.
/// * `rhs` - `k x n` matrix.
///
/// # Returns
/// `m x n` [`DenseMatrix`].
fn na_preserving_matmul(lhs: &DenseMatrix, rhs: &DenseMatrix) -> DenseMatrix {
    let mut out = DenseMatrix::zeros(lhs.rows, rhs.cols);
    for c in 0..rhs.cols {
        for r in 0..lhs.rows {
            let mut acc = rook_core::RDouble::ZERO;
            for p in 0..lhs.cols {
                let lv = rook_core::RDouble::from_raw_bits(lhs.get(r, p).to_bits());
                let rv = rook_core::RDouble::from_raw_bits(rhs.get(p, c).to_bits());
                acc = acc.r_add(lv.r_mul(rv));
            }
            out.set(r, c, acc.to_f64());
        }
    }
    out
}

/// Computes `LU` factorization with partial pivoting, returning `(lu, pivots, swap_sign, singular)`.
///
/// # Arguments
/// * `mat` - Square `n x n` [`DenseMatrix`].
///
/// # Returns
/// `(lu_matrix, pivot_rows, det_sign, is_singular)`.
fn lu_factorize(mat: &DenseMatrix) -> (DenseMatrix, Vec<usize>, f64, bool) {
    let n = mat.rows;
    let mut lu = mat.clone();
    let mut piv: Vec<usize> = (0..n).collect();
    let mut sign = 1.0_f64;
    let mut singular = false;

    for k in 0..n {
        let mut max_row = k;
        let mut max_val = lu.get(k, k).abs();
        for r in k.saturating_add(1)..n {
            let v = lu.get(r, k).abs();
            if v > max_val {
                max_val = v;
                max_row = r;
            }
        }
        if max_val <= 1e-14 {
            singular = true;
            continue;
        }
        if max_row != k {
            for col in 0..n {
                let tmp = lu.get(k, col);
                lu.set(k, col, lu.get(max_row, col));
                lu.set(max_row, col, tmp);
            }
            piv.swap(k, max_row);
            sign = -sign;
        }
        let diag = lu.get(k, k);
        for r in k.saturating_add(1)..n {
            let factor = lu.get(r, k) / diag;
            lu.set(r, k, factor);
            for col in k.saturating_add(1)..n {
                let updated = factor.mul_add(-lu.get(k, col), lu.get(r, col));
                lu.set(r, col, updated);
            }
        }
    }
    (lu, piv, sign, singular)
}

/// Evaluates `det(mat)` via partial-pivoting `LU` factorization.
///
/// # Arguments
/// * `mat` - Square [`DenseMatrix`].
///
/// # Returns
/// Determinant `f64` (`0.0` if singular).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `mat` is non-square or contains `NA`/`Inf`.
pub fn det(mat: &DenseMatrix) -> RookResult<f64> {
    let n = mat.ensure_nonempty_square("det")?;
    mat.ensure_all_finite("det")?;
    let (lu, _, sign, singular) = lu_factorize(mat);
    if singular {
        return Ok(0.0);
    }
    let mut prod = sign;
    for i in 0..n {
        prod *= lu.get(i, i);
    }
    Ok(prod)
}

/// Solves `coef %*% sol == rhs` (`solve(coef, rhs)`) via partial-pivoting `LU` factorization.
///
/// # Arguments
/// * `coef` - Square `n x n` coefficient matrix.
/// * `rhs` - Right-hand side `n x m` matrix.
///
/// # Returns
/// Solution matrix `sol` (`n x m`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `coef` is singular, non-conformable, or non-finite.
pub fn solve(coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
    let dim_n = coef.ensure_nonempty_square("solve")?;
    if rhs.rows != dim_n {
        return Err(RookError::Runtime {
            message: "non-conformable arguments in 'solve'".to_owned(),
            span: None,
        });
    }
    coef.ensure_all_finite("solve")?;
    rhs.ensure_all_finite("solve")?;
    let (lu, piv, _, singular) = lu_factorize(coef);
    if singular {
        return Err(RookError::Runtime {
            message: "Lapack routine dgesv: system is exactly singular".to_owned(),
            span: None,
        });
    }
    let mut sol = DenseMatrix::zeros(dim_n, rhs.cols);
    for col in 0..rhs.cols {
        for row_i in 0..dim_n {
            let p_row = piv.get(row_i).copied().unwrap_or(row_i);
            let mut sum = rhs.get(p_row, col);
            for col_j in 0..row_i {
                sum = lu.get(row_i, col_j).mul_add(-sol.get(col_j, col), sum);
            }
            sol.set(row_i, col, sum);
        }
        for rev in 0..dim_n {
            let row_i = dim_n.saturating_sub(1).saturating_sub(rev);
            let mut sum = sol.get(row_i, col);
            for col_j in row_i.saturating_add(1)..dim_n {
                sum = lu.get(row_i, col_j).mul_add(-sol.get(col_j, col), sum);
            }
            sol.set(row_i, col, sum / lu.get(row_i, row_i));
        }
    }
    Ok(sol)
}

/// Computes matrix inverse `solve(a)` (`a %*% ainv == I`).
///
/// # Arguments
/// * `a` - Square `n x n` [`DenseMatrix`].
///
/// # Returns
/// Inverse [`DenseMatrix`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is singular or non-finite.
pub fn invert(a: &DenseMatrix) -> RookResult<DenseMatrix> {
    let n = a.ensure_nonempty_square("solve")?;
    solve(a, &DenseMatrix::identity(n))
}

/// Solves upper-triangular system `upper %*% sol == rhs` (`backsolve(upper, rhs)`).
///
/// # Arguments
/// * `upper` - Upper-triangular `n x n` [`DenseMatrix`].
/// * `rhs` - Right-hand side vector of length `n`.
///
/// # Returns
/// Solution vector `Vec<f64>`.
///
/// # Errors
/// Returns [`RookError::Runtime`] on singular diagonal, dimension mismatch, or non-finite input.
pub fn backsolve(upper: &DenseMatrix, rhs: &[f64]) -> RookResult<Vec<f64>> {
    let dim_n = upper.ensure_nonempty_square("backsolve")?;
    if rhs.len() != dim_n {
        return Err(RookError::Runtime {
            message: "incompatible dimensions in 'backsolve'".to_owned(),
            span: None,
        });
    }
    upper.ensure_all_finite("backsolve")?;
    let mut sol = vec![0.0; dim_n];
    for rev in 0..dim_n {
        let row_i = dim_n.saturating_sub(1).saturating_sub(rev);
        let diag = upper.get(row_i, row_i);
        if diag.abs() <= 1e-14 {
            return Err(RookError::Runtime {
                message: "singular matrix in 'backsolve'".to_owned(),
                span: None,
            });
        }
        let mut sum = rhs.get(row_i).copied().unwrap_or(0.0);
        for col_j in row_i.saturating_add(1)..dim_n {
            sum = upper
                .get(row_i, col_j)
                .mul_add(-sol.get(col_j).copied().unwrap_or(0.0), sum);
        }
        let _ = sol.get_mut(row_i).map(|slot| *slot = sum / diag);
    }
    Ok(sol)
}

/// Computes upper-triangular Cholesky factor `R` (`chol(a)`) such that `t(R) %*% R == a`.
///
/// # Arguments
/// * `a` - Symmetric positive-definite `n x n` [`DenseMatrix`].
///
/// # Returns
/// Upper-triangular [`DenseMatrix`] `R`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is non-square, non-finite, or not positive-definite.
pub fn chol(a: &DenseMatrix) -> RookResult<DenseMatrix> {
    let n = a.ensure_nonempty_square("chol")?;
    a.ensure_all_finite("chol")?;
    let mut r_mat = DenseMatrix::zeros(n, n);
    for i in 0..n {
        for j in i..n {
            let mut sum = a.get(i, j);
            for k in 0..i {
                sum = r_mat.get(k, i).mul_add(-r_mat.get(k, j), sum);
            }
            if i == j {
                if sum <= 1e-14 {
                    return Err(RookError::Runtime {
                        message: "the leading minor is not positive definite".to_owned(),
                        span: None,
                    });
                }
                r_mat.set(i, i, sum.sqrt());
            } else {
                r_mat.set(i, j, sum / r_mat.get(i, i));
            }
        }
    }
    Ok(r_mat)
}

/// Computes Householder `QR` factorization (`qr(a)`, `qr.Q`, `qr.R`).
///
/// # Arguments
/// * `a` - `m x n` [`DenseMatrix`] (`m >= 1`, `n >= 1`).
///
/// # Returns
/// [`QrDecomposition`] with `Q %*% R == a`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is empty or contains non-finite values.
pub fn qr(a: &DenseMatrix) -> RookResult<QrDecomposition> {
    if a.rows == 0 || a.cols == 0 {
        return Err(RookError::Runtime {
            message: "'qr' requires non-empty matrix".to_owned(),
            span: None,
        });
    }
    a.ensure_all_finite("qr")?;
    let m = a.rows;
    let n = a.cols;
    let k_lim = m.min(n);
    let mut r_full = a.clone();
    let mut q_full = DenseMatrix::identity(m);

    for k in 0..k_lim {
        let mut norm_sq = 0.0_f64;
        for i in k..m {
            let v = r_full.get(i, k);
            norm_sq = v.mul_add(v, norm_sq);
        }
        let norm = norm_sq.sqrt();
        if norm <= 1e-14 {
            continue;
        }
        let x0 = r_full.get(k, k);
        let alpha = if x0 >= 0.0 { -norm } else { norm };
        let mut v = vec![0.0_f64; m.saturating_sub(k)];
        let _ = v.first_mut().map(|first| *first = x0 - alpha);
        for (offset, slot) in v.iter_mut().enumerate().skip(1) {
            *slot = r_full.get(k.saturating_add(offset), k);
        }
        let v_norm_sq: f64 = v.iter().map(|x| x * x).sum();
        apply_householder_left(&mut r_full, k, &v, v_norm_sq);
        apply_householder_right(&mut q_full, k, &v, v_norm_sq);
    }

    let mut q_thin = DenseMatrix::zeros(m, k_lim);
    for c in 0..k_lim {
        for r in 0..m {
            q_thin.set(r, c, q_full.get(r, c));
        }
    }
    let mut r_thin = DenseMatrix::zeros(k_lim, n);
    let mut rank = 0_usize;
    for r in 0..k_lim {
        if r_full.get(r, r).abs() > 1e-10 {
            rank = rank.saturating_add(1);
        }
        for c in r..n {
            r_thin.set(r, c, r_full.get(r, c));
        }
    }
    Ok(QrDecomposition {
        rank,
        q: q_thin,
        r: r_thin,
    })
}

/// Applies `H = I - 2*(v*v^T)/||v||^2` from the left to `mat[k.., k..]`.
///
/// # Arguments
/// * `mat` - Mutable [`DenseMatrix`].
/// * `k` - Starting row/col offset.
/// * `v` - Householder vector of length `mat.rows - k`.
/// * `v_norm_sq` - Squared Euclidean norm of `v`.
fn apply_householder_left(mat: &mut DenseMatrix, k: usize, v: &[f64], v_norm_sq: f64) {
    let scale = 2.0 / v_norm_sq;
    for col in k..mat.cols {
        let mut dot = 0.0;
        for (idx, &vi) in v.iter().enumerate() {
            dot = vi.mul_add(mat.get(k.saturating_add(idx), col), dot);
        }
        let factor = scale * dot;
        for (idx, &vi) in v.iter().enumerate() {
            let row = k.saturating_add(idx);
            mat.set(row, col, factor.mul_add(-vi, mat.get(row, col)));
        }
    }
}

/// Applies `H = I - 2*(v*v^T)/||v||^2` from the right to `mat[.., k..]`.
///
/// # Arguments
/// * `mat` - Mutable [`DenseMatrix`].
/// * `k` - Starting column offset.
/// * `v` - Householder vector of length `mat.cols - k`.
/// * `v_norm_sq` - Squared Euclidean norm of `v`.
fn apply_householder_right(mat: &mut DenseMatrix, k: usize, v: &[f64], v_norm_sq: f64) {
    let scale = 2.0 / v_norm_sq;
    for row in 0..mat.rows {
        let mut dot = 0.0;
        for (idx, &vi) in v.iter().enumerate() {
            dot = mat.get(row, k.saturating_add(idx)).mul_add(vi, dot);
        }
        let factor = scale * dot;
        for (idx, &vi) in v.iter().enumerate() {
            let col = k.saturating_add(idx);
            mat.set(row, col, factor.mul_add(-vi, mat.get(row, col)));
        }
    }
}

/// Computes symmetric eigendecomposition (`eigen(a, symmetric = TRUE)`) via cyclic Jacobi rotations,
/// sorting eigenvalues in descending order (`values[0] >= values[1] >= ...`).
///
/// # Arguments
/// * `a` - Square symmetric `n x n` [`DenseMatrix`].
///
/// # Returns
/// [`EigenSymmetric`] with orthonormal `vectors` and descending `values`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is non-square or contains `NA`/`NaN`/`Inf`.
pub fn eigen_symmetric(a: &DenseMatrix) -> RookResult<EigenSymmetric> {
    let _ = a.ensure_nonempty_square("eigen")?;
    a.ensure_all_finite("eigen")?;
    Ok(eigen_symmetric_valid(a))
}

/// Internal symmetric Jacobi solver assuming `a` is already validated square, non-empty, and finite.
///
/// # Arguments
/// * `a` - Validated square symmetric [`DenseMatrix`].
///
/// # Returns
/// [`EigenSymmetric`] decomposition.
fn eigen_symmetric_valid(a: &DenseMatrix) -> EigenSymmetric {
    let n = a.rows;
    let mut d_mat = DenseMatrix::zeros(n, n);
    for r in 0..n {
        for c in 0..n {
            d_mat.set(r, c, f64::midpoint(a.get(r, c), a.get(c, r)));
        }
    }
    let mut v_mat = DenseMatrix::identity(n);

    for _sweep in 0..80 {
        let mut max_off = 0.0_f64;
        for p in 0..n {
            for q in p.saturating_add(1)..n {
                max_off = max_off.max(d_mat.get(p, q).abs());
            }
        }
        if max_off <= 1e-15 {
            break;
        }
        for p in 0..n {
            for q in p.saturating_add(1)..n {
                let apq = d_mat.get(p, q);
                if apq.abs() <= 1e-15 {
                    continue;
                }
                jacobi_rotate(&mut d_mat, &mut v_mat, p, q, apq);
            }
        }
    }

    let mut order: Vec<(usize, f64)> = (0..n).map(|i| (i, d_mat.get(i, i))).collect();
    order.sort_by(|a_it, b_it| b_it.1.total_cmp(&a_it.1));

    let mut values = Vec::with_capacity(n);
    let mut vectors = DenseMatrix::zeros(n, n);
    for (out_col, &(src_col, eval)) in order.iter().enumerate() {
        values.push(eval);
        for r in 0..n {
            vectors.set(r, out_col, v_mat.get(r, src_col));
        }
    }
    EigenSymmetric { values, vectors }
}

/// Applies a single 2x2 symmetric Jacobi similarity rotation annihilating `(idx_p, idx_q)`.
///
/// # Arguments
/// * `d_mat` - Working symmetric matrix.
/// * `v_mat` - Accumulated eigenvector matrix.
/// * `idx_p` - First pivot index.
/// * `idx_q` - Second pivot index.
/// * `apq` - Off-diagonal entry `d_mat[idx_p, idx_q]`.
fn jacobi_rotate(
    d_mat: &mut DenseMatrix,
    v_mat: &mut DenseMatrix,
    idx_p: usize,
    idx_q: usize,
    apq: f64,
) {
    let app = d_mat.get(idx_p, idx_p);
    let aqq = d_mat.get(idx_q, idx_q);
    let tau = (aqq - app) / (2.0 * apq);
    let tan_t = if tau >= 0.0 {
        1.0 / (tau + tau.mul_add(tau, 1.0).sqrt())
    } else {
        -1.0 / (-tau + tau.mul_add(tau, 1.0).sqrt())
    };
    let cos_c = 1.0 / tan_t.mul_add(tan_t, 1.0).sqrt();
    let sin_s = tan_t * cos_c;

    d_mat.set(idx_p, idx_p, tan_t.mul_add(-apq, app));
    d_mat.set(idx_q, idx_q, tan_t.mul_add(apq, aqq));
    d_mat.set(idx_p, idx_q, 0.0);
    d_mat.set(idx_q, idx_p, 0.0);

    for row_k in 0..d_mat.rows {
        if row_k != idx_p && row_k != idx_q {
            let dkp = d_mat.get(row_k, idx_p);
            let dkq = d_mat.get(row_k, idx_q);
            let rot_first = sin_s.mul_add(-dkq, cos_c * dkp);
            let rot_second = cos_c.mul_add(dkq, sin_s * dkp);
            d_mat.set(row_k, idx_p, rot_first);
            d_mat.set(idx_p, row_k, rot_first);
            d_mat.set(row_k, idx_q, rot_second);
            d_mat.set(idx_q, row_k, rot_second);
        }
        let vkp = v_mat.get(row_k, idx_p);
        let vkq = v_mat.get(row_k, idx_q);
        v_mat.set(row_k, idx_p, sin_s.mul_add(-vkq, cos_c * vkp));
        v_mat.set(row_k, idx_q, cos_c.mul_add(vkq, sin_s * vkp));
    }
}

/// Computes thin Singular Value Decomposition (`svd(a)`) with `a == u %*% diag(d) %*% t(v)`.
///
/// # Arguments
/// * `a` - `m x n` [`DenseMatrix`].
///
/// # Returns
/// [`SvdDecomposition`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is empty or contains `NA`/`NaN`/`Inf`.
pub fn svd(a: &DenseMatrix) -> RookResult<SvdDecomposition> {
    if a.rows == 0 || a.cols == 0 {
        return Err(RookError::Runtime {
            message: "'svd' requires non-empty matrix".to_owned(),
            span: None,
        });
    }
    a.ensure_all_finite("svd")?;
    if a.rows < a.cols {
        let tr = svd_tall_valid(&a.transpose());
        return Ok(SvdDecomposition {
            d: tr.d,
            u: tr.v,
            v: tr.u,
        });
    }
    Ok(svd_tall_valid(a))
}

/// Internal tall-or-square `SVD` assuming `a.rows >= a.cols >= 1` and all entries are finite.
///
/// # Arguments
/// * `a` - Validated `m x n` (`m >= n >= 1`) [`DenseMatrix`].
///
/// # Returns
/// [`SvdDecomposition`] factor triple.
fn svd_tall_valid(a: &DenseMatrix) -> SvdDecomposition {
    let m = a.rows;
    let n = a.cols;
    let ata = blas_gemm_finite(a, true, a, false);
    let eig = eigen_symmetric_valid(&ata);
    let av = blas_gemm_finite(a, false, &eig.vectors, false);

    let mut d_vals = Vec::with_capacity(n);
    let mut u_mat = DenseMatrix::zeros(m, n);
    let mut used_cols: Vec<Vec<f64>> = Vec::with_capacity(n);

    for col in 0..n {
        let sigma = eig.values.get(col).copied().unwrap_or(0.0).max(0.0).sqrt();
        d_vals.push(sigma);
        let u_col = if sigma > 1e-12 {
            (0..m).map(|r| av.get(r, col) / sigma).collect()
        } else {
            orthogonal_completion_col(m, &used_cols)
        };
        for (r, &uv) in u_col.iter().enumerate() {
            u_mat.set(r, col, uv);
        }
        used_cols.push(u_col);
    }

    SvdDecomposition {
        d: d_vals,
        u: u_mat,
        v: eig.vectors,
    }
}

/// Finds a unit `m`-vector orthogonal to `existing` columns for rank-deficient `U` completion in [`svd`].
///
/// # Arguments
/// * `m` - Vector dimension.
/// * `existing` - Orthonormal column vectors already chosen.
///
/// # Returns
/// Unit `f64` vector of length `m`.
fn orthogonal_completion_col(m: usize, existing: &[Vec<f64>]) -> Vec<f64> {
    let mut chosen = vec![0.0; m];
    for basis_idx in 0..m {
        let mut cand = vec![0.0; m];
        let _ = cand.get_mut(basis_idx).map(|slot| *slot = 1.0);
        for prev in existing {
            let dot: f64 = cand.iter().zip(prev.iter()).map(|(a, b)| a * b).sum();
            for (c_el, &p_el) in cand.iter_mut().zip(prev.iter()) {
                *c_el = dot.mul_add(-p_el, *c_el);
            }
        }
        let norm = cand.iter().map(|x| x * x).sum::<f64>().sqrt();
        if norm > 1e-8 {
            for c_el in &mut cand {
                *c_el /= norm;
            }
            chosen = cand;
            break;
        }
    }
    chosen
}
