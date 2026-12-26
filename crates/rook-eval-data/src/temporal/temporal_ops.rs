// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Temporal S3 `Ops` and `Math` group generics (`Ops.Date`, `Ops.POSIXt`, `Ops.difftime`, `Math.Date`, `Math.difftime`).

use super::date_posix::{
    eval_as_date, eval_as_posix, extract_constructed_doubles, extract_difftime_unit,
    extract_tzone_str,
};
use super::strptime_strftime::parse_strptime_one;
use rook_core::{EpochDays, EpochSeconds, RDouble, RLogical, TimeUnit};
use rook_error::RookResult;
use rook_eval_core::arith::{round_half_even, signif_half_even};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::{
    build_date_rval, build_difftime_rval, build_posixct_rval, has_s3_class,
};
use rook_eval_core::value::{FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;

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
        return Ok(compare_recycled_dbl(
            op,
            &extract_constructed_doubles(&d1),
            &extract_constructed_doubles(&d2),
        ));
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
        return Ok(compare_recycled_dbl(
            op,
            &extract_constructed_doubles(&c1),
            &extract_constructed_doubles(&c2),
        ));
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

/// Evaluates binary arithmetic (`+`, `-`, `*`, `/`) on `"difftime"` operands.
///
/// # Arguments
/// * `op` - Binary arithmetic operator symbol.
/// * `e1` - Left operand [`RVal`].
/// * `e2` - Right operand [`RVal`].
///
/// # Returns
/// Resulting `"difftime"` or numeric ratio [`RVal`].
///
/// # Errors
/// Returns runtime error on `difftime * difftime`, `numeric / difftime`, or unsupported operators.
fn eval_binary_arith_difftime(op: &str, e1: &RVal, e2: &RVal) -> RookResult<RVal> {
    let mut warns = Vec::new();
    let d1_is_dt = has_s3_class(e1, "difftime");
    let d2_is_dt = has_s3_class(e2, "difftime");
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
            Ok(build_difftime_rval(
                zip_recycled_dbl(&v1, &v2, RDouble::r_mul),
                unit,
                None,
            ))
        }
        "/" => {
            if !d1_is_dt {
                return Err(rt_err(
                    "second argument of '/' cannot be a \"difftime\" object",
                ));
            }
            if d2_is_dt {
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
            Ok(build_difftime_rval(
                zip_recycled_dbl(&v1, &v2, RDouble::r_div),
                unit,
                None,
            ))
        }
        _ => Err(rt_err(format!(
            "'{op}' not defined for \"difftime\" objects"
        ))),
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
    if matches!(op, "<" | "<=" | ">" | ">=" | "==" | "!=") {
        let s1 = if has_s3_class(e1, "difftime") {
            extract_difftime_unit(e1).seconds_per_unit()
        } else {
            1.0
        };
        let s2 = if has_s3_class(e2, "difftime") {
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
    eval_binary_arith_difftime(op, e1, e2)
}

/// Evaluates cumulative `Math.difftime` operations (`cumsum`, `cummax`, `cummin`) over [`RDouble`] elements.
///
/// # Arguments
/// * `op` - `"cumsum"`, `"cummax"`, or `"cummin"`.
/// * `dbls` - Input [`RDouble`] vector.
///
/// # Returns
/// Accumulated `Vec<RDouble>`.
#[must_use]
fn eval_cumulative_difftime_math(op: &str, dbls: Vec<RDouble>) -> Vec<RDouble> {
    if op == "cumsum" {
        let mut acc = 0.0_f64;
        let mut seen_na = false;
        return dbls
            .into_iter()
            .map(|d| {
                if seen_na || d.is_na_or_nan() {
                    seen_na = true;
                    RDouble::NA
                } else {
                    acc += d.to_f64();
                    RDouble::from_f64(acc)
                }
            })
            .collect();
    }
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

/// Evaluates `Math.Date` (`floor`, `ceiling`, `trunc`, `round`, `signif`) and `Math.difftime`.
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

    let out: Vec<RDouble> = if matches!(op, "cumsum" | "cummax" | "cummin") {
        eval_cumulative_difftime_math(op, dbls)
    } else {
        dbls.into_iter()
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
            .collect()
    };

    if is_difftime {
        Ok(build_difftime_rval(out, extract_difftime_unit(x), names))
    } else {
        let days: Vec<EpochDays> = out.into_iter().map(EpochDays::new).collect();
        Ok(build_date_rval(&days, names))
    }
}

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
/// Returns [`rook_error::RookError::TemporalParseInvalid`] (`E1102`) on unrecognized unit names.
pub(super) fn parse_optional_time_unit(units_opt: Option<&RVal>) -> RookResult<Option<TimeUnit>> {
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
