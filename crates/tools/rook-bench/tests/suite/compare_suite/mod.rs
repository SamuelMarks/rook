// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Modular `< 850`-line test suite for `rook-bench` comparative GNU R `4.x` vs. `rook` benchmarking.

/// Shared comparative mocks (`FakeBenchFs`, `ScriptedProcessRunner`) plus types, ports, and `hyperfine` codec tests.
pub mod fixtures_types;
/// Markdown splicing, `compare` CLI flags, threshold enforcement, and fault-propagation tests.
mod runner_cli;
