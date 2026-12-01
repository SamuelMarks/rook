# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM03-SCALAR-002)

id = DOM03-SCALAR-002
domain = 3
title = Cross-platform NA_real_ vs NaN precedence
contract = Whenever NA_real_ (payload 1954) and IEEE quiet NaN interact in binary arithmetic, NA_real_ deterministically wins regardless of operand order.

case = na_plus_nan_is_na | is.na(NA_real_ + NaN) => [1] TRUE
case = na_plus_nan_not_nan | is.nan(NA_real_ + NaN) => [1] FALSE
case = nan_plus_na_is_na | is.na(NaN + NA_real_) => [1] TRUE
case = nan_plus_na_not_nan | is.nan(NaN + NA_real_) => [1] FALSE
case = nan_mul_na_not_nan | is.nan(NaN * NA_real_) => [1] FALSE
case = na_div_nan_not_nan | is.nan(NA_real_ / NaN) => [1] FALSE
