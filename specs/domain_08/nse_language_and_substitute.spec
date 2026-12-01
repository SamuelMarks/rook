# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM08-NSE-001)

id = DOM08-NSE-001
domain = 8
title = Language AST objects and substitute() promise/environment rules
contract = quote/call/as.call construct manipulable call trees, and substitute() replaces promises in function frames while leaving .GlobalEnv symbols untouched by default.

case = call_eval | eval(call("+", 15L, 27L)) => [1] 42
case = mutate_call_op | local({ q <- quote(10L + 5L); q[[1L]] <- as.symbol("*"); eval(q) }) => [1] 50
case = substitute_param | local({ f <- function(expr) deparse(substitute(expr)); f(a + 1L) }) => [1] "a + 1L"
case = substitute_env_list | deparse(substitute(x + y, list(x = 2L))) => [1] "2L + y"
