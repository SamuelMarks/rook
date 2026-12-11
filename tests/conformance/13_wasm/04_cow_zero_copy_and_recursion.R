# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 13.4: Copy-On-Modify zero-copy invariants, zero-Asyncify tryCatch/restarts, and deep recursion.
# RUN: %rook run %s

# --- cow_unique_vs_shared_aliasing_parity ---
base_v <- c(10.0, 20.0, 30.0, 40.0)
alias_v <- base_v
base_v[2L] <- 99.0
print(base_v)
print(alias_v)
# CHECK: [1] 10 99 30 40
# CHECK-NEXT: [1] 10 20 30 40

# --- zero_asyncify_trycatch_and_on_exit_unwinding ---
log_events <- character(0L)
safe_div <- function(a, b) {
  on.exit(log_events <<- c(log_events, "cleanup"))
  if (b == 0.0) {
    stop("divide_by_zero")
  }
  a / b
}
caught <- tryCatch(
  safe_div(10.0, 0.0),
  error = function(e) paste0("caught:", conditionMessage(e))
)
print(caught)
print(log_events)
# CHECK-NEXT: [1] "caught:divide_by_zero"
# CHECK-NEXT: [1] "cleanup"

# --- heap_backed_self_call_and_tail_call_recursion ---
fib <- function(n) {
  if (n <= 1L) n else fib(n - 1L) + fib(n - 2L)
}
tail_sum <- function(n, acc) {
  if (n <= 0L) acc else tail_sum(n - 1L, acc + n)
}
print(fib(18L))
print(tail_sum(5000L, 0L))
# CHECK-NEXT: [1] 2584
# CHECK-NEXT: [1] 12502500
