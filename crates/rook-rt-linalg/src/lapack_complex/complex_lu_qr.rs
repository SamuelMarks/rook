// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex `ZGEMM`, partial-pivoted `LU`, triangular solve, Householder `QR`, norms, and `rcond`.

use super::complex_eigen_svd::complex_matrix_norm_finite;
use super::{
    Complex64, ComplexLapackBackend, ComplexMatrix, MatrixNormKind, default_zgemm_finite,
    default_zsolve_square, rt_err,
};
use crate::sparse::slice_set_copy;
use core::ops::{Add, Div, Mul, Neg, Sub};
use rook_error::RookResult;

/// Pure-Rust blocked complex `BLAS`/`LAPACK` backend used on non-`macOS` and WebAssembly targets.
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanRoomComplexLapack;

impl ComplexLapackBackend for CleanRoomComplexLapack {
    /// Multiplies finite complex matrices `op(lhs) * op(rhs)` using [`clean_room_zgemm_finite`].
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
        clean_room_zgemm_finite(lhs, trans_a, rhs, trans_b)
    }

    /// Solves `A * X = B` using [`clean_room_complex_lu_solve`].
    ///
    /// # Arguments
    /// * `coef`, `rhs` - Square coefficient matrix and right-hand side [`ComplexMatrix`].
    ///
    /// # Returns
    /// Solution [`ComplexMatrix`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Runtime`] when `coef` is singular or non-conformable.
    fn zsolve_square(
        &self,
        coef: &ComplexMatrix,
        rhs: &ComplexMatrix,
    ) -> RookResult<ComplexMatrix> {
        clean_room_complex_lu_solve(coef, rhs)
    }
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
    let rows_m = lhs.rows;
    let k_dim = lhs.cols;
    let cols_n = rhs.cols;
    let mut out = ComplexMatrix::zeros(rows_m, cols_n);
    for col_j in 0..cols_n {
        for step_p in 0..k_dim {
            let bpj = rhs.get(step_p, col_j);
            if bpj == Complex64::ZERO {
                continue;
            }
            for row_i in 0..rows_m {
                let cur = out.get(row_i, col_j);
                out.set(row_i, col_j, cur.add(lhs.get(row_i, step_p).mul(bpj)));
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
/// Returns [`rook_error::RookError::Runtime`] (`"non-conformable arguments"`) when `lhs.cols != rhs.rows`.
pub fn complex_matmul(lhs: &ComplexMatrix, rhs: &ComplexMatrix) -> RookResult<ComplexMatrix> {
    if lhs.cols != rhs.rows {
        return Err(rt_err("non-conformable arguments"));
    }
    if lhs.data.iter().all(|z| z.is_finite()) && rhs.data.iter().all(|z| z.is_finite()) {
        return Ok(default_zgemm_finite(lhs, false, rhs, false));
    }
    let mut out = ComplexMatrix::zeros(lhs.rows, rhs.cols);
    for col_j in 0..rhs.cols {
        for row_i in 0..lhs.rows {
            let mut acc = Complex64::ZERO;
            for step_p in 0..lhs.cols {
                acc = acc.add(lhs.get(row_i, step_p).mul(rhs.get(step_p, col_j)));
            }
            out.set(row_i, col_j, acc);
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
/// Returns [`rook_error::RookError::Runtime`] when `lhs.rows != rhs.rows`.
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
/// Returns [`rook_error::RookError::Runtime`] when `lhs.cols != rhs.cols`.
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
    let dim_n = a.rows;
    let mut lu = a.clone();
    let mut perm: Vec<usize> = (0..dim_n).collect();
    let mut sign: i32 = 1;
    for step_k in 0..dim_n {
        let mut piv_row = step_k;
        let mut piv_abs = lu.get(step_k, step_k).abs();
        for row_i in step_k.saturating_add(1)..dim_n {
            let cand = lu.get(row_i, step_k).abs();
            if cand > piv_abs {
                piv_abs = cand;
                piv_row = row_i;
            }
        }
        if piv_abs == 0.0 {
            return (lu, perm, 0);
        }
        if piv_row != step_k {
            perm.swap(step_k, piv_row);
            sign = sign.wrapping_neg();
            for col in 0..dim_n {
                let tmp = lu.get(step_k, col);
                lu.set(step_k, col, lu.get(piv_row, col));
                lu.set(piv_row, col, tmp);
            }
        }
        let diag = lu.get(step_k, step_k);
        for row_i in step_k.saturating_add(1)..dim_n {
            let mult = lu.get(row_i, step_k).div(diag);
            lu.set(row_i, step_k, mult);
            for col_j in step_k.saturating_add(1)..dim_n {
                let cur = lu.get(row_i, col_j);
                lu.set(row_i, col_j, cur.sub(mult.mul(lu.get(step_k, col_j))));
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
/// Returns [`rook_error::RookError::Runtime`] on singular or non-conformable inputs.
pub fn clean_room_complex_lu_solve(
    a: &ComplexMatrix,
    b: &ComplexMatrix,
) -> RookResult<ComplexMatrix> {
    let dim_n = a.ensure_square("solve")?;
    a.ensure_all_finite("solve")?;
    b.ensure_all_finite("solve")?;
    if b.rows != dim_n {
        return Err(rt_err("non-conformable arguments in complex solve"));
    }
    if dim_n == 0 || b.cols == 0 {
        return Ok(ComplexMatrix::zeros(dim_n, b.cols));
    }
    let (lu, perm, sign) = complex_lu_finite_square(a);
    if sign == 0 {
        return Err(rt_err("Lapack routine zgesv: system is exactly singular"));
    }
    let mut max_d: f64 = 0.0;
    let mut min_d = f64::INFINITY;
    for idx in 0..dim_n {
        let diag_abs = lu.get(idx, idx).abs();
        max_d = max_d.max(diag_abs);
        min_d = min_d.min(diag_abs);
    }
    if min_d <= f64::EPSILON * max_d {
        return Err(rt_err(
            "system is computationally singular: reciprocal condition number ~ 0",
        ));
    }
    let mut sol = ComplexMatrix::zeros(dim_n, b.cols);
    for rhs_col in 0..b.cols {
        for row_i in 0..dim_n {
            let src_r = perm.get(row_i).copied().unwrap_or(row_i);
            let mut sum = b.get(src_r, rhs_col);
            for col_j in 0..row_i {
                sum = sum.sub(lu.get(row_i, col_j).mul(sol.get(col_j, rhs_col)));
            }
            sol.set(row_i, rhs_col, sum);
        }
        let mut rev_i = dim_n;
        while rev_i > 0 {
            rev_i = rev_i.saturating_sub(1);
            let mut sum = sol.get(rev_i, rhs_col);
            for col_j in rev_i.saturating_add(1)..dim_n {
                sum = sum.sub(lu.get(rev_i, col_j).mul(sol.get(col_j, rhs_col)));
            }
            sol.set(rev_i, rhs_col, sum.div(lu.get(rev_i, rev_i)));
        }
    }
    Ok(sol)
}

/// Solves `A * X = B` for square complex `A` via the active [`super::ComplexLapackBackend`].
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
    let dim_n = a.ensure_square("solve")?;
    a.ensure_all_finite("solve")?;
    b.ensure_all_finite("solve")?;
    if b.rows != dim_n {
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
    let dim_n = a.ensure_square("solve")?;
    complex_solve(a, &ComplexMatrix::identity(dim_n))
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
    let dim_n = a.ensure_square("det")?;
    a.ensure_all_finite("det")?;
    let (lu, _, sign) = complex_lu_finite_square(a);
    if sign == 0 {
        return Ok(Complex64::ZERO);
    }
    let mut prod = Complex64::new(f64::from(sign), 0.0);
    for idx in 0..dim_n {
        prod = prod.mul(lu.get(idx, idx));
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
/// Returns [`rook_error::RookError::Runtime`] on invalid `k`, non-conformable `b`, or zero diagonal pivot.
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
    let elem = |row: usize, col: usize| -> Complex64 {
        if transpose {
            tri.get(col, row)
        } else {
            tri.get(row, col)
        }
    };
    let mut sol = ComplexMatrix::zeros(k, b.cols);
    for col in 0..b.cols {
        if effective_upper {
            let mut rev_i = k;
            while rev_i > 0 {
                rev_i = rev_i.saturating_sub(1);
                let diag = elem(rev_i, rev_i);
                if diag.abs() == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'backsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(rev_i, col);
                for step_j in rev_i.saturating_add(1)..k {
                    sum = sum.sub(elem(rev_i, step_j).mul(sol.get(step_j, col)));
                }
                sol.set(rev_i, col, sum.div(diag));
            }
        } else {
            for row_i in 0..k {
                let diag = elem(row_i, row_i);
                if diag.abs() == 0.0 {
                    return Err(rt_err(
                        "singular matrix in 'forwardsolve'. First zero in diagonal",
                    ));
                }
                let mut sum = b.get(row_i, col);
                for step_j in 0..row_i {
                    sum = sum.sub(elem(row_i, step_j).mul(sol.get(step_j, col)));
                }
                sol.set(row_i, col, sum.div(diag));
            }
        }
    }
    Ok(sol)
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

/// Swaps column `step_k` with the maximum-norm trailing column in `step_k..work.cols` (`LAPACK = TRUE`).
///
/// # Arguments
/// * `work` - Working `m x n` [`ComplexMatrix`].
/// * `pivot` - Mutable `1`-based column permutation slice.
/// * `orig_norms` - Mutable original column Euclidean norms.
/// * `step_k` - Active factorization step index.
fn pivot_complex_qr_max_col(
    work: &mut ComplexMatrix,
    pivot: &mut [i32],
    orig_norms: &mut [f64],
    step_k: usize,
) {
    let mut best_col = step_k;
    let mut best_norm = -1.0_f64;
    for col in step_k..work.cols {
        let mut col_norm = 0.0_f64;
        for row in step_k..work.rows {
            col_norm = col_norm.hypot(work.get(row, col).abs());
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

/// Rotates negligible leading columns at `step_k` to the right (`LINPACK` `LAPACK = FALSE` convention).
///
/// # Arguments
/// * `work` - Working `m x n` [`ComplexMatrix`].
/// * `pivot` - Mutable `1`-based column permutation slice.
/// * `orig_norms` - Mutable original column Euclidean norms.
/// * `step_k` - Active factorization step index.
/// * `active_cols` - Mutable active column ceiling.
/// * `tol` - Relative rank-detection tolerance.
fn rotate_negligible_complex_cols(
    work: &mut ComplexMatrix,
    pivot: &mut [i32],
    orig_norms: &mut [f64],
    step_k: usize,
    active_cols: &mut usize,
    tol: f64,
) {
    loop {
        let mut cur_norm = 0.0_f64;
        for row in step_k..work.rows {
            cur_norm = cur_norm.hypot(work.get(row, step_k).abs());
        }
        let orig_norm = orig_norms.get(step_k).copied().unwrap_or(0.0);
        if step_k.saturating_add(1) < *active_cols
            && (orig_norm == 0.0 || cur_norm < tol * orig_norm)
        {
            let saved_piv = pivot.get(step_k).copied().unwrap_or(1);
            let saved_col: Vec<Complex64> =
                (0..work.rows).map(|row| work.get(row, step_k)).collect();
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

/// Forms and applies complex Householder reflector `step_k` to trailing columns, returning `tau_k`.
///
/// # Arguments
/// * `work` - Working `m x n` [`ComplexMatrix`].
/// * `step_k` - Active column/row step index.
///
/// # Returns
/// Householder reflector scalar `tau_k`.
fn apply_complex_householder_step(work: &mut ComplexMatrix, step_k: usize) -> Complex64 {
    let rows_m = work.rows;
    let cols_n = work.cols;
    let alpha = work.get(step_k, step_k);
    let mut tail_norm = 0.0_f64;
    for row in step_k.saturating_add(1)..rows_m {
        tail_norm = tail_norm.hypot(work.get(row, step_k).abs());
    }
    let full_norm = alpha.abs().hypot(tail_norm);
    if tail_norm == 0.0 && alpha.im == 0.0 {
        return Complex64::ZERO;
    }
    let phase = if alpha.abs() == 0.0 {
        Complex64::ONE
    } else {
        alpha.scale(1.0 / alpha.abs())
    };
    let beta = phase.scale(-full_norm);
    let head_v0 = alpha.sub(beta);
    let tau_k = head_v0.div(beta.neg());
    for row in step_k.saturating_add(1)..rows_m {
        work.set(row, step_k, work.get(row, step_k).div(head_v0));
    }
    work.set(step_k, step_k, beta);

    for col in step_k.saturating_add(1)..cols_n {
        let mut dot = work.get(step_k, col);
        for row in step_k.saturating_add(1)..rows_m {
            dot = dot.add(work.get(row, step_k).conj().mul(work.get(row, col)));
        }
        let scaled = tau_k.conj().mul(dot);
        work.set(step_k, col, work.get(step_k, col).sub(scaled));
        for row in step_k.saturating_add(1)..rows_m {
            let cur = work.get(row, col);
            work.set(row, col, cur.sub(work.get(row, step_k).mul(scaled)));
        }
    }
    tau_k
}

/// Computes column-pivoted complex Householder `QR` on a pre-validated finite [`ComplexMatrix`].
///
/// # Arguments
/// * `a` - Finite `m x n` [`ComplexMatrix`].
/// * `tol` - Rank-detection tolerance.
/// * `use_lapack` - `true` for full max-norm column pivoting, `false` for `LINPACK` tolerance rotation.
///
/// # Returns
/// [`ComplexCompactQr`].
fn complex_qr_finite(a: &ComplexMatrix, tol: f64, use_lapack: bool) -> ComplexCompactQr {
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
            col_norm = col_norm.hypot(work.get(row, col).abs());
        }
        slice_set_copy(&mut orig_norms, col, col_norm);
    }
    let mut tau = vec![Complex64::ZERO; k_lim];
    let mut qraux = vec![Complex64::ZERO; k_lim];
    let mut active_cols = cols_n;
    let mut step_k: usize = 0;
    while step_k < k_lim && step_k < active_cols {
        if use_lapack {
            pivot_complex_qr_max_col(&mut work, &mut pivot, &mut orig_norms, step_k);
        } else {
            rotate_negligible_complex_cols(
                &mut work,
                &mut pivot,
                &mut orig_norms,
                step_k,
                &mut active_cols,
                tol,
            );
        }
        let tau_k = apply_complex_householder_step(&mut work, step_k);
        let _ = tau.get_mut(step_k).map(|slot| *slot = tau_k);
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
    ComplexCompactQr {
        rows: rows_m,
        cols: cols_n,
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
    let rows_m = qr.rows;
    let k_lim = qr.tau.len().min(rows_m.min(qr.cols));
    let mut out = y.clone();
    let steps: Vec<usize> = if adjoint {
        (0..k_lim).collect()
    } else {
        (0..k_lim).rev().collect()
    };
    for step_k in steps {
        let tau_k = qr.tau.get(step_k).copied().unwrap_or(Complex64::ZERO);
        if tau_k == Complex64::ZERO {
            continue;
        }
        let eff_tau = if adjoint { tau_k.conj() } else { tau_k };
        for col in 0..out.cols {
            let mut dot = out.get(step_k, col);
            for row in step_k.saturating_add(1)..rows_m {
                dot = dot.add(qr.qr_packed.get(row, step_k).conj().mul(out.get(row, col)));
            }
            let scaled = eff_tau.mul(dot);
            out.set(step_k, col, out.get(step_k, col).sub(scaled));
            for row in step_k.saturating_add(1)..rows_m {
                let cur = out.get(row, col);
                out.set(row, col, cur.sub(qr.qr_packed.get(row, step_k).mul(scaled)));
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
/// Returns [`rook_error::RookError::Runtime`] if `y.rows != qr.rows` or `y` is non-finite.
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
    for idx in 0..q_cols.min(qr.rows) {
        seed.set(idx, idx, Complex64::ONE);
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
    for col in 0..qr.cols {
        for row in 0..r_rows.min(col.saturating_add(1)) {
            r_mat.set(row, col, qr.qr_packed.get(row, col));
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
            for row in 0..r_eff {
                piv_sol.set(row, col, sub.get(row, col));
            }
        }
    }
    for col in 0..y.cols {
        for row in r_eff..qr.cols {
            piv_sol.set(row, col, Complex64::new(f64::NAN, f64::NAN));
        }
    }
    let mut out = ComplexMatrix::zeros(qr.cols, y.cols);
    for step_j in 0..qr.cols {
        let orig_idx = qr
            .pivot
            .get(step_j)
            .and_then(|&piv| usize::try_from(piv.saturating_sub(1)).ok())
            .unwrap_or(step_j);
        for col in 0..y.cols {
            out.set(orig_idx, col, piv_sol.get(step_j, col));
        }
    }
    Ok(out)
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
        let mut upper = ComplexMatrix::zeros(a.rows, a.cols);
        for col in 0..a.cols {
            for row in 0..=col {
                upper.set(row, col, a.get(row, col));
            }
        }
        upper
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
