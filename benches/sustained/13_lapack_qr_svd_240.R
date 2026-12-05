# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 13: Dense 240x240 LAPACK factorizations (solve, qr, svd).
# RUN: %rook run -O3 %s

run_lapack <- function(n) {
  grid <- as.numeric(1L:(n * n))
  raw_m <- matrix(sin(grid * 0.37) + cos(grid * 0.19), nrow = n, ncol = n)
  spd <- crossprod(raw_m) + diag(n) * 4.0
  rhs <- as.numeric(1L:n) * 0.5
  sol <- solve(spd, rhs)
  qf <- qr(spd)
  sv <- svd(raw_m)
  recon <- max(abs(qr.Q(qf) %*% qr.R(qf) - spd))
  max(abs(as.numeric(spd %*% sol) - rhs)) < 1e-4 && recon < 1e-4 && sv$d[1L] > 0.0
}

print(run_lapack(240L))
# CHECK: [1] TRUE
