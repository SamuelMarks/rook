# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 09: Dense 512x512 column-major BLAS matrix multiply (crossprod & %*% via CBLAS).
# RUN: %rook run -O3 %s

run_gemm <- function(n) {
  grid <- as.numeric(1L:(n * n)) * 0.001
  a <- matrix(grid, nrow = n, ncol = n)
  b <- crossprod(a)
  c <- a %*% b
  sum(c) > 0.0
}

print(run_gemm(512L))
# CHECK: [1] TRUE
