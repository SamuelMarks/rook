// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Binary entrypoint for the user-facing `rook` compiler CLI (`build`, `run`, `check`, `fmt`, `repl`).

use rook_codegen::ClangToolDriver;
use rook_driver::rook_exit_code;
use std::io;
use std::process::ExitCode;

/// Runs the `rook` CLI against host standard streams and `ClangToolDriver`.
///
/// # Returns
/// Process [`ExitCode`] (`0` on success, non-zero on failure).
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    #[cfg(not(target_family = "wasm"))]
    let self_exe = std::env::current_exe().ok();
    #[cfg(target_family = "wasm")]
    let self_exe: Option<std::path::PathBuf> = None;
    let stdin = io::stdin();
    let mut stdin_lock = stdin.lock();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    rook_exit_code(
        &args,
        &ClangToolDriver::default(),
        self_exe.as_deref(),
        &mut stdin_lock,
        &mut stdout,
        &mut stderr,
    )
}
