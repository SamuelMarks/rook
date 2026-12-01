# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/highlight/variables.R
# RUN: %rook_fc1 --unparse %s

x + y
# <- variable
#   ^ variable

x <- 1
# <- variable

# Not a variable
foo <- function() {}
# <- function

# Not a variable
foo()
# <- function
