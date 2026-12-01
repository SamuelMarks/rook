# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions-errors.txt :: Dollar, At, Namespace, Namespace Internal With Newline Before Operator

# Newlines are not allowed before the operator, so none of these are valid
x
$y

x
@y

x
::y

x
:::y
