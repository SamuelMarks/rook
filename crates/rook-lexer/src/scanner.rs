// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Context-sensitive R 4.x prescanner and lossless tokenizer (`rook-lexer::scanner`).
//!
//! Tracks delimiter nesting (`Paren`, `Bracket`, `DoubleBracket`, `Brace`) and trailing
//! operator continuation state to classify CR / LF / CRLF line endings accurately as either
//! statement separators ([`TokenKind::Newline`]) or absorbed continuation trivia, while
//! disambiguating nested `]]]` sequences (`x[[y[1]]]`).

use crate::escape::{
    BACKSLASH_BYTE, BACKTICK_BYTE, CR_BYTE, DOUBLE_QUOTE_BYTE, LF_BYTE, SINGLE_QUOTE_BYTE,
    TAB_BYTE, scan_quoted,
};
use crate::number::scan_number;
use crate::token::{
    Keyword, LeadingTrivia, Token, TokenKind, TrailingTrivia, TriviaKind, TriviaPiece,
};
use rook_core::{FileId, RDouble, RInteger, RLogical};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;

/// UTF-8 Byte Order Mark (`U+FEFF`, `0xEF 0xBB 0xBF`).
const UTF8_BOM_BYTES: &[u8; 3] = &[0xEF, 0xBB, 0xBF];

/// Nesting delimiter tracked by the prescanner to resolve R's newline and `]]` rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DelimiterKind {
    /// Parentheses `(...)` — newlines inside are always continuation trivia.
    Paren,
    /// Single-bracket indexing `[...]` — newlines absorbed; `]]` splits as `]` first!
    Bracket,
    /// Double-bracket indexing `[[...]]` — newlines absorbed; closes with `]]`.
    DoubleBracket,
    /// Braced block `{...}` — newlines terminate statements unless preceded by a trailing operator.
    Brace,
}

impl DelimiterKind {
    /// Returns `true` when this delimiter suppresses [`TokenKind::Newline`] statement separators.
    ///
    /// # Returns
    /// `true` for `Paren`, `Bracket`, and `DoubleBracket`; `false` for `Brace`.
    #[must_use]
    pub const fn absorbs_newlines(self) -> bool {
        matches!(self, Self::Paren | Self::Bracket | Self::DoubleBracket)
    }
}

/// Tokenizes `source` belonging to `file` into a lossless `Vec<Token>` ending with [`TokenKind::Eof`].
///
/// # Arguments
/// * `file` - Source [`FileId`] attached to all emitted token and trivia [`rook_core::Span`]s.
/// * `source` - Full UTF-8 R source text.
/// * `interner` - Mutable [`SymbolInterner`] receiving identifiers, strings, and `%infix%` names.
///
/// # Returns
/// Complete lossless token stream ending with [`TokenKind::Eof`].
///
/// # Errors
/// Returns [`RookError::LexerUnterminatedLiteral`], [`RookError::LexerMalformedLiteral`],
/// [`RookError::LexerUnexpectedCharacter`], or [`RookError::SymbolTableCapacityExceeded`].
pub fn lex_source(
    file: FileId,
    source: &str,
    interner: &mut SymbolInterner,
) -> RookResult<Vec<Token>> {
    let mut scanner = Scanner {
        source,
        bytes: source.as_bytes(),
        file,
        pos: 0,
        interner,
        delims: Vec::new(),
        prev_forces_continuation: true,
    };
    scanner.scan_all()
}

/// Internal stateful lexer cursor over a single UTF-8 source buffer.
struct Scanner<'src, 'int> {
    /// Full UTF-8 source text.
    source: &'src str,
    /// Raw UTF-8 bytes of `source`.
    bytes: &'src [u8],
    /// Owning [`FileId`].
    file: FileId,
    /// Current byte offset (`0 <= pos <= bytes.len()`).
    pos: usize,
    /// Shared symbol interner.
    interner: &'int mut SymbolInterner,
    /// Active open delimiter stack.
    delims: Vec<DelimiterKind>,
    /// Whether the most recently emitted significant token forces newline continuation.
    prev_forces_continuation: bool,
}

impl Scanner<'_, '_> {
    /// Tokenizes the entire buffer from byte `0` through [`TokenKind::Eof`].
    ///
    /// # Returns
    /// Lossless `Vec<Token>`.
    ///
    /// # Errors
    /// Propagates any lexical error or symbol-interner overflow.
    fn scan_all(&mut self) -> RookResult<Vec<Token>> {
        let mut tokens = Vec::new();
        let mut initial_bom = LeadingTrivia::new();
        if self.bytes.starts_with(UTF8_BOM_BYTES) {
            initial_bom.push(TriviaPiece {
                kind: TriviaKind::Bom,
                span: Token::make_span(self.file, 0, UTF8_BOM_BYTES.len()),
            });
            self.pos = UTF8_BOM_BYTES.len();
        }

        let mut first = true;
        loop {
            let mut leading_trivia = if first {
                first = false;
                core::mem::take(&mut initial_bom)
            } else {
                LeadingTrivia::new()
            };
            self.collect_leading_trivia(&mut leading_trivia);

            if self.pos >= self.bytes.len() {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    span: Token::make_span(self.file, self.pos, self.pos),
                    leading_trivia,
                    trailing_trivia: TrailingTrivia::new(),
                });
                break;
            }

            let tok_start = self.pos;
            let (kind, tok_end) = self.scan_core_token()?;
            self.pos = tok_end;
            self.prev_forces_continuation = kind.forces_line_continuation();

            let trailing_trivia = if kind == TokenKind::Newline {
                TrailingTrivia::new()
            } else {
                self.collect_same_line_trailing_trivia()
            };

            tokens.push(Token {
                kind,
                span: Token::make_span(self.file, tok_start, tok_end),
                leading_trivia,
                trailing_trivia,
            });
        }
        Ok(tokens)
    }

    /// Consumes leading horizontal whitespace, `#` comments, and absorbed continuation newlines.
    ///
    /// # Arguments
    /// * `out` - Destination [`LeadingTrivia`] buffer.
    fn collect_leading_trivia(&mut self, out: &mut LeadingTrivia) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if is_horizontal_ws(b) {
                let start = self.pos;
                self.pos = self.consume_horizontal_ws(start);
                out.push(TriviaPiece {
                    kind: TriviaKind::Whitespace,
                    span: Token::make_span(self.file, start, self.pos),
                });
            } else if b == b'#' {
                let start = self.pos;
                self.pos = self.consume_comment(start);
                out.push(TriviaPiece {
                    kind: TriviaKind::Comment,
                    span: Token::make_span(self.file, start, self.pos),
                });
            } else if b == CR_BYTE || b == LF_BYTE {
                let absorb = self.prev_forces_continuation
                    || self.delims.last().is_some_and(|d| d.absorbs_newlines());
                if !absorb {
                    break;
                }
                let start = self.pos;
                self.pos = self.consume_newline(start);
                out.push(TriviaPiece {
                    kind: TriviaKind::Newline,
                    span: Token::make_span(self.file, start, self.pos),
                });
            } else {
                break;
            }
        }
    }

    /// Consumes same-line horizontal whitespace and `#` comment immediately following a token.
    ///
    /// # Returns
    /// Collected [`TrailingTrivia`] up to (not including) any newline or next token.
    fn collect_same_line_trailing_trivia(&mut self) -> TrailingTrivia {
        let mut out = TrailingTrivia::new();
        if self
            .bytes
            .get(self.pos)
            .copied()
            .is_some_and(is_horizontal_ws)
        {
            let start = self.pos;
            self.pos = self.consume_horizontal_ws(start);
            out.push(TriviaPiece {
                kind: TriviaKind::Whitespace,
                span: Token::make_span(self.file, start, self.pos),
            });
        }
        if self.bytes.get(self.pos) == Some(&b'#') {
            let start = self.pos;
            self.pos = self.consume_comment(start);
            out.push(TriviaPiece {
                kind: TriviaKind::Comment,
                span: Token::make_span(self.file, start, self.pos),
            });
        }
        out
    }

    /// Dispatches from `self.pos` to scan a single non-EOF [`TokenKind`] and its end byte offset.
    ///
    /// # Returns
    /// `(TokenKind, end_byte_offset)`.
    ///
    /// # Errors
    /// Returns lexical errors on malformed/unterminated literals or unexpected characters.
    fn scan_core_token(&mut self) -> RookResult<(TokenKind, usize)> {
        let start = self.pos;
        let first_byte = self.bytes.get(start).copied().unwrap_or(0);

        if first_byte == CR_BYTE || first_byte == LF_BYTE {
            return Ok((TokenKind::Newline, self.consume_newline(start)));
        }
        if matches!(first_byte, b'r' | b'R')
            && matches!(
                self.bytes.get(start.saturating_add(1)),
                Some(&DOUBLE_QUOTE_BYTE | &SINGLE_QUOTE_BYTE)
            )
        {
            return self.scan_raw_string(start);
        }
        if first_byte == DOUBLE_QUOTE_BYTE || first_byte == SINGLE_QUOTE_BYTE {
            let (decoded, end) =
                scan_quoted(self.source, self.file, start, first_byte, "string literal")?;
            let sym = self.interner.intern(&decoded)?;
            return Ok((TokenKind::String(sym), end));
        }
        if first_byte == BACKTICK_BYTE {
            return self.scan_backtick_ident(start);
        }
        if first_byte == b'%' {
            return self.scan_special_infix(start);
        }
        if first_byte.is_ascii_digit()
            || (first_byte == b'.'
                && self
                    .bytes
                    .get(start.saturating_add(1))
                    .is_some_and(u8::is_ascii_digit))
        {
            return scan_number(self.source, self.file, start);
        }
        if first_byte == b'_' {
            return self.scan_underscore(start);
        }

        let ch = self
            .source
            .get(start..)
            .and_then(|s| s.chars().next())
            .unwrap_or('\0');
        if ch.is_alphabetic() || ch == '.' {
            return self.scan_ident_or_keyword(start);
        }
        self.scan_operator_or_delimiter(start, ch)
    }

    /// Scans R 4.0+ balanced raw string literals (`r"(...)"`, `R"---[...]---"`, `r'{...}'`).
    ///
    /// # Arguments
    /// * `start` - Byte index of `'r'` or `'R'`.
    ///
    /// # Returns
    /// `(TokenKind::String(sym), next_byte_index)`.
    ///
    /// # Errors
    /// Returns [`RookError::LexerMalformedLiteral`] if no `(`, `[`, `{` follows the dashes, or
    /// [`RookError::LexerUnterminatedLiteral`] if the matching closing sequence is missing.
    fn scan_raw_string(&mut self, start: usize) -> RookResult<(TokenKind, usize)> {
        let quote = self
            .bytes
            .get(start.saturating_add(1))
            .copied()
            .unwrap_or(DOUBLE_QUOTE_BYTE);
        let dash_start = start.saturating_add(2);
        let mut pos = dash_start;
        while self.bytes.get(pos) == Some(&b'-') {
            pos = pos.saturating_add(1);
        }
        let dash_count = pos.saturating_sub(dash_start);

        let close_delim = match self.bytes.get(pos) {
            Some(b'(') => b')',
            Some(b'[') => b']',
            Some(b'{') => b'}',
            _ => {
                let err_end = pos.saturating_add(1).min(self.bytes.len());
                return Err(RookError::LexerMalformedLiteral {
                    reason: "raw string requires '(', '[', or '{' delimiter".to_owned(),
                    span: Token::make_span(self.file, start, err_end),
                });
            }
        };

        let body_start = pos.saturating_add(1);
        let mut close_seq = String::with_capacity(dash_count.saturating_add(2));
        close_seq.push(char::from(close_delim));
        for _ in 0..dash_count {
            close_seq.push('-');
        }
        close_seq.push(char::from(quote));

        let tail = self.source.get(body_start..).unwrap_or("");
        let Some(rel_end) = tail.find(&close_seq) else {
            return Err(RookError::LexerUnterminatedLiteral {
                kind: "raw string literal",
                span: Token::make_span(self.file, start, self.source.len()),
            });
        };

        let raw_body = tail.get(..rel_end).unwrap_or("");
        let sym = self.interner.intern(raw_body)?;
        let next_pos = body_start
            .saturating_add(rel_end)
            .saturating_add(close_seq.len());
        Ok((TokenKind::String(sym), next_pos))
    }

    /// Scans a backtick-quoted identifier, rejecting zero-length backtick names.
    ///
    /// # Arguments
    /// * `start` - Byte index of opening backtick (`0x60`).
    ///
    /// # Returns
    /// `(TokenKind::Ident { sym, backticked: true }, next_byte_index)`.
    ///
    /// # Errors
    /// Returns [`RookError::LexerUnterminatedLiteral`] or [`RookError::LexerMalformedLiteral`].
    fn scan_backtick_ident(&mut self, start: usize) -> RookResult<(TokenKind, usize)> {
        let (decoded, end) = scan_quoted(
            self.source,
            self.file,
            start,
            BACKTICK_BYTE,
            "backtick identifier",
        )?;
        if decoded.is_empty() {
            return Err(RookError::LexerMalformedLiteral {
                reason: "zero-length variable name in backticks".to_owned(),
                span: Token::make_span(self.file, start, end),
            });
        }
        let sym = self.interner.intern(&decoded)?;
        Ok((
            TokenKind::Ident {
                sym,
                backticked: true,
            },
            end,
        ))
    }

    /// Scans a `%...%` special infix operator on a single line.
    ///
    /// # Arguments
    /// * `start` - Byte index of the opening `'%'`.
    ///
    /// # Returns
    /// `(TokenKind::SpecialInfix(sym), next_byte_index)`.
    ///
    /// # Errors
    /// Returns [`RookError::LexerUnterminatedLiteral`] if newline or EOF occurs before closing `'%'`.
    fn scan_special_infix(&mut self, start: usize) -> RookResult<(TokenKind, usize)> {
        let lf_ch = char::from(LF_BYTE);
        let cr_ch = char::from(CR_BYTE);
        let mut cursor = start.saturating_add(1);
        while let Some(ch) = self.source.get(cursor..).and_then(|s| s.chars().next()) {
            if ch == lf_ch || ch == cr_ch {
                break;
            }
            cursor = cursor.saturating_add(ch.len_utf8());
            if ch == '%' {
                let text = self.source.get(start..cursor).unwrap_or("%%");
                let sym = self.interner.intern(text)?;
                return Ok((TokenKind::SpecialInfix(sym), cursor));
            }
        }
        Err(RookError::LexerUnterminatedLiteral {
            kind: "special infix operator",
            span: Token::make_span(self.file, start, cursor),
        })
    }

    /// Scans standalone `_` pipe placeholder, rejecting invalid `_ident` syntactic names.
    ///
    /// # Arguments
    /// * `start` - Byte index of `'_'`.
    ///
    /// # Returns
    /// `(TokenKind::Placeholder, start + 1)`.
    ///
    /// # Errors
    /// Returns [`RookError::LexerMalformedLiteral`] if `'_'` is followed by an identifier char.
    fn scan_underscore(&self, start: usize) -> RookResult<(TokenKind, usize)> {
        let after = start.saturating_add(1);
        let next_is_ident = self
            .source
            .get(after..)
            .and_then(|s| s.chars().next())
            .is_some_and(is_ident_continue);
        if next_is_ident {
            let mut end = after;
            while let Some(ch) = self.source.get(end..).and_then(|s| s.chars().next()) {
                if !is_ident_continue(ch) {
                    break;
                }
                end = end.saturating_add(ch.len_utf8());
            }
            return Err(RookError::LexerMalformedLiteral {
                reason: "syntactic identifier cannot begin with '_'".to_owned(),
                span: Token::make_span(self.file, start, end),
            });
        }
        Ok((TokenKind::Placeholder, after))
    }

    /// Scans an unquoted identifier, reserved keyword, `NA*`/`NULL`/`Inf`/`NaN`, `...`, or `..N`.
    ///
    /// # Arguments
    /// * `start` - Byte index of leading alphabetic or `'.'` character.
    ///
    /// # Returns
    /// `(TokenKind, next_byte_index)`.
    ///
    /// # Errors
    /// Propagates [`RookError::SymbolTableCapacityExceeded`] if interning overflows.
    fn scan_ident_or_keyword(&mut self, start: usize) -> RookResult<(TokenKind, usize)> {
        let mut end = start;
        while let Some(ch) = self.source.get(end..).and_then(|s| s.chars().next()) {
            if !is_ident_continue(ch) {
                break;
            }
            end = end.saturating_add(ch.len_utf8());
        }
        let ident = self.source.get(start..end).unwrap_or("");
        if let Some(kw) = Keyword::from_ident(ident) {
            return Ok((TokenKind::Keyword(kw), end));
        }
        let special = match ident {
            "TRUE" => Some(TokenKind::Logical(RLogical::True)),
            "FALSE" => Some(TokenKind::Logical(RLogical::False)),
            "NA" => Some(TokenKind::Logical(RLogical::Na)),
            "NA_integer_" => Some(TokenKind::Integer(RInteger::NA)),
            "NA_real_" => Some(TokenKind::Double(RDouble::NA)),
            "NA_complex_" => Some(TokenKind::NaComplex),
            "NA_character_" => Some(TokenKind::NaCharacter),
            "NULL" => Some(TokenKind::Null),
            "Inf" => Some(TokenKind::Double(RDouble::POS_INF)),
            "NaN" => Some(TokenKind::Double(RDouble::NAN)),
            "..." => Some(TokenKind::Ellipsis),
            _ => parse_dot_dot_n(ident).map(TokenKind::DotDotN),
        };
        if let Some(kind) = special {
            return Ok((kind, end));
        }
        let sym = self.interner.intern(ident)?;
        Ok((
            TokenKind::Ident {
                sym,
                backticked: false,
            },
            end,
        ))
    }

    /// Scans delimiters and single/multi-character operators, maintaining `self.delims`.
    ///
    /// # Arguments
    /// * `start` - Starting byte offset.
    /// * `ch` - Decoded character at `start`.
    ///
    /// # Returns
    /// `(TokenKind, next_byte_index)`.
    ///
    /// # Errors
    /// Returns [`RookError::LexerUnexpectedCharacter`] if `ch` is not a valid R operator/delimiter.
    fn scan_operator_or_delimiter(
        &mut self,
        start: usize,
        ch: char,
    ) -> RookResult<(TokenKind, usize)> {
        let b1 = self.bytes.get(start.saturating_add(1)).copied();
        let b2 = self.bytes.get(start.saturating_add(2)).copied();
        let s1 = start.saturating_add(1);
        let s2 = start.saturating_add(2);
        let s3 = start.saturating_add(3);
        let backslash_ch = char::from(BACKSLASH_BYTE);

        let matched = match ch {
            '(' => {
                self.delims.push(DelimiterKind::Paren);
                Some((TokenKind::LParen, s1))
            }
            ')' => {
                self.pop_matching_delim(DelimiterKind::Paren);
                Some((TokenKind::RParen, s1))
            }
            '[' if b1 == Some(b'[') => {
                self.delims.push(DelimiterKind::DoubleBracket);
                Some((TokenKind::LDoubleBracket, s2))
            }
            '[' => {
                self.delims.push(DelimiterKind::Bracket);
                Some((TokenKind::LBracket, s1))
            }
            ']' => Some(self.scan_closing_bracket(s1, s2, b1)),
            '{' => {
                self.delims.push(DelimiterKind::Brace);
                Some((TokenKind::LBrace, s1))
            }
            '}' => {
                self.pop_matching_delim(DelimiterKind::Brace);
                Some((TokenKind::RBrace, s1))
            }
            ',' => Some((TokenKind::Comma, s1)),
            ';' => Some((TokenKind::Semicolon, s1)),
            '+' => Some((TokenKind::Plus, s1)),
            '-' if b1 == Some(b'>') && b2 == Some(b'>') => Some((TokenKind::SuperRightAssign, s3)),
            '-' if b1 == Some(b'>') => Some((TokenKind::RightAssign, s2)),
            '-' => Some((TokenKind::Minus, s1)),
            '*' if b1 == Some(b'*') => Some((TokenKind::Caret, s2)),
            '*' => Some((TokenKind::Star, s1)),
            '/' => Some((TokenKind::Slash, s1)),
            '^' => Some((TokenKind::Caret, s1)),
            ':' if b1 == Some(b':') && b2 == Some(b':') => Some((TokenKind::TripleColon, s3)),
            ':' if b1 == Some(b':') => Some((TokenKind::DoubleColon, s2)),
            ':' if b1 == Some(b'=') => Some((TokenKind::LeftAssign, s2)),
            ':' => Some((TokenKind::Colon, s1)),
            '$' => Some((TokenKind::Dollar, s1)),
            '@' => Some((TokenKind::At, s1)),
            '~' => Some((TokenKind::Tilde, s1)),
            '?' => Some((TokenKind::Question, s1)),
            c if c == backslash_ch => Some((TokenKind::Backslash, s1)),
            '!' if b1 == Some(b'=') => Some((TokenKind::BangEq, s2)),
            '!' => Some((TokenKind::Bang, s1)),
            '=' if b1 == Some(b'=') => Some((TokenKind::EqEq, s2)),
            '=' => Some((TokenKind::Eq, s1)),
            '<' if b1 == Some(b'<') && b2 == Some(b'-') => Some((TokenKind::SuperLeftAssign, s3)),
            '<' if b1 == Some(b'-') => Some((TokenKind::LeftAssign, s2)),
            '<' if b1 == Some(b'=') => Some((TokenKind::Le, s2)),
            '<' => Some((TokenKind::Lt, s1)),
            '>' if b1 == Some(b'=') => Some((TokenKind::Ge, s2)),
            '>' => Some((TokenKind::Gt, s1)),
            '&' if b1 == Some(b'&') => Some((TokenKind::And2, s2)),
            '&' => Some((TokenKind::And, s1)),
            '|' if b1 == Some(b'>') => Some((TokenKind::Pipe, s2)),
            '|' if b1 == Some(b'|') => Some((TokenKind::Or2, s2)),
            '|' => Some((TokenKind::Or, s1)),
            _ => None,
        };

        matched.ok_or_else(|| RookError::LexerUnexpectedCharacter {
            ch,
            span: Token::make_span(self.file, start, start.saturating_add(ch.len_utf8())),
        })
    }

    /// Resolves `]` vs `]]` using `self.delims` so `a[[b[1]]]` splits `]]]` into `]` then `]]`.
    ///
    /// # Arguments
    /// * `s1` - `start + 1` byte offset.
    /// * `s2` - `start + 2` byte offset.
    /// * `b1` - Optional next byte (`Some(b']')` when two `]` characters are adjacent).
    ///
    /// # Returns
    /// `(TokenKind, next_byte_index)`.
    fn scan_closing_bracket(&mut self, s1: usize, s2: usize, b1: Option<u8>) -> (TokenKind, usize) {
        if b1 == Some(b']') && self.delims.last() != Some(&DelimiterKind::Bracket) {
            self.pop_matching_delim(DelimiterKind::DoubleBracket);
            (TokenKind::RDoubleBracket, s2)
        } else {
            self.pop_matching_delim(DelimiterKind::Bracket);
            (TokenKind::RBracket, s1)
        }
    }

    /// Pops the top delimiter iff it equals `expected`, leaving mismatched stacks for the parser.
    ///
    /// # Arguments
    /// * `expected` - Expected [`DelimiterKind`] to pop.
    fn pop_matching_delim(&mut self, expected: DelimiterKind) {
        if self.delims.last() == Some(&expected) {
            let _ = self.delims.pop();
        }
    }

    /// Advances past contiguous horizontal whitespace bytes starting at `start`.
    ///
    /// # Arguments
    /// * `start` - Starting byte offset.
    ///
    /// # Returns
    /// First non-horizontal-whitespace byte offset.
    fn consume_horizontal_ws(&self, start: usize) -> usize {
        let mut pos = start;
        while self.bytes.get(pos).copied().is_some_and(is_horizontal_ws) {
            pos = pos.saturating_add(1);
        }
        pos
    }

    /// Advances past a `# ...` comment up to `CR`, `LF`, or EOF.
    ///
    /// # Arguments
    /// * `start` - Byte index of `'#'`.
    ///
    /// # Returns
    /// Byte offset of the terminating `CR`, `LF`, or `self.bytes.len()`.
    fn consume_comment(&self, start: usize) -> usize {
        let mut pos = start.saturating_add(1);
        while let Some(&b) = self.bytes.get(pos) {
            if b == LF_BYTE || b == CR_BYTE {
                break;
            }
            pos = pos.saturating_add(1);
        }
        pos
    }

    /// Consumes a single `CRLF`, `LF`, or standalone `CR` line break starting at `start`.
    ///
    /// # Arguments
    /// * `start` - Byte index of `CR` or `LF`.
    ///
    /// # Returns
    /// Byte offset immediately past the line terminator.
    fn consume_newline(&self, start: usize) -> usize {
        if self.bytes.get(start) == Some(&CR_BYTE)
            && self.bytes.get(start.saturating_add(1)) == Some(&LF_BYTE)
        {
            start.saturating_add(2)
        } else {
            start.saturating_add(1)
        }
    }
}

/// Returns `true` for ASCII horizontal whitespace (`0x20`, `0x09`, `0x0B`, `0x0C`).
///
/// # Arguments
/// * `b` - Candidate byte.
///
/// # Returns
/// `true` if `b` is horizontal whitespace.
const fn is_horizontal_ws(b: u8) -> bool {
    matches!(b, b' ' | TAB_BYTE | 0x0B | 0x0C)
}

/// Returns `true` if `ch` may continue an R syntactic identifier (`alphanumeric`, `'_'`, `'.'`).
///
/// # Arguments
/// * `ch` - Candidate Unicode scalar.
///
/// # Returns
/// `true` if valid inside a syntactic name.
fn is_ident_continue(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '.'
}

/// Parses positional variadic identifiers `..1`, `..2`, ... (`n >= 1`, no leading zero).
///
/// # Arguments
/// * `ident` - Candidate identifier text.
///
/// # Returns
/// `Some(n)` when `ident` has prefix `".."` followed by a positive decimal `u32` (`>= 1`).
fn parse_dot_dot_n(ident: &str) -> Option<u32> {
    let suffix = ident.strip_prefix("..")?;
    if suffix.starts_with('0') || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    suffix.parse::<u32>().ok()
}
