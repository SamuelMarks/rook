// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `Date`, `POSIXct`, and `POSIXlt` constructors, extractors, and `as.Date*` / `as.POSIX*` coercions.

use super::civil_tz::{
    BrokenDownTime, LocalCivilFields, days_from_civil, is_pure_utc_zone,
    local_fields_to_utc_seconds, resolve_tz_offset, utc_seconds_to_broken_down,
};
use super::strptime_strftime::parse_strptime_one;
use crate::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use rook_core::{EpochDays, EpochSeconds, RDouble, RInteger, TimeUnit};
use rook_error::{RookError, RookResult};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::core_types::{
    build_date_rval, build_posixct_rval, has_s3_class, posixlt_obs_len,
};
use rook_eval_core::value::{AtomicStorage, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_core::seq::i64_to_f64_approx;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Reconstructed `(epoch_seconds, timezone_name, element_names)` triple extracted from a `POSIXlt` list.
pub type DecodedPosixlt = (Vec<EpochSeconds>, String, Option<Vec<Option<String>>>);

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

/// Accumulated component vectors while building an R `POSIXlt` list [`RVal`].
struct PosixltColumns {
    /// Floating-point `$sec` component.
    sec: Vec<RDouble>,
    /// Integer `$min` component.
    minute: Vec<RInteger>,
    /// Integer `$hour` component.
    hour: Vec<RInteger>,
    /// Integer `$mday` component.
    mday: Vec<RInteger>,
    /// Integer `$mon` component.
    month: Vec<RInteger>,
    /// Integer `$year` component.
    year: Vec<RInteger>,
    /// Integer `$wday` component.
    wday: Vec<RInteger>,
    /// Integer `$yday` component.
    yday: Vec<RInteger>,
    /// Integer `$isdst` component.
    isdst: Vec<RInteger>,
    /// Character `$zone` component.
    zone: Vec<Option<String>>,
    /// Integer `$gmtoff` component.
    gmtoff: Vec<RInteger>,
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
pub(super) fn extract_constructed_doubles(val: &RVal) -> Vec<RDouble> {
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
pub(super) fn single_finite_f64(v: &[RDouble]) -> Option<f64> {
    let [only] = v else {
        return None;
    };
    (!only.is_na_or_nan() && only.to_f64().is_finite()).then(|| only.to_f64())
}

/// Populates [`PosixltColumns`] from a slice of optional [`BrokenDownTime`] observations.
///
/// # Arguments
/// * `items` - Per-observation optional [`BrokenDownTime`] records.
///
/// # Returns
/// Populated [`PosixltColumns`].
#[must_use]
fn collect_posixlt_columns(items: &[Option<BrokenDownTime>]) -> PosixltColumns {
    let n = items.len();
    let mut cols = PosixltColumns {
        sec: Vec::with_capacity(n),
        minute: Vec::with_capacity(n),
        hour: Vec::with_capacity(n),
        mday: Vec::with_capacity(n),
        month: Vec::with_capacity(n),
        year: Vec::with_capacity(n),
        wday: Vec::with_capacity(n),
        yday: Vec::with_capacity(n),
        isdst: Vec::with_capacity(n),
        zone: Vec::with_capacity(n),
        gmtoff: Vec::with_capacity(n),
    };
    for opt in items {
        if let Some(b) = opt {
            cols.sec.push(RDouble::from_f64(b.sec));
            cols.minute
                .push(RInteger::from_finite_i32(b.min).unwrap_or(RInteger::NA));
            cols.hour
                .push(RInteger::from_finite_i32(b.hour).unwrap_or(RInteger::NA));
            cols.mday
                .push(RInteger::from_finite_i32(b.mday).unwrap_or(RInteger::NA));
            cols.month
                .push(RInteger::from_finite_i32(b.mon0).unwrap_or(RInteger::NA));
            cols.year
                .push(RInteger::from_finite_i32(b.year_since_1900).unwrap_or(RInteger::NA));
            cols.wday
                .push(RInteger::from_finite_i32(b.wday0).unwrap_or(RInteger::NA));
            cols.yday
                .push(RInteger::from_finite_i32(b.yday0).unwrap_or(RInteger::NA));
            cols.isdst
                .push(RInteger::from_finite_i32(b.isdst).unwrap_or(RInteger::NA));
            cols.zone.push(Some(b.zone.clone()));
            cols.gmtoff.push(
                b.gmtoff
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA),
            );
        } else {
            cols.sec.push(RDouble::NA);
            cols.minute.push(RInteger::NA);
            cols.hour.push(RInteger::NA);
            cols.mday.push(RInteger::NA);
            cols.month.push(RInteger::NA);
            cols.year.push(RInteger::NA);
            cols.wday.push(RInteger::NA);
            cols.yday.push(RInteger::NA);
            cols.isdst.push(RInteger::from_raw_abi(-1));
            cols.zone.push(Some(String::new()));
            cols.gmtoff.push(RInteger::NA);
        }
    }
    cols
}

/// Constructs a canonical 9-component (UTC/GMT) or 11-component (named/offset zone) R `POSIXlt` list [`RVal`].
///
/// # Arguments
/// * `items` - Per-observation optional [`BrokenDownTime`] records.
/// * `tz` - Active timezone identifier.
/// * `elem_names` - Optional observation names attached to `$sec`.
///
/// # Returns
/// `c("POSIXlt", "POSIXt")` named `list` [`RVal`].
#[must_use]
pub fn build_posixlt_rval(
    items: &[Option<BrokenDownTime>],
    tz: &str,
    elem_names: Option<Vec<Option<String>>>,
) -> RVal {
    let cols = collect_posixlt_columns(items);
    let sec_rval = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(cols.sec),
        RAttrs {
            names: elem_names,
            ..RAttrs::default()
        },
    )));
    let mut elems = vec![
        sec_rval,
        RVal::int_vec(cols.minute),
        RVal::int_vec(cols.hour),
        RVal::int_vec(cols.mday),
        RVal::int_vec(cols.month),
        RVal::int_vec(cols.year),
        RVal::int_vec(cols.wday),
        RVal::int_vec(cols.yday),
        RVal::int_vec(cols.isdst),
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
        elems.push(RVal::chr_vec(cols.zone));
        elems.push(RVal::int_vec(cols.gmtoff));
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

/// Reconstructs UTC [`EpochSeconds`] and primary timezone name from a 9- or 11-component `POSIXlt` list.
///
/// # Arguments
/// * `val` - `POSIXlt` [`RVal`].
///
/// # Returns
/// [`DecodedPosixlt`] `(Vec<EpochSeconds>, tz_string, Option<element_names>)`.
///
/// # Errors
/// Propagates malformed component coercion or invalid timezone errors.
pub fn posixlt_to_epoch_seconds(val: &RVal) -> RookResult<DecodedPosixlt> {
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
        named_hit.unwrap_or_else(|| lb.elems.get(fallback_pos).unwrap_or(&empty_rval))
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

    let mut out = Vec::with_capacity(secs.len());
    for (i, &s) in secs.iter().enumerate() {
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
            LocalCivilFields {
                year: i64::from(year_i).saturating_add(1900),
                month1: i64::from(month_i).saturating_add(1),
                mday: i64::from(mday_i),
                hour: i64::from(hour_i),
                min: i64::from(minute_i),
                sec: s.to_f64(),
            },
            goff,
            &tz,
        )?;
        out.push(EpochSeconds::new(RDouble::from_f64(utc_s)));
    }
    Ok((out, tz, elem_names))
}

/// Parses an R `origin` argument (`"1970-01-01"`, `Date`, or character) into epoch days (`f64`).
///
/// # Arguments
/// * `origin_opt` - Optional `origin` [`RVal`].
///
/// # Returns
/// Origin offset in days relative to `1970-01-01`.
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) if `origin` is invalid.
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

/// Converts a [`BrokenDownTime`] civil date triple into an [`EpochDays`] value.
///
/// # Arguments
/// * `bdt` - Parsed or converted [`BrokenDownTime`].
///
/// # Returns
/// Corresponding [`EpochDays`].
#[must_use]
fn broken_down_to_epoch_days(bdt: &BrokenDownTime) -> EpochDays {
    let d = days_from_civil(
        i64::from(bdt.year_since_1900).saturating_add(1900),
        u32::try_from(bdt.mon0.saturating_add(1)).unwrap_or(1),
        u32::try_from(bdt.mday).unwrap_or(1),
    );
    EpochDays::new(RDouble::from_f64(i64_to_f64_approx(d)))
}

/// Converts `POSIXlt` or `POSIXct` inputs to `"Date"` in the effective timezone.
///
/// # Arguments
/// * `x` - `POSIXlt` or `POSIXct` [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `"Date"` [`RVal`].
///
/// # Errors
/// Propagates malformed `POSIXlt` or invalid `tz` errors.
fn eval_as_date_from_posix(x: &RVal, args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    if has_s3_class(x, "POSIXlt") {
        let (secs, tz, lt_names) = posixlt_to_epoch_seconds(x)?;
        let tz_arg = Vm::arg_by_tag_or_pos(args, "tz", usize::MAX)
            .and_then(|v| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten());
        let eff_tz = tz_arg.as_deref().unwrap_or(&tz);
        let mut days = Vec::with_capacity(secs.len());
        for es in secs {
            let day = utc_seconds_to_broken_down(es.raw(), eff_tz)?
                .map_or(EpochDays::NA, |bdt| broken_down_to_epoch_days(&bdt));
            days.push(day);
        }
        return Ok(build_date_rval(&days, lt_names));
    }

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
        let day = utc_seconds_to_broken_down(es, eff_tz)?
            .map_or(EpochDays::NA, |bdt| broken_down_to_epoch_days(&bdt));
        days.push(day);
    }
    Ok(build_date_rval(
        &days,
        x.attrs().and_then(|a| a.names.clone()),
    ))
}

/// Parses character or factor inputs for `as.Date.character`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Character or factor [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `names` - Optional element names.
///
/// # Returns
/// `"Date"` [`RVal`].
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) when `tryFormats` fail and `optional = FALSE`.
fn eval_as_date_from_character(
    vm: &Vm,
    x: &RVal,
    args: &[(Option<String>, RVal)],
    names: Option<Vec<Option<String>>>,
) -> FlowResult<RVal> {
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
        let out: Vec<EpochDays> = chrs
            .into_iter()
            .map(|item| {
                item.and_then(|s| parse_strptime_one(&s, &fmt, "UTC", false).unwrap_or(None))
                    .map_or(EpochDays::NA, |(_, bdt)| broken_down_to_epoch_days(&bdt))
            })
            .collect();
        return Ok(build_date_rval(&out, names));
    }

    for candidate_fmt in &try_fmts {
        let mut parsed = Vec::with_capacity(chrs.len());
        let mut all_ok = true;
        for item in &chrs {
            if let Some(s) = item {
                if let Some((_, bdt)) =
                    parse_strptime_one(s, candidate_fmt, "UTC", true).unwrap_or(None)
                {
                    parsed.push(broken_down_to_epoch_days(&bdt));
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
    Err(RookError::TemporalParseInvalid {
        domain: "Date",
        input: bad,
    }
    .into())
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
pub fn eval_as_date(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if has_s3_class(x, "Date") {
        return Ok(x.clone());
    }
    if has_s3_class(x, "POSIXlt") || has_s3_class(x, "POSIXct") {
        return Ok(eval_as_date_from_posix(x, args)?);
    }
    if matches!(x, RVal::Null) {
        return Ok(build_date_rval(&[], None));
    }
    let names = x.attrs().and_then(|a| a.names.clone());
    if x.typeof_str() == "logical" {
        let lgls = to_lgl_vec(x).unwrap_or_default();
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
        return eval_as_date_from_character(vm, x, args, names);
    }
    Err(rt_err("do not know how to convert 'x' to class \"Date\"").into())
}

/// Parses an R `origin` argument for `as.POSIXct.numeric` into UTC epoch seconds (`f64`).
///
/// # Arguments
/// * `origin_opt` - Optional `origin` [`RVal`] (defaults to `"1970-01-01"` UTC in R 4.3+).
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

/// Parses character or factor inputs into [`EpochSeconds`] for `as.POSIXct` / `as.POSIXlt`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Character or factor [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tz_str` - Validated target timezone string.
/// * `want_lt` - `true` for `POSIXlt` error domain, `false` for `POSIXct`.
///
/// # Returns
/// Parsed `Vec<EpochSeconds>`.
///
/// # Errors
/// Returns [`RookError::TemporalParseInvalid`] (`E1102`) when parsing fails and `optional = FALSE`.
fn parse_posix_character_vec(
    vm: &Vm,
    x: &RVal,
    args: &[(Option<String>, RVal)],
    tz_str: &str,
    want_lt: bool,
) -> FlowResult<Vec<EpochSeconds>> {
    let chrs = to_chr_vec(x).unwrap_or_default();
    let fmt_opt = Vm::arg_by_tag_or_pos(args, "format", 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());
    let try_fmts: Vec<String> = if let Some(tf) = Vm::arg_by_tag_or_pos(args, "tryFormats", 3)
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

    if chrs.iter().all(Option::is_none) {
        return Ok(vec![EpochSeconds::NA; chrs.len()]);
    }
    if let Some(fmt) = fmt_opt {
        let acc = chrs
            .into_iter()
            .map(|item| {
                item.and_then(|s| parse_strptime_one(&s, &fmt, tz_str, false).unwrap_or(None))
                    .map_or(EpochSeconds::NA, |(utc_s, _)| {
                        EpochSeconds::new(RDouble::from_f64(utc_s))
                    })
            })
            .collect();
        return Ok(acc);
    }

    for candidate_fmt in &try_fmts {
        let mut acc = Vec::with_capacity(chrs.len());
        let mut all_ok = true;
        for item in &chrs {
            if let Some(s) = item {
                if let Some((utc_s, _)) =
                    parse_strptime_one(s, candidate_fmt, tz_str, true).unwrap_or(None)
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
            return Ok(acc);
        }
    }

    if optional {
        return Ok(vec![EpochSeconds::NA; chrs.len()]);
    }
    let bad = chrs.into_iter().flatten().next().unwrap_or_default();
    let domain = if want_lt { "POSIXlt" } else { "POSIXct" };
    Err(RookError::TemporalParseInvalid { domain, input: bad }.into())
}

/// Coerces an arbitrary input `x` into [`DecodedPosixlt`] `(secs, final_tz, final_names)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Input [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `tz_explicit` - Optional explicit `tz` argument string.
/// * `want_lt` - `true` when building `POSIXlt`, `false` for `POSIXct`.
///
/// # Returns
/// [`DecodedPosixlt`].
///
/// # Errors
/// Propagates invalid timezone or unconvertible type errors.
fn coerce_input_to_posix_secs(
    vm: &Vm,
    x: &RVal,
    args: &[(Option<String>, RVal)],
    tz_explicit: Option<String>,
    want_lt: bool,
) -> FlowResult<DecodedPosixlt> {
    let names = x.attrs().and_then(|a| a.names.clone());
    if has_s3_class(x, "POSIXct") {
        let use_tz = tz_explicit.unwrap_or_else(|| extract_tzone_str(x));
        let mut warns = Vec::new();
        let secs = to_dbl_vec(x, &mut warns)?
            .into_iter()
            .map(EpochSeconds::new)
            .collect();
        return Ok((secs, use_tz, names));
    }
    if has_s3_class(x, "POSIXlt") {
        let (lt_secs, orig_tz, lt_names) = posixlt_to_epoch_seconds(x)?;
        return Ok((lt_secs, tz_explicit.unwrap_or(orig_tz), lt_names));
    }

    let tz_str = tz_explicit.unwrap_or_default();
    let _ = resolve_tz_offset(&tz_str, 0.0)?;
    if has_s3_class(x, "Date") {
        let mut warns = Vec::new();
        let ds = to_dbl_vec(x, &mut warns)?
            .into_iter()
            .map(|d| EpochDays::new(d).to_epoch_seconds())
            .collect();
        return Ok((ds, tz_str, names));
    }
    if matches!(x, RVal::Null) {
        return Ok((Vec::new(), tz_str, None));
    }
    if x.typeof_str() == "logical" {
        let lgls = to_lgl_vec(x).unwrap_or_default();
        if !lgls.iter().all(|l| l.is_na()) {
            return Err(rt_err("do not know how to convert 'x' to class \"POSIXct\"").into());
        }
        return Ok((vec![EpochSeconds::NA; lgls.len()], tz_str, names));
    }
    if matches!(x.typeof_str(), "integer" | "double") && !has_s3_class(x, "factor") {
        let origin_secs =
            resolve_posix_origin_secs(Vm::arg_by_tag_or_pos(args, "origin", 2), &tz_str)?;
        let mut warns = Vec::new();
        let ns = to_dbl_vec(x, &mut warns)?
            .into_iter()
            .map(|d| {
                if d.is_na_or_nan() || !d.to_f64().is_finite() {
                    EpochSeconds::NA
                } else {
                    EpochSeconds::new(RDouble::from_f64(d.to_f64() + origin_secs))
                }
            })
            .collect();
        return Ok((ns, tz_str, names));
    }
    if x.typeof_str() == "character" || has_s3_class(x, "factor") {
        let parsed = parse_posix_character_vec(vm, x, args, &tz_str, want_lt)?;
        return Ok((parsed, tz_str, names));
    }
    Err(rt_err("do not know how to convert 'x' to class \"POSIXct\"").into())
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
pub fn eval_as_posix(vm: &Vm, args: &[(Option<String>, RVal)], want_lt: bool) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let tz_explicit = Vm::arg_by_tag_or_pos(args, "tz", 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .map(to_chr_vec)
        .transpose()?
        .and_then(|v| v.first().cloned().flatten());

    let (secs, final_tz, final_nms) =
        coerce_input_to_posix_secs(vm, x, args, tz_explicit, want_lt)?;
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

/// Wraps a temporal column (`Date`, `POSIXct`, `POSIXlt`, `difftime`) into a 1-column `data.frame`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// 1-column `data.frame` [`RVal`].
///
/// # Errors
/// Propagates `row.names` validation errors.
pub(super) fn eval_as_data_frame_temporal(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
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
