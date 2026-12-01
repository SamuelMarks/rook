# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 8
print(tryCatch({ try_fetch(f(), warning = function(cnd) NULL); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 9
print(tryCatch({ try_fetch(f(), error = function(cnd) zap()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 65
print(tryCatch({ catch_cnd(stop("tilt"), "foo"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 94
print(identical(globalCallingHandlers(), list()))
# CHECK-NEXT: [1] TRUE
