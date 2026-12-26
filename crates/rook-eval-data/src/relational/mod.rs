// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Relational joins, grouping, factors, contingency tables, and discretization builtins.
//!
//! Implements R 4.6 factor algebra (`factor`, `ordered`, `droplevels`, `interaction`), single-pass
//! hash partitioning (`split`, `unsplit`, `tapply`, `by`, `ave`, `aggregate`), contingency tables
//! (`table`, `xtabs`, `ftable`, `prop.table`, `margin.table`, `addmargins`), `O(N + M)` joins
//! (`merge`), and interval discretization (`cut`, `findInterval`).

/// `aggregate*()` (data.frame & formula) and shared grouping/formula helpers.
///
pub mod aggregate_reshape;
/// `cut()`, `cut.default()`, and `findInterval()` interval discretization.
///
pub mod discretize;
/// `FactorParts`, `factor()`, `ordered()`, `droplevels()`, `interaction()`, `levels*`, and `as.factor*`.
///
pub mod factors;
/// `ftable`, `format.ftable`, and `print.ftable` flat contingency tables.
///
mod ftable_margins;
/// `margin.table`/`marginSums`, `prop.table`/`proportions`, and `addmargins`.
///
mod margins;
/// Hash-indexed & sort-merge `merge*()` (`merge.data.frame`: inner, left, right, full outer, cross joins).
///
pub mod merge_join;
/// `split*()`, `unsplit()`, `tapply()`, `by*()`, `print.by`, and `ave()`.
///
pub mod split_group;
/// `table()`, `is.table`, `as.table*`, `print.table`, `as.data.frame.table`, and `xtabs()`.
///
pub mod tables;

pub use self::aggregate_reshape::eval_aggregate_builtin;
pub use self::discretize::{eval_cut_builtin, eval_find_interval_builtin};
pub use self::factors::{
    FactorParts, build_factor_rval, coerce_to_factor_parts, compute_interaction_factor,
    drop_unused_factor_levels, eval_interaction_builtin, extract_factor_parts, is_factor_rval,
    is_ordered_rval,
};
pub use self::ftable_margins::{eval_ftable_builtin, format_ftable_rval};
pub use self::margins::{eval_addmargins_builtin, eval_margin_sums, eval_proportions};
pub use self::merge_join::eval_merge_builtin;
pub use self::split_group::{
    eval_ave_builtin, eval_split_builtin, eval_tapply_builtin, eval_unsplit_builtin,
};
pub use self::tables::{eval_as_data_frame_table, eval_table_builtin, eval_xtabs_builtin};

use self::factors::{eval_droplevels, eval_ordered_constructor};
use self::tables::{eval_as_table, eval_print_table};
use crate::dataframe::{is_data_frame, subset_single_data_frame};
use core::fmt::Write;
use rook_core::RInteger;
use rook_eval_core::coerce::{to_chr_vec, to_list_elems};
use rook_eval_core::format::format_rval_for_print;
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{EvalOutput, FlowResult, ListBox, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};

/// Returns `true` when `name` is a relational, factor, grouping, table, or discretization builtin.
///
/// # Arguments
/// * `name` - Candidate builtin symbol name.
///
/// # Returns
/// `true` when handled by [`eval_relational_builtin`].
#[must_use]
pub fn is_relational_builtin(name: &str) -> bool {
    matches!(
        name,
        "is.factor"
            | "is.ordered"
            | "ordered"
            | "as.factor"
            | "as.ordered"
            | "droplevels"
            | "interaction"
            | "split"
            | "split.default"
            | "split.data.frame"
            | "unsplit"
            | "tapply"
            | "by"
            | "by.default"
            | "by.data.frame"
            | "print.by"
            | "ave"
            | "aggregate"
            | "aggregate.default"
            | "aggregate.data.frame"
            | "aggregate.formula"
            | "table"
            | "is.table"
            | "as.table"
            | "as.table.default"
            | "print.table"
            | "as.data.frame.table"
            | "ftable"
            | "format.ftable"
            | "print.ftable"
            | "xtabs"
            | "margin.table"
            | "marginSums"
            | "prop.table"
            | "proportions"
            | "addmargins"
            | "merge"
            | "merge.default"
            | "merge.data.frame"
            | "cut"
            | "cut.default"
            | "findInterval"
    )
}

/// Dispatches all relational, factor, grouping, contingency-table, join, and discretization builtins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin or S3 method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates argument validation, coercion, or callback evaluation errors.
pub fn eval_relational_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    match name {
        "is.factor" | "is.ordered" | "ordered" | "as.factor" | "as.ordered" | "droplevels"
        | "interaction" => eval_factor_family_dispatch(vm, name, &args),
        "split" | "split.default" | "split.data.frame" => {
            eval_split_builtin(vm, name, args, env_id)
        }
        "unsplit" => eval_unsplit_builtin(vm, &args),
        "tapply" => Ok(EvalOutput::vis(eval_tapply_builtin(vm, &args, env_id)?)),
        "by" | "by.default" | "by.data.frame" => eval_by_builtin(vm, name, args, env_id),
        "print.by" => Ok(eval_print_by(vm, &args)),
        "ave" => Ok(EvalOutput::vis(eval_ave_builtin(vm, &args, env_id)?)),
        "aggregate" | "aggregate.default" | "aggregate.data.frame" | "aggregate.formula" => {
            eval_aggregate_builtin(vm, name, args, env_id)
        }
        "merge" | "merge.default" | "merge.data.frame" => {
            eval_merge_builtin(vm, name, args, env_id)
        }
        "cut" | "cut.default" => eval_cut_builtin(vm, name, args, env_id),
        "findInterval" => Ok(EvalOutput::vis(eval_find_interval_builtin(
            vm, &args, env_id,
        )?)),
        _ => eval_table_family_dispatch(vm, name, &args, env_id),
    }
}

/// Dispatches factor constructors, predicates, `droplevels`, and `interaction`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Factor builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates factor coercion or attribute errors.
fn eval_factor_family_dispatch(vm: &Vm, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
    match name {
        "is.factor" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            Ok(EvalOutput::vis(RVal::scalar_bool(is_factor_rval(x))))
        }
        "is.ordered" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            Ok(EvalOutput::vis(RVal::scalar_bool(is_ordered_rval(x))))
        }
        "ordered" => Ok(EvalOutput::vis(eval_ordered_constructor(args)?)),
        "as.factor" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            if is_factor_rval(x) {
                Ok(EvalOutput::vis(x.clone()))
            } else {
                Ok(EvalOutput::vis(build_factor_rval(coerce_to_factor_parts(
                    x,
                )?)))
            }
        }
        "as.ordered" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            if is_ordered_rval(x) {
                Ok(EvalOutput::vis(x.clone()))
            } else {
                let mut fp = coerce_to_factor_parts(x)?;
                fp.is_ordered = true;
                Ok(EvalOutput::vis(build_factor_rval(fp)))
            }
        }
        "droplevels" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            Ok(EvalOutput::vis(eval_droplevels(x)?))
        }
        _ => Ok(EvalOutput::vis(eval_interaction_builtin(vm, args)?)),
    }
}

/// Dispatches `table`, `is.table`, `as.table*`, `print.table`, `as.data.frame.table`, `ftable*`, `xtabs`, and margins.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Table builtin name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates table construction, coercion, or margin errors.
fn eval_table_family_dispatch(
    vm: &mut Vm,
    name: &str,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult {
    match name {
        "table" => Ok(EvalOutput::vis(eval_table_builtin(args)?)),
        "is.table" => {
            let x = args.first().map_or(&RVal::Null, |(_, v)| v);
            let ok = x
                .attrs()
                .and_then(|a| a.class.as_ref())
                .is_some_and(|c| c.iter().any(|s| s == "table"));
            Ok(EvalOutput::vis(RVal::scalar_bool(ok)))
        }
        "as.table" | "as.table.default" => Ok(EvalOutput::vis(eval_as_table(args)?)),
        "print.table" => Ok(eval_print_table(vm, args)),
        "as.data.frame.table" => Ok(EvalOutput::vis(eval_as_data_frame_table(vm, args)?)),
        "ftable" => Ok(EvalOutput::vis(eval_ftable_builtin(args)?)),
        "format.ftable" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let quote = Vm::arg_by_tag_or_pos(args, "quote", 1)
                .map(|v| vm.eval_scalar_cond(v))
                .transpose()?
                .unwrap_or(true);
            let (mat, _) = format_ftable_rval(x, quote)?;
            Ok(EvalOutput::vis(mat))
        }
        "print.ftable" => {
            let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
            let (_, rendered) = format_ftable_rval(&x, false)?;
            vm.emit_stdout_str(&format!("{rendered}\n"));
            Ok(EvalOutput::invis(x))
        }
        "xtabs" => Ok(EvalOutput::vis(eval_xtabs_builtin(vm, args, env_id)?)),
        "margin.table" | "marginSums" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let margin = Vm::arg_by_tag_or_pos(args, "margin", 1);
            Ok(EvalOutput::vis(eval_margin_sums(x, margin)?))
        }
        "prop.table" | "proportions" => {
            let x = Vm::arg_by_tag_or_pos(args, "x", 0).unwrap_or(&RVal::Null);
            let margin = Vm::arg_by_tag_or_pos(args, "margin", 1);
            Ok(EvalOutput::vis(eval_proportions(x, margin)?))
        }
        _ => Ok(EvalOutput::vis(eval_addmargins_builtin(vm, args, env_id)?)),
    }
}

/// Evaluates `by`, `by.default`, or `by.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"by"`, `"by.default"`, or `"by.data.frame"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// `"by"`-classed multi-way result [`EvalOutput`].
///
/// # Errors
/// Propagates missing-argument or callback evaluation errors.
pub fn eval_by_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let primary = ["data", "INDICES", "FUN"];
    let data = match_primary_arg(&args, &primary, 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"data\" is missing, with no default"))?;
    if name == "by"
        && data.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("by", None, &data, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "by".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }
    let indices = match_primary_arg(&args, &primary, 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"INDICES\" is missing, with no default"))?;
    let fun = match_primary_arg(&args, &primary, 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let simplify = Vm::arg_by_tag_or_pos(&args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let mut tapply_args = vec![
        (Some("X".to_owned()), data),
        (Some("INDEX".to_owned()), indices),
        (Some("FUN".to_owned()), fun),
        (Some("simplify".to_owned()), RVal::scalar_bool(simplify)),
    ];
    tapply_args.extend(collect_forwarded_dots(
        &args,
        &["data", "INDICES", "FUN"],
        &["simplify"],
    ));
    let mut res = eval_tapply_builtin(vm, &tapply_args, env_id)?;
    let mut dummy = 0_u64;
    let _ = res.attrs_mut(&mut dummy).map(|at| {
        at.class = Some(vec!["by".to_owned()]);
    });
    Ok(EvalOutput::vis(res))
}

/// Evaluates `print.by(x, ...)` writing R-formatted group sections to `vm.stdout`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
fn eval_print_by(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> EvalOutput {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let elems = to_list_elems(&x).unwrap_or_default();
    let fallback_dims = vec![elems.len()];
    let dims = x
        .attrs()
        .and_then(|a| a.dim.clone())
        .unwrap_or(fallback_dims);
    let dn = x.attrs().and_then(|a| a.dimnames.clone());
    let dnn = x
        .attrs()
        .and_then(|a| a.custom.get(".dnn"))
        .and_then(|v| to_chr_vec(v).ok())
        .unwrap_or_default();
    let mut out = String::new();
    for (flat_idx, val) in elems.iter().enumerate() {
        if flat_idx > 0 {
            out.push_str("------------------------------------------------------------\n");
        }
        let mut rem = flat_idx;
        for (ax, &ext) in dims.iter().enumerate() {
            let step = ext.max(1);
            let coord = rem.checked_rem(step).unwrap_or(0);
            rem = rem.checked_div(step).unwrap_or(0);
            let axis_name = dnn
                .get(ax)
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .unwrap_or("INDICES");
            let lvl_lbl = dn
                .as_ref()
                .and_then(|d| d.get(ax))
                .and_then(Option::as_ref)
                .and_then(|v| v.get(coord))
                .and_then(Option::as_deref)
                .unwrap_or("");
            let _ = writeln!(out, "{axis_name}: {lvl_lbl}");
        }
        let _ = writeln!(out, "{}", format_rval_for_print(val));
    }
    vm.stdout.push_str(&out);
    EvalOutput::invis(x)
}

/// Slices observations `indices_1based` from a `data.frame`, 2-D matrix, or 1-D vector/list.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Source container [`RVal`].
/// * `indices_1based` - 1-based observation indices.
/// * `warns` - Coercion/subsetting warning accumulator.
///
/// # Returns
/// Subsetted [`RVal`].
///
/// # Errors
/// Propagates subsetting errors.
pub(super) fn slice_observations(
    vm: &Vm,
    x: &RVal,
    indices_1based: &[RInteger],
    warns: &mut Vec<&'static str>,
) -> FlowResult<RVal> {
    let idx_val = RVal::int_vec(indices_1based.to_vec());
    if is_data_frame(x) {
        return subset_single_data_frame(
            vm,
            &[
                (None, x.clone()),
                (None, idx_val),
                (None, RVal::MissingArg),
                (Some("drop".to_owned()), RVal::scalar_bool(false)),
            ],
        );
    }
    let is_2d = x
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2);
    if is_2d {
        Ok(eval_subset_single(
            x,
            &[idx_val, RVal::MissingArg],
            false,
            warns,
        )?)
    } else {
        Ok(eval_subset_single(x, &[idx_val], true, warns)?)
    }
}

/// Matches formal parameter `primary_tags[idx]` in `args` using R's exact tag-then-positional rule.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
/// * `primary_tags` - Ordered positional parameter names.
/// * `idx` - 0-based parameter index within `primary_tags`.
///
/// # Returns
/// `Some(&RVal)` if matched, else `None`.
#[must_use]
pub(super) fn match_primary_arg<'a>(
    args: &'a [(Option<String>, RVal)],
    primary_tags: &[&str],
    idx: usize,
) -> Option<&'a RVal> {
    let target_tag = primary_tags.get(idx).copied().unwrap_or("");
    if let Some((_, v)) = args.iter().find(|(t, _)| t.as_deref() == Some(target_tag)) {
        return Some(v);
    }
    let unnamed_pos = primary_tags
        .get(..idx)
        .unwrap_or_default()
        .iter()
        .filter(|&&pt| !args.iter().any(|(t, _)| t.as_deref() == Some(pt)))
        .count();
    args.iter()
        .filter(|(t, _)| t.as_deref().is_none_or(str::is_empty))
        .nth(unnamed_pos)
        .map(|(_, v)| v)
}

/// Collects variadic `...` arguments from `args` after accounting for `primary_tags` and `option_tags`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` argument slice.
/// * `primary_tags` - Ordered positional parameter names prior to `...`.
/// * `option_tags` - Additional named-only formal parameter names to exclude from `...`.
///
/// # Returns
/// Forwarded `(optional_tag, RVal)` vector for `FUN`.
#[must_use]
pub(super) fn collect_forwarded_dots(
    args: &[(Option<String>, RVal)],
    primary_tags: &[&str],
    option_tags: &[&str],
) -> Vec<(Option<String>, RVal)> {
    let consumed_unnamed = primary_tags
        .iter()
        .filter(|&&pt| !args.iter().any(|(t, _)| t.as_deref() == Some(pt)))
        .count();
    let mut unnamed_seen = 0_usize;
    let mut extra = Vec::new();
    for (tag, val) in args {
        if let Some(t) = tag.as_deref().filter(|s| !s.is_empty()) {
            if !primary_tags.contains(&t) && !option_tags.contains(&t) {
                extra.push((Some(t.to_owned()), val.clone()));
            }
        } else {
            unnamed_seen = unnamed_seen.saturating_add(1);
            if unnamed_seen > consumed_unnamed {
                extra.push((None, val.clone()));
            }
        }
    }
    extra
}

/// Invokes a resolved callable `fun` with primary slice `slice_arg` plus any forwarded `extra_args`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `fun` - Prepared callable [`RVal`].
/// * `slice_arg` - Group subset [`RVal`].
/// * `extra_args` - Forwarded `(optional_tag, RVal)` `...` arguments.
/// * `env_id` - Caller lexical environment id.
///
/// # Returns
/// Evaluated [`RVal`].
///
/// # Errors
/// Propagates callback evaluation errors.
pub(super) fn invoke_group_callback(
    vm: &mut Vm,
    fun: &RVal,
    slice_arg: RVal,
    extra_args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    if extra_args.is_empty() {
        return vm.invoke_higher_order_positional(fun, vec![slice_arg], env_id);
    }
    let mut call_args = Vec::with_capacity(extra_args.len().saturating_add(1));
    call_args.push((None, slice_arg));
    call_args.extend(extra_args.iter().cloned());
    Ok(vm
        .invoke_evaluated_callable(fun.clone(), call_args, env_id)?
        .value)
}

/// Extracts string column names from a `data.frame` [`ListBox`].
///
/// # Arguments
/// * `lb` - Underlying `data.frame` [`ListBox`].
///
/// # Returns
/// `Vec<String>` of length `lb.elems.len()`.
#[must_use]
pub(super) fn extract_df_col_names(lb: &ListBox) -> Vec<String> {
    (0..lb.elems.len())
        .map(|j| {
            let fallback = format!("V{}", j.saturating_add(1));
            lb.attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .and_then(Option::clone)
                .unwrap_or(fallback)
        })
        .collect()
}
