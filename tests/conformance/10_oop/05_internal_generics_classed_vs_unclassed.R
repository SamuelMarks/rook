# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10.5: Internal Generics ([, [[, $, length, c, rep, as.character, is.na, names) classed vs unclassed.
# RUN: %rook run %s

# --- internal_generics_dispatch_when_object_bit_set_vs_unclassed_fast_path ---
`[.ibag` <- function(x, i) unclass(x)[i] * 10L
`[[.ibag` <- function(x, i) unclass(x)[[i]] + 100L
`$.ibag` <- function(x, name) paste0("dollar:", name)
length.ibag <- function(x) 99L
as.character.ibag <- function(x, ...) "ibag_str"
is.na.ibag <- function(x) rep(FALSE, length(unclass(x)))
names.ibag <- function(x) c("n1", "n2")
c.ibag <- function(...) sum(unlist(lapply(list(...), unclass)))
rep.ibag <- function(x, ...) unclass(x) * 2L
boxed <- structure(c(3L, NA_integer_), class = "ibag")
raw_v <- unclass(boxed)
print(c(is.object(boxed), is.object(raw_v)))
print(c(boxed[1L], raw_v[1L]))
print(c(boxed[[1L]], raw_v[[1L]]))
print(boxed$anything)
print(c(length(boxed), length(raw_v)))
print(c(as.character(boxed), as.character(raw_v[1L])))
print(c(is.na(boxed), is.na(raw_v)))
print(names(boxed))
print(c(boxed, boxed))
print(rep(boxed, 1L))
# CHECK: [1]  TRUE FALSE
# CHECK-NEXT: [1] 30  3
# CHECK-NEXT: [1] 103   3
# CHECK-NEXT: [1] "dollar:anything"
# CHECK-NEXT: [1] 99  2
# CHECK-NEXT: [1] "ibag_str" "3"
# CHECK-NEXT: [1] FALSE FALSE FALSE  TRUE
# CHECK-NEXT: [1] "n1" "n2"
# CHECK-NEXT: [1] NA
# CHECK-NEXT: [1]  6 NA
