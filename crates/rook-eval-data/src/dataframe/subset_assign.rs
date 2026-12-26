// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 1-D and 2-D `[.data.frame`, `[[.data.frame`, `$.data.frame`, and single-owner COW `[<-`/`[[<-`/`$<-`.

use super::construct::recycle_column_to_rows;
use rook_core::{RInteger, RLogical};
use rook_error::RookResult;
use rook_eval_core::coerce::to_int_vec;
use rook_eval_core::core_types::{
    RowCount, RowNamesStorage, build_data_frame_rval, data_frame_dims, is_data_frame,
    make_unique_vec,
};
use rook_eval_core::subset::{apply_subassign_single, eval_subset_double, eval_subset_single};
use rook_eval_core::value::{AtomicStorage, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Resolves 1-D column subscripts (`integer`, `double`, `logical`, `character`, or `MissingArg`).
///
/// # Arguments
/// * `sub` - Column subscript [`RVal`].
/// * `ncols` - Number of columns in the `data.frame`.
/// * `col_names` - Column names slice.
///
/// # Returns
/// Ordered 0-based selected column indices.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on undefined column names, `NA` subscripts, mixed signs, or out-of-bounds indices.
pub fn resolve_df_col_indices(
    sub: &RVal,
    ncols: usize,
    col_names: &[Option<String>],
) -> RookResult<Vec<usize>> {
    if matches!(sub, RVal::MissingArg) {
        return Ok((0..ncols).collect());
    }
    if matches!(sub, RVal::Null) {
        return Ok(Vec::new());
    }
    if let RVal::Atomic(vb) = sub
        && let AtomicStorage::Character(chrs) = &vb.storage
    {
        let mut out = Vec::with_capacity(chrs.len());
        for opt_s in chrs {
            let Some(target) = opt_s else {
                return Err(rt_err("undefined columns selected"));
            };
            let pos = col_names
                .iter()
                .position(|n| n.as_deref() == Some(target.as_str()))
                .ok_or_else(|| rt_err(format!("undefined columns selected: '{target}'")))?;
            out.push(pos);
        }
        return Ok(out);
    }
    if let RVal::Atomic(vb) = sub
        && let AtomicStorage::Logical(lgls) = &vb.storage
    {
        return resolve_logical_df_col_indices(lgls, ncols);
    }
    resolve_numeric_df_col_indices(sub, ncols)
}

/// Resolves logical column subscripts against `ncols`.
///
/// # Arguments
/// * `lgls` - Logical subscript slice.
/// * `ncols` - Total number of columns.
///
/// # Returns
/// 0-based selected column indices.
///
/// # Errors
/// Rejects oversized or `NA` logical subscripts.
fn resolve_logical_df_col_indices(lgls: &[RLogical], ncols: usize) -> RookResult<Vec<usize>> {
    if lgls.is_empty() {
        return Ok(Vec::new());
    }
    if lgls.len() > ncols {
        return Err(rt_err("logical subscript too long"));
    }
    let mut out = Vec::new();
    for j in 0..ncols {
        let lv = lgls
            .get(j.checked_rem(lgls.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RLogical::False);
        match lv {
            RLogical::True => out.push(j),
            RLogical::False => {}
            RLogical::Na => return Err(rt_err("undefined columns selected (NA subscript)")),
        }
    }
    Ok(out)
}

/// Resolves integer or double column subscripts against `ncols`.
///
/// # Arguments
/// * `sub` - Numeric column subscript [`RVal`].
/// * `ncols` - Total number of columns.
///
/// # Returns
/// 0-based selected column indices.
///
/// # Errors
/// Rejects `NA`, mixed positive/negative subscripts, or out-of-bounds positive indices.
fn resolve_numeric_df_col_indices(sub: &RVal, ncols: usize) -> RookResult<Vec<usize>> {
    let mut warns = Vec::new();
    let ints = to_int_vec(sub, &mut warns)?;
    let mut has_pos = false;
    let mut has_neg = false;
    let mut raw_vals = Vec::with_capacity(ints.len());
    for ri in ints {
        let v = ri
            .to_finite_i32()
            .ok_or_else(|| rt_err("undefined columns selected (NA index)"))?;
        if v > 0 {
            has_pos = true;
        } else if v < 0 {
            has_neg = true;
        }
        raw_vals.push(v);
    }
    if has_pos && has_neg {
        return Err(rt_err("only 0's may be mixed with negative subscripts"));
    }
    if has_neg {
        let mut drop_set = BTreeSet::new();
        for v in raw_vals {
            if v < 0 {
                let u = usize::try_from(v.unsigned_abs()).unwrap_or(0);
                if u <= ncols {
                    drop_set.insert(u.saturating_sub(1));
                }
            }
        }
        return Ok((0..ncols).filter(|j| !drop_set.contains(j)).collect());
    }
    let mut out = Vec::new();
    for v in raw_vals {
        if v > 0 {
            let u = usize::try_from(v).unwrap_or(usize::MAX);
            if u > ncols {
                return Err(rt_err("undefined columns selected"));
            }
            out.push(u.saturating_sub(1));
        }
    }
    Ok(out)
}

/// Slices a single column vector `col` (`1-D` vector or `2-D` embedded matrix/data.frame) by `row_sub`.
///
/// # Arguments
/// * `col` - Column [`RVal`].
/// * `row_sub` - Row subscript [`RVal`].
///
/// # Returns
/// Row-sliced column [`RVal`].
///
/// # Errors
/// Propagates subsetting errors.
fn slice_column_by_rows(col: &RVal, row_sub: &RVal) -> RookResult<RVal> {
    if matches!(row_sub, RVal::MissingArg) {
        return Ok(col.clone());
    }
    let mut warns = Vec::new();
    if col
        .attrs()
        .and_then(|a| a.dim.as_ref())
        .is_some_and(|d| d.len() == 2)
    {
        eval_subset_single(col, &[row_sub.clone(), RVal::MissingArg], false, &mut warns)
    } else {
        eval_subset_single(col, core::slice::from_ref(row_sub), false, &mut warns)
    }
}

/// Slices [`RowNamesStorage`] by `row_sub` and returns `(normalized_1based_row_sub, new_row_names)`.
///
/// # Arguments
/// * `rn` - Source [`RowNamesStorage`].
/// * `row_sub` - Row subscript [`RVal`].
///
/// # Returns
/// Pair `(normalized_1based_row_sub_for_cols, new_row_names)`.
///
/// # Errors
/// Propagates subscript coercion errors.
fn slice_row_names_and_normalize_sub(
    rn: &RowNamesStorage,
    row_sub: &RVal,
) -> RookResult<(RVal, RowNamesStorage)> {
    if matches!(row_sub, RVal::MissingArg) {
        return Ok((RVal::MissingArg, rn.clone()));
    }
    let nrows = rn.row_count().get();
    if let RVal::Atomic(vb) = row_sub
        && let AtomicStorage::Character(wanted) = &vb.storage
    {
        let mut label_to_idx = BTreeMap::new();
        for i in 0..nrows {
            label_to_idx.insert(rn.label_at(i), i);
        }
        let mut idx_ints = Vec::with_capacity(wanted.len());
        let mut out_labels = Vec::with_capacity(wanted.len());
        for opt_k in wanted {
            if let Some(k) = opt_k
                && let Some(&pos0) = label_to_idx.get(k)
            {
                let i1 = i32::try_from(pos0.saturating_add(1)).unwrap_or(1);
                idx_ints.push(RInteger::from_finite_i32(i1).unwrap_or(RInteger::NA));
                out_labels.push(k.clone());
            } else {
                idx_ints.push(RInteger::NA);
                out_labels.push("NA".to_owned());
            }
        }
        let dedup = make_unique_vec(out_labels, ".");
        return Ok((RVal::int_vec(idx_ints), RowNamesStorage::ExplicitChr(dedup)));
    }

    let probe: Vec<RInteger> = (1..=nrows)
        .map(|i| RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE))
        .collect();
    let mut warns = Vec::new();
    let selected_probe = eval_subset_single(
        &RVal::int_vec(probe),
        core::slice::from_ref(row_sub),
        true,
        &mut warns,
    )?;
    let sel_ints = to_int_vec(&selected_probe, &mut warns).unwrap_or_default();
    if sel_ints.is_empty() {
        return Ok((
            RVal::int_vec(Vec::new()),
            RowNamesStorage::CompactAuto(RowCount::ZERO),
        ));
    }
    let mut raw_labels = Vec::with_capacity(sel_ints.len());
    for &ri in &sel_ints {
        let lbl = ri
            .to_finite_i32()
            .and_then(|pos1| usize::try_from(pos1.saturating_sub(1)).ok())
            .map_or_else(|| "NA".to_owned(), |idx0| rn.label_at(idx0));
        raw_labels.push(lbl);
    }
    let dedup = make_unique_vec(raw_labels, ".");
    Ok((selected_probe, RowNamesStorage::ExplicitChr(dedup)))
}

/// Evaluates `[.data.frame(x, i, j, drop = ...)` supporting 1-arg and 2-arg tabular slicing.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments (`args[0]` is `df`).
///
/// # Returns
/// Sliced `data.frame` or dropped column vector [`RVal`].
///
/// # Errors
/// Propagates undefined column or subscript errors.
pub fn subset_single_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let df = args.first().map_or(&RVal::Null, |(_, v)| v);
    let RVal::List(lb) = df else {
        return Err(rt_err("'[.data.frame' applied to non-list").into());
    };
    let mut drop_opt: Option<bool> = None;
    let mut subs: Vec<&RVal> = Vec::new();
    for (tag, val) in args.iter().skip(1) {
        if tag.as_deref() == Some("drop") {
            drop_opt = Some(vm.eval_scalar_cond(val)?);
        } else {
            subs.push(val);
        }
    }

    let col_names_slice = lb.attrs.names.as_deref().unwrap_or(&[]);
    let ncols = lb.elems.len();
    let rn = RowNamesStorage::from_list_box(lb);
    let classes = lb.attrs.class.clone();

    if subs.is_empty() {
        return Ok(df.clone());
    }

    if subs.len() == 1 {
        let c_sub = subs.first().copied().unwrap_or(&RVal::MissingArg);
        let col_idxs = resolve_df_col_indices(c_sub, ncols, col_names_slice)?;
        let mut out_cols = Vec::with_capacity(col_idxs.len());
        let mut out_names = Vec::with_capacity(col_idxs.len());
        for &j in &col_idxs {
            out_cols.push(lb.elems.get(j).cloned().unwrap_or(RVal::Null));
            out_names.push(
                col_names_slice
                    .get(j)
                    .and_then(Option::clone)
                    .unwrap_or_else(|| format!("V{}", j.saturating_add(1))),
            );
        }
        let dedup_names = make_unique_vec(out_names, ".");
        return Ok(build_data_frame_rval(out_cols, dedup_names, &rn, classes));
    }

    let row_sub = subs.first().copied().unwrap_or(&RVal::MissingArg);
    let col_sub = subs.get(1).copied().unwrap_or(&RVal::MissingArg);
    let col_is_missing = matches!(col_sub, RVal::MissingArg);
    let col_idxs = resolve_df_col_indices(col_sub, ncols, col_names_slice)?;
    let (norm_row_sub, new_rn) = slice_row_names_and_normalize_sub(&rn, row_sub)?;

    let mut out_cols = Vec::with_capacity(col_idxs.len());
    let mut out_names = Vec::with_capacity(col_idxs.len());
    for &j in &col_idxs {
        let orig_col = lb.elems.get(j).unwrap_or(&RVal::Null);
        out_cols.push(slice_column_by_rows(orig_col, &norm_row_sub)?);
        out_names.push(
            col_names_slice
                .get(j)
                .and_then(Option::clone)
                .unwrap_or_else(|| format!("V{}", j.saturating_add(1))),
        );
    }

    let should_drop = drop_opt.unwrap_or(!col_is_missing && out_cols.len() == 1);
    if should_drop && out_cols.len() == 1 {
        return Ok(out_cols.into_iter().next().unwrap_or(RVal::Null));
    }
    let dedup_names = make_unique_vec(out_names, ".");
    Ok(build_data_frame_rval(
        out_cols,
        dedup_names,
        &new_rn,
        classes,
    ))
}

/// Evaluates `[[.data.frame(x, i, j, exact = TRUE)` supporting 1-arg column and 2-arg cell extraction.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Extracted column or cell [`RVal`].
///
/// # Errors
/// Propagates subscript bounds errors.
pub fn subset_double_data_frame(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult<RVal> {
    let df = args.first().map_or(&RVal::Null, |(_, v)| v);
    let mut exact = true;
    let mut subs: Vec<RVal> = Vec::new();
    for (tag, val) in args.iter().skip(1) {
        if tag.as_deref() == Some("exact") {
            exact = vm.eval_scalar_cond(val)?;
        } else {
            subs.push(val.clone());
        }
    }
    let mut warns = Vec::new();
    if subs.len() == 2 {
        let row_sub = subs.first().cloned().unwrap_or(RVal::Null);
        let col_sub = subs.get(1).cloned().unwrap_or(RVal::Null);
        let col = eval_subset_double(df, &[col_sub], exact, &mut warns)?;
        let cell = eval_subset_double(&col, &[row_sub], exact, &mut warns)?;
        return Ok(cell);
    }
    let first_sub = subs.first().cloned().unwrap_or(RVal::Null);
    Ok(eval_subset_double(df, &[first_sub], exact, &mut warns)?)
}

/// Evaluates `$.data.frame(x, name)` with exact match first, then unique prefix match.
///
/// # Arguments
/// * `df` - Receiver `data.frame` [`RVal`].
/// * `field_name` - Requested column name.
///
/// # Returns
/// Matched column [`RVal`] or [`RVal::Null`] when unmatched or ambiguous.
#[must_use]
pub fn dollar_data_frame(df: &RVal, field_name: &str) -> RVal {
    let RVal::List(lb) = df else {
        return RVal::Null;
    };
    let Some(nms) = lb.attrs.names.as_deref() else {
        return RVal::Null;
    };
    if let Some(exact_idx) = nms.iter().position(|n| n.as_deref() == Some(field_name)) {
        return lb.elems.get(exact_idx).cloned().unwrap_or(RVal::Null);
    }
    let mut partial_hit: Option<usize> = None;
    for (idx, opt_n) in nms.iter().enumerate() {
        if let Some(n) = opt_n
            && n.starts_with(field_name)
        {
            if partial_hit.is_some() {
                return RVal::Null;
            }
            partial_hit = Some(idx);
        }
    }
    partial_hit
        .and_then(|idx| lb.elems.get(idx).cloned())
        .unwrap_or(RVal::Null)
}

/// Mutates a single column (`$<-.data.frame` or 1-arg `[[<-.data.frame`) in place under COW.
///
/// # Arguments
/// * `df` - Mutable `data.frame` [`RVal`].
/// * `col_selector` - Column name (`Character(1)`) or 1-based column index.
/// * `rhs` - Replacement column [`RVal`] (`NULL` deletes the column).
/// * `cow_copies` - Session COW copy counter (incremented only when `Rc::strong_count > 1`).
///
/// # Returns
/// `Ok(())` on valid column mutation or deletion.
///
/// # Errors
/// Returns [`rook_error::RookError::DataFrameRowLengthMismatch`] (`E1101`) if `rhs` length mismatches `nrow(df)`.
pub fn assign_column_in_place(
    df: &mut RVal,
    col_selector: &RVal,
    rhs: &RVal,
    cow_copies: &mut u64,
) -> RookResult<()> {
    let nrows = data_frame_dims(df).map_or(0, |(r, _)| r);
    let target_col: Option<RVal> = if matches!(rhs, RVal::Null) {
        None
    } else {
        Some(recycle_column_to_rows(rhs, "value", nrows)?)
    };

    let RVal::List(rc) = df else {
        return Err(rt_err("column assignment applied to non-data.frame"));
    };
    if Rc::strong_count(rc) > 1 {
        *cow_copies = cow_copies.saturating_add(1);
    }
    let lb = Rc::make_mut(rc);
    let ncols = lb.elems.len();
    let names_vec = lb.attrs.names.get_or_insert_with(|| {
        (0..ncols)
            .map(|i| Some(format!("V{}", i.saturating_add(1))))
            .collect()
    });

    if let RVal::Atomic(vb) = col_selector
        && let AtomicStorage::Character(chrs) = &vb.storage
    {
        let key = chrs
            .first()
            .cloned()
            .flatten()
            .ok_or_else(|| rt_err("missing column name in replacement"))?;
        let existing = names_vec
            .iter()
            .position(|n| n.as_deref() == Some(key.as_str()));
        match (existing, target_col) {
            (Some(idx), Some(col_v)) => {
                let _ = lb.elems.get_mut(idx).map(|slot| *slot = col_v);
            }
            (Some(idx), None) => {
                let _ = lb.elems.remove(idx);
                let _ = names_vec.remove(idx);
            }
            (None, Some(col_v)) => {
                lb.elems.push(col_v);
                names_vec.push(Some(key));
            }
            (None, None) => {}
        }
        return Ok(());
    }

    let mut warns = Vec::new();
    let idx1 = to_int_vec(col_selector, &mut warns)?
        .first()
        .and_then(|i| i.to_finite_i32())
        .and_then(|v| usize::try_from(v).ok())
        .filter(|&u| u >= 1)
        .ok_or_else(|| rt_err("invalid column index in '[[<-.data.frame'"))?;
    let idx0 = idx1.saturating_sub(1);

    match target_col {
        Some(col_v) => match idx0.cmp(&ncols) {
            core::cmp::Ordering::Less => {
                let _ = lb.elems.get_mut(idx0).map(|slot| *slot = col_v);
            }
            core::cmp::Ordering::Equal => {
                lb.elems.push(col_v);
                names_vec.push(Some(format!("V{idx1}")));
            }
            core::cmp::Ordering::Greater => {
                return Err(rt_err(
                    "new columns would leave holes after existing columns",
                ));
            }
        },
        None => {
            if idx0 < ncols {
                let _ = lb.elems.remove(idx0);
                let _ = names_vec.remove(idx0);
            }
        }
    }
    Ok(())
}

/// Mutates a 1-D or 2-D slice of `df` (`[<-.data.frame`) in place when uniquely owned.
///
/// # Arguments
/// * `df` - Mutable `data.frame` [`RVal`].
/// * `subs` - `[cols]` (1-arg) or `[rows, cols]` (2-arg) subscript slice.
/// * `rhs` - Replacement [`RVal`] (`NULL` deletes columns when all rows are selected).
/// * `cow_copies` - Session COW copy counter.
///
/// # Returns
/// `Ok(())` on valid tabular subassignment.
///
/// # Errors
/// Propagates subscript or row-length mismatch errors.
pub fn subassign_single_data_frame_in_place(
    df: &mut RVal,
    subs: &[RVal],
    rhs: &RVal,
    cow_copies: &mut u64,
) -> RookResult<()> {
    let (nrows, ncols) = data_frame_dims(df).unwrap_or((0, 0));
    let (row_sub, col_sub) = match subs {
        [only_cols] => (&RVal::MissingArg, only_cols),
        [r_sub, c_sub, ..] => (r_sub, c_sub),
        [] => (&RVal::MissingArg, &RVal::MissingArg),
    };
    if matches!(row_sub, RVal::MissingArg)
        && let RVal::Atomic(vb) = col_sub
        && let AtomicStorage::Character(chrs) = &vb.storage
        && chrs.len() == 1
    {
        return assign_column_in_place(df, col_sub, rhs, cow_copies);
    }

    let RVal::List(rc) = df else {
        return Err(rt_err("'[<-.data.frame' applied to non-list"));
    };

    if matches!(row_sub, RVal::MissingArg) {
        let col_idxs =
            resolve_df_col_indices(col_sub, ncols, rc.attrs.names.as_deref().unwrap_or(&[]))?;
        if matches!(rhs, RVal::Null) {
            if Rc::strong_count(rc) > 1 {
                *cow_copies = cow_copies.saturating_add(1);
            }
            let lb = Rc::make_mut(rc);
            for &j in col_idxs.iter().rev() {
                let _ = lb.elems.remove(j);
                if let Some(ref mut nms) = lb.attrs.names {
                    let _ = nms.remove(j);
                }
            }
            return Ok(());
        }
        let mut updates = Vec::with_capacity(col_idxs.len());
        for (k, &j) in col_idxs.iter().enumerate() {
            updates.push((
                j,
                extract_rhs_col_for_subassign(rhs, k, col_idxs.len(), nrows)?,
            ));
        }
        if Rc::strong_count(rc) > 1 {
            *cow_copies = cow_copies.saturating_add(1);
        }
        let lb = Rc::make_mut(rc);
        for (j, rhs_col) in updates {
            let _ = lb.elems.get_mut(j).map(|slot| *slot = rhs_col);
        }
        return Ok(());
    }

    let (norm_row_sub, col_idxs) = {
        let rn = RowNamesStorage::from_list_box(rc);
        let (norm_r, _) = slice_row_names_and_normalize_sub(&rn, row_sub)?;
        let c_names = rc.attrs.names.as_deref().unwrap_or(&[]);
        let idxs = resolve_df_col_indices(col_sub, ncols, c_names)?;
        (norm_r, idxs)
    };
    let sel_row_len = usize::try_from(norm_row_sub.r_len_u64()).unwrap_or(0);
    if Rc::strong_count(rc) > 1 {
        *cow_copies = cow_copies.saturating_add(1);
    }
    let lb = Rc::make_mut(rc);
    let mut warns = Vec::new();
    for (k, &j) in col_idxs.iter().enumerate() {
        let col_piece = extract_rhs_col_for_subassign(rhs, k, col_idxs.len(), sel_row_len)?;
        let _ = lb
            .elems
            .get_mut(j)
            .map(|col_slot| {
                apply_subassign_single(
                    col_slot,
                    core::slice::from_ref(&norm_row_sub),
                    &col_piece,
                    cow_copies,
                    &mut warns,
                )
            })
            .transpose()?;
    }
    Ok(())
}

/// Extracts the `k`-th column replacement slice from `rhs` (`data.frame`, `list`, or recycled vector).
///
/// # Arguments
/// * `rhs` - Replacement value.
/// * `k` - 0-based index among selected target columns.
/// * `num_target_cols` - Number of target columns being replaced.
/// * `target_rows` - Number of target rows per column.
///
/// # Returns
/// Replacement vector for target column `k`.
///
/// # Errors
/// Propagates length mismatch errors.
fn extract_rhs_col_for_subassign(
    rhs: &RVal,
    k: usize,
    num_target_cols: usize,
    target_rows: usize,
) -> RookResult<RVal> {
    if let RVal::List(rlb) = rhs
        && !rlb.elems.is_empty()
        && (is_data_frame(rhs) || num_target_cols > 1)
    {
        let idx = k.checked_rem(rlb.elems.len()).unwrap_or(0);
        let piece = rlb.elems.get(idx).cloned().unwrap_or(RVal::Null);
        return recycle_column_to_rows(&piece, "value", target_rows);
    }
    let rhs_len = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    if num_target_cols > 1
        && rhs_len == target_rows.saturating_mul(num_target_cols)
        && target_rows > 0
    {
        let start = k.saturating_mul(target_rows).saturating_add(1);
        let end = start.saturating_add(target_rows).saturating_sub(1);
        let idxs: Vec<RInteger> = (start..=end)
            .map(|i| {
                RInteger::from_finite_i32(i32::try_from(i).unwrap_or(1)).unwrap_or(RInteger::ONE)
            })
            .collect();
        let mut warns = Vec::new();
        return eval_subset_single(rhs, &[RVal::int_vec(idxs)], true, &mut warns);
    }
    recycle_column_to_rows(rhs, "value", target_rows)
}
