# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 09.4: on.exit(expr, add, after) LIFO/FIFO ordering on normal return, early return, and error unwind.
# RUN: %rook run %s

# --- on_exit_replace_fifo_and_lifo_ordering ---
trace <- character(0)
run_fifo_lifo <- function() {
  on.exit(trace <<- c(trace, "discarded"), add = FALSE)
  on.exit(trace <<- c(trace, "first"), add = FALSE)
  on.exit(trace <<- c(trace, "after_last"), add = TRUE, after = TRUE)
  on.exit(trace <<- c(trace, "before_first"), add = TRUE, after = FALSE)
  "RET_OK"
}
print(run_fifo_lifo())
print(trace)
# CHECK: [1] "RET_OK"
# CHECK-NEXT: [1] "before_first" "first"        "after_last"

# --- on_exit_early_return_and_uncaught_error_unwind ---
events <- character(0)
early_fn <- function(flag) {
  on.exit(events <<- c(events, "exit_early"), add = TRUE)
  if (flag) return(10L)
  20L
}
err_fn <- function() {
  on.exit(events <<- c(events, "exit_on_error"), add = TRUE)
  stop("boom")
}
print(early_fn(TRUE))
print(tryCatch(err_fn(), error = function(e) "CAUGHT_BOOM"))
print(events)
# CHECK-NEXT: [1] 10
# CHECK-NEXT: [1] "CAUGHT_BOOM"
# CHECK-NEXT: [1] "exit_early"    "exit_on_error"
