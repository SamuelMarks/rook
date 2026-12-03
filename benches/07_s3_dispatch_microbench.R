# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 07: S3 UseMethod, Group Generics (Ops/Math), & unclassed fast-path microbenchmark.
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

run_s3_microbench <- function(iters) {
  raw_a <- as.numeric(1L:32L) * 0.25
  raw_b <- as.numeric(32L:1L) * 0.5
  obj_a <- structure(raw_a, scale = 2.0, class = "scaled_vec")
  obj_b <- structure(raw_b, scale = 0.5, class = "scaled_vec")

  acc_fast <- 0.0
  acc_s3 <- 0.0
  for (i in 1L:iters) {
    combined_raw <- raw_a * 2.0 + raw_b * 0.5
    acc_fast <- acc_fast + norm_l2(combined_raw)
    combined_s3 <- obj_a + obj_b
    acc_s3 <- acc_s3 + norm_l2(combined_s3)
  }
  abs(acc_fast - acc_s3)
}

diff_norm <- run_s3_microbench(64L)
print(diff_norm < 1e-9)
# CHECK: [1] TRUE
