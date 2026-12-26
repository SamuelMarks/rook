// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed stable diagnostic error codes (`E0001`..`E0999`) for `rook`.
//!
//! Every [`crate::RookError`] maps deterministically to a [`DiagnosticCode`] so tests,
//! IDE integrations, and `rook-lit` `FileCheck` assertions can match stable codes.

use core::fmt;

/// Stable compiler, runtime, and tooling diagnostic code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DiagnosticCode {
    /// `E0001`: Span start offset exceeded end offset.
    InvalidSpanBounds,
    /// `E0002`: Attempted to merge spans belonging to distinct files.
    SpanFileMismatch,
    /// `E0003`: Byte offset exceeded source buffer length.
    SourceOffsetOutOfBounds,
    /// `E0004`: Byte offset landed inside a multi-byte UTF-8 scalar.
    SourceNotCharBoundary,
    /// `E0005`: Source file byte length exceeded configured `u32` / map limit.
    SourceFileTooLarge,
    /// `E0006`: Source map reached its maximum file count limit.
    SourceMapCapacityExceeded,
    /// `E0007`: Queried an unregistered [`crate::FileId`].
    UnknownFileId,
    /// `E0008`: Queried an unregistered symbol identifier.
    UnknownSymbolId,
    /// `E0009`: Symbol interner reached its maximum symbol capacity.
    SymbolTableCapacityExceeded,
    /// `E0010`: Host filesystem or stream I/O failure.
    IoFailure,
    /// `E0100`: Lexer encountered an unrecognized byte/character sequence.
    LexerUnexpectedCharacter,
    /// `E0101`: String, raw string, or backtick identifier was not closed before EOF.
    LexerUnterminatedLiteral,
    /// `E0102`: Numeric, hex-float, or escape sequence literal was malformed.
    LexerMalformedLiteral,
    /// `E0200`: Parser encountered an unexpected token.
    ParserUnexpectedToken,
    /// `E0201`: Opening delimiter was not matched by its expected closing delimiter.
    ParserMismatchedDelimiter,
    /// `E0202`: Expression on the target side of an assignment is not assignable.
    ParserInvalidAssignmentTarget,
    /// `E0250`: Unparsed R source failed round-trip AST equivalence verification.
    UnparserRoundTripMismatch,
    /// `E0300`: Static semantic resolution detected an invalid symbol usage.
    SemaResolutionError,
    /// `E0400`: `HLRIR` or `RIR` module violated SSA/type verification invariants.
    IrVerificationFailed,
    /// `E0500`: MLIR or LLVM lowering / JIT compilation failed.
    CodegenError,
    /// `E0501`: Embedded pre-lowered AOT program bundle failed magic, tag, or checksum validation.
    AotBundleCorrupt,
    /// `E0502`: Native `@rook_fn_*` kernel registration or C-ABI signature validation failed.
    NativeKernelAbiMismatch,
    /// `E0600`: Runtime evaluation raised an R error condition.
    RuntimeError,
    /// `E0601`: Closure or fast-plan recursion exceeded the configured stack depth limit.
    RecursionDepthExceeded,
    /// `E0602`: Platform `LAPACK` / `BLAS` routine reported an invalid parameter or numerical failure.
    LapackBackendFailure,
    /// `E0700`: Quality gate (`rook-doc-check` / `rook-cov-check` / `rook-quality`) failed.
    ToolQualityGateFailed,
    /// `E0701`: `rook-lit` test file contained malformed `RUN` or `CHECK` directives.
    LitDirectiveError,
    /// `E0702`: `rook-lit` command execution or `FileCheck` pattern verification failed.
    LitCheckFailed,
    /// `E0703`: Invalid CLI arguments or missing table markers in `rook-bench`.
    BenchmarkCliUsage,
    /// `E0704`: Malformed or negative numeric field in `hyperfine` JSON export.
    BenchmarkJsonParse,
    /// `E0705`: External benchmark subprocess (`Rscript`, `rook`, or `hyperfine`) failed.
    BenchmarkProcessFailed,
    /// `E0706`: Output mismatch or version check failure against official GNU R.
    BenchmarkParityMismatch,
    /// `E0707`: Source file exceeded the maximum permitted physical line count.
    FileLineLimitExceeded,
    /// `E0708`: Source file used a forbidden `#[allow(...)]` lint suppression attribute.
    ForbiddenLintSuppression,
    /// `E0709`: Source file used a forbidden error-handling or panic pattern.
    ForbiddenErrorPattern,
    /// `E0710`: Python (`*.py`) documentation, typing, lint, or 100% branch-coverage gate failed.
    PythonQualityGateFailed,
    /// `E0711`: Shell (`*.sh`) documentation, lint, formatting, or 100% branch-coverage gate failed.
    ShellQualityGateFailed,
    /// `E0712`: Workspace manifest or dependency-graph metadata failed validation.
    WorkspaceMetadataParseError,
    /// `E0801`: Neither LLVM (`clang`/`clang-cl`) nor Visual Studio `cl.exe`/`link.exe` was found.
    MsvcToolchainNotFound,
    /// `E0802`: Discovered MSVC or Windows 10/11 SDK layout is missing required include/lib directories.
    WindowsSdkIncomplete,
    /// `E0803`: Unrecognized `--target`, `--target-cpu`, or `--msvc-crt` specification.
    UnsupportedTargetSpec,
    /// `E0804`: PE/COFF linker (`lld-link.exe` or `link.exe`) exited with a non-zero status.
    PeLinkerFailed,
    /// `E0805`: Multi-stage LLVM PGO instrumentation, training, or `llvm-profdata` merge failed.
    PgoWorkflowFailed,
    /// `E0901`: No WebAssembly compiler/linker toolchain (`wasi-sdk`, `clang`, `wasm-ld`) was found.
    WasmToolchainNotFound,
    /// `E0902`: Configured `WASI` SDK sysroot is missing required headers, libraries, or `crt1` objects.
    WasiSdkIncomplete,
    /// `E0903`: `wasm-ld` or `clang --target=wasm32-*` exited with a non-zero status.
    WasmLinkerFailed,
    /// `E0904`: Binaryen `wasm-opt` optimization or `--validate` invocation failed.
    WasmOptFailed,
    /// `E0905`: WebAssembly binary/text encoder or validator rejected a malformed module.
    WasmModuleInvalid,
    /// `E0906`: Requested buffer or heap allocation exceeded 32-bit WebAssembly linear-memory bounds.
    WasmMemoryLimitExceeded,
    /// `E0907`: Host supplied a zero, out-of-bounds, or stale-generation WebAssembly handle.
    WasmInvalidHandle,
    /// `E0908`: Host OS subprocess or dynamic-library operation is unsupported on freestanding WebAssembly.
    WasmUnsupportedOperation,
    /// `E0909`: External WebAssembly runtime (`wasmtime` or `NodeJS` V8) execution failed.
    WasmRuntimeExecFailed,
    /// `E0910`: `WIT` interface or `TypeScript`/`JSDoc` host SDK contract verification failed.
    WitContractViolation,
    /// `E1001`: R 4.3-4.6 native pipe (`|>`) RHS extraction chain was malformed.
    PipeExtractionInvalid,
    /// `E1002`: Runtime or static `declare(...)` type/shape/`no_na` contract was violated.
    DeclareConstraintMismatch,
    /// `E1003`: R 4.6 best-practice static lint (`--strict-r46`) flagged an anti-pattern.
    StrictR46AntiPattern,
    /// `E1004`: `Tailcall(FUN, ...)` received a non-callable first argument.
    TailcallNonCallable,
    /// `E1005`: Syntax or base library feature requires a newer R 4.x language standard than selected.
    FeatureRequiresNewerRVersion,
    /// `E1101`: `data.frame` column lengths were incompatible for recycling.
    DataFrameRowLengthMismatch,
    /// `E1102`: `Date`, `POSIXct`, or `POSIXlt` timestamp string failed parsing.
    TemporalParseInvalid,
    /// `E1103`: Character encoding validation or `iconv` transcoding failed.
    EncodingConversionFailed,
    /// `E1104`: Regular expression pattern failed compilation or execution.
    RegexPatternInvalid,
    /// `E1201`: `.Random.seed` vector or `RNGkind` state was malformed.
    InvalidRngSeedState,
    /// `E1202`: Probability distribution parameter or quantile fell outside valid domain.
    DistributionDomainError,
    /// `E1203`: Numerical root-finder, quadrature, or optimizer failed to converge.
    OptimizerNonConvergence,
    /// `E1204`: Design or model matrix was rank-deficient or singular without pivoting support.
    SingularModelMatrix,
    /// `E1301`: Referenced `ConnectionId` was closed, stale, or unregistered.
    ConnectionClosedOrInvalid,
    /// `E1302`: Read/write/seek operation violated the connection's open mode.
    ConnectionModeViolation,
    /// `E1303`: Delimited `CSV` / tabular stream contained a malformed quoted record or field count.
    CsvMalformedRecord,
    /// `E1304`: `RDS` / `RData` serialized stream header, tag, or payload was corrupt.
    RdsFormatCorrupt,
    /// `E1305`: `RDS` stream requested an unsupported serialization format version.
    RdsUnsupportedVersion,
    /// `E1401`: Requested R package could not be located in any configured library path.
    PackageNotFound,
    /// `E1402`: Symbol was not exported by the target package `NAMESPACE`.
    NamespaceExportMissing,
    /// `E1403`: Circular `NAMESPACE` import dependency cycle was detected.
    NamespaceCycleDetected,
    /// `E1404`: Attempted to mutate or add a binding inside a sealed namespace or locked environment.
    NamespaceSealedMutation,
    /// `E1405`: Foreign `C23` extension passed a zero, stale, or out-of-scope `FfiHandleId`.
    FfiStaleOrInvalidHandle,
    /// `E1406`: Shared library loading (`dyn.load`) or symbol lookup failed.
    DynLibLoadFailed,
    /// `E1501`: Plotting operation required an active graphics device when none was open.
    NoActiveGraphicsDevice,
    /// `E1502`: `grid` or base graphics viewport dimensions or coordinates were non-finite/invalid.
    GraphicsViewportInvalid,
    /// `E1503`: Compressed sparse column (`dgCMatrix`) dimensions or index pointers were invalid.
    SparseDimensionMismatch,
    /// `E1504`: Multi-core `parallel` worker task failed during execution or marshaling.
    ParallelWorkerFault,
    /// `E1601`: Interactive `browser()` step debugger received an unrecognized command.
    DebuggerCommandInvalid,
    /// `E1602`: `Rprof` profiler start/stop lifecycle state transition was invalid.
    ProfilerAlreadyActive,
    /// `E1603`: `.Rd` documentation source contained unbalanced braces or malformed macro tags.
    RdSyntaxInvalid,
    /// `E1604`: Language Server Protocol (`rook lsp`) framing or JSON-RPC request was malformed.
    LspProtocolError,
}

impl DiagnosticCode {
    /// Returns the canonical five-character string representation (`E0001`..).
    ///
    /// # Returns
    /// Static ASCII code string for this [`DiagnosticCode`].
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSpanBounds => "E0001",
            Self::SpanFileMismatch => "E0002",
            Self::SourceOffsetOutOfBounds => "E0003",
            Self::SourceNotCharBoundary => "E0004",
            Self::SourceFileTooLarge => "E0005",
            Self::SourceMapCapacityExceeded => "E0006",
            Self::UnknownFileId => "E0007",
            Self::UnknownSymbolId => "E0008",
            Self::SymbolTableCapacityExceeded => "E0009",
            Self::IoFailure => "E0010",
            Self::LexerUnexpectedCharacter => "E0100",
            Self::LexerUnterminatedLiteral => "E0101",
            Self::LexerMalformedLiteral => "E0102",
            Self::ParserUnexpectedToken => "E0200",
            Self::ParserMismatchedDelimiter => "E0201",
            Self::ParserInvalidAssignmentTarget => "E0202",
            Self::UnparserRoundTripMismatch => "E0250",
            Self::SemaResolutionError => "E0300",
            Self::IrVerificationFailed => "E0400",
            Self::CodegenError => "E0500",
            Self::AotBundleCorrupt => "E0501",
            Self::NativeKernelAbiMismatch => "E0502",
            Self::RuntimeError => "E0600",
            Self::RecursionDepthExceeded => "E0601",
            Self::LapackBackendFailure => "E0602",
            Self::ToolQualityGateFailed => "E0700",
            Self::LitDirectiveError => "E0701",
            Self::LitCheckFailed => "E0702",
            Self::BenchmarkCliUsage => "E0703",
            Self::BenchmarkJsonParse => "E0704",
            Self::BenchmarkProcessFailed => "E0705",
            Self::BenchmarkParityMismatch => "E0706",
            Self::FileLineLimitExceeded => "E0707",
            Self::ForbiddenLintSuppression => "E0708",
            Self::ForbiddenErrorPattern => "E0709",
            Self::PythonQualityGateFailed => "E0710",
            Self::ShellQualityGateFailed => "E0711",
            Self::WorkspaceMetadataParseError => "E0712",
            Self::MsvcToolchainNotFound => "E0801",
            Self::WindowsSdkIncomplete => "E0802",
            Self::UnsupportedTargetSpec => "E0803",
            Self::PeLinkerFailed => "E0804",
            Self::PgoWorkflowFailed => "E0805",
            Self::WasmToolchainNotFound => "E0901",
            Self::WasiSdkIncomplete => "E0902",
            Self::WasmLinkerFailed => "E0903",
            Self::WasmOptFailed => "E0904",
            Self::WasmModuleInvalid => "E0905",
            Self::WasmMemoryLimitExceeded => "E0906",
            Self::WasmInvalidHandle => "E0907",
            Self::WasmUnsupportedOperation => "E0908",
            Self::WasmRuntimeExecFailed => "E0909",
            Self::WitContractViolation => "E0910",
            Self::PipeExtractionInvalid => "E1001",
            Self::DeclareConstraintMismatch => "E1002",
            Self::StrictR46AntiPattern => "E1003",
            Self::TailcallNonCallable => "E1004",
            Self::FeatureRequiresNewerRVersion => "E1005",
            Self::DataFrameRowLengthMismatch => "E1101",
            Self::TemporalParseInvalid => "E1102",
            Self::EncodingConversionFailed => "E1103",
            Self::RegexPatternInvalid => "E1104",
            Self::InvalidRngSeedState => "E1201",
            Self::DistributionDomainError => "E1202",
            Self::OptimizerNonConvergence => "E1203",
            Self::SingularModelMatrix => "E1204",
            Self::ConnectionClosedOrInvalid => "E1301",
            Self::ConnectionModeViolation => "E1302",
            Self::CsvMalformedRecord => "E1303",
            Self::RdsFormatCorrupt => "E1304",
            Self::RdsUnsupportedVersion => "E1305",
            Self::PackageNotFound => "E1401",
            Self::NamespaceExportMissing => "E1402",
            Self::NamespaceCycleDetected => "E1403",
            Self::NamespaceSealedMutation => "E1404",
            Self::FfiStaleOrInvalidHandle => "E1405",
            Self::DynLibLoadFailed => "E1406",
            Self::NoActiveGraphicsDevice => "E1501",
            Self::GraphicsViewportInvalid => "E1502",
            Self::SparseDimensionMismatch => "E1503",
            Self::ParallelWorkerFault => "E1504",
            Self::DebuggerCommandInvalid => "E1601",
            Self::ProfilerAlreadyActive => "E1602",
            Self::RdSyntaxInvalid => "E1603",
            Self::LspProtocolError => "E1604",
        }
    }
}

impl fmt::Display for DiagnosticCode {
    /// Formats the [`DiagnosticCode`] as its canonical `Exxxx` string.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
