# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 251
print(tryCatch({ cnd("class", "msg", 10); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 287
print(tryCatch({ error_cnd("foo", foo = 1, foo = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
