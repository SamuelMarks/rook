# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/table/table-default.R
# RUN: %rook_fc1 --unparse %s

# Should format as table by default
tribble(
~x,~y,
1,2,
3,4
)

a <- tribble(
~x,~y,
1,2,
3,4
)

fcase(
x<5L,1L,
x>5L,3L,
default=5L
)

a = fcase(
x<5L,1L,
x>5L,3L,
default=5L
)

rowwiseDT(
x=,y=,
1,2,
3,4
)

a <- rowwiseDT(
x=,y=,
1,2,
3,4
)

# "Sees through" namespaces and looks at the function name
tibble::tribble(
~x,~y,
1,2,
3,4
)
