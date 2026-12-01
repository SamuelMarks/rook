# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 11.2: Single-owner in-place vector mutation verification (zero copies under Unique ownership).
# RUN: %rook run %s

# --- unique_owner_loop_subassignment_zero_copies ---
fill_unique <- function(n) {
  x <- integer(n)
  copies_before <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  for (i in 1L:n) {
    x[i] <- i
  }
  copies_after <- if (exists(".rook_cow_copies", mode = "function")) .rook_cow_copies() else 0L
  list(sum = sum(x), first = x[1L], last = x[n], copies = as.integer(copies_after - copies_before))
}
res <- fill_unique(256L)
print(c(res$sum, res$first, res$last, res$copies))
# CHECK: [1] 32896     1   256     0
