// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Functional combinators (`simplify2array`, `match.fun`, `mapply`, `eapply`, `rapply`, `Find`, `Position`, `Negate`, `Vectorize`).

use super::combinatorics::simplify_list_to_array;
use crate::coerce::{to_chr_vec, to_lgl_vec, to_list_elems};
use crate::value::{ClosureVal, EvalOutput, FlowResult, FormalSpec, ListBox, RAttrs, RVal, rt_err};
use crate::vm::{VarSlot, Vm};
use rook_core::{RInteger, RLogical};
use std::rc::Rc;

/// Bundled invocation parameters for [`eval_mapply_core`].
struct MapplyExecReq<'a> {
    /// Prepared callable [`RVal`].
    fun: &'a RVal,
    /// `(optional_tag, vector_rval)` arguments to vectorize/recycle over.
    dots_args: &'a [(Option<String>, RVal)],
    /// `(optional_tag, fixed_rval)` extra arguments appended to every call.
    more_args: &'a [(Option<String>, RVal)],
    /// `None` for `SIMPLIFY = FALSE`, `Some(higher)` when simplification is enabled.
    simplify_mode: Option<bool>,
    /// Whether to derive output names from the first `dots_args` entry.
    use_names: bool,
    /// Active lexical environment id.
    env_id: u32,
}

/// Bundled recursive traversal context for [`rapply_walk`].
struct RapplyWalkCtx<'a> {
    /// Prepared callback [`RVal`].
    fun: &'a RVal,
    /// Allowed leaf class names (`"ANY"` matches all leaves).
    classes: &'a [String],
    /// Default value returned for unmatched leaves in `"list"` / `"unlist"` modes.
    deflt: &'a RVal,
    /// `true` when `how == "replace"`.
    replace_mode: bool,
    /// Forwarded `...` arguments.
    extra_args: &'a [(Option<String>, RVal)],
    /// Active lexical environment id.
    env_id: u32,
}

/// Dispatches functional combinator builtins handled by [`crate::base_utils`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Functional builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates missing callable, argument validation, or callback evaluation errors.
pub(super) fn dispatch_functional_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult {
    let rval = match name {
        "simplify2array" => {
            let x = Vm::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
            let higher = Vm::arg_by_tag_or_pos(&args, "higher", 1)
                .map(|v| vm.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(true);
            simplify_list_to_array(x, higher, warns)?
        }
        "match.fun" => {
            let f = Vm::arg_by_tag_or_pos(&args, "FUN", 0)
                .cloned()
                .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
            vm.resolve_fun_arg(f, env_id)?
        }
        "mapply" => eval_mapply_builtin(vm, args, env_id, warns)?,
        "eapply" => eval_eapply_builtin(vm, args, env_id)?,
        "rapply" => eval_rapply_builtin(vm, args, env_id)?,
        "Find" | "Position" => eval_find_or_position(vm, &args, name == "Find", env_id)?,
        "Negate" => eval_negate_builtin(vm, &args, env_id)?,
        "Vectorize" => eval_vectorize_builtin(vm, &args, env_id)?,
        _ => eval_vectorize_exec_internal(vm, env_id, warns)?,
    };
    Ok(EvalOutput::vis(rval))
}

/// Core execution engine for `mapply` and `Vectorize`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `req` - [`MapplyExecReq`] invocation specification.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Resulting `list`, vector, matrix, or array [`RVal`].
///
/// # Errors
/// Propagates element coercion or callback evaluation errors.
fn eval_mapply_core(
    vm: &mut Vm,
    req: &MapplyExecReq<'_>,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    if req.dots_args.is_empty() {
        return Ok(RVal::list_with_names(Vec::new(), None));
    }
    let first_val = req.dots_args.first().map_or(&RVal::Null, |(_, v)| v);
    let mut cols: Vec<(Option<String>, Vec<RVal>)> = Vec::with_capacity(req.dots_args.len());
    for (tag, val) in req.dots_args {
        let elems = to_list_elems(val)?;
        if elems.is_empty() {
            let empty_nms = if req.use_names && first_val.typeof_str() == "character" {
                Some(Vec::new())
            } else {
                first_val
                    .attrs()
                    .and_then(|a| a.names.as_ref())
                    .map(|_| Vec::new())
                    .filter(|_| req.use_names)
            };
            return Ok(RVal::list_with_names(Vec::new(), empty_nms));
        }
        cols.push((tag.clone(), elems));
    }

    let max_n = cols.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
    let all_untagged = req.more_args.is_empty()
        && cols
            .iter()
            .all(|(t, _)| t.as_deref().is_none_or(str::is_empty));

    let mut out_elems = Vec::with_capacity(max_n);
    for idx in 0..max_n {
        if all_untagged {
            let pos_args = cols
                .iter()
                .map(|(_, col)| {
                    col.get(idx.checked_rem(col.len()).unwrap_or(0))
                        .cloned()
                        .unwrap_or(RVal::Null)
                })
                .collect();
            out_elems.push(vm.invoke_higher_order_positional(req.fun, pos_args, req.env_id)?);
        } else {
            let mut call_args = Vec::with_capacity(cols.len().saturating_add(req.more_args.len()));
            for (tag, col) in &cols {
                let pos = idx.checked_rem(col.len()).unwrap_or(0);
                call_args.push((tag.clone(), col.get(pos).cloned().unwrap_or(RVal::Null)));
            }
            call_args.extend(req.more_args.iter().cloned());
            out_elems.push(
                vm.invoke_evaluated_callable(req.fun.clone(), call_args, req.env_id)?
                    .value,
            );
        }
    }

    let out_names = req
        .use_names
        .then(|| derive_mapply_names(first_val, max_n))
        .flatten();
    let raw_list = RVal::list_with_names(out_elems, out_names);
    let Some(higher) = req.simplify_mode else {
        return Ok(raw_list);
    };
    Ok(simplify_list_to_array(&raw_list, higher, warns)?)
}

/// Derives output element names from the first vectorized argument of `mapply`.
///
/// # Arguments
/// * `first_val` - First vectorized argument [`RVal`].
/// * `max_n` - Output element count.
///
/// # Returns
/// Optional output names vector.
#[must_use]
fn derive_mapply_names(first_val: &RVal, max_n: usize) -> Option<Vec<Option<String>>> {
    let explicit_nms = first_val
        .attrs()
        .and_then(|a| a.names.clone())
        .filter(|n| n.len() == max_n);
    let chr_nms = (explicit_nms.is_none()
        && first_val.typeof_str() == "character"
        && usize::try_from(first_val.r_len_u64()).unwrap_or(0) == max_n)
        .then(|| to_chr_vec(first_val).unwrap_or_default());
    explicit_nms.or(chr_nms)
}

/// Parses `SIMPLIFY` (`FALSE` -> `None`, `TRUE` or `"array"` -> `Some(true)`) for `mapply` and `Vectorize`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `val_opt` - Optional `SIMPLIFY` [`RVal`].
///
/// # Returns
/// `Ok(None)` when disabled, `Ok(Some(true))` when simplification is enabled.
///
/// # Errors
/// Propagates invalid logical condition errors.
fn parse_simplify_flag(vm: &Vm, val_opt: Option<&RVal>) -> FlowResult<Option<bool>> {
    let Some(v) = val_opt else {
        return Ok(Some(true));
    };
    if v.typeof_str() == "character" {
        let s = to_chr_vec(v)
            .unwrap_or_default()
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default();
        return Ok((s == "array").then_some(true));
    }
    let flag = vm.eval_scalar_cond(v)?;
    Ok(flag.then_some(true))
}

/// Evaluates `mapply(FUN, ..., MoreArgs = NULL, SIMPLIFY = TRUE, USE.NAMES = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// [`RVal`] from [`eval_mapply_core`].
///
/// # Errors
/// Propagates missing `FUN`, non-list `MoreArgs`, or callback errors.
fn eval_mapply_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let mut fun_opt: Option<RVal> = None;
    let mut more_opt: Option<RVal> = None;
    let mut simplify_opt: Option<RVal> = None;
    let mut use_names_opt: Option<RVal> = None;
    let mut dots_args: Vec<(Option<String>, RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("FUN") => fun_opt = Some(val),
            Some("MoreArgs") => more_opt = Some(val),
            Some("SIMPLIFY") => simplify_opt = Some(val),
            Some("USE.NAMES") => use_names_opt = Some(val),
            None if fun_opt.is_none() => fun_opt = Some(val),
            _ => dots_args.push((tag, val)),
        }
    }
    let fun_raw = fun_opt.ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;
    let simplify_mode = parse_simplify_flag(vm, simplify_opt.as_ref())?;
    let use_names = use_names_opt
        .as_ref()
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let more_args: Vec<(Option<String>, RVal)> = match more_opt {
        None | Some(RVal::Null) => Vec::new(),
        Some(RVal::List(lb)) => lb
            .elems
            .iter()
            .enumerate()
            .map(|(i, el)| {
                let tag = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty());
                (tag, el.clone())
            })
            .collect(),
        Some(_) => return Err(rt_err("'MoreArgs' must be a list or NULL").into()),
    };

    let req = MapplyExecReq {
        fun: &fun,
        dots_args: &dots_args,
        more_args: &more_args,
        simplify_mode,
        use_names,
        env_id,
    };
    eval_mapply_core(vm, &req, warns)
}

/// Prefix-matches `input` against `choices` (`match.arg`-style non-empty prefix resolution).
///
/// # Arguments
/// * `input` - Candidate string slice.
/// * `choices` - Allowed canonical option strings.
///
/// # Returns
/// `Some(choice)` when `input` is non-empty and prefixes an entry of `choices`, else `None`.
#[must_use]
pub(super) fn match_choice_prefix<'a>(input: &str, choices: &[&'a str]) -> Option<&'a str> {
    if input.is_empty() {
        return None;
    }
    choices.iter().copied().find(|c| c.starts_with(input))
}

/// Evaluates `eapply(env, FUN, ..., all.names = FALSE, USE.NAMES = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Named or unnamed `list` [`RVal`] containing `FUN(binding, ...)` across `env`.
///
/// # Errors
/// Propagates non-environment `env`, missing `FUN`, or callback evaluation errors.
fn eval_eapply_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult<RVal> {
    let mut env_opt: Option<RVal> = None;
    let mut fun_opt: Option<RVal> = None;
    let mut all_names_opt: Option<RVal> = None;
    let mut use_names_opt: Option<RVal> = None;
    let mut extra_args: Vec<(Option<String>, RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("env") => env_opt = Some(val),
            Some("FUN") => fun_opt = Some(val),
            Some("all.names") => all_names_opt = Some(val),
            Some("USE.NAMES") => use_names_opt = Some(val),
            None if env_opt.is_none() => env_opt = Some(val),
            None if fun_opt.is_none() => fun_opt = Some(val),
            _ => extra_args.push((tag, val)),
        }
    }
    let env_val = env_opt.ok_or_else(|| rt_err("argument \"env\" is missing, with no default"))?;
    let RVal::Env(eid) = env_val else {
        return Err(rt_err("argument must be an environment").into());
    };
    let fun_raw = fun_opt.ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;
    let all_names = all_names_opt
        .as_ref()
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let use_names = use_names_opt
        .as_ref()
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let env_idx = usize::try_from(eid).unwrap_or(usize::MAX);
    let keys: Vec<String> = vm.envs.get(env_idx).map_or_default(|slot| {
        slot.bindings
            .iter()
            .filter(|(k, vs)| {
                *k != "..." && !matches!(vs, VarSlot::Missing) && (all_names || !k.starts_with('.'))
            })
            .map(|(k, _)| k.clone())
            .collect()
    });

    let mut out_elems = Vec::with_capacity(keys.len());
    let mut out_names = Vec::with_capacity(keys.len());
    for key in keys {
        let bound_val = vm.lookup_var(eid, &key, false)?;
        let res = if extra_args.is_empty() {
            vm.invoke_higher_order_positional(&fun, vec![bound_val], env_id)?
        } else {
            let mut call_args = Vec::with_capacity(extra_args.len().saturating_add(1));
            call_args.push((None, bound_val));
            call_args.extend(extra_args.iter().cloned());
            vm.invoke_evaluated_callable(fun.clone(), call_args, env_id)?
                .value
        };
        out_elems.push(res);
        out_names.push(Some(key));
    }
    Ok(RVal::list_with_names(
        out_elems,
        use_names.then_some(out_names),
    ))
}

/// Returns `true` when leaf [`RVal`] matches `classes` in `rapply(..., classes = ...)`.
///
/// # Arguments
/// * `val` - Non-list leaf [`RVal`].
/// * `classes` - Target class names (`"ANY"` matches all leaves).
///
/// # Returns
/// `true` when `val` inherits any class in `classes`.
#[must_use]
fn rval_matches_rapply_classes(val: &RVal, classes: &[String]) -> bool {
    if classes.iter().any(|c| c == "ANY") {
        return true;
    }
    if let Some(explicit) = val.attrs().and_then(|a| a.class.as_ref()) {
        return explicit
            .iter()
            .any(|ec| classes.iter().any(|want| want == ec));
    }
    if let Some(d) = val.attrs().and_then(|a| a.dim.as_ref()) {
        let shape_cls = if d.len() == 2 {
            &["matrix", "array"][..]
        } else {
            &["array"][..]
        };
        if shape_cls
            .iter()
            .any(|sc| classes.iter().any(|want| want == sc))
        {
            return true;
        }
    }
    let implicit: &[&str] = match val.typeof_str() {
        "integer" => &["integer", "numeric"],
        "double" => &["numeric", "double"],
        "logical" => &["logical"],
        "character" => &["character"],
        "complex" => &["complex"],
        "raw" => &["raw"],
        "closure" | "builtin" => &["function"],
        "environment" => &["environment"],
        "NULL" => &["NULL"],
        _ => &["language"],
    };
    implicit
        .iter()
        .any(|ic| classes.iter().any(|want| want == ic))
}

/// Recursively transforms a `list` tree for `rapply`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `node` - Current [`RVal`].
/// * `ctx` - [`RapplyWalkCtx`] traversal parameters.
///
/// # Returns
/// Transformed [`RVal`].
///
/// # Errors
/// Propagates callback evaluation errors.
fn rapply_walk(vm: &mut Vm, node: &RVal, ctx: &RapplyWalkCtx<'_>) -> FlowResult<RVal> {
    if let RVal::List(lb) = node
        && !node.is_object()
        && !lb.is_expr_vec
    {
        let mut children = Vec::with_capacity(lb.elems.len());
        for child in &lb.elems {
            children.push(rapply_walk(vm, child, ctx)?);
        }
        let attrs = if ctx.replace_mode {
            lb.attrs.clone()
        } else {
            RAttrs {
                names: lb.attrs.names.clone(),
                ..RAttrs::default()
            }
        };
        return Ok(RVal::List(Rc::new(ListBox {
            elems: children,
            is_pairlist: false,
            is_expr_vec: false,
            attrs,
        })));
    }

    if rval_matches_rapply_classes(node, ctx.classes) {
        if ctx.extra_args.is_empty() {
            vm.invoke_higher_order_positional(ctx.fun, vec![node.clone()], ctx.env_id)
        } else {
            let mut call_args = Vec::with_capacity(ctx.extra_args.len().saturating_add(1));
            call_args.push((None, node.clone()));
            call_args.extend(ctx.extra_args.iter().cloned());
            Ok(vm
                .invoke_evaluated_callable(ctx.fun.clone(), call_args, ctx.env_id)?
                .value)
        }
    } else if ctx.replace_mode {
        Ok(node.clone())
    } else {
        Ok(ctx.deflt.clone())
    }
}

/// Evaluates `rapply(object, f, classes = "ANY", deflt = NULL, how = c("unlist", "replace", "list"), ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Unlisted vector, replaced `list`, or structured `list` [`RVal`].
///
/// # Errors
/// Propagates non-list `object`, invalid `how`, or callback evaluation errors.
fn eval_rapply_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult<RVal> {
    let mut obj_opt: Option<RVal> = None;
    let mut fun_opt: Option<RVal> = None;
    let mut classes_opt: Option<RVal> = None;
    let mut deflt_opt: Option<RVal> = None;
    let mut how_opt: Option<RVal> = None;
    let mut extra_args: Vec<(Option<String>, RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("object") => obj_opt = Some(val),
            Some("f") => fun_opt = Some(val),
            Some("classes") => classes_opt = Some(val),
            Some("deflt") => deflt_opt = Some(val),
            Some("how") => how_opt = Some(val),
            None if obj_opt.is_none() => obj_opt = Some(val),
            None if fun_opt.is_none() => fun_opt = Some(val),
            _ => extra_args.push((tag, val)),
        }
    }

    let obj = obj_opt.ok_or_else(|| rt_err("argument \"object\" is missing, with no default"))?;
    if !matches!(obj, RVal::List(_)) {
        return Err(rt_err("'object' must be a list").into());
    }
    let fun_raw = fun_opt.ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;
    let classes: Vec<String> = match classes_opt {
        None => vec!["ANY".to_owned()],
        Some(cv) => to_chr_vec(&cv)?.into_iter().flatten().collect(),
    };
    let deflt = deflt_opt.unwrap_or(RVal::Null);
    let how_raw = match how_opt {
        None => "unlist".to_owned(),
        Some(hv) => to_chr_vec(&hv)?
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default(),
    };
    let Some(how) = match_choice_prefix(&how_raw, &["unlist", "replace", "list"]) else {
        return Err(rt_err("'arg' should be one of \"unlist\", \"replace\", \"list\"").into());
    };

    let ctx = RapplyWalkCtx {
        fun: &fun,
        classes: &classes,
        deflt: &deflt,
        replace_mode: how == "replace",
        extra_args: &extra_args,
        env_id,
    };
    let tree = rapply_walk(vm, &obj, &ctx)?;
    if how == "unlist" {
        Ok(vm
            .call_builtin(
                "unlist",
                vec![
                    (Some("x".to_owned()), tree),
                    (Some("recursive".to_owned()), RVal::scalar_bool(true)),
                    (Some("use.names".to_owned()), RVal::scalar_bool(true)),
                ],
                env_id,
            )?
            .value)
    } else {
        Ok(tree)
    }
}

/// Evaluates `Position(f, x, right = FALSE, nomatch = NA_integer_)` (`is_find = false`) and
/// `Find(f, x, right = FALSE, nomatch = NULL)` (`is_find = true`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `is_find` - `true` for `Find`, `false` for `Position`.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Matching element (`Find`) or 1-based position (`Position`), else `nomatch`.
///
/// # Errors
/// Propagates missing `f`, non-scalar logical predicate results, or callback errors.
fn eval_find_or_position(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    is_find: bool,
    env_id: u32,
) -> FlowResult<RVal> {
    let fun_raw = Vm::arg_by_tag_or_pos(args, "f", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;
    let x = Vm::arg_by_tag_or_pos(args, "x", 1).unwrap_or(&RVal::Null);
    let right = Vm::arg_by_tag_or_pos(args, "right", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let default_nomatch = if is_find {
        RVal::Null
    } else {
        RVal::scalar_int(RInteger::NA)
    };
    let nomatch = Vm::arg_by_tag_or_pos(args, "nomatch", 3)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .cloned()
        .unwrap_or(default_nomatch);

    let elems = to_list_elems(x)?;
    let n = elems.len();
    let indices: Vec<usize> = if right {
        (0..n).rev().collect()
    } else {
        (0..n).collect()
    };

    for idx in indices {
        let el = elems.get(idx).cloned().unwrap_or(RVal::Null);
        let pred = vm.invoke_higher_order_positional(&fun, vec![el.clone()], env_id)?;
        let lgls = to_lgl_vec(&pred)?;
        let [only] = lgls.as_slice() else {
            return Err(rt_err("predicate must return a logical value of length 1").into());
        };
        if *only == RLogical::True {
            if is_find {
                return Ok(el);
            }
            let pos1 = i32::try_from(idx.saturating_add(1)).unwrap_or(1);
            return Ok(RVal::scalar_int(RInteger::from_raw_abi(pos1)));
        }
    }
    Ok(nomatch)
}

/// Evaluates `Negate(f)` returning a closure `function(...) !f(...)` capturing `f`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Negated predicate [`RVal::Closure`].
///
/// # Errors
/// Propagates missing or non-function `f` errors.
fn eval_negate_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let f_raw = Vm::arg_by_tag_or_pos(args, "f", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let fun = vm.resolve_fun_arg(f_raw, env_id)?;
    let neg_env = vm.alloc_env(Some(Vm::BASE_ENV));
    vm.set_var(neg_env, ".rook_neg_f".to_owned(), fun);

    let cid = vm.next_id;
    vm.next_id = vm.next_id.saturating_add(1);
    let params = vec![FormalSpec {
        name: "...".to_owned(),
        default_expr: None,
        is_dots: true,
    }];
    let inner_call = RVal::make_call(
        RVal::Symbol(".rook_neg_f".to_owned()),
        vec![(None, RVal::Symbol("...".to_owned()))],
    );
    let body = RVal::make_call(RVal::Symbol("!".to_owned()), vec![(None, inner_call)]);
    let cl = ClosureVal::new(cid, params, body, neg_env, vm.base_guard_epoch);
    Ok(RVal::Closure(Rc::new(cl)))
}

/// Evaluates `Vectorize(FUN, vectorize.args = arg.names, SIMPLIFY = TRUE, USE.NAMES = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Vectorized wrapper [`RVal::Closure`].
///
/// # Errors
/// Propagates missing `FUN`, `"..."` in `vectorize.args`, or unknown formal parameter errors.
fn eval_vectorize_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let fun_raw = Vm::arg_by_tag_or_pos(args, "FUN", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;

    let (wrapper_params, default_vec_names, allowed_names) = if let RVal::Closure(cl) = &fun {
        let non_dots: Vec<String> = cl
            .params
            .iter()
            .filter(|p| !p.is_dots)
            .map(|p| p.name.clone())
            .collect();
        (cl.params.clone(), non_dots.clone(), Some(non_dots))
    } else {
        let dots_only = vec![FormalSpec {
            name: "...".to_owned(),
            default_expr: None,
            is_dots: true,
        }];
        (dots_only, Vec::new(), None)
    };

    let vec_args: Vec<String> = if let Some(va_val) =
        Vm::arg_by_tag_or_pos(args, "vectorize.args", 1).filter(|v| !matches!(v, RVal::MissingArg))
    {
        to_chr_vec(va_val)?.into_iter().flatten().collect()
    } else {
        default_vec_names
    };

    if vec_args.iter().any(|s| s == "...") {
        return Err(rt_err("'...' cannot be vectorized").into());
    }
    if let Some(ref allowed) = allowed_names
        && (vec_args.is_empty() || vec_args.iter().any(|va| !allowed.contains(va)))
    {
        return Err(
            rt_err("must specify formal argument names of 'FUN' in 'vectorize.args'").into(),
        );
    }

    let simplify_mode = parse_simplify_flag(vm, Vm::arg_by_tag_or_pos(args, "SIMPLIFY", 2))?;
    let use_names = Vm::arg_by_tag_or_pos(args, "USE.NAMES", 3)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let vec_env = vm.alloc_env(Some(Vm::BASE_ENV));
    vm.set_var(vec_env, ".rook_v_fun".to_owned(), fun);
    vm.set_var(
        vec_env,
        ".rook_v_args".to_owned(),
        RVal::chr_vec(vec_args.into_iter().map(Some).collect()),
    );
    vm.set_var(
        vec_env,
        ".rook_v_simplify".to_owned(),
        RVal::scalar_bool(simplify_mode.is_some()),
    );
    vm.set_var(
        vec_env,
        ".rook_v_usenames".to_owned(),
        RVal::scalar_bool(use_names),
    );

    let cid = vm.next_id;
    vm.next_id = vm.next_id.saturating_add(1);
    let body = RVal::make_call(RVal::Symbol(".rook_vectorize_exec".to_owned()), Vec::new());
    let cl = ClosureVal::new(cid, wrapper_params, body, vec_env, vm.base_guard_epoch);
    Ok(RVal::Closure(Rc::new(cl)))
}

/// Executes the active `Vectorize(...)`-generated closure frame via [`eval_mapply_core`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `frame_env` - Active call frame environment of the `Vectorize` wrapper closure.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Vectorized [`RVal`].
///
/// # Errors
/// Propagates argument forcing or callback evaluation errors.
fn eval_vectorize_exec_internal(
    vm: &mut Vm,
    frame_env: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let fun = vm.lookup_var(frame_env, ".rook_v_fun", true)?;
    let vec_args_rval = vm
        .lookup_var(frame_env, ".rook_v_args", false)
        .unwrap_or(RVal::Null);
    let vec_names: Vec<String> = to_chr_vec(&vec_args_rval)
        .unwrap_or_default()
        .into_iter()
        .flatten()
        .collect();
    let simplify_on = vm
        .lookup_var(frame_env, ".rook_v_simplify", false)
        .ok()
        .and_then(|v| vm.eval_scalar_cond(&v).ok())
        .unwrap_or(true);
    let use_names = vm
        .lookup_var(frame_env, ".rook_v_usenames", false)
        .ok()
        .and_then(|v| vm.eval_scalar_cond(&v).ok())
        .unwrap_or(true);

    let frame_idx = usize::try_from(frame_env).unwrap_or(usize::MAX);
    let formal_keys: Vec<(String, bool)> = vm.envs.get(frame_idx).map_or_default(|slot| {
        slot.bindings
            .iter()
            .filter_map(|(k, vs)| match vs {
                VarSlot::Missing | VarSlot::Dots(_) => None,
                VarSlot::Promise {
                    is_default: true, ..
                } if !vec_names.contains(k) => None,
                VarSlot::Eager(_) | VarSlot::Promise { .. } | VarSlot::ActiveBinding { .. } => {
                    Some((k.clone(), vec_names.contains(k)))
                }
            })
            .collect()
    });
    let has_dots = vm
        .envs
        .get(frame_idx)
        .is_some_and(|slot| slot.bindings.contains_key("..."));

    let mut dots_args: Vec<(Option<String>, RVal)> = Vec::new();
    let mut more_args: Vec<(Option<String>, RVal)> = Vec::new();
    for vname in &vec_names {
        if formal_keys.iter().any(|(k, _)| k == vname) {
            let val = vm.lookup_var(frame_env, vname, false)?;
            dots_args.push((Some(vname.clone()), val));
        }
    }
    for (k, is_vec) in formal_keys {
        if !is_vec {
            let val = vm.lookup_var(frame_env, &k, false)?;
            more_args.push((Some(k), val));
        }
    }
    if has_dots {
        let expanded = vm.expand_dots_values(frame_env)?;
        if vec_names.is_empty() {
            dots_args.extend(expanded);
        } else {
            more_args.extend(expanded);
        }
    }

    let req = MapplyExecReq {
        fun: &fun,
        dots_args: &dots_args,
        more_args: &more_args,
        simplify_mode: simplify_on.then_some(true),
        use_names,
        env_id: frame_env,
    };
    eval_mapply_core(vm, &req, warns)
}
