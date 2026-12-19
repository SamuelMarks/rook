// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unified workspace error core (`rook-error`).
//!
//! In compliance with Rook's strict architectural mandate, the entire workspace uses
//! **one** unified error enum [`RookError`] powered by `derive_more` (`Display`, `Error`,
//! `From`), completely eliminating `anyhow`, `thiserror`, `eyre`, and trait-object errors.

#![debugger_visualizer(natvis_file = "../../../share/natvis/rook.natvis")]

/// Stable diagnostic error codes (`E0001`..).
pub mod code;
/// Chronologically ordered R 4.0–4.6 language standard selector (`RLanguageVersion`).
pub mod r_version;
/// Multi-span pure-Rust diagnostic snippet rendering.
pub mod render;
/// Source coordinate and span primitives shared across all crates.
pub mod span_types;

pub use code::DiagnosticCode;
pub use r_version::RLanguageVersion;
pub use render::{
    EmptySourceProvider, ResolvedLine, SourceProvider, render_diagnostic, render_span_label,
};
pub use span_types::{BytePos, ColumnNumber, FileId, LineCol, LineNumber, Span, SpanLabel};

use derive_more::{Display, Error, From};
use std::path::PathBuf;

/// Canonical result alias used across every crate, tool, and test in the `rook` workspace.
pub type RookResult<T> = core::result::Result<T, RookError>;

/// Strongly-typed host I/O error payload carrying optional filesystem path provenance.
#[derive(Debug, Display, Error)]
#[display("I/O error{}: {source}", Self::fmt_optional_path(path.as_ref()))]
pub struct IoFailure {
    /// Optional filesystem path involved in the failed I/O operation.
    pub path: Option<PathBuf>,
    /// Underlying standard library I/O error.
    #[error(source)]
    pub source: std::io::Error,
}

impl IoFailure {
    /// Formats an optional path suffix for [`IoFailure`] display messages.
    ///
    /// # Arguments
    /// * `path` - Optional filesystem path reference.
    ///
    /// # Returns
    /// Formatted `" ('<path>')"` string when `Some`, or empty string when `None`.
    fn fmt_optional_path(path: Option<&PathBuf>) -> String {
        path.map_or_else(String::new, |p| format!(" ('{}')", p.display()))
    }
}

/// Single unified error enum covering every compiler, runtime, and tooling layer in `rook`.
#[derive(Debug, Display, Error, From)]
pub enum RookError {
    /// Span construction failed because `start > end`.
    #[display("invalid span bounds in {file}: start {start} exceeds end {end}")]
    InvalidSpanBounds {
        /// File where the invalid span was requested.
        file: FileId,
        /// Requested starting offset.
        start: BytePos,
        /// Requested ending offset (`< start`).
        end: BytePos,
    },

    /// Attempted to combine two spans originating from different source files.
    #[display("cannot merge spans from distinct files ({left} vs {right})")]
    SpanFileMismatch {
        /// File of the left-hand span.
        left: FileId,
        /// File of the right-hand span.
        right: FileId,
    },

    /// Byte offset exceeded the length of the target source file.
    #[display("byte offset {offset} is out of bounds for {file} (len {len})")]
    SourceOffsetOutOfBounds {
        /// File whose bounds were exceeded.
        file: FileId,
        /// Out-of-range byte offset.
        offset: BytePos,
        /// Actual byte length of the file.
        len: u32,
    },

    /// Byte offset fell in the middle of a multi-byte UTF-8 code point.
    #[display("byte offset {offset} in {file} does not lie on a UTF-8 character boundary")]
    SourceNotCharBoundary {
        /// File containing the multi-byte character.
        file: FileId,
        /// Non-boundary byte offset.
        offset: BytePos,
    },

    /// Source file byte size exceeded the configured `u32` or `SourceMap` limit.
    #[display(
        "source file '{name}' ({size} bytes) exceeds maximum allowed size ({max_bytes} bytes)"
    )]
    SourceFileTooLarge {
        /// Logical name or path of the oversized file.
        name: String,
        /// Observed size in bytes.
        size: usize,
        /// Configured maximum size in bytes.
        max_bytes: u32,
    },

    /// Source map reached its configured file count capacity.
    #[display("source map capacity of {max_files} files exceeded while adding '{name}'")]
    SourceMapCapacityExceeded {
        /// Name of the file that could not be inserted.
        name: String,
        /// Configured maximum number of files.
        max_files: u32,
    },

    /// Queried a [`FileId`] that is not registered in the [`SourceProvider`].
    #[display("unknown source file identifier {file}")]
    UnknownFileId {
        /// Unregistered file identifier.
        file: FileId,
    },

    /// Queried a raw symbol identifier that does not exist in the interner.
    #[display("unknown interned symbol identifier #{raw_id}")]
    UnknownSymbolId {
        /// Raw 1-based symbol identifier that was not found.
        raw_id: u32,
    },

    /// Symbol interner reached its configured maximum symbol count.
    #[display("symbol interner capacity of {max_symbols} symbols exceeded")]
    SymbolTableCapacityExceeded {
        /// Configured maximum symbol count.
        max_symbols: u32,
    },

    /// Underlying filesystem or stream I/O error with optional path context.
    #[display("{_0}")]
    #[from]
    Io(
        /// Wrapped I/O error payload.
        IoFailure,
    ),

    /// Lexer encountered an unexpected or invalid character sequence.
    #[display("unexpected character '{ch}'")]
    LexerUnexpectedCharacter {
        /// Offending character or byte description.
        ch: char,
        /// Location of the offending character.
        span: Span,
    },

    /// Lexer reached end-of-file before a delimited string or identifier closed.
    #[display("unterminated {kind}")]
    LexerUnterminatedLiteral {
        /// Description of the unterminated construct (e.g., `"raw string"`).
        kind: &'static str,
        /// Opening delimiter span.
        span: Span,
    },

    /// Lexer encountered a malformed numeric or escape sequence literal.
    #[display("malformed literal: {reason}")]
    LexerMalformedLiteral {
        /// Detailed explanation of why the literal is invalid.
        reason: String,
        /// Span of the malformed token.
        span: Span,
    },

    /// Parser encountered an unexpected token in the token stream.
    #[display("unexpected token {found}, expected {expected}")]
    ParserUnexpectedToken {
        /// Description of the token found.
        found: String,
        /// Description of the expected grammar construct.
        expected: String,
        /// Span of the unexpected token.
        span: Span,
    },

    /// Parser detected an unclosed or mismatched delimiter pair.
    #[display("mismatched delimiter: expected '{expected}' to close '{opening}'")]
    ParserMismatchedDelimiter {
        /// Opening delimiter symbol.
        opening: char,
        /// Span where the opening delimiter appeared.
        open_span: Span,
        /// Expected closing delimiter symbol.
        expected: char,
        /// Span where the mismatch or EOF occurred.
        close_span: Span,
    },

    /// Parser rejected an invalid left-hand side target in an assignment expression.
    #[display("invalid assignment target: {reason}")]
    ParserInvalidAssignmentTarget {
        /// Explanation of why the target cannot be assigned to.
        reason: &'static str,
        /// Span of the invalid LHS expression.
        span: Span,
    },

    /// Flang-style round-trip unparsing produced a non-equivalent AST.
    #[display("unparser round-trip mismatch: {detail}")]
    UnparserRoundTripMismatch {
        /// Structural difference summary.
        detail: String,
        /// Span in the original source where divergence occurred.
        span: Span,
    },

    /// Static semantic analysis error (`rook-sema`).
    #[display("semantic error: {message}")]
    Sema {
        /// Human-readable semantic diagnostic message.
        message: String,
        /// Primary source span.
        span: Span,
    },

    /// Intermediate representation (`HLRIR` / `RIR`) verification or parse failure.
    #[display("{stage} IR error: {message}")]
    Ir {
        /// IR stage name (`"HLRIR"` or `"RIR"`).
        stage: &'static str,
        /// Detailed verification or parse failure message.
        message: String,
        /// Optional originating source span.
        span: Option<Span>,
    },

    /// MLIR or LLVM backend / JIT compilation failure (`rook-codegen`).
    #[display("codegen error: {message}")]
    Codegen {
        /// Backend failure description.
        message: String,
    },

    /// Pre-lowered AOT binary program bundle failed magic, version, tag, or checksum validation.
    #[display("corrupt AOT bundle: {reason}")]
    AotBundleCorrupt {
        /// Detailed explanation of why bundle deserialization failed.
        reason: String,
    },

    /// Native `@rook_fn_*` kernel descriptor failed ABI signature or symbol validation.
    #[display("native kernel ABI mismatch for '{symbol}': {reason}")]
    NativeKernelAbi {
        /// Kernel symbol name.
        symbol: String,
        /// Detailed ABI mismatch explanation.
        reason: String,
    },

    /// Runtime evaluation condition / error (`rook-rt`).
    #[display("runtime error: {message}")]
    Runtime {
        /// R runtime error message.
        message: String,
        /// Optional call-site span.
        span: Option<Span>,
    },

    /// Evaluation nested beyond the configured maximum R expression / closure recursion limit.
    #[display("evaluation nested too deeply: infinite recursion / options(expressions={limit})?")]
    RecursionDepthExceeded {
        /// Configured maximum call-frame depth limit that was exceeded.
        limit: u32,
        /// Optional call-site span where recursion overflowed.
        span: Option<Span>,
    },

    /// Vendor or clean-room `LAPACK` routine reported an invalid parameter or numerical failure.
    #[display("LAPACK routine '{routine}' failed (info = {info}): {detail}")]
    LapackBackend {
        /// `LAPACK` routine name (e.g., `"dgesv"`, `"dgeqrf"`, `"dpotrf"`, `"dsyevd"`, `"dgesdd"`).
        routine: &'static str,
        /// Standard Fortran `INFO` status code (`< 0` illegal arg, `> 0` singular / non-convergent).
        info: i32,
        /// Human-readable numerical failure description matching R's `solve` / `chol` / `svd` messages.
        detail: String,
    },

    /// Workspace quality gate violation (`rook-doc-check`, `rook-cov-check`, `rook-quality`).
    #[display("quality gate [{tool}] failed: {message}")]
    ToolQualityGate {
        /// Name of the quality tool reporting the violation.
        tool: &'static str,
        /// Detailed list or description of violations.
        message: String,
    },

    /// `rook-lit` directive syntax error inside a test file.
    #[display("lit directive error in '{}' at line {line}: {message}", path.display())]
    LitDirective {
        /// Path of the malformed test file.
        path: PathBuf,
        /// One-based line number of the invalid directive.
        line: u32,
        /// Reason the directive was rejected.
        message: String,
    },

    /// `rook-lit` command execution or `FileCheck` assertion failure.
    #[display("lit check failed in '{}': {message}", path.display())]
    LitCheckFailure {
        /// Path of the failing test file.
        path: PathBuf,
        /// Detailed diff or failure explanation.
        message: String,
    },

    /// Invalid command-line flag, missing binary, or missing Markdown marker in `rook-bench`.
    #[display("benchmark CLI error: {message}")]
    BenchmarkCliUsage {
        /// Detailed usage or configuration error explanation.
        message: String,
    },

    /// Malformed `hyperfine` JSON export or out-of-range timing/RSS token.
    #[display("benchmark JSON parse error in '{context}': {message}")]
    BenchmarkJsonParse {
        /// JSON file path or logical field context.
        context: String,
        /// Reason parsing failed.
        message: String,
    },

    /// External subprocess invoked during benchmarking exited with a non-zero status.
    #[display(
        "benchmark subprocess '{}' exited with status {exit_code}: {stderr}",
        binary.display()
    )]
    BenchmarkProcessFailed {
        /// Executable path that failed.
        binary: PathBuf,
        /// Observed non-zero exit code (`-1` if terminated by signal).
        exit_code: i32,
        /// Captured UTF-8 standard error summary.
        stderr: String,
    },

    /// Official GNU R compiler calibration or differential `stdout` parity check failed.
    #[display("benchmark parity mismatch for '{}': {details}", workload_path.display())]
    BenchmarkParityMismatch {
        /// Workload or compiler path where divergence was detected.
        workload_path: PathBuf,
        /// Detailed mismatch report comparing official R, `rook -O2`, and `rook -O3`.
        details: String,
    },

    /// Neither LLVM (`clang` / `clang-cl`) nor Visual Studio `cl.exe` / `link.exe` could be located.
    #[display("Windows MSVC/LLVM toolchain not found (searched: {searched_locations}): {reason}")]
    MsvcToolchainNotFound {
        /// Summary of candidate directories, `vswhere.exe`, and `PATH` locations probed.
        searched_locations: String,
        /// Detailed reason why resolution failed.
        reason: String,
    },

    /// Visual Studio MSVC or Windows 10/11 SDK installation is missing required headers or libraries.
    #[display("incomplete Windows SDK / MSVC installation ({component}): {detail}")]
    WindowsSdkIncomplete {
        /// Missing component name (e.g., `"VC\\Tools\\MSVC"`, `"ucrt"`, or `"um"`).
        component: &'static str,
        /// Detailed path or version explanation.
        detail: String,
    },

    /// Unrecognized `--target`, `--target-cpu`, or `--msvc-crt` specification supplied to CLI/codegen.
    #[display("unsupported {flag} value '{value}' (expected one of: {supported})")]
    UnsupportedTargetSpec {
        /// CLI flag or configuration field name (`"--target"`, `"--target-cpu"`, or `"--msvc-crt"`).
        flag: &'static str,
        /// Invalid user-supplied specification value.
        value: String,
        /// Comma-separated list of supported canonical values.
        supported: &'static str,
    },

    /// PE/COFF linker (`lld-link.exe` or `link.exe`) exited with a non-zero status code.
    #[display(
        "PE/COFF linker '{}' failed with exit status {exit_code}: {stderr}",
        linker.display()
    )]
    PeLinkerFailed {
        /// Linker executable path (`lld-link.exe` or `link.exe`).
        linker: PathBuf,
        /// Observed non-zero exit code.
        exit_code: i32,
        /// Captured standard error / `LNKxxxx` diagnostic text.
        stderr: String,
    },

    /// Multi-stage LLVM PGO instrumentation, training corpus execution, or `llvm-profdata` merge failed.
    #[display("PGO workflow stage '{stage}' failed: {detail}")]
    PgoWorkflowFailed {
        /// PGO pipeline stage (`"llvm-profdata-discovery"`, `"train"`, or `"merge"`).
        stage: &'static str,
        /// Detailed failure message.
        detail: String,
    },

    /// Required WebAssembly C/LLVM linker toolchain (`wasi-sdk`, `clang`, or `wasm-ld`) could not be found.
    #[display("WebAssembly toolchain not found (searched: {searched_locations}): {reason}")]
    WasmToolchainNotFound {
        /// Summary of environment variables (`WASI_SDK_PATH`, `ROOK_CLANG`) and `PATH` directories searched.
        searched_locations: String,
        /// Detailed explanation of why discovery failed.
        reason: String,
    },

    /// Configured `WASI` SDK sysroot layout is missing required headers, `libc`, or `crt1` startup objects.
    #[display("incomplete WASI SDK sysroot ({component}): {detail}")]
    WasiSdkIncomplete {
        /// Missing sysroot component (e.g., `"share/wasi-sysroot/lib"`, `"crt1-command.o"`).
        component: &'static str,
        /// Detailed filesystem path or version diagnostic.
        detail: String,
    },

    /// WebAssembly linker (`wasm-ld` or `clang --target=wasm32-*`) exited with a non-zero status code.
    #[display(
        "WebAssembly linker '{}' failed with exit status {exit_code}: {stderr}",
        linker.display()
    )]
    WasmLinkerFailed {
        /// Linker executable path (`wasm-ld` or `clang`).
        linker: PathBuf,
        /// Observed non-zero exit code.
        exit_code: i32,
        /// Captured standard error diagnostic text.
        stderr: String,
    },

    /// Binaryen `wasm-opt` post-link superoptimizer or `--validate` pass exited with a non-zero status code.
    #[display(
        "Binaryen wasm-opt '{}' failed with exit status {exit_code}: {stderr}",
        binary.display()
    )]
    WasmOptFailed {
        /// `wasm-opt` executable path.
        binary: PathBuf,
        /// Observed non-zero exit code.
        exit_code: i32,
        /// Captured standard error diagnostic text.
        stderr: String,
    },

    /// Pure-Rust WebAssembly binary/text encoder or structural validator rejected an invalid module.
    #[display("invalid WebAssembly module ({section}): {reason}")]
    WasmModuleInvalid {
        /// Logical WebAssembly section or phase (`"header"`, `"type"`, `"code"`, `"stack"`).
        section: &'static str,
        /// Detailed structural validation failure message.
        reason: String,
    },

    /// Requested vector or linear-memory allocation exceeded WebAssembly address-space or page limits.
    #[display(
        "WebAssembly memory limit exceeded: requested {requested_bytes} bytes (limit {max_bytes} bytes)"
    )]
    WasmMemoryLimitExceeded {
        /// Requested byte count.
        requested_bytes: u64,
        /// Configured or architectural maximum byte count (`<= 4 GiB` on `wasm32`).
        max_bytes: u64,
    },

    /// Host caller passed a zero, out-of-range, or generation-mismatched handle across the WASM ABI.
    #[display("invalid WebAssembly {kind} handle #{raw_handle}: {reason}")]
    WasmInvalidHandle {
        /// Handle domain (`"session"`, `"buffer"`, or `"value"`).
        kind: &'static str,
        /// Raw 32-bit handle word supplied by the caller.
        raw_handle: u32,
        /// Reason the handle was rejected.
        reason: &'static str,
    },

    /// Operation requiring host OS subprocesses or dynamic library loading was invoked on freestanding WASM.
    #[display("unsupported operation '{operation}' in freestanding WebAssembly guest: {detail}")]
    WasmUnsupportedOperation {
        /// Logical operation name (e.g., `"spawn_external_linker"`, `"dlopen"`).
        operation: &'static str,
        /// Actionable explanation or pure-Rust alternative.
        detail: String,
    },

    /// External WebAssembly runtime (`wasmtime` or `NodeJS` V8) exited with an error during execution.
    #[display(
        "WebAssembly runtime '{}' failed with exit status {exit_code}: {stderr}",
        runtime.display()
    )]
    WasmRuntimeExecFailed {
        /// Runtime binary path (`wasmtime` or `node`).
        runtime: PathBuf,
        /// Observed non-zero exit status.
        exit_code: i32,
        /// Captured runtime trap or stderr message.
        stderr: String,
    },

    /// `WIT` component model contract or `TypeScript`/`JSDoc` host SDK verification failed.
    #[display("WIT / WebAssembly SDK contract violation in '{artifact}': {message}")]
    WitContractViolation {
        /// Path or logical artifact identifier (`"share/wit/rook.wit"`, `"share/wasm/rook.d.ts"`).
        artifact: String,
        /// Detailed violation summary.
        message: String,
    },

    /// R 4.3-4.6 native pipe (`|>`) RHS extraction chain was malformed.
    #[display("invalid R 4.6 pipe extraction chain: {reason}")]
    PipeExtractionInvalid {
        /// Explanation of why the RHS extraction chain is invalid.
        reason: String,
        /// Primary source span on the offending pipe RHS.
        span: Span,
    },

    /// Static or runtime `declare(...)` constraint was violated.
    #[display("declare() constraint violation on '{target}': {detail}")]
    DeclareConstraintMismatch {
        /// Bound symbol or declaration clause name.
        target: String,
        /// Detailed mismatch between declared and observed type/shape/`no_na` property.
        detail: String,
        /// Optional source span of the declaration or call site.
        span: Option<Span>,
    },

    /// R 4.6 best-practice static analyzer (`rook check --strict-r46`) flagged an anti-pattern.
    #[display("R 4.6 best-practice violation [{rule}]: {message}")]
    StrictR46AntiPattern {
        /// Canonical R 4.6 lint rule identifier.
        rule: &'static str,
        /// Actionable explanation of the detected anti-pattern.
        message: String,
        /// Primary source span of the offending construct.
        span: Span,
    },

    /// `Tailcall(FUN, ...)` was invoked with a non-callable target.
    #[display("Tailcall() target is not a function (got '{actual_type}')")]
    TailcallNonCallable {
        /// Observed R `typeof(FUN)` string.
        actual_type: String,
        /// Optional call-site span.
        span: Option<Span>,
    },

    /// Language syntax or base library feature requires a newer R 4.x target standard than selected.
    #[display("[E1005] {feature} requires {required}, but target standard is {selected}")]
    FeatureRequiresNewerRVersion {
        /// Human-readable description of the gated feature (e.g., `"native pipe operator '|>'"`).
        feature: &'static str,
        /// Minimum [`RLanguageVersion`] that introduced `feature`.
        required: RLanguageVersion,
        /// User-selected target [`RLanguageVersion`].
        selected: RLanguageVersion,
        /// Primary source span of the gated syntax or call.
        span: Span,
    },

    /// `data.frame` columns had incompatible row lengths (`!= 1` and `!= expected_rows`).
    #[display(
        "arguments imply differing number of rows: expected {expected_rows}, column '{column}' has {actual_rows}"
    )]
    DataFrameRowLengthMismatch {
        /// Target row count established by preceding columns.
        expected_rows: usize,
        /// Name or index label of the mismatched column.
        column: String,
        /// Observed length of `column`.
        actual_rows: usize,
    },

    /// `Date`, `POSIXct`, or `POSIXlt` string failed calendar/format parsing.
    #[display("character string '{input}' is not in a standard unambiguous {domain} format")]
    TemporalParseInvalid {
        /// Temporal class domain (`"Date"`, `"POSIXct"`, or `"POSIXlt"`).
        domain: &'static str,
        /// Unparseable input string.
        input: String,
    },

    /// Character encoding validation or `iconv` transcoding failed.
    #[display("encoding conversion from '{from_enc}' to '{to_enc}' failed: {detail}")]
    EncodingConversionFailed {
        /// Source encoding label.
        from_enc: String,
        /// Target encoding label.
        to_enc: String,
        /// Byte offset or transcoding failure description.
        detail: String,
    },

    /// Regular expression pattern failed syntax compilation or runtime limits.
    #[display("invalid {engine} regular expression '{pattern}': {reason}")]
    RegexPatternInvalid {
        /// Active regex engine (`"fixed"`, `"POSIX-ERE"`, or `"PCRE"`).
        engine: &'static str,
        /// Offending pattern string.
        pattern: String,
        /// Detailed parser error message.
        reason: String,
    },

    /// `.Random.seed` or `RNGkind` configuration was malformed.
    #[display(".Random.seed / RNG state invalid: {reason}")]
    InvalidRngSeedState {
        /// Detailed validation failure reason.
        reason: String,
    },

    /// Probability distribution parameter or evaluation point violated domain constraints.
    #[display("distribution '{distribution}' domain error: {detail}")]
    DistributionDomainError {
        /// Distribution family name (e.g., `"norm"`, `"binom"`, `"gamma"`).
        distribution: &'static str,
        /// Parameter constraint violation detail.
        detail: String,
    },

    /// Numerical optimizer, root-finder, or quadrature routine failed to converge.
    #[display(
        "numerical routine '{method}' failed to converge after {iterations} iterations: {detail}"
    )]
    OptimizerNonConvergence {
        /// Numerical routine name (`"uniroot"`, `"integrate"`, `"optim:BFGS"`, etc.).
        method: &'static str,
        /// Number of iterations or subdivisions attempted.
        iterations: u32,
        /// Residual or bracket diagnostic summary.
        detail: String,
    },

    /// Statistical model matrix was singular or rank-deficient when full rank was required.
    #[display("singular model matrix in '{model}' (rank {rank} < {columns} columns)")]
    SingularModelMatrix {
        /// Model routine (`"lm.fit"`, `"glm.fit"`, etc.).
        model: &'static str,
        /// Detected numerical rank.
        rank: usize,
        /// Total design matrix column count.
        columns: usize,
    },

    /// Referenced `ConnectionId` was closed, stale, or never opened.
    #[display("invalid or closed connection #{raw_handle}: {reason}")]
    ConnectionClosedOrInvalid {
        /// Raw connection handle identifier.
        raw_handle: u32,
        /// Explanation (`"closed"`, `"generation mismatch"`, `"unregistered"`).
        reason: &'static str,
    },

    /// Stream operation violated the connection's read/write/seek capabilities.
    #[display("cannot perform '{operation}' on connection opened with mode '{mode}'")]
    ConnectionModeViolation {
        /// Attempted operation (`"read"`, `"write"`, `"seek"`).
        operation: &'static str,
        /// Active connection mode string (`"r"`, `"w"`, `"rb"`, etc.).
        mode: String,
    },

    /// Delimited CSV/TSV parser encountered an unterminated quote or mismatched column count.
    #[display("CSV parse error at line {line}: {detail}")]
    CsvMalformedRecord {
        /// One-based physical or logical record line number.
        line: u64,
        /// Detailed syntax or column-count diagnostic.
        detail: String,
    },

    /// RDS / RData binary or ASCII serialized stream failed structural decoding.
    #[display("corrupt RDS stream at byte offset {offset}: {reason}")]
    RdsFormatCorrupt {
        /// Zero-based stream byte offset where corruption was detected.
        offset: u64,
        /// Detailed tag, length, or checksum failure message.
        reason: String,
    },

    /// RDS stream carried an unsupported format version number.
    #[display("unsupported RDS format version {version} (supported: 2, 3)")]
    RdsUnsupportedVersion {
        /// Observed RDS format version header integer.
        version: u32,
    },

    /// Requested package was not found in `.libPaths()` or built-in virtual namespaces.
    #[display("there is no package called '{package}'")]
    PackageNotFound {
        /// Missing package identifier.
        package: String,
    },

    /// Symbol requested via `pkg::sym` or `use(pkg, ...)` is not exported by `pkg`.
    #[display("'{symbol}' is not an exported object from 'namespace:{package}'")]
    NamespaceExportMissing {
        /// Target package namespace name.
        package: String,
        /// Unexported symbol name.
        symbol: String,
    },

    /// Circular `NAMESPACE` import cycle was detected while loading packages.
    #[display("circular namespace dependency detected: {cycle_path}")]
    NamespaceCycleDetected {
        /// Formatted `"pkgA -> pkgB -> pkgA"` cycle chain.
        cycle_path: String,
    },

    /// Attempted to modify or insert a binding inside a sealed namespace or locked environment.
    #[display("cannot change value of locked binding or sealed environment ('{target}')")]
    NamespaceSealedMutation {
        /// Locked binding symbol or namespace name.
        target: String,
    },

    /// Foreign C23/C++ extension supplied an invalid, zero, or out-of-scope `FfiHandleId`.
    #[display("invalid or stale FFI handle #{raw_handle}: {reason}")]
    FfiStaleOrInvalidHandle {
        /// Raw handle integer supplied across the C-ABI boundary.
        raw_handle: u64,
        /// Rejection reason (`"zero"`, `"stale generation"`, `"scope popped"`).
        reason: &'static str,
    },

    /// Shared library (`dyn.load`) or foreign symbol resolution failed.
    #[display("unable to load shared object '{library}': {detail}")]
    DynLibLoadFailed {
        /// Shared object path or logical name.
        library: String,
        /// Host loader or symbol lookup diagnostic.
        detail: String,
    },

    /// High-level plotting call required an active device when zero devices were open.
    #[display("no active graphics device available for '{operation}'")]
    NoActiveGraphicsDevice {
        /// Plotting operation name.
        operation: &'static str,
    },

    /// Graphics viewport or coordinate window had non-finite or degenerate bounds.
    #[display("invalid graphics viewport or coordinate bounds: {detail}")]
    GraphicsViewportInvalid {
        /// Explanation of the invalid coordinate range or unit.
        detail: String,
    },

    /// Compressed sparse column (`dgCMatrix`) dimensions, row indices, or column pointers were invalid.
    #[display("invalid sparse matrix structure: {detail}")]
    SparseDimensionMismatch {
        /// Structural invariant or dimension mismatch explanation.
        detail: String,
    },

    /// Parallel worker execution or task serialization failed.
    #[display("parallel worker #{worker_id} faulted: {message}")]
    ParallelWorkerFault {
        /// Zero-based worker index.
        worker_id: u32,
        /// Worker failure summary.
        message: String,
    },

    /// Interactive step debugger (`browser()`) received an invalid command.
    #[display("unrecognized browser() command '{command}'")]
    DebuggerCommandInvalid {
        /// Raw command string entered at `Browse[n]>`.
        command: String,
    },

    /// Sampling profiler (`Rprof`) lifecycle transition failed.
    #[display("Rprof profiler state error: {detail}")]
    ProfilerAlreadyActive {
        /// Profiler state conflict detail.
        detail: String,
    },

    /// `.Rd` documentation parser encountered malformed macro syntax or unbalanced braces.
    #[display("malformed .Rd documentation in '{source_name}' at line {line}: {reason}")]
    RdSyntaxInvalid {
        /// `.Rd` file path or topic label.
        source_name: String,
        /// One-based line number.
        line: u32,
        /// Detailed syntax failure description.
        reason: String,
    },

    /// Language Server Protocol (`rook lsp`) framing or JSON-RPC message failed validation.
    #[display("LSP protocol error: {message}")]
    LspProtocolError {
        /// Framing or JSON-RPC failure explanation.
        message: String,
    },
}

impl From<std::io::Error> for RookError {
    /// Converts a bare [`std::io::Error`] into [`RookError::Io`] without a path attachment.
    ///
    /// # Arguments
    /// * `source` - Underlying standard I/O error.
    ///
    /// # Returns
    /// [`RookError::Io`] wrapping `source` with `path: None`.
    fn from(source: std::io::Error) -> Self {
        Self::from(IoFailure { path: None, source })
    }
}

impl RookError {
    /// Constructs a [`RookError::Io`] annotated with the filesystem `path` that failed.
    ///
    /// # Arguments
    /// * `path` - Filesystem path involved in the I/O operation.
    /// * `source` - Underlying standard I/O error.
    ///
    /// # Returns
    /// Path-annotated [`RookError::Io`].
    #[must_use]
    pub fn io_with_path(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::from(IoFailure {
            path: Some(path.into()),
            source,
        })
    }

    /// Returns the deterministic [`DiagnosticCode`] corresponding to this error variant.
    ///
    /// # Returns
    /// Stable [`DiagnosticCode`] (`E0001`..`E0910`).
    #[must_use]
    pub const fn code(&self) -> DiagnosticCode {
        match self {
            Self::InvalidSpanBounds { .. } => DiagnosticCode::InvalidSpanBounds,
            Self::SpanFileMismatch { .. } => DiagnosticCode::SpanFileMismatch,
            Self::SourceOffsetOutOfBounds { .. } => DiagnosticCode::SourceOffsetOutOfBounds,
            Self::SourceNotCharBoundary { .. } => DiagnosticCode::SourceNotCharBoundary,
            Self::SourceFileTooLarge { .. } => DiagnosticCode::SourceFileTooLarge,
            Self::SourceMapCapacityExceeded { .. } => DiagnosticCode::SourceMapCapacityExceeded,
            Self::UnknownFileId { .. } => DiagnosticCode::UnknownFileId,
            Self::UnknownSymbolId { .. } => DiagnosticCode::UnknownSymbolId,
            Self::SymbolTableCapacityExceeded { .. } => DiagnosticCode::SymbolTableCapacityExceeded,
            Self::Io(_) => DiagnosticCode::IoFailure,
            Self::LexerUnexpectedCharacter { .. } => DiagnosticCode::LexerUnexpectedCharacter,
            Self::LexerUnterminatedLiteral { .. } => DiagnosticCode::LexerUnterminatedLiteral,
            Self::LexerMalformedLiteral { .. } => DiagnosticCode::LexerMalformedLiteral,
            Self::ParserUnexpectedToken { .. } => DiagnosticCode::ParserUnexpectedToken,
            Self::ParserMismatchedDelimiter { .. } => DiagnosticCode::ParserMismatchedDelimiter,
            Self::ParserInvalidAssignmentTarget { .. } => {
                DiagnosticCode::ParserInvalidAssignmentTarget
            }
            Self::UnparserRoundTripMismatch { .. } => DiagnosticCode::UnparserRoundTripMismatch,
            Self::Sema { .. } => DiagnosticCode::SemaResolutionError,
            Self::Ir { .. } => DiagnosticCode::IrVerificationFailed,
            Self::Codegen { .. } => DiagnosticCode::CodegenError,
            Self::AotBundleCorrupt { .. } => DiagnosticCode::AotBundleCorrupt,
            Self::NativeKernelAbi { .. } => DiagnosticCode::NativeKernelAbiMismatch,
            Self::Runtime { .. } => DiagnosticCode::RuntimeError,
            Self::RecursionDepthExceeded { .. } => DiagnosticCode::RecursionDepthExceeded,
            Self::LapackBackend { .. } => DiagnosticCode::LapackBackendFailure,
            Self::ToolQualityGate { .. } => DiagnosticCode::ToolQualityGateFailed,
            Self::LitDirective { .. } => DiagnosticCode::LitDirectiveError,
            Self::LitCheckFailure { .. } => DiagnosticCode::LitCheckFailed,
            Self::BenchmarkCliUsage { .. } => DiagnosticCode::BenchmarkCliUsage,
            Self::BenchmarkJsonParse { .. } => DiagnosticCode::BenchmarkJsonParse,
            Self::BenchmarkProcessFailed { .. } => DiagnosticCode::BenchmarkProcessFailed,
            Self::BenchmarkParityMismatch { .. } => DiagnosticCode::BenchmarkParityMismatch,
            Self::MsvcToolchainNotFound { .. } => DiagnosticCode::MsvcToolchainNotFound,
            Self::WindowsSdkIncomplete { .. } => DiagnosticCode::WindowsSdkIncomplete,
            Self::UnsupportedTargetSpec { .. } => DiagnosticCode::UnsupportedTargetSpec,
            Self::PeLinkerFailed { .. } => DiagnosticCode::PeLinkerFailed,
            Self::PgoWorkflowFailed { .. } => DiagnosticCode::PgoWorkflowFailed,
            Self::WasmToolchainNotFound { .. } => DiagnosticCode::WasmToolchainNotFound,
            Self::WasiSdkIncomplete { .. } => DiagnosticCode::WasiSdkIncomplete,
            Self::WasmLinkerFailed { .. } => DiagnosticCode::WasmLinkerFailed,
            Self::WasmOptFailed { .. } => DiagnosticCode::WasmOptFailed,
            Self::WasmModuleInvalid { .. } => DiagnosticCode::WasmModuleInvalid,
            Self::WasmMemoryLimitExceeded { .. } => DiagnosticCode::WasmMemoryLimitExceeded,
            Self::WasmInvalidHandle { .. } => DiagnosticCode::WasmInvalidHandle,
            Self::WasmUnsupportedOperation { .. } => DiagnosticCode::WasmUnsupportedOperation,
            Self::WasmRuntimeExecFailed { .. } => DiagnosticCode::WasmRuntimeExecFailed,
            Self::WitContractViolation { .. } => DiagnosticCode::WitContractViolation,
            Self::PipeExtractionInvalid { .. } => DiagnosticCode::PipeExtractionInvalid,
            Self::DeclareConstraintMismatch { .. } => DiagnosticCode::DeclareConstraintMismatch,
            Self::StrictR46AntiPattern { .. } => DiagnosticCode::StrictR46AntiPattern,
            Self::TailcallNonCallable { .. } => DiagnosticCode::TailcallNonCallable,
            Self::FeatureRequiresNewerRVersion { .. } => {
                DiagnosticCode::FeatureRequiresNewerRVersion
            }
            Self::DataFrameRowLengthMismatch { .. } => DiagnosticCode::DataFrameRowLengthMismatch,
            Self::TemporalParseInvalid { .. } => DiagnosticCode::TemporalParseInvalid,
            Self::EncodingConversionFailed { .. } => DiagnosticCode::EncodingConversionFailed,
            Self::RegexPatternInvalid { .. } => DiagnosticCode::RegexPatternInvalid,
            Self::InvalidRngSeedState { .. } => DiagnosticCode::InvalidRngSeedState,
            Self::DistributionDomainError { .. } => DiagnosticCode::DistributionDomainError,
            Self::OptimizerNonConvergence { .. } => DiagnosticCode::OptimizerNonConvergence,
            Self::SingularModelMatrix { .. } => DiagnosticCode::SingularModelMatrix,
            Self::ConnectionClosedOrInvalid { .. } => DiagnosticCode::ConnectionClosedOrInvalid,
            Self::ConnectionModeViolation { .. } => DiagnosticCode::ConnectionModeViolation,
            Self::CsvMalformedRecord { .. } => DiagnosticCode::CsvMalformedRecord,
            Self::RdsFormatCorrupt { .. } => DiagnosticCode::RdsFormatCorrupt,
            Self::RdsUnsupportedVersion { .. } => DiagnosticCode::RdsUnsupportedVersion,
            Self::PackageNotFound { .. } => DiagnosticCode::PackageNotFound,
            Self::NamespaceExportMissing { .. } => DiagnosticCode::NamespaceExportMissing,
            Self::NamespaceCycleDetected { .. } => DiagnosticCode::NamespaceCycleDetected,
            Self::NamespaceSealedMutation { .. } => DiagnosticCode::NamespaceSealedMutation,
            Self::FfiStaleOrInvalidHandle { .. } => DiagnosticCode::FfiStaleOrInvalidHandle,
            Self::DynLibLoadFailed { .. } => DiagnosticCode::DynLibLoadFailed,
            Self::NoActiveGraphicsDevice { .. } => DiagnosticCode::NoActiveGraphicsDevice,
            Self::GraphicsViewportInvalid { .. } => DiagnosticCode::GraphicsViewportInvalid,
            Self::SparseDimensionMismatch { .. } => DiagnosticCode::SparseDimensionMismatch,
            Self::ParallelWorkerFault { .. } => DiagnosticCode::ParallelWorkerFault,
            Self::DebuggerCommandInvalid { .. } => DiagnosticCode::DebuggerCommandInvalid,
            Self::ProfilerAlreadyActive { .. } => DiagnosticCode::ProfilerAlreadyActive,
            Self::RdSyntaxInvalid { .. } => DiagnosticCode::RdSyntaxInvalid,
            Self::LspProtocolError { .. } => DiagnosticCode::LspProtocolError,
        }
    }

    /// Extracts ordered primary and secondary [`SpanLabel`] annotations for snippet rendering.
    ///
    /// # Returns
    /// Vector of [`SpanLabel`] entries associated with this error (empty if non-spanned).
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn labels(&self) -> Vec<SpanLabel> {
        match self {
            Self::LexerUnexpectedCharacter { span, .. }
            | Self::LexerMalformedLiteral { span, .. }
            | Self::ParserUnexpectedToken { span, .. }
            | Self::ParserInvalidAssignmentTarget { span, .. }
            | Self::UnparserRoundTripMismatch { span, .. }
            | Self::Sema { span, .. }
            | Self::PipeExtractionInvalid { span, .. }
            | Self::StrictR46AntiPattern { span, .. }
            | Self::FeatureRequiresNewerRVersion { span, .. } => {
                vec![SpanLabel::primary(*span, "here")]
            }
            Self::LexerUnterminatedLiteral { kind, span } => {
                vec![SpanLabel::primary(
                    *span,
                    format!("unclosed {kind} starts here"),
                )]
            }
            Self::ParserMismatchedDelimiter {
                opening,
                open_span,
                expected,
                close_span,
            } => vec![
                SpanLabel::secondary(*open_span, format!("opening '{opening}' here")),
                SpanLabel::primary(*close_span, format!("expected '{expected}' here")),
            ],
            Self::Ir {
                span: Some(span), ..
            }
            | Self::Runtime {
                span: Some(span), ..
            }
            | Self::RecursionDepthExceeded {
                span: Some(span), ..
            }
            | Self::DeclareConstraintMismatch {
                span: Some(span), ..
            }
            | Self::TailcallNonCallable {
                span: Some(span), ..
            } => vec![SpanLabel::primary(*span, "originated here")],
            Self::InvalidSpanBounds { .. }
            | Self::SpanFileMismatch { .. }
            | Self::SourceOffsetOutOfBounds { .. }
            | Self::SourceNotCharBoundary { .. }
            | Self::SourceFileTooLarge { .. }
            | Self::SourceMapCapacityExceeded { .. }
            | Self::UnknownFileId { .. }
            | Self::UnknownSymbolId { .. }
            | Self::SymbolTableCapacityExceeded { .. }
            | Self::Io(_)
            | Self::Ir { span: None, .. }
            | Self::Codegen { .. }
            | Self::AotBundleCorrupt { .. }
            | Self::NativeKernelAbi { .. }
            | Self::Runtime { span: None, .. }
            | Self::RecursionDepthExceeded { span: None, .. }
            | Self::LapackBackend { .. }
            | Self::ToolQualityGate { .. }
            | Self::LitDirective { .. }
            | Self::LitCheckFailure { .. }
            | Self::BenchmarkCliUsage { .. }
            | Self::BenchmarkJsonParse { .. }
            | Self::BenchmarkProcessFailed { .. }
            | Self::BenchmarkParityMismatch { .. }
            | Self::MsvcToolchainNotFound { .. }
            | Self::WindowsSdkIncomplete { .. }
            | Self::UnsupportedTargetSpec { .. }
            | Self::PeLinkerFailed { .. }
            | Self::PgoWorkflowFailed { .. }
            | Self::WasmToolchainNotFound { .. }
            | Self::WasiSdkIncomplete { .. }
            | Self::WasmLinkerFailed { .. }
            | Self::WasmOptFailed { .. }
            | Self::WasmModuleInvalid { .. }
            | Self::WasmMemoryLimitExceeded { .. }
            | Self::WasmInvalidHandle { .. }
            | Self::WasmUnsupportedOperation { .. }
            | Self::WasmRuntimeExecFailed { .. }
            | Self::WitContractViolation { .. }
            | Self::DeclareConstraintMismatch { span: None, .. }
            | Self::TailcallNonCallable { span: None, .. }
            | Self::DataFrameRowLengthMismatch { .. }
            | Self::TemporalParseInvalid { .. }
            | Self::EncodingConversionFailed { .. }
            | Self::RegexPatternInvalid { .. }
            | Self::InvalidRngSeedState { .. }
            | Self::DistributionDomainError { .. }
            | Self::OptimizerNonConvergence { .. }
            | Self::SingularModelMatrix { .. }
            | Self::ConnectionClosedOrInvalid { .. }
            | Self::ConnectionModeViolation { .. }
            | Self::CsvMalformedRecord { .. }
            | Self::RdsFormatCorrupt { .. }
            | Self::RdsUnsupportedVersion { .. }
            | Self::PackageNotFound { .. }
            | Self::NamespaceExportMissing { .. }
            | Self::NamespaceCycleDetected { .. }
            | Self::NamespaceSealedMutation { .. }
            | Self::FfiStaleOrInvalidHandle { .. }
            | Self::DynLibLoadFailed { .. }
            | Self::NoActiveGraphicsDevice { .. }
            | Self::GraphicsViewportInvalid { .. }
            | Self::SparseDimensionMismatch { .. }
            | Self::ParallelWorkerFault { .. }
            | Self::DebuggerCommandInvalid { .. }
            | Self::ProfilerAlreadyActive { .. }
            | Self::RdSyntaxInvalid { .. }
            | Self::LspProtocolError { .. } => Vec::new(),
        }
    }

    /// Returns an optional actionable remediation hint for the user.
    ///
    /// # Returns
    /// `Some(&'static str)` when a concrete fix suggestion applies, otherwise `None`.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub const fn hint(&self) -> Option<&'static str> {
        match self {
            Self::LexerUnterminatedLiteral { .. } => {
                Some("add the matching closing quote or raw-string delimiter before end-of-file")
            }
            Self::ParserMismatchedDelimiter { .. } => {
                Some("ensure every '(', '[', '[[', and '{' is closed in LIFO order")
            }
            Self::ParserInvalidAssignmentTarget { .. } => Some(
                "assign to a symbol, string name, or valid replacement call such as `x[i] <- v`",
            ),
            Self::MsvcToolchainNotFound { .. } => Some(
                "install Visual Studio Build Tools ('Desktop development with C++') or LLVM ('clang' / 'clang-cl'), or set ROOK_CC",
            ),
            Self::WindowsSdkIncomplete { .. } => Some(
                "install the Windows 10/11 SDK and MSVC v143+ x64/ARM64 C++ tools via Visual Studio Installer",
            ),
            Self::UnsupportedTargetSpec { .. } => Some(
                "pass a supported target triple (e.g., x86_64-pc-windows-msvc, aarch64-pc-windows-msvc), CPU tier (x86-64-v2/v3/v4, native), or CRT mode (md, mt)",
            ),
            Self::PeLinkerFailed { .. } => Some(
                "verify Windows SDK ucrt/um library paths and CRT linkage (--msvc-crt md vs mt)",
            ),
            Self::PgoWorkflowFailed { .. } => Some(
                "install the rustup 'llvm-tools-preview' component so 'llvm-profdata' is available",
            ),
            Self::WasmToolchainNotFound { .. } => Some(
                "install wasi-sdk (set WASI_SDK_PATH) or LLVM clang + lld ('wasm-ld'), or target wasm32-unknown-unknown for pure-Rust direct .wasm emission",
            ),
            Self::WasiSdkIncomplete { .. } => Some(
                "point WASI_SDK_PATH to a complete wasi-sdk installation containing share/wasi-sysroot",
            ),
            Self::WasmLinkerFailed { .. } => {
                Some("check wasm-ld flags, exported kernel symbols, and WASI sysroot library paths")
            }
            Self::WasmOptFailed { .. } => Some(
                "install Binaryen ('wasm-opt') with SIMD128 / Relaxed-SIMD support or pass --wasm-opt none",
            ),
            Self::WasmMemoryLimitExceeded { .. } => Some(
                "reduce vector allocation size below the 32-bit WebAssembly 4 GiB linear-memory ceiling or target 64-bit native / wasm64",
            ),
            Self::WasmUnsupportedOperation { .. } => Some(
                "use 'rook build --portable' (.rookb) or pure-Rust direct '.wasm' emission inside freestanding WASM sandboxes",
            ),
            Self::PipeExtractionInvalid { .. } => Some(
                "use an unparenthesized call (`x |> f(a = _)`) or an extraction chain rooted at `_` (`x |> _$col`, `x |> _[[1L]]`)",
            ),
            Self::StrictR46AntiPattern { .. } => Some(
                "adopt R 4.6 best practices (`seq_along`/`seq_len`, `TRUE`/`FALSE`, `vapply`, `stringsAsFactors = FALSE`, `use()`)",
            ),
            Self::FeatureRequiresNewerRVersion { .. } => Some(
                "select a newer R 4.x target standard (e.g., '--std r4.6') or rewrite using compatible syntax",
            ),
            Self::InvalidSpanBounds { .. }
            | Self::SpanFileMismatch { .. }
            | Self::SourceOffsetOutOfBounds { .. }
            | Self::SourceNotCharBoundary { .. }
            | Self::SourceFileTooLarge { .. }
            | Self::SourceMapCapacityExceeded { .. }
            | Self::UnknownFileId { .. }
            | Self::UnknownSymbolId { .. }
            | Self::SymbolTableCapacityExceeded { .. }
            | Self::Io(_)
            | Self::LexerUnexpectedCharacter { .. }
            | Self::LexerMalformedLiteral { .. }
            | Self::ParserUnexpectedToken { .. }
            | Self::UnparserRoundTripMismatch { .. }
            | Self::Sema { .. }
            | Self::Ir { .. }
            | Self::Codegen { .. }
            | Self::AotBundleCorrupt { .. }
            | Self::NativeKernelAbi { .. }
            | Self::Runtime { .. }
            | Self::RecursionDepthExceeded { .. }
            | Self::LapackBackend { .. }
            | Self::ToolQualityGate { .. }
            | Self::LitDirective { .. }
            | Self::LitCheckFailure { .. }
            | Self::BenchmarkCliUsage { .. }
            | Self::BenchmarkJsonParse { .. }
            | Self::BenchmarkProcessFailed { .. }
            | Self::BenchmarkParityMismatch { .. }
            | Self::WasmModuleInvalid { .. }
            | Self::WasmInvalidHandle { .. }
            | Self::WasmRuntimeExecFailed { .. }
            | Self::WitContractViolation { .. }
            | Self::DeclareConstraintMismatch { .. }
            | Self::TailcallNonCallable { .. }
            | Self::DataFrameRowLengthMismatch { .. }
            | Self::TemporalParseInvalid { .. }
            | Self::EncodingConversionFailed { .. }
            | Self::RegexPatternInvalid { .. }
            | Self::InvalidRngSeedState { .. }
            | Self::DistributionDomainError { .. }
            | Self::OptimizerNonConvergence { .. }
            | Self::SingularModelMatrix { .. }
            | Self::ConnectionClosedOrInvalid { .. }
            | Self::ConnectionModeViolation { .. }
            | Self::CsvMalformedRecord { .. }
            | Self::RdsFormatCorrupt { .. }
            | Self::RdsUnsupportedVersion { .. }
            | Self::PackageNotFound { .. }
            | Self::NamespaceExportMissing { .. }
            | Self::NamespaceCycleDetected { .. }
            | Self::NamespaceSealedMutation { .. }
            | Self::FfiStaleOrInvalidHandle { .. }
            | Self::DynLibLoadFailed { .. }
            | Self::NoActiveGraphicsDevice { .. }
            | Self::GraphicsViewportInvalid { .. }
            | Self::SparseDimensionMismatch { .. }
            | Self::ParallelWorkerFault { .. }
            | Self::DebuggerCommandInvalid { .. }
            | Self::ProfilerAlreadyActive { .. }
            | Self::RdSyntaxInvalid { .. }
            | Self::LspProtocolError { .. } => None,
        }
    }

    /// Renders this error into a complete multi-span diagnostic string using `sources`.
    ///
    /// # Arguments
    /// * `sources` - Source map provider for resolving spans into file snippets.
    ///
    /// # Returns
    /// Formatted diagnostic report string.
    #[must_use]
    pub fn render(&self, sources: &dyn SourceProvider) -> String {
        render_diagnostic(self, sources)
    }
}

/// Evaluates `condition` without panicking, returning [`RookError::ToolQualityGate`] when `false`.
///
/// Used across `rook` tools, invariants, and panic-free `RookResult<()>` test suites.
///
/// # Arguments
/// * `condition` - Boolean predicate expected to hold.
/// * `message` - Diagnostic description emitted if `condition` is `false`.
///
/// # Returns
/// `Ok(())` when `condition` is `true`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when `condition` is `false`.
pub fn ensure(condition: bool, message: &str) -> RookResult<()> {
    if condition {
        Ok(())
    } else {
        Err(RookError::ToolQualityGate {
            tool: "ensure",
            message: message.to_owned(),
        })
    }
}
