// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sparse `CSC` (`dgCMatrix` / `lgCMatrix`) kernels (`rook-rt-linalg::sparse`).
//!
//! Provides [`SparseScalar`], [`CscMatrix`], triplet/dense/diagonal constructors, `SpMM`/`SpGEMM`,
//! [`SparseCholesky`], and Gilbert-Peierls [`SparseLu`].

/// Elimination-tree sparse Cholesky and Gilbert-Peierls left-looking sparse `LU` factorizations.
///
mod factorizations;
/// Linear-time `CSC` transpose, 2-D slicing/subassignment, sparse-dense `SpMM`, and Gustavson `SpGEMM`.
///
mod matmul;

pub use factorizations::{SparseCholesky, SparseLu, sparse_cholesky, sparse_lu, sparse_solve};

use rook_core::{NA_REAL_BITS, RDouble, RLogical};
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
pub(super) fn sparse_err(detail: impl Into<String>) -> RookError {
    RookError::SparseDimensionMismatch {
        detail: detail.into(),
    }
}

/// Scalar domain supported inside a Compressed Sparse Column [`CscMatrix<T>`].
pub trait SparseScalar: Copy + Clone + core::fmt::Debug + PartialEq {
    /// Additive / logical structural zero element (`0.0` or [`RLogical::False`]).
    fn zero() -> Self;

    /// Multiplicative / logical unit element (`1.0` or [`RLogical::True`]).
    fn one() -> Self;

    /// Returns `true` when `self` equals the structural zero value (`0.0` or `FALSE`; `NA`/`NaN` is `false`).
    fn is_zero(self) -> bool;

    /// Returns `true` when `self` represents R `NA` (`NA_real_`, `NaN`, or `RLogical::Na`).
    fn is_na_scalar(self) -> bool;

    /// Combines two duplicate triplet `(i, j)` entries (`+` for `f64`, Kleene `|` for [`RLogical`]).
    ///
    /// # Arguments
    /// * `rhs` - Second scalar at the same `(i, j)` coordinate.
    #[must_use]
    fn combine_duplicate(self, rhs: Self) -> Self;

    /// Converts `self` to its numeric `f64` representation (`FALSE -> 0.0`, `TRUE -> 1.0`, `NA -> NA_real_`).
    fn to_f64_numeric(self) -> f64;
}

impl SparseScalar for f64 {
    /// Returns `0.0`.
    fn zero() -> Self {
        0.0
    }

    /// Returns `1.0`.
    fn one() -> Self {
        1.0
    }

    /// Returns `true` iff `self == 0.0`.
    fn is_zero(self) -> bool {
        self == 0.0
    }

    /// Returns `true` iff `self.is_nan()`.
    fn is_na_scalar(self) -> bool {
        self.is_nan()
    }

    /// Sums duplicate `f64` entries preserving `NA_real_` vs `NaN`.
    ///
    /// # Arguments
    /// * `rhs` - Duplicate entry addend.
    fn combine_duplicate(self, rhs: Self) -> Self {
        RDouble::from_f64(self)
            .r_add(RDouble::from_f64(rhs))
            .to_f64()
    }

    /// Identity conversion returning `self`.
    fn to_f64_numeric(self) -> f64 {
        self
    }
}

impl SparseScalar for RLogical {
    /// Returns [`RLogical::False`].
    fn zero() -> Self {
        Self::False
    }

    /// Returns [`RLogical::True`].
    fn one() -> Self {
        Self::True
    }

    /// Returns `true` iff `self == RLogical::False`.
    fn is_zero(self) -> bool {
        self == Self::False
    }

    /// Returns `true` iff `self == RLogical::Na`.
    fn is_na_scalar(self) -> bool {
        self == Self::Na
    }

    /// Combines duplicate logical entries via Kleene disjunction (`self | rhs`).
    ///
    /// # Arguments
    /// * `rhs` - Duplicate logical operand.
    fn combine_duplicate(self, rhs: Self) -> Self {
        self.kleene_or(rhs)
    }

    /// Maps `FALSE -> 0.0`, `TRUE -> 1.0`, and `NA -> NA_real_`.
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

/// Validates `CSC` structural invariants (`p`, `i`, `x_len`, `dim`) in non-generic form.
///
/// # Arguments
/// * `dim` - `(nrow, ncol)` dimensions.
/// * `p` - Column pointer slice.
/// * `i` - Row index slice.
/// * `x_len` - Stored value count.
///
/// # Returns
/// `Ok(())` when all `CSC` invariants hold.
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
    /// Returns [`RookError::SparseDimensionMismatch`] (`E1503`) if any `CSC` structural invariant fails.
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
}
