// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Domain 01 conformance and 100% branch-coverage tests for `rook-lexer`.

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_lexer::{
    DelimiterKind, TokenKind, TriviaKind, format_token_stream, lex_source,
    number::exact_non_neg_f64_to_i32, reconstruct_lossless,
};
use rook_lit::{parse_lit_directives, verify_filecheck};
use rook_source::SymbolInterner;
use std::fs;
use std::path::Path;

/// Executes all Domain 01 `.R` conformance files via `rook-lit` `FileCheck` and lossless round-trip.
#[test]
fn domain_01_conformance_suite_passes_filecheck_and_lossless_roundtrip() -> RookResult<()> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance/01_lexer");
    let mut paths: Vec<_> = fs::read_dir(&dir)
        .map_err(|e| RookError::io_with_path(&dir, e))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("R"))
        .collect();
    paths.sort();
    ensure(paths.len() >= 5, "at least 5 Domain 01 conformance files")?;

    for path in &paths {
        let src = fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))?;
        let spec = parse_lit_directives(path, &src)?;
        let mut interner = SymbolInterner::new();
        let tokens = lex_source(FileId::MIN, &src, &mut interner)?;
        ensure(
            reconstruct_lossless(&src, &tokens) == src,
            "byte-exact lossless reconstruction",
        )?;
        let dump = format_token_stream(&interner, &tokens);
        verify_filecheck(path, &spec.checks, &dump)?;
    }
    Ok(())
}

/// Verifies UTF-8 BOM, CR / CRLF / LF line endings, all string escapes, and unmatched delimiters.
#[test]
fn bom_crlf_cr_escapes_and_unmatched_delimiters_roundtrip() -> RookResult<()> {
    ensure(DelimiterKind::Paren.absorbs_newlines(), "Paren absorbs")?;
    ensure(DelimiterKind::Bracket.absorbs_newlines(), "Bracket absorbs")?;
    ensure(
        DelimiterKind::DoubleBracket.absorbs_newlines(),
        "DoubleBracket absorbs",
    )?;
    ensure(!DelimiterKind::Brace.absorbs_newlines(), "Brace does not")?;

    let bom = char::from_u32(0xFEFF).unwrap_or(' ');
    let cr = char::from(0x0D);
    let lf = char::from(0x0A);
    let ff = char::from(0x0C);
    let vt = char::from(0x0B);
    let bs = char::from(0x5C);
    let dq = char::from(0x22);
    let sq = char::from(0x27);
    let bt = char::from(0x60);

    let src = format!(
        "{bom}x <- 1{cr}{lf}y <- 2 # cr comment{cr}z <- lst[[inner[1]]] + (a << b){ff}{vt} ) ] ]] }} # eof"
    );
    let mut interner = SymbolInterner::new();
    let tokens = lex_source(FileId::MIN, &src, &mut interner)?;
    ensure(
        reconstruct_lossless(&src, &tokens) == src,
        "lossless BOM + CRLF + CR + ]]] + << + EOF comment",
    )?;
    let fallback_span = rook_lexer::Token::make_span(FileId::MIN, 5, 2);
    ensure(
        fallback_span.is_empty(),
        "inverted span falls back to point",
    )?;
    ensure(
        tokens
            .first()
            .and_then(|t| t.leading_trivia.first())
            .map(|p| p.kind)
            == Some(TriviaKind::Bom),
        "first leading trivia is Bom",
    )?;

    // All standard escapes (`n`, `r`, `t`, `b`, `f`, backslash, quotes, backtick, escaped LF, octal, lowercase hex).
    let esc_src = format!(
        "{dq}{bs}n{bs}r{bs}t{bs}b{bs}f{bs}{bs}{bs}{sq}{bs}{dq}{bs}{bt}{bs}{lf}{bs}x4f{bs}77z{dq}"
    );
    let esc_toks = lex_source(FileId::MIN, &esc_src, &mut interner)?;
    ensure(
        reconstruct_lossless(&esc_src, &esc_toks) == esc_src,
        "all standard escapes lossless",
    )?;
    Ok(())
}

/// Verifies all lexical error paths in `escape.rs`, `number.rs`, and `scanner.rs`.
#[test]
fn lexer_rejects_malformed_and_unterminated_constructs() -> RookResult<()> {
    let bs = char::from(0x5C);
    let dq = char::from(0x22);
    let bt = char::from(0x60);
    let lf = char::from(0x0A);
    let cr = char::from(0x0D);

    let malformed_cases = vec![
        format!("{dq}{bs}q{dq}"),
        format!("{dq}{bs}0{dq}"),
        format!("{dq}{bs}000{dq}"),
        format!("{dq}{bs}777{dq}"),
        format!("{dq}{bs}x{dq}"),
        format!("{dq}{bs}x00{dq}"),
        format!("{dq}{bs}u{dq}"),
        format!("{dq}{bs}u0000{dq}"),
        format!("{dq}{bs}u{{}}{dq}"),
        format!("{dq}{bs}u{{41{dq}"),
        format!("{dq}{bs}u{{D800}}{dq}"),
        format!("r{dq}abc{dq}"),
        format!("r{dq}"),
        format!("{bt}{bt}"),
        "1e".to_owned(),
        "1e+".to_owned(),
        "0x".to_owned(),
        "0x.".to_owned(),
        "0x1.8".to_owned(),
        "0x1p".to_owned(),
        "0x1p-".to_owned(),
        "_bad_ident ".to_owned(),
        "_1".to_owned(),
    ];
    for bad in &malformed_cases {
        let mut interner = SymbolInterner::new();
        ensure(
            matches!(
                lex_source(FileId::MIN, bad, &mut interner),
                Err(RookError::LexerMalformedLiteral { .. })
            ),
            "expected LexerMalformedLiteral",
        )?;
    }

    let unterminated_cases = vec![
        format!("{dq}unclosed"),
        format!("{dq}trailing_slash{bs}"),
        format!("{bt}unclosed_bt"),
        format!("r{dq}---(unclosed)---"),
        format!("%unclosed_eol{lf}x"),
        format!("%unclosed_cr{cr}x"),
        "%unclosed_eof".to_owned(),
    ];
    for bad in &unterminated_cases {
        let mut interner = SymbolInterner::new();
        ensure(
            matches!(
                lex_source(FileId::MIN, bad, &mut interner),
                Err(RookError::LexerUnterminatedLiteral { .. })
            ),
            "expected LexerUnterminatedLiteral",
        )?;
    }

    let mut interner = SymbolInterner::new();
    ensure(
        matches!(
            lex_source(FileId::MIN, "§", &mut interner),
            Err(RookError::LexerUnexpectedCharacter { ch: '§', .. })
        ),
        "unexpected char §",
    )?;
    Ok(())
}

/// Verifies numeric conversion edge cases and symbol interner capacity overflow propagation.
#[test]
fn numeric_helper_and_interner_capacity_edges() -> RookResult<()> {
    ensure(exact_non_neg_f64_to_i32(f64::INFINITY).is_none(), "inf")?;
    ensure(exact_non_neg_f64_to_i32(-1.0).is_none(), "negative")?;
    ensure(exact_non_neg_f64_to_i32(3_000_000_000.0).is_none(), "> MAX")?;
    ensure(exact_non_neg_f64_to_i32(1.25).is_none(), "fractional")?;
    ensure(exact_non_neg_f64_to_i32(0.0) == Some(0), "zero")?;
    ensure(exact_non_neg_f64_to_i32(16.0) == Some(16), "sixteen")?;

    let mut full_int = SymbolInterner::new();
    let hex_toks = lex_source(FileId::MIN, "0x10; _", &mut full_int)?;
    ensure(
        matches!(hex_toks.first().map(|t| t.kind), Some(TokenKind::Double(_))),
        "0x10 is DBL(16)",
    )?;

    let dq = char::from(0x22);
    let bt = char::from(0x60);
    let snippets = [
        format!("{dq}s{dq}"),
        format!("r{dq}(raw){dq}"),
        format!("{bt}bt{bt}"),
        "%op%".to_owned(),
        "ident".to_owned(),
    ];
    for snippet in &snippets {
        let mut zero_interner = SymbolInterner::with_buckets_and_limit(4, 0);
        ensure(
            matches!(
                lex_source(FileId::MIN, snippet, &mut zero_interner),
                Err(RookError::SymbolTableCapacityExceeded { .. })
            ),
            "interner capacity error propagated",
        )?;
    }
    Ok(())
}
