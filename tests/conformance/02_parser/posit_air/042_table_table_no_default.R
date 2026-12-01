# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/table/table-no-default.R
# RUN: %rook_fc1 --unparse %s

#| [format]
#| table = ["foo"]
#| default-table = false

# Should not format as table
tribble(
~x,~y,
1,2,
3,4
)

# Should not format as table
fcase(
x<5L,1L,
x>5L,3L,
default=5L
)

# Should not format as table
rowwiseDT(
x=,y=,
1,2,
3,4
)

foo(
~x,~y,
1,2,
3,4
)
