// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary entrypoint for `cargo run -p rook-quality -- check-all`.

use rook_quality::{OsStepExecutor, cli_exit_code};
use std::path::Path;
use std::process::ExitCode;

/// Runs the `rook-quality` CLI against the current working directory.
///
/// # Returns
/// Process [`ExitCode`] (`0` when all gates pass, non-zero otherwise).
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    cli_exit_code(&args, Path::new("."), &OsStepExecutor)
}
