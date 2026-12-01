// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! String and backtick identifier escape sequence decoder (`rook-lexer::escape`).
//!
//! Decodes R standard single-character escapes, octal escapes (`001`..`377`), hexadecimal
//! escapes (`x01`..`xff`), and braced/unbraced Unicode escapes (`u0041`, `u{41}`,
//! `U0001F600`, `U{1F600}`).

use crate::token::Token;
use rook_core::FileId;
use rook_error::{RookError, RookResult};

/// ASCII backslash byte (`0x5C`).
pub const BACKSLASH_BYTE: u8 = 0x5C;
/// ASCII Line Feed (`LF`, `0x0A`).
pub const LF_BYTE: u8 = 0x0A;
/// ASCII Carriage Return (`CR`, `0x0D`).
pub const CR_BYTE: u8 = 0x0D;
/// ASCII Horizontal Tab (`TAB`, `0x09`).
pub const TAB_BYTE: u8 = 0x09;
/// ASCII Single Quote (`0x27`).
pub const SINGLE_QUOTE_BYTE: u8 = 0x27;
/// ASCII Double Quote (`0x22`).
pub const DOUBLE_QUOTE_BYTE: u8 = 0x22;
/// ASCII Backtick (`0x60`).
pub const BACKTICK_BYTE: u8 = 0x60;

/// Scans a single-, double-, or backtick-delimited literal starting at `open_idx`.
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`] for diagnostic spans.
/// * `open_idx` - Byte offset of the opening quote (`"`, `'`, or backtick).
/// * `quote` - Expected closing ASCII delimiter (`0x22`, `0x27`, or `0x60`).
/// * `kind_label` - Human-readable construct label for [`RookError::LexerUnterminatedLiteral`].
///
/// # Returns
/// `(decoded_string, next_byte_index)` immediately past the closing delimiter.
///
/// # Errors
/// Returns [`RookError::LexerUnterminatedLiteral`] if EOF is reached before the closing
/// delimiter, or [`RookError::LexerMalformedLiteral`] on unrecognized/invalid escape sequences.
pub fn scan_quoted(
    source: &str,
    file: FileId,
    open_idx: usize,
    quote: u8,
    kind_label: &'static str,
) -> RookResult<(String, usize)> {
    let quote_ch = char::from(quote);
    let backslash_ch = char::from(BACKSLASH_BYTE);
    let mut cursor = open_idx.saturating_add(1);
    let mut decoded = String::new();

    while let Some(ch) = source.get(cursor..).and_then(|s| s.chars().next()) {
        if ch == quote_ch {
            return Ok((decoded, cursor.saturating_add(1)));
        }
        if ch == backslash_ch {
            let esc_start = cursor;
            cursor = cursor.saturating_add(1);
            let (esc_ch, next_cursor) = decode_escape(source, file, esc_start, cursor, kind_label)?;
            decoded.push(esc_ch);
            cursor = next_cursor;
        } else {
            decoded.push(ch);
            cursor = cursor.saturating_add(ch.len_utf8());
        }
    }

    Err(RookError::LexerUnterminatedLiteral {
        kind: kind_label,
        span: Token::make_span(file, open_idx, source.len()),
    })
}

/// Decodes a single backslash escape sequence beginning at `esc_start` (with body at `cursor`).
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`].
/// * `esc_start` - Byte index of the backslash byte (`0x5C`).
/// * `cursor` - Byte index immediately following the backslash.
/// * `kind_label` - Enclosing literal kind for EOF diagnostics.
///
/// # Returns
/// `(decoded_char, next_byte_index)`.
///
/// # Errors
/// Returns [`RookError::LexerUnterminatedLiteral`] if `cursor` is at EOF, or
/// [`RookError::LexerMalformedLiteral`] if the escape is unrecognized, nul, or out-of-range.
fn decode_escape(
    source: &str,
    file: FileId,
    esc_start: usize,
    cursor: usize,
    kind_label: &'static str,
) -> RookResult<(char, usize)> {
    let Some(ch) = source.get(cursor..).and_then(|s| s.chars().next()) else {
        return Err(RookError::LexerUnterminatedLiteral {
            kind: kind_label,
            span: Token::make_span(file, esc_start, source.len()),
        });
    };
    let after_ch = cursor.saturating_add(ch.len_utf8());
    let mapped = match ch {
        'n' => Some(char::from(LF_BYTE)),
        'r' => Some(char::from(CR_BYTE)),
        't' => Some(char::from(TAB_BYTE)),
        'b' => Some(char::from(0x08)),
        'a' => Some(char::from(0x07)),
        'f' => Some(char::from(0x0C)),
        'v' => Some(char::from(0x0B)),
        ' ' => Some(' '),
        c if c == char::from(BACKSLASH_BYTE)
            || c == char::from(SINGLE_QUOTE_BYTE)
            || c == char::from(DOUBLE_QUOTE_BYTE)
            || c == char::from(BACKTICK_BYTE)
            || c == char::from(LF_BYTE) =>
        {
            Some(c)
        }
        _ => None,
    };
    if let Some(simple) = mapped {
        return Ok((simple, after_ch));
    }
    match ch {
        '0'..='7' => decode_octal_escape(source, file, esc_start, cursor),
        'x' => decode_hex_escape(source, file, esc_start, after_ch),
        'u' => decode_unicode_escape(source, file, esc_start, after_ch, 4),
        'U' => decode_unicode_escape(source, file, esc_start, after_ch, 8),
        other => Err(RookError::LexerMalformedLiteral {
            reason: format!("unrecognized escape sequence '{other}'"),
            span: Token::make_span(file, esc_start, after_ch),
        }),
    }
}

/// Decodes an R octal escape (`001`..`377`, 1 to 3 octal digits; `0` and `> 0o377` rejected).
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`].
/// * `esc_start` - Byte index of backslash.
/// * `digit_start` - Byte index of the first octal digit `'0'..='7'`.
///
/// # Returns
/// `(decoded_char, next_byte_index)`.
///
/// # Errors
/// Returns [`RookError::LexerMalformedLiteral`] if the octal value is `0` (embedded nul) or `> 0xff`.
fn decode_octal_escape(
    source: &str,
    file: FileId,
    esc_start: usize,
    digit_start: usize,
) -> RookResult<(char, usize)> {
    let bytes = source.as_bytes();
    let mut pos = digit_start;
    let mut count: u8 = 0;
    let mut acc: u32 = 0;

    while count < 3 {
        let Some(b) = bytes
            .get(pos)
            .copied()
            .filter(|b| (b'0'..=b'7').contains(b))
        else {
            break;
        };
        acc = acc
            .saturating_mul(8)
            .saturating_add(u32::from(b.saturating_sub(b'0')));
        pos = pos.saturating_add(1);
        count = count.saturating_add(1);
    }

    if acc == 0 {
        return Err(RookError::LexerMalformedLiteral {
            reason: "embedded nul octal escape is not permitted in R strings".to_owned(),
            span: Token::make_span(file, esc_start, pos),
        });
    }
    let Ok(byte_val) = u8::try_from(acc) else {
        return Err(RookError::LexerMalformedLiteral {
            reason: format!("octal escape value {acc:#o} exceeds 0o377"),
            span: Token::make_span(file, esc_start, pos),
        });
    };
    Ok((char::from(byte_val), pos))
}

/// Decodes a hexadecimal byte escape (1 to 2 hex digits; empty and `0x00` rejected).
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`].
/// * `esc_start` - Byte index of backslash.
/// * `hex_start` - Byte index immediately after `'x'`.
///
/// # Returns
/// `(decoded_char, next_byte_index)`.
///
/// # Errors
/// Returns [`RookError::LexerMalformedLiteral`] if no hex digits follow `x` or value is `0`.
fn decode_hex_escape(
    source: &str,
    file: FileId,
    esc_start: usize,
    hex_start: usize,
) -> RookResult<(char, usize)> {
    let (acc, count, end_pos) = scan_hex_digits(source.as_bytes(), hex_start, 2);
    if count == 0 {
        return Err(RookError::LexerMalformedLiteral {
            reason: "hexadecimal escape used without hexadecimal digits".to_owned(),
            span: Token::make_span(file, esc_start, end_pos),
        });
    }
    let byte_val = u8::try_from(acc).unwrap_or(0);
    if byte_val == 0 {
        return Err(RookError::LexerMalformedLiteral {
            reason: "embedded nul hexadecimal escape is not permitted in R strings".to_owned(),
            span: Token::make_span(file, esc_start, end_pos),
        });
    }
    Ok((char::from(byte_val), end_pos))
}

/// Decodes `uHHHH`, `u{H...}`, `UHHHHHHHH`, or `U{H...}` Unicode scalar escapes.
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`].
/// * `esc_start` - Byte index of backslash.
/// * `body_start` - Byte index immediately after `'u'` or `'U'`.
/// * `max_digits` - Maximum hex digits (`4` for `u`, `8` for `U`).
///
/// # Returns
/// `(decoded_char, next_byte_index)`.
///
/// # Errors
/// Returns [`RookError::LexerMalformedLiteral`] on missing digits, unclosed `{...}`, nul, or invalid scalar.
fn decode_unicode_escape(
    source: &str,
    file: FileId,
    esc_start: usize,
    body_start: usize,
    max_digits: usize,
) -> RookResult<(char, usize)> {
    let bytes = source.as_bytes();
    let (code, end_pos) = if bytes.get(body_start) == Some(&b'{') {
        let digit_start = body_start.saturating_add(1);
        let (acc, count, after_digits) = scan_hex_digits(bytes, digit_start, max_digits);
        if count == 0 || bytes.get(after_digits) != Some(&b'}') {
            return Err(RookError::LexerMalformedLiteral {
                reason: "malformed braced Unicode escape".to_owned(),
                span: Token::make_span(file, esc_start, after_digits),
            });
        }
        (acc, after_digits.saturating_add(1))
    } else {
        let (acc, count, after_digits) = scan_hex_digits(bytes, body_start, max_digits);
        if count == 0 {
            return Err(RookError::LexerMalformedLiteral {
                reason: "Unicode escape missing hexadecimal digits".to_owned(),
                span: Token::make_span(file, esc_start, after_digits),
            });
        }
        (acc, after_digits)
    };

    if code == 0 {
        return Err(RookError::LexerMalformedLiteral {
            reason: "embedded nul Unicode escape is not permitted in R strings".to_owned(),
            span: Token::make_span(file, esc_start, end_pos),
        });
    }
    let Some(scalar) = char::from_u32(code) else {
        return Err(RookError::LexerMalformedLiteral {
            reason: format!("invalid Unicode scalar value U+{code:04X}"),
            span: Token::make_span(file, esc_start, end_pos),
        });
    };
    Ok((scalar, end_pos))
}

/// Scans up to `max_digits` ASCII hexadecimal digits starting at `start`.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Starting byte offset.
/// * `max_digits` - Upper limit on digits consumed (`2`, `4`, or `8`).
///
/// # Returns
/// `(accumulated_u32, digit_count, next_byte_offset)`.
#[must_use]
pub fn scan_hex_digits(bytes: &[u8], start: usize, max_digits: usize) -> (u32, usize, usize) {
    let mut pos = start;
    let mut count: usize = 0;
    let mut acc: u32 = 0;
    while count < max_digits {
        let Some(nibble) = bytes.get(pos).copied().and_then(hex_nibble) else {
            break;
        };
        acc = acc.saturating_mul(16).saturating_add(u32::from(nibble));
        pos = pos.saturating_add(1);
        count = count.saturating_add(1);
    }
    (acc, count, pos)
}

/// Converts an ASCII hexadecimal byte into its numeric value `0..=15`.
///
/// # Arguments
/// * `b` - Candidate ASCII byte.
///
/// # Returns
/// `Some(0..=15)` for `[0-9a-fA-F]`, otherwise `None`.
#[must_use]
pub const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b.saturating_sub(b'0')),
        b'a'..=b'f' => Some(b.saturating_sub(b'a').saturating_add(10)),
        b'A'..=b'F' => Some(b.saturating_sub(b'A').saturating_add(10)),
        _ => None,
    }
}
