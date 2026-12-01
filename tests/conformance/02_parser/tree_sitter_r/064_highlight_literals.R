# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/highlight/literals.R
# RUN: %rook_fc1 --unparse %s

"x"
# ^ string

"\n1 + 2\u123 and \U123"
# ^ string.escape
#        ^ string.escape
#                  ^ string.escape

1L
# <- number

1.5
# ^ number

1+3i
# <- number
# ^ number
