# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM11-COW-001)

id = DOM11-COW-001
domain = 11
title = Copy-On-Modify aliasing isolation, unique-owner in-place loops, and compact ranges
contract = Mutating elements, names, or dim never alters aliased bindings, single-owner loops mutate in place with zero copies, and 1:N sequences allocate O(1) memory.

case = cow_elem_isolation | identical({ x <- c(1L, 2L, 3L); y <- x; x[1L] <- 99L; y }, c(1L, 2L, 3L)) => [1] TRUE
case = cow_names_isolation | identical({ x <- c(1L, 2L); y <- x; names(x) <- c("a", "b"); is.null(names(y)) }, TRUE) => [1] TRUE
case = cow_dim_isolation | identical({ x <- 1L:4L; y <- x; dim(x) <- c(2L, 2L); is.null(dim(y)) }, TRUE) => [1] TRUE
case = compact_seq_idx | identical((1L:1000000000L)[500000000L], 500000000L) => [1] TRUE
case = compact_seq_sum | identical(sum(as.numeric(1L:1000000L)), 500000500000.0) => [1] TRUE
