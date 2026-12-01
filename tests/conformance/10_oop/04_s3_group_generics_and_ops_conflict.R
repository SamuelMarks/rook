# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10.4: S3 Group Generics (Math, Ops, Summary, Complex) and binary Ops conflict fallback.
# RUN: %rook run %s

# --- math_summary_and_complex_group_generics ---
Math.vwrap <- function(x, ...) paste0(.Generic, ":", get(.Generic)(unclass(x), ...))
Summary.vwrap <- function(..., na.rm = FALSE) paste0(.Generic, ":", sum(unlist(lapply(list(...), unclass)), na.rm = na.rm))
Complex.cwrap <- function(z) paste0(.Generic, ":", Re(unclass(z)))
vw <- structure(9.0, class = "vwrap")
cw <- structure(3 + 4i, class = "cwrap")
print(sqrt(vw))
print(sum(vw, vw))
print(Re(cw))
# CHECK: [1] "sqrt:3"
# CHECK-NEXT: [1] "sum:18"
# CHECK-NEXT: [1] "Re:3"

# --- binary_ops_unanimous_vs_conflict_warning_fallback ---
Ops.uunit <- function(e1, e2) structure(unclass(e1) + unclass(e2) + 100L, class = "uunit")
`+.left_cls` <- function(e1, e2) 111L
`+.right_cls` <- function(e1, e2) 222L
u1 <- structure(2L, class = "uunit")
u2 <- structure(3L, class = "uunit")
print(unclass(u1 + u2))
print(unclass(u1 + 5L))
lhs_c <- structure(4L, class = "left_cls")
rhs_c <- structure(6L, class = "right_cls")
w_conf <- tryCatch(lhs_c + rhs_c, warning = function(w) "INCOMPATIBLE_OPS_WARN")
v_conf <- suppressWarnings(unclass(lhs_c + rhs_c))
print(w_conf)
print(v_conf)
# CHECK-NEXT: [1] 105
# CHECK-NEXT: [1] 107
# CHECK-NEXT: [1] "INCOMPATIBLE_OPS_WARN"
# CHECK-NEXT: [1] 10
