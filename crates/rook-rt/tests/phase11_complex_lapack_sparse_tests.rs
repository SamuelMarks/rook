// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive unit and numerical parity tests for Phase 11 (`11.2` and `11.3`) in `rook-rt`:
//! - [`rook_rt::lapack_complex`]: [`Complex64`], [`ComplexMatrix`], [`ExternalComplexLapackProvider`],
//!   [`CleanRoomComplexLapack`], complex `matmul`/`crossprod`/`tcrossprod`/`solve`/`invert`/`det`/
//!   `qr`/`svd`/`schur`/`eigen`, pivoted `chol`/`chol2inv`, `real_triangular_solve`, `real_qr_*`,
//!   [`MatrixNormKind`], `rcond`, `kappa`, and Padé [`real_expm`].
//! - [`rook_rt::sparse`]: [`CscMatrix<T>`] (`f64` and [`RLogical`]), invariants, triplets,
//!   `diagonal`/`identity`, `transpose`, `nnzero`, `row_sums`/`col_sums`, `[` / `[<-`,
//!   sparse-dense & Gustavson `SpGEMM`, [`sparse_cholesky`], [`sparse_lu`], and [`sparse_solve`].
#![allow(
    clippy::too_many_lines,
    clippy::similar_names,
    clippy::float_cmp,
    clippy::suboptimal_flops
)]

use rook_core::{NA_REAL_BITS, RComplex, RLogical};
use rook_error::{RookResult, ensure};
use rook_rt::{
    CleanRoomComplexLapack, Complex64, ComplexCompactQr, ComplexLapackBackend, ComplexMatrix,
    CscMatrix, DenseMatrix, ExternalComplexLapackProvider, MatrixNormKind, RealCompactQr,
    SparseScalar, chol_pivoted, chol2inv, clean_room_complex_lu, clean_room_complex_lu_solve,
    clean_room_zgemm_finite, complex_crossprod, complex_det, complex_eigen, complex_invert,
    complex_matmul, complex_matrix_norm, complex_qr, complex_qr_apply_q, complex_qr_coef,
    complex_qr_q, complex_qr_r, complex_rcond, complex_schur, complex_schur_with_max_iters,
    complex_solve, complex_svd, complex_tcrossprod, complex_triangular_solve,
    is_numerically_hermitian, real_expm, real_kappa, real_matrix_norm, real_qr_apply_q,
    real_qr_coef, real_qr_fitted, real_qr_pivoted, real_qr_q, real_qr_r, real_qr_resid, real_qr_x,
    real_rcond, real_triangular_solve, slice_add_f64, slice_bucket, slice_bucket_push,
    slice_get_copy, slice_set_copy, sparse_cholesky, sparse_lu, sparse_solve, usize_to_f64,
};

/// Mock `cblas_zgemm` writing sentinel elements for provider FFI testing.
///
/// # Arguments
/// * `_order` - Storage order selector.
/// * `_trans_a` - Transpose selector for `a`.
/// * `_trans_b` - Transpose selector for `b`.
/// * `m` - Output row count.
/// * `n` - Output column count.
/// * `_k` - Inner contraction dimension.
/// * `_alpha` - Scalar multiplier for `op(a) * op(b)`.
/// * `_a` - Left operand buffer.
/// * `_lda` - Leading dimension of `a`.
/// * `_b` - Right operand buffer.
/// * `_ldb` - Leading dimension of `b`.
/// * `_beta` - Scalar multiplier for `c`.
/// * `c` - Writable output buffer.
/// * `_ldc` - Leading dimension of `c`.
///
/// # Safety
/// Caller must pass valid `c` buffer matching `m * n`.
unsafe extern "C" fn mock_zgemm(
    _order: i32,
    _trans_a: i32,
    _trans_b: i32,
    m: i32,
    n: i32,
    _k: i32,
    _alpha: *const Complex64,
    _a: *const Complex64,
    _lda: i32,
    _b: *const Complex64,
    _ldb: i32,
    _beta: *const Complex64,
    c: *mut Complex64,
    _ldc: i32,
) {
    let total = usize::try_from(m)
        .unwrap_or(0)
        .saturating_mul(usize::try_from(n).unwrap_or(0));
    for idx in 0..total {
        // SAFETY: `c` points to `m * n` allocated `Complex64` elements.
        unsafe {
            c.add(idx).write(Complex64::new(42.0, -1.0));
        }
    }
}

/// Mock `zgetrf_` reporting illegal parameter (`info = -1`).
///
/// # Arguments
/// * `_m` - Row count pointer.
/// * `_n` - Column count pointer.
/// * `_a` - Matrix buffer.
/// * `_lda` - Leading dimension pointer.
/// * `_ipiv` - Pivot buffer.
/// * `info` - Status output pointer.
///
/// # Safety
/// `info` must be a valid writable pointer.
const unsafe extern "C" fn mock_zgetrf_neg_info(
    _m: *const i32,
    _n: *const i32,
    _a: *mut Complex64,
    _lda: *const i32,
    _ipiv: *mut i32,
    info: *mut i32,
) {
    // SAFETY: `info` is valid.
    unsafe {
        info.write(-1);
    }
}

/// Mock `zgetrf_` reporting exact singularity (`info = 1`).
///
/// # Arguments
/// * `_m` - Row count pointer.
/// * `_n` - Column count pointer.
/// * `_a` - Matrix buffer.
/// * `_lda` - Leading dimension pointer.
/// * `_ipiv` - Pivot buffer.
/// * `info` - Status output pointer.
///
/// # Safety
/// `info` must be a valid writable pointer.
const unsafe extern "C" fn mock_zgetrf_pos_info(
    _m: *const i32,
    _n: *const i32,
    _a: *mut Complex64,
    _lda: *const i32,
    _ipiv: *mut i32,
    info: *mut i32,
) {
    // SAFETY: `info` is valid.
    unsafe {
        info.write(1);
    }
}

/// Mock `zgetrf_` succeeding (`info = 0`) while preserving caller-supplied diagonal pivots in `a`.
///
/// # Arguments
/// * `_m` - Row count pointer.
/// * `n` - Column count pointer.
/// * `_a` - Matrix buffer (left untouched to test near-singular diagonal ratios).
/// * `_lda` - Leading dimension pointer.
/// * `ipiv` - Pivot buffer.
/// * `info` - Status output pointer.
///
/// # Safety
/// `n`, `ipiv`, and `info` must be valid pointers with `ipiv` writable for `*n` elements.
unsafe extern "C" fn mock_zgetrf_preserve_diag(
    _m: *const i32,
    n: *const i32,
    _a: *mut Complex64,
    _lda: *const i32,
    ipiv: *mut i32,
    info: *mut i32,
) {
    // SAFETY: Pointers supplied by `ExternalComplexLapackProvider::zsolve_square`.
    unsafe {
        let dim = usize::try_from(*n).unwrap_or(0);
        for i in 0..dim {
            ipiv.add(i)
                .write(i32::try_from(i.saturating_add(1)).unwrap_or(1));
        }
        info.write(0);
    }
}

/// Mock `zgetrf_` succeeding (`info = 0`) with well-conditioned diagonal.
///
/// # Arguments
/// * `_m` - Row count pointer.
/// * `n` - Column count pointer.
/// * `a` - Matrix buffer.
/// * `_lda` - Leading dimension pointer.
/// * `ipiv` - Pivot buffer.
/// * `info` - Status output pointer.
///
/// # Safety
/// `a`, `ipiv`, and `info` must be valid writable buffers of size `n * n`, `n`, and `1`.
unsafe extern "C" fn mock_zgetrf_ok(
    _m: *const i32,
    n: *const i32,
    a: *mut Complex64,
    _lda: *const i32,
    ipiv: *mut i32,
    info: *mut i32,
) {
    // SAFETY: Pointers supplied by `ExternalComplexLapackProvider::zsolve_square`.
    unsafe {
        let dim = usize::try_from(*n).unwrap_or(0);
        for i in 0..dim {
            ipiv.add(i)
                .write(i32::try_from(i.saturating_add(1)).unwrap_or(1));
            a.add(i.saturating_mul(dim).saturating_add(i))
                .write(Complex64::new(2.0, 0.0));
        }
        info.write(0);
    }
}

/// Mock `zgetrs_` failing (`info = -3`).
///
/// # Arguments
/// * `_trans` - Transpose character pointer.
/// * `_n` - Order pointer.
/// * `_nrhs` - Right-hand column count pointer.
/// * `_a` - Factored `LU` matrix pointer.
/// * `_lda` - Leading dimension of `a`.
/// * `_ipiv` - Pivot indices pointer.
/// * `_b` - Solution buffer pointer.
/// * `_ldb` - Leading dimension of `b`.
/// * `info` - Status output pointer.
///
/// # Safety
/// `info` must be valid.
const unsafe extern "C" fn mock_zgetrs_fail(
    _trans: *const i8,
    _n: *const i32,
    _nrhs: *const i32,
    _a: *const Complex64,
    _lda: *const i32,
    _ipiv: *const i32,
    _b: *mut Complex64,
    _ldb: *const i32,
    info: *mut i32,
) {
    // SAFETY: `info` is valid.
    unsafe {
        info.write(-3);
    }
}

/// Mock `zgetrs_` succeeding (`info = 0`).
///
/// # Arguments
/// * `_trans` - Transpose character pointer.
/// * `_n` - Order pointer.
/// * `_nrhs` - Right-hand column count pointer.
/// * `_a` - Factored `LU` matrix pointer.
/// * `_lda` - Leading dimension of `a`.
/// * `_ipiv` - Pivot indices pointer.
/// * `_b` - Solution buffer pointer.
/// * `_ldb` - Leading dimension of `b`.
/// * `info` - Status output pointer.
///
/// # Safety
/// `info` must be valid.
const unsafe extern "C" fn mock_zgetrs_ok(
    _trans: *const i8,
    _n: *const i32,
    _nrhs: *const i32,
    _a: *const Complex64,
    _lda: *const i32,
    _ipiv: *const i32,
    _b: *mut Complex64,
    _ldb: *const i32,
    info: *mut i32,
) {
    // SAFETY: `info` is valid.
    unsafe {
        info.write(0);
    }
}

/// Verifies [`Complex64`], [`ComplexMatrix`], [`usize_to_f64`], and provider adapters.
#[test]
fn complex_scalars_matrices_and_providers_cover_all_branches() -> RookResult<()> {
    ensure((usize_to_f64(7) - 7.0).abs() < 1e-12, "small usize_to_f64")?;
    ensure(usize_to_f64(usize::MAX) > 1e9, "large usize_to_f64")?;

    let z1 = Complex64::new(3.0, 4.0);
    let z2 = Complex64::new(1.0, -2.0);
    let rc = z1.to_rcomplex();
    ensure(Complex64::from_rcomplex(rc) == z1, "RComplex roundtrip")?;
    ensure(
        Complex64::from_rcomplex(RComplex::NA).re.is_nan(),
        "NA complex",
    )?;
    ensure(z1.is_finite(), "z1 finite")?;
    ensure(!Complex64::new(f64::NAN, 0.0).is_finite(), "re NaN")?;
    ensure(!Complex64::new(0.0, f64::INFINITY).is_finite(), "im Inf")?;
    ensure(z1.conj() == Complex64::new(3.0, -4.0), "conj")?;
    ensure((z1.abs() - 5.0).abs() < 1e-12, "abs")?;
    ensure((z1.abs_sq() - 25.0).abs() < 1e-12, "abs_sq")?;
    ensure(z1.add(z2) == Complex64::new(4.0, 2.0), "add")?;
    ensure(z1.sub(z2) == Complex64::new(2.0, 6.0), "sub")?;
    ensure(z1.neg() == Complex64::new(-3.0, -4.0), "neg")?;
    ensure(z1.scale(2.0) == Complex64::new(6.0, 8.0), "scale")?;
    let prod = z1.mul(z2);
    ensure(
        (prod.re - 11.0).abs() < 1e-12 && (prod.im - -2.0).abs() < 1e-12,
        "mul",
    )?;
    // Smith division: `|re| >= |im|`, `|re| < |im|`, and `0 + 0i`
    let q_re_dom = prod.div(Complex64::new(3.0, 1.0));
    ensure(
        q_re_dom.mul(Complex64::new(3.0, 1.0)).sub(prod).abs() < 1e-12,
        "div re>=im",
    )?;
    let q_im_dom = prod.div(z2);
    ensure(q_im_dom.sub(z1).abs() < 1e-12, "div |re|<|im|")?;
    ensure(!z1.div(Complex64::ZERO).is_finite(), "div by zero")?;

    // Principal square root across all 4 quadrants + zero
    ensure(Complex64::ZERO.sqrt() == Complex64::ZERO, "sqrt(0)")?;
    for cand in [
        Complex64::new(3.0, 4.0),
        Complex64::new(-3.0, 4.0),
        Complex64::new(-3.0, -4.0),
        Complex64::new(-4.0, 0.0),
    ] {
        let rt = cand.sqrt();
        ensure(rt.mul(rt).sub(cand).abs() < 1e-12, "sqrt^2 == z")?;
    }

    // ComplexMatrix validation & accessors
    ensure(
        ComplexMatrix::new(usize::MAX, 2, Vec::new()).is_err(),
        "overflow",
    )?;
    ensure(
        ComplexMatrix::new(2, 2, vec![Complex64::ONE]).is_err(),
        "len mismatch",
    )?;
    let mut cm = ComplexMatrix::identity(2);
    cm.set(0, 1, Complex64::I);
    cm.set(99, 99, Complex64::ONE);
    ensure(cm.get(99, 99) == Complex64::ZERO, "oob get")?;
    ensure(cm.transpose().get(1, 0) == Complex64::I, "transpose")?;
    ensure(
        cm.adjoint().get(1, 0) == Complex64::new(0.0, -1.0),
        "adjoint",
    )?;
    cm.ensure_all_finite("test")?;
    ensure(cm.ensure_square("test")? == 2, "square ok")?;
    ensure(
        ComplexMatrix::zeros(2, 3).ensure_square("test").is_err(),
        "non-square",
    )?;
    let mut bad_cm = cm.clone();
    bad_cm.set(0, 0, Complex64::new(f64::NAN, 0.0));
    ensure(bad_cm.ensure_all_finite("test").is_err(), "non-finite")?;

    // Provider tests (mock FFI + CleanRoom)
    let clean = CleanRoomComplexLapack;
    let c_prod = clean.zgemm_finite(&cm, false, &cm, false);
    ensure(c_prod.rows == 2 && c_prod.cols == 2, "clean zgemm")?;
    let c_sol = clean.zsolve_square(&cm, &ComplexMatrix::identity(2))?;
    ensure(
        clean_room_zgemm_finite(&cm, false, &c_sol, false).sub_max(&ComplexMatrix::identity(2))
            < 1e-12,
        "clean zsolve",
    )?;

    let mock_neg =
        ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_neg_info, mock_zgetrs_ok);
    ensure(
        mock_neg
            .zgemm_finite(
                &ComplexMatrix::zeros(0, 2),
                false,
                &ComplexMatrix::zeros(2, 2),
                false,
            )
            .rows
            == 0,
        "empty m zgemm",
    )?;
    ensure(
        mock_neg
            .zgemm_finite(
                &ComplexMatrix::zeros(2, 2),
                false,
                &ComplexMatrix::zeros(2, 0),
                false,
            )
            .cols
            == 0,
        "empty n zgemm",
    )?;
    ensure(
        mock_neg
            .zgemm_finite(
                &ComplexMatrix::zeros(2, 0),
                false,
                &ComplexMatrix::zeros(0, 2),
                false,
            )
            .rows
            == 2,
        "empty k zgemm",
    )?;
    ensure(
        mock_neg.zgemm_finite(&cm, false, &cm, false).get(0, 0).re == 42.0,
        "mock zgemm untransposed called",
    )?;
    ensure(
        mock_neg.zgemm_finite(&cm, true, &cm, true).get(0, 0).re == 42.0,
        "mock zgemm called",
    )?;
    // Trigger `m > i32::MAX`, `n > i32::MAX`, `k > i32::MAX` fallbacks with 0-byte or tiny empty/mock dimensions?
    // Wait: `m > i32::MAX` requires `m != 0 && n != 0 && k != 0`, so let's construct a fake-dimension `ComplexMatrix { rows: usize::MAX, cols: 1, data: Vec::new() }`?
    // Wait: `clean_room_zgemm_finite` allocates `m * n`, so we only test `zsolve_square` `checked_lapack_i32` overflow where no allocation occurs before `checked_lapack_i32`!
    let huge_a = ComplexMatrix {
        rows: usize::MAX,
        cols: usize::MAX,
        data: Vec::new(),
    };
    let huge_b = ComplexMatrix {
        rows: 1,
        cols: usize::MAX,
        data: Vec::new(),
    };
    ensure(
        mock_neg
            .zsolve_square(&huge_a, &ComplexMatrix::identity(1))
            .is_err(),
        "n > i32::MAX",
    )?;
    ensure(
        mock_neg
            .zsolve_square(&ComplexMatrix::identity(1), &huge_b)
            .is_err(),
        "nrhs > i32::MAX",
    )?;
    ensure(
        mock_neg
            .zsolve_square(&ComplexMatrix::zeros(0, 0), &ComplexMatrix::zeros(0, 1))?
            .rows
            == 0,
        "0x0 zsolve",
    )?;
    ensure(
        mock_neg
            .zsolve_square(&cm, &ComplexMatrix::zeros(2, 0))?
            .cols
            == 0,
        "0-rhs zsolve",
    )?;
    ensure(mock_neg.zsolve_square(&cm, &cm).is_err(), "zgetrf info < 0")?;

    let mock_pos =
        ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_pos_info, mock_zgetrs_ok);
    ensure(mock_pos.zsolve_square(&cm, &cm).is_err(), "zgetrf info > 0")?;

    let mock_rs_fail =
        ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_ok, mock_zgetrs_fail);
    ensure(
        mock_rs_fail.zsolve_square(&cm, &cm).is_err(),
        "zgetrs info != 0",
    )?;

    let mock_ok = ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_ok, mock_zgetrs_ok);
    ensure(mock_ok.zsolve_square(&cm, &cm).is_ok(), "zgetrs ok")?;

    let near_sing = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::ONE,
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::new(1e-20, 0.0),
        ],
    )?;
    let mock_near_sing =
        ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_preserve_diag, mock_zgetrs_ok);
    ensure(
        mock_near_sing
            .zsolve_square(&near_sing, &ComplexMatrix::identity(2))
            .is_err(),
        "near-singular external provider",
    )?;

    #[cfg(target_os = "macos")]
    {
        let accel = ExternalComplexLapackProvider::macos_accelerate();
        ensure(
            accel
                .zsolve_square(&near_sing, &ComplexMatrix::identity(2))
                .is_err(),
            "near-singular accelerate",
        )?;
    }

    Ok(())
}

/// Helper computing `max |A - B|` between two [`ComplexMatrix`] values.
trait ComplexMatDiff {
    /// Returns maximum elementwise modulus difference.
    ///
    /// # Arguments
    /// * `other` - Comparison matrix.
    ///
    /// # Returns
    /// Maximum `|self[i] - other[i]|`.
    fn sub_max(&self, other: &Self) -> f64;
}

impl ComplexMatDiff for ComplexMatrix {
    /// Returns maximum elementwise modulus difference.
    ///
    /// # Arguments
    /// * `other` - Comparison matrix.
    ///
    /// # Returns
    /// Maximum `|self[i] - other[i]|`.
    fn sub_max(&self, other: &Self) -> f64 {
        self.data
            .iter()
            .zip(&other.data)
            .fold(0.0_f64, |acc, (a, b)| acc.max(a.sub(*b).abs()))
    }
}

/// Verifies complex multiplication, `LU`, `solve`, `invert`, `det`, `triangular_solve`, `QR`, `SVD`, `Schur`, and `eigen`.
#[test]
fn complex_decompositions_verify_mathematical_identities_and_edge_cases() -> RookResult<()> {
    let a = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(1.0, 2.0),
            Complex64::new(3.0, -1.0),
            Complex64::new(2.0, 0.5),
            Complex64::new(4.0, 1.0),
        ],
    )?;
    let b = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(2.0, -1.0),
            Complex64::ZERO,
            Complex64::new(0.5, 1.5),
            Complex64::new(1.0, 1.0),
        ],
    )?;

    // matmul / crossprod (unconjugated t(A) %*% B!) / tcrossprod + non-finite + mismatch
    ensure(
        complex_matmul(&ComplexMatrix::zeros(2, 3), &ComplexMatrix::zeros(2, 2)).is_err(),
        "matmul mismatch",
    )?;
    ensure(
        complex_crossprod(&ComplexMatrix::zeros(2, 3), &ComplexMatrix::zeros(3, 2)).is_err(),
        "crossprod mismatch",
    )?;
    ensure(
        complex_tcrossprod(&ComplexMatrix::zeros(2, 3), &ComplexMatrix::zeros(2, 2)).is_err(),
        "tcrossprod mismatch",
    )?;
    let ab = complex_matmul(&a, &b)?;
    let ab_clean = clean_room_zgemm_finite(&a, false, &b, false);
    ensure(ab.sub_max(&ab_clean) < 1e-12, "zgemm parity")?;
    let cp = complex_crossprod(&a, &b)?;
    let cp_expected = clean_room_zgemm_finite(&a, true, &b, false);
    ensure(cp.sub_max(&cp_expected) < 1e-12, "unconjugated crossprod")?;
    let tcp = complex_tcrossprod(&a, &b)?;
    let tcp_expected = clean_room_zgemm_finite(&a, false, &b, true);
    ensure(tcp.sub_max(&tcp_expected) < 1e-12, "tcrossprod")?;

    let mut nan_mat = a.clone();
    nan_mat.set(0, 0, Complex64::new(f64::NAN, 0.0));
    ensure(
        !complex_matmul(&nan_mat, &b)?.get(0, 0).is_finite(),
        "nan lhs matmul",
    )?;
    ensure(
        !complex_matmul(&a, &nan_mat)?.get(0, 0).is_finite(),
        "nan rhs matmul",
    )?;
    ensure(
        !complex_crossprod(&nan_mat, &b)?.get(0, 0).is_finite(),
        "nan lhs crossprod",
    )?;
    ensure(
        !complex_crossprod(&a, &nan_mat)?.get(0, 0).is_finite(),
        "nan rhs crossprod",
    )?;
    ensure(
        !complex_tcrossprod(&nan_mat, &b)?.get(0, 0).is_finite(),
        "nan lhs tcrossprod",
    )?;
    ensure(
        !complex_tcrossprod(&a, &nan_mat)?.get(0, 0).is_finite(),
        "nan rhs tcrossprod",
    )?;

    // Error regions on non-square / non-finite across all complex LAPACK entrypoints
    let rect_c = ComplexMatrix::zeros(2, 3);
    ensure(clean_room_complex_lu(&rect_c).is_err(), "lu non-square")?;
    ensure(clean_room_complex_lu(&nan_mat).is_err(), "lu nan")?;
    ensure(
        clean_room_complex_lu_solve(&rect_c, &b).is_err(),
        "lu solve non-square",
    )?;
    ensure(
        clean_room_complex_lu_solve(&nan_mat, &b).is_err(),
        "lu solve nan a",
    )?;
    ensure(
        clean_room_complex_lu_solve(&a, &nan_mat).is_err(),
        "lu solve nan b",
    )?;
    ensure(complex_solve(&rect_c, &b).is_err(), "solve non-square")?;
    ensure(complex_solve(&nan_mat, &b).is_err(), "solve nan a")?;
    ensure(complex_solve(&a, &nan_mat).is_err(), "solve nan b")?;
    ensure(complex_invert(&rect_c).is_err(), "invert non-square")?;
    ensure(complex_det(&rect_c).is_err(), "det non-square")?;
    ensure(complex_det(&nan_mat).is_err(), "det nan")?;
    ensure(
        complex_triangular_solve(&nan_mat, &b, 2, true, false).is_err(),
        "tri nan a",
    )?;
    ensure(
        complex_triangular_solve(&a, &nan_mat, 2, true, false).is_err(),
        "tri nan b",
    )?;
    ensure(complex_qr(&nan_mat, 1e-7, false).is_err(), "qr nan")?;
    ensure(complex_svd(&nan_mat).is_err(), "svd nan")?;
    ensure(complex_schur(&rect_c).is_err(), "schur non-square")?;
    ensure(complex_schur(&nan_mat).is_err(), "schur nan")?;
    ensure(complex_eigen(&rect_c, None).is_err(), "eigen non-square")?;
    ensure(complex_eigen(&nan_mat, None).is_err(), "eigen nan")?;
    ensure(
        complex_matrix_norm(&nan_mat, MatrixNormKind::One).is_err(),
        "norm nan",
    )?;
    ensure(
        complex_rcond(&nan_mat, MatrixNormKind::One, false).is_err(),
        "rcond nan",
    )?;

    let qrf_a = complex_qr(&a, 1e-7, true)?;
    ensure(
        complex_qr_apply_q(&qrf_a, &nan_mat, false).is_err(),
        "qr_apply_q nan",
    )?;
    ensure(
        complex_qr_coef(&qrf_a, &ComplexMatrix::zeros(3, 1)).is_err(),
        "qr_coef mismatch",
    )?;
    let bogus_cqr = ComplexCompactQr {
        rows: 2,
        cols: 2,
        rank: 1,
        qr_packed: ComplexMatrix::zeros(2, 2),
        qraux: vec![Complex64::ZERO; 2],
        tau: vec![Complex64::ZERO; 2],
        pivot: vec![1, 2],
        use_lapack: true,
    };
    ensure(
        complex_qr_coef(&bogus_cqr, &b).is_err(),
        "qr_coef zero diag",
    )?;

    // LU, solve, invert, det
    let (_, _, sign_ok) = clean_room_complex_lu(&a)?;
    ensure(sign_ok != 0, "non-singular LU")?;
    let sing = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::ONE,
            Complex64::new(2.0, 0.0),
            Complex64::new(2.0, 0.0),
            Complex64::new(4.0, 0.0),
        ],
    )?;
    let (_, _, sign_zero) = clean_room_complex_lu(&sing)?;
    ensure(sign_zero == 0, "singular LU")?;
    ensure(
        clean_room_complex_lu_solve(&a, &ComplexMatrix::zeros(3, 1)).is_err(),
        "lu solve mismatch",
    )?;
    ensure(
        clean_room_complex_lu_solve(&ComplexMatrix::zeros(0, 0), &ComplexMatrix::zeros(0, 1))?.rows
            == 0,
        "lu solve 0x0",
    )?;
    ensure(
        clean_room_complex_lu_solve(&a, &ComplexMatrix::zeros(2, 0))?.cols == 0,
        "lu solve 0 rhs",
    )?;
    ensure(
        clean_room_complex_lu_solve(&sing, &ComplexMatrix::identity(2)).is_err(),
        "lu solve singular",
    )?;
    let near_sing = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::ONE,
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::new(1e-20, 0.0),
        ],
    )?;
    ensure(
        clean_room_complex_lu_solve(&near_sing, &ComplexMatrix::identity(2)).is_err(),
        "lu solve near-singular",
    )?;

    ensure(
        complex_solve(&a, &ComplexMatrix::zeros(3, 1)).is_err(),
        "complex_solve mismatch",
    )?;
    let inv_a = complex_invert(&a)?;
    ensure(
        complex_matmul(&a, &inv_a)?.sub_max(&ComplexMatrix::identity(2)) < 1e-11,
        "A * A^-1 == I",
    )?;
    let det_a = complex_det(&a)?;
    // Exact det: `(1+2i)*(4+i) - (2+0.5i)*(3-i) = (2+9i) - (6.5-0.5i) = -4.5 + 9.5i`
    ensure(
        det_a.sub(Complex64::new(-4.5, 9.5)).abs() < 1e-11,
        "complex det exact",
    )?;
    ensure(complex_det(&sing)? == Complex64::ZERO, "singular det == 0")?;

    // Triangular solve (upper/lower, transpose true/false, errors)
    ensure(
        complex_triangular_solve(&a, &b, 0, true, false).is_err(),
        "k == 0 err",
    )?;
    ensure(
        complex_triangular_solve(&a, &b, 3, true, false).is_err(),
        "k > dim err",
    )?;
    ensure(
        complex_triangular_solve(&a, &ComplexMatrix::zeros(1, 1), 2, true, false).is_err(),
        "b.rows < k err",
    )?;
    for (upper, trans) in [(true, false), (true, true), (false, false), (false, true)] {
        let x = complex_triangular_solve(&a, &b, 2, upper, trans)?;
        ensure(x.rows == 2 && x.cols == 2, "tri solve shape")?;
    }
    let zero_diag = ComplexMatrix::zeros(2, 2);
    ensure(
        complex_triangular_solve(&zero_diag, &b, 2, true, false).is_err(),
        "upper zero diag",
    )?;
    ensure(
        complex_triangular_solve(&zero_diag, &b, 2, false, false).is_err(),
        "lower zero diag",
    )?;

    // Complex QR (`LAPACK = false` & `true`, rank-deficient, real-diag, zero-alpha)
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
    for use_lapack in [false, true] {
        let qrf = complex_qr(&tall, 1e-7, use_lapack)?;
        let q_thin = complex_qr_q(&qrf, false)?;
        let q_full = complex_qr_q(&qrf, true)?;
        let r_thin = complex_qr_r(&qrf, false);
        let r_full = complex_qr_r(&qrf, true);
        ensure(q_full.cols == 3 && r_full.rows == 3, "complete QR shapes")?;
        let qr_rec = complex_matmul(&q_thin, &r_thin)?;
        for (piv_col, &p1) in qrf.pivot.iter().enumerate() {
            let orig_col = usize::try_from(p1.saturating_sub(1)).unwrap_or(0);
            for r in 0..3 {
                ensure(
                    qr_rec.get(r, piv_col).sub(tall.get(r, orig_col)).abs() < 1e-11,
                    "Q * R == A[, pivot]",
                )?;
            }
        }
        let y_rhs = ComplexMatrix::new(
            3,
            1,
            vec![
                Complex64::new(1.0, 0.0),
                Complex64::new(0.0, 2.0),
                Complex64::new(-1.0, 1.0),
            ],
        )?;
        ensure(
            complex_qr_apply_q(&qrf, &ComplexMatrix::zeros(2, 1), false).is_err(),
            "qy mismatch",
        )?;
        let qy = complex_qr_apply_q(&qrf, &y_rhs, false)?;
        let qty = complex_qr_apply_q(&qrf, &qy, true)?;
        ensure(qty.sub_max(&y_rhs) < 1e-11, "Q^H (Q y) == y")?;
        let coef = complex_qr_coef(&qrf, &y_rhs)?;
        ensure(
            coef.rows == 2 && coef.data.iter().all(|z| z.is_finite()),
            "qr.coef",
        )?;
    }
    // Rank-deficient + zero matrix QR (`tail_norm == 0 && alpha.im == 0`, `r_eff == 0`)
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
    // Non-zero collinear column 1 rotated before independent column 2 (`on > 0 && cn < tol * on`), plus `1x1` pure-imaginary (`tail_norm == 0 && alpha.im != 0`)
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
        complex_qr(&collin_before_indep, 1e-7, false)?.rank == 2,
        "collin rotated",
    )?;
    let qrf_imag1 = complex_qr(&ComplexMatrix::new(1, 1, vec![Complex64::I])?, 1e-7, false)?;
    ensure(qrf_imag1.rank == 1, "1x1 pure imag QR")?;
    let coef_def = complex_qr_coef(&qrf_def, &ComplexMatrix::identity(3))?;
    ensure(
        coef_def.data.iter().any(|z| !z.is_finite()),
        "rank-def NaN coef",
    )?;
    let qrf_zero = complex_qr(&ComplexMatrix::zeros(2, 2), 1e-7, true)?;
    ensure(qrf_zero.rank == 0, "zero rank 0")?;
    let coef_zero = complex_qr_coef(&qrf_zero, &ComplexMatrix::identity(2))?;
    ensure(
        coef_zero.data.iter().all(|z| !z.is_finite()),
        "all NaN coef",
    )?;

    // Complex SVD (`0x0`, tall, wide `m < n`, zero matrix `sigma == 0`)
    ensure(
        complex_svd(&ComplexMatrix::zeros(0, 2))?.d.is_empty(),
        "0x2 svd",
    )?;
    let sv_tall = complex_svd(&tall)?;
    let mut u_d = sv_tall.u.clone();
    for c in 0..sv_tall.d.len() {
        let sc = slice_get_copy(&sv_tall.d, c, 0.0);
        for r in 0..u_d.rows {
            u_d.set(r, c, u_d.get(r, c).scale(sc));
        }
    }
    let rec_tall = complex_matmul(&u_d, &sv_tall.v.adjoint())?;
    ensure(rec_tall.sub_max(&tall) < 1e-10, "tall SVD U * D * V^H == A")?;
    let wide = tall.transpose();
    let sv_wide = complex_svd(&wide)?;
    ensure(sv_wide.d.len() == 2, "wide SVD")?;
    let sv_zero = complex_svd(&ComplexMatrix::zeros(2, 2))?;
    ensure(sv_zero.u.get(0, 0) == Complex64::ONE, "zero SVD unit U")?;

    // Complex Schur & Eigen (`0x0`, Hermitian, non-Hermitian, permutation cycle, repeated eigenvalues)
    ensure(
        complex_schur(&ComplexMatrix::zeros(0, 0))?
            .values
            .is_empty(),
        "0x0 schur",
    )?;
    ensure(
        complex_eigen(&ComplexMatrix::zeros(0, 0), None)?
            .values
            .is_empty(),
        "0x0 eigen",
    )?;
    ensure(
        !is_numerically_hermitian(&ComplexMatrix::zeros(2, 3)),
        "non-square not hermitian",
    )?;
    let mut bad_diag_herm = ComplexMatrix::identity(2);
    bad_diag_herm.set(0, 0, Complex64::new(1.0, 0.5));
    ensure(
        !is_numerically_hermitian(&bad_diag_herm),
        "imag diag not hermitian",
    )?;
    let mut bad_off_herm = ComplexMatrix::identity(2);
    bad_off_herm.set(1, 0, Complex64::new(2.0, 1.0));
    ensure(
        !is_numerically_hermitian(&bad_off_herm),
        "off-diag not hermitian",
    )?;

    // Descending diagonal Hermitian `[7.0, 3.0]` so `zeta = (aqq - app)/(2*off) < 0`
    let herm_desc = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(7.0, 0.0),
            Complex64::new(1.0, -1.0),
            Complex64::new(1.0, 1.0),
            Complex64::new(3.0, 0.0),
        ],
    )?;
    ensure(
        complex_eigen(&herm_desc, Some(true))?.is_hermitian,
        "herm zeta<0",
    )?;

    let herm = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::new(4.0, 0.0),
            Complex64::new(1.0, -2.0),
            Complex64::new(0.0, 1.0),
            Complex64::new(1.0, 2.0),
            Complex64::new(5.0, 0.0),
            Complex64::new(2.0, -1.0),
            Complex64::new(0.0, -1.0),
            Complex64::new(2.0, 1.0),
            Complex64::new(6.0, 0.0),
        ],
    )?;
    ensure(is_numerically_hermitian(&herm), "hermitian detected")?;
    let eig_h = complex_eigen(&herm, None)?;
    ensure(eig_h.is_hermitian, "hermitian path used")?;
    for (col, &lam) in eig_h.values.iter().enumerate() {
        ensure(lam.im.abs() < 1e-12, "real eigenvalue")?;
        for r in 0..3 {
            let mut av = Complex64::ZERO;
            for p in 0..3 {
                av = av.add(herm.get(r, p).mul(eig_h.vectors.get(p, col)));
            }
            let lv = eig_h.vectors.get(r, col).mul(lam);
            ensure(av.sub(lv).abs() < 1e-9, "H * v == lambda * v")?;
        }
    }

    // Non-Hermitian 4x4 + cyclic permutation matrix + defective/repeated Jordan block
    let non_herm = ComplexMatrix::new(
        4,
        4,
        vec![
            Complex64::new(2.0, 1.0),
            Complex64::ZERO,
            Complex64::new(1.0, -1.0),
            Complex64::new(0.5, 0.25),
            Complex64::new(1.0, 0.0),
            Complex64::new(3.0, -0.5),
            Complex64::ZERO,
            Complex64::new(-1.0, 1.0),
            Complex64::new(0.0, 2.0),
            Complex64::new(1.0, 1.0),
            Complex64::new(-1.0, 2.0),
            Complex64::new(0.5, 0.0),
            Complex64::new(0.25, -0.5),
            Complex64::new(0.0, 1.0),
            Complex64::new(2.0, 0.0),
            Complex64::new(4.0, -1.0),
        ],
    )?;
    let sch = complex_schur(&non_herm)?;
    let _ = complex_schur_with_max_iters(&non_herm, 1)?;
    // Upper-Hessenberg with `tail_norm == 0 && alpha.im != 0` and `a11 = 5, a22 = 1` (`|l2 - a22| < |l1 - a22|`)
    let hess_l2 = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::new(8.0, 0.0),
            Complex64::I,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(5.0, 0.0),
            Complex64::new(0.1, 0.0),
            Complex64::ZERO,
            Complex64::new(0.1, 0.0),
            Complex64::new(1.0, 0.0),
        ],
    )?;
    let _ = complex_schur(&hess_l2)?;
    // 14x14 cyclic permutation matrix exceeding 10 iterations on `hi` to trigger exceptional shift!
    let mut big_cycle = ComplexMatrix::zeros(14, 14);
    for i in 0..14_usize {
        big_cycle.set((i + 1) % 14, i, Complex64::ONE);
    }
    let _ = complex_schur(&big_cycle)?;
    let qtq = complex_matmul(&complex_matmul(&sch.q, &sch.t)?, &sch.q.adjoint())?;
    ensure(qtq.sub_max(&non_herm) < 1e-9, "Q * T * Q^H == A")?;
    let eig_nh = complex_eigen(&non_herm, Some(false))?;
    ensure(
        !eig_nh.is_hermitian && eig_nh.values.len() == 4,
        "non-herm eigen",
    )?;

    // Upper-triangular matrix with repeated diagonal eigenvalues (`tail_norm == 0`, `denom < min_sep`)
    let jordan = ComplexMatrix::new(
        3,
        3,
        vec![
            Complex64::new(2.0, 0.0),
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(2.0, 0.0),
            Complex64::ZERO,
            Complex64::ZERO,
            Complex64::ONE,
            Complex64::new(-2.0, 0.0),
        ],
    )?;
    let eig_j = complex_eigen(&jordan, Some(false))?;
    ensure(eig_j.values.len() == 3, "jordan eigen")?;

    // 4x4 permutation cycle matrix (`alpha == 0` in Hessenberg & Givens / Wilkinson shift)
    let mut perm_cycle = ComplexMatrix::zeros(4, 4);
    perm_cycle.set(1, 0, Complex64::ONE);
    perm_cycle.set(2, 1, Complex64::ONE);
    perm_cycle.set(3, 2, Complex64::ONE);
    perm_cycle.set(0, 3, Complex64::ONE);
    let sch_cycle = complex_schur(&perm_cycle)?;
    let qtq_c = complex_matmul(
        &complex_matmul(&sch_cycle.q, &sch_cycle.t)?,
        &sch_cycle.q.adjoint(),
    )?;
    ensure(
        qtq_c.sub_max(&perm_cycle) < 1e-8,
        "cycle Schur reconstruction",
    )?;

    Ok(())
}

/// Verifies Phase `11.2` real pivoted `chol`, `chol2inv`, `real_triangular_solve`, `real_qr_*`, `norm`, `rcond`, `kappa`, and `real_expm`.
#[test]
fn real_pivoted_chol_qr_norms_rcond_kappa_and_expm_cover_all_branches() -> RookResult<()> {
    // Error regions on non-finite / malformed inputs across real Phase 11.2 entrypoints
    let nan_d = DenseMatrix::new(2, 2, vec![f64::NAN, 1.0, 2.0, 3.0])?;
    let fin_d = DenseMatrix::identity(2);
    ensure(chol_pivoted(&nan_d, None).is_err(), "chol nan")?;
    ensure(chol2inv(&nan_d, 2).is_err(), "chol2inv nan")?;
    ensure(
        chol2inv(&DenseMatrix::zeros(2, 2), 2).is_err(),
        "chol2inv zero diag",
    )?;
    ensure(
        real_triangular_solve(&nan_d, &fin_d, 2, true, false).is_err(),
        "real tri nan a",
    )?;
    ensure(
        real_triangular_solve(&fin_d, &nan_d, 2, true, false).is_err(),
        "real tri nan b",
    )?;
    ensure(real_qr_pivoted(&nan_d, 1e-7, false).is_err(), "real qr nan")?;
    let qrf_fin = real_qr_pivoted(&fin_d, 1e-7, true)?;
    ensure(
        real_qr_apply_q(&qrf_fin, &nan_d, false).is_err(),
        "real qy nan",
    )?;
    ensure(
        real_qr_coef(&qrf_fin, &DenseMatrix::zeros(3, 1)).is_err(),
        "real coef mismatch",
    )?;
    let bogus_rqr = RealCompactQr {
        rows: 2,
        cols: 2,
        rank: 1,
        qr_packed: DenseMatrix::zeros(2, 2),
        qraux: vec![0.0; 2],
        pivot: vec![1, 2],
        use_lapack: true,
    };
    ensure(
        real_qr_coef(&bogus_rqr, &fin_d).is_err(),
        "real coef zero diag",
    )?;
    ensure(
        real_qr_fitted(&qrf_fin, &DenseMatrix::zeros(3, 1), 1).is_err(),
        "real fitted mismatch",
    )?;
    ensure(
        real_qr_resid(&qrf_fin, &DenseMatrix::zeros(3, 1)).is_err(),
        "real resid mismatch",
    )?;
    ensure(
        real_matrix_norm(&nan_d, MatrixNormKind::One).is_err(),
        "real norm nan",
    )?;
    ensure(
        real_rcond(&nan_d, MatrixNormKind::One, false).is_err(),
        "real rcond nan",
    )?;
    ensure(
        real_kappa(&nan_d, false, MatrixNormKind::One).is_err(),
        "real kappa nan",
    )?;
    ensure(real_expm(&nan_d).is_err(), "real expm nan")?;

    // Pivoted Cholesky: non-square, PSD rank-deficient with multi-step swaps (`k+1..q` and `q+1..n`)
    ensure(
        chol_pivoted(&DenseMatrix::zeros(2, 3), None).is_err(),
        "non-square chol",
    )?;
    // 4x4 PSD matrix of rank 2 where diagonal order is `[1, 2, 9, 4]` so `k=0` swaps with `q=2` (`k+1..q` has `1`, `q+1..n` has `3`)!
    let v1 = [1.0_f64, 1.0, 3.0, 2.0];
    let v2 = [0.0_f64, 1.0, 0.0, 0.0];
    let mut psd_data = Vec::with_capacity(16);
    for c in 0..4 {
        for r in 0..4 {
            psd_data.push(
                slice_get_copy(&v1, r, 0.0) * slice_get_copy(&v1, c, 0.0)
                    + slice_get_copy(&v2, r, 0.0) * slice_get_copy(&v2, c, 0.0),
            );
        }
    }
    let psd = DenseMatrix::new(4, 4, psd_data)?;
    let cp_auto = chol_pivoted(&psd, None)?;
    ensure(cp_auto.rank == 2, "PSD rank 2")?;
    let cp_custom = chol_pivoted(&psd, Some(1e-10))?;
    ensure(cp_custom.rank == 2, "PSD custom tol")?;
    let cp_neg = chol_pivoted(&psd, Some(-1.0))?;
    ensure(cp_neg.rank == 2, "PSD neg tol")?;
    // Swap at `k = 1` (`0..k` non-empty): `diag = [9, 1, 5]`
    let swap_k1 = DenseMatrix::new(3, 3, vec![9.0, 1.0, 1.0, 1.0, 1.0, 0.5, 1.0, 0.5, 5.0])?;
    ensure(chol_pivoted(&swap_k1, None)?.rank == 3, "swap at k=1")?;
    let rt_r = rook_rt::linalg::crossprod(&cp_auto.r, &cp_auto.r)?;
    for c in 0..4 {
        let pc =
            usize::try_from(slice_get_copy(&cp_auto.pivot, c, 1).saturating_sub(1)).unwrap_or(0);
        for r in 0..4 {
            let pr = usize::try_from(slice_get_copy(&cp_auto.pivot, r, 1).saturating_sub(1))
                .unwrap_or(0);
            ensure(
                (rt_r.get(r, c) - psd.get(pr, pc)).abs() < 1e-10,
                "R^T R == P^T A P",
            )?;
        }
    }

    // chol2inv
    ensure(chol2inv(&psd, 0).is_err(), "chol2inv size 0")?;
    ensure(chol2inv(&psd, 5).is_err(), "chol2inv size > n")?;
    let spd = DenseMatrix::new(2, 2, vec![5.0, 2.0, 2.0, 4.0])?;
    let chol_spd = chol_pivoted(&spd, None)?;
    let spd_inv = chol2inv(&chol_spd.r, 2)?;
    let prod_id = rook_rt::linalg::matmul(&spd, &spd_inv)?;
    ensure(
        (prod_id.get(0, 0) - 1.0).abs() < 1e-12
            && (prod_id.get(1, 1) - 1.0).abs() < 1e-12
            && prod_id.get(0, 1).abs() < 1e-12,
        "chol2inv inverse",
    )?;

    // real_triangular_solve
    let tri = DenseMatrix::new(2, 2, vec![2.0, 1.0, 3.0, 4.0])?;
    let rhs = DenseMatrix::new(2, 1, vec![5.0, 6.0])?;
    ensure(
        real_triangular_solve(&tri, &rhs, 0, true, false).is_err(),
        "tri k=0",
    )?;
    ensure(
        real_triangular_solve(&tri, &rhs, 3, true, false).is_err(),
        "tri k>dim",
    )?;
    ensure(
        real_triangular_solve(&tri, &DenseMatrix::zeros(1, 1), 2, true, false).is_err(),
        "tri b.rows<k",
    )?;
    for (upper, trans) in [(true, false), (true, true), (false, false), (false, true)] {
        let s = real_triangular_solve(&tri, &rhs, 2, upper, trans)?;
        ensure(s.rows == 2, "real tri solve")?;
    }
    let ztri = DenseMatrix::zeros(2, 2);
    ensure(
        real_triangular_solve(&ztri, &rhs, 2, true, false).is_err(),
        "backsolve zero diag",
    )?;
    ensure(
        real_triangular_solve(&ztri, &rhs, 2, false, false).is_err(),
        "forwardsolve zero diag",
    )?;

    // Real QR (`LAPACK = false` & `true`, rank-deficient, helpers)
    let x_mat = DenseMatrix::new(
        4,
        3,
        vec![
            1.0, 2.0, -1.0, 0.5, // col 0 (`alpha > 0`)
            2.0, 4.0, -2.0, 1.0, // col 1 (collinear with col 0!)
            -1.0, 0.0, 3.0, 2.0, // col 2 (`alpha <= 0` after pivot)
        ],
    )?;
    for use_lapack in [false, true] {
        let qrf = real_qr_pivoted(&x_mat, 1e-7, use_lapack)?;
        ensure(qrf.rank == 2, "collinear rank 2")?;
        ensure(
            real_qr_apply_q(&qrf, &DenseMatrix::zeros(2, 1), false).is_err(),
            "real qy mismatch",
        )?;
        ensure(
            real_qr_q(&qrf, false, Some(&[f64::NAN])).is_err(),
            "Dvec NaN error",
        )?;
        let q_scaled = real_qr_q(&qrf, false, Some(&[2.0, 3.0, 4.0]))?;
        ensure(q_scaled.cols == 3, "Dvec scaled Q")?;
        let q_full = real_qr_q(&qrf, true, None)?;
        let r_full = real_qr_r(&qrf, true);
        ensure(q_full.cols == 4 && r_full.rows == 4, "complete real QR")?;
        let x_rec = real_qr_x(&qrf, false, None)?;
        for idx in 0..x_mat.data.len() {
            ensure(
                (slice_get_copy(&x_rec.data, idx, 0.0) - slice_get_copy(&x_mat.data, idx, 0.0))
                    .abs()
                    < 1e-10,
                "qr.X reconstructs unpivoted X",
            )?;
        }
        let x_ext = real_qr_x(&qrf, true, Some(4))?;
        ensure(x_ext.cols == 4, "qr.X complete ncol=4")?;

        let y_vec = DenseMatrix::new(4, 1, vec![1.0, 3.0, 2.0, 4.0])?;
        let coef = real_qr_coef(&qrf, &y_vec)?;
        ensure(coef.data.iter().any(|v| v.is_nan()), "rank-def NA coef")?;
        ensure(real_qr_fitted(&qrf, &y_vec, 99).is_err(), "k too large")?;
        let fit = real_qr_fitted(&qrf, &y_vec, qrf.rank)?;
        let res = real_qr_resid(&qrf, &y_vec)?;
        for r in 0..4 {
            ensure(
                (fit.get(r, 0) + res.get(r, 0) - y_vec.get(r, 0)).abs() < 1e-11,
                "fitted + resid == y",
            )?;
        }
    }
    // Zero / diagonal real QR (`tail_sq == 0`, `r_eff == 0`)
    let qrf_id = real_qr_pivoted(&DenseMatrix::identity(2), 1e-7, false)?;
    let _ = real_qr_q(&qrf_id, false, None)?;
    let _ = real_qr_x(&qrf_id, false, Some(5))?;
    // Zero first column rotated before non-zero second column (`on == 0.0` in `real_qr_pivoted(..., false)`)
    let zero_col0 = DenseMatrix::new(2, 2, vec![0.0, 0.0, 3.0, 4.0])?;
    ensure(
        real_qr_pivoted(&zero_col0, 1e-7, false)?.rank == 1,
        "zero col0 rotated",
    )?;
    let qrf_z = real_qr_pivoted(&DenseMatrix::zeros(2, 2), 1e-7, true)?;
    let coef_z = real_qr_coef(&qrf_z, &DenseMatrix::identity(2))?;
    ensure(coef_z.data.iter().all(|v| v.is_nan()), "zero QR coef NaN")?;

    // MatrixNormKind, norm, rcond, kappa, expm
    for (spec, expected) in [
        ("O", MatrixNormKind::One),
        ("1", MatrixNormKind::One),
        ("", MatrixNormKind::One),
        ("I", MatrixNormKind::Infinity),
        ("F", MatrixNormKind::Frobenius),
        ("E", MatrixNormKind::Frobenius),
        ("M", MatrixNormKind::MaxModulus),
        ("2", MatrixNormKind::Spectral2),
    ] {
        ensure(MatrixNormKind::from_r_str(spec)? == expected, "norm parse")?;
    }
    ensure(
        MatrixNormKind::from_r_str("Z").is_err(),
        "invalid norm spec",
    )?;

    let nm_real = DenseMatrix::new(2, 2, vec![1.0, -2.0, 3.0, 4.0])?;
    let nm_cplx = ComplexMatrix::from_real(&nm_real);
    ensure(
        real_matrix_norm(&DenseMatrix::zeros(0, 2), MatrixNormKind::One)? == 0.0,
        "empty rows real norm",
    )?;
    ensure(
        real_matrix_norm(&DenseMatrix::zeros(2, 0), MatrixNormKind::One)? == 0.0,
        "empty cols real norm",
    )?;
    ensure(
        complex_matrix_norm(&ComplexMatrix::zeros(0, 2), MatrixNormKind::One)? == 0.0,
        "empty rows complex norm",
    )?;
    ensure(
        complex_matrix_norm(&ComplexMatrix::zeros(2, 0), MatrixNormKind::One)? == 0.0,
        "empty cols complex norm",
    )?;
    for kind in [
        MatrixNormKind::One,
        MatrixNormKind::Infinity,
        MatrixNormKind::Frobenius,
        MatrixNormKind::MaxModulus,
        MatrixNormKind::Spectral2,
    ] {
        let rn = real_matrix_norm(&nm_real, kind)?;
        let cn = complex_matrix_norm(&nm_cplx, kind)?;
        ensure((rn - cn).abs() < 1e-10, "real vs complex norm parity")?;
    }

    // rcond (empty err, rectangular tall & wide, triangular, zero, singular, overflow `1e-310`, regular)
    ensure(
        real_rcond(&DenseMatrix::zeros(0, 0), MatrixNormKind::One, false).is_err(),
        "empty rows real rcond",
    )?;
    ensure(
        real_rcond(&DenseMatrix::zeros(2, 0), MatrixNormKind::One, false).is_err(),
        "empty cols real rcond",
    )?;
    ensure(
        complex_rcond(&ComplexMatrix::zeros(0, 0), MatrixNormKind::One, false).is_err(),
        "empty rows complex rcond",
    )?;
    ensure(
        complex_rcond(&ComplexMatrix::zeros(2, 0), MatrixNormKind::One, false).is_err(),
        "empty cols complex rcond",
    )?;
    ensure(
        real_rcond(
            &DenseMatrix::new(3, 2, vec![1.0, 0.0, 0.0, 0.0, 2.0, 0.0])?,
            MatrixNormKind::One,
            false,
        )? > 0.4,
        "tall real rcond",
    )?;
    ensure(
        real_rcond(
            &DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 0.0, 0.0])?,
            MatrixNormKind::Infinity,
            false,
        )? > 0.4,
        "wide real rcond",
    )?;
    ensure(
        real_rcond(&DenseMatrix::zeros(2, 2), MatrixNormKind::One, false)? == 0.0,
        "zero real rcond",
    )?;
    ensure(
        real_rcond(
            &DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?,
            MatrixNormKind::One,
            false,
        )? == 0.0,
        "singular real rcond",
    )?;
    ensure(
        real_rcond(
            &DenseMatrix::new(1, 1, vec![1e-310])?,
            MatrixNormKind::One,
            false,
        )? == 0.0,
        "subnormal spd overflow inv real rcond",
    )?;
    ensure(
        real_rcond(
            &DenseMatrix::new(3, 3, vec![1.0, 0.0, 0.0, 1e200, 1.0, 0.0, 0.0, 1e200, 1.0])?,
            MatrixNormKind::One,
            false,
        )? == 0.0,
        "unit triangular overflow inv real rcond",
    )?;
    ensure(
        complex_rcond(
            &ComplexMatrix::from_real(&DenseMatrix::new(3, 2, vec![1.0, 0.0, 0.0, 0.0, 2.0, 0.0])?),
            MatrixNormKind::One,
            false,
        )? > 0.4,
        "tall complex rcond",
    )?;
    ensure(
        complex_rcond(
            &ComplexMatrix::from_real(&DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 0.0, 0.0])?),
            MatrixNormKind::One,
            false,
        )? > 0.4,
        "wide complex rcond",
    )?;
    ensure(
        complex_rcond(&ComplexMatrix::zeros(2, 2), MatrixNormKind::One, false)? == 0.0,
        "zero complex rcond",
    )?;
    ensure(
        complex_rcond(
            &ComplexMatrix::from_real(&DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?),
            MatrixNormKind::One,
            false,
        )? == 0.0,
        "singular complex rcond",
    )?;
    ensure(
        complex_rcond(
            &ComplexMatrix::new(1, 1, vec![Complex64::new(1e-310, 0.0)])?,
            MatrixNormKind::One,
            false,
        )? == 0.0,
        "overflow inv complex rcond",
    )?;

    // kappa
    ensure(
        real_kappa(&DenseMatrix::zeros(0, 0), true, MatrixNormKind::Spectral2).is_err(),
        "empty rows kappa",
    )?;
    ensure(
        real_kappa(&DenseMatrix::zeros(2, 0), true, MatrixNormKind::Spectral2).is_err(),
        "empty cols kappa",
    )?;
    let _ = real_kappa(&DenseMatrix::identity(2), true, MatrixNormKind::One)?;
    let kap_exact = real_kappa(
        &DenseMatrix::new(2, 2, vec![2.0, 0.0, 0.0, 1.0])?,
        true,
        MatrixNormKind::Spectral2,
    )?;
    ensure((kap_exact - 2.0).abs() < 1e-11, "exact 2-norm kappa == 2")?;
    ensure(
        real_kappa(
            &DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?,
            true,
            MatrixNormKind::Spectral2,
        )?
        .is_infinite(),
        "exact singular kappa == Inf",
    )?;
    ensure(
        real_kappa(
            &DenseMatrix::new(2, 2, vec![1.0, 2.0, 2.0, 4.0])?,
            false,
            MatrixNormKind::One,
        )?
        .is_infinite(),
        "approx singular kappa == Inf",
    )?;
    ensure(
        (real_kappa(&DenseMatrix::identity(2), false, MatrixNormKind::One)? - 1.0).abs() < 1e-12,
        "identity kappa == 1",
    )?;

    // real_expm (`0x0`, non-square, small norm, large norm rotation `[0, -theta; theta, 0]`)
    ensure(
        real_expm(&DenseMatrix::zeros(2, 3)).is_err(),
        "non-square expm",
    )?;
    ensure(real_expm(&DenseMatrix::zeros(0, 0))?.rows == 0, "0x0 expm")?;
    let small_a = DenseMatrix::new(2, 2, vec![0.1, 0.0, 0.0, -0.2])?;
    let exp_small = real_expm(&small_a)?;
    ensure(
        (exp_small.get(0, 0) - 0.1_f64.exp()).abs() < 1e-13
            && (exp_small.get(1, 1) - (-0.2_f64).exp()).abs() < 1e-13,
        "small diag expm",
    )?;
    let theta = 3.5_f64;
    let rot_gen = DenseMatrix::new(2, 2, vec![0.0, theta, -theta, 0.0])?;
    let rot = real_expm(&rot_gen)?;
    ensure(
        (rot.get(0, 0) - theta.cos()).abs() < 1e-12
            && (rot.get(1, 0) - theta.sin()).abs() < 1e-12
            && (rot.get(0, 1) + theta.sin()).abs() < 1e-12,
        "skew-symmetric expm == rotation matrix",
    )?;

    Ok(())
}

/// Verifies [`CscMatrix<T>`] construction, invariants, indexing, subassignment, `SpGEMM`, Cholesky, and `LU`.
#[test]
fn sparse_csc_matrix_and_factorizations_cover_all_branches() -> RookResult<()> {
    // Low-level bounds-safe slice helpers (both in-bounds and out-of-bounds!)
    let mut s_num = vec![1.0_f64, 2.0];
    ensure(
        (slice_get_copy(&s_num, 0, 9.0) - 1.0).abs() < 1e-12,
        "inbounds get",
    )?;
    ensure(
        (slice_get_copy(&s_num, 9, 9.0) - 9.0).abs() < 1e-12,
        "oob get",
    )?;
    slice_set_copy(&mut s_num, 1, 5.0);
    slice_set_copy(&mut s_num, 9, 5.0);
    slice_add_f64(&mut s_num, 0, 3.0);
    slice_add_f64(&mut s_num, 9, 3.0);
    ensure(
        (slice_get_copy(&s_num, 0, 0.0) - 4.0).abs() < 1e-12,
        "slice_add_f64",
    )?;
    let mut buckets: Vec<Vec<i32>> = vec![vec![1]];
    slice_bucket_push(&mut buckets, 0, 2);
    slice_bucket_push(&mut buckets, 9, 3);
    ensure(slice_bucket(&buckets, 0).len() == 2, "inbounds bucket")?;
    ensure(slice_bucket(&buckets, 9).is_empty(), "oob bucket")?;

    // SparseScalar trait methods on `f64` and `RLogical`
    ensure(f64::zero() == 0.0 && f64::one() == 1.0, "f64 zero/one")?;
    ensure(
        RLogical::zero() == RLogical::False && RLogical::one() == RLogical::True,
        "lgl zero/one",
    )?;
    ensure(
        RLogical::Na.is_na_scalar() && !RLogical::Na.is_zero(),
        "lgl NA",
    )?;
    ensure(
        RLogical::Na.to_f64_numeric().to_bits() == NA_REAL_BITS,
        "lgl NA -> NA_real_",
    )?;

    // CscMatrix::new all validation failures
    ensure(
        CscMatrix::<f64>::new((usize::MAX, 0), vec![0], Vec::new(), Vec::new()).is_err(),
        "nrow > i32::MAX",
    )?;
    ensure(
        CscMatrix::<f64>::new((0, usize::MAX), vec![0], Vec::new(), Vec::new()).is_err(),
        "ncol > i32::MAX",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![0, 0], Vec::new(), Vec::new()).is_err(),
        "p len != ncol+1",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![0, 1, 1], vec![0], Vec::new()).is_err(),
        "i.len != x.len",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![1, 1, 1], vec![0], vec![1.0]).is_err(),
        "p[0] != 0",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![0, 2, 1], vec![0], vec![1.0]).is_err(),
        "non-monotonic p",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![0, 0, 2], vec![0], vec![1.0]).is_err(),
        "p[ncol] != nnz",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![0, 1, 1], vec![-1], vec![1.0]).is_err(),
        "row < 0",
    )?;
    ensure(
        CscMatrix::<f64>::new((2, 2), vec![0, 1, 1], vec![2], vec![1.0]).is_err(),
        "row >= nrow",
    )?;
    ensure(
        CscMatrix::<f64>::new((3, 1), vec![0, 2], vec![1, 1], vec![1.0, 2.0]).is_err(),
        "duplicate unsorted rows",
    )?;

    // zeros, diagonal, identity
    ensure(
        CscMatrix::<f64>::zeros(usize::MAX, 1).is_err(),
        "zeros nrow err",
    )?;
    ensure(
        CscMatrix::<f64>::zeros(1, usize::MAX).is_err(),
        "zeros ncol err",
    )?;
    ensure(
        CscMatrix::<f64>::diagonal(usize::MAX, &[1.0]).is_err(),
        "diag n err",
    )?;
    ensure(
        CscMatrix::<f64>::diagonal(0, &[1.0, 2.0]).is_err(),
        "diag(0) err",
    )?;
    ensure(
        CscMatrix::<f64>::diagonal(0, &[])?.nrow() == 0,
        "diag(0) ok",
    )?;
    ensure(
        CscMatrix::<f64>::diagonal(3, &[1.0, 2.0]).is_err(),
        "diag mismatch",
    )?;
    let d_sparse = CscMatrix::diagonal(3, &[2.0, 0.0, 5.0])?;
    ensure(
        d_sparse.nnz_stored() == 2 && d_sparse.ncol() == 3,
        "diag drops zero",
    )?;
    ensure(CscMatrix::<f64>::identity(0)?.nnz_stored() == 0, "id(0)")?;
    ensure(CscMatrix::<f64>::identity(3)?.nnz_stored() == 3, "id(3)")?;

    // Triplets (`f64` + `RLogical`, duplicate combine, `drop_zeros = true/false`, errors)
    ensure(
        CscMatrix::<f64>::from_triplets((usize::MAX, 1), &[], &[], &[], true).is_err(),
        "triplet nrow err",
    )?;
    ensure(
        CscMatrix::<f64>::from_triplets((1, usize::MAX), &[], &[], &[], true).is_err(),
        "triplet ncol err",
    )?;
    ensure(
        CscMatrix::<f64>::from_triplets((2, 2), &[0], &[0, 1], &[1.0], true).is_err(),
        "triplet i/j len err",
    )?;
    ensure(
        CscMatrix::<f64>::from_triplets((2, 2), &[0, 1], &[0, 1], &[1.0], true).is_err(),
        "triplet vals len err",
    )?;
    ensure(
        CscMatrix::<f64>::from_triplets((2, 2), &[2], &[0], &[1.0], true).is_err(),
        "triplet row oob",
    )?;
    ensure(
        CscMatrix::<f64>::from_triplets((2, 2), &[0], &[2], &[1.0], true).is_err(),
        "triplet col oob",
    )?;
    let trip = CscMatrix::from_triplets(
        (3, 2),
        &[2, 0, 0, 1, 1],
        &[0, 0, 0, 1, 1],
        &[4.0, 1.5, 2.5, 3.0, -3.0],
        true,
    )?;
    ensure(
        trip.get(0, 0)? == 4.0 && trip.get(1, 1)? == 0.0 && trip.nnz_stored() == 2,
        "triplet sum+drop",
    )?;
    ensure(trip.get(9, 0).is_err(), "get row oob")?;
    ensure(trip.get(0, 9).is_err(), "get col oob")?;
    let trip_keep = CscMatrix::from_triplets(
        (3, 1),
        &[0, 0, 1, 2],
        &[0, 0, 0, 0],
        &[1.0, -1.0, 0.0, 5.0],
        false,
    )?;
    ensure(
        trip_keep.nnz_stored() == 3,
        "explicit zeros + nonzero retained",
    )?;
    ensure(
        trip_keep.nnzero(Some(true)) == Some(1),
        "f64 nnzero skips explicit zero",
    )?;
    ensure(
        trip_keep.drop_explicit_zeros().nnz_stored() == 1,
        "drop_explicit_zeros keeps 5.0",
    )?;
    ensure(trip_keep.to_f64_csc().nnz_stored() == 1, "f64 to_f64_csc")?;
    ensure(
        trip_keep.get_submatrix(&[1, 2], &[0])?.nnz_stored() == 1,
        "submatrix skips explicit zero",
    )?;

    let lgc_keep = CscMatrix::from_triplets(
        (2, 1),
        &[0, 1],
        &[0, 0],
        &[RLogical::False, RLogical::True],
        false,
    )?;
    ensure(
        lgc_keep.nnzero(Some(true)) == Some(1),
        "lgc nnzero skips FALSE",
    )?;
    ensure(
        lgc_keep.drop_explicit_zeros().nnz_stored() == 1,
        "lgc drop_explicit_zeros",
    )?;
    ensure(
        lgc_keep.to_f64_csc().nnz_stored() == 1,
        "lgc False -> 0.0 pruned",
    )?;
    ensure(
        lgc_keep.get_submatrix(&[0, 1], &[0])?.nnz_stored() == 1,
        "lgc submatrix skips FALSE",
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
    ensure(lgc.nnzero(Some(true)) == Some(2), "nnzero na=TRUE")?;
    ensure(lgc.nnzero(Some(false)) == Some(1), "nnzero na=FALSE")?;
    ensure(lgc.nnzero(None).is_none(), "nnzero na=NA with NA")?;
    ensure(trip.nnzero(None) == Some(2), "nnzero na=NA without NA")?;
    let lgc_num = lgc.to_f64_csc();
    ensure(
        lgc_num.get(0, 0)? == 1.0 && lgc_num.get(1, 1)?.to_bits() == NA_REAL_BITS,
        "lgCMatrix -> dgCMatrix",
    )?;

    // Dense <-> CSC
    ensure(
        CscMatrix::<f64>::from_dense_col_major(usize::MAX, 2, &[]).is_err(),
        "dense overflow",
    )?;
    ensure(
        CscMatrix::<f64>::from_dense_col_major(2, 2, &[1.0]).is_err(),
        "dense len err",
    )?;
    ensure(
        CscMatrix::<f64>::from_dense_col_major(usize::MAX, 0, &[]).is_err(),
        "dense nrow > i32",
    )?;
    ensure(
        CscMatrix::<f64>::from_dense_col_major(0, usize::MAX, &[]).is_err(),
        "dense ncol > i32",
    )?;
    let dm = DenseMatrix::new(2, 3, vec![1.0, 0.0, 0.0, 2.0, 3.0, 4.0])?;
    let csc_dm = CscMatrix::from_dense_matrix(&dm)?;
    ensure(csc_dm.to_dense_matrix() == dm, "dense roundtrip")?;
    ensure(csc_dm.transpose().transpose() == csc_dm, "t(t(A)) == A")?;

    // Submatrix `[` and `[<-`
    ensure(csc_dm.get_submatrix(&[9], &[0]).is_err(), "sub row oob")?;
    ensure(csc_dm.get_submatrix(&[0], &[9]).is_err(), "sub col oob")?;
    let sub = csc_dm.get_submatrix(&[1, 0, 1], &[2, 0])?;
    ensure(
        sub.dim() == (3, 2)
            && sub.get(0, 0)? == 4.0
            && sub.get(1, 1)? == 1.0
            && sub.get(2, 0)? == 4.0,
        "2D submatrix with permutation & duplicate",
    )?;

    let mut mut_csc = trip_keep; // col 0 has rows [0 (0.0), 1 (0.0), 2 (5.0)], plus test keeping old row < upd_r!
    mut_csc.set_submatrix(&[2], &[0], &[9.0])?;
    let mut mut_csc2 =
        CscMatrix::from_triplets((4, 3), &[0, 3, 2], &[0, 0, 2], &[3.0, 9.0, 4.0], true)?;
    mut_csc2.set_submatrix(&[1], &[0], &[8.0])?; // `old_r = 0 < upd_r = 1`, AND `old_r = 3` after `upd_idx == dedup_updates.len()`!
    ensure(
        mut_csc2.get(0, 0)? == 3.0 && mut_csc2.get(1, 0)? == 8.0 && mut_csc2.get(3, 0)? == 9.0,
        "keep old_r before and after upd_r",
    )?;

    let mut mut_csc = csc_dm.clone();
    ensure(
        mut_csc.set_submatrix(&[9], &[0], &[1.0]).is_err(),
        "set row oob",
    )?;
    ensure(
        mut_csc.set_submatrix(&[0], &[9], &[1.0]).is_err(),
        "set col oob",
    )?;
    mut_csc.set_submatrix(&[], &[0], &[])?;
    ensure(
        mut_csc
            .set_submatrix(&[0, 1], &[0, 1], &[1.0, 2.0])
            .is_err(),
        "set len err",
    )?;
    mut_csc.set_entry(0, 0, 0.0)?; // delete existing
    mut_csc.set_entry(1, 0, 7.0)?; // insert new
    mut_csc.set_submatrix(&[0, 0, 1], &[2], &[8.0, 9.0, 5.0])?; // duplicate row last-write-wins + overwrite
    mut_csc.set_submatrix(&[0, 1], &[1], &[6.0])?; // recycle-1
    ensure(
        mut_csc.get(0, 0)? == 0.0
            && mut_csc.get(1, 0)? == 7.0
            && mut_csc.get(0, 2)? == 9.0
            && mut_csc.get(0, 1)? == 6.0,
        "set_submatrix invariants",
    )?;
    // Verify CSC structural validity holds after mutations
    let _ = CscMatrix::new(
        mut_csc.dim,
        mut_csc.p.clone(),
        mut_csc.i.clone(),
        mut_csc.x.clone(),
    )?;

    // rowSums, colSums, matmul_dense_rhs, matmul_dense_lhs, spgemm, crossprod, tcrossprod (including NA)
    let na = f64::from_bits(NA_REAL_BITS);
    let csc_na = CscMatrix::from_triplets((2, 2), &[0, 1], &[0, 1], &[2.0, na], true)?;
    ensure(csc_na.nnzero(Some(true)) == Some(2), "f64 nnzero NA=TRUE")?;
    ensure(csc_na.nnzero(Some(false)) == Some(1), "f64 nnzero NA=FALSE")?;
    ensure(csc_na.nnzero(None).is_none(), "f64 nnzero NA=NA")?;
    ensure(
        csc_na.col_sums(true) == vec![2.0, 0.0],
        "colSums na.rm=TRUE",
    )?;
    ensure(
        slice_get_copy(&csc_na.col_sums(false), 1, 0.0).to_bits() == NA_REAL_BITS,
        "colSums na.rm=FALSE",
    )?;
    ensure(
        csc_na.row_sums(true) == vec![2.0, 0.0],
        "rowSums na.rm=TRUE",
    )?;
    ensure(
        slice_get_copy(&csc_na.row_sums(false), 1, 0.0).to_bits() == NA_REAL_BITS,
        "rowSums na.rm=FALSE",
    )?;

    ensure(
        csc_dm.matmul_dense_rhs(&DenseMatrix::zeros(2, 2)).is_err(),
        "sp*dense err",
    )?;
    ensure(
        csc_dm.matmul_dense_lhs(&DenseMatrix::zeros(2, 3)).is_err(),
        "dense*sp err",
    )?;
    ensure(
        csc_dm.spgemm(&CscMatrix::zeros(2, 2)?).is_err(),
        "sp*sp err",
    )?;

    let rhs_d = DenseMatrix::new(3, 2, vec![1.0, 2.0, 3.0, 0.0, 4.0, 5.0])?;
    let sp_d = csc_dm.matmul_dense_rhs(&rhs_d)?;
    let sp_d_ref = rook_rt::linalg::matmul(&dm, &rhs_d)?;
    ensure(sp_d == sp_d_ref, "sparse %*% dense parity")?;

    let lhs_d = DenseMatrix::new(2, 2, vec![3.0, -1.0, 2.0, 5.0])?;
    let d_sp = csc_dm.matmul_dense_lhs(&lhs_d)?;
    let d_sp_ref = rook_rt::linalg::matmul(&lhs_d, &dm)?;
    ensure(d_sp == d_sp_ref, "dense %*% sparse parity")?;

    // NA propagation paths in sparse-dense & SpGEMM
    let d_with_zero_and_na = DenseMatrix::new(2, 2, vec![0.0, 0.0, na, 1.0])?;
    let prod_na_rhs = csc_na.matmul_dense_rhs(&d_with_zero_and_na)?;
    ensure(
        prod_na_rhs.get(1, 0).to_bits() == NA_REAL_BITS,
        "NA * 0 == NA",
    )?;
    ensure(
        prod_na_rhs.get(0, 1).to_bits() == NA_REAL_BITS,
        "2 * NA == NA",
    )?;
    let prod_na_lhs = csc_na.matmul_dense_lhs(&d_with_zero_and_na)?;
    ensure(
        prod_na_lhs.get(0, 0).to_bits() == NA_REAL_BITS,
        "NA lhs * sparse",
    )?;
    let prod_fin_lhs_na_sp = csc_na.matmul_dense_lhs(&DenseMatrix::identity(2))?;
    ensure(
        prod_fin_lhs_na_sp.get(1, 1).to_bits() == NA_REAL_BITS,
        "finite lhs * NA sparse",
    )?;

    let sp_rhs = CscMatrix::from_dense_matrix(&rhs_d)?;
    let sp_prod = csc_dm.spgemm(&sp_rhs)?;
    ensure(sp_prod.to_dense_matrix() == sp_d_ref, "SpGEMM parity")?;
    let sp_na_prod = csc_na.spgemm(&CscMatrix::from_triplets(
        (2, 2),
        &[0, 1],
        &[0, 1],
        &[1.0, na],
        true,
    )?)?;
    ensure(sp_na_prod.get(0, 1)?.is_nan(), "SpGEMM NA rhs")?;
    let sp_na_lhs_prod = csc_na.spgemm(&CscMatrix::identity(2)?)?;
    ensure(sp_na_lhs_prod.get(1, 1)?.is_nan(), "SpGEMM NA lhs")?;
    // NA in row 0 col 0 followed by finite in row 0 col 1 (`a_val.is_finite() && !prev.is_finite()`)
    let csc_na_then_fin = CscMatrix::from_triplets((1, 2), &[0, 0], &[0, 1], &[na, 3.0], true)?;
    let rhs_two_ones = DenseMatrix::new(2, 1, vec![1.0, 2.0])?;
    ensure(
        csc_na_then_fin
            .matmul_dense_rhs(&rhs_two_ones)?
            .get(0, 0)
            .to_bits()
            == NA_REAL_BITS,
        "NA + finite in same row",
    )?;
    // Two non-finite entries in the same column of `rhs` in `spgemm` (`marker == stamp` in non-finite branch)
    let rhs_two_na_same_col = CscMatrix::from_triplets((2, 1), &[0, 1], &[0, 0], &[na, na], true)?;
    ensure(
        csc_dm
            .get_submatrix(&[0, 1], &[0, 1])?
            .spgemm(&rhs_two_na_same_col)?
            .get(0, 0)?
            .is_nan(),
        "SpGEMM two NA in same rhs col",
    )?;
    ensure(
        sparse_solve(
            &CscMatrix::from_triplets((2, 2), &[0], &[1], &[1.0], true)?,
            None,
        )
        .is_err(),
        "sparse_solve singular non-symmetric LU error",
    )?;

    let cp_sp = csc_dm.crossprod(None)?;
    ensure(
        cp_sp.to_dense_matrix() == rook_rt::linalg::crossprod(&dm, &dm)?,
        "sparse crossprod(x)",
    )?;
    let cp_sp2 = csc_dm.crossprod(Some(&csc_dm))?;
    ensure(cp_sp2 == cp_sp, "sparse crossprod(x, y)")?;
    let tcp_sp = csc_dm.tcrossprod(None)?;
    ensure(
        tcp_sp.to_dense_matrix() == rook_rt::linalg::tcrossprod(&dm, &dm)?,
        "sparse tcrossprod(x)",
    )?;
    ensure(
        csc_dm.tcrossprod(Some(&csc_dm))? == tcp_sp,
        "sparse tcrossprod(x, y)",
    )?;

    // Symmetry checks + Sparse Cholesky (with fill-in!) + Sparse LU (with pivoting & fill-in!) + sparse_solve
    ensure(!csc_dm.is_symmetric_finite(1e-12), "rect not symmetric")?;
    ensure(!csc_na.is_symmetric_finite(1e-12), "NA not symmetric")?;
    let asym1 = CscMatrix::from_triplets((2, 2), &[0, 1], &[1, 1], &[1.0, 2.0], true)?;
    ensure(
        !asym1.is_symmetric_finite(1e-12),
        "upper-only not symmetric",
    )?;
    let asym2 = CscMatrix::from_triplets((2, 2), &[1, 1], &[0, 1], &[1.0, 2.0], true)?;
    ensure(
        !asym2.is_symmetric_finite(1e-12),
        "lower-only not symmetric",
    )?;
    let asym3 = CscMatrix::from_triplets((2, 2), &[0, 1], &[1, 0], &[1.0, 3.0], true)?;
    ensure(
        !asym3.is_symmetric_finite(1e-12),
        "unequal off-diag not symmetric",
    )?;
    let asym4 = CscMatrix::from_triplets((2, 2), &[1], &[0], &[1.0], true)?;
    ensure(
        !asym4.is_symmetric_finite(1e-12),
        "col0 non-empty vs trans col0 empty",
    )?;

    // Cancellation (`l_km == 0`, `u_jk == 0`, `v == 0`) & dense multi-path DFS in Cholesky and LU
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

    ensure(sparse_cholesky(&csc_dm).is_err(), "non-square chol")?;
    ensure(sparse_cholesky(&asym1).is_err(), "non-sym chol")?;
    let indef = CscMatrix::diagonal(2, &[2.0, -1.0])?;
    ensure(sparse_cholesky(&indef).is_err(), "indefinite chol")?;

    // Arrowhead + chain 6x6 SPD matrix (creates elimination-tree fill-in!)
    let mut rows_spd = Vec::new();
    let mut cols_spd = Vec::new();
    let mut vals_spd = Vec::new();
    for i in 0..6_usize {
        rows_spd.push(i);
        cols_spd.push(i);
        vals_spd.push(10.0);
        if i > 0 {
            rows_spd.extend_from_slice(&[0, i, i.saturating_sub(1), i]);
            cols_spd.extend_from_slice(&[i, 0, i, i.saturating_sub(1)]);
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

    // Sparse LU: `0x0`, non-square, non-finite, singular, indefinite fallback, and general non-symmetric with pivoting!
    ensure(
        sparse_lu(&CscMatrix::zeros(0, 0)?)?.perm.is_empty(),
        "0x0 sparse LU",
    )?;
    ensure(sparse_lu(&csc_dm).is_err(), "non-square LU")?;
    ensure(sparse_lu(&csc_na).is_err(), "NA sparse LU")?;
    ensure(
        sparse_lu(&CscMatrix::zeros(3, 3)?).is_err(),
        "singular sparse LU",
    )?;

    // Indefinite symmetric system solved via `sparse_solve` fallback to `sparse_lu`
    let sol_indef = sparse_solve(&indef, None)?;
    ensure(
        (sol_indef.get(0, 0) - 0.5).abs() < 1e-12 && (sol_indef.get(1, 1) - -1.0).abs() < 1e-12,
        "indefinite sparse_solve fallback",
    )?;

    // Non-symmetric 4x4 with zero diagonal entries forcing row pivoting & multi-level DFS reach!
    let gen_a = CscMatrix::from_dense_col_major(
        4,
        4,
        &[
            0.0, 2.0, 1.0, 0.5, // col 0 (zero at (0,0) -> pivots!)
            3.0, 1.0, 0.0, -1.0, // col 1
            1.0, -2.0, 4.0, 1.0, // col 2
            0.5, 0.0, 2.0, 5.0, // col 3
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
    for r in 0..4 {
        ensure(
            (check_lu.get(r, 0) - rhs4.get(r, 0)).abs() < 1e-11,
            "general sparse LU solve A * x == b",
        )?;
    }
    ensure(
        sparse_solve(&csc_dm, None).is_err(),
        "sparse_solve non-square",
    )?;
    ensure(
        sparse_solve(&gen_a, Some(&DenseMatrix::zeros(2, 1))).is_err(),
        "sparse_solve rhs mismatch",
    )?;
    let qrc = rook_rt::linalg::qr_compact(&rhs4)?;
    let qmat = rook_rt::linalg::qr_materialize_q(&qrc)?;
    ensure(
        qmat.rows == 4 && qmat.cols == 1,
        "linalg qr_compact and qr_materialize_q wrapper parity",
    )?;

    Ok(())
}
