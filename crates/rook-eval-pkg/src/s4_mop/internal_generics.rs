// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `is.na<-`, `length<-`, `try_dispatch_internal_generic`, and S4/S3 group dispatch.

use super::generics_dispatch::{has_s4_method_for_receiver, try_dispatch_s4_direct};
use super::refclasses::assign_ref_class_field;
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_eval_core::coerce::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use rook_eval_core::hooks_srcref::parse_nonneg_u64_len;
use rook_eval_core::ports::S4DirectDispatchReq;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use std::rc::Rc;

/// Dispatches unary `+`, `-`, or `!` across S4 (`Arith` / `Ops` / `!`) and S3 (`Ops`) methods.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `op_s` - Unary operator (`"+"`, `"-"`, or `"!"`).
/// * `arg` - Evaluated operand [`RVal`].
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `Ok(Some(EvalOutput))` if an S4 or S3 method handled the operator, else `Ok(None)`.
///
/// # Errors
/// Propagates errors from the dispatched method.
pub fn try_oop_unary_op(
    vm: &mut Vm,
    op_s: &str,
    arg: &RVal,
    env_id: u32,
) -> FlowResult<Option<EvalOutput>> {
    if !vm.val_is_object(arg) {
        return Ok(None);
    }
    let s4_args = [arg.clone(), RVal::MissingArg];
    if matches!(arg, RVal::S4(_))
        && let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: op_s,
                dispatch_args: &s4_args,
                forwarded_args: vec![(None, arg.clone())],
                fallback_fn: Some(RVal::Builtin(op_s.to_owned())),
                env_id,
            },
        )?
    {
        return Ok(Some(out));
    }
    if let Some((mname, mfn, rem)) = vm.find_s3_op_or_group(op_s, Some("Ops"), arg, env_id) {
        let ctx = S3ActiveContext {
            generic: op_s.to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: vec![(None, arg.clone())],
            search_env: env_id,
        };
        return Ok(Some(vm.invoke_s3_method_with_ctx(mfn, ctx)?));
    }
    if !matches!(arg, RVal::S4(_))
        && let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: op_s,
                dispatch_args: &s4_args,
                forwarded_args: vec![(None, arg.clone())],
                fallback_fn: Some(RVal::Builtin(op_s.to_owned())),
                env_id,
            },
        )?
    {
        return Ok(Some(out));
    }
    Ok(None)
}

/// Dispatches S4 (`Math`, `Math2`, `Complex`, `Summary`) and S3 group generic methods.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Specific function name (`"sqrt"`, `"round"`, `"Re"`, `"sum"`, etc.).
/// * `s3_group` - Enclosing S3 group generic name (`"Math"`, `"Complex"`, or `"Summary"`).
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// `Ok(Some(EvalOutput))` if an S4 or S3 method handled the call, else `Ok(None)`.
///
/// # Errors
/// Propagates errors from the dispatched S4 or S3 method.
pub fn try_oop_group_dispatch(
    vm: &mut Vm,
    name: &str,
    s3_group: &'static str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<Option<EvalOutput>> {
    if vm.builtin_s3_generic_stack.last().map(String::as_str) == Some(name) {
        return Ok(None);
    }
    let primary_opt = if s3_group == "Summary" {
        args.iter()
            .find(|(t, _)| t.as_deref() != Some("na.rm"))
            .map(|(_, v)| v)
    } else {
        args.first().map(|(_, v)| v)
    };
    let Some(a0) = primary_opt else {
        return Ok(None);
    };
    if !vm.val_is_object(a0) {
        return Ok(None);
    }
    let s4_args: Vec<RVal> = if matches!(name, "round" | "signif") {
        let digits = Vm::arg_by_tag_or_pos(args, "digits", 1)
            .cloned()
            .unwrap_or(RVal::MissingArg);
        vec![a0.clone(), digits]
    } else {
        vec![a0.clone()]
    };
    if matches!(a0, RVal::S4(_))
        && let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: name,
                dispatch_args: &s4_args,
                forwarded_args: args.to_vec(),
                fallback_fn: Some(RVal::Builtin(name.to_owned())),
                env_id,
            },
        )?
    {
        return Ok(Some(out));
    }
    if let Some((mname, mfn, rem)) = vm.find_s3_op_or_group(name, Some(s3_group), a0, env_id) {
        let ctx = S3ActiveContext {
            generic: name.to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args.to_vec(),
            search_env: env_id,
        };
        return Ok(Some(vm.invoke_s3_method_with_ctx(mfn, ctx)?));
    }
    if !matches!(a0, RVal::S4(_))
        && let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: name,
                dispatch_args: &s4_args,
                forwarded_args: args.to_vec(),
                fallback_fn: Some(RVal::Builtin(name.to_owned())),
                env_id,
            },
        )?
    {
        return Ok(Some(out));
    }
    Ok(None)
}

/// Returns `true` when `name` is a single-receiver `base::` internal generic.
///
/// # Arguments
/// * `name` - Primitive builtin name.
///
/// # Returns
/// `true` if `name` participates in S4/S3 internal generic dispatch.
#[must_use]
fn is_internal_generic_name(name: &str) -> bool {
    matches!(
        name,
        "[" | "[["
            | "[<-"
            | "[[<-"
            | "$<-"
            | "length"
            | "length<-"
            | "names"
            | "names<-"
            | "dim"
            | "dim<-"
            | "dimnames"
            | "dimnames<-"
            | "levels"
            | "levels<-"
            | "c"
            | "unlist"
            | "rep"
            | "seq"
            | "unique"
            | "duplicated"
            | "anyDuplicated"
            | "xtfrm"
            | "sort"
            | "is.na"
            | "is.na<-"
            | "is.nan"
            | "mean"
            | "as.character"
            | "as.double"
            | "as.numeric"
            | "as.integer"
            | "as.logical"
            | "as.list"
            | "as.matrix"
            | "as.data.frame"
    )
}

/// Assembles the positional S4 dispatch argument slice for internal generic `name`.
///
/// # Arguments
/// * `name` - Internal generic name.
/// * `first_v` - Primary receiver [`RVal`].
/// * `args` - Full evaluated `(optional_tag, RVal)` argument slice.
///
/// # Returns
/// S4 dispatch operand vector.
#[must_use]
fn build_internal_generic_s4_args(
    name: &str,
    first_v: &RVal,
    args: &[(Option<String>, RVal)],
) -> Vec<RVal> {
    match name {
        "[" | "[[" => {
            let a1 = args.get(1).map_or(RVal::MissingArg, |(_, v)| v.clone());
            let a2 = args.get(2).map_or(RVal::MissingArg, |(_, v)| v.clone());
            vec![first_v.clone(), a1, a2]
        }
        "[<-" | "[[<-" => {
            let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
            let mid = args.len().saturating_sub(1);
            let mid_args = args.get(1..mid).unwrap_or_default();
            let a1 = mid_args
                .first()
                .map_or(RVal::MissingArg, |(_, v)| v.clone());
            let a2 = mid_args.get(1).map_or(RVal::MissingArg, |(_, v)| v.clone());
            vec![first_v.clone(), a1, a2, rhs]
        }
        "$<-" => {
            let k = args.get(1).map_or(RVal::MissingArg, |(_, v)| v.clone());
            let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
            vec![first_v.clone(), k, rhs]
        }
        _ if name.ends_with("<-") => {
            let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
            vec![first_v.clone(), rhs]
        }
        _ => vec![first_v.clone()],
    }
}

/// Dispatches `O(1)`-guarded S4 or S3 methods for `base::` single-receiver internal generics.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Primitive builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// `Ok(Some(EvalOutput))` if dispatched, `Ok(None)` for unclassed / default execution.
///
/// # Errors
/// Propagates errors from the dispatched S3/S4 method.
pub fn try_dispatch_internal_generic(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<Option<EvalOutput>> {
    if !is_internal_generic_name(name) {
        return Ok(None);
    }
    let recv_opt = match name {
        "seq" => Vm::arg_by_tag_or_pos(args, "from", 0),
        "unlist" | "rep" | "unique" | "duplicated" | "anyDuplicated" | "xtfrm" | "sort"
        | "as.matrix" | "as.data.frame" => Vm::arg_by_tag_or_pos(args, "x", 0),
        _ => args.first().map(|(_, v)| v),
    };
    let Some(first_v) = recv_opt else {
        return Ok(None);
    };
    if !vm.val_is_object(first_v)
        || vm.builtin_s3_generic_stack.last().map(String::as_str) == Some(name)
    {
        return Ok(None);
    }

    if name == "$<-"
        && let RVal::S4(s4) = first_v
        && vm.ref_classes.contains_key(&s4.class_name)
        && !has_s4_method_for_receiver(vm, "$<-", first_v)
    {
        let fname = args
            .get(1)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        let rhs = args.last().map_or(RVal::Null, |(_, v)| v.clone());
        assign_ref_class_field(vm, first_v, &fname, rhs)?;
        return Ok(Some(EvalOutput::invis(first_v.clone())));
    }

    let dispatch_slice = build_internal_generic_s4_args(name, first_v, args);
    if matches!(first_v, RVal::S4(_))
        && let Some(out) = try_dispatch_s4_internal_pair(vm, name, &dispatch_slice, args, env_id)?
    {
        return Ok(Some(out));
    }

    let s3_gen = if name == "as.numeric" {
        "as.double"
    } else {
        name
    };
    if let Some((mname, mfn, rem)) = vm
        .find_s3_op_or_group(s3_gen, None, first_v, env_id)
        .or_else(|| {
            (name == "as.numeric")
                .then(|| vm.find_s3_op_or_group("as.numeric", None, first_v, env_id))
                .flatten()
        })
    {
        let ctx = S3ActiveContext {
            generic: s3_gen.to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args.to_vec(),
            search_env: env_id,
        };
        return Ok(Some(vm.invoke_s3_method_with_ctx(mfn, ctx)?));
    }

    if !matches!(first_v, RVal::S4(_))
        && let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: name,
                dispatch_args: &dispatch_slice,
                forwarded_args: args.to_vec(),
                fallback_fn: Some(RVal::Builtin(name.to_owned())),
                env_id,
            },
        )?
    {
        return Ok(Some(out));
    }

    if name == "sort" && has_custom_xtfrm_or_subset(vm, first_v, env_id) {
        return Ok(Some(eval_sort_classed_via_xtfrm(vm, args, env_id)?));
    }
    Ok(None)
}

/// Attempts direct S4 dispatch for internal generic `name` (checking `as.double` for `as.numeric`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Internal generic name.
/// * `dispatch_slice` - Positional S4 dispatch arguments.
/// * `args` - Full evaluated arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// `Ok(Some(EvalOutput))` if matched, else `Ok(None)`.
///
/// # Errors
/// Propagates method execution errors.
fn try_dispatch_s4_internal_pair(
    vm: &mut Vm,
    name: &str,
    dispatch_slice: &[RVal],
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<Option<EvalOutput>> {
    if let Some(out) = try_dispatch_s4_direct(
        vm,
        S4DirectDispatchReq {
            generic_name: name,
            dispatch_args: dispatch_slice,
            forwarded_args: args.to_vec(),
            fallback_fn: Some(RVal::Builtin(name.to_owned())),
            env_id,
        },
    )? {
        return Ok(Some(out));
    }
    if name == "as.numeric" {
        return try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: "as.double",
                dispatch_args: dispatch_slice,
                forwarded_args: args.to_vec(),
                fallback_fn: Some(RVal::Builtin(name.to_owned())),
                env_id,
            },
        );
    }
    Ok(None)
}

/// Returns `true` when classed object `x` defines a custom `xtfrm` (S3 or S4) method.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Classed [`RVal`].
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `true` when `sort(x)` should sort via `xtfrm(x)`.
fn has_custom_xtfrm_or_subset(vm: &mut Vm, x: &RVal, env_id: u32) -> bool {
    if has_s4_method_for_receiver(vm, "xtfrm", x) {
        return true;
    }
    vm.find_s3_op_or_group("xtfrm", None, x, env_id).is_some()
}

/// Implements R's `sort.default` fallback for classed objects via `order(xtfrm(x))` and `x[ix]`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `sort(x, decreasing = FALSE, ...)` arguments.
/// * `env_id` - Active environment id.
///
/// # Returns
/// Sorted classed [`EvalOutput`].
///
/// # Errors
/// Propagates errors from `xtfrm`, `order`, or `[`.
pub fn eval_sort_classed_via_xtfrm(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .cloned()
        .unwrap_or(RVal::Null);
    let decreasing = Vm::arg_by_tag_or_pos(args, "decreasing", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let xtf = vm
        .call_builtin("xtfrm", vec![(None, x.clone())], env_id)?
        .value;
    let mut ord_args = vec![
        (None, xtf),
        (Some("decreasing".to_owned()), RVal::scalar_bool(decreasing)),
    ];
    if let Some(na_last) = Vm::arg_by_tag_or_pos(args, "na.last", usize::MAX) {
        ord_args.push((Some("na.last".to_owned()), na_last.clone()));
    } else {
        ord_args.push((Some("na.last".to_owned()), RVal::scalar_lgl(RLogical::Na)));
    }
    let ix = vm.call_builtin("order", ord_args, env_id)?.value;
    vm.call_builtin("[", vec![(None, x), (None, ix)], env_id)
}

/// Dispatches `cbind(...)` / `rbind(...)` across S4 and S3 classed arguments.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"cbind"` or `"rbind"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `Ok(Some(EvalOutput))` if an S4 or unanimous S3 method handled the call, else `Ok(None)`.
///
/// # Errors
/// Propagates errors from the dispatched method or warning handler.
pub fn try_dispatch_cbind_rbind(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<Option<EvalOutput>> {
    if vm.builtin_s3_generic_stack.last().map(String::as_str) == Some(name) {
        return Ok(None);
    }
    let data_args: Vec<&RVal> = args
        .iter()
        .filter(|(t, _)| t.as_deref() != Some("deparse.level"))
        .map(|(_, v)| v)
        .collect();
    if !data_args.iter().any(|v| vm.val_is_object(v)) {
        return Ok(None);
    }
    if data_args.iter().any(|v| matches!(v, RVal::S4(_))) {
        let first_two: Vec<RVal> = data_args.iter().take(2).map(|&v| v.clone()).collect();
        if let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: name,
                dispatch_args: &first_two,
                forwarded_args: args.to_vec(),
                fallback_fn: Some(RVal::Builtin(name.to_owned())),
                env_id,
            },
        )? {
            return Ok(Some(out));
        }
    }
    let mut chosen: Option<(String, RVal, Vec<String>)> = None;
    for &arg_v in &data_args {
        if !vm.val_is_object(arg_v) || matches!(arg_v, RVal::S4(_)) {
            continue;
        }
        if let Some(hit) = vm.find_s3_op_or_group(name, None, arg_v, env_id) {
            if let Some(ref cur) = chosen {
                if cur.0 != hit.0 {
                    vm.signal_warning(
                        &format!(
                            "Incompatible methods (\"{}\", \"{}\") for \"{name}\"",
                            cur.0, hit.0
                        ),
                        env_id,
                    )?;
                    return Ok(None);
                }
            } else {
                chosen = Some(hit);
            }
        }
    }
    if let Some((mname, mfn, rem)) = chosen {
        if matches!(
            mfn,
            RVal::Builtin(ref b) if b == "cbind.data.frame" || b == "rbind.data.frame"
        ) {
            return Ok(None);
        }
        let ctx = S3ActiveContext {
            generic: name.to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args.to_vec(),
            search_env: env_id,
        };
        return Ok(Some(vm.invoke_s3_method_with_ctx(mfn, ctx)?));
    }
    Ok(None)
}

/// Evaluates `length(x) <- value` (`length<-` structural replacement primitive).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x, value]`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Resized [`EvalOutput`] (invisible).
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on negative/NA length or non-vector `x`.
pub fn eval_length_assign(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let mut iter = args.into_iter();
    let mut x = iter.next().map_or(RVal::Null, |(_, v)| v);
    let val = iter.next_back().map_or(RVal::Null, |(_, v)| v);
    let mut warns = Vec::new();
    let dbls = to_dbl_vec(&val, &mut warns)?;
    vm.flush_warnings(warns, env_id)?;
    let [d0] = dbls.as_slice() else {
        return Err(rt_err("invalid 'value' in 'length<-'").into());
    };
    if d0.is_na_or_nan() || d0.is_infinite() || d0.to_f64() < 0.0 {
        return Err(rt_err("vector size cannot be NA/NaN or negative").into());
    }
    let target_len = parse_nonneg_u64_len(&val)
        .ok()
        .and_then(|n| usize::try_from(n).ok())
        .ok_or_else(|| rt_err("vector size is too large"))?;

    if matches!(x, RVal::Null) && target_len == 0 {
        return Ok(EvalOutput::invis(RVal::Null));
    }
    resize_rval_storage(vm, &mut x, target_len)?;
    Ok(EvalOutput::invis(x))
}

/// Resizes list or atomic vector `x` to `target_len`, padding new entries with `NULL` / `NA`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] (updates `cow_copies` on shared mutation).
/// * `x` - Target vector [`RVal`].
/// * `target_len` - New length.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `x` is not a list or atomic vector.
fn resize_rval_storage(vm: &mut Vm, x: &mut RVal, target_len: usize) -> FlowResult<()> {
    if let RVal::List(rc) = x {
        if Rc::strong_count(rc) > 1 {
            vm.cow_copies = vm.cow_copies.saturating_add(1);
        }
        let lb = Rc::make_mut(rc);
        let old_len = lb.elems.len();
        lb.elems.resize(target_len, RVal::Null);
        lb.attrs.dim = None;
        lb.attrs.dimnames = None;
        if let Some(ref mut nms) = lb.attrs.names {
            let pad = (target_len > old_len).then(String::new);
            nms.resize(target_len, pad);
        }
        return Ok(());
    }
    let vb = x
        .make_atomic_mut(&mut vm.cow_copies)
        .map_err(|_| rt_err("invalid first argument to 'length<-'"))?;
    let old_len = vb.storage.len();
    match &mut vb.storage {
        AtomicStorage::Raw(v) => v.resize(target_len, 0),
        AtomicStorage::Logical(v) => v.resize(target_len, RLogical::Na),
        AtomicStorage::Integer(v) => v.resize(target_len, RInteger::NA),
        AtomicStorage::Double(v) => v.resize(target_len, RDouble::NA),
        AtomicStorage::Complex(v) => v.resize(target_len, RComplex::NA),
        AtomicStorage::Character(v) => v.resize(target_len, None),
    }
    vb.attrs.dim = None;
    vb.attrs.dimnames = None;
    if let Some(ref mut nms) = vb.attrs.names {
        let pad = (target_len > old_len).then(String::new);
        nms.resize(target_len, pad);
    }
    Ok(())
}

/// Evaluates `is.na(x) <- value` (`is.na<-` structural replacement primitive).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x, value]`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Updated [`EvalOutput`] (invisible).
///
/// # Errors
/// Propagates out-of-bounds, raw-vector, or non-vector errors.
pub fn eval_is_na_assign(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let mut iter = args.into_iter();
    let mut x = iter.next().map_or(RVal::Null, |(_, v)| v);
    let val = iter.next_back().map_or(RVal::Null, |(_, v)| v);
    if matches!(x, RVal::Null) {
        return Ok(EvalOutput::invis(RVal::Null));
    }
    let target_indices = resolve_is_na_target_indices(vm, &x, &val, env_id)?;
    apply_is_na_at_indices(vm, &mut x, target_indices)?;
    Ok(EvalOutput::invis(x))
}

/// Resolves 0-based element indices selected by `value` in `is.na(x) <- value`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Target vector [`RVal`].
/// * `val` - Logical mask, character names, or 1-based integer index vector.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// 0-based target indices to mark `NA`.
///
/// # Errors
/// Propagates integer coercion errors.
fn resolve_is_na_target_indices(
    vm: &mut Vm,
    x: &RVal,
    val: &RVal,
    env_id: u32,
) -> FlowResult<Vec<usize>> {
    let x_len = usize::try_from(x.r_len_u64()).unwrap_or(0);
    let mut target_indices = Vec::new();
    match val.typeof_str() {
        "logical" => {
            let lv = to_lgl_vec(val).unwrap_or_default();
            if !lv.is_empty() && x_len > 0 {
                for i in 0..x_len {
                    let flag = lv
                        .get(i.checked_rem(lv.len()).unwrap_or(0))
                        .copied()
                        .unwrap_or(RLogical::False);
                    if flag == RLogical::True {
                        target_indices.push(i);
                    }
                }
            }
        }
        "character" => {
            let keys = to_chr_vec(val).unwrap_or_default();
            let names_opt = x.attrs().and_then(|a| a.names.clone());
            for k_opt in keys {
                if let Some(k) = k_opt
                    && let Some(ref nms) = names_opt
                    && let Some(pos) = nms.iter().position(|n| n.as_deref() == Some(k.as_str()))
                {
                    target_indices.push(pos);
                }
            }
        }
        _ => {
            let mut warns = Vec::new();
            let iv = to_int_vec(val, &mut warns)?;
            vm.flush_warnings(warns, env_id)?;
            for item in iv {
                if let Some(idx1) = item.to_finite_i32()
                    && let Ok(u1) = usize::try_from(idx1)
                    && u1 >= 1
                    && u1 <= x_len
                {
                    target_indices.push(u1.saturating_sub(1));
                }
            }
        }
    }
    Ok(target_indices)
}

/// Writes typed `NA` values into `x` at every index in `target_indices`.
///
/// # Arguments
/// * `vm` - Active [`Vm`] (updates `cow_copies` on shared mutation).
/// * `x` - Target list or atomic vector [`RVal`].
/// * `target_indices` - 0-based indices to replace with `NA`.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on raw vectors or non-vectors.
fn apply_is_na_at_indices(vm: &mut Vm, x: &mut RVal, target_indices: Vec<usize>) -> FlowResult<()> {
    if let RVal::List(rc) = x {
        if Rc::strong_count(rc) > 1 {
            vm.cow_copies = vm.cow_copies.saturating_add(1);
        }
        let lb = Rc::make_mut(rc);
        for idx in target_indices {
            let _ = lb
                .elems
                .get_mut(idx)
                .map(|s| *s = RVal::scalar_lgl(RLogical::Na));
        }
        return Ok(());
    }
    let vb = x
        .make_atomic_mut(&mut vm.cow_copies)
        .map_err(|_| rt_err("is.na() applied to non-(list or vector)"))?;
    for idx in target_indices {
        match &mut vb.storage {
            AtomicStorage::Logical(v) => {
                let _ = v.get_mut(idx).map(|s| *s = RLogical::Na);
            }
            AtomicStorage::Integer(v) => {
                let _ = v.get_mut(idx).map(|s| *s = RInteger::NA);
            }
            AtomicStorage::Double(v) => {
                let _ = v.get_mut(idx).map(|s| *s = RDouble::NA);
            }
            AtomicStorage::Complex(v) => {
                let _ = v.get_mut(idx).map(|s| *s = RComplex::NA);
            }
            AtomicStorage::Character(v) => {
                let _ = v.get_mut(idx).map(|s| *s = None);
            }
            AtomicStorage::Raw(_) => {
                return Err(rt_err("is.na<- not supported on raw vectors").into());
            }
        }
    }
    Ok(())
}
