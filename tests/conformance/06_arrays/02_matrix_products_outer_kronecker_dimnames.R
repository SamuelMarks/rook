# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 06.2: Matrix addition, Hadamard, %*%, crossprod, tcrossprod, outer, %o%, and %x%.
# RUN: %rook run %s

# --- matmul_crossprod_tcrossprod_and_dimnames ---
a <- matrix(c(1.0, 2.0, 3.0, 4.0, 5.0, 6.0), nrow = 2L, ncol = 3L, dimnames = list(c("a1", "a2"), c("k1", "k2", "k3")))
b <- matrix(c(7.0, 8.0, 9.0, 10.0, 11.0, 12.0), nrow = 3L, ncol = 2L, dimnames = list(c("k1", "k2", "k3"), c("b1", "b2")))
ab <- a %*% b
print(dim(ab))
print(as.numeric(ab))
print(rownames(ab))
print(colnames(ab))
print(identical(crossprod(a), t(a) %*% a))
print(identical(tcrossprod(a), a %*% t(a)))
print(tryCatch({ a %*% a; "OK" }, error = function(e) "MATMUL_DIM_ERR"))
# CHECK: [1] 2 2
# CHECK-NEXT: [1]  76 100 103 136
# CHECK-NEXT: [1] "a1" "a2"
# CHECK-NEXT: [1] "b1" "b2"
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] "MATMUL_DIM_ERR"

# --- hadamard_outer_and_kronecker_products ---
m1 <- matrix(1L:4L, 2L, 2L)
m2 <- matrix(c(10L, 20L, 30L, 40L), 2L, 2L)
print(as.integer(m1 + m2))
print(as.integer(m1 * m2))
ou <- 1L:3L %o% c(10L, 100L)
print(c(dim(ou), as.integer(ou)))
ou_add <- outer(1L:2L, c(10L, 20L, 30L), "+")
print(as.integer(ou_add))
kr <- matrix(c(1L, 0L, 0L, 2L), 2L, 2L) %x% matrix(c(3L, 4L), 1L, 2L)
print(c(dim(kr), as.integer(kr)))
# CHECK-NEXT: [1] 11 22 33 44
# CHECK-NEXT: [1]  10  40  90 160
# CHECK-NEXT: [1]   3   2  10  20  30 100 200 300
# CHECK-NEXT: [1] 11 12 21 22 31 32
# CHECK-NEXT:  [1] 2 4 3 0 4 0 0 6 0 8
