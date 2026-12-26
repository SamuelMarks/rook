// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Single-owner COW `[<-`, array `[<-`, `[[<-`, and `$<-` subassignment (`rook-eval-core::subset::subassign`).

use super::{numeric_subscripts, resolve_1d_slots, set_fast_scalar_slot, vec_set_scalar_fast};
use crate::coerce::{
    CoerceRank, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec, to_int_vec, to_lgl_vec,
    to_list_elems, to_raw_vec,
};
use crate::core_types::is_sparse_s4;
use crate::ports::default_domain_ports;
use crate::value::{AtomicStorage, LangCall, ListBox, RVal, VecBox, rt_err};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use std::collections::BTreeSet;
use std::rc::Rc;

/// Attempts zero-copy scalar replacement `target[idx_one] <- rhs` on matching `Integer`/`Double` vectors.
///
/// # Arguments
/// * `target` - Mutable target container [`RVal`].
/// * `idx_one` - Single subscript [`RVal`].
/// * `rhs` - Replacement scalar [`RVal`].
/// * `cow_copies` - COW copy counter.
///
/// # Returns
/// `true` when applied via the fast path, `false` otherwise.
fn try_subassign_scalar_fast(
    target: &mut RVal,
    idx_one: &RVal,
    rhs: &RVal,
    cow_copies: &mut u64,
) -> bool {
    if vec_set_scalar_fast(target, idx_one, rhs, cow_copies) {
        return true;
    }
    let (RVal::Atomic(rc), RVal::Atomic(rhs_vb)) = (target, rhs) else {
        return false;
    };
    if rhs_vb.storage.len() != 1 {
        return false;
    }
    let scalar_idx = if let RVal::Atomic(ivb) = idx_one {
        match &ivb.storage {
            AtomicStorage::Integer(v) if v.len() == 1 => {
                v.first().and_then(|i| i.to_finite_i32()).map(i64::from)
            }
            AtomicStorage::Double(v) if v.len() == 1 => v.first().and_then(|d| {
                (!d.is_na_or_nan() && !d.is_infinite())
                    .then(|| format!("{:.0}", d.to_f64().trunc()).parse::<i64>().ok())
                    .flatten()
            }),
            AtomicStorage::Raw(_)
            | AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Double(_)
            | AtomicStorage::Complex(_)
            | AtomicStorage::Character(_) => None,
        }
    } else {
        None
    };
    let zb = usize::try_from(scalar_idx.unwrap_or(0).saturating_sub(1)).unwrap_or(usize::MAX);
    if scalar_idx.is_some_and(|k| k >= 1)
        && zb < rc.storage.len()
        && matches!(
            (&rc.storage, &rhs_vb.storage),
            (AtomicStorage::Integer(_), AtomicStorage::Integer(_))
                | (AtomicStorage::Double(_), AtomicStorage::Double(_))
        )
    {
        if Rc::strong_count(rc) > 1 {
            *cow_copies = cow_copies.saturating_add(1);
        }
        let vb = Rc::make_mut(rc);
        set_fast_scalar_slot(&mut vb.storage, zb, &rhs_vb.storage);
        return true;
    }
    false
}

/// Applies multi-dimensional array subassignment `m[i, j, ...] <- rhs`.
///
/// # Arguments
/// * `target` - Mutable target array [`RVal`].
/// * `dims` - Array extents (`dims.len() >= 2`).
/// * `subscripts` - Per-axis subscript slice (`subscripts.len() == dims.len()`).
/// * `rhs` - Replacement value.
/// * `cow_copies` - COW copy counter.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` once `target` is mutated.
///
/// # Errors
/// Propagates `NA` subscript, out-of-bounds, or replacement length errors.
fn apply_subassign_multi_dim(
    target: &mut RVal,
    dims: &[usize],
    subscripts: &[RVal],
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let mut axis_indices = Vec::with_capacity(dims.len());
    let src_dn = target.attrs().and_then(|a| a.dimnames.clone());
    for (ax, (&dlen, sub)) in dims.iter().zip(subscripts).enumerate() {
        let ax_nms = src_dn
            .as_ref()
            .and_then(|dn| dn.get(ax))
            .and_then(Option::as_deref);
        let slots = resolve_1d_slots(sub, dlen, ax_nms, true, warns)?;
        let mut pos_vec = Vec::with_capacity(slots.len());
        for s in slots {
            let Some(p) = s.pos else {
                return Err(rt_err("NAs are not allowed in subscripted assignments"));
            };
            pos_vec.push(p);
        }
        axis_indices.push(pos_vec);
    }
    let mut strides = Vec::with_capacity(dims.len());
    let mut st: usize = 1;
    for &d in dims {
        strides.push(st);
        st = st.saturating_mul(d);
    }
    let total_sel: usize = axis_indices
        .iter()
        .map(Vec::len)
        .fold(1_usize, usize::saturating_mul);
    let mut flat_positions = Vec::with_capacity(total_sel);
    for lin in 0..total_sel {
        let mut rem = lin;
        let mut off: usize = 0;
        for (ax, ax_p) in axis_indices.iter().enumerate() {
            let ext = ax_p.len().max(1);
            let c = rem.checked_rem(ext).unwrap_or(0);
            rem = rem.checked_div(ext).unwrap_or(0);
            let p = ax_p.get(c).copied().unwrap_or(0);
            off = off.saturating_add(p.saturating_mul(strides.get(ax).copied().unwrap_or(1)));
        }
        flat_positions.push((off, None));
    }
    write_positions_into_target(target, &flat_positions, rhs, cow_copies, warns)
}

/// Applies single-bracket subassignment (`target[subscripts] <- rhs`) with zero-copy single-owner fast paths.
///
/// # Arguments
/// * `target` - Mutable target [`RVal`] (uniquely owned when `Rc::strong_count == 1`).
/// * `subscripts` - Subscript arguments.
/// * `rhs` - Replacement value.
/// * `cow_copies` - COW copy counter incremented iff `strong_count > 1`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` once `target` is updated.
///
/// # Errors
/// Propagates subscript, recycling, or type errors.
pub fn apply_subassign_single(
    target: &mut RVal,
    subscripts: &[RVal],
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    if is_sparse_s4(target) {
        return default_domain_ports()
            .stats
            .apply_sparse_subassign(target, subscripts, rhs, cow_copies, warns);
    }
    if let [idx_one] = subscripts
        && try_subassign_scalar_fast(target, idx_one, rhs, cow_copies)
    {
        return Ok(());
    }

    if matches!(target, RVal::Null) {
        if matches!(rhs, RVal::Null) {
            return Ok(());
        }
        *target = RVal::list_with_names(Vec::new(), None);
    }

    if let Some(dims) = target.attrs().and_then(|a| a.dim.clone())
        && subscripts.len() == dims.len()
        && dims.len() >= 2
    {
        return apply_subassign_multi_dim(target, &dims, subscripts, rhs, cow_copies, warns);
    }

    if subscripts.len() > 1 {
        return Err(rt_err("incorrect number of subscripts on matrix/vector"));
    }
    let idx = subscripts.first().unwrap_or(&RVal::MissingArg);
    let base_len = usize::try_from(target.r_len_u64()).unwrap_or(0);

    if let RVal::List(rc) = target
        && matches!(rhs, RVal::Null)
    {
        let base_names = rc.attrs.names.clone();
        let slots = resolve_1d_slots(idx, base_len, base_names.as_deref(), false, warns)?;
        let del_set: BTreeSet<usize> = slots.into_iter().filter_map(|s| s.pos).collect();
        if Rc::strong_count(rc) > 1 {
            *cow_copies = cow_copies.saturating_add(1);
        }
        let lb = Rc::make_mut(rc);
        lb.elems = lb
            .elems
            .iter()
            .enumerate()
            .filter(|(i, _)| !del_set.contains(i))
            .map(|(_, e)| e.clone())
            .collect();
        if let Some(nms) = &mut lb.attrs.names {
            *nms = nms
                .iter()
                .enumerate()
                .filter(|(i, _)| !del_set.contains(i))
                .map(|(_, n)| n.clone())
                .collect();
        }
        return Ok(());
    }

    let positions = resolve_subassign_positions(target, idx, base_len, warns)?;
    write_positions_into_target(target, &positions, rhs, cow_copies, warns)
}

/// Resolves numeric 1-D target `(zero_based_index, None)` pairs for `[<-`.
///
/// # Arguments
/// * `idx` - Numeric subscript [`RVal`].
/// * `base_len` - Current length of `target`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vector of `(zero_based_pos, None)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on mixed signs or `NA` subscripts.
fn resolve_subassign_numeric_positions(
    idx: &RVal,
    base_len: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<(usize, Option<String>)>> {
    let nums = numeric_subscripts(idx, warns)?;
    let any_neg = nums.iter().any(|x| x.is_some_and(|n| n < 0));
    let any_pos_or_na = nums.iter().any(|x| x.is_none_or(|n| n > 0));
    if any_neg && any_pos_or_na {
        return Err(rt_err("only 0's may be mixed with negative subscripts"));
    }
    if any_neg {
        let mut excl = BTreeSet::new();
        for n in nums.into_iter().flatten() {
            let zb = usize::try_from(n.saturating_neg().saturating_sub(1)).unwrap_or(usize::MAX);
            excl.insert(zb);
        }
        return Ok((0..base_len)
            .filter(|p| !excl.contains(p))
            .map(|p| (p, None))
            .collect());
    }
    let mut out = Vec::with_capacity(nums.len());
    for item in nums {
        match item {
            Some(0) => {}
            None => return Err(rt_err("NAs are not allowed in subscripted assignments")),
            Some(k) => out.push((usize::try_from(k.saturating_sub(1)).unwrap_or(0), None)),
        }
    }
    Ok(out)
}

/// Resolves 1-D target `(zero_based_index, optional_new_name)` pairs for `[<-` (including OOB extension).
///
/// # Arguments
/// * `target` - Target vector/list.
/// * `idx` - Subscript [`RVal`].
/// * `base_len` - Current length of `target`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vector of `(zero_based_pos, optional_new_name)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on `NA` subscripts or mixed signs.
fn resolve_subassign_positions(
    target: &RVal,
    idx: &RVal,
    base_len: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<(usize, Option<String>)>> {
    if matches!(idx, RVal::MissingArg) {
        return Ok((0..base_len).map(|p| (p, None)).collect());
    }
    if matches!(idx, RVal::Null) {
        return Ok(Vec::new());
    }
    match rank_of(idx)? {
        CoerceRank::Character => {
            let keys = to_chr_vec(idx).unwrap_or_default();
            let mut cur_names = target
                .attrs()
                .and_then(|a| a.names.clone())
                .unwrap_or_else(|| vec![Some(String::new()); base_len]);
            let mut next_len = base_len;
            let mut out = Vec::with_capacity(keys.len());
            for key_opt in keys {
                let Some(k) = key_opt else {
                    return Err(rt_err("NAs are not allowed in subscripted assignments"));
                };
                if let Some(pos) = cur_names
                    .iter()
                    .position(|c| c.as_deref() == Some(k.as_str()))
                {
                    out.push((pos, None));
                } else {
                    let pos = next_len;
                    next_len = next_len.saturating_add(1);
                    cur_names.push(Some(k.clone()));
                    out.push((pos, Some(k)));
                }
            }
            Ok(out)
        }
        CoerceRank::Logical => {
            let mask = to_lgl_vec(idx).unwrap_or_default();
            if mask.is_empty() {
                return Ok(Vec::new());
            }
            let total = base_len.max(mask.len());
            let mut out = Vec::new();
            for p in 0..total {
                match mask
                    .get(p.checked_rem(mask.len()).unwrap_or(0))
                    .copied()
                    .unwrap_or(RLogical::Na)
                {
                    RLogical::False => {}
                    RLogical::True => out.push((p, None)),
                    RLogical::Na => {
                        return Err(rt_err("NAs are not allowed in subscripted assignments"));
                    }
                }
            }
            Ok(out)
        }
        CoerceRank::Null
        | CoerceRank::Raw
        | CoerceRank::Integer
        | CoerceRank::Double
        | CoerceRank::Complex
        | CoerceRank::List
        | CoerceRank::Expression => resolve_subassign_numeric_positions(idx, base_len, warns),
    }
}

/// Writes recycled list elements from `rhs` into `target` at `positions` (promoting to `List` if needed).
///
/// # Arguments
/// * `target` - Mutable target [`RVal`].
/// * `positions` - Target `(zero_based_index, optional_new_name)` pairs.
/// * `rhs` - Replacement value (`rhs_len >= 1`).
/// * `new_len` - Resized length (`>= cur_len`).
/// * `cow_copies` - COW copy counter.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates list coercion errors.
fn write_positions_into_list(
    target: &mut RVal,
    positions: &[(usize, Option<String>)],
    rhs: &RVal,
    new_len: usize,
    cow_copies: &mut u64,
) -> RookResult<()> {
    let cur_len = usize::try_from(target.r_len_u64()).unwrap_or(0);
    let rhs_len = usize::try_from(rhs.r_len_u64()).unwrap_or(1);
    let mut elems = to_list_elems(target)?;
    if elems.len() < new_len {
        elems.resize(new_len, RVal::Null);
    }
    let rhs_elems = to_list_elems(rhs)?;
    let mut names = target.attrs().and_then(|a| a.names.clone());
    if positions.iter().any(|(_, nm)| nm.is_some()) && names.is_none() {
        names = Some(vec![Some(String::new()); cur_len]);
    }
    if let Some(nms) = &mut names
        && nms.len() < new_len
    {
        nms.resize(new_len, Some(String::new()));
    }
    for (idx, (pos, new_nm)) in positions.iter().enumerate() {
        let item = rhs_elems
            .get(idx.checked_rem(rhs_len).unwrap_or(0))
            .cloned()
            .unwrap_or(RVal::Null);
        let _ = elems.get_mut(*pos).map(|slot| *slot = item);
        if let (Some(nm), Some(nms)) = (new_nm, &mut names) {
            let _ = nms.get_mut(*pos).map(|nslot| *nslot = Some(nm.clone()));
        }
    }
    if let RVal::List(rc) = target {
        if Rc::strong_count(rc) > 1 {
            *cow_copies = cow_copies.saturating_add(1);
        }
        let lb = Rc::make_mut(rc);
        lb.elems = elems;
        lb.attrs.names = names;
    } else {
        *target = RVal::list_with_names(elems, names);
    }
    Ok(())
}

/// Scatters recycled `src` elements into `dst` at `positions`, extending `dst` with `pad` to `new_len`.
///
/// # Arguments
/// * `dst` - Mutable destination vector.
/// * `positions` - Target `(zero_based_index, optional_new_name)` pairs.
/// * `src` - Coerced replacement elements.
/// * `rhs_len` - Logical replacement length (`>= 1`).
/// * `new_len` - Resized length (`>= dst.len()`).
/// * `pad` - Padding sentinel for newly extended positions.
fn scatter_recycled_slice<T: Clone>(
    dst: &mut Vec<T>,
    positions: &[(usize, Option<String>)],
    src: &[T],
    rhs_len: usize,
    new_len: usize,
    pad: T,
) {
    if dst.len() < new_len {
        dst.resize(new_len, pad.clone());
    }
    for (i, (pos, _)) in positions.iter().enumerate() {
        let val = src
            .get(i.checked_rem(rhs_len).unwrap_or(0))
            .unwrap_or(&pad)
            .clone();
        let _ = dst.get_mut(*pos).map(|slot| *slot = val);
    }
}

/// Writes recycled atomic elements from `rhs` into `storage` at `positions`, auto-extending to `new_len`.
///
/// # Arguments
/// * `storage` - Mutable destination [`AtomicStorage`].
/// * `positions` - Target `(zero_based_index, optional_new_name)` pairs.
/// * `rhs` - Replacement value (`rhs_len >= 1`).
/// * `new_len` - Resized output length.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates element coercion errors.
fn scatter_into_atomic_storage(
    storage: &mut AtomicStorage,
    positions: &[(usize, Option<String>)],
    rhs: &RVal,
    new_len: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    let rhs_len = usize::try_from(rhs.r_len_u64()).unwrap_or(1);
    match storage {
        AtomicStorage::Raw(dst) => {
            let rv = to_raw_vec(rhs, warns).unwrap_or_default();
            scatter_recycled_slice(dst, positions, &rv, rhs_len, new_len, 0);
        }
        AtomicStorage::Logical(dst) => {
            let rv = to_lgl_vec(rhs).unwrap_or_default();
            scatter_recycled_slice(dst, positions, &rv, rhs_len, new_len, RLogical::Na);
        }
        AtomicStorage::Integer(dst) => {
            let rv = to_int_vec(rhs, warns)?;
            scatter_recycled_slice(dst, positions, &rv, rhs_len, new_len, RInteger::NA);
        }
        AtomicStorage::Double(dst) => {
            let rv = to_dbl_vec(rhs, warns)?;
            scatter_recycled_slice(dst, positions, &rv, rhs_len, new_len, RDouble::NA);
        }
        AtomicStorage::Complex(dst) => {
            let rv = to_cplx_vec(rhs, warns)?;
            scatter_recycled_slice(dst, positions, &rv, rhs_len, new_len, RComplex::NA);
        }
        AtomicStorage::Character(dst) => {
            let rv = to_chr_vec(rhs)?;
            scatter_recycled_slice(dst, positions, &rv, rhs_len, new_len, None);
        }
    }
    Ok(())
}

/// Writes recycled `rhs` into `target` at `positions`, auto-extending with `NA` and promoting types if needed.
///
/// # Arguments
/// * `target` - Mutable target [`RVal`].
/// * `positions` - Target `(zero_based_index, optional_new_name)` pairs.
/// * `rhs` - Replacement value.
/// * `cow_copies` - COW copy counter.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` once `target` is updated.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on empty replacement for non-empty selection.
fn write_positions_into_target(
    target: &mut RVal,
    positions: &[(usize, Option<String>)],
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    if positions.is_empty() {
        return Ok(());
    }
    let rhs_len = usize::try_from(rhs.r_len_u64()).unwrap_or(0);
    if rhs_len == 0 {
        return Err(rt_err("replacement has length zero"));
    }
    if positions.len().checked_rem(rhs_len).unwrap_or(0) != 0 {
        warns.push("number of items to replace is not a multiple of replacement length");
    }

    let cur_len = usize::try_from(target.r_len_u64()).unwrap_or(0);
    let max_pos = positions.iter().map(|(p, _)| *p).max().unwrap_or(0);
    let new_len = cur_len.max(max_pos.saturating_add(1));

    let t_rank = rank_of(target)?;
    let r_rank = rank_of(rhs)?;
    let promoted = t_rank.max(r_rank);

    if promoted >= CoerceRank::List {
        return write_positions_into_list(target, positions, rhs, new_len, cow_copies);
    }

    if promoted > t_rank || matches!(target, RVal::CompactSeq(..)) {
        let existing_attrs = target.attrs().cloned().unwrap_or_default();
        let promoted_storage = match promoted {
            CoerceRank::Raw | CoerceRank::Logical => {
                AtomicStorage::Logical(to_lgl_vec(target).unwrap_or_default())
            }
            CoerceRank::Integer => AtomicStorage::Integer(to_int_vec(target, warns)?),
            CoerceRank::Double => AtomicStorage::Double(to_dbl_vec(target, warns)?),
            CoerceRank::Complex => AtomicStorage::Complex(to_cplx_vec(target, warns)?),
            CoerceRank::Null
            | CoerceRank::Character
            | CoerceRank::List
            | CoerceRank::Expression => AtomicStorage::Character(to_chr_vec(target)?),
        };
        *target = RVal::Atomic(Rc::new(VecBox::new(promoted_storage, existing_attrs)));
    }

    target.make_atomic_mut(cow_copies).and_then(|vb| {
        if positions.iter().any(|(_, nm)| nm.is_some()) && vb.attrs.names.is_none() {
            vb.attrs.names = Some(vec![Some(String::new()); cur_len]);
        }
        if let Some(nms) = &mut vb.attrs.names
            && nms.len() < new_len
        {
            let pad = positions
                .iter()
                .all(|(_, nm)| nm.is_none())
                .then_some(String::new());
            nms.resize(new_len, pad);
        }
        for (pos, new_nm) in positions {
            if let (Some(nm), Some(nms)) = (new_nm, &mut vb.attrs.names) {
                let _ = nms.get_mut(*pos).map(|nslot| *nslot = Some(nm.clone()));
            }
        }
        scatter_into_atomic_storage(&mut vb.storage, positions, rhs, new_len, warns)
    })
}

/// Applies `[[<-` or `$<-` mutation onto a [`ListBox`] handle.
///
/// # Arguments
/// * `rc` - Mutable shared [`ListBox`] handle.
/// * `idx` - Single character or numeric index.
/// * `rhs` - Replacement [`RVal`] (`NULL` deletes the slot).
/// * `cow_copies` - COW copy counter.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` on completion.
///
/// # Errors
/// Propagates invalid subscript errors.
fn subassign_double_into_list(
    rc: &mut Rc<ListBox>,
    idx: &RVal,
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    if Rc::strong_count(rc) > 1 {
        *cow_copies = cow_copies.saturating_add(1);
    }
    let lb = Rc::make_mut(rc);
    if matches!(rank_of(idx)?, CoerceRank::Character) {
        let keys = to_chr_vec(idx).unwrap_or_default();
        let [Some(key)] = keys.as_slice() else {
            return Err(rt_err("invalid subscript"));
        };
        let existing = lb
            .attrs
            .names
            .as_ref()
            .and_then(|nms| nms.iter().position(|c| c.as_deref() == Some(key.as_str())));
        if matches!(rhs, RVal::Null) {
            if let Some(pos) = existing {
                lb.elems.remove(pos);
                let _ = lb.attrs.names.as_mut().map(|nms| nms.remove(pos));
            }
            return Ok(());
        }
        if let Some(pos) = existing {
            let _ = lb.elems.get_mut(pos).map(|slot| *slot = rhs.clone());
        } else {
            let prev_len = lb.elems.len();
            lb.elems.push(rhs.clone());
            let nms = lb
                .attrs
                .names
                .get_or_insert_with(|| vec![Some(String::new()); prev_len]);
            nms.push(Some(key.clone()));
        }
        return Ok(());
    }

    let nums = numeric_subscripts(idx, warns)?;
    let [Some(k)] = nums.as_slice() else {
        return Err(rt_err("invalid subscript"));
    };
    if *k < 1 {
        return Err(rt_err("attempt to select less than one element"));
    }
    let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(0);
    if matches!(rhs, RVal::Null) {
        if zb < lb.elems.len() {
            lb.elems.remove(zb);
            if let Some(nms) = &mut lb.attrs.names
                && zb < nms.len()
            {
                nms.remove(zb);
            }
        }
        return Ok(());
    }
    if lb.elems.len() <= zb {
        lb.elems.resize(zb.saturating_add(1), RVal::Null);
        if let Some(nms) = &mut lb.attrs.names {
            nms.resize(zb.saturating_add(1), Some(String::new()));
        }
    }
    let _ = lb.elems.get_mut(zb).map(|slot| *slot = rhs.clone());
    Ok(())
}

/// Applies double-bracket or `$` subassignment (`target[[idx]] <- rhs`, `target$key <- rhs`).
///
/// Supports `Call` language mutation (`expr[[1L]] <- as.symbol("+")`), `List` insertion/deletion
/// (`lst$b <- NULL`), and scalar atomic replacement.
///
/// # Arguments
/// * `target` - Mutable target [`RVal`].
/// * `idx` - Single index (`Integer`, `Double`, or `Character`).
/// * `rhs` - Replacement [`RVal`].
/// * `cow_copies` - COW copy counter.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// `Ok(())` once `target` is mutated.
///
/// # Errors
/// Propagates arity or out-of-bounds errors.
pub fn apply_subassign_double(
    target: &mut RVal,
    idx: &RVal,
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    if matches!(target, RVal::Null) {
        if matches!(rhs, RVal::Null) {
            return Ok(());
        }
        *target = RVal::list_with_names(Vec::new(), None);
    }

    if let RVal::Call(rc) = target {
        let nums = numeric_subscripts(idx, warns)?;
        let [Some(k)] = nums.as_slice() else {
            return Err(rt_err("invalid language subscript"));
        };
        if *k < 1 {
            return Err(rt_err("attempt to select less than one element"));
        }
        if Rc::strong_count(rc) > 1 {
            *cow_copies = cow_copies.saturating_add(1);
        }
        let LangCall { head, args, .. } = Rc::make_mut(rc);
        if *k == 1 {
            *head = rhs.clone();
        } else {
            let arg_pos = usize::try_from(k.saturating_sub(2)).unwrap_or(0);
            while args.len() <= arg_pos {
                args.push((None, RVal::Null));
            }
            let _ = args.get_mut(arg_pos).map(|slot| slot.1 = rhs.clone());
        }
        return Ok(());
    }

    if let RVal::List(rc) = target {
        return subassign_double_into_list(rc, idx, rhs, cow_copies, warns);
    }

    if rhs.r_len_u64() != 1 {
        return Err(rt_err("more elements supplied than there are to replace"));
    }
    apply_subassign_single(target, std::slice::from_ref(idx), rhs, cow_copies, warns)
}
