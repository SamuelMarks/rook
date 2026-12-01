# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03.6: Implicit and explicit coercion hierarchy (NULL -> raw -> logical -> integer -> double -> complex -> character -> list / expression).
# RUN: %rook run %s

# --- implicit_c_promotion_ladder ---
print(is.null(c(NULL, NULL)))
print(typeof(c(NULL, as.raw(7L))))
print(typeof(c(as.raw(7L), FALSE)))
print(typeof(c(FALSE, 10L)))
print(typeof(c(10L, 2.5)))
print(typeof(c(2.5, 1 + 3i)))
print(typeof(c(1 + 3i, "txt")))
print(typeof(c("txt", list(1L))))
print(typeof(c(list(1L), expression(x + 1L))))
# CHECK: [1] TRUE
# CHECK-NEXT: [1] "raw"
# CHECK-NEXT: [1] "logical"
# CHECK-NEXT: [1] "integer"
# CHECK-NEXT: [1] "double"
# CHECK-NEXT: [1] "complex"
# CHECK-NEXT: [1] "character"
# CHECK-NEXT: [1] "list"
# CHECK-NEXT: [1] "expression"

# --- explicit_as_coercions_and_truncation ---
print(as.logical(c(0L, 1L, -5L, NA_integer_)))
print(as.logical(c("TRUE", "T", "true", "FALSE", "F", "false", "other", NA_character_)))
print(as.integer(c(FALSE, TRUE, NA)))
print(as.integer(c(-3.9, 0.0, 4.8, NA_real_)))
print(as.double(c(FALSE, TRUE, NA)))
print(as.character(c(TRUE, FALSE, NA)))
# CHECK-NEXT: [1] FALSE  TRUE  TRUE    NA
# CHECK-NEXT: [1]  TRUE  TRUE  TRUE FALSE FALSE FALSE    NA    NA
# CHECK-NEXT: [1]  0  1 NA
# CHECK-NEXT: [1] -3  0  4 NA
# CHECK-NEXT: [1]  0  1 NA
# CHECK-NEXT: [1] "TRUE"  "FALSE" NA

# --- unparseable_and_out_of_range_coercion_warnings ---
w_chr <- tryCatch(as.numeric("not_a_number"), warning = function(w) "COERCE_WARN")
v_chr <- suppressWarnings(as.numeric(c("42.5", "  -3e2 ", "bad", NA_character_)))
print(w_chr)
print(v_chr)
w_oor <- tryCatch(as.integer(3e10), warning = function(w) "INT_RANGE_WARN")
v_oor <- suppressWarnings(as.integer(c(3e10, -3e10, Inf)))
print(w_oor)
print(is.na(v_oor))
w_raw <- tryCatch(as.raw(c(-1L, 256L, NA_integer_)), warning = function(w) "RAW_RANGE_WARN")
v_raw <- suppressWarnings(as.raw(c(-1L, 15L, 256L, NA_integer_)))
print(w_raw)
print(v_raw)
# CHECK-NEXT: [1] "COERCE_WARN"
# CHECK-NEXT: [1]   42.5 -300.0     NA     NA
# CHECK-NEXT: [1] "INT_RANGE_WARN"
# CHECK-NEXT: [1] TRUE TRUE TRUE
# CHECK-NEXT: [1] "RAW_RANGE_WARN"
# CHECK-NEXT: [1] 00 0f 00 00
