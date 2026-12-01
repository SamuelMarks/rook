# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 56
print(tryCatch({ as_list(quote(symbol)); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 73
print(tryCatch({ as_integer(1.5); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 74
print(tryCatch({ as_logical(1.5); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 106
print(tryCatch({ set_attrs(env(), foo = "bar"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
