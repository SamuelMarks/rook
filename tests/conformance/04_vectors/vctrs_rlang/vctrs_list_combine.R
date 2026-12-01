# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 855
print(tryCatch({ list_combine(list(1, 2), size = 2); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 859
print(tryCatch({ list_combine(list(1, 2), indices = list(1, 2)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
