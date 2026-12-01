# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM09-CTRL-002)

id = DOM09-CTRL-002
domain = 9
title = on.exit LIFO/FIFO ordering and structured condition/restart handling
contract = on.exit executes registered cleanup expressions on return or error unwind, withCallingHandlers signals in-place, and invokeRestart transfers to named restarts.

case = on_exit_lifo | identical({ log <- character(0); (function() { on.exit(log <<- c(log, "A"), add = TRUE); on.exit(log <<- c(log, "B"), add = TRUE, after = FALSE) })(); log }, c("B", "A")) => [1] TRUE
case = trycatch_finally | identical({ f <- FALSE; r <- tryCatch(stop("x"), error = function(e) "CAUGHT", finally = { f <- TRUE }); c(r, as.character(f)) }, c("CAUGHT", "TRUE")) => [1] TRUE
case = calling_handler_resume | identical({ w <- 0L; v <- withCallingHandlers({ warning('w1'); 7L }, warning = function(c) { w <<- w + 1L; invokeRestart('muffleWarning') }); c(w, v) }, c(1L, 7L)) => [1] TRUE
case = custom_restart | identical(withRestarts(invokeRestart('use_val', 55L), use_val = function(z) z + 1L), 56L) => [1] TRUE
