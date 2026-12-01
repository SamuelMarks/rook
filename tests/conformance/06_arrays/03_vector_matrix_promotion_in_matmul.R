# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 06.3: Flexible 1D vector-to-row/column promotion rules in %*%.
# RUN: %rook run %s

# --- lhs_row_rhs_col_and_dot_product_promotions ---
m <- matrix(1.0:6.0, nrow = 2L, ncol = 3L)
v2 <- c(10.0, 100.0)
v3 <- c(1.0, 2.0, 3.0)
lhs_res <- v2 %*% m
rhs_res <- m %*% v3
dot_res <- v3 %*% c(4.0, 5.0, 6.0)
print(c(dim(lhs_res), as.numeric(lhs_res)))
print(c(dim(rhs_res), as.numeric(rhs_res)))
print(c(dim(dot_res), as.numeric(dot_res)))
print(c(dim(crossprod(v3)), as.numeric(crossprod(v3))))
print(dim(tcrossprod(v3)))
print(tryCatch({ v3 %*% m; "OK" }, error = function(e) "PROMOTE_MISMATCH"))
# CHECK: [1]   1   3 210 430 650
# CHECK-NEXT: [1]  2  1 22 28
# CHECK-NEXT: [1]  1  1 32
# CHECK-NEXT: [1]  1  1 14
# CHECK-NEXT: [1] 3 3
# CHECK-NEXT: [1] "PROMOTE_MISMATCH"
