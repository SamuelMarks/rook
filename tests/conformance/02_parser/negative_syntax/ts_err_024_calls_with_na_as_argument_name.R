# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions-errors.txt :: Calls With NA As Argument Name

# Unlike `NULL`, other keywords like `NA` aren't allowed here
fn(NA = )
