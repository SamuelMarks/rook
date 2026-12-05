# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 14: Deep recursive R closure evaluation (fib(28L), 1,028,457 calls).
# RUN: %rook run -O3 %s

fib <- function(n) {
  if (n <= 1L) {
    n
  } else {
    fib(n - 1L) + fib(n - 2L)
  }
}

print(fib(28L) == 317811L)
# CHECK: [1] TRUE
