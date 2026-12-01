# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 05.1: Single-bracket [ vector/list subsetting across all 7 index modes.
# RUN: %rook run %s

# --- mode_1_positive_integers_and_zero_ignored ---
v <- c(10L, 20L, 30L, 40L)
print(v[c(4L, 2L, 4L, 0L, 1L)])
print(v[0L])
# CHECK: [1] 40 20 40 10
# CHECK-NEXT: integer(0)

# --- mode_2_negative_integers_and_mixed_sign_error ---
v <- c(10L, 20L, 30L, 40L, 50L)
print(v[c(-2L, -4L, 0L)])
print(v[c(-2L, -2L)])
print(tryCatch({ v[c(1L, -2L)]; "OK" }, error = function(e) "MIXED_SIGN_ERR"))
print(tryCatch({ v[c(-1L, NA_integer_)]; "OK" }, error = function(e) "NEG_NA_ERR"))
# CHECK-NEXT: [1] 10 30 50
# CHECK-NEXT: [1] 10 30 40 50
# CHECK-NEXT: [1] "MIXED_SIGN_ERR"
# CHECK-NEXT: [1] "NEG_NA_ERR"

# --- mode_3_logical_recycling_and_na_index ---
v <- c(10L, 20L, 30L, 40L)
print(v[c(TRUE, FALSE)])
print(v[c(TRUE, NA, FALSE, TRUE)])
print(v[c(FALSE, FALSE, FALSE, FALSE, TRUE)])
lst <- list(10L, 20L, 30L)
sub_lst <- lst[c(TRUE, NA, FALSE)]
print(c(length(sub_lst), sub_lst[[1L]], is.null(sub_lst[[2L]])))
# CHECK-NEXT: [1] 10 30
# CHECK-NEXT: [1] 10 NA 40
# CHECK-NEXT: [1] NA
# CHECK-NEXT: [1]  2 10  1

# --- mode_4_character_names_duplicates_na_and_unmatched ---
vn <- c(a = 10L, b = 20L, a = 30L)
r_chr <- vn[c("b", "a", "missing", NA_character_)]
print(unname(r_chr))
print(is.na(names(r_chr)))
# CHECK-NEXT: [1] 20 10 NA NA
# CHECK-NEXT: [1] FALSE FALSE  TRUE  TRUE

# --- modes_5_6_7_empty_null_and_oob_positive ---
vn <- structure(c(a = 5L, b = 6L), tag = "keep")
v_emp <- vn[]
print(c(identical(v_emp, vn), attr(v_emp, "tag")))
v_null <- vn[NULL]
print(c(typeof(v_null), length(v_null)))
print(unname(vn[c(1L, 5L, 2L)]))
lst_oob <- list(10L, 20L)[c(2L, 5L)]
print(c(length(lst_oob), lst_oob[[1L]], is.null(lst_oob[[2L]])))
# CHECK-NEXT: [1] "TRUE" "keep"
# CHECK-NEXT: [1] "integer" "0"
# CHECK-NEXT: [1]  5 NA  6
# CHECK-NEXT: [1]  2 20  1
