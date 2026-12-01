# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 222
print(tryCatch({ r_parse_eval("toupper(foo); foo"); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 388
print(tryCatch({ dict_get(dict, quote(baz)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 1027
print(tryCatch({ lof_arr_push_back(lof, 0, 42); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 1257
print(tryCatch({ fn(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
