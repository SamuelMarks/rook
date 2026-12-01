# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Colon
# RUN: %rook_fc1 --unparse %s

1:2
(1 + 1):-5
