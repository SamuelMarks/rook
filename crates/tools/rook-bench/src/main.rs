// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary entrypoint for `cargo run -p rook-bench -- <subcommand>`.

use rook_bench::bench_exit_code;
use rook_codegen::ClangToolDriver;
use std::process::ExitCode;

/// Runs the `rook-bench` CLI anchored at [`std::env::current_dir`] with [`ClangToolDriver`].
///
/// # Returns
/// Process [`ExitCode`] (`0` when all benchmarks and `-O3` audits pass, non-zero otherwise).
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    bench_exit_code(&args, &cwd, &ClangToolDriver::default())
}
