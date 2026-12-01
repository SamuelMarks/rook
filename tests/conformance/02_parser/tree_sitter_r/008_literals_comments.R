# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: literals.txt :: Comments
# RUN: %rook_fc1 --unparse %s

# a comment'

'# not a comment'


'
# still not a comment'
