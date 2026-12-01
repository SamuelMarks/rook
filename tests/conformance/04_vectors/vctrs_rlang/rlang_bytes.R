# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 3
print(tryCatch({ bytes2(TRUE); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 13
print(tryCatch({ bytes2(factor("1Mb")); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 93
print(tryCatch({ !x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 94
print(tryCatch({ +x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 95
print(tryCatch({ -x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 121
print(tryCatch({ x %% 2; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 122
print(tryCatch({ x %/% 2; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 123
print(tryCatch({ x & TRUE; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 124
print(tryCatch({ x | TRUE; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
