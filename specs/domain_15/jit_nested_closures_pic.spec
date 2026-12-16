# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
# Clean-room Room-1 Behavioral Specification Card for JIT Tiering, Nested Closures, BaseGuardEpoch, and S3 PIC.

id = DOM15-JIT-001
domain = 15
title = Lexical closure factories, lapply lambdas, BaseGuardEpoch invalidation, and S3 PIC parity
contract = Nested closures capture lexical upvalues across arbitrary factory depths with generational EnvGenId safety; BaseGuardEpoch invalidates and recompiles guarded fast plans upon base primitive shadowing; and polymorphic inline caches preserve exact S3 dispatch parity.

case = lexical_factory_adder | { mk <- function(k) function(x) x + k; mk(10L)(32L) } => [1] 42
case = lapply_nested_capture | { scale <- 3L; identical(unlist(lapply(1L:3L, \(v) v * scale)), c(3L, 6L, 9L)) } => [1] TRUE
case = s3_polymorphic_loop | { f <- function(x) UseMethod("f"); f.a <- function(x) 1L; f.b <- function(x) 2L; f(structure(0L, class = "a")) + f(structure(0L, class = "b")) } => [1] 3
