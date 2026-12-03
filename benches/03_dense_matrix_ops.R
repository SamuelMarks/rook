# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 03: Dense column-major matrix operations (%*%, crossprod, solve, qr, det).
# RUN: %rook run -O3 %s

run_dense_linalg <- function(n) {
  grid <- as.numeric(1L:(n * n))
  raw_m <- matrix(sin(grid * 0.37) + cos(grid * 0.19), nrow = n, ncol = n)
  spd <- crossprod(raw_m) + diag(n) * 2.5
  rhs <- as.numeric(1L:n) * 0.5
  sol <- solve(spd, rhs)
  residual <- max(abs(as.numeric(spd %*% sol) - rhs))
  qf <- qr(spd)
  recon_err <- max(abs(qr.Q(qf) %*% qr.R(qf) - spd))
  d_pos <- det(spd) > 0.0
  list(residual = residual, rank = qf$rank, recon_err = recon_err, d_pos = d_pos)
}

out <- run_dense_linalg(12L)
print(out$residual < 1e-9)
print(out$rank == 12L)
print(out$recon_err < 1e-9)
print(out$d_pos)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
