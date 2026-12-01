# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: rlang 1.3.0.9000 (MIT) — Copyright (c) 2020 rlang authors / Posit Software, PBC
# RUN: %rook run %s
# Source-Ref: test-arg.R:93
print(tryCatch({ fn("f"); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# Source-Ref: test-arg.R:108
print(tryCatch({ missing(l[[1]]); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-arg.R:164
print(tryCatch({ clo(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-arg.R:180
print(tryCatch({ f(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-call.R:441
print(tryCatch({ call_print_type(""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-call.R:546
print(tryCatch({ call_print_fine_type(""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-call.R:651
print(identical((TRUE), (TRUE)))
# CHECK-NEXT: [1] TRUE
# Source-Ref: test-call.R:658
print(tryCatch({ call_ns(quote(foo)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-ellipsis.R:8
print(tryCatch({ f(1, 2, 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-ellipsis.R:9
print(tryCatch({ f(1, 2, 3, 4, 5); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-ellipsis.R:38
print(tryCatch({ f(1, 2, 3, xy = 4); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-ellipsis.R:117
print(tryCatch({ safe_median(1:10, y = 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-ellipsis.R:125
print(tryCatch({ f(foo); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-ellipsis.R:133
print(tryCatch({ f(foo = foo); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:24
print(tryCatch({ fn(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:69
print(tryCatch({ fn(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:70
print(tryCatch({ fn_no_dots(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:71
print(tryCatch({ fn_empty(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:165
print(tryCatch({ fn(1 + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:182
print(tryCatch({ fn(a, ); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:223
print(tryCatch({ fn(1, ); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:429
print(tryCatch({ env_dot_type(environment(), 0); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:430
print(tryCatch({ env_dot_type(environment(), -1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:431
print(tryCatch({ env_dot_type(environment(), "a"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:435
print(tryCatch({ env_dots_exist(NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:436
print(tryCatch({ env_dots_length(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:437
print(tryCatch({ env_dots_names(list()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:467
print(tryCatch({ fn(1, 2, 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:472
print(tryCatch({ fn(a = 1, b = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:477
print(tryCatch({ fn(42); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:482
print(tryCatch({ fn(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:487
print(tryCatch({ fn(x + y); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:492
print(tryCatch({ fn(x + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots-info.R:546
print(tryCatch({ outer(1 + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots.R:157
print(tryCatch({ dots_split(1, 2, .n_unnamed = 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-dots.R:158
print(tryCatch({ dots_split(1, 2, .n_unnamed = 0:1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:11
print(tryCatch({ env$stop; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:93
print(tryCatch({ env_get_list(env, "baz"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:174
print(tryCatch({ env_get(env, "b"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:175
print(tryCatch({ env_get_list(env, "b"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:270
print(tryCatch({ env_binding_type_sum(env, 1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:417
print(tryCatch({ env_binding_are_lazy("a", "b"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:462
print(tryCatch({ x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env-binding.R:582
print(tryCatch({ f(1 + 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env.R:24
print(tryCatch({ env_parent(env, 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env.R:401
print(tryCatch({ env_length(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-env.R:495
print(tryCatch({ env_name("base"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-eval-tidy.R:16
print(tryCatch({ eval_tidy(NULL, list(x = 1, x = 2)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-eval-tidy.R:22
print(tryCatch({ eval_tidy(NULL, data); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-eval-tidy.R:107
print(tryCatch({ eval_tidy(f_forced1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-eval-tidy.R:108
print(tryCatch({ eval_tidy(f_forced2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-eval-tidy.R:341
print(tryCatch({ new_data_mask(top, bottom); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-eval-tidy.R:417
print(tryCatch({ .data["a"]; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:39
print(tryCatch({ and(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:40
print(tryCatch({ and(TRUE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:67
print(tryCatch({ minus(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:68
print(tryCatch({ minus(.y = 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:97
print(tryCatch({ or(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:98
print(tryCatch({ or(FALSE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:128
print(tryCatch({ as_closure(`[<-`)(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:148
print(tryCatch({ as_function(lhs ~ ..1 + ..3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:170
print(tryCatch({ as_closure(`if`); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:298
print(tryCatch({ wrapper(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fn.R:312
print(tryCatch({ as_function(quote(~foo)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
