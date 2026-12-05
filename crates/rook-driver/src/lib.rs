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
    Fc1Action, Fc1Options, FmtMode, PassStage, RookCommand, TargetOverrides, driver_err,
    parse_fc1_args, parse_rook_args,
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

/// Executes an in-memory `ROOKAOT\x01` bundle and returns a C exit status (`0` or `1`).
///
/// # Arguments
/// * `bundle_bytes` - Serialized `ROOKAOT\x01` program bundle slice.
/// * `trailing_args` - Command-line arguments following `argv[0]`.
/// * `out_writer` - Destination standard output stream.
/// * `err_writer` - Destination standard error stream.
///
/// # Returns
/// `0` on clean execution, or `1` if bundle decoding, evaluation, or output writing fails.
pub fn exec_bundle_status(
    bundle_bytes: &[u8],
    trailing_args: Vec<String>,
    out_writer: &mut dyn Write,
    err_writer: &mut dyn Write,
) -> i32 {
    let mut session = rook_eval::RSession::new(trailing_args);
    let res = session.eval_prelowered_bundle(bundle_bytes).and_then(|_| {
        let stdout = session.take_stdout();
        out_writer
            .write_all(stdout.as_bytes())
            .map_err(RookError::from)
    });
    match res {
        Ok(()) => 0,
        Err(err) => {
            let _ = writeln!(err_writer, "{err}");
            1
        }
    }
}

/// C-ABI entrypoint executing an embedded `ROOKAOT\x01` bundle directly in-process.
///
/// # Arguments
/// * `bundle_ptr` - Pointer to `bundle_len` bytes of an embedded `ROOKAOT\x01` bundle.
/// * `bundle_len` - Byte length of `bundle_ptr`.
/// * `arg_count` - Process argument count (`>= 0`).
/// * `arg_ptrs` - Process argument vector of `arg_count` NUL-terminated C string pointers.
///
/// # Returns
/// Process exit status (`0` on success, `1` on runtime or I/O failure).
///
/// # Safety
/// When `bundle_len > 0` and `!bundle_ptr.is_null()`, `bundle_ptr` must reference `bundle_len`
/// initialized readable bytes. When `arg_count > 1` and `!arg_ptrs.is_null()`, `arg_ptrs` must
/// reference `arg_count` initialized pointers whose non-null elements point to valid C strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rook_driver_exec_bundle_c(
    bundle_ptr: *const u8,
    bundle_len: usize,
    arg_count: i32,
    arg_ptrs: *const *const core::ffi::c_char,
) -> i32 {
    let bundle_bytes: &[u8] = if bundle_len == 0 || bundle_ptr.is_null() {
        &[]
    } else {
        // SAFETY: Caller guarantees `bundle_ptr` points to `bundle_len` readable bytes.
        unsafe { core::slice::from_raw_parts(bundle_ptr, bundle_len) }
    };
    let count = usize::try_from(arg_count).unwrap_or(0);
    let mut trailing_args = Vec::new();
    if !arg_ptrs.is_null() && count > 1 {
        for idx in 1..count {
            // SAFETY: Caller guarantees `arg_ptrs` has `count` initialized pointer slots.
            let raw_arg = unsafe { *arg_ptrs.add(idx) };
            if !raw_arg.is_null() {
                // SAFETY: Non-null `arg_ptrs[idx]` points to a valid NUL-terminated C string.
                let cstr = unsafe { core::ffi::CStr::from_ptr(raw_arg) };
                trailing_args.push(cstr.to_string_lossy().into_owned());
            }
        }
    }
    let mut stdout = std::io::stdout().lock();
    let mut stderr = std::io::stderr().lock();
    exec_bundle_status(bundle_bytes, trailing_args, &mut stdout, &mut stderr)
}
