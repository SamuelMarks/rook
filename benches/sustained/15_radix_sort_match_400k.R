# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 15: Large-vector sort, order, & hash match over 400,000 elements.
# RUN: %rook run -O3 %s

run_table_ops <- function(n) {
  x <- ((as.numeric(1L:n) * 48271.0) %% 2147483647.0) / 2147483647.0
  s <- sort(x)
  ord <- order(x)
  keys <- as.integer(floor(x * 8192.0))
  probes <- as.integer(0L:8191L)
  m <- match(keys, probes)
  s[1L] <= s[n] && length(ord) == n && sum(!is.na(m)) == n
}

print(run_table_ops(400000L))
# CHECK: [1] TRUE
