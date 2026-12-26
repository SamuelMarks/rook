// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-error`.

use core::error::Error as _;
use core::num::NonZeroU32;
use rook_error::{
    BytePos, ColumnNumber, EmptySourceProvider, FileId, LineCol, LineNumber, ResolvedLine,
    RookError, RookResult, SourceProvider, Span, SpanLabel, ensure, render_span_label,
};
use std::path::PathBuf;

/// Mock single-file [`SourceProvider`] for exercising snippet rendering in `rook-error` tests.
struct MockSource {
    /// Registered file identifier.
    file: FileId,
    /// Registered logical file name.
    name: &'static str,
    /// Registered UTF-8 text (single line).
    text: &'static str,
}

impl SourceProvider for MockSource {
    /// Resolves `pos` against the single-line mock buffer.
    ///
    /// # Arguments
    /// * `file` - Queried file identifier.
    /// * `pos` - Queried byte offset.
    ///
    /// # Returns
    /// `Some(ResolvedLine)` when `file == self.file` and `pos` is in range, else `None`.
    fn resolve_line(&self, file: FileId, pos: BytePos) -> Option<ResolvedLine<'_>> {
        if file != self.file {
            return None;
        }
        let prefix = self.text.get(..pos.as_usize())?;
        let col_u32 = u32::try_from(prefix.chars().count()).ok()?.checked_add(1)?;
        let line_col = LineCol::new(LineNumber::MIN, ColumnNumber::from_raw(col_u32)?);
        let end = BytePos::try_from_usize(self.text.len())?;
        let line_bounds = Span::try_new(file, BytePos::ZERO, end).ok()?;
        Some(ResolvedLine {
            file_name: self.name,
            full_source: self.text,
            line_col,
            line_bounds,
            line_text: self.text,
        })
    }
}

/// Asserts code, source chain, and snippet rendering for a batch of [`RookError`] samples.
///
/// # Arguments
/// * `samples` - Slice of `(error, expected_code, expects_io_source)` tuples.
/// * `mock` - Mock source provider used for snippet rendering.
///
/// # Returns
/// `Ok(())` if all variants match expectations.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] on any mismatch.
fn verify_error_batch(
    samples: &[(RookError, &'static str, bool)],
    mock: &MockSource,
) -> RookResult<()> {
    for (err, expected_code, has_source) in samples {
        ensure(err.code().as_str() == *expected_code, "code str")?;
        ensure(err.code().to_string() == *expected_code, "code display")?;
        ensure(err.source().is_some() == *has_source, "error source")?;
        ensure(err.render(mock).contains(expected_code), "mock render")?;
        ensure(
            err.render(&EmptySourceProvider).contains(expected_code),
            "empty render",
        )?;
    }
    Ok(())
}

/// Verifies `ensure` true and false branches.
#[test]
fn ensure_covers_true_and_false_branches() -> RookResult<()> {
    ensure(true, "ok")?;
    ensure(ensure(false, "boom").is_err(), "false must error")
}

/// Verifies all coordinate newtypes and [`Span`] validation/merging branches.
#[test]
fn span_and_coordinate_primitives_cover_all_branches() -> RookResult<()> {
    ensure(FileId::from_raw(0).is_none(), "zero FileId invalid")?;
    let f1 = FileId::from_non_zero(NonZeroU32::MIN);
    let f2 = FileId::from_raw(2).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    ensure(f1 == FileId::MIN, "f1 == MIN")?;
    ensure(f1 != f2, "distinct file ids")?;
    ensure(f1.raw() == 1, "raw == 1")?;
    ensure(f1.to_string() == "file#1", "FileId display")?;

    ensure(BytePos::default() == BytePos::ZERO, "default BytePos")?;
    let b4 = BytePos::new(4);
    ensure(b4.raw() == 4, "b4 raw")?;
    ensure(b4.as_usize() == 4, "b4 usize")?;
    ensure(b4.to_string() == "4", "b4 display")?;
    ensure(
        BytePos::try_from_usize(10) == Some(BytePos::new(10)),
        "try_from_usize ok",
    )?;
    ensure(BytePos::try_from_usize(usize::MAX).is_none(), "usize::MAX")?;
    ensure(b4.checked_add(3) == Some(BytePos::new(7)), "checked_add ok")?;
    ensure(BytePos::new(u32::MAX).checked_add(1).is_none(), "overflow")?;

    ensure(LineNumber::from_raw(0).is_none(), "line 0")?;
    ensure(ColumnNumber::from_raw(0).is_none(), "col 0")?;
    let ln = LineNumber::from_raw(3).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let col = ColumnNumber::from_raw(5).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    ensure(ln.raw() == 3, "ln raw")?;
    ensure(col.raw() == 5, "col raw")?;
    ensure(LineCol::new(ln, col).to_string() == "3:5", "LineCol fmt")?;

    let pt = Span::point(f1, b4);
    ensure(pt.is_empty(), "point span empty")?;
    ensure(pt.len_bytes() == 0, "point len 0")?;
    ensure(pt.file() == f1, "pt file")?;
    ensure(pt.start() == b4, "pt start")?;
    ensure(pt.end() == b4, "pt end")?;
    ensure(pt.to_string() == "file#1:4..4", "pt fmt")?;

    let s_early = Span::try_new(f1, BytePos::new(1), BytePos::new(3))?;
    let s_late = Span::try_new(f1, BytePos::new(2), BytePos::new(8))?;
    ensure(!s_early.is_empty(), "non-empty span")?;
    ensure(s_early.len_bytes() == 2, "len 2")?;
    ensure(s_early.merge(s_late)? == s_late.merge(s_early)?, "merge")?;
    ensure(
        Span::try_new(f1, BytePos::new(9), BytePos::new(2)).is_err(),
        "reversed span bounds",
    )?;
    ensure(
        s_early.merge(Span::point(f2, BytePos::ZERO)).is_err(),
        "cross-file span merge",
    )
}

/// Verifies [`EmptySourceProvider`] returns `None`.
#[test]
fn empty_source_provider_returns_none() -> RookResult<()> {
    let empty = EmptySourceProvider;
    ensure(
        empty.resolve_line(FileId::MIN, BytePos::ZERO).is_none(),
        "empty resolve_line",
    )
}

/// Verifies source and I/O variants of [`RookError`].
#[test]
fn source_and_io_error_variants_cover_all_arms() -> RookResult<()> {
    let f1 = FileId::MIN;
    let f2 = FileId::from_raw(2).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let mock = MockSource {
        file: f1,
        name: "demo.R",
        text: "x <- (1 + 2]",
    };
    let bare_io: RookError = std::io::Error::other("disk offline").into();
    let path_io = RookError::io_with_path("missing.R", std::io::Error::other("not found"));
    ensure(path_io.to_string().contains("('missing.R')"), "io path")?;

    let batch = vec![
        (
            RookError::InvalidSpanBounds {
                file: f1,
                start: BytePos::new(5),
                end: BytePos::new(2),
            },
            "E0001",
            false,
        ),
        (
            RookError::SpanFileMismatch {
                left: f1,
                right: f2,
            },
            "E0002",
            false,
        ),
        (
            RookError::SourceOffsetOutOfBounds {
                file: f1,
                offset: BytePos::new(50),
                len: 12,
            },
            "E0003",
            false,
        ),
        (
            RookError::SourceNotCharBoundary {
                file: f1,
                offset: BytePos::new(1),
            },
            "E0004",
            false,
        ),
        (
            RookError::SourceFileTooLarge {
                name: "huge.R".into(),
                size: 100,
                max_bytes: 50,
            },
            "E0005",
            false,
        ),
        (
            RookError::SourceMapCapacityExceeded {
                name: "extra.R".into(),
                max_files: 4,
            },
            "E0006",
            false,
        ),
        (RookError::UnknownFileId { file: f2 }, "E0007", false),
        (RookError::UnknownSymbolId { raw_id: 99 }, "E0008", false),
        (
            RookError::SymbolTableCapacityExceeded { max_symbols: 8 },
            "E0009",
            false,
        ),
        (bare_io, "E0010", true),
        (path_io, "E0010", true),
    ];
    verify_error_batch(&batch, &mock)
}

/// Verifies lexer, parser, unparser, and semantic variants of [`RookError`].
#[test]
fn frontend_error_variants_cover_all_arms() -> RookResult<()> {
    let f1 = FileId::MIN;
    let span = Span::try_new(f1, BytePos::new(5), BytePos::new(8))?;
    let zero_span = Span::point(f1, BytePos::new(12));
    let overflow_span = Span::try_new(f1, BytePos::new(9), BytePos::new(99))?;
    let mock = MockSource {
        file: f1,
        name: "demo.R",
        text: "x <- (1 + 2]",
    };

    let batch = vec![
        (
            RookError::LexerUnexpectedCharacter { ch: '@', span },
            "E0100",
            false,
        ),
        (
            RookError::LexerUnterminatedLiteral {
                kind: "raw string",
                span: zero_span,
            },
            "E0101",
            false,
        ),
        (
            RookError::LexerMalformedLiteral {
                reason: "bad hex".into(),
                span: overflow_span,
            },
            "E0102",
            false,
        ),
        (
            RookError::ParserUnexpectedToken {
                found: "']'".into(),
                expected: "')'".into(),
                span,
            },
            "E0200",
            false,
        ),
        (
            RookError::ParserMismatchedDelimiter {
                opening: '(',
                open_span: Span::try_new(f1, BytePos::new(5), BytePos::new(6))?,
                expected: ')',
                close_span: Span::try_new(f1, BytePos::new(11), BytePos::new(12))?,
            },
            "E0201",
            false,
        ),
        (
            RookError::ParserInvalidAssignmentTarget {
                reason: "literal",
                span,
            },
            "E0202",
            false,
        ),
        (
            RookError::UnparserRoundTripMismatch {
                detail: "diff".into(),
                span,
            },
            "E0250",
            false,
        ),
        (
            RookError::Sema {
                message: "bad pipe".into(),
                span,
            },
            "E0300",
            false,
        ),
    ];
    verify_error_batch(&batch, &mock)
}

/// Verifies IR, codegen, runtime, and tooling variants of [`RookError`].
#[test]
fn backend_runtime_and_tool_error_variants_cover_all_arms() -> RookResult<()> {
    let f1 = FileId::MIN;
    let f2 = FileId::from_raw(2).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let span = Span::try_new(f1, BytePos::new(5), BytePos::new(8))?;
    let mock = MockSource {
        file: f1,
        name: "demo.R",
        text: "x <- (1 + 2]",
    };

    let batch = vec![
        (
            RookError::Ir {
                stage: "HLRIR",
                message: "dom".into(),
                span: Some(span),
            },
            "E0400",
            false,
        ),
        (
            RookError::Ir {
                stage: "RIR",
                message: "term".into(),
                span: None,
            },
            "E0400",
            false,
        ),
        (
            RookError::Codegen {
                message: "mlir".into(),
            },
            "E0500",
            false,
        ),
        (
            RookError::AotBundleCorrupt {
                reason: "bad checksum".into(),
            },
            "E0501",
            false,
        ),
        (
            RookError::Runtime {
                message: "unbound".into(),
                span: Some(span),
            },
            "E0600",
            false,
        ),
        (
            RookError::Runtime {
                message: "stack".into(),
                span: None,
            },
            "E0600",
            false,
        ),
        (
            RookError::ToolQualityGate {
                tool: "doc",
                message: "missing".into(),
            },
            "E0700",
            false,
        ),
        (
            RookError::LitDirective {
                path: PathBuf::from("t.R"),
                line: 2,
                message: "bad".into(),
            },
            "E0701",
            false,
        ),
        (
            RookError::LitCheckFailure {
                path: PathBuf::from("t.R"),
                message: "fail".into(),
            },
            "E0702",
            false,
        ),
    ];
    verify_error_batch(&batch, &mock)?;

    let unmapped = RookError::Sema {
        message: "other file".into(),
        span: Span::point(f2, BytePos::ZERO),
    }
    .render(&mock);
    ensure(unmapped.contains("file#2:0..0"), "unmapped file fallback")?;

    let oob = RookError::Sema {
        message: "oob".into(),
        span: Span::point(f1, BytePos::new(999)),
    }
    .render(&mock);
    ensure(oob.contains("file#1:999..999"), "oob pos fallback")?;

    let empty_lbl = render_span_label(&SpanLabel::primary(span, ""), &mock);
    ensure(empty_lbl.contains("^^^"), "empty message primary carets")
}

/// Verifies differential benchmarking variants (`E0703`..`E0706`) of [`RookError`].
#[test]
fn benchmark_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "bench.R",
        text: "print(1L)",
    };
    let batch = vec![
        (
            RookError::BenchmarkCliUsage {
                message: "missing flag".into(),
            },
            "E0703",
            false,
        ),
        (
            RookError::BenchmarkJsonParse {
                context: "run.json".into(),
                message: "bad median".into(),
            },
            "E0704",
            false,
        ),
        (
            RookError::BenchmarkProcessFailed {
                binary: PathBuf::from("Rscript"),
                exit_code: 1,
                stderr: "boom".into(),
            },
            "E0705",
            false,
        ),
        (
            RookError::BenchmarkParityMismatch {
                workload_path: PathBuf::from("01_mandelbrot.R"),
                details: "stdout differed".into(),
            },
            "E0706",
            false,
        ),
    ];
    verify_error_batch(&batch, &mock)
}

/// Verifies Windows MSVC, SDK, target-spec, PE linker, and PGO variants (`E0801`..`E0805`) of [`RookError`].
#[test]
fn msvc_and_pgo_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "msvc.R",
        text: "x <- 42L",
    };
    let batch = vec![
        (
            RookError::MsvcToolchainNotFound {
                searched_locations: "PATH, vswhere".into(),
                reason: "no compiler".into(),
            },
            "E0801",
            false,
        ),
        (
            RookError::WindowsSdkIncomplete {
                component: "ucrt",
                detail: "ucrt.lib missing".into(),
            },
            "E0802",
            false,
        ),
        (
            RookError::UnsupportedTargetSpec {
                flag: "--target-cpu",
                value: "pentium2".into(),
                supported: "x86-64-v2, x86-64-v3, x86-64-v4, native",
            },
            "E0803",
            false,
        ),
        (
            RookError::PeLinkerFailed {
                linker: PathBuf::from("lld-link.exe"),
                exit_code: 1181,
                stderr: "LNK1181: cannot open input file".into(),
            },
            "E0804",
            false,
        ),
        (
            RookError::PgoWorkflowFailed {
                stage: "merge",
                detail: "no profraw files".into(),
            },
            "E0805",
            false,
        ),
    ];
    for (err, _, _) in &batch {
        ensure(
            err.hint().is_some(),
            "E08xx variants provide remediation hints",
        )?;
        ensure(
            err.labels().is_empty(),
            "E08xx variants have empty span labels",
        )?;
    }
    verify_error_batch(&batch, &mock)
}

/// Verifies native kernel ABI (`E0502`), recursion depth (`E0601`), and `LAPACK` (`E0602`) variants.
#[test]
fn kernel_recursion_and_lapack_error_variants_cover_all_arms() -> RookResult<()> {
    let f1 = FileId::MIN;
    let span = Span::try_new(f1, BytePos::new(5), BytePos::new(8))?;
    let mock = MockSource {
        file: f1,
        name: "demo.R",
        text: "x <- (1 + 2]",
    };
    let batch = vec![
        (
            RookError::NativeKernelAbi {
                symbol: "rook_fn_mandelbrot".into(),
                reason: "arity mismatch".into(),
            },
            "E0502",
            false,
        ),
        (
            RookError::RecursionDepthExceeded {
                limit: 5000,
                span: Some(span),
            },
            "E0601",
            false,
        ),
        (
            RookError::RecursionDepthExceeded {
                limit: 5000,
                span: None,
            },
            "E0601",
            false,
        ),
        (
            RookError::LapackBackend {
                routine: "dpotrf",
                info: 3,
                detail: "leading minor of order 3 is not positive definite".into(),
            },
            "E0602",
            false,
        ),
    ];
    verify_error_batch(&batch, &mock)
}

/// Verifies hinted WebAssembly toolchain, memory, and sandbox variants (`E0901`..`E0904`, `E0906`, `E0908`).
#[test]
fn wasm_toolchain_and_memory_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "wasm.R",
        text: "x <- 1.0 + 2.0",
    };
    let hinted_batch = vec![
        (
            RookError::WasmToolchainNotFound {
                searched_locations: "WASI_SDK_PATH, PATH".into(),
                reason: "no wasm-ld".into(),
            },
            "E0901",
            false,
        ),
        (
            RookError::WasiSdkIncomplete {
                component: "crt1-command.o",
                detail: "missing startup object".into(),
            },
            "E0902",
            false,
        ),
        (
            RookError::WasmLinkerFailed {
                linker: PathBuf::from("wasm-ld"),
                exit_code: 1,
                stderr: "undefined symbol".into(),
            },
            "E0903",
            false,
        ),
        (
            RookError::WasmOptFailed {
                binary: PathBuf::from("wasm-opt"),
                exit_code: 2,
                stderr: "SIMD disabled".into(),
            },
            "E0904",
            false,
        ),
        (
            RookError::WasmMemoryLimitExceeded {
                requested_bytes: 5_000_000_000,
                max_bytes: 4_294_967_296,
            },
            "E0906",
            false,
        ),
        (
            RookError::WasmUnsupportedOperation {
                operation: "spawn_external_linker",
                detail: "std::process::Command unavailable".into(),
            },
            "E0908",
            false,
        ),
    ];
    for (err, _, _) in &hinted_batch {
        ensure(err.hint().is_some(), "hinted E09xx variants provide hints")?;
        ensure(err.labels().is_empty(), "E09xx variants have empty labels")?;
    }
    verify_error_batch(&hinted_batch, &mock)
}

/// Verifies unhinted WebAssembly module, handle, runtime, and WIT variants (`E0905`, `E0907`, `E0909`, `E0910`).
#[test]
fn wasm_module_handle_and_wit_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "wasm.R",
        text: "x <- 1.0 + 2.0",
    };
    let unhinted_batch = vec![
        (
            RookError::WasmModuleInvalid {
                section: "code",
                reason: "type mismatch on operand stack".into(),
            },
            "E0905",
            false,
        ),
        (
            RookError::WasmInvalidHandle {
                kind: "session",
                raw_handle: 0,
                reason: "zero handle is reserved",
            },
            "E0907",
            false,
        ),
        (
            RookError::WasmRuntimeExecFailed {
                runtime: PathBuf::from("wasmtime"),
                exit_code: 134,
                stderr: "wasm trap: unreachable".into(),
            },
            "E0909",
            false,
        ),
        (
            RookError::WitContractViolation {
                artifact: "share/wit/rook.wit".into(),
                message: "missing doc comment".into(),
            },
            "E0910",
            false,
        ),
    ];
    for (err, _, _) in &unhinted_batch {
        ensure(err.hint().is_none(), "unhinted E09xx variants return None")?;
        ensure(err.labels().is_empty(), "E09xx variants have empty labels")?;
    }
    verify_error_batch(&unhinted_batch, &mock)
}

/// Verifies R 4.6 language variants (`E1001`..`E1004`).
#[test]
fn r46_language_error_variants_cover_all_arms() -> RookResult<()> {
    let f1 = FileId::MIN;
    let span = Span::try_new(f1, BytePos::new(0), BytePos::new(4))?;
    let mock = MockSource {
        file: f1,
        name: "r46.R",
        text: "x |> _$col",
    };

    let spanned_hinted = vec![
        (
            RookError::PipeExtractionInvalid {
                reason: "bare '_' on pipe RHS".into(),
                span,
            },
            "E1001",
            false,
        ),
        (
            RookError::StrictR46AntiPattern {
                rule: "ColonLengthHazard",
                message: "prefer seq_along(x) over 1:length(x)".into(),
                span,
            },
            "E1003",
            false,
        ),
    ];
    for (err, _, _) in &spanned_hinted {
        ensure(err.hint().is_some(), "E1001 and E1003 carry hints")?;
        ensure(
            err.labels().len() == 1,
            "E1001 and E1003 carry primary span",
        )?;
    }
    verify_error_batch(&spanned_hinted, &mock)?;

    let opt_spanned = vec![
        (
            RookError::DeclareConstraintMismatch {
                target: "x".into(),
                detail: "expected double, got character".into(),
                span: Some(span),
            },
            "E1002",
            false,
        ),
        (
            RookError::TailcallNonCallable {
                actual_type: "integer".into(),
                span: Some(span),
            },
            "E1004",
            false,
        ),
    ];
    for (err, _, _) in &opt_spanned {
        ensure(err.hint().is_none(), "E1002/E1004 unhinted")?;
        ensure(err.labels().len() == 1, "Some(span) produces 1 label")?;
    }
    verify_error_batch(&opt_spanned, &mock)?;

    let unspanned_batch = vec![
        (
            RookError::DeclareConstraintMismatch {
                target: "x".into(),
                detail: "contains NA".into(),
                span: None,
            },
            "E1002",
            false,
        ),
        (
            RookError::TailcallNonCallable {
                actual_type: "NULL".into(),
                span: None,
            },
            "E1004",
            false,
        ),
    ];
    for (err, _, _) in &unspanned_batch {
        ensure(err.hint().is_none(), "unhinted E10xx returns None")?;
        ensure(err.labels().is_empty(), "unspanned E10xx has 0 labels")?;
    }
    verify_error_batch(&unspanned_batch, &mock)
}

/// Verifies tabular, temporal, encoding, and regex variants (`E1101`..`E1104`).
#[test]
fn r46_tabular_and_text_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "r46.R",
        text: "x |> _$col",
    };
    let unspanned_batch = vec![
        (
            RookError::DataFrameRowLengthMismatch {
                expected_rows: 3,
                column: "y".into(),
                actual_rows: 2,
            },
            "E1101",
            false,
        ),
        (
            RookError::TemporalParseInvalid {
                domain: "Date",
                input: "not-a-date".into(),
            },
            "E1102",
            false,
        ),
        (
            RookError::EncodingConversionFailed {
                from_enc: "UTF-8".into(),
                to_enc: "ASCII".into(),
                detail: "non-ASCII byte at 0".into(),
            },
            "E1103",
            false,
        ),
        (
            RookError::RegexPatternInvalid {
                engine: "PCRE",
                pattern: "[unclosed".into(),
                reason: "missing ']'".into(),
            },
            "E1104",
            false,
        ),
    ];
    for (err, _, _) in &unspanned_batch {
        ensure(err.hint().is_none(), "unhinted E10xx..E11xx returns None")?;
        ensure(
            err.labels().is_empty(),
            "unspanned E10xx..E11xx has 0 labels",
        )?;
    }
    verify_error_batch(&unspanned_batch, &mock)
}

/// Verifies statistical and connection/RDS variants (`E1201`..`E1305`).
#[test]
fn r46_stats_and_connection_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "r46.R",
        text: "x |> _$col",
    };
    let unspanned_batch = vec![
        (
            RookError::InvalidRngSeedState {
                reason: "seed length must be >= 3".into(),
            },
            "E1201",
            false,
        ),
        (
            RookError::DistributionDomainError {
                distribution: "norm",
                detail: "sd < 0".into(),
            },
            "E1202",
            false,
        ),
        (
            RookError::OptimizerNonConvergence {
                method: "uniroot",
                iterations: 1000,
                detail: "opposite signs required".into(),
            },
            "E1203",
            false,
        ),
        (
            RookError::SingularModelMatrix {
                model: "lm.fit",
                rank: 1,
                columns: 2,
            },
            "E1204",
            false,
        ),
    ];
    for (err, _, _) in &unspanned_batch {
        ensure(err.hint().is_none(), "unhinted E12xx returns None")?;
        ensure(err.labels().is_empty(), "unspanned E12xx has 0 labels")?;
    }
    verify_error_batch(&unspanned_batch, &mock)
}

/// Verifies connection, RDS, and package namespace variants (`E1301`..`E1406`).
#[test]
fn r46_io_rds_and_namespace_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "r46.R",
        text: "x |> _$col",
    };
    let unspanned_batch = vec![
        (
            RookError::ConnectionClosedOrInvalid {
                raw_handle: 7,
                reason: "closed",
            },
            "E1301",
            false,
        ),
        (
            RookError::ConnectionModeViolation {
                operation: "write",
                mode: "r".into(),
            },
            "E1302",
            false,
        ),
        (
            RookError::CsvMalformedRecord {
                line: 42,
                detail: "unterminated quote".into(),
            },
            "E1303",
            false,
        ),
        (
            RookError::RdsFormatCorrupt {
                offset: 16,
                reason: "bad magic".into(),
            },
            "E1304",
            false,
        ),
        (
            RookError::RdsUnsupportedVersion { version: 99 },
            "E1305",
            false,
        ),
        (
            RookError::PackageNotFound {
                package: "nonexistent".into(),
            },
            "E1401",
            false,
        ),
        (
            RookError::NamespaceExportMissing {
                package: "stats".into(),
                symbol: "secret".into(),
            },
            "E1402",
            false,
        ),
        (
            RookError::NamespaceCycleDetected {
                cycle_path: "a -> b -> a".into(),
            },
            "E1403",
            false,
        ),
        (
            RookError::NamespaceSealedMutation {
                target: "base".into(),
            },
            "E1404",
            false,
        ),
        (
            RookError::FfiStaleOrInvalidHandle {
                raw_handle: 0,
                reason: "zero",
            },
            "E1405",
            false,
        ),
        (
            RookError::DynLibLoadFailed {
                library: "ext.so".into(),
                detail: "file not found".into(),
            },
            "E1406",
            false,
        ),
    ];
    for (err, _, _) in &unspanned_batch {
        ensure(err.hint().is_none(), "unhinted E13xx..E14xx returns None")?;
        ensure(
            err.labels().is_empty(),
            "unspanned E13xx..E14xx has 0 labels",
        )?;
    }
    verify_error_batch(&unspanned_batch, &mock)
}

/// Verifies graphics, parallel, debugger, Rd, and LSP variants (`E1501`..`E1604`).
#[test]
fn r46_graphics_and_tooling_error_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "r46.R",
        text: "x |> _$col",
    };
    let unspanned_batch = vec![
        (
            RookError::NoActiveGraphicsDevice { operation: "lines" },
            "E1501",
            false,
        ),
        (
            RookError::GraphicsViewportInvalid {
                detail: "width <= 0".into(),
            },
            "E1502",
            false,
        ),
        (
            RookError::SparseDimensionMismatch {
                detail: "non-monotonic column pointers".into(),
            },
            "E1503",
            false,
        ),
        (
            RookError::ParallelWorkerFault {
                worker_id: 2,
                message: "task error".into(),
            },
            "E1504",
            false,
        ),
        (
            RookError::DebuggerCommandInvalid {
                command: "xyz".into(),
            },
            "E1601",
            false,
        ),
        (
            RookError::ProfilerAlreadyActive {
                detail: "already sampling".into(),
            },
            "E1602",
            false,
        ),
        (
            RookError::RdSyntaxInvalid {
                source_name: "lm.Rd".into(),
                line: 10,
                reason: "unclosed \\arguments".into(),
            },
            "E1603",
            false,
        ),
        (
            RookError::LspProtocolError {
                message: "missing Content-Length".into(),
            },
            "E1604",
            false,
        ),
    ];
    for (err, _, _) in &unspanned_batch {
        ensure(err.hint().is_none(), "unhinted E1xxx returns None")?;
        ensure(err.labels().is_empty(), "unspanned E1xxx has 0 labels")?;
    }
    verify_error_batch(&unspanned_batch, &mock)
}

/// Verifies `E1005` (`FeatureRequiresNewerRVersion`) and all 7 `RLanguageVersion` tiers.
#[test]
fn r_language_version_and_e1005_cover_all_arms() -> RookResult<()> {
    let f1 = FileId::MIN;
    let span = Span::try_new(f1, BytePos::new(0), BytePos::new(4))?;
    let mock = MockSource {
        file: f1,
        name: "r46.R",
        text: "x |> _$col",
    };
    let ver_err = RookError::FeatureRequiresNewerRVersion {
        feature: "native pipe operator '|>'",
        required: rook_error::RLanguageVersion::R4_1,
        selected: rook_error::RLanguageVersion::R4_0,
        span,
    };
    ensure(
        ver_err.code() == rook_error::DiagnosticCode::FeatureRequiresNewerRVersion
            && ver_err.code().as_str() == "E1005"
            && ver_err.hint().is_some()
            && ver_err.labels().len() == 1
            && ver_err.render(&mock).contains("requires R 4.1"),
        "E1005 FeatureRequiresNewerRVersion metadata and rendering",
    )?;
    for tier in rook_error::RLanguageVersion::ALL {
        let parsed = rook_error::RLanguageVersion::from_token(tier.as_token())?;
        let parsed_disp = rook_error::RLanguageVersion::from_token(tier.display_name())?;
        ensure(
            parsed == tier
                && parsed_disp == tier
                && tier.to_string() == tier.display_name()
                && !tier.minor_patch_str().is_empty()
                && !tier.release_ymd().0.is_empty()
                && tier.version_banner().contains("4.")
                && tier.supports(rook_error::RLanguageVersion::R4_0),
            "RLanguageVersion round-trip across all 7 tiers",
        )?;
    }
    ensure(
        rook_error::RLanguageVersion::default() == rook_error::RLanguageVersion::R4_6
            && rook_error::RLanguageVersion::from_token("4.3")?
                == rook_error::RLanguageVersion::R4_3
            && !rook_error::RLanguageVersion::R4_0.supports(rook_error::RLanguageVersion::R4_1)
            && rook_error::RLanguageVersion::from_token("r3.6").is_err(),
        "RLanguageVersion default, bare minor token, ordering, and rejection",
    )
}

/// Verifies multi-language quality-gate, file-line-budget, and metadata variants (`E0707`..`E0712`).
#[test]
fn refactor_quality_and_workspace_metadata_variants_cover_all_arms() -> RookResult<()> {
    let mock = MockSource {
        file: FileId::MIN,
        name: "big.rs",
        text: "fn demo() {}",
    };
    let hinted = vec![
        (
            RookError::FileLineLimitExceeded {
                path: PathBuf::from("crates/demo/src/big.rs"),
                observed_lines: 2050,
                max_lines: 1999,
            },
            "E0707",
            false,
        ),
        (
            RookError::ForbiddenLintSuppression {
                path: PathBuf::from("crates/demo/src/big.rs"),
                line: 4,
                lint: "clippy::too_many_lines".into(),
            },
            "E0708",
            false,
        ),
        (
            RookError::ForbiddenErrorPattern {
                path: PathBuf::from("crates/demo/src/big.rs"),
                line: 12,
                pattern: ".unwrap()",
            },
            "E0709",
            false,
        ),
    ];
    for (err, _, _) in &hinted {
        ensure(err.hint().is_some(), "E0707..E0709 provide hints")?;
        ensure(err.labels().is_empty(), "E0707..E0709 unspanned")?;
    }
    verify_error_batch(&hinted, &mock)?;

    let unhinted = vec![
        (
            RookError::PythonQualityGate {
                stage: "coverage",
                detail: "missed branch in cli.py".into(),
            },
            "E0710",
            false,
        ),
        (
            RookError::ShellQualityGate {
                stage: "shellcheck",
                detail: "SC2086 unquoted variable".into(),
            },
            "E0711",
            false,
        ),
        (
            RookError::WorkspaceMetadataParse {
                context: "Cargo.toml".into(),
                detail: "missing workspace.members".into(),
            },
            "E0712",
            false,
        ),
    ];
    for (err, _, _) in &unhinted {
        ensure(err.hint().is_none(), "E0710..E0712 unhinted")?;
        ensure(err.labels().is_empty(), "E0710..E0712 unspanned")?;
    }
    verify_error_batch(&unhinted, &mock)
}
