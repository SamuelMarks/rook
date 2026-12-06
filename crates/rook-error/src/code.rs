// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed stable diagnostic error codes (`E0001`..`E0899`) for `rook`.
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
            Self::MsvcToolchainNotFound => "E0801",
            Self::WindowsSdkIncomplete => "E0802",
            Self::UnsupportedTargetSpec => "E0803",
            Self::PeLinkerFailed => "E0804",
            Self::PgoWorkflowFailed => "E0805",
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
