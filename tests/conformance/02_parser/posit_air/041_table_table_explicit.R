# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/table/table-explicit.R
# RUN: %rook_fc1 --unparse %s

#| [format]
#| table = ["foo"]

foo(
~x,~y,
1,2,
3,4
)

a <- foo(
~x,~y,
1,2,
3,4
)

bar(
~x,~y,
1,2,
3,4
)

# Should format as table by default
tribble(
~x,~y,
1,2,
3,4
)

# Should format as table by default
fcase(
x<5L,1L,
x>5L,3L,
default=5L
)

# Should format as table by default
rowwiseDT(
x=,y=,
1,2,
3,4
)
