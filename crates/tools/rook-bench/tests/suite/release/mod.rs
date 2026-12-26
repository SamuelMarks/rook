// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Modular `< 750`-line test suite for `rook-bench` cross-platform release benchmarking.

/// CLI flag parsing, GNU R `4.x` silicon probing, workload collection, and `release-run` happy paths.
mod cli_baseline_suites;
/// Fault injection, JSON schema validation, 7-platform Markdown matrix, and WASM `wasmtime`/`node` tests.
mod faults_report_aggregation;
/// Shared mock ports (`ReleaseMockLlvmDriver`, `SteppingClock`, `ReleaseFakeFs`, `ReleaseScriptedRunner`).
pub mod fixtures_mocks;
