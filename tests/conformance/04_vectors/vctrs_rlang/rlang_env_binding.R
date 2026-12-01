# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 11
print(tryCatch({ env$stop; "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 93
print(tryCatch({ env_get_list(env, "baz"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 146
print(tryCatch({ env_bind(env(), 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 147
print(tryCatch({ env_bind(env(), !!!list(1)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 174
print(tryCatch({ env_get(env, "b"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 175
print(tryCatch({ env_get_list(env, "b"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 191
print(tryCatch({ fn(env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 270
print(tryCatch({ env_binding_type_sum(env, 1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 417
print(tryCatch({ env_binding_are_lazy("a", "b"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 462
print(tryCatch({ x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 582
print(tryCatch({ f(1 + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
