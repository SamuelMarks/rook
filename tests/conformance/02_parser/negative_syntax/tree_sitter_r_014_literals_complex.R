# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Complex
# RUN: %rook_fc1 --unparse %s

1i
0i
1.1i
.1i
1e10i
.1e10i
0x1i
0x.1i
