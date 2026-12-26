// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `setGeneric`, `setMethod`, C3/BFS multiple-dispatch solver, `callNextMethod`, `callGeneric`.

pub use super::introspection::eval_s4_introspection_builtin;

use super::{S4ActiveContext, S4GroupKind};
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::oop::{S4GenericDef, S4MethodDef};
use rook_eval_core::ports::S4DirectDispatchReq;
use rook_eval_core::value::{
    ClosureVal, EvalOutput, FlowResult, FormalSpec, LangCall, RAttrs, RVal, rt_err,
};
use rook_eval_core::vm::Vm;
use std::rc::Rc;

/// Candidate S4 method ranked during multiple-dispatch resolution.
#[derive(Debug, Clone)]
pub struct RankedS4Candidate {
    /// Sum of per-argument inheritance distances.
    pub total_dist: usize,
    /// Per-argument inheritance distance vector for left-to-right lexicographic tie-breaking.
    pub per_arg_dist: Vec<usize>,
    /// Group generic depth (`0` for exact generic, `1` for subgroup, `2` for `Ops` supergroup).
    pub group_depth: usize,
    /// Declared formal class signature of this method.
    pub defined_sig: Vec<String>,
    /// Method callable [`RVal`].
    pub method_fn: RVal,
}

/// Returns canonical formal dispatch parameter names for built-in or standard S4 generics.
///
/// # Arguments
/// * `fname` - Function or operator name.
/// * `def_fn` - Supplied method definition closure.
///
/// # Returns
/// Non-empty vector of dispatch parameter names.
#[must_use]
pub fn infer_promoted_s4_params(fname: &str, def_fn: &RVal) -> Vec<String> {
    if let Some(grp) = S4GroupKind::from_group_name(fname) {
        return grp.default_param_names();
    }
    if let Some(first_grp) = S4GroupKind::enclosing_groups(fname).first() {
        return first_grp.default_param_names();
    }
    match fname {
        "initialize" => return vec![".Object".to_owned()],
        "show" => return vec!["object".to_owned()],
        "!" | "length" | "names" | "dim" | "dimnames" | "levels" | "is.na" | "is.nan" | "xtfrm"
        | "unlist" | "unique" | "duplicated" | "anyDuplicated" | "as.character" | "as.numeric"
        | "as.double" | "as.integer" | "as.logical" | "as.list" | "as.matrix" | "as.data.frame"
        | "rep" | "seq" | "sort" | "c" => return vec!["x".to_owned()],
        "$" | "@" => return vec!["x".to_owned(), "name".to_owned()],
        "[" | "[[" => return vec!["x".to_owned(), "i".to_owned(), "j".to_owned()],
        "[<-" | "[[<-" => {
            return vec![
                "x".to_owned(),
                "i".to_owned(),
                "j".to_owned(),
                "value".to_owned(),
            ];
        }
        "$<-" | "@<-" | "slot<-" => {
            return vec!["x".to_owned(), "name".to_owned(), "value".to_owned()];
        }
        _ if fname.ends_with("<-") => {
            if let RVal::Closure(cl) = def_fn {
                let non_dots: Vec<String> = cl
                    .params
                    .iter()
                    .filter(|p| !p.is_dots)
                    .map(|p| p.name.clone())
                    .collect();
                if non_dots.len() >= 2 {
                    return non_dots;
                }
            }
            return vec!["x".to_owned(), "value".to_owned()];
        }
        _ => {}
    }
    if let RVal::Closure(cl) = def_fn {
        let params: Vec<String> = cl
            .params
            .iter()
            .filter(|p| !p.is_dots)
            .map(|p| p.name.clone())
            .collect();
        if !params.is_empty() {
            return params;
        }
    }
    vec!["x".to_owned()]
}

/// Ranks all matching S4 methods across `(generic_name, depth)` pairs for `arg_classes_per_pos`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `generic_chain` - Ordered `(generic_name, group_depth)` slice.
/// * `arg_classes_per_pos` - Runtime `class_of` hierarchy for each dispatch position.
///
/// # Returns
/// Sorted matching candidates + primary `(param_names, target_sig, default_fn)`.
#[must_use]
pub(super) fn rank_s4_candidates(
    vm: &Vm,
    generic_chain: &[(&str, usize)],
    arg_classes_per_pos: &[Vec<String>],
) -> (
    Vec<RankedS4Candidate>,
    Vec<String>,
    Vec<String>,
    Option<RVal>,
) {
    let missing_slice = [String::from("missing")];
    let mut candidates = Vec::new();
    let mut primary_params = Vec::new();
    let mut default_fn = None;
    for &(gname, depth) in generic_chain {
        let Some(gdef) = vm.s4_generics.get(gname) else {
            continue;
        };
        if primary_params.is_empty() {
            primary_params.clone_from(&gdef.param_names);
        }
        if default_fn.is_none() {
            default_fn.clone_from(&gdef.default_fn);
        }
        let arity = gdef.param_names.len();
        for m in &gdef.methods {
            let mut total_dist: usize = 0;
            let mut per_arg = Vec::with_capacity(arity);
            let mut ok = true;
            for pos in 0..arity {
                let req_cls = m.signature.get(pos).map_or("ANY", String::as_str);
                let actuals = arg_classes_per_pos
                    .get(pos)
                    .map_or(missing_slice.as_slice(), Vec::as_slice);
                let best_d = actuals
                    .iter()
                    .filter_map(|ac| vm.s4_inheritance_distance(ac, req_cls))
                    .min();
                if let Some(d) = best_d {
                    total_dist = total_dist.saturating_add(d);
                    per_arg.push(d);
                } else {
                    ok = false;
                    break;
                }
            }
            if ok {
                candidates.push(RankedS4Candidate {
                    total_dist,
                    per_arg_dist: per_arg,
                    group_depth: depth,
                    defined_sig: m.signature.clone(),
                    method_fn: m.method_fn.clone(),
                });
            }
        }
    }
    candidates.sort_by(|a, b| {
        (a.total_dist, &a.per_arg_dist, a.group_depth).cmp(&(
            b.total_dist,
            &b.per_arg_dist,
            b.group_depth,
        ))
    });
    let target_sig: Vec<String> = (0..primary_params.len())
        .map(|i| {
            arg_classes_per_pos
                .get(i)
                .and_then(|v| v.first())
                .map_or("missing", String::as_str)
                .to_owned()
        })
        .collect();
    (candidates, primary_params, target_sig, default_fn)
}

/// Invokes a resolved S4 method callable with an attached [`S4ActiveContext`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `method_fn` - Winning S4 method callable.
/// * `ctx` - Populated [`S4ActiveContext`].
///
/// # Returns
/// Method [`EvalOutput`].
///
/// # Errors
/// Propagates evaluation flows from `method_fn`.
pub fn invoke_s4_method_with_ctx(vm: &mut Vm, method_fn: RVal, ctx: S4ActiveContext) -> FlowResult {
    if let RVal::Builtin(bname) = method_fn {
        let keep_s4_shell = matches!(
            bname.as_str(),
            "slot" | "slot<-" | "@<-" | "show" | "initialize"
        );
        let prim_args: Vec<(Option<String>, RVal)> = ctx
            .forwarded_args
            .into_iter()
            .map(|(t, v)| {
                if !keep_s4_shell
                    && let RVal::S4(ref s4) = v
                    && let Some(data_v) = s4.slots.get(".Data").cloned()
                {
                    (t, data_v)
                } else {
                    (t, v)
                }
            })
            .collect();
        vm.builtin_s3_generic_stack.push(ctx.generic);
        let res = vm.call_builtin(&bname, prim_args, ctx.search_env);
        let _ = vm.builtin_s3_generic_stack.pop();
        return res;
    }
    let args = ctx.forwarded_args.clone();
    let caller_env = ctx.search_env;
    let prev_pending = vm.pending_s4_ctx.replace(ctx);
    let res = vm.invoke_evaluated_callable(method_fn, args, caller_env);
    vm.pending_s4_ctx = prev_pending;
    res
}

/// Dispatches `standardGeneric(generic_name)` from an active generic frame `call_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `generic_name` - Registered S4 generic name.
/// * `call_env` - Active generic activation frame id.
///
/// # Returns
/// Dispatched S4 method [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when unregistered or no method matches.
pub fn dispatch_s4_standard_generic_full(
    vm: &mut Vm,
    generic_name: &str,
    call_env: u32,
) -> FlowResult {
    let Some(gen_def) = vm.s4_generics.get(generic_name).cloned() else {
        return Err(rt_err(format!("'{generic_name}' is not a registered S4 generic")).into());
    };
    let mut arg_vals: Vec<(Option<String>, RVal)> = Vec::new();
    let mut arg_classes_per_pos: Vec<Vec<String>> = Vec::with_capacity(gen_def.param_names.len());
    for pname in &gen_def.param_names {
        if vm.is_var_missing(call_env, pname) {
            arg_classes_per_pos.push(vec!["missing".to_owned()]);
        } else {
            let val = vm.lookup_var(call_env, pname, false)?;
            arg_classes_per_pos.push(vm.class_of(&val));
            arg_vals.push((Some(pname.clone()), val));
        }
    }
    let has_dots = usize::try_from(call_env)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .is_some_and(|e| e.bindings.contains_key("..."));
    if has_dots {
        let dots = vm.expand_dots_values(call_env)?;
        arg_vals.extend(dots);
    }

    let (ranked, param_names, target_sig, default_fn) =
        rank_s4_candidates(vm, &[(generic_name, 0)], &arg_classes_per_pos);
    let mut chain: Vec<(Vec<String>, RVal)> = ranked
        .into_iter()
        .map(|c| (c.defined_sig, c.method_fn))
        .collect();
    if let Some(dfn) = default_fn {
        let any_sig = vec!["ANY".to_owned(); param_names.len()];
        chain.push((any_sig, dfn));
    }
    let Some((first_sig, first_fn)) = chain.first().cloned() else {
        return Err(rt_err(format!(
            "unable to find an inherited method for function '{generic_name}'"
        ))
        .into());
    };
    let remaining_chain = chain.get(1..).unwrap_or_default().to_vec();
    let ctx = S4ActiveContext {
        generic: generic_name.to_owned(),
        param_names,
        defined_sig: first_sig,
        target_sig,
        remaining_chain,
        forwarded_args: arg_vals,
        search_env: call_env,
    };
    invoke_s4_method_with_ctx(vm, first_fn, ctx)
}

/// Attempts direct S4 dispatch on pre-evaluated receiver arguments across `req.generic_name`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `req` - [`S4DirectDispatchReq`] dispatch parameters.
///
/// # Returns
/// `Ok(Some(EvalOutput))` if an S4 method matched, or `Ok(None)` when no S4 method applies.
///
/// # Errors
/// Propagates errors raised by the matched S4 method.
pub fn try_dispatch_s4_direct(
    vm: &mut Vm,
    req: S4DirectDispatchReq<'_>,
) -> FlowResult<Option<EvalOutput>> {
    if vm.s4_generics.is_empty()
        || vm.builtin_s3_generic_stack.last().map(String::as_str) == Some(req.generic_name)
    {
        return Ok(None);
    }
    let groups = S4GroupKind::enclosing_groups(req.generic_name);
    let mut chain_names: Vec<(&str, usize)> = Vec::with_capacity(groups.len().saturating_add(1));
    chain_names.push((req.generic_name, 0));
    for (idx, grp) in groups.iter().enumerate() {
        chain_names.push((grp.as_str(), idx.saturating_add(1)));
    }
    if !chain_names
        .iter()
        .any(|(gname, _)| vm.s4_generics.contains_key(*gname))
    {
        return Ok(None);
    }
    let arg_classes: Vec<Vec<String>> = req
        .dispatch_args
        .iter()
        .map(|v| {
            if matches!(v, RVal::MissingArg) {
                vec!["missing".to_owned()]
            } else {
                vm.class_of(v)
            }
        })
        .collect();
    let (ranked, param_names, target_sig, default_fn) =
        rank_s4_candidates(vm, &chain_names, &arg_classes);
    let mut ranked_iter = ranked.into_iter();
    let Some(first_cand) = ranked_iter.next() else {
        return Ok(None);
    };
    if !first_cand.defined_sig.iter().any(|s| s != "ANY") {
        return Ok(None);
    }
    let mut remaining_chain: Vec<(Vec<String>, RVal)> =
        ranked_iter.map(|c| (c.defined_sig, c.method_fn)).collect();
    if let Some(fb) = req.fallback_fn.or(default_fn) {
        remaining_chain.push((vec!["ANY".to_owned(); param_names.len()], fb));
    }
    let ctx = S4ActiveContext {
        generic: req.generic_name.to_owned(),
        param_names,
        defined_sig: first_cand.defined_sig,
        target_sig,
        remaining_chain,
        forwarded_args: req.forwarded_args,
        search_env: req.env_id,
    };
    Ok(Some(invoke_s4_method_with_ctx(
        vm,
        first_cand.method_fn,
        ctx,
    )?))
}

/// Returns `true` when `recv` has a registered non-`ANY` S4 method on `generic_name`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `generic_name` - Target generic/setter name (e.g. `"[<-"`, `"$<-"`).
/// * `recv` - Receiver [`RVal`].
///
/// # Returns
/// `true` when an S4 method matches `recv` at position `0`.
#[must_use]
pub fn has_s4_method_for_receiver(vm: &Vm, generic_name: &str, recv: &RVal) -> bool {
    let Some(gdef) = vm.s4_generics.get(generic_name) else {
        return false;
    };
    let classes = vm.class_of(recv);
    gdef.methods.iter().any(|m| {
        m.signature.first().is_some_and(|req| {
            req != "ANY"
                && classes
                    .iter()
                    .any(|c| vm.s4_inheritance_distance(c, req).is_some())
        })
    })
}

/// Evaluates `setGeneric(name, def, ...)` registering or promoting an S4 generic function.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Visible generic name string [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `name` or `def` is missing.
pub(super) fn eval_set_generic(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let gname = Vm::arg_by_tag_or_pos(args, "name", 0)
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .ok_or_else(|| rt_err("missing 'name' in setGeneric"))?;
    let explicit_def = Vm::arg_by_tag_or_pos(args, "def", 1)
        .filter(|v| !matches!(v, RVal::MissingArg | RVal::Null))
        .cloned();
    let existing_fn = vm.lookup_callable_opt(env_id, &gname);
    let (def_fn, default_fn) = if let Some(d) = explicit_def {
        (d, None)
    } else if let Some(ex) = existing_fn {
        let params = infer_promoted_s4_params(&gname, &ex);
        let synth = make_standard_generic_closure(vm, &gname, &params, Vm::GLOBAL_ENV);
        (synth, Some(ex))
    } else {
        return Err(rt_err("missing 'def' in setGeneric").into());
    };
    let param_names = if let RVal::Closure(ref cl) = def_fn {
        cl.params
            .iter()
            .filter(|p| !p.is_dots)
            .map(|p| p.name.clone())
            .collect()
    } else {
        infer_promoted_s4_params(&gname, &def_fn)
    };
    let preserved_methods = vm
        .s4_generics
        .get(&gname)
        .map_or_default(|g| g.methods.clone());
    vm.s4_generics.insert(
        gname.clone(),
        S4GenericDef {
            param_names,
            methods: preserved_methods,
            default_fn,
        },
    );
    vm.s4_dispatch_epoch.bump();
    vm.set_var(Vm::GLOBAL_ENV, gname.clone(), def_fn);
    Ok(EvalOutput::vis(RVal::scalar_str(gname)))
}

/// Synthesizes a `function(p1, p2, ...) standardGeneric("<gname>")` closure.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `gname` - Generic name.
/// * `param_names` - Ordered formal parameter names.
/// * `defining_env` - Enclosing environment id.
///
/// # Returns
/// [`RVal::Closure`] invoking `standardGeneric(gname)`.
pub fn make_standard_generic_closure(
    vm: &mut Vm,
    gname: &str,
    param_names: &[String],
    defining_env: u32,
) -> RVal {
    let mut params: Vec<FormalSpec> = param_names
        .iter()
        .map(|p| FormalSpec {
            name: p.clone(),
            default_expr: None,
            is_dots: false,
        })
        .collect();
    params.push(FormalSpec {
        name: "...".to_owned(),
        default_expr: None,
        is_dots: true,
    });
    let body = RVal::Call(Rc::new(LangCall {
        head: RVal::Symbol("standardGeneric".to_owned()),
        args: vec![(None, RVal::scalar_str(gname.to_owned()))],
        attrs: RAttrs::default(),
    }));
    let cid = vm.fresh_id();
    RVal::Closure(Rc::new(ClosureVal::new(
        cid,
        params,
        body,
        defining_env,
        vm.base_guard_epoch,
    )))
}

/// Evaluates `setMethod(f, signature, definition)` and `setReplaceMethod(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `is_replace` - `true` for `setReplaceMethod` (appending `"<-"` to `f`).
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Invisible generic name [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on missing `f`, `signature`, or generic.
pub(super) fn eval_set_method(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    is_replace: bool,
    env_id: u32,
) -> FlowResult {
    let raw_f = Vm::arg_by_tag_or_pos(args, "f", 0)
        .and_then(|v| to_chr_vec(v).ok())
        .and_then(|v| v.first().cloned().flatten())
        .ok_or_else(|| rt_err("missing 'f' in setMethod"))?;
    let fname = if is_replace && !raw_f.ends_with("<-") {
        format!("{raw_f}<-")
    } else {
        raw_f
    };
    let two_arg_replace = is_replace
        && args.len() == 2
        && Vm::arg_by_tag_or_pos(args, "signature", usize::MAX).is_none();
    let default_any_sig = RVal::chr_vec(vec![Some("ANY".to_owned())]);
    let sig_val = if two_arg_replace {
        &default_any_sig
    } else {
        Vm::arg_by_tag_or_pos(args, "signature", 1).ok_or_else(|| rt_err("missing 'signature'"))?
    };
    let def_pos = if two_arg_replace { 1 } else { 2 };
    let def_raw = Vm::arg_by_tag_or_pos(args, "definition", def_pos)
        .cloned()
        .ok_or_else(|| rt_err("missing 'definition'"))?;
    let def_fn = vm.resolve_fun_arg(def_raw, env_id)?;

    ensure_s4_generic_promoted(vm, &fname, &def_fn, is_replace, env_id)?;

    let sig_vec: Vec<String> = to_chr_vec(sig_val)?.into_iter().flatten().collect();
    let _ = vm.s4_generics.get_mut(&fname).map(|gen_def| {
        let ordered_sig = normalize_s4_signature(sig_val, &sig_vec, &gen_def.param_names);
        if let Some(existing) = gen_def
            .methods
            .iter_mut()
            .find(|m| m.signature == ordered_sig)
        {
            existing.method_fn = def_fn;
        } else {
            gen_def.methods.push(S4MethodDef {
                signature: ordered_sig,
                method_fn: def_fn,
            });
        }
    });
    vm.s4_dispatch_epoch.bump();
    Ok(EvalOutput::invis(RVal::scalar_str(fname)))
}

/// Auto-promotes an existing callable, replacement setter, or standard S4 generic if needed.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fname` - Target generic name.
/// * `def_fn` - Method definition closure.
/// * `is_replace` - Whether `setReplaceMethod` was used.
/// * `env_id` - Caller environment id.
///
/// # Returns
/// `Ok(())` once `fname` is present in `vm.s4_generics`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when no generic or promotable function exists.
fn ensure_s4_generic_promoted(
    vm: &mut Vm,
    fname: &str,
    def_fn: &RVal,
    is_replace: bool,
    env_id: u32,
) -> FlowResult<()> {
    if vm.s4_generics.contains_key(fname) {
        return Ok(());
    }
    let existing_fn = vm.lookup_callable_opt(env_id, fname);
    let is_special_op = matches!(fname, "$" | "@");
    let is_std_s4 = matches!(fname, "initialize" | "show")
        || is_special_op
        || S4GroupKind::from_group_name(fname).is_some()
        || is_replace;
    if existing_fn.is_none() && !is_std_s4 {
        return Err(rt_err(format!("no generic function '{fname}' found")).into());
    }
    let param_names = infer_promoted_s4_params(fname, existing_fn.as_ref().unwrap_or(def_fn));
    let is_base_prim = matches!(existing_fn, Some(RVal::Builtin(_))) || is_special_op;
    if !is_base_prim && S4GroupKind::from_group_name(fname).is_none() {
        let synth = make_standard_generic_closure(vm, fname, &param_names, Vm::GLOBAL_ENV);
        vm.set_var(Vm::GLOBAL_ENV, fname.to_owned(), synth);
    }
    vm.s4_generics.insert(
        fname.to_owned(),
        S4GenericDef {
            param_names,
            methods: Vec::new(),
            default_fn: existing_fn,
        },
    );
    Ok(())
}

/// Aligns and pads a raw `signature` vector with `"ANY"` to match `param_names.len()`.
///
/// # Arguments
/// * `sig_val` - Raw `signature` [`RVal`] (inspecting optional `names`).
/// * `sig_vec` - Flattened signature class strings.
/// * `param_names` - Target generic formal parameter names.
///
/// # Returns
/// Normalized signature vector of length `param_names.len()`.
#[must_use]
pub fn normalize_s4_signature(
    sig_val: &RVal,
    sig_vec: &[String],
    param_names: &[String],
) -> Vec<String> {
    if param_names.is_empty() {
        return sig_vec.to_vec();
    }
    if let Some(sig_nms) = sig_val.attrs().and_then(|a| a.names.as_ref())
        && sig_nms
            .iter()
            .any(|n| n.as_deref().is_some_and(|s| !s.is_empty()))
    {
        return param_names
            .iter()
            .map(|pname| {
                sig_nms
                    .iter()
                    .position(|n| n.as_deref() == Some(pname.as_str()))
                    .and_then(|pos| sig_vec.get(pos).cloned())
                    .unwrap_or_else(|| "ANY".to_owned())
            })
            .collect();
    }
    let mut padded: Vec<String> = sig_vec.iter().take(param_names.len()).cloned().collect();
    while padded.len() < param_names.len() {
        padded.push("ANY".to_owned());
    }
    padded
}

/// Resolves 0-argument forwarded arguments for `callNextMethod()` and `callGeneric()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `cur_ctx` - Active [`S4ActiveContext`].
/// * `method_env` - Active S4 method frame environment id.
///
/// # Returns
/// Updated `(optional_tag, RVal)` argument vector reflecting any mutated formal bindings.
fn resolve_active_s4_forwarded_args(
    vm: &mut Vm,
    cur_ctx: &S4ActiveContext,
    method_env: u32,
) -> Vec<(Option<String>, RVal)> {
    let mut updated = cur_ctx.forwarded_args.clone();
    for (pos, (tag_opt, slot_val)) in updated.iter_mut().enumerate() {
        let resolved_name = tag_opt
            .as_deref()
            .or_else(|| cur_ctx.param_names.get(pos).map(String::as_str));
        if let Some(pname) = resolved_name
            && let Ok(cur_v) = vm.lookup_var(method_env, pname, false)
        {
            *slot_val = cur_v;
        }
    }
    updated
}

/// Evaluates `callNextMethod(...)` inside an active S4 method frame.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Optional explicit override arguments passed to `callNextMethod`.
/// * `method_env` - Active S4 method environment id.
///
/// # Returns
/// Next S4 method [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] outside an S4 method or when none exists.
pub(super) fn eval_call_next_method(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    method_env: u32,
) -> FlowResult {
    let Some(cur_ctx) = vm.call_stack.iter().rev().find_map(|f| f.s4_ctx.clone()) else {
        return Err(rt_err("callNextMethod() called outside an S4 method").into());
    };
    let Some((next_sig, next_fn)) = cur_ctx.remaining_chain.first().cloned() else {
        return Err(rt_err("callNextMethod() called, but there is no next method").into());
    };
    let forwarded_args = if args.is_empty() {
        resolve_active_s4_forwarded_args(vm, &cur_ctx, method_env)
    } else {
        args.to_vec()
    };
    let tail = cur_ctx
        .remaining_chain
        .get(1..)
        .unwrap_or_default()
        .to_vec();
    let next_ctx = S4ActiveContext {
        generic: cur_ctx.generic,
        param_names: cur_ctx.param_names,
        defined_sig: next_sig,
        target_sig: cur_ctx.target_sig,
        remaining_chain: tail,
        forwarded_args,
        search_env: cur_ctx.search_env,
    };
    invoke_s4_method_with_ctx(vm, next_fn, next_ctx)
}

/// Evaluates `callGeneric(...)` inside an active S4 (group) method frame, invoking `.Generic`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Explicit arguments (or empty to forward the active S4 method's arguments).
/// * `env_id` - Active S4 method environment id.
///
/// # Returns
/// Dispatched `.Generic` [`EvalOutput`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] outside an S4 method or if `.Generic` fails.
pub(super) fn eval_call_generic(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    let Some(cur_ctx) = vm.call_stack.iter().rev().find_map(|f| f.s4_ctx.clone()) else {
        return Err(rt_err("'callGeneric' must be called from within an S4 method").into());
    };
    let call_args = if args.is_empty() {
        resolve_active_s4_forwarded_args(vm, &cur_ctx, env_id)
    } else {
        args.to_vec()
    };
    if cur_ctx.generic == "$" {
        let base = call_args.first().map_or(RVal::Null, |(_, v)| v.clone());
        let fname = call_args
            .get(1)
            .and_then(|(_, v)| to_chr_vec(v).ok())
            .and_then(|v| v.first().cloned().flatten())
            .unwrap_or_default();
        return vm
            .domain_ports
            .fast
            .eval_fast_dollar(vm, base, &fname, env_id);
    }
    let callee = vm
        .lookup_callable_opt(env_id, &cur_ctx.generic)
        .unwrap_or(RVal::Builtin(cur_ctx.generic));
    vm.invoke_evaluated_callable(callee, call_args, env_id)
}
