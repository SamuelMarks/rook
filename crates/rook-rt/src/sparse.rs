// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sparse `CSC` (`dgCMatrix` / `lgCMatrix`) kernels (`rook-rt::sparse`).
//!
//! Implements:
//! - [`SparseScalar`] for `f64` (`dgCMatrix`) and [`rook_core::RLogical`] (`lgCMatrix`), preserving R's
//!   `NA_real_` (`0x7ff8_0000_0000_07a2`) and Kleene three-valued `NA` semantics.
//! - [`CscMatrix<T>`] (`i: Vec<i32>`, `p: Vec<i32>`, `x: Vec<T>`, `dim: (usize, usize)`)
//!   validating strictly increasing in-bounds row indices per column and monotonic column
//!   pointers (`p[0] == 0`, `p[c] <= p[c + 1]`, `p[ncol] == nnz`) on construction.
//! - Triplet `(i, j, x)` assembly, dense `<->` CSC conversions, [`CscMatrix::diagonal`],
//!   [`CscMatrix::identity`], linear-time `O(nrow + ncol + nnz)` [`CscMatrix::transpose`],
//!   `nnzero(x, na.counted)`, `rowSums`, `colSums`, 2-D `[` extraction, and `[<-` subassignment.
//! - Sparse-dense (`A %*% B`, `B %*% A`) and Gustavson sparse-sparse (`A %*% B`, `crossprod`,
//!   `tcrossprod`) matrix multiplication.
//! - `O(nnz(L))` elimination-tree up-looking sparse symmetric positive-definite Cholesky
//!   ([`SparseCholesky`], [`sparse_cholesky`]) and Gilbert-Peierls left-looking partial-pivoted
//!   sparse `LU` ([`SparseLu`], [`sparse_lu`], [`sparse_solve`]).

use crate::linalg::DenseMatrix;
use rook_core::{NA_REAL_BITS, RDouble, RLogical, fast_contract_fma_f64};
use rook_error::{RookError, RookResult};

/// Reads a `Copy` element at `idx` from `slice`, returning `fallback` when out of bounds.
///
/// # Arguments
/// * `slice` - Source slice.
/// * `idx` - Zero-based element index.
/// * `fallback` - Default value returned if `idx >= slice.len()`.
///
/// # Returns
/// Element at `idx` or `fallback`.
#[inline]
#[must_use]
pub fn slice_get_copy<T: Copy>(slice: &[T], idx: usize, fallback: T) -> T {
    slice.get(idx).copied().unwrap_or(fallback)
}

/// Writes `val` into `slice` at `idx` when in bounds.
///
/// # Arguments
/// * `slice` - Mutable destination slice.
/// * `idx` - Zero-based element index.
/// * `val` - Value to store.
#[inline]
pub fn slice_set_copy<T: Copy>(slice: &mut [T], idx: usize, val: T) {
    for slot in slice.iter_mut().skip(idx).take(1) {
        *slot = val;
    }
}

/// Adds `delta` to `slice[idx]` when in bounds.
///
/// # Arguments
/// * `slice` - Mutable `f64` accumulator slice.
/// * `idx` - Zero-based index.
/// * `delta` - Additive `f64` increment.
#[inline]
pub fn slice_add_f64(slice: &mut [f64], idx: usize, delta: f64) {
    for slot in slice.iter_mut().skip(idx).take(1) {
        *slot += delta;
    }
}

/// Returns `&vecs[idx]` as a slice, or `&[]` if `idx >= vecs.len()`.
///
/// # Arguments
/// * `vecs` - Slice of `Vec<T>` buckets.
/// * `idx` - Bucket index.
///
/// # Returns
/// Borrowed inner slice `&[T]`.
#[inline]
#[must_use]
pub fn slice_bucket<T>(vecs: &[Vec<T>], idx: usize) -> &[T] {
    vecs.get(idx).map_or(&[], Vec::as_slice)
}

/// Pushes `val` onto `vecs[idx]` when `idx < vecs.len()`.
///
/// # Arguments
/// * `vecs` - Mutable slice of `Vec<T>` buckets.
/// * `idx` - Bucket index.
/// * `val` - Value to append.
#[inline]
pub fn slice_bucket_push<T: Copy>(vecs: &mut [Vec<T>], idx: usize, val: T) {
    for bucket in vecs.iter_mut().skip(idx).take(1) {
        bucket.push(val);
    }
}

/// Constructs an `E1503` [`RookError::SparseDimensionMismatch`].
///
/// # Arguments
/// * `detail` - Structural invariant or dimension mismatch explanation.
///
/// # Returns
/// [`RookError::SparseDimensionMismatch`] error value.
#[inline]
#[must_use]
fn sparse_err(detail: impl Into<String>) -> RookError {
    RookError::SparseDimensionMismatch {
        detail: detail.into(),
    }
}

/// Scalar domain supported inside a Compressed Sparse Column [`CscMatrix<T>`].
pub trait SparseScalar: Copy + Clone + core::fmt::Debug + PartialEq {
    /// Additive / logical structural zero element (`0.0` or [`RLogical::False`]).
    ///
    /// # Returns
    /// Structural zero scalar.
    fn zero() -> Self;

    /// Multiplicative / logical unit element (`1.0` or [`RLogical::True`]).
    ///
    /// # Returns
    /// Unit scalar.
    fn one() -> Self;

    /// Returns `true` when `self` equals the structural zero value (`0.0` or `FALSE`).
    ///
    /// Note that `NA` and `NaN` are **not** structural zeros.
    ///
    /// # Returns
    /// `true` iff `self` is structural zero.
    fn is_zero(self) -> bool;

    /// Returns `true` when `self` represents R `NA` (`NA_real_`, `NaN`, or `RLogical::Na`).
    ///
    /// # Returns
    /// `true` iff `self` is missing or `NaN`.
    fn is_na_scalar(self) -> bool;

    /// Combines two duplicate triplet `(i, j)` entries (`+` for `f64`, Kleene `|` for [`RLogical`]).
    ///
    /// # Arguments
    /// * `rhs` - Second scalar at the same `(i, j)` coordinate.
    ///
    /// # Returns
    /// Combined scalar value.
    #[must_use]
    fn combine_duplicate(self, rhs: Self) -> Self;

    /// Converts `self` to its numeric `f64` representation (`FALSE -> 0.0`, `TRUE -> 1.0`, `NA -> NA_real_`).
    ///
    /// # Returns
    /// Numeric `f64` representation preserving `NA_real_`.
    fn to_f64_numeric(self) -> f64;
}

impl SparseScalar for f64 {
    /// Returns `0.0`.
    ///
    /// # Returns
    /// `0.0`.
    fn zero() -> Self {
        0.0
    }

    /// Returns `1.0`.
    ///
    /// # Returns
    /// `1.0`.
    fn one() -> Self {
        1.0
    }

    /// Returns `true` iff `self == 0.0`.
    ///
    /// # Returns
    /// `true` when zero (`NA`/`NaN` returns `false`).
    fn is_zero(self) -> bool {
        self == 0.0
    }

    /// Returns `true` iff `self.is_nan()`.
    ///
    /// # Returns
    /// `true` for `NA_real_` or `NaN`.
    fn is_na_scalar(self) -> bool {
        self.is_nan()
    }

    /// Sums duplicate `f64` entries preserving `NA_real_` vs `NaN`.
    ///
    /// # Arguments
    /// * `rhs` - Duplicate entry addend.
    ///
    /// # Returns
    /// R-accurate `self + rhs`.
    fn combine_duplicate(self, rhs: Self) -> Self {
        RDouble::from_f64(self)
            .r_add(RDouble::from_f64(rhs))
            .to_f64()
    }

    /// Identity conversion returning `self`.
    ///
    /// # Returns
    /// `self` as `f64`.
    fn to_f64_numeric(self) -> f64 {
        self
    }
}

impl SparseScalar for RLogical {
    /// Returns [`RLogical::False`].
    ///
    /// # Returns
    /// [`RLogical::False`].
    fn zero() -> Self {
        Self::False
    }

    /// Returns [`RLogical::True`].
    ///
    /// # Returns
    /// [`RLogical::True`].
    fn one() -> Self {
        Self::True
    }

    /// Returns `true` iff `self == RLogical::False`.
    ///
    /// # Returns
    /// `true` when `FALSE` (`NA` returns `false`).
    fn is_zero(self) -> bool {
        self == Self::False
    }

    /// Returns `true` iff `self == RLogical::Na`.
    ///
    /// # Returns
    /// `true` when `NA`.
    fn is_na_scalar(self) -> bool {
        self == Self::Na
    }

    /// Combines duplicate logical entries via Kleene disjunction (`self | rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Duplicate logical operand.
    ///
    /// # Returns
    /// `self.kleene_or(rhs)`.
    fn combine_duplicate(self, rhs: Self) -> Self {
        self.kleene_or(rhs)
    }

    /// Maps `FALSE -> 0.0`, `TRUE -> 1.0`, and `NA -> NA_real_`.
    ///
    /// # Returns
    /// Numeric `f64` representation.
    fn to_f64_numeric(self) -> f64 {
        match self {
            Self::False => 0.0,
            Self::True => 1.0,
            Self::Na => f64::from_bits(NA_REAL_BITS),
        }
    }
}

/// Strongly-typed S4-compatible Compressed Sparse Column (`CSC`) matrix (`dgCMatrix` / `lgCMatrix`).
///
/// Invariants guaranteed on every constructed instance:
/// - `dim.0 <= i32::MAX` and `dim.1 <= i32::MAX`.
/// - `p.len() == dim.1 + 1`, `p[0] == 0`, `p[c] <= p[c + 1]` for all `0 <= c < dim.1`, and `p[dim.1] == i.len() == x.len()`.
/// - Within every column `c`, row indices `i[p[c]..p[c + 1]]` satisfy `0 <= r < dim.0` and are strictly increasing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CscMatrix<T: SparseScalar> {
    /// Zero-based row indices for each stored entry (`@i` slot in `dgCMatrix`/`lgCMatrix`).
    pub i: Vec<i32>,
    /// Zero-based cumulative column pointer array of length `dim.1 + 1` (`@p` slot).
    pub p: Vec<i32>,
    /// Stored non-zero (and any retained explicit zero / `NA`) payload values (`@x` slot).
    pub x: Vec<T>,
    /// Matrix dimensions `(nrow, ncol)` (`@Dim` slot).
    pub dim: (usize, usize),
}

/// Validates that `(nrow, ncol)` both fit in `i32`, returning `nrow` as `i32`.
///
/// # Arguments
/// * `nrow` - Row count.
/// * `ncol` - Column count.
///
/// # Returns
/// `nrow` converted to `i32`.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] if `nrow > i32::MAX` or `ncol > i32::MAX`.
fn validate_dims_i32(nrow: usize, ncol: usize) -> RookResult<i32> {
    let Ok(nrow_i32) = i32::try_from(nrow) else {
        return Err(sparse_err(format!("nrow ({nrow}) exceeds i32::MAX")));
    };
    if i32::try_from(ncol).is_err() {
        return Err(sparse_err(format!("ncol ({ncol}) exceeds i32::MAX")));
    }
    Ok(nrow_i32)
}

/// Validates CSC structural invariants (`p`, `i`, `x_len`, `dim`) in non-generic form.
///
/// # Arguments
/// * `dim` - `(nrow, ncol)` dimensions.
/// * `p` - Column pointer slice.
/// * `i` - Row index slice.
/// * `x_len` - Stored value count.
///
/// # Returns
/// `Ok(())` when all CSC invariants hold.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] on any structural violation.
fn validate_csc_invariants(
    dim: (usize, usize),
    p: &[i32],
    i: &[i32],
    x_len: usize,
) -> RookResult<()> {
    let (nrow, ncol) = dim;
    let nrow_i32 = validate_dims_i32(nrow, ncol)?;
    let expected_p_len = ncol.saturating_add(1);
    if p.len() != expected_p_len {
        return Err(sparse_err(format!(
            "column pointer length {} must equal ncol + 1 ({expected_p_len})",
            p.len()
        )));
    }
    if i.len() != x_len {
        return Err(sparse_err(format!(
            "row index length ({}) must equal value length ({x_len})",
            i.len()
        )));
    }
    let p_first = slice_get_copy(p, 0, -1);
    if p_first != 0 {
        return Err(sparse_err(format!("p[0] must be 0 (got {p_first})")));
    }
    for col in 0..ncol {
        let start_i32 = slice_get_copy(p, col, 0);
        let end_i32 = slice_get_copy(p, col.saturating_add(1), 0);
        if end_i32 < start_i32 {
            return Err(sparse_err(format!(
                "column pointers must be non-decreasing: p[{col}] = {start_i32} > p[{}] = {end_i32}",
                col.saturating_add(1)
            )));
        }
    }
    let p_last = slice_get_copy(p, ncol, 0);
    let expected_nnz = usize::try_from(p_last).unwrap_or(0);
    if i.len() != expected_nnz {
        return Err(sparse_err(format!(
            "p[{ncol}] ({p_last}) must equal nnz ({})",
            i.len()
        )));
    }
    for col in 0..ncol {
        let start = usize::try_from(slice_get_copy(p, col, 0)).unwrap_or(0);
        let end = usize::try_from(slice_get_copy(p, col.saturating_add(1), 0)).unwrap_or(0);
        let mut prev_row: Option<i32> = None;
        for idx in start..end {
            let r = slice_get_copy(i, idx, -1);
            if r < 0 || r >= nrow_i32 {
                return Err(sparse_err(format!(
                    "row index {r} in column {col} out of bounds 0..{nrow_i32}"
                )));
            }
            if let Some(prev) = prev_row
                && r <= prev
            {
                return Err(sparse_err(format!(
                    "row indices in column {col} must be strictly increasing ({prev} followed by {r})"
                )));
            }
            prev_row = Some(r);
        }
    }
    Ok(())
}

/// Validates 2-D submatrix subscript bounds `(rows, cols)` against `(nrow, ncol)`.
///
/// # Arguments
/// * `dim` - `(nrow, ncol)`.
/// * `rows` - Row subscripts.
/// * `cols` - Column subscripts.
///
/// # Returns
/// `Ok(())` when all subscripts are in bounds.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] if any subscript exceeds `dim`.
fn validate_2d_subscripts(dim: (usize, usize), rows: &[usize], cols: &[usize]) -> RookResult<()> {
    let (nrow, ncol) = dim;
    for &r in rows {
        if r >= nrow {
            return Err(sparse_err(format!(
                "row subscript {r} out of bounds for {nrow} rows"
            )));
        }
    }
    for &c in cols {
        if c >= ncol {
            return Err(sparse_err(format!(
                "column subscript {c} out of bounds for {ncol} columns"
            )));
        }
    }
    Ok(())
}

/// Validates 2-D subassignment bounds and replacement length, returning `rows.len() * cols.len()`.
///
/// # Arguments
/// * `dim` - `(nrow, ncol)`.
/// * `rows` - Target row subscripts.
/// * `cols` - Target column subscripts.
/// * `vals_len` - Replacement value count.
///
/// # Returns
/// Target cell count (`0` when no-op).
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] on out-of-bounds indices or incompatible replacement length.
fn validate_subassign_spec(
    dim: (usize, usize),
    rows: &[usize],
    cols: &[usize],
    vals_len: usize,
) -> RookResult<usize> {
    validate_2d_subscripts(dim, rows, cols)?;
    let target_count = rows.len().saturating_mul(cols.len());
    if target_count > 0 && vals_len != target_count && vals_len != 1 {
        return Err(sparse_err(format!(
            "number of items to replace ({target_count}) is not a multiple of replacement length ({vals_len})"
        )));
    }
    Ok(target_count)
}

/// Validates `Diagonal(n, x)` order and vector length in non-generic form.
///
/// # Arguments
/// * `n` - Matrix order.
/// * `diag_len` - Diagonal vector length.
///
/// # Returns
/// `Ok(())` when `n <= i32::MAX` and `diag_len == n || diag_len == 1`.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] otherwise.
fn validate_diagonal_spec(n: usize, diag_len: usize) -> RookResult<()> {
    let _ = validate_dims_i32(n, n)?;
    if diag_len != n && diag_len != 1 {
        return Err(sparse_err(format!(
            "Diagonal({n}, x) requires length(x) == {n} or 1 (got {diag_len})"
        )));
    }
    Ok(())
}

/// Validates coordinate triplet lengths and index bounds in non-generic form.
///
/// # Arguments
/// * `dim` - `(nrow, ncol)`.
/// * `rows` - Row indices.
/// * `cols` - Column indices.
/// * `vals_len` - Value slice length.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] on mismatched lengths or out-of-bounds coordinates.
fn validate_triplet_coords(
    dim: (usize, usize),
    rows: &[usize],
    cols: &[usize],
    vals_len: usize,
) -> RookResult<()> {
    let (nrow, ncol) = dim;
    let _ = validate_dims_i32(nrow, ncol)?;
    if rows.len() != cols.len() || rows.len() != vals_len {
        return Err(sparse_err(format!(
            "triplet lengths must match: i ({}), j ({}), x ({vals_len})",
            rows.len(),
            cols.len()
        )));
    }
    for (&r, &c) in rows.iter().zip(cols.iter()) {
        if r >= nrow || c >= ncol {
            return Err(sparse_err(format!(
                "triplet coordinate ({r}, {c}) out of bounds for {nrow}x{ncol} sparse matrix"
            )));
        }
    }
    Ok(())
}

impl<T: SparseScalar> CscMatrix<T> {
    /// Constructs a [`CscMatrix<T>`] after validating column pointer monotonicity and sorted in-bounds row indices.
    ///
    /// # Arguments
    /// * `dim` - Matrix dimensions `(nrow, ncol)`.
    /// * `p` - Zero-based column pointers of length `ncol + 1`.
    /// * `i` - Zero-based row indices of length `p[ncol]`.
    /// * `x` - Stored values of length `i.len()`.
    ///
    /// # Returns
    /// Validated [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] (`E1503`) if any CSC structural invariant fails.
    pub fn new(dim: (usize, usize), p: Vec<i32>, i: Vec<i32>, x: Vec<T>) -> RookResult<Self> {
        validate_csc_invariants(dim, &p, &i, x.len())?;
        Ok(Self { i, p, x, dim })
    }

    /// Constructs an empty `nrow x ncol` [`CscMatrix<T>`] with zero stored entries.
    ///
    /// # Arguments
    /// * `nrow` - Number of rows.
    /// * `ncol` - Number of columns.
    ///
    /// # Returns
    /// Zero-filled sparse [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `nrow` or `ncol` exceeds `i32::MAX`.
    pub fn zeros(nrow: usize, ncol: usize) -> RookResult<Self> {
        let _ = validate_dims_i32(nrow, ncol)?;
        Ok(Self {
            i: Vec::new(),
            p: vec![0_i32; ncol.saturating_add(1)],
            x: Vec::new(),
            dim: (nrow, ncol),
        })
    }

    /// Assembles a [`CscMatrix<T>`] from 0-based coordinate triplets `(rows, cols, vals)`.
    ///
    /// Duplicate `(row, col)` coordinates are combined via [`SparseScalar::combine_duplicate`]
    /// (`+` for numeric, `|` for logical). When `drop_zeros` is `true`, structural zeros after
    /// duplicate combination are omitted from `@i`/`@x`.
    ///
    /// # Arguments
    /// * `dim` - Target dimensions `(nrow, ncol)`.
    /// * `rows` - Zero-based row coordinates.
    /// * `cols` - Zero-based column coordinates.
    /// * `vals` - Triplet values.
    /// * `drop_zeros` - Whether to prune structural zero values after combining duplicates.
    ///
    /// # Returns
    /// Assembled [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if triplet slice lengths mismatch or any coordinate is out of bounds.
    pub fn from_triplets(
        dim: (usize, usize),
        rows: &[usize],
        cols: &[usize],
        vals: &[T],
        drop_zeros: bool,
    ) -> RookResult<Self> {
        validate_triplet_coords(dim, rows, cols, vals.len())?;
        let ncol = dim.1;
        let mut buckets: Vec<Vec<(i32, T)>> = vec![Vec::new(); ncol];
        for ((&r, &c), &v) in rows.iter().zip(cols.iter()).zip(vals.iter()) {
            let r_i32 = i32::try_from(r).unwrap_or(0);
            slice_bucket_push(&mut buckets, c, (r_i32, v));
        }
        let mut p = Vec::with_capacity(ncol.saturating_add(1));
        p.push(0_i32);
        let mut out_i: Vec<i32> = Vec::with_capacity(vals.len());
        let mut out_x: Vec<T> = Vec::with_capacity(vals.len());
        let mut merged_col: Vec<(i32, T)> = Vec::new();
        for col_bucket in &mut buckets {
            col_bucket.sort_by_key(|&(r, _)| r);
            merged_col.clear();
            for &(r, v) in col_bucket.iter() {
                if let Some(last) = merged_col.last_mut()
                    && last.0 == r
                {
                    last.1 = last.1.combine_duplicate(v);
                } else {
                    merged_col.push((r, v));
                }
            }
            for &(r, v) in &merged_col {
                if !drop_zeros || !v.is_zero() {
                    out_i.push(r);
                    out_x.push(v);
                }
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        Ok(Self {
            i: out_i,
            p,
            x: out_x,
            dim,
        })
    }

    /// Converts a column-major dense slice (`nrow * ncol`) into a [`CscMatrix<T>`], omitting structural zeros.
    ///
    /// # Arguments
    /// * `nrow` - Number of rows.
    /// * `ncol` - Number of columns.
    /// * `data` - Column-major values of length `nrow * ncol`.
    ///
    /// # Returns
    /// Compressed [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `nrow * ncol != data.len()` or dimensions exceed `i32::MAX`.
    pub fn from_dense_col_major(nrow: usize, ncol: usize, data: &[T]) -> RookResult<Self> {
        let Some(expected) = nrow.checked_mul(ncol) else {
            return Err(sparse_err("dense matrix dimensions overflowed usize"));
        };
        if data.len() != expected {
            return Err(sparse_err(format!(
                "dense buffer length ({}) does not match {nrow}x{ncol}",
                data.len()
            )));
        }
        if i32::try_from(nrow).is_err() {
            return Err(sparse_err(format!("nrow ({nrow}) exceeds i32::MAX")));
        }
        if i32::try_from(ncol).is_err() {
            return Err(sparse_err(format!("ncol ({ncol}) exceeds i32::MAX")));
        }
        let mut p = Vec::with_capacity(ncol.saturating_add(1));
        p.push(0_i32);
        let mut out_i = Vec::new();
        let mut out_x = Vec::new();
        for col in 0..ncol {
            let base = col.saturating_mul(nrow);
            for row in 0..nrow {
                let v = slice_get_copy(data, base.saturating_add(row), T::zero());
                if !v.is_zero() {
                    out_i.push(i32::try_from(row).unwrap_or(0));
                    out_x.push(v);
                }
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        Ok(Self {
            i: out_i,
            p,
            x: out_x,
            dim: (nrow, ncol),
        })
    }

    /// Expands `self` into a column-major `Vec<T>` of length `nrow * ncol`.
    ///
    /// # Returns
    /// Dense column-major vector filled with [`SparseScalar::zero`] at structural zeros.
    #[must_use]
    pub fn to_dense_col_major(&self) -> Vec<T> {
        let (nrow, ncol) = self.dim;
        let total = nrow.saturating_mul(ncol);
        let mut out = vec![T::zero(); total];
        for col in 0..ncol {
            let (start, end) = self.col_range(col);
            let col_offset = col.saturating_mul(nrow);
            for idx in start..end {
                let r = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                let v = slice_get_copy(&self.x, idx, T::zero());
                slice_set_copy(&mut out, col_offset.saturating_add(r), v);
            }
        }
        out
    }

    /// Constructs an `n x n` sparse diagonal matrix (`Diagonal(n, x)`).
    ///
    /// Accepts `diag_vals` of length `n`, length `1` (recycled across all `n` diagonal entries),
    /// or empty when `n == 0`. Structural zero diagonal values are omitted from storage.
    ///
    /// # Arguments
    /// * `n` - Square matrix order.
    /// * `diag_vals` - Diagonal elements (`len == n` or `len == 1`).
    ///
    /// # Returns
    /// Diagonal [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `diag_vals` length is incompatible with `n`.
    pub fn diagonal(n: usize, diag_vals: &[T]) -> RookResult<Self> {
        validate_diagonal_spec(n, diag_vals.len())?;
        let mut p = Vec::with_capacity(n.saturating_add(1));
        p.push(0_i32);
        let mut out_i = Vec::with_capacity(n);
        let mut out_x = Vec::with_capacity(n);
        let recycle_single = diag_vals.len() == 1;
        for k in 0..n {
            let v_idx = if recycle_single { 0 } else { k };
            let v = slice_get_copy(diag_vals, v_idx, T::zero());
            if !v.is_zero() {
                out_i.push(i32::try_from(k).unwrap_or(0));
                out_x.push(v);
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(0));
        }
        Ok(Self {
            i: out_i,
            p,
            x: out_x,
            dim: (n, n),
        })
    }

    /// Constructs an `n x n` sparse identity matrix (`Diagonal(n)`).
    ///
    /// # Arguments
    /// * `n` - Matrix dimension.
    ///
    /// # Returns
    /// `n x n` unit diagonal [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `n` exceeds `i32::MAX`.
    pub fn identity(n: usize) -> RookResult<Self> {
        if n == 0 {
            Self::zeros(0, 0)
        } else {
            Self::diagonal(n, &[T::one()])
        }
    }

    /// Returns `(nrow, ncol)`.
    ///
    /// # Returns
    /// Matrix dimensions `(nrow, ncol)`.
    #[inline]
    #[must_use]
    pub const fn dim(&self) -> (usize, usize) {
        self.dim
    }

    /// Returns row count `nrow`.
    ///
    /// # Returns
    /// Number of rows.
    #[inline]
    #[must_use]
    pub const fn nrow(&self) -> usize {
        self.dim.0
    }

    /// Returns column count `ncol`.
    ///
    /// # Returns
    /// Number of columns.
    #[inline]
    #[must_use]
    pub const fn ncol(&self) -> usize {
        self.dim.1
    }

    /// Returns the number of structurally stored entries (`@x.len()`).
    ///
    /// # Returns
    /// Stored entry count.
    #[inline]
    #[must_use]
    pub const fn nnz_stored(&self) -> usize {
        self.x.len()
    }

    /// Returns the `[start, end)` storage index slice range for column `col`.
    ///
    /// # Arguments
    /// * `col` - Zero-based column index (`< ncol`).
    ///
    /// # Returns
    /// `(start, end)` half-open range into `self.i` and `self.x`.
    #[inline]
    #[must_use]
    pub fn col_range(&self, col: usize) -> (usize, usize) {
        let start = usize::try_from(slice_get_copy(&self.p, col, 0)).unwrap_or(0);
        let end = usize::try_from(slice_get_copy(&self.p, col.saturating_add(1), 0)).unwrap_or(0);
        (start, end)
    }

    /// Counts non-zero entries following R `Matrix::nnzero(x, na.counted)` semantics.
    ///
    /// - `na_counted == Some(true)`: counts entries where `!v.is_zero()` (`NA` counts as `1`).
    /// - `na_counted == Some(false)`: counts entries where `!v.is_zero() && !v.is_na_scalar()`.
    /// - `na_counted == None` (`NA`): returns `None` (`NA_integer_`) if any stored value is `NA`,
    ///   otherwise returns `Some(count)`.
    ///
    /// # Arguments
    /// * `na_counted` - `Some(true)`, `Some(false)`, or `None` (`NA`).
    ///
    /// # Returns
    /// `Some(nnz)` or `None` when `na_counted` is `None` and an `NA` value is present.
    #[must_use]
    pub fn nnzero(&self, na_counted: Option<bool>) -> Option<usize> {
        let mut count: usize = 0;
        for &v in &self.x {
            if v.is_na_scalar() {
                match na_counted {
                    Some(true) => count = count.saturating_add(1),
                    Some(false) => {}
                    None => return None,
                }
            } else if !v.is_zero() {
                count = count.saturating_add(1);
            }
        }
        Some(count)
    }

    /// Looks up element `(row, col)` without bounds error, returning `T::zero()` if absent or out of bounds.
    ///
    /// # Arguments
    /// * `row` - Zero-based row index.
    /// * `col` - Zero-based column index.
    ///
    /// # Returns
    /// Stored value at `(row, col)` or [`SparseScalar::zero`].
    #[inline]
    #[must_use]
    pub fn get_or_zero(&self, row: usize, col: usize) -> T {
        let target = i32::try_from(row).unwrap_or(-1);
        let (start, end) = self.col_range(col);
        let col_rows = self.i.get(start..end).unwrap_or(&[]);
        col_rows.binary_search(&target).map_or_else(
            |_| T::zero(),
            |rel| slice_get_copy(&self.x, start.saturating_add(rel), T::zero()),
        )
    }

    /// Looks up element `(row, col)` in `O(log(nnz_col))` via binary search.
    ///
    /// # Arguments
    /// * `row` - Zero-based row index.
    /// * `col` - Zero-based column index.
    ///
    /// # Returns
    /// Stored value at `(row, col)`, or [`SparseScalar::zero`] if absent.
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `row >= nrow` or `col >= ncol`.
    pub fn get(&self, row: usize, col: usize) -> RookResult<T> {
        if row >= self.dim.0 || col >= self.dim.1 {
            return Err(sparse_err(format!(
                "index ({row}, {col}) out of bounds for {}x{} sparse matrix",
                self.dim.0, self.dim.1
            )));
        }
        Ok(self.get_or_zero(row, col))
    }

    /// Removes any explicitly stored structural zero values (`v.is_zero()`).
    ///
    /// # Returns
    /// Pruned [`CscMatrix<T>`] with identical mathematical contents.
    #[must_use]
    pub fn drop_explicit_zeros(&self) -> Self {
        let (nrow, ncol) = self.dim;
        let mut p = Vec::with_capacity(ncol.saturating_add(1));
        p.push(0_i32);
        let mut out_i = Vec::with_capacity(self.i.len());
        let mut out_x = Vec::with_capacity(self.x.len());
        for col in 0..ncol {
            let (start, end) = self.col_range(col);
            for idx in start..end {
                let v = slice_get_copy(&self.x, idx, T::zero());
                if !v.is_zero() {
                    out_i.push(slice_get_copy(&self.i, idx, 0));
                    out_x.push(v);
                }
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        Self {
            i: out_i,
            p,
            x: out_x,
            dim: (nrow, ncol),
        }
    }

    /// Computes the transpose `t(self)` (`ncol x nrow`) in `O(nrow + ncol + nnz)` time.
    ///
    /// # Returns
    /// Transposed [`CscMatrix<T>`] with sorted row indices in every column.
    #[must_use]
    pub fn transpose(&self) -> Self {
        let (nrow, ncol) = self.dim;
        let nnz = self.x.len();
        let mut row_counts = vec![0_usize; nrow];
        for &r_i32 in &self.i {
            let r = usize::try_from(r_i32).unwrap_or(0);
            let prev = slice_get_copy(&row_counts, r, 0);
            slice_set_copy(&mut row_counts, r, prev.saturating_add(1));
        }
        let mut t_p = Vec::with_capacity(nrow.saturating_add(1));
        t_p.push(0_i32);
        let mut write_heads = Vec::with_capacity(nrow);
        let mut running: usize = 0;
        for &cnt in &row_counts {
            write_heads.push(running);
            running = running.saturating_add(cnt);
            t_p.push(i32::try_from(running).unwrap_or(i32::MAX));
        }
        let mut t_i = vec![0_i32; nnz];
        let mut t_x = vec![T::zero(); nnz];
        for col in 0..ncol {
            let col_i32 = i32::try_from(col).unwrap_or(0);
            let (start, end) = self.col_range(col);
            for idx in start..end {
                let r = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                let v = slice_get_copy(&self.x, idx, T::zero());
                let dst = slice_get_copy(&write_heads, r, 0);
                slice_set_copy(&mut t_i, dst, col_i32);
                slice_set_copy(&mut t_x, dst, v);
                slice_set_copy(&mut write_heads, r, dst.saturating_add(1));
            }
        }
        Self {
            i: t_i,
            p: t_p,
            x: t_x,
            dim: (ncol, nrow),
        }
    }

    /// Converts `self` into a numeric [`CscMatrix<f64>`] (`dgCMatrix`).
    ///
    /// Maps logical `FALSE -> 0`, `TRUE -> 1`, and `NA -> NA_real_` while pruning structural zeros.
    ///
    /// # Returns
    /// Numeric [`CscMatrix<f64>`].
    #[must_use]
    pub fn to_f64_csc(&self) -> CscMatrix<f64> {
        let (nrow, ncol) = self.dim;
        let mut p = Vec::with_capacity(ncol.saturating_add(1));
        p.push(0_i32);
        let mut out_i = Vec::with_capacity(self.i.len());
        let mut out_x = Vec::with_capacity(self.x.len());
        for col in 0..ncol {
            let (start, end) = self.col_range(col);
            for idx in start..end {
                let v = slice_get_copy(&self.x, idx, T::zero()).to_f64_numeric();
                if !v.is_zero() {
                    out_i.push(slice_get_copy(&self.i, idx, 0));
                    out_x.push(v);
                }
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        CscMatrix {
            i: out_i,
            p,
            x: out_x,
            dim: (nrow, ncol),
        }
    }

    /// Extracts a 2-D sparse submatrix `self[rows, cols]` supporting arbitrary permutations and duplicate indices.
    ///
    /// # Arguments
    /// * `rows` - Selected 0-based row indices.
    /// * `cols` - Selected 0-based column indices.
    ///
    /// # Returns
    /// Extracted `rows.len() x cols.len()` [`CscMatrix<T>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if any selected row or column is out of bounds.
    pub fn get_submatrix(&self, rows: &[usize], cols: &[usize]) -> RookResult<Self> {
        validate_2d_subscripts(self.dim, rows, cols)?;
        let nrow = self.dim.0;
        let mut row_positions: Vec<Vec<i32>> = vec![Vec::new(); nrow];
        for (new_r, &orig_r) in rows.iter().enumerate() {
            slice_bucket_push(
                &mut row_positions,
                orig_r,
                i32::try_from(new_r).unwrap_or(0),
            );
        }
        let mut p = Vec::with_capacity(cols.len().saturating_add(1));
        p.push(0_i32);
        let mut out_i: Vec<i32> = Vec::new();
        let mut out_x: Vec<T> = Vec::new();
        let mut col_pairs: Vec<(i32, T)> = Vec::new();
        for &orig_c in cols {
            col_pairs.clear();
            let (start, end) = self.col_range(orig_c);
            for idx in start..end {
                let orig_r = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                let val = slice_get_copy(&self.x, idx, T::zero());
                for &new_r_i32 in slice_bucket(&row_positions, orig_r) {
                    col_pairs.push((new_r_i32, val));
                }
            }
            col_pairs.sort_by_key(|&(r, _)| r);
            for &(r, v) in &col_pairs {
                if !v.is_zero() {
                    out_i.push(r);
                    out_x.push(v);
                }
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        Ok(Self {
            i: out_i,
            p,
            x: out_x,
            dim: (rows.len(), cols.len()),
        })
    }

    /// Updates a single `(row, col)` entry (`self[row, col] <- val`), preserving CSC invariants and pruning zeros.
    ///
    /// # Arguments
    /// * `row` - Zero-based row coordinate.
    /// * `col` - Zero-based column coordinate.
    /// * `val` - Replacement value.
    ///
    /// # Returns
    /// `()` on success.
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `(row, col)` is out of bounds.
    pub fn set_entry(&mut self, row: usize, col: usize, val: T) -> RookResult<()> {
        self.set_submatrix(&[row], &[col], &[val])
    }

    /// Performs 2-D subassignment `self[rows, cols] <- vals` (column-major `vals`, recycled if length `1`).
    ///
    /// Maintains sorted row indices and monotonic column pointers, removing entries overwritten with structural zero.
    ///
    /// # Arguments
    /// * `rows` - Target 0-based row indices.
    /// * `cols` - Target 0-based column indices.
    /// * `vals` - Replacement values (`len == rows.len() * cols.len()`, `len == 1`, or `0` when target is empty).
    ///
    /// # Returns
    /// `()` on success.
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] on out-of-bounds indices or incompatible replacement length.
    #[allow(clippy::too_many_lines)]
    pub fn set_submatrix(&mut self, rows: &[usize], cols: &[usize], vals: &[T]) -> RookResult<()> {
        let target_count = validate_subassign_spec(self.dim, rows, cols, vals.len())?;
        if target_count == 0 {
            return Ok(());
        }
        let ncol = self.dim.1;
        let mut col_updates: Vec<Vec<(i32, T)>> = vec![Vec::new(); ncol];
        let recycle_one = vals.len() == 1;
        for (cj, &orig_c) in cols.iter().enumerate() {
            for (ri, &orig_r) in rows.iter().enumerate() {
                let flat = cj.saturating_mul(rows.len()).saturating_add(ri);
                let v_idx = if recycle_one { 0 } else { flat };
                let v = slice_get_copy(vals, v_idx, T::zero());
                slice_bucket_push(
                    &mut col_updates,
                    orig_c,
                    (i32::try_from(orig_r).unwrap_or(0), v),
                );
            }
        }
        let mut new_p = Vec::with_capacity(ncol.saturating_add(1));
        new_p.push(0_i32);
        let mut new_i: Vec<i32> = Vec::with_capacity(self.i.len().saturating_add(target_count));
        let mut new_x: Vec<T> = Vec::with_capacity(self.x.len().saturating_add(target_count));
        let mut dedup_updates: Vec<(i32, T)> = Vec::new();
        for (col, upd) in col_updates.iter_mut().enumerate() {
            let (start, end) = self.col_range(col);
            if upd.is_empty() {
                for idx in start..end {
                    new_i.push(slice_get_copy(&self.i, idx, 0));
                    new_x.push(slice_get_copy(&self.x, idx, T::zero()));
                }
            } else {
                upd.sort_by_key(|&(r, _)| r);
                dedup_updates.clear();
                for &(r, v) in upd.iter() {
                    if let Some(last) = dedup_updates.last_mut()
                        && last.0 == r
                    {
                        last.1 = v;
                    } else {
                        dedup_updates.push((r, v));
                    }
                }
                let mut old_idx = start;
                let mut upd_idx: usize = 0;
                while old_idx < end || upd_idx < dedup_updates.len() {
                    let take_old = if old_idx < end && upd_idx < dedup_updates.len() {
                        let old_r = slice_get_copy(&self.i, old_idx, 0);
                        let upd_r = slice_get_copy(&dedup_updates, upd_idx, (0, T::zero())).0;
                        old_r < upd_r
                    } else {
                        old_idx < end
                    };
                    if take_old {
                        let old_r = slice_get_copy(&self.i, old_idx, 0);
                        let old_v = slice_get_copy(&self.x, old_idx, T::zero());
                        if !old_v.is_zero() {
                            new_i.push(old_r);
                            new_x.push(old_v);
                        }
                        old_idx = old_idx.saturating_add(1);
                    } else {
                        let (upd_r, upd_v) =
                            slice_get_copy(&dedup_updates, upd_idx, (0, T::zero()));
                        if old_idx < end && slice_get_copy(&self.i, old_idx, -1) == upd_r {
                            old_idx = old_idx.saturating_add(1);
                        }
                        if !upd_v.is_zero() {
                            new_i.push(upd_r);
                            new_x.push(upd_v);
                        }
                        upd_idx = upd_idx.saturating_add(1);
                    }
                }
            }
            new_p.push(i32::try_from(new_i.len()).unwrap_or(i32::MAX));
        }
        self.p = new_p;
        self.i = new_i;
        self.x = new_x;
        Ok(())
    }
}

impl CscMatrix<f64> {
    /// Converts `self` into a [`DenseMatrix`].
    ///
    /// # Returns
    /// Equivalent column-major [`DenseMatrix`].
    #[must_use]
    pub fn to_dense_matrix(&self) -> DenseMatrix {
        DenseMatrix {
            rows: self.dim.0,
            cols: self.dim.1,
            data: self.to_dense_col_major(),
        }
    }

    /// Constructs a [`CscMatrix<f64>`] from a [`DenseMatrix`].
    ///
    /// # Arguments
    /// * `dense` - Source column-major [`DenseMatrix`].
    ///
    /// # Returns
    /// Sparse [`CscMatrix<f64>`] omitting exact zeros.
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if dimensions exceed `i32::MAX`.
    pub fn from_dense_matrix(dense: &DenseMatrix) -> RookResult<Self> {
        Self::from_dense_col_major(dense.rows, dense.cols, &dense.data)
    }

    /// Computes column sums `colSums(self, na.rm = na_rm)` in `O(ncol + nnz)` time.
    ///
    /// Preserves R's exact `NA_real_` vs `NaN` distinction via [`RDouble::r_add`].
    ///
    /// # Arguments
    /// * `na_rm` - When `true`, `NA` and `NaN` entries are skipped.
    ///
    /// # Returns
    /// Vector of length `ncol` containing each column's sum.
    #[must_use]
    pub fn col_sums(&self, na_rm: bool) -> Vec<f64> {
        let ncol = self.dim.1;
        let mut sums = Vec::with_capacity(ncol);
        for col in 0..ncol {
            let (start, end) = self.col_range(col);
            let mut acc = RDouble::from_f64(0.0);
            for idx in start..end {
                let v = slice_get_copy(&self.x, idx, 0.0);
                if na_rm && v.is_nan() {
                    continue;
                }
                acc = acc.r_add(RDouble::from_f64(v));
            }
            sums.push(acc.to_f64());
        }
        sums
    }

    /// Computes row sums `rowSums(self, na.rm = na_rm)` in `O(nrow + nnz)` time.
    ///
    /// Preserves R's exact `NA_real_` vs `NaN` distinction via [`RDouble::r_add`].
    ///
    /// # Arguments
    /// * `na_rm` - When `true`, `NA` and `NaN` entries are skipped.
    ///
    /// # Returns
    /// Vector of length `nrow` containing each row's sum.
    #[must_use]
    pub fn row_sums(&self, na_rm: bool) -> Vec<f64> {
        let (nrow, ncol) = self.dim;
        let mut accs = vec![RDouble::from_f64(0.0); nrow];
        for col in 0..ncol {
            let (start, end) = self.col_range(col);
            for idx in start..end {
                let r = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                let v = slice_get_copy(&self.x, idx, 0.0);
                if na_rm && v.is_nan() {
                    continue;
                }
                let prev = slice_get_copy(&accs, r, RDouble::from_f64(0.0));
                slice_set_copy(&mut accs, r, prev.r_add(RDouble::from_f64(v)));
            }
        }
        accs.into_iter().map(RDouble::to_f64).collect()
    }

    /// Multiplies sparse `self` (`m x k`) by dense `rhs` (`k x n`), returning dense `C = self %*% rhs` (`m x n`).
    ///
    /// Runs in `O(nnz(self) * n + m * n)` without materializing `self` densely.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`DenseMatrix`] (`k x n`).
    ///
    /// # Returns
    /// Product [`DenseMatrix`] (`m x n`).
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `self.ncol() != rhs.rows`.
    pub fn matmul_dense_rhs(&self, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        let (m, k) = self.dim;
        if k != rhs.rows {
            return Err(sparse_err(format!(
                "non-conformable arguments in sparse %*% dense: {m}x{k} vs {}x{}",
                rhs.rows, rhs.cols
            )));
        }
        let n = rhs.cols;
        let mut out = DenseMatrix::zeros(m, n);
        for j in 0..n {
            for col in 0..k {
                let b_val = rhs.get(col, j);
                let (start, end) = self.col_range(col);
                if b_val == 0.0 {
                    for idx in start..end {
                        let a_val = slice_get_copy(&self.x, idx, 0.0);
                        if !a_val.is_finite() {
                            let r = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                            let prod = RDouble::from_f64(a_val)
                                .r_mul(RDouble::from_f64(0.0))
                                .to_f64();
                            let prev = out.get(r, j);
                            out.set(
                                r,
                                j,
                                RDouble::from_f64(prev)
                                    .r_add(RDouble::from_f64(prod))
                                    .to_f64(),
                            );
                        }
                    }
                } else if !b_val.is_finite() {
                    for r in 0..m {
                        let a_val = self.get_or_zero(r, col);
                        let prod = RDouble::from_f64(a_val)
                            .r_mul(RDouble::from_f64(b_val))
                            .to_f64();
                        let prev = out.get(r, j);
                        out.set(
                            r,
                            j,
                            RDouble::from_f64(prev)
                                .r_add(RDouble::from_f64(prod))
                                .to_f64(),
                        );
                    }
                } else {
                    for idx in start..end {
                        let r = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                        let a_val = slice_get_copy(&self.x, idx, 0.0);
                        let prev = out.get(r, j);
                        let updated = if a_val.is_finite() && prev.is_finite() {
                            fast_contract_fma_f64(a_val, b_val, prev)
                        } else {
                            let prod = RDouble::from_f64(a_val)
                                .r_mul(RDouble::from_f64(b_val))
                                .to_f64();
                            RDouble::from_f64(prev)
                                .r_add(RDouble::from_f64(prod))
                                .to_f64()
                        };
                        out.set(r, j, updated);
                    }
                }
            }
        }
        Ok(out)
    }

    /// Multiplies dense `lhs` (`m x k`) by sparse `self` (`k x n`), returning dense `C = lhs %*% self` (`m x n`).
    ///
    /// # Arguments
    /// * `lhs` - Left-hand [`DenseMatrix`] (`m x k`).
    ///
    /// # Returns
    /// Product [`DenseMatrix`] (`m x n`).
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `lhs.cols != self.nrow()`.
    pub fn matmul_dense_lhs(&self, lhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        let (k, n) = self.dim;
        if lhs.cols != k {
            return Err(sparse_err(format!(
                "non-conformable arguments in dense %*% sparse: {}x{} vs {k}x{n}",
                lhs.rows, lhs.cols
            )));
        }
        let m = lhs.rows;
        let lhs_all_finite = lhs.data.iter().all(|v| v.is_finite());
        let mut out = DenseMatrix::zeros(m, n);
        for j in 0..n {
            let (start, end) = self.col_range(j);
            if lhs_all_finite {
                for idx in start..end {
                    let p_row = usize::try_from(slice_get_copy(&self.i, idx, 0)).unwrap_or(0);
                    let b_val = slice_get_copy(&self.x, idx, 0.0);
                    if b_val.is_finite() {
                        for r in 0..m {
                            let prev = out.get(r, j);
                            out.set(r, j, fast_contract_fma_f64(lhs.get(r, p_row), b_val, prev));
                        }
                    } else {
                        for r in 0..m {
                            let prod = RDouble::from_f64(lhs.get(r, p_row))
                                .r_mul(RDouble::from_f64(b_val))
                                .to_f64();
                            let prev = out.get(r, j);
                            out.set(
                                r,
                                j,
                                RDouble::from_f64(prev)
                                    .r_add(RDouble::from_f64(prod))
                                    .to_f64(),
                            );
                        }
                    }
                }
            } else {
                for r in 0..m {
                    let mut acc = RDouble::from_f64(0.0);
                    for p_col in 0..k {
                        let a_val = lhs.get(r, p_col);
                        let b_val = self.get_or_zero(p_col, j);
                        acc = acc.r_add(RDouble::from_f64(a_val).r_mul(RDouble::from_f64(b_val)));
                    }
                    out.set(r, j, acc.to_f64());
                }
            }
        }
        Ok(out)
    }

    /// Multiplies sparse `self` (`m x k`) by sparse `rhs` (`k x n`) via Gustavson's column-wise `SpGEMM` algorithm.
    ///
    /// Runs in `O(m + n + sum_j flops(col_j))` time with sorted output row indices and automatic
    /// pruning of exact cancellation zeros.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand [`CscMatrix<f64>`] (`k x n`).
    ///
    /// # Returns
    /// Sparse product [`CscMatrix<f64>`] (`m x n`).
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `self.ncol() != rhs.nrow()`.
    #[allow(clippy::many_single_char_names)]
    pub fn spgemm(&self, rhs: &Self) -> RookResult<Self> {
        let (m, k) = self.dim;
        let (rhs_k, n) = rhs.dim;
        if k != rhs_k {
            return Err(sparse_err(format!(
                "non-conformable arguments in sparse %*% sparse: {m}x{k} vs {rhs_k}x{n}"
            )));
        }
        let mut p = Vec::with_capacity(n.saturating_add(1));
        p.push(0_i32);
        let mut out_i: Vec<i32> = Vec::new();
        let mut out_x: Vec<f64> = Vec::new();

        let mut marker = vec![0_usize; m];
        let mut acc = vec![RDouble::from_f64(0.0); m];
        let mut touched: Vec<usize> = Vec::new();

        for j in 0..n {
            let stamp = j.saturating_add(1);
            touched.clear();
            let (b_start, b_end) = rhs.col_range(j);
            for b_idx in b_start..b_end {
                let p_col = usize::try_from(slice_get_copy(&rhs.i, b_idx, 0)).unwrap_or(0);
                let b_val = slice_get_copy(&rhs.x, b_idx, 0.0);
                if b_val.is_finite() {
                    let (a_start, a_end) = self.col_range(p_col);
                    for a_idx in a_start..a_end {
                        let r = usize::try_from(slice_get_copy(&self.i, a_idx, 0)).unwrap_or(0);
                        let a_val = slice_get_copy(&self.x, a_idx, 0.0);
                        let prod = if a_val.is_finite() {
                            RDouble::from_f64(a_val * b_val)
                        } else {
                            RDouble::from_f64(a_val).r_mul(RDouble::from_f64(b_val))
                        };
                        if slice_get_copy(&marker, r, 0) == stamp {
                            let cur = slice_get_copy(&acc, r, RDouble::from_f64(0.0));
                            slice_set_copy(&mut acc, r, cur.r_add(prod));
                        } else {
                            slice_set_copy(&mut marker, r, stamp);
                            slice_set_copy(&mut acc, r, prod);
                            touched.push(r);
                        }
                    }
                } else {
                    for r in 0..m {
                        let a_val = self.get_or_zero(r, p_col);
                        let prod = RDouble::from_f64(a_val).r_mul(RDouble::from_f64(b_val));
                        if slice_get_copy(&marker, r, 0) == stamp {
                            let cur = slice_get_copy(&acc, r, RDouble::from_f64(0.0));
                            slice_set_copy(&mut acc, r, cur.r_add(prod));
                        } else {
                            slice_set_copy(&mut marker, r, stamp);
                            slice_set_copy(&mut acc, r, prod);
                            touched.push(r);
                        }
                    }
                }
            }
            touched.sort_unstable();
            for &r in &touched {
                let v = slice_get_copy(&acc, r, RDouble::from_f64(0.0)).to_f64();
                slice_set_copy(&mut acc, r, RDouble::from_f64(0.0));
                if !v.is_zero() {
                    out_i.push(i32::try_from(r).unwrap_or(0));
                    out_x.push(v);
                }
            }
            p.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        Ok(Self {
            i: out_i,
            p,
            x: out_x,
            dim: (m, n),
        })
    }

    /// Evaluates sparse `crossprod(self, rhs)` (`t(self) %*% rhs`, or `t(self) %*% self` when `rhs` is `None`).
    ///
    /// # Arguments
    /// * `rhs` - Optional right-hand [`CscMatrix<f64>`].
    ///
    /// # Returns
    /// Sparse cross-product [`CscMatrix<f64>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `self.nrow() != rhs.nrow()`.
    pub fn crossprod(&self, rhs: Option<&Self>) -> RookResult<Self> {
        let lhs_t = self.transpose();
        let target = rhs.unwrap_or(self);
        lhs_t.spgemm(target)
    }

    /// Evaluates sparse `tcrossprod(self, rhs)` (`self %*% t(rhs)`, or `self %*% t(self)` when `rhs` is `None`).
    ///
    /// # Arguments
    /// * `rhs` - Optional right-hand [`CscMatrix<f64>`].
    ///
    /// # Returns
    /// Sparse transposed cross-product [`CscMatrix<f64>`].
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `self.ncol() != rhs.ncol()`.
    pub fn tcrossprod(&self, rhs: Option<&Self>) -> RookResult<Self> {
        let rhs_t = rhs.unwrap_or(self).transpose();
        self.spgemm(&rhs_t)
    }

    /// Checks whether `self` is square and numerically symmetric within `tol_rel` (`|A_ij - A_ji| <= tol_rel * (1 + max(|A_ij|, |A_ji|))`).
    ///
    /// Runs in `O(nrow + ncol + nnz)` by comparing `self` against `self.transpose()`.
    ///
    /// # Arguments
    /// * `tol_rel` - Relative symmetry tolerance (e.g., `1e-12`).
    ///
    /// # Returns
    /// `true` iff `self` is square, all entries are finite, and `self` equals `t(self)` within `tol_rel`.
    #[must_use]
    pub fn is_symmetric_finite(&self, tol_rel: f64) -> bool {
        if self.dim.0 != self.dim.1 {
            return false;
        }
        if !self.x.iter().all(|v| v.is_finite()) {
            return false;
        }
        let trans = self.transpose();
        let n = self.dim.0;
        for col in 0..n {
            let (s_a, e_a) = self.col_range(col);
            let (s_b, e_b) = trans.col_range(col);
            let mut ia = s_a;
            let mut ib = s_b;
            while ia < e_a || ib < e_b {
                let ra = if ia < e_a {
                    slice_get_copy(&self.i, ia, i32::MAX)
                } else {
                    i32::MAX
                };
                let rb = if ib < e_b {
                    slice_get_copy(&trans.i, ib, i32::MAX)
                } else {
                    i32::MAX
                };
                let (va, vb) = match ra.cmp(&rb) {
                    core::cmp::Ordering::Equal => {
                        let a = slice_get_copy(&self.x, ia, 0.0);
                        let b = slice_get_copy(&trans.x, ib, 0.0);
                        ia = ia.saturating_add(1);
                        ib = ib.saturating_add(1);
                        (a, b)
                    }
                    core::cmp::Ordering::Less => {
                        let a = slice_get_copy(&self.x, ia, 0.0);
                        ia = ia.saturating_add(1);
                        (a, 0.0)
                    }
                    core::cmp::Ordering::Greater => {
                        let b = slice_get_copy(&trans.x, ib, 0.0);
                        ib = ib.saturating_add(1);
                        (0.0, b)
                    }
                };
                let scale = 1.0 + va.abs().max(vb.abs());
                if (va - vb).abs() > tol_rel * scale {
                    return false;
                }
            }
        }
        true
    }
}

/// Sparse symmetric positive-definite Cholesky factorization `A == L * L^T` where `L` is lower-triangular [`CscMatrix<f64>`].
#[derive(Debug, Clone, PartialEq)]
pub struct SparseCholesky {
    /// Sparse lower-triangular Cholesky factor `L` (`n x n`), with diagonal stored first in every column.
    pub l: CscMatrix<f64>,
}

impl SparseCholesky {
    /// Returns the sparse lower-triangular Cholesky factor `L`.
    ///
    /// # Returns
    /// Reference to `L` (`A == L %*% t(L)`).
    #[inline]
    #[must_use]
    pub const fn factor_l(&self) -> &CscMatrix<f64> {
        &self.l
    }

    /// Solves `A * X == rhs` (`L * L^T * X == rhs`) in `O(nnz(L) * nrhs)` via sparse forward and backward substitution.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand side [`DenseMatrix`] (`n x nrhs`).
    ///
    /// # Returns
    /// Solution [`DenseMatrix`] (`n x nrhs`).
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `rhs.rows != n`.
    pub fn solve_dense(&self, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        let n = self.l.nrow();
        if rhs.rows != n {
            return Err(sparse_err(format!(
                "non-conformable rhs in sparse Cholesky solve: expected {n} rows, got {}",
                rhs.rows
            )));
        }
        let nrhs = rhs.cols;
        let mut sol = rhs.clone();
        let mut work = vec![0.0_f64; n];
        for col_rhs in 0..nrhs {
            for r in 0..n {
                slice_set_copy(&mut work, r, sol.get(r, col_rhs));
            }
            for j in 0..n {
                let (start, end) = self.l.col_range(j);
                let diag_val = slice_get_copy(&self.l.x, start, 1.0);
                let y_j = slice_get_copy(&work, j, 0.0) / diag_val;
                slice_set_copy(&mut work, j, y_j);
                for idx in start.saturating_add(1)..end {
                    let r = usize::try_from(slice_get_copy(&self.l.i, idx, 0)).unwrap_or(0);
                    let off_val = slice_get_copy(&self.l.x, idx, 0.0);
                    slice_add_f64(&mut work, r, -off_val * y_j);
                }
            }
            for j in (0..n).rev() {
                let (start, end) = self.l.col_range(j);
                let mut sum = slice_get_copy(&work, j, 0.0);
                for idx in start.saturating_add(1)..end {
                    let r = usize::try_from(slice_get_copy(&self.l.i, idx, 0)).unwrap_or(0);
                    let off_val = slice_get_copy(&self.l.x, idx, 0.0);
                    sum = fast_contract_fma_f64(-off_val, slice_get_copy(&work, r, 0.0), sum);
                }
                let diag_val = slice_get_copy(&self.l.x, start, 1.0);
                slice_set_copy(&mut work, j, sum / diag_val);
            }
            for r in 0..n {
                sol.set(r, col_rhs, slice_get_copy(&work, r, 0.0));
            }
        }
        Ok(sol)
    }
}

/// Computes the elimination-tree up-looking sparse Cholesky factorization `A == L * L^T` for an `n x n` SPD [`CscMatrix<f64>`].
///
/// Runs in `O(nnz(L) + flops(L))` time and `O(n + nnz(L))` memory without forming any dense `n x n` buffer,
/// scaling cleanly to `50,000 x 50,000` sparse systems.
///
/// # Arguments
/// * `a` - Symmetric positive-definite `n x n` [`CscMatrix<f64>`].
///
/// # Returns
/// [`SparseCholesky`] holding lower-triangular CSC factor `L`.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] if `a` is not square or not symmetric, or
/// [`RookError::LapackBackend`] if `a` is not strictly positive-definite (`d_k <= 0` or non-finite).
pub fn sparse_cholesky(a: &CscMatrix<f64>) -> RookResult<SparseCholesky> {
    let (nrow, ncol) = a.dim();
    if nrow != ncol {
        return Err(sparse_err(format!(
            "sparse_cholesky requires a square matrix (got {nrow}x{ncol})"
        )));
    }
    if !a.is_symmetric_finite(1e-10) {
        return Err(sparse_err(
            "sparse_cholesky requires a finite symmetric matrix",
        ));
    }
    let n = nrow;
    let mut parent: Vec<Option<usize>> = vec![None; n];
    let mut visited = vec![0_usize; n];
    let mut x_row = vec![0.0_f64; n];
    let mut l_diag = vec![0.0_f64; n];
    let mut col_entries: Vec<Vec<(i32, f64)>> = vec![Vec::new(); n];
    let mut reach_stack: Vec<usize> = Vec::new();
    let mut path_buf: Vec<usize> = Vec::new();

    for k in 0..n {
        let mark = k.saturating_add(1);
        slice_set_copy(&mut visited, k, mark);
        reach_stack.clear();
        let mut d_k = 0.0_f64;

        let (a_start, a_end) = a.col_range(k);
        for idx in a_start..a_end {
            let i_row = usize::try_from(slice_get_copy(&a.i, idx, 0)).unwrap_or(0);
            let val = slice_get_copy(&a.x, idx, 0.0);
            if i_row == k {
                d_k += val;
            } else if i_row < k {
                slice_add_f64(&mut x_row, i_row, val);
                path_buf.clear();
                let mut node = i_row;
                while slice_get_copy(&visited, node, 0) != mark {
                    slice_set_copy(&mut visited, node, mark);
                    path_buf.push(node);
                    if let Some(p_node) = slice_get_copy(&parent, node, None) {
                        node = p_node;
                    } else {
                        slice_set_copy(&mut parent, node, Some(k));
                        break;
                    }
                }
                for &anc in path_buf.iter().rev() {
                    reach_stack.push(anc);
                }
            }
        }

        let k_i32 = i32::try_from(k).unwrap_or(0);
        for &m_col in reach_stack.iter().rev() {
            let x_m = slice_get_copy(&x_row, m_col, 0.0);
            slice_set_copy(&mut x_row, m_col, 0.0);
            let diag_m = slice_get_copy(&l_diag, m_col, 1.0);
            let l_km = x_m / diag_m;
            for &(r_p_i32, l_pm) in slice_bucket(&col_entries, m_col).iter().skip(1) {
                let r_p = usize::try_from(r_p_i32).unwrap_or(0);
                slice_add_f64(&mut x_row, r_p, -l_pm * l_km);
            }
            if l_km != 0.0 {
                slice_bucket_push(&mut col_entries, m_col, (k_i32, l_km));
            }
            d_k = fast_contract_fma_f64(-l_km, l_km, d_k);
        }

        if d_k <= 0.0 {
            let minor = i32::try_from(k.saturating_add(1)).unwrap_or(1);
            return Err(RookError::LapackBackend {
                routine: "sparse_cholesky",
                info: minor,
                detail: format!("the leading minor of order {minor} is not positive definite"),
            });
        }
        let diag_k = d_k.sqrt();
        slice_set_copy(&mut l_diag, k, diag_k);
        slice_bucket_push(&mut col_entries, k, (k_i32, diag_k));
    }

    let mut l_p = Vec::with_capacity(n.saturating_add(1));
    l_p.push(0_i32);
    let mut l_i = Vec::new();
    let mut l_x = Vec::new();
    for k in 0..n {
        for &(r_i32, val) in slice_bucket(&col_entries, k) {
            l_i.push(r_i32);
            l_x.push(val);
        }
        l_p.push(i32::try_from(l_i.len()).unwrap_or(i32::MAX));
    }
    Ok(SparseCholesky {
        l: CscMatrix {
            i: l_i,
            p: l_p,
            x: l_x,
            dim: (n, n),
        },
    })
}

/// Gilbert-Peierls sparse partial-pivoted `LU` factorization `P * A == L * U`.
#[derive(Debug, Clone, PartialEq)]
pub struct SparseLu {
    /// Unit lower-triangular [`CscMatrix<f64>`] (`n x n`), with unit diagonal `(j, 1.0)` first in each column.
    pub l: CscMatrix<f64>,
    /// Upper-triangular [`CscMatrix<f64>`] (`n x n`), with diagonal `(j, U_jj)` last in each column.
    pub u: CscMatrix<f64>,
    /// Row permutation `perm` of length `n` (`(P * b)[k] == b[perm[k]]`).
    pub perm: Vec<usize>,
}

impl SparseLu {
    /// Solves `A * X == rhs` (`L * U * X == P * rhs`) in `O((nnz(L) + nnz(U)) * nrhs)` time.
    ///
    /// # Arguments
    /// * `rhs` - Right-hand side [`DenseMatrix`] (`n x nrhs`).
    ///
    /// # Returns
    /// Solution [`DenseMatrix`] (`n x nrhs`).
    ///
    /// # Errors
    /// Returns [`RookError::SparseDimensionMismatch`] if `rhs.rows != n`.
    pub fn solve_dense(&self, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        let n = self.l.nrow();
        if rhs.rows != n {
            return Err(sparse_err(format!(
                "non-conformable rhs in sparse LU solve: expected {n} rows, got {}",
                rhs.rows
            )));
        }
        let nrhs = rhs.cols;
        let mut sol = DenseMatrix::zeros(n, nrhs);
        let mut work = vec![0.0_f64; n];

        for col_rhs in 0..nrhs {
            for k in 0..n {
                let orig_r = slice_get_copy(&self.perm, k, k);
                slice_set_copy(&mut work, k, rhs.get(orig_r, col_rhs));
            }
            for j in 0..n {
                let y_j = slice_get_copy(&work, j, 0.0);
                let (start, end) = self.l.col_range(j);
                for idx in start.saturating_add(1)..end {
                    let r = usize::try_from(slice_get_copy(&self.l.i, idx, 0)).unwrap_or(0);
                    let l_rj = slice_get_copy(&self.l.x, idx, 0.0);
                    slice_add_f64(&mut work, r, -l_rj * y_j);
                }
            }
            for j in (0..n).rev() {
                let (start, end) = self.u.col_range(j);
                let diag_idx = end.saturating_sub(1);
                let diag_val = slice_get_copy(&self.u.x, diag_idx, 1.0);
                let x_j = slice_get_copy(&work, j, 0.0) / diag_val;
                slice_set_copy(&mut work, j, x_j);
                for idx in start..diag_idx {
                    let r = usize::try_from(slice_get_copy(&self.u.i, idx, 0)).unwrap_or(0);
                    let off_val = slice_get_copy(&self.u.x, idx, 0.0);
                    slice_add_f64(&mut work, r, -off_val * x_j);
                }
            }
            for r in 0..n {
                sol.set(r, col_rhs, slice_get_copy(&work, r, 0.0));
            }
        }
        Ok(sol)
    }
}

/// Computes the Gilbert-Peierls left-looking sparse partial-pivoted `LU` factorization `P * A == L * U`.
///
/// # Arguments
/// * `a` - General square `n x n` [`CscMatrix<f64>`] with finite entries.
///
/// # Returns
/// [`SparseLu`] holding sparse unit-lower `L`, sparse upper `U`, and row permutation `perm`.
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] if `a` is non-square or contains `NA`/`NaN`/`Inf`,
/// or [`RookError::LapackBackend`] if `a` is numerically singular.
#[allow(clippy::too_many_lines)]
pub fn sparse_lu(a: &CscMatrix<f64>) -> RookResult<SparseLu> {
    let (nrow, ncol) = a.dim();
    if nrow != ncol {
        return Err(sparse_err(format!(
            "sparse_lu requires a square matrix (got {nrow}x{ncol})"
        )));
    }
    if !a.x.iter().all(|v| v.is_finite()) {
        return Err(sparse_err(
            "NA/NaN/Inf in foreign function call (sparse_lu)",
        ));
    }
    let n = nrow;
    if n == 0 {
        let empty = CscMatrix {
            i: Vec::new(),
            p: vec![0_i32],
            x: Vec::new(),
            dim: (0, 0),
        };
        return Ok(SparseLu {
            l: empty.clone(),
            u: empty,
            perm: Vec::new(),
        });
    }

    let max_abs = a.x.iter().fold(0.0_f64, |acc, &v| acc.max(v.abs()));
    let sing_tol = 1e-14 * max_abs.max(1.0);

    let mut pinv: Vec<Option<usize>> = vec![None; n];
    let mut piv_row_of_col = vec![0_usize; n];
    let mut raw_l_cols: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    let mut u_cols: Vec<Vec<(i32, f64)>> = vec![Vec::new(); n];

    let mut visited_piv = vec![0_usize; n];
    let mut reach_stack: Vec<usize> = Vec::new();
    let mut dfs_stack: Vec<(usize, usize)> = Vec::new();
    let mut x_col = vec![0.0_f64; n];
    let mut cand_mark = vec![0_usize; n];
    let mut cand_rows: Vec<usize> = Vec::new();

    for k in 0..n {
        let mark = k.saturating_add(1);
        reach_stack.clear();
        cand_rows.clear();

        let (a_start, a_end) = a.col_range(k);
        for idx in a_start..a_end {
            let orig_r = usize::try_from(slice_get_copy(&a.i, idx, 0)).unwrap_or(0);
            let val = slice_get_copy(&a.x, idx, 0.0);
            slice_set_copy(&mut x_col, orig_r, val);
            if let Some(piv_j) = slice_get_copy(&pinv, orig_r, None) {
                if slice_get_copy(&visited_piv, piv_j, 0) != mark {
                    slice_set_copy(&mut visited_piv, piv_j, mark);
                    dfs_stack.push((piv_j, 0));
                    while let Some((cur_j, edge_idx)) = dfs_stack.pop() {
                        let edges = slice_bucket(&raw_l_cols, cur_j);
                        if let Some(&(nbr_orig_r, _)) = edges.get(edge_idx) {
                            dfs_stack.push((cur_j, edge_idx.saturating_add(1)));
                            if let Some(nbr_j) = slice_get_copy(&pinv, nbr_orig_r, None)
                                && slice_get_copy(&visited_piv, nbr_j, 0) != mark
                            {
                                slice_set_copy(&mut visited_piv, nbr_j, mark);
                                dfs_stack.push((nbr_j, 0));
                            }
                        } else {
                            reach_stack.push(cur_j);
                        }
                    }
                }
            } else {
                slice_set_copy(&mut cand_mark, orig_r, mark);
                cand_rows.push(orig_r);
            }
        }

        for &j in reach_stack.iter().rev() {
            let piv_r = slice_get_copy(&piv_row_of_col, j, 0);
            let u_jk = slice_get_copy(&x_col, piv_r, 0.0);
            slice_set_copy(&mut x_col, piv_r, 0.0);
            if u_jk != 0.0 {
                slice_bucket_push(&mut u_cols, k, (i32::try_from(j).unwrap_or(0), u_jk));
                for &(r, l_rj) in slice_bucket(&raw_l_cols, j) {
                    slice_add_f64(&mut x_col, r, -l_rj * u_jk);
                    if slice_get_copy(&pinv, r, None).is_none()
                        && slice_get_copy(&cand_mark, r, 0) != mark
                    {
                        slice_set_copy(&mut cand_mark, r, mark);
                        cand_rows.push(r);
                    }
                }
            }
        }

        cand_rows.sort_unstable();
        let mut best_row: Option<usize> = None;
        let mut best_abs = 0.0_f64;
        for &r in &cand_rows {
            let v_abs = slice_get_copy(&x_col, r, 0.0).abs();
            if v_abs > best_abs {
                best_abs = v_abs;
                best_row = Some(r);
            }
        }
        let Some(chosen_row) = best_row.filter(|_| best_abs > sing_tol) else {
            let minor = i32::try_from(k.saturating_add(1)).unwrap_or(1);
            return Err(RookError::LapackBackend {
                routine: "sparse_lu",
                info: minor,
                detail: format!(
                    "system is computationally singular at column {minor} (|pivot| = {best_abs:.3e})"
                ),
            });
        };

        let piv_val = slice_get_copy(&x_col, chosen_row, 0.0);
        slice_set_copy(&mut x_col, chosen_row, 0.0);
        slice_set_copy(&mut pinv, chosen_row, Some(k));
        slice_set_copy(&mut piv_row_of_col, k, chosen_row);

        slice_bucket_push(&mut u_cols, k, (i32::try_from(k).unwrap_or(0), piv_val));
        for &r in &cand_rows {
            if r != chosen_row {
                let v = slice_get_copy(&x_col, r, 0.0);
                slice_set_copy(&mut x_col, r, 0.0);
                if v != 0.0 {
                    slice_bucket_push(&mut raw_l_cols, k, (r, v / piv_val));
                }
            }
        }
    }

    let mut l_p = Vec::with_capacity(n.saturating_add(1));
    l_p.push(0_i32);
    let mut l_i: Vec<i32> = Vec::new();
    let mut l_x: Vec<f64> = Vec::new();
    let mut remapped_col: Vec<(i32, f64)> = Vec::new();
    for k in 0..n {
        l_i.push(i32::try_from(k).unwrap_or(0));
        l_x.push(1.0);
        remapped_col.clear();
        for &(orig_r, val) in slice_bucket(&raw_l_cols, k) {
            let step_r = slice_get_copy(&pinv, orig_r, None).unwrap_or(orig_r);
            remapped_col.push((i32::try_from(step_r).unwrap_or(0), val));
        }
        remapped_col.sort_by_key(|&(r, _)| r);
        for &(r, val) in &remapped_col {
            l_i.push(r);
            l_x.push(val);
        }
        l_p.push(i32::try_from(l_i.len()).unwrap_or(i32::MAX));
    }

    let mut u_p = Vec::with_capacity(n.saturating_add(1));
    u_p.push(0_i32);
    let mut u_i: Vec<i32> = Vec::new();
    let mut u_x: Vec<f64> = Vec::new();
    let mut sorted_u_col: Vec<(i32, f64)> = Vec::new();
    for k in 0..n {
        sorted_u_col.clear();
        sorted_u_col.extend_from_slice(slice_bucket(&u_cols, k));
        sorted_u_col.sort_by_key(|&(r, _)| r);
        for &(r, val) in &sorted_u_col {
            u_i.push(r);
            u_x.push(val);
        }
        u_p.push(i32::try_from(u_i.len()).unwrap_or(i32::MAX));
    }

    Ok(SparseLu {
        l: CscMatrix {
            i: l_i,
            p: l_p,
            x: l_x,
            dim: (n, n),
        },
        u: CscMatrix {
            i: u_i,
            p: u_p,
            x: u_x,
            dim: (n, n),
        },
        perm: piv_row_of_col,
    })
}

/// Solves a square sparse linear system `a * X == b` (or computes `a^{-1}` when `rhs` is `None`).
///
/// Automatically dispatches to [`sparse_cholesky`] when `a` is symmetric positive-definite and
/// falls back seamlessly to general partial-pivoted [`sparse_lu`] when `a` is non-symmetric or indefinite.
///
/// # Arguments
/// * `a` - Square `n x n` coefficient [`CscMatrix<f64>`].
/// * `rhs` - Optional right-hand side [`DenseMatrix`] (`n x nrhs`); defaults to `I_n` when `None`.
///
/// # Returns
/// Dense solution matrix `X` (`n x nrhs` or `n x n`).
///
/// # Errors
/// Returns [`RookError::SparseDimensionMismatch`] on non-square/mismatched dimensions or non-finite entries,
/// or [`RookError::LapackBackend`] if `a` is singular.
pub fn sparse_solve(a: &CscMatrix<f64>, rhs: Option<&DenseMatrix>) -> RookResult<DenseMatrix> {
    let (nrow, ncol) = a.dim();
    if nrow != ncol {
        return Err(sparse_err(format!(
            "sparse solve requires a square matrix (got {nrow}x{ncol})"
        )));
    }
    let identity_fallback;
    let b = if let Some(b_mat) = rhs {
        if b_mat.rows != nrow {
            return Err(sparse_err(format!(
                "non-conformable arguments in sparse solve: {nrow}x{ncol} vs {}x{}",
                b_mat.rows, b_mat.cols
            )));
        }
        b_mat
    } else {
        identity_fallback = DenseMatrix::identity(nrow);
        &identity_fallback
    };

    if a.is_symmetric_finite(1e-12)
        && let Ok(chol) = sparse_cholesky(a)
    {
        return chol.solve_dense(b);
    }
    let lu = sparse_lu(a)?;
    lu.solve_dense(b)
}
