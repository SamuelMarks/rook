# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 03.1: Bit-exact NA_real_ (payload 1954) vs NaN vs Inf across arithmetic and math intrinsics.
# RUN: %rook run %s

# --- na_real_ieee754_payload_1954_bits ---
print(paste(as.character(writeBin(NA_real_, raw(), size = 8L, endian = "big")), collapse = " "))
# CHECK: [1] "7f f0 00 00 00 00 07 a2"

# --- predicates_na_nan_inf_finite ---
vals <- c(NA_real_, 0.0 / 0.0, Inf, -Inf, 0.0, -2.5)
print(is.na(vals))
print(is.nan(vals))
print(is.infinite(vals))
print(is.finite(vals))
# CHECK-NEXT: [1]  TRUE  TRUE FALSE FALSE FALSE FALSE
# CHECK-NEXT: [1] FALSE  TRUE FALSE FALSE FALSE FALSE
# CHECK-NEXT: [1] FALSE FALSE  TRUE  TRUE FALSE FALSE
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE  TRUE  TRUE

# --- arith_special_values_add_sub_mul_div ---
print(c(is.na(NA_real_ + 1.0), is.nan(NA_real_ + 1.0)))
print(c(is.nan(Inf - Inf), is.nan(0.0 * Inf), is.nan(Inf / Inf), is.nan(0.0 / 0.0)))
print(c(1.0 / 0.0, -1.0 / 0.0, 1.0 / Inf, -1.0 / -Inf))
# CHECK-NEXT: [1]  TRUE FALSE
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1]  Inf -Inf    0    0

# --- power_ieee_corner_rules ---
print(c(1.0 ^ NA_real_, NA_real_ ^ 0.0, NaN ^ 0.0, Inf ^ 0.0, (-Inf) ^ 0.0, 0.0 ^ 0.0))
print(c(is.na(NA_real_ ^ 2.0), is.nan(NA_real_ ^ 2.0), (-2.0) ^ 3.0, is.nan((-2.0) ^ 0.5)))
# CHECK-NEXT: [1] 1 1 1 1 1 1
# CHECK-NEXT: [1]  1  0 -8  1

# --- modulo_and_floordiv_double ---
print(c(7.5 %% 2.5, 7.5 %/% 2.5, -7.5 %% 2.5, -7.5 %/% 2.5))
print(suppressWarnings(c(is.nan(5.0 %% 0.0), is.infinite(5.0 %/% 0.0), is.na(NA_real_ %% 2.0), is.nan(NA_real_ %% 2.0))))
# CHECK-NEXT: [1]  0  3  0 -3
# CHECK-NEXT: [1]  TRUE  TRUE  TRUE FALSE

# --- math_intrinsics_trig_exp_log_sqrt_abs ---
print(c(sin(0.0), cos(0.0), exp(0.0), log(1.0), sqrt(9.0), abs(-4.25)))
print(c(exp(-Inf), exp(Inf), log(Inf), log(0.0)))
print(suppressWarnings(c(is.nan(sin(Inf)), is.nan(cos(-Inf)), is.nan(log(-1.0)), is.nan(sqrt(-4.0)))))
na_math <- c(sin(NA_real_), cos(NA_real_), exp(NA_real_), log(NA_real_), sqrt(NA_real_), abs(NA_real_))
print(c(all(is.na(na_math)), any(is.nan(na_math))))
# CHECK-NEXT: [1] 0.00 1.00 1.00 0.00 3.00 4.25
# CHECK-NEXT: [1]    0  Inf  Inf -Inf
# CHECK-NEXT: [1] TRUE TRUE TRUE TRUE
# CHECK-NEXT: [1]  TRUE FALSE

# --- rounding_intrinsics_floor_ceiling_trunc_round_signif ---
v <- c(-2.7, -2.5, -2.2, 0.0, 2.2, 2.5, 2.7, 3.5)
print(floor(v))
print(ceiling(v))
print(trunc(v))
print(round(v))
print(round(c(1.2345, -1.2345), digits = 2L))
print(signif(c(1234.56, -0.09876), digits = 3L))
na_rnd <- c(floor(NA_real_), ceiling(NA_real_), trunc(NA_real_), round(NA_real_), signif(NA_real_, 2L))
print(c(all(is.na(na_rnd)), any(is.nan(na_rnd))))
# CHECK-NEXT: [1] -3 -3 -3  0  2  2  2  3
# CHECK-NEXT: [1] -2 -2 -2  0  3  3  3  4
# CHECK-NEXT: [1] -2 -2 -2  0  2  2  2  3
# CHECK-NEXT: [1] -3 -2 -2  0  2  2  3  4
# CHECK-NEXT: [1]  1.23 -1.23
# CHECK-NEXT: [1] 1230.0000   -0.0988
# CHECK-NEXT: [1]  TRUE FALSE
