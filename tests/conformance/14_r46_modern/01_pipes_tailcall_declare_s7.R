# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 14: R 4.3-4.6 Modern Language Extensions (pipe extraction, %|%, Tailcall, declare, sort_by, grepv, use, S7 @).
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. R 4.3-4.6 native pipe `_$a` / `_[[i]]` / `_[i]` extraction chains
rec <- list(meta = list(scores = c(10L, 25L, 40L, 55L)))
v_pipe <- rec |> _$meta |> _$scores |> _[2L:3L] |> _[[2L]]
print(identical(v_pipe, 40L))
# CHECK: [1] TRUE

# 2. Null-coalescing `%|%` (short-circuiting non-NULL LHS)
side_cnt <- 0L
bump <- function() {
  side_cnt <<- side_cnt + 1L
  99L
}
c1 <- NULL %|% bump()
c2 <- 7L %|% bump()
print(identical(c(c1, c2, side_cnt), c(99L, 7L, 1L)))
# CHECK-NEXT: [1] TRUE

# 3. `Tailcall` mutual recursion in O(1) stack space (1,000,000 steps!)
even_tc <- function(n) if (n == 0L) TRUE else Tailcall(odd_tc, n - 1L)
odd_tc <- function(n) if (n == 0L) FALSE else Tailcall(even_tc, n - 1L)
print(even_tc(1000000L) && !odd_tc(1000000L))
# CHECK-NEXT: [1] TRUE

# 4. `declare()`, `sort_by()`, `grepv()`, `use()`, and S7-style `@` property extraction
typed_dot <- function(x, y) {
  declare(type(x = double(NA)), type(y = double(NA)))
  sum(x * y)
}
df <- data.frame(grp = c("b", "a", "a"), val = c(3L, 2L, 1L))
sorted_df <- sort_by(df, ~ grp + val)
matched_words <- grepv("^ro", c("rook", "cran", "roxygen", "base"))
use("tools", c("file_ext"))
s7_obj <- structure(list(), class = "S7_object", prop_x = 123L)
print(
  typed_dot(c(2.0, 3.0), c(4.0, 5.0)) == 23.0 &&
    identical(sorted_df$val, c(1L, 2L, 3L)) &&
    identical(matched_words, c("rook", "roxygen")) &&
    identical(file_ext("report.pdf"), "pdf") &&
    identical(s7_obj@prop_x, 123L)
)
# CHECK-NEXT: [1] TRUE
