// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Vendor `CLAPACK` / Fortran [`ExternalLapackProvider`] implementation of [`LapackBackend`].

use super::clean_room::{
    count_qr_diagonal_rank, is_spd_candidate, reverse_ascending_eigen, solve_from_upper_chol,
    symmetrize_dense_matrix,
};
use super::types::{
    CompactQr, ExternalLapackProvider, LapackBackend, LapackInfo, TriangularPart,
    parse_lapack_lwork,
};
use crate::linalg::{DenseMatrix, EigenSymmetric, SvdDecomposition};
use rook_error::{RookError, RookResult};

impl ExternalLapackProvider {
    /// Executes thin `SVD` via `self.dgesvd` (`QR` iteration fallback when `dgesdd_` reports `INFO > 0`).
    ///
    /// # Arguments
    /// * `mat` - Validated finite non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`].
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] if `dgesvd` workspace query or factorization fails.
    fn svd_via_dgesvd(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition> {
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let ki = i32::try_from(k).unwrap_or(i32::MAX);
        let job_s: i8 = 83;
        let mut a_work = mat.data.clone();
        let mut s_vals = vec![0.0_f64; k];
        let mut u_mat = DenseMatrix::zeros(m, k);
        let mut vt_mat = DenseMatrix::zeros(k, n);
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: All pointers reference valid local buffers matching `(m, n, k)` extents; `lwork = -1` only writes `q_work`.
        unsafe {
            (self.dgesvd)(
                &raw const job_s,
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgesvd", "workspace query failed")?;
        let min_lw = k
            .saturating_mul(5)
            .max(k.saturating_mul(3).saturating_add(m.max(n)))
            .max(1);
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, min_lw);
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `a_work` (`m*n`), `s_vals` (`k`), `u_mat` (`m*k`), `vt_mat` (`k*n`), and `work` (`lw_len`) match validated extents.
        unsafe {
            (self.dgesvd)(
                &raw const job_s,
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dgesvd", "SVD QR iteration failed to converge")?;
        Ok(SvdDecomposition {
            d: s_vals,
            u: u_mat,
            v: vt_mat.transpose(),
        })
    }

    /// Queries and runs divide-and-conquer `dgesdd_` on a validated finite non-empty `mat`.
    ///
    /// # Arguments
    /// * `mat` - Validated non-empty finite [`DenseMatrix`].
    ///
    /// # Returns
    /// Pair `(LapackInfo, SvdDecomposition)` so `INFO > 0` can fall back to `dgesvd_`.
    ///
    /// # Errors
    /// Returns [`RookError::LapackBackend`] if the `dgesdd_` workspace query fails.
    fn run_dgesdd_factorization(
        &self,
        mat: &DenseMatrix,
    ) -> RookResult<(LapackInfo, SvdDecomposition)> {
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let ki = i32::try_from(k).unwrap_or(i32::MAX);
        let job_s: i8 = 83;
        let mut a_work = mat.data.clone();
        let mut s_vals = vec![0.0_f64; k];
        let mut u_mat = DenseMatrix::zeros(m, k);
        let mut vt_mat = DenseMatrix::zeros(k, n);
        let mut iwork = vec![0_i32; k.saturating_mul(8)];
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dgesdd)(
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                &raw mut q_work,
                &raw const lwork_q,
                iwork.as_mut_ptr(),
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgesdd", "workspace query failed")?;
        let min_lw = k
            .saturating_mul(k)
            .saturating_mul(4)
            .saturating_add(k.saturating_mul(7))
            .saturating_add(m.max(n));
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, min_lw);
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `a_work` (`m*n`), `s_vals` (`k`), `u_mat` (`m*k`), `vt_mat` (`k*n`), `work` (`lw_len`), and `iwork` (`8*k`) match extents.
        unsafe {
            (self.dgesdd)(
                &raw const job_s,
                &raw const mi,
                &raw const ni,
                a_work.as_mut_ptr(),
                &raw const mi,
                s_vals.as_mut_ptr(),
                u_mat.data.as_mut_ptr(),
                &raw const mi,
                vt_mat.data.as_mut_ptr(),
                &raw const ki,
                work.as_mut_ptr(),
                &raw const lw_i32,
                iwork.as_mut_ptr(),
                &raw mut info,
            );
        }
        Ok((
            LapackInfo::from_raw(info),
            SvdDecomposition {
                d: s_vals,
                u: u_mat,
                v: vt_mat.transpose(),
            },
        ))
    }
}

impl LapackBackend for ExternalLapackProvider {
    /// Solves `coef %*% sol == rhs` via fast `dpotrf_` Cholesky when SPD or `dgetrf_` + `dgecon_` + `dgetrs_`.
    ///
    /// # Arguments
    /// * `coef` - Square `n x n` coefficient [`DenseMatrix`].
    /// * `rhs` - Right-hand side `n x nrhs` [`DenseMatrix`].
    ///
    /// # Returns
    /// Solution [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-conformable, non-finite, or singular [`RookError`].
    fn solve_linear(&self, coef: &DenseMatrix, rhs: &DenseMatrix) -> RookResult<DenseMatrix> {
        let n = coef.ensure_nonempty_square("solve")?;
        if rhs.rows != n {
            return Err(RookError::Runtime {
                message: "non-conformable arguments in 'solve'".to_owned(),
                span: None,
            });
        }
        coef.ensure_all_finite("solve")?;
        rhs.ensure_all_finite("solve")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let nrhs = i32::try_from(rhs.cols).unwrap_or(i32::MAX);

        if is_spd_candidate(coef)
            && let Ok(r_chol) = self.cholesky_upper(coef)
        {
            let min_diag = (0..n).fold(f64::INFINITY, |acc, i| acc.min(r_chol.get(i, i)));
            let max_diag = (0..n).fold(0.0_f64, |acc, i| acc.max(r_chol.get(i, i)));
            if max_diag > 0.0 && min_diag / max_diag > 1e-8 {
                return Ok(solve_from_upper_chol(&r_chol, rhs));
            }
        }
        self.solve_general_lu(coef, rhs, ni, nrhs)
    }

    /// Evaluates determinant `det(mat)` via `dgetrf_`.
    ///
    /// # Arguments
    /// * `mat` - Square `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Determinant scalar (`0.0` when singular).
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or negative `INFO` [`RookError`].
    fn lu_det(&self, mat: &DenseMatrix) -> RookResult<f64> {
        let n = mat.ensure_nonempty_square("det")?;
        mat.ensure_all_finite("det")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut lu = mat.clone();
        let mut ipiv = vec![0_i32; n];
        let mut info: i32 = 0;
        // SAFETY: `lu.data` has `n * n` elements and `ipiv` has `n` elements.
        unsafe {
            (self.dgetrf)(
                &raw const ni,
                &raw const ni,
                lu.data.as_mut_ptr(),
                &raw const ni,
                ipiv.as_mut_ptr(),
                &raw mut info,
            );
        }
        let li = LapackInfo::from_raw(info);
        if li.positive_code().is_some() {
            return Ok(0.0);
        }
        li.into_result("dgetrf", "singular matrix")?;
        let mut det_val = 1.0_f64;
        for (idx, &piv_1based) in ipiv.iter().enumerate() {
            let expected = i32::try_from(idx.saturating_add(1)).unwrap_or(0);
            if piv_1based != expected {
                det_val = -det_val;
            }
            det_val *= lu.get(idx, idx);
        }
        Ok(det_val)
    }

    /// Computes upper-triangular Cholesky factor `R` via `dpotrf_`.
    ///
    /// # Arguments
    /// * `mat` - Symmetric positive-definite `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// Upper-triangular [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or non-SPD [`RookError`].
    fn cholesky_upper(&self, mat: &DenseMatrix) -> RookResult<DenseMatrix> {
        let n = mat.ensure_nonempty_square("chol")?;
        mat.ensure_all_finite("chol")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let uplo = TriangularPart::Upper.lapack_byte();
        let mut r_mat = mat.clone();
        let mut info: i32 = 0;
        // SAFETY: `r_mat.data` has `n * n` finite `f64` elements (`lda = n`).
        unsafe {
            (self.dpotrf)(
                &raw const uplo,
                &raw const ni,
                r_mat.data.as_mut_ptr(),
                &raw const ni,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info)
            .into_result("dpotrf", "the leading minor is not positive definite")?;
        for c in 0..n {
            for r in c.saturating_add(1)..n {
                r_mat.set(r, c, 0.0);
            }
        }
        Ok(r_mat)
    }

    /// Computes unpivoted Householder `QR` factorization via `dgeqrf_`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`].
    ///
    /// # Errors
    /// Propagates empty, non-finite, or `LAPACK` failure [`RookError`].
    fn qr_compact(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        if mat.rows == 0 || mat.cols == 0 {
            return Err(RookError::Runtime {
                message: "'qr' requires non-empty matrix".to_owned(),
                span: None,
            });
        }
        mat.ensure_all_finite("qr")?;
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut qr_packed = mat.clone();
        let mut qraux = vec![0.0_f64; k];
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dgeqrf)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                qraux.as_mut_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgeqrf", "workspace query failed")?;
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, n.max(1));
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `qr_packed` (`m*n`), `qraux` (`k`), and `work` (`lw_len >= n`) match `(mi, ni)`.
        unsafe {
            (self.dgeqrf)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                qraux.as_mut_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dgeqrf", "QR factorization failed")?;
        let rank = count_qr_diagonal_rank(&qr_packed, k);
        let pivot = (1..=n)
            .map(|j| i32::try_from(j).unwrap_or(i32::MAX))
            .collect();
        Ok(CompactQr {
            rows: m,
            cols: n,
            rank,
            qr_packed,
            qraux,
            pivot,
        })
    }

    /// Computes column-pivoted Householder `QR` factorization via `dgeqp3_`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`CompactQr`] with `jpvt` `1`-based column pivots.
    ///
    /// # Errors
    /// Propagates empty, non-finite, or `LAPACK` failure [`RookError`].
    fn qr_pivoted(&self, mat: &DenseMatrix) -> RookResult<CompactQr> {
        if mat.rows == 0 || mat.cols == 0 {
            return Err(RookError::Runtime {
                message: "'qr' requires non-empty matrix".to_owned(),
                span: None,
            });
        }
        mat.ensure_all_finite("qr")?;
        let m = mat.rows;
        let n = mat.cols;
        let k = m.min(n);
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut qr_packed = mat.clone();
        let mut jpvt = vec![0_i32; n];
        let mut qraux = vec![0.0_f64; k];
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dgeqp3)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                jpvt.as_mut_ptr(),
                qraux.as_mut_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dgeqp3", "workspace query failed")?;
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, n.saturating_mul(3).saturating_add(1));
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `qr_packed` (`m*n`), `jpvt` (`n`), `qraux` (`k`), and `work` (`lw_len`) match `(mi, ni)`.
        unsafe {
            (self.dgeqp3)(
                &raw const mi,
                &raw const ni,
                qr_packed.data.as_mut_ptr(),
                &raw const mi,
                jpvt.as_mut_ptr(),
                qraux.as_mut_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dgeqp3", "pivoted QR factorization failed")?;
        let rank = count_qr_diagonal_rank(&qr_packed, k);
        Ok(CompactQr {
            rows: m,
            cols: n,
            rank,
            qr_packed,
            qraux,
            pivot: jpvt,
        })
    }

    /// Materializes thin `m x min(m, n)` orthogonal factor `Q` via `dorgqr_`.
    ///
    /// # Arguments
    /// * `compact` - Packed [`CompactQr`] factorization.
    ///
    /// # Returns
    /// Orthogonal `m x min(m, n)` [`DenseMatrix`].
    ///
    /// # Errors
    /// Propagates malformed `compact` or `LAPACK` failure [`RookError`].
    fn qr_materialize_q(&self, compact: &CompactQr) -> RookResult<DenseMatrix> {
        let m = compact.rows;
        let n = compact.cols;
        let k = m.min(n);
        if m == 0
            || n == 0
            || compact.qr_packed.rows != m
            || compact.qr_packed.cols != n
            || compact.qraux.len() < k
        {
            return Err(RookError::Runtime {
                message: "malformed QR object".to_owned(),
                span: None,
            });
        }
        let mi = i32::try_from(m).unwrap_or(i32::MAX);
        let ki = i32::try_from(k).unwrap_or(i32::MAX);
        let mut q_mat = DenseMatrix::zeros(m, k);
        for c in 0..k {
            for r in 0..m {
                q_mat.set(r, c, compact.qr_packed.get(r, c));
            }
        }
        let mut q_work = 0.0_f64;
        let lwork_q: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` workspace query writes only `q_work` and `info_q`.
        unsafe {
            (self.dorgqr)(
                &raw const mi,
                &raw const ki,
                &raw const ki,
                q_mat.data.as_mut_ptr(),
                &raw const mi,
                compact.qraux.as_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dorgqr", "workspace query failed")?;
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, k.max(1));
        let mut work = vec![0.0_f64; lw_len];
        let mut info: i32 = 0;
        // SAFETY: `q_mat` (`m * k`, `lda = m`), `qraux` (`>= k`), and `work` (`lw_len >= k`) match `(mi, ki)`.
        unsafe {
            (self.dorgqr)(
                &raw const mi,
                &raw const ki,
                &raw const ki,
                q_mat.data.as_mut_ptr(),
                &raw const mi,
                compact.qraux.as_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info).into_result("dorgqr", "orthogonal Q generation failed")?;
        Ok(q_mat)
    }

    /// Computes real symmetric eigendecomposition via divide-and-conquer `dsyevd_`.
    ///
    /// # Arguments
    /// * `mat` - Square symmetric `n x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`EigenSymmetric`] with descending `values` and orthonormal `vectors`.
    ///
    /// # Errors
    /// Propagates non-square, non-finite, or `dsyevd_` failure [`RookError`].
    fn eigen_symmetric(&self, mat: &DenseMatrix) -> RookResult<EigenSymmetric> {
        let n = mat.ensure_nonempty_square("eigen")?;
        mat.ensure_all_finite("eigen")?;
        let ni = i32::try_from(n).unwrap_or(i32::MAX);
        let mut sym = symmetrize_dense_matrix(mat);
        let job_v: i8 = 86;
        let uplo = TriangularPart::Upper.lapack_byte();
        let mut w_asc = vec![0.0_f64; n];
        let mut q_work = 0.0_f64;
        let mut int_query: i32 = 0;
        let lwork_q: i32 = -1;
        let int_flag_neg: i32 = -1;
        let mut info_q: i32 = 0;
        // SAFETY: `lwork = -1` and `liwork = -1` workspace query writes only `q_work`, `int_query`, and `info_q`.
        unsafe {
            (self.dsyevd)(
                &raw const job_v,
                &raw const uplo,
                &raw const ni,
                sym.data.as_mut_ptr(),
                &raw const ni,
                w_asc.as_mut_ptr(),
                &raw mut q_work,
                &raw const lwork_q,
                &raw mut int_query,
                &raw const int_flag_neg,
                &raw mut info_q,
            );
        }
        LapackInfo::from_raw(info_q).into_result("dsyevd", "workspace query failed")?;
        let min_lw = n
            .saturating_mul(n)
            .saturating_mul(2)
            .saturating_add(n.saturating_mul(6))
            .saturating_add(1);
        let (lw_len, lw_i32) = parse_lapack_lwork(q_work, min_lw);
        let int_floor = n.saturating_mul(5).saturating_add(3);
        let int_cap = int_query.max(i32::try_from(int_floor).unwrap_or(i32::MAX));
        let int_len = usize::try_from(int_cap).unwrap_or(int_floor);
        let mut work = vec![0.0_f64; lw_len];
        let mut iwork = vec![0_i32; int_len];
        let mut info: i32 = 0;
        // SAFETY: `sym.data` (`n*n`), `w_asc` (`n`), `work` (`lw_len`), and `iwork` (`int_len`) match `(ni, lw_i32, int_cap)`.
        unsafe {
            (self.dsyevd)(
                &raw const job_v,
                &raw const uplo,
                &raw const ni,
                sym.data.as_mut_ptr(),
                &raw const ni,
                w_asc.as_mut_ptr(),
                work.as_mut_ptr(),
                &raw const lw_i32,
                iwork.as_mut_ptr(),
                &raw const int_cap,
                &raw mut info,
            );
        }
        LapackInfo::from_raw(info)
            .into_result("dsyevd", "symmetric eigensolver failed to converge")?;
        Ok(reverse_ascending_eigen(&w_asc, &sym))
    }

    /// Computes thin Singular Value Decomposition via `dgesdd_` with automatic fallback to `dgesvd_`.
    ///
    /// # Arguments
    /// * `mat` - Non-empty `m x n` [`DenseMatrix`].
    ///
    /// # Returns
    /// [`SvdDecomposition`].
    ///
    /// # Errors
    /// Propagates empty, non-finite, or `dgesdd_`/`dgesvd_` failure [`RookError`].
    fn svd_thin(&self, mat: &DenseMatrix) -> RookResult<SvdDecomposition> {
        if mat.rows == 0 || mat.cols == 0 {
            return Err(RookError::Runtime {
                message: "'svd' requires non-empty matrix".to_owned(),
                span: None,
            });
        }
        mat.ensure_all_finite("svd")?;
        let (li, svd_out) = self.run_dgesdd_factorization(mat)?;
        if li.positive_code().is_some() {
            return self.svd_via_dgesvd(mat);
        }
        li.into_result("dgesdd", "SVD divide-and-conquer failed")?;
        Ok(svd_out)
    }
}
