# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: expressions.txt :: Pipe Placeholder
# RUN: %rook_fc1 --unparse %s

foo |> bar(x, y = _)
foo |> bar() |> baz(data = _)
