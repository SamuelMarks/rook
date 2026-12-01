# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM07-ENV-001)

id = DOM07-ENV-001
domain = 7
title = Lexical closures, super-assignment, and lazy memoized promises
contract = Closures capture lexical frames by reference, <<- updates the nearest enclosing binding (or .GlobalEnv), and promises evaluate at most once upon demand.

case = lexical_capture | local({ k <- 10L; f <- function(x) x + k; k <- 25L; f(5L) }) => [1] 30
case = unforced_err_ok | local({ pick1 <- function(a, b) a; pick1(99L, stop("unforced")) }) => [1] 99
case = default_sees_local | local({ f <- function(x, y = x + z) { z <- 7L; y }; f(3L) }) => [1] 10
case = recursive_default_err | tryCatch({ f <- function(x = y, y = x) x; f() }, error = function(e) "CYCLE_ERR") => [1] "CYCLE_ERR"
