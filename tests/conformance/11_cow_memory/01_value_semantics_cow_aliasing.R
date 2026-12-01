# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 11.1: Copy-On-Modify (COW) value-semantics isolation across variables, closures, lists, and arguments.
# RUN: %rook run %s

# --- element_names_dim_and_attr_mutations_preserve_aliases ---
x <- c(10L, 20L, 30L, 40L)
y <- x
x[1L] <- 999L
names(x) <- c("a", "b", "c", "d")
dim(x) <- c(2L, 2L)
attr(x, "note") <- "mutated"
print(y)
print(c(is.null(names(y)), is.null(dim(y)), is.null(attr(y, "note"))))
# CHECK: [1] 10 20 30 40
# CHECK-NEXT: [1] TRUE TRUE TRUE

# --- aliasing_across_function_arguments_closures_and_lists ---
mutate_local <- function(v) { v[2L] <- -77L; names(v) <- c("p", "q", "r"); v }
orig <- c(1L, 2L, 3L)
capture_fn <- (function(captured) function() captured)(orig)
holder <- list(saved = orig)
changed <- mutate_local(orig)
orig[3L] <- 300L
print(unname(changed))
print(orig)
print(capture_fn())
print(holder$saved)
# CHECK-NEXT: [1]   1 -77   3
# CHECK-NEXT: [1]   1   2 300
# CHECK-NEXT: [1]   1   2 300
# CHECK-NEXT: [1] 1 2 3
