# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 08: Coerced compact-sequence closed-form reductions (as.numeric(1L:N) + sum/mean).
# RUN: %rook run -O3 %s

run_seq_sums <- function(iters) {
  acc <- 0.0
  for (i in 1L:iters) {
    v <- as.numeric(1L:25000000L)
    acc <- acc + sum(v) + mean(v)
  }
  acc
}

tot <- run_seq_sums(10L)
print(tot > 3.0e15)
# CHECK: [1] TRUE
