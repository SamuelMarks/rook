# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 09.3: while, repeat, nested break/next, tryCatch finally on break, and switch.
# RUN: %rook run %s

# --- while_repeat_and_nested_break_next ---
i <- 0L
acc <- 0L
while (i < 6L) {
  i <- i + 1L
  if (i %% 2L == 0L) next
  acc <- acc + i
}
print(c(i, acc))
outer_hits <- 0L
for (a in 1L:3L) {
  k <- 0L
  repeat {
    k <- k + 1L
    if (k == 2L) break
  }
  outer_hits <- outer_hits + k
}
print(outer_hits)
# CHECK: [1] 6 9
# CHECK-NEXT: [1] 6

# --- break_interaction_with_trycatch_finally_and_on_exit ---
fin_count <- 0L
for (j in 1L:5L) {
  tryCatch({
    if (j == 3L) break
  }, finally = {
    fin_count <- fin_count + 1L
  })
}
print(c(j, fin_count))
# CHECK-NEXT: [1] 3 3

# --- switch_positional_and_character_fallthrough_and_default ---
print(c(switch(1L, "first", "second"), switch(2L, "first", "second")))
print(c(is.null(switch(0L, "a", "b")), is.null(switch(3L, "a", "b"))))
print(c(switch("a", a = , b = 42L, 99L), switch("b", a = , b = 42L, 99L), switch("other", a = , b = 42L, 99L)))
print(is.null(switch("unmatched", a = 1L, b = 2L)))
# CHECK-NEXT: [1] "first"  "second"
# CHECK-NEXT: [1] TRUE TRUE
# CHECK-NEXT: [1] 42 42 99
# CHECK-NEXT: [1] TRUE
