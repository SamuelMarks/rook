// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Calendar extractors (`weekdays`, `months`, `quarters`, `julian`), `Summary`, `c`, `mean`, and temporal vector methods.

use super::civil_tz::utc_seconds_to_broken_down;
use super::date_posix::{
    build_posixlt_rval, eval_as_date, eval_as_posix, extract_constructed_doubles,
    extract_difftime_unit, extract_tzone_str, posixlt_to_epoch_seconds,
};
use super::strptime_strftime::{MON_ABBR, MON_FULL, WDAY_ABBR, WDAY_FULL};
use super::temporal_ops::{parse_optional_time_unit, rescale_difftime_units};
use core::fmt::Write as _;
use rook_core::{EpochDays, EpochSeconds, RDouble, RInteger, RLogical, TimeUnit};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec};
use rook_eval_core::core_types::{
    build_date_rval, build_difftime_rval, build_posixct_rval, has_s3_class, posixlt_obs_len,
};
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::subset::{eval_subset_double, eval_subset_single};
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_core::seq::i64_to_f64_approx;
use std::collections::BTreeMap;
use std::rc::Rc;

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
                _ => format!("Q{}", bdt.mon0.div_euclid(3).saturating_add(1)),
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

/// Evaluates `julian(x, origin = as.Date("1970-01-01"))` returning days elapsed since `origin`.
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

/// Flattens and unit-normalizes input vectors for `Summary.<temporal>`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cls` - Target temporal class (`"Date"`, `"POSIXct"`, `"POSIXlt"`, `"difftime"`).
/// * `raw_items` - Positional operands excluding `na.rm`.
/// * `first_unit` - Reference [`TimeUnit`] for `"difftime"`.
///
/// # Returns
/// Flattened `Vec<RDouble>`.
///
/// # Errors
/// Propagates element coercion errors.
fn collect_summary_temporal_doubles(
    vm: &Vm,
    cls: &str,
    raw_items: &[&RVal],
    first_unit: TimeUnit,
) -> FlowResult<Vec<RDouble>> {
    let mut warns = Vec::new();
    let mut flat = Vec::new();
    for &item in raw_items {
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
    Ok(flat)
}

/// Wraps a `Vec<RDouble>` back into the requested temporal class (`Date`, `POSIXct`, `POSIXlt`, `difftime`).
///
/// # Arguments
/// * `cls` - Target temporal class name.
/// * `vals` - Underlying [`RDouble`] elements.
/// * `tz` - Timezone identifier for `POSIXct` / `POSIXlt`.
/// * `unit` - [`TimeUnit`] for `difftime`.
/// * `names` - Optional element names.
///
/// # Returns
/// Wrapped temporal [`RVal`].
#[must_use]
fn wrap_temporal_doubles(
    cls: &str,
    vals: Vec<RDouble>,
    tz: &str,
    unit: TimeUnit,
    names: Option<Vec<Option<String>>>,
) -> RVal {
    match cls {
        "Date" => {
            let days: Vec<EpochDays> = vals.into_iter().map(EpochDays::new).collect();
            build_date_rval(&days, names)
        }
        "POSIXlt" => {
            let mut bdts = Vec::with_capacity(vals.len());
            for d in vals {
                bdts.push(utc_seconds_to_broken_down(d, tz).unwrap_or(None));
            }
            build_posixlt_rval(&bdts, tz, names)
        }
        "POSIXct" => {
            let secs: Vec<EpochSeconds> = vals.into_iter().map(EpochSeconds::new).collect();
            build_posixct_rval(&secs, tz, names)
        }
        _ => build_difftime_rval(vals, unit, names),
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
/// Returns runtime error on unsupported reductions (`sum` on `Date`/`POSIXt`, `prod`/`any`/`all`).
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
    let flat = collect_summary_temporal_doubles(vm, cls, &raw_items, first_unit)?;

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
    Ok(wrap_temporal_doubles(
        cls, scalars, &first_tz, first_unit, None,
    ))
}

/// Appends combined R `c()` element names for one argument chunk into `out_names`.
///
/// # Arguments
/// * `out_names` - Destination name vector.
/// * `tag` - Optional outer call argument tag.
/// * `in_nms` - Optional inner element names of the argument vector.
/// * `elem_len` - Number of elements in the argument vector.
///
/// # Returns
/// `true` if at least one non-empty name was produced.
fn push_combined_names(
    out_names: &mut Vec<Option<String>>,
    tag: Option<&str>,
    in_nms: Option<&[Option<String>]>,
    elem_len: usize,
) -> bool {
    let mut any_named = false;
    let clean_tag = tag.filter(|s| !s.is_empty());
    for idx in 0..elem_len {
        let inner = in_nms
            .and_then(|n| n.get(idx))
            .cloned()
            .flatten()
            .filter(|s| !s.is_empty());
        let nm = match (clean_tag, inner) {
            (Some(outer), Some(in_s)) => {
                any_named = true;
                Some(format!("{outer}.{in_s}"))
            }
            (Some(outer), None) => {
                any_named = true;
                if elem_len > 1 {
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
    any_named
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
        if push_combined_names(
            &mut out_names,
            tag.as_deref(),
            in_nms.as_deref(),
            coerced_dbls.len(),
        ) {
            any_named = true;
        }
        vals.extend(coerced_dbls);
    }

    Ok(wrap_temporal_doubles(
        cls,
        vals,
        &first_tz,
        first_unit,
        any_named.then_some(out_names),
    ))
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
        let cf = i64_to_f64_approx(i64::try_from(cnt).unwrap_or(1));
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

/// Evaluates `print.difftime(x, ...)` writing `"Time difference(s) ..."` to `vm.stdout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
fn eval_print_difftime(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let unit = extract_difftime_unit(&x).as_r_str();
    let len = x.r_len_u64();
    if len == 0 {
        let _ = writeln!(vm.stdout, "Time differences in {unit}\nnumeric(0)");
    } else if len == 1 {
        let val_opt = to_chr_vec(&x)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten();
        let _ = writeln!(
            vm.stdout,
            "Time difference of {} {unit}",
            val_opt.as_deref().unwrap_or("NA")
        );
    } else {
        let mut plain = x.clone();
        let mut dummy = 0_u64;
        let _ = plain.attrs_mut(&mut dummy).map(|at| {
            at.class = None;
            at.custom.remove("units");
        });
        let _ = writeln!(
            vm.stdout,
            "Time differences in {unit}\n{}",
            format_rval_for_print(&plain)
        );
    }
    EvalOutput::invis(x)
}

/// Evaluates `units`, `units<-`, `format.difftime`, `print.difftime`, and `as.double.difftime`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates unit validation or coercion errors.
pub(super) fn eval_difftime_method_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    match name {
        "units" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            if !has_s3_class(x, "difftime") {
                return Err(rt_err("'units' is only supported on \"difftime\" objects").into());
            }
            Ok(EvalOutput::vis(RVal::scalar_str(
                extract_difftime_unit(x).as_r_str(),
            )))
        }
        "units<-" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0)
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
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let unit = extract_difftime_unit(x);
            let names = x.attrs().and_then(|a| a.names.clone());
            let chrs: Vec<Option<String>> = to_chr_vec(x)?
                .into_iter()
                .map(|o| {
                    Some(format!(
                        "{} {}",
                        o.as_deref().unwrap_or("NA"),
                        unit.as_r_str()
                    ))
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
        "print.difftime" => Ok(eval_print_difftime(vm, args)),
        _ => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let rescaled = if let Some(new_u) =
                parse_optional_time_unit(Vm::arg_by_tag_or_pos(args, "units", 1))?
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
    }
}

/// Evaluates `[` / `[[` subsetting and `POSIXlt` structural methods (`as.double.POSIXlt`, `length.POSIXlt`, `is.na.POSIXlt`).
///
/// # Arguments
/// * `name` - Builtin method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates out-of-bounds subsetting or malformed `POSIXlt` errors.
pub(super) fn eval_temporal_subset_or_posixlt_method(
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    match name {
        "as.double.POSIXlt" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let (secs, _, _) = posixlt_to_epoch_seconds(x)?;
            let raw: Vec<RDouble> = secs.into_iter().map(EpochSeconds::raw).collect();
            Ok(EvalOutput::vis(RVal::dbl_vec(raw)))
        }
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
        _ => {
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
    }
}
