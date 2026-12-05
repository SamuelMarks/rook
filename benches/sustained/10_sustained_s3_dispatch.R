# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 10: Sustained S3 UseMethod & Ops group-generic dispatch (20,000 iterations).
# RUN: %rook run -O3 %s

norm_l2 <- function(x) UseMethod("norm_l2")
norm_l2.default <- function(x) sqrt(sum(x * x))
norm_l2.scaled_vec <- function(x) {
  scale_f <- attr(x, "scale")
  scale_f * sqrt(sum(unclass(x) * unclass(x)))
}

Ops.scaled_vec <- function(e1, e2) {
  s1 <- if (inherits(e1, "scaled_vec")) attr(e1, "scale") else 1.0
  s2 <- if (inherits(e2, "scaled_vec")) attr(e2, "scale") else 1.0
  raw <- unclass(e1) * s1 + unclass(e2) * s2
  structure(raw, scale = 1.0, class = "scaled_vec")
}

run_s3 <- function(iters) {
  raw_a <- as.numeric(1L:32L) * 0.25
  raw_b <- as.numeric(32L:1L) * 0.5
  obj_a <- structure(raw_a, scale = 2.0, class = "scaled_vec")
  obj_b <- structure(raw_b, scale = 0.5, class = "scaled_vec")
  acc <- 0.0
  for (i in 1L:iters) {
    combined <- obj_a + obj_b
    acc <- acc + norm_l2(combined)
  }
  acc > 100.0
}

print(run_s3(20000L))
# CHECK: [1] TRUE
