// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary entrypoint for the developer frontend driver `rook-fc1`.

use rook_codegen::ClangToolDriver;
use rook_driver::fc1_exit_code;
use std::io;
use std::process::ExitCode;

/// Runs the `rook-fc1` pipeline driver against host standard streams and `ClangToolDriver`.
///
/// # Returns
/// Process [`ExitCode`] (`0` on success, non-zero on failure).
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    fc1_exit_code(&args, &ClangToolDriver::default(), &mut stdout, &mut stderr)
}
