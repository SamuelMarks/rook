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
/// Clean-room `rook doc` `.Rd` and Markdown API documentation generator and coverage verifier.
pub mod doc_cmd;
/// Language Server Protocol (`rook lsp`) `JSON-RPC` 2.0 server.
pub mod lsp;
/// Pipeline execution for `rook-fc1` stages and `rook` subcommands.
pub mod pipeline;
/// Clean-room R 4.6 package manager (`rook pkg build | install | check | lock`).
pub mod pkg_cmd;
/// Multi-line parser-aware interactive REPL, ANSI line editor, history, and `Tab` completion.
pub mod repl;
/// Clean-room `rook build-shlib` shared-object compiler (`R CMD SHLIB` counterpart).
pub mod shlib_cmd;

pub use cli::{
    BuildShlibOptions, Fc1Action, Fc1Options, FmtMode, PassStage, PkgCommand, ReplInitOptions,
    RookCommand, TargetOverrides, WasmFeaturesPreset, WasmLinkerMode, driver_err, parse_fc1_args,
    parse_rook_args,
};
pub use doc_cmd::{
    FunctionDocSpec, GeneratedDocsReport, execute_doc_command, extract_verified_file_docs,
    generate_docs_for_target, render_spec_to_rd, render_specs_to_markdown,
};
pub use lsp::{
    LspCompletionItem, LspContentChange, LspDiagnostic, LspHoverResult, LspId, LspInitOptions,
    LspInitializeResult, LspLocation, LspNotification, LspOutboundFrame, LspParams,
    LspPartialPosition, LspPosition, LspPublishDiagnosticsParams, LspRange, LspRequest,
    LspResultPayload, LspRpcError, LspServer, LspSignatureHelp, LspTextDocumentParam, LspTextEdit,
    byte_offset_to_lsp_pos, compute_line_starts, lsp_pos_to_byte_offset, read_lsp_frame,
    read_lsp_frame_as, rook_error_to_lsp_diagnostic, run_lsp_server, span_to_lsp_range,
    write_lsp_frame,
};
pub use pipeline::{InputFormat, execute_fc1, execute_rook_command, run_repl};
pub use pkg_cmd::{build_pkg_archive_from_dir, execute_pkg_command};
pub use repl::{
    BufReadTtyAdapter, CompletionItem, CompletionKind, InMemoryTtyAdapter, RawAnsiTtyEditor,
    ReplCompleteness, ScriptedTtyEvent, TtyLinePort, TtyReadOutcome, check_repl_completeness,
    complete_r_line, parse_renviron_text, run_repl_with_options, run_repl_with_port,
};
pub use shlib_cmd::{
    OsShlibToolRunner, ShlibCompilerPlan, ShlibPlatformKind, ShlibSourceLang, ShlibToolRunner,
    execute_build_shlib_in_dir, execute_build_shlib_with_runner, plan_shlib_invocation,
};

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
    exec_bundle_with_kernels_status(bundle_bytes, &[], trailing_args, out_writer, err_writer)
}

/// Executes an in-memory `ROOKAOT` bundle with registered `@ROOK_NATIVE_KERNELS` descriptors and
/// returns a C exit status (`0` or `1`).
///
/// # Arguments
/// * `bundle_bytes` - Serialized `ROOKAOT` program bundle slice.
/// * `kernels` - Validated [`rook_rt::NativeKernelEntry`] slice.
/// * `trailing_args` - Command-line arguments following `argv[0]`.
/// * `out_writer` - Destination standard output stream.
/// * `err_writer` - Destination standard error stream.
///
/// # Returns
/// `0` on clean execution, or `1` if bundle decoding, evaluation, or output writing fails.
pub fn exec_bundle_with_kernels_status(
    bundle_bytes: &[u8],
    kernels: &[rook_rt::NativeKernelEntry],
    trailing_args: Vec<String>,
    out_writer: &mut dyn Write,
    err_writer: &mut dyn Write,
) -> i32 {
    let mut session = rook_eval::RSession::new(trailing_args);
    session.register_native_kernels(kernels);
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
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_driver_exec_bundle_c(
    bundle_ptr: *const u8,
    bundle_len: usize,
    arg_count: i32,
    arg_ptrs: *const *const core::ffi::c_char,
) -> i32 {
    // SAFETY: Caller upholds `bundle_ptr` and `arg_ptrs` invariants; `kernels_ptr` is null/empty.
    unsafe {
        rook_driver_exec_bundle_with_kernels_c(
            bundle_ptr,
            bundle_len,
            core::ptr::null(),
            0,
            arg_count,
            arg_ptrs,
        )
    }
}

/// C-ABI entrypoint executing an embedded `ROOKAOT` bundle and `@ROOK_NATIVE_KERNELS` table directly in-process.
///
/// # Arguments
/// * `bundle_ptr` - Pointer to `bundle_len` bytes of an embedded `ROOKAOT` bundle.
/// * `bundle_len` - Byte length of `bundle_ptr`.
/// * `kernels_ptr` - Pointer to `kernels_len` [`rook_rt::NativeKernelDescriptor`] entries.
/// * `kernels_len` - Count of descriptors in `kernels_ptr`.
/// * `arg_count` - Process argument count (`>= 0`).
/// * `arg_ptrs` - Process argument vector of `arg_count` NUL-terminated C string pointers.
///
/// # Returns
/// Process exit status (`0` on success, `1` on runtime or I/O failure).
///
/// # Safety
/// When `bundle_len > 0` and `!bundle_ptr.is_null()`, `bundle_ptr` must reference `bundle_len`
/// initialized readable bytes. When `kernels_len > 0` and `!kernels_ptr.is_null()`, `kernels_ptr`
/// must reference `kernels_len` initialized [`rook_rt::NativeKernelDescriptor`]s with valid UTF-8
/// symbol slices. When `arg_count > 1` and `!arg_ptrs.is_null()`, `arg_ptrs` must reference
/// `arg_count` initialized pointers whose non-null elements point to valid C strings.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_driver_exec_bundle_with_kernels_c(
    bundle_ptr: *const u8,
    bundle_len: usize,
    kernels_ptr: *const rook_rt::NativeKernelDescriptor,
    kernels_len: usize,
    arg_count: i32,
    arg_ptrs: *const *const core::ffi::c_char,
) -> i32 {
    let bundle_bytes: &[u8] = if bundle_len == 0 || bundle_ptr.is_null() {
        &[]
    } else {
        // SAFETY: Caller guarantees `bundle_ptr` points to `bundle_len` readable bytes.
        unsafe { core::slice::from_raw_parts(bundle_ptr, bundle_len) }
    };
    let mut kernels = Vec::new();
    if kernels_len > 0 && !kernels_ptr.is_null() {
        // SAFETY: Caller guarantees `kernels_ptr` points to `kernels_len` valid descriptors.
        let raw_descs = unsafe { core::slice::from_raw_parts(kernels_ptr, kernels_len) };
        for &desc in raw_descs {
            // SAFETY: Descriptor symbol pointer/length preconditions upheld by caller.
            if let Some(entry) = unsafe { desc.to_owned_entry() } {
                kernels.push(entry);
            }
        }
    }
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
    exec_bundle_with_kernels_status(
        bundle_bytes,
        &kernels,
        trailing_args,
        &mut stdout,
        &mut stderr,
    )
}

/// Exported `extern "C"` `@rook_rt_alloc_vec` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `len` - Logical element count.
/// * `elem_code` - Element kind code.
/// * `no_na` - Proven `no_na` flag.
///
/// # Returns
/// 8-byte-aligned tracked data buffer pointer.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_alloc_vec(len: i64, elem_code: i32, no_na: bool) -> *mut u8 {
    rook_rt::abi::rook_rt_alloc_vec(len, elem_code, no_na)
}

/// Exported `extern "C"` `@rook_rt_buf_len` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `ptr` - Data buffer pointer.
///
/// # Returns
/// Logical element count (`0` if null/unknown).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_buf_len(ptr: *mut u8) -> i64 {
    rook_rt::abi::rook_rt_buf_len(ptr)
}

/// Exported `extern "C"` `@rook_rt_fill_zero` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `ptr` - Data buffer pointer.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_fill_zero(ptr: *mut u8) {
    rook_rt::abi::rook_rt_fill_zero(ptr);
}

/// Exported `extern "C"` `@rook_rt_retain` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `ptr` - Data buffer pointer.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_retain(ptr: *mut u8) {
    rook_rt::abi::rook_rt_retain(ptr);
}

/// Exported `extern "C"` `@rook_rt_release` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `ptr` - Data buffer pointer.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_release(ptr: *mut u8) {
    rook_rt::abi::rook_rt_release(ptr);
}

/// Exported `extern "C"` `@rook_rt_ensure_unique` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `ptr` - Data buffer pointer.
///
/// # Returns
/// Uniquely owned data buffer pointer.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_ensure_unique(ptr: *mut u8) -> *mut u8 {
    rook_rt::abi::rook_rt_ensure_unique(ptr)
}

/// Exported `extern "C"` `@rook_rt_matmul_blas` symbol resolved by standalone AOT binaries.
///
/// # Arguments
/// * `lhs` - Left square matrix buffer pointer.
/// * `rhs` - Right square matrix buffer pointer.
///
/// # Returns
/// Product matrix buffer pointer.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_rt_matmul_blas(lhs: *mut u8, rhs: *mut u8) -> *mut u8 {
    rook_rt::abi::rook_rt_matmul_blas(lhs, rhs)
}
