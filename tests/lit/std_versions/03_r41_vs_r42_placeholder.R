# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: not %rook check --std r4.1 %s && %rook check --std r4.2 %s
#
# Verifies named `_` pipe placeholder is rejected under R 4.1 (`E1005`) and accepted under R 4.2.
# CHECK: E1005
# CHECK: requires R 4.2, but target standard is R 4.1
# CHECK: rook check ok

xs <- 5L |> seq(from = 1L, to = _)
