// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Proleptic Gregorian Howard-Hinnant civil calendar and IANA/UTC timezone engine.
//!
//! Provides pure-integer `CivilDate` conversions, `TzOffsetInfo`, `BrokenDownTime`,
//! `LocalCivilFields`, and deterministic IANA DST rules (`resolve_tz_offset`).

use rook_core::RDouble;
use rook_error::{RookError, RookResult};
use rook_rt_core::seq::i64_to_f64_approx;

/// Proleptic Gregorian civil calendar date `(year, month 1..=12, day 1..=31)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CivilDate {
    /// Signed proleptic Gregorian year (`1970`, `2026`, `0` = 1 BCE, negative for earlier BCE).
    pub year: i64,
    /// 1-based month of year (`1 = January .. 12 = December`).
    pub month: u32,
    /// 1-based day of month (`1..=31`).
    pub day: u32,
}

/// Unnormalized local civil date-time components passed to [`local_fields_to_utc_seconds`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalCivilFields {
    /// Full signed civil year (`1900 + POSIXlt$year`).
    pub year: i64,
    /// Signed 1-based month (may be `<= 0` or `> 12` during `POSIXlt` normalization).
    pub month1: i64,
    /// Signed 1-based day of month (may be `<= 0` or `> 31`).
    pub mday: i64,
    /// Signed hour.
    pub hour: i64,
    /// Signed minute.
    pub min: i64,
    /// Floating-point seconds within minute.
    pub sec: f64,
}

/// Resolved UTC offset, DST indicator, and abbreviation for an instant in a timezone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TzOffsetInfo {
    /// Seconds east of UTC (`+46800` for `NZDT`, `-18000` for `EST`).
    pub gmtoff_secs: i32,
    /// Daylight saving time flag (`0` = standard, `1` = DST).
    pub isdst: i32,
    /// Timezone abbreviation (`"UTC"`, `"EST"`, `"EDT"`, `"NZST"`, `"NZDT"`, etc.).
    pub zone_abbr: String,
}

/// Broken-down local calendar timestamp corresponding to one element of R's `POSIXlt`.
#[derive(Debug, Clone, PartialEq)]
pub struct BrokenDownTime {
    /// Seconds within minute (`0.0 .. < 61.0`, preserving fractional seconds).
    pub sec: f64,
    /// Minutes after the hour (`0..=59`).
    pub min: i32,
    /// Hours since midnight (`0..=23`).
    pub hour: i32,
    /// 1-based day of the month (`1..=31`).
    pub mday: i32,
    /// 0-based month of the year (`0 = January .. 11 = December`).
    pub mon0: i32,
    /// Years since `1900` (`year - 1900`).
    pub year_since_1900: i32,
    /// 0-based day of week (`0 = Sunday .. 6 = Saturday`).
    pub wday0: i32,
    /// 0-based day of year (`0..=365`).
    pub yday0: i32,
    /// Daylight saving time flag (`0` or `1`).
    pub isdst: i32,
    /// Timezone abbreviation (`"UTC"`, `"NZDT"`, etc.).
    pub zone: String,
    /// Seconds east of UTC (`None` for pure UTC 9-component `POSIXlt`).
    pub gmtoff: Option<i32>,
}

/// Converts a finite `f64` floor value to `i64` without `as` casts.
///
/// # Arguments
/// * `val` - Input floating-point value.
///
/// # Returns
/// `Some(floor(val))` when representable in `i64`, else `None`.
#[must_use]
pub fn f64_floor_to_i64(val: f64) -> Option<i64> {
    format!("{:.0}", val.floor()).parse::<i64>().ok()
}

/// Returns `true` when proleptic Gregorian `year` is a leap year (`366` days).
///
/// # Arguments
/// * `year` - Signed proleptic Gregorian year.
///
/// # Returns
/// `true` iff divisible by `4` and (`!divisible by 100` or `divisible by 400`).
#[must_use]
pub const fn is_leap_year(year: i64) -> bool {
    (year.rem_euclid(4) == 0 && year.rem_euclid(100) != 0) || year.rem_euclid(400) == 0
}

/// Returns the number of days in `month` (`1..=12`) of proleptic Gregorian `year`.
///
/// # Arguments
/// * `year` - Signed proleptic Gregorian year.
/// * `month` - 1-based month (`1..=12`; returns `0` outside `1..=12`).
///
/// # Returns
/// Day count in `month` (`28..=31`, or `0` if `month` is out of range).
#[must_use]
pub const fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Computes days since `1970-01-01` from a proleptic Gregorian `(year, month, day)` triple.
///
/// Uses Howard Hinnant's pure-integer era algorithm (`146,097` days per 400-year cycle).
///
/// # Arguments
/// * `year` - Signed proleptic Gregorian year.
/// * `month` - 1-based month (`1..=12`).
/// * `day` - 1-based day (`1..=31`).
///
/// # Returns
/// Signed day offset relative to `1970-01-01` (`0` for `1970-01-01`, `-1` for `1969-12-31`).
#[must_use]
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = year.saturating_sub(i64::from(month <= 2));
    let era = y.div_euclid(400);
    let yoe = y.saturating_sub(era.saturating_mul(400));
    let m = i64::from(month);
    let m_shifted = if m > 2 {
        m.saturating_sub(3)
    } else {
        m.saturating_add(9)
    };
    let doy = m_shifted
        .saturating_mul(153)
        .saturating_add(2)
        .div_euclid(5)
        .saturating_add(i64::from(day))
        .saturating_sub(1);
    let doe = yoe
        .saturating_mul(365)
        .saturating_add(yoe.div_euclid(4))
        .saturating_sub(yoe.div_euclid(100))
        .saturating_add(doy);
    era.saturating_mul(146_097)
        .saturating_add(doe)
        .saturating_sub(719_468)
}

/// Converts days since `1970-01-01` into a proleptic Gregorian [`CivilDate`].
///
/// # Arguments
/// * `epoch_days` - Signed day count relative to `1970-01-01`.
///
/// # Returns
/// Corresponding [`CivilDate`].
#[must_use]
pub fn civil_from_days(epoch_days: i64) -> CivilDate {
    let z = epoch_days.saturating_add(719_468);
    let era = z.div_euclid(146_097);
    let doe = z.saturating_sub(era.saturating_mul(146_097));
    let yoe = doe
        .saturating_sub(doe.div_euclid(1_460))
        .saturating_add(doe.div_euclid(36_524))
        .saturating_sub(doe.div_euclid(146_096))
        .div_euclid(365);
    let y = yoe.saturating_add(era.saturating_mul(400));
    let doy = doe.saturating_sub(
        yoe.saturating_mul(365)
            .saturating_add(yoe.div_euclid(4))
            .saturating_sub(yoe.div_euclid(100)),
    );
    let mp = doy.saturating_mul(5).saturating_add(2).div_euclid(153);
    let d = doy
        .saturating_sub(mp.saturating_mul(153).saturating_add(2).div_euclid(5))
        .saturating_add(1);
    let m = if mp < 10 {
        mp.saturating_add(3)
    } else {
        mp.saturating_sub(9)
    };
    let year = y.saturating_add(i64::from(m <= 2));
    CivilDate {
        year,
        month: u32::try_from(m).unwrap_or(1),
        day: u32::try_from(d).unwrap_or(1),
    }
}

/// Validates that `(year, month, day)` is a valid calendar date and returns its epoch days.
///
/// # Arguments
/// * `year` - Signed proleptic Gregorian year.
/// * `month` - 1-based month (`1..=12`).
/// * `day` - 1-based day (`1..=days_in_month(year, month)`).
///
/// # Returns
/// `Some(epoch_days)` when valid, else `None`.
#[must_use]
pub fn validate_civil_date(year: i64, month: u32, day: u32) -> Option<i64> {
    let max_d = days_in_month(year, month);
    if max_d == 0 || day == 0 || day > max_d {
        return None;
    }
    Some(days_from_civil(year, month, day))
}

/// Returns the 0-based weekday (`0 = Sunday .. 6 = Saturday`) for `epoch_days`.
///
/// # Arguments
/// * `epoch_days` - Days relative to `1970-01-01` (Thursday = `4`).
///
/// # Returns
/// Weekday index in `0..=6`.
#[must_use]
pub fn weekday_sunday0(epoch_days: i64) -> u32 {
    u32::try_from(epoch_days.saturating_add(4).rem_euclid(7)).unwrap_or(0)
}

/// Returns the 0-based day of year (`0..=365`) for a valid proleptic Gregorian date.
///
/// # Arguments
/// * `year` - Proleptic Gregorian year.
/// * `month` - 1-based month.
/// * `day` - 1-based day.
///
/// # Returns
/// 0-based day-of-year index (`POSIXlt$yday`).
#[must_use]
pub fn day_of_year0(year: i64, month: u32, day: u32) -> u32 {
    let d0 = days_from_civil(year, 1, 1);
    let d = days_from_civil(year, month, day);
    u32::try_from(d.saturating_sub(d0)).unwrap_or(0)
}

/// Shifts `date` by `delta_months` following GNU R's `POSIXlt$mon` rollover semantics.
///
/// # Arguments
/// * `date` - Starting [`CivilDate`].
/// * `delta_months` - Signed month count to add.
///
/// # Returns
/// Epoch days of the shifted civil date.
#[must_use]
pub(super) fn add_months_epoch_days(date: CivilDate, delta_months: i64) -> i64 {
    let total_m0 = date
        .year
        .saturating_mul(12)
        .saturating_add(i64::from(date.month.saturating_sub(1)))
        .saturating_add(delta_months);
    let target_year = total_m0.div_euclid(12);
    let target_m1 = u32::try_from(total_m0.rem_euclid(12).saturating_add(1)).unwrap_or(1);
    let first_day = days_from_civil(target_year, target_m1, 1);
    first_day.saturating_add(i64::from(date.day).saturating_sub(1))
}

/// Computes the `nth` (`1..=4`) occurrence of `target_wday0` (`0 = Sun .. 6 = Sat`) in `(year, month)`.
///
/// # Arguments
/// * `year` - Proleptic Gregorian year.
/// * `month` - 1-based month.
/// * `target_wday0` - Target weekday (`0..=6`).
/// * `nth` - 1-based occurrence index (`1` = first, `2` = second).
///
/// # Returns
/// Epoch days of that weekday.
#[must_use]
fn nth_weekday_of_month(year: i64, month: u32, target_wday0: u32, nth: u32) -> i64 {
    let first = days_from_civil(year, month, 1);
    let w_first = weekday_sunday0(first);
    let delta = (target_wday0.saturating_add(7).saturating_sub(w_first)).rem_euclid(7);
    let offset =
        i64::from(delta).saturating_add(i64::from(nth.saturating_sub(1)).saturating_mul(7));
    first.saturating_add(offset)
}

/// Computes the last occurrence of `target_wday0` (`0 = Sun .. 6 = Sat`) in `(year, month)`.
///
/// # Arguments
/// * `year` - Proleptic Gregorian year.
/// * `month` - 1-based month.
/// * `target_wday0` - Target weekday (`0..=6`).
///
/// # Returns
/// Epoch days of that last weekday.
#[must_use]
fn last_weekday_of_month(year: i64, month: u32, target_wday0: u32) -> i64 {
    let dim = days_in_month(year, month);
    let last = days_from_civil(year, month, dim);
    let w_last = weekday_sunday0(last);
    let back = (w_last.saturating_add(7).saturating_sub(target_wday0)).rem_euclid(7);
    last.saturating_sub(i64::from(back))
}

/// Parses an explicit fixed-offset timezone designator (`"+13:00"`, `"-0500"`, `"UTC+8"`, `"Etc/GMT-12"`).
///
/// # Arguments
/// * `tz` - Raw timezone string.
///
/// # Returns
/// `Some(TzOffsetInfo)` when `tz` is a valid fixed offset, else `None`.
#[must_use]
fn parse_explicit_offset_tz(tz: &str) -> Option<TzOffsetInfo> {
    if let Some(rest) = tz.strip_prefix("Etc/GMT") {
        if matches!(rest, "" | "+0" | "-0" | "0") {
            return Some(TzOffsetInfo {
                gmtoff_secs: 0,
                isdst: 0,
                zone_abbr: "GMT".to_owned(),
            });
        }
        let (inv_sign, digits) = if let Some(d) = rest.strip_prefix('+') {
            (-1_i32, d)
        } else {
            (1_i32, rest.strip_prefix('-')?)
        };
        let hrs: i32 = digits.parse().ok()?;
        if !(0..=14).contains(&hrs) {
            return None;
        }
        let secs = inv_sign.saturating_mul(hrs.saturating_mul(3_600));
        let abbr = if secs >= 0 {
            format!("+{hrs:02}")
        } else {
            format!("-{hrs:02}")
        };
        return Some(TzOffsetInfo {
            gmtoff_secs: secs,
            isdst: 0,
            zone_abbr: abbr,
        });
    }

    let body = tz
        .strip_prefix("UTC")
        .or_else(|| tz.strip_prefix("GMT"))
        .unwrap_or(tz);
    let (sign, digits) = if let Some(d) = body.strip_prefix('+') {
        (1_i32, d)
    } else {
        (-1_i32, body.strip_prefix('-')?)
    };
    let (h_str, m_str) = if let Some((h, m)) = digits.split_once(':') {
        (h, m)
    } else if digits.len() == 4 {
        digits.split_at(2)
    } else if digits.len() <= 2 && !digits.is_empty() {
        (digits, "0")
    } else {
        return None;
    };
    let hh: i32 = h_str.parse().ok()?;
    let mm: i32 = m_str.parse().ok()?;
    if hh > 15 || mm >= 60 {
        return None;
    }
    let secs = sign.saturating_mul(
        hh.saturating_mul(3_600)
            .saturating_add(mm.saturating_mul(60)),
    );
    let sign_ch = if sign >= 0 { '+' } else { '-' };
    Some(TzOffsetInfo {
        gmtoff_secs: secs,
        isdst: 0,
        zone_abbr: format!("{sign_ch}{hh:02}{mm:02}"),
    })
}

/// Resolves fixed-offset IANA timezones that do not observe modern daylight saving time.
///
/// # Arguments
/// * `trimmed` - Trimmed IANA timezone name.
///
/// # Returns
/// `Some(TzOffsetInfo)` when matched, else `None`.
#[must_use]
fn resolve_fixed_iana_tz(trimmed: &str) -> Option<TzOffsetInfo> {
    let (off, abbr): (i32, &'static str) = match trimmed {
        "Asia/Tokyo" => (9 * 3_600, "JST"),
        "Asia/Shanghai" | "Asia/Taipei" => (8 * 3_600, "CST"),
        "Asia/Hong_Kong" => (8 * 3_600, "HKT"),
        "Asia/Singapore" => (8 * 3_600, "SGT"),
        "Asia/Seoul" => (9 * 3_600, "KST"),
        "Asia/Kolkata" | "Asia/Calcutta" => (5 * 3_600 + 1_800, "IST"),
        "Asia/Dubai" => (4 * 3_600, "GST"),
        "Africa/Johannesburg" => (2 * 3_600, "SAST"),
        "Africa/Nairobi" => (3 * 3_600, "EAT"),
        "America/Phoenix" | "MST" => (-7 * 3_600, "MST"),
        "America/Sao_Paulo" => (-3 * 3_600, "BRT"),
        "Pacific/Honolulu" | "HST" => (-10 * 3_600, "HST"),
        "Australia/Brisbane" => (10 * 3_600, "AEST"),
        "Australia/Perth" => (8 * 3_600, "AWST"),
        "EST" => (-5 * 3_600, "EST"),
        "CET" => (3_600, "CET"),
        _ => return None,
    };
    Some(TzOffsetInfo {
        gmtoff_secs: off,
        isdst: 0,
        zone_abbr: abbr.to_owned(),
    })
}

/// Resolves North American DST zones (2nd Sunday of March 02:00 std to 1st Sunday of November 02:00 dst).
///
/// # Arguments
/// * `trimmed` - Trimmed IANA timezone name.
/// * `year` - Civil year at `utc_epoch_sec`.
/// * `utc_epoch_sec` - Instant in UTC epoch seconds.
///
/// # Returns
/// `Some(TzOffsetInfo)` when matched, else `None`.
#[must_use]
fn resolve_north_america_dst_tz(
    trimmed: &str,
    year: i64,
    utc_epoch_sec: f64,
) -> Option<TzOffsetInfo> {
    let (std_off, std_abbr, dst_abbr): (i32, &'static str, &'static str) = match trimmed {
        "America/New_York" | "America/Toronto" | "US/Eastern" | "EST5EDT" => {
            (-5 * 3_600, "EST", "EDT")
        }
        "America/Chicago" | "America/Winnipeg" | "US/Central" | "CST6CDT" => {
            (-6 * 3_600, "CST", "CDT")
        }
        "America/Denver" | "America/Edmonton" | "US/Mountain" | "MST7MDT" => {
            (-7 * 3_600, "MST", "MDT")
        }
        "America/Los_Angeles" | "America/Vancouver" | "US/Pacific" | "PST8PDT" => {
            (-8 * 3_600, "PST", "PDT")
        }
        _ => return None,
    };
    let dst_off = std_off.saturating_add(3_600);
    let start_day = nth_weekday_of_month(year, 3, 0, 2);
    let end_day = nth_weekday_of_month(year, 11, 0, 1);
    let start_utc = i64_to_f64_approx(
        start_day
            .saturating_mul(86_400)
            .saturating_add(2 * 3_600)
            .saturating_sub(i64::from(std_off)),
    );
    let end_utc = i64_to_f64_approx(
        end_day
            .saturating_mul(86_400)
            .saturating_add(2 * 3_600)
            .saturating_sub(i64::from(dst_off)),
    );
    let in_dst = utc_epoch_sec >= start_utc && utc_epoch_sec < end_utc;
    Some(TzOffsetInfo {
        gmtoff_secs: if in_dst { dst_off } else { std_off },
        isdst: i32::from(in_dst),
        zone_abbr: (if in_dst { dst_abbr } else { std_abbr }).to_owned(),
    })
}

/// Resolves European EU DST zones (last Sunday of March 01:00 UTC to last Sunday of October 01:00 UTC).
///
/// # Arguments
/// * `trimmed` - Trimmed IANA timezone name.
/// * `year` - Civil year at `utc_epoch_sec`.
/// * `utc_epoch_sec` - Instant in UTC epoch seconds.
///
/// # Returns
/// `Some(TzOffsetInfo)` when matched, else `None`.
#[must_use]
fn resolve_europe_dst_tz(trimmed: &str, year: i64, utc_epoch_sec: f64) -> Option<TzOffsetInfo> {
    let (std_off, std_abbr, dst_abbr): (i32, &'static str, &'static str) = match trimmed {
        "Europe/London" | "Europe/Dublin" | "GB" => (0, "GMT", "BST"),
        "Europe/Paris" | "Europe/Berlin" | "Europe/Rome" | "Europe/Madrid" | "Europe/Amsterdam"
        | "Europe/Zurich" | "Europe/Stockholm" => (3_600, "CET", "CEST"),
        "Europe/Helsinki" | "Europe/Athens" | "Europe/Bucharest" => (2 * 3_600, "EET", "EEST"),
        _ => return None,
    };
    let start_day = last_weekday_of_month(year, 3, 0);
    let end_day = last_weekday_of_month(year, 10, 0);
    let start_utc = i64_to_f64_approx(start_day.saturating_mul(86_400).saturating_add(3_600));
    let end_utc = i64_to_f64_approx(end_day.saturating_mul(86_400).saturating_add(3_600));
    let in_dst = utc_epoch_sec >= start_utc && utc_epoch_sec < end_utc;
    Some(TzOffsetInfo {
        gmtoff_secs: if in_dst {
            std_off.saturating_add(3_600)
        } else {
            std_off
        },
        isdst: i32::from(in_dst),
        zone_abbr: (if in_dst { dst_abbr } else { std_abbr }).to_owned(),
    })
}

/// Resolves Southern Hemisphere Oceania DST zones (`Pacific/Auckland`, `NZ`, `Australia/Sydney`, `Australia/Melbourne`).
///
/// # Arguments
/// * `trimmed` - Trimmed IANA timezone name.
/// * `year` - Civil year at `utc_epoch_sec`.
/// * `utc_epoch_sec` - Instant in UTC epoch seconds.
///
/// # Returns
/// `Some(TzOffsetInfo)` when matched, else `None`.
#[must_use]
fn resolve_oceania_dst_tz(trimmed: &str, year: i64, utc_epoch_sec: f64) -> Option<TzOffsetInfo> {
    let (std_off, dst_off, start_day, std_abbr, dst_abbr) =
        if trimmed == "Pacific/Auckland" || trimmed == "NZ" {
            (
                12 * 3_600,
                13 * 3_600,
                last_weekday_of_month(year, 9, 0),
                "NZST",
                "NZDT",
            )
        } else if matches!(trimmed, "Australia/Sydney" | "Australia/Melbourne") {
            (
                10 * 3_600,
                11 * 3_600,
                nth_weekday_of_month(year, 10, 0, 1),
                "AEST",
                "AEDT",
            )
        } else {
            return None;
        };
    let end_day = nth_weekday_of_month(year, 4, 0, 1);
    let end_utc = i64_to_f64_approx(
        end_day
            .saturating_mul(86_400)
            .saturating_add(3 * 3_600)
            .saturating_sub(i64::from(dst_off)),
    );
    let start_utc = i64_to_f64_approx(
        start_day
            .saturating_mul(86_400)
            .saturating_add(2 * 3_600)
            .saturating_sub(i64::from(std_off)),
    );
    let in_dst = utc_epoch_sec < end_utc || utc_epoch_sec >= start_utc;
    Some(TzOffsetInfo {
        gmtoff_secs: if in_dst { dst_off } else { std_off },
        isdst: i32::from(in_dst),
        zone_abbr: (if in_dst { dst_abbr } else { std_abbr }).to_owned(),
    })
}

/// Resolves `(gmtoff_secs, isdst, zone_abbr)` for `utc_epoch_sec` in UTC, fixed-offset, or IANA timezone `tz`.
///
/// # Arguments
/// * `tz` - Timezone identifier (`""` defaults to `"UTC"`).
/// * `utc_epoch_sec` - Instant in UTC seconds since `1970-01-01T00:00:00Z`.
///
/// # Returns
/// [`TzOffsetInfo`].
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) if `tz` is unrecognized.
pub fn resolve_tz_offset(tz: &str, utc_epoch_sec: f64) -> RookResult<TzOffsetInfo> {
    let trimmed = tz.trim();
    if matches!(
        trimmed,
        "" | "UTC" | "UCT" | "Universal" | "Zulu" | "Etc/UTC" | "Etc/Universal"
    ) {
        return Ok(TzOffsetInfo {
            gmtoff_secs: 0,
            isdst: 0,
            zone_abbr: "UTC".to_owned(),
        });
    }
    if trimmed == "GMT" {
        return Ok(TzOffsetInfo {
            gmtoff_secs: 0,
            isdst: 0,
            zone_abbr: "GMT".to_owned(),
        });
    }
    if let Some(fixed) =
        parse_explicit_offset_tz(trimmed).or_else(|| resolve_fixed_iana_tz(trimmed))
    {
        return Ok(fixed);
    }

    let approx_day = f64_floor_to_i64(utc_epoch_sec / 86_400.0).unwrap_or(0);
    let year = civil_from_days(approx_day).year;
    if let Some(dst_info) = resolve_north_america_dst_tz(trimmed, year, utc_epoch_sec)
        .or_else(|| resolve_europe_dst_tz(trimmed, year, utc_epoch_sec))
        .or_else(|| resolve_oceania_dst_tz(trimmed, year, utc_epoch_sec))
    {
        return Ok(dst_info);
    }

    Err(RookError::TemporalParseInvalid {
        domain: "timezone",
        input: trimmed.to_owned(),
    })
}

/// Returns `true` when `tz` represents pure UTC/GMT (9-component `POSIXlt` in R 4.6).
///
/// # Arguments
/// * `tz` - Timezone name.
///
/// # Returns
/// `true` for `""`, `"UTC"`, `"GMT"`, `"Etc/UTC"`, `"Etc/GMT"`, and synonyms.
#[must_use]
pub(super) fn is_pure_utc_zone(tz: &str) -> bool {
    matches!(
        tz.trim(),
        "" | "UTC" | "GMT" | "UCT" | "Universal" | "Zulu" | "Etc/UTC" | "Etc/GMT"
    )
}

/// Converts a UTC [`RDouble`] epoch second into a local [`BrokenDownTime`] in timezone `tz`.
///
/// # Arguments
/// * `epoch_sec` - Seconds since `1970-01-01T00:00:00Z`.
/// * `tz` - Timezone identifier.
///
/// # Returns
/// `Ok(None)` when `epoch_sec` is `NA`/`NaN`/`±Inf`, else `Ok(Some(BrokenDownTime))`.
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) if `tz` is unrecognized.
pub fn utc_seconds_to_broken_down(
    epoch_sec: RDouble,
    tz: &str,
) -> RookResult<Option<BrokenDownTime>> {
    let raw = epoch_sec.to_f64();
    let probe_sec = if epoch_sec.is_na_or_nan() || !raw.is_finite() {
        0.0
    } else {
        raw
    };
    let tz_info = resolve_tz_offset(tz, probe_sec)?;
    if epoch_sec.is_na_or_nan() {
        return Ok(None);
    }
    let local_sec = raw + f64::from(tz_info.gmtoff_secs);
    let Some(whole_sec) = f64_floor_to_i64(local_sec) else {
        return Ok(None);
    };
    let frac = (local_sec - i64_to_f64_approx(whole_sec)).clamp(0.0, 0.999_999_999);
    let local_days = whole_sec.div_euclid(86_400);
    let sod = whole_sec.rem_euclid(86_400);
    let hour = i32::try_from(sod.div_euclid(3_600)).unwrap_or(0);
    let min = i32::try_from(sod.rem_euclid(3_600).div_euclid(60)).unwrap_or(0);
    let sec = i64_to_f64_approx(sod.rem_euclid(60)) + frac;

    let civil = civil_from_days(local_days);
    let wday0 = i32::try_from(weekday_sunday0(local_days)).unwrap_or(0);
    let yday0 = i32::try_from(day_of_year0(civil.year, civil.month, civil.day)).unwrap_or(0);
    let year_since_1900 = i32::try_from(civil.year.saturating_sub(1900)).unwrap_or(0);
    let mon0 = i32::try_from(civil.month.saturating_sub(1)).unwrap_or(0);
    let mday = i32::try_from(civil.day).unwrap_or(1);
    let gmtoff = (!is_pure_utc_zone(tz)).then_some(tz_info.gmtoff_secs);

    Ok(Some(BrokenDownTime {
        sec,
        min,
        hour,
        mday,
        mon0,
        year_since_1900,
        wday0,
        yday0,
        isdst: tz_info.isdst,
        zone: tz_info.zone_abbr,
        gmtoff,
    }))
}

/// Converts unnormalized [`LocalCivilFields`] into UTC epoch seconds via two-pass DST resolution.
///
/// Supports arbitrary overflow/underflow in `month1`, `mday`, `hour`, `min`, and `sec`,
/// matching POSIX `mktime` and R's `as.POSIXct.POSIXlt` normalization.
///
/// # Arguments
/// * `fields` - Unnormalized local civil date-time components.
/// * `explicit_offset` - Optional parsed `%z` / `gmtoff` seconds east of UTC overriding `tz`.
/// * `tz` - Fallback timezone name.
///
/// # Returns
/// UTC epoch seconds (`f64`).
///
/// # Errors
/// Propagates invalid `tz` errors.
pub fn local_fields_to_utc_seconds(
    fields: LocalCivilFields,
    explicit_offset: Option<i32>,
    tz: &str,
) -> RookResult<f64> {
    let total_m0 = fields
        .year
        .saturating_mul(12)
        .saturating_add(fields.month1.saturating_sub(1));
    let norm_year = total_m0.div_euclid(12);
    let norm_m1 = u32::try_from(total_m0.rem_euclid(12).saturating_add(1)).unwrap_or(1);
    let base_days =
        days_from_civil(norm_year, norm_m1, 1).saturating_add(fields.mday.saturating_sub(1));
    let local_whole_secs = base_days
        .saturating_mul(86_400)
        .saturating_add(fields.hour.saturating_mul(3_600))
        .saturating_add(fields.min.saturating_mul(60));
    let local_f64 = i64_to_f64_approx(local_whole_secs) + fields.sec;

    let pass1 = resolve_tz_offset(tz, local_f64)?;
    if let Some(off) = explicit_offset {
        return Ok(local_f64 - f64::from(off));
    }
    let guess_utc = local_f64 - f64::from(pass1.gmtoff_secs);
    let pass2 = resolve_tz_offset(tz, guess_utc).unwrap_or(pass1);
    Ok(local_f64 - f64::from(pass2.gmtoff_secs))
}
