# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 79
print(tryCatch({ expr_name(1:2); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 80
print(tryCatch({ expr_name(env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
