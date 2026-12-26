// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `setAs`, `as`, `as<-`, `canCoerce`, `extends`, `slot`, `slotNames`, `.hasSlot`, and `xtfrm`.

pub use super::internal_generics::{
    eval_is_na_assign, eval_length_assign, eval_sort_classed_via_xtfrm, try_dispatch_cbind_rbind,
    try_dispatch_internal_generic, try_oop_group_dispatch, try_oop_unary_op,
};

use super::classes::{
    build_s4_prototype_instance, default_s4_initialize, is_s4_virtual_class, run_valid_object,
    s4_extends_chain,
};
use super::{S4CoerceDef, extract_class_name_arg, extract_req_class_name, is_base_data_slot_class};
use rook_core::{RComplex, RInteger};
use rook_eval_core::coerce::{to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec};
use rook_eval_core::core_types::is_data_frame;
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, S4Box, rt_err};
use rook_eval_core::vm::Vm;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Dispatches S4 slot-inspection, inheritance-query, and coercion builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates missing slot, invalid class argument, or coercion errors.
pub(super) fn eval_s4_slot_or_coerce_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "slot" => {
            let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
            let sname = Vm::arg_by_tag_or_pos(args, "name", 1)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            let RVal::S4(s4) = obj else {
                return Err(rt_err("object is not S4").into());
            };
            let val = s4
                .slots
                .get(&sname)
                .cloned()
                .ok_or_else(|| rt_err(format!("no slot of name \"{sname}\"")))?;
            Ok(EvalOutput::vis(val))
        }
        "slotNames" => Ok(eval_slot_names(vm, args)),
        ".hasSlot" => {
            let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
            let sname = Vm::arg_by_tag_or_pos(args, "name", 1)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            let has = matches!(obj, RVal::S4(s4) if s4.slots.contains_key(&sname));
            Ok(EvalOutput::vis(RVal::scalar_bool(has)))
        }
        "isS4" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            Ok(EvalOutput::vis(RVal::scalar_bool(matches!(x, RVal::S4(_)))))
        }
        "is" => eval_s4_is(vm, args),
        "setAs" => eval_set_as(vm, args, env_id),
        "as" => eval_s4_as(vm, args, env_id),
        "as<-" => eval_s4_as_replace(vm, args, env_id),
        "canCoerce" => {
            let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
            let target = extract_class_name_arg(
                Vm::arg_by_tag_or_pos(args, "Class", 1).unwrap_or(&RVal::Null),
            )?;
            Ok(EvalOutput::vis(RVal::scalar_bool(s4_can_coerce(
                vm, obj, &target,
            ))))
        }
        _ => eval_extends(vm, args),
    }
}

/// Evaluates `slotNames(x)` on an S4 object or class-name character string.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x]`.
///
/// # Returns
/// Character vector [`EvalOutput`] of slot names.
#[must_use]
fn eval_slot_names(vm: &Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(&RVal::Null, |(_, v)| v);
    let cname = match x {
        RVal::S4(s4) => Some(s4.class_name.clone()),
        RVal::Atomic(_) | RVal::AltRep(_) if x.typeof_str() == "character" => to_chr_vec(x)
            .ok()
            .and_then(|v| v.first().cloned().flatten()),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    };
    let names_vec: Vec<Option<String>> = cname
        .and_then(|c| vm.s4_all_slots(&c))
        .map_or_else(Vec::new, |m| m.into_keys().map(Some).collect());
    EvalOutput::vis(RVal::chr_vec(names_vec))
}

/// Evaluates `is(object, class2)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[object, class2]`.
///
/// # Returns
/// Extended class vector when `class2` is omitted, or scalar logical membership check.
///
/// # Errors
/// Propagates character coercion errors on `class2`.
fn eval_s4_is(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0).unwrap_or(&RVal::Null);
    let Some(cls2_v) = Vm::arg_by_tag_or_pos(args, "class2", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        let classes = vm.class_of(obj);
        let primary = classes.first().map_or("ANY", String::as_str);
        let all = s4_extends_chain(vm, primary);
        return Ok(EvalOutput::vis(RVal::chr_vec(
            all.into_iter().map(Some).collect(),
        )));
    };
    let cls2 = to_chr_vec(cls2_v)?
        .first()
        .cloned()
        .flatten()
        .unwrap_or_default();
    Ok(EvalOutput::vis(RVal::scalar_bool(
        vm.s4_value_matches_class(obj, &cls2),
    )))
}

/// Evaluates `setAs(from, to, def, replace = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Invisible `to` class name [`EvalOutput`].
///
/// # Errors
/// Propagates missing `from`, `to`, or `def` errors.
fn eval_set_as(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let from_cls = extract_req_class_name(args, "from", 0, "missing 'from' in setAs")?;
    let to_cls = extract_req_class_name(args, "to", 1, "missing 'to' in setAs")?;
    let def_raw = Vm::arg_by_tag_or_pos(args, "def", 2)
        .cloned()
        .ok_or_else(|| rt_err("missing 'def' in setAs"))?;
    let def_fn = vm.resolve_fun_arg(def_raw, env_id)?;
    let replace_fn = if let Some(rep_raw) = Vm::arg_by_tag_or_pos(args, "replace", 3)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        Some(vm.resolve_fun_arg(rep_raw.clone(), env_id)?)
    } else {
        None
    };
    vm.s4_coercions.insert(
        (from_cls, to_cls.clone()),
        S4CoerceDef { def_fn, replace_fn },
    );
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::scalar_str(to_cls)))
}

/// Evaluates `canCoerce(object, Class)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Candidate source [`RVal`].
/// * `target` - Target class name.
///
/// # Returns
/// `true` when `as(obj, target)` has a valid coercion path.
#[must_use]
pub fn s4_can_coerce(vm: &Vm, obj: &RVal, target: &str) -> bool {
    if vm.s4_value_matches_class(obj, target) {
        return true;
    }
    for cls in vm.class_of(obj) {
        for anc in s4_extends_chain(vm, &cls) {
            if vm
                .s4_coercions
                .contains_key(&(anc.clone(), target.to_owned()))
            {
                return true;
            }
            if !is_s4_virtual_class(vm, target)
                && vm.s4_classes.contains_key(target)
                && vm.s4_inheritance_distance(target, &anc).is_some()
            {
                return true;
            }
        }
    }
    !matches!(obj, RVal::S4(_))
        && matches!(
            target,
            "numeric"
                | "double"
                | "integer"
                | "logical"
                | "character"
                | "complex"
                | "raw"
                | "list"
                | "matrix"
                | "data.frame"
        )
}

/// Evaluates `as(object, Class, strict = TRUE, ext = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[object, Class, strict, ext]`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Coerced [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when no coercion path exists or fails.
fn eval_s4_as(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let obj = Vm::arg_by_tag_or_pos(args, "object", 0)
        .cloned()
        .ok_or_else(|| rt_err("missing 'object' in as()"))?;
    let target = extract_req_class_name(args, "Class", 1, "missing 'Class' in as()")?;
    let strict = Vm::arg_by_tag_or_pos(args, "strict", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let obj_classes = vm.class_of(&obj);
    if obj_classes.first().map(String::as_str) == Some(target.as_str()) {
        return Ok(EvalOutput::vis(obj));
    }

    for cls in &obj_classes {
        for anc in s4_extends_chain(vm, cls) {
            if let Some(cdef) = vm.s4_coercions.get(&(anc, target.clone())).cloned() {
                return vm.invoke_evaluated_callable(cdef.def_fn, vec![(None, obj)], env_id);
            }
        }
    }

    if vm.s4_value_matches_class(&obj, &target) {
        return project_s4_to_superclass(vm, obj, target, strict, env_id);
    }

    if let RVal::S4(ref s4) = obj
        && !is_s4_virtual_class(vm, &target)
        && vm
            .s4_inheritance_distance(&target, &s4.class_name)
            .is_some()
    {
        let proto = build_s4_prototype_instance(vm, &target).unwrap_or(RVal::Null);
        let promoted = default_s4_initialize(vm, proto, vec![(None, obj)], env_id)?;
        return Ok(EvalOutput::vis(promoted));
    }

    if !matches!(obj, RVal::S4(_)) {
        return coerce_to_base_class(vm, obj, &target, env_id);
    }

    let from_name = obj_classes.first().map_or("unknown", String::as_str);
    Err(rt_err(format!(
        "no method or default for coercing \"{from_name}\" to \"{target}\""
    ))
    .into())
}

/// Projects an `is(obj, target)` instance onto superclass `target` when `strict == true`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Source [`RVal`] matching `target`.
/// * `target` - Superclass name.
/// * `strict` - Whether to strip subclass-only slots.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Projected superclass [`EvalOutput`].
///
/// # Errors
/// Propagates base coercion errors.
fn project_s4_to_superclass(
    vm: &mut Vm,
    obj: RVal,
    target: String,
    strict: bool,
    env_id: u32,
) -> FlowResult {
    if !strict || is_s4_virtual_class(vm, &target) {
        return Ok(EvalOutput::vis(obj));
    }
    if let RVal::S4(ref s4) = obj {
        if is_base_data_slot_class(&target) {
            let dv = s4.slots.get(".Data").cloned().unwrap_or(RVal::Null);
            return coerce_to_base_class(vm, dv, &target, env_id);
        }
        let sup_schema = vm.s4_all_slots(&target).unwrap_or_default();
        let mut sup_slots = BTreeMap::new();
        for k in sup_schema.keys() {
            let v = s4.slots.get(k).cloned().unwrap_or(RVal::Null);
            sup_slots.insert(k.clone(), v);
        }
        return Ok(EvalOutput::vis(RVal::S4(Rc::new(S4Box {
            class_name: target,
            slots: sup_slots,
        }))));
    }
    coerce_to_base_class(vm, obj, &target, env_id)
}

/// Coerces a non-S4 value to a built-in R base class (`numeric`, `integer`, `list`, `matrix`, etc.).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Source [`RVal`].
/// * `target` - Target base class name.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Coerced [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `target` is not a base coercion class.
fn coerce_to_base_class(vm: &mut Vm, obj: RVal, target: &str, env_id: u32) -> FlowResult {
    let builtin_name = match target {
        "numeric" | "double" => "as.numeric",
        "integer" => "as.integer",
        "logical" => "as.logical",
        "character" => "as.character",
        "complex" => "as.complex",
        "raw" => "as.raw",
        "list" => "as.list",
        "matrix" => "as.matrix",
        "data.frame" => "as.data.frame",
        _ => {
            let classes = vm.class_of(&obj);
            let from_name = classes.first().map_or("unknown", String::as_str);
            return Err(rt_err(format!(
                "no method or default for coercing \"{from_name}\" to \"{target}\""
            ))
            .into());
        }
    };
    vm.call_builtin(builtin_name, vec![(None, obj)], env_id)
}

/// Evaluates `as(object, Class) <- value` (`as<-`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[object, Class, value]`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Updated object [`EvalOutput`] (invisible).
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if no replacement coercion exists.
fn eval_s4_as_replace(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let obj = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let target = extract_class_name_arg(args.get(1).map_or(&RVal::Null, |(_, v)| v))?;
    let val = args.last().map_or(RVal::Null, |(_, v)| v.clone());

    for cls in vm.class_of(&obj) {
        for anc in s4_extends_chain(vm, &cls) {
            if let Some(rfn) = vm
                .s4_coercions
                .get(&(anc, target.clone()))
                .and_then(|c| c.replace_fn.clone())
            {
                let out = vm.invoke_evaluated_callable(
                    rfn,
                    vec![(None, obj), (Some("value".to_owned()), val)],
                    env_id,
                )?;
                return Ok(EvalOutput::invis(out.value));
            }
        }
    }
    if let (RVal::S4(orig_s4), RVal::S4(rep_s4)) = (&obj, &val)
        && vm
            .s4_inheritance_distance(&orig_s4.class_name, &target)
            .is_some()
        && vm.s4_value_matches_class(&val, &target)
    {
        let sup_schema = vm.s4_all_slots(&target).unwrap_or_default();
        let mut merged = orig_s4.slots.clone();
        for k in sup_schema.keys() {
            let _ = rep_s4
                .slots
                .get(k)
                .cloned()
                .map(|sv| merged.insert(k.clone(), sv));
        }
        let updated = RVal::S4(Rc::new(S4Box {
            class_name: orig_s4.class_name.clone(),
            slots: merged,
        }));
        let _ = run_valid_object(vm, &updated, false, false, env_id)?;
        return Ok(EvalOutput::invis(updated));
    }
    Err(rt_err(format!(
        "no 'replace' method defined for as(x, \"{target}\") <- value"
    ))
    .into())
}

/// Evaluates `extends(class1, class2 = NULL, maybe = TRUE, fullInfo = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[class1, class2, ...]`.
///
/// # Returns
/// Extended class vector when `class2` is omitted, or logical scalar when `class2` is supplied.
///
/// # Errors
/// Propagates missing `class1` errors.
fn eval_extends(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let c1 = extract_req_class_name(args, "class1", 0, "missing 'class1' in extends()")?;
    let Some(c2_arg) = Vm::arg_by_tag_or_pos(args, "class2", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    else {
        let chain = s4_extends_chain(vm, &c1);
        return Ok(EvalOutput::vis(RVal::chr_vec(
            chain.into_iter().map(Some).collect(),
        )));
    };
    let c2 = extract_class_name_arg(c2_arg)?;
    Ok(EvalOutput::vis(RVal::scalar_bool(
        vm.s4_inheritance_distance(&c1, &c2).is_some(),
    )))
}

/// Evaluates `xtfrm(x)` and `xtfrm.default(x)` producing an order-preserving numeric rank proxy.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[x]`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Numeric or integer rank [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `x` is a data frame or unorderable.
pub fn eval_xtfrm_default(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let x = args.first().map_or(&RVal::Null, |(_, v)| v);
    if is_data_frame(x) {
        return Err(rt_err("cannot xtfrm data frames").into());
    }
    if matches!(x, RVal::Null) {
        return Ok(EvalOutput::vis(RVal::int_vec(Vec::new())));
    }
    match x.typeof_str() {
        "integer" | "logical" => {
            let mut warns = Vec::new();
            let ints = to_int_vec(x, &mut warns).unwrap_or_default();
            Ok(EvalOutput::vis(RVal::int_vec(ints)))
        }
        "double" => {
            let mut warns = Vec::new();
            let dbls = to_dbl_vec(x, &mut warns).unwrap_or_default();
            Ok(EvalOutput::vis(RVal::dbl_vec(dbls)))
        }
        "character" | "raw" | "complex" => {
            eval_xtfrm_ordered_ranks(vm, x, env_id).map(EvalOutput::vis)
        }
        _ => Err(rt_err("cannot xtfrm this object").into()),
    }
}

/// Computes dense tie-preserving integer ranks for `character`, `raw`, or `complex` vectors.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Atomic vector of type `"character"`, `"raw"`, or `"complex"`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Integer rank vector [`RVal`] with `NA_integer_` at `NA` positions.
///
/// # Errors
/// Propagates errors from `order()`.
fn eval_xtfrm_ordered_ranks(vm: &mut Vm, x: &RVal, env_id: u32) -> FlowResult<RVal> {
    let n = usize::try_from(x.r_len_u64()).unwrap_or(0);
    vm.call_builtin(
        "order",
        vec![
            (None, x.clone()),
            (Some("na.last".to_owned()), RVal::scalar_bool(true)),
        ],
        env_id,
    )
    .map(|ord_out| {
        let mut warns = Vec::new();
        let ord = to_int_vec(&ord_out.value, &mut warns).unwrap_or_default();
        let is_na_mask: Vec<bool> = match x.typeof_str() {
            "character" => to_chr_vec(x)
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.is_none())
                .collect(),
            "complex" => to_cplx_vec(x, &mut Vec::new())
                .unwrap_or_default()
                .into_iter()
                .map(RComplex::is_na)
                .collect(),
            _ => vec![false; n],
        };
        let strs_opt = (x.typeof_str() == "character")
            .then(|| to_chr_vec(x).ok())
            .flatten();
        let mut ranks = vec![RInteger::NA; n];
        let mut cur_rank: i32 = 0;
        let mut prev_pos: Option<usize> = None;
        for r_idx1 in ord {
            let pos0 =
                usize::try_from(r_idx1.to_finite_i32().unwrap_or(1).saturating_sub(1)).unwrap_or(0);
            if is_na_mask.get(pos0).copied().unwrap_or(false) {
                continue;
            }
            let same_as_prev =
                prev_pos.is_some_and(|pp| same_xtfrm_elem(x, strs_opt.as_deref(), pp, pos0));
            if !same_as_prev {
                cur_rank = cur_rank.saturating_add(1);
            }
            prev_pos = Some(pos0);
            let rank_int = RInteger::from_finite_i32(cur_rank).unwrap_or(RInteger::NA);
            let _ = ranks.get_mut(pos0).map(|slot| *slot = rank_int);
        }
        RVal::int_vec(ranks)
    })
}

/// Checks whether elements at 0-based positions `pp` and `pos0` of `x` are equal for `xtfrm` ties.
///
/// # Arguments
/// * `x` - Source vector [`RVal`].
/// * `strs_opt` - Pre-extracted character slice when `x` is `"character"`.
/// * `pp` - Previous 0-based index.
/// * `pos0` - Current 0-based index.
///
/// # Returns
/// `true` when both elements compare equal.
#[must_use]
fn same_xtfrm_elem(x: &RVal, strs_opt: Option<&[Option<String>]>, pp: usize, pos0: usize) -> bool {
    if let Some(sv) = strs_opt {
        return sv.get(pp) == sv.get(pos0);
    }
    let idx_of = |p: usize| {
        RVal::scalar_int(
            RInteger::from_finite_i32(i32::try_from(p.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE),
        )
    };
    let mut w = Vec::new();
    eval_subset_single(x, &[idx_of(pp)], true, &mut w).ok()
        == eval_subset_single(x, &[idx_of(pos0)], true, &mut w).ok()
}
