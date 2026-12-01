// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and branch-coverage tests for `rook-source`.

use rook_error::{RookError, RookResult, SourceProvider, ensure, render_span_label};
use rook_source::{
    BytePos, FileId, LineIndex, LineNumber, SourceMap, SourceOrigin, Span, SpanLabel, SymbolId,
    SymbolInterner,
};
use std::fs;

/// Verifies [`LineIndex`] across empty files, LF, CRLF, multi-byte UTF-8, and error branches.
#[test]
fn line_index_handles_empty_lf_crlf_multibyte_and_errors() -> RookResult<()> {
    let f1 = FileId::MIN;
    let l1 = LineNumber::MIN;
    let l2 = LineNumber::from_raw(2).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let l3 = LineNumber::from_raw(3).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    let l4 = LineNumber::from_raw(4).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;

    // Empty file exercises `trimmed_end == start` on both LF and CR checks.
    let empty_idx = LineIndex::new("empty.R", "")?;
    let empty_line = empty_idx
        .line_span(f1, "", l1)
        .ok_or(RookError::UnknownFileId { file: f1 })?;
    ensure(empty_line.is_empty(), "empty file line 1 is empty")?;

    let cr = char::from(0x0D);
    let lf = char::from(0x0A);
    let text = format!("α <- 1{cr}{lf}y <- 2{lf}z");
    let idx = LineIndex::new("sample.R", &text)?;
    ensure(idx.line_count() == 3, "3 lines")?;
    ensure(idx.source_len() == 17, "17 bytes")?;

    ensure(
        idx.line_col(f1, &text, BytePos::ZERO)?.to_string() == "1:1",
        "1:1",
    )?;
    ensure(
        idx.line_col(f1, &text, BytePos::new(2))?.to_string() == "1:2",
        "1:2",
    )?;

    ensure(
        matches!(
            idx.line_col(f1, &text, BytePos::new(1)),
            Err(RookError::SourceNotCharBoundary { .. })
        ),
        "mid UTF-8 byte must fail",
    )?;
    ensure(
        matches!(
            idx.line_col(f1, &text, BytePos::new(99)),
            Err(RookError::SourceOffsetOutOfBounds { .. })
        ),
        "oob byte must fail",
    )?;

    let s1 = idx
        .line_span(f1, &text, l1)
        .ok_or(RookError::UnknownFileId { file: f1 })?;
    ensure(
        text.get(s1.start().as_usize()..s1.end().as_usize()) == Some("α <- 1"),
        "line 1 text",
    )?;

    let s2 = idx
        .line_span(f1, &text, l2)
        .ok_or(RookError::UnknownFileId { file: f1 })?;
    ensure(
        text.get(s2.start().as_usize()..s2.end().as_usize()) == Some("y <- 2"),
        "line 2 text",
    )?;

    let s3 = idx
        .line_span(f1, &text, l3)
        .ok_or(RookError::UnknownFileId { file: f1 })?;
    ensure(
        text.get(s3.start().as_usize()..s3.end().as_usize()) == Some("z"),
        "line 3 text",
    )?;
    ensure(
        idx.line_span(f1, &text, l4).is_none(),
        "line 4 out of range",
    )?;

    let cr_eof = format!("abc{cr}");
    let cr_idx = LineIndex::new("cr.R", &cr_eof)?;
    let cr_span = cr_idx
        .line_span(f1, &cr_eof, l1)
        .ok_or(RookError::UnknownFileId { file: f1 })?;
    ensure(cr_span.len_bytes() == 3, "CR stripped")?;

    let empty_mid = format!("a{lf}{lf}b");
    let empty_mid_idx = LineIndex::new("mid.R", &empty_mid)?;
    let mid_span = empty_mid_idx
        .line_span(f1, &empty_mid, l2)
        .ok_or(RookError::UnknownFileId { file: f1 })?;
    ensure(mid_span.is_empty(), "empty middle line")?;

    ensure(
        matches!(
            LineIndex::with_max_bytes("tiny.R", "abcdef", 3),
            Err(RookError::SourceFileTooLarge { .. })
        ),
        "oversized buffer",
    )
}

/// Verifies [`SourceMap`] virtual files and [`SourceFile::slice`] error paths.
#[test]
fn source_map_virtual_and_slice_validation() -> RookResult<()> {
    let mut map = SourceMap::default();
    ensure(map.is_empty(), "initially empty")?;
    ensure(map.file_count() == 0, "0 files")?;

    let f_empty = map.add_virtual_file("<empty>", "")?;
    ensure(!map.is_empty(), "non-empty map")?;
    ensure(map.file_count() == 1, "1 file")?;
    let sf_empty = map.get_file(f_empty)?;
    ensure(sf_empty.is_empty(), "empty file")?;
    ensure(sf_empty.id() == f_empty, "id")?;
    ensure(sf_empty.name() == "<empty>", "name")?;
    ensure(sf_empty.origin() == &SourceOrigin::Virtual, "origin")?;
    ensure(sf_empty.as_str().is_empty(), "as_str")?;
    ensure(sf_empty.as_bytes().is_empty(), "as_bytes")?;
    ensure(sf_empty.len_bytes() == 0, "len_bytes")?;

    let lf = char::from(0x0A);
    let f_code = map.add_virtual_file("calc.R", format!("β <- 10 + 20{lf}"))?;
    let sf_code = map.get_file(f_code)?;
    ensure(!sf_code.is_empty(), "non-empty file")?;

    let valid_span = Span::try_new(f_code, BytePos::ZERO, BytePos::new(2))?;
    ensure(sf_code.slice(valid_span)? == "β", "slice beta")?;

    ensure(
        matches!(
            sf_code.slice(Span::point(f_empty, BytePos::ZERO)),
            Err(RookError::SpanFileMismatch { .. })
        ),
        "wrong file",
    )?;
    ensure(
        matches!(
            sf_code.slice(Span::try_new(f_code, BytePos::ZERO, BytePos::new(100))?),
            Err(RookError::SourceOffsetOutOfBounds { .. })
        ),
        "oob slice",
    )?;
    ensure(
        matches!(
            sf_code.slice(Span::try_new(f_code, BytePos::new(1), BytePos::new(2))?),
            Err(RookError::SourceNotCharBoundary { .. })
        ),
        "bad start char boundary",
    )?;
    ensure(
        matches!(
            sf_code.slice(Span::try_new(f_code, BytePos::ZERO, BytePos::new(1))?),
            Err(RookError::SourceNotCharBoundary { .. })
        ),
        "bad end char boundary",
    )
}

/// Verifies [`SourceProvider`], disk loading, and capacity/size limits on [`SourceMap`].
#[test]
fn source_map_provider_disk_and_limits() -> RookResult<()> {
    let mut map = SourceMap::new();
    let lf = char::from(0x0A);
    let f_code = map.add_virtual_file("calc.R", format!("β <- 10 + 20{lf}"))?;
    let valid_span = Span::try_new(f_code, BytePos::ZERO, BytePos::new(2))?;

    ensure(map.resolve_line(f_code, BytePos::ZERO).is_some(), "valid")?;
    ensure(
        map.resolve_line(f_code, BytePos::new(1)).is_none(),
        "mid-char pos",
    )?;

    let unknown_id = FileId::from_raw(999).ok_or(RookError::UnknownFileId { file: f_code })?;
    ensure(map.get_file(unknown_id).is_err(), "unknown file")?;
    ensure(
        map.resolve_line(unknown_id, BytePos::ZERO).is_none(),
        "unknown resolve_line",
    )?;

    ensure(
        render_span_label(&SpanLabel::primary(valid_span, ""), &map).contains("--> calc.R:1:1"),
        "blank label",
    )?;
    ensure(
        render_span_label(&SpanLabel::secondary(valid_span, "sym"), &map).contains("~ sym"),
        "secondary label",
    )?;

    let temp_dir = std::env::temp_dir();
    let temp_path = temp_dir.join("rook_source_test_sample.R");
    fs::write(&temp_path, format!("z <- 42L{lf}"))?;
    let f_disk = map.load_disk_file(&temp_path)?;
    let _ = fs::remove_file(&temp_path);
    ensure(
        matches!(map.get_file(f_disk)?.origin(), SourceOrigin::Disk(_)),
        "disk origin",
    )?;
    let missing_path = temp_dir.join("rook_nonexistent_123456789.R");
    ensure(
        matches!(map.load_disk_file(&missing_path), Err(RookError::Io(_))),
        "missing disk file",
    )?;

    let mut capped = SourceMap::with_limits(1, 4);
    ensure(
        matches!(
            capped.add_virtual_file("oversized.R", "12345"),
            Err(RookError::SourceFileTooLarge { .. })
        ),
        "size limit",
    )?;
    let _ = capped.add_virtual_file("one.R", "1")?;
    ensure(
        matches!(
            capped.add_virtual_file("two.R", "2"),
            Err(RookError::SourceMapCapacityExceeded { .. })
        ),
        "file count limit",
    )
}

/// Verifies [`SymbolInterner`] deduplication, rehashing, lookup, resolution, and capacity errors.
#[test]
fn symbol_interner_deduplicates_rehashes_and_enforces_limits() -> RookResult<()> {
    ensure(SymbolId::from_raw(0).is_none(), "zero SymbolId")?;

    let default_interner = SymbolInterner::default();
    ensure(default_interner.is_empty(), "empty default")?;
    let initial_len = default_interner.len();
    ensure(initial_len == 0, "0 len")?;

    let mut interner = SymbolInterner::with_buckets_and_limit(2, 5);
    let s_alpha = interner.intern("alpha")?;
    let s_beta = interner.intern("beta")?;
    let s_gamma = interner.intern("gamma")?;
    let s_delta = interner.intern("delta")?;
    let s_eps = interner.intern("epsilon")?;

    ensure(!interner.is_empty(), "non-empty interner")?;
    ensure(interner.len() == 5, "5 symbols")?;
    ensure(s_alpha.raw() == 1, "raw 1")?;
    ensure(s_alpha.to_string() == "sym#1", "sym#1")?;

    ensure(interner.intern("alpha")? == s_alpha, "dedup alpha")?;
    ensure(interner.intern("gamma")? == s_gamma, "dedup gamma")?;
    ensure(interner.lookup("delta") == Some(s_delta), "lookup hit")?;
    ensure(interner.lookup("never_interned").is_none(), "lookup miss")?;

    ensure(interner.resolve(s_beta)? == "beta", "resolve beta")?;
    ensure(interner.resolve(s_eps)? == "epsilon", "resolve eps")?;

    let invalid_sym = SymbolId::from_raw(99).ok_or(RookError::UnknownSymbolId { raw_id: 0 })?;
    ensure(
        matches!(
            interner.resolve(invalid_sym),
            Err(RookError::UnknownSymbolId { raw_id: 99 })
        ),
        "unknown symbol",
    )?;
    ensure(
        matches!(
            interner.intern("zeta"),
            Err(RookError::SymbolTableCapacityExceeded { max_symbols: 5 })
        ),
        "capacity limit",
    )
}
