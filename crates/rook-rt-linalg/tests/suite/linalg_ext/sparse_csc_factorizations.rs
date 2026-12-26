// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit tests for `CscMatrix<T>` (`dgCMatrix`/`lgCMatrix`), `SpGEMM`, `SparseCholesky`, `SparseLu`, and rank-deficient complex `QR`/`SVD`.

use core::ops::Sub;
use rook_core::{NA_REAL_BITS, RLogical};
use rook_error::{RookResult, ensure};
use rook_rt_linalg::linalg::{crossprod, matmul, qr_compact, qr_materialize_q, tcrossprod};
use rook_rt_linalg::{
    Complex64, ComplexMatrix, CscMatrix, DenseMatrix, SparseScalar, complex_matmul, complex_qr,
    complex_qr_coef, complex_svd, slice_add_f64, slice_bucket, slice_bucket_push, slice_get_copy,
    slice_set_copy, sparse_cholesky, sparse_lu, sparse_solve,
};

/// Checks exact bit-level or `< 1e-12` closeness between two finite `f64` scalars.
///
/// # Arguments
/// * `actual` - Computed scalar value.
/// * `expected` - Expected scalar value.
///
/// # Returns
/// `true` when `(actual - expected).abs() <= 1e-12`.
fn near_f64(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() <= 1e-12
}

/// Verifies `slice_*` bounds-safe helpers, `SparseScalar`, and `CscMatrix` invariant/constructor checks.
///
/// # Returns
/// `Ok(())` when all low-level slice and `CSC` validation invariants pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn sparse_slice_helpers_and_csc_invariants_cover_all_branches() -> RookResult<()> {
    let mut s_num = vec![1.0_f64, 2.0];
    ensure(
        near_f64(slice_get_copy(&s_num, 0, 9.0), 1.0),
        "inbounds get",
    )?;
    ensure(near_f64(slice_get_copy(&s_num, 9, 9.0), 9.0), "oob get")?;
    slice_set_copy(&mut s_num, 1, 5.0);
    slice_set_copy(&mut s_num, 9, 5.0);
    slice_add_f64(&mut s_num, 0, 3.0);
    slice_add_f64(&mut s_num, 9, 3.0);
    ensure(
        near_f64(slice_get_copy(&s_num, 0, 0.0), 4.0),
        "slice_add_f64",
    )?;
    let mut buckets: Vec<Vec<i32>> = vec![vec![1]];
    slice_bucket_push(&mut buckets, 0, 2);
    slice_bucket_push(&mut buckets, 9, 3);
    ensure(
        slice_bucket(&buckets, 0).len() == 2 && slice_bucket(&buckets, 9).is_empty(),
        "inbounds and oob bucket",
    )?;

    ensure(
        near_f64(f64::zero(), 0.0)
            && near_f64(f64::one(), 1.0)
            && RLogical::zero() == RLogical::False
            && RLogical::one() == RLogical::True
            && RLogical::Na.is_na_scalar()
            && !RLogical::Na.is_zero()
            && RLogical::Na.to_f64_numeric().to_bits() == NA_REAL_BITS,
        "SparseScalar trait methods on f64 and RLogical",
    )?;

    verify_csc_constructor_errors()
}

/// Verifies all `CscMatrix::new`, `zeros`, `diagonal`, `identity`, `from_triplets`, and `from_dense_col_major` error branches.
///
/// # Returns
/// `Ok(())` when all invalid `CSC` inputs return `Err`.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_csc_constructor_errors() -> RookResult<()> {
    ensure(
        CscMatrix::<f64>::new((usize::MAX, 0), vec![0], Vec::new(), Vec::new()).is_err()
            && CscMatrix::<f64>::new((0, usize::MAX), vec![0], Vec::new(), Vec::new()).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![0, 0], Vec::new(), Vec::new()).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![0, 1, 1], vec![0], Vec::new()).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![1, 1, 1], vec![0], vec![1.0]).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![0, 2, 1], vec![0], vec![1.0]).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![0, 0, 2], vec![0], vec![1.0]).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![0, 1, 1], vec![-1], vec![1.0]).is_err()
            && CscMatrix::<f64>::new((2, 2), vec![0, 1, 1], vec![2], vec![1.0]).is_err()
            && CscMatrix::<f64>::new((3, 1), vec![0, 2], vec![1, 1], vec![1.0, 2.0]).is_err(),
        "CscMatrix::new invariant rejections",
    )?;

    ensure(
        CscMatrix::<f64>::zeros(usize::MAX, 1).is_err()
            && CscMatrix::<f64>::zeros(1, usize::MAX).is_err()
            && CscMatrix::<f64>::diagonal(usize::MAX, &[1.0]).is_err()
            && CscMatrix::<f64>::diagonal(0, &[1.0, 2.0]).is_err()
            && CscMatrix::<f64>::diagonal(0, &[])?.nrow() == 0
            && CscMatrix::<f64>::diagonal(3, &[1.0, 2.0]).is_err()
            && CscMatrix::<f64>::identity(0)?.nnz_stored() == 0
            && CscMatrix::<f64>::identity(3)?.nnz_stored() == 3,
        "zeros, diagonal, and identity",
    )?;
    let d_sparse = CscMatrix::diagonal(3, &[2.0, 0.0, 5.0])?;
    ensure(
        d_sparse.nnz_stored() == 2 && d_sparse.ncol() == 3,
        "diag drops zero",
    )?;

    ensure(
        CscMatrix::<f64>::from_triplets((usize::MAX, 1), &[], &[], &[], true).is_err()
            && CscMatrix::<f64>::from_triplets((1, usize::MAX), &[], &[], &[], true).is_err()
            && CscMatrix::<f64>::from_triplets((2, 2), &[0], &[0, 1], &[1.0], true).is_err()
            && CscMatrix::<f64>::from_triplets((2, 2), &[0, 1], &[0, 1], &[1.0], true).is_err()
            && CscMatrix::<f64>::from_triplets((2, 2), &[2], &[0], &[1.0], true).is_err()
            && CscMatrix::<f64>::from_triplets((2, 2), &[0], &[2], &[1.0], true).is_err()
            && CscMatrix::<f64>::from_dense_col_major(usize::MAX, 2, &[]).is_err()
            && CscMatrix::<f64>::from_dense_col_major(2, 2, &[1.0]).is_err()
            && CscMatrix::<f64>::from_dense_col_major(usize::MAX, 0, &[]).is_err()
            && CscMatrix::<f64>::from_dense_col_major(0, usize::MAX, &[]).is_err(),
        "triplet and dense conversion error guards",
    )
}

/// Verifies triplet merging, `lgCMatrix` (`RLogical`), `nnzero`, `transpose`, `[`, and `[<-`.
///
/// # Returns
/// `Ok(())` when all triplet, logical, and submatrix/subassignment checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn sparse_triplets_logical_and_subassign_cover_all_branches() -> RookResult<()> {
    let trip = CscMatrix::from_triplets(
        (3, 2),
        &[2, 0, 0, 1, 1],
        &[0, 0, 0, 1, 1],
        &[4.0, 1.5, 2.5, 3.0, -3.0],
        true,
    )?;
    ensure(
        near_f64(trip.get(0, 0)?, 4.0)
            && near_f64(trip.get(1, 1)?, 0.0)
            && trip.nnz_stored() == 2
            && trip.get(9, 0).is_err()
            && trip.get(0, 9).is_err(),
        "triplet sum+drop and get oob",
    )?;
    let trip_keep = CscMatrix::from_triplets(
        (3, 1),
        &[0, 0, 1, 2],
        &[0, 0, 0, 0],
        &[1.0, -1.0, 0.0, 5.0],
        false,
    )?;
    ensure(
        trip_keep.nnz_stored() == 3
            && trip_keep.nnzero(Some(true)) == Some(1)
            && trip_keep.drop_explicit_zeros().nnz_stored() == 1
            && trip_keep.to_f64_csc().nnz_stored() == 1
            && trip_keep.get_submatrix(&[1, 2], &[0])?.nnz_stored() == 1,
        "explicit zeros retained and pruned",
    )?;

    let lgc_keep = CscMatrix::from_triplets(
        (2, 1),
        &[0, 1],
        &[0, 0],
        &[RLogical::False, RLogical::True],
        false,
    )?;
    ensure(
        lgc_keep.nnzero(Some(true)) == Some(1)
            && lgc_keep.drop_explicit_zeros().nnz_stored() == 1
            && lgc_keep.to_f64_csc().nnz_stored() == 1
            && lgc_keep.get_submatrix(&[0, 1], &[0])?.nnz_stored() == 1,
        "lgCMatrix explicit FALSE pruning",
    )?;

    let lgc = CscMatrix::from_triplets(
        (3, 2),
        &[0, 0, 1, 2],
        &[0, 0, 1, 1],
        &[
            RLogical::False,
            RLogical::True,
            RLogical::Na,
            RLogical::False,
        ],
        true,
    )?;
    let lgc_num = lgc.to_f64_csc();
    ensure(
        lgc.nnzero(Some(true)) == Some(2)
            && lgc.nnzero(Some(false)) == Some(1)
            && lgc.nnzero(None).is_none()
            && trip.nnzero(None) == Some(2)
            && near_f64(lgc_num.get(0, 0)?, 1.0)
            && lgc_num.get(1, 1)?.to_bits() == NA_REAL_BITS,
        "nnzero and lgCMatrix -> dgCMatrix",
    )?;

    verify_csc_submatrix_and_subassign(trip_keep)
}

/// Verifies `from_dense_matrix`, `transpose`, `get_submatrix`, and `set_submatrix` (`[<-`).
///
/// # Arguments
/// * `keep_csc` - `3 x 1` matrix containing explicit structural zeros.
///
/// # Returns
/// `Ok(())` when all submatrix and subassignment invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_csc_submatrix_and_subassign(mut keep_csc: CscMatrix<f64>) -> RookResult<()> {
    let dense_ref = DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 3.0, 4.0])?;
    let csc_dm = CscMatrix::from_dense_matrix(&dense_ref)?;
    ensure(
        csc_dm.to_dense_matrix() == dense_ref && csc_dm.transpose().transpose() == csc_dm,
        "dense roundtrip and t(t(A)) == A",
    )?;

    ensure(
        csc_dm.get_submatrix(&[9], &[0]).is_err() && csc_dm.get_submatrix(&[0], &[9]).is_err(),
        "get_submatrix oob",
    )?;
    let sub = csc_dm.get_submatrix(&[1, 0, 1], &[2, 0])?;
    ensure(
        sub.dim() == (3, 2)
            && near_f64(sub.get(0, 0)?, 4.0)
            && near_f64(sub.get(1, 1)?, 1.0)
            && near_f64(sub.get(2, 0)?, 4.0),
        "2D submatrix with permutation & duplicate",
    )?;

    keep_csc.set_submatrix(&[2], &[0], &[9.0])?;
    let mut gap_csc =
        CscMatrix::from_triplets((4, 3), &[0, 3, 2], &[0, 0, 2], &[3.0, 9.0, 4.0], true)?;
    gap_csc.set_submatrix(&[1], &[0], &[8.0])?;
    ensure(
        near_f64(gap_csc.get(0, 0)?, 3.0)
            && near_f64(gap_csc.get(1, 0)?, 8.0)
            && near_f64(gap_csc.get(3, 0)?, 9.0),
        "keep old_r before and after upd_r",
    )?;

    let mut target_csc = csc_dm;
    ensure(
        target_csc.set_submatrix(&[9], &[0], &[1.0]).is_err()
            && target_csc.set_submatrix(&[0], &[9], &[1.0]).is_err(),
        "set_submatrix oob",
    )?;
    target_csc.set_submatrix(&[], &[0], &[])?;
    ensure(
        target_csc
            .set_submatrix(&[0, 1], &[0, 1], &[1.0, 2.0])
            .is_err(),
        "set len err",
    )?;
    target_csc.set_entry(0, 0, 0.0)?;
    target_csc.set_entry(1, 0, 7.0)?;
    target_csc.set_submatrix(&[0, 0, 1], &[2], &[8.0, 9.0, 5.0])?;
    target_csc.set_submatrix(&[0, 1], &[1], &[6.0])?;
    ensure(
        near_f64(target_csc.get(0, 0)?, 0.0)
            && near_f64(target_csc.get(1, 0)?, 7.0)
            && near_f64(target_csc.get(0, 2)?, 9.0)
            && near_f64(target_csc.get(0, 1)?, 6.0),
        "set_submatrix invariants",
    )?;
    let _ = CscMatrix::new(target_csc.dim, target_csc.p, target_csc.i, target_csc.x)?;
    Ok(())
}

/// Verifies `col_sums`, `row_sums`, `matmul_dense_rhs`, `matmul_dense_lhs`, `spgemm`, `crossprod`, and `tcrossprod`.
///
/// # Returns
/// `Ok(())` when all reductions, sparse-dense, and `SpGEMM` `NA` propagation checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn sparse_spmm_spgemm_and_reductions_cover_all_branches() -> RookResult<()> {
    let dense_ref = DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 3.0, 4.0])?;
    let csc_dm = CscMatrix::from_dense_matrix(&dense_ref)?;
    let na = f64::from_bits(NA_REAL_BITS);
    let csc_na = CscMatrix::from_triplets((2, 2), &[0, 1], &[0, 1], &[2.0, na], true)?;
    ensure(
        csc_na.nnzero(Some(true)) == Some(2)
            && csc_na.nnzero(Some(false)) == Some(1)
            && csc_na.nnzero(None).is_none()
            && csc_na.col_sums(true) == vec![2.0, 0.0]
            && slice_get_copy(&csc_na.col_sums(false), 1, 0.0).to_bits() == NA_REAL_BITS
            && csc_na.row_sums(true) == vec![2.0, 0.0]
            && slice_get_copy(&csc_na.row_sums(false), 1, 0.0).to_bits() == NA_REAL_BITS,
        "f64 nnzero, colSums, and rowSums",
    )?;

    ensure(
        csc_dm.matmul_dense_rhs(&DenseMatrix::zeros(2, 2)).is_err()
            && csc_dm.matmul_dense_lhs(&DenseMatrix::zeros(2, 3)).is_err()
            && csc_dm.spgemm(&CscMatrix::zeros(2, 2)?).is_err(),
        "sp*dense, dense*sp, and sp*sp conformability guards",
    )?;

    let rhs_d = DenseMatrix::new(3, 2, vec![1.0, 2.0, 3.0, 0.0, 4.0, 5.0])?;
    let sp_d = csc_dm.matmul_dense_rhs(&rhs_d)?;
    let sp_d_ref = matmul(&dense_ref, &rhs_d)?;
    let lhs_d = DenseMatrix::new(2, 2, vec![3.0, -1.0, 2.0, 5.0])?;
    let d_sp = csc_dm.matmul_dense_lhs(&lhs_d)?;
    let d_sp_ref = matmul(&lhs_d, &dense_ref)?;
    ensure(
        sp_d == sp_d_ref && d_sp == d_sp_ref,
        "sparse %*% dense and dense %*% sparse parity",
    )?;

    verify_sparse_na_matmul_and_crossprod(&dense_ref, &csc_dm, &csc_na, &rhs_d, &sp_d_ref)
}

/// Verifies `NA_real_` propagation in `SpMM` / `SpGEMM` and sparse `crossprod` / `tcrossprod`.
///
/// # Arguments
/// * `dense_ref` - Dense `2 x 3` reference matrix.
/// * `csc_dm` - Sparse `2 x 3` matrix matching `dense_ref`.
/// * `csc_na` - Sparse `2 x 2` matrix containing `NA_real_`.
/// * `rhs_d` - Dense `3 x 2` right-hand side matrix.
/// * `sp_d_ref` - Reference product `dense_ref %*% rhs_d`.
///
/// # Returns
/// `Ok(())` when all `NA` propagation and crossprod identities hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_sparse_na_matmul_and_crossprod(
    dense_ref: &DenseMatrix,
    csc_dm: &CscMatrix<f64>,
    csc_na: &CscMatrix<f64>,
    rhs_d: &DenseMatrix,
    sp_d_ref: &DenseMatrix,
) -> RookResult<()> {
    let na = f64::from_bits(NA_REAL_BITS);
    let d_with_zero_and_na = DenseMatrix::new(2, 2, vec![0.0, 0.0, na, 1.0])?;
    let prod_na_rhs = csc_na.matmul_dense_rhs(&d_with_zero_and_na)?;
    let prod_na_lhs = csc_na.matmul_dense_lhs(&d_with_zero_and_na)?;
    let prod_fin_lhs_na_sp = csc_na.matmul_dense_lhs(&DenseMatrix::identity(2))?;
    ensure(
        prod_na_rhs.get(1, 0).to_bits() == NA_REAL_BITS
            && prod_na_rhs.get(0, 1).to_bits() == NA_REAL_BITS
            && prod_na_lhs.get(0, 0).to_bits() == NA_REAL_BITS
            && prod_fin_lhs_na_sp.get(1, 1).to_bits() == NA_REAL_BITS,
        "NA propagation in sparse-dense multiplies",
    )?;

    let sp_rhs = CscMatrix::from_dense_matrix(rhs_d)?;
    let sp_prod = csc_dm.spgemm(&sp_rhs)?;
    ensure(sp_prod.to_dense_matrix() == *sp_d_ref, "SpGEMM parity")?;
    let sp_na_prod = csc_na.spgemm(&CscMatrix::from_triplets(
        (2, 2),
        &[0, 1],
        &[0, 1],
        &[1.0, na],
        true,
    )?)?;
    let sp_na_lhs_prod = csc_na.spgemm(&CscMatrix::identity(2)?)?;
    let csc_na_then_fin = CscMatrix::from_triplets((1, 2), &[0, 0], &[0, 1], &[na, 3.0], true)?;
    let rhs_two_ones = DenseMatrix::new(2, 1, vec![1.0, 2.0])?;
    let rhs_two_na_same_col = CscMatrix::from_triplets((2, 1), &[0, 1], &[0, 0], &[na, na], true)?;
    ensure(
        sp_na_prod.get(0, 1)?.is_nan()
            && sp_na_lhs_prod.get(1, 1)?.is_nan()
            && csc_na_then_fin
                .matmul_dense_rhs(&rhs_two_ones)?
                .get(0, 0)
                .to_bits()
                == NA_REAL_BITS
            && csc_dm
                .get_submatrix(&[0, 1], &[0, 1])?
                .spgemm(&rhs_two_na_same_col)?
                .get(0, 0)?
                .is_nan(),
        "SpGEMM and SpMM multi-NA branches",
    )?;

    let cross_self = csc_dm.crossprod(None)?;
    let cross_pair = csc_dm.crossprod(Some(csc_dm))?;
    let tcross_self = csc_dm.tcrossprod(None)?;
    ensure(
        cross_self.to_dense_matrix() == crossprod(dense_ref, dense_ref)?
            && cross_pair == cross_self
            && tcross_self.to_dense_matrix() == tcrossprod(dense_ref, dense_ref)?
            && csc_dm.tcrossprod(Some(csc_dm))? == tcross_self,
        "sparse crossprod and tcrossprod",
    )
}

/// Verifies `is_symmetric_finite`, `sparse_cholesky`, `sparse_lu`, and `sparse_solve`.
///
/// # Returns
/// `Ok(())` when all sparse factorizations and linear solvers pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn sparse_cholesky_lu_and_solve_cover_all_branches() -> RookResult<()> {
    let dense_ref = DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 3.0, 4.0])?;
    let csc_dm = CscMatrix::from_dense_matrix(&dense_ref)?;
    let na = f64::from_bits(NA_REAL_BITS);
    let csc_na = CscMatrix::from_triplets((2, 2), &[0, 1], &[0, 1], &[2.0, na], true)?;
    let upper_asym = CscMatrix::from_triplets((2, 2), &[0, 1], &[1, 1], &[1.0, 2.0], true)?;
    let lower_asym = CscMatrix::from_triplets((2, 2), &[1, 1], &[0, 1], &[1.0, 2.0], true)?;
    let unequal_asym = CscMatrix::from_triplets((2, 2), &[0, 1], &[1, 0], &[1.0, 3.0], true)?;
    let col0_asym = CscMatrix::from_triplets((2, 2), &[1], &[0], &[1.0], true)?;
    ensure(
        !csc_dm.is_symmetric_finite(1e-12)
            && !csc_na.is_symmetric_finite(1e-12)
            && !upper_asym.is_symmetric_finite(1e-12)
            && !lower_asym.is_symmetric_finite(1e-12)
            && !unequal_asym.is_symmetric_finite(1e-12)
            && !col0_asym.is_symmetric_finite(1e-12),
        "is_symmetric_finite rejections",
    )?;

    let cancel_spd =
        CscMatrix::from_dense_col_major(3, 3, &[1.0, 1.0, 1.0, 1.0, 2.0, 1.0, 1.0, 1.0, 3.0])?;
    let _ = sparse_cholesky(&cancel_spd)?;
    let _ = sparse_lu(&cancel_spd)?;
    let dense4_spd = CscMatrix::from_dense_col_major(
        4,
        4,
        &[
            2.0, 1.0, 1.0, 1.0, 1.0, 3.0, 1.0, 1.0, 1.0, 1.0, 4.0, 1.0, 1.0, 1.0, 1.0, 5.0,
        ],
    )?;
    let _ = sparse_lu(&dense4_spd)?;

    let indef = CscMatrix::diagonal(2, &[2.0, -1.0])?;
    ensure(
        sparse_cholesky(&csc_dm).is_err()
            && sparse_cholesky(&upper_asym).is_err()
            && sparse_cholesky(&indef).is_err()
            && sparse_solve(
                &CscMatrix::from_triplets((2, 2), &[0], &[1], &[1.0], true)?,
                None,
            )
            .is_err(),
        "sparse_cholesky and singular sparse_solve errors",
    )?;

    verify_arrowhead_cholesky_and_pivoted_lu(&csc_dm, &csc_na, &indef)
}

/// Verifies elimination-tree fill-in `sparse_cholesky` and Gilbert-Peierls pivoted `sparse_lu`.
///
/// # Arguments
/// * `csc_dm` - Rectangular `2 x 3` sparse matrix for non-square error checks.
/// * `csc_na` - `2 x 2` sparse matrix containing `NA_real_`.
/// * `indef` - Indefinite symmetric `2 x 2` sparse matrix.
///
/// # Returns
/// `Ok(())` when `L * L^T == A` and `A * X == B` hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_arrowhead_cholesky_and_pivoted_lu(
    csc_dm: &CscMatrix<f64>,
    csc_na: &CscMatrix<f64>,
    indef: &CscMatrix<f64>,
) -> RookResult<()> {
    let mut rows_spd = Vec::new();
    let mut cols_spd = Vec::new();
    let mut vals_spd = Vec::new();
    for idx in 0..6_usize {
        rows_spd.push(idx);
        cols_spd.push(idx);
        vals_spd.push(10.0);
        if idx > 0 {
            let prev = idx.saturating_sub(1);
            rows_spd.extend_from_slice(&[0, idx, prev, idx]);
            cols_spd.extend_from_slice(&[idx, 0, idx, prev]);
            vals_spd.extend_from_slice(&[1.0, 1.0, -1.5, -1.5]);
        }
    }
    let arrow_spd = CscMatrix::from_triplets((6, 6), &rows_spd, &cols_spd, &vals_spd, true)?;
    let chol_f = sparse_cholesky(&arrow_spd)?;
    let l_lt = chol_f.factor_l().tcrossprod(None)?;
    for idx in 0..36 {
        let diff = (slice_get_copy(&l_lt.to_dense_col_major(), idx, 0.0)
            - slice_get_copy(&arrow_spd.to_dense_col_major(), idx, 0.0))
        .abs();
        ensure(diff < 1e-11, "sparse L * L^T == A with fill-in")?;
    }
    ensure(
        chol_f.solve_dense(&DenseMatrix::zeros(2, 1)).is_err(),
        "chol solve mismatch",
    )?;
    let rhs6 = DenseMatrix::new(
        6,
        2,
        vec![
            1.0, -2.0, 3.0, 0.5, 4.0, -1.0, 2.0, 1.0, 0.0, -3.0, 2.5, 1.5,
        ],
    )?;
    let sol_chol = sparse_solve(&arrow_spd, Some(&rhs6))?;
    let resid_chol = arrow_spd.matmul_dense_rhs(&sol_chol)?;
    for idx in 0..12 {
        ensure(
            (slice_get_copy(&resid_chol.data, idx, 0.0) - slice_get_copy(&rhs6.data, idx, 0.0))
                .abs()
                < 1e-11,
            "sparse SPD solve A * X == B",
        )?;
    }

    ensure(
        sparse_lu(&CscMatrix::zeros(0, 0)?)?.perm.is_empty()
            && sparse_lu(csc_dm).is_err()
            && sparse_lu(csc_na).is_err()
            && sparse_lu(&CscMatrix::zeros(3, 3)?).is_err(),
        "sparse_lu 0x0 and error guards",
    )?;

    let sol_indef = sparse_solve(indef, None)?;
    ensure(
        (sol_indef.get(0, 0) - 0.5).abs() < 1e-12 && (sol_indef.get(1, 1) - -1.0).abs() < 1e-12,
        "indefinite sparse_solve fallback",
    )?;

    let gen_a = CscMatrix::from_dense_col_major(
        4,
        4,
        &[
            0.0, 2.0, 1.0, 0.5, 3.0, 1.0, 0.0, -1.0, 1.0, -2.0, 4.0, 1.0, 0.5, 0.0, 2.0, 5.0,
        ],
    )?;
    let lu_f = sparse_lu(&gen_a)?;
    ensure(
        lu_f.solve_dense(&DenseMatrix::zeros(2, 1)).is_err(),
        "lu solve mismatch",
    )?;
    let rhs4 = DenseMatrix::new(4, 1, vec![4.0, -1.0, 7.0, 3.0])?;
    let sol_lu = sparse_solve(&gen_a, Some(&rhs4))?;
    let check_lu = gen_a.matmul_dense_rhs(&sol_lu)?;
    for row in 0..4 {
        ensure(
            (check_lu.get(row, 0) - rhs4.get(row, 0)).abs() < 1e-11,
            "general sparse LU solve A * x == b",
        )?;
    }
    let qrc = qr_compact(&rhs4)?;
    let qmat = qr_materialize_q(&qrc)?;
    ensure(
        sparse_solve(csc_dm, None).is_err()
            && sparse_solve(&gen_a, Some(&DenseMatrix::zeros(2, 1))).is_err()
            && qmat.rows == 4
            && qmat.cols == 1,
        "sparse_solve guards and qr_compact/qr_materialize_q parity",
    )
}

/// Verifies rank-deficient / collinear complex `QR` and tall/wide/zero complex `SVD`.
///
/// # Returns
/// `Ok(())` when all rank-deficient `QR` and `SVD` reconstructions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn complex_rank_deficient_qr_and_svd_cover_all_branches() -> RookResult<()> {
    let rank_def_c = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(2.0, 1.0),
            Complex64::new(0.0, -1.0),
            Complex64::new(2.0, 0.0),
            Complex64::new(4.0, 2.0),
            Complex64::new(0.0, -2.0),
        ],
    )?;
    let qrf_def = complex_qr(&rank_def_c, 1e-7, false)?;
    ensure(qrf_def.rank == 1, "complex rank 1")?;
    let collin_before_indep = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::ONE,
            Complex64::new(2.0, 0.0),
            Complex64::new(3.0, 0.0),
            Complex64::new(2.0, 0.0),
            Complex64::new(4.0, 0.0),
            Complex64::new(6.0, 0.0),
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::ONE,
        ],
    )?;
    ensure(
        complex_qr(&collin_before_indep, 1e-7, false)?.rank == 2
            && complex_qr(&ComplexMatrix::new(1, 1, vec![Complex64::I])?, 1e-7, false)?.rank == 1,
        "collin rotated and 1x1 pure imag QR",
    )?;
    let coef_def = complex_qr_coef(&qrf_def, &ComplexMatrix::identity(3))?;
    let qrf_zero = complex_qr(&ComplexMatrix::zeros(2, 2), 1e-7, true)?;
    let coef_zero = complex_qr_coef(&qrf_zero, &ComplexMatrix::identity(2))?;
    ensure(
        coef_def.data.iter().any(|z| !z.is_finite())
            && qrf_zero.rank == 0
            && coef_zero.data.iter().all(|z| !z.is_finite()),
        "rank-def and zero QR NaN coef",
    )?;

    ensure(
        complex_svd(&ComplexMatrix::zeros(0, 2))?.d.is_empty(),
        "0x2 svd",
    )?;
    let tall = ComplexMatrix::new(
        3,
        2,
        vec![
            Complex64::ZERO,
            Complex64::new(0.0, 3.0),
            Complex64::new(4.0, 0.0),
            Complex64::new(1.0, 1.0),
            Complex64::new(2.0, -1.0),
            Complex64::new(0.5, 0.5),
        ],
    )?;
    let sv_tall = complex_svd(&tall)?;
    let mut u_scaled = sv_tall.u.clone();
    for col in 0..sv_tall.d.len() {
        let sc = slice_get_copy(&sv_tall.d, col, 0.0);
        for row in 0..u_scaled.rows {
            u_scaled.set(row, col, u_scaled.get(row, col).scale(sc));
        }
    }
    let rec_tall = complex_matmul(&u_scaled, &sv_tall.v.adjoint())?;
    let max_diff = rec_tall
        .data
        .iter()
        .zip(&tall.data)
        .fold(0.0_f64, |acc, (lhs, rhs)| acc.max(lhs.sub(*rhs).abs()));
    ensure(
        max_diff < 1e-10
            && complex_svd(&tall.transpose())?.d.len() == 2
            && complex_svd(&ComplexMatrix::zeros(2, 2))?.u.get(0, 0) == Complex64::ONE,
        "tall, wide, and zero SVD",
    )
}
