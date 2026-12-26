// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Single unified workspace error enum (`rook-error::error_enum`).
//!
//! Every crate, runtime component, and quality tool in `rook` reports failures exclusively
//! through [`RookError`] (`derive_more::{Display, Error, From}`), completely eliminating
//! `anyhow`, `thiserror`, `eyre`, `Box<dyn Error>`, and per-crate error enums.

use crate::{BytePos, FileId, IoFailure, RLanguageVersion, Span};
use derive_more::{Display, Error, From};
use std::path::PathBuf;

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

    /// Queried a [`FileId`] that is not registered in the [`crate::SourceProvider`].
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

    /// Source file physical line count exceeded the maximum permitted modular ceiling.
    #[display(
        "file '{}' has {observed_lines} lines, exceeding hard limit of {max_lines} lines",
        path.display()
    )]
    FileLineLimitExceeded {
        /// Offending source file path.
        path: PathBuf,
        /// Physical line count observed in the file.
        observed_lines: usize,
        /// Maximum permitted line count (`< 2,000`).
        max_lines: usize,
    },

    /// Source file used a banned `#[allow(...)]` or `#![allow(...)]` lint suppression.
    #[display(
        "forbidden lint suppression `#[allow({lint})]` in '{}' at line {line}",
        path.display()
    )]
    ForbiddenLintSuppression {
        /// Offending source file path.
        path: PathBuf,
        /// One-based line number of the banned suppression.
        line: u32,
        /// Banned lint identifier string.
        lint: String,
    },

    /// Source file defined a secondary error enum, `Box<dyn Error>`, `unwrap`, `expect`, or `panic`.
    #[display(
        "forbidden error/panic pattern '{pattern}' in '{}' at line {line}",
        path.display()
    )]
    ForbiddenErrorPattern {
        /// Offending source file path.
        path: PathBuf,
        /// One-based line number where the pattern appeared.
        line: u32,
        /// Canonical name of the forbidden construct.
        pattern: &'static str,
    },

    /// Python (`*.py`) documentation, static typing (`mypy`), lint (`ruff`), or 100% branch-coverage gate failed.
    #[display("Python quality gate [{stage}] failed: {detail}")]
    PythonQualityGate {
        /// Logical Python verification stage (`"doc"`, `"ruff"`, `"mypy"`, `"coverage"`).
        stage: &'static str,
        /// Actionable violation details.
        detail: String,
    },

    /// Shell (`*.sh`) documentation, `shellcheck`, formatting, or 100% branch-coverage gate failed.
    #[display("Shell quality gate [{stage}] failed: {detail}")]
    ShellQualityGate {
        /// Logical Shell verification stage (`"doc"`, `"shellcheck"`, `"fmt"`, `"coverage"`).
        stage: &'static str,
        /// Actionable violation details.
        detail: String,
    },

    /// Workspace `Cargo.toml` manifest or affected-crate reverse-DAG metadata failed parsing.
    #[display("workspace metadata error in '{context}': {detail}")]
    WorkspaceMetadataParse {
        /// Manifest path or metadata stage context.
        context: String,
        /// Detailed parsing or dependency-graph failure message.
        detail: String,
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
