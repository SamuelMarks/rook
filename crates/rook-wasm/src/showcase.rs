// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! JSON showcase compiler, fuel-bounded runner, and checkpointing step debugger (`rook-wasm::showcase`).
//!
//! Powers the `passglass_*` WebAssembly C-ABI exports with multi-stage IR correlation
//! (`MLIR`, `LLVM IR`, `WAT`, `x86_64`, `AArch64`) and non-blocking `RSession` step-through debugging.

use crate::arena::{GenerationalArena, WasmDebugSessionId};
use crate::ffi::{WasmStatusCode, classify_error_status};
use rook_ast::format_ast_sexp;
use rook_codegen::{
    CodegenContext, LineCorrelationMap, OptLevel, OutputLineRange, TargetConfig,
    emit_aarch64_asm_preview, emit_x86_64_asm_preview, lower_mlir_to_wasm,
    lower_rir_to_mlir_with_sources, print_mlir_correlated, run_mlir_passes,
    translate_mlir_to_llvm_ir_correlated,
};
use rook_core::{BytePos, FileId, RLanguageVersion, Span, Unresolved};
use rook_error::{RookError, RookResult, SourceProvider, render_diagnostic};
use rook_eval::{
    DebugBindingSummary, NonBlockingStepProbe, PausedVmCapture, RSession, StepYieldReason,
    StepYieldRule, VmPeriodicCheckpoint, debugger::TracebackFrame, format::format_rval_for_print,
    hooks_srcref::parse_and_lower_r_with_srcref, value::RVal, vm::Vm,
};
use rook_hlrir::{lower_sema_module, optimize_hlrir, print_hlrir, scalarize_small_vectors};
use rook_parser::parse_source_for_version;
use rook_rir::{bufferize_hlrir, optimize_rir, print_rir};
use rook_sema::{
    analyze_module_for_version, check_r46_best_practices_for_version,
    enforce_strict_r46_for_version, format_sema_summary,
};
use rook_source::{SourceMap, SymbolInterner};
use rook_unparser::unparse_canonical;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Bitmask controlling periodic top-level VM checkpoint retention (every 2 top-level statements).
const PERIODIC_SNAPSHOT_MASK: usize = 1;

/// Default statement/loop fuel budget for `passglass_run_json` (`50,000` ticks).
const DEFAULT_RUN_FUEL: u64 = 50_000;

/// Default statement/loop fuel budget per step command in `passglass_debug_json` (`25,000` ticks).
const DEFAULT_DEBUG_STEP_FUEL: u64 = 25_000;

/// Maximum permitted fuel budget per showcase invocation (`5,000,000` ticks).
const MAX_SHOWCASE_FUEL: u64 = 5_000_000;

/// Correlated 1-based output line ranges across all lowered IR and native assembly views for one R source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowcaseLineCorrelation {
    /// One-based R source line number.
    pub source_line: u32,
    /// Correlated 1-based line ranges in textual `MLIR`.
    pub mlir_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in textual `LLVM IR` (`.ll`).
    pub llvm_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in WebAssembly Text (`.wat`).
    pub wat_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in `x86_64` (`SysV` AVX2/FMA) assembly (`.s`).
    pub x86_64_asm_ranges: Vec<OutputLineRange>,
    /// Correlated 1-based line ranges in `AArch64` (`AAPCS64` NEON) assembly (`.s`).
    pub aarch64_asm_ranges: Vec<OutputLineRange>,
}

/// Static R 4.6 best-practice advisory emitted during showcase compilation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowcaseLintItem {
    /// Canonical rule identifier (e.g. `"seq_one_to_length"`).
    pub rule: String,
    /// One-based source line number.
    pub line: u32,
    /// One-based UTF-8 column number.
    pub col: u32,
    /// Human-readable advisory message.
    pub message: String,
}

/// Full multi-stage compiler showcase output produced by [`compile_showcase_pipeline`].
#[derive(Debug, Clone)]
pub struct ShowcaseCompiledArtifacts {
    /// Selected R 4.x target language standard.
    pub lang_version: RLanguageVersion,
    /// Selected optimization tier (`O0`..`O3`).
    pub opt_level: OptLevel,
    /// Canonically formatted R source (`rook-unparser`).
    pub formatted: String,
    /// S-expression AST dump (`rook-ast`).
    pub ast: String,
    /// Lexical scope, purity, demand, and type-lattice summary (`rook-sema`).
    pub sema: String,
    /// R 4.6 static best-practice advisories (`rook-sema::r46_lints`).
    pub lints: Vec<ShowcaseLintItem>,
    /// Optimized High-Level R Intermediate Representation (`rook-hlrir`).
    pub hlrir: String,
    /// Bufferized Low-Level R Intermediate Representation (`rook-rir`).
    pub rir: String,
    /// Correlated upstream `MLIR` module text.
    pub mlir: String,
    /// Correlated target `LLVM IR` (`.ll`) module text.
    pub llvm_ir: String,
    /// Correlated WebAssembly `SIMD128` `.wat` module text.
    pub wat: String,
    /// Validated `.wasm` binary payload size in bytes.
    pub wasm_size_bytes: usize,
    /// Pure-Rust `x86_64` (`SysV` AVX2/FMA) assembly preview.
    pub x86_64_asm: String,
    /// Pure-Rust `AArch64` (`AAPCS64` NEON) assembly preview.
    pub aarch64_asm: String,
    /// Unified 1-based source-line correlation table across `MLIR`, `LLVM IR`, `WAT`, `x86_64`, and `AArch64`.
    pub line_correlations: BTreeMap<u32, ShowcaseLineCorrelation>,
}

/// Step-debugger action decoded from a `passglass_debug_json` request payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShowcaseDebugCommand {
    /// Create a new debug session and pause before the first executable statement.
    Start,
    /// Run until script completion or the next active 1-based line breakpoint.
    Continue,
    /// Advance to the next statement boundary, entering R closures and S3/S4 methods.
    StepInto,
    /// Advance to the next statement at the current or outer call depth.
    StepOver,
    /// Finish the active loop or closure frame.
    StepOut,
    /// Deterministically replay from the nearest periodic VM snapshot to `step_ordinal - 1`.
    StepBack,
    /// Replace the active 1-based breakpoint set without advancing execution.
    SyncBreakpoints,
    /// Dispose and remove the debug session from the generational arena.
    Dispose,
}

impl ShowcaseDebugCommand {
    /// Parses a case-insensitive command token from JSON.
    ///
    /// # Arguments
    /// * `token` - Raw command string (`"Start"`, `"Continue"`, `"StepInto"`, `"StepOver"`, `"StepOut"`, `"StepBack"`, `"SyncBreakpoints"`, `"Dispose"`).
    ///
    /// # Returns
    /// Parsed [`ShowcaseDebugCommand`].
    ///
    /// # Errors
    /// Returns [`RookError::DebuggerCommandInvalid`] (`E1601`) on unknown command names.
    pub fn parse_token(token: &str) -> RookResult<Self> {
        let norm = token.trim().to_ascii_lowercase();
        match norm.as_str() {
            "start" => Ok(Self::Start),
            "continue" | "cont" => Ok(Self::Continue),
            "stepinto" | "step_into" => Ok(Self::StepInto),
            "stepover" | "step_over" => Ok(Self::StepOver),
            "stepout" | "step_out" => Ok(Self::StepOut),
            "stepback" | "step_back" => Ok(Self::StepBack),
            "syncbreakpoints" | "sync_breakpoints" => Ok(Self::SyncBreakpoints),
            "dispose" | "stop" => Ok(Self::Dispose),
            _ => Err(RookError::DebuggerCommandInvalid {
                command: token.to_owned(),
            }),
        }
    }
}

/// Top-level statement checkpoint pairing statement index, monotonic ordinal, and [`VmPeriodicCheckpoint`].
#[derive(Debug, Clone)]
struct TopLevelCheckpoint {
    /// Zero-based index into `WasmDebugSession::stmts`.
    top_stmt_idx: usize,
    /// Zero-based monotonic statement ordinal at the start of `top_stmt_idx`.
    step_ordinal: u64,
    /// Snapshot of mutable VM state prior to executing `stmts[top_stmt_idx]`.
    vm_snapshot: VmPeriodicCheckpoint,
}

/// Non-blocking, checkpointing `RSession` step-debugger instance stored in [`GenerationalArena`].
pub struct WasmDebugSession {
    /// Virtual script filename (`"script.R"` or `"<debug.R>"`).
    filename: String,
    /// Isolated R 4.x interpreter session.
    session: RSession,
    /// Source map used to render runtime diagnostics with exact line/column excerpts.
    smap: SourceMap,
    /// Pre-lowered top-level statements annotated with `"srcref"` metadata.
    stmts: Vec<RVal>,
    /// Top-level `"srcref"` objects aligned 1:1 with `stmts`.
    top_srcrefs: Vec<RVal>,
    /// Active 1-based source line breakpoints.
    breakpoints: BTreeSet<u32>,
    /// Pre-computed IR and native assembly highlight correlations by 1-based source line.
    line_correlations: BTreeMap<u32, ShowcaseLineCorrelation>,
    /// Periodic top-level VM checkpoints retained every 2 top-level statements for `O(1)` `StepBack` seek.
    periodic_checkpoints: Vec<TopLevelCheckpoint>,
    /// Checkpoint at the start of the currently active top-level statement.
    active_stmt_checkpoint: TopLevelCheckpoint,
    /// Latest captured pause snapshot (`None` once script finishes).
    paused: Option<PausedVmCapture>,
    /// `true` once all top-level statements have finished executing.
    completed: bool,
    /// Total statement ordinals executed up to script completion (used by `StepBack` from `completed`).
    total_executed_ordinals: u64,
    /// Most recent completed top-level statement value.
    last_value: RVal,
    /// Total accumulated `stdout` observed at the previous step response (used for incremental delta streaming).
    prev_total_stdout: String,
}

/// Merges five per-backend [`LineCorrelationMap`] tables into a unified `BTreeMap<u32, ShowcaseLineCorrelation>`.
///
/// # Arguments
/// * `mlir_map` - `source_line -> mlir_ranges`.
/// * `llvm_map` - `source_line -> llvm_ranges`.
/// * `wat_map` - `source_line -> wat_ranges`.
/// * `x86_map` - `source_line -> x86_64_asm_ranges`.
/// * `arm_map` - `source_line -> aarch64_asm_ranges`.
///
/// # Returns
/// Unified correlation map keyed by 1-based R source line.
#[must_use]
pub fn merge_line_correlations(
    mlir_map: &LineCorrelationMap,
    llvm_map: &LineCorrelationMap,
    wat_map: &LineCorrelationMap,
    x86_map: &LineCorrelationMap,
    arm_map: &LineCorrelationMap,
) -> BTreeMap<u32, ShowcaseLineCorrelation> {
    let mut all_lines = BTreeSet::new();
    for map in [mlir_map, llvm_map, wat_map, x86_map, arm_map] {
        all_lines.extend(map.keys().copied());
    }
    let mut merged = BTreeMap::new();
    for line in all_lines {
        merged.insert(
            line,
            ShowcaseLineCorrelation {
                source_line: line,
                mlir_ranges: mlir_map.get(&line).cloned().unwrap_or_default(),
                llvm_ranges: llvm_map.get(&line).cloned().unwrap_or_default(),
                wat_ranges: wat_map.get(&line).cloned().unwrap_or_default(),
                x86_64_asm_ranges: x86_map.get(&line).cloned().unwrap_or_default(),
                aarch64_asm_ranges: arm_map.get(&line).cloned().unwrap_or_default(),
            },
        );
    }
    merged
}

/// Compiles R `source` through all `rook` frontend, IR, WebAssembly `SIMD128`, and native assembly stages.
///
/// # Arguments
/// * `filename` - Display filename attached to diagnostics and `loc("<file>":<line>:<col>)` metadata.
/// * `source` - UTF-8 R source text.
/// * `lang_version` - Target [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
/// * `opt_level` - Optimization tier ([`OptLevel::O0`]..[`OptLevel::O3`]).
/// * `strict_r46` - When `true`, promotes R 4.6 anti-pattern lints (`E1004`) to hard errors under `R4_6`.
/// * `smap` - Mutable [`SourceMap`] registering `(filename, source)`.
///
/// # Returns
/// Populated [`ShowcaseCompiledArtifacts`].
///
/// # Errors
/// Propagates lexical, syntax, standard-version (`E1005`), strict-lint (`E1004`), semantic, or codegen [`RookError`]s.
#[allow(clippy::too_many_lines)]
pub fn compile_showcase_pipeline(
    filename: &str,
    source: &str,
    lang_version: RLanguageVersion,
    opt_level: OptLevel,
    strict_r46: bool,
    smap: &mut SourceMap,
) -> RookResult<ShowcaseCompiledArtifacts> {
    let mut interner = SymbolInterner::new();
    let ctx =
        CodegenContext::from_validated_target(TargetConfig::wasm32_unknown_unknown(), opt_level);

    smap.add_virtual_file(filename.to_owned(), source.to_owned())
        .and_then(|file_id| {
            parse_source_for_version(file_id, source, &mut interner, lang_version)
                .map(|ast| (file_id, ast))
        })
        .and_then(|(file_id, ast)| {
            unparse_canonical(&ast, &interner).and_then(|formatted| {
                format_ast_sexp(&ast, &interner).map(|ast_txt| (file_id, ast, formatted, ast_txt))
            })
        })
        .and_then(|(file_id, ast, formatted, ast_txt)| {
            analyze_module_for_version(Unresolved::new(ast), &mut interner, lang_version).and_then(
                |sema| {
                    let raw_lints =
                        check_r46_best_practices_for_version(sema.inner(), &interner, lang_version);
                    let lints: Vec<ShowcaseLintItem> = raw_lints
                        .into_iter()
                        .map(|d| {
                            let (line, col) = smap
                                .resolve_line(file_id, d.span.start())
                                .map_or((1, 1), |rl| {
                                    (rl.line_col.line.raw(), rl.line_col.column.raw())
                                });
                            ShowcaseLintItem {
                                rule: d.rule.as_str().to_owned(),
                                line,
                                col,
                                message: d.message,
                            }
                        })
                        .collect();
                    if strict_r46 {
                        enforce_strict_r46_for_version(sema.inner(), &interner, lang_version)?;
                    }
                    format_sema_summary(sema.inner(), &interner)
                        .map(|sema_txt| (sema, formatted, ast_txt, sema_txt, lints))
                },
            )
        })
        .and_then(|(sema, formatted, ast_txt, sema_txt, lints)| {
            lower_sema_module(&sema, &mut interner)
                .and_then(optimize_hlrir)
                .and_then(|hl| {
                    if opt_level >= OptLevel::O2 {
                        scalarize_small_vectors(hl)
                    } else {
                        Ok(hl)
                    }
                })
                .and_then(|hl| {
                    print_hlrir(hl.inner(), &interner)
                        .and_then(|hl_txt| bufferize_hlrir(&hl, &mut interner).map(|r| (hl_txt, r)))
                })
                .and_then(|(hl_txt, raw_rir)| optimize_rir(raw_rir).map(|rir| (hl_txt, rir)))
                .and_then(|(hl_txt, rir)| {
                    print_rir(rir.inner(), &interner).and_then(|rir_txt| {
                        lower_rir_to_mlir_with_sources(&ctx, &rir, &interner, smap)
                            .and_then(|raw_mlir| run_mlir_passes(&ctx, &raw_mlir))
                            .and_then(|mlir| {
                                lower_mlir_to_wasm(&ctx, &mlir)
                                    .map(|wasm_mod| (hl_txt, rir_txt, mlir, wasm_mod))
                            })
                    })
                })
                .and_then(|(hlrir, rir, mlir_mod, wasm_mod)| {
                    let (mlir, mlir_corr) = print_mlir_correlated(&mlir_mod);
                    translate_mlir_to_llvm_ir_correlated(&ctx, &mlir_mod).and_then(
                        |(llvm_ir, llvm_corr)| {
                            emit_x86_64_asm_preview(&mlir_mod).and_then(|(x86_64_asm, x86_corr)| {
                                emit_aarch64_asm_preview(&mlir_mod).map(
                                    |(aarch64_asm, arm_corr)| {
                                        let (wat, wat_corr) = wasm_mod.print_wat_correlated();
                                        let wasm_size_bytes = wasm_mod.encode_binary().len();
                                        let line_correlations = merge_line_correlations(
                                            &mlir_corr, &llvm_corr, &wat_corr, &x86_corr, &arm_corr,
                                        );
                                        ShowcaseCompiledArtifacts {
                                            lang_version,
                                            opt_level,
                                            formatted,
                                            ast: ast_txt,
                                            sema: sema_txt,
                                            lints,
                                            hlrir,
                                            rir,
                                            mlir,
                                            llvm_ir,
                                            wat,
                                            wasm_size_bytes,
                                            x86_64_asm,
                                            aarch64_asm,
                                            line_correlations,
                                        }
                                    },
                                )
                            })
                        },
                    )
                })
        })
}

/// Builds a synthetic [`RookError::Sema`] request-validation error at `(FileId::MIN, 0)`.
///
/// # Arguments
/// * `msg` - Human-readable schema validation error message.
///
/// # Returns
/// [`RookError::Sema`] categorized as [`WasmStatusCode::SyntaxOrSemaError`].
const fn request_schema_err(msg: String) -> RookError {
    RookError::Sema {
        message: msg,
        span: Span::point(FileId::MIN, BytePos::ZERO),
    }
}

/// Parses a JSON request payload into a JSON object [`Map<String, Value>`].
///
/// # Arguments
/// * `req_json` - Raw UTF-8 JSON request string.
///
/// # Returns
/// Parsed JSON object map.
///
/// # Errors
/// Returns [`RookError::Sema`] if `req_json` is malformed JSON or not a JSON object `{ ... }`.
fn parse_json_object(req_json: &str) -> RookResult<Map<String, Value>> {
    let val: Value = serde_json::from_str(req_json)
        .map_err(|err| request_schema_err(format!("invalid showcase JSON payload: {err}")))?;
    match val {
        Value::Object(map) => Ok(map),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) | Value::Array(_) => {
            Err(request_schema_err(
                "expected JSON object request payload".to_owned(),
            ))
        }
    }
}

/// Extracts a required string property `key` from `obj`.
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
/// * `key` - Property name (`"source"` or `"command"`).
///
/// # Returns
/// Cloned string value.
///
/// # Errors
/// Returns [`RookError::Sema`] if `key` is missing or not a JSON string.
fn require_string_field(obj: &Map<String, Value>, key: &str) -> RookResult<String> {
    match obj.get(key) {
        Some(Value::String(s)) => Ok(s.clone()),
        Some(
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_),
        )
        | None => Err(request_schema_err(format!(
            "missing or non-string required JSON field '{key}'"
        ))),
    }
}

/// Extracts an optional non-empty filename property, falling back to `default_name`.
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
/// * `default_name` - Default display filename.
///
/// # Returns
/// Resolved filename string.
fn optional_filename(obj: &Map<String, Value>, default_name: &str) -> String {
    obj.get("filename")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_name)
        .to_owned()
}

/// Parses an optional `"std"` or `"langVersion"` JSON field into [`RLanguageVersion`].
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
///
/// # Returns
/// Selected [`RLanguageVersion`] (defaults to [`RLanguageVersion::R4_6`]).
///
/// # Errors
/// Returns [`RookError::UnsupportedTargetSpec`] or [`RookError::Sema`] if the token is invalid.
fn parse_lang_version_field(obj: &Map<String, Value>) -> RookResult<RLanguageVersion> {
    let raw_val = obj.get("std").or_else(|| obj.get("langVersion"));
    match raw_val {
        None | Some(Value::Null) => Ok(RLanguageVersion::R4_6),
        Some(Value::String(tok)) => RLanguageVersion::from_token(tok),
        Some(Value::Bool(_) | Value::Number(_) | Value::Array(_) | Value::Object(_)) => Err(
            request_schema_err("field 'std' must be a string token ('r4.0'..'r4.6')".to_owned()),
        ),
    }
}

/// Parses an optional `"optLevel"` JSON field (`0..=3` or `"O0"`..`"O3"`) into [`OptLevel`].
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
///
/// # Returns
/// Parsed [`OptLevel`] (defaults to [`OptLevel::O2`]).
///
/// # Errors
/// Returns [`RookError::Sema`] on unrecognized optimization tiers.
fn parse_opt_level_field(obj: &Map<String, Value>) -> RookResult<OptLevel> {
    match obj.get("optLevel") {
        None | Some(Value::Null) => Ok(OptLevel::O2),
        Some(Value::Number(num)) => match num.as_u64() {
            Some(0) => Ok(OptLevel::O0),
            Some(1) => Ok(OptLevel::O1),
            Some(2) => Ok(OptLevel::O2),
            Some(3) => Ok(OptLevel::O3),
            _ => Err(request_schema_err(format!(
                "invalid numeric optLevel '{num}'; expected 0..=3"
            ))),
        },
        Some(Value::String(tok)) => match tok.trim() {
            "0" | "O0" | "o0" => Ok(OptLevel::O0),
            "1" | "O1" | "o1" => Ok(OptLevel::O1),
            "2" | "O2" | "o2" => Ok(OptLevel::O2),
            "3" | "O3" | "o3" => Ok(OptLevel::O3),
            _ => Err(request_schema_err(format!(
                "invalid string optLevel '{tok}'; expected 'O0'..'O3'"
            ))),
        },
        Some(Value::Bool(_) | Value::Array(_) | Value::Object(_)) => Err(request_schema_err(
            "field 'optLevel' must be an integer (0..3) or string ('O0'..'O3')".to_owned(),
        )),
    }
}

/// Parses an optional `"fuel"` JSON integer, clamping into `1..=MAX_SHOWCASE_FUEL`.
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
/// * `default_fuel` - Default fuel budget when `"fuel"` is omitted.
///
/// # Returns
/// Clamped positive fuel count.
fn parse_fuel_field(obj: &Map<String, Value>, default_fuel: u64) -> u64 {
    obj.get("fuel")
        .and_then(Value::as_u64)
        .unwrap_or(default_fuel)
        .clamp(1, MAX_SHOWCASE_FUEL)
}

/// Parses an optional `"breakpoints"` array of 1-based line integers (`>= 1`).
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
///
/// # Returns
/// Sorted [`BTreeSet<u32>`] of 1-based breakpoint line numbers.
fn parse_breakpoints_field(obj: &Map<String, Value>) -> BTreeSet<u32> {
    let mut set = BTreeSet::new();
    if let Some(Value::Array(items)) = obj.get("breakpoints") {
        for item in items {
            if let Some(ln) = item.as_u64().and_then(|n| u32::try_from(n).ok())
                && ln >= 1
            {
                let _ = set.insert(ln);
            }
        }
    }
    set
}

/// Formats an [`OptLevel`] as its canonical `"O0"`..`"O3"` label.
///
/// # Arguments
/// * `opt` - Optimization level.
///
/// # Returns
/// Canonical string slice.
#[must_use]
const fn opt_level_str(opt: OptLevel) -> &'static str {
    match opt {
        OptLevel::O0 => "O0",
        OptLevel::O1 => "O1",
        OptLevel::O2 => "O2",
        OptLevel::O3 => "O3",
    }
}

/// Serializes an [`OutputLineRange`] as `{"startLine": s, "endLine": e}`.
///
/// # Arguments
/// * `range` - 1-based inclusive [`OutputLineRange`].
///
/// # Returns
/// JSON object [`Value`].
fn range_to_json(range: OutputLineRange) -> Value {
    json!({
        "startLine": range.start_line,
        "endLine": range.end_line,
    })
}

/// Serializes a slice of [`OutputLineRange`] items into a JSON array.
///
/// # Arguments
/// * `ranges` - Slice of [`OutputLineRange`] spans.
///
/// # Returns
/// JSON array [`Value`].
fn ranges_to_json(ranges: &[OutputLineRange]) -> Value {
    Value::Array(ranges.iter().copied().map(range_to_json).collect())
}

/// Serializes the first [`OutputLineRange`] in `ranges` or `Value::Null` when empty.
///
/// # Arguments
/// * `ranges` - Slice of [`OutputLineRange`] spans.
///
/// # Returns
/// Primary range object or `Value::Null`.
fn primary_range_to_json(ranges: &[OutputLineRange]) -> Value {
    ranges.first().copied().map_or(Value::Null, range_to_json)
}

/// Serializes a [`ShowcaseLineCorrelation`] record into JSON.
///
/// # Arguments
/// * `corr` - Correlated ranges for one R source line.
///
/// # Returns
/// JSON object [`Value`].
fn correlation_to_json(corr: &ShowcaseLineCorrelation) -> Value {
    json!({
        "sourceLine": corr.source_line,
        "mlirRange": primary_range_to_json(&corr.mlir_ranges),
        "llvmRange": primary_range_to_json(&corr.llvm_ranges),
        "watRange": primary_range_to_json(&corr.wat_ranges),
        "asmRange": primary_range_to_json(&corr.x86_64_asm_ranges),
        "x86_64AsmRange": primary_range_to_json(&corr.x86_64_asm_ranges),
        "aarch64AsmRange": primary_range_to_json(&corr.aarch64_asm_ranges),
        "mlirRanges": ranges_to_json(&corr.mlir_ranges),
        "llvmRanges": ranges_to_json(&corr.llvm_ranges),
        "watRanges": ranges_to_json(&corr.wat_ranges),
        "x86_64AsmRanges": ranges_to_json(&corr.x86_64_asm_ranges),
        "aarch64AsmRanges": ranges_to_json(&corr.aarch64_asm_ranges),
    })
}

/// Serializes a [`DebugBindingSummary`] into JSON.
///
/// # Arguments
/// * `binding` - Summarized variable binding.
///
/// # Returns
/// JSON object [`Value`].
fn binding_to_json(binding: &DebugBindingSummary) -> Value {
    json!({
        "name": binding.name,
        "typeTag": binding.type_tag,
        "length": binding.length,
        "dims": binding.dims,
        "cowSummary": binding.cow_summary,
        "preview": binding.preview,
    })
}

/// Serializes a [`TracebackFrame`] into JSON with normalized `"file:line"` `srcref` coordinates.
///
/// # Arguments
/// * `frame` - Captured [`TracebackFrame`].
///
/// # Returns
/// JSON object [`Value`].
#[must_use]
pub fn traceback_frame_to_json(frame: &TracebackFrame) -> Value {
    let (srcref_colon, file_val, line_val) =
        frame
            .srcref_loc
            .as_deref()
            .map_or((Value::Null, Value::Null, Value::Null), |raw_loc| {
                raw_loc.rsplit_once('#').map_or_else(
                    || (Value::String(raw_loc.to_owned()), Value::Null, Value::Null),
                    |(script_path, ln_str)| {
                        let ln_num = ln_str.parse::<u32>().ok();
                        (
                            Value::String(format!("{script_path}:{ln_str}")),
                            Value::String(script_path.to_owned()),
                            ln_num.map_or(Value::Null, Value::from),
                        )
                    },
                )
            });
    json!({
        "call": frame.call_lines.join("\n"),
        "callLines": frame.call_lines,
        "srcref": srcref_colon,
        "file": file_val,
        "line": line_val,
    })
}

/// Builds a structured error response `(WasmStatusCode, String)` from a [`RookError`].
///
/// # Arguments
/// * `err` - Encountered [`RookError`].
/// * `smap` - [`SourceMap`] used to render multi-span diagnostics.
/// * `stdout` - Optional partial `stdout` captured prior to the error.
/// * `traceback` - Optional [`TracebackFrame`] call stack captured on unhandled runtime errors.
///
/// # Returns
/// Categorized `(WasmStatusCode, json_string)` pair.
#[must_use]
pub fn format_error_response_json(
    err: &RookError,
    smap: &SourceMap,
    stdout: &str,
    traceback: &[TracebackFrame],
) -> (WasmStatusCode, String) {
    let status = classify_error_status(err);
    let rendered = render_diagnostic(err, smap);
    let (line_val, col_val) = err
        .labels()
        .first()
        .and_then(|lbl| smap.resolve_line(lbl.span.file(), lbl.span.start()))
        .map_or((Value::Null, Value::Null), |rl| {
            (
                Value::from(rl.line_col.line.raw()),
                Value::from(rl.line_col.column.raw()),
            )
        });
    let payload = json!({
        "ok": false,
        "statusCode": status.code(),
        "diagnosticCode": err.code().as_str(),
        "message": err.to_string(),
        "rendered": rendered,
        "line": line_val,
        "col": col_val,
        "stdout": stdout,
        "traceback": traceback.iter().map(traceback_frame_to_json).collect::<Vec<_>>(),
    });
    (status, payload.to_string())
}

/// Executes the `passglass_compile_json` request/response pipeline.
///
/// # Arguments
/// * `req_json` - UTF-8 JSON request (`{ "source": "...", "std": "r4.6", "optLevel": "O2", "strictR46": false }`).
///
/// # Returns
/// Pair `(WasmStatusCode, response_json)`.
#[must_use]
pub fn showcase_compile_json(req_json: &str) -> (WasmStatusCode, String) {
    let mut smap = SourceMap::new();
    let res = parse_json_object(req_json).and_then(|obj| {
        let source = require_string_field(&obj, "source")?;
        let filename = optional_filename(&obj, "<showcase.R>");
        let lang_version = parse_lang_version_field(&obj)?;
        let opt_level = parse_opt_level_field(&obj)?;
        let strict_r46 = obj
            .get("strictR46")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        compile_showcase_pipeline(
            &filename,
            &source,
            lang_version,
            opt_level,
            strict_r46,
            &mut smap,
        )
    });

    match res {
        Ok(art) => {
            let correlations: Vec<Value> = art
                .line_correlations
                .values()
                .map(correlation_to_json)
                .collect();
            let lints: Vec<Value> = art
                .lints
                .iter()
                .map(|l| {
                    json!({
                        "rule": l.rule,
                        "line": l.line,
                        "col": l.col,
                        "message": l.message,
                    })
                })
                .collect();
            let payload = json!({
                "ok": true,
                "statusCode": WasmStatusCode::Ok.code(),
                "std": art.lang_version.as_token(),
                "optLevel": opt_level_str(art.opt_level),
                "formatted": art.formatted,
                "ast": art.ast,
                "sema": art.sema,
                "lints": lints,
                "hlrir": art.hlrir,
                "rir": art.rir,
                "mlir": art.mlir,
                "llvmIr": art.llvm_ir,
                "wat": art.wat,
                "wasmSizeBytes": art.wasm_size_bytes,
                "x86_64Asm": art.x86_64_asm,
                "aarch64Asm": art.aarch64_asm,
                "lineCorrelations": correlations,
            });
            (WasmStatusCode::Ok, payload.to_string())
        }
        Err(err) => format_error_response_json(&err, &smap, "", &[]),
    }
}

/// Executes the fuel-bounded `passglass_run_json` request/response pipeline.
///
/// # Arguments
/// * `req_json` - UTF-8 JSON request (`{ "source": "...", "std": "r4.6", "fuel": 50000 }`).
///
/// # Returns
/// Pair `(WasmStatusCode, response_json)`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn showcase_run_json(req_json: &str) -> (WasmStatusCode, String) {
    let mut smap = SourceMap::new();
    let parsed_req = parse_json_object(req_json).and_then(|obj| {
        let source = require_string_field(&obj, "source")?;
        let filename = optional_filename(&obj, "<showcase.R>");
        let lang_version = parse_lang_version_field(&obj)?;
        let fuel = parse_fuel_field(&obj, DEFAULT_RUN_FUEL);
        smap.add_virtual_file(filename.clone(), source.clone())
            .map(|fid| (fid, filename, source, lang_version, fuel))
    });
    let (file_id, filename, source, lang_version, fuel) = match parsed_req {
        Ok(tup) => tup,
        Err(err) => return format_error_response_json(&err, &smap, "", &[]),
    };

    let mut sess = RSession::with_in_memory_io(Vec::new());
    sess.set_language_version(lang_version);
    let (stmts, srcfile_pin, top_srs) =
        match parse_and_lower_r_with_srcref(&mut sess.vm, file_id, &filename, &source) {
            Ok(res) => res,
            Err(err) => return format_error_response_json(&err, &smap, "", &[]),
        };
    sess.vm.gc_pinned_rvals.push(srcfile_pin);
    sess.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
        BTreeSet::new(),
        StepYieldRule::Continue,
        u64::MAX,
        0,
        fuel,
    ));

    let mut last_val = RVal::Null;
    for (stmt, sr) in stmts.iter().zip(top_srs.iter()) {
        match sess.eval_single_top_statement(stmt, Some(sr)) {
            Ok(Some(out)) => {
                last_val = out.value;
            }
            Ok(None) => {
                let stdout = sess.take_stdout();
                let cap = sess
                    .vm
                    .debugger
                    .step_probe
                    .as_ref()
                    .and_then(|p| p.captured.clone());
                let source_line = cap
                    .as_ref()
                    .and_then(|c| c.source_line)
                    .map_or(Value::Null, Value::from);
                let empty_stack: &[TracebackFrame] = &[];
                let call_stack = cap
                    .as_ref()
                    .map_or(empty_stack, |c| c.call_stack.as_slice())
                    .iter()
                    .map(traceback_frame_to_json)
                    .collect::<Vec<_>>();
                let global_bindings = sess
                    .vm
                    .summarize_env_bindings(Vm::GLOBAL_ENV)
                    .iter()
                    .map(binding_to_json)
                    .collect::<Vec<_>>();
                let payload = json!({
                    "ok": true,
                    "statusCode": WasmStatusCode::Ok.code(),
                    "std": lang_version.as_token(),
                    "fuelExhausted": true,
                    "sourceLine": source_line,
                    "stdout": stdout,
                    "value": format_rval_for_print(&last_val),
                    "cowCopies": sess.vm.cow_copies,
                    "globalBindings": global_bindings,
                    "callStack": call_stack,
                });
                return (WasmStatusCode::Ok, payload.to_string());
            }
            Err(err) => {
                let stdout = sess.take_stdout();
                let tb = sess.vm.debugger.last_traceback.clone();
                return format_error_response_json(&err, &smap, &stdout, &tb);
            }
        }
    }

    sess.vm.debugger.step_probe = None;
    let _ = sess.vm.drain_pending_finalizers();
    let stdout = sess.take_stdout();
    let globals: Vec<Value> = sess
        .vm
        .summarize_env_bindings(Vm::GLOBAL_ENV)
        .iter()
        .map(binding_to_json)
        .collect();
    let payload = json!({
        "ok": true,
        "statusCode": WasmStatusCode::Ok.code(),
        "std": lang_version.as_token(),
        "fuelExhausted": false,
        "stdout": stdout,
        "value": format_rval_for_print(&last_val),
        "cowCopies": sess.vm.cow_copies,
        "globalBindings": globals,
        "callStack": [],
    });
    (WasmStatusCode::Ok, payload.to_string())
}

impl WasmDebugSession {
    /// Creates and initializes a [`WasmDebugSession`], advancing to pause before ordinal `0`.
    ///
    /// # Arguments
    /// * `filename` - Display filename (`"script.R"` or `"<debug.R>"`).
    /// * `source` - UTF-8 R source text.
    /// * `lang_version` - Selected [`RLanguageVersion`].
    /// * `opt_level` - Optimization tier used for IR/assembly line correlations.
    /// * `breakpoints` - Initial 1-based line breakpoints.
    /// * `fuel` - Step fuel budget (`>= 1`).
    ///
    /// # Returns
    /// Initialized [`WasmDebugSession`] and initial incremental `stdout` delta.
    ///
    /// # Errors
    /// Propagates syntax, standard-version (`E1005`), or initialization errors.
    pub fn start_new(
        filename: String,
        source: &str,
        lang_version: RLanguageVersion,
        opt_level: OptLevel,
        breakpoints: BTreeSet<u32>,
        fuel: u64,
    ) -> RookResult<(Self, String)> {
        let mut smap = SourceMap::new();
        compile_showcase_pipeline(&filename, source, lang_version, opt_level, false, &mut smap)
            .and_then(|compiled| {
                let mut session = RSession::with_in_memory_io(Vec::new());
                session.set_language_version(lang_version);
                parse_and_lower_r_with_srcref(&mut session.vm, FileId::MIN, &filename, source).map(
                    |(stmts, srcfile_pin, top_srcrefs)| {
                        session.vm.gc_pinned_rvals.push(srcfile_pin);
                        let initial_cp = TopLevelCheckpoint {
                            top_stmt_idx: 0,
                            step_ordinal: 0,
                            vm_snapshot: session.vm.capture_periodic_checkpoint(),
                        };
                        Self {
                            filename,
                            session,
                            smap,
                            stmts,
                            top_srcrefs,
                            breakpoints,
                            line_correlations: compiled.line_correlations,
                            periodic_checkpoints: vec![initial_cp.clone()],
                            active_stmt_checkpoint: initial_cp,
                            paused: None,
                            completed: false,
                            total_executed_ordinals: 0,
                            last_value: RVal::Null,
                            prev_total_stdout: String::new(),
                        }
                    },
                )
            })
            .and_then(|mut dbg| {
                dbg.advance_from_active_checkpoint(StepYieldRule::StepInto, 0, fuel)
                    .map(|delta| (dbg, delta))
            })
    }

    /// Restores `self.active_stmt_checkpoint` and runs forward until `rule` pauses, fuel expires, or execution completes.
    ///
    /// # Arguments
    /// * `rule` - [`StepYieldRule`] controlling when the probe pauses.
    /// * `min_trigger_ordinal` - Minimum 0-based statement ordinal eligible to pause.
    /// * `fuel` - Statement/loop tick fuel budget (`>= 1`).
    ///
    /// # Returns
    /// Incremental UTF-8 `stdout` delta emitted since the previous step response.
    ///
    /// # Errors
    /// Propagates uncaught runtime [`RookError`]s thrown by the R program.
    fn advance_from_active_checkpoint(
        &mut self,
        rule: StepYieldRule,
        min_trigger_ordinal: u64,
        fuel: u64,
    ) -> RookResult<String> {
        self.session
            .vm
            .restore_periodic_checkpoint(&self.active_stmt_checkpoint.vm_snapshot);
        let start_idx = self.active_stmt_checkpoint.top_stmt_idx;
        let start_ord = self.active_stmt_checkpoint.step_ordinal;
        self.session.vm.debugger.step_probe = Some(NonBlockingStepProbe::new(
            self.breakpoints.clone(),
            rule,
            min_trigger_ordinal,
            start_ord,
            fuel,
        ));

        let total_stmts = self.stmts.len();
        for idx in start_idx..total_stmts {
            let stmt = self.stmts.get(idx).cloned().unwrap_or(RVal::Null);
            let top_sr = self.top_srcrefs.get(idx).cloned();
            if let Some(out) = self
                .session
                .eval_single_top_statement(&stmt, top_sr.as_ref())?
            {
                self.last_value = out.value;
                let next_idx = idx.saturating_add(1);
                if next_idx < total_stmts {
                    let next_ord = self
                        .session
                        .vm
                        .debugger
                        .step_probe
                        .as_ref()
                        .map_or(start_ord, |p| p.next_ordinal);
                    let cp = TopLevelCheckpoint {
                        top_stmt_idx: next_idx,
                        step_ordinal: next_ord,
                        vm_snapshot: self.session.vm.capture_periodic_checkpoint(),
                    };
                    if (next_idx & PERIODIC_SNAPSHOT_MASK) == 0
                        && self
                            .periodic_checkpoints
                            .last()
                            .is_none_or(|last| last.top_stmt_idx < next_idx)
                    {
                        self.periodic_checkpoints.push(cp.clone());
                    }
                    self.active_stmt_checkpoint = cp;
                }
            } else {
                self.paused = self
                    .session
                    .vm
                    .debugger
                    .step_probe
                    .as_mut()
                    .and_then(|p| p.captured.take());
                self.completed = false;
                self.session.vm.debugger.step_probe = None;
                let full_stdout = self.session.take_stdout();
                let delta = full_stdout
                    .strip_prefix(&self.prev_total_stdout)
                    .unwrap_or("")
                    .to_owned();
                self.prev_total_stdout = full_stdout;
                return Ok(delta);
            }
        }

        let end_ord = self
            .session
            .vm
            .debugger
            .step_probe
            .as_ref()
            .map_or(start_ord, |p| p.next_ordinal);
        self.session.vm.debugger.step_probe = None;
        let _ = self.session.vm.drain_pending_finalizers();
        self.paused = None;
        self.completed = true;
        self.total_executed_ordinals = end_ord;
        let full_stdout = self.session.take_stdout();
        let delta = full_stdout
            .strip_prefix(&self.prev_total_stdout)
            .unwrap_or("")
            .to_owned();
        self.prev_total_stdout = full_stdout;
        Ok(delta)
    }

    /// Applies a stepping or breakpoint-sync command to this active [`WasmDebugSession`].
    ///
    /// # Arguments
    /// * `cmd` - Decoded [`ShowcaseDebugCommand`] (excluding `Start` and `Dispose`).
    /// * `maybe_breakpoints` - Optional updated 1-based breakpoint set.
    /// * `fuel` - Statement/loop fuel budget (`>= 1`).
    ///
    /// # Returns
    /// Incremental UTF-8 `stdout` delta produced by the step.
    ///
    /// # Errors
    /// Propagates uncaught runtime [`RookError`]s thrown during evaluation.
    pub fn apply_step_command(
        &mut self,
        cmd: ShowcaseDebugCommand,
        maybe_breakpoints: Option<BTreeSet<u32>>,
        fuel: u64,
    ) -> RookResult<String> {
        let _ = maybe_breakpoints.map(|bps| {
            self.breakpoints = bps;
        });
        match cmd {
            ShowcaseDebugCommand::SyncBreakpoints
            | ShowcaseDebugCommand::Start
            | ShowcaseDebugCommand::Dispose => Ok(String::new()),
            ShowcaseDebugCommand::StepBack => {
                let current_ord = self
                    .paused
                    .as_ref()
                    .map_or(self.total_executed_ordinals, |p| p.step_ordinal);
                if current_ord == 0 {
                    return Ok(String::new());
                }
                let target_ordinal = current_ord.saturating_sub(1);
                let _ = self
                    .periodic_checkpoints
                    .iter()
                    .rfind(|cp| cp.step_ordinal <= target_ordinal)
                    .cloned()
                    .map(|chosen| {
                        self.active_stmt_checkpoint = chosen;
                    });
                self.completed = false;
                self.advance_from_active_checkpoint(
                    StepYieldRule::ReplayToOrdinal { target_ordinal },
                    target_ordinal,
                    fuel,
                )
            }
            ShowcaseDebugCommand::Continue
            | ShowcaseDebugCommand::StepInto
            | ShowcaseDebugCommand::StepOver
            | ShowcaseDebugCommand::StepOut => {
                if self.completed {
                    return Ok(String::new());
                }
                let (cur_ord, cur_call_depth, cur_loop_depth) = self
                    .paused
                    .as_ref()
                    .map_or((0, 0, 0), |p| (p.step_ordinal, p.call_depth, p.loop_depth));
                let rule = match cmd {
                    ShowcaseDebugCommand::StepInto => StepYieldRule::StepInto,
                    ShowcaseDebugCommand::StepOver => StepYieldRule::StepOver {
                        max_call_depth: cur_call_depth,
                    },
                    ShowcaseDebugCommand::StepOut => StepYieldRule::StepOut {
                        origin_call_depth: cur_call_depth,
                        target_loop_depth: (cur_loop_depth > 0)
                            .then(|| cur_loop_depth.saturating_sub(1)),
                    },
                    ShowcaseDebugCommand::Continue
                    | ShowcaseDebugCommand::Start
                    | ShowcaseDebugCommand::StepBack
                    | ShowcaseDebugCommand::SyncBreakpoints
                    | ShowcaseDebugCommand::Dispose => StepYieldRule::Continue,
                };
                self.advance_from_active_checkpoint(rule, cur_ord.saturating_add(1), fuel)
            }
        }
    }

    /// Serializes the current debugger session state and `stdout_delta` into a JSON response string.
    ///
    /// # Arguments
    /// * `session_id` -Typed [`WasmDebugSessionId`] handle.
    /// * `stdout_delta` - Incremental `stdout` emitted during this step.
    ///
    /// # Returns
    /// UTF-8 JSON response string.
    #[must_use]
    pub fn format_state_json(&self, session_id: WasmDebugSessionId, stdout_delta: &str) -> String {
        let (
            state_str,
            fuel_exhausted,
            step_ordinal,
            source_line_opt,
            source_file,
            frame_bindings,
            global_bindings,
            call_stack,
        ) = self.paused.as_ref().map_or_else(
            || {
                (
                    "completed",
                    false,
                    self.total_executed_ordinals,
                    None,
                    self.filename.clone(),
                    Vec::new(),
                    self.session
                        .vm
                        .summarize_env_bindings(Vm::GLOBAL_ENV)
                        .iter()
                        .map(binding_to_json)
                        .collect::<Vec<_>>(),
                    Vec::new(),
                )
            },
            |cap| {
                let is_fuel = cap.reason == StepYieldReason::FuelExhausted;
                let st_label = if is_fuel { "fuel_exhausted" } else { "paused" };
                let f_name = cap
                    .source_file
                    .as_deref()
                    .unwrap_or(&self.filename)
                    .to_owned();
                (
                    st_label,
                    is_fuel,
                    cap.step_ordinal,
                    cap.source_line,
                    f_name,
                    cap.frame_bindings
                        .iter()
                        .map(binding_to_json)
                        .collect::<Vec<_>>(),
                    cap.global_bindings
                        .iter()
                        .map(binding_to_json)
                        .collect::<Vec<_>>(),
                    cap.call_stack
                        .iter()
                        .map(traceback_frame_to_json)
                        .collect::<Vec<_>>(),
                )
            },
        );

        let highlight = source_line_opt.map_or(Value::Null, |ln| {
            let empty = ShowcaseLineCorrelation {
                source_line: ln,
                mlir_ranges: Vec::new(),
                llvm_ranges: Vec::new(),
                wat_ranges: Vec::new(),
                x86_64_asm_ranges: Vec::new(),
                aarch64_asm_ranges: Vec::new(),
            };
            correlation_to_json(self.line_correlations.get(&ln).unwrap_or(&empty))
        });

        let payload = json!({
            "ok": true,
            "statusCode": WasmStatusCode::Ok.code(),
            "sessionId": session_id.0.get(),
            "state": state_str,
            "completed": self.completed,
            "fuelExhausted": fuel_exhausted,
            "stepOrdinal": step_ordinal,
            "canStepBack": step_ordinal > 0,
            "sourceFile": source_file,
            "sourceLine": source_line_opt,
            "breakpoints": self.breakpoints.iter().copied().collect::<Vec<_>>(),
            "frameBindings": frame_bindings,
            "globalBindings": global_bindings,
            "callStack": call_stack,
            "stdoutDelta": stdout_delta,
            "stdoutTotal": self.prev_total_stdout,
            "lastValue": format_rval_for_print(&self.last_value),
            "cowCopies": self.session.vm.cow_copies,
            "highlight": highlight,
        });
        payload.to_string()
    }
}

/// Extracts a required `u32` `"sessionId"` property from `obj`.
///
/// # Arguments
/// * `obj` - Parsed JSON request object.
///
/// # Returns
/// Raw `u32` debug session handle.
///
/// # Errors
/// Returns [`RookError::WasmInvalidHandle`] (`E0907`) if `"sessionId"` is missing or out of `u32` range.
fn require_session_id_field(obj: &Map<String, Value>) -> RookResult<u32> {
    obj.get("sessionId")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .ok_or(RookError::WasmInvalidHandle {
            kind: "debug_session",
            raw_handle: 0,
            reason: "missing or invalid 'sessionId' integer field",
        })
}

/// Executes a `passglass_debug_json` command against the bridge's `debug_sessions` [`GenerationalArena`].
///
/// # Arguments
/// * `arena` - Generational arena storing active [`WasmDebugSession`] instances.
/// * `req_json` - UTF-8 JSON request payload.
///
/// # Returns
/// Pair `(WasmStatusCode, response_json)`.
pub fn showcase_debug_json(
    arena: &mut GenerationalArena<WasmDebugSession>,
    req_json: &str,
) -> (WasmStatusCode, String) {
    let empty_smap = SourceMap::new();
    let obj = match parse_json_object(req_json) {
        Ok(m) => m,
        Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
    };
    let cmd = match require_string_field(&obj, "command")
        .and_then(|s| ShowcaseDebugCommand::parse_token(&s))
    {
        Ok(c) => c,
        Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
    };

    match cmd {
        ShowcaseDebugCommand::Start => {
            let mut err_smap = SourceMap::new();
            let start_res = require_string_field(&obj, "source")
                .and_then(|source| {
                    let filename = optional_filename(&obj, "<debug.R>");
                    let _ = err_smap.add_virtual_file(filename.clone(), source.clone());
                    let lang_version = parse_lang_version_field(&obj)?;
                    let opt_level = parse_opt_level_field(&obj)?;
                    let breakpoints = parse_breakpoints_field(&obj);
                    let fuel = parse_fuel_field(&obj, DEFAULT_DEBUG_STEP_FUEL);
                    WasmDebugSession::start_new(
                        filename,
                        &source,
                        lang_version,
                        opt_level,
                        breakpoints,
                        fuel,
                    )
                })
                .and_then(|(dbg, delta)| {
                    arena.insert(dbg).map(|nz| (WasmDebugSessionId(nz), delta))
                });
            match start_res {
                Ok((sid, delta)) => {
                    let json_out = arena
                        .get(sid.0.get())
                        .map_or_default(|s| s.format_state_json(sid, &delta));
                    (WasmStatusCode::Ok, json_out)
                }
                Err(err) => format_error_response_json(&err, &err_smap, "", &[]),
            }
        }
        ShowcaseDebugCommand::Dispose => {
            let raw_id = match require_session_id_field(&obj) {
                Ok(id) => id,
                Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
            };
            match arena.remove(raw_id) {
                Ok(_) => (
                    WasmStatusCode::Ok,
                    json!({
                        "ok": true,
                        "statusCode": WasmStatusCode::Ok.code(),
                        "sessionId": raw_id,
                        "state": "disposed",
                    })
                    .to_string(),
                ),
                Err(err) => format_error_response_json(&err, &empty_smap, "", &[]),
            }
        }
        ShowcaseDebugCommand::Continue
        | ShowcaseDebugCommand::StepInto
        | ShowcaseDebugCommand::StepOver
        | ShowcaseDebugCommand::StepOut
        | ShowcaseDebugCommand::StepBack
        | ShowcaseDebugCommand::SyncBreakpoints => {
            let raw_id = match require_session_id_field(&obj) {
                Ok(id) => id,
                Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
            };
            let dbg_sess = match arena.get_mut(raw_id) {
                Ok(s) => s,
                Err(err) => return format_error_response_json(&err, &empty_smap, "", &[]),
            };
            let maybe_bps = obj
                .contains_key("breakpoints")
                .then(|| parse_breakpoints_field(&obj));
            let fuel = parse_fuel_field(&obj, DEFAULT_DEBUG_STEP_FUEL);
            match dbg_sess.apply_step_command(cmd, maybe_bps, fuel) {
                Ok(delta) => {
                    let sid = core::num::NonZeroU32::new(raw_id).map_or(
                        WasmDebugSessionId(core::num::NonZeroU32::MIN),
                        WasmDebugSessionId,
                    );
                    (WasmStatusCode::Ok, dbg_sess.format_state_json(sid, &delta))
                }
                Err(err) => {
                    let stdout = dbg_sess.session.take_stdout();
                    let tb = dbg_sess.session.vm.debugger.last_traceback.clone();
                    format_error_response_json(&err, &dbg_sess.smap, &stdout, &tb)
                }
            }
        }
    }
}
