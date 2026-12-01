# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 06.4: rowSums, colSums, rowMeans, colMeans, diag, upper.tri, lower.tri, sweep, and apply.
# RUN: %rook run %s

# --- row_and_col_sums_and_means_with_na_rm ---
m <- matrix(c(1.0, 2.0, NA_real_, 4.0, 5.0, 6.0), nrow = 2L, ncol = 3L)
print(is.na(rowSums(m)))
print(rowSums(m, na.rm = TRUE))
print(colSums(m, na.rm = TRUE))
print(rowMeans(m, na.rm = TRUE))
print(colMeans(m, na.rm = TRUE))
# CHECK: [1]  TRUE FALSE
# CHECK-NEXT: [1]  6 12
# CHECK-NEXT: [1]  3  4 11
# CHECK-NEXT: [1] 3 4
# CHECK-NEXT: [1] 1.5 4.0 5.5

# --- diag_upper_tri_lower_tri ---
m <- matrix(1L:9L, 3L, 3L)
print(diag(m))
print(as.integer(diag(3L)))
print(as.integer(diag(c(5L, 6L))))
diag(m) <- c(100L, 200L, 300L)
print(diag(m))
print(as.logical(upper.tri(m, diag = FALSE)))
print(as.logical(lower.tri(m, diag = TRUE)))
# CHECK-NEXT: [1] 1 5 9
# CHECK-NEXT: [1] 1 0 0 0 1 0 0 0 1
# CHECK-NEXT: [1] 5 0 0 6
# CHECK-NEXT: [1] 100 200 300
# CHECK-NEXT: [1] FALSE FALSE FALSE  TRUE FALSE FALSE  TRUE  TRUE FALSE
# CHECK-NEXT: [1]  TRUE  TRUE  TRUE FALSE  TRUE  TRUE FALSE FALSE  TRUE

# --- sweep_and_apply_across_margins ---
m <- matrix(as.double(1L:6L), nrow = 2L, ncol = 3L)
sw <- sweep(m, 2L, colMeans(m), "-")
print(as.numeric(sw))
print(apply(m, 1L, max))
print(apply(m, 2L, sum))
# CHECK-NEXT: [1] -0.5  0.5 -0.5  0.5 -0.5  0.5
# CHECK-NEXT: [1] 5 6
# CHECK-NEXT: [1]  3  7 11
