# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Subset and Subset2 Precedence
# RUN: %rook_fc1 --unparse %s

a[[b[1]]]
a[b[[1]]]
