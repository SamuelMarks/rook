// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x subsetting (`[`, `[[`, `$`) and Copy-On-Modify subassignment (`[<-`, `[[<-`, `$<-`) (`rook-eval::subset`).
//!
//! Supports all 7 single-bracket index modes, multi-dimensional array slicing with `drop`,
//! coordinate-matrix indexing, `O(1)` `CompactSeqDesc` indexing, recursive list `[[` indexing,
//! partial prefix matching, and zero-copy single-owner in-place subassignment.

use crate::coerce::{
    CoerceRank, materialize_altrep_to_atomic, rank_of, to_chr_vec, to_cplx_vec, to_dbl_vec,
    to_int_vec, to_lgl_vec, to_list_elems, to_raw_vec,
};
use crate::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, LangCall, ListBox, RAttrs, RVal, VecBox,
    materialize_compact_storage, rt_err,
};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::VecElemKind;
use std::collections::BTreeSet;
use std::rc::Rc;

/// Output element name state for a [`SelectedSlot`].
#[derive(Debug, Clone)]
enum SlotName {
    /// Source vector was unnamed and character indexing was not used.
    NotNamed,
    /// Slot carries an `NA_character_` name (`<NA>`).
    NaName,
    /// Slot carries a concrete UTF-8 name.
    Named(
        /// Element name string.
        String,
    ),
}

impl SlotName {
    /// Converts an optional source name slice lookup into a [`SlotName`].
    ///
    /// # Arguments
    /// * `base_names` - Optional source `names` slice.
    /// * `idx` - Optional 0-based element index.
    ///
    /// # Returns
    /// Corresponding [`SlotName`].
    fn from_base(base_names: Option<&[Option<String>]>, idx: Option<usize>) -> Self {
        let Some(nms) = base_names else {
            return Self::NotNamed;
        };
        idx.and_then(|i| nms.get(i))
            .and_then(Option::as_ref)
            .map_or(Self::NaName, |s| Self::Named(s.clone()))
    }

    /// Converts [`SlotName`] into `Option<String>` when output carries `names`.
    ///
    /// # Returns
    /// `Some(name)` or `None` (`NA_character_`).
    fn to_opt_string(&self) -> Option<String> {
        match self {
            Self::Named(s) => Some(s.clone()),
            Self::NotNamed | Self::NaName => None,
        }
    }
}

/// Resolved 1-D selection pairing optional 0-based source index (`None` == `NA` / `NULL`) with optional output name.
#[derive(Debug, Clone)]
pub(crate) struct SelectedSlot {
    /// `Some(zero_based_pos)` when in-bounds and non-`NA`, `None` for `NA` or out-of-bounds positive index.
    pub(crate) pos: Option<usize>,
    /// Output element name when source had `names` or character indexing was used.
    name: SlotName,
}

/// Extracts numeric index values as `Option<i64>` (`None` for `NA`/`NaN`) from an integer or double [`RVal`].
///
/// # Arguments
/// * `idx` - Subscript [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Vector of optional 1-based signed integer subscripts.
///
/// # Errors
/// Propagates coercion errors.
fn numeric_subscripts(idx: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<Option<i64>>> {
    if let RVal::CompactSeq(seq, ..) = idx {
        if seq.len > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN {
            return Err(rt_err("subscript too long"));
        }
        let n = usize::try_from(seq.len).unwrap_or(0);
        let mut out = Vec::with_capacity(n);
        for k in 0..seq.len {
            out.push(seq.get_zero_based(k));
        }
        return Ok(out);
    }
    if let RVal::AltRep(ab) = idx
        && ab.vec.elem_kind() == VecElemKind::Double
    {
        if ab.vec.len() > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN {
            return Err(rt_err("subscript too long"));
        }
        let dbls = to_dbl_vec(idx, warns)?;
        return Ok(dbls
            .iter()
            .map(|d| {
                if d.is_na_or_nan() || d.is_infinite() {
                    None
                } else {
                    format!("{:.0}", d.to_f64().trunc()).parse::<i64>().ok()
                }
            })
            .collect());
    }
    if let RVal::Atomic(vb) = idx
        && let AtomicStorage::Double(dbls) = &vb.storage
    {
        return Ok(dbls
            .iter()
            .map(|d| {
                if d.is_na_or_nan() || d.is_infinite() {
                    None
                } else {
                    format!("{:.0}", d.to_f64().trunc()).parse::<i64>().ok()
                }
            })
            .collect());
    }
    let ints = to_int_vec(idx, warns)?;
    Ok(ints
        .into_iter()
        .map(|i| i.to_finite_i32().map(i64::from))
        .collect())
}

/// Resolves a 1-D subscript `idx` against `base_len` and optional `base_names`.
///
/// # Arguments
/// * `idx` - Subscript [`RVal`].
/// * `base_len` - Length of indexed vector.
/// * `base_names` - Optional `names(base)`.
/// * `strict_oob` - `true` for multi-dimensional axes where positive OOB is an error.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Ordered [`SelectedSlot`] list.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on mixed positive/negative subscripts or OOB when `strict_oob`.
#[allow(clippy::too_many_lines)]
pub(crate) fn resolve_1d_slots(
    idx: &RVal,
    base_len: usize,
    base_names: Option<&[Option<String>]>,
    strict_oob: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<SelectedSlot>> {
    if matches!(idx, RVal::MissingArg) {
        return Ok((0..base_len)
            .map(|i| SelectedSlot {
                pos: Some(i),
                name: SlotName::from_base(base_names, Some(i)),
            })
            .collect());
    }

    match rank_of(idx)? {
        CoerceRank::Null => Ok(Vec::new()),
        CoerceRank::Logical => {
            let mask = to_lgl_vec(idx).unwrap_or_default();
            if mask.is_empty() {
                return Ok(Vec::new());
            }
            if strict_oob && mask.len() > base_len {
                return Err(rt_err("(subscript) logical subscript too long"));
            }
            let total = if strict_oob {
                base_len
            } else {
                base_len.max(mask.len())
            };
            let mut out = Vec::new();
            for p in 0..total {
                let m = mask
                    .get(p.checked_rem(mask.len()).unwrap_or(0))
                    .copied()
                    .unwrap_or(RLogical::Na);
                match m {
                    RLogical::False => {}
                    RLogical::Na => out.push(SelectedSlot {
                        pos: None,
                        name: SlotName::from_base(base_names, None),
                    }),
                    RLogical::True => {
                        if p < base_len {
                            out.push(SelectedSlot {
                                pos: Some(p),
                                name: SlotName::from_base(base_names, Some(p)),
                            });
                        } else {
                            out.push(SelectedSlot {
                                pos: None,
                                name: SlotName::from_base(base_names, None),
                            });
                        }
                    }
                }
            }
            Ok(out)
        }
        CoerceRank::Character => {
            let keys = to_chr_vec(idx).unwrap_or_default();
            let mut out = Vec::with_capacity(keys.len());
            for key_opt in keys {
                if let Some(key) = key_opt {
                    let found = base_names.and_then(|nms| {
                        nms.iter()
                            .position(|cand| cand.as_deref() == Some(key.as_str()))
                    });
                    if let Some(p) = found {
                        out.push(SelectedSlot {
                            pos: Some(p),
                            name: SlotName::Named(key),
                        });
                    } else if strict_oob {
                        return Err(rt_err("subscript out of bounds"));
                    } else {
                        out.push(SelectedSlot {
                            pos: None,
                            name: SlotName::NaName,
                        });
                    }
                } else if strict_oob {
                    out.push(SelectedSlot {
                        pos: None,
                        name: SlotName::from_base(base_names, None),
                    });
                } else {
                    out.push(SelectedSlot {
                        pos: None,
                        name: SlotName::NaName,
                    });
                }
            }
            Ok(out)
        }
        CoerceRank::Integer | CoerceRank::Double => {
            let nums = numeric_subscripts(idx, warns)?;
            let any_neg = nums.iter().any(|x| x.is_some_and(|n| n < 0));
            let any_pos_or_na = nums.iter().any(|x| x.is_none_or(|n| n > 0));
            if any_neg && any_pos_or_na {
                return Err(rt_err("only 0's may be mixed with negative subscripts"));
            }
            if any_neg {
                let mut excluded = BTreeSet::new();
                for n in nums.into_iter().flatten() {
                    if n < 0 {
                        let zb = usize::try_from(n.saturating_neg().saturating_sub(1))
                            .unwrap_or(usize::MAX);
                        excluded.insert(zb);
                    }
                }
                return Ok((0..base_len)
                    .filter(|p| !excluded.contains(p))
                    .map(|p| SelectedSlot {
                        pos: Some(p),
                        name: SlotName::from_base(base_names, Some(p)),
                    })
                    .collect());
            }

            let mut out = Vec::with_capacity(nums.len());
            for item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(SelectedSlot {
                        pos: None,
                        name: SlotName::from_base(base_names, None),
                    }),
                    Some(k) => {
                        let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
                        if zb < base_len {
                            out.push(SelectedSlot {
                                pos: Some(zb),
                                name: SlotName::from_base(base_names, Some(zb)),
                            });
                        } else if strict_oob {
                            return Err(rt_err("subscript out of bounds"));
                        } else {
                            out.push(SelectedSlot {
                                pos: None,
                                name: SlotName::from_base(base_names, None),
                            });
                        }
                    }
                }
            }
            Ok(out)
        }
        CoerceRank::Raw | CoerceRank::Complex | CoerceRank::List | CoerceRank::Expression => {
            Err(rt_err("invalid subscript type"))
        }
    }
}

/// Extracts elements from `storage` according to `slots` and attaches `attrs`.
///
/// # Arguments
/// * `storage` - Source [`AtomicStorage`].
/// * `slots` - Selected positions (`None` -> `NA` / `0x00`).
/// * `attrs` - Output [`RAttrs`] (element names and optional factor class/levels).
///
/// # Returns
/// Extracted [`RVal::Atomic`].
fn gather_atomic(storage: &AtomicStorage, slots: &[SelectedSlot], attrs: RAttrs) -> RVal {
    let new_storage = match storage {
        AtomicStorage::Raw(v) => AtomicStorage::Raw(
            slots
                .iter()
                .map(|s| s.pos.and_then(|p| v.get(p).copied()).unwrap_or(0))
                .collect(),
        ),
        AtomicStorage::Logical(v) => AtomicStorage::Logical(
            slots
                .iter()
                .map(|s| {
                    s.pos
                        .and_then(|p| v.get(p).copied())
                        .unwrap_or(RLogical::Na)
                })
                .collect(),
        ),
        AtomicStorage::Integer(v) => AtomicStorage::Integer(
            slots
                .iter()
                .map(|s| {
                    s.pos
                        .and_then(|p| v.get(p).copied())
                        .unwrap_or(RInteger::NA)
                })
                .collect(),
        ),
        AtomicStorage::Double(v) => AtomicStorage::Double(
            slots
                .iter()
                .map(|s| s.pos.and_then(|p| v.get(p).copied()).unwrap_or(RDouble::NA))
                .collect(),
        ),
        AtomicStorage::Complex(v) => AtomicStorage::Complex(
            slots
                .iter()
                .map(|s| {
                    s.pos
                        .and_then(|p| v.get(p).copied())
                        .unwrap_or(RComplex::NA)
                })
                .collect(),
        ),
        AtomicStorage::Character(v) => AtomicStorage::Character(
            slots
                .iter()
                .map(|s| s.pos.and_then(|p| v.get(p).cloned()).flatten())
                .collect(),
        ),
    };
    RVal::Atomic(Rc::new(VecBox::new(new_storage, attrs)))
}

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
        if any_zero {
            continue;
        }
        slots.push(SelectedSlot {
            pos: if any_na { None } else { Some(flat_idx) },
            name: SlotName::NotNamed,
        });
    }
    match base {
        RVal::Atomic(vb) => Ok(gather_atomic(&vb.storage, &slots, RAttrs::default())),
        RVal::CompactSeq(seq, mode, _) => {
            let st = materialize_compact_storage(seq, *mode)?;
            Ok(gather_atomic(&st, &slots, RAttrs::default()))
        }
        RVal::AltRep(ab) => {
            let st = ab.materialize_storage()?;
            Ok(gather_atomic(&st, &slots, RAttrs::default()))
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
        | RVal::WeakRef(_) => Err(rt_err("invalid array for matrix subscript")),
    }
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
#[allow(clippy::too_many_lines)]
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
        flat_slots.push(SelectedSlot {
            pos: if any_na { None } else { Some(src_off) },
            name: SlotName::NotNamed,
        });
    }

    let mut res = match base {
        RVal::Atomic(vb) => gather_atomic(&vb.storage, &flat_slots, RAttrs::default()),
        RVal::CompactSeq(seq, mode, _) => {
            let st = materialize_compact_storage(seq, *mode)?;
            gather_atomic(&st, &flat_slots, RAttrs::default())
        }
        RVal::AltRep(ab) => {
            let st = ab.materialize_storage()?;
            gather_atomic(&st, &flat_slots, RAttrs::default())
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

    let mut new_dn: Option<crate::value::DimNamesList> = src_dn.map(|_| {
        axis_slots
            .iter()
            .enumerate()
            .map(|(ax, sel)| {
                src_dn
                    .and_then(|dn| dn.get(ax))
                    .and_then(Option::as_ref)
                    .map(|_| sel.iter().map(|s| s.name.to_opt_string()).collect())
            })
            .collect()
    });

    let final_dims = if drop {
        let kept_axes: Vec<usize> = out_dims
            .iter()
            .enumerate()
            .filter_map(|(ax, &d)| if d == 1 { None } else { Some(ax) })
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
            return Ok(res);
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
    Ok(res)
}

/// Fast 1-element scalar read (`x[i]`) when `base` is an attribute-free `Double` or `Integer`
/// atomic vector and `idx` is a finite positive `1..=len` scalar `Integer`.
///
/// # Arguments
/// * `base` - Indexed container [`RVal`].
/// * `idx` - Subscript [`RVal`].
///
/// # Returns
/// `Some(RVal)` scalar when eligible and in bounds, else `None`.
#[must_use]
#[inline]
pub fn vec_get_scalar_fast(base: &RVal, idx: &RVal) -> Option<RVal> {
    let (RVal::Atomic(bvb), RVal::Atomic(ivb)) = (base, idx) else {
        return None;
    };
    if !bvb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Integer(iv) = &ivb.storage else {
        return None;
    };
    let [ri] = iv.as_slice() else {
        return None;
    };
    let k = ri.to_finite_i32()?;
    if k < 1 {
        return None;
    }
    let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
    match &bvb.storage {
        AtomicStorage::Double(v) => v.get(zb).copied().map(RVal::scalar_dbl),
        AtomicStorage::Integer(v) => v.get(zb).copied().map(RVal::scalar_int),
        AtomicStorage::Raw(_)
        | AtomicStorage::Logical(_)
        | AtomicStorage::Complex(_)
        | AtomicStorage::Character(_) => None,
    }
}

/// Fast in-place 1-element scalar subassignment (`x[i] <- rhs`) for unattributed numeric vectors.
///
/// Applies when `target` and `rhs` have matching `Double`/`Integer` storage and `idx` is `1..=len`.
///
/// # Arguments
/// * `target` - Mutable target container [`RVal`].
/// * `idx` - Subscript [`RVal`].
/// * `rhs` - Replacement scalar [`RVal`].
/// * `cow_copies` - Copy-On-Modify clone counter incremented iff `Rc::strong_count > 1`.
///
/// # Returns
/// `true` when updated via the fast path, `false` when general subassignment is required.
#[inline]
pub fn vec_set_scalar_fast(
    target: &mut RVal,
    idx: &RVal,
    rhs: &RVal,
    cow_copies: &mut u64,
) -> bool {
    let (RVal::Atomic(rc), RVal::Atomic(ivb), RVal::Atomic(rvb)) = (target, idx, rhs) else {
        return false;
    };
    if !rc.attrs.is_completely_empty() || rvb.storage.len() != 1 {
        return false;
    }
    let AtomicStorage::Integer(iv) = &ivb.storage else {
        return false;
    };
    let [ri] = iv.as_slice() else {
        return false;
    };
    let Some(k) = ri.to_finite_i32() else {
        return false;
    };
    if k < 1 {
        return false;
    }
    let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
    if zb >= rc.storage.len()
        || !matches!(
            (&rc.storage, &rvb.storage),
            (AtomicStorage::Double(_), AtomicStorage::Double(_))
                | (AtomicStorage::Integer(_), AtomicStorage::Integer(_))
        )
    {
        return false;
    }
    if Rc::strong_count(rc) > 1 {
        *cow_copies = cow_copies.saturating_add(1);
    }
    let vb = Rc::make_mut(rc);
    vb.all_finite_or_no_na &= rvb.all_finite_or_no_na;
    set_fast_scalar_slot(&mut vb.storage, zb, &rvb.storage);
    true
}

/// Contiguous integer-vector gather fast path (`x[idx]`) for attribute-free `Double` or `Integer`
/// vectors indexed by a non-empty `AtomicStorage::Integer` slice of in-bounds `1..=len` indices.
///
/// # Arguments
/// * `base` - Source vector [`RVal`].
/// * `idx` - Integer index vector [`RVal`].
///
/// # Returns
/// `Some(RVal)` gathered in a single tight slice loop, or `None` if `0`, negative, `NA`, or OOB indices appear.
#[must_use]
pub fn vec_gather_contiguous_int_fast(base: &RVal, idx: &RVal) -> Option<RVal> {
    let (RVal::Atomic(bvb), RVal::Atomic(ivb)) = (base, idx) else {
        return None;
    };
    if !bvb.attrs.is_completely_empty() || ivb.attrs.dim.is_some() {
        return None;
    }
    let AtomicStorage::Integer(indices) = &ivb.storage else {
        return None;
    };
    if indices.is_empty() {
        return None;
    }
    match &bvb.storage {
        AtomicStorage::Double(src) => {
            let mut out = Vec::with_capacity(indices.len());
            for &ri in indices {
                let k = ri.to_finite_i32()?;
                if k < 1 {
                    return None;
                }
                let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
                out.push(*src.get(zb)?);
            }
            Some(RVal::dbl_vec(out))
        }
        AtomicStorage::Integer(src) => {
            let mut out = Vec::with_capacity(indices.len());
            for &ri in indices {
                let k = ri.to_finite_i32()?;
                if k < 1 {
                    return None;
                }
                let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
                out.push(*src.get(zb)?);
            }
            Some(RVal::int_vec(out))
        }
        AtomicStorage::Raw(_)
        | AtomicStorage::Logical(_)
        | AtomicStorage::Complex(_)
        | AtomicStorage::Character(_) => None,
    }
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
#[allow(clippy::too_many_lines)]
pub fn eval_subset_single(
    base: &RVal,
    subscripts: &[RVal],
    drop: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    if matches!(base, RVal::Null) {
        return Ok(RVal::Null);
    }
    if crate::linalg_sparse_builtins::is_sparse_s4(base) {
        return crate::linalg_sparse_builtins::eval_sparse_subset(base, subscripts, drop, warns);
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

    // O(|idx|) AltRep virtual gather fast path without materializing billion-element backings!
    if let RVal::AltRep(ab) = base
        && ab.attrs.names.is_none()
        && matches!(rank_of(idx)?, CoerceRank::Integer | CoerceRank::Double)
        && idx.r_len_u64() <= 65_536
    {
        let nums = numeric_subscripts(idx, warns).unwrap_or_default();
        let any_neg = nums.iter().any(|x| x.is_some_and(|n| n < 0));
        if !any_neg && let Some(gathered) = gather_altrep_positive_subscripts(ab, &nums)? {
            return Ok(gathered);
        }
    }

    // O(1) CompactSeq fast path for billion-element sequences!
    if let RVal::CompactSeq(seq, mode, attrs) = base
        && attrs.names.is_none()
        && matches!(rank_of(idx)?, CoerceRank::Integer | CoerceRank::Double)
        && idx.r_len_u64() <= 65_536
    {
        let nums = numeric_subscripts(idx, warns).unwrap_or_default();
        let any_neg = nums.iter().any(|x| x.is_some_and(|n| n < 0));
        if !any_neg {
            match mode {
                CompactSeqMode::Integer => {
                    let mut out = Vec::with_capacity(nums.len());
                    for item in nums {
                        match item {
                            Some(0) => {}
                            None => out.push(RInteger::NA),
                            Some(k) => {
                                let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                                if let Some(val64) = seq.get_zero_based(zb)
                                    && let Ok(v32) = i32::try_from(val64)
                                {
                                    out.push(RInteger::from_raw_abi(v32));
                                } else {
                                    out.push(RInteger::NA);
                                }
                            }
                        }
                    }
                    return Ok(RVal::int_vec(out));
                }
                CompactSeqMode::Double => {
                    let mut out = Vec::with_capacity(nums.len());
                    for item in nums {
                        match item {
                            Some(0) => {}
                            None => out.push(RDouble::NA),
                            Some(k) => {
                                let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                                if let Some(val64) = seq.get_zero_based(zb) {
                                    out.push(RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(
                                        val64,
                                    )));
                                } else {
                                    out.push(RDouble::NA);
                                }
                            }
                        }
                    }
                    return Ok(RVal::dbl_vec(out));
                }
            }
        }
    }

    let base_len = usize::try_from(base.r_len_u64()).unwrap_or(usize::MAX);
    let base_names = if base.attrs().and_then(|a| a.dim.as_ref()).is_some() {
        None
    } else {
        base.attrs().and_then(|a| a.names.as_deref())
    };
    let slots = resolve_1d_slots(idx, base_len, base_names, false, warns)?;
    let out_names = if slots.iter().any(|s| !matches!(s.name, SlotName::NotNamed)) {
        Some(slots.iter().map(|s| s.name.to_opt_string()).collect())
    } else {
        None
    };

    match base {
        RVal::Atomic(vb) => {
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
            if let Some(RVal::List(enc_lb)) = vb
                .attrs
                .custom
                .get(crate::string_builtins::HIDDEN_ENC_ATTR_KEY)
            {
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
                        crate::string_builtins::HIDDEN_ENC_ATTR_KEY.to_owned(),
                        RVal::list_with_names(sliced_enc, None),
                    );
                }
            }
            Ok(gather_atomic(&vb.storage, &slots, attrs))
        }
        RVal::CompactSeq(seq, mode, _) => {
            let st = materialize_compact_storage(seq, *mode)?;
            Ok(gather_atomic(
                &st,
                &slots,
                RAttrs {
                    names: out_names,
                    ..RAttrs::default()
                },
            ))
        }
        RVal::AltRep(ab) => {
            let mat = materialize_altrep_to_atomic(ab)?;
            eval_subset_single(&mat, subscripts, drop, warns)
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

/// Resolves a character key against `names` using exact or unique prefix matching (`exact = false`).
///
/// # Arguments
/// * `names` - Candidate optional names.
/// * `key` - Target lookup string.
/// * `exact` - `true` for exact match only, `false` for exact-then-unique-prefix (`$` / `exact = FALSE`).
///
/// # Returns
/// `Some(zero_based_index)` when matched unambiguously, otherwise `None`.
#[must_use]
pub fn match_name_index(names: &[Option<String>], key: &str, exact: bool) -> Option<usize> {
    if let Some(exact_idx) = names.iter().position(|cand| cand.as_deref() == Some(key)) {
        return Some(exact_idx);
    }
    if !exact && !key.is_empty() {
        let mut matched: Option<usize> = None;
        for (i, cand) in names.iter().enumerate() {
            if let Some(s) = cand
                && s.starts_with(key)
            {
                if matched.is_some() {
                    return None;
                }
                matched = Some(i);
            }
        }
        return matched;
    }
    None
}

/// Gathers non-negative numeric subscripts directly from an [`AltRepBox`] in `O(|nums|)` without materializing `ab`.
///
/// # Arguments
/// * `ab` - Source [`AltRepBox`].
/// * `nums` - Validated non-negative 1-based subscripts (`None` == `NA`, `Some(0)` skipped).
///
/// # Returns
/// `Some(RVal)` for `Logical`, `Int`, `Double`, and `Character` `AltRep` vectors, else `None`.
///
/// # Errors
/// Propagates virtual backing read errors.
fn gather_altrep_positive_subscripts(
    ab: &AltRepBox,
    nums: &[Option<i64>],
) -> RookResult<Option<RVal>> {
    let base_len = ab.vec.len();
    match ab.vec.elem_kind() {
        VecElemKind::Int => {
            let mut out = Vec::with_capacity(nums.len());
            for &item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(RInteger::NA),
                    Some(k) => {
                        let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                        if zb < base_len {
                            out.push(ab.vec.backing.get_i32(zb)?);
                        } else {
                            out.push(RInteger::NA);
                        }
                    }
                }
            }
            Ok(Some(RVal::int_vec(out)))
        }
        VecElemKind::Double => {
            let mut out = Vec::with_capacity(nums.len());
            for &item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(RDouble::NA),
                    Some(k) => {
                        let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                        if zb < base_len {
                            out.push(ab.vec.backing.get_f64(zb)?);
                        } else {
                            out.push(RDouble::NA);
                        }
                    }
                }
            }
            Ok(Some(RVal::dbl_vec(out)))
        }
        VecElemKind::Logical => {
            let mut out = Vec::with_capacity(nums.len());
            for &item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(RLogical::Na),
                    Some(k) => {
                        let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                        if zb < base_len {
                            let ri = ab.vec.backing.get_i32(zb)?;
                            let l = match ri.to_finite_i32() {
                                Some(0) => RLogical::False,
                                Some(_) => RLogical::True,
                                None => RLogical::Na,
                            };
                            out.push(l);
                        } else {
                            out.push(RLogical::Na);
                        }
                    }
                }
            }
            Ok(Some(RVal::lgl_vec(out)))
        }
        VecElemKind::Character => {
            let mut out = Vec::with_capacity(nums.len());
            for &item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(None),
                    Some(k) => {
                        let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                        if zb < base_len {
                            out.push(ab.vec.backing.get_str(zb)?);
                        } else {
                            out.push(None);
                        }
                    }
                }
            }
            Ok(Some(RVal::chr_vec(out)))
        }
        VecElemKind::Raw | VecElemKind::Complex | VecElemKind::List => Ok(None),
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
            CompactSeqMode::Double => Ok(RVal::scalar_dbl(RDouble::from_f64(
                rook_rt::seq::i64_to_f64_approx(v64),
            ))),
        };
    }
    if let RVal::AltRep(ab) = base {
        return match ab.vec.elem_kind() {
            VecElemKind::Int => Ok(RVal::scalar_int(ab.vec.backing.get_i32(pos_u64)?)),
            VecElemKind::Double => Ok(RVal::scalar_dbl(ab.vec.backing.get_f64(pos_u64)?)),
            VecElemKind::Character => Ok(RVal::scalar_chr(ab.vec.backing.get_str(pos_u64)?)),
            VecElemKind::Logical => {
                let ri = ab.vec.backing.get_i32(pos_u64)?;
                let lgl = match ri.to_finite_i32() {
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
                if let Some(RVal::List(enc_lb)) = vb
                    .attrs
                    .custom
                    .get(crate::string_builtins::HIDDEN_ENC_ATTR_KEY)
                    && let Some(enc_slot) = enc_lb
                        .elems
                        .get(pos)
                        .filter(|slot| !matches!(slot, RVal::Null))
                {
                    let mut attrs = RAttrs::default();
                    attrs.custom.insert(
                        crate::string_builtins::HIDDEN_ENC_ATTR_KEY.to_owned(),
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
        RVal::Call(lc) => {
            if pos == 0 {
                Ok(lc.head.clone())
            } else {
                Ok(lc
                    .args
                    .get(pos.saturating_sub(1))
                    .map_or(RVal::Null, |(_, v)| v.clone()))
            }
        }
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
#[allow(clippy::too_many_lines)]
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
            return extract_single_at(base, flat);
        }
        return Err(rt_err("incorrect number of subscripts"));
    };
    let idx_len = usize::try_from(idx.r_len_u64()).unwrap_or(0);
    if idx_len == 0 {
        return Err(rt_err("attempt to select less than one element"));
    }
    if idx_len > 1 {
        if matches!(base, RVal::List(_)) {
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
            return Ok(cur);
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
        let nms = base.attrs().and_then(|a| a.names.as_deref());
        if let Some(names) = nms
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

/// Writes the first scalar element of `rhs` into `dst[zb]` for matching `Integer` or `Double` storage.
///
/// # Arguments
/// * `dst` - Mutable destination [`AtomicStorage`].
/// * `zb` - Validated 0-based element index.
/// * `rhs` - Source scalar [`AtomicStorage`].
pub fn set_fast_scalar_slot(dst: &mut AtomicStorage, zb: usize, rhs: &AtomicStorage) {
    match (dst, rhs) {
        (AtomicStorage::Integer(d), AtomicStorage::Integer(rv)) => {
            let val = rv.first().copied().unwrap_or(RInteger::NA);
            let _ = d.get_mut(zb).map(|slot| *slot = val);
        }
        (AtomicStorage::Double(d), AtomicStorage::Double(rv)) => {
            let val = rv.first().copied().unwrap_or(RDouble::NA);
            let _ = d.get_mut(zb).map(|slot| *slot = val);
        }
        (
            AtomicStorage::Raw(_)
            | AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Double(_)
            | AtomicStorage::Complex(_)
            | AtomicStorage::Character(_),
            _,
        ) => {}
    }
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
#[allow(clippy::too_many_lines)]
pub fn apply_subassign_single(
    target: &mut RVal,
    subscripts: &[RVal],
    rhs: &RVal,
    cow_copies: &mut u64,
    warns: &mut Vec<&'static str>,
) -> RookResult<()> {
    if crate::linalg_sparse_builtins::is_sparse_s4(target) {
        return crate::linalg_sparse_builtins::apply_sparse_subassign(
            target, subscripts, rhs, cow_copies, warns,
        );
    }
    // Ultra-fast zero-copy single-owner scalar subassign path (`x[i] <- v`):
    if let [idx_one] = subscripts {
        if vec_set_scalar_fast(target, idx_one, rhs, cow_copies) {
            return Ok(());
        }
        if let RVal::Atomic(rc) = target
            && let RVal::Atomic(rhs_vb) = rhs
            && rhs_vb.storage.len() == 1
        {
            let scalar_idx = if let RVal::Atomic(ivb) = idx_one {
                match &ivb.storage {
                    AtomicStorage::Integer(v) if v.len() == 1 => {
                        v.first().and_then(|i| i.to_finite_i32()).map(i64::from)
                    }
                    AtomicStorage::Double(v) if v.len() == 1 => v.first().and_then(|d| {
                        if d.is_na_or_nan() || d.is_infinite() {
                            None
                        } else {
                            format!("{:.0}", d.to_f64().trunc()).parse::<i64>().ok()
                        }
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
            let zb =
                usize::try_from(scalar_idx.unwrap_or(0).saturating_sub(1)).unwrap_or(usize::MAX);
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
                return Ok(());
            }
        }
    }

    if matches!(target, RVal::Null) {
        if matches!(rhs, RVal::Null) {
            return Ok(());
        }
        *target = RVal::list_with_names(Vec::new(), None);
    }

    // Multi-dimensional subassignment `m[i, j] <- rhs`
    if let Some(dims) = target.attrs().and_then(|a| a.dim.clone())
        && subscripts.len() == dims.len()
        && dims.len() >= 2
    {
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
        for &d in &dims {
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
        return write_positions_into_target(target, &flat_positions, rhs, cow_copies, warns);
    }

    if subscripts.len() > 1 {
        return Err(rt_err("incorrect number of subscripts on matrix/vector"));
    }
    let idx = subscripts.first().unwrap_or(&RVal::MissingArg);
    let base_len = usize::try_from(target.r_len_u64()).unwrap_or(0);

    // List `lst[idx] <- NULL` deletes selected elements!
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
/// Returns [`rook_error::RookError::Runtime`] on `NA` subscripts with multi-element RHS or mixed signs.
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
        | CoerceRank::Expression => {
            let nums = numeric_subscripts(idx, warns)?;
            let any_neg = nums.iter().any(|x| x.is_some_and(|n| n < 0));
            let any_pos_or_na = nums.iter().any(|x| x.is_none_or(|n| n > 0));
            if any_neg && any_pos_or_na {
                return Err(rt_err("only 0's may be mixed with negative subscripts"));
            }
            if any_neg {
                let mut excl = BTreeSet::new();
                for n in nums.into_iter().flatten() {
                    let zb =
                        usize::try_from(n.saturating_neg().saturating_sub(1)).unwrap_or(usize::MAX);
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
                    Some(k) => {
                        let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(0);
                        out.push((zb, None));
                    }
                }
            }
            Ok(out)
        }
    }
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
#[allow(clippy::too_many_lines)]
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
        return Ok(());
    }

    // Materialize or promote atomic target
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
            let pad = if positions.iter().all(|(_, nm)| nm.is_none()) {
                Some(String::new())
            } else {
                None
            };
            nms.resize(new_len, pad);
        }
        for (pos, new_nm) in positions {
            if let (Some(nm), Some(nms)) = (new_nm, &mut vb.attrs.names) {
                let _ = nms.get_mut(*pos).map(|nslot| *nslot = Some(nm.clone()));
            }
        }

        match &mut vb.storage {
            AtomicStorage::Raw(dst) => {
                if dst.len() < new_len {
                    dst.resize(new_len, 0);
                }
                let rv = to_raw_vec(rhs, warns).unwrap_or_default();
                for (i, (pos, _)) in positions.iter().enumerate() {
                    let val = rv
                        .get(i.checked_rem(rhs_len).unwrap_or(0))
                        .copied()
                        .unwrap_or(0);
                    let _ = dst.get_mut(*pos).map(|slot| *slot = val);
                }
            }
            AtomicStorage::Logical(dst) => {
                if dst.len() < new_len {
                    dst.resize(new_len, RLogical::Na);
                }
                let rv = to_lgl_vec(rhs).unwrap_or_default();
                for (i, (pos, _)) in positions.iter().enumerate() {
                    let val = rv
                        .get(i.checked_rem(rhs_len).unwrap_or(0))
                        .copied()
                        .unwrap_or(RLogical::Na);
                    let _ = dst.get_mut(*pos).map(|slot| *slot = val);
                }
            }
            AtomicStorage::Integer(dst) => {
                if dst.len() < new_len {
                    dst.resize(new_len, RInteger::NA);
                }
                let rv = to_int_vec(rhs, warns)?;
                for (i, (pos, _)) in positions.iter().enumerate() {
                    let val = rv
                        .get(i.checked_rem(rhs_len).unwrap_or(0))
                        .copied()
                        .unwrap_or(RInteger::NA);
                    let _ = dst.get_mut(*pos).map(|slot| *slot = val);
                }
            }
            AtomicStorage::Double(dst) => {
                if dst.len() < new_len {
                    dst.resize(new_len, RDouble::NA);
                }
                let rv = to_dbl_vec(rhs, warns)?;
                for (i, (pos, _)) in positions.iter().enumerate() {
                    let val = rv
                        .get(i.checked_rem(rhs_len).unwrap_or(0))
                        .copied()
                        .unwrap_or(RDouble::NA);
                    let _ = dst.get_mut(*pos).map(|slot| *slot = val);
                }
            }
            AtomicStorage::Complex(dst) => {
                if dst.len() < new_len {
                    dst.resize(new_len, RComplex::NA);
                }
                let rv = to_cplx_vec(rhs, warns)?;
                for (i, (pos, _)) in positions.iter().enumerate() {
                    let val = rv
                        .get(i.checked_rem(rhs_len).unwrap_or(0))
                        .copied()
                        .unwrap_or(RComplex::NA);
                    let _ = dst.get_mut(*pos).map(|slot| *slot = val);
                }
            }
            AtomicStorage::Character(dst) => {
                if dst.len() < new_len {
                    dst.resize(new_len, None);
                }
                let rv = to_chr_vec(rhs)?;
                for (i, (pos, _)) in positions.iter().enumerate() {
                    let val = rv
                        .get(i.checked_rem(rhs_len).unwrap_or(0))
                        .cloned()
                        .flatten();
                    let _ = dst.get_mut(*pos).map(|slot| *slot = val);
                }
            }
        }
        Ok(())
    })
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
#[allow(clippy::too_many_lines)]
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
        return Ok(());
    }

    if rhs.r_len_u64() != 1 {
        return Err(rt_err("more elements supplied than there are to replace"));
    }
    apply_subassign_single(target, std::slice::from_ref(idx), rhs, cow_copies, warns)
}
