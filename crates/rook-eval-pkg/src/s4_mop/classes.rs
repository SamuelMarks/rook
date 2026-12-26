// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `setClass`, `setClassUnion`, `setOldClass`, prototypes, `validObject`, `initialize`, and `new`.

pub use super::introspection::{build_class_representation, run_valid_object};

use super::generics_dispatch::try_dispatch_s4_direct;
use super::introspection::eval_set_validity;
use super::refclasses::instantiate_ref_class;
use super::{
    extract_class_name_arg, extract_req_class_name, is_base_data_slot_class,
    is_builtin_virtual_class,
};
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::oop::S4ClassDef;
use rook_eval_core::ports::S4DirectDispatchReq;
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, S4Box, VecBox, rt_err,
};
use rook_eval_core::vm::Vm;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

/// Constructs a valid default prototype [`RVal`] for well-known S3 `oldClass` hierarchies.
///
/// # Arguments
/// * `classes` - S3 class vector (`c("Sub", "Base")`).
///
/// # Returns
/// Prototype [`RVal`] carrying `class = classes`.
#[must_use]
pub fn default_old_class_prototype(classes: &[String]) -> RVal {
    let primary = classes.first().map_or("", String::as_str);
    match primary {
        "data.frame" => {
            let mut attrs = RAttrs {
                names: Some(Vec::new()),
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            };
            attrs
                .custom
                .insert("row.names".to_owned(), RVal::int_vec(Vec::new()));
            RVal::List(Rc::new(ListBox {
                elems: Vec::new(),
                is_pairlist: false,
                is_expr_vec: false,
                attrs,
            }))
        }
        "Date" | "POSIXct" | "difftime" => RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Double(Vec::new()),
            RAttrs {
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            },
        ))),
        "factor" | "ordered" => {
            let mut attrs = RAttrs {
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            };
            attrs
                .custom
                .insert("levels".to_owned(), RVal::chr_vec(Vec::new()));
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(Vec::new()),
                attrs,
            )))
        }
        _ => RVal::List(Rc::new(ListBox {
            elems: Vec::new(),
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                class: Some(classes.to_vec()),
                ..RAttrs::default()
            },
        })),
    }
}

/// Evaluates `isVirtualClass(Class)` across built-in and registered S4 classes.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `class_name` - Queried class name.
///
/// # Returns
/// `true` iff `class_name` is virtual.
#[must_use]
pub fn is_s4_virtual_class(vm: &Vm, class_name: &str) -> bool {
    if let Some(def) = vm.s4_classes.get(class_name) {
        return def.is_virtual;
    }
    is_builtin_virtual_class(class_name)
}

/// Computes all transitive superclass and union names that `class_name` extends in BFS order.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `class_name` - Starting class name.
///
/// # Returns
/// Ordered unique class hierarchy vector.
#[must_use]
pub fn s4_extends_chain(vm: &Vm, class_name: &str) -> Vec<String> {
    let mut visited = BTreeSet::new();
    let mut order = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back(class_name.to_owned());
    while let Some(cur) = queue.pop_front() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        order.push(cur.clone());
        if cur == "integer" {
            queue.push_back("numeric".to_owned());
            queue.push_back("vector".to_owned());
        } else if is_base_data_slot_class(&cur) {
            queue.push_back("vector".to_owned());
        }
        if let Some(def) = vm.s4_classes.get(&cur) {
            for sup in &def.contains {
                queue.push_back(sup.clone());
            }
        }
        for (uname, udef) in &vm.s4_classes {
            if !udef.union_members.is_empty() && udef.union_members.iter().any(|m| m == &cur) {
                queue.push_back(uname.clone());
            }
        }
    }
    order
}

/// Produces a valid default slot [`RVal`] for declared S4 slot type `expected_cls`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `expected_cls` - Declared slot class name.
///
/// # Returns
/// Default slot [`RVal`].
#[must_use]
pub fn default_s4_slot_value(vm: &Vm, expected_cls: &str) -> RVal {
    match expected_cls {
        "numeric" | "double" => return RVal::dbl_vec(Vec::new()),
        "integer" => return RVal::int_vec(Vec::new()),
        "logical" => return RVal::lgl_vec(Vec::new()),
        "character" => return RVal::chr_vec(Vec::new()),
        "complex" => return RVal::cplx_vec(Vec::new()),
        "raw" => return RVal::raw_vec(Vec::new()),
        "list" => return RVal::list_with_names(Vec::new(), None),
        "matrix" => {
            return RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Logical(Vec::new()),
                RAttrs {
                    dim: Some(vec![0, 0]),
                    ..RAttrs::default()
                },
            )));
        }
        "data.frame" | "Date" | "POSIXct" | "difftime" | "factor" | "ordered" => {
            return default_old_class_prototype(&[expected_cls.to_owned()]);
        }
        _ => {}
    }
    if let Some(def) = vm.s4_classes.get(expected_cls) {
        if !def.union_members.is_empty() {
            if def.union_members.iter().any(|m| m == "NULL") {
                return RVal::Null;
            }
            if let Some(first_m) = def
                .union_members
                .iter()
                .find(|m| m.as_str() != expected_cls)
            {
                return default_s4_slot_value(vm, first_m);
            }
        }
        if let Some(proto_val) = def.prototype.get(".S3Prototype") {
            return proto_val.clone();
        }
        if !def.is_virtual {
            let sub_slots = vm.s4_all_slots(expected_cls).unwrap_or_default();
            let mut map = BTreeMap::new();
            let proto = s4_merged_prototype(vm, expected_cls);
            for (sn, st) in sub_slots {
                let v = proto
                    .get(&sn)
                    .cloned()
                    .unwrap_or_else(|| default_s4_slot_value(vm, &st));
                map.insert(sn, v);
            }
            return RVal::S4(Rc::new(S4Box {
                class_name: expected_cls.to_owned(),
                slots: map,
            }));
        }
    }
    RVal::Null
}

/// Collects merged prototype slot defaults across all superclasses of `class_name`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `class_name` - Registered S4 class name.
///
/// # Returns
/// Merged `(slot_name -> default_rval)` map.
#[must_use]
pub fn s4_merged_prototype(vm: &Vm, class_name: &str) -> BTreeMap<String, RVal> {
    let mut out = BTreeMap::new();
    let Some(def) = vm.s4_classes.get(class_name) else {
        return out;
    };
    for sup in &def.contains {
        out.extend(s4_merged_prototype(vm, sup));
    }
    for (k, v) in &def.prototype {
        if k != ".S3Prototype" {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

/// Applies default `methods::initialize(.Object, ...)` slot copying and runs `validObject`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `proto_obj` - Prototype-initialized [`RVal::S4`] instance.
/// * `extra_args` - Additional `(optional_tag, RVal)` arguments passed to `new()` / `initialize()`.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Initialized and validated [`RVal::S4`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on unknown slot, type mismatch, or bad validity.
pub fn default_s4_initialize(
    vm: &mut Vm,
    proto_obj: RVal,
    extra_args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult<RVal> {
    let RVal::S4(s4_rc) = proto_obj else {
        return Err(rt_err("default initialize requires an S4 .Object").into());
    };
    let cname = s4_rc.class_name.clone();
    let Some(schema) = vm.s4_all_slots(&cname) else {
        return Err(rt_err(format!("'{cname}' is not a defined class")).into());
    };
    let mut slots = s4_rc.slots.clone();
    for (tag_opt, val) in extra_args {
        if let Some(k) = tag_opt {
            let Some(expected) = schema.get(&k) else {
                return Err(rt_err(format!("invalid slot '{k}' for class '{cname}'")).into());
            };
            if !vm.s4_value_matches_class(&val, expected) {
                return Err(rt_err(format!(
                    "assignment of an object of class '{}' is not valid for slot '{k}'",
                    vm.class_of(&val).first().map_or("unknown", String::as_str)
                ))
                .into());
            }
            slots.insert(k, val);
        } else if let RVal::S4(ref sup_s4) = val
            && vm
                .s4_inheritance_distance(&cname, &sup_s4.class_name)
                .is_some()
        {
            for (sk, sv) in &sup_s4.slots {
                slots.insert(sk.clone(), sv.clone());
            }
        } else if let Some(data_cls) = schema.get(".Data")
            && vm.s4_value_matches_class(&val, data_cls)
        {
            slots.insert(".Data".to_owned(), val);
        }
    }
    let built = RVal::S4(Rc::new(S4Box {
        class_name: cname,
        slots,
    }));
    let _ = run_valid_object(vm, &built, false, false, env_id)?;
    Ok(built)
}

/// Builds the bare prototype [`RVal::S4`] for `class_name` prior to `initialize(.Object, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `class_name` - Registered non-virtual S4 class name.
///
/// # Returns
/// Prototype-populated [`RVal::S4`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `class_name` is undefined or virtual.
pub fn build_s4_prototype_instance(vm: &Vm, class_name: &str) -> FlowResult<RVal> {
    if is_s4_virtual_class(vm, class_name) {
        return Err(rt_err(format!(
            "trying to generate an object from a virtual class (\"{class_name}\")"
        ))
        .into());
    }
    let Some(schema) = vm.s4_all_slots(class_name) else {
        return Err(rt_err(format!("'{class_name}' is not a defined class")).into());
    };
    let proto_map = s4_merged_prototype(vm, class_name);
    let mut slots = BTreeMap::new();
    for (sname, expected_cls) in &schema {
        let v = proto_map
            .get(sname)
            .cloned()
            .unwrap_or_else(|| default_s4_slot_value(vm, expected_cls));
        slots.insert(sname.clone(), v);
    }
    Ok(RVal::S4(Rc::new(S4Box {
        class_name: class_name.to_owned(),
        slots,
    })))
}

/// Instantiates `new(Class, ...)` supporting `ReferenceClasses`, prototypes, and `initialize`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `class_name` - Target class name.
/// * `extra_args` - Remaining `(optional_tag, RVal)` constructor arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Constructed instance [`RVal`].
///
/// # Errors
/// Propagates virtual class, undefined class, slot type, `initialize`, or `validObject` errors.
pub fn eval_new_s4_or_ref(
    vm: &mut Vm,
    class_name: &str,
    extra_args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult<RVal> {
    if vm.ref_classes.contains_key(class_name) {
        return instantiate_ref_class(vm, class_name, extra_args, env_id);
    }
    let proto = build_s4_prototype_instance(vm, class_name)?;
    if vm.s4_generics.contains_key("initialize") {
        let mut call_args = Vec::with_capacity(extra_args.len().saturating_add(1));
        call_args.push((Some(".Object".to_owned()), proto.clone()));
        call_args.extend(extra_args.clone());
        if let Some(out) = try_dispatch_s4_direct(
            vm,
            S4DirectDispatchReq {
                generic_name: "initialize",
                dispatch_args: core::slice::from_ref(&proto),
                forwarded_args: call_args,
                fallback_fn: Some(RVal::Builtin("initialize".to_owned())),
                env_id,
            },
        )? {
            return Ok(out.value);
        }
    }
    default_s4_initialize(vm, proto, extra_args, env_id)
}

/// Dispatches class-definition and instantiation builtins (`setClass`, `new`, `setOldClass`, etc.).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Builtin [`EvalOutput`].
///
/// # Errors
/// Propagates class definition, sealed class, or instantiation errors.
pub(super) fn eval_s4_class_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    match name {
        "registerS3method" => {
            let gen_name = Vm::arg_by_tag_or_pos(&args, "genname", 0)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .ok_or_else(|| rt_err("invalid 'genname'"))?;
            let cls = Vm::arg_by_tag_or_pos(&args, "class", 1)
                .and_then(|v| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .ok_or_else(|| rt_err("invalid 'class'"))?;
            let method = Vm::arg_by_tag_or_pos(&args, "method", 2)
                .cloned()
                .ok_or_else(|| rt_err("missing 'method'"))?;
            let fn_v = vm.resolve_fun_arg(method, env_id)?;
            vm.s3_registry.insert((gen_name, cls), fn_v);
            vm.s3_dispatch_epoch.bump();
            Ok(EvalOutput::invis(RVal::Null))
        }
        "setClass" => eval_set_class(vm, &args, env_id),
        "setClassUnion" => eval_set_class_union(vm, &args),
        "isVirtualClass" => {
            let cname = extract_class_name_arg(
                Vm::arg_by_tag_or_pos(&args, "Class", 0).unwrap_or(&RVal::Null),
            )?;
            Ok(EvalOutput::vis(RVal::scalar_bool(is_s4_virtual_class(
                vm, &cname,
            ))))
        }
        "prototype" => Ok(EvalOutput::vis(build_prototype_list(&args))),
        "setValidity" => eval_set_validity(vm, &args, env_id),
        "validObject" => {
            let obj = Vm::arg_by_tag_or_pos(&args, "object", 0).unwrap_or(&RVal::Null);
            let test_only = Vm::arg_by_tag_or_pos(&args, "test", 1)
                .map(|v| vm.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(false);
            let complete = Vm::arg_by_tag_or_pos(&args, "complete", 2)
                .map(|v| vm.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(false);
            Ok(EvalOutput::vis(run_valid_object(
                vm, obj, test_only, complete, env_id,
            )?))
        }
        "initialize" => {
            let obj = Vm::arg_by_tag_or_pos(&args, ".Object", 0)
                .cloned()
                .ok_or_else(|| rt_err("missing '.Object' in initialize()"))?;
            let rest: Vec<_> = args
                .into_iter()
                .enumerate()
                .filter(|(idx, (t, _))| {
                    !(t.as_deref() == Some(".Object") || (*idx == 0 && t.is_none()))
                })
                .map(|(_, pair)| pair)
                .collect();
            Ok(EvalOutput::vis(default_s4_initialize(
                vm, obj, rest, env_id,
            )?))
        }
        "new" => {
            let cname = extract_req_class_name(&args, "Class", 0, "missing 'Class' in new()")?;
            let extra_args: Vec<_> = args
                .into_iter()
                .enumerate()
                .filter(|(idx, (t, _))| {
                    !(t.as_deref() == Some("Class") || (*idx == 0 && t.is_none()))
                })
                .map(|(_, pair)| pair)
                .collect();
            Ok(EvalOutput::vis(eval_new_s4_or_ref(
                vm, &cname, extra_args, env_id,
            )?))
        }
        _ => eval_set_old_class(vm, &args),
    }
}

/// Wraps `prototype(...)` arguments into a named [`RVal::List`] tagged `"classPrototypeDef"`.
///
/// # Arguments
/// * `args` - `(optional_tag, RVal)` prototype initializers.
///
/// # Returns
/// Classed [`RVal::List`] storing prototype slot values.
#[must_use]
fn build_prototype_list(args: &[(Option<String>, RVal)]) -> RVal {
    let mut names = Vec::with_capacity(args.len());
    let mut elems = Vec::with_capacity(args.len());
    for (idx, (t, v)) in args.iter().enumerate() {
        let key = match t {
            Some(s) => s.clone(),
            None if idx == 0 => ".Data".to_owned(),
            None => String::new(),
        };
        names.push(Some(key));
        elems.push(v.clone());
    }
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["classPrototypeDef".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

/// Parses a `slots` or `representation` argument into `(slot -> class)` pairs.
///
/// # Arguments
/// * `sv` - `slots` / `representation` [`RVal`].
/// * `out_slots` - Destination slot map.
/// * `out_contains` - Destination `contains` list.
///
/// # Returns
/// `Ok(())` when parsed cleanly.
///
/// # Errors
/// Propagates non-character coercion errors.
fn parse_set_class_slots(
    sv: &RVal,
    out_slots: &mut BTreeMap<String, String>,
    out_contains: &mut Vec<String>,
) -> FlowResult<()> {
    if let RVal::List(lb) = sv {
        let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
        for (idx, elem) in lb.elems.iter().enumerate() {
            let ty = to_chr_vec(elem)?
                .first()
                .and_then(Option::as_deref)
                .unwrap_or("ANY")
                .to_owned();
            let nm = nms.get(idx).and_then(Option::as_deref).unwrap_or("");
            if nm.is_empty() {
                out_contains.push(ty);
            } else {
                out_slots.insert(nm.to_owned(), ty);
            }
        }
        return Ok(());
    }
    let stypes = to_chr_vec(sv)?;
    if let Some(snms) = sv.attrs().and_then(|a| a.names.as_ref()) {
        for (nm_opt, ty_opt) in snms.iter().zip(stypes) {
            let nm = nm_opt.as_deref().unwrap_or("");
            let ty = ty_opt.unwrap_or_else(|| "ANY".to_owned());
            if nm.is_empty() {
                out_contains.push(ty);
            } else {
                out_slots.insert(nm.to_owned(), ty);
            }
        }
    }
    Ok(())
}

/// Parses `prototype` (`list(...)` or `prototype(...)`) into `(slot_name -> RVal)` defaults.
///
/// # Arguments
/// * `pv` - Prototype [`RVal`].
///
/// # Returns
/// Parsed prototype map.
#[must_use]
fn parse_prototype_arg(pv: &RVal) -> BTreeMap<String, RVal> {
    let mut map = BTreeMap::new();
    if let RVal::List(lb) = pv {
        if let Some(nms) = &lb.attrs.names {
            for (nm_opt, val) in nms.iter().zip(&lb.elems) {
                let nm = nm_opt.as_deref().unwrap_or("");
                if !nm.is_empty() {
                    map.insert(nm.to_owned(), val.clone());
                }
            }
        }
    } else if !matches!(pv, RVal::Null | RVal::MissingArg) {
        map.insert(".Data".to_owned(), pv.clone());
    }
    map
}

/// Evaluates `setClass(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Invisible class name string [`EvalOutput`].
///
/// # Errors
/// Propagates missing `Class`, sealed class redefinition, or malformed `slots`/`contains` errors.
fn eval_set_class(vm: &mut Vm, args: &[(Option<String>, RVal)], env_id: u32) -> FlowResult {
    let cname = extract_req_class_name(args, "Class", 0, "missing 'Class'")?;
    if vm.s4_classes.get(&cname).is_some_and(|d| d.sealed) {
        return Err(rt_err(format!(
            "class \"{cname}\" has a sealed definition and cannot be redefined"
        ))
        .into());
    }
    let mut slots = BTreeMap::new();
    let mut contains = Vec::new();
    let slots_arg = Vm::arg_by_tag_or_pos(args, "slots", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
    let repr_arg = Vm::arg_by_tag_or_pos(args, "representation", usize::MAX)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
    if let Some(sv) = slots_arg {
        parse_set_class_slots(sv, &mut slots, &mut contains)?;
    }
    if let Some(rv) = repr_arg {
        parse_set_class_slots(rv, &mut slots, &mut contains)?;
    }
    let contains_arg = Vm::arg_by_tag_or_pos(args, "contains", 2)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null));
    if let Some(cv) = contains_arg {
        contains.extend(to_chr_vec(cv)?.into_iter().flatten());
    }
    let explicit_virtual = contains.iter().any(|c| c == "VIRTUAL");
    contains.retain(|c| c != "VIRTUAL");
    for sup in &contains {
        if is_base_data_slot_class(sup) && !slots.contains_key(".Data") {
            slots.insert(".Data".to_owned(), sup.clone());
        }
    }
    let is_virtual =
        explicit_virtual || (slots_arg.is_none() && repr_arg.is_none() && contains_arg.is_none());

    let prototype =
        Vm::arg_by_tag_or_pos(args, "prototype", 3).map_or_else(BTreeMap::new, parse_prototype_arg);
    let validity = if let Some(vv) = Vm::arg_by_tag_or_pos(args, "validity", 4)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        Some(vm.resolve_fun_arg(vv.clone(), env_id)?)
    } else {
        None
    };
    let sealed = Vm::arg_by_tag_or_pos(args, "sealed", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    vm.s4_classes.insert(
        cname.clone(),
        S4ClassDef {
            name: cname.clone(),
            slots,
            contains,
            is_virtual,
            union_members: Vec::new(),
            prototype,
            validity,
            sealed,
            is_old_class: false,
        },
    );
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::scalar_str(cname)))
}

/// Evaluates `setClassUnion(name, members = character())`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible union class name [`EvalOutput`].
///
/// # Errors
/// Propagates missing `name` or non-character `members` errors.
fn eval_set_class_union(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let uname = extract_req_class_name(args, "name", 0, "missing 'name' in setClassUnion")?;
    let members: Vec<String> = if let Some(mv) = Vm::arg_by_tag_or_pos(args, "members", 1) {
        to_chr_vec(mv)?.into_iter().flatten().collect()
    } else {
        Vec::new()
    };
    for m in &members {
        if let Some(mdef) = vm.s4_classes.get_mut(m)
            && !mdef.contains.iter().any(|c| c == &uname)
        {
            mdef.contains.push(uname.clone());
        }
    }
    vm.s4_classes.insert(
        uname.clone(),
        S4ClassDef {
            name: uname.clone(),
            slots: BTreeMap::new(),
            contains: Vec::new(),
            is_virtual: true,
            union_members: members,
            prototype: BTreeMap::new(),
            validity: None,
            sealed: false,
            is_old_class: false,
        },
    );
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::scalar_str(uname)))
}

/// Evaluates `setOldClass(Classes, prototype, where, test, S4Class)` S3-in-S4 bridging.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `NULL` [`EvalOutput`].
///
/// # Errors
/// Propagates missing or empty `Classes` errors.
fn eval_set_old_class(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let cls_val = Vm::arg_by_tag_or_pos(args, "Classes", 0)
        .ok_or_else(|| rt_err("missing 'Classes' in setOldClass"))?;
    let classes: Vec<String> = to_chr_vec(cls_val)?
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    if classes.is_empty() {
        return Err(rt_err("'Classes' must be a non-empty character vector").into());
    }
    let explicit_proto = Vm::arg_by_tag_or_pos(args, "prototype", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        .cloned();
    let s4_slots: BTreeMap<String, String> = if let Some(s4c) =
        Vm::arg_by_tag_or_pos(args, "S4Class", 4)
            .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        let s4name = extract_class_name_arg(s4c)?;
        vm.s4_all_slots(&s4name).unwrap_or_default()
    } else {
        BTreeMap::new()
    };

    for (idx, cur) in classes.iter().enumerate().rev() {
        let tail_slice = classes.get(idx..).unwrap_or_default();
        let next_sup = classes
            .get(idx.saturating_add(1))
            .cloned()
            .unwrap_or_else(|| "oldClass".to_owned());
        let proto_obj = if idx == 0 {
            explicit_proto
                .clone()
                .unwrap_or_else(|| default_old_class_prototype(tail_slice))
        } else {
            default_old_class_prototype(tail_slice)
        };
        let mut proto_map = BTreeMap::new();
        proto_map.insert(".S3Prototype".to_owned(), proto_obj);
        let direct_slots = if idx == 0 {
            s4_slots.clone()
        } else {
            BTreeMap::new()
        };
        vm.s4_classes.insert(
            cur.clone(),
            S4ClassDef {
                name: cur.clone(),
                slots: direct_slots,
                contains: vec![next_sup],
                is_virtual: false,
                union_members: Vec::new(),
                prototype: proto_map,
                validity: None,
                sealed: false,
                is_old_class: true,
            },
        );
    }
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::Null))
}
