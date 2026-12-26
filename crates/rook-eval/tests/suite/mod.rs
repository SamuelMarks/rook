// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated integration test suite covering `rook-eval` and all 7 `rook-eval-*` domain subcrates.

/// Functional combinators, set/vector utilities, bitwise intrinsics, and R 4.6 metadata tests.
///
mod base_utils_tests;
/// Pre-lowered `ROOKAOT\x01`/`\x02` bundle codecs, `O(1)` compact ranges, and native kernel FFI tests.
///
mod bundle_seq;
/// Hexagonal `CoreOnlyFallbackAdapter` default trait method coverage tests.
///
mod core_ports_fallback_tests;
/// Relational joins/tables, temporal types, string encoding/collation, and regex engine tests.
///
mod data_domains;
/// Copy-On-Modify `data.frame` construction, subsetting, subassignment, and reshape tests.
///
mod dataframe;
/// Interactive R 4.6 step debugger, `NonBlockingStepProbe`, and CPU/memory/COW profiler tests.
///
mod debugger_profiler;
/// Targeted 100% branch and region coverage tests across graphics, I/O, pkg, and stats subcrates.
///
mod domain_edge_coverage_tests;
/// Core VM special forms, lexical promises, conditions, arithmetic, coercion, arrays, and S3/S4 OOP tests.
///
mod eval_core;
/// Epoch-guarded register bytecode closure plans, PIC caches, and unboxed scalar SROA tests.
///
mod fast_plan;
/// `AltRep` virtual vectors, active/locked bindings, weakrefs, finalizers, and `srcref` tests.
///
mod hooks_altrep;
/// Connections, `sink` diversions, tabular/binary I/O, virtual filesystem, and `RDS` v3 tests.
///
mod io_eval;
/// Namespaces, `.rookpkg` manifests, C23 FFI/dynlib, `parallel::`, complex/sparse linalg, graphics, and `.Rd` help tests.
///
mod pkg_graphics;
/// `methods::` S4 Meta-Object Protocol, multiple dispatch, coercions, and `ReferenceClasses` tests.
///
mod s4_mop;
/// Deterministic `PRNG`, 20 `d/p/q/r` distributions, numerics/optim, `lm`/`glm`, and `htest`/`kmeans` tests.
///
mod stats;
