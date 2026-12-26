// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cache-blocked (`NB = 64`) `DGEMM`-accelerated pure-Rust matrix factorizations.
//!
//! Provides clean-room blocked right-looking partial-pivoting `LU` ([`clean_room_blocked_lu`]),
//! blocked upper-triangular Cholesky ([`clean_room_blocked_chol`]), blocked Compact-`WY`
//! Householder `QR` ([`clean_room_blocked_qr`], [`clean_room_orgqr_blocked`]), and blocked
//! Householder bidiagonalization + implicit Wilkinson-shift Golub-Kahan `SVD`
//! ([`clean_room_blocked_svd`]).

use crate::lapack::CompactQr;
use crate::linalg::{DenseMatrix, SvdDecomposition, clean_room_tiled_dgemm_finite};
use rook_core::fast_contract_fma_f64;
use rook_error::{RookError, RookResult};

/// Default column-panel blocking width (`NB = 64`) for Level-3 `DGEMM` trailing updates.
pub const BLOCK_PANEL_NB: usize = 64;

/// Default panel width (`NB = 32`) for Householder bidiagonalization (`clean_room_blocked_svd`).
pub const BIDIAG_PANEL_NB: usize = 32;

/// Solves unit-lower triangular `L11 * U12 = A12` in place inside `lu[jb..jb+pb, trail..n]`.
///
/// # Arguments
/// * `lu` - Working `n x n` `LU` matrix.
/// * `jb` - Panel starting row/column offset.
/// * `pb` - Active panel width.
/// * `trail` - Starting trailing column offset (`jb + pb`).
fn solve_unit_lower_panel_in_place(lu: &mut DenseMatrix, jb: usize, pb: usize, trail: usize) {
    let n = lu.cols;
    for col in trail..n {
        for i in 0..pb {
            let r_abs = jb.saturating_add(i);
            let mut sum = lu.get(r_abs, col);
            for k in 0..i {
                let k_abs = jb.saturating_add(k);
                sum = fast_contract_fma_f64(lu.get(r_abs, k_abs), -lu.get(k_abs, col), sum);
            }
            lu.set(r_abs, col, sum);
        }
    }
}

/// Copies submatrix `mat[r0..r0+rows, c0..c0+cols]` into a contiguous `rows x cols` [`DenseMatrix`].
///
/// # Arguments
/// * `mat` - Source [`DenseMatrix`].
/// * `r0` - Starting row offset.
/// * `c0` - Starting column offset.
/// * `rows` - Submatrix row count.
/// * `cols` - Submatrix column count.
///
/// # Returns
/// Extracted submatrix.
#[must_use]
fn extract_submatrix(
    mat: &DenseMatrix,
    r0: usize,
    c0: usize,
    rows: usize,
    cols: usize,
) -> DenseMatrix {
    let mut sub = DenseMatrix::zeros(rows, cols);
    for c in 0..cols {
        let sc = c0.saturating_add(c);
        for r in 0..rows {
            sub.set(r, c, mat.get(r0.saturating_add(r), sc));
        }
    }
    sub
}

/// Computes right-looking blocked partial-pivoting `LU` factorization (`NB = 64`), returning
/// `(lu_matrix, pivot_rows, det_sign, is_singular)`.
///
/// # Arguments
/// * `mat` - Square `n x n` finite [`DenseMatrix`].
///
/// # Returns
/// Tuple `(lu, row_perm, sign, singular)` where `row_perm` maps factored row `i` to original row.
#[must_use]
pub fn clean_room_blocked_lu(mat: &DenseMatrix) -> (DenseMatrix, Vec<usize>, f64, bool) {
    clean_room_blocked_lu_with_nb(mat, BLOCK_PANEL_NB)
}

/// Computes right-looking blocked partial-pivoting `LU` factorization with explicit panel width `nb`.
///
/// # Arguments
/// * `mat` - Square `n x n` finite [`DenseMatrix`].
/// * `nb` - Panel width (`>= 1`).
///
/// # Returns
/// Tuple `(lu, row_perm, sign, singular)`.
#[must_use]
pub fn clean_room_blocked_lu_with_nb(
    mat: &DenseMatrix,
    nb: usize,
) -> (DenseMatrix, Vec<usize>, f64, bool) {
    let n = mat.rows;
    let panel_w = nb.max(1);
    let mut lu = mat.clone();
    let mut piv: Vec<usize> = (0..n).collect();
    let mut sign = 1.0_f64;
    let mut singular = false;

    let mut jb: usize = 0;
    while jb < n {
        let pb = n.saturating_sub(jb).min(panel_w);
        let panel_end = jb.saturating_add(pb);
        for k in jb..panel_end {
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
                for col in k.saturating_add(1)..panel_end {
                    let updated = fast_contract_fma_f64(factor, -lu.get(k, col), lu.get(r, col));
                    lu.set(r, col, updated);
                }
            }
        }
        if panel_end < n {
            solve_unit_lower_panel_in_place(&mut lu, jb, pb, panel_end);
            let trail_dim = n.saturating_sub(panel_end);
            let l21 = extract_submatrix(&lu, panel_end, jb, trail_dim, pb);
            let u12 = extract_submatrix(&lu, jb, panel_end, pb, trail_dim);
            let delta = clean_room_tiled_dgemm_finite(&l21, false, &u12, false);
            for c in 0..trail_dim {
                let ac = panel_end.saturating_add(c);
                for r in 0..trail_dim {
                    let ar = panel_end.saturating_add(r);
                    lu.set(ar, ac, lu.get(ar, ac) - delta.get(r, c));
                }
            }
        }
        jb = panel_end;
    }
    (lu, piv, sign, singular)
}

/// Solves linear system `coef * sol == rhs` using [`clean_room_blocked_lu`].
///
/// # Arguments
/// * `coef` - Square `n x n` coefficient [`DenseMatrix`].
/// * `rhs` - Right-hand side `n x nrhs` [`DenseMatrix`].
///
/// # Returns
/// Solution [`DenseMatrix`] (`n x nrhs`).
///
/// # Errors
/// Returns [`RookError::Runtime`] on non-square/empty `coef`, mismatched `rhs.rows`, non-finite entries, or singularity.
pub fn clean_room_blocked_solve(coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
    let dim_n = coef.ensure_nonempty_square("solve")?;
    if rhs.rows != dim_n {
        return Err(RookError::Runtime {
            message: "non-conformable arguments in 'solve'".to_owned(),
            span: None,
        });
    }
    coef.ensure_all_finite("solve")?;
    rhs.ensure_all_finite("solve")?;
    let (lu, piv, _, singular) = clean_room_blocked_lu(coef);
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
                sum = fast_contract_fma_f64(lu.get(row_i, col_j), -sol.get(col_j, col), sum);
            }
            sol.set(row_i, col, sum);
        }
        for rev in 0..dim_n {
            let row_i = dim_n.saturating_sub(1).saturating_sub(rev);
            let mut sum = sol.get(row_i, col);
            for col_j in row_i.saturating_add(1)..dim_n {
                sum = fast_contract_fma_f64(lu.get(row_i, col_j), -sol.get(col_j, col), sum);
            }
            sol.set(row_i, col, sum / lu.get(row_i, row_i));
        }
    }
    Ok(sol)
}

/// Computes blocked upper-triangular Cholesky factor `R` (`t(R) %*% R == a`, `NB = 64`).
///
/// # Arguments
/// * `a` - Symmetric positive-definite `n x n` [`DenseMatrix`].
///
/// # Returns
/// Upper-triangular [`DenseMatrix`] `R`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is non-square, non-finite, or not positive-definite.
pub fn clean_room_blocked_chol(a: &DenseMatrix) -> RookResult<DenseMatrix> {
    clean_room_blocked_chol_with_nb(a, BLOCK_PANEL_NB)
}

/// Computes blocked upper-triangular Cholesky factor `R` with explicit block size `nb`.
///
/// # Arguments
/// * `a` - Symmetric positive-definite `n x n` [`DenseMatrix`].
/// * `nb` - Block width (`>= 1`).
///
/// # Returns
/// Upper-triangular [`DenseMatrix`] `R`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is non-square, non-finite, or not positive-definite.
pub fn clean_room_blocked_chol_with_nb(a: &DenseMatrix, nb: usize) -> RookResult<DenseMatrix> {
    let n = a.ensure_nonempty_square("chol")?;
    a.ensure_all_finite("chol")?;
    let panel_w = nb.max(1);
    let mut r_mat = DenseMatrix::zeros(n, n);
    for c in 0..n {
        for r in 0..=c {
            r_mat.set(r, c, a.get(r, c));
        }
    }

    let mut jb: usize = 0;
    while jb < n {
        let pb = n.saturating_sub(jb).min(panel_w);
        let blk_end = jb.saturating_add(pb);
        for i in jb..blk_end {
            for j in i..blk_end {
                let mut sum = r_mat.get(i, j);
                for k in jb..i {
                    sum = fast_contract_fma_f64(r_mat.get(k, i), -r_mat.get(k, j), sum);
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
        if blk_end < n {
            let trail = n.saturating_sub(blk_end);
            for col in blk_end..n {
                for i in jb..blk_end {
                    let mut sum = r_mat.get(i, col);
                    for k in jb..i {
                        sum = fast_contract_fma_f64(r_mat.get(k, i), -r_mat.get(k, col), sum);
                    }
                    r_mat.set(i, col, sum / r_mat.get(i, i));
                }
            }
            let r12 = extract_submatrix(&r_mat, jb, blk_end, pb, trail);
            let delta = clean_room_tiled_dgemm_finite(&r12, true, &r12, false);
            for c in 0..trail {
                let ac = blk_end.saturating_add(c);
                for r in 0..=c {
                    let ar = blk_end.saturating_add(r);
                    r_mat.set(ar, ac, r_mat.get(ar, ac) - delta.get(r, c));
                }
            }
        }
        jb = blk_end;
    }
    Ok(r_mat)
}

/// Computes a `LAPACK`-compatible Householder reflector `(beta, tau)` for column `mat[k..m, k]`,
/// storing the unit-leading reflector tail `v[1..]` in `mat[k+1..m, k]` and `beta` in `mat[k, k]`.
///
/// # Arguments
/// * `mat` - Mutable target [`DenseMatrix`].
/// * `k` - Pivot row/column index.
///
/// # Returns
/// Scalar `tau` (`0.0` when tail norm `<= 1e-15`).
fn householder_col_in_place(mat: &mut DenseMatrix, k: usize) -> f64 {
    let m = mat.rows;
    let x0 = mat.get(k, k);
    let mut tail_sq = 0.0_f64;
    for r in k.saturating_add(1)..m {
        let v = mat.get(r, k);
        tail_sq = fast_contract_fma_f64(v, v, tail_sq);
    }
    if tail_sq <= 1e-30 {
        return 0.0;
    }
    let norm = fast_contract_fma_f64(x0, x0, tail_sq).sqrt();
    let beta = if x0 >= 0.0 { -norm } else { norm };
    let u0 = x0 - beta;
    let tau = (beta - x0) / beta;
    mat.set(k, k, beta);
    for r in k.saturating_add(1)..m {
        mat.set(r, k, mat.get(r, k) / u0);
    }
    tau
}

/// Builds the `(m - jb) x pb` unit-lower Householder basis `V` and `pb x pb` upper-triangular
/// Compact-`WY` factor `T` (`H_panel = I - V * T * V^T`) from `qr_packed[jb..m, jb..jb+pb]`.
///
/// # Arguments
/// * `qr_packed` - Packed `QR` matrix.
/// * `taus` - Reflector scalars `tau`.
/// * `jb` - Panel starting index.
/// * `pb` - Panel width.
///
/// # Returns
/// Pair `(V_panel, T_panel)`.
#[must_use]
fn build_compact_wy_panel(
    qr_packed: &DenseMatrix,
    taus: &[f64],
    jb: usize,
    pb: usize,
) -> (DenseMatrix, DenseMatrix) {
    let height = qr_packed.rows.saturating_sub(jb);
    let mut v_mat = DenseMatrix::zeros(height, pb);
    for j in 0..pb {
        let col_abs = jb.saturating_add(j);
        v_mat.set(j, j, 1.0);
        for r in j.saturating_add(1)..height {
            v_mat.set(r, j, qr_packed.get(jb.saturating_add(r), col_abs));
        }
    }
    let mut t_mat = DenseMatrix::zeros(pb, pb);
    for i in 0..pb {
        let tau_i = taus.get(jb.saturating_add(i)).copied().unwrap_or(0.0);
        if tau_i == 0.0 {
            continue;
        }
        t_mat.set(i, i, tau_i);
        let mut z = vec![0.0_f64; i];
        for prev in 0..i {
            let mut dot = 0.0_f64;
            for r in i..height {
                dot = fast_contract_fma_f64(v_mat.get(r, prev), v_mat.get(r, i), dot);
            }
            let _ = z.get_mut(prev).map(|slot| *slot = -tau_i * dot);
        }
        for row in 0..i {
            let mut acc = 0.0_f64;
            for col in row..i {
                acc = fast_contract_fma_f64(
                    t_mat.get(row, col),
                    z.get(col).copied().unwrap_or(0.0),
                    acc,
                );
            }
            t_mat.set(row, i, acc);
        }
    }
    (v_mat, t_mat)
}

/// Computes blocked Compact-`WY` Householder `QR` factorization (`NB = 64`), returning a lazy
/// [`CompactQr`] without materializing `Q`.
///
/// # Arguments
/// * `a` - Non-empty finite `m x n` [`DenseMatrix`].
///
/// # Returns
/// [`CompactQr`] packed `R` + Householder vectors and `qraux` (`tau`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is empty or contains non-finite entries.
pub fn clean_room_blocked_qr(a: &DenseMatrix) -> RookResult<CompactQr> {
    clean_room_blocked_qr_with_nb(a, BLOCK_PANEL_NB)
}

/// Computes blocked Compact-`WY` Householder `QR` factorization with explicit panel width `nb`.
///
/// # Arguments
/// * `a` - Non-empty finite `m x n` [`DenseMatrix`].
/// * `nb` - Panel width (`>= 1`).
///
/// # Returns
/// [`CompactQr`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `a` is empty or contains non-finite entries.
pub fn clean_room_blocked_qr_with_nb(a: &DenseMatrix, nb: usize) -> RookResult<CompactQr> {
    if a.rows == 0 || a.cols == 0 {
        return Err(RookError::Runtime {
            message: "'qr' requires non-empty matrix".to_owned(),
            span: None,
        });
    }
    a.ensure_all_finite("qr")?;
    Ok(blocked_qr_unchecked(a, nb))
}

/// Internal infallible blocked Compact-`WY` Householder `QR` for validated finite matrices.
///
/// # Arguments
/// * `a` - Non-empty finite `m x n` [`DenseMatrix`].
/// * `nb` - Panel width (`>= 1`).
///
/// # Returns
/// [`CompactQr`] packed `R` + Householder vectors and `qraux`.
#[must_use]
fn blocked_qr_unchecked(a: &DenseMatrix, nb: usize) -> CompactQr {
    let m = a.rows;
    let n = a.cols;
    let k_lim = m.min(n);
    let panel_w = nb.max(1);
    let mut qr_mat = a.clone();
    let mut qraux = vec![0.0_f64; k_lim];

    let mut jb: usize = 0;
    while jb < k_lim {
        let pb = k_lim.saturating_sub(jb).min(panel_w);
        let panel_end = jb.saturating_add(pb);
        for k in jb..panel_end {
            let tau = householder_col_in_place(&mut qr_mat, k);
            let _ = qraux.get_mut(k).map(|slot| *slot = tau);
            if tau != 0.0 {
                for col in k.saturating_add(1)..panel_end {
                    let mut dot = qr_mat.get(k, col);
                    for r in k.saturating_add(1)..m {
                        dot = fast_contract_fma_f64(qr_mat.get(r, k), qr_mat.get(r, col), dot);
                    }
                    let scale = tau * dot;
                    qr_mat.set(k, col, qr_mat.get(k, col) - scale);
                    for r in k.saturating_add(1)..m {
                        qr_mat.set(
                            r,
                            col,
                            fast_contract_fma_f64(scale, -qr_mat.get(r, k), qr_mat.get(r, col)),
                        );
                    }
                }
            }
        }
        if panel_end < n {
            let (v_mat, t_mat) = build_compact_wy_panel(&qr_mat, &qraux, jb, pb);
            let trail_cols = n.saturating_sub(panel_end);
            let height = m.saturating_sub(jb);
            let c_sub = extract_submatrix(&qr_mat, jb, panel_end, height, trail_cols);
            let w_mat = clean_room_tiled_dgemm_finite(&v_mat, true, &c_sub, false);
            let scaled_w = clean_room_tiled_dgemm_finite(&t_mat, true, &w_mat, false);
            let delta = clean_room_tiled_dgemm_finite(&v_mat, false, &scaled_w, false);
            for c in 0..trail_cols {
                let ac = panel_end.saturating_add(c);
                for r in 0..height {
                    let ar = jb.saturating_add(r);
                    qr_mat.set(ar, ac, qr_mat.get(ar, ac) - delta.get(r, c));
                }
            }
        }
        jb = panel_end;
    }

    let mut rank: usize = 0;
    for i in 0..k_lim {
        if qr_mat.get(i, i).abs() > 1e-10 {
            rank = rank.saturating_add(1);
        }
    }
    let pivot = (1..=n)
        .map(|j| i32::try_from(j).unwrap_or(i32::MAX))
        .collect();
    CompactQr {
        rows: m,
        cols: n,
        rank,
        qr_packed: qr_mat,
        qraux,
        pivot,
    }
}

/// Materializes the thin `m x min(m, n)` orthogonal factor `Q` from a [`CompactQr`] via
/// reverse-ordered blocked Compact-`WY` `DGEMM` updates (`I - V * T * V^T`).
///
/// # Arguments
/// * `compact` - Packed [`CompactQr`] factorization.
///
/// # Returns
/// Orthogonal `m x min(m, n)` [`DenseMatrix`] `Q`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `compact` dimensions or `qraux` length are inconsistent.
pub fn clean_room_orgqr_blocked(compact: &CompactQr) -> RookResult<DenseMatrix> {
    clean_room_orgqr_blocked_with_nb(compact, BLOCK_PANEL_NB)
}

/// Materializes `Q` from [`CompactQr`] with explicit panel width `nb`.
///
/// # Arguments
/// * `compact` - Packed [`CompactQr`] factorization.
/// * `nb` - Panel width (`>= 1`).
///
/// # Returns
/// Orthogonal `m x min(m, n)` [`DenseMatrix`] `Q`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `compact` dimensions or `qraux` length are inconsistent.
pub fn clean_room_orgqr_blocked_with_nb(compact: &CompactQr, nb: usize) -> RookResult<DenseMatrix> {
    let m = compact.rows;
    let n = compact.cols;
    let k_lim = m.min(n);
    if m == 0 || n == 0 || compact.qr_packed.rows != m || compact.qr_packed.cols != n {
        return Err(RookError::Runtime {
            message: "malformed QR object".to_owned(),
            span: None,
        });
    }
    if compact.qraux.len() < k_lim {
        return Err(RookError::Runtime {
            message: "malformed QR qraux length".to_owned(),
            span: None,
        });
    }
    Ok(orgqr_blocked_unchecked(compact, nb))
}

/// Internal infallible blocked `Q` generator for validated [`CompactQr`] objects.
///
/// # Arguments
/// * `compact` - Validated [`CompactQr`].
/// * `nb` - Panel width (`>= 1`).
///
/// # Returns
/// Orthogonal `m x min(m, n)` [`DenseMatrix`] `Q`.
#[must_use]
fn orgqr_blocked_unchecked(compact: &CompactQr, nb: usize) -> DenseMatrix {
    let m = compact.rows;
    let n = compact.cols;
    let k_lim = m.min(n);
    let panel_w = nb.max(1);
    let mut q_mat = DenseMatrix::zeros(m, k_lim);
    for i in 0..k_lim {
        q_mat.set(i, i, 1.0);
    }

    let mut panels = Vec::new();
    let mut jb: usize = 0;
    while jb < k_lim {
        let pb = k_lim.saturating_sub(jb).min(panel_w);
        panels.push((jb, pb));
        jb = jb.saturating_add(pb);
    }

    for &(p_start, pb) in panels.iter().rev() {
        let (v_mat, t_mat) =
            build_compact_wy_panel(&compact.qr_packed, &compact.qraux, p_start, pb);
        let height = m.saturating_sub(p_start);
        let active_cols = k_lim.saturating_sub(p_start);
        let q_sub = extract_submatrix(&q_mat, p_start, p_start, height, active_cols);
        let w_mat = clean_room_tiled_dgemm_finite(&v_mat, true, &q_sub, false);
        let scaled_w = clean_room_tiled_dgemm_finite(&t_mat, false, &w_mat, false);
        let delta = clean_room_tiled_dgemm_finite(&v_mat, false, &scaled_w, false);
        for c in 0..active_cols {
            let ac = p_start.saturating_add(c);
            for r in 0..height {
                let ar = p_start.saturating_add(r);
                q_mat.set(ar, ac, q_mat.get(ar, ac) - delta.get(r, c));
            }
        }
    }
    q_mat
}

/// Computes Givens rotation `(c, s, r)` such that `[[c, s], [-s, c]]^T * [f, g]^T = [r, 0]^T`.
///
/// # Arguments
/// * `f` - First scalar component.
/// * `g` - Second scalar component to annihilate.
///
/// # Returns
/// Tuple `(cos_c, sin_s, norm_r)`.
#[inline]
#[must_use]
fn givens_cs(f: f64, g: f64) -> (f64, f64, f64) {
    if g == 0.0 {
        return (1.0, 0.0, f);
    }
    if f == 0.0 {
        return (0.0, g.signum(), g.abs());
    }
    let r = f.hypot(g);
    (f / r, g / r, r)
}

/// Applies a right Givens rotation `(c, s)` to columns `(col_i, col_j)` of `mat`.
///
/// # Arguments
/// * `mat` - Mutable [`DenseMatrix`].
/// * `col_i` - First column index.
/// * `col_j` - Second column index.
/// * `cos_c` - Cosine factor.
/// * `sin_s` - Sine factor.
fn rotate_cols(mat: &mut DenseMatrix, col_i: usize, col_j: usize, cos_c: f64, sin_s: f64) {
    let m = mat.rows;
    let off_i = col_i.saturating_mul(m);
    let off_j = col_j.saturating_mul(m);
    for r in 0..m {
        let vi = mat
            .data
            .get(off_i.saturating_add(r))
            .copied()
            .unwrap_or(0.0);
        let vj = mat
            .data
            .get(off_j.saturating_add(r))
            .copied()
            .unwrap_or(0.0);
        let _ = mat
            .data
            .get_mut(off_i.saturating_add(r))
            .map(|si| *si = fast_contract_fma_f64(cos_c, vi, sin_s * vj));
        let _ = mat
            .data
            .get_mut(off_j.saturating_add(r))
            .map(|sj| *sj = fast_contract_fma_f64(cos_c, vj, -sin_s * vi));
    }
}

/// Applies left Householder reflector `k` (`tau_l != 0`) to trailing columns of `work` and accumulates into `u_bi`.
///
/// # Arguments
/// * `work` - Working `n x n` bidiagonalization matrix.
/// * `u_bi` - Left orthogonal accumulator (`n x n`).
/// * `step_k` - Active column index.
/// * `tau_l` - Non-zero left Householder scalar `tau`.
fn apply_left_bidiag_reflector(
    work: &mut DenseMatrix,
    u_bi: &mut DenseMatrix,
    step_k: usize,
    tau_l: f64,
) {
    let n = work.rows;
    for col in step_k.saturating_add(1)..n {
        let mut dot = work.get(step_k, col);
        for r in step_k.saturating_add(1)..n {
            dot = fast_contract_fma_f64(work.get(r, step_k), work.get(r, col), dot);
        }
        let sc = tau_l * dot;
        work.set(step_k, col, work.get(step_k, col) - sc);
        for r in step_k.saturating_add(1)..n {
            work.set(
                r,
                col,
                fast_contract_fma_f64(sc, -work.get(r, step_k), work.get(r, col)),
            );
        }
    }
    for row in 0..n {
        let mut dot = u_bi.get(row, step_k);
        for c in step_k.saturating_add(1)..n {
            dot = fast_contract_fma_f64(u_bi.get(row, c), work.get(c, step_k), dot);
        }
        let sc = tau_l * dot;
        u_bi.set(row, step_k, u_bi.get(row, step_k) - sc);
        for c in step_k.saturating_add(1)..n {
            u_bi.set(
                row,
                c,
                fast_contract_fma_f64(sc, -work.get(c, step_k), u_bi.get(row, c)),
            );
        }
    }
}

/// Computes and applies the right superdiagonal Householder reflector on row `step_k`, returning `e[step_k]`.
///
/// # Arguments
/// * `work` - Working `n x n` bidiagonalization matrix.
/// * `v_bi` - Right orthogonal accumulator (`n x n`).
/// * `step_k` - Active row index (`step_k + 1 < n`).
///
/// # Returns
/// Superdiagonal entry `e[step_k]`.
fn apply_right_bidiag_reflector(
    work: &mut DenseMatrix,
    v_bi: &mut DenseMatrix,
    step_k: usize,
) -> f64 {
    let n = work.rows;
    let k1 = step_k.saturating_add(1);
    let x0 = work.get(step_k, k1);
    let mut tail_sq = 0.0_f64;
    for c in k1.saturating_add(1)..n {
        let vc = work.get(step_k, c);
        tail_sq = fast_contract_fma_f64(vc, vc, tail_sq);
    }
    if tail_sq <= 1e-30 {
        return x0;
    }
    let norm = fast_contract_fma_f64(x0, x0, tail_sq).sqrt();
    let beta = if x0 >= 0.0 { -norm } else { norm };
    let u0 = x0 - beta;
    let tau_r = (beta - x0) / beta;
    for c in k1.saturating_add(1)..n {
        work.set(step_k, c, work.get(step_k, c) / u0);
    }
    for r in k1..n {
        let mut dot = work.get(r, k1);
        for c in k1.saturating_add(1)..n {
            dot = fast_contract_fma_f64(work.get(r, c), work.get(step_k, c), dot);
        }
        let sc = tau_r * dot;
        work.set(r, k1, work.get(r, k1) - sc);
        for c in k1.saturating_add(1)..n {
            work.set(
                r,
                c,
                fast_contract_fma_f64(sc, -work.get(step_k, c), work.get(r, c)),
            );
        }
    }
    for r in 0..n {
        let mut dot = v_bi.get(r, k1);
        for c in k1.saturating_add(1)..n {
            dot = fast_contract_fma_f64(v_bi.get(r, c), work.get(step_k, c), dot);
        }
        let sc = tau_r * dot;
        v_bi.set(r, k1, v_bi.get(r, k1) - sc);
        for c in k1.saturating_add(1)..n {
            v_bi.set(
                r,
                c,
                fast_contract_fma_f64(sc, -work.get(step_k, c), v_bi.get(r, c)),
            );
        }
    }
    beta
}

/// Reduces an `n x n` square matrix `b_in` to upper bidiagonal `(d, e)` (`B == u_bi * B_diag * v_bi^T`).
///
/// # Arguments
/// * `b_in` - Square `n x n` matrix.
///
/// # Returns
/// `(d, e, u_bi, v_bi)`.
#[must_use]
fn bidiagonalize_square(b_in: &DenseMatrix) -> (Vec<f64>, Vec<f64>, DenseMatrix, DenseMatrix) {
    let n = b_in.rows;
    let mut w = b_in.clone();
    let mut u_bi = DenseMatrix::identity(n);
    let mut v_bi = DenseMatrix::identity(n);
    let mut d = vec![0.0_f64; n];
    let mut e = vec![0.0_f64; n.saturating_sub(1)];

    for k in 0..n {
        let tau_l = householder_col_in_place(&mut w, k);
        let _ = d.get_mut(k).map(|dk| *dk = w.get(k, k));
        if tau_l != 0.0 {
            apply_left_bidiag_reflector(&mut w, &mut u_bi, k, tau_l);
        }
        if k.saturating_add(1) < n {
            let ek_val = apply_right_bidiag_reflector(&mut w, &mut v_bi, k);
            let _ = e.get_mut(k).map(|ek| *ek = ek_val);
        }
    }
    (d, e, u_bi, v_bi)
}

/// Executes one implicit Wilkinson-shift Golub-Kahan `SVD` bulge-chasing sweep on `win_lo..=win_hi`.
///
/// # Arguments
/// * `diag` - Diagonal entries of upper bidiagonal `B`.
/// * `sup` - Superdiagonal entries of upper bidiagonal `B`.
/// * `u_mat` - Left singular vector accumulator.
/// * `v_mat` - Right singular vector accumulator.
/// * `win_lo` - Inclusive window start index.
/// * `win_hi` - Inclusive window end index (`win_hi > win_lo`).
fn golub_kahan_qr_step(
    diag: &mut [f64],
    sup: &mut [f64],
    u_mat: &mut DenseMatrix,
    v_mat: &mut DenseMatrix,
    win_lo: usize,
    win_hi: usize,
) {
    let qm1 = win_hi.saturating_sub(1);
    let dq = diag.get(win_hi).copied().unwrap_or(0.0);
    let dqm1 = diag.get(qm1).copied().unwrap_or(0.0);
    let eqm1 = sup.get(qm1).copied().unwrap_or(0.0);
    let eqm2 = if qm1 > win_lo {
        sup.get(qm1.saturating_sub(1)).copied().unwrap_or(0.0)
    } else {
        0.0
    };
    let t11 = fast_contract_fma_f64(dqm1, dqm1, eqm2 * eqm2);
    let t22 = fast_contract_fma_f64(dq, dq, eqm1 * eqm1);
    let t12 = dqm1 * eqm1;
    let half_diff = 0.5 * (t11 - t22);
    let hypot_d = half_diff.hypot(t12);
    let mu = if half_diff >= 0.0 {
        t22 - (t12 * t12) / (half_diff + hypot_d).max(f64::MIN_POSITIVE)
    } else {
        t22 - (t12 * t12) / (half_diff - hypot_d).min(-f64::MIN_POSITIVE)
    };

    let dp = diag.get(win_lo).copied().unwrap_or(0.0);
    let ep = sup.get(win_lo).copied().unwrap_or(0.0);
    let mut bulge_y = fast_contract_fma_f64(dp, dp, -mu);
    let mut bulge_z = dp * ep;

    for k in win_lo..win_hi {
        let kp1 = k.saturating_add(1);
        let (cr, sr, r_right) = givens_cs(bulge_y, bulge_z);
        if k > win_lo {
            let _ = sup.get_mut(k.saturating_sub(1)).map(|ekm1| *ekm1 = r_right);
        }
        let dk = diag.get(k).copied().unwrap_or(0.0);
        let ek = sup.get(k).copied().unwrap_or(0.0);
        let dkp1 = diag.get(kp1).copied().unwrap_or(0.0);
        let f_val = fast_contract_fma_f64(cr, dk, sr * ek);
        let ek_new = fast_contract_fma_f64(cr, ek, -sr * dk);
        let g_val = sr * dkp1;
        let dkp1_mid = cr * dkp1;
        rotate_cols(v_mat, k, kp1, cr, sr);

        let (cl, sl, r_left) = givens_cs(f_val, g_val);
        let _ = diag.get_mut(k).map(|dk_slot| *dk_slot = r_left);
        bulge_y = fast_contract_fma_f64(cl, ek_new, sl * dkp1_mid);
        let _ = diag
            .get_mut(kp1)
            .map(|dkp1_slot| *dkp1_slot = fast_contract_fma_f64(cl, dkp1_mid, -sl * ek_new));
        if kp1 < win_hi {
            let ekp1 = sup.get(kp1).copied().unwrap_or(0.0);
            bulge_z = sl * ekp1;
            let _ = sup.get_mut(kp1).map(|ekp1_slot| *ekp1_slot = cl * ekp1);
        }
        rotate_cols(u_mat, k, kp1, cl, sl);
        let _ = sup.get_mut(k).map(|ek_slot| *ek_slot = bulge_y);
    }
}

/// Deflates a zero diagonal entry `diag[zero_idx]` in active window `zero_idx..=win_hi` by chasing
/// superdiagonal bulge across row `zero_idx` via left Givens rotations.
///
/// # Arguments
/// * `diag` - Diagonal vector.
/// * `sup` - Superdiagonal vector.
/// * `u_mat` - Left singular vector accumulator.
/// * `zero_idx` - Index where `|diag[zero_idx]|` is negligible.
/// * `win_hi` - Window end index.
fn deflate_zero_diagonal(
    diag: &mut [f64],
    sup: &mut [f64],
    u_mat: &mut DenseMatrix,
    zero_idx: usize,
    win_hi: usize,
) {
    let mut bulge = sup.get(zero_idx).copied().unwrap_or(0.0);
    let _ = sup.get_mut(zero_idx).map(|ez| *ez = 0.0);
    for j in zero_idx.saturating_add(1)..=win_hi {
        let dj = diag.get(j).copied().unwrap_or(0.0);
        let (cos_c, sin_s, hyp_r) = givens_cs(dj, bulge);
        let _ = diag.get_mut(j).map(|dj_s| *dj_s = hyp_r);
        if j < win_hi {
            let ej = sup.get(j).copied().unwrap_or(0.0);
            bulge = -sin_s * ej;
            let _ = sup.get_mut(j).map(|ej_s| *ej_s = cos_c * ej);
        }
        rotate_cols(u_mat, j, zero_idx, cos_c, sin_s);
    }
}

/// Drives Golub-Kahan implicit-shift QR sweeps to diagonalize `(diag, sup)` in place.
///
/// # Arguments
/// * `diag` - Mutable diagonal vector (`len == n`).
/// * `sup` - Mutable superdiagonal vector (`len == n - 1`).
/// * `u_small` - `n x n` left orthogonal accumulator.
/// * `v_mat` - `n x n` right orthogonal accumulator.
/// * `max_iters` - Maximum bulge-chasing sweep count.
fn converge_bidiagonal_svd(
    diag: &mut [f64],
    sup: &mut [f64],
    u_small: &mut DenseMatrix,
    v_mat: &mut DenseMatrix,
    max_iters: usize,
) {
    let dim_n = diag.len();
    let mut norm_b = diag.last().map_or(0.0, |v| v.abs());
    for (&dv, &ev) in diag.iter().zip(sup.iter()) {
        norm_b = norm_b.max(dv.abs() + ev.abs());
    }
    let eps = f64::EPSILON;
    let mut win_hi = dim_n.saturating_sub(1);
    let mut iters: usize = 0;
    while win_hi > 0 && iters < max_iters {
        for i in 0..win_hi {
            let di = diag.get(i).copied().unwrap_or(0.0).abs();
            let dip1 = diag.get(i.saturating_add(1)).copied().unwrap_or(0.0).abs();
            let ei = sup.get(i).copied().unwrap_or(0.0).abs();
            let tol = (eps * (di + dip1)).max(f64::MIN_POSITIVE * norm_b);
            if ei <= tol {
                let _ = sup.get_mut(i).map(|es| *es = 0.0);
            }
        }
        while win_hi > 0 && sup.get(win_hi.saturating_sub(1)).copied().unwrap_or(0.0) == 0.0 {
            win_hi = win_hi.saturating_sub(1);
        }
        if win_hi == 0 {
            break;
        }
        let mut win_lo = win_hi;
        while win_lo > 0 && sup.get(win_lo.saturating_sub(1)).copied().unwrap_or(0.0) != 0.0 {
            win_lo = win_lo.saturating_sub(1);
        }
        if let Some(zero_idx) = (win_lo..win_hi)
            .find(|&idx| diag.get(idx).copied().unwrap_or(0.0).abs() <= eps * norm_b)
        {
            deflate_zero_diagonal(diag, sup, u_small, zero_idx, win_hi);
        } else {
            golub_kahan_qr_step(diag, sup, u_small, v_mat, win_lo, win_hi);
        }
        iters = iters.saturating_add(1);
    }
}

/// Computes blocked `R`-bidiagonalization + Golub-Kahan `SVD` (`a == u * diag(d) * v^T`).
///
/// Uses Compact-`WY` blocked `QR` (`clean_room_blocked_qr` + `clean_room_tiled_dgemm_finite`) to
/// compress `m x n` (`m >= n`) into an `n x n` upper-triangular `R` factor, followed by
/// Householder bidiagonalization and `O(n^2)` Golub-Kahan QR sweeps.
///
/// # Arguments
/// * `mat_a` - Non-empty finite `m x n` [`DenseMatrix`].
///
/// # Returns
/// [`SvdDecomposition`] with non-increasing singular values `d`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `mat_a` is empty or contains non-finite values.
pub fn clean_room_blocked_svd(mat_a: &DenseMatrix) -> RookResult<SvdDecomposition> {
    let max_iters = mat_a.rows.min(mat_a.cols).saturating_mul(60).max(120);
    clean_room_blocked_svd_with_max_iters(mat_a, max_iters)
}

/// Computes blocked Golub-Kahan `SVD` with an explicit sweep budget `max_iters`.
///
/// # Arguments
/// * `mat_a` - Non-empty finite `m x n` [`DenseMatrix`].
/// * `max_iters` - Maximum QR sweep count.
///
/// # Returns
/// [`SvdDecomposition`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `mat_a` is empty or contains non-finite values.
pub fn clean_room_blocked_svd_with_max_iters(
    mat_a: &DenseMatrix,
    max_iters: usize,
) -> RookResult<SvdDecomposition> {
    if mat_a.rows == 0 || mat_a.cols == 0 {
        return Err(RookError::Runtime {
            message: "'svd' requires non-empty matrix".to_owned(),
            span: None,
        });
    }
    mat_a.ensure_all_finite("svd")?;
    Ok(clean_room_blocked_svd_valid(mat_a, max_iters))
}

/// Internal infallible tall/wide Golub-Kahan `SVD` once `mat_a` is validated finite and non-empty.
///
/// # Arguments
/// * `mat_a` - Validated finite non-empty [`DenseMatrix`].
/// * `max_iters` - Maximum QR sweep count.
///
/// # Returns
/// [`SvdDecomposition`].
#[must_use]
fn clean_room_blocked_svd_valid(mat_a: &DenseMatrix, max_iters: usize) -> SvdDecomposition {
    if mat_a.rows < mat_a.cols {
        let tr = clean_room_blocked_svd_valid(&mat_a.transpose(), max_iters);
        return SvdDecomposition {
            d: tr.d,
            u: tr.v,
            v: tr.u,
        };
    }

    let cqr = blocked_qr_unchecked(mat_a, BIDIAG_PANEL_NB);
    let q0 = orgqr_blocked_unchecked(&cqr, BIDIAG_PANEL_NB);
    let r0 = cqr.extract_r();
    let cols_n = r0.rows;
    let rows_m = mat_a.rows;

    let (mut diag, mut sup, mut u_small, mut v_mat) = bidiagonalize_square(&r0);
    converge_bidiagonal_svd(&mut diag, &mut sup, &mut u_small, &mut v_mat, max_iters);

    let mut u_combined = clean_room_tiled_dgemm_finite(&q0, false, &u_small, false);
    for k in 0..cols_n {
        if diag.get(k).copied().unwrap_or(0.0) < 0.0 {
            let _ = diag.get_mut(k).map(|dk| *dk = -*dk);
            for r in 0..rows_m {
                u_combined.set(r, k, -u_combined.get(r, k));
            }
        }
    }
    let mut order: Vec<usize> = (0..cols_n).collect();
    order.sort_by(|&ia, &ib| {
        let va = diag.get(ia).copied().unwrap_or(0.0);
        let vb = diag.get(ib).copied().unwrap_or(0.0);
        vb.total_cmp(&va)
    });

    let mut u_out = DenseMatrix::zeros(rows_m, cols_n);
    let mut v_out = DenseMatrix::zeros(cols_n, cols_n);
    let mut d_out = Vec::with_capacity(cols_n);
    for (dst_c, &src_c) in order.iter().enumerate() {
        d_out.push(diag.get(src_c).copied().unwrap_or(0.0));
        for r in 0..cols_n {
            v_out.set(r, dst_c, v_mat.get(r, src_c));
        }
        for r in 0..rows_m {
            u_out.set(r, dst_c, u_combined.get(r, src_c));
        }
    }
    SvdDecomposition {
        d: d_out,
        u: u_out,
        v: v_out,
    }
}
