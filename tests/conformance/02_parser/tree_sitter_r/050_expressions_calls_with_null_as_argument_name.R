# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Calls With NULL As Argument Name
# RUN: %rook_fc1 --unparse %s

fn(NULL =)
fn(NULL =,)
fn(NULL = 1)

# This was likely added to R to support this case for `switch()`
switch(typeof(x), NULL = this, integer = that)
