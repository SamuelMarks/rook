// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `cbind.data.frame`, `rbind.data.frame`, `head`/`tail`, `row.names<-`, and NSE special forms
//! (`with`, `within`, `subset`, `transform`).

pub use super::display_summary::{
    format_data_frame_rval, format_df_column_cells, render_data_frame_for_print,
    render_str_data_frame, summary_data_frame_rval, summary_default_rval,
};
pub use super::duplicated_data_frame_flags;

use super::construct::{character_to_factor, coerce_as_data_frame, construct_data_frame};
use super::populate_data_mask_env;
use super::subset_assign::{assign_column_in_place, subset_single_data_frame};
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::{combine_c, to_chr_vec, to_int_vec, to_lgl_vec, to_list_elems};
use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, as_data_frame_list, build_data_frame_rval, data_frame_dims,
    is_data_frame, make_unique_vec,
};
use rook_eval_core::subset::{apply_subassign_double, eval_subset_single};
use rook_eval_core::value::{
    AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_eval_core::vm::{VarSlot, Vm};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Evaluates `cbind.data.frame(..., deparse.level = 1)` combining tabular and vector inputs horizontally.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Combined `data.frame` [`RVal`].
///
/// # Errors
/// Propagates row-length mismatch errors.
pub fn cbind_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let filtered: Vec<(Option<String>, RVal)> = args
        .iter()
        .filter(|(t, _)| t.as_deref() != Some("deparse.level"))
        .cloned()
        .collect();
    construct_data_frame(vm, &filtered)
}

/// Evaluates `rbind.data.frame(..., make.row.names = TRUE, stringsAsFactors = FALSE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Vertically concatenated `data.frame` [`RVal`].
///
/// # Errors
/// Propagates missing column or type coercion errors.
pub fn rbind_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let mut make_row_names = true;
    let mut strings_as_factors = false;
    for (tag, val) in args {
        match tag.as_deref() {
            Some("make.row.names") => make_row_names = vm.eval_scalar_cond(val)?,
            Some("stringsAsFactors") => strings_as_factors = vm.eval_scalar_cond(val)?,
            _ => {}
        }
    }
    let mut frames: Vec<Rc<ListBox>> = Vec::new();
    for (tag, val) in args {
        if matches!(
            tag.as_deref(),
            Some("deparse.level" | "make.row.names" | "stringsAsFactors")
        ) || matches!(val, RVal::Null)
        {
            continue;
        }
        if let Some(lb) = as_data_frame_list(val) {
            frames.push(Rc::new(lb.clone()));
        } else {
            frames.push(row_like_to_single_row_df(val, strings_as_factors)?);
        }
    }
    let Some(first_lb) = frames.first() else {
        return Ok(build_data_frame_rval(
            Vec::new(),
            Vec::new(),
            &RowNamesStorage::CompactAuto(RowCount::ZERO),
            None,
        ));
    };
    let ncols = first_lb.elems.len();
    let schema_names: Vec<String> = (0..ncols)
        .map(|j| {
            first_lb
                .attrs
                .names
                .as_ref()
                .and_then(|n| n.get(j))
                .and_then(Option::clone)
                .unwrap_or_else(|| format!("V{}", j.saturating_add(1)))
        })
        .collect();

    let (per_col_pieces, out_rn) =
        collect_rbind_column_pieces(&frames, &schema_names, make_row_names)?;

    let mut warns = Vec::new();
    let mut merged_cols = Vec::with_capacity(ncols);
    for pieces in per_col_pieces {
        merged_cols.push(combine_columns_for_rbind(&pieces, &mut warns)?);
    }

    Ok(build_data_frame_rval(
        merged_cols,
        schema_names,
        &out_rn,
        first_lb.attrs.class.clone(),
    ))
}

/// Aligns columns across `frames` against `schema_names` and merges [`RowNamesStorage`].
///
/// # Arguments
/// * `frames` - Stacked `data.frame` [`ListBox`] handles.
/// * `schema_names` - Reference column names from the first `data.frame`.
/// * `make_row_names` - Whether explicit row names are collected and deduplicated.
///
/// # Returns
/// `(per_column_pieces, combined_row_names)`.
///
/// # Errors
/// Returns runtime error if column counts differ across frames.
fn collect_rbind_column_pieces(
    frames: &[Rc<ListBox>],
    schema_names: &[String],
    make_row_names: bool,
) -> RookResult<(Vec<Vec<RVal>>, RowNamesStorage)> {
    let ncols = schema_names.len();
    let mut per_col_pieces: Vec<Vec<RVal>> = vec![Vec::with_capacity(frames.len()); ncols];
    let mut total_rows: usize = 0;
    let mut all_compact_rn = true;
    let mut collected_rn: Vec<String> = Vec::new();

    for flb in frames {
        let f_rn = RowNamesStorage::from_list_box(flb);
        let f_rows = f_rn.row_count().get();
        if !matches!(f_rn, RowNamesStorage::CompactAuto(_)) {
            all_compact_rn = false;
        }
        if make_row_names {
            for r in 0..f_rows {
                collected_rn.push(f_rn.label_at(r));
            }
        }
        total_rows = total_rows.saturating_add(f_rows);

        let f_names = flb.attrs.names.as_deref();
        if flb.elems.len() != ncols {
            return Err(rt_err("numbers of columns of arguments do not match"));
        }
        for ((j, target_nm), bucket) in schema_names
            .iter()
            .enumerate()
            .zip(per_col_pieces.iter_mut())
        {
            let matched_col = if let Some(nms) = f_names
                && nms.iter().any(Option::is_some)
            {
                let pos = nms
                    .iter()
                    .position(|n| n.as_deref() == Some(target_nm.as_str()))
                    .unwrap_or(j);
                flb.elems.get(pos).cloned().unwrap_or(RVal::Null)
            } else {
                flb.elems.get(j).cloned().unwrap_or(RVal::Null)
            };
            bucket.push(matched_col);
        }
    }

    let out_rn = if !make_row_names || all_compact_rn {
        RowNamesStorage::CompactAuto(RowCount::new(total_rows))
    } else {
        RowNamesStorage::ExplicitChr(make_unique_vec(collected_rn, ""))
    };
    Ok((per_col_pieces, out_rn))
}

/// Converts a 1-row `list` or atomic vector passed to `rbind.data.frame` into a 1-row [`ListBox`].
///
/// # Arguments
/// * `val` - Row-like [`RVal`].
/// * `strings_as_factors` - Whether character elements become factors.
///
/// # Returns
/// 1-row `data.frame` [`Rc<ListBox>`].
///
/// # Errors
/// Propagates coercion errors.
fn row_like_to_single_row_df(val: &RVal, strings_as_factors: bool) -> RookResult<Rc<ListBox>> {
    let elems = to_list_elems(val)?;
    let names: Vec<Option<String>> = val.attrs().and_then(|a| a.names.as_ref()).map_or_else(
        || {
            (0..elems.len())
                .map(|i| Some(format!("V{}", i.saturating_add(1))))
                .collect()
        },
        |nms| {
            nms.iter()
                .enumerate()
                .map(|(i, o)| {
                    Some(
                        o.clone()
                            .unwrap_or_else(|| format!("V{}", i.saturating_add(1))),
                    )
                })
                .collect()
        },
    );
    let mut cols = Vec::with_capacity(elems.len());
    for mut el in elems {
        if strings_as_factors && !el.is_object() && el.typeof_str() == "character" {
            el = character_to_factor(&el);
        }
        cols.push(el);
    }
    let nrows = usize::from(!cols.is_empty());
    let mut custom = BTreeMap::new();
    custom.insert(
        "row.names".to_owned(),
        RowNamesStorage::CompactAuto(RowCount::new(nrows)).to_attr_rval(),
    );
    Ok(Rc::new(ListBox {
        elems: cols,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(names),
            dim: None,
            dimnames: None,
            class: Some(vec!["data.frame".to_owned()]),
            custom,
        },
    }))
}

/// Concatenates column segments vertically for `rbind.data.frame`, preserving `"factor"` levels.
///
/// # Arguments
/// * `pieces` - Column slices across stacked `data.frame`s.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Concatenated column [`RVal`].
///
/// # Errors
/// Propagates `combine_c` errors.
fn combine_columns_for_rbind(pieces: &[RVal], warns: &mut Vec<&'static str>) -> RookResult<RVal> {
    let all_factors = pieces.iter().all(|p| {
        p.attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| c.iter().any(|s| s == "factor"))
    });
    if all_factors {
        let mut unified_levels: Vec<String> = Vec::new();
        let mut seen_lv = BTreeSet::new();
        for p in pieces {
            if let Some(lv_val) = p.attrs().and_then(|a| a.custom.get("levels"))
                && let Ok(lvs) = to_chr_vec(lv_val)
            {
                for lv in lvs.into_iter().flatten() {
                    if seen_lv.insert(lv.clone()) {
                        unified_levels.push(lv);
                    }
                }
            }
        }
        let mut lv_map = BTreeMap::new();
        for (idx, lv) in unified_levels.iter().enumerate() {
            let code = i32::try_from(idx.saturating_add(1)).unwrap_or(1);
            lv_map.insert(
                lv.clone(),
                RInteger::from_finite_i32(code).unwrap_or(RInteger::NA),
            );
        }
        let mut out_codes = Vec::new();
        for p in pieces {
            let p_lvs = p
                .attrs()
                .and_then(|a| a.custom.get("levels"))
                .and_then(|v| to_chr_vec(v).ok())
                .unwrap_or_default();
            let ints = to_int_vec(p, warns)?;
            for ri in ints {
                let mapped = ri
                    .to_finite_i32()
                    .and_then(|c| usize::try_from(c).ok())
                    .filter(|&u| u >= 1)
                    .and_then(|u| p_lvs.get(u.saturating_sub(1)))
                    .and_then(Option::as_ref)
                    .and_then(|s| lv_map.get(s).copied())
                    .unwrap_or(RInteger::NA);
                out_codes.push(mapped);
            }
        }
        let mut custom = BTreeMap::new();
        custom.insert(
            "levels".to_owned(),
            RVal::chr_vec(unified_levels.into_iter().map(Some).collect()),
        );
        return Ok(RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(out_codes),
            RAttrs {
                names: None,
                dim: None,
                dimnames: None,
                class: Some(vec!["factor".to_owned()]),
                custom,
            },
        ))));
    }
    let tagged: Vec<(Option<String>, RVal)> = pieces.iter().cloned().map(|v| (None, v)).collect();
    combine_c(&tagged, warns)
}

/// Evaluates `head.data.frame(df, n = 6L)` or `tail.data.frame(df, n = 6L)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `df` - Input `data.frame` [`RVal`].
/// * `n` - Signed row count (`>= 0` selects `n` rows; `< 0` drops `|n|` rows).
/// * `is_head` - `true` for `head`, `false` for `tail`.
///
/// # Returns
/// Row-sliced `data.frame` [`RVal`].
///
/// # Errors
/// Propagates subsetting errors.
pub fn head_tail_data_frame(vm: &Vm, df: &RVal, n: i32, is_head: bool) -> FlowResult<RVal> {
    let nrows = data_frame_dims(df).map_or(0, |(r, _)| r);
    let nrows_i32 = i32::try_from(nrows).unwrap_or(i32::MAX);
    let keep = if n >= 0 {
        usize::try_from(n.min(nrows_i32)).unwrap_or(0)
    } else {
        let drop_cnt = usize::try_from(n.unsigned_abs()).unwrap_or(0);
        nrows.saturating_sub(drop_cnt)
    };
    let row_idxs: Vec<RInteger> = if is_head {
        (1..=keep)
            .map(|i| {
                RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE)
            })
            .collect()
    } else {
        let start = nrows.saturating_sub(keep).saturating_add(1);
        (start..=nrows)
            .map(|i| {
                RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE)
            })
            .collect()
    };
    subset_single_data_frame(
        vm,
        &[
            (None, df.clone()),
            (None, RVal::int_vec(row_idxs)),
            (None, RVal::MissingArg),
            (Some("drop".to_owned()), RVal::scalar_bool(false)),
        ],
    )
}

/// Evaluates `row.names(x) <- value` on a `data.frame` under single-owner COW.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `[x, value]` arguments.
///
/// # Returns
/// Invisible updated `data.frame` [`EvalOutput`].
///
/// # Errors
/// Rejects non-`data.frame` targets, mismatched length, `NA`, or duplicate row names.
pub(super) fn eval_row_names_set(vm: &mut Vm, mut args: Vec<(Option<String>, RVal)>) -> FlowResult {
    let val = args.pop().map_or(RVal::Null, |(_, v)| v);
    let mut x = args.into_iter().next().map_or(RVal::Null, |(_, v)| v);
    let is_df = is_data_frame(&x);
    let RVal::List(rc) = &mut x else {
        return Err(rt_err("attempt to set 'row.names' on a non-data.frame").into());
    };
    if !is_df {
        return Err(rt_err("attempt to set 'row.names' on a non-data.frame").into());
    }
    let nrows = RowNamesStorage::from_list_box(rc).row_count();
    let parsed = RowNamesStorage::parse_validated(&val, nrows)?;
    if Rc::strong_count(rc) > 1 {
        vm.cow_copies = vm.cow_copies.saturating_add(1);
    }
    Rc::make_mut(rc)
        .attrs
        .custom
        .insert("row.names".to_owned(), parsed.to_attr_rval());
    Ok(EvalOutput::invis(x))
}

/// Evaluates NSE tabular special forms (`with`, `within`, `subset`, `transform`).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - `"with"`, `"within"`, `"subset"`, or `"transform"`.
/// * `raw_args` - Unevaluated `(optional_tag, expr)` call arguments.
/// * `caller_env` - Active caller lexical environment id.
///
/// # Returns
/// [`EvalOutput`].
///
/// # Errors
/// Propagates inner expression, condition, or column-selection errors.
pub fn eval_dataframe_nse_special(
    vm: &mut Vm,
    name: &str,
    raw_args: &[(Option<String>, RVal)],
    caller_env: u32,
) -> FlowResult {
    match name {
        "with" => {
            let data_expr = Vm::arg_by_tag_or_pos(raw_args, "data", 0)
                .ok_or_else(|| rt_err("argument \"data\" is missing, with no default"))?;
            let body_expr = Vm::arg_by_tag_or_pos(raw_args, "expr", 1)
                .ok_or_else(|| rt_err("argument \"expr\" is missing, with no default"))?;
            let data_val = vm.eval_expr(data_expr, caller_env)?.value;
            let data_env = populate_data_mask_env(vm, &data_val, caller_env);
            vm.eval_expr(body_expr, data_env)
        }
        "within" => eval_within_nse(vm, raw_args, caller_env),
        "transform" => eval_transform_nse(vm, raw_args, caller_env),
        _ => eval_subset_nse(vm, raw_args, caller_env),
    }
}

/// Evaluates NSE `within(data, expr)` on a `data.frame` or `list`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `raw_args` - Unevaluated `(optional_tag, expr)` arguments.
/// * `caller_env` - Active caller lexical environment id.
///
/// # Returns
/// Updated `data.frame` or `list` [`EvalOutput`].
///
/// # Errors
/// Propagates body evaluation or row-length mismatch errors.
fn eval_within_nse(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    caller_env: u32,
) -> FlowResult {
    let data_expr = Vm::arg_by_tag_or_pos(raw_args, "data", 0)
        .ok_or_else(|| rt_err("argument \"data\" is missing, with no default"))?;
    let body_expr = Vm::arg_by_tag_or_pos(raw_args, "expr", 1)
        .ok_or_else(|| rt_err("argument \"expr\" is missing, with no default"))?;
    let mut data_val = vm.eval_expr(data_expr, caller_env)?.value;
    let RVal::List(orig_lb) = &data_val else {
        return Err(rt_err("'within' requires a 'list' or 'data.frame'").into());
    };
    let orig_names: Vec<String> = orig_lb
        .attrs
        .names
        .as_ref()
        .map_or_default(|nms| nms.iter().flatten().cloned().collect());
    let eval_env = populate_data_mask_env(vm, &data_val, caller_env);
    let _ = vm.eval_expr(body_expr, eval_env)?;

    let post_bindings: BTreeMap<String, RVal> = usize::try_from(eval_env)
        .ok()
        .and_then(|i| vm.envs.get(i))
        .map_or_default(|e| {
            e.bindings
                .iter()
                .filter_map(|(k, vs)| match vs {
                    VarSlot::Eager(v) => Some((k.clone(), v.clone())),
                    VarSlot::Promise { .. }
                    | VarSlot::Missing
                    | VarSlot::Dots(_)
                    | VarSlot::ActiveBinding { .. } => None,
                })
                .collect()
        });

    let is_df = is_data_frame(&data_val);
    for old_nm in &orig_names {
        let updated_or_null = post_bindings.get(old_nm).unwrap_or(&RVal::Null);
        update_or_delete_list_or_df_field(vm, &mut data_val, is_df, old_nm, updated_or_null)?;
    }
    let mut added: Vec<(String, RVal)> = post_bindings
        .into_iter()
        .filter(|(k, v)| !orig_names.contains(k) && !matches!(v, RVal::Null))
        .collect();
    added.reverse();
    for (new_nm, new_v) in added {
        update_or_delete_list_or_df_field(vm, &mut data_val, is_df, &new_nm, &new_v)?;
    }
    Ok(EvalOutput::vis(data_val))
}

/// Evaluates NSE `transform(`_data`, ...)` sequentially updating `eval_env` across tagged mutations.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `raw_args` - Unevaluated `(optional_tag, expr)` arguments.
/// * `caller_env` - Active caller lexical environment id.
///
/// # Returns
/// Transformed `data.frame` [`EvalOutput`].
///
/// # Errors
/// Propagates column expression or row-length mismatch errors.
fn eval_transform_nse(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    caller_env: u32,
) -> FlowResult {
    let data_expr = Vm::arg_by_tag_or_pos(raw_args, "_data", 0)
        .ok_or_else(|| rt_err("argument \"_data\" is missing, with no default"))?;
    let raw_data = vm.eval_expr(data_expr, caller_env)?.value;
    let mut df = if is_data_frame(&raw_data) {
        raw_data
    } else {
        coerce_as_data_frame(vm, &[(None, raw_data)])?
    };
    let eval_env = populate_data_mask_env(vm, &df, caller_env);
    for (idx, (tag_opt, expr)) in raw_args.iter().enumerate() {
        if idx == 0 && tag_opt.as_deref().is_none_or(|t| t == "_data") {
            continue;
        }
        if tag_opt.as_deref() == Some("_data") {
            continue;
        }
        if let Some(col_name) = tag_opt
            && !col_name.is_empty()
        {
            let val = vm.eval_expr(expr, eval_env)?.value;
            assign_column_in_place(
                &mut df,
                &RVal::scalar_str(col_name.clone()),
                &val,
                &mut vm.cow_copies,
            )?;
            if matches!(val, RVal::Null) {
                let _ = usize::try_from(eval_env)
                    .ok()
                    .and_then(|i| vm.envs.get_mut(i))
                    .map(|e| e.bindings.remove(col_name));
            } else {
                vm.set_var(eval_env, col_name.clone(), val);
            }
        }
    }
    Ok(EvalOutput::vis(df))
}

/// Evaluates NSE `subset(x, subset, select, drop = FALSE)` on vectors and `data.frame`s.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `raw_args` - Unevaluated `(optional_tag, expr)` arguments.
/// * `caller_env` - Active caller lexical environment id.
///
/// # Returns
/// Filtered `data.frame` or vector [`EvalOutput`].
///
/// # Errors
/// Propagates predicate, column-selection, or subsetting errors.
fn eval_subset_nse(
    vm: &mut Vm,
    raw_args: &[(Option<String>, RVal)],
    caller_env: u32,
) -> FlowResult {
    let x_expr = Vm::arg_by_tag_or_pos(raw_args, "x", 0)
        .ok_or_else(|| rt_err("argument \"x\" is missing, with no default"))?;
    let x_val = vm.eval_expr(x_expr, caller_env)?.value;
    let subset_expr_opt =
        Vm::arg_by_tag_or_pos(raw_args, "subset", 1).filter(|e| !matches!(e, RVal::MissingArg));
    let select_expr_opt =
        Vm::arg_by_tag_or_pos(raw_args, "select", 2).filter(|e| !matches!(e, RVal::MissingArg));
    let drop_flag = if let Some(d_expr) = Vm::arg_by_tag_or_pos(raw_args, "drop", 3) {
        let dv = vm.eval_expr(d_expr, caller_env)?.value;
        vm.eval_scalar_cond(&dv)?
    } else {
        false
    };

    if !is_data_frame(&x_val) {
        let Some(sub_e) = subset_expr_opt else {
            return Ok(EvalOutput::vis(x_val));
        };
        let pred = vm.eval_expr(sub_e, caller_env)?.value;
        let keep: Vec<RLogical> = to_lgl_vec(&pred)?
            .into_iter()
            .map(|l| {
                if l == RLogical::True {
                    RLogical::True
                } else {
                    RLogical::False
                }
            })
            .collect();
        let mut warns = Vec::new();
        return Ok(EvalOutput::vis(eval_subset_single(
            &x_val,
            &[RVal::lgl_vec(keep)],
            drop_flag,
            &mut warns,
        )?));
    }

    let (nrows, _ncols) = data_frame_dims(&x_val).unwrap_or((0, 0));
    let row_sub = eval_df_subset_predicate(vm, &x_val, subset_expr_opt, nrows, caller_env)?;
    let col_sub = eval_df_select_expr(vm, &x_val, select_expr_opt, caller_env)?;

    Ok(EvalOutput::vis(subset_single_data_frame(
        vm,
        &[
            (None, x_val),
            (None, row_sub),
            (None, col_sub),
            (Some("drop".to_owned()), RVal::scalar_bool(drop_flag)),
        ],
    )?))
}

/// Evaluates `subset` row-filter expression inside `x_val`'s data mask, mapping `NA` to `FALSE`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_val` - Target `data.frame` [`RVal`].
/// * `subset_expr_opt` - Optional unevaluated `subset` predicate.
/// * `nrows` - Number of rows in `x_val`.
/// * `caller_env` - Enclosing lexical environment id.
///
/// # Returns
/// Logical row subscript [`RVal`] or [`RVal::MissingArg`].
///
/// # Errors
/// Propagates predicate evaluation or logical coercion errors.
fn eval_df_subset_predicate(
    vm: &mut Vm,
    x_val: &RVal,
    subset_expr_opt: Option<&RVal>,
    nrows: usize,
    caller_env: u32,
) -> FlowResult<RVal> {
    let Some(sub_e) = subset_expr_opt else {
        return Ok(RVal::MissingArg);
    };
    let mask_env = populate_data_mask_env(vm, x_val, caller_env);
    let pred = vm.eval_expr(sub_e, mask_env)?.value;
    let raw_lgls = to_lgl_vec(&pred)?;
    let keep: Vec<RLogical> = if raw_lgls.len() == 1 {
        let fill = if raw_lgls.first().copied() == Some(RLogical::True) {
            RLogical::True
        } else {
            RLogical::False
        };
        vec![fill; nrows]
    } else {
        raw_lgls
            .into_iter()
            .map(|l| {
                if l == RLogical::True {
                    RLogical::True
                } else {
                    RLogical::False
                }
            })
            .collect()
    };
    Ok(RVal::lgl_vec(keep))
}

/// Evaluates `select` column-index expression inside a 1-based column-name mask environment.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `x_val` - Target `data.frame` [`RVal`].
/// * `select_expr_opt` - Optional unevaluated `select` expression.
/// * `caller_env` - Enclosing lexical environment id.
///
/// # Returns
/// Evaluated column selector [`RVal`] or [`RVal::MissingArg`].
///
/// # Errors
/// Propagates `select` expression evaluation errors.
fn eval_df_select_expr(
    vm: &mut Vm,
    x_val: &RVal,
    select_expr_opt: Option<&RVal>,
    caller_env: u32,
) -> FlowResult<RVal> {
    let Some(sel_e) = select_expr_opt else {
        return Ok(RVal::MissingArg);
    };
    let sel_env = vm.alloc_env(Some(caller_env));
    if let Some(nms) = as_data_frame_list(x_val).and_then(|lb| lb.attrs.names.as_ref()) {
        for (j, opt_nm) in nms.iter().enumerate() {
            if let Some(nm) = opt_nm {
                let j1 = RInteger::from_finite_i32(i32::try_from(j.saturating_add(1)).unwrap_or(1))
                    .unwrap_or(RInteger::ONE);
                vm.set_var(sel_env, nm.clone(), RVal::scalar_int(j1));
            }
        }
    }
    Ok(vm.eval_expr(sel_e, sel_env)?.value)
}

/// Updates or deletes (`val == RVal::Null`) field `key` on a `data.frame` or `list` inside `within()`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `target` - Mutable `data.frame` or `list` [`RVal`].
/// * `is_df` - `true` when `target` is a `data.frame`.
/// * `key` - Element/column name.
/// * `val` - Updated value (`NULL` removes `key`).
///
/// # Returns
/// `Ok(())` once `target` is updated.
///
/// # Errors
/// Propagates `data.frame` row-length validation errors.
fn update_or_delete_list_or_df_field(
    vm: &mut Vm,
    target: &mut RVal,
    is_df: bool,
    key: &str,
    val: &RVal,
) -> RookResult<()> {
    let sel = RVal::scalar_str(key.to_owned());
    if is_df {
        return assign_column_in_place(target, &sel, val, &mut vm.cow_copies);
    }
    let mut warns = Vec::new();
    apply_subassign_double(target, &sel, val, &mut vm.cow_copies, &mut warns)
}
