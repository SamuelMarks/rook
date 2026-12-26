// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pivoted Cholesky (`chol_pivoted`), `chol2inv`, real pivoted `QR` (`qr.*`), `rcond`, and Pade `real_expm`.

use super::complex_eigen_svd::complex_svd_finite;
use super::{ComplexMatrix, MatrixNormKind, rt_err, usize_to_f64};
use crate::linalg::{DenseMatrix, clean_room_tiled_dgemm_finite, invert, solve};
use crate::sparse::{slice_get_copy, slice_set_copy};
use rook_core::fast_contract_fma_f64;
use rook_error::RookResult;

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

/// Swaps upper-triangular Cholesky rows/columns `(step_k, best_col)` in place (`step_k < best_col`).
/// # Arguments
/// * `chol_r`, `step_k`, `best_col` - Upper-triangular workspace, active step, and chosen pivot column.
fn swap_pivoted_chol_columns(chol_r: &mut DenseMatrix, step_k: usize, best_col: usize) {
    let dim_n = chol_r.rows;
    for row in 0..step_k {
        let tmp = chol_r.get(row, step_k);
        chol_r.set(row, step_k, chol_r.get(row, best_col));
        chol_r.set(row, best_col, tmp);
    }
    let diag_best = chol_r.get(best_col, best_col);
    let diag_cur = chol_r.get(step_k, step_k);
    chol_r.set(step_k, step_k, diag_best);
    chol_r.set(best_col, best_col, diag_cur);
    for mid in step_k.saturating_add(1)..best_col {
        let tmp = chol_r.get(step_k, mid);
        chol_r.set(step_k, mid, chol_r.get(mid, best_col));
        chol_r.set(mid, best_col, tmp);
    }
    for tail in best_col.saturating_add(1)..dim_n {
        let tmp = chol_r.get(step_k, tail);
        chol_r.set(step_k, tail, chol_r.get(best_col, tail));
        chol_r.set(best_col, tail, tmp);
    }
}

/// Computes diagonal-pivoted Cholesky factorization `chol(x, pivot = TRUE, tol)` for SPD / PSD matrices.
/// # Arguments
/// * `a`, `tol` - Square symmetric [`DenseMatrix`] and optional pivot tolerance.
/// # Returns
/// [`PivotedCholesky`] carrying `r`, `pivot`, and `rank`.
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `a` is non-square or contains non-finite entries.
pub fn chol_pivoted(a: &DenseMatrix, tol: Option<f64>) -> RookResult<PivotedCholesky> {
    if a.rows != a.cols {
        return Err(rt_err("non-square matrix in 'chol'"));
    }
    a.ensure_all_finite("chol")?;
    let dim_n = a.rows;
    let mut chol_r = DenseMatrix::zeros(dim_n, dim_n);
    for col in 0..dim_n {
        for row in 0..=col {
            chol_r.set(row, col, a.get(row, col));
        }
    }
    let mut diag: Vec<f64> = (0..dim_n).map(|idx| a.get(idx, idx)).collect();
    let max_diag = diag.iter().copied().fold(0.0_f64, f64::max);
    let eff_tol = match tol {
        Some(custom) if custom >= 0.0 => custom,
        _ => usize_to_f64(dim_n) * f64::EPSILON * max_diag.max(0.0),
    };
    let mut pivot: Vec<i32> = (1..=dim_n).map(|j| i32::try_from(j).unwrap_or(1)).collect();
    let mut rank: usize = 0;

    for step_k in 0..dim_n {
        let mut best_col = step_k;
        let mut best_diag = diag.get(step_k).copied().unwrap_or(0.0);
        for col_j in step_k.saturating_add(1)..dim_n {
            let cand_diag = diag.get(col_j).copied().unwrap_or(0.0);
            if cand_diag > best_diag {
                best_diag = cand_diag;
                best_col = col_j;
            }
        }
        if best_diag <= eff_tol {
            for col in step_k..dim_n {
                for row in step_k..=col {
                    chol_r.set(row, col, 0.0);
                }
            }
            break;
        }
        rank = rank.saturating_add(1);
        if best_col != step_k {
            pivot.swap(step_k, best_col);
            diag.swap(step_k, best_col);
            swap_pivoted_chol_columns(&mut chol_r, step_k, best_col);
        }

        let diag_root = best_diag.sqrt();
        chol_r.set(step_k, step_k, diag_root);
        for col_j in step_k.saturating_add(1)..dim_n {
            let mut sum = chol_r.get(step_k, col_j);
            for prev_p in 0..step_k {
                sum = fast_contract_fma_f64(
                    -chol_r.get(prev_p, step_k),
                    chol_r.get(prev_p, col_j),
                    sum,
                );
            }
            let upper_entry = sum / diag_root;
            chol_r.set(step_k, col_j, upper_entry);
            let prev_diag = slice_get_copy(&diag, col_j, 0.0);
            slice_set_copy(
                &mut diag,
                col_j,
                fast_contract_fma_f64(-upper_entry, upper_entry, prev_diag),
            );
        }
        for row in step_k.saturating_add(1)..dim_n {
            chol_r.set(row, step_k, 0.0);
        }
    }
    Ok(PivotedCholesky {
        r: chol_r,
        pivot,
        rank,
    })
}

/// Computes `chol2inv(x, size)` returning $(R^T R)^{-1}$ from the leading `size x size` upper triangle of `x`.
/// # Arguments
/// * `x`, `size` - Upper-triangular Cholesky factor matrix and leading submatrix order.
/// # Returns
/// `size x size` symmetric inverse [`DenseMatrix`].
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `size == 0`, `size > min(rows, cols)`, or `R` has a zero diagonal.
pub fn chol2inv(x: &DenseMatrix, size: usize) -> RookResult<DenseMatrix> {
    if size == 0 || size > x.rows.min(x.cols) {
        return Err(rt_err("'size' cannot exceed ncol(x) in 'chol2inv'"));
    }
    x.ensure_all_finite("chol2inv")?;
    let r_inv = real_triangular_solve(x, &DenseMatrix::identity(size), size, true, false)?;
    let mut out = DenseMatrix::zeros(size, size);
    for col in 0..size {
        for row in 0..=col {
            let mut sum = 0.0_f64;
            for step_p in col..size {
                sum = fast_contract_fma_f64(r_inv.get(row, step_p), r_inv.get(col, step_p), sum);
            }
            out.set(row, col, sum);
            out.set(col, row, sum);
        }
    }
    Ok(out)
}

/// Solves a real triangular linear system (`backsolve` / `forwardsolve`) on leading `k x k` submatrix.
/// # Arguments
/// * `tri`, `b`, `k` - Triangular matrix, right-hand side (`b.rows >= k`), and leading system order.
/// * `upper_tri`, `transpose` - Upper-triangle selector and transpose flag (`T^T X = B`).
/// # Returns
/// `k x b.cols` solution [`DenseMatrix`].
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on invalid `k`, non-conformable `b`, non-finite values, or zero diagonal.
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
    let elem = |row: usize, col: usize| -> f64 {
        if transpose {
            tri.get(col, row)
        } else {
            tri.get(row, col)
        }
    };
    let mut sol = DenseMatrix::zeros(k, b.cols);
    for col in 0..b.cols {
        if effective_upper {
            let mut rev_i = k;
            while rev_i > 0 {
                rev_i = rev_i.saturating_sub(1);
                let diag = elem(rev_i, rev_i);
                if diag == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'backsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(rev_i, col);
                for step_j in rev_i.saturating_add(1)..k {
                    sum = fast_contract_fma_f64(-elem(rev_i, step_j), sol.get(step_j, col), sum);
                }
                sol.set(rev_i, col, sum / diag);
            }
        } else {
            for row_i in 0..k {
                let diag = elem(row_i, row_i);
                if diag == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'forwardsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(row_i, col);
                for step_j in 0..row_i {
                    sum = fast_contract_fma_f64(-elem(row_i, step_j), sol.get(step_j, col), sum);
                }
                sol.set(row_i, col, sum / diag);
            }
        }
    }
    Ok(sol)
}

/// Real column-pivoted compact `QR` factorization (`qr(x, LAPACK = ...)`).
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

/// Swaps `step_k` with the maximum-norm trailing column in `step_k..work.cols` (`LAPACK = TRUE`).
/// # Arguments
/// * `work`, `pivot`, `orig_norms`, `step_k` - Working matrix, column permutation, norms, and active step.
fn pivot_real_qr_max_col(
    work: &mut DenseMatrix,
    pivot: &mut [i32],
    orig_norms: &mut [f64],
    step_k: usize,
) {
    let mut best_col = step_k;
    let mut best_norm = -1.0_f64;
    for col in step_k..work.cols {
        let mut col_norm = 0.0_f64;
        for row in step_k..work.rows {
            col_norm = col_norm.hypot(work.get(row, col));
        }
        if col_norm > best_norm {
            best_norm = col_norm;
            best_col = col;
        }
    }
    if best_col != step_k {
        pivot.swap(step_k, best_col);
        orig_norms.swap(step_k, best_col);
        for row in 0..work.rows {
            let tmp = work.get(row, step_k);
            work.set(row, step_k, work.get(row, best_col));
            work.set(row, best_col, tmp);
        }
    }
}

/// Rotates negligible columns at `step_k` to the right (`LINPACK` `LAPACK = FALSE` convention).
/// # Arguments
/// * `work`, `pivot`, `orig_norms` - Working matrix, `1`-based pivots, and original column norms.
/// * `step_k`, `active_cols`, `tol` - Active step index, active column ceiling, and rank tolerance.
fn rotate_negligible_real_cols(
    work: &mut DenseMatrix,
    pivot: &mut [i32],
    orig_norms: &mut [f64],
    step_k: usize,
    active_cols: &mut usize,
    tol: f64,
) {
    loop {
        let mut cur_norm = 0.0_f64;
        for row in step_k..work.rows {
            cur_norm = cur_norm.hypot(work.get(row, step_k));
        }
        let orig_norm = orig_norms.get(step_k).copied().unwrap_or(0.0);
        if step_k.saturating_add(1) < *active_cols
            && (orig_norm == 0.0 || cur_norm < tol * orig_norm)
        {
            let saved_piv = pivot.get(step_k).copied().unwrap_or(1);
            let saved_col: Vec<f64> = (0..work.rows).map(|row| work.get(row, step_k)).collect();
            for col in step_k..active_cols.saturating_sub(1) {
                let next_col = col.saturating_add(1);
                let next_piv = pivot.get(next_col).copied().unwrap_or(1);
                let next_orig = orig_norms.get(next_col).copied().unwrap_or(0.0);
                let _ = pivot.get_mut(col).map(|slot| *slot = next_piv);
                let _ = orig_norms.get_mut(col).map(|slot| *slot = next_orig);
                for row in 0..work.rows {
                    work.set(row, col, work.get(row, next_col));
                }
            }
            let last = active_cols.saturating_sub(1);
            let _ = pivot.get_mut(last).map(|slot| *slot = saved_piv);
            let _ = orig_norms.get_mut(last).map(|slot| *slot = orig_norm);
            for (row, &saved_val) in saved_col.iter().enumerate() {
                work.set(row, last, saved_val);
            }
            *active_cols = last;
        } else {
            break;
        }
    }
}

/// Forms and applies real Householder reflector `step_k` to trailing columns, returning `tau_k`.
/// # Arguments
/// * `work`, `step_k` - Working `m x n` [`DenseMatrix`] and active step index.
/// # Returns
/// Reflector scalar `tau_k` (`0.0` when subdiagonal tail is zero).
fn apply_real_householder_step(work: &mut DenseMatrix, step_k: usize) -> f64 {
    let rows_m = work.rows;
    let cols_n = work.cols;
    let alpha = work.get(step_k, step_k);
    let mut tail_sq = 0.0_f64;
    for row in step_k.saturating_add(1)..rows_m {
        let entry = work.get(row, step_k);
        tail_sq = fast_contract_fma_f64(entry, entry, tail_sq);
    }
    if tail_sq == 0.0 {
        return 0.0;
    }
    let norm = alpha.hypot(tail_sq.sqrt());
    let beta = if alpha <= 0.0 { norm } else { -norm };
    let head_v0 = alpha - beta;
    let tau_k = -head_v0 / beta;
    for row in step_k.saturating_add(1)..rows_m {
        work.set(row, step_k, work.get(row, step_k) / head_v0);
    }
    work.set(step_k, step_k, beta);

    for col in step_k.saturating_add(1)..cols_n {
        let mut dot = work.get(step_k, col);
        for row in step_k.saturating_add(1)..rows_m {
            dot = fast_contract_fma_f64(work.get(row, step_k), work.get(row, col), dot);
        }
        let scaled = tau_k * dot;
        work.set(step_k, col, work.get(step_k, col) - scaled);
        for row in step_k.saturating_add(1)..rows_m {
            work.set(
                row,
                col,
                fast_contract_fma_f64(-work.get(row, step_k), scaled, work.get(row, col)),
            );
        }
    }
    tau_k
}

/// Computes real Householder `QR` on a pre-validated finite [`DenseMatrix`].
/// # Arguments
/// * `a`, `tol`, `use_lapack` - Finite [`DenseMatrix`], rank tolerance, and `LAPACK` pivoting flag.
/// # Returns
/// [`RealCompactQr`].
fn real_qr_pivoted_finite(a: &DenseMatrix, tol: f64, use_lapack: bool) -> RealCompactQr {
    let rows_m = a.rows;
    let cols_n = a.cols;
    let k_lim = rows_m.min(cols_n);
    let mut work = a.clone();
    let mut pivot: Vec<i32> = (1..=cols_n)
        .map(|j| i32::try_from(j).unwrap_or(1))
        .collect();
    let mut orig_norms = vec![0.0_f64; cols_n];
    for col in 0..cols_n {
        let mut col_norm = 0.0_f64;
        for row in 0..rows_m {
            col_norm = col_norm.hypot(work.get(row, col));
        }
        let _ = orig_norms.get_mut(col).map(|slot| *slot = col_norm);
    }
    let mut qraux = vec![0.0_f64; k_lim];
    let mut active_cols = cols_n;
    let mut step_k: usize = 0;

    while step_k < k_lim && step_k < active_cols {
        if use_lapack {
            pivot_real_qr_max_col(&mut work, &mut pivot, &mut orig_norms, step_k);
        } else {
            rotate_negligible_real_cols(
                &mut work,
                &mut pivot,
                &mut orig_norms,
                step_k,
                &mut active_cols,
                tol,
            );
        }
        let tau_k = apply_real_householder_step(&mut work, step_k);
        let _ = qraux.get_mut(step_k).map(|slot| *slot = tau_k);
        step_k = step_k.saturating_add(1);
    }

    let lead_abs = work.get(0, 0).abs();
    let thresh = if lead_abs > 0.0 {
        tol.max(f64::EPSILON) * lead_abs
    } else {
        0.0
    };
    let mut rank: usize = 0;
    for idx in 0..k_lim {
        if work.get(idx, idx).abs() > thresh {
            rank = rank.saturating_add(1);
        } else if !use_lapack {
            break;
        }
    }
    RealCompactQr {
        rows: rows_m,
        cols: cols_n,
        rank,
        qr_packed: work,
        qraux,
        pivot,
        use_lapack,
    }
}

/// Computes real Householder `QR` factorization `qr(x, tol, LAPACK)`.
/// # Arguments
/// * `a`, `tol`, `use_lapack` - Input [`DenseMatrix`], rank tolerance, and `LAPACK` pivoting flag.
/// # Returns
/// [`RealCompactQr`].
/// # Errors
/// Propagates non-finite input errors.
pub fn real_qr_pivoted(a: &DenseMatrix, tol: f64, use_lapack: bool) -> RookResult<RealCompactQr> {
    a.ensure_all_finite("qr")?;
    Ok(real_qr_pivoted_finite(a, tol, use_lapack))
}

/// Applies $Q y$ or $Q^T y$ on a conformable finite `y`.
/// # Arguments
/// * `qr`, `y`, `transpose` - Real `QR` decomposition, finite `y`, and transpose flag.
/// # Returns
/// Transformed [`DenseMatrix`].
fn real_qr_apply_q_finite(qr: &RealCompactQr, y: &DenseMatrix, transpose: bool) -> DenseMatrix {
    let rows_m = qr.rows;
    let k_lim = qr.qraux.len().min(rows_m.min(qr.cols));
    let mut out = y.clone();
    let steps: Vec<usize> = if transpose {
        (0..k_lim).collect()
    } else {
        (0..k_lim).rev().collect()
    };
    for step_k in steps {
        let tau_k = qr.qraux.get(step_k).copied().unwrap_or(0.0);
        if tau_k == 0.0 {
            continue;
        }
        for col in 0..out.cols {
            let mut dot = out.get(step_k, col);
            for row in step_k.saturating_add(1)..rows_m {
                dot = fast_contract_fma_f64(qr.qr_packed.get(row, step_k), out.get(row, col), dot);
            }
            let scaled = tau_k * dot;
            out.set(step_k, col, out.get(step_k, col) - scaled);
            for row in step_k.saturating_add(1)..rows_m {
                out.set(
                    row,
                    col,
                    fast_contract_fma_f64(
                        -qr.qr_packed.get(row, step_k),
                        scaled,
                        out.get(row, col),
                    ),
                );
            }
        }
    }
    out
}

/// Applies $Q y$ (`transpose = false`, `qr.qy`) or $Q^T y$ (`transpose = true`, `qr.qty`) for a [`RealCompactQr`].
/// # Arguments
/// * `qr`, `y`, `transpose` - Real `QR` decomposition, right-hand side `y`, and transpose flag.
/// # Returns
/// Transformed `m x nrhs` [`DenseMatrix`].
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `y.rows != qr.rows` or `y` contains non-finite values.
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
/// # Arguments
/// * `qr`, `complete`, `dvec_opt` - Real `QR`, full-basis flag, and optional diagonal scaling slice.
/// # Returns
/// Orthogonal (or `Dvec`-scaled) [`DenseMatrix`].
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `dvec_opt` contains non-finite entries.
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
    for idx in 0..q_cols.min(qr.rows) {
        let diag_v = dvec_opt.and_then(|dv| dv.get(idx).copied()).unwrap_or(1.0);
        seed.set(idx, idx, diag_v);
    }
    Ok(real_qr_apply_q_finite(qr, &seed, false))
}

/// Extracts upper-triangular factor `R` (`qr.R(qr, complete)`).
/// # Arguments
/// * `qr`, `complete` - Real `QR` decomposition and full `m x n` padding flag.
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
    for col in 0..qr.cols {
        for row in 0..r_rows.min(col.saturating_add(1)) {
            r_mat.set(row, col, qr.qr_packed.get(row, col));
        }
    }
    r_mat
}

/// Reconstructs the original matrix `X` (`qr.X(qr, complete, ncol)`), unpermuting pivoted columns.
/// # Arguments
/// * `qr`, `complete`, `ncol_opt` - Real `QR`, default-complete flag, and optional target column count.
/// # Returns
/// Reconstructed `qr.rows x ncol` [`DenseMatrix`].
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
    for idx in 0..q_cols.min(qr.rows) {
        seed.set(idx, idx, 1.0);
    }
    let q_mat = real_qr_apply_q_finite(qr, &seed, false);
    let r_base = real_qr_r(qr, need_complete);
    let mut r_ext = DenseMatrix::zeros(q_mat.cols, target_ncol);
    for col in 0..target_ncol.min(r_base.cols) {
        for row in 0..r_base.rows.min(q_mat.cols) {
            r_ext.set(row, col, r_base.get(row, col));
        }
    }
    for col in r_base.cols..target_ncol {
        if col < q_mat.cols {
            r_ext.set(col, col, 1.0);
        }
    }
    let prod = clean_room_tiled_dgemm_finite(&q_mat, false, &r_ext, false);
    if target_ncol == qr.cols {
        let mut unpiv = DenseMatrix::zeros(qr.rows, qr.cols);
        for step_j in 0..qr.cols {
            let orig_c = qr
                .pivot
                .get(step_j)
                .and_then(|&piv| usize::try_from(piv.saturating_sub(1)).ok())
                .unwrap_or(step_j);
            for row in 0..qr.rows {
                unpiv.set(row, orig_c, prod.get(row, step_j));
            }
        }
        return Ok(unpiv);
    }
    Ok(prod)
}

/// Computes least-squares coefficients `qr.coef(qr, y)` (`NA`/`NaN` on rank-deficient columns).
/// # Arguments
/// * `qr`, `y` - Real `QR` decomposition and `m x nrhs` right-hand side.
/// # Returns
/// `n x nrhs` coefficient [`DenseMatrix`].
/// # Errors
/// Propagates row mismatch or singular pivot errors.
pub fn real_qr_coef(qr: &RealCompactQr, y: &DenseMatrix) -> RookResult<DenseMatrix> {
    let qty = real_qr_apply_q(qr, y, true)?;
    let r_eff = qr.rank.min(qr.rows.min(qr.cols));
    let mut piv_sol = DenseMatrix::zeros(qr.cols, y.cols);
    if r_eff > 0 {
        let sub = real_triangular_solve(&qr.qr_packed, &qty, r_eff, true, false)?;
        for col in 0..y.cols {
            for row in 0..r_eff {
                piv_sol.set(row, col, sub.get(row, col));
            }
        }
    }
    for col in 0..y.cols {
        for row in r_eff..qr.cols {
            piv_sol.set(row, col, f64::NAN);
        }
    }
    let mut out = DenseMatrix::zeros(qr.cols, y.cols);
    for step_j in 0..qr.cols {
        let orig_c = qr
            .pivot
            .get(step_j)
            .and_then(|&piv| usize::try_from(piv.saturating_sub(1)).ok())
            .unwrap_or(step_j);
        for col in 0..y.cols {
            out.set(orig_c, col, piv_sol.get(step_j, col));
        }
    }
    Ok(out)
}

/// Computes fitted values `qr.fitted(qr, y, k)` ($Q_{1..k} (Q^T y)_{1..k}$).
/// # Arguments
/// * `qr`, `y`, `k` - Real `QR` decomposition, `m x nrhs` response, and effective rank.
/// # Returns
/// Fitted `m x nrhs` [`DenseMatrix`].
/// # Errors
/// Propagates row mismatch or invalid `k` errors.
pub fn real_qr_fitted(qr: &RealCompactQr, y: &DenseMatrix, k: usize) -> RookResult<DenseMatrix> {
    if k > qr.rows.min(qr.cols) {
        return Err(rt_err("'k' is too large in 'qr.fitted'"));
    }
    let mut qty = real_qr_apply_q(qr, y, true)?;
    for col in 0..qty.cols {
        for row in k..qty.rows {
            qty.set(row, col, 0.0);
        }
    }
    Ok(real_qr_apply_q_finite(qr, &qty, false))
}

/// Computes residuals `qr.resid(qr, y)` ($y - \text{qr.fitted}(qr, y, \text{rank})$).
/// # Arguments
/// * `qr`, `y` - Real `QR` decomposition and `m x nrhs` response.
/// # Returns
/// Residual `m x nrhs` [`DenseMatrix`].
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

/// Computes `norm(x, type)` on a pre-validated finite [`DenseMatrix`].
/// # Arguments
/// * `a`, `kind` - Finite real matrix and requested [`MatrixNormKind`].
/// # Returns
/// Non-negative matrix norm (`0.0` for empty matrices).
fn real_matrix_norm_finite(a: &DenseMatrix, kind: MatrixNormKind) -> f64 {
    if a.rows == 0 || a.cols == 0 {
        return 0.0;
    }
    match kind {
        MatrixNormKind::One => (0..a.cols).fold(0.0_f64, |best, col| {
            best.max((0..a.rows).fold(0.0_f64, |acc, row| acc + a.get(row, col).abs()))
        }),
        MatrixNormKind::Infinity => (0..a.rows).fold(0.0_f64, |best, row| {
            best.max((0..a.cols).fold(0.0_f64, |acc, col| acc + a.get(row, col).abs()))
        }),
        MatrixNormKind::Frobenius => a.data.iter().fold(0.0_f64, |acc, &val| acc.hypot(val)),
        MatrixNormKind::MaxModulus => a.data.iter().fold(0.0_f64, |acc, &val| acc.max(val.abs())),
        MatrixNormKind::Spectral2 => complex_svd_finite(&ComplexMatrix::from_real(a))
            .d
            .first()
            .copied()
            .unwrap_or(0.0),
    }
}

/// Evaluates `norm(x, type)` on a real [`DenseMatrix`].
/// # Arguments
/// * `a`, `kind` - Input real matrix and requested [`MatrixNormKind`].
/// # Returns
/// Non-negative matrix norm (`0.0` for empty matrices).
/// # Errors
/// Propagates non-finite input errors.
pub fn real_matrix_norm(a: &DenseMatrix, kind: MatrixNormKind) -> RookResult<f64> {
    a.ensure_all_finite("norm")?;
    Ok(real_matrix_norm_finite(a, kind))
}

/// Computes reciprocal condition number `rcond(x, norm)` on a real [`DenseMatrix`].
/// # Arguments
/// * `a`, `kind`, `triangular` - Input real matrix, [`MatrixNormKind`], and upper-triangular flag.
/// # Returns
/// Reciprocal condition number in `[0.0, 1.0]` (`0.0` when singular).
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
        return real_rcond(&real_qr_r(&qrf, false), kind, true);
    }
    let work = if triangular {
        let mut upper = DenseMatrix::zeros(a.rows, a.cols);
        for col in 0..a.cols {
            for row in 0..=col {
                upper.set(row, col, a.get(row, col));
            }
        }
        upper
    } else {
        a.clone()
    };
    let anorm = real_matrix_norm_finite(&work, kind);
    if anorm == 0.0 {
        return Ok(0.0);
    }
    let Ok(inv) = invert(&work) else {
        return Ok(0.0);
    };
    let inv_norm = real_matrix_norm_finite(&inv, kind);
    Ok(if inv_norm.is_finite() {
        1.0 / (anorm * inv_norm)
    } else {
        0.0
    })
}

/// Evaluates `[6/6]` Pade rational approximant `(V - U)^{-1} (V + U)` on pre-scaled `a_scaled`.
/// # Arguments
/// * `a_scaled` - Square `n x n` real [`DenseMatrix`] scaled so `||a_scaled||_1 <= 0.5`.
/// # Returns
/// Unsquared Pade `[6/6]` matrix approximant.
fn evaluate_pade6_approximant(a_scaled: &DenseMatrix) -> DenseMatrix {
    const B0: f64 = 665_280.0;
    const B1: f64 = 332_640.0;
    const B2: f64 = 75_600.0;
    const B3: f64 = 10_080.0;
    const B4: f64 = 840.0;
    const B5: f64 = 42.0;
    const B6: f64 = 1.0;

    let dim_n = a_scaled.rows;
    let id = DenseMatrix::identity(dim_n);
    let pow2 = clean_room_tiled_dgemm_finite(a_scaled, false, a_scaled, false);
    let pow4 = clean_room_tiled_dgemm_finite(&pow2, false, &pow2, false);
    let pow6 = clean_room_tiled_dgemm_finite(&pow4, false, &pow2, false);
    let len = dim_n.saturating_mul(dim_n);
    let mut v_even = Vec::with_capacity(len);
    let mut u_inner = Vec::with_capacity(len);
    for idx in 0..len {
        let id_v = slice_get_copy(&id.data, idx, 0.0);
        let p2_v = slice_get_copy(&pow2.data, idx, 0.0);
        let p4_v = slice_get_copy(&pow4.data, idx, 0.0);
        let p6_v = slice_get_copy(&pow6.data, idx, 0.0);
        let even_hi = fast_contract_fma_f64(B6, p6_v, B4 * p4_v);
        let even_lo = fast_contract_fma_f64(B2, p2_v, B0 * id_v);
        v_even.push(even_hi + even_lo);
        let odd_hi = fast_contract_fma_f64(B5, p4_v, B3 * p2_v);
        u_inner.push(fast_contract_fma_f64(B1, id_v, odd_hi));
    }
    let sq_mat = |data: Vec<f64>| DenseMatrix {
        rows: dim_n,
        cols: dim_n,
        data,
    };
    let u_mat = clean_room_tiled_dgemm_finite(a_scaled, false, &sq_mat(u_inner), false);
    let mut numer = Vec::with_capacity(len);
    let mut denom = Vec::with_capacity(len);
    for idx in 0..len {
        let ev = slice_get_copy(&v_even, idx, 0.0);
        let od = slice_get_copy(&u_mat.data, idx, 0.0);
        numer.push(ev + od);
        denom.push(ev - od);
    }
    solve(&sq_mat(denom), &sq_mat(numer)).unwrap_or(id)
}

/// Computes the matrix exponential $\exp(A)$ via Higham (2005) scaling-and-squaring `[6/6]` Pade approximation.
/// # Arguments
/// * `a` - Square real [`DenseMatrix`].
/// # Returns
/// Matrix exponential $\exp(A)$ [`DenseMatrix`].
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `a` is non-square or non-finite.
pub fn real_expm(a: &DenseMatrix) -> RookResult<DenseMatrix> {
    if a.rows != a.cols {
        return Err(rt_err("'expm' requires a square matrix"));
    }
    a.ensure_all_finite("expm")?;
    let dim_n = a.rows;
    if dim_n == 0 {
        return Ok(DenseMatrix::zeros(0, 0));
    }
    let norm1 = real_matrix_norm_finite(a, MatrixNormKind::One);
    let sq_steps: u32 = if norm1 <= 0.5 {
        0
    } else {
        u32::try_from(norm1.to_bits().wrapping_shr(52) & 0x7ff)
            .unwrap_or(0)
            .saturating_sub(1021)
    };
    let scale_factor = 0.5_f64.powi(i32::try_from(sq_steps).unwrap_or(0));
    let a_scaled = DenseMatrix {
        rows: dim_n,
        cols: dim_n,
        data: a.data.iter().map(|&val| val * scale_factor).collect(),
    };
    let mut res = evaluate_pade6_approximant(&a_scaled);
    for _ in 0..sq_steps {
        res = clean_room_tiled_dgemm_finite(&res, false, &res, false);
    }
    Ok(res)
}
