// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain test suite registry for `rook-rt-linalg`.

/// `CleanRoomBlockedLapack`, `LapackInfo`, `CompactQr`, and host `default_lapack_backend` tests.
///
mod lapack_blocked_tests;
/// Cross-platform `ExternalLapackProvider` C-ABI mock and fault-injection tests.
///
mod lapack_provider_mock_tests;
/// Complex `LAPACK`, pivoted real `Cholesky`/`QR`/`expm`, and sparse `CSC` factorization tests.
///
mod linalg_ext;
/// Dense `BLAS`/`LAPACK`, `clean_room_tiled_dgemm_finite`, and `ExternalCblasProvider` tests.
///
mod rt_dense_linalg;
