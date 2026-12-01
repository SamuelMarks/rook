# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 157
print(tryCatch({ dots_split(1, 2, .n_unnamed = 1); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 158
print(tryCatch({ dots_split(1, 2, .n_unnamed = 0:1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
