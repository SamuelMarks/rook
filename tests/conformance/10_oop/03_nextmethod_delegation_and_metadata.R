# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 10.3: NextMethod (.Class, .Generic, .Method metadata, argument overrides, multi-step delegation).
# RUN: %rook run %s

# --- nextmethod_chain_metadata_and_argument_override ---
step <- function(x, bonus = 1L) UseMethod("step")
step.child <- function(x, bonus = 1L) {
  meta <- paste(.Generic, .Method, paste(.Class, collapse = "/"), sep = "|")
  paste0("child[", meta, "]->", NextMethod("step", bonus = 10L))
}
step.parent <- function(x, bonus = 1L) {
  paste0("parent(", bonus, ")->", NextMethod("step"))
}
step.default <- function(x, bonus = 1L) {
  paste0("base(", unclass(x) + bonus, ")")
}
obj <- structure(5L, class = c("child", "parent"))
print(step(obj))
# CHECK: [1] "child[step|step.child|child/parent]->parent(10)->base(15)"
