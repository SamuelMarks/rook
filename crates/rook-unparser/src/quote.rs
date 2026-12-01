// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x identifier syntactic validity, backtick quoting, and literal escaping (`rook-unparser::quote`).

use core::fmt::Write as _;
use rook_core::RDouble;
use rook_lexer::Keyword;
use rook_lexer::escape::{BACKSLASH_BYTE, CR_BYTE, LF_BYTE, TAB_BYTE};

/// Returns `true` when `name` can be emitted as an unquoted syntactic R identifier.
///
/// Rejects empty strings, reserved control keywords, reserved literal/variadic/placeholder
/// words (`TRUE`, `FALSE`, `NULL`, `Inf`, `NaN`, `NA`, `NA_*_`, `...`, `..1`.., `_`),
/// leading digits, `.` followed by an ASCII digit (`.2`), and non-identifier characters.
///
/// # Arguments
/// * `name` - Candidate symbol name.
///
/// # Returns
/// `true` if `name` lexes back identically without backticks, `false` if backticks are required.
#[must_use]
pub fn is_syntactic_r_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if Keyword::from_ident(name).is_some() || is_reserved_non_keyword(name) {
        return false;
    }
    if !(first.is_alphabetic() || first == '.') {
        return false;
    }
    let mut iter_peek = chars.clone();
    if first == '.' && iter_peek.next().is_some_and(|c| c.is_ascii_digit()) {
        return false;
    }
    chars.all(|ch| ch.is_alphanumeric() || ch == '.' || ch == '_')
}

/// Checks whether `name` is a reserved R literal, placeholder, ellipsis, or `..N` word.
///
/// # Arguments
/// * `name` - Candidate symbol name.
///
/// # Returns
/// `true` if `name` is reserved by the R lexer.
#[must_use]
fn is_reserved_non_keyword(name: &str) -> bool {
    if matches!(
        name,
        "TRUE"
            | "FALSE"
            | "NULL"
            | "Inf"
            | "NaN"
            | "NA"
            | "NA_integer_"
            | "NA_real_"
            | "NA_complex_"
            | "NA_character_"
            | "..."
            | "_"
    ) {
        return true;
    }
    if let Some(rest) = name.strip_prefix("..") {
        return !rest.is_empty()
            && !rest.starts_with('0')
            && rest.bytes().all(|b| b.is_ascii_digit());
    }
    false
}

/// Appends `name` to `out` either bare (if syntactic and `!force_backtick`) or backtick-escaped.
///
/// # Arguments
/// * `name` - Resolved identifier text.
/// * `force_backtick` - Whether backtick quoting was explicitly requested.
/// * `out` - Destination buffer.
pub fn write_ident(name: &str, force_backtick: bool, out: &mut String) {
    if !force_backtick && is_syntactic_r_ident(name) {
        out.push_str(name);
    } else {
        out.push('`');
        write_escaped_chars(name, '`', out);
        out.push('`');
    }
}

/// Appends `value` to `out` as a double-quoted R string literal with lossless escape sequences.
///
/// # Arguments
/// * `value` - Decoded UTF-8 string content.
/// * `out` - Destination buffer.
pub fn write_string_literal(value: &str, out: &mut String) {
    out.push('"');
    write_escaped_chars(value, '"', out);
    out.push('"');
}

/// Escapes `text` for inclusion inside `quote_delim` (`"` or `` ` ``).
///
/// # Arguments
/// * `text` - Raw character sequence to escape.
/// * `quote_delim` - Enclosing delimiter character (`'"'` or `` '`' ``).
/// * `out` - Destination buffer.
pub fn write_escaped_chars(text: &str, quote_delim: char, out: &mut String) {
    let bs = char::from(BACKSLASH_BYTE);
    let lf = char::from(LF_BYTE);
    let cr = char::from(CR_BYTE);
    let tab = char::from(TAB_BYTE);

    for ch in text.chars() {
        if ch == bs {
            out.push(bs);
            out.push(bs);
        } else if ch == quote_delim {
            out.push(bs);
            out.push(ch);
        } else if ch == lf {
            out.push(bs);
            out.push('n');
        } else if ch == cr {
            out.push(bs);
            out.push('r');
        } else if ch == tab {
            out.push(bs);
            out.push('t');
        } else if ch.is_control() {
            let code = u32::from(ch);
            out.push(bs);
            let _ = write!(out, "u{{{code:04X}}}");
        } else {
            out.push(ch);
        }
    }
}

/// Formats an [`RDouble`] scalar preserving `NA_real_`, `NaN`, `Inf`, and Ryū shortest round-trip bits.
///
/// # Arguments
/// * `val` - [`RDouble`] value to format.
/// * `out` - Destination buffer.
pub fn write_double_literal(val: RDouble, out: &mut String) {
    if val.is_na_real() {
        out.push_str("NA_real_");
    } else if val.is_nan_not_na() {
        out.push_str("NaN");
    } else if val == RDouble::POS_INF {
        out.push_str("Inf");
    } else if val == RDouble::NEG_INF {
        out.push_str("-Inf");
    } else {
        let _ = write!(out, "{}", val.to_f64());
    }
}
