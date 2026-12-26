// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `selectMethod`, `getMethod`, `findMethod`, `showMethods`, `getClass`, `validObject`, and `remove*`.

use super::classes::{is_s4_virtual_class, s4_extends_chain};
use super::generics_dispatch::{normalize_s4_signature, rank_s4_candidates};
use super::{
    S4GroupKind, extract_req_class_name, is_base_data_slot_class, is_builtin_virtual_class,
};
use rook_core::RLogical;
use rook_eval_core::coerce::{to_chr_vec, to_lgl_vec};
use rook_eval_core::oop::S4MethodDef;
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, RAttrs, RVal, S4Box, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Evaluates S4 method/class introspection and removal builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Introspection builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Introspection [`EvalOutput`].
///
/// # Errors
/// Propagates missing generic/class/method errors when `optional = FALSE`.
pub fn eval_s4_introspection_builtin(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    match name {
        "isGeneric" => {
            let fname = Vm::arg_by_tag_or_pos(args, "fdef", 0)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            let is_g = vm.s4_generics.contains_key(&fname)
                || S4GroupKind::from_group_name(&fname).is_some();
            Ok(EvalOutput::vis(RVal::scalar_bool(is_g)))
        }
        "getGenerics" => {
            let names: Vec<Option<String>> = vm.s4_generics.keys().cloned().map(Some).collect();
            Ok(EvalOutput::vis(RVal::chr_vec(names)))
        }
        "getClasses" => {
            let names: Vec<Option<String>> = vm.s4_classes.keys().cloned().map(Some).collect();
            Ok(EvalOutput::vis(RVal::chr_vec(names)))
        }
        "getClass" | "getClassDef" => {
            let cname = extract_req_class_name(args, "Class", 0, "missing 'Class'")?;
            let force = Vm::arg_by_tag_or_pos(args, ".Force", 1)
                .map(|v| vm.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(false);
            if let Some(rep) = build_class_representation(vm, &cname, force) {
                return Ok(EvalOutput::vis(rep));
            }
            if name == "getClassDef" {
                return Ok(EvalOutput::vis(RVal::Null));
            }
            Err(rt_err(format!("“{cname}” is not a defined class")).into())
        }
        "selectMethod" | "getMethod" | "findMethod" | "hasMethod" | "existsMethod" => {
            eval_s4_method_query(vm, name, args)
        }
        "showMethods" => eval_show_methods(vm, args),
        _ => eval_s4_remove_op(vm, name, args),
    }
}

/// Evaluates `selectMethod`, `getMethod`, `findMethod`, `hasMethod`, and `existsMethod`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Query builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Selected callable, environment list, or boolean [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `optional = FALSE` and missing.
fn eval_s4_method_query(vm: &Vm, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
    let fname = Vm::arg_by_tag_or_pos(args, "f", 0)
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .ok_or_else(|| rt_err(format!("missing 'f' in {name}")))?;
    let sig_arg = Vm::arg_by_tag_or_pos(args, "signature", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
    let sig_vec: Vec<String> = if let Some(sv) = sig_arg {
        to_chr_vec(sv)?.into_iter().flatten().collect()
    } else {
        Vec::new()
    };
    if matches!(name, "hasMethod" | "existsMethod") && sig_vec.is_empty() {
        let has_any = vm
            .s4_generics
            .get(&fname)
            .is_some_and(|g| name == "hasMethod" || !g.methods.is_empty());
        return Ok(EvalOutput::vis(RVal::scalar_bool(has_any)));
    }
    let optional = Vm::arg_by_tag_or_pos(args, "optional", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let use_inherited = name == "selectMethod"
        && Vm::arg_by_tag_or_pos(args, "useInherited", usize::MAX)
            .map(|v| vm.eval_scalar_cond(v))
            .transpose()?
            .unwrap_or(true);
    let Some(gdef) = vm.s4_generics.get(&fname) else {
        return match name {
            "hasMethod" | "existsMethod" => Ok(EvalOutput::vis(RVal::scalar_bool(false))),
            "findMethod" => Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None))),
            _ if optional => Ok(EvalOutput::vis(RVal::Null)),
            _ => Err(rt_err(format!("no generic function '{fname}'")).into()),
        };
    };
    let norm_sig = sig_arg.map_or_else(
        || vec!["ANY".to_owned(); gdef.param_names.len()],
        |sv| normalize_s4_signature(sv, &sig_vec, &gdef.param_names),
    );
    if !use_inherited {
        let exact_fn = gdef
            .methods
            .iter()
            .find(|m| m.signature == norm_sig)
            .map(|m| m.method_fn.clone());
        return match (name, exact_fn) {
            ("hasMethod" | "existsMethod", found) => {
                Ok(EvalOutput::vis(RVal::scalar_bool(found.is_some())))
            }
            ("findMethod", Some(_)) => Ok(EvalOutput::vis(RVal::list_with_names(
                vec![RVal::Env(Vm::GLOBAL_ENV)],
                None,
            ))),
            ("findMethod", None) => Ok(EvalOutput::vis(RVal::list_with_names(Vec::new(), None))),
            (_, Some(mfn)) => Ok(EvalOutput::vis(mfn)),
            (_, None) if optional => Ok(EvalOutput::vis(RVal::Null)),
            _ => Err(rt_err(format!(
                "no method defined for function '{fname}' and signature {}",
                norm_sig.join(", ")
            ))
            .into()),
        };
    }
    let per_pos: Vec<Vec<String>> = norm_sig.iter().map(|s| vec![s.clone()]).collect();
    let groups = S4GroupKind::enclosing_groups(&fname);
    let mut chain_names = vec![(fname.as_str(), 0)];
    for (idx, grp) in groups.iter().enumerate() {
        chain_names.push((grp.as_str(), idx.saturating_add(1)));
    }
    let (ranked, _, _, default_fn) = rank_s4_candidates(vm, &chain_names, &per_pos);
    if let Some(best) = ranked.first() {
        return Ok(EvalOutput::vis(best.method_fn.clone()));
    }
    if let Some(dfn) = default_fn {
        return Ok(EvalOutput::vis(dfn));
    }
    if optional {
        return Ok(EvalOutput::vis(RVal::Null));
    }
    Err(rt_err(format!(
        "no inherited method found for function '{fname}' and signature {}",
        norm_sig.join(", ")
    ))
    .into())
}

/// Evaluates `showMethods(f, classes, printTo = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible character vector of formatted summary lines.
///
/// # Errors
/// Propagates character or logical coercion errors.
fn eval_show_methods(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let f_filter: Vec<String> = if let Some(fv) =
        Vm::arg_by_tag_or_pos(args, "f", 0).filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        to_chr_vec(fv)?.into_iter().flatten().collect()
    } else {
        Vec::new()
    };
    let cls_filter: Vec<String> = if let Some(cv) =
        Vm::arg_by_tag_or_pos(args, "classes", usize::MAX)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        to_chr_vec(cv)?.into_iter().flatten().collect()
    } else {
        Vec::new()
    };
    let print_to = Vm::arg_by_tag_or_pos(args, "printTo", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let mut lines: Vec<String> = Vec::new();
    for (gname, gdef) in &vm.s4_generics {
        if !f_filter.is_empty() && !f_filter.iter().any(|f| f == gname) {
            continue;
        }
        let matching_methods: Vec<&S4MethodDef> = gdef
            .methods
            .iter()
            .filter(|m| {
                cls_filter.is_empty()
                    || m.signature
                        .iter()
                        .any(|s| cls_filter.iter().any(|cf| cf == s))
            })
            .collect();
        if matching_methods.is_empty() && !cls_filter.is_empty() {
            continue;
        }
        lines.push(format!("Function: {gname}"));
        if matching_methods.is_empty() {
            lines.push("<No methods>".to_owned());
        } else {
            for m in matching_methods {
                let pairs: Vec<String> = gdef
                    .param_names
                    .iter()
                    .zip(&m.signature)
                    .map(|(p, s)| format!("{p}=\"{s}\""))
                    .collect();
                lines.push(pairs.join(", "));
            }
        }
    }
    if print_to && !lines.is_empty() {
        vm.emit_stdout_str(&format!("{}\n", lines.join("\n")));
    }
    Ok(EvalOutput::invis(RVal::chr_vec(
        lines.into_iter().map(Some).collect(),
    )))
}

/// Evaluates `removeClass`, `removeGeneric`, and `removeMethod`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Removal builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Scalar logical indicating whether an entry was removed.
///
/// # Errors
/// Propagates missing `Class`, `f`, or `signature` errors.
fn eval_s4_remove_op(vm: &mut Vm, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
    match name {
        "removeClass" => {
            let cname = extract_req_class_name(args, "Class", 0, "missing 'Class' in removeClass")?;
            let removed = vm.s4_classes.remove(&cname).is_some();
            let _ = vm.ref_classes.remove(&cname);
            for udef in vm.s4_classes.values_mut() {
                udef.union_members.retain(|m| m != &cname);
                udef.contains.retain(|c| c != &cname);
            }
            if removed {
                vm.s4_dispatch_epoch.bump();
            }
            Ok(EvalOutput::vis(RVal::scalar_bool(removed)))
        }
        "removeGeneric" => {
            let fname = Vm::arg_by_tag_or_pos(args, "f", 0)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .ok_or_else(|| rt_err("missing 'f' in removeGeneric"))?;
            let removed_def = vm.s4_generics.remove(&fname);
            let removed = removed_def.is_some();
            if let Some(gdef) = removed_def {
                if let Some(RVal::Closure(orig_cl)) = gdef.default_fn {
                    vm.set_var(Vm::GLOBAL_ENV, fname, RVal::Closure(orig_cl));
                } else {
                    let _ = vm
                        .envs
                        .get_mut(usize::try_from(Vm::GLOBAL_ENV).unwrap_or(2))
                        .map(|env| env.bindings.remove(&fname));
                }
                vm.s4_dispatch_epoch.bump();
            }
            Ok(EvalOutput::vis(RVal::scalar_bool(removed)))
        }
        _ => {
            let fname = Vm::arg_by_tag_or_pos(args, "f", 0)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .ok_or_else(|| rt_err("missing 'f' in removeMethod"))?;
            let sig_val = Vm::arg_by_tag_or_pos(args, "signature", 1)
                .ok_or_else(|| rt_err("missing 'signature' in removeMethod"))?;
            let sig_vec: Vec<String> = to_chr_vec(sig_val)?.into_iter().flatten().collect();
            let Some(gdef) = vm.s4_generics.get_mut(&fname) else {
                return Ok(EvalOutput::vis(RVal::scalar_bool(false)));
            };
            let norm = normalize_s4_signature(sig_val, &sig_vec, &gdef.param_names);
            let before = gdef.methods.len();
            gdef.methods.retain(|m| m.signature != norm);
            let removed = gdef.methods.len() < before;
            if removed {
                vm.s4_dispatch_epoch.bump();
            }
            Ok(EvalOutput::vis(RVal::scalar_bool(removed)))
        }
    }
}

/// Builds an S4 `"classRepresentation"` object describing `cname`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Class name.
/// * `force_builtin` - Synthesizes a representation for built-in R types when `true`.
///
/// # Returns
/// `Some(RVal::S4)` representation when defined (or forced), else `None`.
#[must_use]
pub fn build_class_representation(vm: &Vm, cname: &str, force_builtin: bool) -> Option<RVal> {
    let (all_slots, contains, is_virt, is_sealed) = if let Some(def) = vm.s4_classes.get(cname) {
        (
            vm.s4_all_slots(cname).unwrap_or_default(),
            def.contains.clone(),
            def.is_virtual,
            def.sealed,
        )
    } else if force_builtin || is_builtin_virtual_class(cname) || is_base_data_slot_class(cname) {
        (
            BTreeMap::new(),
            Vec::new(),
            is_builtin_virtual_class(cname),
            true,
        )
    } else {
        return None;
    };

    let mut slot_names = Vec::with_capacity(all_slots.len());
    let mut slot_types = Vec::with_capacity(all_slots.len());
    for (sn, st) in all_slots {
        slot_names.push(Some(sn));
        slot_types.push(Some(st));
    }
    let slots_chr = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(slot_types),
        RAttrs {
            names: (!slot_names.is_empty()).then_some(slot_names),
            ..RAttrs::default()
        },
    )));

    let mut rep_slots = BTreeMap::new();
    rep_slots.insert("className".to_owned(), RVal::scalar_str(cname.to_owned()));
    rep_slots.insert("slots".to_owned(), slots_chr);
    rep_slots.insert(
        "contains".to_owned(),
        RVal::chr_vec(contains.into_iter().map(Some).collect()),
    );
    rep_slots.insert("virtual".to_owned(), RVal::scalar_bool(is_virt));
    rep_slots.insert("sealed".to_owned(), RVal::scalar_bool(is_sealed));
    Some(RVal::S4(Rc::new(S4Box {
        class_name: "classRepresentation".to_owned(),
        slots: rep_slots,
    })))
}

/// Evaluates `setValidity(Class, method)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[Class, method]`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Invisible class name [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `Class` is undefined or `method` invalid.
pub(super) fn eval_set_validity(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cname = extract_req_class_name(args, "Class", 0, "missing 'Class' in setValidity")?;
    let method_arg = Vm::arg_by_tag_or_pos(args, "method", 1)
        .cloned()
        .ok_or_else(|| rt_err("missing 'method' in setValidity"))?;
    let validity_fn = if matches!(method_arg, RVal::Null) {
        None
    } else {
        Some(vm.resolve_fun_arg(method_arg, env_id)?)
    };
    let Some(def) = vm.s4_classes.get_mut(&cname) else {
        return Err(rt_err(format!("'{cname}' is not a defined class")).into());
    };
    def.validity = validity_fn;
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::scalar_str(cname)))
}

/// Validates an S4 instance against its slot schema and ancestor + direct `setValidity` hooks.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Target [`RVal`].
/// * `test_only` - Returns `character` vector of problems instead of raising an error when `true`.
/// * `complete` - Recursively validates nested S4 slot values when `true`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// `TRUE` when valid, or `character` error vector when `test_only == true` and invalid.
///
/// # Errors
/// Raises [`rook_eval_core::value::EvalFlow::Error`] when `!test_only` and validation fails.
pub fn run_valid_object(
    vm: &mut Vm,
    obj: &RVal,
    test_only: bool,
    complete: bool,
    env_id: u32,
) -> FlowResult<RVal> {
    let RVal::S4(s4) = obj else {
        return Ok(RVal::scalar_bool(true));
    };
    let cname = s4.class_name.clone();
    let mut problems = check_s4_slot_schema(vm, s4, &cname, complete, env_id)?;
    if problems.is_empty() {
        run_ancestor_validity_hooks(vm, obj, &cname, env_id, &mut problems)?;
    }

    if problems.is_empty() {
        return Ok(RVal::scalar_bool(true));
    }
    if test_only {
        return Ok(RVal::chr_vec(problems.into_iter().map(Some).collect()));
    }
    Err(rt_err(format!(
        "invalid class \"{cname}\" object: {}",
        problems.join("; ")
    ))
    .into())
}

/// Checks structural slot presence and expected types on `s4`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `s4` - Inspected [`S4Box`].
/// * `cname` - Class name.
/// * `complete` - Whether nested S4 slots are recursively validated.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Collected structural problem descriptions.
///
/// # Errors
/// Propagates errors raised by nested validity hooks when `complete == true`.
fn check_s4_slot_schema(
    vm: &mut Vm,
    s4: &S4Box,
    cname: &str,
    complete: bool,
    env_id: u32,
) -> FlowResult<Vec<String>> {
    let mut problems = Vec::new();
    let Some(schema) = vm.s4_all_slots(cname) else {
        return Ok(problems);
    };
    for (sname, expected_cls) in &schema {
        match s4.slots.get(sname) {
            None => problems.push(format!("missing slot \"{sname}\"")),
            Some(sval) => {
                if !matches!(sval, RVal::Null) && !vm.s4_value_matches_class(sval, expected_cls) {
                    let classes = vm.class_of(sval);
                    let got = classes.first().map_or("unknown", String::as_str);
                    problems.push(format!(
                        "invalid object for slot \"{sname}\" in class \"{cname}\": got class \"{got}\", should be or extend class \"{expected_cls}\""
                    ));
                } else if matches!(sval, RVal::Null)
                    && expected_cls != "ANY"
                    && expected_cls != "NULL"
                    && !vm.s4_value_matches_class(sval, expected_cls)
                    && vm.s4_classes.contains_key(expected_cls)
                    && !is_s4_virtual_class(vm, expected_cls)
                {
                    problems.push(format!(
                        "invalid NULL object for slot \"{sname}\" in class \"{cname}\""
                    ));
                }
                if complete && matches!(sval, RVal::S4(_)) {
                    let sub_res = run_valid_object(vm, sval, true, true, env_id)?;
                    if sub_res.typeof_str() == "character" {
                        problems.extend(
                            to_chr_vec(&sub_res)
                                .unwrap_or_default()
                                .into_iter()
                                .flatten(),
                        );
                    }
                }
            }
        }
    }
    Ok(problems)
}

/// Runs ancestor and direct `setValidity` hooks on `obj`, appending failure messages to `problems`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `obj` - Candidate S4 [`RVal`].
/// * `cname` - Class name.
/// * `env_id` - Evaluation environment id.
/// * `problems` - Mutable problem accumulator.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates runtime errors raised inside a validity closure.
fn run_ancestor_validity_hooks(
    vm: &mut Vm,
    obj: &RVal,
    cname: &str,
    env_id: u32,
    problems: &mut Vec<String>,
) -> FlowResult<()> {
    let mut chain = s4_extends_chain(vm, cname);
    chain.reverse();
    for anc in chain {
        let vfn_opt = vm.s4_classes.get(&anc).and_then(|d| d.validity.clone());
        if let Some(vfn) = vfn_opt {
            let res = vm
                .invoke_evaluated_callable(vfn, vec![(None, obj.clone())], env_id)?
                .value;
            if res.typeof_str() == "logical"
                && to_lgl_vec(&res).ok().as_deref() == Some(&[RLogical::True])
            {
                continue;
            }
            if res.typeof_str() == "character" {
                let msgs: Vec<String> = to_chr_vec(&res)
                    .unwrap_or_default()
                    .into_iter()
                    .flatten()
                    .collect();
                if msgs.is_empty() {
                    problems.push("validity method returned empty character vector".to_owned());
                } else {
                    problems.extend(msgs);
                }
            } else {
                problems.push("validity method did not return TRUE".to_owned());
            }
        }
    }
    Ok(())
}
