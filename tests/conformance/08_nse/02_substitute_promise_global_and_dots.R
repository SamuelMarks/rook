# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 08.2: substitute(expr, env) across promises, .GlobalEnv, explicit envs, and ... expansion.
# RUN: %rook run %s

# --- substitute_in_function_vs_global_and_dots_expansion ---
cap_fn <- function(arg_x, ...) {
  local_v <- 99L
  list(
    sub_arg = deparse(substitute(arg_x + local_v)),
    sub_dots = deparse(substitute(list(...)))
  )
}
r <- cap_fn(alpha * 2L, u + 1L, v = 3L)
print(r$sub_arg)
print(r$sub_dots)
glob_tmp_sym <- 123L
print(deparse(substitute(glob_tmp_sym + 1L)))
print(deparse(substitute(glob_tmp_sym + 1L, .GlobalEnv)))
rm("glob_tmp_sym", envir = .GlobalEnv)
# CHECK: [1] "alpha * 2L + 99L"
# CHECK-NEXT: [1] "list(u + 1L, v = 3L)"
# CHECK-NEXT: [1] "glob_tmp_sym + 1L"
# CHECK-NEXT: [1] "glob_tmp_sym + 1L"
