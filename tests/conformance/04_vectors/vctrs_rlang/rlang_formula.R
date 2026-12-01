# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 12
print(tryCatch({ f_rhs(1); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 13
print(tryCatch({ f_rhs(`~`()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 14
print(tryCatch({ f_rhs(`~`(1, 2, 3)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 16
print(tryCatch({ f_lhs(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 17
print(tryCatch({ f_lhs(`~`()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 18
print(tryCatch({ f_lhs(`~`(1, 2, 3)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 20
print(tryCatch({ f_env(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
