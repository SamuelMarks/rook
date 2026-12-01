# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 315
print(tryCatch({ hash_file("foo.ext"); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
