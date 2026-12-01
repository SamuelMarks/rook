# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 07.3: Lazy promise evaluation, memoization, callee-frame defaults, and cycle detection.
# RUN: %rook run %s

# --- unforced_promise_never_evaluates_error_or_side_effect ---
counter <- 0L
bump <- function() { counter <<- counter + 1L; 77L }
keep_first <- function(a, b, c) a
print(keep_first(12L, stop("never forced"), bump()))
print(counter)
# CHECK: [1] 12
# CHECK-NEXT: [1] 0

# --- single_evaluation_memoization_on_repeated_reads ---
evals <- 0L
use_thrice <- function(x) x + x + x
out <- use_thrice({ evals <<- evals + 1L; 14L })
print(c(out, evals))
# CHECK-NEXT: [1] 42  1

# --- default_arguments_evaluated_lazily_in_callee_environment ---
with_defaults <- function(a, b = a * 10L + local_bias, c = b + 1L) {
  local_bias <- 5L
  c(a, b, c)
}
print(with_defaults(3L))
caller_var <- 50L
caller_vs_callee <- function(x = caller_var) {
  caller_var <- 999L
  x
}
print(caller_vs_callee())
print(caller_vs_callee(caller_var))
# CHECK-NEXT: [1]  3 35 36
# CHECK-NEXT: [1] 999
# CHECK-NEXT: [1] 50

# --- recursive_default_promise_cycle_detection ---
mutual_cycle <- function(x = y, y = x) x
self_cycle <- function(x = x + 1L) x
print(tryCatch({ mutual_cycle(); "OK" }, error = function(e) "MUTUAL_PROMISE_CYCLE"))
print(tryCatch({ self_cycle(); "OK" }, error = function(e) "SELF_PROMISE_CYCLE"))
# CHECK-NEXT: [1] "MUTUAL_PROMISE_CYCLE"
# CHECK-NEXT: [1] "SELF_PROMISE_CYCLE"
