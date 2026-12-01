# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 31
print(tryCatch({ field(r, "z"); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 32
print(tryCatch({ field(r, NA_character_); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 33
print(tryCatch({ field(r, ""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 34
print(tryCatch({ field(r, letters); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 36
print(tryCatch({ field(r, 0L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 37
print(tryCatch({ field(r, NA_integer_); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 39
print(tryCatch({ field(r, 0); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 40
print(tryCatch({ field(r, NA_real_); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 41
print(tryCatch({ field(r, Inf); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 43
print(tryCatch({ field(r, mean); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 52
print(tryCatch({ field(list(1), "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 53
print(tryCatch({ field(setNames(list(1, 1), "y"), "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 73
print(tryCatch({ field(r, "x") <- 1:3; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 74
print(tryCatch({ field(r, "x") <- environment(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
