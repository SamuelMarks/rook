// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Consolidated submodules for `rook-bench` integration tests (`bench`, `compare`, `pgo`, `release`).

/// `-O3` optimization audit and offline `.R` suite runner tests.
mod bench_suite;
/// Comparative GNU R `4.x` vs. `rook` (`hyperfine` + `BENCHMARKS.md`) tests.
mod compare_suite;
/// `LLVM` `PGO` training and `.profraw` -> `.profdata` merge tests.
mod pgo_suite;
/// Cross-platform `release-run`, `release-report`, `JSON` codec, and WASM matrix tests.
mod release;
