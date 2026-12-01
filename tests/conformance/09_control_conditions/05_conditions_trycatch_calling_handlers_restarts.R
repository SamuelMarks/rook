# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 09.5: stop, warning, message, simpleError/Warning, tryCatch, withCallingHandlers, withRestarts, invokeRestart, and suppressors.
# RUN: %rook run %s

# --- simple_conditions_and_trycatch_unwinding_with_finally ---
se <- simpleError("bad_input")
sw <- simpleWarning("careful")
print(c(inherits(se, "error"), inherits(se, "condition"), conditionMessage(se)))
print(c(inherits(sw, "warning"), conditionMessage(sw)))
log_tc <- character(0)
val_tc <- tryCatch({
  log_tc <- c(log_tc, "body")
  stop("halt_now")
}, error = function(e) {
  log_tc <<- c(log_tc, paste0("err:", conditionMessage(e)))
  99L
}, finally = {
  log_tc <- c(log_tc, "finally")
})
print(val_tc)
print(log_tc)
# CHECK: [1] "TRUE"      "TRUE"      "bad_input"
# CHECK-NEXT: [1] "TRUE"    "careful"
# CHECK-NEXT: [1] 99
# CHECK-NEXT: [1] "body"         "err:halt_now" "finally"

# --- withCallingHandlers_in_place_vs_withRestarts_and_suppressors ---
seen_w <- character(0)
res_wch <- withCallingHandlers({
  warning("w_one")
  message("m_one")
  123L
}, warning = function(w) {
  seen_w <<- c(seen_w, conditionMessage(w))
  invokeRestart("muffleWarning")
}, message = function(m) {
  seen_w <<- c(seen_w, trimws(conditionMessage(m)))
  invokeRestart("muffleMessage")
})
print(res_wch)
print(seen_w)
rec <- withCallingHandlers(
  withRestarts({
    stop("recoverable")
  }, use_fallback = function(v) v * 10L),
  error = function(e) invokeRestart("use_fallback", 7L)
)
print(rec)
print(suppressWarnings({ warning("hidden_w"); suppressMessages({ message("hidden_m"); 42L }) }))
# CHECK-NEXT: [1] 123
# CHECK-NEXT: [1] "w_one" "m_one"
# CHECK-NEXT: [1] 70
# CHECK-NEXT: [1] 42
