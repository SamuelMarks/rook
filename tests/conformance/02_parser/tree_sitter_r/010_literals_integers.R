# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Integers
# RUN: %rook_fc1 --unparse %s

12332L
0L
12L
1e1L
# Technically, R parses these as floats with a warning, but for our purposes this is good enough
0.1L
.1L
