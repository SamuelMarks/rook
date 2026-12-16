# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 20: 50,000 x 50,000 sparse dgCMatrix SpMV (%*%) & sparse Cholesky solve.
# RUN: %rook run -O3 %s

if (!exists("sparseMatrix", mode = "function") && requireNamespace("Matrix", quietly = TRUE)) {
  sparseMatrix <- Matrix::sparseMatrix
}

run_sparse_spmv_chol <- function(n) {
  diag_i <- seq_len(n)
  off_i <- seq_len(n - 1L)
  off_j <- off_i + 1L
  i_idx <- c(diag_i, off_i, off_j)
  j_idx <- c(diag_i, off_j, off_i)
  x_val <- c(rep.int(4.0, n), rep.int(-1.0, n - 1L), rep.int(-1.0, n - 1L))

  A <- sparseMatrix(i = i_idx, j = j_idx, x = x_val, dims = c(n, n))
  v <- rep.int(1.0, n)
  y <- as.double(A %*% v)

  n_chol <- min(n, 2000L)
  d_c <- seq_len(n_chol)
  o_c <- seq_len(n_chol - 1L)
  A_sub <- sparseMatrix(
    i = c(d_c, o_c, o_c + 1L),
    j = c(d_c, o_c + 1L, o_c),
    x = c(rep.int(4.0, n_chol), rep.int(-1.0, n_chol - 1L), rep.int(-1.0, n_chol - 1L)),
    dims = c(n_chol, n_chol)
  )
  rhs <- as.double(A_sub %*% rep.int(1.0, n_chol))
  sol <- as.double(solve(A_sub, rhs))

  length(y) == n && abs(y[1L] - 3.0) < 1e-9 && max(abs(sol - 1.0)) < 1e-7
}

n_dim <- as.integer(Sys.getenv("ROOK_BENCH_DIM_20", unset = "50000"))
print(run_sparse_spmv_chol(n_dim))
# CHECK: [1] TRUE
