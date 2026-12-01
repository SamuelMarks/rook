# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 05.2: Double-bracket [[ extraction (exact vs partial, recursive indexing, bounds errors).
# RUN: %rook run %s

# --- exact_vs_partial_matching_and_name_stripping ---
vn <- c(alpha = 100L, beta = 200L)
el <- vn[[1L]]
print(c(el, is.null(names(el))))
lst <- list(alpha = 42L, beta = 99L)
print(is.null(lst[["alp"]]))
print(lst[["alp", exact = FALSE]])
amb <- list(alpha = 1L, alt = 2L)
print(is.null(amb[["al", exact = FALSE]]))
# CHECK: [1] 100   1
# CHECK-NEXT: [1] TRUE
# CHECK-NEXT: [1] 42
# CHECK-NEXT: [1] TRUE

# --- recursive_integer_vector_indexing_on_nested_lists ---
tree <- list(10L, list(20L, list(30L, 40L)))
print(tree[[c(2L, 1L)]])
print(tree[[c(2L, 2L, 2L)]])
print(tryCatch({ tree[[integer(0)]]; "OK" }, error = function(e) "LIST_ZERO_LEN_ERR"))
# CHECK-NEXT: [1] 20
# CHECK-NEXT: [1] 40
# CHECK-NEXT: [1] "LIST_ZERO_LEN_ERR"

# --- double_bracket_bounds_and_arity_errors ---
v <- c(10L, 20L, 30L)
print(tryCatch({ v[[integer(0)]]; "OK" }, error = function(e) "ZERO_LEN_ERR"))
print(tryCatch({ v[[c(1L, 2L)]]; "OK" }, error = function(e) "MULTI_LEN_ERR"))
print(tryCatch({ v[[0L]]; "OK" }, error = function(e) "ZERO_IDX_ERR"))
print(tryCatch({ v[[99L]]; "OK" }, error = function(e) "OOB_ERR"))
print(tryCatch({ v[[NA_integer_]]; "OK" }, error = function(e) "NA_IDX_ERR"))
print(tryCatch({ v[[-1L]]; "OK" }, error = function(e) "NEG_MULTI_ERR"))
pair <- c(7L, 8L)
print(pair[[-1L]])
# CHECK-NEXT: [1] "ZERO_LEN_ERR"
# CHECK-NEXT: [1] "MULTI_LEN_ERR"
# CHECK-NEXT: [1] "ZERO_IDX_ERR"
# CHECK-NEXT: [1] "OOB_ERR"
# CHECK-NEXT: [1] "NA_IDX_ERR"
# CHECK-NEXT: [1] "NEG_MULTI_ERR"
# CHECK-NEXT: [1] 8
