# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Switch
# RUN: %rook_fc1 --unparse %s

switch(foo,
  x = 1,
  "y" = 2,
  z = ,
  3
)
