# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 07.4: missing() propagation across direct calls, defaults, empty slots, and forwarded calls.
# RUN: %rook run %s

# --- direct_defaulted_empty_slot_and_reassigned_missing ---
inspect_m <- function(a, b = 10L) {
  m_before <- c(missing(a), missing(b))
  val_b <- b
  m_after_force <- missing(b)
  b <- 99L
  m_after_assign <- missing(b)
  c(m_before, val_b == 10L, m_after_force, m_after_assign)
}
print(inspect_m())
print(inspect_m(1L))
print(inspect_m(1L, 2L))
print(inspect_m(, 2L))
# CHECK: [1]  TRUE  TRUE  TRUE  TRUE FALSE
# CHECK-NEXT: [1] FALSE  TRUE  TRUE  TRUE FALSE
# CHECK-NEXT: [1] FALSE FALSE FALSE FALSE FALSE
# CHECK-NEXT: [1]  TRUE FALSE FALSE FALSE FALSE

# --- missing_forwarded_across_wrapper_calls ---
inner_m <- function(x) missing(x)
outer_m <- function(y) inner_m(y)
print(c(outer_m(), outer_m(NULL), outer_m(42L)))
# CHECK-NEXT: [1]  TRUE FALSE FALSE
