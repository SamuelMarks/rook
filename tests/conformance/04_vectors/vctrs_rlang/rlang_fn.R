# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 39
print(tryCatch({ and(); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 40
print(tryCatch({ and(TRUE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 67
print(tryCatch({ minus(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 68
print(tryCatch({ minus(.y = 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 97
print(tryCatch({ or(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 98
print(tryCatch({ or(FALSE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 148
print(tryCatch({ as_function(lhs ~ ..1 + ..3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 170
print(tryCatch({ as_closure(`if`); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 184
print(tryCatch({ fn_fmls(`+`); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 185
print(tryCatch({ fn_fmls_names(`+`); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 187
print(tryCatch({ fn_fmls(`+`) <- list(a = 1, b = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 188
print(tryCatch({ fn_fmls_names(`+`) <- c("A", "B"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 210
print(tryCatch({ fn_body(c); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 228
print(tryCatch({ fn_env(1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 298
print(tryCatch({ wrapper(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 312
print(tryCatch({ as_function(quote(~foo)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
