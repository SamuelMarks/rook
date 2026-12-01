# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Dollar
# RUN: %rook_fc1 --unparse %s

foo$bar
foo$bar$baz
foo$bar@baz
foo$bar()
foo$"bar"
foo$bar()$baz[[1]]$bam
foo$...
foo$..1
