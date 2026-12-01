# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Functions With `return` As Parameter Name
# RUN: %rook_fc1 --unparse %s

# `return` is not a reserved word in R (it's not in `?Reserved`), so it is
# allowed as a parameter name (#189).

function(return) return
function(return = 1) return
