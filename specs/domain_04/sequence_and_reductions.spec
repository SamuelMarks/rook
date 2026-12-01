# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM04-VEC-002)

id = DOM04-VEC-002
domain = 4
title = Sequence constructors and summary/cumulative reductions
contract = Colon, seq*, rep*, sum/prod/min/max/range/mean, cumulative scans, and parallel pmin/pmax preserve R type promotion and na.rm contracts.

case = colon_desc | identical(3L:(-1L), c(3L, 2L, 1L, 0L, -1L)) => [1] TRUE
case = seq_len_zero | identical(seq_len(0L), integer(0)) => [1] TRUE
case = rep_each_times | identical(rep(1L:2L, each = 2L, times = 2L), c(1L, 1L, 2L, 2L, 1L, 1L, 2L, 2L)) => [1] TRUE
case = sum_na_rm | identical(sum(c(1L, NA_integer_, 4L), na.rm = TRUE), 5L) => [1] TRUE
case = cumsum_int | identical(cumsum(1L:4L), c(1L, 3L, 6L, 10L)) => [1] TRUE
case = pmax_na_rm | identical(pmax(c(1L, NA_integer_, 5L), c(3L, 2L, 4L), na.rm = TRUE), c(3L, 2L, 5L)) => [1] TRUE
