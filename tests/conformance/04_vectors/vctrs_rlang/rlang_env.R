# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# RUN: %rook run %s

# line 24
print(tryCatch({ env_parent(env, 3); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# line 94
print(tryCatch({ get_env(list()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 162
print(tryCatch({ child_env(env(), 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 166
print(tryCatch({ env(env(), 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 391
print(tryCatch({ env_poke_parent(global_env(), env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 392
print(tryCatch({ env_poke_parent(empty_env(), env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 393
print(tryCatch({ env_poke_parent(base_env(), env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 397
print(tryCatch({ env_poke_parent(env, env()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 401
print(tryCatch({ env_length(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# line 495
print(tryCatch({ env_name("base"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
