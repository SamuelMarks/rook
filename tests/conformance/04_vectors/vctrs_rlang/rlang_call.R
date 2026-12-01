# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 4
print(tryCatch({ call2(letters); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 20
print(tryCatch({ call2(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 21
print(tryCatch({ call2(current_env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 39
print(tryCatch({ call2(quote(foo()), .ns = "bar"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 239
print(tryCatch({ call_modify(quote(foo(bar)), zap()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 441
print(tryCatch({ call_print_type(""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 546
print(tryCatch({ call_print_fine_type(""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 651
print(identical(TRUE, TRUE))
# CHECK-NEXT: [1] TRUE
# line 658
print(tryCatch({ call_ns(quote(foo)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
