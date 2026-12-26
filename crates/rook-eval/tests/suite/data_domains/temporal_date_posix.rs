// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and integration tests for `rook-eval::temporal` proleptic Gregorian arithmetic,
//! [`ClockPort`], `Date`, `POSIXct`, `POSIXlt`, `strptime`/`strftime`, and IANA DST rules.

use super::{assert_checks, expect_all_err_substr, expect_errs};
use rook_core::{FileId, RDouble};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::temporal::{
    BrokenDownTime, CivilDate, ClockPort, ClockSnapshot, FixedClockAdapter, LocalCivilFields,
    SystemClockAdapter, civil_from_days, days_from_civil, days_in_month, f64_floor_to_i64,
    format_date_vec_default, format_posixt_vec_default, format_strftime_one, is_leap_year,
    local_fields_to_utc_seconds, parse_strptime_one, posixlt_obs_len, posixlt_to_epoch_seconds,
    resolve_tz_offset, utc_seconds_to_broken_down, validate_civil_date,
};
use rook_eval::value::RVal;

/// Verifies direct Rust Howard-Hinnant proleptic Gregorian roundtrips and helper boundary guards.
///
/// # Returns
/// `Ok(())` when all BCE, leap-year, and Y2038+ calendar invariants hold.
///
/// # Errors
/// Returns an error if any calendar roundtrip or validator check fails.
fn verify_proleptic_gregorian_invariants() -> RookResult<()> {
    for (y, m, d, expected_days) in [
        (1970_i64, 1_u32, 1_u32, 0_i64),
        (1969, 12, 31, -1),
        (2000, 2, 29, 11_016),
        (1900, 3, 1, -25_508),
        (2038, 1, 20, 24_856),
        (2400, 2, 29, 157_113),
        (0, 1, 1, -719_528),
        (-500, 3, 15, -902_076),
    ] {
        let z = days_from_civil(y, m, d);
        ensure(
            z == expected_days,
            &format!("days_from_civil({y}, {m}, {d}) = {z} != {expected_days}"),
        )?;
        ensure(
            civil_from_days(z)
                == CivilDate {
                    year: y,
                    month: m,
                    day: d,
                },
            "civil_from_days roundtrip mismatch",
        )?;
    }
    ensure(
        is_leap_year(2000)
            && is_leap_year(2024)
            && !is_leap_year(1900)
            && !is_leap_year(2026)
            && days_in_month(2024, 2) == 29
            && days_in_month(2026, 2) == 28
            && days_in_month(2026, 4) == 30
            && days_in_month(2026, 12) == 31
            && days_in_month(2026, 0) == 0
            && days_in_month(2026, 13) == 0
            && validate_civil_date(2026, 2, 29).is_none()
            && validate_civil_date(2026, 0, 1).is_none()
            && validate_civil_date(2026, 1, 0).is_none()
            && validate_civil_date(2024, 2, 29).is_some()
            && f64_floor_to_i64(f64::NAN).is_none()
            && format_date_vec_default(&RVal::Null).is_none()
            && format_posixt_vec_default(&RVal::Null).is_none()
            && posixlt_obs_len(&RVal::Null) == 0,
        "calendar helper edge checks failed",
    )
}

/// Verifies Howard-Hinnant proleptic Gregorian roundtrips and [`ClockPort`] (`Sys.Date`, `Sys.time`, `proc.time`, `system.time`).
///
/// # Returns
/// `Ok(())` when all calendar and clock assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn howard_hinnant_proleptic_gregorian_and_clock_port_cover_all_branches() -> RookResult<()> {
    verify_proleptic_gregorian_invariants()?;
    let sys_clock = SystemClockAdapter::default();
    let host_snap = sys_clock.now();
    ensure(
        host_snap.wall_epoch_seconds > 1_700_000_000.0 && host_snap.elapsed_secs >= 0.0,
        "SystemClockAdapter returned invalid wall/elapsed snapshot",
    )?;

    let mut s = RSession::default();
    let fixed = FixedClockAdapter::new(
        ClockSnapshot {
            wall_epoch_seconds: 1_797_206_400.25,
            user_cpu_secs: 1.0,
            sys_cpu_secs: 0.25,
            elapsed_secs: 2.0,
        },
        0.5,
    );
    s.vm.set_clock(Box::new(fixed));
    let out = s.eval_source(
        FileId::MIN,
        r#"
        d_now <- Sys.Date()
        t_now <- Sys.time()
        tz_now <- Sys.timezone()
        p_now <- proc.time()
        print(p_now)
        st1 <- system.time({ x_tmp <- sum(1:10) })
        st2 <- system.time({ y_tmp <- 42L }, gcFirst = FALSE)
        st_dc <- do.call(system.time, list(1L))
        st_sh <- local({
            system.time <- function(e) 999L
            system.time(stop("not_evaluated_if_lazy"))
        })
        identical(format(d_now), "2026-12-14") &&
            inherits(t_now, "POSIXct") && identical(tz_now, "UTC") &&
            inherits(p_now, "proc_time") && length(p_now) == 5L &&
            st1[["elapsed"]] == 0.5 && st2[["user.self"]] == 0.5 &&
            st_dc[["elapsed"]] == 0.5 && identical(st_sh, 999L)
        "#,
    )?;
    let stdout = s.take_stdout();
    ensure(
        out.value == RVal::scalar_bool(true) && stdout.contains("elapsed"),
        "ClockPort / system.time checks failed",
    )
}

/// Verifies `as.Date.*` coercions, timezone rollovers, `format.Date`, and `print.Date`.
///
/// # Returns
/// `Ok(())` when all `Date` coercion and print assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_date_coercions_and_print() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        d_iso <- as.Date(c("2026-03-15", "2026-03-16", NA))
        d_slash <- as.Date(c("2026/04/01", "2026/04/02"))
        d_fmt <- as.Date(c("15-03-2026", "bad"), format = "%d-%m-%Y")
        d_try <- as.Date("15.03.2026", tryFormats = c("%Y-%m-%d", "%d.%m.%Y"))
        d_opt <- as.Date("unparseable", optional = TRUE)
        d_all_na_chr <- as.Date(c(NA_character_, NA_character_))
        d_lgl_na <- as.Date(c(NA, NA))
        d_null <- as.Date(NULL)
        d_num_def <- as.Date(c(0, 1, NA_real_))
        d_num_orig_chr <- as.Date(10, origin = "2026-01-01")
        d_num_orig_dt <- as.Date(5, origin = as.Date("2026-01-01"))
        d_fac <- as.Date(factor("2026-05-20"))
        d_id <- as.Date(d_fac)
        d_bce <- as.Date(-719893, origin = "1970-01-01")

        ct_late_utc <- as.POSIXct("2026-01-01 20:00:00", tz = "UTC")
        d_from_ct_utc <- as.Date(ct_late_utc)
        d_from_ct_akl <- as.Date(ct_late_utc, tz = "Pacific/Auckland")
        lt_akl <- as.POSIXlt(ct_late_utc, tz = "Pacific/Auckland")
        d_from_lt <- as.Date(lt_akl)

        `as.Date.my_custom_d` <- function(x, ...) as.Date("2026-07-04")
        d_custom <- as.Date(structure(1L, class = "my_custom_d"))
        print(d_null)
        print(d_slash)

        list(
            iso = identical(format(d_iso), c("2026-03-15", "2026-03-16", NA)),
            slash = identical(as.character(d_slash), c("2026-04-01", "2026-04-02")),
            fmt = identical(format(d_fmt), c("2026-03-15", NA)),
            try_ok = identical(format(d_try), "2026-03-15"),
            opt_ok = is.na(d_opt) && length(d_all_na_chr) == 2L && all(is.na(d_lgl_na)) && length(d_null) == 0L,
            num_ok = identical(format(d_num_def), c("1970-01-01", "1970-01-02", NA)) &&
                identical(format(d_num_orig_chr), "2026-01-11") &&
                identical(format(d_num_orig_dt), "2026-01-06"),
            fac_id = identical(d_fac, d_id) && identical(format(d_bce), "-0001-01-01"),
            tz_roll = identical(format(d_from_ct_utc), "2026-01-01") &&
                identical(format(d_from_ct_akl), "2026-01-02") &&
                identical(format(d_from_lt), "2026-01-02") &&
                identical(format(d_custom), "2026-07-04")
        )
        "#,
    )?;
    ensure(
        stdout.contains("Date of length 0") && stdout.contains("2026-04-01"),
        "print.Date stdout check failed",
    )
}

/// Verifies `seq.Date`, `cut.Date`, and `weekdays`/`months`/`quarters`/`julian`.
///
/// # Returns
/// `Ok(())` when all `Date` sequence, binning, and calendar-extractor assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_date_seq_cut_and_extractors() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        sq_zero <- seq(as.Date("2026-01-01"), length.out = 0L)
        sq_one <- seq(as.Date("2026-01-01"), length.out = 1L)
        sq_days <- seq(as.Date("2026-01-01"), as.Date("2026-01-04"), by = 1)
        sq_dt <- seq(as.Date("2026-01-01"), by = as.difftime(48, units = "hours"), length.out = 3L)
        sq_wk <- seq(as.Date("2026-01-01"), by = "2 weeks", length.out = 3L)
        sq_mon <- seq(as.Date("2026-01-31"), by = "month", length.out = 3L)
        sq_qtr <- seq(as.Date("2026-01-01"), by = "quarter", along.with = 1:4)
        sq_yr_rev <- seq(as.Date("2026-01-01"), as.Date("2024-01-01"), by = "-1 year")
        sq_interp <- seq(as.Date("2026-01-01"), as.Date("2026-01-11"), length.out = 3L)
        sq_same <- seq(as.Date("2026-01-01"), as.Date("2026-01-01"), by = 0)

        sample_d <- as.Date(c("2026-01-05", "2026-02-10", "2026-04-20", "2027-01-02"))
        cd_mon <- cut(sample_d, breaks = "month")
        cd_qtr <- cut(sample_d, breaks = "quarter")
        cd_yr <- cut(sample_d, breaks = "year")
        cd_wk_mon <- cut(as.Date(c("2026-03-18", "2026-03-22")), breaks = "week", start.on.monday = TRUE)
        cd_wk_sun <- cut(as.Date(c("2026-03-18", "2026-03-22")), breaks = "week", start.on.monday = FALSE)
        cd_day <- cut(as.Date(c("2026-03-18", "2026-03-19")), breaks = "day")
        cd_vec <- cut(sample_d, breaks = as.Date(c("2026-01-01", "2026-06-01", "2027-06-01")), labels = c("H1", "H2"))
        cd_cnt <- cut(sample_d, breaks = 2L, labels = c("early", "late"))

        wd_full <- weekdays(as.Date(c("1970-01-01", NA)))
        wd_abbr <- weekdays(as.Date("1970-01-01"), abbreviate = TRUE)
        mo_full <- months(as.Date("2026-09-15"))
        mo_abbr <- months(as.Date("2026-09-15"), abbreviate = TRUE)
        qt_vec <- quarters(sample_d)
        jul_def <- julian(as.Date("1970-01-11"))
        jul_orig <- julian(as.Date("2026-01-11"), origin = as.Date("2026-01-01"))

        list(
            seq_ok = length(sq_zero) == 0L && length(sq_one) == 1L && length(sq_days) == 4L &&
                identical(format(sq_dt), c("2026-01-01", "2026-01-03", "2026-01-05")) &&
                length(sq_wk) == 3L &&
                identical(format(sq_mon), c("2026-01-31", "2026-03-03", "2026-03-31")) &&
                length(sq_qtr) == 4L && length(sq_yr_rev) == 3L &&
                identical(format(sq_interp), c("2026-01-01", "2026-01-06", "2026-01-11")) &&
                length(sq_same) == 1L,
            cut_ok = is.factor(cd_mon) && is.factor(cd_qtr) && is.factor(cd_yr) &&
                is.factor(cd_wk_mon) && is.factor(cd_wk_sun) && is.factor(cd_day) &&
                identical(as.character(cd_vec), c("H1", "H1", "H1", "H2")) &&
                identical(as.character(cd_cnt), c("early", "early", "early", "late")),
            cal_ok = identical(wd_full, c("Thursday", NA)) && identical(wd_abbr, "Thu") &&
                identical(mo_full, "September") && identical(mo_abbr, "Sep") &&
                identical(qt_vec, c("Q1", "Q1", "Q2", "Q1")) &&
                as.numeric(jul_def) == 10 && as.numeric(jul_orig) == 10 &&
                inherits(attr(jul_def, "origin"), "Date")
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `Date` coercions, `format.Date`, `print.Date`, `seq.Date`, `cut.Date`, and calendar extractors.
///
/// # Returns
/// `Ok(())` when all `Date` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn date_coercions_formatting_sequences_cut_and_calendar_extractors_cover_all_branches()
-> RookResult<()> {
    verify_date_coercions_and_print()?;
    verify_date_seq_cut_and_extractors()?;
    expect_errs(&[
        ("as.Date('not-a-date')", "standard unambiguous Date format"),
        (
            "as.Date(10, origin = 'bad-origin')",
            "standard unambiguous Date format",
        ),
        ("as.Date(TRUE)", "do not know how to convert"),
        ("as.Date(new.env())", "do not know how to convert"),
    ])
}

/// Verifies 9/11-component `POSIXlt`, `mktime` normalization, and IANA northern/southern DST rules.
///
/// # Returns
/// `Ok(())` when all `POSIXlt` field and IANA timezone assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_posixlt_and_iana_zones() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        lt_utc <- as.POSIXlt("2026-07-15 14:30:45.25", tz = "UTC")
        lt_akl_sum <- as.POSIXlt("2026-01-15 00:00:00", tz = "Pacific/Auckland")
        lt_akl_win <- as.POSIXlt("2026-07-15 00:00:00", tz = "Pacific/Auckland")
        lt_mut <- lt_utc
        lt_mut$mday <- lt_mut$mday + 20L
        ct_from_mut <- as.POSIXct(lt_mut)

        t_jan <- as.POSIXct("2026-01-15 12:00:00", tz = "UTC")
        t_jul <- as.POSIXct("2026-07-15 12:00:00", tz = "UTC")
        zones_ok <- all(c(
            as.POSIXlt(t_jan, tz = "America/New_York")$zone == "EST",
            as.POSIXlt(t_jul, tz = "America/New_York")$zone == "EDT",
            as.POSIXlt(t_jan, tz = "America/Chicago")$zone == "CST",
            as.POSIXlt(t_jul, tz = "America/Denver")$zone == "MDT",
            as.POSIXlt(t_jul, tz = "America/Los_Angeles")$zone == "PDT",
            as.POSIXlt(t_jan, tz = "Europe/London")$zone == "GMT",
            as.POSIXlt(t_jul, tz = "Europe/London")$zone == "BST",
            as.POSIXlt(t_jan, tz = "Europe/Paris")$zone == "CET",
            as.POSIXlt(t_jul, tz = "Europe/Berlin")$zone == "CEST",
            as.POSIXlt(t_jul, tz = "Europe/Helsinki")$zone == "EEST",
            as.POSIXlt(t_jan, tz = "Pacific/Auckland")$zone == "NZDT",
            as.POSIXlt(t_jul, tz = "Pacific/Auckland")$zone == "NZST",
            as.POSIXlt(t_jan, tz = "Australia/Sydney")$zone == "AEDT",
            as.POSIXlt(t_jul, tz = "Australia/Sydney")$zone == "AEST",
            as.POSIXlt(t_jan, tz = "Asia/Tokyo")$gmtoff == 32400L,
            as.POSIXlt(t_jan, tz = "Asia/Shanghai")$gmtoff == 28800L,
            as.POSIXlt(t_jan, tz = "Asia/Hong_Kong")$gmtoff == 28800L,
            as.POSIXlt(t_jan, tz = "Asia/Singapore")$gmtoff == 28800L,
            as.POSIXlt(t_jan, tz = "Asia/Seoul")$gmtoff == 32400L,
            as.POSIXlt(t_jan, tz = "Asia/Kolkata")$gmtoff == 19800L,
            as.POSIXlt(t_jan, tz = "Asia/Dubai")$gmtoff == 14400L,
            as.POSIXlt(t_jan, tz = "Africa/Johannesburg")$gmtoff == 7200L,
            as.POSIXlt(t_jan, tz = "Africa/Nairobi")$gmtoff == 10800L,
            as.POSIXlt(t_jan, tz = "America/Phoenix")$gmtoff == -25200L,
            as.POSIXlt(t_jan, tz = "America/Sao_Paulo")$gmtoff == -10800L,
            as.POSIXlt(t_jan, tz = "Pacific/Honolulu")$gmtoff == -36000L,
            as.POSIXlt(t_jan, tz = "Australia/Brisbane")$gmtoff == 36000L,
            as.POSIXlt(t_jan, tz = "Australia/Perth")$gmtoff == 28800L,
            as.POSIXlt(t_jan, tz = "EST")$gmtoff == -18000L,
            as.POSIXlt(t_jan, tz = "CET")$gmtoff == 3600L,
            as.POSIXlt(t_jan, tz = "GMT")$zone == "GMT",
            as.POSIXlt(t_jan, tz = "Etc/GMT")$gmtoff == 0L,
            as.POSIXlt(t_jan, tz = "Etc/GMT+5")$gmtoff == -18000L,
            as.POSIXlt(t_jan, tz = "Etc/GMT-12")$gmtoff == 43200L,
            as.POSIXlt(t_jan, tz = "+05:30")$gmtoff == 19800L,
            as.POSIXlt(t_jan, tz = "-0400")$gmtoff == -14400L,
            as.POSIXlt(t_jan, tz = "UTC+2")$gmtoff == 7200L
        ))

        list(
            lt_lens = length(unclass(lt_utc)) == 9L && length(unclass(lt_akl_sum)) == 11L &&
                lt_akl_sum$isdst == 1L && lt_akl_win$isdst == 0L &&
                identical(format(ct_from_mut, "%F"), "2026-08-04"),
            zones = zones_ok
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `strptime`/`strftime` directives, `POSIXlt` subsetting, `seq.POSIXt`, and `cut.POSIXt`.
///
/// # Returns
/// `Ok(())` when all directive roundtrips, `print.POSIX*`, and `seq`/`cut` checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_strptime_strftime_and_posixt_seq_cut() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        lt_utc <- as.POSIXlt("2026-07-15 14:30:45.25", tz = "UTC")
        s_all <- strftime(
            lt_utc,
            format = "%%|%n|%t|%Y|%y|%C|%m|%b|%h|%B|%d|%e|%H|%I|%p|%M|%S|%OS0|%OS3|%OQ|%F|%T|%R|%D|%j|%w|%u|%a|%A|%z|%Z|%s|%?",
            tz = "UTC", usetz = TRUE
        )
        p_12am <- strptime("12:15 AM 2026-03-05", "%I:%M %p %F", tz = "UTC")
        p_12pm <- strptime("12:15 PM 03/05/26", "%I:%M %p %D", tz = "UTC")
        p_hm <- strptime("02:30 03/05/26", "%R %D", tz = "UTC")
        p_pm <- strptime("03:00 pm", "%I:%M %p", tz = "UTC")
        p_y69 <- strptime("75-06-01", "%y-%m-%d", tz = "UTC")
        p_cent <- strptime("19 84 060", "%C %y %j", tz = "UTC")
        p_names <- strptime("Sunday, March  8 2026 10:20:30,500 +02:00", "%A, %B %e %Y %H:%M:%OS3 %z", tz = "UTC")
        p_zulu <- strptime("Sun Mar 08 2026 10:20:30Z 0 7 %%", "%a %b %d %Y %T%z %w %u %%", tz = "UTC")
        p_zone_tok <- strptime("2026-03-08 10:20:30 EST", "%F %T %Z", tz = "UTC")
        p_epoch <- strptime("1700000000\t\n", "%s%t%n", tz = "UTC")
        p_bce <- strftime(as.POSIXct(-62198755200, tz = "UTC"), "%Y-%m-%d", tz = "UTC")

        lt_vec <- strptime(c("2026-01-01 00:00:00", "bad", "2026-01-03 12:00:00"), "%F %T", tz = "Pacific/Auckland")
        print(as.POSIXct(NULL))
        print(as.POSIXlt(NULL))
        print(lt_vec)
        print(as.POSIXct(lt_vec))

        sq_pt_hr <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = "2 hours", length.out = 3L)
        sq_pt_min <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = "30 mins", along.with = 1:3)
        sq_pt_sec <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), as.POSIXct("2026-01-01 00:00:02", tz = "UTC"))
        sq_pt_day <- seq(as.POSIXct("2026-01-01 06:00:00", tz = "UTC"), by = "day", length.out = 2L)
        sq_pt_mon <- seq(as.POSIXct("2026-01-15 06:00:00", tz = "UTC"), by = "month", length.out = 2L)
        sq_pt_dt <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = as.difftime(1, units = "hours"), length.out = 2L)
        sq_pt_len0 <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), length.out = 0L)
        sq_pt_len1 <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), length.out = 1L)
        sq_pt_interp <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), as.POSIXct("2026-01-01 02:00:00", tz = "UTC"), length.out = 3L)

        ct_cut_hr <- cut(sq_pt_hr, breaks = "hour")
        ct_cut_day <- cut(c(as.POSIXct("2026-01-01 01:00:00", tz = "UTC"), as.POSIXct("2026-01-03 01:00:00", tz = "UTC")), breaks = "day")
        ct_cut_cnt <- cut(sq_pt_hr, breaks = 2L)
        ct_cut_vec <- cut(sq_pt_hr, breaks = c(as.POSIXct("2025-12-31 00:00:00", tz = "UTC"), as.POSIXct("2026-01-02 00:00:00", tz = "UTC")))

        list(
            fmt_ok = grepl("2026|26|20|07|Jul|Jul|July|15|15|14|02|PM|30|45|45|45.250", s_all) &&
                p_12am$hour == 0L && p_12pm$hour == 12L && p_hm$hour == 2L && p_pm$hour == 15L &&
                (p_y69$year + 1900L) == 1975L && (p_cent$year + 1900L) == 1984L &&
                !is.na(p_names) && !is.na(p_zulu) && !is.na(p_zone_tok) && !is.na(p_epoch) && grepl("^-0001", p_bce),
            lt_ops = length(lt_vec) == 3L && identical(is.na(lt_vec), c(FALSE, TRUE, FALSE)) &&
                length(lt_vec[c(1L, 3L)]) == 2L && length(lt_vec[[3L]]) == 1L &&
                is.double(as.numeric(lt_vec)) &&
                inherits(sq_pt_hr[[2L]], "POSIXct") && inherits(sq_pt_hr[1:2], "POSIXct"),
            seq_cut = length(sq_pt_hr) == 3L && length(sq_pt_min) == 3L && length(sq_pt_sec) == 3L &&
                length(sq_pt_day) == 2L && length(sq_pt_mon) == 2L && length(sq_pt_dt) == 2L &&
                length(sq_pt_len0) == 0L && length(sq_pt_len1) == 1L && length(sq_pt_interp) == 3L &&
                is.factor(ct_cut_hr) && is.factor(ct_cut_day) && is.factor(ct_cut_cnt) && is.factor(ct_cut_vec)
        )
        "#,
    )?;
    ensure(
        stdout.contains("POSIXct of length 0")
            && stdout.contains("POSIXlt of length 0")
            && stdout.contains("NZDT"),
        "print.POSIXct / print.POSIXlt stdout check failed",
    )
}

/// Verifies `POSIXct`, `POSIXlt`, `strptime`/`strftime`, IANA DST rules, and `seq.POSIXt`/`cut.POSIXt`.
///
/// # Returns
/// `Ok(())` when all `POSIXt` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn posixct_posixlt_strptime_strftime_and_iana_dst_cover_all_branches() -> RookResult<()> {
    verify_posixlt_and_iana_zones()?;
    verify_strptime_strftime_and_posixt_seq_cut()?;
    ensure(
        resolve_tz_offset("Mars/Olympus_Mons", 0.0).is_err(),
        "invalid IANA timezone must return E1102",
    )?;
    expect_errs(&[
        (
            "as.POSIXct('not-a-timestamp')",
            "standard unambiguous POSIXct format",
        ),
        (
            "as.POSIXlt('not-a-timestamp')",
            "standard unambiguous POSIXlt format",
        ),
        ("as.POSIXct('2026-01-01', tz = 'Invalid/Zone')", "timezone"),
    ])
}

/// Verifies direct Rust timezone offset parsing, `BrokenDownTime` formatting, and malformed `POSIXlt` guards.
///
/// # Returns
/// `Ok(())` when all Rust-level timezone and `BrokenDownTime` boundary checks pass.
///
/// # Errors
/// Returns an error if any valid/invalid timezone or `POSIXlt` guard fails.
fn verify_rust_timezone_and_posixlt_guards() -> RookResult<()> {
    for valid_tz in [
        "Etc/GMT+0",
        "Etc/GMT-0",
        "Etc/GMT0",
        "GMT+2",
        "+5",
        "-05",
        "NZ",
        "Australia/Melbourne",
    ] {
        ensure(
            resolve_tz_offset(valid_tz, 1_712_500_000.0).is_ok(),
            &format!("expected valid tz '{valid_tz}'"),
        )?;
    }
    for invalid_tz in [
        "Etc/GMT*bad",
        "Etc/GMT+ab",
        "Etc/GMT+20",
        "+",
        "+123",
        "+ab:cd",
        "+01:xy",
        "+25:00",
        "+05:99",
    ] {
        ensure(
            resolve_tz_offset(invalid_tz, 0.0).is_err(),
            &format!("expected invalid tz '{invalid_tz}'"),
        )?;
    }
    ensure(
        utc_seconds_to_broken_down(RDouble::POS_INF, "UTC")?.is_none()
            && utc_seconds_to_broken_down(RDouble::ZERO, "Bad/Zone").is_err()
            && local_fields_to_utc_seconds(
                LocalCivilFields {
                    year: 2026,
                    month1: 1,
                    mday: 1,
                    hour: 0,
                    min: 0,
                    sec: 0.0,
                },
                None,
                "Bad/Zone",
            )
            .is_err()
            && parse_strptime_one("2026-01-01", "%F", "Bad/Zone", true).is_err(),
        "utc_seconds_to_broken_down / local_fields_to_utc_seconds boundary checks failed",
    )?;
    let sunday_midnight = BrokenDownTime {
        sec: 5.5,
        min: 0,
        hour: 0,
        mday: 8,
        mon0: 2,
        year_since_1900: 126,
        wday0: 0,
        yday0: 66,
        isdst: 0,
        zone: String::new(),
        gmtoff: Some(-18_000),
    };
    let s_edge = format_strftime_one(&sunday_midnight, 0.0, "%I %p %OS %u %z %", true);
    ensure(
        s_edge == "12 AM 05.500 7 -0500 %",
        &format!("unexpected format_strftime_one output: {s_edge}"),
    )?;
    ensure(
        posixlt_to_epoch_seconds(&RVal::Null).is_err()
            && posixlt_to_epoch_seconds(&RVal::list_with_names(vec![RVal::Null; 3], None)).is_err(),
        "malformed POSIXlt guards failed",
    )
}

/// Error cases for `as.Date`, `as.POSIXct`, `as.POSIXlt`, `strptime`, `strftime`, and `print`.
const DATE_POSIX_ERR_CASES: &[(&str, &str)] = &[
    ("as.Date()", "argument \"x\" is missing"),
    (
        "as.Date('2026-03-05 trailing')",
        "standard unambiguous Date format",
    ),
    (
        "as.Date(structure(1L, class = 'POSIXlt'))",
        "invalid 'POSIXlt'",
    ),
    (
        "as.Date(as.POSIXlt('2026-01-01', tz = 'UTC'), tz = 'Bad/Zone')",
        "timezone",
    ),
    ("as.Date(Sys.time(), tz = 'Bad/Zone')", "timezone"),
    ("as.Date('2026-01-01', optional = NA)", "missing value"),
    ("as.POSIXct()", "argument \"x\" is missing"),
    ("as.POSIXlt()", "argument \"x\" is missing"),
    ("as.POSIXct(TRUE)", "do not know how to convert"),
    ("as.POSIXct(new.env())", "do not know how to convert"),
    (
        "as.POSIXct(10, origin = 'bad-origin')",
        "standard unambiguous POSIXct format",
    ),
    (
        "as.POSIXct(structure(1L, class = 'POSIXlt'))",
        "invalid 'POSIXlt'",
    ),
    ("as.POSIXct('2026-01-01', optional = NA)", "missing value"),
    (
        "as.POSIXct(structure(list(0, 0L, 0L, 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt'), tzone = 'Bad/Zone'))",
        "timezone",
    ),
    ("strptime()", "argument \"x\" is missing"),
    ("strptime('2026-01-01')", "argument \"format\" is missing"),
    (
        "strptime('2026-01-01', character(0))",
        "invalid 'format' argument",
    ),
    ("strptime('2026-01-01', '%F', tz = 'Bad/Zone')", "timezone"),
    ("strftime()", "argument \"x\" is missing"),
    ("strftime(Sys.time(), usetz = NA)", "missing value"),
    ("strftime(new.env())", "do not know how to convert"),
    (
        "print(structure(0, class = c('POSIXct', 'POSIXt'), tzone = 'Bad/Zone'))",
        "timezone",
    ),
];

/// Verifies `as.Date`, `as.POSIXct`, `as.POSIXlt`, `strptime`, `strftime`, and `format`/`print` error branches.
///
/// # Returns
/// `Ok(())` when all coercion and formatting diagnostics match expectations.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn exhaust_date_posix_and_strptime_error_branches() -> RookResult<()> {
    verify_rust_timezone_and_posixlt_guards()?;
    expect_all_err_substr(
        &[
            "as.Date(1, origin = new.env())",
            "as.Date('2026-01-01', format = new.env())",
            "as.Date('2026-01-01', tryFormats = new.env())",
            "as.POSIXct(1, origin = new.env())",
            "as.POSIXct('2026-01-01', tz = new.env())",
            "as.POSIXct('2026-01-01', format = new.env())",
            "as.POSIXct('2026-01-01', tryFormats = new.env())",
            "as.POSIXct(structure(list(new.env(), 0L, 0L, 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "as.POSIXct(structure(list(0, new.env(), 0L, 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "as.POSIXct(structure(list(0, 0L, new.env(), 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "as.POSIXct(structure(list(0, 0L, 0L, new.env(), 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "as.POSIXct(structure(list(0, 0L, 0L, 1L, new.env(), 126L), class = c('POSIXlt', 'POSIXt')))",
            "as.POSIXct(structure(list(0, 0L, 0L, 1L, 0L, new.env()), class = c('POSIXlt', 'POSIXt')))",
            "strptime('2026-01-01', '%F', tz = new.env())",
            "strptime(new.env(), '%F')",
            "strptime('2026-01-01', new.env())",
            "strftime(Sys.time(), format = new.env())",
            "strftime(Sys.time(), tz = new.env())",
            "format.Date(Sys.Date(), format = new.env())",
        ],
        "cannot coerce",
    )?;
    expect_all_err_substr(
        &[
            "as.Date(1, origin = structure(astro, class = 'Date'))",
            "as.Date(structure(astro, class = c('POSIXct', 'POSIXt')))",
            "as.Date(astro)",
            "as.POSIXct(1, origin = structure(astro, class = c('POSIXct', 'POSIXt')))",
            "as.POSIXct(1, origin = structure(astro, class = 'Date'))",
            "as.POSIXct(structure(astro, class = c('POSIXct', 'POSIXt')))",
            "as.POSIXct(structure(astro, class = 'Date'))",
            "as.POSIXct(astro)",
            "print(structure(astro, class = 'Date'))",
        ],
        "sequence too",
    )?;
    expect_errs(DATE_POSIX_ERR_CASES)
}
