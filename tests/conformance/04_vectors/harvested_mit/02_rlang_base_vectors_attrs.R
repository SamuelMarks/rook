# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: rlang 1.3.0.9000 (MIT) — Copyright (c) 2020 rlang authors / Posit Software, PBC
# RUN: %rook run %s
# Source-Ref: test-attr.R:56
print(tryCatch({ set_names(x, c("a", "b")); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# Source-Ref: test-bytes.R:3
print(tryCatch({ bytes2(TRUE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:13
print(tryCatch({ bytes2(factor("1Mb")); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:93
print(tryCatch({ !x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:94
print(tryCatch({ +x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:95
print(tryCatch({ -x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:121
print(tryCatch({ x %% 2; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:122
print(tryCatch({ x %/% 2; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:123
print(tryCatch({ x & TRUE; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-bytes.R:124
print(tryCatch({ x | TRUE; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-c-api.R:222
print(tryCatch({ r_parse_eval("toupper(foo); foo"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-c-api.R:388
print(tryCatch({ dict_get(dict, quote(baz)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-c-api.R:1027
print(tryCatch({ lof_arr_push_back(lof, 0, 42); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-c-api.R:1257
print(tryCatch({ fn(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd-abort.R:40
print(tryCatch({ foo; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd-handlers.R:8
print(tryCatch({ try_fetch(f(), warning = function(cnd) NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd-handlers.R:65
print(tryCatch({ catch_cnd(stop("tilt"), "foo"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd-handlers.R:94
print(isTRUE(all.equal((globalCallingHandlers()), (list()))))
# CHECK-NEXT: [1] TRUE
# Source-Ref: test-cnd.R:251
print(tryCatch({ cnd("class", "msg", 10); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd.R:255
print(tryCatch({ cnd_type(list()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd.R:256
print(tryCatch({ cnd_type(mtcars); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-cnd.R:287
print(tryCatch({ error_cnd("foo", foo = 1, foo = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-deprecated-vec-squash.R:176
print(tryCatch({ flatten(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-deprecated-vec-squash.R:177
print(tryCatch({ flatten_if(list(1), function(x) TRUE); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-deprecated.R:56
print(tryCatch({ as_list(quote(symbol)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-deprecated.R:73
print(tryCatch({ as_integer(1.5); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-deprecated.R:74
print(tryCatch({ as_logical(1.5); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-expr.R:79
print(tryCatch({ expr_name(1:2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-expr.R:86
print(identical((TRUE), (TRUE)))
# CHECK-NEXT: [1] TRUE
# Source-Ref: test-formula.R:12
print(tryCatch({ f_rhs(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-formula.R:13
print(tryCatch({ f_rhs(`~`()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-formula.R:14
print(tryCatch({ f_rhs(`~`(1, 2, 3)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-formula.R:16
print(tryCatch({ f_lhs(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-formula.R:17
print(tryCatch({ f_lhs(`~`()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-formula.R:18
print(tryCatch({ f_lhs(`~`(1, 2, 3)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-hash.R:315
print(tryCatch({ hash_file("foo.ext"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-names.R:130
print(tryCatch({ peek_name_repair_verbosity(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-nse-defuse.R:226
print(tryCatch({ lapply(1:2, captureArgInfo); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-nse-inject.R:691
print(tryCatch({ dots_splice(a := b := c); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-nse-inject.R:699
print(tryCatch({ object; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-parse.R:21
print(tryCatch({ summary(conn); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:46
print(tryCatch({ new_quosure(quote(a), env = list()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:184
print(tryCatch({ new_quosures(list(1)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:250
print(tryCatch({ q + 10; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:251
print(tryCatch({ q > q; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:252
print(tryCatch({ 10 == q; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:254
print(tryCatch({ abs(q); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:259
print(tryCatch({ -q; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-quo.R:276
print(tryCatch({ new_quosure(NULL, NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-s3.R:77
print(tryCatch({ unbox(NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-trace.R:117
print(identical((any(grepl("testthat", format(trace)))), (FALSE)))
# CHECK-NEXT: [1] TRUE
# Source-Ref: test-type-check.R:158
print(tryCatch({ check_formula(f); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-types.R:65
print(tryCatch({ expect_false(is_finite(NA)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-vec-new.R:131
print(tryCatch({ rep_named(1, list(1)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-vec.R:83
print(tryCatch({ are_na(mtcars); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
