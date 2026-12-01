# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10.1: Implicit class hierarchy (matrix/array), oldClass vs class, inherits, and unclass.
# RUN: %rook run %s

# --- implicit_class_hierarchy_vs_oldclass_inherits_unclass ---
m <- matrix(1L:4L, 2L, 2L)
arr3 <- array(1.0, dim = c(2L, 2L, 2L))
print(class(m))
print(is.null(oldClass(m)))
print(class(arr3))
print(c(class(1L), class(1.5), class(TRUE), class("txt")))
obj <- structure(10L, class = c("leaf", "branch", "root"))
print(oldClass(obj))
print(c(inherits(obj, "branch"), inherits(obj, "missing")))
print(inherits(obj, c("root", "other", "leaf"), which = TRUE))
u <- unclass(obj)
print(c(is.null(oldClass(u)), u == 10L))
# CHECK: [1] "matrix" "array"
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] "array"
# CHECK-NEXT: [1] "integer"   "numeric"   "logical"   "character"
# CHECK-NEXT: [1] "leaf"   "branch" "root"
# CHECK-NEXT: [1]  TRUE FALSE
# CHECK-NEXT: [1] 3 0 1
# CHECK-NEXT: [1] TRUE TRUE
