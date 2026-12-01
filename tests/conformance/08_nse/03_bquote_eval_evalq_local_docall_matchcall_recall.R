# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 08.3: bquote (.() and ..()), eval, evalq, local, do.call, match.call, and Recall.
# RUN: %rook run %s

# --- bquote_unquote_and_splice ---
val <- 5L
extra <- list(quote(10L), quote(20L))
bq1 <- bquote(x + .(val * 2L))
bq2 <- bquote(c(1L, ..(extra), 40L), splice = TRUE)
print(deparse(bq1))
print(eval(bq2))
# CHECK: [1] "x + 10L"
# CHECK-NEXT: [1]  1 10 20 40

# --- eval_datamask_evalq_local_and_docall ---
encl_env <- new.env(parent = baseenv())
encl_env$offset <- 1000L
print(eval(quote(col_a + offset), envir = list(col_a = 42L), enclos = encl_env))
evq_env <- new.env(parent = baseenv())
evalq({ k <- 7L; m <- k * 6L }, envir = evq_env)
print(evq_env$m)
outer_k <- 1L
loc_res <- local({ outer_k <- 50L; outer_k + 5L })
print(c(loc_res, outer_k))
print(do.call("paste", list("r", "o", "o", "k", sep = "-")))
# CHECK-NEXT: [1] 1042
# CHECK-NEXT: [1] 42
# CHECK-NEXT: [1] 55  1
# CHECK-NEXT: [1] "r-o-o-k"

# --- match_call_expand_dots_and_anonymous_recall ---
mc_demo <- function(first, second = 2L, ...) {
  list(
    expanded = deparse(match.call(expand.dots = TRUE)),
    collapsed = deparse(match.call(expand.dots = FALSE))
  )
}
mr <- mc_demo(sec = 20L, 10L, extra = 99L)
print(mr$expanded)
print(mr$collapsed)
fib <- (function(n) if (n <= 1L) n else Recall(n - 1L) + Recall(n - 2L))(7L)
print(fib)
# CHECK-NEXT: [1] "mc_demo(first = 10L, second = 20L, extra = 99L)"
# CHECK-NEXT: [1] "mc_demo(first = 10L, second = 20L, ... = pairlist(extra = 99L))"
# CHECK-NEXT: [1] 13
