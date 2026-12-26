// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Dense, cache-blocked, complex, and sparse `CSC` linear algebra runtime (`rook-rt-linalg`).
//!
//! Provides:
//! - [`linalg`]: Dense column-major matrix operations and platform `BLAS`/`LAPACK` wrappers.
//! - [`blocked_linalg`]: Cache-blocked (`NB = 64`) `DGEMM`-accelerated pure-Rust `LU`, `Cholesky`, `QR`, and `SVD`.
//! - [`lapack`]: Hexagonal [`LapackBackend`] port, [`LapackInfo`] / [`MatrixTranspose`] / [`TriangularPart`], and vendor `CLAPACK` bindings.
//! - [`lapack_complex`]: Complex (`Complex64`, `ComplexMatrix`) and pivoted real `BLAS`/`LAPACK` decompositions and `expm`.
//! - [`sparse`]: Compressed Sparse Column (`dgCMatrix` / `lgCMatrix`) algebra, `SpGEMM`, Cholesky, and Gilbert-Peierls `LU`.

/// Cache-blocked (`NB = 64`) `DGEMM`-accelerated pure-Rust `LU`, `Cholesky`, `QR`, and `SVD` panels.
///
pub mod blocked_linalg;
/// Hexagonal `LapackBackend` port, `LapackInfo` / `MatrixTranspose` / `TriangularPart` types, and vendor `CLAPACK` bindings.
///
pub mod lapack;
/// Complex and pivoted real `BLAS`/`LAPACK` decompositions.
///
pub mod lapack_complex;
/// Dense column-major linear algebra and platform `BLAS`/`LAPACK` (`Accelerate`) wrappers.
///
pub mod linalg;
/// Compressed Sparse Column (`dgCMatrix` / `lgCMatrix`) sparse linear algebra.
///
pub mod sparse;

pub use lapack_complex::{
    CblasZgemmFn, CleanRoomComplexLapack, Complex64, ComplexCompactQr, ComplexEigen,
    ComplexLapackBackend, ComplexMatrix, ComplexSchur, ComplexSvd, ExternalComplexLapackProvider,
    MatrixNormKind, PivotedCholesky, RealCompactQr, ZgetrfFn, ZgetrsFn, chol_pivoted, chol2inv,
    clean_room_complex_lu, clean_room_complex_lu_solve, clean_room_zgemm_finite, complex_crossprod,
    complex_det, complex_eigen, complex_invert, complex_matmul, complex_matrix_norm, complex_qr,
    complex_qr_apply_q, complex_qr_coef, complex_qr_q, complex_qr_r, complex_rcond, complex_schur,
    complex_schur_with_max_iters, complex_solve, complex_svd, complex_tcrossprod,
    complex_triangular_solve, is_numerically_hermitian, real_expm, real_kappa, real_matrix_norm,
    real_qr_apply_q, real_qr_coef, real_qr_fitted, real_qr_pivoted, real_qr_q, real_qr_r,
    real_qr_resid, real_qr_x, real_rcond, real_triangular_solve, usize_to_f64,
};
pub use linalg::{
    BLOCK_PANEL_NB, CblasDgemmFn, CleanRoomBlockedLapack, CompactQr, DenseMatrix, EigenSymmetric,
    ExternalCblasProvider, ExternalLapackProvider, LapackBackend, LapackInfo, MatrixTranspose,
    QrDecomposition, SvdDecomposition, TriangularPart, clean_room_blocked_chol,
    clean_room_blocked_lu, clean_room_blocked_qr, clean_room_blocked_svd, clean_room_orgqr_blocked,
    clean_room_tiled_dgemm_finite, default_lapack_backend,
};
pub use sparse::{
    CscMatrix, SparseCholesky, SparseLu, SparseScalar, slice_add_f64, slice_bucket,
    slice_bucket_push, slice_get_copy, slice_set_copy, sparse_cholesky, sparse_lu, sparse_solve,
};
