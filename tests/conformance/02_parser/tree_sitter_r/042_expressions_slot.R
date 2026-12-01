# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Slot
# RUN: %rook_fc1 --unparse %s

foo@bar
foo@bar$baz
foo@bar()
foo@"bar"
foo@...
foo@..1
