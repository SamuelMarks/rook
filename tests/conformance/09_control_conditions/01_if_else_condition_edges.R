# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 09.1: if/else condition edge cases (length > 1 error, NA error, coercion, invisible NULL).
# RUN: %rook run %s

# --- if_scalar_coercion_and_untaken_invisible_null ---
print(c(if (TRUE) "yes" else "no", if (FALSE) "yes" else "no"))
print(c(if (1L) "nz_int" else "z", if (0L) "nz" else "zero_int", if (-2.5) "nz_dbl" else "z"))
print(if ("TRUE") "parsed_true" else "no")
wv <- withVisible(if (FALSE) 123L)
print(c(is.null(wv$value), wv$visible))
# CHECK: [1] "yes" "no"
# CHECK-NEXT: [1] "nz_int"   "zero_int" "nz_dbl"
# CHECK-NEXT: [1] "parsed_true"
# CHECK-NEXT: [1]  TRUE FALSE

# --- if_error_edges_na_empty_length_gt_1_unparseable ---
print(tryCatch({ if (NA) 1L; "OK" }, error = function(e) "IF_NA_ERR"))
print(tryCatch({ if (NA_integer_) 1L; "OK" }, error = function(e) "IF_NA_INT_ERR"))
print(tryCatch({ if (logical(0)) 1L; "OK" }, error = function(e) "IF_EMPTY_ERR"))
print(tryCatch({ if (c(TRUE, TRUE)) 1L; "OK" }, error = function(e) "IF_LEN2_ERR"))
print(tryCatch({ if ("not_bool") 1L; "OK" }, error = function(e) "IF_STR_ERR"))
# CHECK-NEXT: [1] "IF_NA_ERR"
# CHECK-NEXT: [1] "IF_NA_INT_ERR"
# CHECK-NEXT: [1] "IF_EMPTY_ERR"
# CHECK-NEXT: [1] "IF_LEN2_ERR"
# CHECK-NEXT: [1] "IF_STR_ERR"
