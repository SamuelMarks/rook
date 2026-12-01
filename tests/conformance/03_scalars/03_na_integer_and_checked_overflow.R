# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03.3: NA_integer_ (INT_MIN) arithmetic and checked 32-bit signed overflow.
# RUN: %rook run %s

# --- na_integer_int_min_bit_pattern ---
print(paste(as.character(writeBin(NA_integer_, raw(), size = 4L, endian = "big")), collapse = " "))
print(c(typeof(NA_integer_), is.na(NA_integer_)))
# CHECK: [1] "80 00 00 00"
# CHECK-NEXT: [1] "integer" "TRUE"

# --- checked_add_overflow_and_warning ---
w_add <- tryCatch(2147483647L + 1L, warning = function(w) "OVERFLOW_WARN")
v_add <- suppressWarnings(2147483647L + 1L)
print(w_add)
print(c(typeof(v_add), is.na(v_add)))
# CHECK-NEXT: [1] "OVERFLOW_WARN"
# CHECK-NEXT: [1] "integer" "TRUE"

# --- checked_sub_overflow_at_negative_limit ---
w_sub <- tryCatch((-2147483647L) - 1L, warning = function(w) "OVERFLOW_WARN")
v_sub <- suppressWarnings((-2147483647L) - 1L)
print(w_sub)
print(c(typeof(v_sub), is.na(v_sub)))
print((-2147483646L) - 1L)
# CHECK-NEXT: [1] "OVERFLOW_WARN"
# CHECK-NEXT: [1] "integer" "TRUE"
# CHECK-NEXT: [1] -2147483647

# --- checked_mul_overflow_and_in_bounds_extremes ---
w_mul <- tryCatch(65536L * 32768L, warning = function(w) "OVERFLOW_WARN")
v_mul <- suppressWarnings(65536L * 32768L)
print(w_mul)
print(is.na(v_mul))
print(c(46340L * 46340L, (-2147483647L) * (-1L)))
# CHECK-NEXT: [1] "OVERFLOW_WARN"
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] 2147395600 2147483647

# --- na_integer_propagation_without_spurious_warning ---
no_warn <- tryCatch({ x <- NA_integer_ + 1L; y <- NA_integer_ * 0L; "NO_WARN" }, warning = function(w) "BAD_WARN")
print(no_warn)
print(c(is.na(NA_integer_ + 1L), is.na(NA_integer_ - 1L), is.na(NA_integer_ * 0L), is.na(-NA_integer_)))
print(c(7L %/% 3L, (-7L) %/% 3L, 7L %% 3L, (-7L) %% 3L, is.na(7L %/% 0L), is.na(7L %% 0L)))
# CHECK-NEXT: [1] "NO_WARN"
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1]  2 -3  1  2  1  1
