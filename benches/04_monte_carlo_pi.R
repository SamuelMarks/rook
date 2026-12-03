# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 04: Deterministic Monte Carlo quadrature & vectorized elemental reductions.
# RUN: %rook run -O3 %s

lcg_uniform <- function(n, seed) {
  out <- numeric(n)
  state <- as.numeric(seed)
  modulus <- 2147483647.0
  mult <- 48271.0
  for (i in 1L:n) {
    state <- (state * mult) %% modulus
    out[i] <- state / modulus
  }
  out
}

monte_carlo_pi <- function(n) {
  c0 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  u <- lcg_uniform(n, 13579.0)
  v <- lcg_uniform(n, 24681.0)
  r2 <- u * u + v * v
  pi_est <- 4.0 * sum(r2 <= 1.0) / as.numeric(n)
  c1 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  list(pi_est = pi_est, copies = as.integer(c1 - c0))
}

mc <- monte_carlo_pi(2048L)
print(abs(mc$pi_est - 3.141592653589793) < 0.08)
print(mc$copies == 0L)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
