// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 string manipulation, edit-distance, and number/printf formatting kernels.
//!
//! Provides Unicode East Asian display-width tables, Myers (1999) bit-parallel Levenshtein &
//! approximate substring distance, `strtoi`, `chartr`, `strwrap`, `abbreviate`, `prettyNum`,
//! `formatC`, and IEEE-754 `%a`/`%A` + positional `%n$` `sprintf` formatting primitives.

/// Myers (1999) bit-parallel Levenshtein and weighted dynamic-programming edit distance.
///
mod edit_distance;
/// C99 / R 4.6 `sprintf` template parser, scientific/general float formatters, and field padding.
///
mod sprintf_num;
/// Unicode East Asian display width, `chartr`, `strwrap`, and `abbreviate` kernels.
///
mod width_wrap;

pub use self::edit_distance::{
    DetailedEditResult, EditCosts, extract_comparison_units, myers_bit_parallel_distance,
    weighted_edit_distance_with_counts,
};
pub use self::sprintf_num::{
    SprintfAlign, SprintfConversion, SprintfPadMode, SprintfParamSource, SprintfSignStyle,
    SprintfToken, apply_sprintf_padding, format_c99_general_unsigned,
    format_c99_scientific_unsigned, parse_sprintf_template,
};
pub use self::width_wrap::{
    NcharCountKind, abbreviate_strings, apply_chartr, build_chartr_map, char_display_width,
    expand_chartr_spec, str_display_width, strtrim_to_width, strwrap_element,
};

use core::fmt::Write as _;

/// Parses a single string `raw` into a 32-bit signed integer per R's `strtoi(x, base)` rules.
///
/// # Arguments
/// * `raw` - Input string slice.
/// * `base` - Validated radix (`0` for C-style `0x`/`0`/decimal auto-detection, or `2..=36`).
///
/// # Returns
/// `Some(i32)` in `-2_147_483_647..=2_147_483_647`, or `None` (`NA_integer_`) on invalid/overflow input.
#[must_use]
pub fn parse_strtoi_scalar(raw: &str, base: u32) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (neg, body) = match trimmed.as_bytes().first().copied() {
        Some(b'-') => (true, trimmed.get(1..).unwrap_or("")),
        Some(b'+') => (false, trimmed.get(1..).unwrap_or("")),
        _ => (false, trimmed),
    };
    if body.is_empty() {
        return None;
    }

    let (eff_base, digits_str) = if base == 0 {
        body.strip_prefix("0x")
            .or_else(|| body.strip_prefix("0X"))
            .map_or_else(
                || {
                    if body.starts_with('0') {
                        (8_u32, body)
                    } else {
                        (10_u32, body)
                    }
                },
                |hex| (16_u32, hex),
            )
    } else if base == 16 {
        let hex = body
            .strip_prefix("0x")
            .or_else(|| body.strip_prefix("0X"))
            .unwrap_or(body);
        (16_u32, hex)
    } else {
        (base, body)
    };

    if digits_str.is_empty() {
        return None;
    }

    let mut acc = 0_i64;
    let radix64 = i64::from(eff_base);
    for ch in digits_str.chars() {
        let d = i64::from(ch.to_digit(eff_base)?);
        acc = acc.saturating_mul(radix64).saturating_add(d);
        if acc > 2_147_483_648_i64 {
            return None;
        }
    }
    let signed = if neg { acc.saturating_neg() } else { acc };
    if !(-2_147_483_647_i64..=2_147_483_647_i64).contains(&signed) {
        return None;
    }
    i32::try_from(signed).ok()
}

/// Inserts right-to-left `big_mark` digit grouping into `int_part` every `big_step` digits.
///
/// # Arguments
/// * `int_part` - Unsigned ASCII digit string for the integer portion.
/// * `big_mark` - Grouping separator string.
/// * `big_step` - Positive grouping interval (`>= 1`).
///
/// # Returns
/// Grouped integer digits [`String`].
fn format_grouped_integer(int_part: &str, big_mark: &str, big_step: usize) -> String {
    if !big_mark.is_empty() && int_part.len() > big_step {
        let digits: Vec<char> = int_part.chars().collect();
        let mut rev_out = String::with_capacity(int_part.len().saturating_mul(2));
        for (k, &ch) in digits.iter().rev().enumerate() {
            if k > 0 && k.checked_rem(big_step) == Some(0) {
                for mch in big_mark.chars().rev() {
                    rev_out.push(mch);
                }
            }
            rev_out.push(ch);
        }
        rev_out.chars().rev().collect()
    } else {
        int_part.to_owned()
    }
}

/// Formats and optionally trims trailing zeros from `frac_opt` with `small_mark` grouping.
///
/// # Arguments
/// * `frac_opt` - Optional fractional digit slice.
/// * `small_mark` - Fractional grouping separator string.
/// * `small_step` - Positive grouping interval (`>= 1`).
/// * `drop0trailing` - Remove trailing `'0'` digits and empty decimal point when `true`.
///
/// # Returns
/// `(formatted_fraction, emit_decimal_mark)` tuple.
fn format_grouped_fraction(
    frac_opt: Option<&str>,
    small_mark: &str,
    small_step: usize,
    drop0trailing: bool,
) -> (String, bool) {
    let mut clean_frac = frac_opt.unwrap_or("").to_owned();
    let mut has_dot = frac_opt.is_some();
    if drop0trailing && has_dot {
        while clean_frac.ends_with('0') {
            let _ = clean_frac.pop();
        }
        if clean_frac.is_empty() {
            has_dot = false;
        }
    }
    let formatted_frac = if has_dot && !small_mark.is_empty() && clean_frac.len() > small_step {
        let mut f_out = String::with_capacity(clean_frac.len().saturating_mul(2));
        for (k, ch) in clean_frac.chars().enumerate() {
            if k > 0 && k.checked_rem(small_step) == Some(0) {
                f_out.push_str(small_mark);
            }
            f_out.push(ch);
        }
        f_out
    } else {
        clean_frac
    };
    (formatted_frac, has_dot)
}

/// Digit-grouping and decimal-mark specification for [`decorate_numeric_marks`] (`prettyNum` / `formatC`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NumericMarkSpec<'a> {
    /// Grouping separator inserted in the integer part (right-to-left).
    pub big_mark: &'a str,
    /// Digit interval for `big_mark` (`>= 1`).
    pub big_interval: usize,
    /// Grouping separator inserted in the fractional part (left-to-right).
    pub small_mark: &'a str,
    /// Digit interval for `small_mark` (`>= 1`).
    pub small_interval: usize,
    /// Output decimal-point string.
    pub decimal_mark: &'a str,
    /// Input decimal-point string (`"."` for `formatC`).
    pub input_decimal_mark: &'a str,
    /// Remove trailing `'0'` digits (and decimal mark if all fractional digits are `'0'`).
    pub drop0trailing: bool,
}

/// Formats a numeric string with digit-grouping and decimal separators (`prettyNum` / `formatC`).
///
/// Inserts `spec.big_mark` every `spec.big_interval` integer digits, `spec.small_mark` every
/// `spec.small_interval` fractional digits, replaces `spec.input_decimal_mark` with
/// `spec.decimal_mark`, and optionally drops trailing fractional zeros.
///
/// # Arguments
/// * `num_text` - Pre-formatted ASCII number string (e.g. `"-1234567.890100"` or `"1.23e+04"`).
/// * `spec` - [`NumericMarkSpec`] grouping and decimal-separator configuration.
///
/// # Returns
/// Decorated numeric [`String`].
#[must_use]
pub fn decorate_numeric_marks(num_text: &str, spec: &NumericMarkSpec<'_>) -> String {
    let trimmed = num_text.trim();
    if matches!(trimmed, "NA" | "NaN" | "Inf" | "-Inf" | "+Inf" | "") {
        return num_text.to_owned();
    }

    let lead_ws_len = num_text.len().saturating_sub(num_text.trim_start().len());
    let trail_ws_len = num_text.len().saturating_sub(num_text.trim_end().len());
    let lead_ws = num_text.get(..lead_ws_len).unwrap_or("");
    let trail_ws = num_text
        .get(num_text.len().saturating_sub(trail_ws_len)..)
        .unwrap_or("");

    let (sign, unsigned) = match trimmed.as_bytes().first().copied() {
        Some(b'-') => ("-", trimmed.get(1..).unwrap_or("")),
        Some(b'+') => ("+", trimmed.get(1..).unwrap_or("")),
        _ => ("", trimmed),
    };

    let (mantissa, exp_suffix) = unsigned.find(['e', 'E']).map_or((unsigned, ""), |epos| {
        (
            unsigned.get(..epos).unwrap_or(unsigned),
            unsigned.get(epos..).unwrap_or(""),
        )
    });

    let (int_part, frac_opt) = if !spec.input_decimal_mark.is_empty()
        && let Some((ip, fp)) = mantissa.split_once(spec.input_decimal_mark)
    {
        (ip, Some(fp))
    } else {
        (mantissa, None)
    };

    if !int_part.chars().all(|c| c.is_ascii_digit()) {
        return num_text.to_owned();
    }

    let formatted_int = format_grouped_integer(int_part, spec.big_mark, spec.big_interval.max(1));
    let (formatted_frac, has_dot) = format_grouped_fraction(
        frac_opt,
        spec.small_mark,
        spec.small_interval.max(1),
        spec.drop0trailing,
    );

    let mut out = String::with_capacity(num_text.len().saturating_add(8));
    out.push_str(lead_ws);
    out.push_str(sign);
    out.push_str(&formatted_int);
    if has_dot {
        out.push_str(spec.decimal_mark);
        out.push_str(&formatted_frac);
    }
    out.push_str(exp_suffix);
    out.push_str(trail_ws);
    out
}

/// Rounds or zero-pads 13 significand hex nybbles to `prec` nybbles (round-half-to-even).
///
/// # Arguments
/// * `nybbles` - 13 4-bit hex nybbles extracted from the 52-bit IEEE-754 significand.
/// * `prec` - Target fractional nybble precision.
/// * `lead_digit` - Mutable leading hex digit (`0` or `1`), incremented on carry overflow.
/// * `exp_unbiased` - Mutable unbiased binary exponent, incremented if `lead_digit` overflows `>= 2`.
///
/// # Returns
/// Rounded or zero-padded nybble vector of length `prec`.
fn round_or_pad_hex_nybbles(
    nybbles: &[u8; 13],
    prec: usize,
    lead_digit: &mut u8,
    exp_unbiased: &mut i32,
) -> Vec<u8> {
    if prec < 13 {
        let guard = nybbles.get(prec).copied().unwrap_or(0);
        let sticky = nybbles
            .get(prec.saturating_add(1)..)
            .unwrap_or(&[])
            .iter()
            .any(|&n| n != 0);
        let prev_odd = if prec == 0 {
            (*lead_digit & 1_u8) != 0
        } else {
            (nybbles.get(prec.saturating_sub(1)).copied().unwrap_or(0) & 1_u8) != 0
        };
        let round_up = guard > 8 || (guard == 8 && (sticky || prev_odd));
        let mut kept: Vec<u8> = nybbles.get(..prec).unwrap_or(&[]).to_vec();
        if round_up {
            let mut carry = 1_u8;
            for slot in kept.iter_mut().rev() {
                let s = slot.saturating_add(carry);
                *slot = s & 0xF_u8;
                carry = s >> 4_u8;
            }
            *lead_digit = lead_digit.saturating_add(carry);
            if *lead_digit >= 2 {
                *lead_digit = 1;
                *exp_unbiased = exp_unbiased.saturating_add(1);
            }
        }
        kept
    } else {
        let mut ext = nybbles.to_vec();
        ext.resize(prec, 0_u8);
        ext
    }
}

/// Formats an IEEE-754 finite `f64` in C99 hexadecimal floating-point notation (`%a` / `%A`).
///
/// Produces `[-]0x1.hhhhp+d`, `[-]0x0p+0`, or subnormal `[-]0x0.hhhhp-1022` deterministically
/// across all OS and WebAssembly targets.
///
/// # Arguments
/// * `val` - Finite `f64` value.
/// * `precision` - Optional nybble count after `.` (`None` omits trailing zero nybbles).
/// * `uppercase` - `true` for `%A` (`0X`, `A-F`, `P`), `false` for `%a` (`0x`, `a-f`, `p`).
/// * `alt_hash` - Force `.` decimal point even when zero fractional nybbles remain (`#` flag).
///
/// # Returns
/// Formatted unsigned hex-float body (without leading `+`/`-`/` ` sign).
#[must_use]
pub fn format_ieee_hex_float_unsigned(
    val: f64,
    precision: Option<usize>,
    uppercase: bool,
    alt_hash: bool,
) -> String {
    let bits = val.abs().to_bits();
    let raw_exp = (bits >> 52_u32) & 0x7FF_u64;
    let raw_mant = bits & 0x000F_FFFF_FFFF_FFFF_u64;
    let ox = if uppercase { "0X" } else { "0x" };
    let p_ch = if uppercase { 'P' } else { 'p' };

    if raw_exp == 0 && raw_mant == 0 {
        let mut out = String::from(ox);
        out.push('0');
        if let Some(prec) = precision {
            if prec > 0 || alt_hash {
                out.push('.');
                out.push_str(&"0".repeat(prec));
            }
        } else if alt_hash {
            out.push('.');
        }
        let _ = write!(out, "{p_ch}+0");
        return out;
    }

    let (mut lead_digit, frac_52, mut exp_unbiased): (u8, u64, i32) = if raw_exp == 0 {
        (0_u8, raw_mant, -1022_i32)
    } else {
        let e = i32::try_from(raw_exp).unwrap_or(1023).saturating_sub(1023);
        (1_u8, raw_mant, e)
    };

    let mut nybbles = [0_u8; 13];
    for k in 0..13_usize {
        let shift = u32::try_from(12_usize.saturating_sub(k).saturating_mul(4)).unwrap_or(0);
        let nib = u8::try_from((frac_52 >> shift) & 0xF_u64).unwrap_or(0);
        let _ = nybbles.get_mut(k).map(|slot| *slot = nib);
    }

    let formatted_nybbles: Vec<u8> = precision.map_or_else(
        || {
            let mut trimmed_vec = nybbles.to_vec();
            while trimmed_vec.last().copied() == Some(0_u8) {
                let _ = trimmed_vec.pop();
            }
            trimmed_vec
        },
        |prec| round_or_pad_hex_nybbles(&nybbles, prec, &mut lead_digit, &mut exp_unbiased),
    );

    let mut out = String::with_capacity(24);
    out.push_str(ox);
    out.push(hex_nibble_char(lead_digit, uppercase));
    if !formatted_nybbles.is_empty() || alt_hash {
        out.push('.');
        for nib in formatted_nybbles {
            out.push(hex_nibble_char(nib, uppercase));
        }
    }
    let exp_sign = if exp_unbiased >= 0 { '+' } else { '-' };
    let exp_abs = exp_unbiased.unsigned_abs();
    let _ = write!(out, "{p_ch}{exp_sign}{exp_abs}");
    out
}

/// Converts a 4-bit nibble (`0..=15`) into an ASCII hex digit (`'0'..='9'`, `'a'..='f'`/`'A'..='F'`).
///
/// # Arguments
/// * `nibble` - 4-bit value (`0..=15`).
/// * `uppercase` - Emit uppercase `'A'..='F'` when `true`.
///
/// # Returns
/// Hexadecimal `char`.
fn hex_nibble_char(nibble: u8, uppercase: bool) -> char {
    let base_alpha = if uppercase { b'A' } else { b'a' };
    let ascii = if nibble < 10 {
        b'0'.saturating_add(nibble)
    } else {
        base_alpha.saturating_add(nibble.saturating_sub(10))
    };
    char::from(ascii)
}
