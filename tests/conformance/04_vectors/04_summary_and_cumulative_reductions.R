# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 04.5: Summary and cumulative reductions (sum, prod, min, max, range, mean, cum*, pmin, pmax).
# RUN: %rook run %s

# --- sum_prod_min_max_range_mean_with_na_rm ---
v <- c(2L, 5L, -1L, 8L, 6L)
v_na <- c(2L, NA_integer_, 8L, 5L)
print(c(sum(v), prod(v), min(v), max(v)))
print(range(v))
print(mean(v))
print(c(is.na(sum(v_na)), sum(v_na, na.rm = TRUE), is.na(mean(v_na)), mean(v_na, na.rm = TRUE)))
print(range(v_na, na.rm = TRUE))
# CHECK: [1]   20 -480   -1    8
# CHECK-NEXT: [1] -1  8
# CHECK-NEXT: [1] 4
# CHECK-NEXT: [1]  1 15  1  5
# CHECK-NEXT: [1] 2 8

# --- empty_reduction_identities_and_int_sum_overflow ---
print(c(sum(integer(0)), prod(numeric(0))))
print(suppressWarnings(c(min(numeric(0)), max(numeric(0)))))
big_sum <- sum(c(2000000000L, 2000000000L))
print(c(typeof(big_sum), big_sum == 4000000000.0))
# CHECK-NEXT: [1] 0 1
# CHECK-NEXT: [1]  Inf -Inf
# CHECK-NEXT: [1] "double" "TRUE"

# --- cumulative_scans_and_na_stickiness ---
x <- c(3L, 1L, 4L, 2L, 5L)
print(cumsum(x))
print(cumprod(x))
print(cummin(x))
print(cummax(x))
x_na <- c(3L, 1L, NA_integer_, 5L)
print(is.na(cumsum(x_na)))
print(is.na(cummax(x_na)))
# CHECK-NEXT: [1]  3  4  8 10 15
# CHECK-NEXT: [1]   3   3  12  24 120
# CHECK-NEXT: [1] 3 1 1 1 1
# CHECK-NEXT: [1] 3 3 4 4 5
# CHECK-NEXT: [1] FALSE FALSE  TRUE  TRUE
# CHECK-NEXT: [1] FALSE FALSE  TRUE  TRUE

# --- parallel_pmin_and_pmax ---
a <- c(1L, 8L, NA_integer_, 4L)
b <- c(5L, 2L, 7L, NA_integer_)
print(pmin(a, b))
print(pmin(a, b, na.rm = TRUE))
print(pmax(a, b))
print(pmax(a, b, na.rm = TRUE))
# CHECK-NEXT: [1]  1  2 NA NA
# CHECK-NEXT: [1] 1 2 7 4
# CHECK-NEXT: [1]  5  8 NA NA
# CHECK-NEXT: [1] 5 8 7 4
