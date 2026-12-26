// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room R 4.6 temporal and calendar types (`rook-eval-data::temporal`).
//!
//! Implements `Date`, `POSIXct`, `POSIXlt`, `difftime`, `strptime`/`strftime`,
//! pure-Rust Howard-Hinnant proleptic Gregorian arithmetic, IANA timezone/DST
//! offset tables, and hexagonal `ClockPort` timing (`Sys.Date`, `Sys.time`,
//! `proc.time`, `system.time`).

/// Howard Hinnant `CivilDate` proleptic Gregorian calendar math, `TzOffsetInfo`, `BrokenDownTime`, and IANA DST rules.
///
pub mod civil_tz;
/// `as.Date*()`, `eval_as_posix`, `as.POSIXct*()`, `as.POSIXlt*()`, and `POSIXlt` component extraction.
///
pub mod date_posix;
/// `difftime()`, `as.difftime()`, `units*`, `seq.Date()`, `seq.POSIXt()`, `cut.Date()`, `cut.POSIXt()`, and calendar extractors.
///
pub mod difftime_seq;
/// Clean-room `strptime()` parser and `strftime()` / `format.Date()` / `format.POSIX*()` formatters.
///
pub mod strptime_strftime;
/// Low-level `strptime` token consumers and `StrptimeFields` accumulator.
///
mod strptime_tokens;
/// Calendar extractors (`weekdays`, `months`, `quarters`, `julian`), `Summary`, `c`, `mean`, and vector methods.
///
mod temporal_methods;
/// Temporal S3 `Ops` and `Math` group generics.
///
mod temporal_ops;

pub use civil_tz::{
    BrokenDownTime, CivilDate, LocalCivilFields, TzOffsetInfo, civil_from_days, day_of_year0,
    days_from_civil, days_in_month, f64_floor_to_i64, is_leap_year, local_fields_to_utc_seconds,
    resolve_tz_offset, utc_seconds_to_broken_down, validate_civil_date, weekday_sunday0,
};
pub use date_posix::{
    DecodedPosixlt, build_posixlt_rval, eval_as_date, eval_as_posix, extract_difftime_unit,
    extract_tzone_str, posixlt_to_epoch_seconds,
};
pub use difftime_seq::{
    eval_as_difftime_builtin, eval_calendar_extractor, eval_combine_temporal, eval_cut_temporal,
    eval_difftime_builtin, eval_julian_builtin, eval_math_temporal, eval_mean_temporal,
    eval_ops_date, eval_ops_difftime, eval_ops_posixt, eval_seq_date, eval_seq_posixt,
    eval_summary_temporal, rescale_difftime_units,
};
pub use rook_eval_core::core_types::{
    ClockPort, ClockSnapshot, FixedClockAdapter, SystemClockAdapter, build_date_rval,
    build_difftime_rval, build_posixct_rval, build_proc_time_rval, has_s3_class, posixlt_obs_len,
};
pub use strptime_strftime::{
    eval_strftime_or_format, eval_strptime_builtin, format_date_vec_default,
    format_posixt_vec_default, format_strftime_one, parse_strptime_one,
};

use core::fmt::Write as _;
use date_posix::eval_as_data_frame_temporal;
use rook_core::{EpochDays, EpochSeconds, RDouble};
use rook_eval_core::coerce::to_dbl_vec;
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{EvalOutput, FlowResult, RVal};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use temporal_methods::{eval_difftime_method_builtin, eval_temporal_subset_or_posixlt_method};

/// Returns `true` when `name` is a temporal, calendar, `POSIXct`/`POSIXlt`, `difftime`, or clock builtin.
///
/// # Arguments
/// * `name` - Candidate builtin or S3 method name.
///
/// # Returns
/// `true` iff `name` is handled by [`eval_temporal_builtin`].
#[must_use]
pub fn is_temporal_builtin(name: &str) -> bool {
    matches!(
        name,
        "Sys.Date"
            | "Sys.time"
            | "Sys.timezone"
            | "proc.time"
            | "print.proc_time"
            | "system.time"
            | "as.Date"
            | "as.Date.default"
            | "as.Date.character"
            | "as.Date.numeric"
            | "as.Date.POSIXct"
            | "as.Date.POSIXlt"
            | "as.Date.Date"
            | "format.Date"
            | "as.character.Date"
            | "print.Date"
            | "as.data.frame.Date"
            | "seq.Date"
            | "cut.Date"
            | "weekdays"
            | "months"
            | "quarters"
            | "julian"
            | "[.Date"
            | "[[.Date"
            | "c.Date"
            | "mean.Date"
            | "Math.Date"
            | "Summary.Date"
            | "Ops.Date"
            | "as.POSIXct"
            | "as.POSIXct.default"
            | "as.POSIXct.POSIXlt"
            | "as.POSIXct.Date"
            | "as.POSIXct.numeric"
            | "as.POSIXct.character"
            | "as.POSIXlt"
            | "as.POSIXlt.default"
            | "as.POSIXlt.POSIXct"
            | "as.POSIXlt.Date"
            | "as.POSIXlt.numeric"
            | "as.POSIXlt.character"
            | "strptime"
            | "strftime"
            | "format.POSIXct"
            | "format.POSIXlt"
            | "as.character.POSIXt"
            | "print.POSIXct"
            | "print.POSIXlt"
            | "as.data.frame.POSIXct"
            | "as.data.frame.POSIXlt"
            | "as.double.POSIXlt"
            | "length.POSIXlt"
            | "is.na.POSIXlt"
            | "[.POSIXct"
            | "[[.POSIXct"
            | "[.POSIXlt"
            | "[[.POSIXlt"
            | "seq.POSIXt"
            | "cut.POSIXt"
            | "c.POSIXct"
            | "c.POSIXlt"
            | "mean.POSIXct"
            | "mean.POSIXlt"
            | "Summary.POSIXct"
            | "Summary.POSIXlt"
            | "Ops.POSIXt"
            | "difftime"
            | "as.difftime"
            | "units"
            | "units<-"
            | "format.difftime"
            | "print.difftime"
            | "as.double.difftime"
            | "as.data.frame.difftime"
            | "[.difftime"
            | "c.difftime"
            | "mean.difftime"
            | "Math.difftime"
            | "Summary.difftime"
            | "Ops.difftime"
    )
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

/// Evaluates `system.time(expr, gcFirst = TRUE)` without pre-evaluating `expr` before timer start.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `raw_args` - Unevaluated `(optional_tag, expr_rval)` call arguments.
/// * `env_id` - Caller lexical environment id.
///
/// # Returns
/// `"proc_time"` [`EvalOutput`].
///
/// # Errors
/// Propagates `gcFirst` or `expr` evaluation errors.
pub fn eval_system_time_special(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let expr = Vm::arg_by_tag_or_pos(raw_args, "expr", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let gc_first = if let Some(gc_expr) = Vm::arg_by_tag_or_pos(raw_args, "gcFirst", 1) {
        let gv = vm.eval_expr(gc_expr, env_id)?.value;
        vm.eval_scalar_cond(&gv)?
    } else {
        true
    };
    if gc_first {
        vm.collect_garbage(&[&expr]);
    }
    let t0 = vm.clock.now();
    let _ = vm.eval_expr(&expr, env_id)?;
    let t1 = vm.clock.now();
    let pt = build_proc_time_rval(
        (t1.user_cpu_secs - t0.user_cpu_secs).max(0.0),
        (t1.sys_cpu_secs - t0.sys_cpu_secs).max(0.0),
        (t1.elapsed_secs - t0.elapsed_secs).max(0.0),
    );
    Ok(EvalOutput::vis(pt))
}

/// Dispatches clock and process timing builtins (`Sys.Date`, `Sys.time`, `Sys.timezone`, `proc.time`, `system.time`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Clock builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
fn eval_clock_builtin(vm: &mut Vm, name: &str, args: &[(Option<String>, RVal)]) -> EvalOutput {
    match name {
        "Sys.Date" => {
            let snap = vm.clock.now();
            let days = (snap.wall_epoch_seconds / 86_400.0).floor();
            EvalOutput::vis(build_date_rval(
                &[EpochDays::new(RDouble::from_f64(days))],
                None,
            ))
        }
        "Sys.time" => {
            let snap = vm.clock.now();
            EvalOutput::vis(build_posixct_rval(
                &[EpochSeconds::new(RDouble::from_f64(
                    snap.wall_epoch_seconds,
                ))],
                "",
                None,
            ))
        }
        "Sys.timezone" => EvalOutput::vis(RVal::scalar_str("UTC")),
        "proc.time" => {
            let snap = vm.clock.now();
            EvalOutput::vis(build_proc_time_rval(
                snap.user_cpu_secs,
                snap.sys_cpu_secs,
                snap.elapsed_secs,
            ))
        }
        "print.proc_time" => eval_print_proc_time(vm, args),
        _ => {
            let t0 = vm.clock.now();
            let t1 = vm.clock.now();
            EvalOutput::vis(build_proc_time_rval(
                (t1.user_cpu_secs - t0.user_cpu_secs).max(0.0),
                (t1.sys_cpu_secs - t0.sys_cpu_secs).max(0.0),
                (t1.elapsed_secs - t0.elapsed_secs).max(0.0),
            ))
        }
    }
}

/// Attempts S3 method dispatch on `x` when `name` equals `generic_name` and `x` is an S3 object.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Invoked builtin name.
/// * `generic_name` - S3 generic name (`"as.Date"`, `"as.POSIXct"`, `"as.POSIXlt"`).
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `Some(FlowResult)` if a user S3 method matched, else `None`.
fn try_dispatch_s3_coercion(
    vm: &mut Vm,
    name: &str,
    generic_name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> Option<FlowResult> {
    if name != generic_name {
        return None;
    }
    let first = Vm::arg_by_tag_or_pos(args, "x", 0).filter(|v| v.is_object())?;
    let (mname, mfn, rem) = vm.find_s3_op_or_group(generic_name, None, first, env_id)?;
    let ctx = S3ActiveContext {
        generic: generic_name.to_owned(),
        method_name: mname,
        remaining_classes: rem,
        forwarded_args: args.to_vec(),
        search_env: env_id,
    };
    Some(vm.invoke_s3_method_with_ctx(mfn, ctx))
}

/// Dispatches `as.Date*`, `as.POSIXct*`, `as.POSIXlt*`, `strptime`, `strftime`, `format.*`, and `print.Date` / `print.POSIX*`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin or S3 method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates temporal parse or coercion errors.
fn eval_coercion_format_print_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "as.Date" | "as.Date.default" | "as.Date.character" | "as.Date.numeric"
        | "as.Date.POSIXct" | "as.Date.POSIXlt" | "as.Date.Date" => {
            if let Some(res) = try_dispatch_s3_coercion(vm, name, "as.Date", args, env_id) {
                return res;
            }
            Ok(EvalOutput::vis(eval_as_date(vm, args)?))
        }
        "format.Date" | "as.character.Date" => {
            Ok(EvalOutput::vis(eval_strftime_or_format(vm, args, true)?))
        }
        "print.Date" => {
            let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            if x.r_len_u64() == 0 {
                vm.emit_stdout_str("Date of length 0\n");
            } else {
                let formatted = eval_strftime_or_format(vm, &[(None, x.clone())], true)?;
                let s = format_rval_for_print(&formatted);
                vm.emit_stdout_str(&format!("{s}\n"));
            }
            Ok(EvalOutput::invis(x))
        }
        "as.POSIXct"
        | "as.POSIXct.default"
        | "as.POSIXct.POSIXlt"
        | "as.POSIXct.Date"
        | "as.POSIXct.numeric"
        | "as.POSIXct.character" => {
            if let Some(res) = try_dispatch_s3_coercion(vm, name, "as.POSIXct", args, env_id) {
                return res;
            }
            Ok(EvalOutput::vis(eval_as_posix(vm, args, false)?))
        }
        "as.POSIXlt"
        | "as.POSIXlt.default"
        | "as.POSIXlt.POSIXct"
        | "as.POSIXlt.Date"
        | "as.POSIXlt.numeric"
        | "as.POSIXlt.character" => {
            if let Some(res) = try_dispatch_s3_coercion(vm, name, "as.POSIXlt", args, env_id) {
                return res;
            }
            Ok(EvalOutput::vis(eval_as_posix(vm, args, true)?))
        }
        "strptime" => Ok(EvalOutput::vis(eval_strptime_builtin(args)?)),
        "strftime" | "format.POSIXct" | "format.POSIXlt" | "as.character.POSIXt" => {
            Ok(EvalOutput::vis(eval_strftime_or_format(vm, args, false)?))
        }
        _ => {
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
                vm.emit_stdout_str(&format!("{cls_lbl} of length 0\n"));
            } else {
                let formatted = eval_strftime_or_format(
                    vm,
                    &[
                        (Some("x".to_owned()), x.clone()),
                        (Some("usetz".to_owned()), RVal::scalar_bool(true)),
                    ],
                    false,
                )?;
                let s = format_rval_for_print(&formatted);
                vm.emit_stdout_str(&format!("{s}\n"));
            }
            Ok(EvalOutput::invis(x))
        }
    }
}

/// Dispatches temporal S3 group generics (`Ops`, `Math`, `Summary`) and `c.*` / `mean.*` methods.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - S3 method name.
/// * `active_op` - Active `.Generic` operator/function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates operator or coercion errors.
fn eval_temporal_group_or_summary_method(
    vm: &Vm,
    name: &str,
    active_op: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let val = match name {
        "Ops.Date" => eval_ops_date(vm, active_op, args)?,
        "Ops.POSIXt" => eval_ops_posixt(vm, active_op, args)?,
        "Ops.difftime" => eval_ops_difftime(active_op, args)?,
        "Math.Date" => eval_math_temporal(active_op, args, false)?,
        "Math.difftime" => eval_math_temporal(active_op, args, true)?,
        "Summary.Date" => eval_summary_temporal(vm, active_op, "Date", args)?,
        "Summary.POSIXct" => eval_summary_temporal(vm, active_op, "POSIXct", args)?,
        "Summary.POSIXlt" => eval_summary_temporal(vm, active_op, "POSIXlt", args)?,
        "Summary.difftime" => eval_summary_temporal(vm, active_op, "difftime", args)?,
        "c.Date" => eval_combine_temporal(vm, "Date", args)?,
        "c.POSIXct" => eval_combine_temporal(vm, "POSIXct", args)?,
        "c.POSIXlt" => eval_combine_temporal(vm, "POSIXlt", args)?,
        "c.difftime" => eval_combine_temporal(vm, "difftime", args)?,
        "mean.Date" => eval_mean_temporal(vm, "Date", args)?,
        "mean.POSIXct" => eval_mean_temporal(vm, "POSIXct", args)?,
        "mean.POSIXlt" => eval_mean_temporal(vm, "POSIXlt", args)?,
        _ => eval_mean_temporal(vm, "difftime", args)?,
    };
    Ok(EvalOutput::vis(val))
}

/// Dispatches all Phase 3.3 temporal, calendar, `POSIXct`/`POSIXlt`, `difftime`, and clock builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin or S3 method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates [`rook_error::RookError::TemporalParseInvalid`] (`E1102`) or runtime validation errors.
pub fn eval_temporal_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    if matches!(
        name,
        "Sys.Date" | "Sys.time" | "Sys.timezone" | "proc.time" | "print.proc_time" | "system.time"
    ) {
        return Ok(eval_clock_builtin(vm, name, args));
    }

    if matches!(
        name,
        "as.Date"
            | "as.Date.default"
            | "as.Date.character"
            | "as.Date.numeric"
            | "as.Date.POSIXct"
            | "as.Date.POSIXlt"
            | "as.Date.Date"
            | "format.Date"
            | "as.character.Date"
            | "print.Date"
            | "as.POSIXct"
            | "as.POSIXct.default"
            | "as.POSIXct.POSIXlt"
            | "as.POSIXct.Date"
            | "as.POSIXct.numeric"
            | "as.POSIXct.character"
            | "as.POSIXlt"
            | "as.POSIXlt.default"
            | "as.POSIXlt.POSIXct"
            | "as.POSIXlt.Date"
            | "as.POSIXlt.numeric"
            | "as.POSIXlt.character"
            | "strptime"
            | "strftime"
            | "format.POSIXct"
            | "format.POSIXlt"
            | "as.character.POSIXt"
            | "print.POSIXct"
            | "print.POSIXlt"
    ) {
        return eval_coercion_format_print_builtin(vm, name, args, env_id);
    }

    match name {
        "seq.Date" => Ok(EvalOutput::vis(eval_seq_date(vm, args, env_id)?)),
        "cut.Date" => Ok(EvalOutput::vis(eval_cut_temporal(vm, args, false, env_id)?)),
        "weekdays" | "months" | "quarters" => {
            Ok(EvalOutput::vis(eval_calendar_extractor(vm, name, args)?))
        }
        "julian" => Ok(EvalOutput::vis(eval_julian_builtin(vm, args)?)),
        "seq.POSIXt" => Ok(EvalOutput::vis(eval_seq_posixt(vm, args, env_id)?)),
        "cut.POSIXt" => Ok(EvalOutput::vis(eval_cut_temporal(vm, args, true, env_id)?)),
        "difftime" => Ok(EvalOutput::vis(eval_difftime_builtin(vm, args)?)),
        "as.difftime" => Ok(EvalOutput::vis(eval_as_difftime_builtin(args)?)),
        "units" | "units<-" | "format.difftime" | "print.difftime" | "as.double.difftime" => {
            eval_difftime_method_builtin(vm, name, args)
        }
        "as.data.frame.Date"
        | "as.data.frame.POSIXct"
        | "as.data.frame.POSIXlt"
        | "as.data.frame.difftime" => Ok(EvalOutput::vis(eval_as_data_frame_temporal(args)?)),
        "as.double.POSIXlt" | "length.POSIXlt" | "is.na.POSIXlt" | "[.Date" | "[.POSIXct"
        | "[.difftime" | "[[.Date" | "[[.POSIXct" | "[.POSIXlt" | "[[.POSIXlt" => {
            eval_temporal_subset_or_posixlt_method(name, args)
        }
        _ => {
            let active_op = vm
                .builtin_s3_generic_stack
                .last()
                .cloned()
                .unwrap_or_default();
            eval_temporal_group_or_summary_method(vm, name, &active_op, args)
        }
    }
}
