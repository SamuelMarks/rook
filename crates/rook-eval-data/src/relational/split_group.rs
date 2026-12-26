// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Group partitioning and functional group reductions (`split*`, `unsplit`, `tapply`, `by*`, `print.by`, `ave`).

pub use super::eval_by_builtin;

use super::factors::{
    FactorParts, build_factor_rval, coerce_to_factor_parts, compute_interaction_factor,
    drop_unused_factor_levels, extract_factor_parts, level_index_of_code,
};
use super::{collect_forwarded_dots, invoke_group_callback, match_primary_arg, slice_observations};
use crate::dataframe::{
    coerce_as_data_frame, column_obs_len, data_frame_dims, is_data_frame, rbind_data_frame,
    subset_single_data_frame,
};
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{combine_c, to_chr_vec, to_int_vec, to_list_elems};
use rook_eval_core::subset::eval_subset_single;
use rook_eval_core::value::{DimNamesList, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_text::hash_index::ByteKeyGroupTable;
use std::collections::BTreeMap;

/// Normalizes a `split` / `unsplit` grouping argument `f` into [`FactorParts`] recycled to `target_len`.
///
/// # Arguments
/// * `f_val` - Grouping factor, vector, or `list`/`data.frame` of factors.
/// * `drop_unused` - Whether unused factor levels are dropped.
/// * `sep` - Level separator when `f_val` is a `list`.
/// * `lex_order` - Lexicographic level ordering flag when `f_val` is a `list`.
/// * `target_len` - Expected observation count (`nrow(x)` or `length(x)`).
///
/// # Returns
/// Normalized [`FactorParts`] of length `target_len`.
///
/// # Errors
/// Returns runtime error if `f_val` is an empty list or empty vector when `target_len > 0`.
fn normalize_split_factor(
    f_val: &RVal,
    drop_unused: bool,
    sep: &str,
    lex_order: bool,
    target_len: usize,
) -> RookResult<FactorParts> {
    let base_fp = if let RVal::List(lb) = f_val {
        if lb.elems.is_empty() {
            return Err(rt_err("'f' must not be an empty list"));
        }
        let mut sub_fps = Vec::with_capacity(lb.elems.len());
        for el in &lb.elems {
            sub_fps.push(coerce_to_factor_parts(el)?);
        }
        let combined = compute_interaction_factor(&sub_fps, drop_unused, sep, lex_order);
        extract_factor_parts(&combined).unwrap_or(FactorParts {
            codes: Vec::new(),
            levels: Vec::new(),
            is_ordered: false,
        })
    } else {
        let fp = coerce_to_factor_parts(f_val)?;
        if drop_unused {
            drop_unused_factor_levels(&fp)
        } else {
            fp
        }
    };

    if base_fp.codes.len() == target_len {
        return Ok(base_fp);
    }
    if target_len == 0 {
        let trimmed = FactorParts {
            codes: Vec::new(),
            levels: base_fp.levels,
            is_ordered: base_fp.is_ordered,
        };
        return Ok(if drop_unused {
            drop_unused_factor_levels(&trimmed)
        } else {
            trimmed
        });
    }
    if base_fp.codes.is_empty() {
        return Err(rt_err("group length is 0 but data length > 0"));
    }
    let recycled_codes: Vec<RInteger> = (0..target_len)
        .map(|i| {
            base_fp
                .codes
                .get(i.checked_rem(base_fp.codes.len()).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA)
        })
        .collect();
    let recycled = FactorParts {
        codes: recycled_codes,
        levels: base_fp.levels,
        is_ordered: base_fp.is_ordered,
    };
    Ok(if drop_unused {
        drop_unused_factor_levels(&recycled)
    } else {
        recycled
    })
}

/// Partitions `0..n_obs` into per-level 1-based index vectors in a single `O(N)` pass.
///
/// # Arguments
/// * `fp` - Normalized [`FactorParts`] of length `n_obs`.
///
/// # Returns
/// `Vec<Vec<RInteger>>` of length `fp.levels.len()`.
#[must_use]
fn partition_factor_indices_1based(fp: &FactorParts) -> Vec<Vec<RInteger>> {
    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(fp.codes.len());
    let mut valid_pos_1based: Vec<RInteger> = Vec::with_capacity(fp.codes.len());
    for (idx0, &code) in fp.codes.iter().enumerate() {
        if let Some(c0) = level_index_of_code(code, fp.levels.len()) {
            let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
            valid_keys.push(ci.to_le_bytes().to_vec());
            let p1 = RInteger::from_finite_i32(i32::try_from(idx0.saturating_add(1)).unwrap_or(1))
                .unwrap_or(RInteger::ONE);
            valid_pos_1based.push(p1);
        }
    }
    let table = ByteKeyGroupTable::partition(&valid_keys);
    let mut per_level = Vec::with_capacity(fp.levels.len());
    for lv_idx in 0..fp.levels.len() {
        let code_i32 = i32::try_from(lv_idx.saturating_add(1)).unwrap_or(1);
        let probe = code_i32.to_le_bytes();
        if let Some(bucket) = table
            .lookup_group(&probe)
            .and_then(|gid| table.buckets.get(gid))
        {
            let gathered = bucket
                .iter()
                .filter_map(|&vi| valid_pos_1based.get(vi).copied())
                .collect();
            per_level.push(gathered);
        } else {
            per_level.push(Vec::new());
        }
    }
    per_level
}

/// Evaluates `split`, `split.default`, or `split.data.frame`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"split"`, `"split.default"`, or `"split.data.frame"`.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Named `list` [`EvalOutput`] mapping each factor level to its partitioned slice.
///
/// # Errors
/// Propagates factor coercion, length mismatch, or S3 method errors.
pub fn eval_split_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
    env_id: u32,
) -> FlowResult {
    let x = Vm::arg_by_tag_or_pos(&args, "x", 0)
        .cloned()
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    if name == "split"
        && x.is_object()
        && let Some((mname, mfn, rem)) = vm.find_s3_op_or_group("split", None, &x, env_id)
    {
        let ctx = S3ActiveContext {
            generic: "split".to_owned(),
            method_name: mname,
            remaining_classes: rem,
            forwarded_args: args,
            search_env: env_id,
        };
        return vm.invoke_s3_method_with_ctx(mfn, ctx);
    }

    let f_val = Vm::arg_by_tag_or_pos(&args, "f", 1)
        .cloned()
        .ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let drop_unused = Vm::arg_by_tag_or_pos(&args, "drop", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);
    let sep_vec = Vm::arg_by_tag_or_pos(&args, "sep", 3).and_then(|v| to_chr_vec(v).ok());
    let sep = sep_vec
        .as_ref()
        .and_then(|v| v.first())
        .and_then(Option::as_deref)
        .unwrap_or(".")
        .to_owned();
    let lex_order = Vm::arg_by_tag_or_pos(&args, "lex.order", 4)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let as_df = name == "split.data.frame" || is_data_frame(&x);
    let x_for_df = if name == "split.data.frame" && !is_data_frame(&x) {
        coerce_as_data_frame(vm, &[(None, x)])?
    } else {
        x
    };
    let n_obs = if as_df {
        data_frame_dims(&x_for_df).map_or(0, |(r, _)| r)
    } else {
        usize::try_from(x_for_df.r_len_u64()).unwrap_or(0)
    };
    let fp = normalize_split_factor(&f_val, drop_unused, &sep, lex_order, n_obs)?;
    let buckets = partition_factor_indices_1based(&fp);

    let mut out_elems = Vec::with_capacity(fp.levels.len());
    let mut warns = Vec::new();
    for idx_vec in buckets {
        let idx_rval = RVal::int_vec(idx_vec);
        let chunk = if as_df {
            subset_single_data_frame(
                vm,
                &[
                    (None, x_for_df.clone()),
                    (None, idx_rval),
                    (None, RVal::MissingArg),
                    (Some("drop".to_owned()), RVal::scalar_bool(false)),
                ],
            )?
        } else {
            let mut s = eval_subset_single(&x_for_df, &[idx_rval], true, &mut warns)?;
            let mut dummy = 0_u64;
            let _ = s.attrs_mut(&mut dummy).map(|at| {
                at.dim = None;
                at.dimnames = None;
            });
            s
        };
        out_elems.push(chunk);
    }
    let out_names: Vec<Option<String>> = fp.levels.into_iter().map(Some).collect();
    Ok(EvalOutput::vis(RVal::list_with_names(
        out_elems,
        Some(out_names),
    )))
}

/// Evaluates `unsplit(value, f, drop = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Reassembled vector, list, or `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates missing-argument, group-length mismatch, or coercion errors.
pub fn eval_unsplit_builtin(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let value = Vm::arg_by_tag_or_pos(args, "value", 0)
        .ok_or_else(|| rt_err("argument \"value\" is missing, with no default"))?;
    let f_val = Vm::arg_by_tag_or_pos(args, "f", 1)
        .ok_or_else(|| rt_err("argument \"f\" is missing, with no default"))?;
    let drop_unused = Vm::arg_by_tag_or_pos(args, "drop", 2)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(false);

    let chunks = to_list_elems(value)?;
    let chunk_names = value.attrs().and_then(|a| a.names.clone());
    let f_len = if let RVal::List(lb) = f_val {
        lb.elems
            .iter()
            .map(|e| usize::try_from(e.r_len_u64()).unwrap_or(0))
            .max()
            .unwrap_or(0)
    } else {
        usize::try_from(f_val.r_len_u64()).unwrap_or(0)
    };
    let fp = normalize_split_factor(f_val, drop_unused, ".", false, f_len)?;

    let mut ordered_chunks: Vec<Option<&RVal>> = Vec::with_capacity(fp.levels.len());
    for (lv_idx, lv_name) in fp.levels.iter().enumerate() {
        let by_name = chunk_names
            .as_ref()
            .and_then(|nms| {
                nms.iter()
                    .position(|o| o.as_deref() == Some(lv_name.as_str()))
            })
            .and_then(|pos| chunks.get(pos));
        ordered_chunks.push(by_name.or_else(|| chunks.get(lv_idx)));
    }

    if !chunks.is_empty() && chunks.iter().all(is_data_frame) {
        return unsplit_data_frames(vm, &ordered_chunks, &fp);
    }
    Ok(EvalOutput::vis(reassemble_unsplit_vectors(
        &chunks,
        &ordered_chunks,
        &fp,
    )?))
}

/// Reassembles non-`data.frame` chunks (vectors, factors, or lists) according to `fp.codes`.
///
/// # Arguments
/// * `chunks` - Original `value` list elements.
/// * `ordered_chunks` - Chunks aligned to `0..fp.levels.len()`.
/// * `fp` - Normalized [`FactorParts`].
///
/// # Returns
/// Reassembled [`RVal`].
///
/// # Errors
/// Propagates list or `c()` coercion errors.
fn reassemble_unsplit_vectors(
    chunks: &[RVal],
    ordered_chunks: &[Option<&RVal>],
    fp: &FactorParts,
) -> RookResult<RVal> {
    let mut unpacked_chunks: Vec<Vec<RVal>> = Vec::with_capacity(ordered_chunks.len());
    let mut unpacked_names: Vec<Option<Vec<Option<String>>>> =
        Vec::with_capacity(ordered_chunks.len());
    for oc in ordered_chunks {
        if let Some(cval) = oc {
            unpacked_chunks.push(to_list_elems(cval)?);
            unpacked_names.push(cval.attrs().and_then(|a| a.names.clone()));
        } else {
            unpacked_chunks.push(Vec::new());
            unpacked_names.push(None);
        }
    }
    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let mut cursors = vec![0_usize; ordered_chunks.len()];
    let mut any_elem_named = false;
    let mut assembled: Vec<(Option<String>, RVal)> = Vec::with_capacity(fp.codes.len());
    for &code in &fp.codes {
        if let Some(lv0) = level_index_of_code(code, unpacked_chunks.len()) {
            let cur = cursors.get(lv0).copied().unwrap_or(0);
            let group_elems = unpacked_chunks.get(lv0).map_or(&[][..], Vec::as_slice);
            let item = group_elems
                .get(cur.checked_rem(group_elems.len().max(1)).unwrap_or(0))
                .unwrap_or(&na_scalar)
                .clone();
            let tag = unpacked_names
                .get(lv0)
                .and_then(Option::as_ref)
                .and_then(|nms| nms.get(cur))
                .cloned()
                .flatten();
            if tag.is_some() {
                any_elem_named = true;
            }
            let _ = cursors
                .get_mut(lv0)
                .map(|c_slot| *c_slot = cur.saturating_add(1));
            assembled.push((tag, item));
        } else {
            assembled.push((None, na_scalar.clone()));
        }
    }
    if chunks.iter().any(|c| matches!(c, RVal::List(_))) {
        let names_opt = any_elem_named.then(|| assembled.iter().map(|(t, _)| t.clone()).collect());
        let elems = assembled.into_iter().map(|(_, v)| v).collect();
        return Ok(RVal::list_with_names(elems, names_opt));
    }
    if let Some(tfp) = chunks.first().and_then(extract_factor_parts)
        && chunks
            .iter()
            .all(|c| extract_factor_parts(c).is_some_and(|p| p.levels == tfp.levels))
    {
        let mut warns = Vec::new();
        let codes_out = assembled
            .iter()
            .map(|(_, item)| {
                to_int_vec(item, &mut warns)
                    .ok()
                    .and_then(|iv| iv.first().copied())
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return Ok(build_factor_rval(FactorParts {
            codes: codes_out,
            levels: tfp.levels,
            is_ordered: tfp.is_ordered,
        }));
    }
    let empty_fallback = RVal::lgl_vec(Vec::new());
    let mut warns = Vec::new();
    if assembled.is_empty() {
        Ok(chunks.first().unwrap_or(&empty_fallback).clone())
    } else {
        combine_c(&assembled, &mut warns)
    }
}

/// Reassembles a list of split `data.frame` chunks according to `fp.codes`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ordered_chunks` - Per-level `data.frame` chunks.
/// * `fp` - Normalized [`FactorParts`].
///
/// # Returns
/// Unsplit `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates `rbind.data.frame` or row-slicing errors.
fn unsplit_data_frames(vm: &Vm, ordered_chunks: &[Option<&RVal>], fp: &FactorParts) -> FlowResult {
    let mut non_empty_args: Vec<(Option<String>, RVal)> = Vec::new();
    let mut chunk_row_offsets: Vec<usize> = Vec::with_capacity(ordered_chunks.len());
    let mut running = 0_usize;
    for oc in ordered_chunks {
        chunk_row_offsets.push(running);
        if let Some(df) = oc {
            let nr = data_frame_dims(df).map_or(0, |(r, _)| r);
            running = running.saturating_add(nr);
            non_empty_args.push((None, (*df).clone()));
        }
    }
    let stacked = rbind_data_frame(vm, &non_empty_args)?;
    let mut cursors = vec![0_usize; ordered_chunks.len()];
    let mut gather_indices = Vec::with_capacity(fp.codes.len());
    for &code in &fp.codes {
        if let Some(lv0) = level_index_of_code(code, ordered_chunks.len()) {
            let cur = cursors.get(lv0).copied().unwrap_or(0);
            let base = chunk_row_offsets.get(lv0).copied().unwrap_or(0);
            let row1 = RInteger::from_finite_i32(
                i32::try_from(base.saturating_add(cur).saturating_add(1)).unwrap_or(1),
            )
            .unwrap_or(RInteger::NA);
            let _ = cursors
                .get_mut(lv0)
                .map(|c_slot| *c_slot = cur.saturating_add(1));
            gather_indices.push(row1);
        } else {
            gather_indices.push(RInteger::NA);
        }
    }
    let reordered = subset_single_data_frame(
        vm,
        &[
            (None, stacked),
            (None, RVal::int_vec(gather_indices)),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ],
    )
    .unwrap_or(RVal::Null);
    Ok(EvalOutput::vis(reordered))
}

/// Evaluates `tapply(X, INDEX, FUN = NULL, ..., default = NA, simplify = TRUE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Multi-way atomic or list array [`RVal`] (or 1-based flat cell index vector when `FUN = NULL`).
///
/// # Errors
/// Propagates empty `INDEX`, mismatched lengths, or callback errors.
pub fn eval_tapply_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let primary = ["X", "INDEX", "FUN"];
    let x = match_primary_arg(args, &primary, 0)
        .ok_or_else(|| rt_err("argument \"X\" is missing, with no default"))?;
    let index_arg = match_primary_arg(args, &primary, 1)
        .ok_or_else(|| rt_err("argument \"INDEX\" is missing, with no default"))?;
    let fun_opt = match_primary_arg(args, &primary, 2)
        .filter(|v| !matches!(v, RVal::Null | RVal::MissingArg))
        .cloned();
    let na_default = RVal::scalar_lgl(RLogical::Na);
    let default_val = Vm::arg_by_tag_or_pos(args, "default", usize::MAX)
        .unwrap_or(&na_default)
        .clone();
    let simplify = Vm::arg_by_tag_or_pos(args, "simplify", usize::MAX)
        .map(|v| vm.eval_scalar_cond(v))
        .transpose()?
        .unwrap_or(true);
    let extra_args = collect_forwarded_dots(args, &["X", "INDEX", "FUN"], &["default", "simplify"]);

    let n_obs = column_obs_len(x);
    let (raw_idx_list, dnn_opt) = if let RVal::List(lb) = index_arg {
        (lb.elems.clone(), lb.attrs.names.clone())
    } else {
        (vec![index_arg.clone()], None)
    };
    if raw_idx_list.is_empty() {
        return Err(rt_err("'INDEX' is of length zero").into());
    }
    let mut factors = Vec::with_capacity(raw_idx_list.len());
    for el in &raw_idx_list {
        let fp = coerce_to_factor_parts(el)?;
        if fp.codes.len() != n_obs {
            return Err(rt_err("arguments must have same length").into());
        }
        factors.push(fp);
    }

    let extents: Vec<usize> = factors.iter().map(|f| f.levels.len()).collect();
    let total_cells = extents.iter().copied().fold(1_usize, usize::saturating_mul);

    let Some(fun_raw) = fun_opt else {
        return Ok(compute_tapply_flat_indices(
            &factors,
            &extents,
            n_obs,
            total_cells,
        ));
    };

    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;
    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(n_obs);
    let (table, valid_pos_1based) =
        partition_tapply_cells(&factors, &extents, n_obs, total_cells, &mut valid_keys);

    let mut cell_results: Vec<Option<RVal>> = Vec::with_capacity(total_cells);
    let mut warns = Vec::new();
    for cell_idx in 0..total_cells {
        let probe = u64::try_from(cell_idx).unwrap_or(0).to_le_bytes();
        if let Some(bucket) = table
            .lookup_group(&probe)
            .and_then(|gid| table.buckets.get(gid))
        {
            let idxs: Vec<RInteger> = bucket
                .iter()
                .filter_map(|&vi| valid_pos_1based.get(vi).copied())
                .collect();
            let sub = slice_observations(vm, x, &idxs, &mut warns)?;
            let val = invoke_group_callback(vm, &fun, sub, &extra_args, env_id)?;
            cell_results.push(Some(val));
        } else {
            cell_results.push(None);
        }
    }

    Ok(assemble_tapply_array(
        cell_results,
        &factors,
        extents,
        (dnn_opt, &default_val, simplify),
        &mut warns,
    )?)
}

/// Computes the 1-based flat cell index vector returned by `tapply(X, INDEX, FUN = NULL)`.
///
/// # Arguments
/// * `factors` - Grouping [`FactorParts`].
/// * `extents` - Per-axis level counts.
/// * `n_obs` - Number of observations.
/// * `total_cells` - Product of `extents`.
///
/// # Returns
/// Integer [`RVal`] of length `n_obs`.
#[must_use]
fn compute_tapply_flat_indices(
    factors: &[FactorParts],
    extents: &[usize],
    n_obs: usize,
    total_cells: usize,
) -> RVal {
    let mut flat_indices = Vec::with_capacity(n_obs);
    for i in 0..n_obs {
        if total_cells == 0 {
            flat_indices.push(RInteger::NA);
            continue;
        }
        let mut flat0 = 0_usize;
        let mut stride = 1_usize;
        let mut has_na = false;
        for (j, fp) in factors.iter().enumerate() {
            let c_ri = fp.codes.get(i).copied().unwrap_or(RInteger::NA);
            if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                flat0 = flat0.saturating_add(c0.saturating_mul(stride));
                stride = stride.saturating_mul(extents.get(j).copied().unwrap_or(1));
            } else {
                has_na = true;
                break;
            }
        }
        if has_na {
            flat_indices.push(RInteger::NA);
        } else {
            let idx1 =
                RInteger::from_finite_i32(i32::try_from(flat0.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::NA);
            flat_indices.push(idx1);
        }
    }
    RVal::int_vec(flat_indices)
}

/// Partitions non-`NA` observation rows into flat multi-way cell buckets for `tapply()`.
///
/// # Arguments
/// * `factors` - Grouping [`FactorParts`].
/// * `extents` - Per-axis level counts.
/// * `n_obs` - Number of observations.
/// * `total_cells` - Product of `extents`.
/// * `valid_keys` - Caller-owned key arena backing [`ByteKeyGroupTable`].
///
/// # Returns
/// `(ByteKeyGroupTable, valid_pos_1based)`.
#[must_use]
fn partition_tapply_cells<'a>(
    factors: &[FactorParts],
    extents: &[usize],
    n_obs: usize,
    total_cells: usize,
    valid_keys: &'a mut Vec<Vec<u8>>,
) -> (ByteKeyGroupTable<'a>, Vec<RInteger>) {
    let mut valid_pos_1based: Vec<RInteger> = Vec::with_capacity(n_obs);
    if total_cells > 0 {
        for i in 0..n_obs {
            let mut flat0 = 0_usize;
            let mut stride = 1_usize;
            let mut has_na = false;
            for (j, fp) in factors.iter().enumerate() {
                let c_ri = fp.codes.get(i).copied().unwrap_or(RInteger::NA);
                if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                    flat0 = flat0.saturating_add(c0.saturating_mul(stride));
                    stride = stride.saturating_mul(extents.get(j).copied().unwrap_or(1));
                } else {
                    has_na = true;
                    break;
                }
            }
            if !has_na {
                valid_keys.push(u64::try_from(flat0).unwrap_or(0).to_le_bytes().to_vec());
                let p1 = RInteger::from_finite_i32(i32::try_from(i.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::ONE);
                valid_pos_1based.push(p1);
            }
        }
    }
    (ByteKeyGroupTable::partition(valid_keys), valid_pos_1based)
}

/// Assembles `tapply()` cell evaluations into a dimensioned atomic or list array [`RVal`].
///
/// # Arguments
/// * `cell_results` - Evaluated cell outputs (`None` for empty cells).
/// * `factors` - Grouping [`FactorParts`].
/// * `extents` - Array dimensions.
/// * `opts` - `(dnn_opt, default_val, simplify)` tuple.
/// * `warns` - Coercion warning accumulator.
///
/// # Returns
/// Dimensioned result [`RVal`].
///
/// # Errors
/// Propagates `combine_c` errors.
fn assemble_tapply_array(
    cell_results: Vec<Option<RVal>>,
    factors: &[FactorParts],
    extents: Vec<usize>,
    opts: (Option<Vec<Option<String>>>, &RVal, bool),
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let (dnn_opt, default_val, simplify) = opts;
    let total_cells = cell_results.len();
    let dimnames: DimNamesList = factors
        .iter()
        .map(|fp| (!fp.levels.is_empty()).then(|| fp.levels.iter().cloned().map(Some).collect()))
        .collect();
    let clean_dn = dimnames.iter().any(Option::is_some).then_some(dimnames);
    let mut custom = BTreeMap::new();
    if let Some(dnn) = dnn_opt
        && dnn
            .iter()
            .any(|o| o.as_deref().is_some_and(|s| !s.is_empty()))
    {
        custom.insert(".dnn".to_owned(), RVal::chr_vec(dnn));
    }

    let can_simplify = simplify
        && cell_results
            .iter()
            .flatten()
            .all(|v| matches!(v, RVal::Atomic(_) | RVal::CompactSeq(..)) && v.r_len_u64() == 1);
    let mut out = if can_simplify {
        if total_cells == 0 {
            RVal::lgl_vec(Vec::new())
        } else {
            let pairs: Vec<(Option<String>, RVal)> = cell_results
                .iter()
                .map(|opt| (None, opt.as_ref().unwrap_or(default_val).clone()))
                .collect();
            combine_c(&pairs, warns)?
        }
    } else {
        let elems: Vec<RVal> = cell_results
            .into_iter()
            .map(|opt| opt.unwrap_or(RVal::Null))
            .collect();
        RVal::list_with_names(elems, None)
    };

    let mut dummy = 0_u64;
    let _ = out.attrs_mut(&mut dummy).map(|at| {
        at.names = None;
        at.dim = Some(extents);
        at.dimnames = clean_dn;
        for (k, v) in custom {
            at.custom.insert(k, v);
        }
    });
    Ok(out)
}

/// Evaluates `ave(x, ..., FUN = mean)` using [`ByteKeyGroupTable::partition`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Group-averaged vector [`RVal`] matching `length(x)` and `names(x)`.
///
/// # Errors
/// Propagates missing `x`, grouping length mismatch, or callback errors.
pub fn eval_ave_builtin(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
    env_id: u32,
) -> FlowResult<RVal> {
    let mut x_opt: Option<RVal> = None;
    let mut fun_opt: Option<RVal> = None;
    let mut groups: Vec<RVal> = Vec::new();
    for (tag, val) in args {
        match tag.as_deref() {
            Some("x") => x_opt = Some(val.clone()),
            Some("FUN") => fun_opt = Some(val.clone()),
            _ => {
                if x_opt.is_none() && tag.as_deref().is_none_or(str::is_empty) {
                    x_opt = Some(val.clone());
                } else {
                    groups.push(val.clone());
                }
            }
        }
    }
    let x = x_opt.ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let fun_raw = fun_opt.unwrap_or_else(|| RVal::Builtin("mean".to_owned()));
    let fun = vm.resolve_and_prepare_higher_order_fun(fun_raw, env_id)?;

    let n = usize::try_from(x.r_len_u64()).unwrap_or(0);
    if n == 0 {
        return Ok(x);
    }
    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let x_names = x.attrs().and_then(|a| a.names.clone());
    let mut warns = Vec::new();

    if groups.is_empty() {
        let agg = vm.invoke_higher_order_positional(&fun, vec![x], env_id)?;
        let agg_elems = to_list_elems(&agg)?;
        let pairs: Vec<(Option<String>, RVal)> = (0..n)
            .map(|i| {
                let tag = x_names.as_ref().and_then(|nm| nm.get(i)).cloned().flatten();
                let v = agg_elems
                    .get(i.checked_rem(agg_elems.len().max(1)).unwrap_or(0))
                    .unwrap_or(&na_scalar)
                    .clone();
                (tag, v)
            })
            .collect();
        return Ok(combine_c(&pairs, &mut warns)?);
    }

    eval_ave_grouped(vm, &x, &groups, &fun, n, env_id)
}

/// Evaluates `ave()` across one or more grouping factors.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x` - Primary data vector [`RVal`].
/// * `groups` - Grouping factor arguments.
/// * `fun` - Prepared aggregation function [`RVal`].
/// * `n` - Length of `x`.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Group-reduced vector [`RVal`].
///
/// # Errors
/// Propagates factor length mismatch or callback evaluation errors.
fn eval_ave_grouped(
    vm: &mut Vm,
    x: &RVal,
    groups: &[RVal],
    fun: &RVal,
    n: usize,
    env_id: u32,
) -> FlowResult<RVal> {
    let mut fps = Vec::with_capacity(groups.len());
    for g in groups {
        let fp = coerce_to_factor_parts(g)?;
        if fp.codes.len() != n {
            return Err(rt_err("grouping factor must have same length as 'x'").into());
        }
        fps.push(fp);
    }

    let na_scalar = RVal::scalar_lgl(RLogical::Na);
    let x_names = x.attrs().and_then(|a| a.names.clone());
    let mut out_slots: Vec<RVal> = to_list_elems(x).unwrap_or_default();
    let mut valid_keys: Vec<Vec<u8>> = Vec::with_capacity(n);
    let mut valid_orig_rows: Vec<usize> = Vec::with_capacity(n);

    for i in 0..n {
        let mut key = Vec::with_capacity(fps.len().saturating_mul(4));
        let mut has_na = false;
        for fp in &fps {
            let c_ri = fp.codes.get(i).copied().unwrap_or(RInteger::NA);
            if let Some(c0) = level_index_of_code(c_ri, fp.levels.len()) {
                let ci = i32::try_from(c0.saturating_add(1)).unwrap_or(1);
                key.extend_from_slice(&ci.to_le_bytes());
            } else {
                has_na = true;
                break;
            }
        }
        if !has_na {
            valid_keys.push(key);
            valid_orig_rows.push(i);
        }
    }

    let mut warns = Vec::new();
    let table = ByteKeyGroupTable::partition(&valid_keys);
    for bucket in &table.buckets {
        let idxs_1based: Vec<RInteger> = bucket
            .iter()
            .filter_map(|&vi| valid_orig_rows.get(vi).copied())
            .map(|orig_i| {
                RInteger::from_finite_i32(i32::try_from(orig_i.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::ONE)
            })
            .collect();
        let sub_x = eval_subset_single(x, &[RVal::int_vec(idxs_1based)], true, &mut warns)?;
        let g_res = vm.invoke_higher_order_positional(fun, vec![sub_x], env_id)?;
        let g_elems = to_list_elems(&g_res)?;
        for (pos_in_b, &vi) in bucket.iter().enumerate() {
            let orig_i = valid_orig_rows.get(vi).copied().unwrap_or(0);
            let replacement = g_elems
                .get(pos_in_b.checked_rem(g_elems.len().max(1)).unwrap_or(0))
                .unwrap_or(&na_scalar)
                .clone();
            let _ = out_slots.get_mut(orig_i).map(|slot| *slot = replacement);
        }
    }

    let pairs: Vec<(Option<String>, RVal)> = out_slots
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            let tag = x_names.as_ref().and_then(|nm| nm.get(i)).cloned().flatten();
            (tag, v)
        })
        .collect();
    Ok(combine_c(&pairs, &mut warns)?)
}
