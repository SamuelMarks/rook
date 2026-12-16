# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Multi-Core Parallelism, Complex LAPACK, and Sparse Matrices.

id = DOM25-PAR-001
domain = 25
title = Multi-core mclapply with L'Ecuyer-CMRG streams, complex LAPACK, pivoted chol/qr.coef, and sparse dgCMatrix algebra
contract = Parallel mclapply and parLapply partition workloads with deterministic L'Ecuyer-CMRG substreams; complex eigen/svd/qr/solve and pivoted Cholesky preserve numerical accuracy; and compressed-sparse-column dgCMatrix supports zero-fill SpMV/SpMM and Cholesky linear solves.

case = parallel_mclapply_squares | identical(unlist(parallel::mclapply(1L:4L, function(i) i * i, mc.cores = 2L)), c(1L, 4L, 9L, 16L)) => [1] TRUE
case = sparse_dgc_solve | { A <- sparseMatrix(i = c(1L, 2L, 1L, 2L), j = c(1L, 2L, 2L, 1L), x = c(4.0, 4.0, 1.0, 1.0), dims = c(2L, 2L)); b <- c(5.0, 5.0); max(abs(solve(A, b) - c(1.0, 1.0))) < 1e-10 } => [1] TRUE
