# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 16
print(tryCatch({ eval_tidy(NULL, list(x = 1, x = 2)); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 22
print(tryCatch({ eval_tidy(NULL, data); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 107
print(tryCatch({ eval_tidy(f_forced1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 108
print(tryCatch({ eval_tidy(f_forced2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 417
print(tryCatch({ .data["a"]; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 471
print(tryCatch({ eval_tidy(quote(.env[["cyl"]]), mtcars, env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
