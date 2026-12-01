# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 131
print(tryCatch({ rep_named(1, list(1)); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
