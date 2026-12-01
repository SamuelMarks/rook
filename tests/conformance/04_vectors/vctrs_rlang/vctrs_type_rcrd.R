# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 95
print(tryCatch({ `names<-`(x, "x"); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 266
print(tryCatch({ x[[]] <- tuple(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
