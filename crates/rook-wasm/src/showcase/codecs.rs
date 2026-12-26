// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `Passglass*` request and response `serde` codecs (`rook-wasm::showcase::codecs`).

use super::{ShowcaseLineCorrelation, ShowcaseLintItem};
use crate::ffi::{WasmStatusCode, classify_error_status};
use rook_codegen::{OptLevel, OutputLineRange};
use rook_core::{BytePos, FileId, RLanguageVersion, Span};
use rook_error::{RookError, RookResult, SourceProvider, render_diagnostic};
use rook_eval::{DebugBindingSummary, debugger::TracebackFrame};
use rook_source::SourceMap;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Maximum permitted fuel budget per showcase invocation (`5,000,000` ticks).
pub(super) const MAX_SHOWCASE_FUEL: u64 = 5_000_000;

/// Untyped JSON integer (`0..=3`) or string (`"O0"`..`"O3"`) optimization tier accepted by Passglass requests.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum PassglassOptLevelInput {
    /// Numeric optimization tier (`0..=3`).
    Numeric(
        /// Unsigned numeric optimization level (`0..=3`).
        u64,
    ),
    /// String optimization tier (`"O0"`..`"O3"`).
    Text(
        /// String optimization token (`"O0"`..`"O3"`).
        String,
    ),
}

/// Single element inside a `breakpoints` request array (1-based line integer or ignored non-numeric token).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum PassglassBreakpointEntry {
    /// Candidate 1-based line number (`>= 1` retained; `0` ignored).
    Line(
        /// Raw 1-based line number candidate.
        u64,
    ),
    /// Non-integer token ignored for permissive UI breakpoint syncing.
    IgnoredText(
        /// Unparsed string entry skipped during breakpoint collection.
        String,
    ),
}

/// Strongly-typed JSON request payload for `passglass_compile_json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PassglassCompileRequest {
    /// Required UTF-8 R source text.
    pub source: String,
    /// Optional display filename (defaults to `"<showcase.R>"`).
    #[serde(default)]
    pub filename: Option<String>,
    /// Optional target language standard (`"r4.0"`..`"r4.6"`).
    #[serde(default)]
    pub std: Option<String>,
    /// Legacy alias for `std`.
    #[serde(default, rename = "langVersion")]
    pub lang_version: Option<String>,
    /// Optional optimization level (`0..=3` or `"O0"`..`"O3"`).
    #[serde(default, rename = "optLevel")]
    pub opt_level: Option<PassglassOptLevelInput>,
    /// Whether R 4.6 best-practice lints fail compilation (`false` by default).
    #[serde(default, rename = "strictR46")]
    pub strict_r46: bool,
}

/// Strongly-typed JSON request payload for `passglass_run_json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PassglassRunRequest {
    /// Required UTF-8 R source text.
    pub source: String,
    /// Optional display filename (defaults to `"<showcase.R>"`).
    #[serde(default)]
    pub filename: Option<String>,
    /// Optional target language standard (`"r4.0"`..`"r4.6"`).
    #[serde(default)]
    pub std: Option<String>,
    /// Legacy alias for `std`.
    #[serde(default, rename = "langVersion")]
    pub lang_version: Option<String>,
    /// Optional statement/loop tick fuel budget (`1..=5_000_000`).
    #[serde(default)]
    pub fuel: Option<u64>,
}

/// Strongly-typed JSON request payload for `passglass_debug_json`.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PassglassDebugRequest {
    /// Required step-debugger command token (e.g. `"Start"` or `"StepInto"`).
    pub command: String,
    /// UTF-8 R source text (required when `command == "Start"`).
    #[serde(default)]
    pub source: Option<String>,
    /// Optional display filename (defaults to `"<debug.R>"`).
    #[serde(default)]
    pub filename: Option<String>,
    /// Optional target language standard (`"r4.0"`..`"r4.6"`).
    #[serde(default)]
    pub std: Option<String>,
    /// Legacy alias for `std`.
    #[serde(default, rename = "langVersion")]
    pub lang_version: Option<String>,
    /// Optional optimization level (`0..=3` or `"O0"`..`"O3"`).
    #[serde(default, rename = "optLevel")]
    pub opt_level: Option<PassglassOptLevelInput>,
    /// Generational debug session handle (required for non-`Start` commands).
    #[serde(default, rename = "sessionId")]
    pub session_id: Option<u32>,
    /// Optional 1-based line breakpoint array.
    #[serde(default)]
    pub breakpoints: Option<Vec<PassglassBreakpointEntry>>,
    /// Optional statement/loop tick fuel budget.
    #[serde(default)]
    pub fuel: Option<u64>,
}

/// Inclusive 1-based line range serialized into Passglass JSON responses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassLineRange {
    /// Inclusive 1-based start line.
    pub start_line: u32,
    /// Inclusive 1-based end line.
    pub end_line: u32,
}

impl From<OutputLineRange> for PassglassLineRange {
    /// Converts an [`OutputLineRange`] into a [`PassglassLineRange`].
    ///
    /// # Arguments
    /// * `r` - Source codegen [`OutputLineRange`].
    ///
    /// # Returns
    /// Matching [`PassglassLineRange`].
    fn from(r: OutputLineRange) -> Self {
        Self {
            start_line: r.start_line,
            end_line: r.end_line,
        }
    }
}

/// Strongly-typed JSON correlation entry mapping one R source line to all IR and assembly line ranges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassglassCorrelationView {
    /// One-based R source line.
    #[serde(rename = "sourceLine")]
    pub source_line: u32,
    /// Primary `MLIR` range (`None` when unmapped).
    #[serde(rename = "mlirRange")]
    pub mlir_range: Option<PassglassLineRange>,
    /// Primary `LLVM IR` range.
    #[serde(rename = "llvmRange")]
    pub llvm_range: Option<PassglassLineRange>,
    /// Primary `WAT` range.
    #[serde(rename = "watRange")]
    pub wat_range: Option<PassglassLineRange>,
    /// Legacy alias for primary `x86_64` assembly range.
    #[serde(rename = "asmRange")]
    pub asm_range: Option<PassglassLineRange>,
    /// Primary `x86_64` assembly range.
    #[serde(rename = "x86_64AsmRange")]
    pub x86_64_asm_range: Option<PassglassLineRange>,
    /// Primary `AArch64` assembly range.
    #[serde(rename = "aarch64AsmRange")]
    pub aarch64_asm_range: Option<PassglassLineRange>,
    /// All correlated `MLIR` ranges.
    #[serde(rename = "mlirRanges")]
    pub mlir_ranges: Vec<PassglassLineRange>,
    /// All correlated `LLVM IR` ranges.
    #[serde(rename = "llvmRanges")]
    pub llvm_ranges: Vec<PassglassLineRange>,
    /// All correlated `WAT` ranges.
    #[serde(rename = "watRanges")]
    pub wat_ranges: Vec<PassglassLineRange>,
    /// All correlated `x86_64` assembly ranges.
    #[serde(rename = "x86_64AsmRanges")]
    pub x86_64_asm_ranges: Vec<PassglassLineRange>,
    /// All correlated `AArch64` assembly ranges.
    #[serde(rename = "aarch64AsmRanges")]
    pub aarch64_asm_ranges: Vec<PassglassLineRange>,
}

impl PassglassCorrelationView {
    /// Converts a [`ShowcaseLineCorrelation`] into its strongly-typed JSON view.
    ///
    /// # Arguments
    /// * `corr` - Source correlation record.
    ///
    /// # Returns
    /// Populated [`PassglassCorrelationView`].
    #[must_use]
    pub fn from_correlation(corr: &ShowcaseLineCorrelation) -> Self {
        let to_vec = |s: &[OutputLineRange]| -> Vec<PassglassLineRange> {
            s.iter().copied().map(PassglassLineRange::from).collect()
        };
        let mlir_ranges = to_vec(&corr.mlir_ranges);
        let llvm_ranges = to_vec(&corr.llvm_ranges);
        let wat_ranges = to_vec(&corr.wat_ranges);
        let x86_64_asm_ranges = to_vec(&corr.x86_64_asm_ranges);
        let aarch64_asm_ranges = to_vec(&corr.aarch64_asm_ranges);
        let x86_primary = x86_64_asm_ranges.first().copied();
        Self {
            source_line: corr.source_line,
            mlir_range: mlir_ranges.first().copied(),
            llvm_range: llvm_ranges.first().copied(),
            wat_range: wat_ranges.first().copied(),
            asm_range: x86_primary,
            x86_64_asm_range: x86_primary,
            aarch64_asm_range: aarch64_asm_ranges.first().copied(),
            mlir_ranges,
            llvm_ranges,
            wat_ranges,
            x86_64_asm_ranges,
            aarch64_asm_ranges,
        }
    }
}

/// Strongly-typed JSON representation of an R 4.6 best-practice lint advisory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassglassLintView {
    /// Canonical lint rule identifier.
    pub rule: String,
    /// One-based line number.
    pub line: u32,
    /// One-based column number.
    pub col: u32,
    /// Advisory message.
    pub message: String,
}

impl From<&ShowcaseLintItem> for PassglassLintView {
    /// Converts a [`ShowcaseLintItem`] into a [`PassglassLintView`].
    ///
    /// # Arguments
    /// * `item` - Source [`ShowcaseLintItem`].
    ///
    /// # Returns
    /// Populated [`PassglassLintView`].
    fn from(item: &ShowcaseLintItem) -> Self {
        Self {
            rule: item.rule.clone(),
            line: item.line,
            col: item.col,
            message: item.message.clone(),
        }
    }
}

/// Strongly-typed JSON view of an environment variable binding summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassBindingView {
    /// Bound variable name.
    pub name: String,
    /// R runtime type tag.
    pub type_tag: String,
    /// Logical element count.
    pub length: u64,
    /// Optional multi-dimensional extents.
    pub dims: Option<Vec<u64>>,
    /// Copy-On-Modify reference-count summary.
    pub cow_summary: String,
    /// Single-line formatted value preview.
    pub preview: String,
}

impl From<&DebugBindingSummary> for PassglassBindingView {
    /// Converts a [`DebugBindingSummary`] into a [`PassglassBindingView`].
    ///
    /// # Arguments
    /// * `b` - Source [`DebugBindingSummary`].
    ///
    /// # Returns
    /// Populated [`PassglassBindingView`].
    fn from(b: &DebugBindingSummary) -> Self {
        Self {
            name: b.name.clone(),
            type_tag: b.type_tag.clone(),
            length: b.length,
            dims: b.dims.clone(),
            cow_summary: b.cow_summary.clone(),
            preview: b.preview.clone(),
        }
    }
}

/// Strongly-typed JSON view of an R call-stack traceback frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassTracebackFrame {
    /// Joined multi-line call expression text.
    pub call: String,
    /// Individual call expression lines.
    pub call_lines: Vec<String>,
    /// Normalized `"file:line"` `srcref` label when available.
    pub srcref: Option<String>,
    /// Source filename extracted from `srcref`.
    pub file: Option<String>,
    /// One-based source line number extracted from `srcref`.
    pub line: Option<u32>,
}

/// Converts a [`TracebackFrame`] into a strongly-typed [`PassglassTracebackFrame`] with normalized `"file:line"` `srcref` coordinates.
///
/// # Arguments
/// * `frame` - Captured [`TracebackFrame`].
///
/// # Returns
/// Strongly-typed [`PassglassTracebackFrame`].
#[must_use]
pub fn traceback_frame_to_json(frame: &TracebackFrame) -> PassglassTracebackFrame {
    let (srcref, file, line) = frame
        .srcref_loc
        .as_deref()
        .map_or((None, None, None), |raw_loc| {
            raw_loc.rsplit_once('#').map_or_else(
                || (Some(raw_loc.to_owned()), None, None),
                |(script_path, ln_str)| {
                    let ln_num = ln_str.parse::<u32>().ok();
                    (
                        Some(format!("{script_path}:{ln_str}")),
                        Some(script_path.to_owned()),
                        ln_num,
                    )
                },
            )
        });
    PassglassTracebackFrame {
        call: frame.call_lines.join("\n"),
        call_lines: frame.call_lines.clone(),
        srcref,
        file,
        line,
    }
}

/// Strongly-typed JSON error response shared across `passglass_*_json` endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassErrorResponse {
    /// Always `false` on error payloads.
    pub ok: bool,
    /// Numeric [`WasmStatusCode`] discriminant.
    pub status_code: u32,
    /// Structured `DiagnosticCode` string (e.g. `"E0101"`).
    pub diagnostic_code: String,
    /// Primary error message.
    pub message: String,
    /// Full multi-span rendered diagnostic text.
    pub rendered: String,
    /// Optional 1-based primary diagnostic line.
    pub line: Option<u32>,
    /// Optional 1-based primary diagnostic column.
    pub col: Option<u32>,
    /// Partial `stdout` captured prior to failure.
    pub stdout: String,
    /// Captured R call-stack traceback frames.
    pub traceback: Vec<PassglassTracebackFrame>,
}

/// Strongly-typed JSON success response for `passglass_compile_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassglassCompileResponse {
    /// Always `true`.
    pub ok: bool,
    /// `0` (`WasmStatusCode::Ok`).
    #[serde(rename = "statusCode")]
    pub status_code: u32,
    /// Active R language version token (`"r4.0"`..`"r4.6"`).
    pub std: String,
    /// Active optimization tier (`"O0"`..`"O3"`).
    #[serde(rename = "optLevel")]
    pub opt_level: String,
    /// Canonical formatted R source.
    pub formatted: String,
    /// S-expression AST dump.
    pub ast: String,
    /// Static semantic summary text.
    pub sema: String,
    /// R 4.6 best-practice lints.
    pub lints: Vec<PassglassLintView>,
    /// Optimized HLRIR dump.
    pub hlrir: String,
    /// Bufferized RIR dump.
    pub rir: String,
    /// Correlated upstream MLIR dump.
    pub mlir: String,
    /// Correlated LLVM IR dump.
    #[serde(rename = "llvmIr")]
    pub llvm_ir: String,
    /// Correlated WebAssembly Text (`.wat`) dump.
    pub wat: String,
    /// Encoded `.wasm` binary byte length.
    #[serde(rename = "wasmSizeBytes")]
    pub wasm_size_bytes: usize,
    /// Pure-Rust `x86_64` assembly preview.
    #[serde(rename = "x86_64Asm")]
    pub x86_64_asm: String,
    /// Pure-Rust `AArch64` assembly preview.
    #[serde(rename = "aarch64Asm")]
    pub aarch64_asm: String,
    /// Per-line IR and native assembly correlation table.
    #[serde(rename = "lineCorrelations")]
    pub line_correlations: Vec<PassglassCorrelationView>,
}

/// Strongly-typed JSON success response for `passglass_run_json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassRunResponse {
    /// Always `true`.
    pub ok: bool,
    /// `0` (`WasmStatusCode::Ok`).
    pub status_code: u32,
    /// Active R language version token.
    pub std: String,
    /// `true` when halted early due to fuel exhaustion.
    pub fuel_exhausted: bool,
    /// Optional 1-based R source line where fuel expired.
    pub source_line: Option<u32>,
    /// Captured `stdout` output.
    pub stdout: String,
    /// Formatted final R expression value.
    pub value: String,
    /// Total Copy-On-Modify vector duplications observed.
    pub cow_copies: u64,
    /// Summarized `.GlobalEnv` bindings.
    pub global_bindings: Vec<PassglassBindingView>,
    /// Call-stack frames at pause (empty on normal completion).
    pub call_stack: Vec<PassglassTracebackFrame>,
}

/// Boolean execution status flags flattened into [`PassglassDebugStateResponse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassDebugStepFlags {
    /// `true` once all top-level statements have finished.
    pub completed: bool,
    /// `true` when the latest step stopped due to fuel exhaustion.
    pub fuel_exhausted: bool,
    /// Whether `StepBack` can rewind (`step_ordinal > 0`).
    pub can_step_back: bool,
}

/// Strongly-typed JSON state response for `passglass_debug_json` stepping commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassDebugStateResponse {
    /// Always `true`.
    pub ok: bool,
    /// `0` (`WasmStatusCode::Ok`).
    pub status_code: u32,
    /// Raw generational debug session ID.
    pub session_id: u32,
    /// Session state label (`"paused"`, `"fuel_exhausted"`, or `"completed"`).
    pub state: String,
    /// Flattened boolean status flags (`completed`, `fuelExhausted`, `canStepBack`).
    #[serde(flatten)]
    pub flags: PassglassDebugStepFlags,
    /// Current 0-based monotonic statement ordinal.
    pub step_ordinal: u64,
    /// Active virtual script filename.
    pub source_file: String,
    /// Current 1-based R source line (`None` when completed).
    pub source_line: Option<u32>,
    /// Sorted active 1-based line breakpoints.
    pub breakpoints: Vec<u32>,
    /// Summarized local call-frame bindings.
    pub frame_bindings: Vec<PassglassBindingView>,
    /// Summarized `.GlobalEnv` bindings.
    pub global_bindings: Vec<PassglassBindingView>,
    /// Active R call-stack frames.
    pub call_stack: Vec<PassglassTracebackFrame>,
    /// Incremental `stdout` emitted during this step.
    pub stdout_delta: String,
    /// Cumulative `stdout` emitted since session start.
    pub stdout_total: String,
    /// Formatted value of the most recent completed top-level statement.
    pub last_value: String,
    /// Total Copy-On-Modify vector duplications observed.
    pub cow_copies: u64,
    /// Correlated IR and native assembly ranges for `source_line`.
    pub highlight: Option<PassglassCorrelationView>,
}

/// Strongly-typed JSON response for `passglass_debug_json` `Dispose`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PassglassDebugDisposeResponse {
    /// Always `true`.
    pub ok: bool,
    /// `0` (`WasmStatusCode::Ok`).
    pub status_code: u32,
    /// Disposed session ID.
    pub session_id: u32,
    /// `"disposed"`.
    pub state: String,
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
    let (line, col) = err
        .labels()
        .first()
        .and_then(|lbl| smap.resolve_line(lbl.span.file(), lbl.span.start()))
        .map_or((None, None), |rl| {
            (Some(rl.line_col.line.raw()), Some(rl.line_col.column.raw()))
        });
    let payload = PassglassErrorResponse {
        ok: false,
        status_code: status.code(),
        diagnostic_code: err.code().as_str().to_owned(),
        message: err.to_string(),
        rendered,
        line,
        col,
        stdout: stdout.to_owned(),
        traceback: traceback.iter().map(traceback_frame_to_json).collect(),
    };
    let json_txt = serde_json::to_string(&payload).unwrap_or_default();
    (status, json_txt)
}

/// Builds a synthetic [`RookError::Sema`] request-validation error at `(FileId::MIN, 0)`.
///
/// # Arguments
/// * `msg` - Human-readable schema validation error message.
///
/// # Returns
/// [`RookError::Sema`] categorized as [`WasmStatusCode::SyntaxOrSemaError`].
pub(super) const fn request_schema_err(msg: String) -> RookError {
    RookError::Sema {
        message: msg,
        span: Span::point(FileId::MIN, BytePos::ZERO),
    }
}

/// Deserializes a JSON object request `T` while rejecting non-object JSON roots (`[...]`, primitives).
///
/// # Arguments
/// * `req_json` - Raw UTF-8 JSON request string.
///
/// # Returns
/// Deserialized request struct `T`.
///
/// # Errors
/// Returns [`RookError::Sema`] if `req_json` is not a JSON object or violates `T`'s schema.
pub(super) fn decode_json_object_req<T: DeserializeOwned>(req_json: &str) -> RookResult<T> {
    if !req_json.trim_start().starts_with('{') {
        return Err(request_schema_err(
            "expected JSON object request payload".to_owned(),
        ));
    }
    serde_json::from_str::<T>(req_json)
        .map_err(|err| request_schema_err(format!("invalid showcase JSON payload: {err}")))
}

/// Resolves an optional `filename` property, falling back to `default_name` when absent or blank.
///
/// # Arguments
/// * `raw` - Optional request `filename`.
/// * `default_name` - Fallback display filename.
///
/// # Returns
/// Trimmed non-empty filename string.
pub(super) fn resolve_filename(raw: Option<&str>, default_name: &str) -> String {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(default_name)
        .to_owned()
}

/// Resolves optional `std` / `langVersion` request tokens into [`RLanguageVersion`] (default `R4_6`).
///
/// # Arguments
/// * `std_tok` - Primary `"std"` token.
/// * `lang_tok` - Fallback `"langVersion"` token.
///
/// # Returns
/// Validated [`RLanguageVersion`].
///
/// # Errors
/// Returns [`RookError::UnsupportedTargetSpec`] if the token is unrecognized.
pub(super) fn resolve_lang_version(
    std_tok: Option<&str>,
    lang_tok: Option<&str>,
) -> RookResult<RLanguageVersion> {
    std_tok
        .or(lang_tok)
        .map_or(Ok(RLanguageVersion::R4_6), RLanguageVersion::from_token)
}

/// Resolves an optional [`PassglassOptLevelInput`] into [`OptLevel`] (default `O2`).
///
/// # Arguments
/// * `input` - Optional numeric or string optimization tier.
///
/// # Returns
/// Validated [`OptLevel`].
///
/// # Errors
/// Returns [`RookError::Sema`] on out-of-range numbers or unknown strings.
pub(super) fn resolve_opt_level(input: Option<&PassglassOptLevelInput>) -> RookResult<OptLevel> {
    match input {
        None => Ok(OptLevel::O2),
        Some(PassglassOptLevelInput::Numeric(num)) => match *num {
            0 => Ok(OptLevel::O0),
            1 => Ok(OptLevel::O1),
            2 => Ok(OptLevel::O2),
            3 => Ok(OptLevel::O3),
            other => Err(request_schema_err(format!(
                "invalid numeric optLevel '{other}'; expected 0..=3"
            ))),
        },
        Some(PassglassOptLevelInput::Text(tok)) => match tok.trim() {
            "0" | "O0" | "o0" => Ok(OptLevel::O0),
            "1" | "O1" | "o1" => Ok(OptLevel::O1),
            "2" | "O2" | "o2" => Ok(OptLevel::O2),
            "3" | "O3" | "o3" => Ok(OptLevel::O3),
            other => Err(request_schema_err(format!(
                "invalid string optLevel '{other}'; expected 'O0'..'O3'"
            ))),
        },
    }
}

/// Clamps an optional fuel budget into `1..=MAX_SHOWCASE_FUEL`.
///
/// # Arguments
/// * `raw` - Optional requested fuel ticks.
/// * `default_fuel` - Default tick count when `raw` is `None`.
///
/// # Returns
/// Clamped positive fuel budget.
pub(super) fn resolve_fuel(raw: Option<u64>, default_fuel: u64) -> u64 {
    raw.unwrap_or(default_fuel).clamp(1, MAX_SHOWCASE_FUEL)
}

/// Collects valid 1-based (`>= 1`) line numbers from a slice of [`PassglassBreakpointEntry`] items.
///
/// # Arguments
/// * `entries` - Decoded breakpoint entries.
///
/// # Returns
/// Sorted [`BTreeSet<u32>`] of 1-based breakpoint line numbers.
pub(super) fn collect_breakpoints(entries: &[PassglassBreakpointEntry]) -> BTreeSet<u32> {
    let mut set = BTreeSet::new();
    for entry in entries {
        if let PassglassBreakpointEntry::Line(raw_ln) = entry
            && let Ok(ln) = u32::try_from(*raw_ln)
            && ln >= 1
        {
            let _ = set.insert(ln);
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
pub(super) const fn opt_level_str(opt: OptLevel) -> &'static str {
    match opt {
        OptLevel::O0 => "O0",
        OptLevel::O1 => "O1",
        OptLevel::O2 => "O2",
        OptLevel::O3 => "O3",
    }
}
