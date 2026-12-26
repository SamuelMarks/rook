// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Single-bracket `[`, multi-dimensional array, `[[`, and `$` extraction (`rook-eval-core::subset::extract`).

use super::{
    SelectedSlot, SlotName, gather_altrep_positive_subscripts, gather_atomic,
    gather_compact_seq_positive, match_name_index, numeric_subscripts, resolve_1d_slots,
    vec_gather_contiguous_int_fast, vec_get_scalar_fast,
};
use crate::coerce::{CoerceRank, materialize_altrep_to_atomic, rank_of, to_chr_vec};
use crate::core_types::{HIDDEN_ENC_ATTR_KEY, is_sparse_s4};
use crate::ports::default_domain_ports;
use crate::value::{
    AtomicStorage, CompactSeqMode, DimNamesList, ListBox, RAttrs, RVal, VecBox,
    materialize_compact_storage, rt_err,
};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::VecElemKind;
use rook_rt_core::seq::i64_to_f64_approx;
use std::rc::Rc;

/// Evaluates coordinate-matrix subsetting `arr[coords]` where `ncol(coords) == length(dim(arr))`.
///
/// # Arguments
/// * `base` - Multi-dimensional array [`RVal`].
/// * `dims` - Array extents.
/// * `coords` - Coordinate matrix [`RVal`].
/// * `n_pts` - Number of rows in `coords`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// 1-D vector of extracted elements (rows containing `0` omitted, `NA` rows yielding `NA`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on negative or out-of-bounds coordinates.
fn subset_coord_matrix(
    base: &RVal,
    dims: &[usize],
    coords: &RVal,
    n_pts: usize,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let raw_nums = numeric_subscripts(coords, warns).unwrap_or_default();
    let mut slots = Vec::with_capacity(n_pts);
    for r in 0..n_pts {
        let mut any_zero = false;
        let mut any_na = false;
        let mut flat_idx: usize = 0;
        let mut stride: usize = 1;
        for (axis, &dim_len) in dims.iter().enumerate() {
            let cell = raw_nums
                .get(axis.saturating_mul(n_pts).saturating_add(r))
                .copied()
                .flatten();
            match cell {
                None => any_na = true,
                Some(0) => any_zero = true,
                Some(k) if k < 0 => {
                    return Err(rt_err(
                        "negative values are not allowed in a matrix subscript",
                    ));
                }
                Some(k) => {
                    let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
                    if zb >= dim_len {
                        return Err(rt_err("subscript out of bounds"));
                    }
                    flat_idx = flat_idx.saturating_add(zb.saturating_mul(stride));
                }
            }
            stride = stride.saturating_mul(dim_len);
        }
        if !any_zero {
            slots.push(SelectedSlot::new(
                (!any_na).then_some(flat_idx),
                SlotName::NotNamed,
            ));
        }
    }
    match base {
        RVal::Atomic(vb) => Ok(gather_atomic(&vb.storage, &slots, RAttrs::default())),
        RVal::CompactSeq(seq, mode, _) => Ok(gather_atomic(
            &materialize_compact_storage(seq, *mode)?,
            &slots,
            RAttrs::default(),
        )),
        RVal::AltRep(ab) => Ok(gather_atomic(
            &ab.materialize_storage()?,
            &slots,
            RAttrs::default(),
        )),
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
        | RVal::WeakRef(_) => Err(rt_err("invalid array for matrix subscript")),
    }
}

/// Applies `drop` dimension collapsing and `dimnames` projection to a sliced multi-dimensional array.
///
/// # Arguments
/// * `res` - Mutable gathered flat [`RVal`].
/// * `src_dn` - Optional source `dimnames`.
/// * `axis_slots` - Per-axis selected slots.
/// * `out_dims` - Raw output dimensions prior to `drop`.
/// * `drop` - Whether length-1 dimensions collapse.
fn finalize_multi_dim_attrs(
    res: &mut RVal,
    src_dn: Option<&DimNamesList>,
    axis_slots: &[Vec<SelectedSlot>],
    out_dims: Vec<usize>,
    drop: bool,
) {
    let mut new_dn: Option<DimNamesList> = src_dn.map(|dn| {
        axis_slots
            .iter()
            .enumerate()
            .map(|(ax, sel)| {
                dn.get(ax)
                    .and_then(Option::as_ref)
                    .map(|_| sel.iter().map(|s| s.name.to_opt_string()).collect())
            })
            .collect()
    });

    let final_dims = if drop {
        let kept_axes: Vec<usize> = out_dims
            .iter()
            .enumerate()
            .filter_map(|(ax, &d)| (d != 1).then_some(ax))
            .collect();
        if kept_axes.len() <= 1 {
            if let Some(only_ax) = kept_axes.first().copied()
                && let Some(dn_vec) = new_dn
                && let Some(Some(axis_nms)) = dn_vec.get(only_ax)
            {
                let mut cow: u64 = 0;
                let _ = res.attrs_mut(&mut cow).map(|at| {
                    at.names = Some(axis_nms.clone());
                });
            }
            return;
        }
        if let Some(dn_vec) = &new_dn {
            new_dn = Some(
                kept_axes
                    .iter()
                    .map(|&ax| dn_vec.get(ax).cloned().flatten())
                    .collect(),
            );
        }
        kept_axes
            .into_iter()
            .filter_map(|ax| out_dims.get(ax).copied())
            .collect()
    } else {
        out_dims
    };

    let mut cow: u64 = 0;
    let _ = res.attrs_mut(&mut cow).map(|attrs| {
        attrs.dim = Some(final_dims);
        attrs.dimnames = new_dn;
    });
}

/// Evaluates multi-dimensional slicing `arr[i, j, ..., drop = drop]`.
///
/// # Arguments
/// * `base` - Multi-dimensional array [`RVal`].
/// * `dims` - Source dimensions.
/// * `subscripts` - Per-axis subscript [`RVal`]s (`subscripts.len() == dims.len()`).
/// * `drop` - Whether to drop extents of size `1`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Sliced [`RVal`].
///
/// # Errors
/// Propagates out-of-bounds or subscript errors.
fn subset_multi_dim(
    base: &RVal,
    dims: &[usize],
    subscripts: &[RVal],
    drop: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let src_dn = base.attrs().and_then(|a| a.dimnames.as_ref());
    let mut axis_slots = Vec::with_capacity(dims.len());
    for (ax, (&d_len, sub)) in dims.iter().zip(subscripts).enumerate() {
        let ax_names = src_dn.and_then(|dn| dn.get(ax)).and_then(Option::as_deref);
        axis_slots.push(resolve_1d_slots(sub, d_len, ax_names, true, warns)?);
    }

    let out_dims: Vec<usize> = axis_slots.iter().map(Vec::len).collect();
    let total_elems: usize = out_dims
        .iter()
        .copied()
        .fold(1_usize, usize::saturating_mul);
    let mut src_strides = Vec::with_capacity(dims.len());
    let mut s_acc: usize = 1;
    for &d in dims {
        src_strides.push(s_acc);
        s_acc = s_acc.saturating_mul(d);
    }

    let mut flat_slots = Vec::with_capacity(total_elems);
    for linear in 0..total_elems {
        let mut rem = linear;
        let mut any_na = false;
        let mut src_off: usize = 0;
        for (ax, ax_sel) in axis_slots.iter().enumerate() {
            let extent = out_dims.get(ax).copied().unwrap_or(1).max(1);
            let coord = rem.checked_rem(extent).unwrap_or(0);
            rem = rem.checked_div(extent).unwrap_or(0);
            if let Some(Some(src_c)) = ax_sel.get(coord).map(|sl| sl.pos) {
                let st = src_strides.get(ax).copied().unwrap_or(1);
                src_off = src_off.saturating_add(src_c.saturating_mul(st));
            } else {
                any_na = true;
            }
        }
        flat_slots.push(SelectedSlot::new(
            (!any_na).then_some(src_off),
            SlotName::NotNamed,
        ));
    }

    let mut res = match base {
        RVal::Atomic(vb) => gather_atomic(&vb.storage, &flat_slots, RAttrs::default()),
        RVal::CompactSeq(seq, mode, _) => gather_atomic(
            &materialize_compact_storage(seq, *mode)?,
            &flat_slots,
            RAttrs::default(),
        ),
        RVal::AltRep(ab) => {
            gather_atomic(&ab.materialize_storage()?, &flat_slots, RAttrs::default())
        }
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
        | RVal::WeakRef(_) => {
            return Err(rt_err(
                "object is not subsettable as multi-dimensional array",
            ));
        }
    };
    finalize_multi_dim_attrs(&mut res, src_dn, &axis_slots, out_dims, drop);
    Ok(res)
}

/// Slices a 1-D [`VecBox`] preserving `factor`/`Date`/`POSIXct`/`difftime` metadata and hidden encoding tags.
///
/// # Arguments
/// * `vb` - Source [`VecBox`].
/// * `slots` - Resolved 1-D [`SelectedSlot`] list.
/// * `out_names` - Assembled output `names`.
///
/// # Returns
/// Sliced [`RVal::Atomic`].
fn slice_atomic_1d(
    vb: &VecBox,
    slots: &[SelectedSlot],
    out_names: Option<Vec<Option<String>>>,
) -> RVal {
    let mut attrs = RAttrs {
        names: out_names,
        ..RAttrs::default()
    };
    if vb.attrs.class.as_ref().is_some_and(|c| {
        c.iter()
            .any(|s| matches!(s.as_str(), "factor" | "Date" | "POSIXct" | "difftime"))
    }) {
        attrs.class.clone_from(&vb.attrs.class);
        for key in ["levels", "tzone", "units"] {
            let _ = vb
                .attrs
                .custom
                .get(key)
                .cloned()
                .map(|kv| attrs.custom.insert(key.to_owned(), kv));
        }
    }
    if let Some(RVal::List(enc_lb)) = vb.attrs.custom.get(HIDDEN_ENC_ATTR_KEY) {
        let sliced_enc: Vec<RVal> = slots
            .iter()
            .map(|s| {
                s.pos
                    .and_then(|p| enc_lb.elems.get(p).cloned())
                    .unwrap_or(RVal::Null)
            })
            .collect();
        if sliced_enc.iter().any(|v| !matches!(v, RVal::Null)) {
            attrs.custom.insert(
                HIDDEN_ENC_ATTR_KEY.to_owned(),
                RVal::list_with_names(sliced_enc, None),
            );
        }
    }
    gather_atomic(&vb.storage, slots, attrs)
}

/// Evaluates single-bracket `[` extraction (`x[...]`, `m[i, j, drop = ...]`).
///
/// # Arguments
/// * `base` - Indexed object.
/// * `subscripts` - Subscript arguments (excluding `base` and `drop`).
/// * `drop` - `drop` flag (`true` by default).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Subsetted [`RVal`].
///
/// # Errors
/// Propagates bounds, mixed-sign, or non-subsettable errors.
pub fn eval_subset_single(
    base: &RVal,
    subscripts: &[RVal],
    drop: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if matches!(base, RVal::Null) {
        return Ok(RVal::Null);
    }
    if is_sparse_s4(base) {
        return default_domain_ports()
            .stats
            .eval_sparse_subset(base, subscripts, drop, warns);
    }
    if subscripts.is_empty()
        || (subscripts.len() == 1 && matches!(subscripts.first(), Some(RVal::MissingArg)))
    {
        return Ok(base.clone());
    }

    if let Some(dims) = base.attrs().and_then(|a| a.dim.clone()) {
        if subscripts.len() == dims.len() && dims.len() >= 2 {
            return subset_multi_dim(base, &dims, subscripts, drop, warns);
        }
        if let [idx0] = subscripts
            && let Some(idx_dims) = idx0.attrs().and_then(|a| a.dim.as_ref())
            && idx_dims.len() == 2
            && idx_dims.get(1).copied() == Some(dims.len())
            && matches!(rank_of(idx0), Ok(CoerceRank::Integer | CoerceRank::Double))
        {
            let n_pts = idx_dims.first().copied().unwrap_or(0);
            return subset_coord_matrix(base, &dims, idx0, n_pts, warns);
        }
    }

    if subscripts.len() > 1 {
        return Err(rt_err("incorrect number of dimensions"));
    }
    let idx = subscripts.first().unwrap_or(&RVal::MissingArg);
    if let Some(scalar_hit) = vec_get_scalar_fast(base, idx) {
        return Ok(scalar_hit);
    }
    if let Some(gather_hit) = vec_gather_contiguous_int_fast(base, idx) {
        return Ok(gather_hit);
    }

    if let RVal::AltRep(ab) = base
        && ab.attrs.names.is_none()
        && matches!(rank_of(idx)?, CoerceRank::Integer | CoerceRank::Double)
        && idx.r_len_u64() <= 65_536
    {
        let nums = numeric_subscripts(idx, warns).unwrap_or_default();
        if !nums.iter().any(|x| x.is_some_and(|n| n < 0))
            && let Some(gathered) = gather_altrep_positive_subscripts(ab, &nums)?
        {
            return Ok(gathered);
        }
    }

    if let RVal::CompactSeq(seq, mode, attrs) = base
        && attrs.names.is_none()
        && matches!(rank_of(idx)?, CoerceRank::Integer | CoerceRank::Double)
        && idx.r_len_u64() <= 65_536
    {
        let nums = numeric_subscripts(idx, warns).unwrap_or_default();
        if !nums.iter().any(|x| x.is_some_and(|n| n < 0)) {
            return Ok(gather_compact_seq_positive(seq, *mode, &nums));
        }
    }

    eval_subset_single_1d_general(base, subscripts, idx, drop, warns)
}

/// Evaluates general 1-D single-bracket subsetting once multi-dim and `O(|idx|)` fast paths miss.
///
/// # Arguments
/// * `base` - Indexed container.
/// * `subscripts` - Original subscript slice (forwarded when materializing `AltRep`).
/// * `idx` - First subscript [`RVal`].
/// * `drop` - `drop` flag.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Subsetted [`RVal`].
///
/// # Errors
/// Propagates subscript or materialization errors.
fn eval_subset_single_1d_general(
    base: &RVal,
    subscripts: &[RVal],
    idx: &RVal,
    drop: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let base_len = usize::try_from(base.r_len_u64()).unwrap_or(usize::MAX);
    let base_names = if base.attrs().and_then(|a| a.dim.as_ref()).is_some() {
        None
    } else {
        base.attrs().and_then(|a| a.names.as_deref())
    };
    let slots = resolve_1d_slots(idx, base_len, base_names, false, warns)?;
    let out_names = slots
        .iter()
        .any(|s| !matches!(s.name, SlotName::NotNamed))
        .then(|| slots.iter().map(|s| s.name.to_opt_string()).collect());

    match base {
        RVal::Atomic(vb) => Ok(slice_atomic_1d(vb, &slots, out_names)),
        RVal::CompactSeq(seq, mode, _) => Ok(gather_atomic(
            &materialize_compact_storage(seq, *mode)?,
            &slots,
            RAttrs {
                names: out_names,
                ..RAttrs::default()
            },
        )),
        RVal::AltRep(ab) => {
            eval_subset_single(&materialize_altrep_to_atomic(ab)?, subscripts, drop, warns)
        }
        RVal::List(lb) => {
            let elems = slots
                .iter()
                .map(|s| {
                    s.pos
                        .and_then(|p| lb.elems.get(p).cloned())
                        .unwrap_or(RVal::Null)
                })
                .collect();
            Ok(RVal::List(Rc::new(ListBox {
                elems,
                is_pairlist: false,
                is_expr_vec: lb.is_expr_vec,
                attrs: RAttrs {
                    names: out_names,
                    ..RAttrs::default()
                },
            })))
        }
        RVal::MissingArg
        | RVal::Null
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err("object of type is not subsettable")),
    }
}

/// Extracts a single scalar element at 0-based `pos_u64` (`64`-bit long-vector index) from `base`.
///
/// # Arguments
/// * `base` - Container [`RVal`].
/// * `pos_u64` - Validated 0-based 64-bit element offset.
///
/// # Returns
/// Extracted element [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `pos_u64` is out of bounds or `base` is non-subsettable.
fn extract_single_at_u64(base: &RVal, pos_u64: u64) -> RookResult<RVal> {
    if let RVal::CompactSeq(seq, mode, _) = base {
        let v64 = seq.get_zero_based(pos_u64).unwrap_or(i64::MIN);
        return match mode {
            CompactSeqMode::Integer => {
                let ri = i32::try_from(v64)
                    .ok()
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA);
                Ok(RVal::scalar_int(ri))
            }
            CompactSeqMode::Double => {
                Ok(RVal::scalar_dbl(RDouble::from_f64(i64_to_f64_approx(v64))))
            }
        };
    }
    if let RVal::AltRep(ab) = base {
        return match ab.vec.elem_kind() {
            VecElemKind::Int => Ok(RVal::scalar_int(ab.vec.backing.get_i32(pos_u64)?)),
            VecElemKind::Double => Ok(RVal::scalar_dbl(ab.vec.backing.get_f64(pos_u64)?)),
            VecElemKind::Character => Ok(RVal::scalar_chr(ab.vec.backing.get_str(pos_u64)?)),
            VecElemKind::Logical => {
                let lgl = match ab.vec.backing.get_i32(pos_u64)?.to_finite_i32() {
                    Some(0) => RLogical::False,
                    Some(_) => RLogical::True,
                    None => RLogical::Na,
                };
                Ok(RVal::scalar_lgl(lgl))
            }
            VecElemKind::Raw | VecElemKind::Complex | VecElemKind::List => {
                let mat = materialize_altrep_to_atomic(ab)?;
                extract_single_at(&mat, usize::try_from(pos_u64).unwrap_or(usize::MAX))
            }
        };
    }
    extract_single_at(base, usize::try_from(pos_u64).unwrap_or(usize::MAX))
}

/// Extracts a single scalar element at 0-based `pos` from `base` (stripping outer `names`).
///
/// # Arguments
/// * `base` - Container [`RVal`].
/// * `pos` - Validated 0-based element offset.
///
/// # Returns
/// Extracted element [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `pos` is out of bounds.
fn extract_single_at(base: &RVal, pos: usize) -> RookResult<RVal> {
    match base {
        RVal::Atomic(vb) => Ok(match &vb.storage {
            AtomicStorage::Raw(v) => RVal::raw_vec(vec![v.get(pos).copied().unwrap_or(0)]),
            AtomicStorage::Logical(v) => {
                RVal::scalar_lgl(v.get(pos).copied().unwrap_or(RLogical::Na))
            }
            AtomicStorage::Integer(v) => {
                RVal::scalar_int(v.get(pos).copied().unwrap_or(RInteger::NA))
            }
            AtomicStorage::Double(v) => {
                RVal::scalar_dbl(v.get(pos).copied().unwrap_or(RDouble::NA))
            }
            AtomicStorage::Complex(v) => {
                RVal::scalar_cplx(v.get(pos).copied().unwrap_or(RComplex::NA))
            }
            AtomicStorage::Character(v) => {
                let elem_s = v.get(pos).cloned().flatten();
                if let Some(RVal::List(enc_lb)) = vb.attrs.custom.get(HIDDEN_ENC_ATTR_KEY)
                    && let Some(enc_slot) = enc_lb
                        .elems
                        .get(pos)
                        .filter(|slot| !matches!(slot, RVal::Null))
                {
                    let mut attrs = RAttrs::default();
                    attrs.custom.insert(
                        HIDDEN_ENC_ATTR_KEY.to_owned(),
                        RVal::list_with_names(vec![enc_slot.clone()], None),
                    );
                    RVal::Atomic(Rc::new(VecBox::new(
                        AtomicStorage::Character(vec![elem_s]),
                        attrs,
                    )))
                } else {
                    RVal::scalar_chr(elem_s)
                }
            }
        }),
        RVal::CompactSeq(..) | RVal::AltRep(_) => {
            extract_single_at_u64(base, u64::try_from(pos).unwrap_or(u64::MAX))
        }
        RVal::List(lb) => Ok(lb.elems.get(pos).cloned().unwrap_or(RVal::Null)),
        RVal::Call(lc) => Ok(if pos == 0 {
            lc.head.clone()
        } else {
            lc.args
                .get(pos.saturating_sub(1))
                .map_or(RVal::Null, |(_, v)| v.clone())
        }),
        RVal::Null
        | RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err("object of type is not subsettable")),
    }
}

/// Evaluates multi-dimensional `arr[[i, j, ...]]` extraction for an array with matching rank.
///
/// # Arguments
/// * `base` - Multi-dimensional container [`RVal`].
/// * `dims` - Array extents (`dims.len() == subscripts.len()`).
/// * `subscripts` - Per-axis scalar subscript slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Extracted single element [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-scalar or out-of-bounds subscripts.
fn eval_subset_double_multi_dim(
    base: &RVal,
    dims: &[usize],
    subscripts: &[RVal],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mut flat: usize = 0;
    let mut stride: usize = 1;
    for (sub, &dlen) in subscripts.iter().zip(dims) {
        let nums = numeric_subscripts(sub, warns)?;
        let [Some(k)] = nums.as_slice() else {
            return Err(rt_err("attempt to select more or less than one element"));
        };
        if *k < 1 {
            return Err(rt_err("attempt to select less than one element"));
        }
        let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
        if zb >= dlen {
            return Err(rt_err("subscript out of bounds"));
        }
        flat = flat.saturating_add(zb.saturating_mul(stride));
        stride = stride.saturating_mul(dlen);
    }
    extract_single_at(base, flat)
}

/// Evaluates recursive `tree[[c(i, j, ...)]]` indexing on an [`RVal::List`].
///
/// # Arguments
/// * `base` - Outer list [`RVal`].
/// * `idx` - Multi-element character or numeric path vector.
/// * `exact` - Exact vs prefix character match flag.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Deeply extracted [`RVal`].
///
/// # Errors
/// Propagates out-of-bounds subscript errors along the traversal path.
fn eval_subset_double_recursive_list(
    base: &RVal,
    idx: &RVal,
    exact: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if matches!(rank_of(idx), Ok(CoerceRank::Character)) {
        let keys = to_chr_vec(idx).unwrap_or_default();
        let mut cur = base.clone();
        for k in keys {
            cur = eval_subset_double(&cur, &[RVal::scalar_chr(k)], exact, warns)?;
        }
        return Ok(cur);
    }
    let nums = numeric_subscripts(idx, warns)?;
    let mut cur = base.clone();
    for n_opt in nums {
        let Some(n) = n_opt else {
            return Err(rt_err("subscript out of bounds"));
        };
        let ri = i32::try_from(n)
            .ok()
            .and_then(RInteger::from_finite_i32)
            .ok_or_else(|| rt_err("subscript out of bounds"))?;
        cur = eval_subset_double(&cur, &[RVal::scalar_int(ri)], exact, warns)?;
    }
    Ok(cur)
}

/// Evaluates double-bracket `[[` extraction (`x[[i]]`, `x[[i, exact = FALSE]]`, `tree[[c(2, 1)]]`).
///
/// # Arguments
/// * `base` - Indexed container.
/// * `subscripts` - Subscript arguments.
/// * `exact` - Whether character lookup requires exact match (`true` by default).
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Extracted element [`RVal`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on arity, `0`, `NA`, or out-of-bounds subscripts.
pub fn eval_subset_double(
    base: &RVal,
    subscripts: &[RVal],
    exact: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if matches!(base, RVal::Null) {
        return Ok(RVal::Null);
    }
    let [idx] = subscripts else {
        if let Some(dims) = base.attrs().and_then(|a| a.dim.as_ref())
            && subscripts.len() == dims.len()
        {
            return eval_subset_double_multi_dim(base, dims, subscripts, warns);
        }
        return Err(rt_err("incorrect number of subscripts"));
    };

    let idx_len = usize::try_from(idx.r_len_u64()).unwrap_or(0);
    if idx_len == 0 {
        return Err(rt_err("attempt to select less than one element"));
    }
    if idx_len > 1 {
        if matches!(base, RVal::List(_)) {
            return eval_subset_double_recursive_list(base, idx, exact, warns);
        }
        return Err(rt_err("attempt to select more than one element"));
    }

    if matches!(rank_of(idx)?, CoerceRank::Character) {
        let keys = to_chr_vec(idx).unwrap_or_default();
        let Some(Some(key)) = keys.first() else {
            return if matches!(base, RVal::List(_)) {
                Ok(RVal::Null)
            } else {
                Err(rt_err("subscript out of bounds"))
            };
        };
        if let Some(names) = base.attrs().and_then(|a| a.names.as_deref())
            && let Some(pos) = match_name_index(names, key, exact)
        {
            return extract_single_at(base, pos);
        }
        return if matches!(base, RVal::List(_)) {
            Ok(RVal::Null)
        } else {
            Err(rt_err("subscript out of bounds"))
        };
    }

    let nums = numeric_subscripts(idx, warns)?;
    let Some(Some(k)) = nums.first().copied() else {
        return Err(rt_err("subscript out of bounds"));
    };
    let len_u64 = base.r_len_u64();
    if k == 0 {
        return Err(rt_err("attempt to select less than one element"));
    }
    if k < 0 {
        let drop_zb = u64::try_from(k.saturating_neg().saturating_sub(1)).unwrap_or(u64::MAX);
        if drop_zb < len_u64 && len_u64 == 2 {
            return extract_single_at_u64(base, 1_u64.saturating_sub(drop_zb));
        }
        if drop_zb >= len_u64 && len_u64 == 1 {
            return extract_single_at_u64(base, 0);
        }
        return Err(rt_err("attempt to select more or less than one element"));
    }
    let zb_u64 = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
    if zb_u64 >= len_u64 {
        return Err(rt_err("subscript out of bounds"));
    }
    extract_single_at_u64(base, zb_u64)
}
