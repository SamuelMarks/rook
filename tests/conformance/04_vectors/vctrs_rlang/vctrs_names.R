# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/vctrs 0.7.3 (MIT) — Copyright (c) 2023 Posit Software, PBC
# RUN: %rook run %s

# line 384
print(identical(`names<-`(NULL, NULL), NULL))
# CHECK: [1] TRUE
# line 389
print(tryCatch({ `names<-`(NULL, character()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 393
print(tryCatch({ `names<-`(NULL, "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 404
print(tryCatch({ as_minimal_names(1:3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 957
print(tryCatch({ apply_name_spec(NULL, "foo", NULL, 2L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
