# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: not %rook check --std r4.0 %s && %rook check --std r4.1 %s
#
# Verifies `|>` and `\(...)` are rejected under R 4.0 (`E1005`) and accepted under R 4.1.
# CHECK: E1005
# CHECK: requires R 4.1, but target standard is R 4.0
# CHECK: rook check ok

res <- 21L |> (\(x) x * 2L)()
