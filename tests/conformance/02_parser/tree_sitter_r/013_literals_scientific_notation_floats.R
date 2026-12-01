# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Scientific Notation Floats
# RUN: %rook_fc1 --unparse %s

1e322
1e-3
1e+3
1.8e10
1.e10
1e10
