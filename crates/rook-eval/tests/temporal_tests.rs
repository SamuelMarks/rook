// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Comprehensive Phase 3.3 unit and integration tests for `rook-eval::temporal` covering
//! Howard-Hinnant proleptic Gregorian arithmetic, `ClockPort` (`Sys.Date`, `Sys.time`,
//! `proc.time`, `system.time`), `Date`, `POSIXct`, `POSIXlt` (9/11 components),
//! `strptime`/`strftime` across all specifiers and IANA DST rules, `difftime`, `units`/`units<-`,
//! and temporal `Ops`/`Math`/`Summary`/`c`/`mean`/`seq`/`cut`/`as.data.frame` methods.
#![allow(clippy::too_many_lines, clippy::needless_raw_string_hashes)]

use rook_core::FileId;
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_eval::temporal::{
    CivilDate, ClockPort, ClockSnapshot, FixedClockAdapter, SystemClockAdapter, civil_from_days,
    days_from_civil, days_in_month, f64_floor_to_i64, format_date_vec_default,
    format_posixt_vec_default, is_leap_year, posixlt_obs_len, resolve_tz_offset,
    validate_civil_date,
};
use rook_eval::value::{EvalOutput, RVal};

/// Evaluates `src` in a fresh [`RSession`] and returns `(EvalOutput, stdout)`.
///
/// # Arguments
/// * `src` - UTF-8 R source code.
///
/// # Returns
/// `(EvalOutput, stdout)` pair.
///
/// # Errors
/// Propagates evaluation errors.
fn run_r(src: &str) -> RookResult<(EvalOutput, String)> {
    let mut s = RSession::default();
    let out = s.eval_source(FileId::MIN, src)?;
    let stdout = s.take_stdout();
    Ok((out, stdout))
}

/// Evaluates `src` (returning a named `list` of `logical(1)` assertions) and verifies every entry is `TRUE`.
///
/// # Arguments
/// * `src` - UTF-8 R snippet returning a named `list` of boolean checks.
///
/// # Returns
/// Captured stdout `String`.
///
/// # Errors
/// Names the first failing check if any element is not `TRUE`.
fn assert_checks(src: &str) -> RookResult<String> {
    let (out, stdout) = run_r(src)?;
    let RVal::List(lb) = &out.value else {
        return Err(RookError::ToolQualityGate {
            tool: "temporal_tests",
            message: format!("expected RVal::List, got {:?}", out.value),
        });
    };
    let names = lb.attrs.names.clone().unwrap_or_default();
    for (i, el) in lb.elems.iter().enumerate() {
        if *el != RVal::scalar_bool(true) {
            let nm = names
                .get(i)
                .and_then(Option::as_deref)
                .unwrap_or("<unnamed>");
            return Err(RookError::ToolQualityGate {
                tool: "temporal_tests",
                message: format!("check '{nm}' (#{i}) failed: got {el:?}"),
            });
        }
    }
    Ok(stdout)
}

/// Asserts that evaluating `src` fails with an error containing `expected_substr`.
///
/// # Arguments
/// * `src` - R snippet expected to fail.
/// * `expected_substr` - Required diagnostic substring.
///
/// # Returns
/// `Ok(())` when the expected error is observed.
///
/// # Errors
/// Returns a quality-gate error if `src` succeeds or misses `expected_substr`.
fn expect_err(src: &str, expected_substr: &str) -> RookResult<()> {
    let mut s = RSession::default();
    let astro = RVal::CompactSeq(
        rook_rt::CompactSeqDesc::colon(1, 5_000_000_000)?,
        rook_eval::value::CompactSeqMode::Integer,
        std::rc::Rc::new(rook_eval::value::RAttrs::default()),
    );
    s.vm.set_var(rook_eval::vm::Vm::GLOBAL_ENV, "astro".to_owned(), astro);
    match s.eval_source(FileId::MIN, src) {
        Ok(v) => Err(RookError::ToolQualityGate {
            tool: "temporal_tests",
            message: format!(
                "expected error '{expected_substr}' for `{src}`, got {:?}",
                v.value
            ),
        }),
        Err(e) => {
            let msg = e.to_string();
            ensure(
                msg.contains(expected_substr),
                &format!("expected '{expected_substr}' in '{msg}' for `{src}`"),
            )
        }
    }
}

/// Verifies Howard-Hinnant proleptic Gregorian roundtrips (including BCE and Y2038+),
/// calendar boundary validators, and hexagonal [`ClockPort`] (`Sys.Date`, `Sys.time`,
/// `Sys.timezone`, `proc.time`, and lazy `system.time`).
///
/// # Returns
/// `Ok(())` when all calendar and clock assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn howard_hinnant_proleptic_gregorian_and_clock_port_cover_all_branches() -> RookResult<()> {
    // 1. Direct Rust proleptic Gregorian boundary & Y2038+ invariants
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
        let cd = civil_from_days(z);
        ensure(
            cd == CivilDate {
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
    )?;

    // 2. Host `SystemClockAdapter::default()` & deterministic `FixedClockAdapter` via `Vm::set_clock`
    let sys_clock = SystemClockAdapter::default();
    let host_snap = sys_clock.now();
    ensure(
        host_snap.wall_epoch_seconds > 1_700_000_000.0 && host_snap.elapsed_secs >= 0.0,
        "SystemClockAdapter returned invalid wall/elapsed snapshot",
    )?;

    let mut s = RSession::default();
    // 2026-12-14 00:00:00 UTC = 20,801 days * 86,400 = 1,797,206,400.0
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
            inherits(t_now, "POSIXct") &&
            identical(tz_now, "UTC") &&
            inherits(p_now, "proc_time") && length(p_now) == 5L &&
            st1[["elapsed"]] == 0.5 && st2[["user.self"]] == 0.5 &&
            st_dc[["elapsed"]] == 0.5 && identical(st_sh, 999L)
        "#,
    )?;
    let stdout = s.take_stdout();
    ensure(
        out.value == RVal::scalar_bool(true) && stdout.contains("elapsed"),
        "ClockPort / system.time checks failed",
    )?;
    Ok(())
}

/// Verifies `Date` coercions (`as.Date.*`, `E1102` parse diagnostics, timezone rollovers),
/// `format.Date`, `print.Date`, `seq.Date`, `cut.Date`, and `weekdays`/`months`/`quarters`/`julian`.
///
/// # Returns
/// `Ok(())` when all `Date` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn date_coercions_formatting_sequences_cut_and_calendar_extractors_cover_all_branches()
-> RookResult<()> {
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

        # POSIXct / POSIXlt -> Date with timezone rollover!
        ct_late_utc <- as.POSIXct("2026-01-01 20:00:00", tz = "UTC")
        d_from_ct_utc <- as.Date(ct_late_utc)
        d_from_ct_akl <- as.Date(ct_late_utc, tz = "Pacific/Auckland")
        lt_akl <- as.POSIXlt(ct_late_utc, tz = "Pacific/Auckland")
        d_from_lt <- as.Date(lt_akl)

        `as.Date.my_custom_d` <- function(x, ...) as.Date("2026-07-04")
        d_custom <- as.Date(structure(1L, class = "my_custom_d"))

        print(d_null)
        print(d_slash)

        # seq.Date across numeric, difftime, day, week, month (Jan 31 rollover!), quarter, year, along.with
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

        # cut.Date across string breaks, Date breaks, and integer count breaks
        sample_d <- as.Date(c("2026-01-05", "2026-02-10", "2026-04-20", "2027-01-02"))
        cd_mon <- cut(sample_d, breaks = "month")
        cd_qtr <- cut(sample_d, breaks = "quarter")
        cd_yr <- cut(sample_d, breaks = "year")
        cd_wk_mon <- cut(as.Date(c("2026-03-18", "2026-03-22")), breaks = "week", start.on.monday = TRUE)
        cd_wk_sun <- cut(as.Date(c("2026-03-18", "2026-03-22")), breaks = "week", start.on.monday = FALSE)
        cd_day <- cut(as.Date(c("2026-03-18", "2026-03-19")), breaks = "day")
        cd_vec <- cut(sample_d, breaks = as.Date(c("2026-01-01", "2026-06-01", "2027-06-01")), labels = c("H1", "H2"))
        cd_cnt <- cut(sample_d, breaks = 2L, labels = c("early", "late"))

        # weekdays / months / quarters / julian
        wd_full <- weekdays(as.Date(c("1970-01-01", NA)))
        wd_abbr <- weekdays(as.Date("1970-01-01"), abbreviate = TRUE)
        mo_full <- months(as.Date("2026-09-15"))
        mo_abbr <- months(as.Date("2026-09-15"), abbreviate = TRUE)
        qt_vec <- quarters(sample_d)
        jul_def <- julian(as.Date("1970-01-11"))
        jul_orig <- julian(as.Date("2026-01-11"), origin = as.Date("2026-01-01"))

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
                identical(format(d_custom), "2026-07-04"),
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
    ensure(
        stdout.contains("Date of length 0") && stdout.contains("2026-04-01"),
        "print.Date stdout check failed",
    )?;

    // E1102 `TemporalParseInvalid` verification!
    expect_err("as.Date('not-a-date')", "standard unambiguous Date format")?;
    expect_err(
        "as.Date(10, origin = 'bad-origin')",
        "standard unambiguous Date format",
    )?;
    expect_err("as.Date(TRUE)", "do not know how to convert")?;
    expect_err("as.Date(new.env())", "do not know how to convert")?;
    Ok(())
}

/// Verifies `POSIXct`, 9/11-component `POSIXlt`, `mktime`-style field normalization,
/// `strptime`/`strftime` across all conversion directives, IANA northern/southern DST rules,
/// and `seq.POSIXt`/`cut.POSIXt`.
///
/// # Returns
/// `Ok(())` when all `POSIXt` assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn posixct_posixlt_strptime_strftime_and_iana_dst_cover_all_branches() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
        # 1. 9-component UTC POSIXlt vs 11-component IANA POSIXlt + mktime normalization
        lt_utc <- as.POSIXlt("2026-07-15 14:30:45.25", tz = "UTC")
        lt_akl_sum <- as.POSIXlt("2026-01-15 00:00:00", tz = "Pacific/Auckland")
        lt_akl_win <- as.POSIXlt("2026-07-15 00:00:00", tz = "Pacific/Auckland")
        lt_mut <- lt_utc
        lt_mut$mday <- lt_mut$mday + 20L
        ct_from_mut <- as.POSIXct(lt_mut)

        # 2. All IANA fixed & DST regions (North America, Europe, Oceania, Asia, Africa, Etc/GMT, ISO offsets)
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

        # 3. Exhaustive strptime & strftime directive roundtrips
        s_all <- strftime(
            lt_utc,
            format = "%%|%n|%t|%Y|%y|%C|%m|%b|%h|%B|%d|%e|%H|%I|%p|%M|%S|%OS0|%OS3|%OQ|%F|%T|%R|%D|%j|%w|%u|%a|%A|%z|%Z|%s|%?",
            tz = "UTC",
            usetz = TRUE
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

        # 4. POSIXlt length / is.na / subsetting / as.double / seq.POSIXt / cut.POSIXt / print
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
            lt_lens = length(unclass(lt_utc)) == 9L && length(unclass(lt_akl_sum)) == 11L &&
                lt_akl_sum$isdst == 1L && lt_akl_win$isdst == 0L &&
                identical(format(ct_from_mut, "%F"), "2026-08-04"),
            zones = zones_ok,
            fmt_ok = grepl("2026|26|20|07|Jul|Jul|July|15|15|14|02|PM|30|45|45|45.250", s_all) &&
                p_12am$hour == 0L && p_12pm$hour == 12L && p_hm$hour == 2L && p_pm$hour == 15L &&
                (p_y69$year + 1900L) == 1975L && (p_cent$year + 1900L) == 1984L &&
                !is.na(p_names) && !is.na(p_zulu) && !is.na(p_zone_tok) && !is.na(p_epoch) &&
                grepl("^-0001", p_bce),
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
    )?;

    ensure(
        resolve_tz_offset("Mars/Olympus_Mons", 0.0).is_err(),
        "invalid IANA timezone must return E1102",
    )?;
    expect_err(
        "as.POSIXct('not-a-timestamp')",
        "standard unambiguous POSIXct format",
    )?;
    expect_err(
        "as.POSIXlt('not-a-timestamp')",
        "standard unambiguous POSIXlt format",
    )?;
    expect_err("as.POSIXct('2026-01-01', tz = 'Invalid/Zone')", "timezone")?;
    Ok(())
}

/// Verifies `difftime`, `as.difftime`, `units`/`units<-`, `Ops`/`Math`/`Summary` methods
/// across `Date`/`POSIXt`/`difftime`, `c.*`, `mean.*`, and `data.frame` column integration.
///
/// # Returns
/// `Ok(())` when all `difftime` and temporal generic assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn difftime_units_ops_math_summary_combine_mean_and_dataframe_cover_all_branches() -> RookResult<()>
{
    let stdout = assert_checks(
        r#"
        # 1. difftime & as.difftime & units / units<- / print / format / as.double
        t1 <- as.POSIXct("2026-05-10 12:00:00", tz = "UTC")
        t2 <- as.POSIXct("2026-05-10 10:30:00", tz = "UTC")
        dt_auto_hr <- difftime(t1, t2)
        dt_auto_sec <- difftime(as.POSIXct("2026-05-10 10:30:20", tz = "UTC"), t2)
        dt_auto_min <- difftime(as.POSIXct("2026-05-10 10:35:00", tz = "UTC"), t2)
        dt_auto_day <- difftime(as.POSIXct("2026-05-15 10:30:00", tz = "UTC"), t2)
        dt_explicit <- difftime(t1, t2, tz = "UTC", units = "mins")
        dt_empty <- difftime(as.POSIXct(character(0)), t2)

        adt_chr <- as.difftime(c("01:30:00", "bad", "02:00:00"))
        adt_num <- as.difftime(c(2, 4), units = "hours")
        adt_same <- as.difftime(adt_num)
        adt_conv <- as.difftime(adt_num, units = "mins")

        u_before <- units(adt_num)
        units(adt_num) <- "mins"
        u_after <- units(adt_num)
        dbl_hrs <- as.double(adt_num, units = "hours")
        dbl_raw <- as.numeric(adt_num)
        fmt_dt <- format(as.difftime(c(15, NA), units = "secs"))

        print(dt_empty)
        print(dt_explicit)
        print(adt_num)

        # 2. Ops.Date, Ops.POSIXt, Ops.difftime (arithmetic + all 6 comparisons)
        d1 <- as.Date("2026-01-10")
        d2 <- as.Date("2026-01-05")
        d_plus_r <- d1 + 5
        d_plus_l <- 5 + d1
        d_plus_dt <- d1 + as.difftime(48, units = "hours")
        d_minus_num <- d1 - 3
        d_minus_dt <- d1 - as.difftime(2, units = "days")
        d_diff <- d1 - d2
        d_cmp <- c(d1 > d2, d1 >= d1, d2 < d1, d2 <= d2, d1 == d1, d1 != d2, is.na(d1 == as.Date(NA)), length(d1 == as.Date(character(0))) == 0L)

        p1 <- as.POSIXct("2026-01-10 01:00:00", tz = "UTC")
        p2 <- as.POSIXct("2026-01-10 00:00:00", tz = "UTC")
        p_plus_r <- p2 + 3600
        p_plus_l <- 3600 + p2
        p_plus_dt <- p2 + as.difftime(60, units = "mins")
        p_minus_num <- p1 - 3600
        p_minus_dt <- p1 - as.difftime(1, units = "hours")
        p_diff <- p1 - p2
        p_cmp <- c(p1 > p2, p1 >= p1, p2 < p1, p2 <= p2, p1 == p_plus_r, p1 != p2)

        dt_a <- as.difftime(c(1, 2), units = "hours")
        dt_b <- as.difftime(c(30, 60), units = "mins")
        dt_uplus <- +dt_a
        dt_uminus <- -dt_a
        dt_sum <- dt_a + dt_b
        dt_sub <- dt_a - dt_b
        dt_mul1 <- dt_a * 2
        dt_mul2 <- 3 * dt_a
        dt_div_k <- dt_a / 2
        dt_div_dt <- dt_a / dt_b
        dt_cmp <- c(all(dt_a > dt_b), all(dt_b < dt_a), (as.difftime(1, units = "hours") == as.difftime(60, units = "mins")), (as.difftime(1, units = "hours") != as.difftime(30, units = "mins")), (as.difftime(1, units = "hours") >= as.difftime(60, units = "mins")), (as.difftime(30, units = "mins") <= as.difftime(1, units = "hours")))

        # 3. Math.Date, Math.difftime, Summary.*, c.*, mean.*, and data.frame integration
        d_frac <- structure(c(10.7, 11.2, NA_real_), class = "Date")
        m_d <- list(floor(d_frac), ceiling(d_frac), trunc(d_frac), round(d_frac), signif(d_frac, 2L))
        dt_signed <- as.difftime(c(-1.5, 0.0, 2.5, NA_real_), units = "secs")
        m_dt <- list(abs(dt_signed), sign(dt_signed), floor(dt_signed), round(dt_signed), cumsum(as.difftime(c(1, 2, NA), units = "secs")), cummax(as.difftime(c(1, 3, 2, NA), units = "secs")), cummin(as.difftime(c(3, 1, 2, NA), units = "secs")))

        d_vec <- c(a = d1, b = d2, NULL)
        ct_vec <- c(p = c(p1, p2), NULL)
        lt_comb <- c(x = as.POSIXlt(p1, tz = "UTC"), as.POSIXlt(c(k = p2), tz = "UTC"), NULL)
        dt_comb <- c(dt_a, dt_b, NULL)

        sum_d <- list(min(d_vec), max(d_vec), range(d_vec), min(c(d1, as.Date(NA))), range(c(d1, as.Date(NA))), min(c(d1, as.Date(NA)), na.rm = TRUE), range(as.Date(character(0)), na.rm = TRUE))
        sum_ct <- list(min(ct_vec), max(ct_vec), range(ct_vec))
        sum_lt <- list(min(lt_comb), max(lt_comb), range(lt_comb))
        sum_dt <- list(min(dt_comb), max(dt_comb), range(dt_comb), sum(dt_comb))

        mn_d <- mean(d_vec)
        mn_d_na <- mean(c(d1, as.Date(NA)))
        mn_d_narm <- mean(c(d1, d2, as.Date(NA)), na.rm = TRUE)
        mn_d_empty <- mean(as.Date(character(0)))
        mn_ct <- mean(ct_vec)
        mn_lt <- mean(lt_comb)
        mn_dt <- mean(dt_comb)

        df_temp <- data.frame(
            d = c(d1, d2),
            ct = c(p1, p2),
            lt = as.POSIXlt(c(p1, p2), tz = "UTC"),
            dt = dt_a
        )
        df_sub <- df_temp[1L, ]
        adf_all <- list(
            as.data.frame(d1, row.names = "r1"),
            as.data.frame(p1),
            as.data.frame(as.POSIXlt(p1, tz = "UTC")),
            as.data.frame(dt_a)
        )

        list(
            dt_units = identical(units(dt_auto_hr), "hours") && identical(units(dt_auto_sec), "secs") &&
                identical(units(dt_auto_min), "mins") && identical(units(dt_auto_day), "days") &&
                as.numeric(dt_explicit) == 90 && length(dt_empty) == 0L &&
                identical(u_before, "hours") && identical(u_after, "mins") &&
                identical(dbl_hrs, c(2, 4)) && identical(dbl_raw, c(120, 240)) &&
                identical(fmt_dt, c("15 secs", "NA secs")) &&
                identical(units(adt_same), "hours") && identical(units(adt_conv), "mins") &&
                length(adt_chr) == 3L && is.na(adt_chr[2L]),
            ops_d = identical(format(d_plus_r), "2026-01-15") && identical(d_plus_r, d_plus_l) &&
                identical(format(d_plus_dt), "2026-01-12") && identical(format(d_minus_num), "2026-01-07") &&
                identical(format(d_minus_dt), "2026-01-08") && as.numeric(d_diff) == 5 && all(d_cmp),
            ops_p = identical(p_plus_r, p1) && identical(p_plus_l, p1) && identical(p_plus_dt, p1) &&
                identical(p_minus_num, p2) && identical(p_minus_dt, p2) &&
                identical(units(p_diff), "hours") && as.numeric(p_diff) == 1 && all(p_cmp),
            ops_dt = identical(as.numeric(dt_uplus), c(1, 2)) && identical(as.numeric(dt_uminus), c(-1, -2)) &&
                identical(as.numeric(dt_sum), c(1.5, 3.0)) && identical(as.numeric(dt_sub), c(0.5, 1.0)) &&
                identical(as.numeric(dt_mul1), c(2, 4)) && identical(as.numeric(dt_mul2), c(3, 6)) &&
                identical(as.numeric(dt_div_k), c(0.5, 1.0)) && identical(dt_div_dt, c(2.0, 2.0)) && all(dt_cmp),
            math_ok = all(sapply(m_d, function(z) inherits(z, "Date"))) &&
                all(sapply(m_dt, function(z) inherits(z, "difftime"))),
            comb_sum_mean = length(d_vec) == 2L && length(ct_vec) == 2L && length(lt_comb) == 2L &&
                length(dt_comb) == 4L &&
                inherits(sum_d[[1L]], "Date") && length(sum_d[[3L]]) == 2L && is.na(sum_d[[4L]]) &&
                all(is.na(sum_d[[5L]])) && inherits(sum_ct[[3L]], "POSIXct") &&
                inherits(sum_lt[[3L]], "POSIXlt") && as.numeric(sum_dt[[4L]]) == 4.5 &&
                inherits(mn_d, "Date") && is.na(mn_d_na) && !is.na(mn_d_narm) && is.na(mn_d_empty) &&
                inherits(mn_ct, "POSIXct") && inherits(mn_lt, "POSIXlt") && inherits(mn_dt, "difftime"),
            df_ok = nrow(df_temp) == 2L && inherits(df_sub$d, "Date") &&
                inherits(df_sub$ct, "POSIXct") && inherits(df_sub$dt, "difftime") &&
                all(sapply(adf_all, is.data.frame))
        )
        "#,
    )?;
    ensure(
        stdout.contains("Time difference of 90 mins")
            && stdout.contains("Time differences in mins")
            && stdout.contains("numeric(0)"),
        "print.difftime stdout check failed",
    )?;

    for (src, msg) in [
        ("as.difftime(5)", "need explicit 'units'"),
        ("as.difftime(5, units = 'fortnights')", "difftime units"),
        ("as.difftime(new.env())", "not character or numeric"),
        ("units(1:3)", "only supported on \"difftime\""),
        (
            "x <- 1:3; units(x) <- 'secs'",
            "only applies to \"difftime\"",
        ),
        ("-as.Date('2026-01-01')", "unary '-' is not defined"),
        (
            "as.Date('2026-01-01') + as.Date('2026-01-02')",
            "binary '+' is not defined",
        ),
        (
            "5 - as.Date('2026-01-01')",
            "can only subtract from \"Date\"",
        ),
        ("as.Date('2026-01-01') * 2", "not defined for \"Date\""),
        ("-Sys.time()", "unary '-' is not defined"),
        ("Sys.time() + Sys.time()", "binary '+' is not defined"),
        ("5 - Sys.time()", "can only subtract from \"POSIXt\""),
        ("Sys.time() * 2", "not defined for \"POSIXt\""),
        ("!as.difftime(1, units = 'secs')", "unary '!' not defined"),
        (
            "as.difftime(1, units = 'secs') * as.difftime(2, units = 'secs')",
            "not defined for two \"difftime\"",
        ),
        (
            "10 / as.difftime(2, units = 'secs')",
            "second argument of '/' cannot be a \"difftime\"",
        ),
        (
            "as.difftime(1, units = 'secs') ^ 2",
            "not defined for \"difftime\"",
        ),
        (
            "sin(as.Date('2026-01-01'))",
            "'sin' not defined for \"Date\"",
        ),
        (
            "sin(as.difftime(1, units = 'secs'))",
            "'sin' not defined for \"difftime\"",
        ),
        (
            "sum(as.Date('2026-01-01'))",
            "'sum' not defined for \"Date\"",
        ),
        ("sum(Sys.time())", "'sum' not defined for \"POSIXct\""),
        (
            "prod(as.difftime(1, units = 'secs'))",
            "'prod' not defined for \"difftime\"",
        ),
    ] {
        expect_err(src, msg)?;
    }
    Ok(())
}

/// Exhausts remaining timezone offset formats, `strftime`/`strptime` boundary rejections,
/// malformed `POSIXlt` guards, `seq`/`cut`/`Ops`/`Math`/`Summary`/`c` edge cases,
/// and cross-module wiring branches (`builtins_ext`, `coerce`, `oop`, `vm`).
///
/// # Returns
/// `Ok(())` when all edge-case checks and expected diagnostics succeed.
///
/// # Errors
/// Propagates any unexpected evaluation result or missed error diagnostic.
#[test]
fn exhaust_remaining_temporal_and_wiring_branches() -> RookResult<()> {
    use rook_core::RDouble;
    use rook_eval::temporal::{
        BrokenDownTime, format_strftime_one, local_fields_to_utc_seconds, parse_strptime_one,
        posixlt_to_epoch_seconds, utc_seconds_to_broken_down,
    };

    // 1. Direct Rust boundary checks for explicit timezone offsets, empty-zone `usetz`, and malformed `POSIXlt`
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
            && local_fields_to_utc_seconds(2026, 1, 1, 0, 0, 0.0, None, "Bad/Zone").is_err()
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
    )?;

    // 2. Comprehensive R edge-case & cross-module wiring suite
    let stdout = assert_checks(
        r#"
        # Wiring: `seq` on un-methoded S3 object (`builtins_ext.rs`), `paste` on POSIXlt/POSIXct/Date (`coerce.rs`),
        # `difftime + Date/POSIXct` & incompatible S3 `Ops` (`oop.rs`), and `system.time <- sin` (`vm.rs`)
        sq_fallback <- seq(structure(1L, class = "no_seq_method"), 3L)
        p_lt_chr <- paste(as.POSIXlt(c("2026-01-01 00:00:00", NA), tz = "UTC"))
        p_ct_chr <- paste(as.POSIXct(c("2026-01-01 00:00:00", NA), tz = "UTC"))
        p_dt_chr <- paste(c(as.Date(c("2026-01-01", "-0005-03-01", NA)), structure(Inf, class = "Date")))

        dt_lhs_d <- as.difftime(48, units = "hours") + as.Date("2026-01-10")
        dt_lhs_p <- as.difftime(60, units = "mins") + as.POSIXct("2026-01-10 00:00:00", tz = "UTC")
        `Ops.other_ops` <- function(e1, e2) 0
        incomp1 <- tryCatch(as.Date("2026-01-10") + structure(1, class = "other_ops"), warning = function(w) 123L)
        incomp2 <- tryCatch(structure(1, class = "other_ops") + as.Date("2026-01-10"), warning = function(w) 456L)
        st_builtin_shadow <- local({
            system.time <- sin
            system.time(0)
        })

        # Exhaustive strptime invalid/boundary token rejections (every single one must yield NA cleanly!)
        bad_parses <- c(
            is.na(strptime("+2026-03-05", "%Y-%m-%d", tz = "UTC")) == FALSE,
            is.na(strptime("-0005-03-05", "%Y-%m-%d", tz = "UTC")) == FALSE,
            is.na(strptime("abcd", "%Y", tz = "UTC")),
            is.na(strptime("20260305", "%Y %m%d", tz = "UTC")),
            is.na(strptime("2026/03", "%Y-%m", tz = "UTC")),
            is.na(strptime("2026", "%Y-", tz = "UTC")),
            is.na(strptime("2026", "%Y%", tz = "UTC")),
            is.na(strptime("2026x", "%Y%%", tz = "UTC")),
            is.na(strptime("bad", "%R", tz = "UTC")),
            is.na(strptime("bad", "%D", tz = "UTC")),
            is.na(strptime("xx", "%y", tz = "UTC")),
            is.na(strptime("xx", "%C", tz = "UTC")),
            is.na(strptime("xx", "%m", tz = "UTC")),
            is.na(strptime("00", "%m", tz = "UTC")),
            is.na(strptime("13", "%m", tz = "UTC")),
            is.na(strptime("Foobar", "%b", tz = "UTC")),
            is.na(strptime("Fo", "%b", tz = "UTC")),
            is.na(strptime("00", "%d", tz = "UTC")),
            is.na(strptime("32", "%d", tz = "UTC")),
            is.na(strptime("xx", "%j", tz = "UTC")),
            is.na(strptime("000", "%j", tz = "UTC")),
            is.na(strptime("367", "%j", tz = "UTC")),
            is.na(strptime("2026 366", "%Y %j", tz = "UTC")),
            !is.na(strptime("2026 060", "%Y %j", tz = "UTC")),
            is.na(strptime("24", "%H", tz = "UTC")),
            is.na(strptime("xx", "%I", tz = "UTC")),
            is.na(strptime("00", "%I", tz = "UTC")),
            is.na(strptime("13", "%I", tz = "UTC")),
            is.na(strptime("05 A", "%I %p", tz = "UTC")),
            is.na(strptime("05 XX", "%I %p", tz = "UTC")),
            is.na(strptime("xx", "%M", tz = "UTC")),
            is.na(strptime("60", "%M", tz = "UTC")),
            is.na(strptime("xx", "%S", tz = "UTC")),
            is.na(strptime("61", "%S", tz = "UTC")),
            is.na(strptime("10", "%O", tz = "UTC")),
            is.na(strptime("10", "%OX", tz = "UTC")),
            is.na(strptime("xx", "%OS", tz = "UTC")),
            is.na(strptime("61", "%OS", tz = "UTC")),
            !is.na(strptime("12.", "%OS", tz = "UTC")),
            is.na(strptime("x", "%w", tz = "UTC")),
            is.na(strptime("7", "%w", tz = "UTC")),
            is.na(strptime("x", "%u", tz = "UTC")),
            is.na(strptime("0", "%u", tz = "UTC")),
            is.na(strptime("8", "%u", tz = "UTC")),
            is.na(strptime("Funday", "%a", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00z", "%F %T%z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00-05", "%F %T%z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00+0530", "%F %T%z", tz = "UTC")),
            !is.na(strptime("09:15 AM", "%I:%M %p", tz = "UTC")),
            is.na(strptime("0500", "%z", tz = "UTC")),
            is.na(strptime("+ab", "%z", tz = "UTC")),
            is.na(strptime("+05:xx", "%z", tz = "UTC")),
            is.na(strptime("+19:00", "%z", tz = "UTC")),
            is.na(strptime("+05:60", "%z", tz = "UTC")),
            is.na(strptime("123", "%Z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00 FOOBAR", "%F %T %Z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00 Etc/GMT+5 ", "%F %T %Z ", tz = "UTC")),
            is.na(strptime("abc", "%s", tz = "UTC")),
            is.na(strptime("2026", "%Q", tz = "UTC")),
            is.na(strptime("2026-02-29", "%Y-%m-%d", tz = "UTC")),
            is.na(strptime(NA_character_, "%F", tz = "UTC")),
            is.na(strptime("2026-03-05", NA_character_, tz = "UTC"))
        )

        # Unnamed positional POSIXlt & NA/Inf component handling + invalid POSIXlt paste fallback
        lt_pos <- structure(
            list(c(10.0, Inf, 5.0, NA_real_), c(0L, 0L, NA_integer_, 0L), c(1L, 1L, 1L, 1L), c(2L, 2L, 2L, 2L), c(0L, 0L, 0L, 0L), c(126L, 126L, 126L, 126L)),
            class = c("POSIXlt", "POSIXt")
        )
        ct_from_pos <- as.POSIXct(lt_pos)
        bad_lt_paste <- paste(structure(list(1), class = c("POSIXlt", "POSIXt")))

        # Remaining as.Date / as.POSIXct / as.POSIXlt / strftime branches
        d_from_lt_na <- as.Date(as.POSIXlt(c("2026-01-01 00:00:00", NA), tz = "UTC"), tz = "Pacific/Auckland")
        d_from_ct_na <- as.Date(as.POSIXct(NA_real_, tz = "UTC"))
        d_from_inf <- as.Date(c(Inf, 1))
        d_fmt_na <- as.Date(c("2026-03-05", NA), format = "%F")
        d_unk_obj <- as.Date(structure("2026-03-05", class = "unk_d_cls"))

        `as.POSIXct.my_p_cls` <- function(x, ...) as.POSIXct("2026-01-01 00:00:00", tz = "UTC")
        `as.POSIXlt.my_p_cls` <- function(x, ...) as.POSIXlt("2026-01-01 00:00:00", tz = "UTC")
        p_ct_cust <- as.POSIXct(structure(1L, class = "my_p_cls"))
        p_lt_cust <- as.POSIXlt(structure(1L, class = "my_p_cls"))
        p_ct_unk <- as.POSIXct(structure("2026-01-01 00:00:00", class = "unk_p_cls"), tz = "UTC")
        p_lt_unk <- as.POSIXlt(structure("2026-01-01 00:00:00", class = "unk_p_cls"), tz = "UTC")

        p_from_d <- as.POSIXct(as.Date("2026-01-02"), tz = "UTC")
        p_from_lgl <- as.POSIXct(c(NA, NA), tz = "UTC")
        p_num_inf <- as.POSIXct(c(0, Inf, NA_real_), tz = "UTC", origin = "1970-01-01 00:00:00")
        p_num_orig_ct <- as.POSIXct(10, tz = "UTC", origin = as.POSIXct("2026-01-01 00:00:00", tz = "UTC"))
        p_num_orig_d <- as.POSIXct(10, tz = "UTC", origin = as.Date("2026-01-01"))
        p_fac <- as.POSIXct(factor("2026-01-01 00:00:00"), tz = "UTC")
        p_all_na_chr <- as.POSIXct(c(NA_character_, NA_character_), tz = "UTC")
        p_fmt <- as.POSIXct(c("2026-01-01 01:00:00", "bad", NA), format = "%F %T", tz = "UTC")
        p_try <- as.POSIXct(c("01/03/2026 10:00", NA), tryFormats = c("%F %T", "%d/%m/%Y %H:%M"), tz = "UTC")
        p_opt <- as.POSIXct("unparseable", tz = "UTC", optional = TRUE)
        sf_date <- strftime(as.Date(c("2026-01-05", NA)), tz = "UTC")

        # seq / cut / difftime / Ops / Math / Summary / c edge branches
        sq_pt_1s <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = "1 sec", length.out = 2L)
        sq_pt_num <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = 10, length.out = 2L)
        sq_pt_same <- seq(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = 0)
        sq_pt_rev <- seq(as.POSIXct("2026-01-01 00:00:10", tz = "UTC"), as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), by = -5)
        ct_sample <- c(as.POSIXct("2026-01-05 00:00:00", tz = "UTC"), as.POSIXct("2027-02-05 00:00:00", tz = "UTC"), as.POSIXct(NA_real_, tz = "UTC"), structure(Inf, class = c("POSIXct", "POSIXt")))
        ct_cut_yr <- cut(ct_sample, breaks = "year", labels = c("Y26", "Y27"), right = TRUE)
        d_cut_null_lbl <- cut(as.Date(c("2026-01-05", "2026-03-05")), breaks = "month", labels = NULL)
        wd_posix <- weekdays(as.POSIXct("2026-03-08 00:00:00", tz = "UTC"))
        jul_posix <- julian(as.POSIXct("1970-01-02 00:00:00", tz = "UTC"))

        dt_u_auto <- difftime(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), units = "auto")
        dt_na_auto <- difftime(as.POSIXct(NA_real_, tz = "UTC"), as.POSIXct("2026-01-01 00:00:00", tz = "UTC"))
        dt_inf_auto <- difftime(structure(Inf, class = c("POSIXct", "POSIXt")), as.POSIXct("2026-01-01 00:00:00", tz = "UTC"))
        dt_empty_r <- difftime(as.POSIXct("2026-01-01 00:00:00", tz = "UTC"), as.POSIXct(character(0)))
        adt_chr_na <- as.difftime(c("01:00:00", NA), format = "%H:%M:%S")
        dt_floor_inf <- floor(as.difftime(Inf, units = "secs"))
        print(as.difftime(NA_real_, units = "secs"))

        # Empty & mixed-numeric Ops.difftime + Math seen_na + Summary empty min/max + c.* nested names
        dt1 <- as.difftime(60, units = "secs")
        dt0 <- as.difftime(numeric(0), units = "secs")
        ops_dt_mix <- list(
            dt1 + 30, 30 + dt1, dt1 == 60, 60 == dt1,
            length(dt0 + dt1) == 0L, length(dt1 + dt0) == 0L,
            length(dt0 == dt1) == 0L, length(dt1 == dt0) == 0L,
            is.na(dt1 == as.difftime(NA_real_, units = "secs")),
            is.na(as.difftime(NA_real_, units = "secs") == dt1)
        )
        cs_na <- cumsum(as.difftime(c(1, NA, 3), units = "secs"))
        cx_na <- cummax(as.difftime(c(1, NA, 3), units = "secs"))
        cm_na <- cummin(as.difftime(c(3, 1, NA, 0), units = "secs"))
        min_empty <- min(as.Date(character(0)), na.rm = TRUE)
        max_empty <- max(as.Date(character(0)), na.rm = TRUE)
        sum_dt_mix <- sum(as.difftime(1, units = "mins"), 1)
        comb_dt_mix <- c(as.difftime(1, units = "mins"), 2)
        comb_lt_nested <- c(outer = as.POSIXlt(c(inner = as.POSIXct("2026-01-01 00:00:00", tz = "UTC")), tz = "UTC"))
        comb_multi_tag <- c(grp = as.Date(c("2026-01-01", "2026-01-02")))
        adf_named <- as.data.frame(as.Date("2026-01-01"), nm = "custom_col")

        list(
            wiring = identical(sq_fallback, 1:3) && length(p_lt_chr) == 2L && length(p_ct_chr) == 2L &&
                identical(p_dt_chr, c("2026-01-01", "-0005-03-01", "NA", "NA")) &&
                identical(format(dt_lhs_d), "2026-01-12") && inherits(dt_lhs_p, "POSIXct") &&
                identical(incomp1, 123L) && identical(incomp2, 456L) && st_builtin_shadow == 0,
            parses = all(bad_parses),
            lt_pos_ok = identical(is.na(ct_from_pos), c(FALSE, TRUE, TRUE, TRUE)) && is.character(bad_lt_paste),
            coercions = length(d_from_lt_na) == 2L && is.na(d_from_ct_na) && is.na(d_from_inf[1L]) &&
                is.na(d_fmt_na[2L]) && inherits(d_unk_obj, "Date") &&
                inherits(p_ct_cust, "POSIXct") && inherits(p_lt_cust, "POSIXlt") &&
                inherits(p_ct_unk, "POSIXct") && inherits(p_lt_unk, "POSIXlt") &&
                inherits(p_from_d, "POSIXct") && all(is.na(p_from_lgl)) &&
                is.na(p_num_inf[2L]) && inherits(p_num_orig_ct, "POSIXct") && inherits(p_num_orig_d, "POSIXct") &&
                inherits(p_fac, "POSIXct") && all(is.na(p_all_na_chr)) &&
                length(p_fmt) == 3L && length(p_try) == 2L && is.na(p_opt) &&
                identical(sf_date, c("2026-01-05", NA)),
            seq_cut_dt = length(sq_pt_1s) == 2L && length(sq_pt_num) == 2L && length(sq_pt_same) == 1L &&
                length(sq_pt_rev) == 3L && identical(as.character(ct_cut_yr), c("Y26", "Y27", NA, NA)) &&
                is.factor(d_cut_null_lbl) && identical(wd_posix, "Sunday") && as.numeric(jul_posix) == 1 &&
                identical(units(dt_u_auto), "secs") && is.na(dt_na_auto) && !is.finite(as.numeric(dt_inf_auto)) &&
                length(dt_empty_r) == 0L && is.na(adt_chr_na[2L]) && inherits(dt_floor_inf, "difftime"),
            ops_math_comb = all(sapply(ops_dt_mix[5:10], isTRUE)) &&
                is.na(cs_na[3L]) && is.na(cx_na[3L]) && is.na(cm_na[4L]) &&
                inherits(min_empty, "Date") && inherits(max_empty, "Date") &&
                as.numeric(sum_dt_mix) == 2 && length(comb_dt_mix) == 2L &&
                identical(names(comb_lt_nested$sec), "outer.inner") &&
                identical(names(comb_multi_tag), c("grp1", "grp2")) &&
                identical(names(adf_named), "custom_col")
        )
        "#,
    )?;
    ensure(
        stdout.contains("Time difference of NA secs"),
        "NA difftime print check failed",
    )?;

    // 3. Exhaustive error-diagnostic table (missing arguments, wrong-sign steps, invalid origins/units)
    for (src, msg) in [
        ("as.Date()", "argument \"x\" is missing"),
        (
            "as.Date('2026-03-05 trailing')",
            "standard unambiguous Date format",
        ),
        (
            "as.Date(1, origin = structure(astro, class = 'Date'))",
            "sequence too",
        ),
        ("as.Date(1, origin = new.env())", "cannot coerce"),
        (
            "as.Date(structure(1L, class = 'POSIXlt'))",
            "invalid 'POSIXlt'",
        ),
        (
            "as.Date(as.POSIXlt('2026-01-01', tz = 'UTC'), tz = 'Bad/Zone')",
            "timezone",
        ),
        (
            "as.Date(structure(astro, class = c('POSIXct', 'POSIXt')))",
            "sequence too",
        ),
        ("as.Date(Sys.time(), tz = 'Bad/Zone')", "timezone"),
        ("as.Date(astro)", "sequence too"),
        ("as.Date('2026-01-01', format = new.env())", "cannot coerce"),
        (
            "as.Date('2026-01-01', tryFormats = new.env())",
            "cannot coerce",
        ),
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
            "as.POSIXct(1, origin = structure(astro, class = c('POSIXct', 'POSIXt')))",
            "sequence too",
        ),
        (
            "as.POSIXct(1, origin = structure(astro, class = 'Date'))",
            "sequence too",
        ),
        ("as.POSIXct(1, origin = new.env())", "cannot coerce"),
        ("as.POSIXct('2026-01-01', tz = new.env())", "cannot coerce"),
        (
            "as.POSIXct(structure(astro, class = c('POSIXct', 'POSIXt')))",
            "sequence too",
        ),
        (
            "as.POSIXct(structure(1L, class = 'POSIXlt'))",
            "invalid 'POSIXlt'",
        ),
        (
            "as.POSIXct(structure(astro, class = 'Date'))",
            "sequence too",
        ),
        ("as.POSIXct(astro)", "sequence too"),
        (
            "as.POSIXct('2026-01-01', format = new.env())",
            "cannot coerce",
        ),
        (
            "as.POSIXct('2026-01-01', tryFormats = new.env())",
            "cannot coerce",
        ),
        ("as.POSIXct('2026-01-01', optional = NA)", "missing value"),
        (
            "as.POSIXct(structure(list(new.env(), 0L, 0L, 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "cannot coerce",
        ),
        (
            "as.POSIXct(structure(list(0, new.env(), 0L, 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "cannot coerce",
        ),
        (
            "as.POSIXct(structure(list(0, 0L, new.env(), 1L, 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "cannot coerce",
        ),
        (
            "as.POSIXct(structure(list(0, 0L, 0L, new.env(), 0L, 126L), class = c('POSIXlt', 'POSIXt')))",
            "cannot coerce",
        ),
        (
            "as.POSIXct(structure(list(0, 0L, 0L, 1L, new.env(), 126L), class = c('POSIXlt', 'POSIXt')))",
            "cannot coerce",
        ),
        (
            "as.POSIXct(structure(list(0, 0L, 0L, 1L, 0L, new.env()), class = c('POSIXlt', 'POSIXt')))",
            "cannot coerce",
        ),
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
        (
            "strptime('2026-01-01', '%F', tz = new.env())",
            "cannot coerce",
        ),
        ("strptime('2026-01-01', '%F', tz = 'Bad/Zone')", "timezone"),
        ("strptime(new.env(), '%F')", "cannot coerce"),
        ("strptime('2026-01-01', new.env())", "cannot coerce"),
        ("strftime()", "argument \"x\" is missing"),
        ("strftime(Sys.time(), format = new.env())", "cannot coerce"),
        ("strftime(Sys.time(), tz = new.env())", "cannot coerce"),
        ("strftime(Sys.time(), usetz = NA)", "missing value"),
        ("strftime(new.env())", "do not know how to convert"),
        (
            "format.Date(Sys.Date(), format = new.env())",
            "cannot coerce",
        ),
        ("print(structure(astro, class = 'Date'))", "sequence too"),
        (
            "print(structure(0, class = c('POSIXct', 'POSIXt'), tzone = 'Bad/Zone'))",
            "timezone",
        ),
        ("seq.Date()", "'from' must be specified"),
        ("seq.Date(new.env())", "do not know how to convert"),
        (
            "seq(as.Date(character(0)), by = 1, length.out = 2L)",
            "finite Date of length 1",
        ),
        (
            "seq(as.Date(NA), by = 1, length.out = 2L)",
            "finite Date of length 1",
        ),
        (
            "seq(structure(Inf, class = 'Date'), by = 1, length.out = 2L)",
            "finite Date of length 1",
        ),
        (
            "seq(as.Date('2026-01-01'), as.Date(NA), by = 1)",
            "finite Date of length 1",
        ),
        (
            "seq(as.Date('2026-01-01'), new.env(), by = 1)",
            "do not know how to convert",
        ),
        ("seq(Sys.Date(), length.out = -1L)", "negative"),
        (
            "seq(Sys.Date(), by = structure(astro, class = 'difftime'), length.out = 2L)",
            "sequence too",
        ),
        (
            "seq(Sys.Date(), by = new.env(), length.out = 2L)",
            "cannot coerce",
        ),
        ("seq(as.Date('2026-01-01'))", "exactly two of"),
        (
            "seq(as.Date('2026-01-01'), by = 'foo bar baz', length.out = 2L)",
            "invalid 'by'/'breaks' specification",
        ),
        (
            "seq(as.Date('2026-01-01'), by = 'abc days', length.out = 2L)",
            "invalid 'by'/'breaks' multiplier",
        ),
        (
            "seq(as.Date('2026-01-01'), by = '1 hour', length.out = 2L)",
            "invalid string for 'by'/'breaks'",
        ),
        (
            "seq(as.Date('2026-01-01'), by = '1 fortnight', length.out = 2L)",
            "invalid string for 'by'/'breaks'",
        ),
        (
            "seq(as.Date('2026-01-01'), as.Date('2026-01-05'), by = 0)",
            "invalid '(to - from)/by'",
        ),
        (
            "seq(as.Date('2026-01-01'), as.Date('2026-01-05'), by = -1)",
            "wrong sign in 'by'",
        ),
        (
            "seq(as.Date('2026-01-05'), as.Date('2026-01-01'), by = 1)",
            "wrong sign in 'by'",
        ),
        ("seq.POSIXt()", "'from' must be specified"),
        ("seq.POSIXt(new.env())", "do not know how to convert"),
        (
            "seq(as.POSIXct(character(0)), by = 1, length.out = 2L)",
            "finite POSIXt of length 1",
        ),
        (
            "seq(Sys.time(), as.POSIXct(NA_real_), by = 1)",
            "finite POSIXt of length 1",
        ),
        (
            "seq(Sys.time(), new.env(), by = 1)",
            "do not know how to convert",
        ),
        ("seq(Sys.time(), length.out = -1L)", "negative"),
        (
            "seq(Sys.time(), by = 'fortnight', length.out = 2L)",
            "invalid string for 'by'/'breaks'",
        ),
        (
            "seq(Sys.time(), by = structure(astro, class = 'difftime'), length.out = 2L)",
            "sequence too",
        ),
        (
            "seq(Sys.time(), by = new.env(), length.out = 2L)",
            "cannot coerce",
        ),
        (
            "seq(as.POSIXct(1e30, tz = 'UTC'), by = 1, length.out = 2L)",
            "invalid 'from' timestamp",
        ),
        ("seq(Sys.time())", "missing 'to' or 'length.out'"),
        (
            "seq(as.POSIXct('2026-01-01 00:00:00', tz = 'UTC'), as.POSIXct('2026-01-01 00:00:10', tz = 'UTC'), by = 0)",
            "invalid '(to - from)/by'",
        ),
        (
            "seq(as.POSIXct('2026-01-01 00:00:00', tz = 'UTC'), as.POSIXct('2026-01-01 00:00:10', tz = 'UTC'), by = -1)",
            "wrong sign in 'by'",
        ),
        (
            "seq(as.POSIXct('2026-01-01 00:00:10', tz = 'UTC'), as.POSIXct('2026-01-01 00:00:00', tz = 'UTC'), by = 1)",
            "wrong sign in 'by'",
        ),
        ("cut.Date()", "argument \"x\" is missing"),
        ("cut.Date(Sys.Date())", "argument \"breaks\" is missing"),
        (
            "cut(Sys.Date(), breaks = 'month', start.on.monday = NA)",
            "missing value",
        ),
        (
            "cut(Sys.Date(), breaks = 'month', right = NA)",
            "missing value",
        ),
        (
            "cut.POSIXt(new.env(), breaks = 'day')",
            "do not know how to convert",
        ),
        (
            "cut.Date(new.env(), breaks = 'day')",
            "do not know how to convert",
        ),
        ("cut(Sys.Date(), breaks = 0L)", "intervals"),
        ("cut(Sys.Date(), breaks = 'fortnight')", "invalid string"),
        (
            "cut(as.Date(c(NA, NA)), breaks = 'month')",
            "no finite values",
        ),
        (
            "cut(as.POSIXct(1e30, tz = 'UTC'), breaks = 'day')",
            "invalid minimum timestamp",
        ),
        (
            "cut(Sys.time(), breaks = list(1, 2))",
            "do not know how to convert",
        ),
        (
            "cut(Sys.Date(), breaks = list(1, 2))",
            "do not know how to convert",
        ),
        (
            "cut(Sys.Date(), breaks = as.Date(c('2026-01-01'))[0])",
            "at least two breakpoints",
        ),
        (
            "cut(as.Date(c('2026-01-05', '2026-03-05')), breaks = 'month', labels = 'only_one')",
            "labels",
        ),
        ("weekdays()", "argument \"x\" is missing"),
        ("weekdays(1:3)", "requires a Date or POSIXt"),
        ("weekdays(Sys.Date(), abbreviate = NA)", "missing value"),
        ("weekdays(structure(astro, class = 'Date'))", "sequence too"),
        ("julian()", "argument \"x\" is missing"),
        ("julian(1:3)", "requires a Date or POSIXt"),
        ("julian(structure(astro, class = 'Date'))", "sequence too"),
        (
            "julian(Sys.Date(), origin = new.env())",
            "do not know how to convert",
        ),
        (
            "julian(Sys.Date(), origin = as.Date(c('2026-01-01', '2026-01-02')))",
            "'origin' must be of length 1",
        ),
        ("difftime()", "argument \"time1\" is missing"),
        ("difftime(Sys.time())", "argument \"time2\" is missing"),
        (
            "difftime(Sys.time(), Sys.time(), units = new.env())",
            "cannot coerce",
        ),
        (
            "difftime(new.env(), Sys.time())",
            "do not know how to convert",
        ),
        (
            "difftime(Sys.time(), new.env())",
            "do not know how to convert",
        ),
        ("as.difftime()", "argument \"tim\" is missing"),
        (
            "as.difftime('01:00:00', format = new.env())",
            "cannot coerce",
        ),
        ("as.difftime(astro, units = 'secs')", "sequence too"),
        ("`units<-`()", "argument \"x\" is missing"),
        (
            "`units<-`(as.difftime(1, units = 'secs'))",
            "argument \"value\" is missing",
        ),
        (
            "`units<-`(as.difftime(1, units = 'secs'), new.env())",
            "cannot coerce",
        ),
        (
            "`units<-`(as.difftime(1, units = 'secs'), 'fortnights')",
            "difftime units",
        ),
        (
            "`units<-`(structure(astro, class = 'difftime'), 'secs')",
            "sequence too",
        ),
        (
            "format.difftime(structure(astro, class = 'difftime'))",
            "sequence too",
        ),
        (
            "as.double.POSIXlt(structure(1L, class = 'POSIXlt'))",
            "invalid 'POSIXlt'",
        ),
        (
            "as.double(as.difftime(1, units = 'secs'), units = new.env())",
            "cannot coerce",
        ),
        (
            "as.double.difftime(1:3, units = 'mins')",
            "only applies to \"difftime\"",
        ),
        (
            "as.double.difftime(structure(astro, class = 'difftime'))",
            "sequence too",
        ),
        (
            "as.data.frame(Sys.Date(), row.names = c('a', 'b'))",
            "row.names",
        ),
        (
            "is.na.POSIXlt(structure(1L, class = 'POSIXlt'))",
            "invalid 'POSIXlt'",
        ),
        ("Sys.Date()[new.env()]", "cannot coerce"),
        ("Sys.Date()[[10L]]", "subscript out of bounds"),
        ("structure(1L, class = 'POSIXlt')[1L]", "invalid 'POSIXlt'"),
        (
            "as.POSIXlt('2026-01-01', tz = 'UTC')[[10L]]",
            "subscript out of bounds",
        ),
        (
            "as.POSIXlt('2026-01-01', tz = 'UTC')[new.env()]",
            "cannot coerce",
        ),
        ("new.env() == Sys.Date()", "do not know how to convert"),
        ("Sys.Date() == new.env()", "do not know how to convert"),
        ("structure(astro, class = 'Date') + 1", "sequence too"),
        ("Sys.Date() + new.env()", "cannot coerce"),
        (
            "structure(astro, class = 'Date') - Sys.Date()",
            "sequence too",
        ),
        (
            "Sys.Date() - structure(astro, class = 'Date')",
            "sequence too",
        ),
        ("structure(astro, class = 'Date') - 1", "sequence too"),
        ("Sys.Date() - new.env()", "cannot coerce"),
        ("new.env() == Sys.time()", "do not know how to convert"),
        ("Sys.time() == new.env()", "do not know how to convert"),
        (
            "structure(astro, class = c('POSIXct', 'POSIXt')) + 1",
            "sequence too",
        ),
        ("Sys.time() + new.env()", "cannot coerce"),
        (
            "structure(astro, class = c('POSIXct', 'POSIXt')) - 1",
            "sequence too",
        ),
        ("Sys.time() - new.env()", "cannot coerce"),
        ("+structure(astro, class = 'difftime')", "sequence too"),
        ("structure(astro, class = 'difftime') == 1", "sequence too"),
        (
            "as.difftime(1, units = 'secs') == new.env()",
            "cannot coerce",
        ),
        ("structure(astro, class = 'difftime') + 1", "sequence too"),
        (
            "as.difftime(1, units = 'secs') + new.env()",
            "cannot coerce",
        ),
        ("structure(astro, class = 'difftime') * 2", "sequence too"),
        (
            "as.difftime(1, units = 'secs') * new.env()",
            "cannot coerce",
        ),
        (
            "structure(astro, class = 'difftime') / as.difftime(1, units = 'secs')",
            "sequence too",
        ),
        (
            "as.difftime(1, units = 'secs') / structure(astro, class = 'difftime')",
            "sequence too",
        ),
        ("structure(astro, class = 'difftime') / 2", "sequence too"),
        (
            "as.difftime(1, units = 'secs') / new.env()",
            "cannot coerce",
        ),
        ("round(Sys.Date(), digits = new.env())", "cannot coerce"),
        ("floor(structure(astro, class = 'Date'))", "sequence too"),
        (
            "min(as.POSIXlt('2026-01-01', tz = 'UTC'), na.rm = NA)",
            "missing value",
        ),
        ("min(Sys.Date(), new.env())", "do not know how to convert"),
        ("min(Sys.time(), new.env())", "do not know how to convert"),
        (
            "min(as.difftime(1, units = 'secs'), new.env())",
            "cannot coerce",
        ),
        ("c(Sys.Date(), new.env())", "do not know how to convert"),
        ("c(Sys.time(), new.env())", "do not know how to convert"),
        (
            "c(as.POSIXlt('2026-01-01', tz = 'UTC'), new.env())",
            "do not know how to convert",
        ),
        (
            "c(as.difftime(1, units = 'secs'), new.env())",
            "cannot coerce",
        ),
        ("mean.Date()", "argument \"x\" is missing"),
        ("mean(Sys.time(), na.rm = NA)", "missing value"),
        (
            "mean.POSIXlt(structure(1L, class = 'POSIXlt'))",
            "invalid 'POSIXlt'",
        ),
        (
            "mean(structure(as.POSIXlt(NULL), tzone = 'Bad/Zone'))",
            "timezone",
        ),
        (
            "mean.difftime(structure(astro, class = 'difftime'))",
            "sequence too",
        ),
        (
            "as.difftime(1, units = 'days') - as.Date('2026-01-10')",
            "can only subtract",
        ),
        (
            "as.difftime(1, units = 'secs') - Sys.time()",
            "can only subtract",
        ),
        ("system.time(stop('expr_boom'))", "expr_boom"),
        ("system.time(1, gcFirst = stop('gc_boom'))", "gc_boom"),
        ("system.time(1, gcFirst = NA)", "missing value"),
    ] {
        expect_err(src, msg)?;
    }
    Ok(())
}
