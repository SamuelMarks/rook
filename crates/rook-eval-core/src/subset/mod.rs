// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x subsetting (`[`, `[[`, `$`) and COW subassignment (`[<-`, `[[<-`, `$<-`) (`rook-eval-core::subset`).
//!
//! Supports all 7 single-bracket index modes, multi-dimensional array slicing with `drop`,
//! coordinate-matrix indexing, `O(1)` `CompactSeqDesc` indexing, recursive list `[[` indexing,
//! partial prefix matching, and zero-copy single-owner in-place subassignment.

/// Single-bracket `[`, multi-dimensional array, `AltRep`, `[[`, and `$` extraction routines.
///
pub mod extract;
/// Single-owner zero-copy COW `[<-`, multi-dimensional `[<-`, `[[<-`, and `$<-` subassignment.
///
pub mod subassign;

pub use extract::{eval_subset_double, eval_subset_single};
pub use subassign::{apply_subassign_double, apply_subassign_single};

use crate::coerce::{CoerceRank, rank_of, to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec};
use crate::value::{AltRepBox, AtomicStorage, CompactSeqMode, RAttrs, RVal, VecBox, rt_err};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt_core::seq::i64_to_f64_approx;
use rook_rt_core::{CompactSeqDesc, VecElemKind};
use std::collections::BTreeSet;
use std::rc::Rc;

/// Output element name state for a [`SelectedSlot`].
#[derive(Debug, Clone)]
pub enum SlotName {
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
    #[must_use]
    pub fn from_base(base_names: Option<&[Option<String>]>, idx: Option<usize>) -> Self {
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
    #[must_use]
    pub fn to_opt_string(&self) -> Option<String> {
        match self {
            Self::Named(s) => Some(s.clone()),
            Self::NotNamed | Self::NaName => None,
        }
    }
}

/// Resolved 1-D selection pairing optional 0-based source index (`None` == `NA` / `NULL`) with output name.
#[derive(Debug, Clone)]
pub struct SelectedSlot {
    /// `Some(zero_based_pos)` when in-bounds and non-`NA`, `None` for `NA` or out-of-bounds positive index.
    pub pos: Option<usize>,
    /// Output element name when source had `names` or character indexing was used.
    pub name: SlotName,
}

impl SelectedSlot {
    /// Constructs a [`SelectedSlot`] from optional 0-based `pos` and [`SlotName`].
    ///
    /// # Arguments
    /// * `pos` - Optional 0-based element index.
    /// * `name` - Resolved output [`SlotName`].
    ///
    /// # Returns
    /// Initialized [`SelectedSlot`].
    #[must_use]
    pub const fn new(pos: Option<usize>, name: SlotName) -> Self {
        Self { pos, name }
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

/// Extracts elements from `storage` according to `slots` and attaches `attrs`.
///
/// # Arguments
/// * `storage` - Source [`AtomicStorage`].
/// * `slots` - Selected positions (`None` -> `NA` / `0x00`).
/// * `attrs` - Output [`RAttrs`] (element names and optional factor class/levels).
///
/// # Returns
/// Extracted [`RVal::Atomic`].
pub(super) fn gather_atomic(
    storage: &AtomicStorage,
    slots: &[SelectedSlot],
    attrs: RAttrs,
) -> RVal {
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

/// Gathers non-negative numeric subscripts directly from a [`CompactSeqDesc`] in `O(|nums|)`.
///
/// # Arguments
/// * `seq` - Source [`CompactSeqDesc`].
/// * `mode` - Logical storage mode (`Integer` or `Double`).
/// * `nums` - Non-negative 1-based subscripts (`None` == `NA`, `Some(0)` skipped).
///
/// # Returns
/// Gathered [`RVal`].
pub(super) fn gather_compact_seq_positive(
    seq: &CompactSeqDesc,
    mode: CompactSeqMode,
    nums: &[Option<i64>],
) -> RVal {
    match mode {
        CompactSeqMode::Integer => {
            let mut out = Vec::with_capacity(nums.len());
            for &item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(RInteger::NA),
                    Some(k) => {
                        let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                        let elem = seq
                            .get_zero_based(zb)
                            .and_then(|v| i32::try_from(v).ok())
                            .map_or(RInteger::NA, RInteger::from_raw_abi);
                        out.push(elem);
                    }
                }
            }
            RVal::int_vec(out)
        }
        CompactSeqMode::Double => {
            let mut out = Vec::with_capacity(nums.len());
            for &item in nums {
                match item {
                    Some(0) => {}
                    None => out.push(RDouble::NA),
                    Some(k) => {
                        let zb = u64::try_from(k.saturating_sub(1)).unwrap_or(u64::MAX);
                        let elem = seq
                            .get_zero_based(zb)
                            .map_or(RDouble::NA, |v| RDouble::from_f64(i64_to_f64_approx(v)));
                        out.push(elem);
                    }
                }
            }
            RVal::dbl_vec(out)
        }
    }
}

/// Gathers non-negative numeric subscripts directly from an [`AltRepBox`] without full materialization.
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
pub(super) fn gather_altrep_positive_subscripts(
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
                        out.push(if zb < base_len {
                            ab.vec.backing.get_i32(zb)?
                        } else {
                            RInteger::NA
                        });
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
                        out.push(if zb < base_len {
                            ab.vec.backing.get_f64(zb)?
                        } else {
                            RDouble::NA
                        });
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
                        let lgl = if zb < base_len {
                            match ab.vec.backing.get_i32(zb)?.to_finite_i32() {
                                Some(0) => RLogical::False,
                                Some(_) => RLogical::True,
                                None => RLogical::Na,
                            }
                        } else {
                            RLogical::Na
                        };
                        out.push(lgl);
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
                        out.push(if zb < base_len {
                            ab.vec.backing.get_str(zb)?
                        } else {
                            None
                        });
                    }
                }
            }
            Ok(Some(RVal::chr_vec(out)))
        }
        VecElemKind::Raw | VecElemKind::Complex | VecElemKind::List => Ok(None),
    }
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
pub(super) fn numeric_subscripts(
    idx: &RVal,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<Option<i64>>> {
    if let RVal::CompactSeq(seq, ..) = idx {
        if seq.len > CompactSeqDesc::MAX_MATERIALIZE_LEN {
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
        if ab.vec.len() > CompactSeqDesc::MAX_MATERIALIZE_LEN {
            return Err(rt_err("subscript too long"));
        }
        let dbls = to_dbl_vec(idx, warns)?;
        return Ok(dbls
            .iter()
            .map(|d| {
                (!d.is_na_or_nan() && !d.is_infinite())
                    .then(|| format!("{:.0}", d.to_f64().trunc()).parse::<i64>().ok())
                    .flatten()
            })
            .collect());
    }
    if let RVal::Atomic(vb) = idx
        && let AtomicStorage::Double(dbls) = &vb.storage
    {
        return Ok(dbls
            .iter()
            .map(|d| {
                (!d.is_na_or_nan() && !d.is_infinite())
                    .then(|| format!("{:.0}", d.to_f64().trunc()).parse::<i64>().ok())
                    .flatten()
            })
            .collect());
    }
    let ints = to_int_vec(idx, warns)?;
    Ok(ints
        .into_iter()
        .map(|i| i.to_finite_i32().map(i64::from))
        .collect())
}

/// Resolves a `logical` subscript mask into [`SelectedSlot`] entries.
///
/// # Arguments
/// * `idx` - Logical subscript [`RVal`].
/// * `base_len` - Indexed vector length.
/// * `base_names` - Optional `names(base)`.
/// * `strict_oob` - Raises error on mask longer than `base_len` when `true`.
///
/// # Returns
/// Selected slot list.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] when `strict_oob && mask.len() > base_len`.
fn resolve_logical_slots(
    idx: &RVal,
    base_len: usize,
    base_names: Option<&[Option<String>]>,
    strict_oob: bool,
) -> RookResult<Vec<SelectedSlot>> {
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
        match mask
            .get(p.checked_rem(mask.len()).unwrap_or(0))
            .copied()
            .unwrap_or(RLogical::Na)
        {
            RLogical::False => {}
            RLogical::Na => out.push(SelectedSlot::new(
                None,
                SlotName::from_base(base_names, None),
            )),
            RLogical::True => {
                let pos = (p < base_len).then_some(p);
                out.push(SelectedSlot::new(pos, SlotName::from_base(base_names, pos)));
            }
        }
    }
    Ok(out)
}

/// Resolves a `character` subscript vector into [`SelectedSlot`] entries.
///
/// # Arguments
/// * `idx` - Character subscript [`RVal`].
/// * `base_names` - Optional `names(base)`.
/// * `strict_oob` - Raises error on unmatched non-`NA` key when `true`.
///
/// # Returns
/// Selected slot list.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on unmatched key when `strict_oob`.
fn resolve_character_slots(
    idx: &RVal,
    base_names: Option<&[Option<String>]>,
    strict_oob: bool,
) -> RookResult<Vec<SelectedSlot>> {
    let keys = to_chr_vec(idx).unwrap_or_default();
    let mut out = Vec::with_capacity(keys.len());
    for key_opt in keys {
        if let Some(key) = key_opt {
            let found = base_names.and_then(|nms| {
                nms.iter()
                    .position(|cand| cand.as_deref() == Some(key.as_str()))
            });
            if let Some(p) = found {
                out.push(SelectedSlot::new(Some(p), SlotName::Named(key)));
            } else if strict_oob {
                return Err(rt_err("subscript out of bounds"));
            } else {
                out.push(SelectedSlot::new(None, SlotName::NaName));
            }
        } else {
            let nm = if strict_oob {
                SlotName::from_base(base_names, None)
            } else {
                SlotName::NaName
            };
            out.push(SelectedSlot::new(None, nm));
        }
    }
    Ok(out)
}

/// Resolves positive, negative, zero, or `NA` numeric subscripts into [`SelectedSlot`] entries.
///
/// # Arguments
/// * `idx` - Integer or double subscript [`RVal`].
/// * `base_len` - Indexed vector length.
/// * `base_names` - Optional `names(base)`.
/// * `strict_oob` - Raises error on positive out-of-bounds index when `true`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Selected slot list.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on mixed positive/negative subscripts or OOB when `strict_oob`.
fn resolve_numeric_slots(
    idx: &RVal,
    base_len: usize,
    base_names: Option<&[Option<String>]>,
    strict_oob: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<SelectedSlot>> {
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
                let zb =
                    usize::try_from(n.saturating_neg().saturating_sub(1)).unwrap_or(usize::MAX);
                excluded.insert(zb);
            }
        }
        return Ok((0..base_len)
            .filter(|p| !excluded.contains(p))
            .map(|p| SelectedSlot::new(Some(p), SlotName::from_base(base_names, Some(p))))
            .collect());
    }

    let mut out = Vec::with_capacity(nums.len());
    for item in nums {
        match item {
            Some(0) => {}
            None => out.push(SelectedSlot::new(
                None,
                SlotName::from_base(base_names, None),
            )),
            Some(k) => {
                let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
                if zb < base_len {
                    out.push(SelectedSlot::new(
                        Some(zb),
                        SlotName::from_base(base_names, Some(zb)),
                    ));
                } else if strict_oob {
                    return Err(rt_err("subscript out of bounds"));
                } else {
                    out.push(SelectedSlot::new(
                        None,
                        SlotName::from_base(base_names, None),
                    ));
                }
            }
        }
    }
    Ok(out)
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
pub fn resolve_1d_slots(
    idx: &RVal,
    base_len: usize,
    base_names: Option<&[Option<String>]>,
    strict_oob: bool,
    warns: &mut Vec<&'static str>,
) -> RookResult<Vec<SelectedSlot>> {
    if matches!(idx, RVal::MissingArg) {
        return Ok((0..base_len)
            .map(|i| SelectedSlot::new(Some(i), SlotName::from_base(base_names, Some(i))))
            .collect());
    }
    match rank_of(idx)? {
        CoerceRank::Null => Ok(Vec::new()),
        CoerceRank::Logical => resolve_logical_slots(idx, base_len, base_names, strict_oob),
        CoerceRank::Character => resolve_character_slots(idx, base_names, strict_oob),
        CoerceRank::Integer | CoerceRank::Double => {
            resolve_numeric_slots(idx, base_len, base_names, strict_oob, warns)
        }
        CoerceRank::Raw | CoerceRank::Complex | CoerceRank::List | CoerceRank::Expression => {
            Err(rt_err("invalid subscript type"))
        }
    }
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

/// Fast 1-element scalar read (`x[i]`) for unattributed `Double`/`Integer` vectors and `1..=len` index.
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
    let k = ri.to_finite_i32().filter(|&n| n >= 1)?;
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
    let Some(k) = ri.to_finite_i32().filter(|&n| n >= 1) else {
        return false;
    };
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

/// Contiguous integer-vector gather fast path (`x[idx]`) for unattributed `Double`/`Integer` vectors.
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
                let k = ri.to_finite_i32().filter(|&n| n >= 1)?;
                let zb = usize::try_from(k.saturating_sub(1)).unwrap_or(usize::MAX);
                out.push(*src.get(zb)?);
            }
            Some(RVal::dbl_vec(out))
        }
        AtomicStorage::Integer(src) => {
            let mut out = Vec::with_capacity(indices.len());
            for &ri in indices {
                let k = ri.to_finite_i32().filter(|&n| n >= 1)?;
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
