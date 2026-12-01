# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 226
print(tryCatch({ lapply(1:2, captureArgInfo); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 373
print(tryCatch({ enquos(foo(bar)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 374
print(tryCatch({ enquos(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 375
print(tryCatch({ enquos("foo"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 377
print(tryCatch({ enexprs(foo(bar)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 378
print(tryCatch({ enexprs(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 379
print(tryCatch({ enexprs("foo"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
