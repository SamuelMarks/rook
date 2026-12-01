# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM10-OOP-002)

id = DOM10-OOP-002
domain = 10
title = Core S4 classes, typed slots, and multiple-dispatch generic resolution
contract = setClass registers typed slot layouts, new/@ construct and access instances, and setGeneric/setMethod dispatch on multi-argument class signatures.

case = is_s4_base_int | isS4(1L) => [1] FALSE
case = s4_point_slot | identical({ setClass("SpecPt", slots = c(x = "numeric")); p <- new("SpecPt", x = 3.5); p@x }, 3.5) => [1] TRUE
