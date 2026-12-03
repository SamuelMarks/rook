# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 05: Deterministic nonparametric bootstrap resampling & CI estimation.
# RUN: %rook run -O3 %s

bootstrap_ci <- function(x, n_boot) {
  n <- length(x)
  boot_means <- numeric(n_boot)
  state <- 97531.0
  modulus <- 2147483647.0
  mult <- 48271.0
  c0 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L

  for (b in 1L:n_boot) {
    idx <- integer(n)
    for (k in 1L:n) {
      state <- (state * mult) %% modulus
      idx[k] <- as.integer(floor((state / modulus) * as.numeric(n))) + 1L
    }
    boot_means[b] <- mean(x[idx])
  }

  c1 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  ordered <- sort(boot_means)
  lo_idx <- as.integer(max(1.0, floor(0.05 * as.numeric(n_boot))))
  hi_idx <- as.integer(min(as.numeric(n_boot), ceiling(0.95 * as.numeric(n_boot))))
  list(
    obs = mean(x),
    lo = ordered[lo_idx],
    hi = ordered[hi_idx],
    copies = as.integer(c1 - c0)
  )
}

sample_data <- sin(as.numeric(1L:48L) * 0.25) + 10.0
ci <- bootstrap_ci(sample_data, 80L)
print(ci$lo < ci$obs && ci$obs < ci$hi)
print(ci$copies == 0L)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
