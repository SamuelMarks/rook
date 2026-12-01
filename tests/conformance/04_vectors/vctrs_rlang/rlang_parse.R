# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 21
print(tryCatch({ summary(conn); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 77
print(tryCatch({ parse_expr(lines); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
