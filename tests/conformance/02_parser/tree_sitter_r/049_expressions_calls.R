# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Calls
# RUN: %rook_fc1 --unparse %s

f()
f(,)
f(,,)
f(x,)
f(x,,)
f(,x)
f(,,x)
f(x,,y)
f(,,x,,y,,)
f(x=,)
f("x"=,)
f(,y=)

f(x)
f(1+1)
f(1 ~ 1)
f(x, y)
f(x, y = 2)
f(x = 1 + 1)
f(x, y =)
f(f2(x, y))

# Dots as unnamed and named argument
f(...)
f(, ..., 1)
f(... = 1)
f(... = ,)
f(... = ...)

# `..i` as unnamed and named argument
f(..1)
f(, ..1, 1)
f(..1 = 1)
f(..1 = ,)
f(..1 = ..1)
