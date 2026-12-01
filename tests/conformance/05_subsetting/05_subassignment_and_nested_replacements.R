# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 05.5: Subassignment ([<-, [[<-, $<-) auto-extension, promotion, NULL deletion, and nested targets.
# RUN: %rook run %s

# --- auto_extension_with_na_padding_and_type_promotion ---
v <- c(10L, 20L)
v[5L] <- 50L
print(v)
iv <- c(1L, 2L, 3L)
iv[2L] <- 2.75
print(c(typeof(iv), iv == c(1.0, 2.75, 3.0)))
iv[1L] <- "hello"
print(c(typeof(iv), iv))
# CHECK: [1] 10 20 NA NA 50
# CHECK-NEXT: [1] "double" "TRUE"   "TRUE"   "TRUE"
# CHECK-NEXT: [1] "character" "hello"     "2.75"      "3"

# --- list_null_deletion_vs_single_bracket_list_null ---
lst <- list(a = 1L, b = 2L, c = 3L)
lst$b <- NULL
print(c(length(lst), names(lst)))
lst[1L] <- list(NULL)
print(c(length(lst), is.null(lst[[1L]]), lst[[2L]]))
# CHECK-NEXT: [1] "2" "a" "c"
# CHECK-NEXT: [1] 2 1 3

# --- nested_replacement_and_single_target_evaluation_order ---
log_env <- new.env(parent = emptyenv())
log_env$steps <- character(0)
tick <- function(tag, val) { log_env$steps <- c(log_env$steps, tag); val }
box <- list(vec = c(10L, 20L, 30L))
box[[tick("outer_idx", "vec")]][tick("inner_idx", 2L)] <- tick("rhs", 99L)
print(box$vec)
print(length(log_env$steps))
m <- matrix(1L:4L, 2L, 2L)
colnames(m) <- c("c1", "c2")
colnames(m)[2L] <- "updated"
print(colnames(m))
# CHECK-NEXT: [1] 10 99 30
# CHECK-NEXT: [1] 4
# CHECK-NEXT: [1] "c1"      "updated"
