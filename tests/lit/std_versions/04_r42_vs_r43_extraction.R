# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: not %rook check --std r4.2 %s && %rook check --std r4.3 %s
#
# Verifies `_$col` pipe extraction chains are rejected under R 4.2 (`E1005`) and accepted under R 4.3.
# CHECK: E1005
# CHECK: requires R 4.3, but target standard is R 4.2
# CHECK: rook check ok

v <- list(col = 42L) |> _$col
