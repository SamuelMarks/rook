// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `setRefClass`, `$new`, `$methods`, `$fields`, `$lock`, `$accessors`, `$`, and `$<-`.

pub use super::refclass_ops::{
    assign_ref_class_field, eval_ref_call_super, eval_ref_class_dollar, eval_refinst_op,
};

use super::classes::default_s4_slot_value;
use super::refclass_ops::apply_ref_init_fields;
use super::{RefClassDef, RefFieldSpec, extract_req_class_name};
use rook_core::ActiveBindingId;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::oop::S4ClassDef;
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, EvalOutput, FlowResult, FormalSpec, LangCall, RAttrs, RVal, S4Box,
    VecBox, rt_err,
};
use rook_eval_core::vm::{VarSlot, Vm};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Capitalizes the leading character of `name` for `$accessors()` (`"age"` -> `"Age"`).
///
/// # Arguments
/// * `name` - Field identifier.
///
/// # Returns
/// Capitalized suffix for `get<Field>` / `set<Field>`.
#[must_use]
fn capitalize_accessor_name(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_default(|first| {
        let mut out: String = first.to_uppercase().collect();
        out.push_str(chars.as_str());
        out
    })
}

/// Evaluates `setRefClass(Class, fields, contains, methods, ...)` registering a reference class.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Defining lexical environment id.
///
/// # Returns
/// Reference class generator [`EvalOutput`].
///
/// # Errors
/// Propagates missing `Class` or malformed `fields`/`contains`/`methods` errors.
pub(super) fn eval_set_ref_class(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cname = extract_req_class_name(args, "Class", 0, "missing 'Class' in setRefClass")?;
    let contains: Vec<String> = if let Some(cv) = Vm::arg_by_tag_or_pos(args, "contains", 2)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        to_chr_vec(cv)?.into_iter().flatten().collect()
    } else {
        Vec::new()
    };

    let mut merged_fields: BTreeMap<String, RefFieldSpec> = BTreeMap::new();
    let mut merged_methods: BTreeMap<String, (String, RVal)> = BTreeMap::new();
    let mut locked_fields: BTreeSet<String> = BTreeSet::new();
    for sup in &contains {
        if let Some(sup_def) = vm.ref_classes.get(sup) {
            for (fk, fv) in &sup_def.fields {
                merged_fields.insert(fk.clone(), fv.clone());
            }
            for (mk, mv) in &sup_def.methods {
                merged_methods.insert(mk.clone(), mv.clone());
            }
            locked_fields.extend(sup_def.locked_fields.iter().cloned());
        }
    }

    if let Some(fv) = Vm::arg_by_tag_or_pos(args, "fields", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        parse_ref_class_fields(fv, &mut merged_fields)?;
    }

    let mut direct_methods: BTreeMap<String, RVal> = BTreeMap::new();
    if let Some(mv) = Vm::arg_by_tag_or_pos(args, "methods", 3)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
    {
        parse_ref_class_methods(mv, &cname, &mut direct_methods, &mut merged_methods)?;
    }

    let mut s4_contains = contains.clone();
    if !s4_contains.iter().any(|c| c == "envRefClass") {
        s4_contains.push("envRefClass".to_owned());
    }
    let mut s4_slots = BTreeMap::new();
    s4_slots.insert(".xData".to_owned(), "environment".to_owned());
    vm.s4_classes.insert(
        cname.clone(),
        S4ClassDef {
            name: cname.clone(),
            slots: s4_slots,
            contains: s4_contains,
            is_virtual: false,
            union_members: Vec::new(),
            prototype: BTreeMap::new(),
            validity: None,
            sealed: false,
            is_old_class: false,
        },
    );
    vm.ref_classes.insert(
        cname.clone(),
        RefClassDef {
            name: cname.clone(),
            fields: merged_fields,
            contains,
            direct_methods,
            methods: merged_methods,
            locked_fields,
            defining_env: env_id,
        },
    );
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::vis(build_ref_generator_object(vm, &cname)))
}

/// Parses `fields` (`character` vector or `list` of class strings / active accessors).
///
/// # Arguments
/// * `fv` - `fields` argument [`RVal`].
/// * `out` - Destination field specification map.
///
/// # Returns
/// `Ok(())` on valid field definitions.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on unnamed list entries or non-characters.
fn parse_ref_class_fields(fv: &RVal, out: &mut BTreeMap<String, RefFieldSpec>) -> FlowResult<()> {
    if let RVal::List(lb) = fv {
        let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
        for (idx, elem) in lb.elems.iter().enumerate() {
            let fname = nms
                .get(idx)
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("all elements of 'fields' list must be named"))?;
            match elem {
                RVal::Closure(_) | RVal::Builtin(_) => {
                    out.insert(fname.to_owned(), RefFieldSpec::ActiveAccessor(elem.clone()));
                }
                RVal::Null
                | RVal::MissingArg
                | RVal::Symbol(_)
                | RVal::Atomic(_)
                | RVal::CompactSeq(..)
                | RVal::AltRep(_)
                | RVal::List(_)
                | RVal::Call(_)
                | RVal::Env(_)
                | RVal::S4(_)
                | RVal::ExternalPtr(_)
                | RVal::WeakRef(_) => {
                    let cls = to_chr_vec(elem)?
                        .first()
                        .and_then(Option::as_deref)
                        .unwrap_or("ANY")
                        .to_owned();
                    out.insert(fname.to_owned(), RefFieldSpec::TypedClass(cls));
                }
            }
        }
        return Ok(());
    }
    let strs = to_chr_vec(fv)?;
    if let Some(nms) = fv.attrs().and_then(|a| a.names.as_ref())
        && nms
            .iter()
            .any(|n| n.as_deref().is_some_and(|s| !s.is_empty()))
    {
        for (nm_opt, ty_opt) in nms.iter().zip(strs) {
            let nm = nm_opt.as_deref().unwrap_or("");
            let ty = ty_opt.unwrap_or_else(|| "ANY".to_owned());
            if !nm.is_empty() {
                out.insert(nm.to_owned(), RefFieldSpec::TypedClass(ty));
            }
        }
    } else {
        for fname in strs.into_iter().flatten() {
            if !fname.is_empty() {
                out.insert(fname, RefFieldSpec::TypedClass("ANY".to_owned()));
            }
        }
    }
    Ok(())
}

/// Parses `methods = list(m1 = function(...) ..., ...)` into direct and merged method maps.
///
/// # Arguments
/// * `mv` - Named `list` of method closures.
/// * `cname` - Defining reference class name.
/// * `direct_methods` - Direct class methods map.
/// * `merged_methods` - Merged `(defining_class, closure)` map.
///
/// # Returns
/// `Ok(())` when all entries are named callables.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `mv` is not a named list of functions.
fn parse_ref_class_methods(
    mv: &RVal,
    cname: &str,
    direct_methods: &mut BTreeMap<String, RVal>,
    merged_methods: &mut BTreeMap<String, (String, RVal)>,
) -> FlowResult<()> {
    let RVal::List(lb) = mv else {
        return Err(rt_err("'methods' in setRefClass must be a named list").into());
    };
    let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
    for (idx, elem) in lb.elems.iter().enumerate() {
        let mname = nms
            .get(idx)
            .and_then(Option::as_deref)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| rt_err("all elements of 'methods' must be named"))?;
        if !matches!(elem, RVal::Closure(_) | RVal::Builtin(_)) {
            return Err(rt_err(format!("method '{mname}' must be a function")).into());
        }
        direct_methods.insert(mname.to_owned(), elem.clone());
        merged_methods.insert(mname.to_owned(), (cname.to_owned(), elem.clone()));
    }
    Ok(())
}

/// Builds the `ReferenceClass` generator environment exposing `$new`, `$methods`, `$fields`, etc.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Registered `ReferenceClass` name.
///
/// # Returns
/// Generator [`RVal::Env`] classed `c("refObjectGenerator", "envRefGenerator")`.
#[must_use]
pub fn build_ref_generator_object(vm: &mut Vm, cname: &str) -> RVal {
    let gen_env = vm.alloc_env(Some(Vm::BASE_ENV));
    let _ = vm.env_attrs_mut(gen_env).map(|at| {
        at.class = Some(vec![
            "refObjectGenerator".to_owned(),
            "envRefGenerator".to_owned(),
        ]);
    });
    vm.set_var(
        gen_env,
        "className".to_owned(),
        RVal::scalar_str(cname.to_owned()),
    );
    for op in ["new", "methods", "fields", "lock", "accessors", "help"] {
        let fn_val = make_variadic_bridge_closure(
            vm,
            ".rook_refgen_op",
            vec![
                RVal::scalar_str(cname.to_owned()),
                RVal::scalar_str(op.to_owned()),
            ],
            gen_env,
        );
        vm.set_var(gen_env, op.to_owned(), fn_val);
    }
    RVal::Env(gen_env)
}

/// Looks up a registered [`RefClassDef`] by class name.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - `ReferenceClass` name.
///
/// # Returns
/// Cloned [`RefClassDef`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `cname` is unknown.
pub(super) fn get_ref_class_def(vm: &Vm, cname: &str) -> FlowResult<RefClassDef> {
    vm.ref_classes
        .get(cname)
        .cloned()
        .ok_or_else(|| rt_err(format!("unknown reference class '{cname}'")).into())
}

/// Extracts `(class_name, xdata_env_id)` from a `ReferenceClass` [`RVal::S4`] instance.
///
/// # Arguments
/// * `inst` - Candidate `ReferenceClass` instance.
///
/// # Returns
/// `(class_name, env_id)`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `inst` lacks an `.xData` environment.
pub(super) fn extract_ref_instance_env(inst: &RVal) -> FlowResult<(String, u32)> {
    if let RVal::S4(s4) = inst
        && let Some(RVal::Env(eid)) = s4.slots.get(".xData")
    {
        return Ok((s4.class_name.clone(), *eid));
    }
    Err(rt_err("invalid ReferenceClass instance").into())
}

/// Synthesizes `function(...) <builtin_name>(prefix_args..., list(...))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `builtin_name` - Target internal builtin symbol.
/// * `prefix_args` - Leading literal/symbol expressions passed before `list(...)`.
/// * `env_id` - Enclosing lexical environment id.
///
/// # Returns
/// [`RVal::Closure`] forwarding `...` as a named `list(...)`.
pub(super) fn make_variadic_bridge_closure(
    vm: &mut Vm,
    builtin_name: &str,
    prefix_args: Vec<RVal>,
    env_id: u32,
) -> RVal {
    let list_dots = RVal::Call(Rc::new(LangCall {
        head: RVal::Symbol("list".to_owned()),
        args: vec![(None, RVal::Symbol("...".to_owned()))],
        attrs: RAttrs::default(),
    }));
    let mut call_args: Vec<(Option<String>, RVal)> =
        prefix_args.into_iter().map(|e| (None, e)).collect();
    call_args.push((None, list_dots));
    let body = RVal::Call(Rc::new(LangCall {
        head: RVal::Symbol(builtin_name.to_owned()),
        args: call_args,
        attrs: RAttrs::default(),
    }));
    let params = vec![FormalSpec {
        name: "...".to_owned(),
        default_expr: None,
        is_dots: true,
    }];
    let cid = vm.fresh_id();
    RVal::Closure(Rc::new(ClosureVal::new(
        cid,
        params,
        body,
        env_id,
        vm.base_guard_epoch,
    )))
}

/// Extracts `(optional_tag, RVal)` argument pairs from a `list(...)` [`RVal`].
///
/// # Arguments
/// * `list_val` - [`RVal::List`] captured from `list(...)`.
///
/// # Returns
/// Unpacked `(optional_tag, RVal)` vector.
#[must_use]
pub(super) fn unpack_forwarded_list_args(list_val: &RVal) -> Vec<(Option<String>, RVal)> {
    let RVal::List(lb) = list_val else {
        return Vec::new();
    };
    let nms = lb.attrs.names.as_deref().unwrap_or(&[]);
    lb.elems
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let tag = nms
                .get(i)
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            (tag, v.clone())
        })
        .collect()
}

/// Dispatches generator operations (`.rook_refgen_op(cname, op, args_list)`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - `[cname, op, args_list]`.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// Operation [`EvalOutput`].
///
/// # Errors
/// Propagates unknown class, field lock, accessor, or method registration errors.
pub(super) fn eval_refgen_op(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let cname = args
        .first()
        .and_then(|(_, v)| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let op = args
        .get(1)
        .and_then(|(_, v)| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .unwrap_or_default();
    let forwarded = unpack_forwarded_list_args(args.get(2).map_or(&RVal::Null, |(_, v)| v));
    let cur_def = get_ref_class_def(vm, &cname)?;

    match op.as_str() {
        "new" => Ok(EvalOutput::vis(instantiate_ref_class(
            vm, &cname, forwarded, env_id,
        )?)),
        "fields" => {
            let mut fnames = Vec::with_capacity(cur_def.fields.len());
            let mut ftypes = Vec::with_capacity(cur_def.fields.len());
            for (fk, spec) in &cur_def.fields {
                fnames.push(Some(fk.clone()));
                let ty = match spec {
                    RefFieldSpec::TypedClass(c) => c.clone(),
                    RefFieldSpec::ActiveAccessor(_) => "activeBindingFunction".to_owned(),
                };
                ftypes.push(Some(ty));
            }
            Ok(EvalOutput::vis(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(ftypes),
                RAttrs {
                    names: (!fnames.is_empty()).then_some(fnames),
                    ..RAttrs::default()
                },
            )))))
        }
        "methods" => eval_refgen_methods_op(vm, &cname, &cur_def, forwarded),
        "lock" => eval_refgen_lock_op(vm, &cname, &cur_def, &forwarded),
        "accessors" => eval_refgen_accessors_op(vm, &cname, &cur_def, &forwarded),
        _ => {
            let topic = forwarded
                .first()
                .and_then(|(_, v)| to_chr_vec(v).ok())
                .and_then(|v| v.first().cloned().flatten())
                .unwrap_or_default();
            let summary = if topic.is_empty() {
                format!("Reference class \"{cname}\"")
            } else {
                format!("Reference class \"{cname}\" topic: {topic}")
            };
            Ok(EvalOutput::invis(RVal::scalar_str(summary)))
        }
    }
}

/// Evaluates `Gen$methods(...)` returning method names or registering named closures.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Class name.
/// * `cur_def` - Current [`RefClassDef`] snapshot.
/// * `forwarded` - Unpacked `$methods(...)` arguments.
///
/// # Returns
/// Method name vector [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on unnamed or non-function arguments.
fn eval_refgen_methods_op(
    vm: &mut Vm,
    cname: &str,
    cur_def: &RefClassDef,
    forwarded: Vec<(Option<String>, RVal)>,
) -> FlowResult {
    if forwarded.is_empty() {
        let mnames: Vec<Option<String>> = cur_def.methods.keys().cloned().map(Some).collect();
        return Ok(EvalOutput::vis(RVal::chr_vec(mnames)));
    }
    let pairs: Vec<(Option<String>, RVal)> =
        if let [(None, RVal::List(single_lb))] = forwarded.as_slice() {
            unpack_forwarded_list_args(&RVal::List(single_lb.clone()))
        } else {
            forwarded
        };
    let mut added = Vec::new();
    for (mtag, mfn) in pairs {
        let mname =
            mtag.ok_or_else(|| rt_err("all arguments to $methods(...) must be named functions"))?;
        if !matches!(mfn, RVal::Closure(_) | RVal::Builtin(_)) {
            return Err(rt_err(format!("method '{mname}' must be a function")).into());
        }
        let _ = vm.ref_classes.get_mut(cname).map(|rdef| {
            rdef.direct_methods.insert(mname.clone(), mfn.clone());
            rdef.methods.insert(mname.clone(), (cname.to_owned(), mfn));
        });
        added.push(Some(mname));
    }
    Ok(EvalOutput::invis(RVal::chr_vec(added)))
}

/// Evaluates `Gen$lock(...)` listing or adding read-only post-init locked fields.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Class name.
/// * `cur_def` - Current [`RefClassDef`] snapshot.
/// * `forwarded` - Unpacked `$lock(...)` arguments.
///
/// # Returns
/// Locked field name vector [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when locking an unknown field.
fn eval_refgen_lock_op(
    vm: &mut Vm,
    cname: &str,
    cur_def: &RefClassDef,
    forwarded: &[(Option<String>, RVal)],
) -> FlowResult {
    if forwarded.is_empty() {
        let locked: Vec<Option<String>> = cur_def.locked_fields.iter().cloned().map(Some).collect();
        return Ok(EvalOutput::vis(RVal::chr_vec(locked)));
    }
    let mut to_lock = Vec::new();
    for (_, v) in forwarded {
        for s in to_chr_vec(v)?.into_iter().flatten() {
            to_lock.push(s);
        }
    }
    for f in &to_lock {
        if !cur_def.fields.contains_key(f) {
            return Err(
                rt_err(format!("'{f}' is not a field of reference class '{cname}'")).into(),
            );
        }
    }
    let _ = vm.ref_classes.get_mut(cname).map(|rdef| {
        for f in &to_lock {
            let _ = rdef.locked_fields.insert(f.clone());
        }
    });
    Ok(EvalOutput::invis(RVal::chr_vec(
        to_lock.into_iter().map(Some).collect(),
    )))
}

/// Evaluates `Gen$accessors(...)` synthesizing `get<Field>` and `set<Field>` methods.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Class name.
/// * `cur_def` - Current [`RefClassDef`] snapshot.
/// * `forwarded` - Unpacked `$accessors(...)` field name arguments.
///
/// # Returns
/// Invisible field name character vector [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when naming an unknown field.
fn eval_refgen_accessors_op(
    vm: &mut Vm,
    cname: &str,
    cur_def: &RefClassDef,
    forwarded: &[(Option<String>, RVal)],
) -> FlowResult {
    let mut fnames = Vec::new();
    for (_, v) in forwarded {
        for s in to_chr_vec(v)?.into_iter().flatten() {
            fnames.push(s);
        }
    }
    for f in &fnames {
        if !cur_def.fields.contains_key(f) {
            return Err(
                rt_err(format!("'{f}' is not a field of reference class '{cname}'")).into(),
            );
        }
        let cap = capitalize_accessor_name(f);
        let getter_name = format!("get{cap}");
        let setter_name = format!("set{cap}");
        let getter_cl = make_ref_accessor_closure(vm, f, false, cur_def.defining_env);
        let setter_cl = make_ref_accessor_closure(vm, f, true, cur_def.defining_env);
        let _ = vm.ref_classes.get_mut(cname).map(|rdef| {
            rdef.direct_methods
                .insert(getter_name.clone(), getter_cl.clone());
            rdef.methods
                .insert(getter_name, (cname.to_owned(), getter_cl));
            rdef.direct_methods
                .insert(setter_name.clone(), setter_cl.clone());
            rdef.methods
                .insert(setter_name, (cname.to_owned(), setter_cl));
        });
    }
    Ok(EvalOutput::invis(RVal::chr_vec(
        fnames.into_iter().map(Some).collect(),
    )))
}

/// Synthesizes `get<Field>` or `set<Field>(value)` delegating to `.rook_refinst_op`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `field_name` - Target field name.
/// * `is_setter` - `true` for `set<Field>(value)`, `false` for `get<Field>()`.
/// * `def_env` - Defining lexical environment id.
///
/// # Returns
/// Accessor [`RVal::Closure`].
fn make_ref_accessor_closure(vm: &mut Vm, field_name: &str, is_setter: bool, def_env: u32) -> RVal {
    let mut list_args = vec![(None, RVal::scalar_str(field_name.to_owned()))];
    let params = if is_setter {
        list_args.push((None, RVal::Symbol("value".to_owned())));
        vec![FormalSpec {
            name: "value".to_owned(),
            default_expr: None,
            is_dots: false,
        }]
    } else {
        Vec::new()
    };
    let list_call = RVal::Call(Rc::new(LangCall {
        head: RVal::Symbol("list".to_owned()),
        args: list_args,
        attrs: RAttrs::default(),
    }));
    let body = RVal::Call(Rc::new(LangCall {
        head: RVal::Symbol(".rook_refinst_op".to_owned()),
        args: vec![
            (None, RVal::Symbol(".self".to_owned())),
            (None, RVal::scalar_str("field".to_owned())),
            (None, list_call),
        ],
        attrs: RAttrs::default(),
    }));
    let cid = vm.fresh_id();
    RVal::Closure(Rc::new(ClosureVal::new(
        cid,
        params,
        body,
        def_env,
        vm.base_guard_epoch,
    )))
}

/// Re-parents `closure_val` onto `new_env` so lexical lookups and `<<-` bind to `inst_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `closure_val` - Original method or active-binding [`RVal`].
/// * `new_env` - Instance or method-scope environment id.
///
/// # Returns
/// Re-parented [`RVal`].
fn reparent_closure_to_env(vm: &mut Vm, closure_val: &RVal, new_env: u32) -> RVal {
    let RVal::Closure(cl) = closure_val else {
        return closure_val.clone();
    };
    let cid = vm.fresh_id();
    let mut cloned = ClosureVal::new(
        cid,
        cl.params.clone(),
        cl.body.clone(),
        new_env,
        vm.base_guard_epoch,
    );
    cloned.attrs = cl.attrs.clone();
    RVal::Closure(Rc::new(cloned))
}

/// Populates declared default field slots and active-binding fields inside `inst_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `inst_env` - Allocated instance `.xData` environment id.
/// * `fields` - Merged class field specifications.
fn populate_ref_class_fields(vm: &mut Vm, inst_env: u32, fields: &BTreeMap<String, RefFieldSpec>) {
    for (fname, spec) in fields {
        match spec {
            RefFieldSpec::TypedClass(req_cls) => {
                let def_v = default_s4_slot_value(vm, req_cls);
                vm.set_var(inst_env, fname.clone(), def_v);
            }
            RefFieldSpec::ActiveAccessor(acc_fn) => {
                let scoped_acc = reparent_closure_to_env(vm, acc_fn, inst_env);
                let ab_id =
                    ActiveBindingId::from_raw(vm.fresh_id()).unwrap_or(ActiveBindingId::MIN);
                let _ = usize::try_from(inst_env)
                    .ok()
                    .and_then(|i| vm.envs.get_mut(i))
                    .map(|e| {
                        e.bindings.insert(
                            fname.clone(),
                            VarSlot::ActiveBinding {
                                id: ab_id,
                                func: scoped_acc,
                                locked: false,
                            },
                        )
                    });
            }
        }
    }
}

/// Instantiates a `ReferenceClasses` instance (`Gen$new(...)` or `new("RefCls", ...)`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cname` - Registered `ReferenceClass` name.
/// * `init_args` - Constructor `(optional_tag, RVal)` arguments.
/// * `caller_env` - Active caller environment id.
///
/// # Returns
/// Constructed [`RVal::S4`] holding `.xData = RVal::Env(inst_env)`.
///
/// # Errors
/// Propagates unknown field, field type mismatch, or custom `initialize` errors.
pub fn instantiate_ref_class(
    vm: &mut Vm,
    cname: &str,
    init_args: Vec<(Option<String>, RVal)>,
    caller_env: u32,
) -> FlowResult<RVal> {
    let rdef = get_ref_class_def(vm, cname)?;
    let inst_env = vm.alloc_env(Some(rdef.defining_env));
    populate_ref_class_fields(vm, inst_env, &rdef.fields);

    let mut s4_slots = BTreeMap::new();
    s4_slots.insert(".xData".to_owned(), RVal::Env(inst_env));
    let inst_val = RVal::S4(Rc::new(S4Box {
        class_name: cname.to_owned(),
        slots: s4_slots,
    }));
    vm.set_var(inst_env, ".self".to_owned(), inst_val.clone());

    for std_op in [
        "field",
        "initFields",
        "copy",
        "getRefClass",
        "getClass",
        "show",
    ] {
        if !rdef.methods.contains_key(std_op) {
            let bridge = make_variadic_bridge_closure(
                vm,
                ".rook_refinst_op",
                vec![
                    RVal::Symbol(".self".to_owned()),
                    RVal::scalar_str(std_op.to_owned()),
                ],
                inst_env,
            );
            vm.set_var(inst_env, std_op.to_owned(), bridge);
        }
    }

    for (mname, (owner_cls, mfn)) in &rdef.methods {
        let scoped_m = bind_ref_method_with_super(vm, inst_env, owner_cls, mname, mfn);
        vm.set_var(inst_env, mname.clone(), scoped_m);
    }

    if let Some(init_m) = usize::try_from(inst_env)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .and_then(|e| match e.bindings.get("initialize") {
            Some(VarSlot::Eager(v)) => Some(v.clone()),
            _ => None,
        })
    {
        let _ = vm.invoke_evaluated_callable(init_m, init_args, caller_env)?;
    } else {
        apply_ref_init_fields(vm, &inst_val, init_args)?;
    }

    for lf in &rdef.locked_fields {
        lock_single_binding_in_env(vm, inst_env, lf);
    }
    Ok(inst_val)
}

/// Wraps `mfn` in a method-scope child environment of `inst_env` defining lexical `callSuper`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `inst_env` - Instance reference environment id.
/// * `owner_cls` - Class name that defined `mfn`.
/// * `mname` - Method name.
/// * `mfn` - Original method closure.
///
/// # Returns
/// Scoped method [`RVal`].
pub(super) fn bind_ref_method_with_super(
    vm: &mut Vm,
    inst_env: u32,
    owner_cls: &str,
    mname: &str,
    mfn: &RVal,
) -> RVal {
    let method_scope = vm.alloc_env(Some(inst_env));
    let super_bridge = make_variadic_bridge_closure(
        vm,
        ".rook_ref_call_super",
        vec![
            RVal::Symbol(".self".to_owned()),
            RVal::scalar_str(owner_cls.to_owned()),
            RVal::scalar_str(mname.to_owned()),
        ],
        method_scope,
    );
    vm.set_var(method_scope, "callSuper".to_owned(), super_bridge);
    reparent_closure_to_env(vm, mfn, method_scope)
}

/// Locks binding `sym` inside `env_id` (`$lock(...)` post-initialization enforcement).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Instance environment id.
/// * `sym` - Field symbol name to lock.
pub(super) fn lock_single_binding_in_env(vm: &mut Vm, env_id: u32, sym: &str) {
    let _ = usize::try_from(env_id)
        .ok()
        .and_then(|i| vm.envs.get_mut(i))
        .map(|env| {
            let _ = env.locked_bindings.insert(sym.to_owned());
            if let Some(VarSlot::ActiveBinding { locked, .. }) = env.bindings.get_mut(sym) {
                *locked = true;
            }
        });
}
