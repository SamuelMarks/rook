// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `ReferenceClasses` `$` / `$<-`, instance methods (`$field`, `$copy`, `$show`), and `callSuper`.

use super::introspection::build_class_representation;
use super::refclasses::{
    bind_ref_method_with_super, build_ref_generator_object, extract_ref_instance_env,
    get_ref_class_def, instantiate_ref_class, lock_single_binding_in_env,
    unpack_forwarded_list_args,
};
use super::{RefClassDef, RefFieldSpec};
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::value::{EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use std::collections::{BTreeSet, VecDeque};

/// Evaluates built-in `envRefClass` instance methods (`.rook_refinst_op(.self, op, args_list)`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[.self, op, args_list]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Instance method [`EvalOutput`].
///
/// # Errors
/// Propagates invalid field, locked binding, or copy errors.
pub fn eval_refinst_op(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let inst = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let op = args
        .get(1)
        .and_then(|(_, v)| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let forwarded = unpack_forwarded_list_args(args.get(2).map_or(&RVal::Null, |(_, v)| v));
    let (cname, src_eid) = extract_ref_instance_env(&inst)?;
    let rdef = get_ref_class_def(vm, &cname)?;

    match op.as_str() {
        "field" => {
            let fname = forwarded
                .first()
                .and_then(|(_, v)| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .ok_or_else(|| rt_err("missing field 'name' in $field()"))?;
            if let Some((_, new_val)) = forwarded.get(1) {
                assign_ref_class_field(vm, &inst, &fname, new_val.clone())?;
                return Ok(EvalOutput::invis(new_val.clone()));
            }
            eval_ref_class_dollar(vm, &inst, &fname)
        }
        "initFields" => {
            apply_ref_init_fields(vm, &inst, forwarded)?;
            Ok(EvalOutput::invis(inst))
        }
        "copy" => eval_refinst_copy_op(vm, &cname, src_eid, &rdef, &forwarded, env_id),
        "getRefClass" => Ok(EvalOutput::vis(build_ref_generator_object(vm, &cname))),
        "getClass" => {
            let rep = build_class_representation(vm, &cname, false).unwrap_or(RVal::Null);
            Ok(EvalOutput::vis(rep))
        }
        _ => {
            let mut lines = vec![format!("Reference class object of class \"{cname}\"")];
            for fk in rdef.fields.keys() {
                let fv = vm.lookup_var(src_eid, fk, false)?;
                lines.push(format!("Field \"{fk}\":\n{}", format_rval_for_print(&fv)));
            }
            vm.emit_stdout_str(&format!("{}\n", lines.join("\n")));
            Ok(EvalOutput::invis(inst))
        }
    }
}

/// Evaluates `inst$copy(shallow = FALSE)` cloning a `ReferenceClass` environment and fields.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Class name.
/// * `src_eid` - Source `.xData` environment id.
/// * `rdef` - Registered [`RefClassDef`].
/// * `forwarded` - Unpacked `$copy(...)` arguments.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Cloned `ReferenceClass` [`EvalOutput`].
///
/// # Errors
/// Propagates nested `$copy` or condition evaluation errors.
fn eval_refinst_copy_op(
    vm: &mut Vm,
    cname: &str,
    src_eid: u32,
    rdef: &RefClassDef,
    forwarded: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let shallow = forwarded
        .first()
        .map(|(_, v)| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let fresh = instantiate_ref_class(vm, cname, Vec::new(), env_id)?;
    let dst_eid = extract_ref_instance_env(&fresh).map_or(src_eid, |(_, e)| e);
    let _ = usize::try_from(dst_eid)
        .ok()
        .and_then(|i| vm.envs.get_mut(i))
        .map(|d_env| d_env.locked_bindings.clear());
    for (fk, spec) in &rdef.fields {
        if matches!(spec, RefFieldSpec::TypedClass(_)) {
            let mut fv = vm.lookup_var(src_eid, fk, false).unwrap_or(RVal::Null);
            if !shallow
                && let RVal::S4(ref sub_s4) = fv
                && vm.ref_classes.contains_key(&sub_s4.class_name)
            {
                fv = eval_refinst_op(
                    vm,
                    &[
                        (None, fv),
                        (None, RVal::scalar_str("copy".to_owned())),
                        (None, RVal::Null),
                    ],
                    env_id,
                )?
                .value;
            }
            vm.set_var(dst_eid, fk.clone(), fv);
        }
    }
    for lf in &rdef.locked_fields {
        lock_single_binding_in_env(vm, dst_eid, lf);
    }
    Ok(EvalOutput::vis(fresh))
}

/// Evaluates `callSuper(...)` inside a `ReferenceClasses` method.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[.self, owner_cls, method_name, args_list]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Superclass method [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when no superclass defines `method_name`.
pub fn eval_ref_call_super(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let inst = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let owner_cls = args
        .get(1)
        .and_then(|(_, v)| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let mname = args
        .get(2)
        .and_then(|(_, v)| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let forwarded = unpack_forwarded_list_args(args.get(3).map_or(&RVal::Null, |(_, v)| v));
    let (_, inst_eid) = extract_ref_instance_env(&inst)?;

    let mut queue: VecDeque<String> = vm
        .ref_classes
        .get(&owner_cls)
        .map_or_else(VecDeque::new, |odef| {
            odef.contains.iter().cloned().collect()
        });
    let mut visited = BTreeSet::new();
    while let Some(anc) = queue.pop_front() {
        if !visited.insert(anc.clone()) {
            continue;
        }
        if let Some((found_fn, next_sups)) = vm.ref_classes.get(&anc).map(|adef| {
            (
                adef.direct_methods.get(&mname).cloned(),
                adef.contains.clone(),
            )
        }) {
            if let Some(sup_mfn) = found_fn {
                let scoped = bind_ref_method_with_super(vm, inst_eid, &anc, &mname, &sup_mfn);
                return vm.invoke_evaluated_callable(scoped, forwarded, env_id);
            }
            queue.extend(next_sups);
        }
    }

    if mname == "initialize" {
        apply_ref_init_fields(vm, &inst, forwarded)?;
        return Ok(EvalOutput::invis(inst));
    }
    Err(rt_err(format!(
        "no superclass method '{mname}' found for callSuper() from class '{owner_cls}'"
    ))
    .into())
}

/// Reads a field or bound method from a `ReferenceClass` instance (`obj$name`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `inst` - `ReferenceClass` [`RVal::S4`] instance.
/// * `field_name` - Requested field or method name.
///
/// # Returns
/// Resolved field or method [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `field_name` is undeclared on `inst`.
pub fn eval_ref_class_dollar(vm: &mut Vm, inst: &RVal, field_name: &str) -> FlowResult {
    let (cname, eid) = extract_ref_instance_env(inst)?;
    if !usize::try_from(eid)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .is_some_and(|e| e.bindings.contains_key(field_name))
        && let Some((owner_cls, mfn)) = lookup_inherited_ref_method(vm, &cname, field_name)
    {
        let scoped = bind_ref_method_with_super(vm, eid, &owner_cls, field_name, &mfn);
        vm.set_var(eid, field_name.to_owned(), scoped);
    }
    let exists = usize::try_from(eid)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .is_some_and(|e| e.bindings.contains_key(field_name));
    if !exists {
        return Err(rt_err(format!(
            "'{field_name}' is not a valid field or method name for reference class \"{cname}\""
        ))
        .into());
    }
    Ok(EvalOutput::vis(vm.lookup_var(eid, field_name, false)?))
}

/// Searches `class_name` and its `contains` ancestor `RefClassDef`s for `method_name`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `class_name` - Starting `ReferenceClass` name.
/// * `method_name` - Queried method name.
///
/// # Returns
/// `Some((defining_class, method_closure))` when defined directly or on a superclass.
#[must_use]
fn lookup_inherited_ref_method(
    vm: &Vm,
    class_name: &str,
    method_name: &str,
) -> Option<(String, RVal)> {
    let mut queue = VecDeque::from([class_name.to_owned()]);
    let mut visited = BTreeSet::new();
    while let Some(cur) = queue.pop_front() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        if let Some(rdef) = vm.ref_classes.get(&cur) {
            if let Some(mfn) = rdef.direct_methods.get(method_name) {
                return Some((cur, mfn.clone()));
            }
            for sup in &rdef.contains {
                queue.push_back(sup.clone());
            }
        }
    }
    None
}

/// Assigns `rhs_val` into field `field_name` of `ReferenceClass` instance `inst` (`inst$f <- v`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `inst` - Target `ReferenceClass` [`RVal::S4`].
/// * `field_name` - Field name.
/// * `rhs_val` - Replacement [`RVal`].
///
/// # Returns
/// `Ok(())` once `inst`'s `.xData` environment is updated in place.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on undeclared, locked, or ill-typed field.
pub fn assign_ref_class_field(
    vm: &mut Vm,
    inst: &RVal,
    field_name: &str,
    rhs_val: RVal,
) -> FlowResult<()> {
    let (cname, eid) = extract_ref_instance_env(inst)?;
    let Some(spec) = vm
        .ref_classes
        .get(&cname)
        .and_then(|r| r.fields.get(field_name).cloned())
    else {
        return Err(rt_err(format!(
            "'{field_name}' is not a field of reference class \"{cname}\""
        ))
        .into());
    };
    if let RefFieldSpec::TypedClass(ref req_cls) = spec
        && req_cls != "ANY"
        && !vm.s4_value_matches_class(&rhs_val, req_cls)
    {
        return Err(rt_err(format!(
            "invalid replacement for field '{field_name}' in reference class '{cname}': expected '{req_cls}'"
        ))
        .into());
    }
    vm.write_var_checked(eid, field_name.to_owned(), rhs_val)
}

/// Applies `initFields(...)` named field assignments onto a `ReferenceClass` instance.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `inst` - Target `ReferenceClass` [`RVal::S4`].
/// * `named_args` - `(optional_tag, RVal)` field initializers.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unnamed-argument, undeclared-field, or field-type errors.
pub(super) fn apply_ref_init_fields(
    vm: &mut Vm,
    inst: &RVal,
    named_args: Vec<(Option<String>, RVal)>,
) -> FlowResult<()> {
    for (tag_opt, val) in named_args {
        let fname = tag_opt.ok_or_else(|| {
            rt_err("unnamed arguments are not allowed in default ReferenceClass initialization")
        })?;
        assign_ref_class_field(vm, inst, &fname, val)?;
    }
    Ok(())
}
