# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: posit-dev/ark 0.1.0 (MIT) — Copyright (c) 2024 Posit Software, PBC
# RUN: %rook run %s

print(identical(sort(names(as.environment(list(c = 1, b = 2, a = 3)))), c("a", "b", "c")))
# CHECK: [1] TRUE
print(identical(ls(as.environment(list(.a = 1, b = 2, c = 3)), all.names = FALSE), c("b", "c")))
# CHECK-NEXT: [1] TRUE
print(identical(ls(as.environment(list(.a = 1, b = 2, c = 3)), all.names = TRUE), c(".a", "b", "c")))
# CHECK-NEXT: [1] TRUE
print(identical(is.environment(new.env(parent = emptyenv())), TRUE))
# CHECK-NEXT: [1] TRUE
print(identical({ x <- drop(matrix(as.double(1:4), ncol = 1)); x + 1 }, c(2, 3, 4, 5)))
# CHECK-NEXT: [1] TRUE
print(identical({ e <- new.env(parent = baseenv()); delayedAssign("p", 21L * 2L, assign.env = e); e$p }, 42L))
# CHECK-NEXT: [1] TRUE
