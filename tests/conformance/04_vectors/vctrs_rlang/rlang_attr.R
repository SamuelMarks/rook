# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 56
print(tryCatch({ set_names(x, c("a", "b")); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
