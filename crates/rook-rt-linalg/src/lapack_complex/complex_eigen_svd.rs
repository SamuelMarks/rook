// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Complex one-sided Hestenes-Jacobi `SVD`, unitary Hessenberg/Wilkinson `Schur`, and `eigen`.

use super::real_pivoted_expm::real_rcond;
use super::{Complex64, ComplexMatrix, MatrixNormKind, default_zgemm_finite, rt_err};
use crate::linalg::DenseMatrix;
use core::ops::{Add, Div, Mul, Neg, Sub};
use rook_error::RookResult;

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

/// Applies one Hestenes-Jacobi unitary column rotation to `(col_left, col_right)` if non-orthogonal.
///
/// # Arguments
/// * `work_mat` - Working `m x n` left factor accumulator (`m >= n`).
/// * `right_vecs` - Right singular vector accumulator (`n x n`).
/// * `col_left` - First column index.
/// * `col_right` - Second column index (`> col_left`).
///
/// # Returns
/// `true` if a non-trivial rotation was applied (`false` when already orthogonal within tolerance).
fn jacobi_orthogonalize_complex_pair(
    work_mat: &mut ComplexMatrix,
    right_vecs: &mut ComplexMatrix,
    col_left: usize,
    col_right: usize,
) -> bool {
    let rows_m = work_mat.rows;
    let cols_n = work_mat.cols;
    let mut gram_left = 0.0_f64;
    let mut gram_right = 0.0_f64;
    let mut gram_cross = Complex64::ZERO;
    for row in 0..rows_m {
        let left_val = work_mat.get(row, col_left);
        let right_val = work_mat.get(row, col_right);
        gram_left += left_val.abs_sq();
        gram_right += right_val.abs_sq();
        gram_cross = gram_cross.add(left_val.conj().mul(right_val));
    }
    let off_mag = gram_cross.abs();
    if off_mag <= 1e-14 * (gram_left * gram_right).sqrt() {
        return false;
    }
    let phase = gram_cross.scale(1.0 / off_mag);
    let zeta = (gram_right - gram_left) / (2.0 * off_mag);
    let tan_angle = if zeta >= 0.0 {
        1.0 / (zeta + 1.0_f64.hypot(zeta))
    } else {
        -1.0 / (-zeta + 1.0_f64.hypot(zeta))
    };
    let cos_angle = 1.0 / 1.0_f64.hypot(tan_angle);
    let sin_angle = cos_angle * tan_angle;
    let rot_pos = phase.scale(sin_angle);
    let rot_neg = phase.conj().scale(-sin_angle);
    for row in 0..rows_m {
        let left_val = work_mat.get(row, col_left);
        let right_val = work_mat.get(row, col_right);
        work_mat.set(
            row,
            col_left,
            left_val.scale(cos_angle).add(right_val.mul(rot_neg)),
        );
        work_mat.set(
            row,
            col_right,
            left_val.mul(rot_pos).add(right_val.scale(cos_angle)),
        );
    }
    for row in 0..cols_n {
        let left_vec = right_vecs.get(row, col_left);
        let right_vec = right_vecs.get(row, col_right);
        right_vecs.set(
            row,
            col_left,
            left_vec.scale(cos_angle).add(right_vec.mul(rot_neg)),
        );
        right_vecs.set(
            row,
            col_right,
            left_vec.mul(rot_pos).add(right_vec.scale(cos_angle)),
        );
    }
    true
}

/// Normalizes and sorts orthogonalized Hestenes-Jacobi columns into descending [`ComplexSvd`].
///
/// # Arguments
/// * `work_mat` - Orthogonalized `m x n` matrix (`U * diag(d)`).
/// * `right_vecs` - Accumulated `n x n` unitary `V`.
/// * `thin_rank` - Output singular-triplet count `min(m, n)`.
///
/// # Returns
/// Sorted [`ComplexSvd`].
fn extract_sorted_complex_svd(
    work_mat: &ComplexMatrix,
    right_vecs: &ComplexMatrix,
    thin_rank: usize,
) -> ComplexSvd {
    let rows_m = work_mat.rows;
    let cols_n = work_mat.cols;
    let mut col_norms: Vec<(usize, f64)> = (0..cols_n)
        .map(|col| {
            let mut norm_acc = 0.0_f64;
            for row in 0..rows_m {
                norm_acc = norm_acc.hypot(work_mat.get(row, col).abs());
            }
            (col, norm_acc)
        })
        .collect();
    col_norms.sort_by(|left_pair, right_pair| right_pair.1.total_cmp(&left_pair.1));

    let mut sing_vals = Vec::with_capacity(thin_rank);
    let mut left_u = ComplexMatrix::zeros(rows_m, thin_rank);
    let mut sorted_v = ComplexMatrix::zeros(cols_n, thin_rank);
    for (out_col, &(src_col, sigma)) in col_norms.iter().take(thin_rank).enumerate() {
        sing_vals.push(sigma);
        for row in 0..cols_n {
            sorted_v.set(row, out_col, right_vecs.get(row, src_col));
        }
        if sigma > 0.0 {
            let inv_sigma = 1.0 / sigma;
            for row in 0..rows_m {
                left_u.set(row, out_col, work_mat.get(row, src_col).scale(inv_sigma));
            }
        } else {
            left_u.set(out_col, out_col, Complex64::ONE);
        }
    }
    ComplexSvd {
        d: sing_vals,
        u: left_u,
        v: sorted_v,
    }
}

/// Computes clean-room complex `SVD` on a pre-validated finite [`ComplexMatrix`].
///
/// # Arguments
/// * `mat_a` - Finite `m x n` [`ComplexMatrix`].
///
/// # Returns
/// [`ComplexSvd`] with descending singular values `d` and unitary `u`, `v`.
pub(super) fn complex_svd_finite(mat_a: &ComplexMatrix) -> ComplexSvd {
    let rows_m = mat_a.rows;
    let cols_n = mat_a.cols;
    let thin_rank = rows_m.min(cols_n);
    if thin_rank == 0 {
        return ComplexSvd {
            d: Vec::new(),
            u: ComplexMatrix::zeros(rows_m, 0),
            v: ComplexMatrix::zeros(cols_n, 0),
        };
    }
    if rows_m < cols_n {
        let adj_svd = complex_svd_finite(&mat_a.adjoint());
        return ComplexSvd {
            d: adj_svd.d,
            u: adj_svd.v,
            v: adj_svd.u,
        };
    }

    let mut work_mat = mat_a.clone();
    let mut right_vecs = ComplexMatrix::identity(cols_n);
    for _ in 0..80_usize {
        let mut converged = true;
        for col_left in 0..cols_n {
            for col_right in col_left.saturating_add(1)..cols_n {
                if jacobi_orthogonalize_complex_pair(
                    &mut work_mat,
                    &mut right_vecs,
                    col_left,
                    col_right,
                ) {
                    converged = false;
                }
            }
        }
        if converged {
            break;
        }
    }
    extract_sorted_complex_svd(&work_mat, &right_vecs, thin_rank)
}

/// Computes clean-room complex `SVD` ($A = U \operatorname{diag}(d) V^H$) via one-sided Hestenes-Jacobi rotations.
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

/// Applies unitary Householder similarity transformation `step_k` reducing `hess` toward upper-Hessenberg form.
///
/// # Arguments
/// * `hess` - Working `n x n` matrix.
/// * `schur_q` - Unitary Schur vector accumulator (`n x n`).
/// * `step_k` - Active column index (`step_k + 2 < n`).
fn reduce_hessenberg_column(hess: &mut ComplexMatrix, schur_q: &mut ComplexMatrix, step_k: usize) {
    let dim_n = hess.rows;
    let sub_row = step_k.saturating_add(1);
    let alpha = hess.get(sub_row, step_k);
    let mut tail_norm = 0.0_f64;
    for row in step_k.saturating_add(2)..dim_n {
        tail_norm = tail_norm.hypot(hess.get(row, step_k).abs());
    }
    if tail_norm == 0.0 && alpha.im == 0.0 {
        return;
    }
    let full_norm = alpha.abs().hypot(tail_norm);
    let phase = if alpha.abs() == 0.0 {
        Complex64::ONE
    } else {
        alpha.scale(1.0 / alpha.abs())
    };
    let beta = phase.scale(-full_norm);
    let head_v0 = alpha.sub(beta);
    let tau = head_v0.div(beta.neg());
    let mut refl = vec![Complex64::ZERO; dim_n.saturating_sub(sub_row)];
    let _ = refl.get_mut(0).map(|slot| *slot = Complex64::ONE);
    for (idx, row) in (step_k.saturating_add(2)..dim_n).enumerate() {
        let _ = refl
            .get_mut(idx.saturating_add(1))
            .map(|slot| *slot = hess.get(row, step_k).div(head_v0));
    }

    for col in step_k..dim_n {
        let mut dot = Complex64::ZERO;
        for (vi, &rv) in refl.iter().enumerate() {
            dot = dot.add(rv.conj().mul(hess.get(sub_row.saturating_add(vi), col)));
        }
        let scaled = tau.conj().mul(dot);
        for (vi, &rv) in refl.iter().enumerate() {
            let row = sub_row.saturating_add(vi);
            hess.set(row, col, hess.get(row, col).sub(rv.mul(scaled)));
        }
    }
    for row in step_k.saturating_add(2)..dim_n {
        hess.set(row, step_k, Complex64::ZERO);
    }
    for row in 0..dim_n {
        let mut dot_h = Complex64::ZERO;
        let mut dot_q = Complex64::ZERO;
        for (vi, &rv) in refl.iter().enumerate() {
            let col = sub_row.saturating_add(vi);
            dot_h = dot_h.add(hess.get(row, col).mul(rv));
            dot_q = dot_q.add(schur_q.get(row, col).mul(rv));
        }
        let scaled_h = dot_h.mul(tau);
        let scaled_q = dot_q.mul(tau);
        for (vi, &rv) in refl.iter().enumerate() {
            let col = sub_row.saturating_add(vi);
            let conj_rv = rv.conj();
            hess.set(row, col, hess.get(row, col).sub(scaled_h.mul(conj_rv)));
            schur_q.set(row, col, schur_q.get(row, col).sub(scaled_q.mul(conj_rv)));
        }
    }
}

/// Computes the complex Wilkinson trailing `2 x 2` eigenvalue shift (or exceptional cycle-breaking shift).
///
/// # Arguments
/// * `hess` - Active upper-Hessenberg [`ComplexMatrix`].
/// * `win_hi` - Active trailing index (`>= 1`).
/// * `iter_on_hi` - Iteration count on current `win_hi`.
///
/// # Returns
/// Shift scalar [`Complex64`].
fn compute_schur_qr_shift(hess: &ComplexMatrix, win_hi: usize, iter_on_hi: usize) -> Complex64 {
    let prev = win_hi.saturating_sub(1);
    if iter_on_hi.is_multiple_of(10) {
        let sub_abs = hess.get(win_hi, prev).abs();
        return Complex64::new(sub_abs * 0.75, sub_abs * -0.4375);
    }
    let top_left = hess.get(prev, prev);
    let top_right = hess.get(prev, win_hi);
    let bot_left = hess.get(win_hi, prev);
    let bot_right = hess.get(win_hi, win_hi);
    let half_diff = top_left.sub(bot_right).scale(0.5);
    let disc = half_diff.mul(half_diff).add(top_right.mul(bot_left)).sqrt();
    let mid_trace = top_left.add(bot_right).scale(0.5);
    let eig_first = mid_trace.add(disc);
    let eig_second = mid_trace.sub(disc);
    if eig_first.sub(bot_right).abs() <= eig_second.sub(bot_right).abs() {
        eig_first
    } else {
        eig_second
    }
}

/// Executes one shifted complex Givens `QR` similarity step on `hess[win_lo..=win_hi, win_lo..=win_hi]`.
///
/// # Arguments
/// * `hess` - Mutable upper-Hessenberg [`ComplexMatrix`].
/// * `schur_q` - Mutable unitary Schur vector accumulator.
/// * `win_lo` - Active window start (`< win_hi`).
/// * `win_hi` - Active window end.
/// * `shift` - Complex shift scalar.
fn run_shifted_complex_qr_sweep(
    hess: &mut ComplexMatrix,
    schur_q: &mut ComplexMatrix,
    win_lo: usize,
    win_hi: usize,
    shift: Complex64,
) {
    let dim_n = hess.rows;
    let mut rotations: Vec<(usize, f64, Complex64)> =
        Vec::with_capacity(win_hi.saturating_sub(win_lo));
    for idx in win_lo..=win_hi {
        hess.set(idx, idx, hess.get(idx, idx).sub(shift));
    }
    for idx in win_lo..win_hi {
        let next_idx = idx.saturating_add(1);
        let diag_f = hess.get(idx, idx);
        let sub_g = hess.get(next_idx, idx);
        let r_norm = diag_f.abs().hypot(sub_g.abs());
        let f_phase = if diag_f.abs() == 0.0 {
            Complex64::ONE
        } else {
            diag_f.scale(1.0 / diag_f.abs())
        };
        let cos_c = diag_f.abs() / r_norm;
        let sin_s = f_phase.mul(sub_g.conj()).scale(1.0 / r_norm);
        rotations.push((idx, cos_c, sin_s));

        for col in idx..dim_n {
            let top = hess.get(idx, col);
            let bot = hess.get(next_idx, col);
            hess.set(idx, col, top.scale(cos_c).add(sin_s.mul(bot)));
            hess.set(
                next_idx,
                col,
                sin_s.conj().neg().mul(top).add(bot.scale(cos_c)),
            );
        }
        hess.set(next_idx, idx, Complex64::ZERO);
    }
    for &(idx, cos_c, sin_s) in &rotations {
        let next_idx = idx.saturating_add(1);
        let conj_s = sin_s.conj();
        let neg_s = sin_s.neg();
        for row in 0..=next_idx {
            let left = hess.get(row, idx);
            let right = hess.get(row, next_idx);
            hess.set(row, idx, left.scale(cos_c).add(right.mul(conj_s)));
            hess.set(row, next_idx, left.mul(neg_s).add(right.scale(cos_c)));
        }
        for row in 0..dim_n {
            let q_left = schur_q.get(row, idx);
            let q_right = schur_q.get(row, next_idx);
            schur_q.set(row, idx, q_left.scale(cos_c).add(q_right.mul(conj_s)));
            schur_q.set(row, next_idx, q_left.mul(neg_s).add(q_right.scale(cos_c)));
        }
    }
    for idx in win_lo..=win_hi {
        hess.set(idx, idx, hess.get(idx, idx).add(shift));
    }
}

/// Computes complex Schur decomposition on a pre-validated square finite [`ComplexMatrix`].
///
/// # Arguments
/// * `mat_a` - Square finite [`ComplexMatrix`].
/// * `max_total` - Maximum total Wilkinson `QR` sweep count.
///
/// # Returns
/// [`ComplexSchur`] `(T, Q, values)`.
fn complex_schur_finite_square(mat_a: &ComplexMatrix, max_total: usize) -> ComplexSchur {
    let dim_n = mat_a.rows;
    if dim_n == 0 {
        return ComplexSchur {
            t: ComplexMatrix::zeros(0, 0),
            q: ComplexMatrix::zeros(0, 0),
            values: Vec::new(),
        };
    }
    let mut hess = mat_a.clone();
    let mut schur_q = ComplexMatrix::identity(dim_n);
    for step_k in 0..dim_n.saturating_sub(2) {
        reduce_hessenberg_column(&mut hess, &mut schur_q, step_k);
    }

    let mut win_hi = dim_n.saturating_sub(1);
    let mut iter_on_hi: usize = 0;
    let mut total_iters: usize = 0;
    while win_hi > 0 && total_iters < max_total {
        total_iters = total_iters.saturating_add(1);
        let mut win_lo = win_hi;
        while win_lo > 0 {
            let prev = win_lo.saturating_sub(1);
            let sub_abs = hess.get(win_lo, prev).abs();
            let scale = (hess.get(prev, prev).abs() + hess.get(win_lo, win_lo).abs()).max(1e-30);
            if sub_abs <= 1e-13 * scale {
                hess.set(win_lo, prev, Complex64::ZERO);
                break;
            }
            win_lo = prev;
        }
        if win_lo == win_hi {
            win_hi = win_hi.saturating_sub(1);
            iter_on_hi = 0;
            continue;
        }

        iter_on_hi = iter_on_hi.saturating_add(1);
        let shift = compute_schur_qr_shift(&hess, win_hi, iter_on_hi);
        run_shifted_complex_qr_sweep(&mut hess, &mut schur_q, win_lo, win_hi, shift);
    }

    for col in 0..dim_n {
        for row in col.saturating_add(1)..dim_n {
            hess.set(row, col, Complex64::ZERO);
        }
    }
    let values: Vec<Complex64> = (0..dim_n).map(|idx| hess.get(idx, idx)).collect();
    ComplexSchur {
        t: hess,
        q: schur_q,
        values,
    }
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
    let dim_n = a.rows;
    let mut frob = 0.0_f64;
    for elem in &a.data {
        frob = frob.hypot(elem.abs());
    }
    let tol = 100.0 * f64::EPSILON * frob.max(1.0);
    for col in 0..dim_n {
        if a.get(col, col).im.abs() > tol {
            return false;
        }
        for row in col.saturating_add(1)..dim_n {
            if a.get(row, col).sub(a.get(col, row).conj()).abs() > tol {
                return false;
            }
        }
    }
    true
}

/// Solves `(T - lambda_k I) w = 0` for all upper-triangular Schur columns `k` in `0..n`.
///
/// # Arguments
/// * `schur_t` - Upper-triangular `n x n` Schur matrix `T`.
///
/// # Returns
/// Upper-triangular eigenvector matrix `W` in Schur coordinates (`V_raw = Q * W`).
fn solve_upper_schur_eigenvectors(schur_t: &ComplexMatrix) -> ComplexMatrix {
    let dim_n = schur_t.rows;
    let mut t_vecs = ComplexMatrix::zeros(dim_n, dim_n);
    let mut frob_t = 0.0_f64;
    for elem in &schur_t.data {
        frob_t = frob_t.hypot(elem.abs());
    }
    let min_sep = f64::EPSILON * frob_t.max(1.0);
    for col_k in 0..dim_n {
        let lambda = schur_t.get(col_k, col_k);
        t_vecs.set(col_k, col_k, Complex64::ONE);
        let mut row_i = col_k;
        while row_i > 0 {
            row_i = row_i.saturating_sub(1);
            let mut sum = Complex64::ZERO;
            for step_j in row_i.saturating_add(1)..=col_k {
                sum = sum.add(schur_t.get(row_i, step_j).mul(t_vecs.get(step_j, col_k)));
            }
            let mut denom = schur_t.get(row_i, row_i).sub(lambda);
            if denom.abs() < min_sep {
                denom = Complex64::new(min_sep, 0.0);
            }
            t_vecs.set(row_i, col_k, sum.neg().div(denom));
        }
    }
    t_vecs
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
    let dim_n = a.ensure_square("eigen")?;
    a.ensure_all_finite("eigen")?;
    if dim_n == 0 {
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

    let schur = complex_schur_finite_square(a, dim_n.saturating_mul(120).max(120));
    let t_vecs = solve_upper_schur_eigenvectors(&schur.t);
    let raw_vecs = default_zgemm_finite(&schur.q, false, &t_vecs, false);

    let mut order: Vec<usize> = (0..dim_n).collect();
    order.sort_by(|&idx_left, &idx_right| {
        let val_left = schur
            .values
            .get(idx_left)
            .copied()
            .unwrap_or(Complex64::ZERO);
        let val_right = schur
            .values
            .get(idx_right)
            .copied()
            .unwrap_or(Complex64::ZERO);
        val_right
            .abs()
            .total_cmp(&val_left.abs())
            .then_with(|| val_right.re.total_cmp(&val_left.re))
    });

    let mut values = Vec::with_capacity(dim_n);
    let mut vectors = ComplexMatrix::zeros(dim_n, dim_n);
    for (out_col, &src_col) in order.iter().enumerate() {
        values.push(
            schur
                .values
                .get(src_col)
                .copied()
                .unwrap_or(Complex64::ZERO),
        );
        let mut col_norm = 0.0_f64;
        for row in 0..dim_n {
            col_norm = col_norm.hypot(raw_vecs.get(row, src_col).abs());
        }
        let inv_norm = 1.0 / col_norm;
        for row in 0..dim_n {
            vectors.set(row, out_col, raw_vecs.get(row, src_col).scale(inv_norm));
        }
    }
    Ok(ComplexEigen {
        values,
        vectors,
        is_hermitian: false,
    })
}

/// Applies one two-sided unitary Jacobi similarity rotation on `(idx_left, idx_right)`, returning `|H[p, q]|`.
///
/// # Arguments
/// * `herm` - Working Hermitian `n x n` [`ComplexMatrix`].
/// * `eig_vecs` - Unitary eigenvector accumulator (`n x n`).
/// * `idx_left` - First pivot index.
/// * `idx_right` - Second pivot index (`> idx_left`).
///
/// # Returns
/// Pre-rotation off-diagonal magnitude `|H[idx_left, idx_right]|`.
fn apply_hermitian_jacobi_pair(
    herm: &mut ComplexMatrix,
    eig_vecs: &mut ComplexMatrix,
    idx_left: usize,
    idx_right: usize,
) -> f64 {
    let dim_n = herm.rows;
    let off_entry = herm.get(idx_left, idx_right);
    let off_mag = off_entry.abs();
    let diag_left = herm.get(idx_left, idx_left).re;
    let diag_right = herm.get(idx_right, idx_right).re;
    if off_mag <= 1e-14 * (diag_left.abs() + diag_right.abs()).max(1.0) {
        return off_mag;
    }
    let phase = off_entry.scale(1.0 / off_mag);
    let zeta = (diag_right - diag_left) / (2.0 * off_mag);
    let tan_angle = if zeta >= 0.0 {
        1.0 / (zeta + 1.0_f64.hypot(zeta))
    } else {
        -1.0 / (-zeta + 1.0_f64.hypot(zeta))
    };
    let cos_angle = 1.0 / 1.0_f64.hypot(tan_angle);
    let sin_angle = cos_angle * tan_angle;
    let rot_pos = phase.scale(sin_angle);
    let rot_neg = phase.conj().scale(-sin_angle);
    for row in 0..dim_n {
        let left_val = herm.get(row, idx_left);
        let right_val = herm.get(row, idx_right);
        herm.set(
            row,
            idx_left,
            left_val.scale(cos_angle).add(right_val.mul(rot_neg)),
        );
        herm.set(
            row,
            idx_right,
            left_val.mul(rot_pos).add(right_val.scale(cos_angle)),
        );
    }
    let conj_pos = rot_pos.conj();
    let conj_neg = rot_neg.conj();
    for col in 0..dim_n {
        let top_val = herm.get(idx_left, col);
        let bot_val = herm.get(idx_right, col);
        herm.set(
            idx_left,
            col,
            top_val.scale(cos_angle).add(conj_neg.mul(bot_val)),
        );
        herm.set(
            idx_right,
            col,
            conj_pos.mul(top_val).add(bot_val.scale(cos_angle)),
        );
    }
    herm.set(idx_left, idx_right, Complex64::ZERO);
    herm.set(idx_right, idx_left, Complex64::ZERO);
    herm.set(
        idx_left,
        idx_left,
        Complex64::new(herm.get(idx_left, idx_left).re, 0.0),
    );
    herm.set(
        idx_right,
        idx_right,
        Complex64::new(herm.get(idx_right, idx_right).re, 0.0),
    );
    for row in 0..dim_n {
        let left_vec = eig_vecs.get(row, idx_left);
        let right_vec = eig_vecs.get(row, idx_right);
        eig_vecs.set(
            row,
            idx_left,
            left_vec.scale(cos_angle).add(right_vec.mul(rot_neg)),
        );
        eig_vecs.set(
            row,
            idx_right,
            left_vec.mul(rot_pos).add(right_vec.scale(cos_angle)),
        );
    }
    off_mag
}

/// Two-sided unitary Jacobi eigensolver for square Hermitian complex matrices ($A = V \Lambda V^H$).
///
/// # Arguments
/// * `mat_a` - Square Hermitian [`ComplexMatrix`] (using lower triangle per R's `eigen(x, symmetric = TRUE)`).
///
/// # Returns
/// [`ComplexEigen`] with real eigenvalues sorted descending and unitary eigenvectors.
fn complex_hermitian_jacobi(mat_a: &ComplexMatrix) -> ComplexEigen {
    let dim_n = mat_a.rows;
    let mut herm = ComplexMatrix::zeros(dim_n, dim_n);
    for col in 0..dim_n {
        herm.set(col, col, Complex64::new(mat_a.get(col, col).re, 0.0));
        for row in col.saturating_add(1)..dim_n {
            let val = mat_a.get(row, col);
            herm.set(row, col, val);
            herm.set(col, row, val.conj());
        }
    }
    let mut eig_vecs = ComplexMatrix::identity(dim_n);
    for _ in 0..80_usize {
        let mut max_off = 0.0_f64;
        for idx_left in 0..dim_n {
            for idx_right in idx_left.saturating_add(1)..dim_n {
                let off_mag =
                    apply_hermitian_jacobi_pair(&mut herm, &mut eig_vecs, idx_left, idx_right);
                max_off = max_off.max(off_mag);
            }
        }
        if max_off <= 1e-14 {
            break;
        }
    }

    let mut idx_vals: Vec<(usize, f64)> =
        (0..dim_n).map(|idx| (idx, herm.get(idx, idx).re)).collect();
    idx_vals.sort_by(|left_pair, right_pair| right_pair.1.total_cmp(&left_pair.1));
    let mut values = Vec::with_capacity(dim_n);
    let mut vectors = ComplexMatrix::zeros(dim_n, dim_n);
    for (out_col, &(src_col, eig_val)) in idx_vals.iter().enumerate() {
        values.push(Complex64::new(eig_val, 0.0));
        for row in 0..dim_n {
            vectors.set(row, out_col, eig_vecs.get(row, src_col));
        }
    }
    ComplexEigen {
        values,
        vectors,
        is_hermitian: true,
    }
}

/// Computes `norm(x, type)` on a pre-validated finite [`ComplexMatrix`].
///
/// # Arguments
/// * `a`, `kind` - Finite complex matrix and requested [`MatrixNormKind`].
///
/// # Returns
/// Non-negative matrix norm (`0.0` for empty matrices).
pub(super) fn complex_matrix_norm_finite(a: &ComplexMatrix, kind: MatrixNormKind) -> f64 {
    if a.rows == 0 || a.cols == 0 {
        return 0.0;
    }
    match kind {
        MatrixNormKind::One => {
            let mut best = 0.0_f64;
            for col in 0..a.cols {
                let mut col_sum = 0.0_f64;
                for row in 0..a.rows {
                    col_sum += a.get(row, col).abs();
                }
                best = best.max(col_sum);
            }
            best
        }
        MatrixNormKind::Infinity => {
            let mut best = 0.0_f64;
            for row in 0..a.rows {
                let mut row_sum = 0.0_f64;
                for col in 0..a.cols {
                    row_sum += a.get(row, col).abs();
                }
                best = best.max(row_sum);
            }
            best
        }
        MatrixNormKind::Frobenius => a
            .data
            .iter()
            .fold(0.0_f64, |acc, elem| acc.hypot(elem.abs())),
        MatrixNormKind::MaxModulus => a.data.iter().fold(0.0_f64, |acc, elem| acc.max(elem.abs())),
        MatrixNormKind::Spectral2 => complex_svd_finite(a).d.first().copied().unwrap_or(0.0),
    }
}

/// Evaluates `norm(x, type)` on a [`ComplexMatrix`].
///
/// # Arguments
/// * `a`, `kind` - Input complex matrix and requested [`MatrixNormKind`].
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

/// Computes condition number `kappa(z, exact, norm)` (`f64::INFINITY` on rank-deficient matrices).
///
/// # Arguments
/// * `a`, `exact`, `kind` - Real [`DenseMatrix`], exact `2`-norm flag, and [`MatrixNormKind`].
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
    Ok(if rc == 0.0 { f64::INFINITY } else { 1.0 / rc })
}
