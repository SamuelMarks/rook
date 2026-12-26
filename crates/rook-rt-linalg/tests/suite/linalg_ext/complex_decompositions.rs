// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and mathematical parity tests for complex `BLAS`/`LAPACK` decompositions in `rook-rt-linalg`.

use core::ops::{Add, Div, Mul, Neg, Sub};
use rook_core::RComplex;
use rook_error::{RookResult, ensure};
use rook_rt_linalg::{
    CleanRoomComplexLapack, Complex64, ComplexLapackBackend, ComplexMatrix,
    ExternalComplexLapackProvider, MatrixNormKind, clean_room_complex_lu,
    clean_room_complex_lu_solve, clean_room_zgemm_finite, complex_crossprod, complex_det,
    complex_eigen, complex_invert, complex_matmul, complex_matrix_norm, complex_qr, complex_rcond,
    complex_schur, complex_solve, complex_svd, complex_tcrossprod, complex_triangular_solve,
    usize_to_f64,
};

/// Mock `cblas_zgemm` writing sentinel elements for provider FFI testing.
///
/// # Arguments
/// * `_order`, `_trans_a`, `_trans_b`, `m`, `n`, `_k` - Layout, transpose flags, and dimensions.
/// * `_alpha`, `_a`, `_lda`, `_b`, `_ldb`, `_beta`, `c`, `_ldc` - Scalar/matrix buffers and strides.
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
/// * `_m`, `_n`, `_a`, `_lda`, `_ipiv`, `info` - `zgetrf_` arguments.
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
/// * `_m`, `_n`, `_a`, `_lda`, `_ipiv`, `info` - `zgetrf_` arguments.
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
/// * `_m`, `n`, `_a`, `_lda`, `ipiv`, `info` - `zgetrf_` arguments.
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
        for idx in 0..dim {
            ipiv.add(idx)
                .write(i32::try_from(idx.saturating_add(1)).unwrap_or(1));
        }
        info.write(0);
    }
}

/// Mock `zgetrf_` succeeding (`info = 0`) with well-conditioned diagonal.
///
/// # Arguments
/// * `_m`, `n`, `a`, `_lda`, `ipiv`, `info` - `zgetrf_` arguments.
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
        for idx in 0..dim {
            ipiv.add(idx)
                .write(i32::try_from(idx.saturating_add(1)).unwrap_or(1));
            a.add(idx.saturating_mul(dim).saturating_add(idx))
                .write(Complex64::new(2.0, 0.0));
        }
        info.write(0);
    }
}

/// Mock `zgetrs_` failing (`info = -3`).
///
/// # Arguments
/// * `_trans`, `_n`, `_nrhs`, `_a`, `_lda`, `_ipiv`, `_b`, `_ldb`, `info` - `zgetrs_` arguments.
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
/// * `_trans`, `_n`, `_nrhs`, `_a`, `_lda`, `_ipiv`, `_b`, `_ldb`, `info` - `zgetrs_` arguments.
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

/// Helper computing `max |A - B|` between two [`ComplexMatrix`] values.
///
/// # Arguments
/// * `lhs` - First complex matrix.
/// * `rhs` - Second complex matrix.
///
/// # Returns
/// Maximum elementwise modulus difference.
fn complex_mat_diff(lhs: &ComplexMatrix, rhs: &ComplexMatrix) -> f64 {
    lhs.data
        .iter()
        .zip(&rhs.data)
        .fold(0.0_f64, |acc, (left, right)| {
            acc.max(left.sub(*right).abs())
        })
}

/// Verifies [`Complex64`] arithmetic, Smith division, principal square root, and [`ComplexMatrix`] accessors.
///
/// # Returns
/// `Ok(())` when all scalar and matrix invariants hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn complex_scalars_and_matrix_accessors_cover_all_branches() -> RookResult<()> {
    ensure((usize_to_f64(7) - 7.0).abs() < 1e-12, "small usize_to_f64")?;
    ensure(usize_to_f64(usize::MAX) > 1e9, "large usize_to_f64")?;

    let first_z = Complex64::new(3.0, 4.0);
    let second_z = Complex64::new(1.0, -2.0);
    let r_cplx = first_z.to_rcomplex();
    ensure(
        Complex64::from_rcomplex(r_cplx) == first_z,
        "RComplex roundtrip",
    )?;
    ensure(
        Complex64::from_rcomplex(RComplex::NA).re.is_nan(),
        "NA complex",
    )?;
    ensure(first_z.is_finite(), "first_z finite")?;
    ensure(!Complex64::new(f64::NAN, 0.0).is_finite(), "re NaN")?;
    ensure(!Complex64::new(0.0, f64::INFINITY).is_finite(), "im Inf")?;
    ensure(first_z.conj() == Complex64::new(3.0, -4.0), "conj")?;
    ensure((first_z.abs() - 5.0).abs() < 1e-12, "abs")?;
    ensure((first_z.abs_sq() - 25.0).abs() < 1e-12, "abs_sq")?;
    ensure(first_z.add(second_z) == Complex64::new(4.0, 2.0), "add")?;
    ensure(first_z.sub(second_z) == Complex64::new(2.0, 6.0), "sub")?;
    ensure(first_z.neg() == Complex64::new(-3.0, -4.0), "neg")?;
    ensure(first_z.scale(2.0) == Complex64::new(6.0, 8.0), "scale")?;
    let prod = first_z.mul(second_z);
    ensure(
        (prod.re - 11.0).abs() < 1e-12 && (prod.im - -2.0).abs() < 1e-12,
        "mul",
    )?;
    let q_re_dom = prod.div(Complex64::new(3.0, 1.0));
    ensure(
        q_re_dom.mul(Complex64::new(3.0, 1.0)).sub(prod).abs() < 1e-12,
        "div re>=im",
    )?;
    let q_im_dom = prod.div(second_z);
    ensure(q_im_dom.sub(first_z).abs() < 1e-12, "div |re|<|im|")?;
    ensure(!first_z.div(Complex64::ZERO).is_finite(), "div by zero")?;

    ensure(Complex64::ZERO.sqrt() == Complex64::ZERO, "sqrt(0)")?;
    for cand in [
        Complex64::new(3.0, 4.0),
        Complex64::new(-3.0, 4.0),
        Complex64::new(-3.0, -4.0),
        Complex64::new(-4.0, 0.0),
    ] {
        let root = cand.sqrt();
        ensure(root.mul(root).sub(cand).abs() < 1e-12, "sqrt^2 == z")?;
    }

    ensure(
        ComplexMatrix::new(usize::MAX, 2, Vec::new()).is_err(),
        "overflow",
    )?;
    ensure(
        ComplexMatrix::new(2, 2, vec![Complex64::ONE]).is_err(),
        "len mismatch",
    )?;
    let mut cmat = ComplexMatrix::identity(2);
    cmat.set(0, 1, Complex64::I);
    cmat.set(99, 99, Complex64::ONE);
    ensure(cmat.get(99, 99) == Complex64::ZERO, "oob get")?;
    ensure(cmat.transpose().get(1, 0) == Complex64::I, "transpose")?;
    ensure(
        cmat.adjoint().get(1, 0) == Complex64::new(0.0, -1.0),
        "adjoint",
    )?;
    cmat.ensure_all_finite("test")?;
    ensure(cmat.ensure_square("test")? == 2, "square ok")?;
    ensure(
        ComplexMatrix::zeros(2, 3).ensure_square("test").is_err(),
        "non-square",
    )?;
    let mut bad_cmat = cmat;
    bad_cmat.set(0, 0, Complex64::new(f64::NAN, 0.0));
    ensure(bad_cmat.ensure_all_finite("test").is_err(), "non-finite")
}

/// Verifies [`CleanRoomComplexLapack`] and [`ExternalComplexLapackProvider`] mock/FFI error branches.
///
/// # Returns
/// `Ok(())` when all provider branches pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn complex_external_and_clean_room_providers_cover_all_branches() -> RookResult<()> {
    let mut cmat = ComplexMatrix::identity(2);
    cmat.set(0, 1, Complex64::I);

    let clean = CleanRoomComplexLapack;
    let c_prod = clean.zgemm_finite(&cmat, false, &cmat, false);
    ensure(c_prod.rows == 2 && c_prod.cols == 2, "clean zgemm")?;
    let c_sol = clean.zsolve_square(&cmat, &ComplexMatrix::identity(2))?;
    ensure(
        complex_mat_diff(
            &clean_room_zgemm_finite(&cmat, false, &c_sol, false),
            &ComplexMatrix::identity(2),
        ) < 1e-12,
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
        (mock_neg
            .zgemm_finite(&cmat, false, &cmat, false)
            .get(0, 0)
            .re
            - 42.0)
            .abs()
            <= 1e-12,
        "mock zgemm untransposed called",
    )?;
    ensure(
        (mock_neg.zgemm_finite(&cmat, true, &cmat, true).get(0, 0).re - 42.0).abs() <= 1e-12,
        "mock zgemm called",
    )?;

    verify_external_complex_solve_faults(&mock_neg, &cmat)
}

/// Exercises `zsolve_square` overflow, empty, negative/positive `INFO`, and near-singular pivot branches.
///
/// # Arguments
/// * `mock_neg` - Provider configured with `mock_zgetrf_neg_info`.
/// * `cmat` - Sample `2 x 2` invertible complex matrix.
///
/// # Returns
/// `Ok(())` when all fault branches pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_external_complex_solve_faults(
    mock_neg: &ExternalComplexLapackProvider,
    cmat: &ComplexMatrix,
) -> RookResult<()> {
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
            .zsolve_square(cmat, &ComplexMatrix::zeros(2, 0))?
            .cols
            == 0,
        "0-rhs zsolve",
    )?;
    ensure(
        mock_neg.zsolve_square(cmat, cmat).is_err(),
        "zgetrf info < 0",
    )?;

    let mock_pos =
        ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_pos_info, mock_zgetrs_ok);
    ensure(
        mock_pos.zsolve_square(cmat, cmat).is_err(),
        "zgetrf info > 0",
    )?;

    let mock_rs_fail =
        ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_ok, mock_zgetrs_fail);
    ensure(
        mock_rs_fail.zsolve_square(cmat, cmat).is_err(),
        "zgetrs info != 0",
    )?;

    let mock_ok = ExternalComplexLapackProvider::new(mock_zgemm, mock_zgetrf_ok, mock_zgetrs_ok);
    ensure(mock_ok.zsolve_square(cmat, cmat).is_ok(), "zgetrs ok")?;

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

/// Verifies non-square and `NaN` error guards across all complex `LAPACK` entrypoints.
///
/// # Arguments
/// * `mat_a` - Reference `2 x 2` finite complex matrix.
/// * `mat_b` - Reference `2 x 2` finite RHS complex matrix.
/// * `nan_mat` - `2 x 2` complex matrix containing `NaN`.
///
/// # Returns
/// `Ok(())` when all error guards reject malformed inputs.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_complex_error_guards(
    mat_a: &ComplexMatrix,
    mat_b: &ComplexMatrix,
    nan_mat: &ComplexMatrix,
) -> RookResult<()> {
    let rect_c = ComplexMatrix::zeros(2, 3);
    ensure(clean_room_complex_lu(&rect_c).is_err(), "lu non-square")?;
    ensure(clean_room_complex_lu(nan_mat).is_err(), "lu nan")?;
    ensure(
        clean_room_complex_lu_solve(&rect_c, mat_b).is_err(),
        "lu solve non-square",
    )?;
    ensure(
        clean_room_complex_lu_solve(nan_mat, mat_b).is_err(),
        "lu solve nan a",
    )?;
    ensure(
        clean_room_complex_lu_solve(mat_a, nan_mat).is_err(),
        "lu solve nan b",
    )?;
    ensure(complex_solve(&rect_c, mat_b).is_err(), "solve non-square")?;
    ensure(complex_solve(nan_mat, mat_b).is_err(), "solve nan a")?;
    ensure(complex_solve(mat_a, nan_mat).is_err(), "solve nan b")?;
    ensure(complex_invert(&rect_c).is_err(), "invert non-square")?;
    ensure(complex_det(&rect_c).is_err(), "det non-square")?;
    ensure(complex_det(nan_mat).is_err(), "det nan")?;
    ensure(
        complex_triangular_solve(nan_mat, mat_b, 2, true, false).is_err(),
        "tri nan a",
    )?;
    ensure(
        complex_triangular_solve(mat_a, nan_mat, 2, true, false).is_err(),
        "tri nan b",
    )?;
    ensure(complex_qr(nan_mat, 1e-7, false).is_err(), "qr nan")?;
    ensure(complex_svd(nan_mat).is_err(), "svd nan")?;
    ensure(complex_schur(&rect_c).is_err(), "schur non-square")?;
    ensure(complex_schur(nan_mat).is_err(), "schur nan")?;
    ensure(complex_eigen(&rect_c, None).is_err(), "eigen non-square")?;
    ensure(complex_eigen(nan_mat, None).is_err(), "eigen nan")?;
    ensure(
        complex_matrix_norm(nan_mat, MatrixNormKind::One).is_err(),
        "norm nan",
    )?;
    ensure(
        complex_rcond(nan_mat, MatrixNormKind::One, false).is_err(),
        "rcond nan",
    )
}

/// Verifies complex multiplication, `LU`, `solve`, `invert`, `det`, and `complex_triangular_solve`.
///
/// # Returns
/// `Ok(())` when all identities and edge cases pass.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
#[test]
fn complex_matmul_lu_solve_and_triangular_cover_all_branches() -> RookResult<()> {
    let mat_a = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(1.0, 2.0),
            Complex64::new(3.0, -1.0),
            Complex64::new(2.0, 0.5),
            Complex64::new(4.0, 1.0),
        ],
    )?;
    let mat_b = ComplexMatrix::new(
        2,
        2,
        vec![
            Complex64::new(2.0, -1.0),
            Complex64::ZERO,
            Complex64::new(0.5, 1.5),
            Complex64::new(1.0, 1.0),
        ],
    )?;

    ensure(
        complex_matmul(&ComplexMatrix::zeros(2, 3), &ComplexMatrix::zeros(2, 2)).is_err()
            && complex_crossprod(&ComplexMatrix::zeros(2, 3), &ComplexMatrix::zeros(3, 2)).is_err()
            && complex_tcrossprod(&ComplexMatrix::zeros(2, 3), &ComplexMatrix::zeros(2, 2))
                .is_err(),
        "matmul/crossprod/tcrossprod mismatch",
    )?;
    let prod_ab = complex_matmul(&mat_a, &mat_b)?;
    ensure(
        complex_mat_diff(
            &prod_ab,
            &clean_room_zgemm_finite(&mat_a, false, &mat_b, false),
        ) < 1e-12
            && complex_mat_diff(
                &complex_crossprod(&mat_a, &mat_b)?,
                &clean_room_zgemm_finite(&mat_a, true, &mat_b, false),
            ) < 1e-12
            && complex_mat_diff(
                &complex_tcrossprod(&mat_a, &mat_b)?,
                &clean_room_zgemm_finite(&mat_a, false, &mat_b, true),
            ) < 1e-12,
        "zgemm/crossprod/tcrossprod parity",
    )?;

    let mut nan_mat = mat_a.clone();
    nan_mat.set(0, 0, Complex64::new(f64::NAN, 0.0));
    ensure(
        !complex_matmul(&nan_mat, &mat_b)?.get(0, 0).is_finite()
            && !complex_matmul(&mat_a, &nan_mat)?.get(0, 0).is_finite()
            && !complex_crossprod(&nan_mat, &mat_b)?.get(0, 0).is_finite()
            && !complex_crossprod(&mat_a, &nan_mat)?.get(0, 0).is_finite()
            && !complex_tcrossprod(&nan_mat, &mat_b)?.get(0, 0).is_finite()
            && !complex_tcrossprod(&mat_a, &nan_mat)?.get(0, 0).is_finite(),
        "nan propagation in complex matmul/crossprod/tcrossprod",
    )?;
    verify_complex_error_guards(&mat_a, &mat_b, &nan_mat)?;
    verify_complex_lu_det_and_tri(&mat_a, &mat_b)
}

/// Verifies `clean_room_complex_lu*`, `complex_invert`, `complex_det`, and `complex_triangular_solve`.
///
/// # Arguments
/// * `mat_a` - Reference `2 x 2` finite complex matrix.
/// * `mat_b` - Reference `2 x 2` finite RHS complex matrix.
///
/// # Returns
/// `Ok(())` when all identities hold.
///
/// # Errors
/// Returns [`rook_error::RookError`] on assertion failure.
fn verify_complex_lu_det_and_tri(mat_a: &ComplexMatrix, mat_b: &ComplexMatrix) -> RookResult<()> {
    let (_, _, sign_ok) = clean_room_complex_lu(mat_a)?;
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
        clean_room_complex_lu_solve(mat_a, &ComplexMatrix::zeros(3, 1)).is_err()
            && clean_room_complex_lu_solve(
                &ComplexMatrix::zeros(0, 0),
                &ComplexMatrix::zeros(0, 1),
            )?
            .rows
                == 0
            && clean_room_complex_lu_solve(mat_a, &ComplexMatrix::zeros(2, 0))?.cols == 0
            && clean_room_complex_lu_solve(&sing, &ComplexMatrix::identity(2)).is_err(),
        "clean_room_complex_lu_solve edge cases",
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
        clean_room_complex_lu_solve(&near_sing, &ComplexMatrix::identity(2)).is_err()
            && complex_solve(mat_a, &ComplexMatrix::zeros(3, 1)).is_err(),
        "lu solve near-singular and complex_solve mismatch",
    )?;
    let inv_a = complex_invert(mat_a)?;
    ensure(
        complex_mat_diff(&complex_matmul(mat_a, &inv_a)?, &ComplexMatrix::identity(2)) < 1e-11,
        "A * A^-1 == I",
    )?;
    let det_a = complex_det(mat_a)?;
    ensure(
        det_a.sub(Complex64::new(-4.5, 9.5)).abs() < 1e-11
            && complex_det(&sing)? == Complex64::ZERO,
        "complex det exact and singular == 0",
    )?;

    ensure(
        complex_triangular_solve(mat_a, mat_b, 0, true, false).is_err()
            && complex_triangular_solve(mat_a, mat_b, 3, true, false).is_err()
            && complex_triangular_solve(mat_a, &ComplexMatrix::zeros(1, 1), 2, true, false)
                .is_err(),
        "triangular solve dimension errors",
    )?;
    for (upper, trans) in [(true, false), (true, true), (false, false), (false, true)] {
        let sol = complex_triangular_solve(mat_a, mat_b, 2, upper, trans)?;
        ensure(sol.rows == 2 && sol.cols == 2, "tri solve shape")?;
    }
    let zero_diag = ComplexMatrix::zeros(2, 2);
    ensure(
        complex_triangular_solve(&zero_diag, mat_b, 2, true, false).is_err()
            && complex_triangular_solve(&zero_diag, mat_b, 2, false, false).is_err(),
        "upper and lower zero diag errors",
    )
}
