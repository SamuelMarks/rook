# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 686
print(tryCatch({ exprs(a := b := c); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 687
print(tryCatch({ quos(a := b := c); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 691
print(tryCatch({ dots_splice(a := b := c); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 699
print(tryCatch({ object; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
