# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Behavioral Specification Card (DOM03-SCALAR-005)

id = DOM03-SCALAR-005
domain = 3
title = Implicit and explicit atomic-to-generic coercion lattice
contract = Combining values via c() promotes upward along NULL < raw < logical < integer < double < complex < character < list < expression.

case = raw_and_logical | typeof(c(as.raw(1L), TRUE)) => [1] "logical"
case = logical_and_int | typeof(c(TRUE, 2L)) => [1] "integer"
case = int_and_double | typeof(c(2L, 3.5)) => [1] "double"
case = double_and_complex | typeof(c(3.5, 1+2i)) => [1] "complex"
case = complex_and_char | typeof(c(1+2i, 'x')) => [1] "character"
case = char_and_list | typeof(c('x', list(1L))) => [1] "list"
