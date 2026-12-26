// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! End-to-end compilation, inspection, formatting, AOT linking, JIT execution, and REPL pipeline (`rook-driver::pipeline`).
//!
//! Connects `rook-source` → `rook-lexer` → `rook-parser` → `rook-unparser` → `rook-sema` →
//! `rook-hlrir` → `rook-rir` → `rook-codegen` (`MLIR` / `LLVM` / `JitEngine` / `AotCompiler`) →
//! `rook-rt` / `rook-eval` (`RSession`).

use crate::cli::{
    Fc1Action, Fc1Options, FmtMode, PassStage, RookCommand, TargetOverrides, WasmLinkerMode,
    driver_err,
};
use rook_ast::format_ast_sexp;
use rook_codegen::{
    AotCompiler, CodegenContext, JitEngine, LlvmToolDriver, MlirModule, OptLevel, OsWasmProbe,
    TargetConfig, lower_mlir_to_wasm, lower_mlir_to_wasm_with_bundle, lower_rir_to_mlir,
    lower_rir_to_mlir_with_sources, print_mlir, run_mlir_passes, run_wasm_opt_pass,
};
use rook_core::{RLanguageVersion, Unresolved, Verified};
use rook_error::{RookError, RookResult};
use rook_eval::{OptLevelTag, PreloweredBundle, RSession};
use rook_hlrir::{
    HlModule, lower_sema_module, optimize_hlrir, parse_hlrir, print_hlrir, scalarize_small_vectors,
    verify_hlrir,
};
use rook_lexer::{format_token_stream, lex_source};
use rook_parser::{parse_source, parse_source_for_version};
use rook_rir::{RirModule, bufferize_hlrir, optimize_rir, parse_rir, print_rir, verify_rir};
use rook_rt::RtHeap;
use rook_sema::{analyze_module_for_version, enforce_strict_r46_for_version, format_sema_summary};
use rook_source::{SourceMap, SymbolInterner};
use rook_unparser::{unparse_canonical, unparse_lossless, verify_ast_roundtrip};
use std::fs;
use std::io::{BufRead, Write};
use std::path::Path;

/// Source language / IR format detected from the input path extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputFormat {
    /// Standard `.R` source script.
    RSource,
    /// Standalone `.hlrir` SSA textual assembly.
    HlrirText,
    /// Standalone `.rir` (or `rir.module` inside `.mlir` / `.ll` lit files) textual assembly.
    RirText,
}

impl InputFormat {
    /// Classifies `path` by extension (`.hlrir`, `.rir`/`.mlir`/`.ll`, or `.R` default).
    ///
    /// # Arguments
    /// * `path` - Input file path.
    ///
    /// # Returns
    /// Detected [`InputFormat`].
    #[must_use]
    pub fn from_path(path: &Path) -> Self {
        match path.extension().and_then(|s| s.to_str()) {
            Some("hlrir") => Self::HlrirText,
            Some("rir" | "mlir" | "ll") => Self::RirText,
            _ => Self::RSource,
        }
    }
}

/// Loads `path` into a [`SourceMap`] and returns `(FileId, source_text)`.
///
/// # Arguments
/// * `path` - Filesystem path to load.
///
/// # Returns
/// Tuple of registered [`rook_core::FileId`] and owned UTF-8 text.
///
/// # Errors
/// Propagates [`RookError::Io`] or [`RookError::SourceFileTooLarge`] from [`SourceMap::load_disk_file`].
fn load_disk_source(path: &Path) -> RookResult<(rook_core::FileId, String)> {
    let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
    let mut smap = SourceMap::new();
    smap.add_virtual_file(path.to_string_lossy(), src.clone())
        .map(|file_id| (file_id, src))
}

/// Extracts the `rir.module { ... }` substring when preceded by `# RUN:` / `# CHECK:` header comments.
///
/// # Arguments
/// * `raw` - Full file text.
///
/// # Returns
/// Substring starting at `"rir.module"` when present, otherwise `raw`.
#[must_use]
fn extract_rir_payload(raw: &str) -> &str {
    let start = raw.find("rir.module").unwrap_or(0);
    raw.get(start..).unwrap_or(raw)
}

/// Lowers `.R` or `.hlrir` source text into a [`Verified<HlModule>`] at the requested [`PassStage`].
///
/// # Arguments
/// * `fmt` - [`InputFormat`] (`RSource` or `HlrirText`).
/// * `file_id` - Registered [`rook_core::FileId`].
/// * `src` - UTF-8 source buffer.
/// * `stage` - [`PassStage::Raw`] vs [`PassStage::Optimized`].
/// * `lang_version` - Active [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Verified [`HlModule`].
///
/// # Errors
/// Returns [`RookError`] if `fmt == InputFormat::RirText` or parsing/verification/optimization fails.
fn lower_to_hlrir(
    fmt: InputFormat,
    file_id: rook_core::FileId,
    src: &str,
    stage: PassStage,
    lang_version: RLanguageVersion,
    interner: &mut SymbolInterner,
) -> RookResult<Verified<HlModule>> {
    let raw_hl = match fmt {
        InputFormat::RSource => parse_source_for_version(file_id, src, interner, lang_version)
            .and_then(|ast| {
                analyze_module_for_version(Unresolved::new(ast), interner, lang_version)
            })
            .and_then(|sema| lower_sema_module(&sema, interner))?,
        InputFormat::HlrirText => parse_hlrir(src, interner).and_then(verify_hlrir)?,
        InputFormat::RirText => {
            return Err(driver_err(
                "rook-fc1",
                "cannot emit HLRIR from low-level RIR input",
            ));
        }
    };
    match stage {
        PassStage::Raw => Ok(raw_hl),
        PassStage::Optimized => optimize_hlrir(raw_hl),
    }
}

/// Lowers `.R`, `.hlrir`, or `.rir` source text into a [`Verified<RirModule>`] at `stage`.
///
/// # Arguments
/// * `fmt` - [`InputFormat`].
/// * `file_id` - Registered [`rook_core::FileId`].
/// * `src` - UTF-8 source buffer.
/// * `stage` - [`PassStage::Raw`] vs [`PassStage::Optimized`].
/// * `lang_version` - Active [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Verified [`RirModule`].
///
/// # Errors
/// Propagates frontend, `HLRIR`, or `RIR` parse/bufferize/verify errors.
fn lower_to_rir(
    fmt: InputFormat,
    file_id: rook_core::FileId,
    src: &str,
    stage: PassStage,
    lang_version: RLanguageVersion,
    interner: &mut SymbolInterner,
) -> RookResult<Verified<RirModule>> {
    let raw_rir = match fmt {
        InputFormat::RSource | InputFormat::HlrirText => lower_to_hlrir(
            fmt,
            file_id,
            src,
            PassStage::Optimized,
            lang_version,
            interner,
        )
        .and_then(|opt_hl| bufferize_hlrir(&opt_hl, interner))?,
        InputFormat::RirText => {
            parse_rir(extract_rir_payload(src), interner).and_then(verify_rir)?
        }
    };
    match stage {
        PassStage::Raw => Ok(raw_rir),
        PassStage::Optimized => optimize_rir(raw_rir),
    }
}

/// Lowers `.R`, `.hlrir`, or `.rir` source text all the way to pass-optimized [`MlirModule`].
///
/// # Arguments
/// * `fmt` - [`InputFormat`].
/// * `display_name` - Display filename attached to `loc("<file>":<line>:<col>)` coordinates.
/// * `file_id` - Registered [`rook_core::FileId`].
/// * `src` - UTF-8 source buffer.
/// * `lang_version` - Active [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
/// * `ctx` - Initialized [`CodegenContext`].
///
/// # Returns
/// Optimized [`MlirModule`].
///
/// # Errors
/// Propagates frontend, IR, or MLIR lowering/pass errors.
fn lower_to_optimized_mlir(
    fmt: InputFormat,
    display_name: &str,
    file_id: rook_core::FileId,
    src: &str,
    lang_version: RLanguageVersion,
    ctx: &CodegenContext,
) -> RookResult<MlirModule> {
    let mut interner = SymbolInterner::new();
    let opt_lvl = ctx.opt_level;
    let opt_rir = if fmt == InputFormat::RirText {
        lower_to_rir(
            fmt,
            file_id,
            src,
            PassStage::Raw,
            lang_version,
            &mut interner,
        )?
    } else {
        lower_to_hlrir(
            fmt,
            file_id,
            src,
            PassStage::Optimized,
            lang_version,
            &mut interner,
        )
        .and_then(|hl| {
            if opt_lvl >= OptLevel::O2 {
                scalarize_small_vectors(hl)
            } else {
                Ok(hl)
            }
        })
        .and_then(|opt_hl| bufferize_hlrir(&opt_hl, &mut interner))
        .and_then(optimize_rir)?
    };
    let mut smap = SourceMap::new();
    let _ = smap.add_virtual_file(display_name, src);
    lower_rir_to_mlir_with_sources(ctx, &opt_rir, &interner, &smap)
        .and_then(|raw_mlir| run_mlir_passes(ctx, &raw_mlir))
}

/// Ensures frontend-only flags (`--emit-tokens`, `--emit-ast`, `--unparse`, `--emit-sema`) receive `.R` input.
///
/// # Arguments
/// * `fmt` - Detected [`InputFormat`].
///
/// # Returns
/// `Ok(())` when `fmt == InputFormat::RSource`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when `fmt` is `.hlrir` or `.rir`.
fn require_r_source(fmt: InputFormat) -> RookResult<()> {
    if fmt != InputFormat::RSource {
        return Err(driver_err(
            "rook-fc1",
            "frontend inspection flag requires an `.R` source file",
        ));
    }
    Ok(())
}

/// Executes a parsed [`Fc1Options`] pipeline inspection request and returns the emitted text.
///
/// # Arguments
/// * `opts` - Validated [`Fc1Options`].
/// * `llvm_driver` - Toolchain backend used for `--emit-llvm` and `--emit-asm`.
///
/// # Returns
/// Emitted stage text (`tokens`, `AST`, unparsed `R`, `sema`, `HLRIR`, `RIR`, `MLIR`, `LLVM IR`, `.s`, or version banner).
///
/// # Errors
/// Propagates file I/O, target-spec, lexical, syntax, semantic, IR verification, or codegen errors.
pub fn execute_fc1(opts: &Fc1Options, llvm_driver: &dyn LlvmToolDriver) -> RookResult<String> {
    let ctx = CodegenContext::from_validated_target(opts.target.resolve()?, opts.opt_level);
    if opts.version_only {
        return Ok(format!(
            "rook-fc1 {} (target={}, cpu={})\n",
            env!("CARGO_PKG_VERSION"),
            ctx.target.triple,
            ctx.target.cpu
        ));
    }
    let (file_id, src) = load_disk_source(&opts.input)?;
    let fmt = InputFormat::from_path(&opts.input);
    let disp = opts.input.to_string_lossy();

    let lang_ver = opts.target.lang_version;

    match opts.action {
        Fc1Action::EmitTokens => {
            require_r_source(fmt)?;
            let mut interner = SymbolInterner::new();
            let tokens = lex_source(file_id, &src, &mut interner)?;
            Ok(format_token_stream(&interner, &tokens))
        }
        Fc1Action::EmitAst => {
            require_r_source(fmt)?;
            let mut interner = SymbolInterner::new();
            let module = parse_source_for_version(file_id, &src, &mut interner, lang_ver)?;
            format_ast_sexp(&module, &interner)
        }
        Fc1Action::Unparse { lossless } => {
            require_r_source(fmt)?;
            let mut interner = SymbolInterner::new();
            let module = parse_source_for_version(file_id, &src, &mut interner, lang_ver)?;
            if lossless {
                Ok(unparse_lossless(&src, &module))
            } else {
                unparse_canonical(&module, &interner)
            }
        }
        Fc1Action::EmitSema => {
            require_r_source(fmt)?;
            let mut interner = SymbolInterner::new();
            parse_source_for_version(file_id, &src, &mut interner, lang_ver)
                .and_then(|module| {
                    analyze_module_for_version(Unresolved::new(module), &mut interner, lang_ver)
                })
                .and_then(|resolved| format_sema_summary(resolved.inner(), &interner))
        }
        Fc1Action::EmitHlrir { stage } => {
            let mut interner = SymbolInterner::new();
            let hl = lower_to_hlrir(fmt, file_id, &src, stage, lang_ver, &mut interner)?;
            print_hlrir(hl.inner(), &interner)
        }
        Fc1Action::EmitRir { stage } => {
            let mut interner = SymbolInterner::new();
            let rir = lower_to_rir(fmt, file_id, &src, stage, lang_ver, &mut interner)?;
            print_rir(rir.inner(), &interner)
        }
        Fc1Action::EmitMlir => {
            let opt_mlir = lower_to_optimized_mlir(fmt, &disp, file_id, &src, lang_ver, &ctx)?;
            Ok(print_mlir(&opt_mlir))
        }
        Fc1Action::EmitLlvm => {
            let opt_mlir = lower_to_optimized_mlir(fmt, &disp, file_id, &src, lang_ver, &ctx)?;
            AotCompiler::new(&ctx, llvm_driver).emit_llvm_ir(&opt_mlir)
        }
        Fc1Action::EmitAsm => {
            let opt_mlir = lower_to_optimized_mlir(fmt, &disp, file_id, &src, lang_ver, &ctx)?;
            AotCompiler::new(&ctx, llvm_driver).emit_assembly(&opt_mlir)
        }
        Fc1Action::EmitWat => lower_to_optimized_mlir(fmt, &disp, file_id, &src, lang_ver, &ctx)
            .and_then(|opt_mlir| lower_mlir_to_wasm(&ctx, &opt_mlir))
            .map(|wasm| wasm.print_wat()),
        Fc1Action::EmitWasm => lower_to_optimized_mlir(fmt, &disp, file_id, &src, lang_ver, &ctx)
            .and_then(|opt_mlir| lower_mlir_to_wasm(&ctx, &opt_mlir))
            .and_then(|wasm| write_or_summarize_fc1_wasm(opts, &wasm.encode_binary())),
    }
}

/// Writes `rook-fc1 --emit-wasm` binary output to `-o <path>` (running `wasm-opt` when enabled)
/// or formats a summary banner when no `-o` path was given.
///
/// # Arguments
/// * `opts` - Parsed [`Fc1Options`].
/// * `bytes` - Encoded `.wasm` binary bytes.
///
/// # Returns
/// Human-readable status or summary banner line.
///
/// # Errors
/// Propagates file write I/O or `wasm-opt` execution errors.
fn write_or_summarize_fc1_wasm(opts: &Fc1Options, bytes: &[u8]) -> RookResult<String> {
    opts.output.as_ref().map_or_else(
        || {
            Ok(format!(
                "; rook-wasm-binary magic=\\0asm version=1 bytes={}\n",
                bytes.len()
            ))
        },
        |out_path| {
            let (opt_cfg, opt_prof) = opts.target.resolved_wasm_opt();
            fs::write(out_path, bytes)
                .map_err(|e| RookError::io_with_path(out_path, e))
                .and_then(|()| {
                    run_wasm_opt_pass(
                        &opt_cfg,
                        opt_prof,
                        opts.target.resolved_wasm_simd_tier(),
                        out_path,
                        &OsWasmProbe,
                    )
                })
                .map(|_| {
                    format!(
                        "rook-fc1 wasm ok: {} ({} bytes)\n",
                        out_path.display(),
                        bytes.len()
                    )
                })
        },
    )
}

/// Compiles an R snippet in `jit` and registers all extracted SIMD elemental, reduction,
/// recurrence, and `DGEMM` [`rook_rt::NativeKernelEntry`] descriptors directly into `session`
/// via [`rook_codegen::JitKernelBridge`] before execution.
///
/// # Arguments
/// * `file_id` - Registered [`rook_core::FileId`].
/// * `src` - UTF-8 R source text.
/// * `jit` - Active [`JitEngine`].
/// * `heap` - Mutable [`RtHeap`] synchronized with `session.vm.base_guard_epoch()`.
/// * `session` - Target [`RSession`] receiving compiled native SIMD kernels.
///
/// # Returns
/// `Ok(())` once lexing, parsing, IR lowering, JIT compilation, and kernel registration succeed.
///
/// # Errors
/// Propagates lexical or syntax errors immediately.
pub(crate) fn jit_prepare_r_module(
    file_id: rook_core::FileId,
    src: &str,
    jit: &mut JitEngine,
    heap: &mut RtHeap,
    session: &mut RSession,
) -> RookResult<()> {
    let mut interner = SymbolInterner::new();
    let opt_rir = lower_to_rir(
        InputFormat::RSource,
        file_id,
        src,
        PassStage::Optimized,
        session.language_version(),
        &mut interner,
    )?;
    heap.envs.base_guard_epoch = session.vm.base_guard_epoch().raw();
    let bridge = jit.compile_and_bridge(
        &opt_rir,
        &interner,
        heap,
        session.vm.s3_dispatch_epoch().raw(),
    );
    session.register_native_kernels(&bridge.native_entries);
    Ok(())
}

/// Converts a codegen [`OptLevel`] into its binary bundle [`OptLevelTag`] counterpart.
///
/// # Arguments
/// * `opt_level` - Codegen optimization tier.
///
/// # Returns
/// Corresponding [`OptLevelTag`].
const fn opt_level_to_tag(opt_level: OptLevel) -> OptLevelTag {
    match opt_level {
        OptLevel::O0 => OptLevelTag::O0,
        OptLevel::O1 => OptLevelTag::O1,
        OptLevel::O2 => OptLevelTag::O2,
        OptLevel::O3 => OptLevelTag::O3,
    }
}

/// Parses an R source buffer once and produces both its serialized [`PreloweredBundle`] and optimized [`MlirModule`].
///
/// # Arguments
/// * `file_id` - Registered [`rook_core::FileId`].
/// * `src` - UTF-8 R source text.
/// * `lang_version` - Active [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
/// * `ctx` - Initialized [`CodegenContext`].
///
/// # Returns
/// Tuple of `(encoded_bundle_bytes, optimized_mlir_module)`.
///
/// # Errors
/// Propagates lexical, syntax, semantic, IR, or MLIR optimization errors.
fn compile_aot_bundle_and_mlir(
    file_id: rook_core::FileId,
    src: &str,
    lang_version: RLanguageVersion,
    ctx: &CodegenContext,
) -> RookResult<(Vec<u8>, MlirModule)> {
    let mut interner = SymbolInterner::new();
    parse_source_for_version(file_id, src, &mut interner, lang_version).and_then(|ast| {
        rook_eval::lower_ast::lower_ast_module(&ast, &interner)
            .map(|mut stmts| {
                rook_eval::precompile_bundle_closures(&mut stmts);
                PreloweredBundle::new(opt_level_to_tag(ctx.opt_level), stmts)
            })
            .and_then(|bundle| {
                analyze_module_for_version(Unresolved::new(ast), &mut interner, lang_version)
                    .and_then(|sema| lower_sema_module(&sema, &mut interner))
                    .and_then(optimize_hlrir)
                    .and_then(|hl| {
                        if ctx.opt_level >= OptLevel::O2 {
                            scalarize_small_vectors(hl)
                        } else {
                            Ok(hl)
                        }
                    })
                    .and_then(|opt_hl| bufferize_hlrir(&opt_hl, &mut interner))
                    .and_then(optimize_rir)
                    .and_then(|rir| lower_rir_to_mlir(ctx, &rir, &interner))
                    .and_then(|raw_mlir| run_mlir_passes(ctx, &raw_mlir))
                    .map(|mlir| (bundle.encode(), mlir))
            })
    })
}

/// Executes serialized `ROOKAOT` `bundle_bytes` in a fresh [`RSession`] and writes stdout to `out_writer`.
///
/// # Arguments
/// * `bundle_bytes` - Raw `ROOKAOT` bundle bytes.
/// * `trailing_args` - Script `commandArgs()` slice.
/// * `out_writer` - Destination stdout stream.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates [`RookError::AotBundleCorrupt`], runtime errors, or stdout write errors.
fn exec_bundle_to_writer(
    bundle_bytes: &[u8],
    trailing_args: &[String],
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let mut session = RSession::new(trailing_args.to_vec());
    let _ = session.eval_prelowered_bundle(bundle_bytes)?;
    let stdout = session.take_stdout();
    out_writer
        .write_all(stdout.as_bytes())
        .map_err(RookError::from)
}

/// Formats or verifies `input` according to `mode` for `rook fmt`.
///
/// # Arguments
/// * `input` - `.R` script path.
/// * `mode` - [`FmtMode`].
/// * `out_writer` - Destination stdout stream for `PrintStdout`.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates I/O, parse, or formatting mismatch errors.
fn execute_fmt_command(input: &Path, mode: FmtMode, out_writer: &mut dyn Write) -> RookResult<()> {
    let (file_id, src) = load_disk_source(input)?;
    let mut interner = SymbolInterner::new();
    let formatted = parse_source(file_id, &src, &mut interner)
        .and_then(|module| verify_ast_roundtrip(&module, &interner))?;
    match mode {
        FmtMode::PrintStdout => out_writer
            .write_all(formatted.as_bytes())
            .map_err(RookError::from),
        FmtMode::WriteInPlace => fs::write(input, formatted).map_err(RookError::from),
        FmtMode::CheckFormatted => {
            if src == formatted {
                Ok(())
            } else {
                Err(driver_err(
                    "rook",
                    format!("{} is not canonically formatted", input.display()),
                ))
            }
        }
    }
}

/// Executes `rook build` for `.rookb` portable bundles, pure-Rust `.wasm` modules, or native AOT binaries.
///
/// # Arguments
/// * `io_paths` - `(input, output)` `.R` source and destination binary/bundle paths.
/// * `opt_level` - Optimization tier (`-O0`..`-O3`).
/// * `target` - CLI target overrides.
/// * `portable` - `true` to emit a portable `.rookb` bundle.
/// * `llvm_driver` - External LLVM/Clang AOT driver.
/// * `runtime_driver_bin` - Optional `rook` executable path.
///
/// # Returns
/// `Ok(())` when `output` is written.
///
/// # Errors
/// Propagates I/O, frontend, IR, or codegen errors.
fn execute_build_command(
    io_paths: (&Path, &Path),
    opt_level: OptLevel,
    target: &TargetOverrides,
    portable: bool,
    llvm_driver: &dyn LlvmToolDriver,
    runtime_driver_bin: Option<&Path>,
) -> RookResult<()> {
    let (input, output) = io_paths;
    if portable {
        let (file_id, src) = load_disk_source(input)?;
        let bundle = PreloweredBundle::compile_source(file_id, &src, opt_level_to_tag(opt_level))?;
        return fs::write(output, bundle.encode()).map_err(|e| RookError::io_with_path(output, e));
    }
    let ctx = CodegenContext::from_validated_target(target.resolve()?, opt_level);
    let (file_id, src) = load_disk_source(input)?;
    let (bundle_bytes, opt_mlir) =
        compile_aot_bundle_and_mlir(file_id, &src, target.lang_version, &ctx)?;
    if target.wasm_linker == WasmLinkerMode::AutoPureRust
        && (ctx.target.triple == "wasm32-unknown-unknown"
            || ctx.target.triple == "wasm64-unknown-unknown")
    {
        let (opt_cfg, opt_prof) = target.resolved_wasm_opt();
        return lower_mlir_to_wasm_with_bundle(&ctx, &opt_mlir, Some(&bundle_bytes))
            .and_then(|wasm_mod| {
                fs::write(output, wasm_mod.encode_binary())
                    .map_err(|e| RookError::io_with_path(output, e))
            })
            .and_then(|()| {
                run_wasm_opt_pass(
                    &opt_cfg,
                    opt_prof,
                    target.resolved_wasm_simd_tier(),
                    output,
                    &OsWasmProbe,
                )
            })
            .map(|_| ());
    }
    AotCompiler::new(&ctx, llvm_driver).emit_standalone_executable(
        &opt_mlir,
        output,
        &bundle_bytes,
        runtime_driver_bin,
    )
}

/// Executes a validated [`RookCommand`] (`build`, `run`, `check`, `fmt`, `repl`, or `exec-bundle`).
///
/// # Arguments
/// * `cmd` - Parsed [`RookCommand`].
/// * `llvm_driver` - Toolchain backend for `rook build`.
/// * `runtime_driver_bin` - Optional path to `rook` executable embedded in AOT binaries.
/// * `repl_in` - Buffered input stream read by `rook repl`.
/// * `out_writer` - Standard output stream receiving `run`, `check`, `fmt`, and `repl` output.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates I/O, frontend/static check, formatting mismatch, codegen, or runtime errors.
pub fn execute_rook_command(
    cmd: &RookCommand,
    llvm_driver: &dyn LlvmToolDriver,
    runtime_driver_bin: Option<&Path>,
    repl_in: &mut dyn BufRead,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    match cmd {
        RookCommand::Version => {
            let host = TargetConfig::host();
            writeln!(
                out_writer,
                "rook {} (target={}, cpu={})",
                env!("CARGO_PKG_VERSION"),
                host.triple,
                host.cpu
            )
            .map_err(RookError::from)
        }
        RookCommand::Build {
            input,
            output,
            opt_level,
            target,
            portable,
        } => execute_build_command(
            (input, output),
            *opt_level,
            target,
            *portable,
            llvm_driver,
            runtime_driver_bin,
        ),
        RookCommand::Run {
            input,
            opt_level,
            target,
            trailing_args,
        } => execute_run_command(input, *opt_level, target, trailing_args, out_writer),
        RookCommand::Check {
            input,
            strict_r46,
            lang_version,
        } => execute_check_command(input, *strict_r46, *lang_version, out_writer),
        RookCommand::Fmt { input, mode } => execute_fmt_command(input, *mode, out_writer),
        RookCommand::Repl {
            opt_level,
            init_opts,
        } => crate::repl::run_repl_with_options(*opt_level, *init_opts, repl_in, out_writer),
        RookCommand::ExecBundle {
            input,
            opt_level: _,
            trailing_args,
        } => {
            let bundle_bytes = if let Some(path) = input {
                fs::read(path).map_err(|e| RookError::io_with_path(path, e))?
            } else {
                let mut stdin_bytes = Vec::new();
                repl_in
                    .read_to_end(&mut stdin_bytes)
                    .map_err(RookError::from)?;
                stdin_bytes
            };
            exec_bundle_to_writer(&bundle_bytes, trailing_args, out_writer)
        }
        RookCommand::Pkg(pkg_cmd) => crate::pkg_cmd::execute_pkg_command(pkg_cmd, out_writer),
        RookCommand::BuildShlib(shlib_opts) => crate::shlib_cmd::execute_build_shlib_with_runner(
            shlib_opts,
            &crate::shlib_cmd::OsShlibToolRunner,
            out_writer,
        )
        .map(|_| ()),
        RookCommand::Lsp { strict_r46 } => {
            crate::lsp::run_lsp_server(*strict_r46, repl_in, out_writer)
        }
        RookCommand::Doc { target, output } => {
            crate::doc_cmd::execute_doc_command(target, output.as_deref(), out_writer)
        }
    }
}

/// Executes `rook run <input>` for either a precompiled `.rookb` bundle or an `.R` script.
///
/// # Arguments
/// * `input` - Path to `.R` script or `.rookb` bundle.
/// * `opt_level` - JIT optimization tier (`-O0`..`-O3`).
/// * `target` - Target triple, CPU, and R language version flags.
/// * `trailing_args` - Arguments forwarded after `--` to `commandArgs()`.
/// * `out_writer` - Output stream receiving script stdout.
///
/// # Returns
/// `Ok(())` on successful execution.
///
/// # Errors
/// Propagates I/O, compilation, or runtime [`RookError`]s.
fn execute_run_command(
    input: &Path,
    opt_level: OptLevel,
    target: &TargetOverrides,
    trailing_args: &[String],
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    if input.extension().and_then(|e| e.to_str()) == Some("rookb") {
        let bundle_bytes = fs::read(input).map_err(|e| RookError::io_with_path(input, e))?;
        return exec_bundle_to_writer(&bundle_bytes, trailing_args, out_writer);
    }
    let ctx = CodegenContext::from_validated_target(target.resolve()?, opt_level);
    let (file_id, src) = load_disk_source(input)?;
    let mut jit = JitEngine::new(ctx);
    let mut heap = RtHeap::default();
    let mut session = RSession::new(trailing_args.to_vec());
    session.set_language_version(target.lang_version);
    jit_prepare_r_module(file_id, &src, &mut jit, &mut heap, &mut session)?;
    let _ = session.eval_source(file_id, &src)?;
    let stdout = session.take_stdout();
    out_writer
        .write_all(stdout.as_bytes())
        .map_err(RookError::from)
}

/// Executes `rook check <input.R>` static semantic analysis and optional `--strict-r46` gating.
///
/// # Arguments
/// * `input` - Path to `.R` source file.
/// * `strict_r46` - Whether to enforce R 4.6 best-practice lints.
/// * `lang_version` - Active [`rook_core::RLanguageVersion`].
/// * `out_writer` - Output stream receiving summary confirmation.
///
/// # Returns
/// `Ok(())` when semantic analysis succeeds.
///
/// # Errors
/// Propagates I/O, parse, semantic, or `--strict-r46` [`RookError`]s.
fn execute_check_command(
    input: &Path,
    strict_r46: bool,
    lang_version: rook_core::RLanguageVersion,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    let (file_id, src) = load_disk_source(input)?;
    let mut interner = SymbolInterner::new();
    let summary = parse_source_for_version(file_id, &src, &mut interner, lang_version)
        .and_then(|module| {
            analyze_module_for_version(Unresolved::new(module), &mut interner, lang_version)
        })
        .and_then(|resolved| {
            if strict_r46 {
                enforce_strict_r46_for_version(resolved.inner(), &interner, lang_version)?;
            }
            format_sema_summary(resolved.inner(), &interner)
        })?;
    writeln!(
        out_writer,
        "rook check ok: {} ({} bytes sema summary)",
        input.display(),
        summary.len()
    )
    .map_err(RookError::from)
}

/// Runs an interactive JIT REPL loop maintaining persistent `.GlobalEnv`, [`JitEngine`], and [`SourceMap`].
///
/// # Arguments
/// * `opt_level` - JIT optimization tier (`-O0`..`-O3`).
/// * `repl_in` - Line-buffered input stream.
/// * `out_writer` - Output stream receiving prompts, printed R values, and rendered diagnostics.
///
/// # Returns
/// `Ok(())` on clean EOF or `q()` / `quit()` / `:q` exit.
///
/// # Errors
/// Propagates stream read/write [`RookError::Io`] or source map capacity errors.
pub fn run_repl(
    opt_level: OptLevel,
    repl_in: &mut dyn BufRead,
    out_writer: &mut dyn Write,
) -> RookResult<()> {
    crate::repl::run_repl_with_options(
        opt_level,
        crate::cli::ReplInitOptions::default(),
        repl_in,
        out_writer,
    )
}
