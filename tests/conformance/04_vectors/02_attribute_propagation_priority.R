# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 04.3: Attribute propagation priority (names, dim, dimnames, custom attributes).
# RUN: %rook run %s

# --- names_priority_longer_wins_else_lhs_wins ---
short_n <- c(a = 1L, b = 2L)
long_n <- c(p = 10L, q = 20L, r = 30L, s = 40L)
long_u <- c(10L, 20L, 30L, 40L)
eq_r <- c(x = 5L, y = 6L)
eq_u <- c(5L, 6L)
print(names(short_n + long_n))
print(is.null(names(short_n + long_u)))
print(names(short_n + eq_r))
print(names(eq_u + eq_r))
# CHECK: [1] "p" "q" "r" "s"
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] "a" "b"
# CHECK-NEXT: [1] "x" "y"

# --- dim_and_dimnames_propagation_and_mismatch_error ---
m1 <- matrix(1L:4L, nrow = 2L, ncol = 2L, dimnames = list(c("r1", "r2"), c("c1", "c2")))
m2 <- matrix(10L:13L, nrow = 2L, ncol = 2L, dimnames = list(c("x1", "x2"), c("y1", "y2")))
ms <- m1 + m2
mv <- m1 + c(100L, 200L)
print(dim(ms))
print(dimnames(ms)[[1L]])
print(dimnames(ms)[[2L]])
print(dim(mv))
m_bad <- matrix(1L:6L, nrow = 3L, ncol = 2L)
print(tryCatch({ m1 + m_bad; "OK" }, error = function(e) "NON_CONFORMABLE"))
# CHECK-NEXT: [1] 2 2
# CHECK-NEXT: [1] "r1" "r2"
# CHECK-NEXT: [1] "c1" "c2"
# CHECK-NEXT: [1] 2 2
# CHECK-NEXT: [1] "NON_CONFORMABLE"

# --- custom_attributes_and_class_propagation ---
a1 <- structure(c(1.0, 2.0), tag = "left", shared = 1L)
a2 <- structure(c(10.0, 20.0, 30.0, 40.0), tag = "right")
res_long <- a1 + a2
res_eq <- a1 + structure(c(3.0, 4.0), tag = "rhs", extra = 99L)
print(c(attr(res_long, "tag"), is.null(attr(res_long, "shared"))))
print(c(attr(res_eq, "tag"), attr(res_eq, "shared"), attr(res_eq, "extra")))
# CHECK-NEXT: [1] "right" "TRUE"
# CHECK-NEXT: [1] "left" "1"    "99"
