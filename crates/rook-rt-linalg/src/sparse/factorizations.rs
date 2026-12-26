// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Elimination-tree sparse Cholesky (`SparseCholesky`) and Gilbert-Peierls sparse `LU` (`SparseLu`).

use super::{
    CscMatrix, SparseScalar, slice_add_f64, slice_bucket, slice_bucket_push, slice_get_copy,
    slice_set_copy, sparse_err,
};
use crate::linalg::DenseMatrix;
use rook_core::fast_contract_fma_f64;
use rook_error::{RookError, RookResult};

impl<T: SparseScalar> CscMatrix<T> {
    /// Converts `self` into a numeric [`CscMatrix<f64>`] (`dgCMatrix`), pruning structural zeros.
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
}

impl CscMatrix<f64> {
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

/// Packs per-column lower-triangular Cholesky entries into a [`CscMatrix<f64>`].
///
/// # Arguments
/// * `col_entries` - Column buckets `(row_i32, val)` with diagonal first.
/// * `dim_n` - Square matrix order.
///
/// # Returns
/// Assembled lower-triangular [`CscMatrix<f64>`].
fn pack_cholesky_csc(col_entries: &[Vec<(i32, f64)>], dim_n: usize) -> CscMatrix<f64> {
    let mut l_p = Vec::with_capacity(dim_n.saturating_add(1));
    l_p.push(0_i32);
    let mut l_i = Vec::new();
    let mut l_x = Vec::new();
    for k in 0..dim_n {
        for &(r_i32, val) in slice_bucket(col_entries, k) {
            l_i.push(r_i32);
            l_x.push(val);
        }
        l_p.push(i32::try_from(l_i.len()).unwrap_or(i32::MAX));
    }
    CscMatrix {
        i: l_i,
        p: l_p,
        x: l_x,
        dim: (dim_n, dim_n),
    }
}

/// Walks the elimination tree from `start_row` up to `step_k`, appending newly visited nodes to `reach_stack`.
///
/// # Arguments
/// * `start_row` - Upper-triangle row index (`< step_k`).
/// * `step_k` - Active Cholesky step index.
/// * `parent` - Mutable elimination-tree parent pointers.
/// * `visited` - Mutable visit-mark slice.
/// * `reach_stack` - Output topological reach stack.
fn trace_cholesky_etree_path(
    start_row: usize,
    step_k: usize,
    parent: &mut [Option<usize>],
    visited: &mut [usize],
    reach_stack: &mut Vec<usize>,
) {
    let mark = step_k.saturating_add(1);
    let mut path_buf: Vec<usize> = Vec::new();
    let mut node = start_row;
    while slice_get_copy(visited, node, 0) != mark {
        slice_set_copy(visited, node, mark);
        path_buf.push(node);
        if let Some(p_node) = slice_get_copy(parent, node, None) {
            node = p_node;
        } else {
            slice_set_copy(parent, node, Some(step_k));
            break;
        }
    }
    for &anc in path_buf.iter().rev() {
        reach_stack.push(anc);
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
/// [`SparseCholesky`] holding lower-triangular `CSC` factor `L`.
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
                trace_cholesky_etree_path(i_row, k, &mut parent, &mut visited, &mut reach_stack);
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

    Ok(SparseCholesky {
        l: pack_cholesky_csc(&col_entries, n),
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

/// Reusable workspace state for Gilbert-Peierls left-looking sparse `LU` factorization.
struct LuWorkState {
    /// Inverse pivot map from original row `r` to pivot step `Some(j)`.
    pinv: Vec<Option<usize>>,
    /// Chosen original pivot row for each factored column `j`.
    piv_row_of_col: Vec<usize>,
    /// Unpermuted off-diagonal lower-triangular columns `(orig_row, val)`.
    raw_l_cols: Vec<Vec<(usize, f64)>>,
    /// Upper-triangular columns `(step_row_i32, val)`.
    u_cols: Vec<Vec<(i32, f64)>>,
    /// Per-column DFS visit stamp array.
    visited_piv: Vec<usize>,
    /// Topological post-order reach stack of prior pivoted columns.
    reach_stack: Vec<usize>,
    /// Explicit iterative DFS `(col_j, next_edge_idx)` stack.
    dfs_stack: Vec<(usize, usize)>,
    /// Dense sparse-scattered active column accumulator.
    x_col: Vec<f64>,
    /// Candidate unpivoted row stamp array.
    cand_mark: Vec<usize>,
    /// Candidate unpivoted row indices touched during step `k`.
    cand_rows: Vec<usize>,
}

impl LuWorkState {
    /// Allocates zeroed Gilbert-Peierls `LU` workspace for an `n x n` matrix.
    ///
    /// # Arguments
    /// * `dim_n` - Square matrix order.
    ///
    /// # Returns
    /// Initialized [`LuWorkState`].
    fn new(dim_n: usize) -> Self {
        Self {
            pinv: vec![None; dim_n],
            piv_row_of_col: vec![0_usize; dim_n],
            raw_l_cols: vec![Vec::new(); dim_n],
            u_cols: vec![Vec::new(); dim_n],
            visited_piv: vec![0_usize; dim_n],
            reach_stack: Vec::new(),
            dfs_stack: Vec::new(),
            x_col: vec![0.0_f64; dim_n],
            cand_mark: vec![0_usize; dim_n],
            cand_rows: Vec::new(),
        }
    }

    /// Scatters column `step_k` of `mat_a` into `self.x_col` and computes topological DFS `reach_stack`.
    ///
    /// # Arguments
    /// * `mat_a` - Input `n x n` [`CscMatrix<f64>`].
    /// * `step_k` - Active column index.
    fn scatter_and_reach(&mut self, mat_a: &CscMatrix<f64>, step_k: usize) {
        let mark = step_k.saturating_add(1);
        self.reach_stack.clear();
        self.cand_rows.clear();

        let (a_start, a_end) = mat_a.col_range(step_k);
        for idx in a_start..a_end {
            let orig_r = usize::try_from(slice_get_copy(&mat_a.i, idx, 0)).unwrap_or(0);
            let val = slice_get_copy(&mat_a.x, idx, 0.0);
            slice_set_copy(&mut self.x_col, orig_r, val);
            if let Some(piv_j) = slice_get_copy(&self.pinv, orig_r, None) {
                if slice_get_copy(&self.visited_piv, piv_j, 0) != mark {
                    slice_set_copy(&mut self.visited_piv, piv_j, mark);
                    self.dfs_stack.push((piv_j, 0));
                    while let Some((cur_j, edge_idx)) = self.dfs_stack.pop() {
                        let edges = slice_bucket(&self.raw_l_cols, cur_j);
                        if let Some(&(nbr_orig_r, _)) = edges.get(edge_idx) {
                            self.dfs_stack.push((cur_j, edge_idx.saturating_add(1)));
                            if let Some(nbr_j) = slice_get_copy(&self.pinv, nbr_orig_r, None)
                                && slice_get_copy(&self.visited_piv, nbr_j, 0) != mark
                            {
                                slice_set_copy(&mut self.visited_piv, nbr_j, mark);
                                self.dfs_stack.push((nbr_j, 0));
                            }
                        } else {
                            self.reach_stack.push(cur_j);
                        }
                    }
                }
            } else {
                slice_set_copy(&mut self.cand_mark, orig_r, mark);
                self.cand_rows.push(orig_r);
            }
        }
    }

    /// Applies left-looking updates from `reach_stack`, selects partial pivot, and stores `L`/`U` column `step_k`.
    ///
    /// # Arguments
    /// * `step_k` - Active column index.
    /// * `sing_tol` - Numerical singularity threshold.
    ///
    /// # Returns
    /// `Ok(())` on non-singular pivot.
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] if `best_abs <= sing_tol`.
    fn left_looking_update_and_pivot(&mut self, step_k: usize, sing_tol: f64) -> RookResult<()> {
        let mark = step_k.saturating_add(1);
        for &j in self.reach_stack.iter().rev() {
            let piv_r = slice_get_copy(&self.piv_row_of_col, j, 0);
            let u_jk = slice_get_copy(&self.x_col, piv_r, 0.0);
            slice_set_copy(&mut self.x_col, piv_r, 0.0);
            if u_jk != 0.0 {
                slice_bucket_push(
                    &mut self.u_cols,
                    step_k,
                    (i32::try_from(j).unwrap_or(0), u_jk),
                );
                for &(r, l_rj) in slice_bucket(&self.raw_l_cols, j) {
                    slice_add_f64(&mut self.x_col, r, -l_rj * u_jk);
                    if slice_get_copy(&self.pinv, r, None).is_none()
                        && slice_get_copy(&self.cand_mark, r, 0) != mark
                    {
                        slice_set_copy(&mut self.cand_mark, r, mark);
                        self.cand_rows.push(r);
                    }
                }
            }
        }

        self.cand_rows.sort_unstable();
        let mut best_row: Option<usize> = None;
        let mut best_abs = 0.0_f64;
        for &r in &self.cand_rows {
            let v_abs = slice_get_copy(&self.x_col, r, 0.0).abs();
            if v_abs > best_abs {
                best_abs = v_abs;
                best_row = Some(r);
            }
        }
        let Some(chosen_row) = best_row.filter(|_| best_abs > sing_tol) else {
            let minor = i32::try_from(step_k.saturating_add(1)).unwrap_or(1);
            return Err(RookError::LapackBackend {
                routine: "sparse_lu",
                info: minor,
                detail: format!(
                    "system is computationally singular at column {minor} (|pivot| = {best_abs:.3e})"
                ),
            });
        };

        let piv_val = slice_get_copy(&self.x_col, chosen_row, 0.0);
        slice_set_copy(&mut self.x_col, chosen_row, 0.0);
        slice_set_copy(&mut self.pinv, chosen_row, Some(step_k));
        slice_set_copy(&mut self.piv_row_of_col, step_k, chosen_row);

        slice_bucket_push(
            &mut self.u_cols,
            step_k,
            (i32::try_from(step_k).unwrap_or(0), piv_val),
        );
        for &r in &self.cand_rows {
            if r != chosen_row {
                let v = slice_get_copy(&self.x_col, r, 0.0);
                slice_set_copy(&mut self.x_col, r, 0.0);
                if v != 0.0 {
                    slice_bucket_push(&mut self.raw_l_cols, step_k, (r, v / piv_val));
                }
            }
        }
        Ok(())
    }

    /// Finalizes `raw_l_cols`, `u_cols`, and `piv_row_of_col` into permuted `CSC` [`SparseLu`] factors.
    ///
    /// # Arguments
    /// * `dim_n` - Square matrix order.
    ///
    /// # Returns
    /// Completed [`SparseLu`].
    fn into_sparse_lu(self, dim_n: usize) -> SparseLu {
        let mut l_p = Vec::with_capacity(dim_n.saturating_add(1));
        l_p.push(0_i32);
        let mut l_i: Vec<i32> = Vec::new();
        let mut l_x: Vec<f64> = Vec::new();
        let mut remapped_col: Vec<(i32, f64)> = Vec::new();
        for k in 0..dim_n {
            l_i.push(i32::try_from(k).unwrap_or(0));
            l_x.push(1.0);
            remapped_col.clear();
            for &(orig_r, val) in slice_bucket(&self.raw_l_cols, k) {
                let step_r = slice_get_copy(&self.pinv, orig_r, None).unwrap_or(orig_r);
                remapped_col.push((i32::try_from(step_r).unwrap_or(0), val));
            }
            remapped_col.sort_by_key(|&(r, _)| r);
            for &(r, val) in &remapped_col {
                l_i.push(r);
                l_x.push(val);
            }
            l_p.push(i32::try_from(l_i.len()).unwrap_or(i32::MAX));
        }

        let mut u_p = Vec::with_capacity(dim_n.saturating_add(1));
        u_p.push(0_i32);
        let mut u_i: Vec<i32> = Vec::new();
        let mut u_x: Vec<f64> = Vec::new();
        let mut sorted_u_col: Vec<(i32, f64)> = Vec::new();
        for k in 0..dim_n {
            sorted_u_col.clear();
            sorted_u_col.extend_from_slice(slice_bucket(&self.u_cols, k));
            sorted_u_col.sort_by_key(|&(r, _)| r);
            for &(r, val) in &sorted_u_col {
                u_i.push(r);
                u_x.push(val);
            }
            u_p.push(i32::try_from(u_i.len()).unwrap_or(i32::MAX));
        }

        SparseLu {
            l: CscMatrix {
                i: l_i,
                p: l_p,
                x: l_x,
                dim: (dim_n, dim_n),
            },
            u: CscMatrix {
                i: u_i,
                p: u_p,
                x: u_x,
                dim: (dim_n, dim_n),
            },
            perm: self.piv_row_of_col,
        }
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
    let mut state = LuWorkState::new(n);
    for k in 0..n {
        state.scatter_and_reach(a, k);
        state.left_looking_update_and_pivot(k, sing_tol)?;
    }
    Ok(state.into_sparse_lu(n))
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
