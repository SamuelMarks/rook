# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM07-ENV-002)

id = DOM07-ENV-002
domain = 7
title = missing() propagation and variadic ... introspection
contract = missing() detects omitted call-site arguments even when defaults exist, and ...length / ...elt / ...names inspect variadic promises selectively.

case = missing_with_default | local({ f <- function(x = 1L) c(missing(x), x); f() }) => [1] 1 1
case = supplied_not_missing | local({ f <- function(x = 1L) c(missing(x), x); f(9L) }) => [1] 0 9
case = dots_len_and_elt | local({ f <- function(...) c(...length(), ...elt(2L)); f(stop("skip1"), 42L, stop("skip3")) }) => [1]  3 42
case = dots_names | local({ f <- function(...) ...names(); f(a = 1L, 2L, c = 3L) }) => [1] "a" ""  "c"
