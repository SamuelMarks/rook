// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core R 4.x VM, COW `RVal`, AST lowering, subsetting, arithmetic, OOP, debugger, profiler, and hexagonal domain ports.

/// Vectorized arithmetic, relational, Kleene logic, math intrinsics, and reductions.
///
pub mod arith;
/// Column-major matrices, N-D arrays, and `BLAS`/`LAPACK` linear algebra wrappers.
///
pub mod arrays;
/// Functional combinators, set/vector ops, bitwise intrinsics, and R 4.6 metadata.
///
pub mod base_utils;
/// Core base primitives, operators, predicates, coercions, and attribute setters.
///
pub mod builtins;
/// Extended sequence, sort/match, NSE metaprogramming, environment, and domain router builtins.
///
pub mod builtins_ext;
/// Coercion hierarchy, `as.*` conversions, `c()`, and binary attribute propagation.
///
pub mod coerce;
/// Shared runtime data types, port adapters, and structural helpers stored on [`vm::Vm`].
///
pub mod core_types;
/// Interactive R 4.6 step debugger (`browser`, `debug`, `trace`, `traceback`, `recover`).
///
pub mod debugger;
/// Bytecode closure plan IR, `FastExecStack`, and guarded `base` primitive registry.
///
pub mod fast_ir;
/// Exact R 4.x `print()`, `formatReal`, matrix/list/S4 display, and `deparse()`.
///
pub mod format;
/// Active/locked bindings, weakrefs, finalizers, `AltRep`, `srcref`, and `lengths()`.
///
pub mod hooks_srcref;
/// Homoiconic lowering from `rook-ast::AstModule` into [`value::RVal`].
///
pub mod lower_ast;
/// S3 (`UseMethod`, `NextMethod`, Group & Internal Generics), S4 tables, and PIC caches.
///
pub mod oop;
/// Hexagonal VM domain port registry decoupling `rook-eval-core` from domain subcrates.
///
pub mod ports;
/// Deterministic & sampling CPU, memory, and COW copy profiler (`Rprof`, `Rprofmem`, `tracemem`).
///
pub mod profiler;
/// Non-blocking WASM step-debugger probe and periodic VM checkpointing.
///
pub mod step_checkpoint;
/// Subsetting (`[`, `[[`, `$`) and single-owner zero-copy subassignment (`[<-`, `[[<-`, `$<-`).
///
pub mod subset;
/// Runtime `RVal`, `VecBox`, `ListBox`, `LangCall`, `ClosureVal`, and `EvalFlow` types.
///
pub mod value;
/// Virtual machine, lexical environments, lazy promises, conditions, and special forms.
///
pub mod vm;
