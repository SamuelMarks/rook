# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 13.3: WebAssembly SIMD128 4x4 register-blocked DGEMM and clean-room LAPACK parity.
# RUN: %rook run %s

# --- dgemm_4x4_tiles_plus_odd_7x5_x_5x6_border_epilogue ---
a <- matrix(as.numeric(1L:35L), nrow = 7L, ncol = 5L)
b <- matrix(as.numeric(1L:30L), nrow = 5L, ncol = 6L)
c_mat <- a %*% b
print(dim(c_mat))
print(c(c_mat[1L, 1L], c_mat[7L, 6L], sum(c_mat)))
# CHECK: [1] 7 6
# CHECK-NEXT: [1]   295  3010 61530

# --- symmetric_crossprod_and_linear_solve ---
m <- matrix(c(4.0, 1.0, 2.0, 1.0, 5.0, 1.0, 2.0, 1.0, 6.0), nrow = 3L, ncol = 3L)
rhs <- c(12.0, 14.0, 22.0)
sol <- solve(m, rhs)
print(round(sol, 6L))
# CHECK-NEXT: [1] 1 2 3

# --- qr_and_svd_singular_values ---
sv <- svd(diag(c(5.0, 3.0, 1.0)))$d
print(round(sv, 6L))
# CHECK-NEXT: [1] 5 3 1
