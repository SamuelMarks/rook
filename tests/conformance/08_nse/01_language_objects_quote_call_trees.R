# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 08.1: Language objects (quote, call, as.call, as.symbol, predicates, call tree mutation).
# RUN: %rook run %s

# --- quote_call_as_call_as_symbol_and_predicates ---
q <- quote(f(x, 2L))
s <- as.symbol("my_var")
c_built <- call("+", 10L, 32L)
c_from_list <- as.call(list(as.symbol("*"), 6L, 7L))
print(c(is.language(q), is.call(q), is.symbol(q), is.symbol(s), is.language(s)))
print(c(typeof(q), typeof(s)))
print(c(eval(c_built), eval(c_from_list)))
# CHECK: [1]  TRUE  TRUE FALSE  TRUE  TRUE
# CHECK-NEXT: [1] "language" "symbol"
# CHECK-NEXT: [1] 42 42

# --- indexing_and_mutating_call_trees ---
expr <- quote(100L - 25L)
print(c(length(expr), as.character(expr[[1L]]), expr[[2L]], expr[[3L]]))
expr[[1L]] <- as.symbol("+")
expr[[3L]] <- 50L
print(c(deparse(expr), eval(expr)))
# CHECK-NEXT: [1] "3"   "-"   "100" "25"
# CHECK-NEXT: [1] "100L + 50L" "150"
