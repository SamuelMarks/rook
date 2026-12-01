# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/persistent-line-breaks/function_definition.R
# RUN: %rook_fc1 --unparse %s

#| [format]
#| persistent-line-breaks = false

# Fits on one line, flatten
fn <- function(
  a,
  b
) {
  body
}
