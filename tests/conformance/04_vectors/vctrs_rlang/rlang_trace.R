# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 117
print(identical(any(grepl("testthat", format(trace))), FALSE))
# CHECK: [1] TRUE
# line 446
print(tryCatch({ trace_back(bottom = env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
