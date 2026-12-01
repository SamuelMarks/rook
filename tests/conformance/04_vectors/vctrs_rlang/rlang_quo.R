# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 21
print(tryCatch({ quo_get_expr(10L); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 22
print(tryCatch({ quo_set_expr(10L, NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 23
print(tryCatch({ quo_get_env(10L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 24
print(tryCatch({ quo_set_env(10L, env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 250
print(tryCatch({ q + 10; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 251
print(tryCatch({ q > q; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 252
print(tryCatch({ 10 == q; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 254
print(tryCatch({ abs(q); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 259
print(tryCatch({ -q; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
