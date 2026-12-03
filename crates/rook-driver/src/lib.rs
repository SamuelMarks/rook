// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Flang-inspired compiler driver and CLI (`rook` and `rook-fc1`) for the `rook` R 4.x compiler (`rook-driver`).
//!
//! Implements Phase 10 of `rook`:
//! - [`cli`]: Strongly-typed CLI options and subcommand parsers (`rook-fc1` flags `--emit-tokens`,
//!   `--emit-ast`, `--unparse`, `--emit-sema`, `--emit-hlrir`, `--opt-hlrir`, `--emit-rir`,
//!   `--opt-rir`, `--emit-mlir`, `--emit-llvm`, `--emit-asm`; `rook` subcommands `build`, `run`,
//!   `check`, `fmt`, `repl`).
//! - [`pipeline`]: Full multi-stage lowering, AOT executable compilation, ORC JIT preparation +
//!   execution, static checker, canonical formatter, and persistent `.GlobalEnv` REPL.

/// Command-line option types and parsers for `rook` and `rook-fc1`.
pub mod cli;
/// Pipeline execution for `rook-fc1` stages and `rook` subcommands.
pub mod pipeline;

pub use cli::{
    Fc1Action, Fc1Options, FmtMode, PassStage, RookCommand, driver_err, parse_fc1_args,
    parse_rook_args,
};
pub use pipeline::{InputFormat, execute_fc1, execute_rook_command, run_repl};

use rook_codegen::LlvmToolDriver;
use rook_error::{RookError, RookResult};
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;

/// Parses `args` and executes `rook-fc1`, writing emitted output to `out_writer`.
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `llvm_driver` - Toolchain backend for `--emit-llvm` / `--emit-asm`.
/// * `out_writer` - Destination output stream.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates CLI argument, frontend, IR, codegen, or output stream errors.
pub fn run_fc1_cli(
    args: &[String],
    llvm_driver: &dyn LlvmToolDriver,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let opts = parse_fc1_args(args)?;
    let emitted = execute_fc1(&opts, llvm_driver)?;
    out_writer
        .write_all(emitted.as_bytes())
        .map_err(RookError::from)
}

/// Top-level `rook-fc1` process entrypoint returning an [`ExitCode`].
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `llvm_driver` - Toolchain backend implementation.
/// * `out_writer` - Standard output stream.
/// * `err_writer` - Standard error stream.
///
/// # Returns
/// [`ExitCode::SUCCESS`] on `Ok(())`, or [`ExitCode::FAILURE`] on error.
pub fn fc1_exit_code(
    args: &[String],
    llvm_driver: &dyn LlvmToolDriver,
    out_writer: &mut dyn Write,
    err_writer: &mut dyn Write,
) -> ExitCode {
    match run_fc1_cli(args, llvm_driver, out_writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(err_writer, "{err}");
            ExitCode::FAILURE
        }
    }
}

/// Parses `args` and executes the user-facing `rook` CLI.
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `llvm_driver` - Toolchain backend for `rook build`.
/// * `runtime_driver_bin` - Optional path to `rook` executable linked into standalone AOT builds.
/// * `repl_in` - Buffered input stream for `rook repl`.
/// * `out_writer` - Destination standard output stream.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates CLI argument, build, run, check, fmt, or REPL errors.
pub fn run_rook_cli(
    args: &[String],
    llvm_driver: &dyn LlvmToolDriver,
    runtime_driver_bin: Option<&Path>,
    repl_in: &mut dyn BufRead,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let cmd = parse_rook_args(args)?;
    execute_rook_command(&cmd, llvm_driver, runtime_driver_bin, repl_in, out_writer)
}

/// Top-level `rook` process entrypoint returning an [`ExitCode`].
///
/// # Arguments
/// * `args` - Raw command-line arguments including `argv[0]`.
/// * `llvm_driver` - Toolchain backend implementation.
/// * `runtime_driver_bin` - Optional path to `rook` executable.
/// * `repl_in` - Buffered input stream for `rook repl`.
/// * `out_writer` - Standard output stream.
/// * `err_writer` - Standard error stream.
///
/// # Returns
/// [`ExitCode::SUCCESS`] on `Ok(())`, or [`ExitCode::FAILURE`] on error.
pub fn rook_exit_code(
    args: &[String],
    llvm_driver: &dyn LlvmToolDriver,
    runtime_driver_bin: Option<&Path>,
    repl_in: &mut dyn BufRead,
    out_writer: &mut dyn Write,
    err_writer: &mut dyn Write,
) -> ExitCode {
    match run_rook_cli(args, llvm_driver, runtime_driver_bin, repl_in, out_writer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            let _ = writeln!(err_writer, "{err}");
            ExitCode::FAILURE
        }
    }
}
