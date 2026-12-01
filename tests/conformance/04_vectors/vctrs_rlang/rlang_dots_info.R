# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 69
print(tryCatch({ fn(1); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 70
print(tryCatch({ fn_no_dots(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 71
print(tryCatch({ fn_empty(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 165
print(tryCatch({ fn(1 + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 182
print(tryCatch({ fn(a, ); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 223
print(tryCatch({ fn(1, ); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 421
print(tryCatch({ wrapper_expr(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 422
print(tryCatch({ wrapper_env(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 429
print(tryCatch({ env_dot_type(environment(), 0); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 430
print(tryCatch({ env_dot_type(environment(), -1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 431
print(tryCatch({ env_dot_type(environment(), "a"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 435
print(tryCatch({ env_dots_exist(NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 436
print(tryCatch({ env_dots_length(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 437
print(tryCatch({ env_dots_names(list()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 467
print(tryCatch({ fn(1, 2, 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 472
print(tryCatch({ fn(a = 1, b = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 477
print(tryCatch({ fn(42); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 482
print(tryCatch({ fn(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 487
print(tryCatch({ fn(x + y); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 492
print(tryCatch({ fn(x + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 546
print(tryCatch({ outer(1 + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
