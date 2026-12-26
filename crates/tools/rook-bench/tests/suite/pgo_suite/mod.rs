// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Modular `< 850`-line test suite for `rook-bench::pgo` training and profile merging.

/// `run_pgo_training_corpus`, conformance sampling, fault injection, and relative-CWD regression tests.
mod corpus_merge;
/// Shared `PGO` mocks (`PgoMockFs`, `PgoMockRunner`) plus CLI parsing, `llvm-profdata` discovery, and merge tests.
pub mod fixtures_discovery;
