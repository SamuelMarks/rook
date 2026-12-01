# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM05-SUB-001)

id = DOM05-SUB-001
domain = 5
title = Single-bracket subsetting across all 7 index modes
contract = x[i] supports positive, negative, logical (with recycling and NA), character, empty, NULL, and out-of-bounds positive indices while forbidding mixed sign indices.

case = pos_idx | identical((10L:14L)[c(3L, 1L, 0L)], c(12L, 10L)) => [1] TRUE
case = neg_idx | identical((10L:13L)[c(-2L, 0L, -4L)], c(10L, 12L)) => [1] TRUE
case = lgl_na_idx | identical(c(10L, 20L, 30L)[c(TRUE, NA, FALSE)], c(10L, NA_integer_)) => [1] TRUE
case = chr_unmatched | identical(unname(c(a = 1L, b = 2L)[c("b", "z", NA_character_)]), c(2L, NA_integer_, NA_integer_)) => [1] TRUE
case = empty_idx | identical(c(a = 1L, b = 2L)[], c(a = 1L, b = 2L)) => [1] TRUE
case = null_idx | identical((1L:4L)[NULL], integer(0)) => [1] TRUE
case = oob_pos | identical((10L:11L)[c(1L, 5L)], c(10L, NA_integer_)) => [1] TRUE
