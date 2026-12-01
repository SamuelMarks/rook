# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/persistent-line-breaks/binary_expression.R
# RUN: %rook_fc1 --unparse %s

#| [format]
#| persistent-line-breaks = false

# Fits on one line, flatten
x |>
  foo() |>
  bar()

# Fits on one line, flatten
x <-
  1 + 1
