# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Unary Operators
# RUN: %rook_fc1 --unparse %s

!a
+a
-a
foo(!a, +b)
foo(-a, bar)

!
  a
-  b
