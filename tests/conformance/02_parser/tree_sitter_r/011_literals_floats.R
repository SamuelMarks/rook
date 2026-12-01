# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Floats
# RUN: %rook_fc1 --unparse %s

.66
.11
123.4123
.1234
x <- -.66
