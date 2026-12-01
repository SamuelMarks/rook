# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 05.4: Matrix and N-D array indexing (drop=TRUE/FALSE, 1D linear, coordinate matrix, logical mask).
# RUN: %rook run %s

# --- matrix_drop_true_vs_false_and_missing_slices ---
m <- matrix(1L:12L, nrow = 3L, ncol = 4L)
r_drop <- m[2L, , drop = TRUE]
r_keep <- m[2L, , drop = FALSE]
c_keep <- m[, 3L, drop = FALSE]
print(c(is.null(dim(r_drop)), r_drop))
print(c(dim(r_keep), as.integer(r_keep)))
print(c(dim(c_keep), as.integer(c_keep)))
# CHECK: [1]  1  2  5  8 11
# CHECK-NEXT: [1]  1  4  2  5  8 11
# CHECK-NEXT: [1] 3 1 7 8 9

# --- linear_1d_and_coordinate_matrix_and_logical_mask_indexing ---
m <- matrix(10L * (1L:9L), nrow = 3L, ncol = 3L)
print(m[c(1L, 5L, 9L)])
coords <- cbind(c(1L, 2L, 3L), c(3L, 2L, 1L))
print(m[coords])
coords_zero <- cbind(c(1L, 0L, 3L), c(2L, 0L, 3L))
print(m[coords_zero])
print(m[m > 60L])
# CHECK-NEXT: [1] 10 50 90
# CHECK-NEXT: [1] 70 50 30
# CHECK-NEXT: [1] 40 90
# CHECK-NEXT: [1] 70 80 90

# --- nd_array_3d_slicing_and_coordinate_indexing ---
arr <- array(1L:24L, dim = c(2L, 3L, 4L))
s_drop <- arr[1L, , 2L, drop = TRUE]
s_keep <- arr[1L, , 2L, drop = FALSE]
print(c(is.null(dim(s_drop)), s_drop))
print(dim(s_keep))
idx3 <- rbind(c(1L, 2L, 3L), c(2L, 3L, 4L))
print(arr[idx3])
# CHECK-NEXT: [1]  1  7  9 11
# CHECK-NEXT: [1] 1 3 1
# CHECK-NEXT: [1] 15 24
