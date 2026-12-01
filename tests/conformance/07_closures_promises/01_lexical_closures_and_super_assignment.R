# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 07.2: Lexical closure capture, mutable upvalues, and <<- / ->> super-assignment.
# RUN: %rook run %s

# --- independent_mutable_closure_instances ---
make_acc <- function(start) {
  total <- start
  list(
    add = function(d) { total <<- total + d; total },
    get = function() total
  )
}
c1 <- make_acc(10L)
c2 <- make_acc(100L)
print(c(c1$add(5L), c1$add(3L), c2$add(20L), c1$get(), c2$get()))
# CHECK: [1]  15  18 120  18 120

# --- nested_super_assignment_chain_and_global_fallback ---
outer_fn <- function() {
  shared <- 1L
  mid_fn <- function() {
    inner_fn <- function() {
      shared <<- shared + 40L
      999L ->> rook_super_global_var
    }
    inner_fn()
  }
  mid_fn()
  shared
}
res_shared <- outer_fn()
print(c(res_shared, exists("rook_super_global_var", envir = .GlobalEnv), rook_super_global_var))
rm("rook_super_global_var", envir = .GlobalEnv)
# CHECK-NEXT: [1]  41   1 999
