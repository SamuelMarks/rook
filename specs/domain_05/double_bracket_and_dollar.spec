# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM05-SUB-002)

id = DOM05-SUB-002
domain = 5
title = Double-bracket, dollar partial matching, and subassignment promotion
contract = [[ extracts a single element (stripping outer names on vectors), $ performs partial matching on lists but exact lookup on environments, and subassignment widens atomic vectors.

case = dbl_brack_strips_name | is.null(names(c(a = 42L)[[1L]])) => [1] TRUE
case = recursive_dbl_brack | identical(list(10L, list(20L, 30L))[[c(2L, 2L)]], 30L) => [1] TRUE
case = dollar_list_partial | identical(list(alpha = 7L)$alp, 7L) => [1] TRUE
case = subassign_promote | typeof({ v <- c(1L, 2L); v[1L] <- 3.5; v }) => [1] "double"
case = subassign_extend_na | identical({ v <- 10L; v[3L] <- 30L; v }, c(10L, NA_integer_, 30L)) => [1] TRUE
