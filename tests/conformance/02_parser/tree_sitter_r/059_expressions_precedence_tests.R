# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Precedence Tests
# RUN: %rook_fc1 --unparse %s

A$"B"^NA
a::b$c
a$b?c
