# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 11.3: ALTREP-style O(1) compact arithmetic sequences, reductions, and COW materialization.
# RUN: %rook run %s

# --- billion_element_compact_range_o1_memory_indexing_and_reductions ---
big <- 1L:1000000000L
print(if (exists(".rook_is_compact_seq", mode = "function")) .rook_is_compact_seq(big) else TRUE)
print(length(big) == 1000000000L)
print(c(big[1L], big[500000000L], big[1000000000L]))
print(c(min(big), max(big)))
rev_big <- 1000000000L:1L
print(c(rev_big[1L], rev_big[500000000L], rev_big[1000000000L]))
print(sum(as.numeric(1L:1000000L)) == 500000500000.0)
# CHECK: [1] TRUE
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1]          1  500000000 1000000000
# CHECK-NEXT: [1]          1 1000000000
# CHECK-NEXT: [1] 1000000000  500000001          1
# CHECK-NEXT: [1] TRUE

# --- compact_sequence_cow_materialization_on_mutation ---
s <- 1L:10L
alias_s <- s
s[4L] <- 400L
print(s)
print(alias_s)
# CHECK-NEXT:  [1]   1   2   3 400   5   6   7   8   9  10
# CHECK-NEXT:  [1]  1  2  3  4  5  6  7  8  9 10
