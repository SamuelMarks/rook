# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/skip/skip-graph-from-literal.R
# RUN: %rook_fc1 --unparse %s

#| [format]
#| skip = ["graph_from_literal"]

# Skips formatting
graph_from_literal(A +-+ B +---+ C ++ D + E)

# Line length does not get respected!
graph_from_literal(A +-+ B +---+ C ++ D + E + SomeOtherLongThing + ThatOneAsWellThatIsLong)

# Stays expanded
graph_from_literal(
    A +-+ B +---+ C ++ D + E
)

# Nothing protects the user from doing this, but that's what they signed up for
graph_from_literal(A
+-+
B
+---+
C ++ D + E
)
