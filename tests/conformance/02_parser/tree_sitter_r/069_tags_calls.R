# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/tree-sitter-r (MIT)
# Upstream-Case: test/tags/calls.R
# RUN: %rook_fc1 --unparse %s

match(a, b)
# ^ reference.call

fn <- function() {
  foo() 
  # ^ reference.call

  bar() + baz()
  # ^ reference.call
  #        ^ reference.call
}

pkg::exported(mtcars, x = 1)
#      ^ reference.call

pkg:::internal(mtcars, x = 1)
#      ^ reference.call
