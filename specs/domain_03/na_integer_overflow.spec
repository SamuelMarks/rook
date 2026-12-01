# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM03-SCALAR-003)

id = DOM03-SCALAR-003
domain = 3
title = Checked 32-bit signed integer arithmetic and NA_integer_ overflow
contract = 32-bit signed integers reserve INT_MIN (-2147483648) for NA_integer_ and convert signed overflow to NA_integer_ with an integer-overflow warning.

case = max_int_plus_one_na | suppressWarnings(is.na(2147483647L + 1L)) => [1] TRUE
case = min_int_minus_one_na | suppressWarnings(is.na((-2147483647L) - 1L)) => [1] TRUE
case = mul_overflow_na | suppressWarnings(is.na(65536L * 32768L)) => [1] TRUE
case = int_div_zero_na | is.na(5L %/% 0L) => [1] TRUE
case = int_mod_zero_na | is.na(5L %% 0L) => [1] TRUE
