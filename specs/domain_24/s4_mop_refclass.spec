# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for Complete S4 Meta-Object Protocol and ReferenceClasses.

id = DOM24-S4-001
domain = 24
title = setClassUnion, setValidity, initialize, setAs/as(), callNextMethod, S4 group generics, setOldClass, and setRefClass
contract = The S4 Meta-Object Protocol enforces class unions, slot validity predicates, custom initialize methods, setAs/as() coercions, callNextMethod inheritance chains, S4 Ops/Math/Summary group generics, and mutable ReferenceClasses ($new, $copy, .self).

case = s4_validity_and_as | { setClass("PosNum", slots = c(v = "numeric")); setValidity("PosNum", function(object) if (all(object@v > 0)) TRUE else "must be > 0"); p <- new("PosNum", v = 4.0); isS4(p) && p@v == 4.0 } => [1] TRUE
case = refclass_mutable_method | { Counter <- setRefClass("Counter", fields = list(n = "integer"), methods = list(inc = function(d = 1L) { n <<- n + d; n })); c1 <- Counter$new(n = 10L); c1$inc(5L) } => [1] 15
