# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 130
print(tryCatch({ peek_name_repair_verbosity(); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
