// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Diagnostic code lookup, source-span labels, remediation hints, and rendering (`rook-error::metadata`).

use crate::{DiagnosticCode, RookError, SourceProvider, Span, SpanLabel, render_diagnostic};

/// Builds two-span secondary + primary [`SpanLabel`]s for a mismatched delimiter error.
///
/// # Arguments
/// * `opening` - Opening delimiter character.
/// * `open_span` - Source span of `opening`.
/// * `expected` - Expected closing delimiter character.
/// * `close_span` - Source span where mismatch occurred.
///
/// # Returns
/// Two-element `Vec<SpanLabel>` pairing opening and closing locations.
fn delimiter_labels(
    opening: char,
    open_span: Span,
    expected: char,
    close_span: Span,
) -> Vec<SpanLabel> {
    vec![
        SpanLabel::secondary(open_span, format!("opening '{opening}' here")),
        SpanLabel::primary(close_span, format!("expected '{expected}' here")),
    ]
}

/// Converts an optional origin [`Span`] into zero or one primary [`SpanLabel`].
///
/// # Arguments
/// * `span` - Optional origin span.
///
/// # Returns
/// Single-element `Vec<SpanLabel>` when `Some`, or empty `Vec` when `None`.
fn optional_origin_labels(span: Option<Span>) -> Vec<SpanLabel> {
    span.map_or_else(Vec::new, |loc| {
        vec![SpanLabel::primary(loc, "originated here")]
    })
}

/// Closed catalog of remediation hint messages indexed by [`DiagnosticCode`].
#[derive(Clone, Copy)]
enum HintKind {
    /// Unclosed string or raw-string literal (`E0101`).
    UnterminatedLiteral,
    /// Unbalanced delimiter pair (`E0201`).
    MismatchedDelimiter,
    /// Invalid assignment LHS (`E0202`).
    InvalidAssignmentTarget,
    /// File exceeded `< 2,000`-line modular ceiling (`E0707`).
    FileLineLimit,
    /// Banned `#[allow(...)]` attribute (`E0708`).
    ForbiddenLintAllow,
    /// Banned error crate, secondary error enum, or `unwrap` (`E0709`).
    ForbiddenErrorPattern,
    /// Missing Windows MSVC/Clang compiler (`E0801`).
    MsvcNotFound,
    /// Incomplete Windows 10/11 SDK (`E0802`).
    WinSdkIncomplete,
    /// Unsupported target triple/CPU/CRT flag (`E0803`).
    UnsupportedTarget,
    /// Windows PE linker failure (`E0804`).
    PeLinker,
    /// PGO instrumentation/merge failure (`E0805`).
    PgoWorkflow,
    /// Missing WebAssembly `wasi-sdk`/`wasm-ld` (`E0901`).
    WasmToolchain,
    /// Incomplete `wasi-sdk` sysroot (`E0902`).
    WasiSysroot,
    /// `wasm-ld` link failure (`E0903`).
    WasmLinker,
    /// Binaryen `wasm-opt` failure (`E0904`).
    WasmOpt,
    /// `wasm32` 4 `GiB` linear-memory overflow (`E0906`).
    WasmMemLimit,
    /// Host OS operation invoked inside freestanding WASM (`E0908`).
    WasmUnsupportedOp,
    /// Invalid R 4.3+ `|>` pipe extraction RHS (`E1001`).
    PipeExtraction,
    /// `--strict-r46` anti-pattern warning/error (`E1003`).
    StrictR46,
    /// Syntax/builtin gated to a newer R 4.x standard (`E1005`).
    NewerRVersion,
}

impl HintKind {
    /// Returns the static remediation message for this [`HintKind`].
    ///
    /// # Returns
    /// Actionable user-facing remediation string.
    const fn as_str(self) -> &'static str {
        match self {
            Self::UnterminatedLiteral => {
                "add the matching closing quote or raw-string delimiter before end-of-file"
            }
            Self::MismatchedDelimiter => {
                "ensure every '(', '[', '[[', and '{' is closed in LIFO order"
            }
            Self::InvalidAssignmentTarget => {
                "assign to a symbol, string name, or valid replacement call such as `x[i] <- v`"
            }
            Self::FileLineLimit => {
                "decompose the file into focused submodules under 1,200 lines (< 2,000 hard limit)"
            }
            Self::ForbiddenLintAllow => {
                "refactor the underlying item rather than suppressing workspace Clippy lints"
            }
            Self::ForbiddenErrorPattern => {
                "use the unified `rook_error::RookError` (`derive_more`) and `?` propagation without `unwrap` or `anyhow`"
            }
            Self::MsvcNotFound => {
                "install Visual Studio Build Tools ('Desktop development with C++') or LLVM ('clang' / 'clang-cl'), or set ROOK_CC"
            }
            Self::WinSdkIncomplete => {
                "install the Windows 10/11 SDK and MSVC v143+ x64/ARM64 C++ tools via Visual Studio Installer"
            }
            Self::UnsupportedTarget => {
                "pass a supported target triple (e.g., x86_64-pc-windows-msvc, aarch64-pc-windows-msvc), CPU tier (x86-64-v2/v3/v4, native), or CRT mode (md, mt)"
            }
            Self::PeLinker => {
                "verify Windows SDK ucrt/um library paths and CRT linkage (--msvc-crt md vs mt)"
            }
            Self::PgoWorkflow => {
                "install the rustup 'llvm-tools-preview' component so 'llvm-profdata' is available"
            }
            Self::WasmToolchain => {
                "install wasi-sdk (set WASI_SDK_PATH) or LLVM clang + lld ('wasm-ld'), or target wasm32-unknown-unknown for pure-Rust direct .wasm emission"
            }
            Self::WasiSysroot => {
                "point WASI_SDK_PATH to a complete wasi-sdk installation containing share/wasi-sysroot"
            }
            Self::WasmLinker => {
                "check wasm-ld flags, exported kernel symbols, and WASI sysroot library paths"
            }
            Self::WasmOpt => {
                "install Binaryen ('wasm-opt') with SIMD128 / Relaxed-SIMD support or pass --wasm-opt none"
            }
            Self::WasmMemLimit => {
                "reduce vector allocation size below the 32-bit WebAssembly 4 GiB linear-memory ceiling or target 64-bit native / wasm64"
            }
            Self::WasmUnsupportedOp => {
                "use 'rook build --portable' (.rookb) or pure-Rust direct '.wasm' emission inside freestanding WASM sandboxes"
            }
            Self::PipeExtraction => {
                "use an unparenthesized call (`x |> f(a = _)`) or an extraction chain rooted at `_` (`x |> _$col`, `x |> _[[1L]]`)"
            }
            Self::StrictR46 => {
                "adopt R 4.6 best practices (`seq_along`/`seq_len`, `TRUE`/`FALSE`, `vapply`, `stringsAsFactors = FALSE`, `use()`)"
            }
            Self::NewerRVersion => {
                "select a newer R 4.x target standard (e.g., '--std r4.6') or rewrite using compatible syntax"
            }
        }
    }
}

impl RookError {
    /// Returns the deterministic [`DiagnosticCode`] corresponding to this error variant.
    ///
    /// # Returns
    /// Stable [`DiagnosticCode`] (`E0001`..`E1604`).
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
            Self::FileLineLimitExceeded { .. } => DiagnosticCode::FileLineLimitExceeded,
            Self::ForbiddenLintSuppression { .. } => DiagnosticCode::ForbiddenLintSuppression,
            Self::ForbiddenErrorPattern { .. } => DiagnosticCode::ForbiddenErrorPattern,
            Self::PythonQualityGate { .. } => DiagnosticCode::PythonQualityGateFailed,
            Self::ShellQualityGate { .. } => DiagnosticCode::ShellQualityGateFailed,
            Self::WorkspaceMetadataParse { .. } => DiagnosticCode::WorkspaceMetadataParseError,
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
            } => delimiter_labels(*opening, *open_span, *expected, *close_span),
            Self::Ir { span, .. }
            | Self::Runtime { span, .. }
            | Self::RecursionDepthExceeded { span, .. }
            | Self::DeclareConstraintMismatch { span, .. }
            | Self::TailcallNonCallable { span, .. } => optional_origin_labels(*span),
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
            | Self::Codegen { .. }
            | Self::AotBundleCorrupt { .. }
            | Self::NativeKernelAbi { .. }
            | Self::LapackBackend { .. }
            | Self::ToolQualityGate { .. }
            | Self::LitDirective { .. }
            | Self::LitCheckFailure { .. }
            | Self::BenchmarkCliUsage { .. }
            | Self::BenchmarkJsonParse { .. }
            | Self::BenchmarkProcessFailed { .. }
            | Self::BenchmarkParityMismatch { .. }
            | Self::FileLineLimitExceeded { .. }
            | Self::ForbiddenLintSuppression { .. }
            | Self::ForbiddenErrorPattern { .. }
            | Self::PythonQualityGate { .. }
            | Self::ShellQualityGate { .. }
            | Self::WorkspaceMetadataParse { .. }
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
    pub const fn hint(&self) -> Option<&'static str> {
        self.code().remediation_hint()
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

impl DiagnosticCode {
    /// Returns an optional actionable remediation hint associated with this [`DiagnosticCode`].
    ///
    /// # Returns
    /// `Some(&'static str)` when a concrete fix suggestion applies, otherwise `None`.
    #[must_use]
    pub const fn remediation_hint(self) -> Option<&'static str> {
        match self {
            Self::LexerUnterminatedLiteral => Some(HintKind::UnterminatedLiteral.as_str()),
            Self::ParserMismatchedDelimiter => Some(HintKind::MismatchedDelimiter.as_str()),
            Self::ParserInvalidAssignmentTarget => Some(HintKind::InvalidAssignmentTarget.as_str()),
            Self::FileLineLimitExceeded => Some(HintKind::FileLineLimit.as_str()),
            Self::ForbiddenLintSuppression => Some(HintKind::ForbiddenLintAllow.as_str()),
            Self::ForbiddenErrorPattern => Some(HintKind::ForbiddenErrorPattern.as_str()),
            Self::MsvcToolchainNotFound => Some(HintKind::MsvcNotFound.as_str()),
            Self::WindowsSdkIncomplete => Some(HintKind::WinSdkIncomplete.as_str()),
            Self::UnsupportedTargetSpec => Some(HintKind::UnsupportedTarget.as_str()),
            Self::PeLinkerFailed => Some(HintKind::PeLinker.as_str()),
            Self::PgoWorkflowFailed => Some(HintKind::PgoWorkflow.as_str()),
            Self::WasmToolchainNotFound => Some(HintKind::WasmToolchain.as_str()),
            Self::WasiSdkIncomplete => Some(HintKind::WasiSysroot.as_str()),
            Self::WasmLinkerFailed => Some(HintKind::WasmLinker.as_str()),
            Self::WasmOptFailed => Some(HintKind::WasmOpt.as_str()),
            Self::WasmMemoryLimitExceeded => Some(HintKind::WasmMemLimit.as_str()),
            Self::WasmUnsupportedOperation => Some(HintKind::WasmUnsupportedOp.as_str()),
            Self::PipeExtractionInvalid => Some(HintKind::PipeExtraction.as_str()),
            Self::StrictR46AntiPattern => Some(HintKind::StrictR46.as_str()),
            Self::FeatureRequiresNewerRVersion => Some(HintKind::NewerRVersion.as_str()),
            Self::InvalidSpanBounds
            | Self::SpanFileMismatch
            | Self::SourceOffsetOutOfBounds
            | Self::SourceNotCharBoundary
            | Self::SourceFileTooLarge
            | Self::SourceMapCapacityExceeded
            | Self::UnknownFileId
            | Self::UnknownSymbolId
            | Self::SymbolTableCapacityExceeded
            | Self::IoFailure
            | Self::LexerUnexpectedCharacter
            | Self::LexerMalformedLiteral
            | Self::ParserUnexpectedToken
            | Self::UnparserRoundTripMismatch
            | Self::SemaResolutionError
            | Self::IrVerificationFailed
            | Self::CodegenError
            | Self::AotBundleCorrupt
            | Self::NativeKernelAbiMismatch
            | Self::RuntimeError
            | Self::RecursionDepthExceeded
            | Self::LapackBackendFailure
            | Self::ToolQualityGateFailed
            | Self::LitDirectiveError
            | Self::LitCheckFailed
            | Self::BenchmarkCliUsage
            | Self::BenchmarkJsonParse
            | Self::BenchmarkProcessFailed
            | Self::BenchmarkParityMismatch
            | Self::PythonQualityGateFailed
            | Self::ShellQualityGateFailed
            | Self::WorkspaceMetadataParseError
            | Self::WasmModuleInvalid
            | Self::WasmInvalidHandle
            | Self::WasmRuntimeExecFailed
            | Self::WitContractViolation
            | Self::DeclareConstraintMismatch
            | Self::TailcallNonCallable
            | Self::DataFrameRowLengthMismatch
            | Self::TemporalParseInvalid
            | Self::EncodingConversionFailed
            | Self::RegexPatternInvalid
            | Self::InvalidRngSeedState
            | Self::DistributionDomainError
            | Self::OptimizerNonConvergence
            | Self::SingularModelMatrix
            | Self::ConnectionClosedOrInvalid
            | Self::ConnectionModeViolation
            | Self::CsvMalformedRecord
            | Self::RdsFormatCorrupt
            | Self::RdsUnsupportedVersion
            | Self::PackageNotFound
            | Self::NamespaceExportMissing
            | Self::NamespaceCycleDetected
            | Self::NamespaceSealedMutation
            | Self::FfiStaleOrInvalidHandle
            | Self::DynLibLoadFailed
            | Self::NoActiveGraphicsDevice
            | Self::GraphicsViewportInvalid
            | Self::SparseDimensionMismatch
            | Self::ParallelWorkerFault
            | Self::DebuggerCommandInvalid
            | Self::ProfilerAlreadyActive
            | Self::RdSyntaxInvalid
            | Self::LspProtocolError => None,
        }
    }
}
