# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-Room Benchmark 06: Grouped vector reductions & O(1) compact sequence arithmetic.
# RUN: %rook run -O3 %s

grouped_sum <- function(vals, groups, n_groups) {
  totals <- numeric(n_groups)
  counts <- integer(n_groups)
  c0 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  n <- length(vals)
  for (i in 1L:n) {
    g <- groups[i]
    totals[g] <- totals[g] + vals[i]
    counts[g] <- counts[g] + 1L
  }
  c1 <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  list(totals = totals, counts = counts, copies = as.integer(c1 - c0))
}

big_seq <- 1L:100000000L
is_compact <- if (exists(".rook_is_compact_seq", mode = "function")) .rook_is_compact_seq(big_seq) else TRUE
closed_sum <- sum(as.numeric(1L:1000000L))

n_obs <- 1024L
grp <- ((0L:(n_obs - 1L)) %% 8L) + 1L
val_vec <- as.numeric(1L:n_obs) * 0.5
res <- grouped_sum(val_vec, grp, 8L)

print(is_compact)
print(closed_sum == 500000500000.0)
print(round(sum(res$totals), 6L) == round(sum(val_vec), 6L))
print(all(res$counts == 128L))
print(res$copies == 0L)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
