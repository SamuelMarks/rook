# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10.2: UseMethod dispatch, registerS3method lexical registration, default fallback, and receiver eval.
# RUN: %rook run %s

# --- usemethod_class_chain_default_and_single_eval ---
eval_hits <- 0L
greet <- function(x, tag = "std") UseMethod("greet")
greet.alpha <- function(x, tag = "std") paste0("alpha:", x, ":", tag)
greet.default <- function(x, tag = "std") paste0("default:", x, ":", tag)
make_rx <- function() { eval_hits <<- eval_hits + 1L; structure(7L, class = c("unknown_sub", "alpha")) }
print(greet(make_rx(), tag = "custom"))
print(eval_hits)
print(greet(42L))
# CHECK: [1] "alpha:7:custom"
# CHECK-NEXT: [1] 1
# CHECK-NEXT: [1] "default:42:std"

# --- registerS3method_from_lexical_enclosure ---
local({
  secret_fmt <- function(x) paste0("registered:", unclass(x))
  registerS3method("greet", "lex_cls", secret_fmt)
})
print(greet(structure(99L, class = "lex_cls")))
# CHECK-NEXT: [1] "registered:99"
