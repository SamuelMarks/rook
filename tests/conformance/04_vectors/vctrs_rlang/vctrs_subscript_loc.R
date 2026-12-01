# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 963
print(tryCatch({ num_as_location(factor("foo"), 2); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
