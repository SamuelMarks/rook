# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Identifiers starting with `else` that are not the `else` keyword - 2 (#200)
# RUN: %rook_fc1 --unparse %s

# Correctly treats `else.x` as a single identifier, not as `else` followed by `.x`,
# but should really be a syntax error. See https://github.com/r-lib/tree-sitter-r/issues/194.
if (TRUE) {
  1
} else.x
