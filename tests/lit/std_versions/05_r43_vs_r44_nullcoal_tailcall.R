# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# RUN: not %rook check --std r4.3 %s && %rook check --std r4.4 %s && %rook run --std r4.4 %s
#
# Verifies `%||%`, `Tailcall()`, and `sort_by()` are rejected under R 4.3 (`E1005`) and accepted under R 4.4.
# CHECK: E1005
# CHECK: requires R 4.4, but target standard is R 4.3
# CHECK: rook check ok
# CHECK: [1] 15

sum_tc <- function(n, acc = 0L) if (n <= 0L) acc else Tailcall(sum_tc, n - 1L, acc + n)
vals <- sort_by(c(3L, 1L, 2L), c(3L, 1L, 2L))
out <- (NULL %||% 9L) + sum_tc(vals[[3L]])
print(out)
