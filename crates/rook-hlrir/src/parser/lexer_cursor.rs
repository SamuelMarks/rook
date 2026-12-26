// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexical scanner and token-cursor helpers for `.hlrir` textual assembly (`rook-hlrir::parser::lexer_cursor`).

use super::HlParser;
use crate::ir::{ValId, hlrir_err};
use rook_core::SymbolId;
use rook_error::RookResult;
use rook_sema::ScopePurity;

/// Lexical token produced by the `.hlrir` assembly scanner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HlTok {
    /// Opening brace `{`.
    LBrace,
    /// Closing brace `}`.
    RBrace,
    /// Opening parenthesis `(`.
    LParen,
    /// Closing parenthesis `)`.
    RParen,
    /// Opening bracket `[`.
    LBrack,
    /// Closing bracket `]`.
    RBrack,
    /// Opening angle `<`.
    Lt,
    /// Closing angle `>`.
    Gt,
    /// Comma `,`.
    Comma,
    /// Colon `:`.
    Colon,
    /// Equals `=`.
    Eq,
    /// Right arrow `->`.
    RArrow,
    /// Left arrow `<-`.
    LArrow,
    /// Unescaped double-quoted string literal.
    Str(
        /// Decoded UTF-8 text.
        String,
    ),
    /// Identifier, sigil handle (`%v1`, `^bb1`, `#fn1`, `!hlrir.index`), or number word.
    Word(
        /// Raw word slice.
        String,
    ),
}

/// Tokenizes `.hlrir` textual source into [`HlTok`]s, stripping whitespace and `#` line comments.
///
/// # Arguments
/// * `src` - UTF-8 `.hlrir` assembly text.
///
/// # Returns
/// Ordered token vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on unterminated strings, unknown escape codes, or invalid characters.
pub(super) fn tokenize_hlrir(src: &str) -> RookResult<Vec<HlTok>> {
    let bytes = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();

    while let Some(&b) = bytes.get(i) {
        if b.is_ascii_whitespace() {
            i = i.saturating_add(1);
            continue;
        }
        if b == b'#' {
            if bytes.get(i.saturating_add(1)) == Some(&b'f') {
                let start = i;
                i = i.saturating_add(1);
                while let Some(&wb) = bytes.get(i) {
                    if is_word_byte(wb) {
                        i = i.saturating_add(1);
                    } else {
                        break;
                    }
                }
                let word = src.get(start..i).unwrap_or("");
                out.push(HlTok::Word(word.to_owned()));
                continue;
            }
            while let Some(&cb) = bytes.get(i) {
                i = i.saturating_add(1);
                if cb == 0x0A {
                    break;
                }
            }
            continue;
        }
        if b == 0x22 {
            let (decoded, next_i) = scan_quoted_string(src, i)?;
            out.push(HlTok::Str(decoded));
            i = next_i;
            continue;
        }
        if let Some((tok, step)) = scan_punct(b, bytes.get(i.saturating_add(1)).copied()) {
            out.push(tok);
            i = i.saturating_add(step);
            continue;
        }
        if is_word_start_byte(b) {
            let start = i;
            i = i.saturating_add(1);
            while let Some(&wb) = bytes.get(i) {
                if is_word_byte(wb) {
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            }
            let word = src.get(start..i).unwrap_or("");
            out.push(HlTok::Word(word.to_owned()));
            continue;
        }
        return Err(hlrir_err(
            format!("unexpected byte 0x{b:02x} in .hlrir input"),
            None,
        ));
    }
    Ok(out)
}

/// Recognizes single- or two-byte punctuation tokens starting with `b`.
///
/// # Arguments
/// * `b` - Current ASCII byte.
/// * `next` - Optional lookahead byte.
///
/// # Returns
/// `Some((HlTok, consumed_bytes))` if punctuation matched, otherwise `None`.
const fn scan_punct(b: u8, next: Option<u8>) -> Option<(HlTok, usize)> {
    match (b, next) {
        (b'-', Some(b'>')) => Some((HlTok::RArrow, 2)),
        (b'<', Some(b'-')) => Some((HlTok::LArrow, 2)),
        (b'{', _) => Some((HlTok::LBrace, 1)),
        (b'}', _) => Some((HlTok::RBrace, 1)),
        (b'(', _) => Some((HlTok::LParen, 1)),
        (b')', _) => Some((HlTok::RParen, 1)),
        (b'[', _) => Some((HlTok::LBrack, 1)),
        (b']', _) => Some((HlTok::RBrack, 1)),
        (b'<', _) => Some((HlTok::Lt, 1)),
        (b'>', _) => Some((HlTok::Gt, 1)),
        (b',', _) => Some((HlTok::Comma, 1)),
        (b':', _) => Some((HlTok::Colon, 1)),
        (b'=', _) => Some((HlTok::Eq, 1)),
        _ => None,
    }
}

/// Scans a double-quoted string literal starting at `src[start]` (`0x22`).
///
/// # Arguments
/// * `src` - Full source slice.
/// * `start` - Byte index of the opening `"`.
///
/// # Returns
/// `(decoded_string, next_byte_offset)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on unterminated quotes or unsupported escape codes.
fn scan_quoted_string(src: &str, start: usize) -> RookResult<(String, usize)> {
    let tail = src.get(start.saturating_add(1)..).unwrap_or("");
    let mut chars = tail.char_indices();
    let mut out = String::new();
    while let Some((rel, ch)) = chars.next() {
        match u32::from(ch) {
            0x22 => {
                return Ok((
                    out,
                    start
                        .saturating_add(1)
                        .saturating_add(rel)
                        .saturating_add(1),
                ));
            }
            0x5C => {
                let Some((_, esc)) = chars.next() else {
                    return Err(hlrir_err("unterminated escape in .hlrir string", None));
                };
                match u32::from(esc) {
                    0x5C => out.push(char::from(0x5C)),
                    0x22 => out.push(char::from(0x22)),
                    0x6E => out.push(char::from(0x0A)),
                    0x72 => out.push(char::from(0x0D)),
                    0x74 => out.push(char::from(0x09)),
                    _ => {
                        return Err(hlrir_err(
                            format!("unsupported escape '{esc}' in .hlrir string"),
                            None,
                        ));
                    }
                }
            }
            _ => out.push(ch),
        }
    }
    Err(hlrir_err(
        "unterminated quoted string in .hlrir input",
        None,
    ))
}

/// Returns `true` if `b` may start a `.hlrir` word token.
///
/// # Arguments
/// * `b` - Candidate ASCII byte.
///
/// # Returns
/// `true` for letters, digits, `%`, `^`, `!`, `_`, `.`, `+`, or `-`.
const fn is_word_start_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'%' | b'^' | b'!' | b'_' | b'.' | b'+' | b'-')
}

/// Returns `true` if `b` may continue a `.hlrir` word token.
///
/// # Arguments
/// * `b` - Candidate ASCII byte.
///
/// # Returns
/// `true` for word-body bytes.
const fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
}

impl HlParser<'_> {
    /// Parses `ScopePurity` spelling (`closed_well_behaved`, `reads_frame_only`, `dynamic_nse_escape`).
    ///
    /// # Returns
    /// Parsed [`ScopePurity`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on unknown purity names.
    pub(super) fn parse_purity(&mut self) -> RookResult<ScopePurity> {
        let w = self.next_word()?;
        match w.as_str() {
            "closed_well_behaved" => Ok(ScopePurity::ClosedWellBehaved),
            "reads_frame_only" => Ok(ScopePurity::ReadsFrameOnly),
            "dynamic_nse_escape" => Ok(ScopePurity::DynamicNseEscape),
            _ => Err(hlrir_err(format!("unknown scope purity {w}"), None)),
        }
    }

    /// Parses `<key>=<true|false>`.
    ///
    /// # Arguments
    /// * `key` - Expected attribute key name.
    ///
    /// # Returns
    /// Parsed boolean flag.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if `key`, `=`, or boolean value is invalid.
    pub(super) fn parse_key_bool(&mut self, key: &str) -> RookResult<bool> {
        self.expect_word(key)?;
        self.expect_tok(&HlTok::Eq, "=")?;
        let bw = self.next_word()?;
        match bw.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(hlrir_err(
                format!("expected true/false for {key}, got {bw}"),
                None,
            )),
        }
    }

    /// Parses `(%v1, %v2, ...)`.
    ///
    /// # Returns
    /// Vector of [`ValId`]s.
    ///
    /// # Errors
    /// Propagates syntax errors.
    pub(super) fn parse_val_tuple(&mut self) -> RookResult<Vec<ValId>> {
        self.expect_tok(&HlTok::LParen, "(")?;
        let mut vals = Vec::new();
        while self.peek() != Some(&HlTok::RParen) {
            if !vals.is_empty() {
                self.expect_tok(&HlTok::Comma, ",")?;
            }
            vals.push(self.parse_val_id()?);
        }
        self.pos = self.pos.saturating_add(1);
        Ok(vals)
    }

    /// Parses a `%v<N>` [`ValId`] word (`N >= 1`).
    ///
    /// # Returns
    /// Validated [`ValId`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the token is not `%v<N>` with `N >= 1`.
    pub(super) fn parse_val_id(&mut self) -> RookResult<ValId> {
        let w = self.next_prefixed_word("%v")?;
        let digits = w.strip_prefix("%v").unwrap_or("");
        let raw = digits
            .parse::<u32>()
            .ok()
            .and_then(ValId::from_raw)
            .ok_or_else(|| hlrir_err(format!("invalid SSA value id {w}"), None))?;
        Ok(raw)
    }

    /// Returns `true` when the next token starts a new `^bb` header, closes `}`, or hits EOF.
    ///
    /// # Returns
    /// `true` if block instruction loop should stop.
    pub(super) fn at_block_or_region_end(&self) -> bool {
        match self.peek() {
            None | Some(HlTok::RBrace) => true,
            Some(HlTok::Word(w)) => w.starts_with("^bb"),
            _ => false,
        }
    }

    /// Peeks the current [`HlTok`] at `self.pos`.
    ///
    /// # Returns
    /// `Some(&HlTok)` or `None` at EOF.
    pub(super) fn peek(&self) -> Option<&HlTok> {
        self.tokens.get(self.pos)
    }

    /// Consumes and returns the next [`HlTok::Word`].
    ///
    /// # Returns
    /// Word string.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the next token is not a word.
    pub(super) fn next_word(&mut self) -> RookResult<String> {
        match self.tokens.get(self.pos).cloned() {
            Some(HlTok::Word(w)) => {
                self.pos = self.pos.saturating_add(1);
                Ok(w)
            }
            other => Err(hlrir_err(
                format!("expected identifier/word, found {other:?}"),
                None,
            )),
        }
    }

    /// Consumes a word starting with `prefix` (`"%v"`, `"^bb"`, `"#fn"`).
    ///
    /// # Arguments
    /// * `prefix` - Required sigil prefix.
    ///
    /// # Returns
    /// Full word string.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if missing or lacking `prefix`.
    pub(super) fn next_prefixed_word(&mut self, prefix: &str) -> RookResult<String> {
        let w = self.next_word()?;
        if w.starts_with(prefix) && w.len() > prefix.len() {
            Ok(w)
        } else {
            Err(hlrir_err(format!("expected {prefix}<id>, found {w}"), None))
        }
    }

    /// Consumes the next [`HlTok::Str`] and interns it into `self.interner`.
    ///
    /// # Returns
    /// Interned [`SymbolId`].
    ///
    /// # Errors
    /// Propagates missing string token or interner capacity errors.
    pub(super) fn next_interned_str(&mut self) -> RookResult<SymbolId> {
        let s = self.next_str()?;
        self.interner.intern(&s)
    }

    /// Consumes and returns the next [`HlTok::Str`].
    ///
    /// # Returns
    /// Unescaped string literal.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the next token is not a string literal.
    fn next_str(&mut self) -> RookResult<String> {
        match self.tokens.get(self.pos).cloned() {
            Some(HlTok::Str(s)) => {
                self.pos = self.pos.saturating_add(1);
                Ok(s)
            }
            other => Err(hlrir_err(
                format!("expected quoted string, found {other:?}"),
                None,
            )),
        }
    }

    /// Consumes an exact keyword `expected`.
    ///
    /// # Arguments
    /// * `expected` - Exact word text.
    ///
    /// # Returns
    /// `Ok(())` when matched.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    pub(super) fn expect_word(&mut self, expected: &str) -> RookResult<()> {
        let w = self.next_word()?;
        if w == expected {
            Ok(())
        } else {
            Err(hlrir_err(
                format!("expected '{expected}', found '{w}'"),
                None,
            ))
        }
    }

    /// Consumes an exact punctuation token `expected`.
    ///
    /// # Arguments
    /// * `expected` - Expected [`HlTok`].
    /// * `label` - Printable symbol for error messages.
    ///
    /// # Returns
    /// `Ok(())` when matched.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on mismatch.
    pub(super) fn expect_tok(&mut self, expected: &HlTok, label: &str) -> RookResult<()> {
        if self.tokens.get(self.pos) == Some(expected) {
            self.pos = self.pos.saturating_add(1);
            Ok(())
        } else {
            Err(hlrir_err(
                format!("expected '{label}', found {:?}", self.peek()),
                None,
            ))
        }
    }
}
