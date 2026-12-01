# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 93
print(tryCatch({ fn("f"); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 108
print(tryCatch({ missing(l[[1]]); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 164
print(tryCatch({ clo(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 180
print(tryCatch({ f(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
