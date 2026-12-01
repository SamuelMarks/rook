# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 09.2: for (v in seq) sequence snapshot, step overwrite, invisible(NULL), and post-loop binding.
# RUN: %rook run %s

# --- for_sequence_snapshot_and_loop_var_overwrite ---
seq_vec <- c(10L, 20L, 30L)
seen <- integer(0)
for (v in seq_vec) {
  seq_vec <- c(999L)
  seen <- c(seen, v)
  v <- -1L
}
print(seen)
print(v)
# CHECK: [1] 10 20 30
# CHECK-NEXT: [1] -1

# --- for_returns_invisible_null_and_leaves_binding_in_frame ---
res <- withVisible(for (iter_k in c(4L, 8L, 12L)) { iter_k * 2L })
print(c(is.null(res$value), res$visible, iter_k))
empty_res <- withVisible(for (empty_v in integer(0)) { 99L })
print(c(is.null(empty_res$value), empty_res$visible, is.null(empty_v)))
# CHECK-NEXT: [1]  1  0 12
# CHECK-NEXT: [1]  TRUE FALSE  TRUE
