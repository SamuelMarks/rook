# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 194
print(tryCatch({ is.na(x) <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 310
print(tryCatch({ names(x) <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 311
print(tryCatch({ names(x) <- c("x", "y", "z"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 312
print(tryCatch({ names(x) <- NULL; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 384
print(tryCatch({ x1$a; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 385
print(tryCatch({ x1$a <- 2; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
