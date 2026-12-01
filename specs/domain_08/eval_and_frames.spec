# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM08-NSE-002)

id = DOM08-NSE-002
domain = 8
title = bquote splicing, data-mask eval, match.call, Recall, and frame introspection
contract = bquote supports .() and ..() splicing, eval resolves list data masks with enclosing frames, and sys.nframe/parent.frame inspect dynamic call chains.

case = bquote_splice | local({ k <- 3L; xs <- list(quote(10L), quote(20L)); eval(bquote(sum(.(k), ..(xs)), splice = TRUE)) }) => [1] 33
case = eval_datamask | local({ encl <- 100L; eval(quote(col + encl), list(col = 23L)) }) => [1] 123
case = recall_fact | local({ fact <- function(n) if (n <= 1L) 1L else n * Recall(n - 1L); fact(5L) }) => [1] 120
case = parent_frame_lookup | local({ g <- function() eval(quote(secret), parent.frame()); f <- function() { secret <- 77L; g() }; f() }) => [1] 77
