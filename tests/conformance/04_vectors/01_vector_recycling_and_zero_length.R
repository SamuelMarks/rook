# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 04.2: Binary vector recycling (equal, exact multiple, fractional warning, zero-length).
# RUN: %rook run %s

# --- equal_and_exact_multiple_recycling_no_warning ---
w1 <- tryCatch({ r <- c(10L, 20L) + c(1L, 2L, 3L, 4L, 5L, 6L); "CLEAN" }, warning = function(w) "WARN")
print(w1)
print(c(10L, 20L) + c(1L, 2L, 3L, 4L, 5L, 6L))
print(100L * c(2L, 3L, 4L))
print(c(TRUE, FALSE) & c(TRUE, TRUE, FALSE, FALSE))
# CHECK: [1] "CLEAN"
# CHECK-NEXT: [1] 11 22 13 24 15 26
# CHECK-NEXT: [1] 200 300 400
# CHECK-NEXT: [1]  TRUE FALSE FALSE FALSE

# --- fractional_non_multiple_recycling_emits_warning ---
w_frac <- tryCatch(c(1L, 2L) + c(10L, 20L, 30L, 40L, 50L), warning = function(w) "FRAC_WARN")
v_frac <- suppressWarnings(c(1L, 2L) + c(10L, 20L, 30L, 40L, 50L))
print(w_frac)
print(v_frac)
print(length(v_frac))
# CHECK-NEXT: [1] "FRAC_WARN"
# CHECK-NEXT: [1] 11 22 31 42 51
# CHECK-NEXT: [1] 5

# --- zero_length_propagation_never_warns ---
w_zero <- tryCatch({ a <- integer(0) + c(1, 2, 3); b <- c(1L, 2L) * integer(0); "NO_WARN" }, warning = function(w) "BAD_WARN")
z_dbl <- integer(0) + c(1.0, 2.0, 3.0)
z_int <- integer(0) + c(1L, 2L, 3L)
z_lgl <- logical(0) | c(TRUE, FALSE)
print(w_zero)
print(c(typeof(z_dbl), length(z_dbl), typeof(z_int), length(z_int), typeof(z_lgl), length(z_lgl)))
# CHECK-NEXT: [1] "NO_WARN"
# CHECK-NEXT: [1] "double"  "0"       "integer" "0"       "logical" "0"
