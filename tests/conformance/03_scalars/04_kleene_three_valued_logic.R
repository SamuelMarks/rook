# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03.4: Kleene three-valued logic truth tables (!, &, |, &&, ||, xor, any, all, isTRUE, isFALSE).
# RUN: %rook run %s

# --- negation_and_full_3x3_and_or_xor_tables ---
dom <- c(FALSE, TRUE, NA)
lhs <- rep(dom, each = 3L)
rhs <- rep(dom, times = 3L)
print(!dom)
print(lhs & rhs)
print(lhs | rhs)
print(xor(lhs, rhs))
# CHECK: [1]  TRUE FALSE    NA
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE  TRUE    NA FALSE    NA    NA
# CHECK-NEXT: [1] FALSE  TRUE    NA  TRUE  TRUE  TRUE    NA  TRUE    NA
# CHECK-NEXT: [1] FALSE  TRUE    NA  TRUE FALSE    NA    NA    NA    NA

# --- short_circuit_scalar_and_or ---
print(c(FALSE && NA, NA && FALSE, is.na(TRUE && NA), is.na(NA && TRUE), TRUE && TRUE))
print(c(TRUE || NA, NA || TRUE, is.na(FALSE || NA), is.na(NA || FALSE), FALSE || FALSE))
print(FALSE && stop("unreachable"))
print(TRUE || stop("unreachable"))
# CHECK-NEXT: [1] FALSE FALSE  TRUE  TRUE  TRUE
# CHECK-NEXT: [1]  TRUE  TRUE  TRUE  TRUE FALSE
# CHECK-NEXT: [1] FALSE
# CHECK-NEXT: [1] TRUE

# --- any_and_all_kleene_reductions ---
print(c(any(logical(0)), all(logical(0))))
print(c(any(c(FALSE, NA)), any(c(FALSE, NA), na.rm = TRUE), any(c(TRUE, NA))))
print(c(all(c(TRUE, NA)), all(c(TRUE, NA), na.rm = TRUE), all(c(FALSE, NA))))
# CHECK-NEXT: [1] FALSE  TRUE
# CHECK-NEXT: [1]    NA FALSE  TRUE
# CHECK-NEXT: [1]    NA  TRUE FALSE

# --- isTRUE_and_isFALSE_strict_contracts ---
print(c(isTRUE(TRUE), isTRUE(FALSE), isTRUE(NA), isTRUE(1L), isTRUE(c(TRUE, TRUE)), isTRUE(c(a = TRUE))))
print(c(isFALSE(FALSE), isFALSE(TRUE), isFALSE(NA), isFALSE(0L), isFALSE(c(FALSE, FALSE)), isFALSE(c(a = FALSE))))
# CHECK-NEXT: [1]  TRUE FALSE FALSE FALSE FALSE  TRUE
# CHECK-NEXT: [1]  TRUE FALSE FALSE FALSE FALSE  TRUE
