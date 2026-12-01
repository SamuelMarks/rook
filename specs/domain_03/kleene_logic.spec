# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM03-SCALAR-004)

id = DOM03-SCALAR-004
domain = 3
title = Kleene three-valued logical operators and predicates
contract = FALSE & NA evaluates to FALSE, TRUE | NA evaluates to TRUE, xor propagates NA, and isTRUE/isFALSE require unattributed scalar logicals.

case = false_and_na | FALSE & NA => [1] FALSE
case = na_and_false | NA & FALSE => [1] FALSE
case = true_and_na | is.na(TRUE & NA) => [1] TRUE
case = true_or_na | TRUE | NA => [1] TRUE
case = na_or_true | NA | TRUE => [1] TRUE
case = false_or_na | is.na(FALSE | NA) => [1] TRUE
case = xor_true_na | is.na(xor(TRUE, NA)) => [1] TRUE
case = is_true_na | isTRUE(NA) => [1] FALSE
case = is_false_na | isFALSE(NA) => [1] FALSE
