// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 `strptime` parser, `strftime` formatter, and default temporal `as.character` hooks.

use super::civil_tz::{
    BrokenDownTime, LocalCivilFields, civil_from_days, days_from_civil, f64_floor_to_i64,
    is_leap_year, local_fields_to_utc_seconds, resolve_tz_offset, utc_seconds_to_broken_down,
    validate_civil_date,
};
use super::date_posix::{
    build_posixlt_rval, eval_as_posix, extract_constructed_doubles, extract_tzone_str,
    posixlt_to_epoch_seconds,
};
use super::strptime_tokens::{StrptimeFields, match_strptime_tokens};
use core::fmt::Write as _;
use core::iter::Peekable;
use core::str::Chars;
use rook_core::RDouble;
use rook_error::RookResult;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::core_types::has_s3_class;
use rook_eval_core::value::{AtomicStorage, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_core::seq::i64_to_f64_approx;
use std::rc::Rc;

/// Abbreviated English weekday names (`0 = Sun .. 6 = Sat`).
pub(super) const WDAY_ABBR: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Full English weekday names (`0 = Sunday .. 6 = Saturday`).
pub(super) const WDAY_FULL: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// Abbreviated English month names (`0 = Jan .. 11 = Dec`).
pub(super) const MON_ABBR: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Full English month names (`0 = January .. 11 = December`).
pub(super) const MON_FULL: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// Formats a date or weekday specifier (`Y, y, C, m, b, h, B, d, e, F, D, j, w, u, a, A`) into `out`.
///
/// # Arguments
/// * `out` - Output buffer.
/// * `spec` - `strftime` conversion specifier character.
/// * `bdt` - Broken-down local timestamp.
///
/// # Returns
/// `true` when `spec` was handled by this helper, `false` otherwise.
fn write_strftime_date_spec(out: &mut String, spec: char, bdt: &BrokenDownTime) -> bool {
    let full_year = i64::from(bdt.year_since_1900).saturating_add(1900);
    let mon1 = bdt.mon0.saturating_add(1);
    let mon_idx = usize::try_from(bdt.mon0).unwrap_or(0).min(11);
    let wday_idx = usize::try_from(bdt.wday0).unwrap_or(0).min(6);
    match spec {
        '%' => out.push('%'),
        'n' => out.push('\n'),
        't' => out.push('\t'),
        'Y' if full_year < 0 => {
            let _ = write!(out, "-{:04}", full_year.unsigned_abs());
        }
        'Y' => {
            let _ = write!(out, "{full_year:04}");
        }
        'y' => {
            let _ = write!(out, "{:02}", full_year.rem_euclid(100));
        }
        'C' => {
            let _ = write!(out, "{:02}", full_year.div_euclid(100));
        }
        'm' => {
            let _ = write!(out, "{mon1:02}");
        }
        'b' | 'h' => out.push_str(MON_ABBR.get(mon_idx).copied().unwrap_or("Jan")),
        'B' => out.push_str(MON_FULL.get(mon_idx).copied().unwrap_or("January")),
        'd' => {
            let _ = write!(out, "{:02}", bdt.mday);
        }
        'e' => {
            let _ = write!(out, "{:2}", bdt.mday);
        }
        'F' => {
            let _ = write!(out, "{full_year:04}-{mon1:02}-{:02}", bdt.mday);
        }
        'D' => {
            let _ = write!(
                out,
                "{mon1:02}/{:02}/{:02}",
                bdt.mday,
                full_year.rem_euclid(100)
            );
        }
        'j' => {
            let _ = write!(out, "{:03}", bdt.yday0.saturating_add(1));
        }
        'w' => {
            let _ = write!(out, "{}", bdt.wday0);
        }
        'u' => {
            let iso_w = if bdt.wday0 == 0 { 7 } else { bdt.wday0 };
            let _ = write!(out, "{iso_w}");
        }
        'a' => out.push_str(WDAY_ABBR.get(wday_idx).copied().unwrap_or("Sun")),
        'A' => out.push_str(WDAY_FULL.get(wday_idx).copied().unwrap_or("Sunday")),
        _ => return false,
    }
    true
}

/// Formats a time, fractional-second (`%OS`), or timezone specifier into `out`.
///
/// # Arguments
/// * `out` - Output buffer.
/// * `spec` - `strftime` conversion specifier character.
/// * `chars` - Peekable format character iterator (consumed by `%OS[0-6]`).
/// * `bdt` - Broken-down local timestamp.
/// * `utc_epoch_sec` - UTC epoch seconds for `%s`.
fn write_strftime_time_spec(
    out: &mut String,
    spec: char,
    chars: &mut Peekable<Chars<'_>>,
    bdt: &BrokenDownTime,
    utc_epoch_sec: f64,
) {
    let sec_whole = f64_floor_to_i64(bdt.sec).unwrap_or(0).clamp(0, 60);
    let sec_frac = (bdt.sec - i64_to_f64_approx(sec_whole)).clamp(0.0, 0.999_999_999);
    let off_secs = bdt.gmtoff.unwrap_or(0);
    let off_sign = if off_secs >= 0 { '+' } else { '-' };
    let off_abs = off_secs.unsigned_abs();
    let off_hh = off_abs.div_euclid(3_600);
    let off_mm = off_abs.rem_euclid(3_600).div_euclid(60);

    match spec {
        'H' => {
            let _ = write!(out, "{:02}", bdt.hour);
        }
        'I' => {
            let h12 = match bdt.hour.rem_euclid(12) {
                0 => 12,
                r => r,
            };
            let _ = write!(out, "{h12:02}");
        }
        'p' => out.push_str(if bdt.hour < 12 { "AM" } else { "PM" }),
        'M' => {
            let _ = write!(out, "{:02}", bdt.min);
        }
        'S' => {
            let _ = write!(out, "{sec_whole:02}");
        }
        'O' if chars.peek().copied() == Some('S') => {
            let _ = chars.next();
            let digits = chars
                .peek()
                .and_then(|c| c.to_digit(10))
                .filter(|&d| d <= 6);
            if digits.is_some() {
                let _ = chars.next();
            }
            let prec = usize::try_from(digits.unwrap_or(3)).unwrap_or(3);
            if prec == 0 {
                let _ = write!(out, "{sec_whole:02}");
            } else {
                let frac_str = format!("{sec_frac:.prec$}");
                let tail = frac_str.strip_prefix("0.").unwrap_or("000");
                let _ = write!(out, "{sec_whole:02}.{tail}");
            }
        }
        'T' | 'X' => {
            let _ = write!(out, "{:02}:{:02}:{sec_whole:02}", bdt.hour, bdt.min);
        }
        'R' => {
            let _ = write!(out, "{:02}:{:02}", bdt.hour, bdt.min);
        }
        'z' => {
            let _ = write!(out, "{off_sign}{off_hh:02}{off_mm:02}");
        }
        'Z' => out.push_str(&bdt.zone),
        's' => {
            let es = f64_floor_to_i64(utc_epoch_sec).unwrap_or(0);
            let _ = write!(out, "{es}");
        }
        other => {
            out.push('%');
            out.push(other);
        }
    }
}

/// Formats one [`BrokenDownTime`] according to POSIX / R 4.6 `strftime` specification `fmt_str`.
///
/// # Arguments
/// * `bdt` - Local [`BrokenDownTime`].
/// * `utc_epoch_sec` - Corresponding UTC epoch seconds (for `%s`).
/// * `fmt_str` - Format string.
/// * `usetz` - Whether to append `" <zone>"` at the end.
///
/// # Returns
/// Formatted timestamp string.
#[must_use]
pub fn format_strftime_one(
    bdt: &BrokenDownTime,
    utc_epoch_sec: f64,
    fmt_str: &str,
    usetz: bool,
) -> String {
    let mut out = String::with_capacity(fmt_str.len().saturating_add(16));
    let mut chars = fmt_str.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        if !write_strftime_date_spec(&mut out, spec, bdt) {
            write_strftime_time_spec(&mut out, spec, &mut chars, bdt, utc_epoch_sec);
        }
    }
    if usetz && !bdt.zone.is_empty() {
        out.push(' ');
        out.push_str(&bdt.zone);
    }
    out
}

/// Parses `input` against POSIX / R 4.6 format `fmt_str` in timezone `tz`.
///
/// # Arguments
/// * `input` - Input timestamp text.
/// * `fmt_str` - `strptime` format specification.
/// * `tz` - Target timezone identifier.
/// * `require_full` - If `true`, trailing non-whitespace characters reject the match.
///
/// # Returns
/// `Ok(Some((utc_epoch_seconds, BrokenDownTime)))` when matched, `Ok(None)` on format mismatch.
///
/// # Errors
/// Returns [`rook_error::RookError::TemporalParseInvalid`] (`E1102`) if `tz` is invalid.
pub fn parse_strptime_one(
    input: &str,
    fmt_str: &str,
    tz: &str,
    require_full: bool,
) -> RookResult<Option<(f64, BrokenDownTime)>> {
    let _ = resolve_tz_offset(tz, 0.0)?;
    let mut fields = StrptimeFields::default();
    let Some(rem) = match_strptime_tokens(input, fmt_str, &mut fields) else {
        return Ok(None);
    };
    if require_full && !rem.trim().is_empty() {
        return Ok(None);
    }
    if let Some(es) = fields.direct_epoch_sec {
        let bdt_opt = utc_seconds_to_broken_down(RDouble::from_f64(es), tz).unwrap_or(None);
        return Ok(bdt_opt.map(|b| (es, b)));
    }

    let year = match (fields.year, fields.two_digit_year, fields.century) {
        (Some(y), _, _) => y,
        (None, Some(y2), Some(c)) => c.saturating_mul(100).saturating_add(y2),
        (None, Some(y2), None) => {
            if y2 <= 68 {
                2000_i64.saturating_add(y2)
            } else {
                1900_i64.saturating_add(y2)
            }
        }
        (None, None, _) => 1970,
    };

    let (month, day) = if let Some(j) = fields.day_of_year {
        let max_j = if is_leap_year(year) { 366 } else { 365 };
        if j > max_j {
            return Ok(None);
        }
        let jan1 = days_from_civil(year, 1, 1);
        let cd = civil_from_days(jan1.saturating_add(i64::from(j.saturating_sub(1))));
        (cd.month, cd.day)
    } else {
        let m = fields.month.unwrap_or(1);
        let d = fields.day.unwrap_or(1);
        if validate_civil_date(year, m, d).is_none() {
            return Ok(None);
        }
        (m, d)
    };

    let mut hour = fields.hour.unwrap_or(0);
    if let Some(pm) = fields.is_pm {
        if pm && hour < 12 {
            hour = hour.saturating_add(12);
        } else if !pm && hour == 12 {
            hour = 0;
        }
    }
    let utc_sec = local_fields_to_utc_seconds(
        LocalCivilFields {
            year,
            month1: i64::from(month),
            mday: i64::from(day),
            hour,
            min: fields.min.unwrap_or(0),
            sec: fields.sec.unwrap_or(0.0),
        },
        fields.explicit_offset,
        tz,
    )
    .unwrap_or(0.0);
    let bdt_opt = utc_seconds_to_broken_down(RDouble::from_f64(utc_sec), tz).unwrap_or(None);
    Ok(bdt_opt.map(|b| (utc_sec, b)))
}

/// Formats a `"Date"` [`RVal`] as ISO-8601 `"YYYY-MM-DD"` strings (`None` for `NA`/`NaN`/`±Inf`).
///
/// # Arguments
/// * `val` - `"Date"` [`RVal`].
///
/// # Returns
/// `Some(Vec<Option<String>>)` when `val` inherits `"Date"`, else `None`.
#[must_use]
pub fn format_date_vec_default(val: &RVal) -> Option<Vec<Option<String>>> {
    if !has_s3_class(val, "Date") {
        return None;
    }
    let out = extract_constructed_doubles(val)
        .into_iter()
        .map(|d| {
            if d.is_na_or_nan() {
                return None;
            }
            let days = f64_floor_to_i64(d.to_f64())?;
            let cd = civil_from_days(days);
            if cd.year < 0 {
                Some(format!(
                    "-{:04}-{:02}-{:02}",
                    cd.year.unsigned_abs(),
                    cd.month,
                    cd.day
                ))
            } else {
                Some(format!("{:04}-{:02}-{:02}", cd.year, cd.month, cd.day))
            }
        })
        .collect();
    Some(out)
}

/// Formats a `"POSIXct"` or `"POSIXlt"` [`RVal`] as `"YYYY-MM-DD HH:MM:SS"` strings (`None` for `NA`).
///
/// # Arguments
/// * `val` - `POSIXct` or `POSIXlt` [`RVal`].
///
/// # Returns
/// `Some(Vec<Option<String>>)` when `val` inherits `"POSIXct"` or `"POSIXlt"`, else `None`.
#[must_use]
pub fn format_posixt_vec_default(val: &RVal) -> Option<Vec<Option<String>>> {
    if has_s3_class(val, "POSIXlt") {
        let (secs, tz, _) = posixlt_to_epoch_seconds(val).ok()?;
        let out = secs
            .into_iter()
            .map(|es| {
                let bdt = utc_seconds_to_broken_down(es.raw(), &tz).ok().flatten()?;
                Some(format_strftime_one(
                    &bdt,
                    es.raw().to_f64(),
                    "%Y-%m-%d %H:%M:%S",
                    false,
                ))
            })
            .collect();
        return Some(out);
    }
    if !has_s3_class(val, "POSIXct") {
        return None;
    }
    let tz = extract_tzone_str(val);
    let out = extract_constructed_doubles(val)
        .into_iter()
        .map(|d| {
            let bdt = utc_seconds_to_broken_down(d, &tz).ok().flatten()?;
            Some(format_strftime_one(
                &bdt,
                d.to_f64(),
                "%Y-%m-%d %H:%M:%S",
                false,
            ))
        })
        .collect();
    Some(out)
}

/// Evaluates `strptime(x, format, tz = "")` returning a `POSIXlt` object.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `POSIXlt` [`RVal`].
///
/// # Errors
/// Propagates missing `format`, coercion, or invalid `tz` errors.
pub fn eval_strptime_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let fmt_val = Vm::arg_by_tag_or_pos(args, "format", 1)
        .ok_or_else(|| rt_err("argument \"format\" is missing, with no default"))?;
    let tz = Vm::arg_by_tag_or_pos(args, "tz", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let _ = resolve_tz_offset(&tz, 0.0)?;

    let chrs = to_chr_vec(x)?;
    let fmts = to_chr_vec(fmt_val)?;
    if fmts.is_empty() {
        return Err(rt_err("invalid 'format' argument"));
    }
    let names = x.attrs().and_then(|a| a.names.clone());
    let mut bdts = Vec::with_capacity(chrs.len());
    for (i, item) in chrs.into_iter().enumerate() {
        let f_opt = fmts
            .get(i.checked_rem(fmts.len()).unwrap_or(0))
            .cloned()
            .flatten();
        if let (Some(s), Some(f)) = (item, f_opt)
            && let Some((_, bdt)) = parse_strptime_one(&s, &f, &tz, false).unwrap_or(None)
        {
            bdts.push(Some(bdt));
        } else {
            bdts.push(None);
        }
    }
    Ok(build_posixlt_rval(&bdts, &tz, names))
}

/// Evaluates `strftime(x, format = "", tz = "", usetz = FALSE)` and `format.Date` / `format.POSIX*`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `is_date_default` - `true` when invoked via `format.Date` (defaults `format` to `"%Y-%m-%d"`).
///
/// # Returns
/// Formatted character vector [`RVal`] preserving `names`.
///
/// # Errors
/// Propagates temporal coercion or invalid `tz` errors.
pub fn eval_strftime_or_format(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    is_date_default: bool,
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let fmt_str = Vm::arg_by_tag_or_pos(args, "format", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let tz_override = Vm::arg_by_tag_or_pos(args, "tz", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let usetz = Vm::arg_by_tag_or_pos(args, "usetz", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let default_fmt = if is_date_default || has_s3_class(x, "Date") {
        "%Y-%m-%d"
    } else {
        "%Y-%m-%d %H:%M:%S"
    };
    let eff_fmt = if fmt_str.is_empty() {
        default_fmt
    } else {
        fmt_str.as_str()
    };

    let mut posix_args = vec![(Some("x".to_owned()), x.clone())];
    if let Some(tz_s) = &tz_override {
        posix_args.push((Some("tz".to_owned()), RVal::scalar_str(tz_s.clone())));
    }
    let ct = eval_as_posix(vm, &posix_args, false)?;
    let obj_tz = extract_tzone_str(&ct);
    let eff_tz = tz_override
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&obj_tz);

    let names = x.attrs().and_then(|a| a.names.clone());
    let dbls = extract_constructed_doubles(&ct);
    let mut out = Vec::with_capacity(dbls.len());
    for d in dbls {
        if let Some(bdt) = utc_seconds_to_broken_down(d, eff_tz).unwrap_or(None) {
            out.push(Some(format_strftime_one(&bdt, d.to_f64(), eff_fmt, usetz)));
        } else {
            out.push(None);
        }
    }
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(out),
        RAttrs {
            names,
            ..RAttrs::default()
        },
    ))))
}
