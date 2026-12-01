# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Upstream-Source: r-lib/rlang 1.1.5 (MIT) — Copyright (c) 2020 Posit Software, PBC
# Clean-room base-R equivalents of rlang lexical environment, closure, dots, and promise invariants.
# RUN: %rook run %s

# rlang_env_parent_chain
print(local({ p <- new.env(parent = emptyenv()); p$k <- 42L; ch <- new.env(parent = p); identical(get("k", envir = ch, inherits = TRUE), 42L) }))
# CHECK: [1] TRUE
# rlang_env_inherits_false
print(local({ p <- new.env(parent = emptyenv()); p$k <- 42L; ch <- new.env(parent = p); identical(exists("k", envir = ch, inherits = FALSE), FALSE) }))
# CHECK-NEXT: [1] TRUE
# rlang_fn_formals_and_body
print(local({ fn <- function(a = 1L, b = 2L) a + b; identical(names(formals(fn)), c("a", "b")) }))
# CHECK-NEXT: [1] TRUE
# rlang_closure_environment_capture
print(local({ mk <- function(v) function() v; f1 <- mk(10L); f2 <- mk(20L); identical(c(f1(), f2()), c(10L, 20L)) }))
# CHECK-NEXT: [1] TRUE
# rlang_dots_forwarding_names
print(local({ pack <- function(...) names(list(...)); identical(pack(x = 1L, y = 2L), c("x", "y")) }))
# CHECK-NEXT: [1] TRUE
# rlang_promise_delayed_assign
print(local({ e <- new.env(parent = emptyenv()); st <- new.env(parent = emptyenv()); st$hits <- 0L; delayedAssign("lazy_v", { st$hits <- st$hits + 1L; 99L }, eval.env = environment(), assign.env = e); c1 <- st$hits; v1 <- e$lazy_v; v2 <- e$lazy_v; identical(c(c1, st$hits, v1, v2), c(0L, 1L, 99L, 99L)) }))
# CHECK-NEXT: [1] TRUE
