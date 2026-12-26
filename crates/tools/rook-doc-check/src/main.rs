// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary entrypoint for the `rook-doc-check` parallel & incremental documentation gate.

use rook_doc_check::{StdDocFs, cli_exit_code};
use std::path::Path;
use std::process::ExitCode;

/// Runs `rook-doc-check` using `std::env::args()` and the current working directory.
///
/// # Returns
/// [`ExitCode::SUCCESS`] when all checked files satisfy 100% SPDX, doc, and line-budget rules.
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    cli_exit_code(&args, Path::new("."), &StdDocFs)
}
