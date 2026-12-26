// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Low-level `strptime` token consumers and `StrptimeFields` accumulator.

use super::civil_tz::resolve_tz_offset;
use super::strptime_strftime::{MON_ABBR, MON_FULL, WDAY_ABBR, WDAY_FULL};
use core::iter::Peekable;
use core::str::Chars;
use rook_rt_core::seq::i64_to_f64_approx;

/// Mutable intermediate accumulator while parsing a single `strptime` input string.
#[derive(Debug, Default)]
pub(super) struct StrptimeFields {
    /// Parsed proleptic Gregorian year (`Some(...)` when set).
    pub(super) year: Option<i64>,
    /// Parsed century (`%C`, `Some(20)` for `20xx`).
    pub(super) century: Option<i64>,
    /// Parsed 2-digit year (`%y`, `0..=99`).
    pub(super) two_digit_year: Option<i64>,
    /// Parsed 1-based month (`1..=12`).
    pub(super) month: Option<u32>,
    /// Parsed 1-based day of month (`1..=31`).
    pub(super) day: Option<u32>,
    /// Parsed 1-based day of year (`%j`, `1..=366`).
    pub(super) day_of_year: Option<u32>,
    /// Parsed hour (`0..=23` or `1..=12` with `%p`).
    pub(super) hour: Option<i64>,
    /// Parsed `AM`/`PM` indicator (`false` = AM, `true` = PM).
    pub(super) is_pm: Option<bool>,
    /// Parsed minute (`0..=59`).
    pub(super) min: Option<i64>,
    /// Parsed floating-point seconds (`0.0..61.0`).
    pub(super) sec: Option<f64>,
    /// Explicit UTC offset seconds parsed from `%z` / `Z`.
    pub(super) explicit_offset: Option<i32>,
    /// Direct Unix epoch seconds parsed from `%s`.
    pub(super) direct_epoch_sec: Option<f64>,
}

/// Consumes up to `max_digits` ASCII digits (with optional leading spaces if `allow_space`) from `rest`.
///
/// # Arguments
/// * `rest` - Remaining input slice.
/// * `max_digits` - Maximum digits to consume.
/// * `allow_space` - Whether leading `' '` characters are skipped before digits.
///
/// # Returns
/// `Some((parsed_u32, remaining_slice))` when at least 1 digit was consumed.
#[must_use]
fn consume_uint(rest: &str, max_digits: usize, allow_space: bool) -> Option<(u32, &str)> {
    let s = if allow_space {
        rest.trim_start_matches(' ')
    } else {
        rest
    };
    let mut end = 0_usize;
    let mut val = 0_u32;
    for b in s.bytes().take(max_digits) {
        if b.is_ascii_digit() {
            val = val
                .saturating_mul(10)
                .saturating_add(u32::from(b.saturating_sub(b'0')));
            end = end.saturating_add(1);
        } else {
            break;
        }
    }
    (end > 0).then(|| (val, s.get(end..).unwrap_or("")))
}

/// Consumes a signed integer (`%Y` or `%s`) of up to `max_digits` digits after optional `+`/`-`.
///
/// # Arguments
/// * `rest` - Remaining input slice.
/// * `max_digits` - Maximum digit count after sign (`0` means unlimited).
///
/// # Returns
/// `Some((parsed_i64, remaining_slice))`.
#[must_use]
fn consume_signed_i64(rest: &str, max_digits: usize) -> Option<(i64, &str)> {
    let (sign, after_sign) = match (rest.strip_prefix('-'), rest.strip_prefix('+')) {
        (Some(r), _) => (-1_i64, r),
        (None, Some(r)) => (1_i64, r),
        (None, None) => (1_i64, rest),
    };
    let mut end = 0_usize;
    let mut mag = 0_i64;
    for (idx, b) in after_sign.bytes().enumerate() {
        if b.is_ascii_digit() && (max_digits == 0 || end < max_digits) {
            mag = mag
                .saturating_mul(10)
                .saturating_add(i64::from(b.saturating_sub(b'0')));
            end = idx.saturating_add(1);
        } else {
            break;
        }
    }
    (end > 0).then(|| {
        (
            sign.saturating_mul(mag),
            after_sign.get(end..).unwrap_or(""),
        )
    })
}

/// Case-insensitively matches `rest` against `full_table` (longest first) and `abbr_table`.
///
/// # Arguments
/// * `rest` - Remaining input slice.
/// * `full_table` - Full names (`January..` or `Sunday..`).
/// * `abbr_table` - Abbreviated names (`Jan..` or `Sun..`).
///
/// # Returns
/// `Some((index0, remaining_slice))` when matched.
#[must_use]
fn consume_name_ci<'a>(
    rest: &'a str,
    full_table: &[&str],
    abbr_table: &[&str],
) -> Option<(usize, &'a str)> {
    for (idx, &full) in full_table.iter().enumerate() {
        if rest.len() >= full.len()
            && rest
                .get(..full.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(full))
        {
            return Some((idx, rest.get(full.len()..).unwrap_or("")));
        }
    }
    for (idx, &abbr) in abbr_table.iter().enumerate() {
        if rest.len() >= abbr.len()
            && rest
                .get(..abbr.len())
                .is_some_and(|p| p.eq_ignore_ascii_case(abbr))
        {
            return Some((idx, rest.get(abbr.len()..).unwrap_or("")));
        }
    }
    None
}

/// Parses `%OS` (`%OS0`..`%OS6`) whole + fractional seconds from `input`.
///
/// # Arguments
/// * `chars` - Peekable format character iterator positioned after `'O'`.
/// * `input` - Remaining input slice.
/// * `fields` - Mutable [`StrptimeFields`] accumulator.
///
/// # Returns
/// `Some(remaining_tail)` when matched.
fn consume_strptime_os<'a>(
    chars: &mut Peekable<Chars<'_>>,
    input: &'a str,
    fields: &mut StrptimeFields,
) -> Option<&'a str> {
    if chars.next()? != 'S' {
        return None;
    }
    if chars
        .peek()
        .and_then(|c| c.to_digit(10))
        .is_some_and(|d| d <= 6)
    {
        let _ = chars.next();
    }
    let (s_whole, mut tail) = consume_uint(input, 2, false)?;
    if s_whole > 60 {
        return None;
    }
    let mut sec_val = f64::from(s_whole);
    if let Some(after_dot) = tail.strip_prefix('.').or_else(|| tail.strip_prefix(',')) {
        let mut end = 0_usize;
        for (idx, b) in after_dot.bytes().enumerate() {
            if b.is_ascii_digit() {
                end = idx.saturating_add(1);
            } else {
                break;
            }
        }
        if end > 0 {
            let frac_txt = format!("0.{}", after_dot.get(..end).unwrap_or("0"));
            let frac_val: f64 = frac_txt.parse().unwrap_or(0.0);
            sec_val += frac_val;
            tail = after_dot.get(end..).unwrap_or("");
        }
    }
    fields.sec = Some(sec_val);
    Some(tail)
}

/// Parses `%z` (`Z`, `+HHMM`, `+HH:MM`, `-HH`) or `%Z` timezone designator from `input`.
///
/// # Arguments
/// * `spec` - `'z'` or `'Z'`.
/// * `input` - Remaining input slice.
/// * `fields` - Mutable [`StrptimeFields`] accumulator.
///
/// # Returns
/// `Some(remaining_tail)` when matched.
fn consume_strptime_tz<'a>(
    spec: char,
    input: &'a str,
    fields: &mut StrptimeFields,
) -> Option<&'a str> {
    if spec == 'Z' {
        let mut end = 0_usize;
        for (idx, ch_z) in input.char_indices() {
            if matches!(ch_z, 'A'..='Z' | 'a'..='z' | '/' | '_' | '+' | '-')
                || (end > 0 && ch_z.is_ascii_digit())
            {
                end = idx.saturating_add(ch_z.len_utf8());
            } else {
                break;
            }
        }
        if end == 0 {
            return None;
        }
        let z_tok = input.get(..end).unwrap_or("");
        if let Ok(info) = resolve_tz_offset(z_tok, 0.0) {
            fields.explicit_offset = Some(info.gmtoff_secs);
        }
        return Some(input.get(end..).unwrap_or(""));
    }

    if let Some(tail) = input.strip_prefix('Z').or_else(|| input.strip_prefix('z')) {
        fields.explicit_offset = Some(0);
        return Some(tail);
    }
    let (sign, after_s) = if let Some(r) = input.strip_prefix('+') {
        (1_i32, r)
    } else {
        (-1_i32, input.strip_prefix('-')?)
    };
    let (hh, after_h) = consume_uint(after_s, 2, false)?;
    let (mm, tail) = if let Some(after_colon) = after_h.strip_prefix(':') {
        consume_uint(after_colon, 2, false)?
    } else if after_h.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        consume_uint(after_h, 2, false).unwrap_or((0, after_h))
    } else {
        (0, after_h)
    };
    if hh > 15 || mm >= 60 {
        return None;
    }
    let hh_i = i32::try_from(hh).unwrap_or(0);
    let mm_i = i32::try_from(mm).unwrap_or(0);
    fields.explicit_offset = Some(
        sign.saturating_mul(
            hh_i.saturating_mul(3_600)
                .saturating_add(mm_i.saturating_mul(60)),
        ),
    );
    Some(tail)
}

/// Parses a single date or weekday `strptime` specifier (`Y, y, C, m, b, h, B, d, e, j, w, u, a, A`).
///
/// # Arguments
/// * `spec` - Specifier character.
/// * `input` - Remaining input slice.
/// * `fields` - Mutable [`StrptimeFields`] accumulator.
///
/// # Returns
/// `Some(remaining_tail)` when matched.
fn consume_strptime_date_spec<'a>(
    spec: char,
    input: &'a str,
    fields: &mut StrptimeFields,
) -> Option<&'a str> {
    match spec {
        'Y' => {
            let (y, tail) = consume_signed_i64(input, 4)?;
            fields.year = Some(y);
            Some(tail)
        }
        'y' => {
            let (y2, tail) = consume_uint(input, 2, false)?;
            fields.two_digit_year = Some(i64::from(y2));
            Some(tail)
        }
        'C' => {
            let (c, tail) = consume_signed_i64(input, 2)?;
            fields.century = Some(c);
            Some(tail)
        }
        'm' => {
            let (m, tail) =
                consume_uint(input, 2, false).filter(|&(m, _)| (1..=12).contains(&m))?;
            fields.month = Some(m);
            Some(tail)
        }
        'b' | 'h' | 'B' => {
            let (m0, tail) = consume_name_ci(input, &MON_FULL, &MON_ABBR)?;
            fields.month = Some(u32::try_from(m0.saturating_add(1)).unwrap_or(1));
            Some(tail)
        }
        'd' | 'e' => {
            let (d, tail) = consume_uint(input, 2, true).filter(|&(d, _)| (1..=31).contains(&d))?;
            fields.day = Some(d);
            Some(tail)
        }
        'j' => {
            let (j, tail) =
                consume_uint(input, 3, false).filter(|&(j, _)| (1..=366).contains(&j))?;
            fields.day_of_year = Some(j);
            Some(tail)
        }
        'w' => consume_uint(input, 1, false)
            .filter(|&(w, _)| w <= 6)
            .map(|(_, tail)| tail),
        'u' => consume_uint(input, 1, false)
            .filter(|&(u, _)| (1..=7).contains(&u))
            .map(|(_, tail)| tail),
        'a' | 'A' => consume_name_ci(input, &WDAY_FULL, &WDAY_ABBR).map(|(_, tail)| tail),
        _ => None,
    }
}

/// Parses a single time, timezone, or epoch `strptime` specifier (`H, I, p, M, S, O, z, Z, s`).
///
/// # Arguments
/// * `spec` - Specifier character.
/// * `chars` - Peekable format character iterator.
/// * `input` - Remaining input slice.
/// * `fields` - Mutable [`StrptimeFields`] accumulator.
///
/// # Returns
/// `Some(remaining_tail)` when matched.
fn consume_strptime_time_spec<'a>(
    spec: char,
    chars: &mut Peekable<Chars<'_>>,
    input: &'a str,
    fields: &mut StrptimeFields,
) -> Option<&'a str> {
    match spec {
        'H' => {
            let (h, tail) = consume_uint(input, 2, true).filter(|&(h, _)| h <= 23)?;
            fields.hour = Some(i64::from(h));
            fields.is_pm = None;
            Some(tail)
        }
        'I' => {
            let (h12, tail) =
                consume_uint(input, 2, true).filter(|&(h, _)| (1..=12).contains(&h))?;
            fields.hour = Some(i64::from(h12));
            Some(tail)
        }
        'p' => {
            let pfx = input.get(..2)?;
            if pfx.eq_ignore_ascii_case("AM") {
                fields.is_pm = Some(false);
            } else if pfx.eq_ignore_ascii_case("PM") {
                fields.is_pm = Some(true);
            } else {
                return None;
            }
            Some(input.get(2..).unwrap_or(""))
        }
        'M' => {
            let (m, tail) = consume_uint(input, 2, false).filter(|&(m, _)| m <= 59)?;
            fields.min = Some(i64::from(m));
            Some(tail)
        }
        'S' => {
            let (s, tail) = consume_uint(input, 2, false).filter(|&(s, _)| s <= 60)?;
            fields.sec = Some(f64::from(s));
            Some(tail)
        }
        'O' => consume_strptime_os(chars, input, fields),
        'z' | 'Z' => consume_strptime_tz(spec, input, fields),
        's' => {
            let (es, tail) = consume_signed_i64(input, 0)?;
            fields.direct_epoch_sec = Some(i64_to_f64_approx(es));
            Some(tail)
        }
        _ => None,
    }
}

/// Applies one format string into `fields`, returning the unconsumed tail of `input`.
///
/// # Arguments
/// * `input` - Input substring.
/// * `fmt_str` - Format specification.
/// * `fields` - Mutable [`StrptimeFields`] accumulator.
///
/// # Returns
/// `Some(remaining_tail)` on successful match, `None` on mismatch.
pub(super) fn match_strptime_tokens<'a>(
    mut input: &'a str,
    fmt_str: &str,
    fields: &mut StrptimeFields,
) -> Option<&'a str> {
    let mut chars = fmt_str.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch.is_ascii_whitespace() {
            let trimmed = input.trim_start_matches(|c: char| c.is_ascii_whitespace());
            if trimmed.len() == input.len() {
                return None;
            }
            input = trimmed;
            continue;
        }
        if ch != '%' {
            let next_in = input.chars().next()?;
            if next_in != ch {
                return None;
            }
            input = input.get(ch.len_utf8()..).unwrap_or("");
            continue;
        }
        let spec = chars.next()?;
        input = match spec {
            '%' => input.strip_prefix('%')?,
            'n' | 't' => input.trim_start_matches(|c: char| c.is_ascii_whitespace()),
            'F' => match_strptime_tokens(input, "%Y-%m-%d", fields)?,
            'T' | 'X' => match_strptime_tokens(input, "%H:%M:%S", fields)?,
            'R' => match_strptime_tokens(input, "%H:%M", fields)?,
            'D' => match_strptime_tokens(input, "%m/%d/%y", fields)?,
            _ => {
                if let Some(tail) = consume_strptime_date_spec(spec, input, fields) {
                    tail
                } else {
                    consume_strptime_time_spec(spec, &mut chars, input, fields)?
                }
            }
        };
    }
    Some(input)
}
