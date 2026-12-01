# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 20
print(tryCatch({ x$z; "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 21
print(tryCatch({ x$z <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
