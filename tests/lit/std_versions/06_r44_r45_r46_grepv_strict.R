# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: not %rook check --std r4.4 %s && %rook check --std r4.5 %s && not %rook check --std r4.5 --strict-r46 %s && %rook check --std r4.6 --strict-r46 %s
#
# Verifies `grepv()` is rejected under R 4.4, accepted under R 4.5, and `--strict-r46` requires R 4.6.
# CHECK: E1005
# CHECK: requires R 4.5, but target standard is R 4.4
# CHECK: rook check ok
# CHECK: E1005
# CHECK: requires R 4.6, but target standard is R 4.5
# CHECK: rook check ok

matched <- grepv("^r4", c("r4.5", "r4.6", "other"))
idx <- seq_along(matched)
