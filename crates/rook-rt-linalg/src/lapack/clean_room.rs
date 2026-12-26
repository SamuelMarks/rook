// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust blocked [`CleanRoomBlockedLapack`] backend and shared numerical matrix helpers.

use super::types::{CompactQr, LapackBackend};
use crate::blocked_linalg::{
    clean_room_blocked_chol, clean_room_blocked_lu, clean_room_blocked_qr,
    clean_room_blocked_solve, clean_room_blocked_svd, clean_room_orgqr_blocked,
};
use crate::linalg::{DenseMatrix, EigenSymmetric, SvdDecomposition, eigen_symmetric_jacobi};
use rook_core::fast_contract_fma_f64;
use rook_error::RookResult;

/// Computes the matrix 1-norm (`max_j sum_i |A[i, j]|`) of `mat`.
///
/// # Arguments
/// * `mat` - Input [`DenseMatrix`].
///
/// # Returns
/// Maximum column absolute sum.
#[must_use]
pub(super) fn matrix_one_norm(mat: &DenseMatrix) -> f64 {
    let mut best = 0.0_f64;
    for c in 0..mat.cols {
        let off = c.saturating_mul(mat.rows);
        let mut col_sum = 0.0_f64;
        for r in 0..mat.rows {
            col_sum += mat
                .data
                .get(off.saturating_add(r))
                .copied()
                .unwrap_or(0.0)
                .abs();
        }
        best = best.max(col_sum);
    }
    best
}

/// Returns `true` when square matrix `mat` is exactly symmetric (`mat[r, c] == mat[c, r]`) with positive diagonal.
///
/// # Arguments
/// * `mat` - Square `n x n` [`DenseMatrix`].
///
/// # Returns
/// `true` when symmetric with strictly positive diagonal entries.
#[must_use]
pub(super) fn is_spd_candidate(mat: &DenseMatrix) -> bool {
    let n = mat.rows;
    for c in 0..n {
        if mat.get(c, c) <= 0.0 {
            return false;
        }
        for r in 0..c {
            if (mat.get(r, c) - mat.get(c, r)).abs() > 0.0 {
                return false;
            }
        }
    }
    true
}

/// Solves `R^T * R * X = B` given upper-triangular Cholesky factor `r_fac` (`n x n`).
///
/// # Arguments
/// * `r_fac` - Upper-triangular Cholesky factor.
/// * `rhs` - Right-hand side `n x nrhs` matrix.
///
/// # Returns
/// Solution `n x nrhs` [`DenseMatrix`].
#[must_use]
pub(super) fn solve_from_upper_chol(r_fac: &DenseMatrix, rhs: &DenseMatrix) -> DenseMatrix {
    let n = r_fac.rows;
    let mut sol = rhs.clone();
    for col in 0..rhs.cols {
        for i in 0..n {
            let mut sum = sol.get(i, col);
            for k in 0..i {
                sum = fast_contract_fma_f64(r_fac.get(k, i), -sol.get(k, col), sum);
            }
            sol.set(i, col, sum / r_fac.get(i, i));
        }
        for rev in 0..n {
            let i = n.saturating_sub(1).saturating_sub(rev);
            let mut sum = sol.get(i, col);
            for k in i.saturating_add(1)..n {
                sum = fast_contract_fma_f64(r_fac.get(i, k), -sol.get(k, col), sum);
            }
            sol.set(i, col, sum / r_fac.get(i, i));
        }
    }
    sol
}

/// Counts non-negligible diagonal entries (`|R[i, i]| > 1e-10`) across `0..limit_k`.
///
/// # Arguments
/// * `qr_packed` - Packed `QR` factor matrix.
/// * `limit_k` - `min(m, n)` diagonal extent.
///
/// # Returns
/// Detected numerical rank.
#[must_use]
pub(super) fn count_qr_diagonal_rank(qr_packed: &DenseMatrix, limit_k: usize) -> usize {
    let mut rank: usize = 0;
    for i in 0..limit_k {
        if qr_packed.get(i, i).abs() > 1e-10 {
            rank = rank.saturating_add(1);
        }
    }
    rank
}

/// Symmetrizes square matrix `mat` via `(mat + t(mat)) / 2`.
///
/// # Arguments
/// * `mat` - Square `n x n` [`DenseMatrix`].
///
/// # Returns
/// Symmetrized `n x n` [`DenseMatrix`].
#[must_use]
pub(super) fn symmetrize_dense_matrix(mat: &DenseMatrix) -> DenseMatrix {
    let n = mat.rows;
    let mut sym = DenseMatrix::zeros(n, n);
    for c in 0..n {
        for r in 0..n {
            sym.set(r, c, f64::midpoint(mat.get(r, c), mat.get(c, r)));
        }
    }
    sym
}

/// Reverses ascending `LAPACK` `dsyevd_` eigenvalues and eigenvectors into R's descending order.
///
/// # Arguments
/// * `w_asc` - Ascending eigenvalues of length `n`.
/// * `sym` - Orthonormal eigenvectors (`n x n`).
///
/// # Returns
/// Descending [`EigenSymmetric`].
#[must_use]
pub(super) fn reverse_ascending_eigen(w_asc: &[f64], sym: &DenseMatrix) -> EigenSymmetric {
    let n = sym.rows;
    let mut values = Vec::with_capacity(n);
    let mut vectors = DenseMatrix::zeros(n, n);
    for (dst_c, src_c) in (0..n).rev().enumerate() {
        values.push(w_asc.get(src_c).copied().unwrap_or(0.0));
        for r in 0..n {
            vectors.set(r, dst_c, sym.get(r, src_c));
        }
    }
    EigenSymmetric { values, vectors }
}

/// Pure-Rust `DGEMM`-accelerated blocked [`LapackBackend`] (`NB = 64`) used on targets without
/// external `LAPACK` and verified directly in cross-platform unit tests.
#[derive(Debug, Clone, Copy, Default)]
pub struct CleanRoomBlockedLapack;

impl LapackBackend for CleanRoomBlockedLapack {
    /// Solves `coef %*% sol == rhs` via [`clean_room_blocked_solve`].
    ///
    /// # Arguments
    /// * `coef` - Square `n x n` coefficient [`DenseMatrix`].
    /// * `rhs` - Right-hand side `n x nrhs` [`DenseMatrix`].
    ///
    /// # Returns
    /// Solution [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-conformable, non-finite, or singular [`rook_error::RookError`].
    fn solve_linear(&self, coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        clean_room_blocked_solve(coef, rhs)
    }

    /// Evaluates determinant `det(mat)` via [`clean_room_blocked_lu`].
    ///
    /// # Arguments
    /// * `mat` - Square `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Determinant scalar (`0.0` when singular).
    ///
    /// # Errors
    /// Propagates non-square or non-finite [`rook_error::RookError`].
    fn lu_det(&self, mat: &DenseMatrix) -> RookResult<f64> {
        let n = mat.ensure_nonempty_square("det")?;
        mat.ensure_all_finite("det")?;
        let (lu, _, sign, singular) = clean_room_blocked_lu(mat);
        if singular {
            return Ok(0.0);
        }
        let mut prod = sign;
        for i in 0..n {
            prod *= lu.get(i, i);
        }
        Ok(prod)
    }

    /// Computes upper-triangular Cholesky factor `R` via [`clean_room_blocked_chol`].
    ///
    /// # Arguments
    /// * `mat` - Symmetric positive-definite `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Upper-triangular [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or non-SPD [`rook_error::RookError`].
    fn cholesky_upper(&self, mat: &DenseMatrix) -> RookResult<DenseMatrix> {
        clean_room_blocked_chol(mat)
    }

    /// Computes blocked Compact-`WY` Householder `QR` via [`clean_room_blocked_qr`].
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`].
    ///
    /// # Errors
    /// Propagates empty or non-finite [`rook_error::RookError`].
    fn qr_compact(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        clean_room_blocked_qr(mat)
    }

    /// Computes Householder `QR` with identity pivot map via [`clean_room_blocked_qr`].
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`].
    ///
    /// # Errors
    /// Propagates empty or non-finite [`rook_error::RookError`].
    fn qr_pivoted(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        clean_room_blocked_qr(mat)
    }

    /// Materializes `Q` from `compact` via [`clean_room_orgqr_blocked`].
    ///
    /// # Arguments
    /// * `compact` - Packed [`CompactQr`] factorization.
    ///
    /// # Returns
    /// Orthogonal `m x min(m, n)` [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates malformed `compact` [`rook_error::RookError`].
    fn qr_materialize_q(&self, compact: &CompactQr) -> RookResult<DenseMatrix> {
        clean_room_orgqr_blocked(compact)
    }

    /// Computes symmetric eigendecomposition via [`eigen_symmetric_jacobi`].
    ///
    /// # Arguments
    /// * `mat` - Square symmetric `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`EigenSymmetric`].
    ///
    /// # Errors
    /// Propagates non-square or non-finite [`rook_error::RookError`].
    fn eigen_symmetric(&self, mat: &DenseMatrix) -> RookResult<EigenSymmetric> {
        let _ = mat.ensure_nonempty_square("eigen")?;
        mat.ensure_all_finite("eigen")?;
        Ok(eigen_symmetric_jacobi(mat))
    }

    /// Computes thin `SVD` via [`clean_room_blocked_svd`].
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`].
    ///
    /// # Errors
    /// Propagates empty or non-finite [`rook_error::RookError`].
    fn svd_thin(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition> {
        clean_room_blocked_svd(mat)
    }
}
