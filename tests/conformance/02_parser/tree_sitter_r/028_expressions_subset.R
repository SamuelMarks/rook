# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Subset
# RUN: %rook_fc1 --unparse %s

foo[]
foo[,]
foo[,,]
foo[x,]
foo[x,,]
foo[,x]
foo[,,x]
foo[x,,y]
foo[,,x,,y,,]

foo[bar]
foo[1, 2]
foo[x=1,,y=3,4]
