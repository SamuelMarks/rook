# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for IEEE-754 NA_real_ vs NaN semantics.

id = DOM03-SCALAR-001
domain = 3
title = NA_real_ vs NaN classification and arithmetic propagation
contract = IEEE-754 quiet NaN with payload 1954 represents NA_real_ (is.na TRUE, is.nan FALSE), whereas 0/0 produces quiet NaN (is.na TRUE, is.nan TRUE).

case = na_real_is_na | is.na(NA_real_) => [1] TRUE
case = na_real_not_nan | is.nan(NA_real_) => [1] FALSE
case = zero_div_zero_is_nan | is.nan(0.0 / 0.0) => [1] TRUE
case = na_real_plus_finite | is.na(NA_real_ + 42.0) => [1] TRUE
