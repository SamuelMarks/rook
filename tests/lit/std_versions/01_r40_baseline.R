# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: %rook check --std r4.0 %s && %rook run --std r4.0 %s
#
# Verifies baseline R 4.0 raw strings and R.version metadata under `--std r4.0`.
# CHECK: rook check ok
# CHECK: [1] "0.5"

s <- r"(r4.0-ok)"
print(R.version$minor)
