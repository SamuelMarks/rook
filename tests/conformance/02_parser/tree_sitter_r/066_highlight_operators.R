# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/highlight/operators.R
# RUN: %rook_fc1 --unparse %s

?foo
# <- operator

pkg?foo
#  ^ operator

x := 1
#  ^ operator

x = 1
# ^ operator

x <- 1
# ^ operator

x <<- 1
# ^ operator

1 -> x
# ^ operator

1 ->> x
# ^ operator

~ x
# <- operator

1 ~ x
# ^ operator

x |> foo()
# ^ operator

x || y
# ^ operator

x | y
# ^ operator

x && y
# ^ operator

x & y
# ^ operator

x < y
# ^ operator

x <= y
# ^ operator

x > y
# ^ operator

x >= y
# ^ operator

x == y
# ^ operator

x != y
# ^ operator

x + y
# ^ operator

x - y
# ^ operator

x * y
# ^ operator

x / y
# ^ operator

pkg::fn
#  ^ operator

pkg:::fn
#  ^ operator

x ** y
#  ^ operator

x ^ y
# ^ operator

x$y
#^ operator

x@y
#^ operator

x:y
#^ operator

\(x) x + 1
# <- operator

!x
# <- operator
