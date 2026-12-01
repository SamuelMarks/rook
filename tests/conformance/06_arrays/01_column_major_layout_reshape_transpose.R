# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 06.1: Column-major (Fortran-order) matrix/array layout, dim<-, t(), and aperm().
# RUN: %rook run %s

# --- matrix_byrow_false_vs_true_and_recycling ---
mc <- matrix(1L:6L, nrow = 2L, ncol = 3L, byrow = FALSE)
mr <- matrix(1L:6L, nrow = 2L, ncol = 3L, byrow = TRUE)
print(mc[1L, ])
print(mc[2L, ])
print(mr[1L, ])
print(mr[2L, ])
print(as.integer(mc))
# CHECK: [1] 1 3 5
# CHECK-NEXT: [1] 2 4 6
# CHECK-NEXT: [1] 1 2 3
# CHECK-NEXT: [1] 4 5 6
# CHECK-NEXT: [1] 1 2 3 4 5 6

# --- dim_setter_array_t_and_aperm ---
v <- 1L:6L
dim(v) <- c(2L, 3L)
dimnames(v) <- list(c("r1", "r2"), c("c1", "c2", "c3"))
vt <- t(v)
print(dim(vt))
print(rownames(vt))
print(colnames(vt))
arr <- array(1L:24L, dim = c(2L, 3L, 4L))
ap <- aperm(arr, c(3L, 1L, 2L))
print(dim(ap))
print(c(arr[2L, 3L, 4L], ap[4L, 2L, 3L]))
# CHECK-NEXT: [1] 3 2
# CHECK-NEXT: [1] "c1" "c2" "c3"
# CHECK-NEXT: [1] "r1" "r2"
# CHECK-NEXT: [1] 4 2 3
# CHECK-NEXT: [1] 24 24
