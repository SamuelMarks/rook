// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Dense `BLAS`, `ExternalCblasProvider`, `clean_room_tiled_dgemm_finite`, and decomposition tests.

use rook_core::RDouble;
use rook_error::{RookResult, ensure};
use rook_rt_linalg::linalg::{
    backsolve, chol, crossprod, det, eigen_symmetric, invert, matmul, matmul_conformable, qr,
    solve, svd, tcrossprod,
};
use rook_rt_linalg::{DenseMatrix, ExternalCblasProvider, clean_room_tiled_dgemm_finite};

/// Verifies `Accelerate` `BLAS` `matmul`/`crossprod`/`tcrossprod` and `solve`/`chol`/`qr`/`eigen`/`svd`.
///
/// # Returns
/// `Ok(())` when all linear algebra routines and decompositions pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn linalg_accelerate_blas_and_decompositions_are_accurate() -> RookResult<()> {
    verify_linalg_solvers_and_matmul()?;
    verify_tiled_dgemm_and_external_cblas()?;
    verify_linalg_decompositions()
}

/// Tests `DenseMatrix`, `matmul`, `crossprod`, `tcrossprod`, `solve`, `invert`, `det`, and `backsolve`.
///
/// # Returns
/// `Ok(())` when all `BLAS` and linear solver operations pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_linalg_solvers_and_matmul() -> RookResult<()> {
    ensure(
        DenseMatrix::new(usize::MAX, 2, vec![]).is_err(),
        "dim mul overflow",
    )?;
    ensure(DenseMatrix::new(2, 2, vec![1.0]).is_err(), "len mismatch")?;

    let mut mat_a = DenseMatrix::new(2, 2, vec![4.0, 1.0, 2.0, 3.0])?;
    mat_a.set(99, 99, 1.0);
    let rhs_b = DenseMatrix::new(2, 1, vec![9.0, 7.0])?;
    let sol_x = solve(&mat_a, &rhs_b)?;
    let prod_ax = matmul(&mat_a, &sol_x)?;
    let conf_ax = matmul_conformable(&mat_a, &sol_x);
    ensure(
        (prod_ax.get(0, 0) - 9.0).abs() < 1e-12
            && (prod_ax.get(1, 0) - 7.0).abs() < 1e-12
            && conf_ax == prod_ax,
        "solve Ax=b",
    )?;

    let a_inv = invert(&mat_a)?;
    let id_prod = matmul(&a_inv, &mat_a)?;
    ensure(
        (id_prod.get(0, 0) - 1.0).abs() < 1e-12 && id_prod.get(0, 1).abs() < 1e-12,
        "invert",
    )?;
    ensure((det(&mat_a)? - 10.0).abs() < 1e-12, "det == 10")?;

    let swap_m = DenseMatrix::new(2, 2, vec![0.0, 2.0, 1.0, 3.0])?;
    ensure(
        (det(&swap_m)? - (-2.0)).abs() < 1e-12,
        "det with pivot swap",
    )?;

    let sing = DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?;
    ensure(
        det(&sing)?.abs() < 1e-12 && solve(&sing, &rhs_b).is_err(),
        "singular",
    )?;
    ensure(
        solve(&mat_a, &DenseMatrix::zeros(3, 1)).is_err(),
        "solve non-conformable",
    )?;
    ensure(
        solve(&DenseMatrix::zeros(2, 3), &rhs_b).is_err(),
        "solve non-square",
    )?;
    ensure(
        invert(&DenseMatrix::zeros(2, 3)).is_err(),
        "invert non-square",
    )?;
    ensure(det(&DenseMatrix::zeros(0, 0)).is_err(), "0x0 det")?;
    ensure(det(&DenseMatrix::zeros(2, 3)).is_err(), "non-square det")?;

    verify_backsolve_and_na_matmul(&mat_a, &rhs_b)
}

/// Tests `backsolve`, empty/non-conformable matrix multiplies, and `NA_real_`-preserving `matmul`.
///
/// # Arguments
/// * `mat_a` - Reference `2 x 2` finite matrix.
/// * `rhs_b` - Reference `2 x 1` right-hand side vector.
///
/// # Returns
/// `Ok(())` when all `backsolve` and `NA_real_` checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_backsolve_and_na_matmul(mat_a: &DenseMatrix, rhs_b: &DenseMatrix) -> RookResult<()> {
    let upper = DenseMatrix::new(2, 2, vec![2.0, 0.0, 3.0, 4.0])?;
    let bs_out = backsolve(&upper, &[11.0, 8.0])?;
    ensure(
        bs_out.first().is_some_and(|&val| (val - 2.5).abs() < 1e-12),
        "backsolve",
    )?;
    ensure(
        backsolve(&DenseMatrix::zeros(2, 3), &[1.0, 2.0]).is_err(),
        "backsolve non-square",
    )?;
    ensure(backsolve(&upper, &[1.0]).is_err(), "backsolve dim err")?;
    ensure(
        backsolve(&DenseMatrix::zeros(2, 2), &[1.0, 1.0]).is_err(),
        "backsolve singular",
    )?;

    let cross_p = crossprod(mat_a, mat_a)?;
    let tcross_p = tcrossprod(mat_a, mat_a)?;
    ensure(
        cross_p.rows == 2 && tcross_p.rows == 2,
        "crossprod/tcrossprod",
    )?;
    ensure(
        matmul(&DenseMatrix::zeros(0, 2), &DenseMatrix::zeros(2, 2))?.rows == 0,
        "empty matmul",
    )?;
    ensure(
        crossprod(&DenseMatrix::zeros(2, 0), &DenseMatrix::zeros(2, 2))?.rows == 0,
        "empty cp",
    )?;
    ensure(
        tcrossprod(&DenseMatrix::zeros(0, 2), &DenseMatrix::zeros(2, 2))?.rows == 0,
        "empty tcp",
    )?;
    ensure(
        matmul(mat_a, &DenseMatrix::zeros(3, 1)).is_err(),
        "bad matmul",
    )?;
    ensure(
        crossprod(mat_a, &DenseMatrix::zeros(3, 1)).is_err(),
        "bad cp",
    )?;
    ensure(
        tcrossprod(mat_a, &DenseMatrix::zeros(1, 3)).is_err(),
        "bad tcp",
    )?;

    let na_f = RDouble::NA.to_f64();
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, na_f, 0.0, 1.0])?;
    let prod_na = matmul(&na_mat, mat_a)?;
    let _ = crossprod(&na_mat, mat_a)?;
    let _ = tcrossprod(&na_mat, mat_a)?;
    ensure(
        RDouble::from_raw_bits(prod_na.get(1, 0).to_bits()).is_na_real(),
        "NA_real_ preserved in matmul!",
    )?;
    ensure(det(&na_mat).is_err(), "det NA err")?;
    ensure(solve(&na_mat, rhs_b).is_err(), "solve coef NA err")?;
    ensure(
        solve(mat_a, &DenseMatrix::new(2, 1, vec![na_f, 1.0])?).is_err(),
        "solve rhs NA err",
    )?;
    ensure(backsolve(&na_mat, &[1.0, 1.0]).is_err(), "backsolve NA err")
}

/// Tests `clean_room_tiled_dgemm_finite` across multi-block/prime/skinny shapes and `ExternalCblasProvider`.
///
/// # Returns
/// `Ok(())` when all tiled `DGEMM` and external `CBLAS` provider checks pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_tiled_dgemm_and_external_cblas() -> RookResult<()> {
    for (m_rows, k_dim, n_cols) in [(99_usize, 259_usize, 131_usize), (37, 53, 29), (1, 64, 1)] {
        let lhs_big = DenseMatrix::new(
            m_rows,
            k_dim,
            (0..m_rows.saturating_mul(k_dim))
                .map(|idx| {
                    f64::from(u16::try_from(idx.checked_rem(17).unwrap_or(0)).unwrap_or(0))
                        .mul_add(0.25, -1.5)
                })
                .collect(),
        )?;
        let rhs_big = DenseMatrix::new(
            k_dim,
            n_cols,
            (0..k_dim.saturating_mul(n_cols))
                .map(|idx| {
                    f64::from(u16::try_from(idx.checked_rem(13).unwrap_or(0)).unwrap_or(0))
                        .mul_add(0.5, -2.0)
                })
                .collect(),
        )?;
        let ref_nn = matmul(&lhs_big, &rhs_big)?;
        let prod_direct = clean_room_tiled_dgemm_finite(&lhs_big, false, &rhs_big, false);
        let prod_left_tr =
            clean_room_tiled_dgemm_finite(&lhs_big.transpose(), true, &rhs_big, false);
        let prod_right_tr =
            clean_room_tiled_dgemm_finite(&lhs_big, false, &rhs_big.transpose(), true);
        let prod_both_tr =
            clean_room_tiled_dgemm_finite(&lhs_big.transpose(), true, &rhs_big.transpose(), true);
        for (r_chk, c_chk) in [
            (0, 0),
            (m_rows / 2, n_cols / 2),
            (m_rows.saturating_sub(1), n_cols.saturating_sub(1)),
        ] {
            let exp = ref_nn.get(r_chk, c_chk);
            ensure(
                (prod_direct.get(r_chk, c_chk) - exp).abs() < 1e-9
                    && (prod_left_tr.get(r_chk, c_chk) - exp).abs() < 1e-9
                    && (prod_right_tr.get(r_chk, c_chk) - exp).abs() < 1e-9
                    && (prod_both_tr.get(r_chk, c_chk) - exp).abs() < 1e-9,
                "clean_room_tiled_dgemm_finite matches reference across all transpose & remainder tiles",
            )?;
        }
    }

    let mat_a = DenseMatrix::new(2, 2, vec![4.0, 1.0, 2.0, 3.0])?;
    let ext_blas = ExternalCblasProvider::new(mock_cblas_dgemm_entry);
    let ext_direct = ext_blas.gemm_finite(&mat_a, false, &mat_a, false);
    let ext_both_t = ext_blas.gemm_finite(&mat_a, true, &mat_a, true);
    ensure(
        ext_direct.rows == 2 && ext_both_t.cols == 2 && (ext_direct.get(0, 0) - 18.0).abs() < 1e-12,
        "ExternalCblasProvider gemm_finite",
    )
}

/// Pure-Rust `extern "C"` `cblas_dgemm` test shim exercising [`ExternalCblasProvider`].
///
/// # Arguments
/// * `_order` - `CBLAS` storage order (`102`).
/// * `trans_a` - `112` when `A` is transposed, `111` otherwise.
/// * `trans_b` - `112` when `B` is transposed, `111` otherwise.
/// * `rows_m` - Output row count.
/// * `cols_n` - Output column count.
/// * `inner_k` - Shared inner dimension.
/// * `alpha` - Product scalar multiplier.
/// * `lhs_ptr` - Column-major `A` buffer pointer.
/// * `lda` - Leading dimension of `A`.
/// * `rhs_ptr` - Column-major `B` buffer pointer.
/// * `ldb` - Leading dimension of `B`.
/// * `beta` - Accumulator scalar multiplier.
/// * `out_ptr` - Column-major output `C` buffer pointer.
/// * `ldc` - Leading dimension of `C`.
///
/// # Safety
/// Caller guarantees `lhs_ptr`, `rhs_ptr`, and `out_ptr` reference valid column-major buffers.
unsafe extern "C" fn mock_cblas_dgemm_entry(
    _order: i32,
    trans_a: i32,
    trans_b: i32,
    rows_m: i32,
    cols_n: i32,
    inner_k: i32,
    alpha: f64,
    lhs_ptr: *const f64,
    lda: i32,
    rhs_ptr: *const f64,
    ldb: i32,
    beta: f64,
    out_ptr: *mut f64,
    ldc: i32,
) {
    let row_cnt = usize::try_from(rows_m).unwrap_or(0);
    let col_cnt = usize::try_from(cols_n).unwrap_or(0);
    let shared_cnt = usize::try_from(inner_k).unwrap_or(0);
    let stride_lhs = usize::try_from(lda).unwrap_or(1);
    let stride_rhs = usize::try_from(ldb).unwrap_or(1);
    let stride_out = usize::try_from(ldc).unwrap_or(1);
    for col in 0..col_cnt {
        for row in 0..row_cnt {
            let mut sum = 0.0_f64;
            for step in 0..shared_cnt {
                let lhs_off = if trans_a == 112 {
                    row.saturating_mul(stride_lhs).saturating_add(step)
                } else {
                    step.saturating_mul(stride_lhs).saturating_add(row)
                };
                let rhs_off = if trans_b == 112 {
                    step.saturating_mul(stride_rhs).saturating_add(col)
                } else {
                    col.saturating_mul(stride_rhs).saturating_add(step)
                };
                // SAFETY: `lhs_off` lies within caller-validated `A` extent.
                let av = unsafe { *lhs_ptr.add(lhs_off) };
                // SAFETY: `rhs_off` lies within caller-validated `B` extent.
                let bv = unsafe { *rhs_ptr.add(rhs_off) };
                sum = av.mul_add(bv, sum);
            }
            let out_off = col.saturating_mul(stride_out).saturating_add(row);
            // SAFETY: `out_off` lies within caller-validated mutable `C` extent.
            unsafe {
                let prev = *out_ptr.add(out_off);
                *out_ptr.add(out_off) = alpha.mul_add(sum, beta * prev);
            }
        }
    }
}

/// Tests `chol`, `qr`, `eigen_symmetric`, and `svd` matrix decompositions and error paths.
///
/// # Returns
/// `Ok(())` when all matrix factorizations reconstruct accurately.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_linalg_decompositions() -> RookResult<()> {
    let na_mat = DenseMatrix::new(2, 2, vec![1.0, RDouble::NA.to_f64(), 0.0, 1.0])?;
    ensure(chol(&DenseMatrix::zeros(2, 3)).is_err(), "chol non-square")?;
    ensure(chol(&na_mat).is_err(), "chol NA err")?;
    ensure(
        qr(&DenseMatrix::zeros(2, 0)).is_err() && qr(&na_mat).is_err(),
        "qr 2x0 & NA err",
    )?;
    ensure(
        eigen_symmetric(&DenseMatrix::zeros(2, 3)).is_err(),
        "eigen non-square",
    )?;
    ensure(svd(&DenseMatrix::zeros(2, 0)).is_err(), "svd 2x0 err")?;

    let spd = DenseMatrix::new(2, 2, vec![4.0, 2.0, 2.0, 5.0])?;
    let r_ch = chol(&spd)?;
    let recon_ch = crossprod(&r_ch, &r_ch)?;
    ensure(
        (recon_ch.get(0, 0) - 4.0).abs() < 1e-12 && (recon_ch.get(1, 1) - 5.0).abs() < 1e-12,
        "chol",
    )?;
    ensure(
        chol(&DenseMatrix::new(2, 2, vec![-1.0, 0.0, 0.0, 1.0])?).is_err(),
        "non-PD chol err",
    )?;

    ensure(qr(&DenseMatrix::zeros(0, 2)).is_err(), "empty qr err")?;
    let tall = DenseMatrix::new(3, 2, vec![1.0, 2.0, 2.0, -1.0, 0.0, 2.0])?;
    let qf = qr(&tall)?;
    let recon_qr = matmul(&qf.q, &qf.r)?;
    ensure(
        qf.rank == 2 && (recon_qr.get(0, 0) - 1.0).abs() < 1e-12,
        "QR tall",
    )?;
    let zero_col = DenseMatrix::new(2, 2, vec![0.0, 0.0, 0.0, 3.0])?;
    ensure(qr(&zero_col)?.rank <= 1, "QR zero column")?;
    let e1_col = DenseMatrix::new(2, 2, vec![-2.0, 0.0, 1.0, 3.0])?;
    ensure(qr(&e1_col)?.rank == 2, "QR x0 < 0 branch")?;

    let sym3_sparse = DenseMatrix::new(3, 3, vec![4.0, 0.0, 1.0, 0.0, 3.0, 0.0, 1.0, 0.0, 2.0])?;
    let _ = eigen_symmetric(&sym3_sparse)?;
    let sym3 = DenseMatrix::new(3, 3, vec![6.0, 2.0, -1.0, 2.0, 3.0, 1.0, -1.0, 1.0, 5.0])?;
    let eg = eigen_symmetric(&sym3)?;
    let mut diag_e = DenseMatrix::zeros(3, 3);
    for (idx, &ev) in eg.values.iter().enumerate() {
        diag_e.set(idx, idx, ev);
    }
    let recon_eg = matmul(&matmul(&eg.vectors, &diag_e)?, &eg.vectors.transpose())?;
    ensure((recon_eg.get(0, 0) - 6.0).abs() < 1e-10, "3x3 Jacobi eigen")?;

    ensure(svd(&DenseMatrix::zeros(0, 2)).is_err(), "empty svd err")?;
    ensure(svd(&na_mat).is_err(), "NA svd err")?;
    ensure(
        eigen_symmetric(&DenseMatrix::new(2, 2, vec![1.0, f64::INFINITY, 0.0, 1.0])?).is_err(),
        "Inf eigen",
    )?;

    let sv_tall = svd(&tall)?;
    ensure(sv_tall.d.len() == 2, "svd tall")?;
    let sv_wide = svd(&tall.transpose())?;
    ensure(sv_wide.d.len() == 2, "svd wide")?;
    let rank_def = DenseMatrix::new(3, 2, vec![1.0, 0.0, 0.0, 1.0, 0.0, 0.0])?;
    let sv_def = svd(&rank_def)?;
    ensure(
        sv_def.u.rows == 3 && sv_def.u.cols == 2,
        "svd rank-deficient completion",
    )
}
