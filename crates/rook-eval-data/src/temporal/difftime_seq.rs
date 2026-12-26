// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `difftime`, `as.difftime`, `seq.Date`, `seq.POSIXt`, `cut.Date`, `cut.POSIXt`, and calendar extractors.

use super::civil_tz::{
    BrokenDownTime, LocalCivilFields, add_months_epoch_days, civil_from_days, days_from_civil,
    f64_floor_to_i64, local_fields_to_utc_seconds, utc_seconds_to_broken_down, weekday_sunday0,
};
use super::date_posix::{
    eval_as_date, eval_as_posix, extract_constructed_doubles, extract_difftime_unit,
    extract_tzone_str, single_finite_f64,
};
use crate::relational::eval_cut_builtin;
use rook_core::{EpochDays, EpochSeconds, RDouble, RInteger};
use rook_error::RookResult;
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec};
use rook_eval_core::core_types::{build_date_rval, build_posixct_rval, has_s3_class};
use rook_eval_core::value::{FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_core::seq::i64_to_f64_approx;

pub use super::temporal_methods::{
    eval_calendar_extractor, eval_combine_temporal, eval_julian_builtin, eval_mean_temporal,
    eval_summary_temporal,
};
pub use super::temporal_ops::{
    eval_as_difftime_builtin, eval_difftime_builtin, eval_math_temporal, eval_ops_date,
    eval_ops_difftime, eval_ops_posixt, rescale_difftime_units,
};

/// Parsed calendar step stride for `seq.Date`, `seq.POSIXt`, `cut.Date`, and `cut.POSIXt`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum CalendarStep {
    /// Fixed offset in seconds or numeric days.
    Seconds(
        /// Signed seconds or numeric day delta.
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

/// Configuration bundle for calendar-string breakpoint generation in [`eval_cut_temporal`].
struct CutCalendarSpec<'a> {
    /// Breakpoint string specification (`"month"`, `"2 weeks"`, `"hour"`, etc.).
    spec: &'a str,
    /// Active timezone identifier.
    tz: &'a str,
    /// `true` for `cut.POSIXt`, `false` for `cut.Date`.
    is_posix: bool,
    /// Whether weekly bins start on Monday (`TRUE`) or Sunday (`FALSE`).
    start_monday: bool,
    /// Active lexical environment id.
    env_id: u32,
}

/// Parses an R `by` or `breaks` string specification (`"day"`, `"2 weeks"`, `"-3 months"`, `"15 mins"`).
///
/// # Arguments
/// * `spec` - String step specification.
/// * `allow_subday` - Whether `"sec"`, `"min"`, `"hour"` units are permitted (`true` for `POSIXt`).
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
            Ok(CalendarStep::Seconds(i64_to_f64_approx(
                mult.saturating_mul(unit_s),
            )))
        }
        _ => Err(rt_err(format!(
            "invalid string for 'by'/'breaks': '{spec}'"
        ))),
    }
}

/// Resolves the [`CalendarStep`] for `seq.Date` from optional `by`, `to`, and `length.out`.
///
/// # Arguments
/// * `by_arg` - Optional `by` [`RVal`].
/// * `from_f` - Floored start epoch day (`f64`).
/// * `to_opt` - Optional floored end epoch day (`f64`).
/// * `len_opt` - Optional target sequence length (`>= 2`).
///
/// # Returns
/// Resolved [`CalendarStep`].
///
/// # Errors
/// Propagates missing parameter combination or invalid `by` coercion errors.
fn resolve_seq_date_step(
    by_arg: Option<&RVal>,
    from_f: f64,
    to_opt: Option<f64>,
    len_opt: Option<usize>,
) -> RookResult<CalendarStep> {
    let mut warns = Vec::new();
    if let Some(bv) = by_arg {
        if bv.typeof_str() == "character" {
            let s = to_chr_vec(bv)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default();
            return parse_calendar_step_str(&s, false);
        }
        if has_s3_class(bv, "difftime") {
            let unit = extract_difftime_unit(bv);
            let dv = to_dbl_vec(bv, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64);
            return Ok(CalendarStep::Seconds(
                dv * unit.seconds_per_unit() / 86_400.0,
            ));
        }
        let dv = to_dbl_vec(bv, &mut warns)?
            .first()
            .copied()
            .map_or(0.0, RDouble::to_f64);
        return Ok(CalendarStep::Seconds(dv));
    }
    if let (Some(to_f), Some(n_len)) = (to_opt, len_opt) {
        let denom = i64_to_f64_approx(i64::try_from(n_len.saturating_sub(1)).unwrap_or(1));
        return Ok(CalendarStep::Seconds((to_f - from_f) / denom));
    }
    Err(rt_err(
        "exactly two of 'to', 'by' and 'length.out' / 'along.with' must be specified",
    ))
}

/// Collects `seq.Date` values from `from_f` up to `to_f` using `date_at`, validating step direction.
///
/// # Arguments
/// * `from_f` - Start epoch day (`f64`).
/// * `to_f` - End epoch day (`f64`).
/// * `date_at` - Step evaluator `k -> epoch_day_f64`.
///
/// # Returns
/// Collected `Vec<EpochDays>`.
///
/// # Errors
/// Returns runtime error on zero stride or wrong sign in `by`.
fn collect_seq_date_to(
    from_f: f64,
    to_f: f64,
    date_at: impl Fn(usize) -> f64,
) -> RookResult<Vec<EpochDays>> {
    let step_dir = date_at(1) - from_f;
    if step_dir.abs() <= 0.0 && (to_f - from_f).abs() > 0.0 {
        return Err(rt_err("invalid '(to - from)/by'"));
    }
    if (to_f > from_f && step_dir < 0.0) || (to_f < from_f && step_dir > 0.0) {
        return Err(rt_err("wrong sign in 'by' argument"));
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
    Ok(out)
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
pub fn eval_seq_date(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let from_val =
        Vm::arg_by_tag_or_pos(args, "from", 0).ok_or_else(|| rt_err("'from' must be specified"))?;
    let from_date = eval_as_date(vm, &[(None, from_val.clone())])?;
    let from_f = single_finite_f64(&extract_constructed_doubles(&from_date))
        .ok_or_else(|| rt_err("'from' must be a finite Date of length 1"))?
        .floor();
    let from_i = f64_floor_to_i64(from_f).unwrap_or(0);

    let to_opt: Option<f64> = if let Some(tv) =
        Vm::arg_by_tag_or_pos(args, "to", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let td = eval_as_date(vm, &[(None, tv.clone())])?;
        let trd = single_finite_f64(&extract_constructed_doubles(&td))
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

    let by_arg = Vm::arg_by_tag_or_pos(args, "by", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let step = resolve_seq_date_step(by_arg, from_f, to_opt, len_opt)?;
    let start_civil = civil_from_days(from_i);
    let date_at = |k: usize| -> f64 {
        let ki = i64::try_from(k).unwrap_or(0);
        match step {
            CalendarStep::Seconds(df) => i64_to_f64_approx(ki).mul_add(df, from_f).floor(),
            CalendarStep::Days(dd) => {
                i64_to_f64_approx(from_i.saturating_add(ki.saturating_mul(dd)))
            }
            CalendarStep::Months(dm) => {
                i64_to_f64_approx(add_months_epoch_days(start_civil, ki.saturating_mul(dm)))
            }
        }
    };

    if let Some(n_len) = len_opt {
        let out: Vec<EpochDays> = (0..n_len)
            .map(|k| EpochDays::new(RDouble::from_f64(date_at(k))))
            .collect();
        return Ok(build_date_rval(&out, None));
    }
    let out = collect_seq_date_to(from_f, to_opt.unwrap_or(from_f), date_at)?;
    Ok(build_date_rval(&out, None))
}

/// Resolves the [`CalendarStep`] for `seq.POSIXt` from optional `by`, `to`, and `length.out`.
///
/// # Arguments
/// * `by_arg` - Optional `by` [`RVal`].
/// * `from_s` - Start timestamp in UTC epoch seconds.
/// * `to_opt` - Optional end timestamp in UTC epoch seconds.
/// * `len_opt` - Optional target sequence length (`>= 2`).
///
/// # Returns
/// Resolved [`CalendarStep`].
///
/// # Errors
/// Propagates invalid `by` coercion or unit errors.
fn resolve_seq_posix_step(
    by_arg: Option<&RVal>,
    from_s: f64,
    to_opt: Option<f64>,
    len_opt: Option<usize>,
) -> RookResult<CalendarStep> {
    let mut warns = Vec::new();
    if let Some(bv) = by_arg {
        if bv.typeof_str() == "character" {
            let s = to_chr_vec(bv)
                .unwrap_or_default()
                .first()
                .cloned()
                .flatten()
                .unwrap_or_default();
            return parse_calendar_step_str(&s, true);
        }
        if has_s3_class(bv, "difftime") {
            let unit = extract_difftime_unit(bv);
            let dv = to_dbl_vec(bv, &mut warns)?
                .first()
                .copied()
                .map_or(0.0, RDouble::to_f64);
            return Ok(CalendarStep::Seconds(dv * unit.seconds_per_unit()));
        }
        let dv = to_dbl_vec(bv, &mut warns)?
            .first()
            .copied()
            .map_or(0.0, RDouble::to_f64);
        return Ok(CalendarStep::Seconds(dv));
    }
    if let (Some(to_s), Some(n_len)) = (to_opt, len_opt) {
        let denom = i64_to_f64_approx(i64::try_from(n_len.saturating_sub(1)).unwrap_or(1));
        return Ok(CalendarStep::Seconds((to_s - from_s) / denom));
    }
    Ok(CalendarStep::Seconds(1.0))
}

/// Computes the `k`-th `POSIXct` epoch second in a `seq.POSIXt` sequence.
///
/// # Arguments
/// * `start_bdt` - Starting local [`BrokenDownTime`].
/// * `from_s` - Starting UTC epoch seconds.
/// * `step` - Active [`CalendarStep`].
/// * `tz` - Active timezone identifier.
/// * `k` - 0-based step index.
///
/// # Returns
/// UTC epoch seconds at step `k`.
#[must_use]
fn step_posix_instant(
    start_bdt: &BrokenDownTime,
    from_s: f64,
    step: CalendarStep,
    tz: &str,
    k: usize,
) -> f64 {
    let ki = i64::try_from(k).unwrap_or(0);
    match step {
        CalendarStep::Seconds(ds) => i64_to_f64_approx(ki).mul_add(ds, from_s),
        CalendarStep::Days(dd) => local_fields_to_utc_seconds(
            LocalCivilFields {
                year: i64::from(start_bdt.year_since_1900).saturating_add(1900),
                month1: i64::from(start_bdt.mon0).saturating_add(1),
                mday: i64::from(start_bdt.mday).saturating_add(ki.saturating_mul(dd)),
                hour: i64::from(start_bdt.hour),
                min: i64::from(start_bdt.min),
                sec: start_bdt.sec,
            },
            None,
            tz,
        )
        .unwrap_or(from_s),
        CalendarStep::Months(dm) => local_fields_to_utc_seconds(
            LocalCivilFields {
                year: i64::from(start_bdt.year_since_1900).saturating_add(1900),
                month1: i64::from(start_bdt.mon0)
                    .saturating_add(1)
                    .saturating_add(ki.saturating_mul(dm)),
                mday: i64::from(start_bdt.mday),
                hour: i64::from(start_bdt.hour),
                min: i64::from(start_bdt.min),
                sec: start_bdt.sec,
            },
            None,
            tz,
        )
        .unwrap_or(from_s),
    }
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
pub fn eval_seq_posixt(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let from_val =
        Vm::arg_by_tag_or_pos(args, "from", 0).ok_or_else(|| rt_err("'from' must be specified"))?;
    let from_ct = eval_as_posix(vm, &[(None, from_val.clone())], false)?;
    let tz = extract_tzone_str(&from_ct);
    let from_s = single_finite_f64(&extract_constructed_doubles(&from_ct))
        .ok_or_else(|| rt_err("'from' must be a finite POSIXt of length 1"))?;
    let from_rd = RDouble::from_f64(from_s);

    let to_opt: Option<f64> = if let Some(tv) =
        Vm::arg_by_tag_or_pos(args, "to", 1).filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        let t_ct = eval_as_posix(vm, &[(None, tv.clone())], false)?;
        let trd = single_finite_f64(&extract_constructed_doubles(&t_ct))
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
    let step = resolve_seq_posix_step(by_arg, from_s, to_opt, len_opt)?;
    let start_bdt = utc_seconds_to_broken_down(from_rd, &tz)
        .unwrap_or(None)
        .ok_or_else(|| rt_err("invalid 'from' timestamp"))?;

    if let Some(n_len) = len_opt {
        let out: Vec<EpochSeconds> = (0..n_len)
            .map(|k| {
                EpochSeconds::new(RDouble::from_f64(step_posix_instant(
                    &start_bdt, from_s, step, &tz, k,
                )))
            })
            .collect();
        return Ok(build_posixct_rval(&out, &tz, None));
    }

    let to_s = to_opt.ok_or_else(|| rt_err("missing 'to' or 'length.out' in 'seq.POSIXt'"))?;
    let step_dir = step_posix_instant(&start_bdt, from_s, step, &tz, 1) - from_s;
    if step_dir.abs() <= 0.0 && (to_s - from_s).abs() > 0.0 {
        return Err(rt_err("invalid '(to - from)/by'").into());
    }
    if (to_s > from_s && step_dir < 0.0) || (to_s < from_s && step_dir > 0.0) {
        return Err(rt_err("wrong sign in 'by' argument").into());
    }
    let mut out = Vec::new();
    let mut k = 0_usize;
    loop {
        let cur = step_posix_instant(&start_bdt, from_s, step, &tz, k);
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

/// Aligns the minimum value of `x` down to the requested calendar unit boundary day.
///
/// # Arguments
/// * `min_v` - Minimum finite epoch value in `x`.
/// * `cfg` - [`CutCalendarSpec`] options.
///
/// # Returns
/// Aligned start day in epoch days since `1970-01-01`.
///
/// # Errors
/// Propagates invalid timestamp conversion errors.
fn aligned_calendar_cut_start_day(min_v: f64, cfg: &CutCalendarSpec<'_>) -> RookResult<i64> {
    let min_day = if cfg.is_posix {
        let bdt = utc_seconds_to_broken_down(RDouble::from_f64(min_v), cfg.tz)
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
    let u_lower = cfg.spec.to_ascii_lowercase();
    let aligned = if u_lower.contains("year") {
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
        let back = if cfg.start_monday {
            (w0.saturating_add(6)).rem_euclid(7)
        } else {
            w0
        };
        min_day.saturating_sub(i64::from(back))
    } else {
        min_day
    };
    Ok(aligned)
}

/// Steps `eval_seq_date` from `aligned_start_day` past `max_v` to produce `Date` breakpoints.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `aligned_start_day` - Aligned initial epoch day.
/// * `max_v` - Maximum finite epoch day in `x`.
/// * `cfg` - [`CutCalendarSpec`] options.
///
/// # Returns
/// `Date` breakpoint [`RVal`].
fn build_date_cut_breakpoints(
    vm: &mut Vm,
    aligned_start_day: i64,
    max_v: f64,
    cfg: &CutCalendarSpec<'_>,
) -> RVal {
    let start_d = i64_to_f64_approx(aligned_start_day);
    let mut bps = vec![EpochDays::new(RDouble::from_f64(start_d))];
    let mut cur_d = start_d;
    let mut k = 1_usize;
    loop {
        if cur_d > max_v {
            break;
        }
        let len_i = RInteger::from_finite_i32(i32::try_from(k.saturating_add(1)).unwrap_or(2))
            .unwrap_or(RInteger::ONE);
        let seq_k = eval_seq_date(
            vm,
            &[
                (
                    Some("from".to_owned()),
                    build_date_rval(&[EpochDays::new(RDouble::from_f64(start_d))], None),
                ),
                (Some("by".to_owned()), RVal::scalar_str(cfg.spec.to_owned())),
                (Some("length.out".to_owned()), RVal::scalar_int(len_i)),
            ],
            cfg.env_id,
        )
        .unwrap_or(RVal::Null);
        let sv = extract_constructed_doubles(&seq_k);
        cur_d = sv.last().copied().map_or(max_v + 1.0, RDouble::to_f64);
        bps.push(EpochDays::new(RDouble::from_f64(cur_d)));
        k = k.saturating_add(1);
    }
    build_date_rval(&bps, None)
}

/// Generates calendar breakpoint vectors (`POSIXct` or `Date`) spanning all finite values in `x_nums`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_nums` - Coerced numeric epoch values of `x`.
/// * `cfg` - [`CutCalendarSpec`] options.
///
/// # Returns
/// `POSIXct` or `Date` breakpoint [`RVal`].
///
/// # Errors
/// Returns runtime error when `x` has no finite values or `spec` is invalid.
fn build_calendar_cut_breakpoints(
    vm: &mut Vm,
    x_nums: &[RDouble],
    cfg: &CutCalendarSpec<'_>,
) -> FlowResult<RVal> {
    let step = parse_calendar_step_str(cfg.spec, cfg.is_posix)?;
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &d in x_nums {
        if !d.is_na_or_nan() && d.to_f64().is_finite() {
            min_v = min_v.min(d.to_f64());
            max_v = max_v.max(d.to_f64());
        }
    }
    if !min_v.is_finite() {
        return Err(rt_err("cannot cut when 'x' contains no finite values").into());
    }

    let aligned_start_day = aligned_calendar_cut_start_day(min_v, cfg)?;
    if !cfg.is_posix {
        return Ok(build_date_cut_breakpoints(
            vm,
            aligned_start_day,
            max_v,
            cfg,
        ));
    }

    let start_s = match step {
        CalendarStep::Seconds(ds) => {
            let step_abs = ds.abs().max(1.0);
            (min_v / step_abs).floor() * step_abs
        }
        CalendarStep::Days(_) | CalendarStep::Months(_) => {
            let acd = civil_from_days(aligned_start_day);
            local_fields_to_utc_seconds(
                LocalCivilFields {
                    year: acd.year,
                    month1: i64::from(acd.month),
                    mday: i64::from(acd.day),
                    hour: 0,
                    min: 0,
                    sec: 0.0,
                },
                None,
                cfg.tz,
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
        let len_i = RInteger::from_finite_i32(i32::try_from(k.saturating_add(1)).unwrap_or(2))
            .unwrap_or(RInteger::ONE);
        let seq_two = eval_seq_posixt(
            vm,
            &[
                (
                    Some("from".to_owned()),
                    build_posixct_rval(
                        &[EpochSeconds::new(RDouble::from_f64(start_s))],
                        cfg.tz,
                        None,
                    ),
                ),
                (Some("by".to_owned()), RVal::scalar_str(cfg.spec.to_owned())),
                (Some("length.out".to_owned()), RVal::scalar_int(len_i)),
            ],
            cfg.env_id,
        )
        .unwrap_or(RVal::Null);
        let sv = extract_constructed_doubles(&seq_two);
        cur_s = sv.last().copied().map_or(max_v + 1.0, RDouble::to_f64);
        bps.push(EpochSeconds::new(RDouble::from_f64(cur_s)));
        k = k.saturating_add(1);
    }
    Ok(build_posixct_rval(&bps, cfg.tz, None))
}

/// Dispatches resolved numeric breakpoints and labels to `cut.default` for `cut.Date` / `cut.POSIXt`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_nums` - Coerced numeric values of `x`.
/// * `bp_rval` - Resolved `Date` or `POSIXct` breakpoints [`RVal`].
/// * `labels_opt` - Optional `labels` argument.
/// * `right_closed` - `right` flag.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Discretized factor [`RVal`].
///
/// # Errors
/// Propagates `< 2` breakpoints or `cut.default` validation errors.
fn finish_temporal_cut(
    vm: &mut Vm,
    x_nums: Vec<RDouble>,
    bp_rval: &RVal,
    labels_opt: Option<&RVal>,
    right_closed: bool,
    env_id: u32,
) -> FlowResult<RVal> {
    let bp_nums = extract_constructed_doubles(bp_rval);
    if bp_nums.len() < 2 {
        return Err(rt_err("'breaks' must contain at least two breakpoints").into());
    }
    let bp_labels_all = to_chr_vec(bp_rval).unwrap_or_default();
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

/// Evaluates `cut.Date` (`is_posix = false`) and `cut.POSIXt` (`is_posix = true`).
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
        let cfg = CutCalendarSpec {
            spec: &spec,
            tz: &tz,
            is_posix,
            start_monday,
            env_id,
        };
        build_calendar_cut_breakpoints(vm, &x_nums, &cfg)?
    } else if is_posix {
        eval_as_posix(vm, &[(None, breaks_val.clone())], false)?
    } else {
        eval_as_date(vm, &[(None, breaks_val.clone())])?
    };

    finish_temporal_cut(vm, x_nums, &bp_rval, labels_opt, right_closed, env_id)
}
