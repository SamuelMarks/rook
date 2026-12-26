// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Set operations (`union`/`intersect`/`setdiff`/`setequal`/`is.element`), `append`/`replace`, `rle`, and `diff*`.

use crate::coerce::{to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::core_types::{build_difftime_rval, has_s3_class};
use crate::format::format_rval_for_print;
use crate::subset::eval_subset_single;
use crate::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err};
use crate::vm::{S3ActiveContext, Vm};
use core::fmt::Write as _;
use rook_core::{RComplex, RDouble, RInteger, RLogical, TimeUnit};
use rook_error::RookResult;
use std::rc::Rc;

/// Dispatches set, splice/replace, run-length encoding, and forward-difference builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates validation, coercion, or S3 dispatch errors.
pub(super) fn dispatch_sets_runs_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    match name {
        "union" | "intersect" | "setdiff" | "setequal" | "is.element" => Ok(EvalOutput::vis(
            eval_set_op_builtin(vm, name, &args, env_id, warns)?,
        )),
        "rle" | "inverse.rle" => Ok(EvalOutput::vis(eval_rle_or_inverse(
            vm,
            name == "inverse.rle",
            &args,
            env_id,
            warns,
        )?)),
        "print.rle" => {
            let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            if let RVal::List(lb) = &x {
                let lens = lb.elems.first().unwrap_or(&RVal::Null);
                let vals = lb.elems.get(1).unwrap_or(&RVal::Null);
                let _ = writeln!(
                    vm.stdout,
                    "Run Length Encoding\n  lengths: {}\n  values : {}",
                    format_rval_for_print(lens),
                    format_rval_for_print(vals)
                );
            }
            Ok(EvalOutput::invis(x))
        }
        _ => eval_diff_builtin(vm, name, args, env_id, warns),
    }
}

/// Strips `dim`, `dimnames`, and `names` from `v` (`as.vector`-style preparation for R set operations).
///
/// # Arguments
/// * `v` - Input [`RVal`].
///
/// # Returns
/// Unattributed 1-D vector/list [`RVal`].
#[must_use]
pub(super) fn strip_for_set_op(v: &RVal) -> RVal {
    if matches!(v, RVal::Null) || v.is_object() {
        return v.clone();
    }
    let mut out = v.clone();
    let mut dummy = 0_u64;
    let _ = out.attrs_mut(&mut dummy).map(|at| {
        at.names = None;
        at.dim = None;
        at.dimnames = None;
    });
    out
}

/// Evaluates `union(x, y)`, `intersect(x, y)`, `setdiff(x, y)`, `setequal(x, y)`, and `is.element(el, set)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Set operation builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Set result [`RVal`].
///
/// # Errors
/// Propagates missing argument or coercion errors.
fn eval_set_op_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let first_tag = if name == "is.element" { "el" } else { "x" };
    let second_tag = if name == "is.element" { "set" } else { "y" };
    let x_raw = Vm::arg_by_tag_or_pos(args, first_tag, 0).ok_or_else(|| {
        rt_err(format!(
            "argument \"{first_tag}\" is missing, with no default"
        ))
    })?;
    let y_raw = Vm::arg_by_tag_or_pos(args, second_tag, 1).ok_or_else(|| {
        rt_err(format!(
            "argument \"{second_tag}\" is missing, with no default"
        ))
    })?;

    if name == "is.element" {
        return Ok(vm
            .call_builtin_ext(
                "%in%",
                vec![(None, x_raw.clone()), (None, y_raw.clone())],
                env_id,
            )?
            .value);
    }

    let x = strip_for_set_op(x_raw);
    let y = strip_for_set_op(y_raw);
    match name {
        "union" => {
            if matches!(x, RVal::Null) && matches!(y, RVal::Null) {
                return Ok(RVal::Null);
            }
            let combined = vm
                .call_builtin("c", vec![(None, x), (None, y)], env_id)?
                .value;
            Ok(vm
                .call_builtin("unique", vec![(None, combined)], env_id)?
                .value)
        }
        "intersect" => {
            if matches!(x, RVal::Null) || matches!(y, RVal::Null) {
                return Ok(RVal::Null);
            }
            let ux = vm.call_builtin("unique", vec![(None, x)], env_id)?.value;
            let mask = vm
                .call_builtin_ext("%in%", vec![(None, ux.clone()), (None, y)], env_id)?
                .value;
            Ok(eval_subset_single(&ux, &[mask], false, warns).unwrap_or(RVal::Null))
        }
        "setdiff" => {
            if matches!(x, RVal::Null) {
                return Ok(RVal::Null);
            }
            let ux = vm.call_builtin("unique", vec![(None, x)], env_id)?.value;
            if y.r_len_u64() == 0 {
                return Ok(ux);
            }
            let in_y = vm
                .call_builtin_ext("%in%", vec![(None, ux.clone()), (None, y)], env_id)?
                .value;
            let inv_mask: Vec<RLogical> = to_lgl_vec(&in_y)
                .unwrap_or_default()
                .into_iter()
                .map(|l| RLogical::from_bool(l != RLogical::True))
                .collect();
            Ok(
                eval_subset_single(&ux, &[RVal::lgl_vec(inv_mask)], false, warns)
                    .unwrap_or(RVal::Null),
            )
        }
        _ => eval_setequal_stripped(vm, x, y, env_id),
    }
}

/// Evaluates `setequal(x, y)` on shape-stripped vectors.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Left shape-stripped [`RVal`].
/// * `y` - Right shape-stripped [`RVal`].
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Scalar `logical` [`RVal`].
///
/// # Errors
/// Propagates `%in%` evaluation errors.
fn eval_setequal_stripped(vm: &mut Vm, x: RVal, y: RVal, env_id: u32) -> FlowResult<RVal> {
    let xy = vm
        .call_builtin_ext("%in%", vec![(None, x.clone()), (None, y.clone())], env_id)?
        .value;
    let all_xy = to_lgl_vec(&xy)
        .unwrap_or_default()
        .into_iter()
        .all(|l| l == RLogical::True);
    if !all_xy {
        return Ok(RVal::scalar_bool(false));
    }
    let yx = vm
        .call_builtin_ext("%in%", vec![(None, y), (None, x)], env_id)
        .map_or(RVal::Null, |o| o.value);
    let all_yx = to_lgl_vec(&yx)
        .unwrap_or_default()
        .into_iter()
        .all(|l| l == RLogical::True);
    Ok(RVal::scalar_bool(all_yx))
}

/// Returns `true` when elements `lhs_idx` and `rhs_idx` of `storage` belong to the same `rle` run.
///
/// # Arguments
/// * `storage` - Atomic vector backing storage.
/// * `lhs_idx` - Run-start 0-based index.
/// * `rhs_idx` - Candidate 0-based index.
///
/// # Returns
/// `true` iff both elements are non-missing and value-equal.
#[must_use]
fn atomic_same_rle_run(storage: &AtomicStorage, lhs_idx: usize, rhs_idx: usize) -> bool {
    match storage {
        AtomicStorage::Logical(vals) => {
            let lhs = vals.get(lhs_idx).copied().unwrap_or(RLogical::Na);
            let rhs = vals.get(rhs_idx).copied().unwrap_or(RLogical::Na);
            !lhs.is_na() && lhs == rhs
        }
        AtomicStorage::Integer(vals) => {
            let lhs = vals.get(lhs_idx).copied().unwrap_or(RInteger::NA);
            let rhs = vals.get(rhs_idx).copied().unwrap_or(RInteger::NA);
            !lhs.is_na() && lhs == rhs
        }
        AtomicStorage::Double(vals) => {
            let lhs = vals.get(lhs_idx).copied().unwrap_or(RDouble::NA);
            let rhs = vals.get(rhs_idx).copied().unwrap_or(RDouble::NA);
            !lhs.is_na_or_nan() && !rhs.is_na_or_nan() && (lhs.to_f64() - rhs.to_f64()).abs() <= 0.0
        }
        AtomicStorage::Character(vals) => {
            match (
                vals.get(lhs_idx).and_then(Option::as_ref),
                vals.get(rhs_idx).and_then(Option::as_ref),
            ) {
                (Some(lhs), Some(rhs)) => lhs == rhs,
                _ => false,
            }
        }
        AtomicStorage::Complex(vals) => {
            let lhs = vals.get(lhs_idx).copied().unwrap_or(RComplex::NA);
            let rhs = vals.get(rhs_idx).copied().unwrap_or(RComplex::NA);
            !lhs.is_na()
                && !rhs.is_na()
                && (lhs.re.to_f64() - rhs.re.to_f64()).abs() <= 0.0
                && (lhs.im.to_f64() - rhs.im.to_f64()).abs() <= 0.0
        }
        AtomicStorage::Raw(vals) => vals.get(lhs_idx) == vals.get(rhs_idx),
    }
}

/// Evaluates `rle(x)` and `inverse.rle(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_inverse` - `true` for `inverse.rle`, `false` for `rle`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// `"rle"` S3 object or reconstructed atomic vector [`RVal`].
///
/// # Errors
/// Propagates non-atomic `rle` input or malformed `"rle"` structure errors.
fn eval_rle_or_inverse(
    vm: &mut Vm,
    is_inverse: bool,
    args: &[(Option<String>, RVal)],
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if is_inverse {
        let RVal::List(lb) = x else {
            return Err(rt_err("invalid 'rle' structure").into());
        };
        let nms = lb.attrs.names.as_ref();
        let len_pos = nms.and_then(|n| n.iter().position(|o| o.as_deref() == Some("lengths")));
        let val_pos = nms.and_then(|n| n.iter().position(|o| o.as_deref() == Some("values")));
        let (Some(lp), Some(vp)) = (len_pos, val_pos) else {
            return Err(rt_err("invalid 'rle' structure").into());
        };
        let lengths_v = lb.elems.get(lp).cloned().unwrap_or(RVal::Null);
        let values_v = lb.elems.get(vp).cloned().unwrap_or(RVal::Null);
        let len_ints = to_int_vec(&lengths_v, warns)?;
        if len_ints.len() != usize::try_from(values_v.r_len_u64()).unwrap_or(0)
            || len_ints
                .iter()
                .any(|i| i.to_finite_i32().is_none_or(|n| n < 0))
        {
            return Err(rt_err("invalid 'rle' structure").into());
        }
        if len_ints.is_empty() {
            return Ok(values_v);
        }
        return Ok(vm
            .call_builtin_ext(
                "rep",
                vec![
                    (Some("x".to_owned()), values_v),
                    (Some("times".to_owned()), RVal::int_vec(len_ints)),
                ],
                env_id,
            )?
            .value);
    }

    if x.is_object() || x.attrs().and_then(|a| a.dim.as_ref()).is_some() {
        return Err(rt_err("'x' must be a vector of an atomic type").into());
    }
    let clean_box = extract_unattributed_vecbox(x, warns)?;
    let total = clean_box.storage.len();
    let mut lengths: Vec<RInteger> = Vec::new();
    let mut rep_indices: Vec<RInteger> = Vec::new();
    let mut idx = 0_usize;
    while idx < total {
        let mut run_len = 1_usize;
        while idx.saturating_add(run_len) < total
            && atomic_same_rle_run(&clean_box.storage, idx, idx.saturating_add(run_len))
        {
            run_len = run_len.saturating_add(1);
        }
        lengths.push(RInteger::from_raw_abi(
            i32::try_from(run_len).unwrap_or(i32::MAX),
        ));
        rep_indices.push(RInteger::from_raw_abi(
            i32::try_from(idx.saturating_add(1)).unwrap_or(1),
        ));
        idx = idx.saturating_add(run_len);
    }
    let clean_rval = RVal::Atomic(clean_box);
    let values = eval_subset_single(&clean_rval, &[RVal::int_vec(rep_indices)], false, warns)
        .unwrap_or(RVal::Null);
    Ok(RVal::List(Rc::new(ListBox {
        elems: vec![RVal::int_vec(lengths), values],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![Some("lengths".to_owned()), Some("values".to_owned())]),
            class: Some(vec!["rle".to_owned()]),
            ..RAttrs::default()
        },
    })))
}

/// Materializes an atomic [`RVal`] (`Atomic`, `CompactSeq`, or `AltRep`) into a clean [`VecBox`].
///
/// # Arguments
/// * `x` - Atomic candidate [`RVal`].
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Unattributed [`Rc<VecBox>`].
///
/// # Errors
/// Returns error if `x` is not an atomic vector or cannot be materialized.
fn extract_unattributed_vecbox(x: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Rc<VecBox>> {
    match x {
        RVal::Atomic(vb) => Ok(Rc::new(VecBox::new(vb.storage.clone(), RAttrs::default()))),
        RVal::CompactSeq(..) => {
            let st = if x.typeof_str() == "integer" {
                AtomicStorage::Integer(to_int_vec(x, warns)?)
            } else {
                AtomicStorage::Double(to_dbl_vec(x, warns)?)
            };
            Ok(Rc::new(VecBox::new(st, RAttrs::default())))
        }
        RVal::AltRep(ab) => Ok(Rc::new(VecBox::new(
            ab.materialize_storage()?,
            RAttrs::default(),
        ))),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err("'x' must be a vector of an atomic type")),
    }
}

/// Subtracts two [`RInteger`] values (`hi - lo`) with R 32-bit overflow-to-`NA_integer_` warning semantics.
///
/// # Arguments
/// * `hi` - Minuend [`RInteger`].
/// * `lo` - Subtrahend [`RInteger`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Difference [`RInteger`].
#[must_use]
fn sub_rinteger(hi: RInteger, lo: RInteger, warns: &mut Vec<&'static str>) -> RInteger {
    let (Some(a), Some(b)) = (hi.to_finite_i32(), lo.to_finite_i32()) else {
        return RInteger::NA;
    };
    a.checked_sub(b)
        .and_then(RInteger::from_finite_i32)
        .unwrap_or_else(|| {
            warns.push("NAs produced by integer overflow");
            RInteger::NA
        })
}

/// Applies one `lag`-step forward difference pass across `nc` columns of `nr` rows each.
///
/// # Arguments
/// * `cur` - Mutable column-major buffer.
/// * `nr` - Current row count (updated in place).
/// * `nc` - Column count.
/// * `lag` - Positive lag step (`>= 1`).
/// * `na_val` - Fallback missing value.
/// * `sub_fn` - Element subtraction closure `(hi, lo) -> diff`.
fn step_diff_columns<T: Copy>(
    cur: &mut Vec<T>,
    nr: &mut usize,
    nc: usize,
    lag: usize,
    na_val: T,
    mut sub_fn: impl FnMut(T, T) -> T,
) {
    if *nr <= lag {
        *nr = 0;
        cur.clear();
        return;
    }
    let old_nr = *nr;
    let next_nr = old_nr.saturating_sub(lag);
    let mut nxt = Vec::with_capacity(next_nr.saturating_mul(nc));
    for c in 0..nc {
        let off = c.saturating_mul(old_nr);
        for r in 0..next_nr {
            let hi = cur
                .get(off.saturating_add(r).saturating_add(lag))
                .copied()
                .unwrap_or(na_val);
            let lo = cur.get(off.saturating_add(r)).copied().unwrap_or(na_val);
            nxt.push(sub_fn(hi, lo));
        }
    }
    *cur = nxt;
    *nr = next_nr;
}

/// Evaluates `diff`, `diff.default`, `diff.Date`, and `diff.POSIXt` (`lag = 1L, differences = 1L`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"diff"`, `"diff.default"`, `"diff.Date"`, or `"diff.POSIXt"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Differenced vector, matrix, or `"difftime"` [`EvalOutput`].
///
/// # Errors
/// Propagates missing `x`, invalid `lag`/`differences` (`< 1`), or coercion errors.
fn eval_diff_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    if name == "diff"
        && let Some(first) = Vm::arg_by_tag_or_pos(&args, "x", 0)
        && first.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("diff", None, first, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "diff".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    let x = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let lag = parse_positive_diff_param(Vm::arg_by_tag_or_pos(&args, "lag", 1), warns)?;
    let differences =
        parse_positive_diff_param(Vm::arg_by_tag_or_pos(&args, "differences", 2), warns)?;

    let is_date = name == "diff.Date" || has_s3_class(x, "Date");
    let is_posix = name == "diff.POSIXt" || has_s3_class(x, "POSIXt");
    if is_date || is_posix {
        let mut cur: Vec<RDouble> = if is_posix {
            let data = vm.domain_ports.data;
            let ct = data.eval_as_posix(vm, &[(None, x.clone())], false)?;
            to_dbl_vec(&ct, warns).unwrap_or_default()
        } else {
            to_dbl_vec(x, warns)?
        };
        let mut nr = cur.len();
        for _ in 0..differences {
            step_diff_columns(&mut cur, &mut nr, 1, lag, RDouble::NA, RDouble::r_sub);
            if nr == 0 {
                break;
            }
        }
        let unit = if is_date {
            TimeUnit::Days
        } else {
            TimeUnit::Secs
        };
        return Ok(EvalOutput::vis(build_difftime_rval(cur, unit, None)));
    }

    Ok(EvalOutput::vis(eval_numeric_diff(
        x,
        lag,
        differences,
        warns,
    )?))
}

/// Parses `lag` or `differences` (`>= 1` scalar integer, defaulting to `1`).
///
/// # Arguments
/// * `arg_opt` - Optional parameter [`RVal`].
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Validated positive `usize`.
///
/// # Errors
/// Returns error if non-scalar, `NA`, or `< 1`.
fn parse_positive_diff_param(
    arg_opt: Option<&RVal>,
    warns: &mut Vec<&'static str>,
) -> RookResult<usize> {
    arg_opt
        .map(|v| to_int_vec(v, warns))
        .transpose()?
        .map_or(Some(1_usize), |iv| {
            iv.first()
                .filter(|_| iv.len() == 1)
                .and_then(|i| i.to_finite_i32())
                .filter(|&n| n >= 1)
                .and_then(|n| usize::try_from(n).ok())
        })
        .ok_or_else(|| rt_err("'lag' and 'differences' must be integers >= 1"))
}

/// Evaluates `diff.default` over numeric, logical, or complex 1-D vectors and 2-D matrices.
///
/// # Arguments
/// * `x` - Input vector or matrix [`RVal`].
/// * `lag` - Positive lag step.
/// * `differences` - Number of difference passes.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Differenced vector or matrix [`RVal`].
///
/// # Errors
/// Propagates numeric coercion errors.
fn eval_numeric_diff(
    x: &RVal,
    lag: usize,
    differences: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mat_2d = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .filter(|d| d.len() == 2);
    let nc = mat_2d.as_ref().and_then(|d| d.get(1).copied()).unwrap_or(1);

    let (mut nr, storage) = if let RVal::Atomic(vb) = x
        && let AtomicStorage::Complex(cv) = &vb.storage
    {
        let mut buf = cv.clone();
        let mut rows = mat_2d
            .as_ref()
            .and_then(|d| d.first().copied())
            .unwrap_or(buf.len());
        for _ in 0..differences {
            step_diff_columns(&mut buf, &mut rows, nc, lag, RComplex::NA, RComplex::r_sub);
            if rows == 0 {
                break;
            }
        }
        (rows, AtomicStorage::Complex(buf))
    } else if matches!(x.typeof_str(), "integer" | "logical") {
        let mut buf = to_int_vec(x, warns)?;
        let mut rows = mat_2d
            .as_ref()
            .and_then(|d| d.first().copied())
            .unwrap_or(buf.len());
        for _ in 0..differences {
            step_diff_columns(&mut buf, &mut rows, nc, lag, RInteger::NA, |hi, lo| {
                sub_rinteger(hi, lo, warns)
            });
            if rows == 0 {
                break;
            }
        }
        (rows, AtomicStorage::Integer(buf))
    } else {
        let mut buf = to_dbl_vec(x, warns)?;
        let mut rows = mat_2d
            .as_ref()
            .and_then(|d| d.first().copied())
            .unwrap_or(buf.len());
        for _ in 0..differences {
            step_diff_columns(&mut buf, &mut rows, nc, lag, RDouble::NA, RDouble::r_sub);
            if rows == 0 {
                break;
            }
        }
        (rows, AtomicStorage::Double(buf))
    };
    let _ = &mut nr;

    let attrs = if mat_2d.is_some() {
        let col_names = x
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten();
        RAttrs {
            dim: Some(vec![nr, nc]),
            dimnames: col_names.map(|cn| vec![None, Some(cn)]),
            ..RAttrs::default()
        }
    } else {
        RAttrs::default()
    };
    Ok(RVal::Atomic(Rc::new(VecBox::new(storage, attrs))))
}
