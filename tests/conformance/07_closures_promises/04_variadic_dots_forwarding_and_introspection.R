# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 07.5: Variadic ... forwarding, ...length, ...elt, ...names, ..1/..2, and argument matching.
# RUN: %rook run %s

# --- dots_forwarding_list_length_elt_names_and_dotdotN ---
dots_meta <- function(...) {
  list(n = ...length(), second = ...elt(2L), d1 = ..1, d3 = ..3, nms = ...names())
}
res <- dots_meta(first = 10L, 20L, third = 30L)
print(c(res$n, res$second, res$d1, res$d3))
print(res$nms)
lazy_elt <- function(...) ...elt(2L)
print(lazy_elt(stop("unforced_1"), 88L, stop("unforced_3")))
# CHECK: [1]  3 20 10 30
# CHECK-NEXT: [1] "first" ""      "third"
# CHECK-NEXT: [1] 88

# --- argument_matching_positional_partial_before_dots_exact_after_dots ---
fn_match <- function(long_before = 1L, ..., long_after = 2L) {
  c(long_before, ...length(), long_after)
}
print(fn_match(long_b = 10L, 99L, long_after = 20L))
print(fn_match(long_b = 10L, long_a = 99L))
# CHECK-NEXT: [1] 10  1 20
# CHECK-NEXT: [1] 10  1  2
