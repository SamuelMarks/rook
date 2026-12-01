# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/highlight/namespace.R
# RUN: %rook_fc1 --unparse %s

pkg::fn()
# ^ namespace
#    ^ function

pkg:::fn()
# ^ namespace
#     ^ function

pkg::fn
# ^ namespace
#    ^ variable

pkg:::fn
# ^ namespace
#     ^ variable
