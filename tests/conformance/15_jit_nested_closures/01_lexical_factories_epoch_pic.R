# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 15: Lexical Factory Closures, lapply Lambdas, BaseGuardEpoch Invalidation, and S3 PIC Loops.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. Multi-level lexical factory closures with mutable `<<-` upvalues
make_accumulator <- function(init) {
  state <- init
  function(delta) {
    state <<- state + delta
    state
  }
}
acc1 <- make_accumulator(10L)
acc2 <- make_accumulator(100L)
r_acc <- c(acc1(5L), acc1(7L), acc2(1L))
print(identical(r_acc, c(15L, 22L, 101L)))
# CHECK: [1] TRUE

# 2. `lapply` / `vapply` nested lambdas capturing enclosing lexical variables
run_batch_scale <- function(xs, factor, bias) {
  vapply(xs, \(el) el * factor + bias, 0.0)
}
print(identical(run_batch_scale(c(1.0, 2.0, 3.0), 4.0, 0.5), c(4.5, 8.5, 12.5)))
# CHECK-NEXT: [1] TRUE

# 3. `BaseGuardEpoch` invalidation & recompilation when shadowing a base primitive in a lexical frame
hot_arith <- function(n) {
  s <- 0L
  for (i in seq_len(n)) {
    s <- s + i
  }
  s
}
before_shadow <- hot_arith(10L)
shadowed_res <- local({
  `+` <- function(a, b) base::`+`(a * 10L, b)
  1L + 2L
})
after_shadow <- hot_arith(10L)
print(before_shadow == 55L && shadowed_res == 12L && after_shadow == 55L)
# CHECK-NEXT: [1] TRUE

# 4. S3 polymorphic inline cache (`PIC`) monomorphic -> polymorphic dispatch loop
area <- function(shape) UseMethod("area")
area.sq <- function(shape) shape$s * shape$s
area.rect <- function(shape) shape$w * shape$h
area.default <- function(shape) 0.0
shapes <- list(
  structure(list(s = 3.0), class = "sq"),
  structure(list(w = 4.0, h = 5.0), class = "rect"),
  structure(list(s = 2.0), class = "sq"),
  list(raw = 1.0)
)
tot_area <- sum(vapply(shapes, area, 0.0))
print(tot_area == 33.0)
# CHECK-NEXT: [1] TRUE
