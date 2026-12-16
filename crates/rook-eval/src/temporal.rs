// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 temporal and calendar types (`rook-eval::temporal`).
//!
//! Implements `Date`, `POSIXct`, `POSIXlt`, `difftime`, `strptime`/`strftime`,
//! pure-Rust Howard-Hinnant proleptic Gregorian arithmetic, IANA timezone/DST
//! offset tables, and hexagonal `ClockPort` timing (`Sys.Date`, `Sys.time`,
//! `proc.time`, `system.time`).

use crate::arith::{round_half_even, signif_half_even};
use crate::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use crate::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use crate::format::format_rval_for_print;
use crate::relational::eval_cut_builtin;
use crate::subset::{eval_subset_double, eval_subset_single};
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::Vm;
use core::cell::Cell;
use core::fmt::Write as _;
use rook_core::{EpochDays, EpochSeconds, RDouble, RInteger, RLogical, TimeUnit};
use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

// ============================================================================
// Section 1: Hexagonal `ClockPort` & Session Timing
// ============================================================================

/// Instantaneous wall-clock and process CPU/elapsed timing sample returned by [`ClockPort`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockSnapshot {
    /// UTC seconds since `1970-01-01T00:00:00Z` (fractional sub-second precision).
    pub wall_epoch_seconds: f64,
    /// User-mode CPU time in seconds (`proc.time()[["user.self"]]`).
    pub user_cpu_secs: f64,
    /// Kernel/system CPU time in seconds (`proc.time()[["sys.self"]]`).
    pub sys_cpu_secs: f64,
    /// Monotonic elapsed wall time in seconds (`proc.time()[["elapsed"]]`).
    pub elapsed_secs: f64,
}

/// Hexagonal clock port decoupling `Sys.Date()`, `Sys.time()`, `proc.time()`, and
/// `system.time()` from ambient OS syscalls for deterministic testing and freestanding `WASM`.
pub trait ClockPort {
    /// Samples the active wall-clock timestamp and monotonic process timers.
    ///
    /// # Returns
    /// Current [`ClockSnapshot`].
    fn now(&self) -> ClockSnapshot;
}

/// Default host OS [`ClockPort`] backed by [`SystemTime`] and monotonic [`Instant`].
#[derive(Debug)]
pub struct SystemClockAdapter {
    /// Session creation instant used for monotonic `elapsed` / `proc.time()` deltas.
    start_instant: Instant,
}

impl Default for SystemClockAdapter {
    /// Creates a new [`SystemClockAdapter`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Fresh [`SystemClockAdapter`].
    fn default() -> Self {
        Self::new()
    }
}

impl SystemClockAdapter {
    /// Creates a new [`SystemClockAdapter`] anchored at [`Instant::now`].
    ///
    /// # Returns
    /// Fresh [`SystemClockAdapter`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            start_instant: Instant::now(),
        }
    }
}

impl ClockPort for SystemClockAdapter {
    /// Samples host [`SystemTime::now`] and elapsed duration since session startup.
    ///
    /// # Returns
    /// Host [`ClockSnapshot`].
    fn now(&self) -> ClockSnapshot {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        let elapsed = self.start_instant.elapsed().as_secs_f64();
        ClockSnapshot {
            wall_epoch_seconds: wall,
            user_cpu_secs: elapsed,
            sys_cpu_secs: 0.0,
            elapsed_secs: elapsed,
        }
    }
}

/// Deterministic virtual [`ClockPort`] for unit tests and reproducible replay.
#[derive(Debug)]
pub struct FixedClockAdapter {
    /// Mutable snapshot cell advanced on each [`ClockPort::now`] query.
    current: Cell<ClockSnapshot>,
    /// Deterministic increment (in seconds) added to wall, user, and elapsed clocks per sample.
    step_secs: f64,
}

impl FixedClockAdapter {
    /// Constructs a deterministic [`FixedClockAdapter`] starting at `initial` and advancing by `step_secs` per sample.
    ///
    /// # Arguments
    /// * `initial` - Initial [`ClockSnapshot`] returned on the first `now()` call.
    /// * `step_secs` - Seconds added to `wall_epoch_seconds`, `user_cpu_secs`, and `elapsed_secs` after each sample.
    ///
    /// # Returns
    /// Configured [`FixedClockAdapter`].
    #[must_use]
    pub const fn new(initial: ClockSnapshot, step_secs: f64) -> Self {
        Self {
            current: Cell::new(initial),
            step_secs,
        }
    }
}

impl ClockPort for FixedClockAdapter {
    /// Returns the current virtual [`ClockSnapshot`] and advances internal timers by `step_secs`.
    ///
    /// # Returns
    /// Sampled [`ClockSnapshot`].
    fn now(&self) -> ClockSnapshot {
        let snap = self.current.get();
        self.current.set(ClockSnapshot {
            wall_epoch_seconds: snap.wall_epoch_seconds + self.step_secs,
            user_cpu_secs: snap.user_cpu_secs + self.step_secs,
            sys_cpu_secs: snap.sys_cpu_secs,
            elapsed_secs: snap.elapsed_secs + self.step_secs,
        });
        snap
    }
}

/// Builds a 5-element R `"proc_time"` vector (`user.self`, `sys.self`, `elapsed`, `user.child`, `sys.child`).
///
/// # Arguments
/// * `user_self` - User CPU seconds.
/// * `sys_self` - System CPU seconds.
/// * `elapsed` - Elapsed wall seconds.
///
/// # Returns
/// `"proc_time"` [`RVal`].
#[must_use]
pub fn build_proc_time_rval(user_self: f64, sys_self: f64, elapsed: f64) -> RVal {
    let vals = vec![
        RDouble::from_f64(user_self),
        RDouble::from_f64(sys_self),
        RDouble::from_f64(elapsed),
        RDouble::ZERO,
        RDouble::ZERO,
    ];
    let names = vec![
        Some("user.self".to_owned()),
        Some("sys.self".to_owned()),
        Some("elapsed".to_owned()),
        Some("user.child".to_owned()),
        Some("sys.child".to_owned()),
    ];
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(vals),
        RAttrs {
            names: Some(names),
            class: Some(vec!["proc_time".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Evaluates `print.proc_time(x, ...)` writing R's `user  system elapsed` summary table to `vm.stdout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
fn eval_print_proc_time(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(&x, &mut warns).unwrap_or_default();
    let u = dbls.first().copied().map_or(0.0, RDouble::to_f64)
        + dbls.get(3).copied().map_or(0.0, RDouble::to_f64);
    let s = dbls.get(1).copied().map_or(0.0, RDouble::to_f64)
        + dbls.get(4).copied().map_or(0.0, RDouble::to_f64);
    let e = dbls.get(2).copied().map_or(0.0, RDouble::to_f64);
    let _ = writeln!(
        vm.stdout,
        "   user  system elapsed \n  {u:5.3}   {s:5.3}   {e:5.3} "
    );
    EvalOutput::invis(x)
}

// ============================================================================
// Section 2: Clean-Room Proleptic Gregorian Howard-Hinnant Civil Calendar
// ============================================================================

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

/// Converts a finite `f64` floor value to `i64` without `as` casts (`None` on `NaN`, `±Inf`, or `i64` overflow).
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

/// Computes days since `1970-01-01` from a proleptic Gregorian `(year, month, day)` triple
/// using Howard Hinnant's pure-integer era algorithm (`146,097` days per 400-year cycle).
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

/// Converts days since `1970-01-01` into a proleptic Gregorian [`CivilDate`] using
/// Howard Hinnant's `civil_from_days` algorithm.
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

/// Validates that `(year, month, day)` is a real proleptic Gregorian calendar date and returns its epoch days.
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

/// Returns the 0-based weekday (`0 = Sunday .. 6 = Saturday`) for `epoch_days` (`1970-01-01` = Thursday = `4`).
///
/// # Arguments
/// * `epoch_days` - Days relative to `1970-01-01`.
///
/// # Returns
/// Weekday index in `0..=6`.
#[must_use]
pub fn weekday_sunday0(epoch_days: i64) -> u32 {
    u32::try_from(epoch_days.saturating_add(4).rem_euclid(7)).unwrap_or(0)
}

/// Returns the 0-based day of year (`0..=365`) for a valid proleptic Gregorian `(year, month, day)`.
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

/// Shifts `date` by `delta_months` following GNU R's `POSIXlt$mon` rollover semantics
/// (e.g. `2026-01-31 + 1 month` -> `2026-03-03`, matching `seq.Date` and `seq.POSIXt`).
///
/// # Arguments
/// * `date` - Starting [`CivilDate`].
/// * `delta_months` - Signed month count to add.
///
/// # Returns
/// Epoch days of the shifted civil date.
#[must_use]
fn add_months_epoch_days(date: CivilDate, delta_months: i64) -> i64 {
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

// ============================================================================
// Section 3: Clean-Room UTC + IANA Timezone & DST Offset Engine
// ============================================================================

/// Resolved UTC offset, DST indicator, and abbreviation for a specific instant in a timezone.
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

/// Parses an explicit fixed-offset timezone designator (`"+13:00"`, `"-0500"`, `"+02"`, `"UTC+8"`, `"Etc/GMT-12"`).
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
        // POSIX/IANA `Etc/GMT+5` is 5 hours WEST (`-05:00`); `Etc/GMT-12` is 12 hours EAST (`+12:00`)!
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

/// Resolves `(gmtoff_secs, isdst, zone_abbr)` for `utc_epoch_sec` in clean-room UTC, fixed-offset,
/// or IANA timezone `tz`.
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
#[allow(clippy::too_many_lines)]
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
    if let Some(fixed) = parse_explicit_offset_tz(trimmed) {
        return Ok(fixed);
    }

    // Fixed-offset IANA zones (no modern DST)
    let fixed_iana: Option<(i32, &'static str)> = match trimmed {
        "Asia/Tokyo" => Some((9 * 3_600, "JST")),
        "Asia/Shanghai" | "Asia/Taipei" => Some((8 * 3_600, "CST")),
        "Asia/Hong_Kong" => Some((8 * 3_600, "HKT")),
        "Asia/Singapore" => Some((8 * 3_600, "SGT")),
        "Asia/Seoul" => Some((9 * 3_600, "KST")),
        "Asia/Kolkata" | "Asia/Calcutta" => Some((5 * 3_600 + 1_800, "IST")),
        "Asia/Dubai" => Some((4 * 3_600, "GST")),
        "Africa/Johannesburg" => Some((2 * 3_600, "SAST")),
        "Africa/Nairobi" => Some((3 * 3_600, "EAT")),
        "America/Phoenix" | "MST" => Some((-7 * 3_600, "MST")),
        "America/Sao_Paulo" => Some((-3 * 3_600, "BRT")),
        "Pacific/Honolulu" | "HST" => Some((-10 * 3_600, "HST")),
        "Australia/Brisbane" => Some((10 * 3_600, "AEST")),
        "Australia/Perth" => Some((8 * 3_600, "AWST")),
        "EST" => Some((-5 * 3_600, "EST")),
        "CET" => Some((3_600, "CET")),
        _ => None,
    };
    if let Some((off, abbr)) = fixed_iana {
        return Ok(TzOffsetInfo {
            gmtoff_secs: off,
            isdst: 0,
            zone_abbr: abbr.to_owned(),
        });
    }

    let approx_day = f64_floor_to_i64(utc_epoch_sec / 86_400.0).unwrap_or(0);
    let year = civil_from_days(approx_day).year;

    // 1. North American DST rule (2nd Sunday of March 02:00 std -> 1st Sunday of November 02:00 dst)
    let us_zone: Option<(i32, &'static str, &'static str)> = match trimmed {
        "America/New_York" | "America/Toronto" | "US/Eastern" | "EST5EDT" => {
            Some((-5 * 3_600, "EST", "EDT"))
        }
        "America/Chicago" | "America/Winnipeg" | "US/Central" | "CST6CDT" => {
            Some((-6 * 3_600, "CST", "CDT"))
        }
        "America/Denver" | "America/Edmonton" | "US/Mountain" | "MST7MDT" => {
            Some((-7 * 3_600, "MST", "MDT"))
        }
        "America/Los_Angeles" | "America/Vancouver" | "US/Pacific" | "PST8PDT" => {
            Some((-8 * 3_600, "PST", "PDT"))
        }
        _ => None,
    };
    if let Some((std_off, std_abbr, dst_abbr)) = us_zone {
        let dst_off = std_off.saturating_add(3_600);
        let start_day = nth_weekday_of_month(year, 3, 0, 2);
        let end_day = nth_weekday_of_month(year, 11, 0, 1);
        let start_utc = rook_rt::seq::i64_to_f64_approx(
            start_day
                .saturating_mul(86_400)
                .saturating_add(2 * 3_600)
                .saturating_sub(i64::from(std_off)),
        );
        let end_utc = rook_rt::seq::i64_to_f64_approx(
            end_day
                .saturating_mul(86_400)
                .saturating_add(2 * 3_600)
                .saturating_sub(i64::from(dst_off)),
        );
        let in_dst = utc_epoch_sec >= start_utc && utc_epoch_sec < end_utc;
        return Ok(TzOffsetInfo {
            gmtoff_secs: if in_dst { dst_off } else { std_off },
            isdst: i32::from(in_dst),
            zone_abbr: (if in_dst { dst_abbr } else { std_abbr }).to_owned(),
        });
    }

    // 2. European EU DST rule (Last Sunday of March 01:00 UTC -> Last Sunday of October 01:00 UTC)
    let eu_zone: Option<(i32, &'static str, &'static str)> = match trimmed {
        "Europe/London" | "Europe/Dublin" | "GB" => Some((0, "GMT", "BST")),
        "Europe/Paris" | "Europe/Berlin" | "Europe/Rome" | "Europe/Madrid" | "Europe/Amsterdam"
        | "Europe/Zurich" | "Europe/Stockholm" => Some((3_600, "CET", "CEST")),
        "Europe/Helsinki" | "Europe/Athens" | "Europe/Bucharest" => {
            Some((2 * 3_600, "EET", "EEST"))
        }
        _ => None,
    };
    if let Some((std_off, std_abbr, dst_abbr)) = eu_zone {
        let start_day = last_weekday_of_month(year, 3, 0);
        let end_day = last_weekday_of_month(year, 10, 0);
        let start_utc =
            rook_rt::seq::i64_to_f64_approx(start_day.saturating_mul(86_400).saturating_add(3_600));
        let end_utc =
            rook_rt::seq::i64_to_f64_approx(end_day.saturating_mul(86_400).saturating_add(3_600));
        let in_dst = utc_epoch_sec >= start_utc && utc_epoch_sec < end_utc;
        return Ok(TzOffsetInfo {
            gmtoff_secs: if in_dst {
                std_off.saturating_add(3_600)
            } else {
                std_off
            },
            isdst: i32::from(in_dst),
            zone_abbr: (if in_dst { dst_abbr } else { std_abbr }).to_owned(),
        });
    }

    // 3. Southern Hemisphere Oceania DST rules (crosses New Year: active before April end OR after Sep/Oct start!)
    if trimmed == "Pacific/Auckland" || trimmed == "NZ" {
        let std_off = 12 * 3_600;
        let dst_off = 13 * 3_600;
        let end_day = nth_weekday_of_month(year, 4, 0, 1);
        let start_day = last_weekday_of_month(year, 9, 0);
        let end_utc = rook_rt::seq::i64_to_f64_approx(
            end_day
                .saturating_mul(86_400)
                .saturating_add(3 * 3_600)
                .saturating_sub(i64::from(dst_off)),
        );
        let start_utc = rook_rt::seq::i64_to_f64_approx(
            start_day
                .saturating_mul(86_400)
                .saturating_add(2 * 3_600)
                .saturating_sub(i64::from(std_off)),
        );
        let in_dst = utc_epoch_sec < end_utc || utc_epoch_sec >= start_utc;
        return Ok(TzOffsetInfo {
            gmtoff_secs: if in_dst { dst_off } else { std_off },
            isdst: i32::from(in_dst),
            zone_abbr: (if in_dst { "NZDT" } else { "NZST" }).to_owned(),
        });
    }
    if matches!(trimmed, "Australia/Sydney" | "Australia/Melbourne") {
        let std_off = 10 * 3_600;
        let dst_off = 11 * 3_600;
        let end_day = nth_weekday_of_month(year, 4, 0, 1);
        let start_day = nth_weekday_of_month(year, 10, 0, 1);
        let end_utc = rook_rt::seq::i64_to_f64_approx(
            end_day
                .saturating_mul(86_400)
                .saturating_add(3 * 3_600)
                .saturating_sub(i64::from(dst_off)),
        );
        let start_utc = rook_rt::seq::i64_to_f64_approx(
            start_day
                .saturating_mul(86_400)
                .saturating_add(2 * 3_600)
                .saturating_sub(i64::from(std_off)),
        );
        let in_dst = utc_epoch_sec < end_utc || utc_epoch_sec >= start_utc;
        return Ok(TzOffsetInfo {
            gmtoff_secs: if in_dst { dst_off } else { std_off },
            isdst: i32::from(in_dst),
            zone_abbr: (if in_dst { "AEDT" } else { "AEST" }).to_owned(),
        });
    }

    Err(RookError::TemporalParseInvalid {
        domain: "timezone",
        input: trimmed.to_owned(),
    })
}

/// Returns `true` when `tz` represents pure UTC/GMT (which produces a 9-component `POSIXlt` in R 4.6).
///
/// # Arguments
/// * `tz` - Timezone name.
///
/// # Returns
/// `true` for `""`, `"UTC"`, `"GMT"`, `"Etc/UTC"`, `"Etc/GMT"`.
#[must_use]
fn is_pure_utc_zone(tz: &str) -> bool {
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
    let frac = (local_sec - rook_rt::seq::i64_to_f64_approx(whole_sec)).clamp(0.0, 0.999_999_999);
    let local_days = whole_sec.div_euclid(86_400);
    let sod = whole_sec.rem_euclid(86_400);
    let hour = i32::try_from(sod.div_euclid(3_600)).unwrap_or(0);
    let min = i32::try_from(sod.rem_euclid(3_600).div_euclid(60)).unwrap_or(0);
    let sec_int = sod.rem_euclid(60);
    let sec = rook_rt::seq::i64_to_f64_approx(sec_int) + frac;

    let civil = civil_from_days(local_days);
    let wday0 = i32::try_from(weekday_sunday0(local_days)).unwrap_or(0);
    let yday0 = i32::try_from(day_of_year0(civil.year, civil.month, civil.day)).unwrap_or(0);
    let year_since_1900 = i32::try_from(civil.year.saturating_sub(1900)).unwrap_or(0);
    let mon0 = i32::try_from(civil.month.saturating_sub(1)).unwrap_or(0);
    let mday = i32::try_from(civil.day).unwrap_or(1);

    let gmtoff = if is_pure_utc_zone(tz) {
        None
    } else {
        Some(tz_info.gmtoff_secs)
    };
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

/// Converts unnormalized local civil components `(year, month1, mday, hour, min, sec)` into UTC epoch seconds.
///
/// Supports arbitrary overflow/underflow in `month1`, `mday`, `hour`, `min`, and `sec` (matching
/// POSIX `mktime` / R's `as.POSIXct.POSIXlt` normalization!) and resolves DST offsets via two-pass fixed point.
///
/// # Arguments
/// * `year` - Full signed civil year (`1900 + POSIXlt$year`).
/// * `month1` - Signed 1-based month (may be `<= 0` or `> 12` when normalizing arithmetic on `POSIXlt$mon`).
/// * `mday` - Signed 1-based day of month (may be `<= 0` or `> 31`).
/// * `hour` - Signed hour.
/// * `min` - Signed minute.
/// * `sec` - Floating-point seconds.
/// * `explicit_offset` - Optional parsed `%z` / `gmtoff` seconds east of UTC overriding `tz`.
/// * `tz` - Fallback timezone name.
///
/// # Returns
/// UTC epoch seconds (`f64`).
///
/// # Errors
/// Propagates invalid `tz` errors.
#[allow(clippy::too_many_arguments)]
pub fn local_fields_to_utc_seconds(
    year: i64,
    month1: i64,
    mday: i64,
    hour: i64,
    min: i64,
    sec: f64,
    explicit_offset: Option<i32>,
    tz: &str,
) -> RookResult<f64> {
    let total_m0 = year
        .saturating_mul(12)
        .saturating_add(month1.saturating_sub(1));
    let norm_year = total_m0.div_euclid(12);
    let norm_m1 = u32::try_from(total_m0.rem_euclid(12).saturating_add(1)).unwrap_or(1);
    let base_days = days_from_civil(norm_year, norm_m1, 1).saturating_add(mday.saturating_sub(1));
    let local_whole_secs = base_days
        .saturating_mul(86_400)
        .saturating_add(hour.saturating_mul(3_600))
        .saturating_add(min.saturating_mul(60));
    let local_f64 = rook_rt::seq::i64_to_f64_approx(local_whole_secs) + sec;

    let pass1 = resolve_tz_offset(tz, local_f64)?;
    if let Some(off) = explicit_offset {
        return Ok(local_f64 - f64::from(off));
    }
    let guess_utc = local_f64 - f64::from(pass1.gmtoff_secs);
    let pass2 = resolve_tz_offset(tz, guess_utc).unwrap_or(pass1);
    Ok(local_f64 - f64::from(pass2.gmtoff_secs))
}

// ============================================================================
// Section 4: Clean-Room `strftime` Formatter & `strptime` Parser
// ============================================================================

/// Abbreviated English weekday names (`0 = Sun .. 6 = Sat`).
const WDAY_ABBR: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
/// Full English weekday names (`0 = Sunday .. 6 = Saturday`).
const WDAY_FULL: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
/// Abbreviated English month names (`0 = Jan .. 11 = Dec`).
const MON_ABBR: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Full English month names (`0 = January .. 11 = December`).
const MON_FULL: [&str; 12] = [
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

/// Formats one [`BrokenDownTime`] according to POSIX / R 4.6 `strftime` specification `fmt_str`.
///
/// Supports `%%`, `%n`, `%t`, `%Y`, `%y`, `%C`, `%m`, `%b`, `%h`, `%B`, `%d`, `%e`,
/// `%H`, `%I`, `%p`, `%M`, `%S`, `%OS` (`%OS0`..`%OS6`), `%z`, `%Z`, `%F`, `%T`, `%R`, `%D`,
/// `%s`, `%j`, `%u`, `%w`, `%a`, `%A`.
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
#[allow(clippy::too_many_lines)]
pub fn format_strftime_one(
    bdt: &BrokenDownTime,
    utc_epoch_sec: f64,
    fmt_str: &str,
    usetz: bool,
) -> String {
    let full_year = i64::from(bdt.year_since_1900).saturating_add(1900);
    let mon1 = bdt.mon0.saturating_add(1);
    let mon_idx = usize::try_from(bdt.mon0).unwrap_or(0).min(11);
    let wday_idx = usize::try_from(bdt.wday0).unwrap_or(0).min(6);
    let sec_whole = f64_floor_to_i64(bdt.sec).unwrap_or(0).clamp(0, 60);
    let sec_frac = (bdt.sec - rook_rt::seq::i64_to_f64_approx(sec_whole)).clamp(0.0, 0.999_999_999);
    let off_secs = bdt.gmtoff.unwrap_or(0);
    let off_sign = if off_secs >= 0 { '+' } else { '-' };
    let off_abs = off_secs.unsigned_abs();
    let off_hh = off_abs.div_euclid(3_600);
    let off_mm = off_abs.rem_euclid(3_600).div_euclid(60);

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
        match spec {
            '%' => out.push('%'),
            'n' => out.push('\n'),
            't' => out.push('\t'),
            'Y' => {
                if full_year < 0 {
                    let _ = write!(out, "-{:04}", full_year.unsigned_abs());
                } else {
                    let _ = write!(out, "{full_year:04}");
                }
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
            'O' => {
                if chars.peek().copied() == Some('S') {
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
                } else {
                    out.push('%');
                    out.push('O');
                }
            }
            'F' => {
                let _ = write!(out, "{full_year:04}-{mon1:02}-{:02}", bdt.mday);
            }
            'T' | 'X' => {
                let _ = write!(out, "{:02}:{:02}:{sec_whole:02}", bdt.hour, bdt.min);
            }
            'R' => {
                let _ = write!(out, "{:02}:{:02}", bdt.hour, bdt.min);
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
    if usetz && !bdt.zone.is_empty() {
        out.push(' ');
        out.push_str(&bdt.zone);
    }
    out
}

/// Mutable intermediate accumulator while parsing a single `strptime` input string.
#[derive(Debug, Default)]
struct StrptimeFields {
    /// Parsed proleptic Gregorian year (`Some(...)` when set).
    year: Option<i64>,
    /// Parsed century (`%C`, `Some(20)` for `20xx`).
    century: Option<i64>,
    /// Parsed 2-digit year (`%y`, `0..=99`).
    two_digit_year: Option<i64>,
    /// Parsed 1-based month (`1..=12`).
    month: Option<u32>,
    /// Parsed 1-based day of month (`1..=31`).
    day: Option<u32>,
    /// Parsed 1-based day of year (`%j`, `1..=366`).
    day_of_year: Option<u32>,
    /// Parsed hour (`0..=23` or `1..=12` with `%p`).
    hour: Option<i64>,
    /// Parsed `AM`/`PM` indicator (`false` = AM, `true` = PM).
    is_pm: Option<bool>,
    /// Parsed minute (`0..=59`).
    min: Option<i64>,
    /// Parsed floating-point seconds (`0.0..61.0`).
    sec: Option<f64>,
    /// Explicit UTC offset seconds parsed from `%z` / `Z`.
    explicit_offset: Option<i32>,
    /// Direct Unix epoch seconds parsed from `%s`.
    direct_epoch_sec: Option<f64>,
}

/// Consumes up to `max_digits` ASCII digits (with optional leading whitespace if `allow_space`) from `rest`.
///
/// # Arguments
/// * `rest` - Remaining input slice.
/// * `max_digits` - Maximum digits to consume (`0` means unlimited).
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
    if end == 0 {
        return None;
    }
    Some((val, s.get(end..).unwrap_or("")))
}

/// Consumes a signed integer (`%Y` or `%s`) of up to `max_digits` digits (after optional `+`/`-`).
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
    if end == 0 {
        return None;
    }
    Some((
        sign.saturating_mul(mag),
        after_sign.get(end..).unwrap_or(""),
    ))
}

/// Case-insensitively matches `rest` against `full_table` (longest first) and `abbr_table`, returning `(0-based index, tail)`.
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

/// Applies one expanded format string into `fields`, returning the unconsumed tail of `input`.
///
/// # Arguments
/// * `input` - Input substring.
/// * `fmt_str` - Format specification.
/// * `fields` - Mutable [`StrptimeFields`] accumulator.
///
/// # Returns
/// `Some(remaining_tail)` on successful match, `None` on mismatch.
#[allow(clippy::too_many_lines)]
fn match_strptime_tokens<'a>(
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
        match spec {
            '%' => {
                input = input.strip_prefix('%')?;
            }
            'n' | 't' => {
                input = input.trim_start_matches(|c: char| c.is_ascii_whitespace());
            }
            'F' => {
                input = match_strptime_tokens(input, "%Y-%m-%d", fields)?;
            }
            'T' | 'X' => {
                input = match_strptime_tokens(input, "%H:%M:%S", fields)?;
            }
            'R' => {
                input = match_strptime_tokens(input, "%H:%M", fields)?;
            }
            'D' => {
                input = match_strptime_tokens(input, "%m/%d/%y", fields)?;
            }
            'Y' => {
                let (y, tail) = consume_signed_i64(input, 4)?;
                fields.year = Some(y);
                input = tail;
            }
            'y' => {
                let (y2, tail) = consume_uint(input, 2, false)?;
                fields.two_digit_year = Some(i64::from(y2));
                input = tail;
            }
            'C' => {
                let (c, tail) = consume_signed_i64(input, 2)?;
                fields.century = Some(c);
                input = tail;
            }
            'm' => {
                let (m, tail) = consume_uint(input, 2, false)?;
                if !(1..=12).contains(&m) {
                    return None;
                }
                fields.month = Some(m);
                input = tail;
            }
            'b' | 'h' | 'B' => {
                let (m0, tail) = consume_name_ci(input, &MON_FULL, &MON_ABBR)?;
                fields.month = Some(u32::try_from(m0.saturating_add(1)).unwrap_or(1));
                input = tail;
            }
            'd' | 'e' => {
                let (d, tail) = consume_uint(input, 2, true)?;
                if !(1..=31).contains(&d) {
                    return None;
                }
                fields.day = Some(d);
                input = tail;
            }
            'j' => {
                let (j, tail) = consume_uint(input, 3, false)?;
                if !(1..=366).contains(&j) {
                    return None;
                }
                fields.day_of_year = Some(j);
                input = tail;
            }
            'H' => {
                let (h, tail) = consume_uint(input, 2, true)?;
                if h > 23 {
                    return None;
                }
                fields.hour = Some(i64::from(h));
                fields.is_pm = None;
                input = tail;
            }
            'I' => {
                let (h12, tail) = consume_uint(input, 2, true)?;
                if !(1..=12).contains(&h12) {
                    return None;
                }
                fields.hour = Some(i64::from(h12));
                input = tail;
            }
            'p' => {
                if input.len() < 2 {
                    return None;
                }
                let pfx = input.get(..2).unwrap_or("");
                if pfx.eq_ignore_ascii_case("AM") {
                    fields.is_pm = Some(false);
                } else if pfx.eq_ignore_ascii_case("PM") {
                    fields.is_pm = Some(true);
                } else {
                    return None;
                }
                input = input.get(2..).unwrap_or("");
            }
            'M' => {
                let (m, tail) = consume_uint(input, 2, false)?;
                if m > 59 {
                    return None;
                }
                fields.min = Some(i64::from(m));
                input = tail;
            }
            'S' => {
                let (s, tail) = consume_uint(input, 2, false)?;
                if s > 60 {
                    return None;
                }
                fields.sec = Some(f64::from(s));
                input = tail;
            }
            'O' => {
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
                input = tail;
            }
            'w' => {
                let (w, tail) = consume_uint(input, 1, false)?;
                if w > 6 {
                    return None;
                }
                input = tail;
            }
            'u' => {
                let (u, tail) = consume_uint(input, 1, false)?;
                if !(1..=7).contains(&u) {
                    return None;
                }
                input = tail;
            }
            'a' | 'A' => {
                let (_, tail) = consume_name_ci(input, &WDAY_FULL, &WDAY_ABBR)?;
                input = tail;
            }
            'z' => {
                if let Some(tail) = input.strip_prefix('Z').or_else(|| input.strip_prefix('z')) {
                    fields.explicit_offset = Some(0);
                    input = tail;
                } else {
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
                    input = tail;
                }
            }
            'Z' => {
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
                input = input.get(end..).unwrap_or("");
            }
            's' => {
                let (es, tail) = consume_signed_i64(input, 0)?;
                fields.direct_epoch_sec = Some(rook_rt::seq::i64_to_f64_approx(es));
                input = tail;
            }
            _ => return None,
        }
    }
    Some(input)
}

/// Parses `input` against POSIX / R 4.6 format `fmt_str` in timezone `tz`.
///
/// # Arguments
/// * `input` - Input timestamp text.
/// * `fmt_str` - `strptime` format specification.
/// * `tz` - Target timezone identifier.
/// * `require_full` - If `true`, trailing non-whitespace characters reject the match (used by `tryFormats`).
///
/// # Returns
/// `Ok(Some((utc_epoch_seconds, BrokenDownTime)))` when matched, `Ok(None)` when `input` does not match `fmt_str`.
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) if `tz` is invalid.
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
    let min = fields.min.unwrap_or(0);
    let sec = fields.sec.unwrap_or(0.0);

    let utc_sec = local_fields_to_utc_seconds(
        year,
        i64::from(month),
        i64::from(day),
        hour,
        min,
        sec,
        fields.explicit_offset,
        tz,
    )
    .unwrap_or(0.0);
    let bdt_opt = utc_seconds_to_broken_down(RDouble::from_f64(utc_sec), tz).unwrap_or(None);
    Ok(bdt_opt.map(|b| (utc_sec, b)))
}

// ============================================================================
// Section 5: Class Predicates, Constructors, & Default Character Formatting
// ============================================================================

/// Returns `true` when `val` inherits S3 class `cls_name`.
///
/// # Arguments
/// * `val` - Inspected [`RVal`].
/// * `cls_name` - Target class name (`"Date"`, `"POSIXct"`, `"POSIXlt"`, `"POSIXt"`, `"difftime"`).
///
/// # Returns
/// `true` iff `val`'s `class` attribute contains `cls_name`.
#[must_use]
pub fn has_s3_class(val: &RVal, cls_name: &str) -> bool {
    val.attrs()
        .and_then(|a| a.class.as_ref())
        .is_some_and(|c| c.iter().any(|s| s == cls_name))
}

/// Extracts the primary timezone string from `val`'s `"tzone"` attribute (`""` when absent).
///
/// # Arguments
/// * `val` - `POSIXct` or `POSIXlt` [`RVal`].
///
/// # Returns
/// Primary timezone string.
#[must_use]
pub fn extract_tzone_str(val: &RVal) -> String {
    val.attrs()
        .and_then(|a| a.custom.get("tzone"))
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default()
}

/// Extracts the [`TimeUnit`] from a `"difftime"` [`RVal`] (defaulting to [`TimeUnit::Secs`]).
///
/// # Arguments
/// * `val` - `"difftime"` [`RVal`].
///
/// # Returns
/// Active [`TimeUnit`].
#[must_use]
pub fn extract_difftime_unit(val: &RVal) -> TimeUnit {
    val.attrs()
        .and_then(|a| a.custom.get("units"))
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .and_then(|s| TimeUnit::from_r_str(&s).ok())
        .unwrap_or(TimeUnit::Secs)
}

/// Extracts [`RDouble`] elements from an already-constructed `Date` or `POSIXct` double [`RVal`].
///
/// # Arguments
/// * `val` - Materialized double [`RVal`].
///
/// # Returns
/// Cloned `Vec<RDouble>`.
#[must_use]
fn extract_constructed_doubles(val: &RVal) -> Vec<RDouble> {
    to_dbl_vec(val, &mut Vec::new()).unwrap_or_default()
}

/// Returns `Some(f64)` iff `v` contains exactly 1 finite non-`NA`/`NaN` element.
///
/// # Arguments
/// * `v` - Slice of [`RDouble`] elements.
///
/// # Returns
/// Finite scalar `f64` or `None`.
#[must_use]
fn single_finite_f64(v: &[RDouble]) -> Option<f64> {
    let [only] = v else {
        return None;
    };
    (!only.is_na_or_nan() && only.to_f64().is_finite()).then(|| only.to_f64())
}

/// Constructs an R `"Date"` vector [`RVal`] from [`EpochDays`] scalars.
///
/// # Arguments
/// * `days` - Slice of [`EpochDays`].
/// * `names` - Optional element names.
///
/// # Returns
/// `"Date"`-classed double [`RVal`].
#[must_use]
pub fn build_date_rval(days: &[EpochDays], names: Option<Vec<Option<String>>>) -> RVal {
    let raw: Vec<RDouble> = days.iter().copied().map(EpochDays::raw).collect();
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(raw),
        RAttrs {
            names,
            class: Some(vec!["Date".to_owned()]),
            ..RAttrs::default()
        },
    )))
}

/// Constructs an R `c("POSIXct", "POSIXt")` vector [`RVal`] from [`EpochSeconds`] scalars.
///
/// # Arguments
/// * `secs` - Slice of [`EpochSeconds`].
/// * `tz` - Optional `"tzone"` attribute string (stored when non-empty).
/// * `names` - Optional element names.
///
/// # Returns
/// `POSIXct` [`RVal`].
#[must_use]
pub fn build_posixct_rval(
    secs: &[EpochSeconds],
    tz: &str,
    names: Option<Vec<Option<String>>>,
) -> RVal {
    let raw: Vec<RDouble> = secs.iter().copied().map(EpochSeconds::raw).collect();
    let mut custom = BTreeMap::new();
    if !tz.is_empty() {
        custom.insert("tzone".to_owned(), RVal::scalar_str(tz));
    }
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(raw),
        RAttrs {
            names,
            class: Some(vec!["POSIXct".to_owned(), "POSIXt".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Constructs an R `"difftime"` vector [`RVal`] from scaled [`RDouble`] deltas and a [`TimeUnit`].
///
/// # Arguments
/// * `deltas` - Scaled time differences.
/// * `unit` - [`TimeUnit`].
/// * `names` - Optional element names.
///
/// # Returns
/// `"difftime"` [`RVal`].
#[must_use]
pub fn build_difftime_rval(
    deltas: Vec<RDouble>,
    unit: TimeUnit,
    names: Option<Vec<Option<String>>>,
) -> RVal {
    let mut custom = BTreeMap::new();
    custom.insert("units".to_owned(), RVal::scalar_str(unit.as_r_str()));
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(deltas),
        RAttrs {
            names,
            class: Some(vec!["difftime".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    )))
}

/// Constructs a canonical 9-component (UTC/GMT) or 11-component (named/offset zone) R `POSIXlt` list [`RVal`].
///
/// # Arguments
/// * `items` - Per-observation optional [`BrokenDownTime`] records.
/// * `tz` - Active timezone identifier.
/// * `elem_names` - Optional observation names attached to `$year` / `$sec`.
///
/// # Returns
/// `c("POSIXlt", "POSIXt")` named `list` [`RVal`].
#[must_use]
pub fn build_posixlt_rval(
    items: &[Option<BrokenDownTime>],
    tz: &str,
    elem_names: Option<Vec<Option<String>>>,
) -> RVal {
    let n = items.len();
    let mut sec_v = Vec::with_capacity(n);
    let mut minute_v = Vec::with_capacity(n);
    let mut hour_v = Vec::with_capacity(n);
    let mut mday_v = Vec::with_capacity(n);
    let mut month_v = Vec::with_capacity(n);
    let mut year_v = Vec::with_capacity(n);
    let mut wday_v = Vec::with_capacity(n);
    let mut yday_v = Vec::with_capacity(n);
    let mut isdst_v = Vec::with_capacity(n);
    let mut zone_v = Vec::with_capacity(n);
    let mut gmtoff_v = Vec::with_capacity(n);

    for opt in items {
        if let Some(b) = opt {
            sec_v.push(RDouble::from_f64(b.sec));
            minute_v.push(RInteger::from_finite_i32(b.min).unwrap_or(RInteger::NA));
            hour_v.push(RInteger::from_finite_i32(b.hour).unwrap_or(RInteger::NA));
            mday_v.push(RInteger::from_finite_i32(b.mday).unwrap_or(RInteger::NA));
            month_v.push(RInteger::from_finite_i32(b.mon0).unwrap_or(RInteger::NA));
            year_v.push(RInteger::from_finite_i32(b.year_since_1900).unwrap_or(RInteger::NA));
            wday_v.push(RInteger::from_finite_i32(b.wday0).unwrap_or(RInteger::NA));
            yday_v.push(RInteger::from_finite_i32(b.yday0).unwrap_or(RInteger::NA));
            isdst_v.push(RInteger::from_finite_i32(b.isdst).unwrap_or(RInteger::NA));
            zone_v.push(Some(b.zone.clone()));
            gmtoff_v.push(
                b.gmtoff
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA),
            );
        } else {
            sec_v.push(RDouble::NA);
            minute_v.push(RInteger::NA);
            hour_v.push(RInteger::NA);
            mday_v.push(RInteger::NA);
            month_v.push(RInteger::NA);
            year_v.push(RInteger::NA);
            wday_v.push(RInteger::NA);
            yday_v.push(RInteger::NA);
            isdst_v.push(RInteger::from_raw_abi(-1));
            zone_v.push(Some(String::new()));
            gmtoff_v.push(RInteger::NA);
        }
    }

    let sec_rval = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(sec_v),
        RAttrs {
            names: elem_names,
            ..RAttrs::default()
        },
    )));
    let mut elems = vec![
        sec_rval,
        RVal::int_vec(minute_v),
        RVal::int_vec(hour_v),
        RVal::int_vec(mday_v),
        RVal::int_vec(month_v),
        RVal::int_vec(year_v),
        RVal::int_vec(wday_v),
        RVal::int_vec(yday_v),
        RVal::int_vec(isdst_v),
    ];
    let mut comp_names = vec![
        Some("sec".to_owned()),
        Some("min".to_owned()),
        Some("hour".to_owned()),
        Some("mday".to_owned()),
        Some("mon".to_owned()),
        Some("year".to_owned()),
        Some("wday".to_owned()),
        Some("yday".to_owned()),
        Some("isdst".to_owned()),
    ];
    if !is_pure_utc_zone(tz) {
        elems.push(RVal::chr_vec(zone_v));
        elems.push(RVal::int_vec(gmtoff_v));
        comp_names.push(Some("zone".to_owned()));
        comp_names.push(Some("gmtoff".to_owned()));
    }

    let mut custom = BTreeMap::new();
    let tz_label = if tz.is_empty() { "UTC" } else { tz };
    custom.insert("tzone".to_owned(), RVal::scalar_str(tz_label));
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(comp_names),
            class: Some(vec!["POSIXlt".to_owned(), "POSIXt".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    }))
}

/// Returns the observation count of a `POSIXlt` list (`length(unclass(x)$sec)`).
///
/// # Arguments
/// * `val` - `POSIXlt` [`RVal`].
///
/// # Returns
/// Number of timestamps stored in `val`.
#[must_use]
pub fn posixlt_obs_len(val: &RVal) -> usize {
    let RVal::List(lb) = val else {
        return 0;
    };
    lb.elems
        .first()
        .map_or(0, |s| usize::try_from(s.r_len_u64()).unwrap_or(0))
}

/// Reconstructs UTC [`EpochSeconds`] and primary timezone name from a 9- or 11-component `POSIXlt` list.
///
/// # Arguments
/// * `val` - `POSIXlt` [`RVal`].
///
/// # Returns
/// `(Vec<EpochSeconds>, tz_string, Option<element_names>)`.
///
/// # Errors
/// Propagates malformed component coercion or invalid timezone errors.
#[allow(clippy::type_complexity)]
pub fn posixlt_to_epoch_seconds(
    val: &RVal,
) -> RookResult<(Vec<EpochSeconds>, String, Option<Vec<Option<String>>>)> {
    let RVal::List(lb) = val else {
        return Err(rt_err("invalid 'POSIXlt' object"));
    };
    if lb.elems.len() < 6 {
        return Err(rt_err("invalid 'POSIXlt' list length (< 6 components)"));
    }
    let tz = extract_tzone_str(val);
    let mut warns = Vec::new();
    let empty_rval = RVal::Null;
    let get_comp = |name: &str, fallback_pos: usize| -> &RVal {
        let named_hit = lb
            .attrs
            .names
            .as_ref()
            .and_then(|nms| nms.iter().position(|o| o.as_deref() == Some(name)))
            .and_then(|p| lb.elems.get(p));
        let fallback = lb.elems.get(fallback_pos).unwrap_or(&empty_rval);
        named_hit.unwrap_or(fallback)
    };

    let sec_rval = get_comp("sec", 0);
    let elem_names = sec_rval.attrs().and_then(|a| a.names.clone());
    let secs = to_dbl_vec(sec_rval, &mut warns)?;
    let minutes_vec = to_int_vec(get_comp("min", 1), &mut warns)?;
    let hours = to_int_vec(get_comp("hour", 2), &mut warns)?;
    let mdays = to_int_vec(get_comp("mday", 3), &mut warns)?;
    let months_vec = to_int_vec(get_comp("mon", 4), &mut warns)?;
    let years = to_int_vec(get_comp("year", 5), &mut warns)?;
    let gmtoffs: Vec<RInteger> = if lb.elems.len() >= 11 {
        to_int_vec(get_comp("gmtoff", 10), &mut warns).unwrap_or_default()
    } else {
        Vec::new()
    };

    let n = secs.len();
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let s = secs.get(i).copied().unwrap_or(RDouble::NA);
        let mn = minutes_vec.get(i).and_then(|r| r.to_finite_i32());
        let hr = hours.get(i).and_then(|r| r.to_finite_i32());
        let md = mdays.get(i).and_then(|r| r.to_finite_i32());
        let mo = months_vec.get(i).and_then(|r| r.to_finite_i32());
        let yr = years.get(i).and_then(|r| r.to_finite_i32());
        let (Some(minute_i), Some(hour_i), Some(mday_i), Some(month_i), Some(year_i)) =
            (mn, hr, md, mo, yr)
        else {
            out.push(EpochSeconds::NA);
            continue;
        };
        if s.is_na_or_nan() || !s.to_f64().is_finite() {
            out.push(EpochSeconds::NA);
            continue;
        }
        let goff = gmtoffs.get(i).and_then(|r| r.to_finite_i32());
        let utc_s = local_fields_to_utc_seconds(
            i64::from(year_i).saturating_add(1900),
            i64::from(month_i).saturating_add(1),
            i64::from(mday_i),
            i64::from(hour_i),
            i64::from(minute_i),
            s.to_f64(),
            goff,
            &tz,
        )?;
        out.push(EpochSeconds::new(RDouble::from_f64(utc_s)));
    }
    Ok((out, tz, elem_names))
}

/// Formats a `"Date"` [`RVal`] as ISO-8601 `"YYYY-MM-DD"` strings (`None` for `NA`/`NaN`/`±Inf`).
///
/// Called directly by [`crate::coerce::to_chr_vec`] and `as.character.Date` / `format.Date`.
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
    let dbls = extract_constructed_doubles(val);
    let out = dbls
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
    let dbls = extract_constructed_doubles(val);
    let out = dbls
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

// ============================================================================
// Section 6: `as.Date`, `as.POSIXct`, `as.POSIXlt`, `strptime`, `strftime`
// ============================================================================

/// Default `tryFormats` probed by `as.Date.character` when `format` is omitted.
const DATE_TRY_FORMATS: [&str; 2] = ["%Y-%m-%d", "%Y/%m/%d"];

/// Default `tryFormats` probed by `as.POSIXct.character` / `as.POSIXlt.character` when `format` is omitted.
const POSIX_TRY_FORMATS: [&str; 7] = [
    "%Y-%m-%dT%H:%M:%OS%z",
    "%Y-%m-%d %H:%M:%OS%z",
    "%Y-%m-%d %H:%M:%OS",
    "%Y/%m/%d %H:%M:%OS",
    "%Y-%m-%d %H:%M",
    "%Y/%m/%d %H:%M",
    "%Y-%m-%d",
];

/// Parses an R `origin` argument (`"1970-01-01"`, `Date`, or `POSIXct`) into epoch days (`f64`).
///
/// # Arguments
/// * `origin_opt` - Optional `origin` [`RVal`].
///
/// # Returns
/// Origin offset in days relative to `1970-01-01`.
///
/// # Errors
/// Returns runtime / [`RookError::TemporalParseInvalid`] (`E1102`) if `origin` is missing when required or invalid.
fn resolve_date_origin_days(origin_opt: Option<&RVal>) -> RookResult<f64> {
    let Some(orig) = origin_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(0.0);
    };
    if has_s3_class(orig, "Date") {
        let mut warns = Vec::new();
        let dv = to_dbl_vec(orig, &mut warns)?;
        return Ok(dv.first().copied().map_or(0.0, RDouble::to_f64));
    }
    let chrs = to_chr_vec(orig)?;
    let s = chrs.first().cloned().flatten().unwrap_or_default();
    for fmt in DATE_TRY_FORMATS {
        if let Some((utc_s, _)) = parse_strptime_one(&s, fmt, "UTC", true).unwrap_or(None) {
            return Ok((utc_s / 86_400.0).floor());
        }
    }
    Err(RookError::TemporalParseInvalid {
        domain: "Date",
        input: s,
    })
}

/// Evaluates `as.Date` and its `.default`, `.Date`, `.character`, `.numeric`, `.POSIXct`, `.POSIXlt` methods.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `"Date"` [`RVal`].
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) on unparseable date strings (`optional = FALSE`).
#[allow(clippy::too_many_lines)]
pub fn eval_as_date(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if has_s3_class(x, "Date") {
        return Ok(x.clone());
    }
    let names = x.attrs().and_then(|a| a.names.clone());

    if has_s3_class(x, "POSIXlt") {
        let (secs, tz, lt_names) = posixlt_to_epoch_seconds(x)?;
        let tz_arg = Vm::arg_by_tag_or_pos(args, "tz", usize::MAX)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten());
        let eff_tz = tz_arg.as_deref().unwrap_or(&tz);
        let mut days = Vec::with_capacity(secs.len());
        for es in secs {
            if let Some(bdt) = utc_seconds_to_broken_down(es.raw(), eff_tz)? {
                let d = days_from_civil(
                    i64::from(bdt.year_since_1900).saturating_add(1900),
                    u32::try_from(bdt.mon0.saturating_add(1)).unwrap_or(1),
                    u32::try_from(bdt.mday).unwrap_or(1),
                );
                days.push(EpochDays::new(RDouble::from_f64(
                    rook_rt::seq::i64_to_f64_approx(d),
                )));
            } else {
                days.push(EpochDays::NA);
            }
        }
        return Ok(build_date_rval(&days, lt_names));
    }

    if has_s3_class(x, "POSIXct") {
        let obj_tz = extract_tzone_str(x);
        let tz_arg = Vm::arg_by_tag_or_pos(args, "tz", 1)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten());
        let eff_tz = tz_arg
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or(&obj_tz);
        let mut warns = Vec::new();
        let dbls = to_dbl_vec(x, &mut warns)?;
        let mut days = Vec::with_capacity(dbls.len());
        for es in dbls {
            if let Some(bdt) = utc_seconds_to_broken_down(es, eff_tz)? {
                let d = days_from_civil(
                    i64::from(bdt.year_since_1900).saturating_add(1900),
                    u32::try_from(bdt.mon0.saturating_add(1)).unwrap_or(1),
                    u32::try_from(bdt.mday).unwrap_or(1),
                );
                days.push(EpochDays::new(RDouble::from_f64(
                    rook_rt::seq::i64_to_f64_approx(d),
                )));
            } else {
                days.push(EpochDays::NA);
            }
        }
        return Ok(build_date_rval(&days, names));
    }

    if matches!(x, RVal::Null) {
        return Ok(build_date_rval(&[], None));
    }
    if x.typeof_str() == "logical" {
        let lgls = crate::coerce::to_lgl_vec(x).unwrap_or_default();
        if lgls.iter().all(|l| l.is_na()) {
            return Ok(build_date_rval(&vec![EpochDays::NA; lgls.len()], names));
        }
        return Err(rt_err("do not know how to convert 'x' to class \"Date\"").into());
    }

    if matches!(x.typeof_str(), "integer" | "double") && !has_s3_class(x, "factor") {
        let origin_days = resolve_date_origin_days(Vm::arg_by_tag_or_pos(args, "origin", 1))?;
        let mut warns = Vec::new();
        let dbls = to_dbl_vec(x, &mut warns)?;
        let days: Vec<EpochDays> = dbls
            .into_iter()
            .map(|d| {
                if d.is_na_or_nan() || !d.to_f64().is_finite() {
                    EpochDays::NA
                } else {
                    EpochDays::new(RDouble::from_f64((d.to_f64() + origin_days).floor()))
                }
            })
            .collect();
        return Ok(build_date_rval(&days, names));
    }

    if x.typeof_str() == "character" || has_s3_class(x, "factor") {
        let chrs = to_chr_vec(x).unwrap_or_default();
        let fmt_opt = Vm::arg_by_tag_or_pos(args, "format", 1)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
            .map(to_chr_vec)
            .transpose()?
            .and_then(|v| v.first().cloned().flatten());
        let try_fmts: Vec<String> = if let Some(tf) = Vm::arg_by_tag_or_pos(args, "tryFormats", 2)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        {
            to_chr_vec(tf)?.into_iter().flatten().collect()
        } else {
            DATE_TRY_FORMATS.iter().map(|&s| s.to_owned()).collect()
        };
        let optional = Vm::arg_by_tag_or_pos(args, "optional", usize::MAX)
            .map(|v| vm.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false);

        if chrs.iter().all(Option::is_none) {
            return Ok(build_date_rval(&vec![EpochDays::NA; chrs.len()], names));
        }

        if let Some(fmt) = fmt_opt {
            let mut out = Vec::with_capacity(chrs.len());
            for item in chrs {
                if let Some(s) = item
                    && let Some((_, bdt)) =
                        parse_strptime_one(&s, &fmt, "UTC", false).unwrap_or(None)
                {
                    let d = days_from_civil(
                        i64::from(bdt.year_since_1900).saturating_add(1900),
                        u32::try_from(bdt.mon0.saturating_add(1)).unwrap_or(1),
                        u32::try_from(bdt.mday).unwrap_or(1),
                    );
                    out.push(EpochDays::new(RDouble::from_f64(
                        rook_rt::seq::i64_to_f64_approx(d),
                    )));
                } else {
                    out.push(EpochDays::NA);
                }
            }
            return Ok(build_date_rval(&out, names));
        }

        // Probe `try_fmts`: pick first format that parses ALL non-NA inputs cleanly!
        for candidate_fmt in &try_fmts {
            let mut parsed = Vec::with_capacity(chrs.len());
            let mut all_ok = true;
            for item in &chrs {
                if let Some(s) = item {
                    if let Some((_, bdt)) =
                        parse_strptime_one(s, candidate_fmt, "UTC", true).unwrap_or(None)
                    {
                        let d = days_from_civil(
                            i64::from(bdt.year_since_1900).saturating_add(1900),
                            u32::try_from(bdt.mon0.saturating_add(1)).unwrap_or(1),
                            u32::try_from(bdt.mday).unwrap_or(1),
                        );
                        parsed.push(EpochDays::new(RDouble::from_f64(
                            rook_rt::seq::i64_to_f64_approx(d),
                        )));
                    } else {
                        all_ok = false;
                        break;
                    }
                } else {
                    parsed.push(EpochDays::NA);
                }
            }
            if all_ok {
                return Ok(build_date_rval(&parsed, names));
            }
        }

        if optional {
            return Ok(build_date_rval(&vec![EpochDays::NA; chrs.len()], names));
        }
        let bad = chrs.into_iter().flatten().next().unwrap_or_default();
        return Err(RookError::TemporalParseInvalid {
            domain: "Date",
            input: bad,
        }
        .into());
    }

    Err(rt_err("do not know how to convert 'x' to class \"Date\"").into())
}

/// Parses an R `origin` argument for `as.POSIXct.numeric` into UTC epoch seconds (`f64`).
///
/// # Arguments
/// * `origin_opt` - Optional `origin` [`RVal`] (defaults to `"1970-01-01"` UTC in R 4.3+!).
/// * `tz` - Active timezone identifier.
///
/// # Returns
/// Origin UTC epoch seconds (`0.0` for `"1970-01-01"` in `"UTC"`).
///
/// # Errors
/// Propagates [`RookError::TemporalParseInvalid`] (`E1102`) on malformed `origin`.
fn resolve_posix_origin_secs(origin_opt: Option<&RVal>, tz: &str) -> RookResult<f64> {
    let Some(orig) = origin_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(0.0);
    };
    if has_s3_class(orig, "POSIXct") {
        let mut warns = Vec::new();
        let dv = to_dbl_vec(orig, &mut warns)?;
        return Ok(dv.first().copied().map_or(0.0, RDouble::to_f64));
    }
    if has_s3_class(orig, "Date") {
        let mut warns = Vec::new();
        let dv = to_dbl_vec(orig, &mut warns)?;
        return Ok(dv.first().copied().map_or(0.0, RDouble::to_f64) * 86_400.0);
    }
    let chrs = to_chr_vec(orig)?;
    let s = chrs.first().cloned().flatten().unwrap_or_default();
    for fmt in POSIX_TRY_FORMATS {
        if let Some((utc_s, _)) = parse_strptime_one(&s, fmt, tz, true).unwrap_or(None) {
            return Ok(utc_s);
        }
    }
    Err(RookError::TemporalParseInvalid {
        domain: "POSIXct",
        input: s,
    })
}

/// Shared conversion engine for `as.POSIXct` (`want_lt = false`) and `as.POSIXlt` (`want_lt = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `want_lt` - `true` to return `POSIXlt`, `false` to return `POSIXct`.
///
/// # Returns
/// `POSIXct` or `POSIXlt` [`RVal`].
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) on invalid timezone or unparseable timestamp strings.
#[allow(clippy::too_many_lines)]
pub fn eval_as_posix(vm: &Vm, args: &[(Option<String>, RVal)], want_lt: bool) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let tz_explicit = Vm::arg_by_tag_or_pos(args, "tz", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let names = x.attrs().and_then(|a| a.names.clone());

    let (secs, final_tz, final_nms): (Vec<EpochSeconds>, String, Option<Vec<Option<String>>>) =
        if has_s3_class(x, "POSIXct") {
            let orig_tz = extract_tzone_str(x);
            let use_tz = tz_explicit.unwrap_or(orig_tz);
            let mut warns = Vec::new();
            let dbls = to_dbl_vec(x, &mut warns)?;
            (
                dbls.into_iter().map(EpochSeconds::new).collect(),
                use_tz,
                names,
            )
        } else if has_s3_class(x, "POSIXlt") {
            let (lt_secs, orig_tz, lt_names) = posixlt_to_epoch_seconds(x)?;
            let use_tz = tz_explicit.unwrap_or(orig_tz);
            (lt_secs, use_tz, lt_names)
        } else {
            let tz_str = tz_explicit.unwrap_or_default();
            let _ = resolve_tz_offset(&tz_str, 0.0)?;
            if has_s3_class(x, "Date") {
                let mut warns = Vec::new();
                let dbls = to_dbl_vec(x, &mut warns)?;
                let ds = dbls
                    .into_iter()
                    .map(|d| EpochDays::new(d).to_epoch_seconds())
                    .collect();
                (ds, tz_str, names)
            } else if matches!(x, RVal::Null) {
                (Vec::new(), tz_str, None)
            } else if x.typeof_str() == "logical" {
                let lgls = crate::coerce::to_lgl_vec(x).unwrap_or_default();
                if !lgls.iter().all(|l| l.is_na()) {
                    return Err(
                        rt_err("do not know how to convert 'x' to class \"POSIXct\"").into(),
                    );
                }
                (vec![EpochSeconds::NA; lgls.len()], tz_str, names)
            } else if matches!(x.typeof_str(), "integer" | "double") && !has_s3_class(x, "factor") {
                let origin_secs =
                    resolve_posix_origin_secs(Vm::arg_by_tag_or_pos(args, "origin", 2), &tz_str)?;
                let mut warns = Vec::new();
                let dbls = to_dbl_vec(x, &mut warns)?;
                let ns = dbls
                    .into_iter()
                    .map(|d| {
                        if d.is_na_or_nan() || !d.to_f64().is_finite() {
                            EpochSeconds::NA
                        } else {
                            EpochSeconds::new(RDouble::from_f64(d.to_f64() + origin_secs))
                        }
                    })
                    .collect();
                (ns, tz_str, names)
            } else if x.typeof_str() == "character" || has_s3_class(x, "factor") {
                let chrs = to_chr_vec(x).unwrap_or_default();
                let fmt_opt = Vm::arg_by_tag_or_pos(args, "format", 2)
                    .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                    .map(to_chr_vec)
                    .transpose()?
                    .and_then(|v| v.first().cloned().flatten());
                let try_fmts: Vec<String> = if let Some(tf) =
                    Vm::arg_by_tag_or_pos(args, "tryFormats", 3)
                        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
                {
                    to_chr_vec(tf)?.into_iter().flatten().collect()
                } else {
                    POSIX_TRY_FORMATS.iter().map(|&s| s.to_owned()).collect()
                };
                let optional = Vm::arg_by_tag_or_pos(args, "optional", usize::MAX)
                    .map(|v| vm.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(false);

                let parsed_secs = if chrs.iter().all(Option::is_none) {
                    vec![EpochSeconds::NA; chrs.len()]
                } else if let Some(fmt) = fmt_opt {
                    let mut acc = Vec::with_capacity(chrs.len());
                    for item in chrs {
                        if let Some(s) = item
                            && let Some((utc_s, _)) =
                                parse_strptime_one(&s, &fmt, &tz_str, false).unwrap_or(None)
                        {
                            acc.push(EpochSeconds::new(RDouble::from_f64(utc_s)));
                        } else {
                            acc.push(EpochSeconds::NA);
                        }
                    }
                    acc
                } else {
                    let mut matched_vec: Option<Vec<EpochSeconds>> = None;
                    for candidate_fmt in &try_fmts {
                        let mut acc = Vec::with_capacity(chrs.len());
                        let mut all_ok = true;
                        for item in &chrs {
                            if let Some(s) = item {
                                if let Some((utc_s, _)) =
                                    parse_strptime_one(s, candidate_fmt, &tz_str, true)
                                        .unwrap_or(None)
                                {
                                    acc.push(EpochSeconds::new(RDouble::from_f64(utc_s)));
                                } else {
                                    all_ok = false;
                                    break;
                                }
                            } else {
                                acc.push(EpochSeconds::NA);
                            }
                        }
                        if all_ok {
                            matched_vec = Some(acc);
                            break;
                        }
                    }
                    if let Some(v) = matched_vec {
                        v
                    } else if optional {
                        vec![EpochSeconds::NA; chrs.len()]
                    } else {
                        let bad = chrs.into_iter().flatten().next().unwrap_or_default();
                        let domain = if want_lt { "POSIXlt" } else { "POSIXct" };
                        return Err(RookError::TemporalParseInvalid { domain, input: bad }.into());
                    }
                };
                (parsed_secs, tz_str, names)
            } else {
                return Err(rt_err("do not know how to convert 'x' to class \"POSIXct\"").into());
            }
        };

    let _ = resolve_tz_offset(&final_tz, 0.0)?;
    if want_lt {
        let mut bdts = Vec::with_capacity(secs.len());
        for es in secs {
            bdts.push(utc_seconds_to_broken_down(es.raw(), &final_tz).unwrap_or(None));
        }
        Ok(build_posixlt_rval(&bdts, &final_tz, final_nms))
    } else {
        Ok(build_posixct_rval(&secs, &final_tz, final_nms))
    }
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

/// Evaluates `strftime(x, format = "", tz = "", usetz = FALSE)` as well as `format.Date`,
/// `format.POSIXct`, and `format.POSIXlt`.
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

// ============================================================================
// Section 7: `seq.Date`, `seq.POSIXt`, `cut.Date`, `cut.POSIXt`, & Calendar Extractors
// ============================================================================

/// Parsed calendar step stride for `seq.Date`, `seq.POSIXt`, `cut.Date`, and `cut.POSIXt`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CalendarStep {
    /// Fixed offset in seconds (`seq.POSIXt`: `"sec"`, `"min"`, `"hour"`, `"DSTday"`, numeric).
    Seconds(
        /// Signed seconds delta.
        f64,
    ),
    /// Fixed offset in civil days (`"day"`, `"week"`).
    Days(
        /// Signed day count (`1`, `7`, `-14`, etc.).
        i64,
    ),
    /// Calendar month stride (`"month"`, `"quarter"` = `3 * k`, `"year"` = `12 * k`).
    Months(
        /// Signed month count.
        i64,
    ),
}

/// Parses an R `by` or `breaks` string specification (`"day"`, `"2 weeks"`, `"-3 months"`, `"quarter"`, `"year"`, `"hour"`, `"15 mins"`, `"30 secs"`).
///
/// # Arguments
/// * `spec` - String step specification.
/// * `allow_subday` - Whether `"sec"`, `"min"`, `"hour"` units are permitted (`true` for `POSIXt`, `false` for `Date`).
///
/// # Returns
/// Parsed [`CalendarStep`].
///
/// # Errors
/// Returns runtime error on unknown or sub-day-on-`Date` unit specifications.
fn parse_calendar_step_str(spec: &str, allow_subday: bool) -> RookResult<CalendarStep> {
    let parts: Vec<&str> = spec.split_whitespace().collect();
    let (mult, unit_raw) = match parts.as_slice() {
        [only] => (1_i64, *only),
        [num_s, u_s] => {
            let k: i64 = num_s
                .parse()
                .map_err(|_| rt_err(format!("invalid 'by'/'breaks' multiplier: '{spec}'")))?;
            (k, *u_s)
        }
        _ => {
            return Err(rt_err(format!(
                "invalid 'by'/'breaks' specification: '{spec}'"
            )));
        }
    };
    let u = unit_raw.to_ascii_lowercase();
    let base = u.strip_suffix('s').unwrap_or(&u);
    match base {
        "day" | "dstday" => Ok(CalendarStep::Days(mult)),
        "week" => Ok(CalendarStep::Days(mult.saturating_mul(7))),
        "month" => Ok(CalendarStep::Months(mult)),
        "quarter" => Ok(CalendarStep::Months(mult.saturating_mul(3))),
        "year" => Ok(CalendarStep::Months(mult.saturating_mul(12))),
        "sec" | "second" | "min" | "minute" | "hour" => {
            if !allow_subday {
                return Err(rt_err(format!(
                    "invalid string for 'by'/'breaks': '{spec}'"
                )));
            }
            let unit_s = match base {
                "hour" => 3_600_i64,
                "min" | "minute" => 60_i64,
                _ => 1_i64,
            };
            Ok(CalendarStep::Seconds(rook_rt::seq::i64_to_f64_approx(
                mult.saturating_mul(unit_s),
            )))
        }
        _ => Err(rt_err(format!(
            "invalid string for 'by'/'breaks': '{spec}'"
        ))),
    }
}

/// Evaluates `seq.Date(from, to, by, length.out = NULL, along.with = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `"Date"` sequence [`RVal`].
///
/// # Errors
/// Propagates invalid `from`, `to`, `by`, or wrong-sign step errors.
#[allow(clippy::too_many_lines)]
pub fn eval_seq_date(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let from_val =
        Vm::arg_by_tag_or_pos(args, "from", 0).ok_or_else(|| rt_err("'from' must be specified"))?;
    let from_date = eval_as_date(vm, &[(None, from_val.clone())])?;
    let mut warns = Vec::new();
    let from_vec = extract_constructed_doubles(&from_date);
    let from_f = single_finite_f64(&from_vec)
        .ok_or_else(|| rt_err("'from' must be a finite Date of length 1"))?
        .floor();
    let from_i = f64_floor_to_i64(from_f).unwrap_or(0);

    let to_opt: Option<f64> = if let Some(tv) =
        Vm::arg_by_tag_or_pos(args, "to", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let td = eval_as_date(vm, &[(None, tv.clone())])?;
        let tvec = extract_constructed_doubles(&td);
        let trd = single_finite_f64(&tvec)
            .ok_or_else(|| rt_err("'to' must be a finite Date of length 1"))?;
        Some(trd.floor())
    } else {
        None
    };

    let len_opt: Option<usize> = if let Some(aw) =
        Vm::arg_by_tag_or_pos(args, "along.with", usize::MAX)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(usize::try_from(aw.r_len_u64()).unwrap_or(0))
    } else {
        vm.opt_usize_arg(
            Vm::arg_by_tag_or_pos(args, "length.out", usize::MAX),
            env_id,
        )?
    };

    let by_arg = Vm::arg_by_tag_or_pos(args, "by", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));

    if let Some(n_len) = len_opt {
        if n_len == 0 {
            return Ok(build_date_rval(&[], None));
        }
        if n_len == 1 {
            return Ok(build_date_rval(
                &[EpochDays::new(RDouble::from_f64(from_f))],
                None,
            ));
        }
    }

    let step = if let Some(bv) = by_arg {
        if bv.typeof_str() == "character" {
            let s = to_chr_vec(bv)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default();
            parse_calendar_step_str(&s, false)?
        } else if has_s3_class(bv, "difftime") {
            let unit = extract_difftime_unit(bv);
            let dv = to_dbl_vec(bv, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64);
            let days_f = dv * unit.seconds_per_unit() / 86_400.0;
            CalendarStep::Seconds(days_f)
        } else {
            let dv = to_dbl_vec(bv, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64);
            CalendarStep::Seconds(dv)
        }
    } else if let (Some(to_f), Some(n_len)) = (to_opt, len_opt) {
        let denom =
            rook_rt::seq::i64_to_f64_approx(i64::try_from(n_len.saturating_sub(1)).unwrap_or(1));
        CalendarStep::Seconds((to_f - from_f) / denom)
    } else {
        return Err(rt_err(
            "exactly two of 'to', 'by' and 'length.out' / 'along.with' must be specified",
        )
        .into());
    };

    let start_civil = civil_from_days(from_i);
    let date_at = |k: usize| -> f64 {
        let ki = i64::try_from(k).unwrap_or(0);
        match step {
            CalendarStep::Seconds(df) => rook_rt::seq::i64_to_f64_approx(ki)
                .mul_add(df, from_f)
                .floor(),
            CalendarStep::Days(dd) => {
                rook_rt::seq::i64_to_f64_approx(from_i.saturating_add(ki.saturating_mul(dd)))
            }
            CalendarStep::Months(dm) => rook_rt::seq::i64_to_f64_approx(add_months_epoch_days(
                start_civil,
                ki.saturating_mul(dm),
            )),
        }
    };

    if let Some(n_len) = len_opt {
        let out: Vec<EpochDays> = (0..n_len)
            .map(|k| EpochDays::new(RDouble::from_f64(date_at(k))))
            .collect();
        return Ok(build_date_rval(&out, None));
    }

    // `to_opt` is guaranteed `Some(_)` here because `(to_opt == None, len_opt == None)` returned above!
    let to_f = to_opt.unwrap_or(from_f);
    let step_dir = date_at(1) - from_f;
    if step_dir.abs() <= 0.0 && (to_f - from_f).abs() > 0.0 {
        return Err(rt_err("invalid '(to - from)/by'").into());
    }
    if (to_f > from_f && step_dir < 0.0) || (to_f < from_f && step_dir > 0.0) {
        return Err(rt_err("wrong sign in 'by' argument").into());
    }
    let mut out = Vec::new();
    let mut k = 0_usize;
    loop {
        let cur = date_at(k);
        if (step_dir >= 0.0 && cur > to_f) || (step_dir < 0.0 && cur < to_f) {
            break;
        }
        out.push(EpochDays::new(RDouble::from_f64(cur)));
        if step_dir.abs() <= 0.0 {
            break;
        }
        k = k.saturating_add(1);
    }
    Ok(build_date_rval(&out, None))
}

/// Evaluates `seq.POSIXt(from, to, by, length.out = NULL, along.with = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `POSIXct` sequence [`RVal`].
///
/// # Errors
/// Propagates invalid `from`, `to`, `by`, or wrong-sign step errors.
#[allow(clippy::too_many_lines)]
pub fn eval_seq_posixt(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let from_val =
        Vm::arg_by_tag_or_pos(args, "from", 0).ok_or_else(|| rt_err("'from' must be specified"))?;
    let from_ct = eval_as_posix(vm, &[(None, from_val.clone())], false)?;
    let tz = extract_tzone_str(&from_ct);
    let mut warns = Vec::new();
    let from_vec = extract_constructed_doubles(&from_ct);
    let from_s = single_finite_f64(&from_vec)
        .ok_or_else(|| rt_err("'from' must be a finite POSIXt of length 1"))?;
    let from_rd = RDouble::from_f64(from_s);

    let to_opt: Option<f64> = if let Some(tv) =
        Vm::arg_by_tag_or_pos(args, "to", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let t_ct = eval_as_posix(vm, &[(None, tv.clone())], false)?;
        let tvec = extract_constructed_doubles(&t_ct);
        let trd = single_finite_f64(&tvec)
            .ok_or_else(|| rt_err("'to' must be a finite POSIXt of length 1"))?;
        Some(trd)
    } else {
        None
    };

    let len_opt: Option<usize> = if let Some(aw) =
        Vm::arg_by_tag_or_pos(args, "along.with", usize::MAX)
            .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        Some(usize::try_from(aw.r_len_u64()).unwrap_or(0))
    } else {
        vm.opt_usize_arg(
            Vm::arg_by_tag_or_pos(args, "length.out", usize::MAX),
            env_id,
        )?
    };

    if let Some(n_len) = len_opt {
        if n_len == 0 {
            return Ok(build_posixct_rval(&[], &tz, None));
        }
        if n_len == 1 {
            return Ok(build_posixct_rval(&[EpochSeconds::new(from_rd)], &tz, None));
        }
    }

    let by_arg = Vm::arg_by_tag_or_pos(args, "by", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let step = if let Some(bv) = by_arg {
        if bv.typeof_str() == "character" {
            let s = to_chr_vec(bv)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default();
            parse_calendar_step_str(&s, true)?
        } else if has_s3_class(bv, "difftime") {
            let unit = extract_difftime_unit(bv);
            let dv = to_dbl_vec(bv, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64);
            CalendarStep::Seconds(dv * unit.seconds_per_unit())
        } else {
            let dv = to_dbl_vec(bv, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64);
            CalendarStep::Seconds(dv)
        }
    } else if let (Some(to_s), Some(n_len)) = (to_opt, len_opt) {
        let denom =
            rook_rt::seq::i64_to_f64_approx(i64::try_from(n_len.saturating_sub(1)).unwrap_or(1));
        CalendarStep::Seconds((to_s - from_s) / denom)
    } else {
        CalendarStep::Seconds(1.0)
    };

    let start_bdt = utc_seconds_to_broken_down(from_rd, &tz)
        .unwrap_or(None)
        .ok_or_else(|| rt_err("invalid 'from' timestamp"))?;

    let instant_at = |k: usize| -> f64 {
        let ki = i64::try_from(k).unwrap_or(0);
        match step {
            CalendarStep::Seconds(ds) => rook_rt::seq::i64_to_f64_approx(ki).mul_add(ds, from_s),
            CalendarStep::Days(dd) => local_fields_to_utc_seconds(
                i64::from(start_bdt.year_since_1900).saturating_add(1900),
                i64::from(start_bdt.mon0).saturating_add(1),
                i64::from(start_bdt.mday).saturating_add(ki.saturating_mul(dd)),
                i64::from(start_bdt.hour),
                i64::from(start_bdt.min),
                start_bdt.sec,
                None,
                &tz,
            )
            .unwrap_or(from_s),
            CalendarStep::Months(dm) => local_fields_to_utc_seconds(
                i64::from(start_bdt.year_since_1900).saturating_add(1900),
                i64::from(start_bdt.mon0)
                    .saturating_add(1)
                    .saturating_add(ki.saturating_mul(dm)),
                i64::from(start_bdt.mday),
                i64::from(start_bdt.hour),
                i64::from(start_bdt.min),
                start_bdt.sec,
                None,
                &tz,
            )
            .unwrap_or(from_s),
        }
    };

    if let Some(n_len) = len_opt {
        let mut out = Vec::with_capacity(n_len);
        for k in 0..n_len {
            out.push(EpochSeconds::new(RDouble::from_f64(instant_at(k))));
        }
        return Ok(build_posixct_rval(&out, &tz, None));
    }

    let to_s = to_opt.ok_or_else(|| rt_err("missing 'to' or 'length.out' in 'seq.POSIXt'"))?;
    let step_dir = instant_at(1) - from_s;
    if step_dir.abs() <= 0.0 && (to_s - from_s).abs() > 0.0 {
        return Err(rt_err("invalid '(to - from)/by'").into());
    }
    if (to_s > from_s && step_dir < 0.0) || (to_s < from_s && step_dir > 0.0) {
        return Err(rt_err("wrong sign in 'by' argument").into());
    }
    let mut out = Vec::new();
    let mut k = 0_usize;
    loop {
        let cur = instant_at(k);
        if (step_dir >= 0.0 && cur > to_s) || (step_dir < 0.0 && cur < to_s) {
            break;
        }
        out.push(EpochSeconds::new(RDouble::from_f64(cur)));
        if step_dir.abs() <= 0.0 {
            break;
        }
        k = k.saturating_add(1);
    }
    Ok(build_posixct_rval(&out, &tz, None))
}

/// Evaluates `cut.Date(x, breaks, labels = NULL, start.on.monday = TRUE, right = FALSE)` and
/// `cut.POSIXt(x, breaks, labels = NULL, start.on.monday = TRUE, right = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `is_posix` - `true` for `cut.POSIXt`, `false` for `cut.Date`.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Discretized factor [`RVal`].
///
/// # Errors
/// Propagates invalid `breaks`, empty finite values, or mismatched `labels` errors.
#[allow(clippy::too_many_lines)]
pub fn eval_cut_temporal(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    is_posix: bool,
    env_id: u32,
) -> FlowResult<RVal> {
    let x_raw = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let breaks_val = Vm::arg_by_tag_or_pos(args, "breaks", 1)
        .ok_or_else(|| rt_err("argument \"breaks\" is missing, with no default"))?;
    let labels_opt = Vm::arg_by_tag_or_pos(args, "labels", 2);
    let start_monday = Vm::arg_by_tag_or_pos(args, "start.on.monday", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let right_closed = Vm::arg_by_tag_or_pos(args, "right", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let x_coerced = if is_posix {
        eval_as_posix(vm, &[(None, x_raw.clone())], false)?
    } else {
        eval_as_date(vm, &[(None, x_raw.clone())])?
    };
    let tz = extract_tzone_str(&x_coerced);
    let x_nums = extract_constructed_doubles(&x_coerced);

    if breaks_val.typeof_str() != "character" && breaks_val.r_len_u64() == 1 {
        // Numeric bin count `breaks = k`: delegate to `cut.default` on underlying numeric epoch values,
        // then relabel endpoints as ISO dates/timestamps if `labels` was omitted!
        let mut sub_args = vec![
            (Some("x".to_owned()), RVal::dbl_vec(x_nums)),
            (Some("breaks".to_owned()), breaks_val.clone()),
            (Some("right".to_owned()), RVal::scalar_bool(right_closed)),
            (Some("include.lowest".to_owned()), RVal::scalar_bool(true)),
        ];
        if let Some(lv) = labels_opt {
            sub_args.push((Some("labels".to_owned()), lv.clone()));
        }
        return Ok(eval_cut_builtin(vm, "cut.default", sub_args, env_id)?.value);
    }

    let bp_rval: RVal = if breaks_val.typeof_str() == "character" {
        let spec = to_chr_vec(breaks_val)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        let step = parse_calendar_step_str(&spec, is_posix)?;
        let mut min_v = f64::INFINITY;
        let mut max_v = f64::NEG_INFINITY;
        for &d in &x_nums {
            if !d.is_na_or_nan() && d.to_f64().is_finite() {
                min_v = min_v.min(d.to_f64());
                max_v = max_v.max(d.to_f64());
            }
        }
        if !min_v.is_finite() {
            return Err(rt_err("cannot cut when 'x' contains no finite values").into());
        }

        // Align `start` down to the requested calendar unit boundary!
        let min_day = if is_posix {
            let bdt = utc_seconds_to_broken_down(RDouble::from_f64(min_v), &tz)
                .unwrap_or(None)
                .ok_or_else(|| rt_err("invalid minimum timestamp"))?;
            days_from_civil(
                i64::from(bdt.year_since_1900).saturating_add(1900),
                u32::try_from(bdt.mon0.saturating_add(1)).unwrap_or(1),
                u32::try_from(bdt.mday).unwrap_or(1),
            )
        } else {
            f64_floor_to_i64(min_v).unwrap_or(0)
        };
        let min_cd = civil_from_days(min_day);
        let u_lower = spec.to_ascii_lowercase();
        let aligned_start_day = if u_lower.contains("year") {
            days_from_civil(min_cd.year, 1, 1)
        } else if u_lower.contains("quarter") {
            let q_m1 = ((min_cd.month.saturating_sub(1)).div_euclid(3))
                .saturating_mul(3)
                .saturating_add(1);
            days_from_civil(min_cd.year, q_m1, 1)
        } else if u_lower.contains("month") {
            days_from_civil(min_cd.year, min_cd.month, 1)
        } else if u_lower.contains("week") {
            let w0 = weekday_sunday0(min_day);
            let back = if start_monday {
                (w0.saturating_add(6)).rem_euclid(7)
            } else {
                w0
            };
            min_day.saturating_sub(i64::from(back))
        } else {
            min_day
        };

        if is_posix {
            let start_s = match step {
                CalendarStep::Seconds(ds) => {
                    let step_abs = ds.abs().max(1.0);
                    (min_v / step_abs).floor() * step_abs
                }
                CalendarStep::Days(_) | CalendarStep::Months(_) => {
                    let acd = civil_from_days(aligned_start_day);
                    local_fields_to_utc_seconds(
                        acd.year,
                        i64::from(acd.month),
                        i64::from(acd.day),
                        0,
                        0,
                        0.0,
                        None,
                        &tz,
                    )
                    .unwrap_or(min_v)
                }
            };
            let mut bps = vec![EpochSeconds::new(RDouble::from_f64(start_s))];
            let mut cur_s = start_s;
            let mut k = 1_usize;
            loop {
                if cur_s > max_v {
                    break;
                }
                let seq_two = eval_seq_posixt(
                    vm,
                    &[
                        (
                            Some("from".to_owned()),
                            build_posixct_rval(
                                &[EpochSeconds::new(RDouble::from_f64(start_s))],
                                &tz,
                                None,
                            ),
                        ),
                        (Some("by".to_owned()), RVal::scalar_str(spec.clone())),
                        (
                            Some("length.out".to_owned()),
                            RVal::scalar_int(
                                RInteger::from_finite_i32(
                                    i32::try_from(k.saturating_add(1)).unwrap_or(2),
                                )
                                .unwrap_or(RInteger::ONE),
                            ),
                        ),
                    ],
                    env_id,
                )
                .unwrap_or(RVal::Null);
                let sv = extract_constructed_doubles(&seq_two);
                cur_s = sv.last().copied().map_or(max_v + 1.0, RDouble::to_f64);
                bps.push(EpochSeconds::new(RDouble::from_f64(cur_s)));
                k = k.saturating_add(1);
            }
            build_posixct_rval(&bps, &tz, None)
        } else {
            let start_d = rook_rt::seq::i64_to_f64_approx(aligned_start_day);
            let mut bps = vec![EpochDays::new(RDouble::from_f64(start_d))];
            let mut cur_d = start_d;
            let mut k = 1_usize;
            loop {
                if cur_d > max_v {
                    break;
                }
                let seq_k = eval_seq_date(
                    vm,
                    &[
                        (
                            Some("from".to_owned()),
                            build_date_rval(&[EpochDays::new(RDouble::from_f64(start_d))], None),
                        ),
                        (Some("by".to_owned()), RVal::scalar_str(spec.clone())),
                        (
                            Some("length.out".to_owned()),
                            RVal::scalar_int(
                                RInteger::from_finite_i32(
                                    i32::try_from(k.saturating_add(1)).unwrap_or(2),
                                )
                                .unwrap_or(RInteger::ONE),
                            ),
                        ),
                    ],
                    env_id,
                )
                .unwrap_or(RVal::Null);
                let sv = extract_constructed_doubles(&seq_k);
                cur_d = sv.last().copied().map_or(max_v + 1.0, RDouble::to_f64);
                bps.push(EpochDays::new(RDouble::from_f64(cur_d)));
                k = k.saturating_add(1);
            }
            build_date_rval(&bps, None)
        }
    } else if is_posix {
        eval_as_posix(vm, &[(None, breaks_val.clone())], false)?
    } else {
        eval_as_date(vm, &[(None, breaks_val.clone())])?
    };

    let bp_nums = extract_constructed_doubles(&bp_rval);
    if bp_nums.len() < 2 {
        return Err(rt_err("'breaks' must contain at least two breakpoints").into());
    }
    let bp_labels_all = to_chr_vec(&bp_rval).unwrap_or_default();
    let effective_labels = match labels_opt {
        Some(lv) if !matches!(lv, RVal::Null | RVal::MissingArg) => lv.clone(),
        _ => {
            let lvls: Vec<Option<String>> = bp_labels_all
                .iter()
                .take(bp_nums.len().saturating_sub(1))
                .map(|o| Some(o.clone().unwrap_or_default()))
                .collect();
            RVal::chr_vec(lvls)
        }
    };

    let cut_res = eval_cut_builtin(
        vm,
        "cut.default",
        vec![
            (Some("x".to_owned()), RVal::dbl_vec(x_nums)),
            (Some("breaks".to_owned()), RVal::dbl_vec(bp_nums)),
            (Some("labels".to_owned()), effective_labels),
            (
                Some("include.lowest".to_owned()),
                RVal::scalar_bool(!right_closed),
            ),
            (Some("right".to_owned()), RVal::scalar_bool(right_closed)),
        ],
        env_id,
    )?;
    Ok(cut_res.value)
}

/// Evaluates `weekdays(x, abbreviate = FALSE)`, `months(x, abbreviate = FALSE)`, or `quarters(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"weekdays"`, `"months"`, or `"quarters"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Character vector [`RVal`] preserving `names(x)`.
///
/// # Errors
/// Propagates non-temporal coercion errors.
pub fn eval_calendar_extractor(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if !has_s3_class(x, "Date") && !has_s3_class(x, "POSIXt") {
        return Err(rt_err(format!("'{name}' requires a Date or POSIXt object")).into());
    }
    let abbr = if name == "quarters" {
        false
    } else {
        Vm::arg_by_tag_or_pos(args, "abbreviate", 1)
            .map(|v| vm.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(false)
    };
    let names = x.attrs().and_then(|a| a.names.clone());
    let ct = eval_as_posix(vm, &[(None, x.clone())], false)?;
    let tz = extract_tzone_str(&ct);
    let dbls = extract_constructed_doubles(&ct);
    let mut out = Vec::with_capacity(dbls.len());
    for d in dbls {
        if let Some(bdt) = utc_seconds_to_broken_down(d, &tz).unwrap_or(None) {
            let s = match name {
                "weekdays" => {
                    let idx = usize::try_from(bdt.wday0).unwrap_or(0).min(6);
                    let tbl = if abbr { &WDAY_ABBR } else { &WDAY_FULL };
                    tbl.get(idx).copied().unwrap_or("Sunday").to_owned()
                }
                "months" => {
                    let idx = usize::try_from(bdt.mon0).unwrap_or(0).min(11);
                    let tbl = if abbr { &MON_ABBR } else { &MON_FULL };
                    tbl.get(idx).copied().unwrap_or("January").to_owned()
                }
                _ => {
                    let q = bdt.mon0.div_euclid(3).saturating_add(1);
                    format!("Q{q}")
                }
            };
            out.push(Some(s));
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

/// Evaluates `julian(x, origin = as.Date("1970-01-01"))` returning days elapsed since `origin`
/// with `"origin"` attached as an attribute (matching R 4.6).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Double vector [`RVal`] with `"origin"` attribute.
///
/// # Errors
/// Propagates temporal coercion errors.
pub fn eval_julian_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if !has_s3_class(x, "Date") && !has_s3_class(x, "POSIXt") {
        return Err(rt_err("'julian' requires a Date or POSIXt object").into());
    }
    let default_orig = build_date_rval(&[EpochDays::UNIX_EPOCH], None);
    let orig_val = Vm::arg_by_tag_or_pos(args, "origin", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned()
        .unwrap_or(default_orig);

    let x_ct = eval_as_posix(vm, &[(None, x.clone())], false)?;
    let o_ct = eval_as_posix(vm, &[(None, orig_val.clone())], false)?;
    let x_secs = extract_constructed_doubles(&x_ct);
    let o_secs = extract_constructed_doubles(&o_ct);
    let o0 = o_secs
        .first()
        .copied()
        .filter(|_| o_secs.len() == 1)
        .ok_or_else(|| rt_err("'origin' must be of length 1"))?;

    let scale = RDouble::from_f64(TimeUnit::SECONDS_PER_DAY);
    let diffs: Vec<RDouble> = x_secs
        .into_iter()
        .map(|s| s.r_sub(o0).r_div(scale))
        .collect();
    let mut custom = BTreeMap::new();
    custom.insert("origin".to_owned(), orig_val);
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(diffs),
        RAttrs {
            names: x.attrs().and_then(|a| a.names.clone()),
            custom,
            ..RAttrs::default()
        },
    ))))
}

// ============================================================================
// Section 8: `difftime`, `as.difftime`, `units`, `units<-`, and Temporal S3 Generics
// ============================================================================

/// Selects R's automatic [`TimeUnit`] for `units = "auto"` given difference magnitudes in seconds.
///
/// # Arguments
/// * `diff_secs` - Signed time differences in seconds.
///
/// # Returns
/// Automatically selected [`TimeUnit`].
#[must_use]
fn select_auto_difftime_unit(diff_secs: &[RDouble]) -> TimeUnit {
    let mut min_abs = f64::INFINITY;
    for &d in diff_secs {
        if !d.is_na_or_nan() && d.to_f64().is_finite() {
            let a = d.to_f64().abs();
            if a > 0.0 {
                min_abs = min_abs.min(a);
            }
        }
    }
    if !min_abs.is_finite() || min_abs < 60.0 {
        TimeUnit::Secs
    } else if min_abs < 3_600.0 {
        TimeUnit::Mins
    } else if min_abs < 86_400.0 {
        TimeUnit::Hours
    } else {
        TimeUnit::Days
    }
}

/// Resolves an optional `units` argument (`"auto"` -> `None`, else validated [`TimeUnit`]).
///
/// # Arguments
/// * `units_opt` - Optional `units` [`RVal`].
///
/// # Returns
/// `Ok(None)` for `"auto"` or omitted `units`, else `Ok(Some(TimeUnit))`.
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) on unrecognized unit names.
fn parse_optional_time_unit(units_opt: Option<&RVal>) -> RookResult<Option<TimeUnit>> {
    let Some(uv) = units_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) else {
        return Ok(None);
    };
    let s = to_chr_vec(uv)?
        .first()
        .cloned()
        .flatten()
        .unwrap_or_default();
    if s == "auto" {
        return Ok(None);
    }
    Ok(Some(TimeUnit::from_r_str(&s)?))
}

/// Evaluates `difftime(time1, time2, tz, units = c("auto", "secs", "mins", "hours", "days", "weeks"))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `"difftime"` [`RVal`].
///
/// # Errors
/// Propagates temporal coercion or invalid `units` errors.
pub fn eval_difftime_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let t1_raw = Vm::arg_by_tag_or_pos(args, "time1", 0)
        .ok_or_else(|| rt_err("argument \"time1\" is missing, with no default"))?;
    let t2_raw = Vm::arg_by_tag_or_pos(args, "time2", 1)
        .ok_or_else(|| rt_err("argument \"time2\" is missing, with no default"))?;
    let tz_opt = Vm::arg_by_tag_or_pos(args, "tz", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let unit_opt = parse_optional_time_unit(Vm::arg_by_tag_or_pos(args, "units", 3))?;

    let mut p1_args = vec![(Some("x".to_owned()), t1_raw.clone())];
    let mut p2_args = vec![(Some("x".to_owned()), t2_raw.clone())];
    if let Some(tz_v) = tz_opt {
        p1_args.push((Some("tz".to_owned()), tz_v.clone()));
        p2_args.push((Some("tz".to_owned()), tz_v.clone()));
    }
    let ct1 = eval_as_posix(vm, &p1_args, false)?;
    let ct2 = eval_as_posix(vm, &p2_args, false)?;
    let v1 = extract_constructed_doubles(&ct1);
    let v2 = extract_constructed_doubles(&ct2);

    let out_len = if v1.is_empty() || v2.is_empty() {
        0
    } else {
        v1.len().max(v2.len())
    };
    let mut raw_diffs = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let a = v1
            .get(i.checked_rem(v1.len().max(1)).unwrap_or(0))
            .copied()
            .unwrap_or(RDouble::NA);
        let b = v2
            .get(i.checked_rem(v2.len().max(1)).unwrap_or(0))
            .copied()
            .unwrap_or(RDouble::NA);
        raw_diffs.push(a.r_sub(b));
    }
    let unit = unit_opt.unwrap_or_else(|| select_auto_difftime_unit(&raw_diffs));
    let scale = RDouble::from_f64(unit.seconds_per_unit());
    let scaled: Vec<RDouble> = raw_diffs.into_iter().map(|d| d.r_div(scale)).collect();
    Ok(build_difftime_rval(scaled, unit, None))
}

/// Evaluates `as.difftime(tim, format = "%X", units = "auto")`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `"difftime"` [`RVal`].
///
/// # Errors
/// Propagates missing explicit `units` on numeric input or invalid `units` (`E1102`) errors.
pub fn eval_as_difftime_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let tim = Vm::arg_by_tag_or_pos(args, "tim", 0)
        .ok_or_else(|| rt_err("argument \"tim\" is missing, with no default"))?;
    let fmt_opt = Vm::arg_by_tag_or_pos(args, "format", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let fmt = fmt_opt.as_deref().unwrap_or("%X");
    let unit_opt = parse_optional_time_unit(Vm::arg_by_tag_or_pos(args, "units", 2))?;
    let names = tim.attrs().and_then(|a| a.names.clone());

    if has_s3_class(tim, "difftime") {
        let Some(new_u) = unit_opt else {
            return Ok(tim.clone());
        };
        return rescale_difftime_units(tim, new_u);
    }

    if tim.typeof_str() == "character" {
        let chrs = to_chr_vec(tim).unwrap_or_default();
        let mut diff_secs = Vec::with_capacity(chrs.len());
        for item in chrs {
            if let Some(s) = item
                && let Some((_, bdt)) = parse_strptime_one(&s, fmt, "UTC", true).unwrap_or(None)
            {
                let total_s =
                    f64::from(bdt.hour).mul_add(3_600.0, f64::from(bdt.min).mul_add(60.0, bdt.sec));
                diff_secs.push(RDouble::from_f64(total_s));
            } else {
                diff_secs.push(RDouble::NA);
            }
        }
        let unit = unit_opt.unwrap_or_else(|| select_auto_difftime_unit(&diff_secs));
        let scale = RDouble::from_f64(unit.seconds_per_unit());
        let scaled = diff_secs.into_iter().map(|d| d.r_div(scale)).collect();
        return Ok(build_difftime_rval(scaled, unit, names));
    }

    if matches!(tim.typeof_str(), "integer" | "double" | "logical") {
        let Some(explicit_u) = unit_opt else {
            return Err(rt_err("need explicit 'units' for numeric 'as.difftime'"));
        };
        let mut warns = Vec::new();
        let dbls = to_dbl_vec(tim, &mut warns)?;
        return Ok(build_difftime_rval(dbls, explicit_u, names));
    }

    Err(rt_err("'tim' is not character or numeric"))
}

/// Rescales a `"difftime"` [`RVal`] into `new_unit` (`units(x) <- value`).
///
/// # Arguments
/// * `x` - Existing `"difftime"` [`RVal`].
/// * `new_unit` - Target [`TimeUnit`].
///
/// # Returns
/// Rescaled `"difftime"` [`RVal`].
///
/// # Errors
/// Propagates non-difftime coercion errors.
pub fn rescale_difftime_units(x: &RVal, new_unit: TimeUnit) -> RookResult<RVal> {
    if !has_s3_class(x, "difftime") {
        return Err(rt_err("'units<-' only applies to \"difftime\" objects"));
    }
    let old_unit = extract_difftime_unit(x);
    let names = x.attrs().and_then(|a| a.names.clone());
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(x, &mut warns)?;
    let ratio = RDouble::from_f64(old_unit.seconds_per_unit() / new_unit.seconds_per_unit());
    let rescaled = dbls.into_iter().map(|d| d.r_mul(ratio)).collect();
    Ok(build_difftime_rval(rescaled, new_unit, names))
}

/// Recycles two [`RDouble`] slices to R's binary vector length (`0` if either is empty, else `max(a, b)`).
///
/// # Arguments
/// * `lhs` - Left slice.
/// * `rhs` - Right slice.
/// * `f` - Elementwise combiner.
///
/// # Returns
/// Combined `Vec<RDouble>`.
#[must_use]
fn zip_recycled_dbl(
    lhs: &[RDouble],
    rhs: &[RDouble],
    mut f: impl FnMut(RDouble, RDouble) -> RDouble,
) -> Vec<RDouble> {
    if lhs.is_empty() || rhs.is_empty() {
        return Vec::new();
    }
    let n = lhs.len().max(rhs.len());
    (0..n)
        .map(|i| {
            let a = lhs
                .get(i.checked_rem(lhs.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            let b = rhs
                .get(i.checked_rem(rhs.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            f(a, b)
        })
        .collect()
}

/// Evaluates an R relational comparison (`<`, `<=`, `>`, `>=`, `==`, `!=`) over two [`RDouble`] slices.
///
/// # Arguments
/// * `op` - Relational operator symbol.
/// * `lhs` - Left [`RDouble`] slice.
/// * `rhs` - Right [`RDouble`] slice.
///
/// # Returns
/// Logical [`RVal`].
#[must_use]
fn compare_recycled_dbl(op: &str, lhs: &[RDouble], rhs: &[RDouble]) -> RVal {
    if lhs.is_empty() || rhs.is_empty() {
        return RVal::lgl_vec(Vec::new());
    }
    let n = lhs.len().max(rhs.len());
    let out: Vec<RLogical> = (0..n)
        .map(|i| {
            let a = lhs
                .get(i.checked_rem(lhs.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            let b = rhs
                .get(i.checked_rem(rhs.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RDouble::NA);
            if a.is_na_or_nan() || b.is_na_or_nan() {
                return RLogical::Na;
            }
            let af = a.to_f64();
            let bf = b.to_f64();
            let res = match op {
                "<" => af < bf,
                "<=" => af <= bf,
                ">" => af > bf,
                ">=" => af >= bf,
                "==" => (af - bf).abs() <= 0.0,
                _ => (af - bf).abs() > 0.0,
            };
            RLogical::from_bool(res)
        })
        .collect();
    RVal::lgl_vec(out)
}

/// Evaluates `Ops.Date` (`+`, `-`, and `<, <=, >, >=, ==, !=`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op` - Active `.Generic` operator name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Resulting `"Date"`, `"difftime"`, or logical [`RVal`].
///
/// # Errors
/// Returns runtime error on unsupported operations such as `Date + Date` or `Date * 2`.
pub fn eval_ops_date(vm: &Vm, op: &str, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    if args.len() == 1 {
        return Err(rt_err(format!("unary '{op}' is not defined for \"Date\" objects")).into());
    }
    let e1 = args.first().map_or(&RVal::Null, |(_, v)| v);
    let e2 = args.get(1).map_or(&RVal::Null, |(_, v)| v);
    let mut warns = Vec::new();

    if matches!(op, "<" | "<=" | ">" | ">=" | "==" | "!=") {
        let d1 = eval_as_date(vm, &[(None, e1.clone())])?;
        let d2 = eval_as_date(vm, &[(None, e2.clone())])?;
        let v1 = extract_constructed_doubles(&d1);
        let v2 = extract_constructed_doubles(&d2);
        return Ok(compare_recycled_dbl(op, &v1, &v2));
    }

    let e1_is_date = has_s3_class(e1, "Date");
    let e2_is_date = has_s3_class(e2, "Date");

    match op {
        "+" => {
            if e1_is_date && e2_is_date {
                return Err(rt_err("binary '+' is not defined for \"Date\" objects").into());
            }
            let (date_arg, delta_arg) = if e1_is_date { (e1, e2) } else { (e2, e1) };
            let dv = to_dbl_vec(date_arg, &mut warns)?;
            let scale = if has_s3_class(delta_arg, "difftime") {
                extract_difftime_unit(delta_arg).seconds_per_unit() / 86_400.0
            } else {
                1.0
            };
            let kv: Vec<RDouble> = to_dbl_vec(delta_arg, &mut warns)?
                .into_iter()
                .map(|d| d.r_mul(RDouble::from_f64(scale)))
                .collect();
            let added: Vec<EpochDays> = zip_recycled_dbl(&dv, &kv, RDouble::r_add)
                .into_iter()
                .map(EpochDays::new)
                .collect();
            Ok(build_date_rval(&added, None))
        }
        "-" => {
            if e1_is_date && e2_is_date {
                let v1 = to_dbl_vec(e1, &mut warns)?;
                let v2 = to_dbl_vec(e2, &mut warns)?;
                let diffs = zip_recycled_dbl(&v1, &v2, |a, b| {
                    EpochDays::new(a).diff_days(EpochDays::new(b))
                });
                return Ok(build_difftime_rval(diffs, TimeUnit::Days, None));
            }
            if !e1_is_date {
                return Err(rt_err("can only subtract from \"Date\" objects").into());
            }
            let dv = to_dbl_vec(e1, &mut warns)?;
            let scale = if has_s3_class(e2, "difftime") {
                extract_difftime_unit(e2).seconds_per_unit() / 86_400.0
            } else {
                1.0
            };
            let kv: Vec<RDouble> = to_dbl_vec(e2, &mut warns)?
                .into_iter()
                .map(|d| d.r_mul(RDouble::from_f64(scale)))
                .collect();
            let subbed: Vec<EpochDays> = zip_recycled_dbl(&dv, &kv, RDouble::r_sub)
                .into_iter()
                .map(EpochDays::new)
                .collect();
            Ok(build_date_rval(&subbed, None))
        }
        _ => Err(rt_err(format!("'{op}' not defined for \"Date\" objects")).into()),
    }
}

/// Evaluates `Ops.POSIXt` (`+`, `-`, and `<, <=, >, >=, ==, !=` across `POSIXct` and `POSIXlt`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op` - Active `.Generic` operator name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Resulting `POSIXct`, `"difftime"`, or logical [`RVal`].
///
/// # Errors
/// Returns runtime error on unsupported operations such as `POSIXt + POSIXt` or `POSIXt * 2`.
pub fn eval_ops_posixt(vm: &Vm, op: &str, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    if args.len() == 1 {
        return Err(rt_err(format!(
            "unary '{op}' is not defined for \"POSIXt\" objects"
        ))
        .into());
    }
    let e1 = args.first().map_or(&RVal::Null, |(_, v)| v);
    let e2 = args.get(1).map_or(&RVal::Null, |(_, v)| v);
    let mut warns = Vec::new();

    if matches!(op, "<" | "<=" | ">" | ">=" | "==" | "!=") {
        let c1 = eval_as_posix(vm, &[(None, e1.clone())], false)?;
        let c2 = eval_as_posix(vm, &[(None, e2.clone())], false)?;
        let v1 = extract_constructed_doubles(&c1);
        let v2 = extract_constructed_doubles(&c2);
        return Ok(compare_recycled_dbl(op, &v1, &v2));
    }

    let e1_is_pt = has_s3_class(e1, "POSIXt");
    let e2_is_pt = has_s3_class(e2, "POSIXt");

    match op {
        "+" => {
            if e1_is_pt && e2_is_pt {
                return Err(rt_err("binary '+' is not defined for \"POSIXt\" objects").into());
            }
            let (pt_arg, delta_arg) = if e1_is_pt { (e1, e2) } else { (e2, e1) };
            let ct = eval_as_posix(vm, &[(None, pt_arg.clone())], false)?;
            let tz = extract_tzone_str(&ct);
            let pv = extract_constructed_doubles(&ct);
            let scale = if has_s3_class(delta_arg, "difftime") {
                extract_difftime_unit(delta_arg).seconds_per_unit()
            } else {
                1.0
            };
            let kv: Vec<RDouble> = to_dbl_vec(delta_arg, &mut warns)?
                .into_iter()
                .map(|d| d.r_mul(RDouble::from_f64(scale)))
                .collect();
            let added: Vec<EpochSeconds> =
                zip_recycled_dbl(&pv, &kv, |a, b| EpochSeconds::new(a).add_seconds(b).raw())
                    .into_iter()
                    .map(EpochSeconds::new)
                    .collect();
            Ok(build_posixct_rval(&added, &tz, None))
        }
        "-" => {
            if e1_is_pt && e2_is_pt {
                return eval_difftime_builtin(vm, &[(None, e1.clone()), (None, e2.clone())]);
            }
            if !e1_is_pt {
                return Err(rt_err("can only subtract from \"POSIXt\" objects").into());
            }
            let ct = eval_as_posix(vm, &[(None, e1.clone())], false)?;
            let tz = extract_tzone_str(&ct);
            let pv = extract_constructed_doubles(&ct);
            let scale = if has_s3_class(e2, "difftime") {
                extract_difftime_unit(e2).seconds_per_unit()
            } else {
                1.0
            };
            let kv: Vec<RDouble> = to_dbl_vec(e2, &mut warns)?
                .into_iter()
                .map(|d| d.r_mul(RDouble::from_f64(scale)))
                .collect();
            let subbed: Vec<EpochSeconds> = zip_recycled_dbl(&pv, &kv, RDouble::r_sub)
                .into_iter()
                .map(EpochSeconds::new)
                .collect();
            Ok(build_posixct_rval(&subbed, &tz, None))
        }
        _ => Err(rt_err(format!("'{op}' not defined for \"POSIXt\" objects")).into()),
    }
}

/// Evaluates `Ops.difftime` (unary `+`/`-`, binary `+`, `-`, `*`, `/`, and unit-normalized comparisons).
///
/// # Arguments
/// * `op` - Active `.Generic` operator name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Resulting `"difftime"`, numeric ratio, or logical [`RVal`].
///
/// # Errors
/// Returns runtime error on invalid operations such as `difftime * difftime` or `numeric / difftime`.
#[allow(clippy::too_many_lines)]
pub fn eval_ops_difftime(op: &str, args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let mut warns = Vec::new();
    if let [(_, single)] = args {
        let unit = extract_difftime_unit(single);
        let names = single.attrs().and_then(|a| a.names.clone());
        let dbls = to_dbl_vec(single, &mut warns)?;
        return match op {
            "+" => Ok(build_difftime_rval(dbls, unit, names)),
            "-" => {
                let neg = dbls.into_iter().map(|d| RDouble::ZERO.r_sub(d)).collect();
                Ok(build_difftime_rval(neg, unit, names))
            }
            _ => Err(rt_err(format!(
                "unary '{op}' not defined for \"difftime\" objects"
            ))),
        };
    }

    let e1 = args.first().map_or(&RVal::Null, |(_, v)| v);
    let e2 = args.get(1).map_or(&RVal::Null, |(_, v)| v);
    let d1_is_dt = has_s3_class(e1, "difftime");
    let d2_is_dt = has_s3_class(e2, "difftime");

    if matches!(op, "<" | "<=" | ">" | ">=" | "==" | "!=") {
        let s1 = if d1_is_dt {
            extract_difftime_unit(e1).seconds_per_unit()
        } else {
            1.0
        };
        let s2 = if d2_is_dt {
            extract_difftime_unit(e2).seconds_per_unit()
        } else {
            1.0
        };
        let v1: Vec<RDouble> = to_dbl_vec(e1, &mut warns)?
            .into_iter()
            .map(|d| d.r_mul(RDouble::from_f64(s1)))
            .collect();
        let v2: Vec<RDouble> = to_dbl_vec(e2, &mut warns)?
            .into_iter()
            .map(|d| d.r_mul(RDouble::from_f64(s2)))
            .collect();
        return Ok(compare_recycled_dbl(op, &v1, &v2));
    }

    match op {
        "+" | "-" => {
            let out_unit = if d1_is_dt {
                extract_difftime_unit(e1)
            } else {
                extract_difftime_unit(e2)
            };
            let r1 = if d1_is_dt {
                extract_difftime_unit(e1).seconds_per_unit() / out_unit.seconds_per_unit()
            } else {
                1.0
            };
            let r2 = if d2_is_dt {
                extract_difftime_unit(e2).seconds_per_unit() / out_unit.seconds_per_unit()
            } else {
                1.0
            };
            let v1: Vec<RDouble> = to_dbl_vec(e1, &mut warns)?
                .into_iter()
                .map(|d| d.r_mul(RDouble::from_f64(r1)))
                .collect();
            let v2: Vec<RDouble> = to_dbl_vec(e2, &mut warns)?
                .into_iter()
                .map(|d| d.r_mul(RDouble::from_f64(r2)))
                .collect();
            let res = if op == "+" {
                zip_recycled_dbl(&v1, &v2, RDouble::r_add)
            } else {
                zip_recycled_dbl(&v1, &v2, RDouble::r_sub)
            };
            Ok(build_difftime_rval(res, out_unit, None))
        }
        "*" => {
            if d1_is_dt && d2_is_dt {
                return Err(rt_err("'*' is not defined for two \"difftime\" objects"));
            }
            let unit = if d1_is_dt {
                extract_difftime_unit(e1)
            } else {
                extract_difftime_unit(e2)
            };
            let v1 = to_dbl_vec(e1, &mut warns)?;
            let v2 = to_dbl_vec(e2, &mut warns)?;
            let prod = zip_recycled_dbl(&v1, &v2, RDouble::r_mul);
            Ok(build_difftime_rval(prod, unit, None))
        }
        "/" => {
            if !d1_is_dt {
                return Err(rt_err(
                    "second argument of '/' cannot be a \"difftime\" object",
                ));
            }
            if d2_is_dt {
                // `difftime / difftime` in R 4.x returns a unit-normalized plain numeric ratio
                let r = extract_difftime_unit(e1).seconds_per_unit()
                    / extract_difftime_unit(e2).seconds_per_unit();
                let v1: Vec<RDouble> = to_dbl_vec(e1, &mut warns)?
                    .into_iter()
                    .map(|d| d.r_mul(RDouble::from_f64(r)))
                    .collect();
                let v2 = to_dbl_vec(e2, &mut warns)?;
                return Ok(RVal::dbl_vec(zip_recycled_dbl(&v1, &v2, RDouble::r_div)));
            }
            let unit = extract_difftime_unit(e1);
            let v1 = to_dbl_vec(e1, &mut warns)?;
            let v2 = to_dbl_vec(e2, &mut warns)?;
            let quot = zip_recycled_dbl(&v1, &v2, RDouble::r_div);
            Ok(build_difftime_rval(quot, unit, None))
        }
        _ => Err(rt_err(format!(
            "'{op}' not defined for \"difftime\" objects"
        ))),
    }
}

/// Evaluates `Math.Date` (`floor`, `ceiling`, `trunc`, `round`, `signif`) and `Math.difftime` (+ `abs`, `sign`).
///
/// # Arguments
/// * `op` - Active `.Generic` math function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `is_difftime` - `true` for `Math.difftime`, `false` for `Math.Date`.
///
/// # Returns
/// Rounded `"Date"` or transformed `"difftime"` [`RVal`].
///
/// # Errors
/// Returns runtime error for transcendental functions (`sin`, `log`, `exp`, etc.).
pub fn eval_math_temporal(
    op: &str,
    args: &[(Option<String>, RVal)],
    is_difftime: bool,
) -> RookResult<RVal> {
    let x = args.first().map_or(&RVal::Null, |(_, v)| v);
    let allowed = matches!(op, "floor" | "ceiling" | "trunc" | "round" | "signif")
        || (is_difftime && matches!(op, "abs" | "sign" | "cumsum" | "cummax" | "cummin"));
    if !allowed {
        let cls = if is_difftime { "difftime" } else { "Date" };
        return Err(rt_err(format!("'{op}' not defined for \"{cls}\" objects")));
    }
    let mut warns = Vec::new();
    let digits = if matches!(op, "round" | "signif") {
        let def = if op == "signif" { 6 } else { 0 };
        Vm::arg_by_tag_or_pos(args, "digits", 1)
            .map(|dv| to_int_vec(dv, &mut warns))
            .transpose()?
            .and_then(|iv| iv.first().and_then(|i| i.to_finite_i32()))
            .unwrap_or(def)
    } else {
        0
    };
    let dbls = to_dbl_vec(x, &mut warns)?;
    let names = x.attrs().and_then(|a| a.names.clone());

    let out: Vec<RDouble> = match op {
        "cumsum" => {
            let mut acc = 0.0_f64;
            let mut seen_na = false;
            dbls.into_iter()
                .map(|d| {
                    if seen_na || d.is_na_or_nan() {
                        seen_na = true;
                        RDouble::NA
                    } else {
                        acc += d.to_f64();
                        RDouble::from_f64(acc)
                    }
                })
                .collect()
        }
        "cummax" | "cummin" => {
            let want_max = op == "cummax";
            let mut best: Option<f64> = None;
            let mut seen_na = false;
            dbls.into_iter()
                .map(|d| {
                    if seen_na || d.is_na_or_nan() {
                        seen_na = true;
                        RDouble::NA
                    } else {
                        let cur = match best {
                            Some(b) if want_max => b.max(d.to_f64()),
                            Some(b) => b.min(d.to_f64()),
                            None => d.to_f64(),
                        };
                        best = Some(cur);
                        RDouble::from_f64(cur)
                    }
                })
                .collect()
        }
        _ => dbls
            .into_iter()
            .map(|d| {
                if d.is_na_or_nan() || !d.to_f64().is_finite() {
                    return d;
                }
                let f = d.to_f64();
                let mapped = match op {
                    "floor" => f.floor(),
                    "ceiling" => f.ceil(),
                    "trunc" => f.trunc(),
                    "round" => round_half_even(f, digits),
                    "signif" => signif_half_even(f, digits),
                    "abs" => f.abs(),
                    _ => {
                        if f > 0.0 {
                            1.0
                        } else if f < 0.0 {
                            -1.0
                        } else {
                            0.0
                        }
                    }
                };
                RDouble::from_f64(mapped)
            })
            .collect(),
    };

    if is_difftime {
        Ok(build_difftime_rval(out, extract_difftime_unit(x), names))
    } else {
        let days: Vec<EpochDays> = out.into_iter().map(EpochDays::new).collect();
        Ok(build_date_rval(&days, names))
    }
}

/// Evaluates `Summary.Date`, `Summary.POSIXct`, `Summary.POSIXlt`, and `Summary.difftime`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op` - Active `.Generic` summary function (`"min"`, `"max"`, `"range"`, `"sum"`, etc.).
/// * `cls` - Target class family (`"Date"`, `"POSIXct"`, `"POSIXlt"`, `"difftime"`).
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Summary [`RVal`] preserving temporal class.
///
/// # Errors
/// Returns runtime error on unsupported reductions (`sum` on `Date`/`POSIXt`, `prod`/`any`/`all` on all temporal types).
#[allow(clippy::too_many_lines)]
pub fn eval_summary_temporal(
    vm: &Vm,
    op: &str,
    cls: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult<RVal> {
    let allow_sum = cls == "difftime";
    if !(matches!(op, "min" | "max" | "range") || (allow_sum && op == "sum")) {
        return Err(rt_err(format!("'{op}' not defined for \"{cls}\" objects")).into());
    }

    let mut na_rm = false;
    let mut raw_items = Vec::new();
    for (t, v) in args {
        if t.as_deref() == Some("na.rm") {
            na_rm = vm.eval_scalar_cond(v)?;
        } else {
            raw_items.push(v);
        }
    }

    let first_tz = raw_items
        .first()
        .map_or_else(String::new, |v| extract_tzone_str(v));
    let first_unit = raw_items
        .first()
        .map_or(TimeUnit::Secs, |v| extract_difftime_unit(v));

    let mut warns = Vec::new();
    let mut flat = Vec::new();
    for item in raw_items {
        match cls {
            "Date" => {
                let d = eval_as_date(vm, &[(None, item.clone())])?;
                flat.extend(extract_constructed_doubles(&d));
            }
            "POSIXct" | "POSIXlt" => {
                let c = eval_as_posix(vm, &[(None, item.clone())], false)?;
                flat.extend(extract_constructed_doubles(&c));
            }
            _ => {
                let ratio = if has_s3_class(item, "difftime") {
                    extract_difftime_unit(item).seconds_per_unit() / first_unit.seconds_per_unit()
                } else {
                    1.0
                };
                for d in to_dbl_vec(item, &mut warns)? {
                    flat.push(d.r_mul(RDouble::from_f64(ratio)));
                }
            }
        }
    }

    let mut any_na = false;
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    let mut sum_v = 0.0_f64;
    let mut count = 0_usize;
    for d in flat {
        if d.is_na_or_nan() {
            if !na_rm {
                any_na = true;
                break;
            }
        } else {
            min_v = min_v.min(d.to_f64());
            max_v = max_v.max(d.to_f64());
            sum_v += d.to_f64();
            count = count.saturating_add(1);
        }
    }

    let scalars: Vec<RDouble> = if any_na {
        if op == "range" {
            vec![RDouble::NA, RDouble::NA]
        } else {
            vec![RDouble::NA]
        }
    } else if op == "sum" {
        vec![RDouble::from_f64(sum_v)]
    } else if count == 0 {
        match op {
            "min" => vec![RDouble::POS_INF],
            "max" => vec![RDouble::NEG_INF],
            _ => vec![RDouble::POS_INF, RDouble::NEG_INF],
        }
    } else {
        match op {
            "min" => vec![RDouble::from_f64(min_v)],
            "max" => vec![RDouble::from_f64(max_v)],
            _ => vec![RDouble::from_f64(min_v), RDouble::from_f64(max_v)],
        }
    };

    match cls {
        "Date" => {
            let days: Vec<EpochDays> = scalars.into_iter().map(EpochDays::new).collect();
            Ok(build_date_rval(&days, None))
        }
        "POSIXlt" => {
            let secs: Vec<EpochSeconds> = scalars.into_iter().map(EpochSeconds::new).collect();
            let mut bdts = Vec::with_capacity(secs.len());
            for es in secs {
                bdts.push(utc_seconds_to_broken_down(es.raw(), &first_tz).unwrap_or(None));
            }
            Ok(build_posixlt_rval(&bdts, &first_tz, None))
        }
        "POSIXct" => {
            let secs: Vec<EpochSeconds> = scalars.into_iter().map(EpochSeconds::new).collect();
            Ok(build_posixct_rval(&secs, &first_tz, None))
        }
        _ => Ok(build_difftime_rval(scalars, first_unit, None)),
    }
}

/// Evaluates `c.Date`, `c.POSIXct`, `c.POSIXlt`, and `c.difftime`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cls` - `"Date"`, `"POSIXct"`, `"POSIXlt"`, or `"difftime"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Concatenated temporal vector [`RVal`].
///
/// # Errors
/// Propagates element coercion errors.
pub fn eval_combine_temporal(
    vm: &Vm,
    cls: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult<RVal> {
    let first_tz = args
        .first()
        .map_or_else(String::new, |(_, v)| extract_tzone_str(v));
    let first_unit = args
        .first()
        .map_or(TimeUnit::Secs, |(_, v)| extract_difftime_unit(v));
    let mut warns = Vec::new();
    let mut vals = Vec::new();
    let mut out_names = Vec::new();
    let mut any_named = false;

    for (tag, v) in args {
        if matches!(v, RVal::Null) {
            continue;
        }
        let (coerced_dbls, in_nms) = match cls {
            "Date" => {
                let d = eval_as_date(vm, &[(None, v.clone())])?;
                let nms = d.attrs().and_then(|a| a.names.clone());
                (extract_constructed_doubles(&d), nms)
            }
            "POSIXct" | "POSIXlt" => {
                let c = eval_as_posix(vm, &[(None, v.clone())], false)?;
                let nms = c.attrs().and_then(|a| a.names.clone());
                (extract_constructed_doubles(&c), nms)
            }
            _ => {
                let ratio = if has_s3_class(v, "difftime") {
                    extract_difftime_unit(v).seconds_per_unit() / first_unit.seconds_per_unit()
                } else {
                    1.0
                };
                let ds = to_dbl_vec(v, &mut warns)?
                    .into_iter()
                    .map(|d| d.r_mul(RDouble::from_f64(ratio)))
                    .collect();
                (ds, v.attrs().and_then(|a| a.names.clone()))
            }
        };
        for idx in 0..coerced_dbls.len() {
            let inner = in_nms
                .as_ref()
                .and_then(|n| n.get(idx))
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty());
            let nm = match (tag.as_deref().filter(|s| !s.is_empty()), inner) {
                (Some(outer), Some(in_s)) => {
                    any_named = true;
                    Some(format!("{outer}.{in_s}"))
                }
                (Some(outer), None) => {
                    any_named = true;
                    if coerced_dbls.len() > 1 {
                        Some(format!("{outer}{}", idx.saturating_add(1)))
                    } else {
                        Some(outer.to_owned())
                    }
                }
                (None, Some(in_s)) => {
                    any_named = true;
                    Some(in_s)
                }
                (None, None) => None,
            };
            out_names.push(nm);
        }
        vals.extend(coerced_dbls);
    }

    let names = any_named.then_some(out_names);
    match cls {
        "Date" => {
            let days: Vec<EpochDays> = vals.into_iter().map(EpochDays::new).collect();
            Ok(build_date_rval(&days, names))
        }
        "POSIXlt" => {
            let mut bdts = Vec::with_capacity(vals.len());
            for d in vals {
                bdts.push(utc_seconds_to_broken_down(d, &first_tz).unwrap_or(None));
            }
            Ok(build_posixlt_rval(&bdts, &first_tz, names))
        }
        "POSIXct" => {
            let secs: Vec<EpochSeconds> = vals.into_iter().map(EpochSeconds::new).collect();
            Ok(build_posixct_rval(&secs, &first_tz, names))
        }
        _ => Ok(build_difftime_rval(vals, first_unit, names)),
    }
}

/// Evaluates `mean.Date`, `mean.POSIXct`, `mean.POSIXlt`, and `mean.difftime`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cls` - `"Date"`, `"POSIXct"`, `"POSIXlt"`, or `"difftime"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Scalar temporal mean [`RVal`].
///
/// # Errors
/// Propagates `na.rm` condition or coercion errors.
pub fn eval_mean_temporal(vm: &Vm, cls: &str, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let na_rm = Vm::arg_by_tag_or_pos(args, "na.rm", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let tz = extract_tzone_str(x);
    let unit = extract_difftime_unit(x);

    let mut warns = Vec::new();
    let dbls = if cls == "POSIXlt" {
        let (secs, _, _) = posixlt_to_epoch_seconds(x)?;
        secs.into_iter().map(EpochSeconds::raw).collect()
    } else {
        to_dbl_vec(x, &mut warns)?
    };

    let mut sum = 0.0_f64;
    let mut cnt = 0_usize;
    let mut hit_na = false;
    for d in dbls {
        if d.is_na_or_nan() {
            if !na_rm {
                hit_na = true;
                break;
            }
        } else {
            sum += d.to_f64();
            cnt = cnt.saturating_add(1);
        }
    }
    let avg = if hit_na {
        RDouble::NA
    } else if cnt == 0 {
        RDouble::NAN
    } else {
        let cf = rook_rt::seq::i64_to_f64_approx(i64::try_from(cnt).unwrap_or(1));
        RDouble::from_f64(sum / cf)
    };

    match cls {
        "Date" => Ok(build_date_rval(&[EpochDays::new(avg)], None)),
        "POSIXct" => Ok(build_posixct_rval(&[EpochSeconds::new(avg)], &tz, None)),
        "POSIXlt" => {
            let bdt = utc_seconds_to_broken_down(avg, &tz)?;
            Ok(build_posixlt_rval(&[bdt], &tz, None))
        }
        _ => Ok(build_difftime_rval(vec![avg], unit, None)),
    }
}

/// Wraps a temporal column (`Date`, `POSIXct`, `POSIXlt`, `difftime`) into a 1-column `data.frame`
/// for `as.data.frame.<cls>`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// 1-column `data.frame` [`RVal`].
///
/// # Errors
/// Propagates `row.names` validation errors.
fn eval_as_data_frame_temporal(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
    let nrows = if has_s3_class(x, "POSIXlt") {
        posixlt_obs_len(x)
    } else {
        usize::try_from(x.r_len_u64()).unwrap_or(0)
    };
    let rc = RowCount::new(nrows);
    let rn = if let Some(rn_v) = Vm::arg_by_tag_or_pos(args, "row.names", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        RowNamesStorage::parse_validated(rn_v, rc)?
    } else {
        RowNamesStorage::CompactAuto(rc)
    };
    let nm_opt = Vm::arg_by_tag_or_pos(args, "nm", usize::MAX)
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten());
    let nm = nm_opt.as_deref().unwrap_or("x").to_owned();
    Ok(build_data_frame_rval(vec![x.clone()], vec![nm], &rn, None))
}

// ============================================================================
// Section 9: `Vm` Temporal Dispatch & `system.time` NSE Special Form
// ============================================================================

impl Vm {
    /// Replaces the session's active [`ClockPort`] (used by tests to inject [`FixedClockAdapter`]).
    ///
    /// # Arguments
    /// * `clock` - Boxed [`ClockPort`] implementation.
    pub fn set_clock(&mut self, clock: Box<dyn ClockPort>) {
        self.clock = clock;
    }

    /// Evaluates `system.time(expr, gcFirst = TRUE)` without pre-evaluating `expr` before timer start.
    ///
    /// # Arguments
    /// * `raw_args` - Unevaluated `(optional_tag, expr_rval)` call arguments.
    /// * `env_id` - Caller lexical environment id.
    ///
    /// # Returns
    /// `"proc_time"` [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates `gcFirst` or `expr` evaluation errors.
    pub fn eval_system_time_special(
        &mut self,
        raw_args: &[(Option<String>, RVal)],
        env_id: u32,
    ) -> FlowResult {
        let expr = Self::arg_by_tag_or_pos(raw_args, "expr", 0)
            .cloned()
            .unwrap_or(RVal::Null);
        let gc_first = if let Some(gc_expr) = Self::arg_by_tag_or_pos(raw_args, "gcFirst", 1) {
            let gv = self.eval_expr(gc_expr, env_id)?.value;
            self.eval_scalar_cond(&gv)?
        } else {
            true
        };
        if gc_first {
            self.collect_garbage(&[&expr]);
        }
        let t0 = self.clock.now();
        let _ = self.eval_expr(&expr, env_id)?;
        let t1 = self.clock.now();
        let pt = build_proc_time_rval(
            (t1.user_cpu_secs - t0.user_cpu_secs).max(0.0),
            (t1.sys_cpu_secs - t0.sys_cpu_secs).max(0.0),
            (t1.elapsed_secs - t0.elapsed_secs).max(0.0),
        );
        Ok(EvalOutput::vis(pt))
    }

    /// Dispatches all Phase 3.3 temporal, calendar, `POSIXct`/`POSIXlt`, `difftime`, and clock builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin or S3 method name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates [`RookError::TemporalParseInvalid`] (`E1102`) or runtime validation errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_temporal_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let active_op = self
            .builtin_s3_generic_stack
            .last()
            .cloned()
            .unwrap_or_default();

        match name {
            "Sys.Date" => {
                let snap = self.clock.now();
                let days = (snap.wall_epoch_seconds / 86_400.0).floor();
                Ok(EvalOutput::vis(build_date_rval(
                    &[EpochDays::new(RDouble::from_f64(days))],
                    None,
                )))
            }
            "Sys.time" => {
                let snap = self.clock.now();
                Ok(EvalOutput::vis(build_posixct_rval(
                    &[EpochSeconds::new(RDouble::from_f64(
                        snap.wall_epoch_seconds,
                    ))],
                    "",
                    None,
                )))
            }
            "Sys.timezone" => Ok(EvalOutput::vis(RVal::scalar_str("UTC"))),
            "proc.time" => {
                let snap = self.clock.now();
                Ok(EvalOutput::vis(build_proc_time_rval(
                    snap.user_cpu_secs,
                    snap.sys_cpu_secs,
                    snap.elapsed_secs,
                )))
            }
            "print.proc_time" => Ok(eval_print_proc_time(self, &args)),
            "system.time" => {
                // Fallback when invoked via `do.call(system.time, ...)` with pre-evaluated args
                let t0 = self.clock.now();
                let t1 = self.clock.now();
                Ok(EvalOutput::vis(build_proc_time_rval(
                    (t1.user_cpu_secs - t0.user_cpu_secs).max(0.0),
                    (t1.sys_cpu_secs - t0.sys_cpu_secs).max(0.0),
                    (t1.elapsed_secs - t0.elapsed_secs).max(0.0),
                )))
            }

            "as.Date" | "as.Date.default" | "as.Date.character" | "as.Date.numeric"
            | "as.Date.POSIXct" | "as.Date.POSIXlt" | "as.Date.Date" => {
                if name == "as.Date"
                    && let Some(first) = Self::arg_by_tag_or_pos(&args, "x", 0)
                    && first.is_object()
                    && let Some((mname, mfn, rem)) =
                        self.find_s3_op_or_group("as.Date", None, first, env_id)
                {
                    let ctx = crate::vm::S3ActiveContext {
                        generic: "as.Date".to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: args,
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                Ok(EvalOutput::vis(eval_as_date(self, &args)?))
            }
            "format.Date" | "as.character.Date" => {
                Ok(EvalOutput::vis(eval_strftime_or_format(self, &args, true)?))
            }
            "print.Date" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if x.r_len_u64() == 0 {
                    self.emit_stdout_str("Date of length 0\n");
                } else {
                    let formatted = eval_strftime_or_format(self, &[(None, x.clone())], true)?;
                    let s = format_rval_for_print(&formatted);
                    self.emit_stdout_str(&format!("{s}\n"));
                }
                Ok(EvalOutput::invis(x))
            }
            "seq.Date" => Ok(EvalOutput::vis(eval_seq_date(self, &args, env_id)?)),
            "cut.Date" => Ok(EvalOutput::vis(eval_cut_temporal(
                self, &args, false, env_id,
            )?)),
            "weekdays" | "months" | "quarters" => {
                Ok(EvalOutput::vis(eval_calendar_extractor(self, name, &args)?))
            }
            "julian" => Ok(EvalOutput::vis(eval_julian_builtin(self, &args)?)),

            "as.POSIXct"
            | "as.POSIXct.default"
            | "as.POSIXct.POSIXlt"
            | "as.POSIXct.Date"
            | "as.POSIXct.numeric"
            | "as.POSIXct.character" => {
                if name == "as.POSIXct"
                    && let Some(first) = Self::arg_by_tag_or_pos(&args, "x", 0)
                    && first.is_object()
                    && let Some((mname, mfn, rem)) =
                        self.find_s3_op_or_group("as.POSIXct", None, first, env_id)
                {
                    let ctx = crate::vm::S3ActiveContext {
                        generic: "as.POSIXct".to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: args,
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                Ok(EvalOutput::vis(eval_as_posix(self, &args, false)?))
            }
            "as.POSIXlt"
            | "as.POSIXlt.default"
            | "as.POSIXlt.POSIXct"
            | "as.POSIXlt.Date"
            | "as.POSIXlt.numeric"
            | "as.POSIXlt.character" => {
                if name == "as.POSIXlt"
                    && let Some(first) = Self::arg_by_tag_or_pos(&args, "x", 0)
                    && first.is_object()
                    && let Some((mname, mfn, rem)) =
                        self.find_s3_op_or_group("as.POSIXlt", None, first, env_id)
                {
                    let ctx = crate::vm::S3ActiveContext {
                        generic: "as.POSIXlt".to_owned(),
                        method_name: mname,
                        remaining_classes: rem,
                        forwarded_args: args,
                        search_env: env_id,
                    };
                    return self.invoke_s3_method_with_ctx(mfn, ctx);
                }
                Ok(EvalOutput::vis(eval_as_posix(self, &args, true)?))
            }
            "strptime" => Ok(EvalOutput::vis(eval_strptime_builtin(&args)?)),
            "strftime" | "format.POSIXct" | "format.POSIXlt" | "as.character.POSIXt" => Ok(
                EvalOutput::vis(eval_strftime_or_format(self, &args, false)?),
            ),
            "print.POSIXct" | "print.POSIXlt" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let n = if has_s3_class(&x, "POSIXlt") {
                    posixlt_obs_len(&x)
                } else {
                    usize::try_from(x.r_len_u64()).unwrap_or(0)
                };
                if n == 0 {
                    let cls_lbl = if has_s3_class(&x, "POSIXlt") {
                        "POSIXlt"
                    } else {
                        "POSIXct"
                    };
                    self.emit_stdout_str(&format!("{cls_lbl} of length 0\n"));
                } else {
                    let formatted = eval_strftime_or_format(
                        self,
                        &[
                            (Some("x".to_owned()), x.clone()),
                            (Some("usetz".to_owned()), RVal::scalar_bool(true)),
                        ],
                        false,
                    )?;
                    let s = format_rval_for_print(&formatted);
                    self.emit_stdout_str(&format!("{s}\n"));
                }
                Ok(EvalOutput::invis(x))
            }
            "seq.POSIXt" => Ok(EvalOutput::vis(eval_seq_posixt(self, &args, env_id)?)),
            "cut.POSIXt" => Ok(EvalOutput::vis(eval_cut_temporal(
                self, &args, true, env_id,
            )?)),

            "difftime" => Ok(EvalOutput::vis(eval_difftime_builtin(self, &args)?)),
            "as.difftime" => Ok(EvalOutput::vis(eval_as_difftime_builtin(&args)?)),
            "units" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                if !has_s3_class(x, "difftime") {
                    return Err(rt_err("'units' is only supported on \"difftime\" objects").into());
                }
                Ok(EvalOutput::vis(RVal::scalar_str(
                    extract_difftime_unit(x).as_r_str(),
                )))
            }
            "units<-" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0)
                    .ok_or_else(|| rt_err("argument \"x\" is missing"))?;
                let val = args
                    .get(1)
                    .map(|(_, v)| v)
                    .ok_or_else(|| rt_err("argument \"value\" is missing"))?;
                let u_str = to_chr_vec(val)?
                    .first()
                    .cloned()
                    .flatten()
                    .unwrap_or_default();
                let new_u = TimeUnit::from_r_str(&u_str)?;
                Ok(EvalOutput::invis(rescale_difftime_units(x, new_u)?))
            }
            "format.difftime" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let unit = extract_difftime_unit(x);
                let names = x.attrs().and_then(|a| a.names.clone());
                let chrs: Vec<Option<String>> = to_chr_vec(x)?
                    .into_iter()
                    .map(|o| {
                        let s = o.as_deref().unwrap_or("NA");
                        Some(format!("{s} {}", unit.as_r_str()))
                    })
                    .collect();
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Character(chrs),
                    RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                )))))
            }
            "print.difftime" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                let unit = extract_difftime_unit(&x).as_r_str();
                let len = x.r_len_u64();
                if len == 0 {
                    let _ = writeln!(self.stdout, "Time differences in {unit}\nnumeric(0)");
                } else if len == 1 {
                    let val_opt = to_chr_vec(&x)
                        .unwrap_or_default()
                        .first()
                        .cloned()
                        .flatten();
                    let val_s = val_opt.as_deref().unwrap_or("NA");
                    let _ = writeln!(self.stdout, "Time difference of {val_s} {unit}");
                } else {
                    let mut plain = x.clone();
                    let mut dummy = 0_u64;
                    let _ = plain.attrs_mut(&mut dummy).map(|at| {
                        at.class = None;
                        at.custom.remove("units");
                    });
                    let _ = writeln!(
                        self.stdout,
                        "Time differences in {unit}\n{}",
                        format_rval_for_print(&plain)
                    );
                }
                Ok(EvalOutput::invis(x))
            }
            "as.double.POSIXlt" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let (secs, _, _) = posixlt_to_epoch_seconds(x)?;
                let raw: Vec<RDouble> = secs.into_iter().map(EpochSeconds::raw).collect();
                Ok(EvalOutput::vis(RVal::dbl_vec(raw)))
            }
            "as.double.difftime" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let rescaled = if let Some(new_u) =
                    parse_optional_time_unit(Self::arg_by_tag_or_pos(&args, "units", 1))?
                {
                    rescale_difftime_units(x, new_u)?
                } else {
                    x.clone()
                };
                let mut warns = Vec::new();
                Ok(EvalOutput::vis(RVal::dbl_vec(to_dbl_vec(
                    &rescaled, &mut warns,
                )?)))
            }
            "as.data.frame.Date"
            | "as.data.frame.POSIXct"
            | "as.data.frame.POSIXlt"
            | "as.data.frame.difftime" => Ok(EvalOutput::vis(eval_as_data_frame_temporal(&args)?)),

            "length.POSIXlt" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let n = i32::try_from(posixlt_obs_len(x)).unwrap_or(0);
                Ok(EvalOutput::vis(RVal::scalar_int(RInteger::from_raw_abi(n))))
            }
            "is.na.POSIXlt" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let (secs, _, names) = posixlt_to_epoch_seconds(x)?;
                let lgls: Vec<RLogical> = secs
                    .into_iter()
                    .map(|s| RLogical::from_bool(s.raw().is_na_or_nan()))
                    .collect();
                Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Logical(lgls),
                    RAttrs {
                        names,
                        ..RAttrs::default()
                    },
                )))))
            }
            "[.Date" | "[.POSIXct" | "[.difftime" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let subs: Vec<RVal> = args
                    .iter()
                    .skip(1)
                    .filter(|(t, _)| t.as_deref() != Some("drop"))
                    .map(|(_, v)| v.clone())
                    .collect();
                let mut warns = Vec::new();
                let mut sliced = eval_subset_single(x, &subs, true, &mut warns)?;
                let mut dummy = 0_u64;
                let orig_cls = x.attrs().and_then(|a| a.class.clone());
                let orig_custom = x.attrs().map_or_default(|a| a.custom.clone());
                let _ = sliced.attrs_mut(&mut dummy).map(|at| {
                    at.class = orig_cls;
                    at.custom = orig_custom;
                });
                Ok(EvalOutput::vis(sliced))
            }
            "[[.Date" | "[[.POSIXct" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let idx = args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let mut warns = Vec::new();
                let mut elem = eval_subset_double(x, core::slice::from_ref(idx), true, &mut warns)?;
                let mut dummy = 0_u64;
                let orig_cls = x.attrs().and_then(|a| a.class.clone());
                let orig_custom = x.attrs().map_or_default(|a| a.custom.clone());
                let _ = elem.attrs_mut(&mut dummy).map(|at| {
                    at.class = orig_cls;
                    at.custom = orig_custom;
                });
                Ok(EvalOutput::vis(elem))
            }
            "[.POSIXlt" | "[[.POSIXlt" => {
                let x = args.first().map_or(&RVal::Null, |(_, v)| v);
                let idx = args.get(1).map_or(&RVal::MissingArg, |(_, v)| v);
                let (secs, tz, nms) = posixlt_to_epoch_seconds(x)?;
                let ct = build_posixct_rval(&secs, &tz, nms);
                let mut warns = Vec::new();
                let sliced_ct = if name == "[[.POSIXlt" {
                    eval_subset_double(&ct, core::slice::from_ref(idx), true, &mut warns)?
                } else {
                    eval_subset_single(&ct, core::slice::from_ref(idx), true, &mut warns)?
                };
                let sliced_nms = sliced_ct.attrs().and_then(|a| a.names.clone());
                let sliced_dbls = extract_constructed_doubles(&sliced_ct);
                let mut bdts = Vec::with_capacity(sliced_dbls.len());
                for d in sliced_dbls {
                    bdts.push(utc_seconds_to_broken_down(d, &tz).unwrap_or(None));
                }
                Ok(EvalOutput::vis(build_posixlt_rval(&bdts, &tz, sliced_nms)))
            }

            "Ops.Date" => Ok(EvalOutput::vis(eval_ops_date(self, &active_op, &args)?)),
            "Ops.POSIXt" => Ok(EvalOutput::vis(eval_ops_posixt(self, &active_op, &args)?)),
            "Ops.difftime" => Ok(EvalOutput::vis(eval_ops_difftime(&active_op, &args)?)),
            "Math.Date" => Ok(EvalOutput::vis(eval_math_temporal(
                &active_op, &args, false,
            )?)),
            "Math.difftime" => Ok(EvalOutput::vis(eval_math_temporal(
                &active_op, &args, true,
            )?)),
            "Summary.Date" => Ok(EvalOutput::vis(eval_summary_temporal(
                self, &active_op, "Date", &args,
            )?)),
            "Summary.POSIXct" => Ok(EvalOutput::vis(eval_summary_temporal(
                self, &active_op, "POSIXct", &args,
            )?)),
            "Summary.POSIXlt" => Ok(EvalOutput::vis(eval_summary_temporal(
                self, &active_op, "POSIXlt", &args,
            )?)),
            "Summary.difftime" => Ok(EvalOutput::vis(eval_summary_temporal(
                self, &active_op, "difftime", &args,
            )?)),
            "c.Date" => Ok(EvalOutput::vis(eval_combine_temporal(self, "Date", &args)?)),
            "c.POSIXct" => Ok(EvalOutput::vis(eval_combine_temporal(
                self, "POSIXct", &args,
            )?)),
            "c.POSIXlt" => Ok(EvalOutput::vis(eval_combine_temporal(
                self, "POSIXlt", &args,
            )?)),
            "c.difftime" => Ok(EvalOutput::vis(eval_combine_temporal(
                self, "difftime", &args,
            )?)),
            "mean.Date" => Ok(EvalOutput::vis(eval_mean_temporal(self, "Date", &args)?)),
            "mean.POSIXct" => Ok(EvalOutput::vis(eval_mean_temporal(self, "POSIXct", &args)?)),
            "mean.POSIXlt" => Ok(EvalOutput::vis(eval_mean_temporal(self, "POSIXlt", &args)?)),
            _ => {
                // `"mean.difftime"`
                Ok(EvalOutput::vis(eval_mean_temporal(
                    self, "difftime", &args,
                )?))
            }
        }
    }
}
