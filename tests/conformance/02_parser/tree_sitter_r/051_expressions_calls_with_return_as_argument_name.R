# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Calls With `return` As Argument Name
# RUN: %rook_fc1 --unparse %s

# `return` is not a reserved word in R (it's not in `?Reserved`), so it is
# allowed as an argument name (#189).

fn(return = TRUE)
fn(return = )

# One specific example from #189
switch(
  x,
  return = ,
)
