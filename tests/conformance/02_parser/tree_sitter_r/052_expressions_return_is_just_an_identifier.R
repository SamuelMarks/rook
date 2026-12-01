# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: `return` Is Just An Identifier
# RUN: %rook_fc1 --unparse %s

# `return` is a regular symbol in R, not a keyword (#189). A `return()`
# call is parsed the same as any other call, with `return` as the
# identifier. A bare `return` is also parsed as an identifier.

function(x) return(x)
return(x)
return
