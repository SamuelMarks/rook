# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM04-VEC-001)

id = DOM04-VEC-001
domain = 4
title = Binary vector recycling and zero-length propagation
contract = Binary operations recycle exact multiples silently, emit a warning on fractional recycling, and yield length-0 output without warning when either input has length 0.

case = equal_len | identical(c(1L, 2L, 3L) + c(10L, 20L, 30L), c(11L, 22L, 33L)) => [1] TRUE
case = exact_multiple | identical(c(1L, 10L) + c(1L, 2L, 3L, 4L, 5L, 6L), c(2L, 12L, 4L, 14L, 6L, 16L)) => [1] TRUE
case = fractional_len | identical(suppressWarnings(c(1L, 10L) + 1L:5L), c(2L, 12L, 4L, 14L, 6L)) => [1] TRUE
case = zero_len_double | identical(integer(0) + c(1.0, 2.0, 3.0), numeric(0)) => [1] TRUE
case = zero_len_int | identical(integer(0) + 1L:4L, integer(0)) => [1] TRUE
