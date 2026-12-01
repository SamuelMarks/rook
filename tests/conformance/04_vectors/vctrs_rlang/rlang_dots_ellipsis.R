# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 8
print(tryCatch({ f(1, 2, 3); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 9
print(tryCatch({ f(1, 2, 3, 4, 5); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 38
print(tryCatch({ f(1, 2, 3, xy = 4); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 117
print(tryCatch({ safe_median(1:10, y = 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 125
print(tryCatch({ f(foo); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 133
print(tryCatch({ f(foo = foo); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
