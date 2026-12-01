# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/air (MIT)
# Upstream-Case: crates/air_r_formatter/tests/specs/r/dot_dot_i.R
# RUN: %rook_fc1 --unparse %s

..1

..10

function(...) {
  ..1 + ..2
}
