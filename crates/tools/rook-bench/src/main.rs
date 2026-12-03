// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary entrypoint for `cargo run -p rook-bench -- run-all`.

use rook_bench::bench_exit_code;
use rook_codegen::ClangToolDriver;
use std::path::Path;
use std::process::ExitCode;

/// Runs the `rook-bench` CLI against the current working directory and `ClangToolDriver`.
///
/// # Returns
/// Process [`ExitCode`] (`0` when all benchmarks and `-O3` audits pass, non-zero otherwise).
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    bench_exit_code(&args, Path::new("."), &ClangToolDriver::default())
}
