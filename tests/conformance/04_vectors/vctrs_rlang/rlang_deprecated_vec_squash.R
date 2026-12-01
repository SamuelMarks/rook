# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 176
print(tryCatch({ flatten(1); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 177
print(tryCatch({ flatten_if(list(1), function(x) TRUE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
