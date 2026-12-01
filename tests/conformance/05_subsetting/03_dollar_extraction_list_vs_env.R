# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 05.3: Dollar $ extraction (partial matching on lists/pairlists vs exact lookup on environments).
# RUN: %rook run %s

# --- dollar_partial_matching_on_lists_and_pairlists ---
lst <- list(alpha_key = 11L, beta_key = 22L)
print(c(lst$alpha_key, lst$alp, is.null(lst$zzz)))
pl <- as.pairlist(list(first_item = 5L, second_item = 9L))
print(c(pl$fir, pl$second_item))
amb <- list(prefix_a = 1L, prefix_b = 2L)
print(is.null(amb$prefix))
# CHECK: [1] 11 11  1
# CHECK-NEXT: [1] 5 9
# CHECK-NEXT: [1] TRUE

# --- dollar_exact_only_on_environments_and_atomic_error ---
env <- new.env(parent = emptyenv())
env$alpha_key <- 77L
print(c(env$alpha_key, is.null(env$alp), is.null(env$missing)))
atom <- c(alpha_key = 1L)
print(tryCatch({ atom$alpha_key; "OK" }, error = function(e) "ATOMIC_DOLLAR_ERR"))
# CHECK-NEXT: [1] 77  1  1
# CHECK-NEXT: [1] "ATOMIC_DOLLAR_ERR"
