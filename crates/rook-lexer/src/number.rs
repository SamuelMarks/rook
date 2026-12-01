// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Decimal, hexadecimal float (`0x1.fp-3`), integer (`L`), and imaginary (`i`) literal scanner.
//!
//! Evaluates all R 4.x numeric literal forms into strongly-typed [`rook_core::RInteger`] and
//! [`rook_core::RDouble`] tokens without unchecked casts or platform `strtod` variation.

use crate::escape::hex_nibble;
use crate::token::{Token, TokenKind};
use rook_core::{FileId, RDouble, RInteger};
use rook_error::{RookError, RookResult};

/// Scans an R numeric literal starting at `start` (digit `'0'..='9'` or `'.'` followed by digit).
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`] for diagnostic spans.
/// * `start` - Byte index of the first numeric character.
///
/// # Returns
/// `(TokenKind, next_byte_index)` for `Integer`, `Double`, or `ComplexImag`.
///
/// # Errors
/// Returns [`RookError::LexerMalformedLiteral`] on incomplete exponents (`1e+`, `0x1p`),
/// digitless hex prefixes (`0x`), or hexadecimal fractions missing a `p` binary exponent (`0x1.8`).
pub fn scan_number(source: &str, file: FileId, start: usize) -> RookResult<(TokenKind, usize)> {
    let bytes = source.as_bytes();
    if bytes.get(start) == Some(&b'0')
        && matches!(bytes.get(start.saturating_add(1)), Some(b'x' | b'X'))
    {
        scan_hex_number(source, file, start)
    } else {
        scan_decimal_number(source, file, start)
    }
}

/// Scans a decimal integer, floating-point, or imaginary literal starting at `start`.
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`].
/// * `start` - Byte index of leading digit or `'.'`.
///
/// # Returns
/// `(TokenKind, next_byte_index)`.
///
/// # Errors
/// Returns [`RookError::LexerMalformedLiteral`] if an `'e'` / `'E'` exponent lacks digits.
fn scan_decimal_number(source: &str, file: FileId, start: usize) -> RookResult<(TokenKind, usize)> {
    let bytes = source.as_bytes();
    let mut pos = consume_ascii_digits(bytes, start);
    let mut has_dot_or_exp = false;

    if bytes.get(pos) == Some(&b'.') {
        has_dot_or_exp = true;
        pos = consume_ascii_digits(bytes, pos.saturating_add(1));
    }

    if matches!(bytes.get(pos), Some(b'e' | b'E')) {
        has_dot_or_exp = true;
        let exp_digits_start = skip_optional_sign(bytes, pos.saturating_add(1));
        let exp_end = consume_ascii_digits(bytes, exp_digits_start);
        if exp_end == exp_digits_start {
            return Err(RookError::LexerMalformedLiteral {
                reason: "decimal exponent missing digits".to_owned(),
                span: Token::make_span(file, start, exp_end),
            });
        }
        pos = exp_end;
    }

    let num_slice = source.get(start..pos).unwrap_or("0");
    let f64_val = num_slice.parse::<f64>().unwrap_or(f64::NAN);
    Ok(classify_numeric_suffix(
        bytes,
        pos,
        num_slice,
        has_dot_or_exp,
        f64_val,
    ))
}

/// Scans a `0x`/`0X` hexadecimal integer, hexadecimal float (`0x1.fp-3`), or hex imaginary literal.
///
/// # Arguments
/// * `source` - Full UTF-8 source buffer.
/// * `file` - Owning [`FileId`].
/// * `start` - Byte index of `'0'` in `"0x"` / `"0X"`.
///
/// # Returns
/// `(TokenKind, next_byte_index)`.
///
/// # Errors
/// Returns [`RookError::LexerMalformedLiteral`] if no hex digits appear, if a `.` fraction lacks
/// a binary `p`/`P` exponent, or if a `p`/`P` exponent lacks decimal digits.
fn scan_hex_number(source: &str, file: FileId, start: usize) -> RookResult<(TokenKind, usize)> {
    let bytes = source.as_bytes();
    let hex_start = start.saturating_add(2);
    let (int_mantissa, int_digits, after_int) = accumulate_hex_f64(bytes, hex_start);
    let mut pos = after_int;
    let mut mantissa = int_mantissa;
    let mut has_dot = false;
    let mut frac_digits: usize = 0;

    if bytes.get(pos) == Some(&b'.') {
        has_dot = true;
        let frac_start = pos.saturating_add(1);
        let (frac_val, f_count, after_frac) = accumulate_hex_fraction(bytes, frac_start);
        mantissa += frac_val;
        frac_digits = f_count;
        pos = after_frac;
    }

    if int_digits == 0 && frac_digits == 0 {
        return Err(RookError::LexerMalformedLiteral {
            reason: "hexadecimal literal has no digits after '0x'".to_owned(),
            span: Token::make_span(file, start, pos),
        });
    }

    let has_p = matches!(bytes.get(pos), Some(b'p' | b'P'));
    if has_dot && !has_p {
        return Err(RookError::LexerMalformedLiteral {
            reason: "hexadecimal floating-point literal requires binary 'p' exponent".to_owned(),
            span: Token::make_span(file, start, pos),
        });
    }

    let f64_val = if has_p {
        let sign_pos = pos.saturating_add(1);
        let is_neg = bytes.get(sign_pos) == Some(&b'-');
        let exp_digits_start = skip_optional_sign(bytes, sign_pos);
        let exp_end = consume_ascii_digits(bytes, exp_digits_start);
        if exp_end == exp_digits_start {
            return Err(RookError::LexerMalformedLiteral {
                reason: "hexadecimal 'p' exponent missing decimal digits".to_owned(),
                span: Token::make_span(file, start, exp_end),
            });
        }
        let exp_slice = source.get(exp_digits_start..exp_end).unwrap_or("0");
        let abs_exp = exp_slice.parse::<i32>().unwrap_or(i32::MAX);
        let signed_exp = if is_neg {
            abs_exp.saturating_neg()
        } else {
            abs_exp
        };
        pos = exp_end;
        mantissa * 2.0_f64.powi(signed_exp)
    } else {
        mantissa
    };

    Ok(classify_numeric_suffix(bytes, pos, "", true, f64_val))
}

/// Applies optional `'L'` (integer) or `'i'` (imaginary) suffix rules to a scanned numeric value.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `pos` - Byte index immediately following the mantissa/exponent.
/// * `raw_dec_digits` - Raw decimal integer slice when `has_float_syntax == false`.
/// * `has_float_syntax` - `true` when `.`, `e`/`E`, or `0x` syntax was used.
/// * `f64_val` - Evaluated `f64` value.
///
/// # Returns
/// `(TokenKind, next_byte_index)` consuming `'L'` or `'i'` when present.
fn classify_numeric_suffix(
    bytes: &[u8],
    pos: usize,
    raw_dec_digits: &str,
    has_float_syntax: bool,
    f64_val: f64,
) -> (TokenKind, usize) {
    match bytes.get(pos) {
        Some(b'i') => (
            TokenKind::ComplexImag(RDouble::from_f64(f64_val)),
            pos.saturating_add(1),
        ),
        Some(b'L') => {
            let next = pos.saturating_add(1);
            let maybe_int = if has_float_syntax {
                exact_non_neg_f64_to_i32(f64_val)
            } else {
                raw_dec_digits.parse::<i32>().ok()
            };
            let kind = maybe_int.map_or_else(
                || TokenKind::Double(RDouble::from_f64(f64_val)),
                |v| TokenKind::Integer(RInteger::from_raw_abi(v)),
            );
            (kind, next)
        }
        _ => (TokenKind::Double(RDouble::from_f64(f64_val)), pos),
    }
}

/// Converts a non-negative `f64` (`0.0 <= val <= 2147483647.0` with zero fractional part) into
/// `Some(i32)` using IEEE-754 bit extraction with zero `as` casts.
///
/// # Arguments
/// * `val` - Candidate `f64` value.
///
/// # Returns
/// `Some(i32)` when `val` is an exact non-negative 32-bit R integer, otherwise `None`.
#[must_use]
pub fn exact_non_neg_f64_to_i32(val: f64) -> Option<i32> {
    if !val.is_finite() || val < 0.0 || val > f64::from(i32::MAX) || val.fract() != 0.0 {
        return None;
    }
    if val == 0.0 {
        return Some(0);
    }
    let bits = val.to_bits();
    let biased_exp = u32::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    let exp = biased_exp.saturating_sub(1023);
    let significand = (bits & 0x000f_ffff_ffff_ffff) | (1_u64 << 52);
    let shifted = significand >> 52_u32.saturating_sub(exp);
    i32::try_from(shifted).ok()
}

/// Accumulates integer hex digits into an `f64` mantissa.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Starting byte offset.
///
/// # Returns
/// `(mantissa_f64, digit_count, next_byte_offset)`.
fn accumulate_hex_f64(bytes: &[u8], start: usize) -> (f64, usize, usize) {
    let mut pos = start;
    let mut count: usize = 0;
    let mut acc = 0.0_f64;
    while let Some(&b) = bytes.get(pos) {
        let Some(nib) = hex_nibble(b) else {
            break;
        };
        acc = acc.mul_add(16.0, f64::from(nib));
        pos = pos.saturating_add(1);
        count = count.saturating_add(1);
    }
    (acc, count, pos)
}

/// Accumulates fractional hex digits (`0x.<frac>`) into an `f64` fraction.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Starting byte offset right after `'.'`.
///
/// # Returns
/// `(fraction_f64, digit_count, next_byte_offset)`.
fn accumulate_hex_fraction(bytes: &[u8], start: usize) -> (f64, usize, usize) {
    let mut pos = start;
    let mut count: usize = 0;
    let mut scale = 1.0_f64 / 16.0_f64;
    let mut acc = 0.0_f64;
    while let Some(&b) = bytes.get(pos) {
        let Some(nib) = hex_nibble(b) else {
            break;
        };
        acc = f64::from(nib).mul_add(scale, acc);
        scale *= 1.0_f64 / 16.0_f64;
        pos = pos.saturating_add(1);
        count = count.saturating_add(1);
    }
    (acc, count, pos)
}

/// Advances past contiguous ASCII decimal digits `[0-9]*`.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `start` - Starting byte index.
///
/// # Returns
/// First byte index `>= start` not containing `'0'..='9'`.
fn consume_ascii_digits(bytes: &[u8], start: usize) -> usize {
    let mut pos = start;
    while matches!(bytes.get(pos), Some(b'0'..=b'9')) {
        pos = pos.saturating_add(1);
    }
    pos
}

/// Skips a single optional `'+'` or `'-'` exponent sign byte.
///
/// # Arguments
/// * `bytes` - Source byte slice.
/// * `pos` - Candidate sign byte index.
///
/// # Returns
/// `pos + 1` if `bytes[pos]` is `'+'` or `'-'`, otherwise `pos`.
fn skip_optional_sign(bytes: &[u8], pos: usize) -> usize {
    if matches!(bytes.get(pos), Some(b'+' | b'-')) {
        pos.saturating_add(1)
    } else {
        pos
    }
}
