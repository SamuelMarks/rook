// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room base R primitives (`rook-rt-text::primitives`).
//!
//! Provides:
//! - Type queries & lengths: `typeof`, `mode`, `storage.mode`, `length`.
//! - Vector/list construction & attributes: `c`, `list`, `unlist`, `names`, `attr`, `dim`, `dimnames`.
//! - Search, set, & ordering: `match`, `unique`, `duplicated`, `sort`, `order`.
//! - Character & regular expressions: `paste`, `sprintf`, `sub`, `gsub`, `grep`.
//! - Inspection & deparsing: `print`, `str`, `dput`.

/// Character formatting, `paste`, `sprintf`, `sub`/`gsub`/`grep`, `print`, `str`, and `dput`.
///
mod text_format;
/// `c`, `list`, `unlist`, scalar coercions, and hash-set `match` / `unique` / `duplicated`.
///
mod vectors_lists;

pub use self::text_format::{
    SprintfArg, format_r_double, prim_dput, prim_grep, prim_gsub, prim_paste, prim_print,
    prim_sprintf, prim_str, prim_sub,
};
pub use self::vectors_lists::{
    prim_as_double_scalar, prim_as_int_scalar, prim_as_logical_scalar, prim_as_raw_scalar, prim_c,
    prim_duplicated, prim_list, prim_match_keys, prim_unique, prim_unlist,
};

use rook_core::{InternedStr, RDouble, RInteger, SymbolId};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::{DecodedSexp, Sexp, VecElemKind, VecId};
use rook_rt_core::heap::{AttrTable, RtHeap, VecData};
use rook_rt_core::seq::CompactSeqDesc;

/// Returns R's `typeof(val)` string (`"NULL"`, `"logical"`, `"integer"`, `"double"`, etc.).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// Static `typeof` string.
#[must_use]
pub fn prim_typeof(heap: &RtHeap, val: Sexp) -> &'static str {
    let Some(dec) = val.decode() else {
        return "NULL";
    };
    match dec {
        DecodedSexp::Null => "NULL",
        DecodedSexp::Logical(_) => "logical",
        DecodedSexp::Int(_) => "integer",
        DecodedSexp::Double(_) => "double",
        DecodedSexp::Raw(_) => "raw",
        DecodedSexp::Str(_) => "character",
        DecodedSexp::CompactSeq(sid) => {
            if heap.seq_slot(sid).is_ok_and(CompactSeqDesc::fits_in_i32) {
                "integer"
            } else {
                "double"
            }
        }
        DecodedSexp::Environment(_) => "environment",
        DecodedSexp::Promise(_) => "promise",
        DecodedSexp::Closure(_) => "closure",
        DecodedSexp::S4Object(_) => "S4",
        DecodedSexp::Vector(vid) => match heap.vec_slot(vid).map(|s| s.header.elem_kind) {
            Ok(VecElemKind::Logical) => "logical",
            Ok(VecElemKind::Int) => "integer",
            Ok(VecElemKind::Double) => "double",
            Ok(VecElemKind::Complex) => "complex",
            Ok(VecElemKind::Raw) => "raw",
            Ok(VecElemKind::Character) => "character",
            Ok(VecElemKind::List) => "list",
            Err(_) => "NULL",
        },
    }
}

/// Returns R's `mode(val)` (`"numeric"` for `"integer"`/`"double"`, `"function"` for `"closure"`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// Static `mode` string.
#[must_use]
pub fn prim_mode(heap: &RtHeap, val: Sexp) -> &'static str {
    match prim_typeof(heap, val) {
        "integer" | "double" => "numeric",
        "closure" => "function",
        other => other,
    }
}

/// Returns R's `storage.mode(val)` (`"function"` for `"closure"`, otherwise identical to `typeof`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// Static `storage.mode` string.
#[must_use]
pub fn prim_storage_mode(heap: &RtHeap, val: Sexp) -> &'static str {
    match prim_typeof(heap, val) {
        "closure" => "function",
        other => other,
    }
}

/// Evaluates `length(val)` in `O(1)` time across scalars, heap vectors, and compact sequences.
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// `64`-bit element count.
#[must_use]
pub fn prim_length(heap: &RtHeap, val: Sexp) -> u64 {
    let Some(dec) = val.decode() else {
        return 0;
    };
    match dec {
        DecodedSexp::Null => 0,
        DecodedSexp::Logical(_)
        | DecodedSexp::Int(_)
        | DecodedSexp::Double(_)
        | DecodedSexp::Raw(_)
        | DecodedSexp::Str(_)
        | DecodedSexp::Closure(_)
        | DecodedSexp::S4Object(_)
        | DecodedSexp::Promise(_) => 1,
        DecodedSexp::Vector(vid) => heap.vec_slot(vid).map_or(0, |s| s.header.len),
        DecodedSexp::CompactSeq(sid) => heap.seq_slot(sid).map_or(0, |d| d.len),
        DecodedSexp::Environment(eid) => heap.envs.frame(eid).map_or(0, |f| {
            u64::try_from(f.bindings.all_values().len()).unwrap_or(0)
        }),
    }
}

/// Ensures `val` is a `Unique` heap [`VecId`] before attribute mutation (`names<-`, `dim<-`, `attr<-`).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Input [`Sexp`].
///
/// # Returns
/// Mutable single-owner [`VecId`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `val` is `NULL` or cannot hold vector attributes.
fn ensure_mutable_attr_vec(heap: &mut RtHeap, val: Sexp) -> RookResult<VecId> {
    match val.decode() {
        Some(DecodedSexp::Vector(vid)) => heap.ensure_unique_vec(vid),
        Some(DecodedSexp::CompactSeq(sid)) => heap.materialize_seq_for_mutation(sid),
        Some(DecodedSexp::Int(i)) => Ok(heap.alloc_vec(VecData::Int(vec![i])).0),
        Some(DecodedSexp::Double(d)) => Ok(heap.alloc_vec(VecData::Double(vec![d])).0),
        Some(DecodedSexp::Logical(l)) => Ok(heap.alloc_vec(VecData::Logical(vec![l])).0),
        Some(DecodedSexp::Str(s)) => Ok(heap.alloc_vec(VecData::Character(vec![s])).0),
        Some(DecodedSexp::Raw(r)) => Ok(heap.alloc_vec(VecData::Raw(vec![r])).0),
        None
        | Some(
            DecodedSexp::Null
            | DecodedSexp::Environment(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::S4Object(_),
        ) => Err(RookError::Runtime {
            message: "attempt to set an attribute on NULL or non-vector".to_owned(),
            span: None,
        }),
    }
}

/// Reads `names(val)` (`Sexp::NULL` when unattributed, or `Character` vector).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// `Character` [`Sexp`] or [`Sexp::NULL`].
pub fn prim_names(heap: &mut RtHeap, val: Sexp) -> Sexp {
    if let Some(DecodedSexp::Vector(vid)) = val.decode()
        && let Ok(slot) = heap.vec_slot(vid)
        && let Some(ns) = slot.attrs.names.clone()
    {
        return heap.alloc_vec(VecData::Character(ns)).1;
    }
    Sexp::NULL
}

/// Sets `names(val) <- new_names` under `COW` semantics (padding shorter names with `NA_character_`).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `new_names` - `None` to clear names, or `Some(names)`.
///
/// # Returns
/// Updated [`Sexp`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `new_names` exceeds `length(val)` or `val` is `NULL`.
pub fn prim_set_names(
    heap: &mut RtHeap,
    val: Sexp,
    new_names: Option<Vec<InternedStr>>,
) -> RookResult<Sexp> {
    let vid = ensure_mutable_attr_vec(heap, val)?;
    let vlen = heap
        .vecs
        .get(vid.zero_index())
        .map_or(0, |s| usize::try_from(s.header.len).unwrap_or(0));
    let normalized = match new_names {
        None => None,
        Some(mut ns) => {
            if ns.len() > vlen {
                return Err(RookError::Runtime {
                    message: "'names' attribute must be the same length as the vector".to_owned(),
                    span: None,
                });
            }
            while ns.len() < vlen {
                ns.push(InternedStr::Na);
            }
            Some(ns)
        }
    };
    let flags = heap.vecs.get_mut(vid.zero_index()).map_or_default(|slot| {
        slot.attrs.names = normalized;
        slot.sync_header();
        slot.header.flags
    });
    Ok(Sexp::vector(vid, flags))
}

/// Reads `dim(val)` (`Int` vector or `Sexp::NULL`).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// `Int` [`Sexp`] or [`Sexp::NULL`].
pub fn prim_dim(heap: &mut RtHeap, val: Sexp) -> Sexp {
    if let Some(DecodedSexp::Vector(vid)) = val.decode()
        && let Ok(slot) = heap.vec_slot(vid)
        && let Some(dims) = &slot.attrs.dim
    {
        let ints: Vec<RInteger> = dims
            .iter()
            .map(|&d| {
                i32::try_from(d)
                    .ok()
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(RInteger::NA)
            })
            .collect();
        return heap.alloc_vec(VecData::Int(ints)).1;
    }
    Sexp::NULL
}

/// Sets `dim(val) <- new_dims` under `COW` semantics, validating `prod(dims) == length(val)`.
///
/// Drops `names` per R rules whenever `dim` is assigned.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `new_dims` - `None` to strip dimensions, or `Some(extents)`.
///
/// # Returns
/// Updated [`Sexp`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `prod(dims) != length(val)`.
pub fn prim_set_dim(heap: &mut RtHeap, val: Sexp, new_dims: Option<Vec<u64>>) -> RookResult<Sexp> {
    let vid = ensure_mutable_attr_vec(heap, val)?;
    let vlen = heap.vecs.get(vid.zero_index()).map_or(0, |s| s.header.len);
    if let Some(dims) = &new_dims {
        if dims.is_empty() {
            return Err(RookError::Runtime {
                message: "length-0 dimension vector is invalid".to_owned(),
                span: None,
            });
        }
        let mut prod = 1_u64;
        for &d in dims {
            prod = prod.checked_mul(d).ok_or_else(|| RookError::Runtime {
                message: "dimensions product overflow".to_owned(),
                span: None,
            })?;
        }
        if prod != vlen {
            return Err(RookError::Runtime {
                message: format!(
                    "dims [product {prod}] do not match the length of object [{vlen}]"
                ),
                span: None,
            });
        }
    }
    let flags = heap.vecs.get_mut(vid.zero_index()).map_or_default(|slot| {
        slot.attrs.dim = new_dims;
        slot.attrs.dimnames = None;
        if slot.attrs.dim.is_some() {
            slot.attrs.names = None;
        }
        slot.sync_header();
        slot.header.flags
    });
    Ok(Sexp::vector(vid, flags))
}

/// Reads `dimnames(val)`.
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// Cloned `dimnames` axis table, if present.
#[must_use]
pub fn prim_dimnames(heap: &RtHeap, val: Sexp) -> Option<Vec<Option<Vec<InternedStr>>>> {
    let DecodedSexp::Vector(vid) = val.decode()? else {
        return None;
    };
    heap.vec_slot(vid).ok()?.attrs.dimnames.clone()
}

/// Sets `dimnames(val) <- new_dimnames` under `COW` semantics, validating axis arity and lengths.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target matrix/array [`Sexp`].
/// * `new_dimnames` - Per-axis optional name vectors (`None` clears `dimnames`).
///
/// # Returns
/// Updated [`Sexp`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `val` has no `dim` or axis lengths mismatch.
pub fn prim_set_dimnames(
    heap: &mut RtHeap,
    val: Sexp,
    new_dimnames: Option<Vec<Option<Vec<InternedStr>>>>,
) -> RookResult<Sexp> {
    let vid = ensure_mutable_attr_vec(heap, val)?;
    let dims = heap
        .vecs
        .get(vid.zero_index())
        .and_then(|s| s.attrs.dim.clone())
        .ok_or_else(|| RookError::Runtime {
            message: "'dimnames' applied to non-array".to_owned(),
            span: None,
        })?;
    if let Some(dn) = &new_dimnames {
        if dn.len() != dims.len() {
            return Err(RookError::Runtime {
                message: "length of 'dimnames' must match that of 'dims'".to_owned(),
                span: None,
            });
        }
        for (axis_names, &ext) in dn.iter().zip(dims.iter()) {
            if let Some(ns) = axis_names
                && u64::try_from(ns.len()).unwrap_or(0) != ext
            {
                return Err(RookError::Runtime {
                    message: "length of 'dimnames' axis does not match array extent".to_owned(),
                    span: None,
                });
            }
        }
    }
    let flags = heap.vecs.get_mut(vid.zero_index()).map_or_default(|slot| {
        slot.attrs.dimnames = new_dimnames;
        slot.sync_header();
        slot.header.flags
    });
    Ok(Sexp::vector(vid, flags))
}

/// Reads custom attribute `attr(val, which)` (`Sexp::NULL` when absent).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `which` - Attribute [`SymbolId`].
///
/// # Returns
/// Attribute [`Sexp`] or [`Sexp::NULL`].
#[must_use]
pub fn prim_attr(heap: &RtHeap, val: Sexp, which: SymbolId) -> Sexp {
    if let Some(DecodedSexp::Vector(vid)) = val.decode()
        && let Ok(slot) = heap.vec_slot(vid)
        && let Some(&av) = slot.attrs.extra.get(&which)
    {
        return av;
    }
    Sexp::NULL
}

/// Sets or clears custom `attr(val, which) <- attr_val` (`Sexp::NULL` removes `which`) under `COW`.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `which` - Attribute [`SymbolId`].
/// * `attr_val` - Assigned attribute [`Sexp`] (`Sexp::NULL` removes it).
///
/// # Returns
/// Updated [`Sexp`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if `val` is `NULL`.
pub fn prim_set_attr(
    heap: &mut RtHeap,
    val: Sexp,
    which: SymbolId,
    attr_val: Sexp,
) -> RookResult<Sexp> {
    let vid = ensure_mutable_attr_vec(heap, val)?;
    if !attr_val.is_null() {
        heap.retain_sexp(attr_val);
    }
    let (prev, flags) = heap.vecs.get_mut(vid.zero_index()).map_or_default(|slot| {
        let p = if attr_val.is_null() {
            slot.attrs.extra.remove(&which)
        } else {
            slot.attrs.extra.insert(which, attr_val)
        };
        slot.sync_header();
        (p, slot.header.flags)
    });
    if let Some(old_v) = prev {
        heap.release_sexp(old_v);
    }
    Ok(Sexp::vector(vid, flags))
}

/// Reads the full [`AttrTable`] snapshot (`attributes(val)`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
///
/// # Returns
/// `Some(AttrTable)` when `val` has non-empty attributes, else `None`.
#[must_use]
pub fn prim_attributes(heap: &RtHeap, val: Sexp) -> Option<AttrTable> {
    let DecodedSexp::Vector(vid) = val.decode()? else {
        return None;
    };
    let slot = heap.vec_slot(vid).ok()?;
    if slot.attrs.is_empty() {
        None
    } else {
        Some(slot.attrs.clone())
    }
}

/// Evaluates 1-based `order(x, decreasing, na_last)` over [`RDouble`] elements.
///
/// `None` drops `NA`/`NaN`, `Some(true)` places `NA`s last, and `Some(false)` places `NA`s first.
///
/// # Arguments
/// * `values` - Input [`RDouble`] slice.
/// * `decreasing` - Sort descending when `true`.
/// * `na_last` - `None` (`na.last = NA`), `Some(true)`, or `Some(false)`.
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
#[must_use]
pub fn prim_order_doubles(
    values: &[RDouble],
    decreasing: bool,
    na_last: Option<bool>,
) -> Vec<RInteger> {
    crate::radix::radix_order_f64(
        values,
        crate::radix::SortDirection::from_decreasing(decreasing),
        crate::radix::NaSortPolicy::from_na_last(na_last),
    )
}

/// Evaluates `sort(x, decreasing, na_last)` over [`RDouble`] elements (`None` drops `NA`s).
///
/// # Arguments
/// * `values` - Input [`RDouble`] slice.
/// * `decreasing` - Sort descending when `true`.
/// * `na_last` - `None` (drop `NA`s), `Some(true)`, or `Some(false)`.
///
/// # Returns
/// Sorted `Vec<RDouble>`.
#[must_use]
pub fn prim_sort_doubles(
    values: &[RDouble],
    decreasing: bool,
    na_last: Option<bool>,
) -> Vec<RDouble> {
    crate::radix::radix_sort_f64(
        values,
        crate::radix::SortDirection::from_decreasing(decreasing),
        crate::radix::NaSortPolicy::from_na_last(na_last),
    )
}
