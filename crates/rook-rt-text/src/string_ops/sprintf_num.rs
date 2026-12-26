// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! C99 / R 4.6 `sprintf` template parser, scientific/general float formatters, and field padding.

use rook_error::{RookError, RookResult};

/// Width or precision operand inside a parsed [`SprintfConversion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintfParamSource {
    /// Omitted width or precision.
    Omitted,
    /// Inline non-negative integer constant (e.g., `%10.4f`).
    Fixed(
        /// Constant non-negative value.
        usize,
    ),
    /// Dynamic `*` or `*m$` operand consumed from `...` arguments (`None` = sequential, `Some` = `%m$`).
    DynamicArg(
        /// Optional 1-based explicit parameter position (`*m$`).
        Option<usize>,
    ),
}

/// Field alignment and padding mode inside a [`SprintfConversion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintfAlign {
    /// Right-aligned with leading spaces (default).
    RightSpace,
    /// Right-aligned with leading `'0'` digits (`'0'` flag when `'-'` is absent).
    RightZero,
    /// Left-aligned with trailing spaces (`'-'` flag; overrides `'0'`).
    Left,
}

/// Positive sign prefix mode inside a [`SprintfConversion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SprintfSignStyle {
    /// Emit sign only for negative numbers (default).
    NegativeOnly,
    /// Always emit `'+'` on non-negative signed numbers (`'+'` flag; overrides `' '`).
    AlwaysPlus,
    /// Emit leading `' '` on non-negative signed numbers (`' '` flag).
    SpacePositive,
}

/// Parsed C99 / R 4.6 `sprintf` conversion specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SprintfConversion {
    /// Optional 1-based positional value index (`%n$`), or `None` for sequential consumption.
    pub value_arg_1based: Option<usize>,
    /// Field alignment and zero-padding mode (`'-'` / `'0'`).
    pub align: SprintfAlign,
    /// Non-negative sign prefix mode (`'+'` / `' '`).
    pub sign_style: SprintfSignStyle,
    /// Alternate form (`'#'`: `0` on `%o`, `0x`/`0X` on `%x`/`%X`, mandatory `.` on floats).
    pub alt_hash: bool,
    /// Field width specification.
    pub width: SprintfParamSource,
    /// Precision specification.
    pub precision: SprintfParamSource,
    /// Conversion specifier character (`d`, `i`, `o`, `x`, `X`, `f`, `F`, `e`, `E`, `g`, `G`, `a`, `A`, `s`).
    pub spec: char,
}

/// Token inside a parsed `sprintf` format template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SprintfToken {
    /// Verbatim literal run (including unescaped `%%` -> `"%"`).
    Literal(
        /// Literal text segment.
        String,
    ),
    /// Formatted conversion directive.
    Conversion(
        /// Parsed [`SprintfConversion`].
        SprintfConversion,
    ),
}

/// Scans `-`, `+`, `' '`, `#`, and `0` flags starting at `start_idx`.
///
/// # Arguments
/// * `chars` - Format character slice.
/// * `start_idx` - Cursor immediately after `%` (or `%n$`).
///
/// # Returns
/// `((SprintfAlign, SprintfSignStyle, alt_hash), next_idx)`.
fn parse_sprintf_flags(
    chars: &[char],
    start_idx: usize,
) -> ((SprintfAlign, SprintfSignStyle, bool), usize) {
    let mut idx = start_idx;
    let mut left_align = false;
    let mut always_sign = false;
    let mut space_sign = false;
    let mut alt_hash = false;
    let mut zero_pad = false;
    while let Some(&fch) = chars.get(idx) {
        match fch {
            '-' => left_align = true,
            '+' => always_sign = true,
            ' ' => space_sign = true,
            '#' => alt_hash = true,
            '0' => zero_pad = true,
            _ => break,
        }
        idx = idx.saturating_add(1);
    }
    let align = if left_align {
        SprintfAlign::Left
    } else if zero_pad {
        SprintfAlign::RightZero
    } else {
        SprintfAlign::RightSpace
    };
    let sign_style = if always_sign {
        SprintfSignStyle::AlwaysPlus
    } else if space_sign {
        SprintfSignStyle::SpacePositive
    } else {
        SprintfSignStyle::NegativeOnly
    };
    ((align, sign_style, alt_hash), idx)
}

/// Parses one complete `%...` conversion directive starting after the leading `'%'`.
///
/// # Arguments
/// * `chars` - Format character slice.
/// * `start_idx` - Cursor immediately after `'%'`.
///
/// # Returns
/// `(SprintfConversion, next_idx)` positioned past the conversion specifier character.
///
/// # Errors
/// Returns [`RookError::Runtime`] on `%0$`, unterminated `%`, or unsupported conversion characters.
fn parse_single_sprintf_conversion(
    chars: &[char],
    start_idx: usize,
) -> RookResult<(SprintfConversion, usize)> {
    let (value_arg_1based, after_pos) = try_parse_positional_dollar(chars, start_idx)?;
    let ((align, sign_style, alt_hash), after_flags) = parse_sprintf_flags(chars, after_pos);
    let (width, mut idx) = parse_width_or_prec_operand(chars, after_flags, false)?;

    let precision = if chars.get(idx) == Some(&'.') {
        idx = idx.saturating_add(1);
        let (p, after_p) = parse_width_or_prec_operand(chars, idx, true)?;
        idx = after_p;
        p
    } else {
        SprintfParamSource::Omitted
    };

    while matches!(chars.get(idx), Some(&('l' | 'h' | 'z'))) {
        idx = idx.saturating_add(1);
    }

    let Some(&spec) = chars.get(idx) else {
        return Err(RookError::Runtime {
            message: "unrecognised format specification '%' at end of string in sprintf".to_owned(),
            span: None,
        });
    };
    if !matches!(
        spec,
        'd' | 'i' | 'o' | 'x' | 'X' | 'f' | 'F' | 'e' | 'E' | 'g' | 'G' | 'a' | 'A' | 's'
    ) {
        return Err(RookError::Runtime {
            message: format!("unrecognised format specification '%{spec}' in sprintf"),
            span: None,
        });
    }

    Ok((
        SprintfConversion {
            value_arg_1based,
            align,
            sign_style,
            alt_hash,
            width,
            precision,
            spec,
        },
        idx.saturating_add(1),
    ))
}

/// Parses a single `sprintf` format string `fmt` into [`SprintfToken`]s.
///
/// Supports `%%`, `%n$` 1-based positional arguments, flags `-+# 0`, fixed or `*` / `*m$`
/// dynamic width & precision, optional length modifiers (`l`, `ll`, `h`, `z` ignored per R),
/// and conversions `d, i, o, x, X, f, F, e, E, g, G, a, A, s`.
///
/// # Arguments
/// * `fmt` - Format template string.
///
/// # Returns
/// Ordered vector of [`SprintfToken`]s.
///
/// # Errors
/// Returns [`RookError::Runtime`] on unterminated `%`, zero `%0$` index, or unsupported conversions.
pub fn parse_sprintf_template(fmt: &str) -> RookResult<Vec<SprintfToken>> {
    let chars: Vec<char> = fmt.chars().collect();
    let mut tokens: Vec<SprintfToken> = Vec::new();
    let mut lit = String::new();
    let mut idx = 0_usize;

    while let Some(&ch) = chars.get(idx) {
        if ch != '%' {
            lit.push(ch);
            idx = idx.saturating_add(1);
            continue;
        }
        idx = idx.saturating_add(1);
        if chars.get(idx) == Some(&'%') {
            lit.push('%');
            idx = idx.saturating_add(1);
            continue;
        }
        if !lit.is_empty() {
            tokens.push(SprintfToken::Literal(core::mem::take(&mut lit)));
        }
        let (conv, next_idx) = parse_single_sprintf_conversion(&chars, idx)?;
        idx = next_idx;
        tokens.push(SprintfToken::Conversion(conv));
    }

    if !lit.is_empty() {
        tokens.push(SprintfToken::Literal(lit));
    }
    Ok(tokens)
}

/// Parses an optional `<digits>$` 1-based positional specifier starting at `start_idx`.
///
/// # Arguments
/// * `chars` - Format character slice.
/// * `start_idx` - Starting index after `%` or `*`.
///
/// # Returns
/// `(Some(idx_1based), index_after_dollar)` if `<digits>$` is present, else `(None, start_idx)`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `<digits>$` specifies `0$` (1-based indices must be `>= 1`).
fn try_parse_positional_dollar(
    chars: &[char],
    start_idx: usize,
) -> RookResult<(Option<usize>, usize)> {
    let mut scan = start_idx;
    let mut num = 0_usize;
    let mut has_digit = false;
    while let Some(&c) = chars.get(scan) {
        if let Some(d) = c.to_digit(10) {
            has_digit = true;
            num = num
                .saturating_mul(10)
                .saturating_add(usize::try_from(d).unwrap_or(0));
            scan = scan.saturating_add(1);
        } else {
            break;
        }
    }
    if has_digit && chars.get(scan) == Some(&'$') {
        if num == 0 {
            return Err(RookError::Runtime {
                message: "invalid '%0$' zero-based argument index in sprintf".to_owned(),
                span: None,
            });
        }
        Ok((Some(num), scan.saturating_add(1)))
    } else {
        Ok((None, start_idx))
    }
}

/// Parses a field width or `.precision` operand (`*`, `*m$`, digits, or omitted).
///
/// # Arguments
/// * `chars` - Format character slice.
/// * `start_idx` - Current cursor position.
/// * `after_dot` - `true` when parsing precision immediately after `'.'` (empty -> `Fixed(0)`).
///
/// # Returns
/// `(SprintfParamSource, next_idx)`.
///
/// # Errors
/// Propagates zero-index `%0$` errors from `*0$`.
fn parse_width_or_prec_operand(
    chars: &[char],
    start_idx: usize,
    after_dot: bool,
) -> RookResult<(SprintfParamSource, usize)> {
    if chars.get(start_idx) == Some(&'*') {
        let after_star = start_idx.saturating_add(1);
        let (pos_opt, next_idx) = try_parse_positional_dollar(chars, after_star)?;
        return Ok((SprintfParamSource::DynamicArg(pos_opt), next_idx));
    }
    let mut scan = start_idx;
    let mut num = 0_usize;
    let mut has_digit = false;
    while let Some(&c) = chars.get(scan) {
        if let Some(d) = c.to_digit(10) {
            has_digit = true;
            num = num
                .saturating_mul(10)
                .saturating_add(usize::try_from(d).unwrap_or(0));
            scan = scan.saturating_add(1);
        } else {
            break;
        }
    }
    if has_digit {
        Ok((SprintfParamSource::Fixed(num), scan))
    } else if after_dot {
        Ok((SprintfParamSource::Fixed(0), start_idx))
    } else {
        Ok((SprintfParamSource::Omitted, start_idx))
    }
}

/// Formats a finite `f64` in C99 / R scientific notation (`%e` / `%E`: `d.dddde+dd`).
///
/// # Arguments
/// * `abs_val` - Non-negative finite `f64`.
/// * `prec` - Number of digits after decimal point.
/// * `uppercase` - `'E'` when `true`, `'e'` when `false`.
/// * `alt_hash` - Force `.` even when `prec == 0`.
/// * `trim_trailing_zeros` - Trim fractional trailing `'0'`s (for `%g` / `%G` without `#`).
///
/// # Returns
/// Formatted unsigned mantissa + exponent string.
#[must_use]
pub fn format_c99_scientific_unsigned(
    abs_val: f64,
    prec: usize,
    uppercase: bool,
    alt_hash: bool,
    trim_trailing_zeros: bool,
) -> String {
    let raw = format!("{abs_val:.prec$e}");
    let (mant, exp_raw) = raw.split_once('e').unwrap_or((&raw, "0"));
    let exp_num: i32 = exp_raw.parse::<i32>().unwrap_or(0);
    let mut mant_s = mant.to_owned();
    if trim_trailing_zeros && mant_s.contains('.') {
        while mant_s.ends_with('0') {
            let _ = mant_s.pop();
        }
        if !alt_hash && mant_s.ends_with('.') {
            let _ = mant_s.pop();
        }
    } else if prec == 0 && alt_hash {
        mant_s.push('.');
    }
    let e_ch = if uppercase { 'E' } else { 'e' };
    let e_sign = if exp_num >= 0 { '+' } else { '-' };
    let e_abs = exp_num.unsigned_abs();
    format!("{mant_s}{e_ch}{e_sign}{e_abs:02}")
}

/// Formats a finite `f64` in C99 / R `%g` / `%G` general significant-digit notation.
///
/// # Arguments
/// * `abs_val` - Non-negative finite `f64`.
/// * `sig_digits` - Significant digit count (`prec.max(1)`, default `6`).
/// * `uppercase` - `'E'` when `true`, `'e'` when `false`.
/// * `alt_hash` - Preserve trailing zeros and `.` when `true` (`#` flag).
///
/// # Returns
/// Formatted unsigned `%g`/`%G` string.
#[must_use]
pub fn format_c99_general_unsigned(
    abs_val: f64,
    sig_digits: usize,
    uppercase: bool,
    alt_hash: bool,
) -> String {
    let p = sig_digits.max(1);
    let sci_prec = p.saturating_sub(1);
    let probe = format!("{abs_val:.sci_prec$e}");
    let exp_num: i32 = probe
        .split_once('e')
        .and_then(|(_, e)| e.parse::<i32>().ok())
        .unwrap_or(0);
    let p_i32 = i32::try_from(p).unwrap_or(6);

    if exp_num < -4 || exp_num >= p_i32 {
        return format_c99_scientific_unsigned(abs_val, sci_prec, uppercase, alt_hash, !alt_hash);
    }

    let frac_digits = usize::try_from(p_i32.saturating_sub(1).saturating_sub(exp_num)).unwrap_or(0);
    let mut fixed = format!("{abs_val:.frac_digits$}");
    if !alt_hash && fixed.contains('.') {
        while fixed.ends_with('0') {
            let _ = fixed.pop();
        }
        if fixed.ends_with('.') {
            let _ = fixed.pop();
        }
    } else if alt_hash && !fixed.contains('.') {
        fixed.push('.');
    }
    fixed
}

/// Applies C99 / R width, alignment, sign, prefix (`0x`/`0`), and zero-padding to `body`.
///
/// Note: `is_special` (`true` for `"NA"`, `"NaN"`, `"Inf"`) suppresses `'0'`-padding so missing
/// values pad with spaces (`"  NA"`, never `"00NA"`).
///
/// # Arguments
/// Field-padding strategy for C99 / R `sprintf` and `formatC` formatted fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SprintfPadMode {
    /// Right-aligned with leading spaces before sign/radix prefix (`default`).
    RightSpace,
    /// Right-aligned with `'0'` digits inserted between sign/radix prefix and `body` (`'0'` flag).
    RightZero,
    /// Left-aligned with trailing spaces after `body` (`'-'` flag).
    LeftSpace,
}

impl SprintfPadMode {
    /// Resolves space-only padding alignment for strings, `"NA"`, `"NaN"`, or `"Inf"`.
    ///
    /// # Arguments
    /// * `left_align` - `true` for [`Self::LeftSpace`], `false` for [`Self::RightSpace`].
    ///
    /// # Returns
    /// Resolved [`SprintfPadMode`].
    #[must_use]
    pub const fn from_align(left_align: bool) -> Self {
        if left_align {
            Self::LeftSpace
        } else {
            Self::RightSpace
        }
    }

    /// Resolves numeric field padding from `(left_align, zero_pad)` flags (`'-'` overrides `'0'`).
    ///
    /// # Arguments
    /// * `left_align` - `true` when `'-'` flag is active.
    /// * `zero_pad` - `true` when `'0'` zero-fill flag is active.
    ///
    /// # Returns
    /// Resolved [`SprintfPadMode`].
    #[must_use]
    pub const fn from_numeric_flags(left_align: bool, zero_pad: bool) -> Self {
        if left_align {
            Self::LeftSpace
        } else if zero_pad {
            Self::RightZero
        } else {
            Self::RightSpace
        }
    }
}

/// Applies minimum field-width padding (`' '` or `'0'`) to `(sign_prefix, radix_prefix, body)`.
///
/// # Arguments
/// * `sign_prefix` - `""`, `"-"`, `"+"`, or `" "`.
/// * `radix_prefix` - `""`, `"0"`, `"0x"`, or `"0X"`.
/// * `body` - Formatted unsigned digits/text.
/// * `width` - Minimum total field width (`0` = no padding).
/// * `mode` - [`SprintfPadMode`] controlling left-space, right-zero, or right-space fill.
///
/// # Returns
/// Padded output [`String`].
#[must_use]
pub fn apply_sprintf_padding(
    sign_prefix: &str,
    radix_prefix: &str,
    body: &str,
    width: usize,
    mode: SprintfPadMode,
) -> String {
    let total_chars = sign_prefix
        .chars()
        .count()
        .saturating_add(radix_prefix.chars().count())
        .saturating_add(body.chars().count());
    if total_chars >= width {
        return format!("{sign_prefix}{radix_prefix}{body}");
    }
    let pad_len = width.saturating_sub(total_chars);
    match mode {
        SprintfPadMode::LeftSpace => {
            format!("{sign_prefix}{radix_prefix}{body}{}", " ".repeat(pad_len))
        }
        SprintfPadMode::RightZero => {
            format!("{sign_prefix}{radix_prefix}{}{body}", "0".repeat(pad_len))
        }
        SprintfPadMode::RightSpace => {
            format!("{}{sign_prefix}{radix_prefix}{body}", " ".repeat(pad_len))
        }
    }
}
