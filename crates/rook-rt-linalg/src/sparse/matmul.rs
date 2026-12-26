// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Sparse `CSC` transpose, 2-D slicing/subassignment, sparse-dense `SpMM`, and Gustavson `SpGEMM`.

use super::{
    CscMatrix, SparseScalar, slice_bucket, slice_bucket_push, slice_get_copy, slice_set_copy,
    sparse_err,
};
use crate::linalg::DenseMatrix;
use rook_core::{RDouble, fast_contract_fma_f64};
use rook_error::RookResult;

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
/// Returns [`rook_error::RookError::SparseDimensionMismatch`] if any subscript exceeds `dim`.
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
/// Returns [`rook_error::RookError::SparseDimensionMismatch`] on out-of-bounds indices or incompatible replacement length.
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

/// Merges sorted `(row, val)` subassignment updates with an existing `CSC` column slice, omitting zeros.
///
/// # Arguments
/// * `old_rows` - Existing sorted row indices for this column.
/// * `old_vals` - Existing values for this column.
/// * `upd` - Mutable column updates `(row, val)` (sorted in place; last write wins on duplicate rows).
/// * `new_i` - Output row index accumulator.
/// * `new_x` - Output value accumulator.
fn merge_column_subassign<T: SparseScalar>(
    old_rows: &[i32],
    old_vals: &[T],
    upd: &mut [(i32, T)],
    new_i: &mut Vec<i32>,
    new_x: &mut Vec<T>,
) {
    upd.sort_by_key(|&(r, _)| r);
    let mut dedup_updates: Vec<(i32, T)> = Vec::with_capacity(upd.len());
    for &(r, v) in upd.iter() {
        if let Some(last) = dedup_updates.last_mut()
            && last.0 == r
        {
            last.1 = v;
        } else {
            dedup_updates.push((r, v));
        }
    }
    let old_len = old_rows.len();
    let mut old_idx: usize = 0;
    let mut upd_idx: usize = 0;
    while old_idx < old_len || upd_idx < dedup_updates.len() {
        let take_old = if old_idx < old_len && upd_idx < dedup_updates.len() {
            let old_r = slice_get_copy(old_rows, old_idx, 0);
            let upd_r = slice_get_copy(&dedup_updates, upd_idx, (0, T::zero())).0;
            old_r < upd_r
        } else {
            old_idx < old_len
        };
        if take_old {
            let old_r = slice_get_copy(old_rows, old_idx, 0);
            let old_v = slice_get_copy(old_vals, old_idx, T::zero());
            if !old_v.is_zero() {
                new_i.push(old_r);
                new_x.push(old_v);
            }
            old_idx = old_idx.saturating_add(1);
        } else {
            let (upd_r, upd_v) = slice_get_copy(&dedup_updates, upd_idx, (0, T::zero()));
            if old_idx < old_len && slice_get_copy(old_rows, old_idx, -1) == upd_r {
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

impl<T: SparseScalar> CscMatrix<T> {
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if any selected row or column is out of bounds.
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

    /// Updates a single `(row, col)` entry (`self[row, col] <- val`), preserving `CSC` invariants and pruning zeros.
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if `(row, col)` is out of bounds.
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] on out-of-bounds indices or incompatible replacement length.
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
        for (col, upd) in col_updates.iter_mut().enumerate() {
            let (start, end) = self.col_range(col);
            if upd.is_empty() {
                for idx in start..end {
                    new_i.push(slice_get_copy(&self.i, idx, 0));
                    new_x.push(slice_get_copy(&self.x, idx, T::zero()));
                }
            } else {
                let old_rows = self.i.get(start..end).unwrap_or(&[]);
                let old_vals = self.x.get(start..end).unwrap_or(&[]);
                merge_column_subassign(old_rows, old_vals, upd, &mut new_i, &mut new_x);
            }
            new_p.push(i32::try_from(new_i.len()).unwrap_or(i32::MAX));
        }
        self.p = new_p;
        self.i = new_i;
        self.x = new_x;
        Ok(())
    }
}

/// Accumulates `csc[:, col] * b_val` into `out[:, out_col]`, preserving R `NA_real_` / `NaN` / `Inf` rules.
///
/// # Arguments
/// * `csc` - Left sparse matrix (`m x k`).
/// * `col` - Contraction column index in `csc`.
/// * `b_val` - Dense multiplier `rhs[col, out_col]`.
/// * `out_col` - Destination column index in `out`.
/// * `out` - Mutable output [`DenseMatrix`].
fn accum_sparse_col_into_dense(
    csc: &CscMatrix<f64>,
    col: usize,
    b_val: f64,
    out_col: usize,
    out: &mut DenseMatrix,
) {
    let nrow = csc.dim.0;
    let (start, end) = csc.col_range(col);
    if b_val == 0.0 {
        for idx in start..end {
            let a_val = slice_get_copy(&csc.x, idx, 0.0);
            if !a_val.is_finite() {
                let r = usize::try_from(slice_get_copy(&csc.i, idx, 0)).unwrap_or(0);
                let prod = RDouble::from_f64(a_val)
                    .r_mul(RDouble::from_f64(0.0))
                    .to_f64();
                let prev = out.get(r, out_col);
                out.set(
                    r,
                    out_col,
                    RDouble::from_f64(prev)
                        .r_add(RDouble::from_f64(prod))
                        .to_f64(),
                );
            }
        }
    } else if !b_val.is_finite() {
        for r in 0..nrow {
            let a_val = csc.get_or_zero(r, col);
            let prod = RDouble::from_f64(a_val)
                .r_mul(RDouble::from_f64(b_val))
                .to_f64();
            let prev = out.get(r, out_col);
            out.set(
                r,
                out_col,
                RDouble::from_f64(prev)
                    .r_add(RDouble::from_f64(prod))
                    .to_f64(),
            );
        }
    } else {
        for idx in start..end {
            let r = usize::try_from(slice_get_copy(&csc.i, idx, 0)).unwrap_or(0);
            let a_val = slice_get_copy(&csc.x, idx, 0.0);
            let prev = out.get(r, out_col);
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
            out.set(r, out_col, updated);
        }
    }
}

/// Scatters `lhs[:, p_col] * b_val` into Gustavson SPA `(marker, acc, touched)` for stamp `stamp`.
///
/// # Arguments
/// * `lhs` - Left [`CscMatrix<f64>`] (`lhs_rows x lhs_cols`).
/// * `p_col` - Active column index in `lhs`.
/// * `b_val` - Multiplier from `rhs`.
/// * `stamp` - Active 1-based column visit stamp.
/// * `spa` - Mutable `(marker, acc, touched)` SPA workspace tuple.
fn scatter_spgemm_entry(
    lhs: &CscMatrix<f64>,
    p_col: usize,
    b_val: f64,
    stamp: usize,
    spa: &mut (Vec<usize>, Vec<RDouble>, Vec<usize>),
) {
    let lhs_rows = lhs.dim.0;
    let (marker, acc, touched) = spa;
    if b_val.is_finite() {
        let (a_start, a_end) = lhs.col_range(p_col);
        for a_idx in a_start..a_end {
            let row_idx = usize::try_from(slice_get_copy(&lhs.i, a_idx, 0)).unwrap_or(0);
            let a_val = slice_get_copy(&lhs.x, a_idx, 0.0);
            let prod = if a_val.is_finite() {
                RDouble::from_f64(a_val * b_val)
            } else {
                RDouble::from_f64(a_val).r_mul(RDouble::from_f64(b_val))
            };
            if slice_get_copy(marker, row_idx, 0) == stamp {
                let cur = slice_get_copy(acc, row_idx, RDouble::from_f64(0.0));
                slice_set_copy(acc, row_idx, cur.r_add(prod));
            } else {
                slice_set_copy(marker, row_idx, stamp);
                slice_set_copy(acc, row_idx, prod);
                touched.push(row_idx);
            }
        }
    } else {
        for row_idx in 0..lhs_rows {
            let a_val = lhs.get_or_zero(row_idx, p_col);
            let prod = RDouble::from_f64(a_val).r_mul(RDouble::from_f64(b_val));
            if slice_get_copy(marker, row_idx, 0) == stamp {
                let cur = slice_get_copy(acc, row_idx, RDouble::from_f64(0.0));
                slice_set_copy(acc, row_idx, cur.r_add(prod));
            } else {
                slice_set_copy(marker, row_idx, stamp);
                slice_set_copy(acc, row_idx, prod);
                touched.push(row_idx);
            }
        }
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if dimensions exceed `i32::MAX`.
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if `self.ncol() != rhs.rows`.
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
        for out_col in 0..n {
            for col in 0..k {
                accum_sparse_col_into_dense(self, col, rhs.get(col, out_col), out_col, &mut out);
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if `lhs.cols != self.nrow()`.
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if `self.ncol() != rhs.nrow()`.
    pub fn spgemm(&self, rhs: &Self) -> RookResult<Self> {
        let (lhs_rows, lhs_cols) = self.dim;
        let (rhs_rows, rhs_cols) = rhs.dim;
        if lhs_cols != rhs_rows {
            return Err(sparse_err(format!(
                "non-conformable arguments in sparse %*% sparse: {lhs_rows}x{lhs_cols} vs {rhs_rows}x{rhs_cols}"
            )));
        }
        let mut col_ptrs = Vec::with_capacity(rhs_cols.saturating_add(1));
        col_ptrs.push(0_i32);
        let mut out_i: Vec<i32> = Vec::new();
        let mut out_x: Vec<f64> = Vec::new();
        let mut spa = (
            vec![0_usize; lhs_rows],
            vec![RDouble::from_f64(0.0); lhs_rows],
            Vec::new(),
        );

        for out_col in 0..rhs_cols {
            let stamp = out_col.saturating_add(1);
            spa.2.clear();
            let (b_start, b_end) = rhs.col_range(out_col);
            for b_idx in b_start..b_end {
                let p_col = usize::try_from(slice_get_copy(&rhs.i, b_idx, 0)).unwrap_or(0);
                let b_val = slice_get_copy(&rhs.x, b_idx, 0.0);
                scatter_spgemm_entry(self, p_col, b_val, stamp, &mut spa);
            }
            spa.2.sort_unstable();
            for &row_idx in &spa.2 {
                let cell_val = slice_get_copy(&spa.1, row_idx, RDouble::from_f64(0.0)).to_f64();
                slice_set_copy(&mut spa.1, row_idx, RDouble::from_f64(0.0));
                if !cell_val.is_zero() {
                    out_i.push(i32::try_from(row_idx).unwrap_or(0));
                    out_x.push(cell_val);
                }
            }
            col_ptrs.push(i32::try_from(out_i.len()).unwrap_or(i32::MAX));
        }
        Ok(Self {
            i: out_i,
            p: col_ptrs,
            x: out_x,
            dim: (lhs_rows, rhs_cols),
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if `self.nrow() != rhs.nrow()`.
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
    /// Returns [`rook_error::RookError::SparseDimensionMismatch`] if `self.ncol() != rhs.ncol()`.
    pub fn tcrossprod(&self, rhs: Option<&Self>) -> RookResult<Self> {
        let rhs_t = rhs.unwrap_or(self).transpose();
        self.spgemm(&rhs_t)
    }
}
