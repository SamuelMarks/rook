// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Functional, set, bitwise, and session metadata builtins.
//!
//! Implements:
//! - Functional combinators: `mapply`, `simplify2array`, `match.fun`, `eapply`, `rapply`,
//!   `Find`, `Position`, `Negate`, `Vectorize`.
//! - Set & vector operations: `union`, `intersect`, `setdiff`, `setequal`, `is.element`,
//!   `append`, `replace`, `rle`, `print.rle`, `inverse.rle`, `diff` (`diff.default`,
//!   `diff.Date`, `diff.POSIXt`), `scale`, `expand.grid`, `combn`, `max.col`, `row`,
//!   `col`, `slice.index`.
//! - Bitwise 32-bit integer intrinsics: `bitwNot`, `bitwAnd`, `bitwOr`, `bitwXor`,
//!   `bitwShiftL`, `bitwShiftR`.
//! - Session options & R 4.6 metadata: `options`, `getOption`, `.Platform`, `R.version`,
//!   `R.version.string`, `R.Version`, `capabilities`, `extSoftVersion`.

use crate::arrays::rval_to_dense;
use crate::coerce::{combine_c, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_list_elems};
use crate::dataframe::{RowCount, RowNamesStorage, build_data_frame_rval};
use crate::format::format_rval_for_print;
use crate::subset::{apply_subassign_single, eval_subset_single};
use crate::temporal::{build_difftime_rval, eval_as_posix, has_s3_class};
use crate::value::{
    AtomicStorage, ClosureVal, EvalOutput, FlowResult, FormalSpec, ListBox, RAttrs, RVal, VecBox,
    rt_err,
};
use crate::vm::{S3ActiveContext, VarSlot, Vm};
use core::fmt::Write as _;
use rook_core::{RComplex, RDouble, RInteger, RLanguageVersion, RLogical, TimeUnit};
use rook_error::RookResult;
use std::collections::BTreeMap;
use std::rc::Rc;

// ============================================================================
// Section 1: `simplify2array` & Functional Combinators
// ============================================================================

/// Simplifies a `list` of uniform-length atomic elements into a vector, matrix, or array.
///
/// Matches R 4.6 `simplify2array(x, higher = TRUE)`.
///
/// # Arguments
/// * `list_val` - Input `list` [`RVal`].
/// * `higher` - If `true`, promotes uniform sub-arrays `[d1, ..., dk]` into `[d1, ..., dk, n]`.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Simplified atomic vector/matrix/array [`RVal`], or `list_val` unchanged when heterogeneous.
///
/// # Errors
/// Propagates `combine_c` materialization errors.
pub fn simplify_list_to_array(
    list_val: &RVal,
    higher: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let RVal::List(lb) = list_val else {
        return Ok(list_val.clone());
    };
    let Some(first) = lb.elems.first() else {
        return Ok(list_val.clone());
    };
    let is_simplifiable = |v: &RVal| -> bool {
        matches!(v, RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::AltRep(_)) && !v.is_object()
    };
    if !lb.elems.iter().all(is_simplifiable) {
        return Ok(list_val.clone());
    }
    let common_len = usize::try_from(first.r_len_u64()).unwrap_or(0);
    if common_len == 0
        || lb
            .elems
            .iter()
            .any(|e| usize::try_from(e.r_len_u64()).unwrap_or(0) != common_len)
    {
        return Ok(list_val.clone());
    }

    let outer_names = lb.attrs.names.clone();
    let n = lb.elems.len();

    if common_len == 1 {
        let pairs: Vec<(Option<String>, RVal)> = lb
            .elems
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let mut stripped = v.clone();
                let mut dummy = 0_u64;
                let _ = stripped.attrs_mut(&mut dummy).map(|at| {
                    at.names = None;
                    at.dim = None;
                    at.dimnames = None;
                });
                let tag = outer_names
                    .as_ref()
                    .and_then(|nms| nms.get(i))
                    .cloned()
                    .flatten();
                (tag, stripped)
            })
            .collect();
        return combine_c(&pairs, warns);
    }

    let higher_subdim = first.attrs().and_then(|a| a.dim.clone()).filter(|fd| {
        higher
            && fd.len() >= 2
            && lb
                .elems
                .iter()
                .all(|e| e.attrs().and_then(|a| a.dim.as_ref()) == Some(fd))
    });

    let pairs: Vec<(Option<String>, RVal)> = lb
        .elems
        .iter()
        .map(|v| {
            let mut stripped = v.clone();
            let mut dummy = 0_u64;
            let _ = stripped.attrs_mut(&mut dummy).map(|at| {
                at.names = None;
                at.dim = None;
                at.dimnames = None;
            });
            (None, stripped)
        })
        .collect();
    let mut flat = combine_c(&pairs, warns)?;
    let mut dummy = 0_u64;

    if let Some(mut sub_d) = higher_subdim {
        sub_d.push(n);
        let mut dn = first
            .attrs()
            .and_then(|a| a.dimnames.clone())
            .unwrap_or_else(|| vec![None; sub_d.len().saturating_sub(1)]);
        dn.push(outer_names);
        let clean_dn = dn.iter().any(Option::is_some).then_some(dn);
        let _ = flat.attrs_mut(&mut dummy).map(|at| {
            at.dim = Some(sub_d);
            at.dimnames = clean_dn;
        });
        return Ok(flat);
    }

    let row_names = first.attrs().and_then(|a| a.names.clone());
    let clean_dn =
        (row_names.is_some() || outer_names.is_some()).then(|| vec![row_names, outer_names]);
    let _ = flat.attrs_mut(&mut dummy).map(|at| {
        at.dim = Some(vec![common_len, n]);
        at.dimnames = clean_dn;
    });
    Ok(flat)
}

/// Core execution engine for `mapply(FUN, ..., MoreArgs = NULL, SIMPLIFY = TRUE, USE.NAMES = TRUE)`
/// and `Vectorize(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fun` - Prepared callable [`RVal`].
/// * `dots_args` - `(optional_tag, vector_rval)` arguments to vectorize/recycle over.
/// * `more_args` - `(optional_tag, scalar_or_fixed_rval)` extra arguments appended to every call.
/// * `simplify_mode` - `None` for `SIMPLIFY = FALSE`, `Some(false)` for `SIMPLIFY = TRUE` (2-D/vector), `Some(true)` for `SIMPLIFY = "array"` or `TRUE` higher-rank.
/// * `use_names` - Whether to derive output names from the first `dots_args` entry.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Resulting `list`, vector, matrix, or array [`RVal`].
///
/// # Errors
/// Propagates element coercion or callback evaluation errors.
#[allow(clippy::too_many_arguments)]
fn eval_mapply_core(
    vm: &mut Vm,
    fun: &RVal,
    dots_args: &[(Option<String>, RVal)],
    more_args: &[(Option<String>, RVal)],
    simplify_mode: Option<bool>,
    use_names: bool,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    if dots_args.is_empty() {
        return Ok(RVal::list_with_names(Vec::new(), None));
    }
    let first_val = dots_args.first().map_or(&RVal::Null, |(_, v)| v);
    let mut cols: Vec<(Option<String>, Vec<RVal>)> = Vec::with_capacity(dots_args.len());
    for (tag, val) in dots_args {
        let elems = to_list_elems(val)?;
        if elems.is_empty() {
            let empty_nms = if use_names && first_val.typeof_str() == "character" {
                Some(Vec::new())
            } else {
                first_val
                    .attrs()
                    .and_then(|a| a.names.as_ref())
                    .map(|_| Vec::new())
                    .filter(|_| use_names)
            };
            return Ok(RVal::list_with_names(Vec::new(), empty_nms));
        }
        cols.push((tag.clone(), elems));
    }

    let max_n = cols.iter().map(|(_, c)| c.len()).max().unwrap_or(0);
    let all_untagged = more_args.is_empty()
        && cols
            .iter()
            .all(|(t, _)| t.as_deref().is_none_or(str::is_empty));

    let mut out_elems = Vec::with_capacity(max_n);
    for idx in 0..max_n {
        if all_untagged {
            let mut pos_args = Vec::with_capacity(cols.len());
            for (_, col) in &cols {
                let pos = idx.checked_rem(col.len()).unwrap_or(0);
                pos_args.push(col.get(pos).cloned().unwrap_or(RVal::Null));
            }
            out_elems.push(vm.invoke_higher_order_positional(fun, pos_args, env_id)?);
        } else {
            let mut call_args = Vec::with_capacity(cols.len().saturating_add(more_args.len()));
            for (tag, col) in &cols {
                let pos = idx.checked_rem(col.len()).unwrap_or(0);
                call_args.push((tag.clone(), col.get(pos).cloned().unwrap_or(RVal::Null)));
            }
            call_args.extend(more_args.iter().cloned());
            out_elems.push(
                vm.invoke_evaluated_callable(fun.clone(), call_args, env_id)?
                    .value,
            );
        }
    }

    let out_names = if use_names {
        let explicit_nms = first_val
            .attrs()
            .and_then(|a| a.names.clone())
            .filter(|n| n.len() == max_n);
        let chr_nms = (explicit_nms.is_none()
            && first_val.typeof_str() == "character"
            && usize::try_from(first_val.r_len_u64()).unwrap_or(0) == max_n)
            .then(|| to_chr_vec(first_val).unwrap_or_default());
        explicit_nms.or(chr_nms)
    } else {
        None
    };

    let raw_list = RVal::list_with_names(out_elems, out_names);
    let Some(higher) = simplify_mode else {
        return Ok(raw_list);
    };
    Ok(simplify_list_to_array(&raw_list, higher, warns)?)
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

    eval_mapply_core(
        vm,
        &fun,
        &dots_args,
        &more_args,
        simplify_mode,
        use_names,
        env_id,
        warns,
    )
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
fn match_choice_prefix<'a>(input: &str, choices: &[&'a str]) -> Option<&'a str> {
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
    let has_dim = val.attrs().and_then(|a| a.dim.as_ref());
    if let Some(d) = has_dim {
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
/// * `node` - Current [`RVal`] (`List` nodes without S3 object class are descended recursively).
/// * `fun` - Prepared callback [`RVal`].
/// * `classes` - Allowed leaf class names.
/// * `deflt` - Replacement value for unmatched leaves in `"list"` / `"unlist"` modes.
/// * `replace_mode` - `true` when `how == "replace"`.
/// * `extra_args` - Forwarded `...` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Transformed [`RVal`].
///
/// # Errors
/// Propagates callback errors.
#[allow(clippy::too_many_arguments)]
fn rapply_walk(
    vm: &mut Vm,
    node: &RVal,
    fun: &RVal,
    classes: &[String],
    deflt: &RVal,
    replace_mode: bool,
    extra_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    if let RVal::List(lb) = node
        && !node.is_object()
        && !lb.is_expr_vec
    {
        let mut children = Vec::with_capacity(lb.elems.len());
        for child in &lb.elems {
            children.push(rapply_walk(
                vm,
                child,
                fun,
                classes,
                deflt,
                replace_mode,
                extra_args,
                env_id,
            )?);
        }
        let attrs = if replace_mode {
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

    if rval_matches_rapply_classes(node, classes) {
        if extra_args.is_empty() {
            vm.invoke_higher_order_positional(fun, vec![node.clone()], env_id)
        } else {
            let mut call_args = Vec::with_capacity(extra_args.len().saturating_add(1));
            call_args.push((None, node.clone()));
            call_args.extend(extra_args.iter().cloned());
            Ok(vm
                .invoke_evaluated_callable(fun.clone(), call_args, env_id)?
                .value)
        }
    } else if replace_mode {
        Ok(node.clone())
    } else {
        Ok(deflt.clone())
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

    let tree = rapply_walk(
        vm,
        &obj,
        &fun,
        &classes,
        &deflt,
        how == "replace",
        &extra_args,
        env_id,
    )?;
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

    let (wrapper_params, default_vec_names, allowed_names): (
        Vec<FormalSpec>,
        Vec<String>,
        Option<Vec<String>>,
    ) = if let RVal::Closure(cl) = &fun {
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
    let simplify_mode = simplify_on.then_some(true);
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

    // Preserve the exact order of `vec_names` for `dots_args` so `USE.NAMES` uses the first vectorized argument!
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

    eval_mapply_core(
        vm,
        &fun,
        &dots_args,
        &more_args,
        simplify_mode,
        use_names,
        frame_env,
        warns,
    )
}

// ============================================================================
// Section 2a: Set Operations, `append`, `replace`, `rle`/`inverse.rle`, & `diff`
// ============================================================================

/// Strips `dim`, `dimnames`, and `names` from `v` (`as.vector`-style preparation for R set operations).
///
/// # Arguments
/// * `v` - Input [`RVal`].
///
/// # Returns
/// Unattributed 1-D vector/list [`RVal`].
#[must_use]
fn strip_for_set_op(v: &RVal) -> RVal {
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
        _ => {
            // `setequal(x, y)`
            let xy = vm
                .call_builtin_ext("%in%", vec![(None, x), (None, y.clone())], env_id)?
                .value;
            let all_xy = to_lgl_vec(&xy)
                .unwrap_or_default()
                .into_iter()
                .all(|l| l == RLogical::True);
            if !all_xy {
                return Ok(RVal::scalar_bool(false));
            }
            let yx = vm
                .call_builtin_ext(
                    "%in%",
                    vec![(None, y), (None, strip_for_set_op(x_raw))],
                    env_id,
                )
                .map_or(RVal::Null, |o| o.value);
            let all_yx = to_lgl_vec(&yx)
                .unwrap_or_default()
                .into_iter()
                .all(|l| l == RLogical::True);
            Ok(RVal::scalar_bool(all_yx))
        }
    }
}

/// Evaluates `append(x, values, after = length(x))` and `replace(x, list, values)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"append"` or `"replace"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Spliced or updated vector/list [`RVal`].
///
/// # Errors
/// Propagates missing argument, subassignment, or coercion errors.
fn eval_append_or_replace(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if name == "replace" {
        let x = Vm::arg_by_tag_or_pos(args, "x", 0)
            .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
        let idx = Vm::arg_by_tag_or_pos(args, "list", 1)
            .ok_or_else(|| rt_err("argument \"list\" is missing, with no default"))?;
        let values = Vm::arg_by_tag_or_pos(args, "values", 2)
            .ok_or_else(|| rt_err("argument \"values\" is missing, with no default"))?;
        let mut out = x.clone();
        apply_subassign_single(
            &mut out,
            core::slice::from_ref(idx),
            values,
            &mut vm.cow_copies,
            warns,
        )?;
        return Ok(out);
    }

    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let values = Vm::arg_by_tag_or_pos(args, "values", 1)
        .ok_or_else(|| rt_err("argument \"values\" is missing, with no default"))?;
    let x_len = x.r_len_u64();
    if x_len > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN {
        return Err(rt_err(
            "long vectors are not supported yet: sequence too large to materialize",
        ));
    }
    let n = usize::try_from(x_len).unwrap_or(0);
    let after_i32 = if let Some(av) =
        Vm::arg_by_tag_or_pos(args, "after", 2).filter(|v| !matches!(v, RVal::MissingArg))
    {
        to_int_vec(av, warns)?
            .first()
            .and_then(|i| i.to_finite_i32())
            .ok_or_else(|| rt_err("invalid 'after' argument"))?
    } else {
        i32::try_from(n).unwrap_or(i32::MAX)
    };

    if after_i32 <= 0 {
        combine_c(&[(None, values.clone()), (None, x.clone())], warns)
    } else {
        let after_u = usize::try_from(after_i32).unwrap_or(0);
        if after_u >= n {
            combine_c(&[(None, x.clone()), (None, values.clone())], warns)
        } else {
            let head_idx: Vec<RInteger> = (1..=after_u)
                .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
                .collect();
            let tail_idx: Vec<RInteger> = (after_u.saturating_add(1)..=n)
                .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
                .collect();
            let head = eval_subset_single(x, &[RVal::int_vec(head_idx)], false, warns)
                .unwrap_or(RVal::Null);
            let tail = eval_subset_single(x, &[RVal::int_vec(tail_idx)], false, warns)
                .unwrap_or(RVal::Null);
            combine_c(&[(None, head), (None, values.clone()), (None, tail)], warns)
        }
    }
}

/// Returns `true` when elements `lhs_idx` and `rhs_idx` of `storage` belong to the same `rle` run
/// (note R 4.6 semantics: `NA` is NEVER equal to `NA` in `rle`, so each `NA`/`NaN` forms its own length-1 run!).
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
    let clean_box: Rc<VecBox> = match x {
        RVal::Atomic(vb) => Rc::new(VecBox::new(vb.storage.clone(), RAttrs::default())),
        RVal::CompactSeq(..) => {
            let st = if x.typeof_str() == "integer" {
                AtomicStorage::Integer(to_int_vec(x, warns)?)
            } else {
                AtomicStorage::Double(to_dbl_vec(x, warns)?)
            };
            Rc::new(VecBox::new(st, RAttrs::default()))
        }
        RVal::AltRep(ab) => Rc::new(VecBox::new(ab.materialize_storage()?, RAttrs::default())),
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
        | RVal::WeakRef(_) => return Err(rt_err("'x' must be a vector of an atomic type").into()),
    };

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

/// Subtracts two [`RInteger`] values (`hi - lo`) with R 32-bit overflow-to-`NA_integer_` warning semantics.
///
/// # Arguments
/// * `hi` - Minuend [`RInteger`].
/// * `lo` - Subtrahend [`RInteger`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Difference [`RInteger`] (`RInteger::NA` if either operand is `NA` or signed 32-bit overflow occurs).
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

/// Typed element buffer for `diff.default` over 1-D vectors and 2-D matrices.
enum DiffBuf {
    /// 32-bit integer (including promoted `logical`) buffer.
    Int(
        /// Backing 32-bit integer vector.
        Vec<RInteger>,
    ),
    /// 64-bit IEEE-754 double buffer.
    Dbl(
        /// Backing IEEE-754 double vector.
        Vec<RDouble>,
    ),
    /// Complex double-pair buffer.
    Cplx(
        /// Backing complex vector.
        Vec<RComplex>,
    ),
}

impl DiffBuf {
    /// Applies one `lag`-step forward difference pass across `nc` columns of `nr` rows each
    /// (`nc == 1, nr == len` for 1-D vectors).
    ///
    /// # Arguments
    /// * `nr` - Current row count (updated in place to `nr.saturating_sub(lag)` or `0`).
    /// * `nc` - Column count.
    /// * `lag` - Positive lag step (`>= 1`).
    /// * `warns` - Warning accumulator for integer subtraction overflow.
    fn step_columns(
        &mut self,
        nr: &mut usize,
        nc: usize,
        lag: usize,
        warns: &mut Vec<&'static str>,
    ) {
        if *nr <= lag {
            *nr = 0;
            match self {
                Self::Int(v) => v.clear(),
                Self::Dbl(v) => v.clear(),
                Self::Cplx(v) => v.clear(),
            }
            return;
        }
        let old_nr = *nr;
        let next_nr = old_nr.saturating_sub(lag);
        match self {
            Self::Int(cur) => {
                let mut nxt = Vec::with_capacity(next_nr.saturating_mul(nc));
                for c in 0..nc {
                    let off = c.saturating_mul(old_nr);
                    for r in 0..next_nr {
                        let hi = cur
                            .get(off.saturating_add(r).saturating_add(lag))
                            .copied()
                            .unwrap_or(RInteger::NA);
                        let lo = cur
                            .get(off.saturating_add(r))
                            .copied()
                            .unwrap_or(RInteger::NA);
                        nxt.push(sub_rinteger(hi, lo, warns));
                    }
                }
                *cur = nxt;
            }
            Self::Dbl(cur) => {
                let mut nxt = Vec::with_capacity(next_nr.saturating_mul(nc));
                for c in 0..nc {
                    let off = c.saturating_mul(old_nr);
                    for r in 0..next_nr {
                        let hi = cur
                            .get(off.saturating_add(r).saturating_add(lag))
                            .copied()
                            .unwrap_or(RDouble::NA);
                        let lo = cur
                            .get(off.saturating_add(r))
                            .copied()
                            .unwrap_or(RDouble::NA);
                        nxt.push(hi.r_sub(lo));
                    }
                }
                *cur = nxt;
            }
            Self::Cplx(cur) => {
                let mut nxt = Vec::with_capacity(next_nr.saturating_mul(nc));
                for c in 0..nc {
                    let off = c.saturating_mul(old_nr);
                    for r in 0..next_nr {
                        let hi = cur
                            .get(off.saturating_add(r).saturating_add(lag))
                            .copied()
                            .unwrap_or(RComplex::NA);
                        let lo = cur
                            .get(off.saturating_add(r))
                            .copied()
                            .unwrap_or(RComplex::NA);
                        nxt.push(hi.r_sub(lo));
                    }
                }
                *cur = nxt;
            }
        }
        *nr = next_nr;
    }

    /// Converts [`DiffBuf`] into an [`RVal`] with the supplied [`RAttrs`].
    ///
    /// # Arguments
    /// * `attrs` - Output attributes (`RAttrs::default()` for 1-D vectors, `dim`/`dimnames` for 2-D matrices).
    ///
    /// # Returns
    /// Atomic [`RVal`].
    #[must_use]
    fn into_rval(self, attrs: RAttrs) -> RVal {
        let storage = match self {
            Self::Int(v) => AtomicStorage::Integer(v),
            Self::Dbl(v) => AtomicStorage::Double(v),
            Self::Cplx(v) => AtomicStorage::Complex(v),
        };
        RVal::Atomic(Rc::new(VecBox::new(storage, attrs)))
    }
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
#[allow(clippy::too_many_lines)]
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
    let lag = Vm::arg_by_tag_or_pos(&args, "lag", 1)
        .map(|v| to_int_vec(v, warns))
        .transpose()?
        .map_or(Some(1_usize), |iv| {
            iv.first()
                .filter(|_| iv.len() == 1)
                .and_then(|i| i.to_finite_i32())
                .filter(|&n| n >= 1)
                .and_then(|n| usize::try_from(n).ok())
        })
        .ok_or_else(|| rt_err("'lag' and 'differences' must be integers >= 1"))?;
    let differences = Vm::arg_by_tag_or_pos(&args, "differences", 2)
        .map(|v| to_int_vec(v, warns))
        .transpose()?
        .map_or(Some(1_usize), |iv| {
            iv.first()
                .filter(|_| iv.len() == 1)
                .and_then(|i| i.to_finite_i32())
                .filter(|&n| n >= 1)
                .and_then(|n| usize::try_from(n).ok())
        })
        .ok_or_else(|| rt_err("'lag' and 'differences' must be integers >= 1"))?;

    let is_date = name == "diff.Date" || has_s3_class(x, "Date");
    let is_posix = name == "diff.POSIXt" || has_s3_class(x, "POSIXt");

    if is_date || is_posix {
        let mut cur: Vec<RDouble> = if is_posix {
            let ct = eval_as_posix(vm, &[(None, x.clone())], false)?;
            to_dbl_vec(&ct, warns).unwrap_or_default()
        } else {
            to_dbl_vec(x, warns)?
        };
        for _ in 0..differences {
            if cur.len() <= lag {
                cur.clear();
                break;
            }
            let next_len = cur.len().saturating_sub(lag);
            let mut nxt = Vec::with_capacity(next_len);
            for i in 0..next_len {
                let hi = cur
                    .get(i.saturating_add(lag))
                    .copied()
                    .unwrap_or(RDouble::NA);
                let lo = cur.get(i).copied().unwrap_or(RDouble::NA);
                nxt.push(hi.r_sub(lo));
            }
            cur = nxt;
        }
        let unit = if is_date {
            TimeUnit::Days
        } else {
            TimeUnit::Secs
        };
        return Ok(EvalOutput::vis(build_difftime_rval(cur, unit, None)));
    }

    let mut buf = if let RVal::Atomic(vb) = x
        && let AtomicStorage::Complex(cv) = &vb.storage
    {
        DiffBuf::Cplx(cv.clone())
    } else if matches!(x.typeof_str(), "integer" | "logical") {
        DiffBuf::Int(to_int_vec(x, warns)?)
    } else {
        DiffBuf::Dbl(to_dbl_vec(x, warns)?)
    };

    if let Some(dims) = x.attrs().and_then(|a| a.dim.clone())
        && dims.len() == 2
    {
        let mut nr = dims.first().copied().unwrap_or(0);
        let nc = dims.get(1).copied().unwrap_or(0);
        let col_names = x
            .attrs()
            .and_then(|a| a.dimnames.as_ref())
            .and_then(|dn| dn.get(1))
            .cloned()
            .flatten();
        for _ in 0..differences {
            buf.step_columns(&mut nr, nc, lag, warns);
            if nr == 0 {
                break;
            }
        }
        let dn = col_names.map(|cn| vec![None, Some(cn)]);
        return Ok(EvalOutput::vis(buf.into_rval(RAttrs {
            dim: Some(vec![nr, nc]),
            dimnames: dn,
            ..RAttrs::default()
        })));
    }

    let mut nr = match &buf {
        DiffBuf::Int(v) => v.len(),
        DiffBuf::Dbl(v) => v.len(),
        DiffBuf::Cplx(v) => v.len(),
    };
    for _ in 0..differences {
        buf.step_columns(&mut nr, 1, lag, warns);
        if nr == 0 {
            break;
        }
    }
    Ok(EvalOutput::vis(buf.into_rval(RAttrs::default())))
}

// ============================================================================
// Section 2b: `scale`, `expand.grid`, `combn`, `max.col`, `row`, `col`, `slice.index`
// ============================================================================

/// Evaluates `scale(x, center = TRUE, scale = TRUE)` on a numeric matrix or vector,
/// attaching `"scaled:center"` and/or `"scaled:scale"` attributes matching R 4.6.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Centered/scaled 2-D `double` matrix [`RVal`].
///
/// # Errors
/// Propagates non-numeric `x`, mismatched `center`/`scale` vector lengths, or coercion errors.
#[allow(clippy::too_many_lines)]
fn eval_scale_builtin(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let dense = rval_to_dense(x, warns)?;
    let nr = dense.rows;
    let nc = dense.cols;
    let orig_dn = x.attrs().and_then(|a| a.dimnames.clone());
    let col_names = orig_dn.as_ref().and_then(|dn| dn.get(1)).cloned().flatten();

    let mut data: Vec<RDouble> = dense.data.into_iter().map(RDouble::from_f64).collect();

    // 1. Centering (`center = TRUE`, `FALSE`, or numeric vector of length `nc`)
    let center_arg = Vm::arg_by_tag_or_pos(args, "center", 1);
    let center_vals: Option<Vec<RDouble>> = match center_arg {
        None => Some(compute_col_means(&data, nr, nc)),
        Some(cv) if cv.typeof_str() == "logical" => {
            if vm.eval_scalar_cond(cv)? {
                Some(compute_col_means(&data, nr, nc))
            } else {
                None
            }
        }
        Some(cv) => {
            let cvec = to_dbl_vec(cv, warns)?;
            if cvec.len() != nc {
                return Err(
                    rt_err("length of 'center' must equal the number of columns of 'x'").into(),
                );
            }
            Some(cvec)
        }
    };

    if let Some(ref cvec) = center_vals {
        for c in 0..nc {
            let cv = cvec.get(c).copied().unwrap_or(RDouble::NA);
            let off = c.saturating_mul(nr);
            for slot in data.get_mut(off..off.saturating_add(nr)).unwrap_or(&mut []) {
                *slot = slot.r_sub(cv);
            }
        }
    }

    // 2. Scaling (`scale = TRUE`, `FALSE`, or numeric vector of length `nc`)
    let scale_arg = Vm::arg_by_tag_or_pos(args, "scale", 2);
    let scale_vals: Option<Vec<RDouble>> = match scale_arg {
        None => Some(compute_col_rms_scale(&data, nr, nc)),
        Some(sv) if sv.typeof_str() == "logical" => {
            if vm.eval_scalar_cond(sv)? {
                Some(compute_col_rms_scale(&data, nr, nc))
            } else {
                None
            }
        }
        Some(sv) => {
            let svec = to_dbl_vec(sv, warns)?;
            if svec.len() != nc {
                return Err(
                    rt_err("length of 'scale' must equal the number of columns of 'x'").into(),
                );
            }
            Some(svec)
        }
    };

    if let Some(ref svec) = scale_vals {
        for c in 0..nc {
            let sv = svec.get(c).copied().unwrap_or(RDouble::NA);
            let off = c.saturating_mul(nr);
            for slot in data.get_mut(off..off.saturating_add(nr)).unwrap_or(&mut []) {
                *slot = slot.r_div(sv);
            }
        }
    }

    let mut custom = BTreeMap::new();
    if let Some(cvec) = center_vals {
        custom.insert(
            "scaled:center".to_owned(),
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(cvec),
                RAttrs {
                    names: col_names.clone(),
                    ..RAttrs::default()
                },
            ))),
        );
    }
    if let Some(svec) = scale_vals {
        custom.insert(
            "scaled:scale".to_owned(),
            RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Double(svec),
                RAttrs {
                    names: col_names,
                    ..RAttrs::default()
                },
            ))),
        );
    }

    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Double(data),
        RAttrs {
            dim: Some(vec![nr, nc]),
            dimnames: orig_dn,
            custom,
            ..RAttrs::default()
        },
    ))))
}

/// Computes column-wise arithmetic means ignoring `NA`/`NaN` (`NaN` when a column has 0 finite/non-`NA` entries).
///
/// # Arguments
/// * `data` - Column-major `nr * nc` [`RDouble`] slice.
/// * `nr` - Number of rows.
/// * `nc` - Number of columns.
///
/// # Returns
/// `Vec<RDouble>` of length `nc`.
#[must_use]
fn compute_col_means(data: &[RDouble], nr: usize, nc: usize) -> Vec<RDouble> {
    let mut means = Vec::with_capacity(nc);
    for c in 0..nc {
        let off = c.saturating_mul(nr);
        let mut sum = 0.0_f64;
        let mut cnt = 0_usize;
        for &d in data.get(off..off.saturating_add(nr)).unwrap_or(&[]) {
            if !d.is_na_or_nan() {
                sum += d.to_f64();
                cnt = cnt.saturating_add(1);
            }
        }
        if cnt == 0 {
            means.push(RDouble::NAN);
        } else {
            let cf = rook_rt::seq::i64_to_f64_approx(i64::try_from(cnt).unwrap_or(1));
            means.push(RDouble::from_f64(sum / cf));
        }
    }
    means
}

/// Computes R 4.6 `scale(..., scale = TRUE)` column root-mean-square denominators
/// `sqrt(sum(v^2) / max(1, count - 1))` across non-`NA` entries (`NA` when `count <= 1`).
///
/// # Arguments
/// * `data` - Column-major `nr * nc` [`RDouble`] slice (already centered if centering was requested).
/// * `nr` - Number of rows.
/// * `nc` - Number of columns.
///
/// # Returns
/// `Vec<RDouble>` of length `nc`.
#[must_use]
fn compute_col_rms_scale(data: &[RDouble], nr: usize, nc: usize) -> Vec<RDouble> {
    let mut scales = Vec::with_capacity(nc);
    for c in 0..nc {
        let off = c.saturating_mul(nr);
        let mut sq_sum = 0.0_f64;
        let mut cnt = 0_usize;
        for &d in data.get(off..off.saturating_add(nr)).unwrap_or(&[]) {
            if !d.is_na_or_nan() {
                let v = d.to_f64();
                sq_sum = v.mul_add(v, sq_sum);
                cnt = cnt.saturating_add(1);
            }
        }
        if cnt <= 1 {
            scales.push(RDouble::NA);
        } else {
            let df =
                rook_rt::seq::i64_to_f64_approx(i64::try_from(cnt.saturating_sub(1)).unwrap_or(1));
            scales.push(RDouble::from_f64((sq_sum / df).sqrt()));
        }
    }
    scales
}

/// Evaluates `expand.grid(..., KEEP.OUT.ATTRS = TRUE, stringsAsFactors = FALSE)` where the
/// first factor varies fastest (matching R 4.6).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Cartesian-product `data.frame` [`RVal`].
///
/// # Errors
/// Propagates overflow, invalid logical flag, or column expansion errors.
#[allow(clippy::too_many_lines)]
fn eval_expand_grid_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult<RVal> {
    let mut keep_out_attrs = true;
    let mut strings_as_factors = false;
    let mut raw_factors: Vec<(Option<String>, RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("KEEP.OUT.ATTRS") => keep_out_attrs = vm.eval_scalar_cond(&val)?,
            Some("stringsAsFactors") => strings_as_factors = vm.eval_scalar_cond(&val)?,
            _ => raw_factors.push((tag, val)),
        }
    }

    // If a single unnamed `list` argument was passed (`expand.grid(list(a = 1:2, b = 3:4))`), unpack its elements!
    let factors: Vec<(String, RVal)> = if let [(None, RVal::List(lb))] = raw_factors.as_slice()
        && !raw_factors.first().is_some_and(|(_, v)| v.is_object())
    {
        lb.elems
            .iter()
            .enumerate()
            .map(|(i, el)| {
                let nm = lb
                    .attrs
                    .names
                    .as_ref()
                    .and_then(|n| n.get(i))
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Var{}", i.saturating_add(1)));
                (nm, el.clone())
            })
            .collect()
    } else {
        raw_factors
            .into_iter()
            .enumerate()
            .map(|(i, (t, v))| {
                let nm = t
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Var{}", i.saturating_add(1)));
                (nm, v)
            })
            .collect()
    };

    if factors.is_empty() {
        return Ok(build_data_frame_rval(
            Vec::new(),
            Vec::new(),
            &RowNamesStorage::CompactAuto(RowCount::ZERO),
            None,
        ));
    }

    let lengths: Vec<usize> = factors
        .iter()
        .map(|(_, v)| usize::try_from(v.r_len_u64()).unwrap_or(0))
        .collect();
    let mut total_rows = 1_usize;
    for &len in &lengths {
        total_rows = match total_rows.checked_mul(len) {
            Some(prod)
                if u64::try_from(prod).unwrap_or(u64::MAX)
                    <= rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN =>
            {
                prod
            }
            _ => return Err(rt_err("too many elements specified in 'expand.grid'").into()),
        };
    }

    let mut out_cols = Vec::with_capacity(factors.len());
    let mut col_names = Vec::with_capacity(factors.len());
    let mut out_dim = Vec::with_capacity(factors.len());
    let mut out_dimnames_elems = Vec::with_capacity(factors.len());
    let mut inner_stride = 1_usize;

    for (idx, (nm, raw_col)) in factors.into_iter().enumerate() {
        let len_k = lengths.get(idx).copied().unwrap_or(0);
        out_dim.push(RInteger::from_raw_abi(
            i32::try_from(len_k).unwrap_or(i32::MAX),
        ));
        let lbls = to_chr_vec(&raw_col)
            .unwrap_or_default()
            .into_iter()
            .map(|o| {
                let s = o.as_deref().unwrap_or("NA");
                Some(format!("{nm}={s}"))
            })
            .collect();
        out_dimnames_elems.push(RVal::chr_vec(lbls));

        let prepared_col =
            if strings_as_factors && raw_col.typeof_str() == "character" && !raw_col.is_object() {
                vm.call_builtin_ext("as.factor", vec![(None, raw_col)], env_id)
                    .map_or(RVal::Null, |o| o.value)
            } else {
                let mut stripped = raw_col;
                let mut dummy = 0_u64;
                let _ = stripped.attrs_mut(&mut dummy).map(|at| {
                    at.names = None;
                    at.dim = None;
                    at.dimnames = None;
                });
                stripped
            };

        let expanded = if total_rows == 0 {
            let mut warns = Vec::new();
            if matches!(prepared_col, RVal::Null) {
                RVal::lgl_vec(Vec::new())
            } else {
                let empty_fallback = RVal::lgl_vec(Vec::new());
                eval_subset_single(
                    &prepared_col,
                    &[RVal::int_vec(Vec::new())],
                    false,
                    &mut warns,
                )
                .unwrap_or(empty_fallback)
            }
        } else {
            let outer_reps = total_rows
                .checked_div(inner_stride.saturating_mul(len_k))
                .unwrap_or(1);
            vm.call_builtin_ext(
                "rep",
                vec![
                    (Some("x".to_owned()), prepared_col),
                    (
                        Some("each".to_owned()),
                        RVal::scalar_int(RInteger::from_raw_abi(
                            i32::try_from(inner_stride).unwrap_or(1),
                        )),
                    ),
                    (
                        Some("times".to_owned()),
                        RVal::scalar_int(RInteger::from_raw_abi(
                            i32::try_from(outer_reps).unwrap_or(1),
                        )),
                    ),
                ],
                env_id,
            )?
            .value
        };
        inner_stride = inner_stride.saturating_mul(len_k.max(1));
        out_cols.push(expanded);
        col_names.push(nm);
    }

    let mut df = build_data_frame_rval(
        out_cols,
        col_names.clone(),
        &RowNamesStorage::CompactAuto(RowCount::new(total_rows)),
        None,
    );
    if keep_out_attrs {
        let dn_names: Vec<Option<String>> = col_names.into_iter().map(Some).collect();
        let out_attrs = RVal::list_with_names(
            vec![
                RVal::Atomic(Rc::new(VecBox::new(
                    AtomicStorage::Integer(out_dim),
                    RAttrs {
                        names: Some(dn_names.clone()),
                        ..RAttrs::default()
                    },
                ))),
                RVal::list_with_names(out_dimnames_elems, Some(dn_names)),
            ],
            Some(vec![Some("dim".to_owned()), Some("dimnames".to_owned())]),
        );
        let mut dummy = 0_u64;
        let _ = df.attrs_mut(&mut dummy).map(|at| {
            at.custom.insert("out.attrs".to_owned(), out_attrs);
        });
    }
    Ok(df)
}

/// Evaluates `combn(x, m, FUN = NULL, simplify = TRUE, ...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// Matrix/array/vector of combinations (`simplify = TRUE`) or `list` (`simplify = FALSE`).
///
/// # Errors
/// Propagates `m < 0`, `n < m`, or callback errors.
#[allow(clippy::too_many_lines)]
fn eval_combn_builtin(
    vm: &mut Vm,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let mut x_opt: Option<RVal> = None;
    let mut m_opt: Option<RVal> = None;
    let mut fun_opt: Option<RVal> = None;
    let mut simplify_opt: Option<RVal> = None;
    let mut extra_args: Vec<(Option<String>, RVal)> = Vec::new();

    for (tag, val) in args {
        match tag.as_deref() {
            Some("x") => x_opt = Some(val),
            Some("m") => m_opt = Some(val),
            Some("FUN") => fun_opt = Some(val),
            Some("simplify") => simplify_opt = Some(val),
            None if x_opt.is_none() => x_opt = Some(val),
            None if m_opt.is_none() => m_opt = Some(val),
            None if fun_opt.is_none() => fun_opt = Some(val),
            None if simplify_opt.is_none() => simplify_opt = Some(val),
            _ => extra_args.push((tag, val)),
        }
    }

    let x_raw = x_opt.ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let m_raw = m_opt.ok_or_else(|| rt_err("argument \"m\" is missing, with no default"))?;
    let m_ints = to_int_vec(&m_raw, warns)?;
    let m_i32 = m_ints
        .first()
        .filter(|_| m_ints.len() == 1)
        .and_then(|i| i.to_finite_i32())
        .ok_or_else(|| rt_err("'m' must be a single non-negative integer"))?;
    let m = usize::try_from(m_i32).map_err(|_| rt_err("m < 0"))?;
    let simplify = simplify_opt
        .as_ref()
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let fun = match fun_opt.filter(|v| !matches!(v, RVal::Null | RVal::MissingArg)) {
        Some(f_raw) => Some(vm.resolve_and_prepare_higher_order_fun(f_raw, env_id)?),
        None => None,
    };

    // R 4.6 rule: if `length(x) == 1 && is.numeric(x) && x >= 0`, `x <- seq_len(x)`!
    let pool: RVal = if matches!(x_raw.typeof_str(), "integer" | "double")
        && !x_raw.is_object()
        && x_raw.r_len_u64() == 1
        && let Some(k) = to_int_vec(&x_raw, warns)
            .unwrap_or_default()
            .first()
            .and_then(|i| i.to_finite_i32())
        && k >= 0
    {
        let ku = usize::try_from(k).unwrap_or(0);
        let seq: Vec<RInteger> = (1..=ku)
            .map(|i| RInteger::from_raw_abi(i32::try_from(i).unwrap_or(1)))
            .collect();
        RVal::int_vec(seq)
    } else {
        strip_for_set_op(&x_raw)
    };

    if !matches!(
        pool,
        RVal::Null | RVal::Atomic(_) | RVal::CompactSeq(..) | RVal::List(_)
    ) || pool.r_len_u64() > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN
    {
        return Err(rt_err("invalid or oversized 'x' in 'combn'").into());
    }

    let n = usize::try_from(pool.r_len_u64()).unwrap_or(0);
    if n < m {
        return Err(rt_err("n < m").into());
    }

    if m == 0 {
        let empty_sub = eval_subset_single(&pool, &[RVal::int_vec(Vec::new())], false, warns)
            .unwrap_or(RVal::Null);
        let item = if let Some(ref f) = fun {
            if extra_args.is_empty() {
                vm.invoke_higher_order_positional(f, vec![empty_sub], env_id)?
            } else {
                let mut ca = vec![(None, empty_sub)];
                ca.extend(extra_args);
                vm.invoke_evaluated_callable(f.clone(), ca, env_id)?.value
            }
        } else {
            empty_sub
        };
        if !simplify {
            return Ok(RVal::list_with_names(vec![item], None));
        }
        if fun.is_some() {
            let wrapped = RVal::list_with_names(vec![item], None);
            return Ok(simplify_list_to_array(&wrapped, true, warns)?);
        }
        let mut mat0 = item;
        let mut dummy = 0_u64;
        let _ = mat0.attrs_mut(&mut dummy).map(|at| {
            at.dim = Some(vec![0, 1]);
        });
        return Ok(mat0);
    }

    let mut comb: Vec<usize> = (0..m).collect();
    let mut results: Vec<RVal> = Vec::new();
    loop {
        let sub_idx: Vec<RInteger> = comb
            .iter()
            .map(|&c| RInteger::from_raw_abi(i32::try_from(c.saturating_add(1)).unwrap_or(1)))
            .collect();
        let sub_val = eval_subset_single(&pool, &[RVal::int_vec(sub_idx)], false, warns)
            .unwrap_or(RVal::Null);
        let item = if let Some(ref f) = fun {
            if extra_args.is_empty() {
                vm.invoke_higher_order_positional(f, vec![sub_val], env_id)?
            } else {
                let mut ca = Vec::with_capacity(extra_args.len().saturating_add(1));
                ca.push((None, sub_val));
                ca.extend(extra_args.iter().cloned());
                vm.invoke_evaluated_callable(f.clone(), ca, env_id)?.value
            }
        } else {
            sub_val
        };
        results.push(item);

        // Advance `comb` to next lexicographic m-subset of `0..n`
        let mut pivot: Option<usize> = None;
        for i in (0..m).rev() {
            let limit = n.saturating_sub(m.saturating_sub(i));
            if comb.get(i).copied().unwrap_or(0) < limit {
                pivot = Some(i);
                break;
            }
        }
        let Some(p) = pivot else {
            break;
        };
        let next_base = comb.get(p).copied().unwrap_or(0).saturating_add(1);
        for (offset, slot) in comb.get_mut(p..m).unwrap_or(&mut []).iter_mut().enumerate() {
            *slot = next_base.saturating_add(offset);
        }
    }

    let count = results.len();
    if !simplify {
        return Ok(RVal::list_with_names(results, None));
    }
    if fun.is_some() {
        let list_res = RVal::list_with_names(results, None);
        return Ok(simplify_list_to_array(&list_res, true, warns)?);
    }

    // `FUN == NULL && simplify == TRUE`: always returns an `m x choose(n, m)` matrix (even when `m == 1`!)
    let pairs: Vec<(Option<String>, RVal)> = results.into_iter().map(|v| (None, v)).collect();
    let mut flat = combine_c(&pairs, warns).unwrap_or(RVal::Null);
    let mut dummy = 0_u64;
    let _ = flat.attrs_mut(&mut dummy).map(|at| {
        at.dim = Some(vec![m, count]);
    });
    Ok(flat)
}

/// Evaluates `max.col(m, ties.method = c("random", "first", "last"))`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// 1-based column-maximum integer vector [`RVal`] of length `nrow(m)`.
///
/// # Errors
/// Propagates non-numeric matrix or invalid `ties.method` errors.
fn eval_max_col_builtin(
    vm: &Vm,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let m = Vm::arg_by_tag_or_pos(args, "m", 0)
        .ok_or_else(|| rt_err("argument \"m\" is missing, with no default"))?;
    let ties_raw = match Vm::arg_by_tag_or_pos(args, "ties.method", 1) {
        None => "random".to_owned(),
        Some(tv) => to_chr_vec(tv)?
            .first()
            .cloned()
            .flatten()
            .unwrap_or_default(),
    };
    let ties_mode = match match_choice_prefix(&ties_raw, &["random", "first", "last"]) {
        Some("random") => 0_u8,
        Some("first") => 1_u8,
        Some(_) => 2_u8,
        None => {
            return Err(rt_err(
                "'arg' should be one of \"random\", \"first\", \"last\"",
            ));
        }
    };

    let dense = rval_to_dense(m, warns)?;
    let nr = dense.rows;
    let nc = dense.cols;
    if nc == 0 {
        return Ok(RVal::int_vec(vec![RInteger::NA; nr]));
    }

    let mut prng_state: u64 = 0x9E37_79B9_7F4A_7C15_u64 ^ u64::from(vm.next_id);
    let mut out = Vec::with_capacity(nr);

    for r in 0..nr {
        let mut best_val = f64::NEG_INFINITY;
        let mut best_col1: Option<usize> = None;
        let mut tie_count = 0_u64;
        let mut row_has_na = false;

        for c in 0..nc {
            let v = dense
                .data
                .get(c.saturating_mul(nr).saturating_add(r))
                .copied()
                .unwrap_or(f64::NAN);
            let rd = RDouble::from_f64(v);
            if rd.is_na_or_nan() {
                row_has_na = true;
                break;
            }
            if best_col1.is_none() || v > best_val {
                best_val = v;
                best_col1 = Some(c.saturating_add(1));
                tie_count = 1;
            } else if (v - best_val).abs() <= 0.0 {
                tie_count = tie_count.saturating_add(1);
                if ties_mode == 2 {
                    best_col1 = Some(c.saturating_add(1));
                } else if ties_mode == 0 {
                    // Deterministic SplitMix64 reservoir sampling (`1 / tie_count` replacement probability)
                    prng_state = prng_state.wrapping_add(0x9E37_79B9_7F4A_7C15);
                    let mut z = prng_state;
                    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
                    z ^= z >> 31;
                    if z.checked_rem(tie_count) == Some(0) {
                        best_col1 = Some(c.saturating_add(1));
                    }
                }
            }
        }

        if row_has_na {
            out.push(RInteger::NA);
        } else {
            let c1 = best_col1.unwrap_or(1);
            out.push(RInteger::from_raw_abi(i32::try_from(c1).unwrap_or(1)));
        }
    }

    Ok(RVal::int_vec(out))
}

/// Evaluates `row(x, as.factor = FALSE)`, `col(x, as.factor = FALSE)`, and `slice.index(x, MARGIN)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"row"`, `"col"`, or `"slice.index"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Integer matrix/array (or `factor` matrix when `as.factor = TRUE`) [`RVal`].
///
/// # Errors
/// Propagates non-matrix `x` for `row`/`col` or out-of-bounds `MARGIN` for `slice.index`.
#[allow(clippy::too_many_lines)]
fn eval_row_col_slice_index(
    vm: &Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
) -> FlowResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;

    if name == "slice.index" {
        let margin_val = Vm::arg_by_tag_or_pos(args, "MARGIN", 1)
            .ok_or_else(|| rt_err("argument \"MARGIN\" is missing, with no default"))?;
        let mut warns = Vec::new();
        let margins = to_int_vec(margin_val, &mut warns)?;
        if margins.is_empty() {
            return Ok(RVal::int_vec(Vec::new()));
        }
        let orig_dim = x.attrs().and_then(|a| a.dim.clone());
        let dims: Vec<usize> = orig_dim
            .clone()
            .unwrap_or_else(|| vec![usize::try_from(x.r_len_u64()).unwrap_or(0)]);
        let ndim = dims.len();

        let mut axes0: Vec<usize> = Vec::with_capacity(margins.len());
        for mi in margins {
            let a1 = mi
                .to_finite_i32()
                .filter(|&k| k >= 1)
                .and_then(|k| usize::try_from(k.saturating_sub(1)).ok())
                .filter(|&u| u < ndim)
                .ok_or_else(|| rt_err("incorrect value for 'MARGIN'"))?;
            if !axes0.contains(&a1) {
                axes0.push(a1);
            }
        }

        let total_len: usize = dims.iter().copied().product();
        let mut out = Vec::with_capacity(total_len);
        let mut coords = vec![0_usize; ndim];

        for _ in 0..total_len {
            let mut lin = 0_usize;
            let mut mult = 1_usize;
            for &ax in &axes0 {
                let c = coords.get(ax).copied().unwrap_or(0);
                lin = lin.saturating_add(c.saturating_mul(mult));
                mult = mult.saturating_mul(dims.get(ax).copied().unwrap_or(1));
            }
            out.push(RInteger::from_raw_abi(
                i32::try_from(lin.saturating_add(1)).unwrap_or(1),
            ));

            for (d, slot) in coords.iter_mut().enumerate() {
                let next_c = slot.saturating_add(1);
                if next_c < dims.get(d).copied().unwrap_or(0) {
                    *slot = next_c;
                    break;
                }
                *slot = 0;
            }
        }

        let orig_dn = x.attrs().and_then(|a| a.dimnames.clone());
        let orig_nms = if orig_dim.is_none() {
            x.attrs().and_then(|a| a.names.clone())
        } else {
            None
        };
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(out),
            RAttrs {
                names: orig_nms,
                dim: orig_dim,
                dimnames: orig_dn,
                ..RAttrs::default()
            },
        ))));
    }

    // `row(x, as.factor = FALSE)` or `col(x, as.factor = FALSE)`
    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .filter(|d| d.len() == 2)
        .ok_or_else(|| rt_err("a matrix-like object is required as argument to 'row' / 'col'"))?;
    let as_factor = Vm::arg_by_tag_or_pos(args, "as.factor", 1)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let nr = dims.first().copied().unwrap_or(0);
    let nc = dims.get(1).copied().unwrap_or(0);
    let is_row = name == "row";

    let mut codes = Vec::with_capacity(nr.saturating_mul(nc));
    for c in 0..nc {
        for r in 0..nr {
            let v1 = if is_row {
                r.saturating_add(1)
            } else {
                c.saturating_add(1)
            };
            codes.push(RInteger::from_raw_abi(i32::try_from(v1).unwrap_or(1)));
        }
    }

    if !as_factor {
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(codes),
            RAttrs {
                dim: Some(vec![nr, nc]),
                ..RAttrs::default()
            },
        ))));
    }

    let axis_idx = usize::from(!is_row);
    let extent = if is_row { nr } else { nc };
    let levels: Vec<Option<String>> = x
        .attrs()
        .and_then(|a| a.dimnames.as_ref())
        .and_then(|dn| dn.get(axis_idx))
        .cloned()
        .flatten()
        .filter(|v| v.len() == extent)
        .unwrap_or_else(|| (1..=extent).map(|k| Some(k.to_string())).collect());
    let mut custom = BTreeMap::new();
    custom.insert("levels".to_owned(), RVal::chr_vec(levels));
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Integer(codes),
        RAttrs {
            dim: Some(vec![nr, nc]),
            class: Some(vec!["factor".to_owned()]),
            custom,
            ..RAttrs::default()
        },
    ))))
}

// ============================================================================
// Section 3: 32-Bit Bitwise Integer Intrinsics (`bitw*`)
// ============================================================================

/// Reinterprets a signed `i32` as raw two's-complement `u32` bits without `as` casts.
///
/// # Arguments
/// * `v` - Signed 32-bit integer.
///
/// # Returns
/// Unsigned 32-bit pattern.
#[must_use]
const fn i32_to_u32_bits(v: i32) -> u32 {
    u32::from_ne_bytes(v.to_ne_bytes())
}

/// Reinterprets raw `u32` bits as signed two's-complement `i32` without `as` casts.
///
/// # Arguments
/// * `bits` - Unsigned 32-bit pattern.
///
/// # Returns
/// Signed 32-bit integer (`i32::MIN` maps to `RInteger::NA` via `RInteger::from_raw_abi`).
#[must_use]
const fn u32_bits_to_i32(bits: u32) -> i32 {
    i32::from_ne_bytes(bits.to_ne_bytes())
}

/// Evaluates `bitwNot(a)`, `bitwAnd(a, b)`, `bitwOr(a, b)`, `bitwXor(a, b)`,
/// `bitwShiftL(a, n)`, and `bitwShiftR(a, n)` matching R 4.6 32-bit integer semantics
/// (preserving `NA_integer_` on negative or `> 31` shift widths).
///
/// # Arguments
/// * `name` - Bitwise builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `warns` - Mutable coercion warning accumulator.
///
/// # Returns
/// `integer` vector [`RVal`].
///
/// # Errors
/// Propagates missing argument or integer coercion errors.
fn eval_bitwise_builtin(
    name: &str,
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let a_val = Vm::arg_by_tag_or_pos(args, "a", 0)
        .ok_or_else(|| rt_err("argument \"a\" is missing, with no default"))?;
    let a_vec = to_int_vec(a_val, warns)?;

    if name == "bitwNot" {
        let out: Vec<RInteger> = a_vec
            .into_iter()
            .map(|ri| {
                ri.to_finite_i32()
                    .map_or(RInteger::NA, |v| RInteger::from_raw_abi(!v))
            })
            .collect();
        return Ok(RVal::int_vec(out));
    }

    let second_tag = if matches!(name, "bitwShiftL" | "bitwShiftR") {
        "n"
    } else {
        "b"
    };
    let b_val = Vm::arg_by_tag_or_pos(args, second_tag, 1).ok_or_else(|| {
        rt_err(format!(
            "argument \"{second_tag}\" is missing, with no default"
        ))
    })?;
    let b_vec = to_int_vec(b_val, warns)?;

    if a_vec.is_empty() || b_vec.is_empty() {
        return Ok(RVal::int_vec(Vec::new()));
    }

    let out_len = a_vec.len().max(b_vec.len());
    let mut out = Vec::with_capacity(out_len);
    for idx in 0..out_len {
        let ai = a_vec
            .get(idx.checked_rem(a_vec.len()).unwrap_or(0))
            .and_then(|r| r.to_finite_i32());
        let bi = b_vec
            .get(idx.checked_rem(b_vec.len()).unwrap_or(0))
            .and_then(|r| r.to_finite_i32());
        let res = match (ai, bi) {
            (Some(av), Some(bv)) => match name {
                "bitwAnd" => RInteger::from_raw_abi(av & bv),
                "bitwOr" => RInteger::from_raw_abi(av | bv),
                "bitwXor" => RInteger::from_raw_abi(av ^ bv),
                "bitwShiftL" => {
                    if let Ok(sh) = u32::try_from(bv)
                        && sh <= 31
                    {
                        RInteger::from_raw_abi(u32_bits_to_i32(i32_to_u32_bits(av) << sh))
                    } else {
                        RInteger::NA
                    }
                }
                _ => {
                    // `bitwShiftR`: R performs logical unsigned 32-bit right shift!
                    if let Ok(sh) = u32::try_from(bv)
                        && sh <= 31
                    {
                        RInteger::from_raw_abi(u32_bits_to_i32(i32_to_u32_bits(av) >> sh))
                    } else {
                        RInteger::NA
                    }
                }
            },
            _ => RInteger::NA,
        };
        out.push(res);
    }

    Ok(RVal::int_vec(out))
}

// ============================================================================
// Section 4: Session Options & R 4.6 Platform / Version / Capabilities Metadata
// ============================================================================

/// Canonical R 4.6 version banner string reported by `R.version.string` and `R.Version()$version.string`.
pub const ROOK_R_VERSION_STRING: &str = "R version 4.6.0 (2026-04-24) [rook]";

/// Constructs the default per-session R 4.6 options table (`Vm::options`).
///
/// # Returns
/// Pre-populated `BTreeMap<String, RVal>`.
#[must_use]
pub fn default_session_options() -> BTreeMap<String, RVal> {
    let mut m = BTreeMap::new();
    m.insert("OutDec".to_owned(), RVal::scalar_str("."));
    m.insert(
        "digits".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(7)),
    );
    m.insert("encoding".to_owned(), RVal::scalar_str("UTF-8"));
    m.insert("keep.source".to_owned(), RVal::scalar_bool(false));
    m.insert(
        "expressions".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(5_000)),
    );
    m.insert(
        "max.print".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(99_999)),
    );
    m.insert("scipen".to_owned(), RVal::scalar_int(RInteger::ZERO));
    m.insert("stringsAsFactors".to_owned(), RVal::scalar_bool(false));
    m.insert(
        "timeout".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(60)),
    );
    m.insert("warn".to_owned(), RVal::scalar_int(RInteger::ZERO));
    m.insert(
        "width".to_owned(),
        RVal::scalar_int(RInteger::from_raw_abi(80)),
    );
    m
}

/// Constructs R's `.Platform` named `list` for the given target `(os, is_windows, is_big_endian)`.
///
/// # Arguments
/// * `os` - Target operating system name (e.g. `"macos"`, `"linux"`, `"windows"`).
/// * `is_windows` - Whether the target platform uses Windows path/OS conventions.
/// * `is_big_endian` - Whether the target CPU is big-endian.
///
/// # Returns
/// `.Platform` [`RVal::List`].
#[must_use]
pub fn build_platform_list_for_target(os: &str, is_windows: bool, is_big_endian: bool) -> RVal {
    let os_type = if is_windows { "windows" } else { "unix" };
    let dynlib_ext = if os == "macos" {
        ".dylib"
    } else if is_windows {
        ".dll"
    } else {
        ".so"
    };
    let path_sep = if is_windows { ";" } else { ":" };
    let endian = if is_big_endian { "big" } else { "little" };
    let entries: &[(&str, &str)] = &[
        ("OS.type", os_type),
        ("file.sep", "/"),
        ("dynlib.ext", dynlib_ext),
        ("GUI", "unknown"),
        ("endian", endian),
        ("pkgType", "source"),
        ("path.sep", path_sep),
        ("r_arch", ""),
    ];
    let elems = entries.iter().map(|(_, v)| RVal::scalar_str(*v)).collect();
    let names = entries.iter().map(|(k, _)| Some((*k).to_owned())).collect();
    RVal::list_with_names(elems, Some(names))
}

/// Constructs R's `.Platform` named `list` for the active target architecture/OS.
///
/// # Returns
/// `.Platform` [`RVal::List`].
#[must_use]
pub fn build_platform_list_rval() -> RVal {
    let os = std::env::consts::OS;
    build_platform_list_for_target(os, os == "windows", u16::from_ne_bytes([1, 0]) == 0x0100)
}

/// Constructs R's `R.version` / `R.Version()` `"simple.list"` reporting R 4.6.0 compatibility metadata.
///
/// # Returns
/// `"simple.list"`-classed [`RVal::List`].
#[must_use]
pub fn build_r_version_list_rval() -> RVal {
    build_r_version_list_for_standard(RLanguageVersion::R4_6)
}

/// Constructs R's `R.version` / `R.Version()` `"simple.list"` reporting compatibility metadata for `lang_version`.
///
/// # Arguments
/// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
///
/// # Returns
/// `"simple.list"`-classed [`RVal::List`] matching `lang_version`.
#[must_use]
pub fn build_r_version_list_for_standard(lang_version: RLanguageVersion) -> RVal {
    let arch = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let system_pair = format!("{arch}, {os}");
    let platform_triple = format!("{arch}-unknown-{os}");
    let (year, month, day) = lang_version.release_ymd();
    let entries: Vec<(&str, String)> = vec![
        ("platform", platform_triple),
        ("arch", arch.to_owned()),
        ("os", os.to_owned()),
        ("system", system_pair),
        ("status", String::new()),
        ("major", "4".to_owned()),
        ("minor", lang_version.minor_patch_str().to_owned()),
        ("year", year.to_owned()),
        ("month", month.to_owned()),
        ("day", day.to_owned()),
        ("svn rev", "0".to_owned()),
        ("language", "R".to_owned()),
        ("version.string", lang_version.version_banner().to_owned()),
        ("nickname", "Rook Clean-Room".to_owned()),
    ];
    let elems = entries
        .iter()
        .map(|(_, v)| RVal::scalar_str(v.clone()))
        .collect();
    let names = entries
        .into_iter()
        .map(|(k, _)| Some(k.to_owned()))
        .collect();
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            class: Some(vec!["simple.list".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

/// Evaluates `options(...)` (querying all options, querying named options, or mutating options
/// and returning previous values invisibly!).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Visible `list` on read-only queries; invisible `list` of previous values on mutations.
///
/// # Errors
/// Propagates invalid unnamed non-character/non-list arguments.
fn eval_options_builtin(vm: &mut Vm, args: Vec<(Option<String>, RVal)>) -> FlowResult {
    if args.is_empty() {
        let mut elems = Vec::with_capacity(vm.options.len());
        let mut names = Vec::with_capacity(vm.options.len());
        for (k, v) in &vm.options {
            names.push(Some(k.clone()));
            elems.push(v.clone());
        }
        return Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))));
    }

    // Single unnamed `list` argument: `options(list(digits = 4L, ...))` (standard R idiom `old <- options(...); options(old)`!)
    let unpacked: Vec<(Option<String>, RVal)> = if let [(None, RVal::List(lb))] = args.as_slice() {
        if lb.elems.is_empty() {
            return Ok(EvalOutput::invis(RVal::list_with_names(Vec::new(), None)));
        }
        let Some(ref nms) = lb.attrs.names else {
            return Err(rt_err("unnamed elements in list passed to 'options'").into());
        };
        let mut pairs = Vec::with_capacity(lb.elems.len());
        for (i, el) in lb.elems.iter().enumerate() {
            let key = nms
                .get(i)
                .cloned()
                .flatten()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| rt_err("unnamed elements in list passed to 'options'"))?;
            pairs.push((Some(key), el.clone()));
        }
        pairs
    } else {
        args
    };

    let any_named = unpacked
        .iter()
        .any(|(t, _)| t.as_deref().is_some_and(|s| !s.is_empty()));

    if !any_named {
        // Query mode: `options("digits", "width")`
        let mut elems = Vec::new();
        let mut names = Vec::new();
        for (_, v) in &unpacked {
            if v.typeof_str() != "character" {
                return Err(rt_err("invalid unnamed argument in 'options'").into());
            }
            for key_opt in to_chr_vec(v).unwrap_or_default() {
                let key = key_opt.ok_or_else(|| rt_err("invalid NA option name"))?;
                let cur = vm.options.get(&key).cloned().unwrap_or(RVal::Null);
                names.push(Some(key));
                elems.push(cur);
            }
        }
        return Ok(EvalOutput::vis(RVal::list_with_names(elems, Some(names))));
    }

    // Mutation mode: all entries must be named!
    let mut prev_elems = Vec::with_capacity(unpacked.len());
    let mut prev_names = Vec::with_capacity(unpacked.len());
    for (tag_opt, new_val) in unpacked {
        let key = tag_opt
            .filter(|s| !s.is_empty())
            .ok_or_else(|| rt_err("all arguments must be named when setting 'options'"))?;
        let old = if matches!(new_val, RVal::Null) {
            vm.options.remove(&key).unwrap_or(RVal::Null)
        } else {
            vm.options
                .insert(key.clone(), new_val)
                .unwrap_or(RVal::Null)
        };
        prev_names.push(Some(key));
        prev_elems.push(old);
    }
    Ok(EvalOutput::invis(RVal::list_with_names(
        prev_elems,
        Some(prev_names),
    )))
}

/// Evaluates `getOption(x, default = NULL)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Current option [`RVal`] or `default`.
///
/// # Errors
/// Returns runtime error if `x` is missing or not a non-`NA` scalar character string.
fn eval_get_option_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let x = Vm::arg_by_tag_or_pos(args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if x.typeof_str() != "character" {
        return Err(rt_err("'x' must be a character string"));
    }
    let chrs = to_chr_vec(x).unwrap_or_default();
    let [Some(key)] = chrs.as_slice() else {
        return Err(rt_err("'x' must be a character string of length 1"));
    };
    let default_val = Vm::arg_by_tag_or_pos(args, "default", 1)
        .filter(|v| !matches!(v, RVal::MissingArg))
        .cloned()
        .unwrap_or(RVal::Null);
    Ok(vm.options.get(key).cloned().unwrap_or(default_val))
}

/// Constructs the named `character` vector returned by `extSoftVersion()`.
///
/// # Returns
/// Named `character` [`RVal`].
#[must_use]
fn build_ext_soft_version_rval() -> RVal {
    let soft: &[(&str, &str)] = &[
        ("zlib", "1.3.1-cleanroom"),
        ("bzlib", "1.0.8-cleanroom"),
        ("xz", "5.6.0-cleanroom"),
        ("PCRE", "10.44-cleanroom"),
        ("ICU", "76.1-cleanroom"),
        ("TRE", "0.8.0-cleanroom"),
        ("iconv", "rook-cleanroom-1.0"),
        ("BLAS", "rook-rt-dense"),
        ("LAPACK", "rook-rt-dense"),
    ];
    let vals = soft.iter().map(|(_, v)| Some((*v).to_owned())).collect();
    let names = soft.iter().map(|(k, _)| Some((*k).to_owned())).collect();
    RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Character(vals),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    )))
}

/// Evaluates `capabilities(what = NULL)`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Named `logical` [`RVal`].
///
/// # Errors
/// Propagates non-character `what` errors.
fn eval_capabilities_builtin(args: &[(Option<String>, RVal)]) -> RookResult<RVal> {
    let caps: &[(&str, bool)] = &[
        ("jpeg", false),
        ("png", true),
        ("tiff", false),
        ("tcltk", false),
        ("X11", false),
        ("aqua", cfg!(target_os = "macos")),
        ("http/ftp", false),
        ("sockets", true),
        ("libxml", false),
        ("fifo", cfg!(unix)),
        ("cledit", true),
        ("iconv", true),
        ("NLS", true),
        ("Rprof", true),
        ("profmem", true),
        ("cairo", true),
        ("ICU", true),
        ("long.double", false),
        ("libcurl", false),
    ];

    if let Some(what_v) = Vm::arg_by_tag_or_pos(args, "what", 0)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
    {
        if what_v.typeof_str() != "character" {
            return Err(rt_err("'what' must be a character vector"));
        }
        let wanted = to_chr_vec(what_v).unwrap_or_default();
        let mut vals = Vec::with_capacity(wanted.len());
        let mut names = Vec::with_capacity(wanted.len());
        for w_opt in wanted {
            if let Some(w) = w_opt
                && let Some(&(k, b)) = caps.iter().find(|&&(ck, _)| ck == w)
            {
                vals.push(RLogical::from_bool(b));
                names.push(Some(k.to_owned()));
            } else {
                vals.push(RLogical::Na);
                names.push(None);
            }
        }
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Logical(vals),
            RAttrs {
                names: Some(names),
                ..RAttrs::default()
            },
        ))));
    }

    let vals = caps.iter().map(|&(_, b)| RLogical::from_bool(b)).collect();
    let names = caps.iter().map(|&(k, _)| Some(k.to_owned())).collect();
    Ok(RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Logical(vals),
        RAttrs {
            names: Some(names),
            ..RAttrs::default()
        },
    ))))
}

// ============================================================================
// Section 5: `Vm` Wiring & Phase 3.4 Builtin Dispatcher
// ============================================================================

impl Vm {
    /// Populates `.Platform`, `R.version`, and `R.version.string` into `baseenv()`.
    pub fn populate_phase34_base_metadata(&mut self) {
        self.set_var(
            Self::BASE_ENV,
            ".Platform".to_owned(),
            build_platform_list_rval(),
        );
        self.set_var(
            Self::BASE_ENV,
            "R.version".to_owned(),
            build_r_version_list_for_standard(self.lang_version),
        );
        self.set_var(
            Self::BASE_ENV,
            "R.version.string".to_owned(),
            RVal::scalar_str(self.lang_version.version_banner()),
        );
    }

    /// Dispatches all Phase 3.4 functional combinators, set/vector utilities, 32-bit bitwise
    /// intrinsics, and session options / R 4.6 metadata builtins.
    ///
    /// # Arguments
    /// * `name` - Builtin name.
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates evaluation flows and runtime validation errors.
    #[allow(clippy::too_many_lines)]
    pub fn eval_phase34_builtin(
        &mut self,
        name: &str,
        args: Vec<(Option<String>, RVal)>,
        env_id: u32,
    ) -> FlowResult {
        let mut warns: Vec<&'static str> = Vec::new();
        let out = match name {
            "simplify2array" => {
                let x = Self::arg_by_tag_or_pos(&args, "x", 0).unwrap_or(&RVal::Null);
                let higher = Self::arg_by_tag_or_pos(&args, "higher", 1)
                    .map(|v| self.eval_scalar_cond(v))
                    .transpose()?
                    .unwrap_or(true);
                EvalOutput::vis(simplify_list_to_array(x, higher, &mut warns)?)
            }
            "match.fun" => {
                let f = Self::arg_by_tag_or_pos(&args, "FUN", 0)
                    .cloned()
                    .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
                EvalOutput::vis(self.resolve_fun_arg(f, env_id)?)
            }
            "mapply" => EvalOutput::vis(eval_mapply_builtin(self, args, env_id, &mut warns)?),
            "eapply" => EvalOutput::vis(eval_eapply_builtin(self, args, env_id)?),
            "rapply" => EvalOutput::vis(eval_rapply_builtin(self, args, env_id)?),
            "Find" | "Position" => {
                EvalOutput::vis(eval_find_or_position(self, &args, name == "Find", env_id)?)
            }
            "Negate" => EvalOutput::vis(eval_negate_builtin(self, &args, env_id)?),
            "Vectorize" => EvalOutput::vis(eval_vectorize_builtin(self, &args, env_id)?),
            ".rook_vectorize_exec" => {
                EvalOutput::vis(eval_vectorize_exec_internal(self, env_id, &mut warns)?)
            }

            "union" | "intersect" | "setdiff" | "setequal" | "is.element" => {
                EvalOutput::vis(eval_set_op_builtin(self, name, &args, env_id, &mut warns)?)
            }
            "append" | "replace" => {
                EvalOutput::vis(eval_append_or_replace(self, name, &args, &mut warns)?)
            }
            "rle" | "inverse.rle" => EvalOutput::vis(eval_rle_or_inverse(
                self,
                name == "inverse.rle",
                &args,
                env_id,
                &mut warns,
            )?),
            "print.rle" => {
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let RVal::List(lb) = &x {
                    let lens = lb.elems.first().unwrap_or(&RVal::Null);
                    let vals = lb.elems.get(1).unwrap_or(&RVal::Null);
                    let _ = writeln!(
                        self.stdout,
                        "Run Length Encoding\n  lengths: {}\n  values : {}",
                        format_rval_for_print(lens),
                        format_rval_for_print(vals)
                    );
                }
                EvalOutput::invis(x)
            }
            "diff" | "diff.default" | "diff.Date" | "diff.POSIXt" => {
                eval_diff_builtin(self, name, args, env_id, &mut warns)?
            }
            "scale" => EvalOutput::vis(eval_scale_builtin(self, &args, &mut warns)?),
            "expand.grid" => EvalOutput::vis(eval_expand_grid_builtin(self, args, env_id)?),
            "combn" => EvalOutput::vis(eval_combn_builtin(self, args, env_id, &mut warns)?),
            "max.col" => EvalOutput::vis(eval_max_col_builtin(self, &args, &mut warns)?),
            "row" | "col" | "slice.index" => {
                EvalOutput::vis(eval_row_col_slice_index(self, name, &args)?)
            }

            "bitwNot" | "bitwAnd" | "bitwOr" | "bitwXor" | "bitwShiftL" | "bitwShiftR" => {
                EvalOutput::vis(eval_bitwise_builtin(name, &args, &mut warns)?)
            }

            "options" => eval_options_builtin(self, args)?,
            "getOption" => EvalOutput::vis(eval_get_option_builtin(self, &args)?),
            "R.Version" => EvalOutput::vis(build_r_version_list_for_standard(self.lang_version)),
            "capabilities" => EvalOutput::vis(eval_capabilities_builtin(&args)?),
            "extSoftVersion" => EvalOutput::vis(build_ext_soft_version_rval()),
            _ => {
                // `print.simple.list`
                let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
                if let RVal::List(lb) = &x {
                    let nms = lb.attrs.names.clone().unwrap_or_default();
                    let width = nms
                        .iter()
                        .filter_map(|o| o.as_ref().map(String::len))
                        .max()
                        .unwrap_or(0);
                    for (i, el) in lb.elems.iter().enumerate() {
                        let k = nms.get(i).and_then(Option::as_deref).unwrap_or("");
                        let v_str = to_chr_vec(el)
                            .unwrap_or_default()
                            .first()
                            .cloned()
                            .flatten()
                            .unwrap_or_default();
                        let _ = writeln!(self.stdout, "{k:<width$} {v_str}");
                    }
                }
                EvalOutput::invis(x)
            }
        };
        self.flush_warnings(warns, env_id)?;
        Ok(out)
    }
}
