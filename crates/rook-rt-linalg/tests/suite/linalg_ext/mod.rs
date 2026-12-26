// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Extended linear algebra test suite (`lapack_complex` and `sparse`).

/// Complex `BLAS`/`LAPACK`, `QR`, `SVD`, `Schur`, and `eigen` parity tests.
///
mod complex_decompositions;
/// Real pivoted `Cholesky`, `chol2inv`, `qr.*`, `MatrixNormKind`, `rcond`, `kappa`, and `real_expm` tests.
///
mod real_pivoted_expm;
/// Compressed Sparse Column (`dgCMatrix`/`lgCMatrix`), `SpGEMM`, `SparseCholesky`, and `SparseLu` tests.
///
mod sparse_csc_factorizations;
