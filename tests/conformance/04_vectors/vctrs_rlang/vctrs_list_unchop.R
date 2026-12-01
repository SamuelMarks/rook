# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 563
print(tryCatch({ list_unchop(x, indices = list(c(1, 2), 3)); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 576
print(tryCatch({ list_unchop(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
