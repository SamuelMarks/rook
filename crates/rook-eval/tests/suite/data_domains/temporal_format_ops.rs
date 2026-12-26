// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unit and integration tests for `rook-eval::temporal` `difftime`, `units`/`units<-`,
//! temporal `Ops`/`Math`/`Summary`/`c`/`mean`/`as.data.frame`, `strptime` boundary rejections,
//! and exhaustive temporal/cross-module wiring error diagnostics.

use super::{assert_checks, expect_all_err_substr, expect_errs};
use rook_error::{RookResult, ensure};

/// Verifies `difftime`, `as.difftime`, `units`/`units<-`, `format.difftime`, `print.difftime`, and `Ops.*`.
///
/// # Returns
/// `Ok(())` when all `difftime` and temporal `Ops` assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_difftime_units_and_ops() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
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

        u_before <- units(adt_num); units(adt_num) <- "mins"; u_after <- units(adt_num)
        dbl_hrs <- as.double(adt_num, units = "hours"); dbl_raw <- as.numeric(adt_num)
        fmt_dt <- format(as.difftime(c(15, NA), units = "secs"))
        print(dt_empty); print(dt_explicit); print(adt_num)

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
        dt_cmp <- c(
            all(dt_a > dt_b), all(dt_b < dt_a),
            (as.difftime(1, units = "hours") == as.difftime(60, units = "mins")),
            (as.difftime(1, units = "hours") != as.difftime(30, units = "mins")),
            (as.difftime(1, units = "hours") >= as.difftime(60, units = "mins")),
            (as.difftime(30, units = "mins") <= as.difftime(1, units = "hours"))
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
            ops_dt = identical(as.numeric(+dt_a), c(1, 2)) && identical(as.numeric(-dt_a), c(-1, -2)) &&
                identical(as.numeric(dt_a + dt_b), c(1.5, 3.0)) && identical(as.numeric(dt_a - dt_b), c(0.5, 1.0)) &&
                identical(as.numeric(dt_a * 2), c(2, 4)) && identical(as.numeric(3 * dt_a), c(3, 6)) &&
                identical(as.numeric(dt_a / 2), c(0.5, 1.0)) && identical(dt_a / dt_b, c(2.0, 2.0)) && all(dt_cmp)
        )
        "#,
    )?;
    ensure(
        stdout.contains("Time difference of 90 mins")
            && stdout.contains("Time differences in mins")
            && stdout.contains("numeric(0)"),
        "print.difftime stdout check failed",
    )
}

/// Verifies `Math.*`, `Summary.*`, `c.*`, `mean.*`, and `data.frame` column integration across temporal types.
///
/// # Returns
/// `Ok(())` when all math, summary, combine, mean, and data-frame checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_temporal_math_summary_combine_mean_df() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        d1 <- as.Date("2026-01-10")
        d2 <- as.Date("2026-01-05")
        p1 <- as.POSIXct("2026-01-10 01:00:00", tz = "UTC")
        p2 <- as.POSIXct("2026-01-10 00:00:00", tz = "UTC")
        dt_a <- as.difftime(c(1, 2), units = "hours")
        dt_b <- as.difftime(c(30, 60), units = "mins")

        d_frac <- structure(c(10.7, 11.2, NA_real_), class = "Date")
        m_d <- list(floor(d_frac), ceiling(d_frac), trunc(d_frac), round(d_frac), signif(d_frac, 2L))
        dt_signed <- as.difftime(c(-1.5, 0.0, 2.5, NA_real_), units = "secs")
        m_dt <- list(
            abs(dt_signed), sign(dt_signed), floor(dt_signed), round(dt_signed),
            cumsum(as.difftime(c(1, 2, NA), units = "secs")),
            cummax(as.difftime(c(1, 3, 2, NA), units = "secs")),
            cummin(as.difftime(c(3, 1, 2, NA), units = "secs"))
        )

        d_vec <- c(a = d1, b = d2, NULL)
        ct_vec <- c(p = c(p1, p2), NULL)
        lt_comb <- c(x = as.POSIXlt(p1, tz = "UTC"), as.POSIXlt(c(k = p2), tz = "UTC"), NULL)
        dt_comb <- c(dt_a, dt_b, NULL)

        sum_d <- list(
            min(d_vec), max(d_vec), range(d_vec), min(c(d1, as.Date(NA))),
            range(c(d1, as.Date(NA))), min(c(d1, as.Date(NA)), na.rm = TRUE),
            range(as.Date(character(0)), na.rm = TRUE)
        )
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

        df_temp <- data.frame(d = c(d1, d2), ct = c(p1, p2), lt = as.POSIXlt(c(p1, p2), tz = "UTC"), dt = dt_a)
        df_sub <- df_temp[1L, ]
        adf_all <- list(
            as.data.frame(d1, row.names = "r1"), as.data.frame(p1),
            as.data.frame(as.POSIXlt(p1, tz = "UTC")), as.data.frame(dt_a)
        )

        list(
            math_ok = all(sapply(m_d, function(z) inherits(z, "Date"))) &&
                all(sapply(m_dt, function(z) inherits(z, "difftime"))),
            comb_sum_mean = length(d_vec) == 2L && length(ct_vec) == 2L && length(lt_comb) == 2L &&
                length(dt_comb) == 4L && inherits(sum_d[[1L]], "Date") && length(sum_d[[3L]]) == 2L &&
                is.na(sum_d[[4L]]) && all(is.na(sum_d[[5L]])) && inherits(sum_ct[[3L]], "POSIXct") &&
                inherits(sum_lt[[3L]], "POSIXlt") && as.numeric(sum_dt[[4L]]) == 4.5 &&
                inherits(mn_d, "Date") && is.na(mn_d_na) && !is.na(mn_d_narm) && is.na(mn_d_empty) &&
                inherits(mn_ct, "POSIXct") && inherits(mn_lt, "POSIXlt") && inherits(mn_dt, "difftime"),
            df_ok = nrow(df_temp) == 2L && inherits(df_sub$d, "Date") &&
                inherits(df_sub$ct, "POSIXct") && inherits(df_sub$dt, "difftime") &&
                all(sapply(adf_all, is.data.frame))
        )
        "#,
    )?;
    Ok(())
}

/// Verifies `difftime`, `as.difftime`, `units`/`units<-`, `Ops`/`Math`/`Summary`, `c.*`, `mean.*`, and `data.frame` integration.
///
/// # Returns
/// `Ok(())` when all `difftime` and temporal generic assertions pass.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn difftime_units_ops_math_summary_combine_mean_and_dataframe_cover_all_branches() -> RookResult<()>
{
    verify_difftime_units_and_ops()?;
    verify_temporal_math_summary_combine_mean_df()?;
    expect_errs(&[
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
    ])
}

/// Verifies cross-module wiring, exhaustive `strptime` invalid-token rejections, and positional `POSIXlt` handling.
///
/// # Returns
/// `Ok(())` when all `strptime` boundary tokens and wiring assertions pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_temporal_wiring_and_strptime_rejections() -> RookResult<()> {
    let _ = assert_checks(
        r#"
        sq_fallback <- seq(structure(1L, class = "no_seq_method"), 3L)
        p_lt_chr <- paste(as.POSIXlt(c("2026-01-01 00:00:00", NA), tz = "UTC"))
        p_ct_chr <- paste(as.POSIXct(c("2026-01-01 00:00:00", NA), tz = "UTC"))
        p_dt_chr <- paste(c(as.Date(c("2026-01-01", "-0005-03-01", NA)), structure(Inf, class = "Date")))

        dt_lhs_d <- as.difftime(48, units = "hours") + as.Date("2026-01-10")
        dt_lhs_p <- as.difftime(60, units = "mins") + as.POSIXct("2026-01-10 00:00:00", tz = "UTC")
        `Ops.other_ops` <- function(e1, e2) 0
        incomp1 <- tryCatch(as.Date("2026-01-10") + structure(1, class = "other_ops"), warning = function(w) 123L)
        incomp2 <- tryCatch(structure(1, class = "other_ops") + as.Date("2026-01-10"), warning = function(w) 456L)
        st_builtin_shadow <- local({ system.time <- sin; system.time(0) })

        bad_parses <- c(
            is.na(strptime("+2026-03-05", "%Y-%m-%d", tz = "UTC")) == FALSE,
            is.na(strptime("-0005-03-05", "%Y-%m-%d", tz = "UTC")) == FALSE,
            is.na(strptime("abcd", "%Y", tz = "UTC")), is.na(strptime("20260305", "%Y %m%d", tz = "UTC")),
            is.na(strptime("2026/03", "%Y-%m", tz = "UTC")), is.na(strptime("2026", "%Y-", tz = "UTC")),
            is.na(strptime("2026", "%Y%", tz = "UTC")), is.na(strptime("2026x", "%Y%%", tz = "UTC")),
            is.na(strptime("bad", "%R", tz = "UTC")), is.na(strptime("bad", "%D", tz = "UTC")),
            is.na(strptime("xx", "%y", tz = "UTC")), is.na(strptime("xx", "%C", tz = "UTC")),
            is.na(strptime("xx", "%m", tz = "UTC")), is.na(strptime("00", "%m", tz = "UTC")),
            is.na(strptime("13", "%m", tz = "UTC")), is.na(strptime("Foobar", "%b", tz = "UTC")),
            is.na(strptime("Fo", "%b", tz = "UTC")), is.na(strptime("00", "%d", tz = "UTC")),
            is.na(strptime("32", "%d", tz = "UTC")), is.na(strptime("xx", "%j", tz = "UTC")),
            is.na(strptime("000", "%j", tz = "UTC")), is.na(strptime("367", "%j", tz = "UTC")),
            is.na(strptime("2026 366", "%Y %j", tz = "UTC")), !is.na(strptime("2026 060", "%Y %j", tz = "UTC")),
            is.na(strptime("24", "%H", tz = "UTC")), is.na(strptime("xx", "%I", tz = "UTC")),
            is.na(strptime("00", "%I", tz = "UTC")), is.na(strptime("13", "%I", tz = "UTC")),
            is.na(strptime("05 A", "%I %p", tz = "UTC")), is.na(strptime("05 XX", "%I %p", tz = "UTC")),
            is.na(strptime("xx", "%M", tz = "UTC")), is.na(strptime("60", "%M", tz = "UTC")),
            is.na(strptime("xx", "%S", tz = "UTC")), is.na(strptime("61", "%S", tz = "UTC")),
            is.na(strptime("10", "%O", tz = "UTC")), is.na(strptime("10", "%OX", tz = "UTC")),
            is.na(strptime("xx", "%OS", tz = "UTC")), is.na(strptime("61", "%OS", tz = "UTC")),
            !is.na(strptime("12.", "%OS", tz = "UTC")), is.na(strptime("x", "%w", tz = "UTC")),
            is.na(strptime("7", "%w", tz = "UTC")), is.na(strptime("x", "%u", tz = "UTC")),
            is.na(strptime("0", "%u", tz = "UTC")), is.na(strptime("8", "%u", tz = "UTC")),
            is.na(strptime("Funday", "%a", tz = "UTC")), !is.na(strptime("2026-03-08 10:00:00z", "%F %T%z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00-05", "%F %T%z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00+0530", "%F %T%z", tz = "UTC")),
            !is.na(strptime("09:15 AM", "%I:%M %p", tz = "UTC")), is.na(strptime("0500", "%z", tz = "UTC")),
            is.na(strptime("+ab", "%z", tz = "UTC")), is.na(strptime("+05:xx", "%z", tz = "UTC")),
            is.na(strptime("+19:00", "%z", tz = "UTC")), is.na(strptime("+05:60", "%z", tz = "UTC")),
            is.na(strptime("123", "%Z", tz = "UTC")), !is.na(strptime("2026-03-08 10:00:00 FOOBAR", "%F %T %Z", tz = "UTC")),
            !is.na(strptime("2026-03-08 10:00:00 Etc/GMT+5 ", "%F %T %Z ", tz = "UTC")),
            is.na(strptime("abc", "%s", tz = "UTC")), is.na(strptime("2026", "%Q", tz = "UTC")),
            is.na(strptime("2026-02-29", "%Y-%m-%d", tz = "UTC")),
            is.na(strptime(NA_character_, "%F", tz = "UTC")), is.na(strptime("2026-03-05", NA_character_, tz = "UTC"))
        )

        lt_pos <- structure(
            list(c(10.0, Inf, 5.0, NA_real_), c(0L, 0L, NA_integer_, 0L), c(1L, 1L, 1L, 1L), c(2L, 2L, 2L, 2L), c(0L, 0L, 0L, 0L), c(126L, 126L, 126L, 126L)),
            class = c("POSIXlt", "POSIXt")
        )
        ct_from_pos <- as.POSIXct(lt_pos)
        bad_lt_paste <- paste(structure(list(1), class = c("POSIXlt", "POSIXt")))

        list(
            wiring = identical(sq_fallback, 1:3) && length(p_lt_chr) == 2L && length(p_ct_chr) == 2L &&
                identical(p_dt_chr, c("2026-01-01", "-0005-03-01", "NA", "NA")) &&
                identical(format(dt_lhs_d), "2026-01-12") && inherits(dt_lhs_p, "POSIXct") &&
                identical(incomp1, 123L) && identical(incomp2, 456L) && st_builtin_shadow == 0,
            parses = all(bad_parses),
            lt_pos_ok = identical(is.na(ct_from_pos), c(FALSE, TRUE, TRUE, TRUE)) && is.character(bad_lt_paste)
        )
        "#,
    )?;
    Ok(())
}

/// Verifies remaining `as.Date`, `as.POSIXct`, `as.POSIXlt`, and `strftime` positive coercion branches.
///
/// # Returns
/// `Ok(())` when all remaining temporal coercion checks pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_temporal_remaining_coercion_edges() -> RookResult<()> {
    let _ = assert_checks(
        r#"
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

        list(
            coercions = length(d_from_lt_na) == 2L && is.na(d_from_ct_na) && is.na(d_from_inf[1L]) &&
                is.na(d_fmt_na[2L]) && inherits(d_unk_obj, "Date") &&
                inherits(p_ct_cust, "POSIXct") && inherits(p_lt_cust, "POSIXlt") &&
                inherits(p_ct_unk, "POSIXct") && inherits(p_lt_unk, "POSIXlt") &&
                inherits(p_from_d, "POSIXct") && all(is.na(p_from_lgl)) &&
                is.na(p_num_inf[2L]) && inherits(p_num_orig_ct, "POSIXct") && inherits(p_num_orig_d, "POSIXct") &&
                inherits(p_fac, "POSIXct") && all(is.na(p_all_na_chr)) &&
                length(p_fmt) == 3L && length(p_try) == 2L && is.na(p_opt) && identical(sf_date, c("2026-01-05", NA))
        )
        "#,
    )?;
    Ok(())
}

/// Verifies remaining `seq`/`cut`/`difftime`/`Ops`/`Math`/`Summary`/`c` positive edge branches.
///
/// # Returns
/// `Ok(())` when all temporal sequence and mixed-type operation edge branches pass.
///
/// # Errors
/// Propagates evaluation or assertion failures.
fn verify_temporal_remaining_seq_and_ops_edges() -> RookResult<()> {
    let stdout = assert_checks(
        r#"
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

        dt1 <- as.difftime(60, units = "secs"); dt0 <- as.difftime(numeric(0), units = "secs")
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
        min_empty <- min(as.Date(character(0)), na.rm = TRUE); max_empty <- max(as.Date(character(0)), na.rm = TRUE)
        sum_dt_mix <- sum(as.difftime(1, units = "mins"), 1); comb_dt_mix <- c(as.difftime(1, units = "mins"), 2)
        comb_lt_nested <- c(outer = as.POSIXlt(c(inner = as.POSIXct("2026-01-01 00:00:00", tz = "UTC")), tz = "UTC"))
        comb_multi_tag <- c(grp = as.Date(c("2026-01-01", "2026-01-02")))
        adf_named <- as.data.frame(as.Date("2026-01-01"), nm = "custom_col")

        list(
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
    )
}

/// Error cases for `seq`, `cut`, `weekdays`, and `julian` across `Date` and `POSIXt`.
const TEMPORAL_SEQ_CUT_ERR_CASES: &[(&str, &str)] = &[
    ("seq.Date()", "'from' must be specified"),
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
    (
        "seq(as.POSIXct(character(0)), by = 1, length.out = 2L)",
        "finite POSIXt of length 1",
    ),
    (
        "seq(Sys.time(), as.POSIXct(NA_real_), by = 1)",
        "finite POSIXt of length 1",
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
        "julian(Sys.Date(), origin = as.Date(c('2026-01-01', '2026-01-02')))",
        "'origin' must be of length 1",
    ),
];

/// Verifies `seq`, `cut`, `weekdays`, and `julian` error branches across `Date` and `POSIXt`.
///
/// # Returns
/// `Ok(())` when all temporal sequence, binning, and calendar-extractor errors match expectations.
///
/// # Errors
/// Propagates assertion or evaluation failures.
fn verify_temporal_seq_cut_calendar_errors() -> RookResult<()> {
    expect_all_err_substr(
        &[
            "seq.Date(new.env())",
            "seq(as.Date('2026-01-01'), new.env(), by = 1)",
            "seq.POSIXt(new.env())",
            "seq(Sys.time(), new.env(), by = 1)",
            "cut.POSIXt(new.env(), breaks = 'day')",
            "cut.Date(new.env(), breaks = 'day')",
            "cut(Sys.time(), breaks = list(1, 2))",
            "cut(Sys.Date(), breaks = list(1, 2))",
            "julian(Sys.Date(), origin = new.env())",
        ],
        "do not know how to convert",
    )?;
    expect_all_err_substr(
        &[
            "seq(as.Date(character(0)), by = 1, length.out = 2L)",
            "seq(as.Date(NA), by = 1, length.out = 2L)",
            "seq(structure(Inf, class = 'Date'), by = 1, length.out = 2L)",
            "seq(as.Date('2026-01-01'), as.Date(NA), by = 1)",
        ],
        "finite Date of length 1",
    )?;
    expect_errs(TEMPORAL_SEQ_CUT_ERR_CASES)
}

/// Error cases for `difftime`, `units<-`, subsetting, `mean`, and `system.time`.
const TEMPORAL_OPS_MEAN_ERR_CASES: &[(&str, &str)] = &[
    ("difftime()", "argument \"time1\" is missing"),
    ("difftime(Sys.time())", "argument \"time2\" is missing"),
    ("as.difftime()", "argument \"tim\" is missing"),
    ("`units<-`()", "argument \"x\" is missing"),
    (
        "`units<-`(as.difftime(1, units = 'secs'))",
        "argument \"value\" is missing",
    ),
    (
        "`units<-`(as.difftime(1, units = 'secs'), 'fortnights')",
        "difftime units",
    ),
    (
        "as.double.POSIXlt(structure(1L, class = 'POSIXlt'))",
        "invalid 'POSIXlt'",
    ),
    (
        "as.double.difftime(1:3, units = 'mins')",
        "only applies to \"difftime\"",
    ),
    (
        "as.data.frame(Sys.Date(), row.names = c('a', 'b'))",
        "row.names",
    ),
    (
        "is.na.POSIXlt(structure(1L, class = 'POSIXlt'))",
        "invalid 'POSIXlt'",
    ),
    ("Sys.Date()[[10L]]", "subscript out of bounds"),
    ("structure(1L, class = 'POSIXlt')[1L]", "invalid 'POSIXlt'"),
    (
        "as.POSIXlt('2026-01-01', tz = 'UTC')[[10L]]",
        "subscript out of bounds",
    ),
    (
        "min(as.POSIXlt('2026-01-01', tz = 'UTC'), na.rm = NA)",
        "missing value",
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
];

/// Verifies `difftime`, `units<-`, subsetting, `Ops`, `Math`, `Summary`, `c`, `mean`, and `system.time` error branches.
///
/// # Returns
/// `Ok(())` when all coercion, astronomical-sequence, and invalid-argument diagnostics match expectations.
///
/// # Errors
/// Propagates assertion or evaluation failures.
fn verify_temporal_ops_difftime_and_mean_errors() -> RookResult<()> {
    expect_all_err_substr(
        &[
            "difftime(Sys.time(), Sys.time(), units = new.env())",
            "as.difftime('01:00:00', format = new.env())",
            "`units<-`(as.difftime(1, units = 'secs'), new.env())",
            "as.double(as.difftime(1, units = 'secs'), units = new.env())",
            "Sys.Date()[new.env()]",
            "as.POSIXlt('2026-01-01', tz = 'UTC')[new.env()]",
            "Sys.Date() + new.env()",
            "Sys.Date() - new.env()",
            "Sys.time() + new.env()",
            "Sys.time() - new.env()",
            "as.difftime(1, units = 'secs') == new.env()",
            "as.difftime(1, units = 'secs') + new.env()",
            "as.difftime(1, units = 'secs') * new.env()",
            "as.difftime(1, units = 'secs') / new.env()",
            "round(Sys.Date(), digits = new.env())",
            "min(as.difftime(1, units = 'secs'), new.env())",
            "c(as.difftime(1, units = 'secs'), new.env())",
        ],
        "cannot coerce",
    )?;
    expect_all_err_substr(
        &[
            "as.difftime(astro, units = 'secs')",
            "`units<-`(structure(astro, class = 'difftime'), 'secs')",
            "format.difftime(structure(astro, class = 'difftime'))",
            "as.double.difftime(structure(astro, class = 'difftime'))",
            "structure(astro, class = 'Date') + 1",
            "structure(astro, class = 'Date') - Sys.Date()",
            "Sys.Date() - structure(astro, class = 'Date')",
            "structure(astro, class = 'Date') - 1",
            "structure(astro, class = c('POSIXct', 'POSIXt')) + 1",
            "structure(astro, class = c('POSIXct', 'POSIXt')) - 1",
            "+structure(astro, class = 'difftime')",
            "structure(astro, class = 'difftime') == 1",
            "structure(astro, class = 'difftime') + 1",
            "structure(astro, class = 'difftime') * 2",
            "structure(astro, class = 'difftime') / as.difftime(1, units = 'secs')",
            "as.difftime(1, units = 'secs') / structure(astro, class = 'difftime')",
            "structure(astro, class = 'difftime') / 2",
            "floor(structure(astro, class = 'Date'))",
            "mean.difftime(structure(astro, class = 'difftime'))",
        ],
        "sequence too",
    )?;
    expect_all_err_substr(
        &[
            "difftime(new.env(), Sys.time())",
            "difftime(Sys.time(), new.env())",
            "new.env() == Sys.Date()",
            "Sys.Date() == new.env()",
            "new.env() == Sys.time()",
            "Sys.time() == new.env()",
            "min(Sys.Date(), new.env())",
            "min(Sys.time(), new.env())",
            "c(Sys.Date(), new.env())",
            "c(Sys.time(), new.env())",
            "c(as.POSIXlt('2026-01-01', tz = 'UTC'), new.env())",
        ],
        "do not know how to convert",
    )?;
    expect_errs(TEMPORAL_OPS_MEAN_ERR_CASES)
}

/// Exhausts remaining temporal wiring, `strptime` token rejections, and `seq`/`cut`/`difftime`/`Ops`/`mean` error branches.
///
/// # Returns
/// `Ok(())` when all edge-case checks and expected diagnostics succeed.
///
/// # Errors
/// Propagates assertion or evaluation failures.
#[test]
fn exhaust_remaining_temporal_and_wiring_branches() -> RookResult<()> {
    verify_temporal_wiring_and_strptime_rejections()?;
    verify_temporal_remaining_coercion_edges()?;
    verify_temporal_remaining_seq_and_ops_edges()?;
    verify_temporal_seq_cut_calendar_errors()?;
    verify_temporal_ops_difftime_and_mean_errors()
}
