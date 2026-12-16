# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Domain 23: ALTREP Views, Active/Locked Bindings, WeakRef + Finalizer, srcref, and 64-Bit Long Vectors.
# RUN: %rook check --strict-r46 %s && %rook run %s

# 1. Custom `AltRepBacking` (`ConstantRep`, `SliceView`, `DeferredCoerce`) + transparent COW materialization
c_rep <- .rook_constant_rep(4.0, 500L)
s_view <- .rook_slice_view(c(11L, 12L, 13L, 14L, 15L))
d_coerced <- .rook_deferred_coerce(1L:4L, "double")
c_mut <- c_rep
c_mut[1L] <- 10.0
print(
  .rook_is_altrep(c_rep) &&
    sum(c_rep) == 2000.0 &&
    identical(as.integer(s_view), 11L:15L) &&
    identical(as.double(d_coerced), c(1.0, 2.0, 3.0, 4.0)) &&
    c_mut[1L] == 10.0 &&
    c_rep[1L] == 4.0
)
# CHECK: [1] TRUE

# 2. `makeActiveBinding`, `lockBinding`, and `lockEnvironment`
env <- new.env(parent = emptyenv())
backing <- 5L
makeActiveBinding("live", function(v) {
  if (missing(v)) backing * 2L else backing <<- v
}, env)
v1 <- env$live
env$live <- 9L
v2 <- env$live
env$fixed <- 42L
lockBinding("fixed", env)
locked_err <- tryCatch({ env$fixed <- 0L; FALSE }, error = function(e) TRUE)
lockEnvironment(env)
add_err <- tryCatch({ env$new_var <- 1L; FALSE }, error = function(e) TRUE)
print(v1 == 10L && v2 == 18L && bindingIsActive("live", env) && locked_err && add_err)
# CHECK-NEXT: [1] TRUE

# 3. `srcref` source provenance & 64-bit `> 2^31` compact long-vector indexing (with 32-bit `wasm32` `E0906` guard parity)
options(keep.source = TRUE)
fn_src <- eval(parse(text = "function(a) {\n  a + 1L\n}", keep.source = TRUE))
longvec_ok <- if (R.version$arch == "wasm32") {
  wasm_e0906 <- tryCatch({ seq_len(5000000000); FALSE }, error = function(e) TRUE)
  big_seq <- seq_len(1000000000L)
  wasm_e0906 && length(big_seq) == 1000000000L && big_seq[1000000000L] == 1000000000L
} else {
  big_seq <- seq_len(5000000000)
  length(big_seq) == 5000000000 && big_seq[5000000000] == 5000000000
}
print(!is.null(getSrcref(fn_src)) && longvec_ok)
# CHECK-NEXT: [1] TRUE
