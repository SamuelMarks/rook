# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: vctrs 0.7.3.9000 (MIT) — Copyright (c) 2023 vctrs authors / Posit Software, PBC
# RUN: %rook run %s
# Source-Ref: test-conditions.R:2
print(tryCatch({ stop_incompatible(NULL, NULL); "OK" }, error = function(e) "ERROR"))
# CHECK: [1] "ERROR"
# Source-Ref: test-conditions.R:11
print(tryCatch({ stop_incompatible_op("", NULL, NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:20
print(tryCatch({ stop_unsupported("", ""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:21
print(tryCatch({ stop_unimplemented("", ""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:22
print(tryCatch({ stop_scalar_type(NULL); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:23
print(tryCatch({ stop_names(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:24
print(tryCatch({ stop_names_cannot_be_empty(""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:25
print(tryCatch({ stop_names_cannot_be_dot_dot("..1"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-conditions.R:26
print(tryCatch({ stop_names_must_be_unique("x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-empty.R:39
print(tryCatch({ list_drop_empty(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:31
print(tryCatch({ field(r, "z"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:32
print(tryCatch({ field(r, NA_character_); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:33
print(tryCatch({ field(r, ""); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:34
print(tryCatch({ field(r, letters); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:36
print(tryCatch({ field(r, 0L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:37
print(tryCatch({ field(r, NA_integer_); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:39
print(tryCatch({ field(r, 0); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:40
print(tryCatch({ field(r, NA_real_); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:41
print(tryCatch({ field(r, Inf); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:43
print(tryCatch({ field(r, mean); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:49
print(tryCatch({ field(1:10, 1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:50
print(tryCatch({ field(list(), 1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:52
print(tryCatch({ field(list(1), "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:53
print(tryCatch({ field(setNames(list(1, 1), "y"), "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:70
print(tryCatch({ field(x, "x") <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:73
print(tryCatch({ field(r, "x") <- 1:3; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-fields.R:74
print(tryCatch({ field(r, "x") <- environment(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-list-combine.R:855
print(tryCatch({ list_combine(list(1, 2), size = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-list-combine.R:859
print(tryCatch({ list_combine(list(1, 2), indices = list(1, 2)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-list-unchop.R:563
print(tryCatch({ list_unchop(x, indices = list(c(1, 2), 3)); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-list-unchop.R:576
print(tryCatch({ list_unchop(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-names.R:384
print(identical((`names<-`(NULL, NULL)), (NULL)))
# CHECK-NEXT: [1] TRUE
# Source-Ref: test-names.R:389
print(tryCatch({ `names<-`(NULL, character()); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-names.R:393
print(tryCatch({ `names<-`(NULL, "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-names.R:404
print(tryCatch({ as_minimal_names(1:3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-names.R:957
print(tryCatch({ apply_name_spec(NULL, "foo", NULL, 2L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-size.R:164
print(tryCatch({ list_sizes(mtcars); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-size.R:165
print(tryCatch({ list_sizes(1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-subscript-loc.R:172
print(tryCatch({ num_as_location(10L, 2L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-subscript-loc.R:173
print(tryCatch({ num_as_location2(10L, 2L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-subscript-loc.R:422
print(tryCatch({ num_as_location(1:5, 3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-subscript-loc.R:963
print(tryCatch({ num_as_location(factor("foo"), 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-date-time.R:79
print(tryCatch({ new_date(1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-date-time.R:80
print(tryCatch({ new_date("x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-date-time.R:103
print(tryCatch({ new_datetime(1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-date-time.R:104
print(tryCatch({ new_datetime("x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-date-time.R:112
print(tryCatch({ new_datetime(tzone = 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-integer64.R:267
print(tryCatch({ integer64_proxy(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:12
print(tryCatch({ r$x; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:18
print(tryCatch({ format(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:95
print(tryCatch({ `names<-`(x, "x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:266
print(tryCatch({ x[[]] <- tuple(); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:325
print(tryCatch({ abs(t); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:326
print(tryCatch({ is.finite(t); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-rcrd.R:327
print(tryCatch({ is.nan(t); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:9
print(tryCatch({ new_sclr(x = 1, x = 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:20
print(tryCatch({ x$z; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:21
print(tryCatch({ x$z <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:52
print(tryCatch({ x["a"]; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:53
print(tryCatch({ x["a"] <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:55
print(tryCatch({ names(x) <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:56
print(tryCatch({ dim(x) <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:57
print(tryCatch({ dimnames(x) <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:58
print(tryCatch({ levels(x) <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:59
print(tryCatch({ is.na(x) <- 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:61
print(tryCatch({ c(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:62
print(tryCatch({ abs(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:63
print(tryCatch({ x + 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:64
print(tryCatch({ Arg(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:65
print(tryCatch({ sum(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:66
print(tryCatch({ order(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:67
print(tryCatch({ levels(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:68
print(tryCatch({ t(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:69
print(tryCatch({ unique(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:70
print(tryCatch({ duplicated(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:71
print(tryCatch({ anyDuplicated(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:72
print(tryCatch({ as.logical(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:73
print(tryCatch({ as.integer(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:74
print(tryCatch({ as.double(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:75
print(tryCatch({ as.character(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:76
print(tryCatch({ as.Date(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:77
print(tryCatch({ as.POSIXct(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-sclr.R:82
print(tryCatch({ summary(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-table.R:220
print(tryCatch({ new_table(1L, 1); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-table.R:221
print(tryCatch({ new_table(1:2, 1L); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-unspecified.R:115
print(tryCatch({ unspecified(1:3); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:115
print(tryCatch({ as.POSIXlt(x); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:165
print(tryCatch({ x == 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:166
print(tryCatch({ x != 1; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:194
print(tryCatch({ is.na(x) <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:195
print(tryCatch({ is.na(x) <- 5; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:311
print(tryCatch({ names(x) <- c("x", "y", "z"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:312
print(tryCatch({ names(x) <- NULL; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:384
print(tryCatch({ x1$a; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:385
print(tryCatch({ x1$a <- 2; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:399
print(tryCatch({ dim(x) <- c(2, 2); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:400
print(tryCatch({ dimnames(x) <- list("x"); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:401
print(tryCatch({ levels(x) <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:439
print(tryCatch({ h[[1]] <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:440
print(tryCatch({ h[1] <- "x"; "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:529
print(tryCatch({ as.character(h); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:530
print(tryCatch({ as.integer(h); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
# Source-Ref: test-type-vctr.R:555
print(tryCatch({ t(h); "OK" }, error = function(e) "ERROR"))
# CHECK-NEXT: [1] "ERROR"
