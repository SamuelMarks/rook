// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tabular and formula `aggregate*()` builtins plus shared grouping and formula helpers.

use super::factors::{
    FactorParts, build_factor_rval, coerce_to_factor_parts, df_listbox_or, extract_factor_parts,
    level_index_of_code,
};
use super::{
    collect_forwarded_dots, extract_df_col_names, invoke_group_callback, match_primary_arg,
};
use crate::dataframe::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, coerce_as_data_frame,
    column_obs_len, is_data_frame, populate_data_mask_env,
};
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{combine_c, to_int_vec, to_lgl_vec};
use rook_eval_core::format::deparse_val;
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_text::hash_index::ByteKeyGroupTable;

/// Evaluates `aggregate`, `aggregate.default`, `aggregate.data.frame`, or `aggregate.formula`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin or S3 method name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Aggregated `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates formula/grouping validation or callback evaluation errors.
pub fn eval_aggregate_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let first = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .or_else(|| Vm::arg_by_tag_or_pos(&args, "formula", 0))
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;

    if name == "aggregate"
        && first.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("aggregate", None, &first, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "aggregate".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    if name == "aggregate.formula" || is_formula_rval(&first) {
        return Ok(EvalOutput::vis(eval_aggregate_formula(
            vm, &first, &args, env_id,
        )?));
    }
    Ok(EvalOutput::vis(eval_aggregate_data_frame_method(
        vm, &first, &args, env_id,
    )?))
}

/// Returns `true` when `val` is an R formula call (`head == Symbol("~")`).
///
/// # Arguments
/// * `val` - Inspected [`RVal`].
///
/// # Returns
/// `true` iff `val` is a `~` call.
#[must_use]
fn is_formula_rval(val: &RVal) -> bool {
    matches!(val, RVal::Call(lc) if matches!(&lc.head, RVal::Symbol(s) if s == "~"))
}

/// Bundled specification for [`run_grouped_dataframe_aggregation`].
struct GroupedDfAggReq<'a> {
    /// Grouping vectors (`len == nrows`).
    group_cols: &'a [RVal],
    /// Output grouping column names.
    group_names: &'a [String],
    /// Value columns to aggregate (`len == nrows`).
    val_cols: &'a [RVal],
    /// Output value column names.
    val_names: &'a [String],
    /// Number of input rows.
    nrows: usize,
    /// Aggregation function [`RVal`].
    fun_raw: RVal,
    /// Forwarded `...` arguments for `FUN`.
    extra_args: &'a [(Option<String>, RVal)],
    /// Collapse length-1 callback outputs to atomic vectors when `true`.
    simplify: bool,
    /// Omit unobserved factor combinations when `true`.
    drop_unused: bool,
    /// Active lexical environment id.
    env_id: u32,
}

/// Evaluates `aggregate.data.frame(x, by, FUN, ..., simplify = TRUE, drop = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_val` - Data vector, matrix, or `data.frame`.
/// * `args` - Full argument slice.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Summary `data.frame` [`RVal`].
///
/// # Errors
/// Propagates invalid `by` list, mismatched lengths, or callback evaluation errors.
fn eval_aggregate_data_frame_method(
    vm: &mut Vm,
    x_val: &RVal,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let primary = ["x", "by", "FUN"];
    let by_val = match_primary_arg(args, &primary, 1)
        .ok_or_else(|| rt_err("argument \"by\" is missing, with no default"))?;
    let RVal::List(by_lb) = by_val else {
        return Err(rt_err("'by' must be a list").into());
    };
    if by_lb.elems.is_empty() {
        return Err(rt_err("'by' must contain at least one grouping element").into());
    }
    let fun_raw = match_primary_arg(args, &primary, 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let simplify = Vm::arg_by_tag_or_pos(args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);

    let extra_args = collect_forwarded_dots(args, &["x", "by", "FUN"], &["simplify", "drop"]);
    let df_x = if is_data_frame(x_val) {
        x_val.clone()
    } else {
        coerce_as_data_frame(vm, &[(None, x_val.clone())])?
    };
    let empty_lb = ListBox {
        elems: Vec::new(),
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs::default(),
    };
    let x_lb = df_listbox_or(&df_x, &empty_lb);
    let nrows = RowNamesStorage::from_list_box(x_lb).row_count().get();
    let group_names: Vec<String> = (0..by_lb.elems.len())
        .map(|j| {
            by_lb
                .attrs
                .names
                .as_ref()
                .and_then(|nms| nms.get(j))
                .and_then(Option::as_deref)
                .filter(|s| !s.is_empty())
                .map_or_else(|| format!("Group.{}", j.saturating_add(1)), str::to_owned)
        })
        .collect();
    let val_names = extract_df_col_names(x_lb);

    run_grouped_dataframe_aggregation(
        vm,
        GroupedDfAggReq {
            group_cols: &by_lb.elems,
            group_names: &group_names,
            val_cols: &x_lb.elems,
            val_names: &val_names,
            nrows,
            fun_raw,
            extra_args: &extra_args,
            simplify,
            drop_unused,
            env_id,
        },
    )
}

/// Evaluates `aggregate.formula(formula, data, FUN, ..., subset, na.action)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `formula_val` - Two-sided `~` formula [`RVal`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active caller environment id.
///
/// # Returns
/// Aggregated `data.frame` [`RVal`].
///
/// # Errors
/// Propagates one-sided formula, missing `FUN`, or column evaluation errors.
fn eval_aggregate_formula(
    vm: &mut Vm,
    formula_val: &RVal,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let RVal::Call(lc) = formula_val else {
        return Err(rt_err("'formula' must be a formula").into());
    };
    if lc.args.len() < 2 {
        return Err(rt_err("'formula' missing left hand side").into());
    }
    let lhs_expr = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
    let rhs_expr = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
    let form_env = if let Some(RVal::Env(eid)) = lc.attrs.custom.get(".Environment") {
        *eid
    } else {
        env_id
    };

    let primary = ["formula", "data", "FUN"];
    let data_opt = match_primary_arg(args, &primary, 1)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let fun_raw = match_primary_arg(args, &primary, 2)
        .cloned()
        .ok_or_else(|| rt_err("argument \"FUN\" is missing, with no default"))?;
    let subset_opt = Vm::arg_by_tag_or_pos(args, "subset", usize::MAX)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg));
    let simplify = Vm::arg_by_tag_or_pos(args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let omit_na = !matches!(
        Vm::arg_by_tag_or_pos(args, "na.action", usize::MAX),
        Some(RVal::Null)
    );
    let extra_args = collect_forwarded_dots(
        args,
        &["formula", "data", "FUN"],
        &["x", "subset", "na.action", "simplify", "drop"],
    );

    let mask_env = data_opt.map_or(form_env, |dv| populate_data_mask_env(vm, dv, form_env));
    let df_cols: Vec<(String, RVal)> = data_opt.and_then(as_data_frame_list).map_or_default(|lb| {
        extract_df_col_names(lb)
            .into_iter()
            .zip(lb.elems.iter().cloned())
            .collect()
    });

    let ((lhs_names, lhs_cols), (rhs_names, rhs_cols)) =
        expand_aggregate_formula_sides(vm, lhs_expr, rhs_expr, &df_cols, mask_env)?;

    let nrows = rhs_cols.first().map_or(0, column_obs_len);
    let keep_rows = resolve_formula_keep_rows(nrows, subset_opt, omit_na, &lhs_cols, &rhs_cols)?;
    let mut warns = Vec::new();
    let idx_rval = RVal::int_vec(keep_rows.clone());
    let filtered_rhs: Vec<RVal> = rhs_cols
        .iter()
        .map(|c| eval_subset_single(c, core::slice::from_ref(&idx_rval), true, &mut warns))
        .collect::<RookResult<_>>()?;
    let filtered_lhs: Vec<RVal> = lhs_cols
        .iter()
        .map(|c| eval_subset_single(c, core::slice::from_ref(&idx_rval), true, &mut warns))
        .collect::<RookResult<_>>()?;

    run_grouped_dataframe_aggregation(
        vm,
        GroupedDfAggReq {
            group_cols: &filtered_rhs,
            group_names: &rhs_names,
            val_cols: &filtered_lhs,
            val_names: &lhs_names,
            nrows: keep_rows.len(),
            fun_raw,
            extra_args: &extra_args,
            simplify,
            drop_unused,
            env_id,
        },
    )
}

/// Evaluated `(names, columns)` pair for one side of an `aggregate.formula` expression.
type FormulaSideCols = (Vec<String>, Vec<RVal>);

/// Evaluates LHS (`y`, `cbind(...)`, or `.`) and RHS (`g1 + g2` or `.`) formula columns in `mask_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `lhs_expr` - Formula LHS expression.
/// * `rhs_expr` - Formula RHS expression.
/// * `df_cols` - Columns of `data` for `.` expansion.
/// * `mask_env` - Populated mask environment id.
///
/// # Returns
/// `(lhs_side, rhs_side)` evaluated column pairs.
///
/// # Errors
/// Propagates empty-variable or expression evaluation errors.
fn expand_aggregate_formula_sides(
    vm: &mut Vm,
    lhs_expr: &RVal,
    rhs_expr: &RVal,
    df_cols: &[(String, RVal)],
    mask_env: u32,
) -> FlowResult<(FormulaSideCols, FormulaSideCols)> {
    let mut raw_rhs_terms = Vec::new();
    collect_plus_terms(rhs_expr, &mut raw_rhs_terms);
    let rhs_has_dot = raw_rhs_terms
        .iter()
        .any(|e| matches!(e, RVal::Symbol(s) if s == "."));
    let lhs_is_dot = matches!(lhs_expr, RVal::Symbol(s) if s == ".");

    let mut lhs_names = Vec::new();
    let mut lhs_cols = Vec::new();
    let mut rhs_names = Vec::new();
    let mut rhs_cols = Vec::new();

    if !rhs_has_dot {
        for term in &raw_rhs_terms {
            rhs_names.push(deparse_val(term));
            rhs_cols.push(vm.eval_expr(term, mask_env)?.value);
        }
    }
    if lhs_is_dot {
        for (cn, col) in df_cols {
            if !rhs_names.iter().any(|rn| rn == cn) {
                lhs_names.push(cn.clone());
                lhs_cols.push(col.clone());
            }
        }
    } else if let RVal::Call(cbind_call) = lhs_expr
        && matches!(&cbind_call.head, RVal::Symbol(s) if s == "cbind")
    {
        for (tag, sub_e) in &cbind_call.args {
            let nm = tag
                .as_deref()
                .filter(|s| !s.is_empty())
                .map_or_else(|| deparse_val(sub_e), str::to_owned);
            lhs_names.push(nm);
            lhs_cols.push(vm.eval_expr(sub_e, mask_env)?.value);
        }
    } else {
        lhs_names.push(deparse_val(lhs_expr));
        lhs_cols.push(vm.eval_expr(lhs_expr, mask_env)?.value);
    }

    if rhs_has_dot {
        for term in &raw_rhs_terms {
            if matches!(term, RVal::Symbol(s) if s == ".") {
                for (cn, col) in df_cols {
                    if !lhs_names.iter().any(|ln| ln == cn) && !rhs_names.iter().any(|rn| rn == cn)
                    {
                        rhs_names.push(cn.clone());
                        rhs_cols.push(col.clone());
                    }
                }
            } else {
                rhs_names.push(deparse_val(term));
                rhs_cols.push(vm.eval_expr(term, mask_env)?.value);
            }
        }
    }
    if rhs_cols.is_empty() || lhs_cols.is_empty() {
        return Err(rt_err("no variables in formula to aggregate").into());
    }
    Ok(((lhs_names, lhs_cols), (rhs_names, rhs_cols)))
}

/// Core shared engine for `aggregate.data.frame` and `aggregate.formula` backed by [`ByteKeyGroupTable`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `req` - [`GroupedDfAggReq`] specification.
///
/// # Returns
/// Aggregated `data.frame` [`RVal`].
///
/// # Errors
/// Propagates length mismatches or callback evaluation errors.
fn run_grouped_dataframe_aggregation(vm: &mut Vm, req: GroupedDfAggReq<'_>) -> FlowResult<RVal> {
    let fun = vm.resolve_and_prepare_higher_order_fun(req.fun_raw, req.env_id)?;
    let k = req.group_cols.len();
    let mut fps = Vec::with_capacity(k);
    for gc in req.group_cols {
        let fp = coerce_to_factor_parts(gc)?;
        if fp.codes.len() != req.nrows {
            return Err(rt_err("arguments must have same length").into());
        }
        fps.push(fp);
    }

    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(req.nrows);
    let (table, valid_orig_rows, ordered_groups) =
        partition_ordered_agg_groups(&fps, req.nrows, req.drop_unused, &mut valid_keys);

    let n_out = ordered_groups.len();
    let mut acc: (Vec<String>, Vec<RVal>, Vec<&'static str>) = (
        Vec::with_capacity(k.saturating_add(req.val_cols.len())),
        Vec::with_capacity(k.saturating_add(req.val_cols.len())),
        Vec::new(),
    );

    materialize_agg_group_columns(
        (req.group_cols, req.group_names, &fps),
        (&table, &valid_orig_rows, &ordered_groups),
        &mut acc,
    );
    let (mut final_names, mut final_cols, mut acc_warns) = acc;

    for (m, vc) in req.val_cols.iter().enumerate() {
        final_names.push(req.val_names.get(m).cloned().unwrap_or_default());
        let col_out = aggregate_single_value_column(
            vm,
            vc,
            &fun,
            (&table, &valid_orig_rows, &ordered_groups),
            (req.extra_args, req.simplify, req.env_id, &mut acc_warns),
        )?;
        final_cols.push(col_out);
    }

    Ok(build_data_frame_rval(
        final_cols,
        final_names,
        &RowNamesStorage::CompactAuto(RowCount::new(n_out)),
        None,
    ))
}

/// Partitioned `(table, valid_orig_rows, ordered_groups)` bundle for `aggregate*()`.
type OrderedAggPartition<'a> = (
    ByteKeyGroupTable<'a>,
    Vec<usize>,
    Vec<(Vec<usize>, Option<usize>)>,
);

/// Partitions `0..nrows` across `fps` and orders output groups so `fps[0]` varies fastest.
///
/// # Arguments
/// * `fps` - Coerced grouping [`FactorParts`].
/// * `nrows` - Number of observations.
/// * `drop_unused` - Omit unobserved Cartesian combinations when `true`.
/// * `valid_keys` - Caller-owned key arena backing [`ByteKeyGroupTable`].
///
/// # Returns
/// [`OrderedAggPartition`].
#[must_use]
fn partition_ordered_agg_groups<'a>(
    fps: &[FactorParts],
    nrows: usize,
    drop_unused: bool,
    valid_keys: &'a mut Vec<Vec<u8>>,
) -> OrderedAggPartition<'a> {
    let k = fps.len();
    let mut valid_orig_rows: Vec<usize> = Vec::with_capacity(nrows);
    let mut valid_code_tuples: Vec<Vec<usize>> = Vec::with_capacity(nrows);
    for r in 0..nrows {
        let mut key = Vec::with_capacity(k.saturating_mul(4));
        let mut tup = Vec::with_capacity(k);
        let mut has_na = false;
        for fp in fps {
            let c_ri = fp.codes.get(r).copied().unwrap_or(RInteger::NA);
            if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                key.extend_from_slice(&ci.to_le_bytes());
                tup.push(c0);
            } else {
                has_na = true;
                break;
            }
        }
        if !has_na {
            valid_keys.push(key);
            valid_orig_rows.push(r);
            valid_code_tuples.push(tup);
        }
    }
    let table = ByteKeyGroupTable::partition(valid_keys);

    let mut ordered_groups: Vec<(Vec<usize>, Option<usize>)> = Vec::new();
    if drop_unused {
        let mut discovered: Vec<(Vec<usize>, Vec<usize>, usize)> = (0..table.group_count())
            .map(|gid| {
                let rep = table.first_rep_indices.get(gid).copied().unwrap_or(0);
                let tup = valid_code_tuples.get(rep).cloned().unwrap_or_default();
                let rev_rank: Vec<usize> = tup.iter().copied().rev().collect();
                (rev_rank, tup, gid)
            })
            .collect();
        discovered.sort_by(|a, b| a.0.cmp(&b.0));
        for (_, tup, gid) in discovered {
            ordered_groups.push((tup, Some(gid)));
        }
    } else {
        let total = fps
            .iter()
            .map(|f| f.levels.len())
            .fold(1_usize, usize::saturating_mul);
        for m in 0..total {
            let mut tup = Vec::with_capacity(k);
            let mut probe = Vec::with_capacity(k.saturating_mul(4));
            let mut rem = m;
            for fp in fps {
                let ext = fp.levels.len().max(1);
                let c0 = rem.checked_rem(ext).unwrap_or(0);
                rem = rem.checked_div(ext).unwrap_or(0);
                tup.push(c0);
                let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                probe.extend_from_slice(&ci.to_le_bytes());
            }
            ordered_groups.push((tup, table.lookup_group(&probe)));
        }
    }
    (table, valid_orig_rows, ordered_groups)
}

/// Partitioned `(table, valid_orig_rows, ordered_groups)` slice views for `aggregate()`.
type AggPartitionSpec<'a> = (
    &'a ByteKeyGroupTable<'a>,
    &'a [usize],
    &'a [(Vec<usize>, Option<usize>)],
);

/// Evaluation context `(extra_args, simplify, env_id, warns)` for `aggregate()` column callbacks.
type AggColumnEvalCtx<'a> = (
    &'a [(Option<String>, RVal)],
    bool,
    u32,
    &'a mut Vec<&'static str>,
);

/// Appends reconstructed grouping key columns preserving input types to `acc`.
///
/// # Arguments
/// * `group_spec` - `(group_cols, group_names, coerced_factor_parts)` tuple.
/// * `part_spec` - `(table, valid_orig_rows, ordered_groups)` partition tuple.
/// * `acc` - Mutable `(out_names, out_cols, warns)` accumulator.
fn materialize_agg_group_columns(
    group_spec: (&[RVal], &[String], &[FactorParts]),
    part_spec: AggPartitionSpec<'_>,
    acc: &mut (Vec<String>, Vec<RVal>, Vec<&'static str>),
) {
    let (group_cols, group_names, fps) = group_spec;
    let (table, valid_orig_rows, ordered_groups) = part_spec;
    for (j, gc) in group_cols.iter().enumerate() {
        acc.0.push(group_names.get(j).cloned().unwrap_or_default());
        if let Some(orig_fp) = extract_factor_parts(gc) {
            let codes = ordered_groups
                .iter()
                .map(|(tup, _)| {
                    let c0 = tup.get(j).copied().unwrap_or(0);
                    RInteger::from_finite_i32(i32::try_from(c0.saturating_add(1)).unwrap_or(1))
                        .unwrap_or(RInteger::NA)
                })
                .collect();
            acc.1.push(build_factor_rval(FactorParts {
                codes,
                levels: orig_fp.levels,
                is_ordered: orig_fp.is_ordered,
            }));
        } else if ordered_groups.iter().all(|(_, g)| g.is_some()) {
            let rep_idxs: Vec<RInteger> = ordered_groups
                .iter()
                .map(|(_, g_opt)| {
                    let gid = g_opt.unwrap_or(0);
                    let vi = table.first_rep_indices.get(gid).copied().unwrap_or(0);
                    let orig_r = valid_orig_rows.get(vi).copied().unwrap_or(0);
                    RInteger::from_finite_i32(i32::try_from(orig_r.saturating_add(1)).unwrap_or(1))
                        .unwrap_or(RInteger::ONE)
                })
                .collect();
            acc.1.push(
                eval_subset_single(gc, &[RVal::int_vec(rep_idxs)], true, &mut acc.2)
                    .unwrap_or(RVal::Null),
            );
        } else {
            let fp_j = fps.get(j);
            let strs: Vec<Option<String>> = ordered_groups
                .iter()
                .map(|(tup, _)| {
                    let c0 = tup.get(j).copied().unwrap_or(0);
                    fp_j.and_then(|f| f.levels.get(c0)).cloned()
                })
                .collect();
            acc.1.push(RVal::chr_vec(strs));
        }
    }
}

/// Aggregates a single value column `vc` across `part_spec` via `fun`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vc` - Value column [`RVal`].
/// * `fun` - Prepared aggregation function [`RVal`].
/// * `part_spec` - `(table, valid_orig_rows, ordered_groups)` partition tuple.
/// * `ctx` - `(extra_args, simplify, env_id, warns)` tuple.
///
/// # Returns
/// Aggregated column [`RVal`].
///
/// # Errors
/// Propagates subsetting or callback evaluation errors.
fn aggregate_single_value_column(
    vm: &mut Vm,
    vc: &RVal,
    fun: &RVal,
    part_spec: AggPartitionSpec<'_>,
    ctx: AggColumnEvalCtx<'_>,
) -> FlowResult<RVal> {
    let (table, valid_orig_rows, ordered_groups) = part_spec;
    let (extra_args, simplify, env_id, warns) = ctx;
    let n_out = ordered_groups.len();
    let mut group_vals: Vec<Option<RVal>> = Vec::with_capacity(n_out);
    for (_, gid_opt) in ordered_groups {
        if let Some(bucket) = gid_opt.and_then(|gid| table.buckets.get(gid)) {
            let idxs_1based: Vec<RInteger> = bucket
                .iter()
                .filter_map(|&vi| valid_orig_rows.get(vi).copied())
                .map(|orig_r| {
                    RInteger::from_finite_i32(i32::try_from(orig_r.saturating_add(1)).unwrap_or(1))
                        .unwrap_or(RInteger::ONE)
                })
                .collect();
            let slice = eval_subset_single(vc, &[RVal::int_vec(idxs_1based)], true, warns)?;
            let v = invoke_group_callback(vm, fun, slice, extra_args, env_id)?;
            group_vals.push(Some(v));
        } else {
            group_vals.push(None);
        }
    }

    let all_scalar = simplify
        && group_vals
            .iter()
            .flatten()
            .all(|v| matches!(v, RVal::Atomic(_) | RVal::CompactSeq(..)) && v.r_len_u64() == 1);
    let na_fill = RVal::scalar_lgl(RLogical::Na);
    if all_scalar {
        if n_out == 0 {
            Ok(eval_subset_single(
                vc,
                &[RVal::int_vec(Vec::new())],
                true,
                warns,
            )?)
        } else {
            let pairs: Vec<(Option<String>, RVal)> = group_vals
                .iter()
                .map(|opt| (None, opt.as_ref().unwrap_or(&na_fill).clone()))
                .collect();
            Ok(combine_c(&pairs, warns).unwrap_or(RVal::Null))
        }
    } else {
        let elems = group_vals
            .iter()
            .map(|opt| opt.as_ref().unwrap_or(&na_fill).clone())
            .collect();
        Ok(RVal::list_with_names(elems, None))
    }
}

/// Flattens `a + b + c` formula expressions into ordered term expressions.
///
/// # Arguments
/// * `expr` - Formula sub-expression [`RVal`].
/// * `out` - Output term accumulator.
pub(super) fn collect_plus_terms(expr: &RVal, out: &mut Vec<RVal>) {
    if let RVal::Call(lc) = expr
        && matches!(&lc.head, RVal::Symbol(s) if s == "+")
        && let [(_, l), (_, r)] = lc.args.as_slice()
    {
        collect_plus_terms(l, out);
        collect_plus_terms(r, out);
        return;
    }
    out.push(expr.clone());
}

/// Computes 1-based row indices kept after applying optional `subset` and `na.omit`.
///
/// # Arguments
/// * `nrows` - Total row count.
/// * `subset_opt` - Optional logical or integer row subset [`RVal`].
/// * `omit_na` - Whether rows containing `NA` in any column are dropped.
/// * `cols_a` - First set of evaluated columns.
/// * `cols_b` - Second set of evaluated columns.
///
/// # Returns
/// 1-based [`RInteger`] vector of retained rows.
///
/// # Errors
/// Propagates invalid `subset` coercion errors.
pub(super) fn resolve_formula_keep_rows(
    nrows: usize,
    subset_opt: Option<&RVal>,
    omit_na: bool,
    cols_a: &[RVal],
    cols_b: &[RVal],
) -> RookResult<Vec<RInteger>> {
    let mut candidate_0based: Vec<usize> = if let Some(sub_v) = subset_opt {
        if matches!(sub_v.typeof_str(), "logical") {
            let lgls = to_lgl_vec(sub_v).unwrap_or_default();
            (0..nrows)
                .filter(|&r| {
                    lgls.get(r.checked_rem(lgls.len().max(1)).unwrap_or(0))
                        .copied()
                        == Some(RLogical::True)
                })
                .collect()
        } else {
            let mut warns = Vec::new();
            let ints = to_int_vec(sub_v, &mut warns)?;
            ints.into_iter()
                .filter_map(RInteger::to_finite_i32)
                .filter(|&i| i >= 1)
                .filter_map(|i| usize::try_from(i.saturating_sub(1)).ok())
                .filter(|&r| r < nrows)
                .collect()
        }
    } else {
        (0..nrows).collect()
    };

    if omit_na {
        let mut row_has_na = vec![false; nrows];
        for col in cols_a.iter().chain(cols_b.iter()) {
            mark_column_na_rows(col, &mut row_has_na);
        }
        candidate_0based.retain(|&r| !row_has_na.get(r).copied().unwrap_or(false));
    }

    Ok(candidate_0based
        .into_iter()
        .map(|r| {
            RInteger::from_finite_i32(i32::try_from(r.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE)
        })
        .collect())
}

/// Marks `row_has_na[r] = true` wherever `col` contains an `NA` (or `NaN`) observation.
///
/// # Arguments
/// * `col` - Inspected column [`RVal`].
/// * `row_has_na` - Mutable per-row boolean mask.
fn mark_column_na_rows(col: &RVal, row_has_na: &mut [bool]) {
    let RVal::Atomic(vb) = col else {
        return;
    };
    match &vb.storage {
        AtomicStorage::Logical(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).copied() == Some(RLogical::Na) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Integer(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(|i| i.is_na()) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Double(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(|d| d.is_na_or_nan()) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Character(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(Option::is_none) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Complex(v) => {
            for (r, slot) in row_has_na.iter_mut().enumerate() {
                if v.get(r).is_some_and(|c| c.is_na()) {
                    *slot = true;
                }
            }
        }
        AtomicStorage::Raw(_) => {}
    }
}
