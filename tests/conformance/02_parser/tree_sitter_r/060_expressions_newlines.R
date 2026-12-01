# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Newlines
# RUN: %rook_fc1 --unparse %s

apple
(banana)

{
  apple
  (banana)
}

(
  apple
  (banana)
)
