// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room base R primitives (`rook-rt::primitives`):
//! - Type queries & lengths: `typeof`, `mode`, `storage.mode`, `length`.
//! - Vector/list construction & attributes: `c`, `list`, `unlist`, `names`, `attr`, `attributes`, `dim`, `dimnames`.
//! - Search, set, & ordering: `match`, `unique`, `duplicated`, `sort`, `order`.
//! - Character & regular expressions: `paste`, `sprintf`, `sub`, `gsub`, `grep`.
//! - Inspection & Deparsing: `print`, `str`, `dput`.

use crate::abi::{DecodedSexp, Sexp, VecElemKind, VecId};
use crate::heap::{AttrTable, RtHeap, VecData};
use regex::Regex;
use rook_core::{InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw, SymbolId};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::hash::Hash;

/// Returns R's `typeof(val)` string (`"NULL"`, `"logical"`, `"integer"`, `"double"`, `"complex"`,
/// `"character"`, `"raw"`, `"list"`, `"closure"`, `"environment"`, `"promise"`, `"S4"`).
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
            if heap
                .seq_slot(sid)
                .is_ok_and(crate::seq::CompactSeqDesc::fits_in_i32)
            {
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

/// Returns R's `mode(val)` (`"numeric"` for both `"integer"` and `"double"`, `"function"` for `"closure"`).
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

/// Constructs a generic `list(...)` (`VECSXP`) retaining each element.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `items` - Ordered list elements.
/// * `names` - Optional element names (`names(list)`).
///
/// # Returns
/// Allocated `Vector` [`Sexp`].
///
/// # Errors
/// Propagates invalid handle errors.
pub fn prim_list(
    heap: &mut RtHeap,
    items: Vec<Sexp>,
    names: Option<Vec<InternedStr>>,
) -> RookResult<Sexp> {
    for &item in &items {
        heap.retain_sexp(item);
    }
    let (vid, _) = heap.alloc_vec(VecData::List(items));
    let flags = heap.vecs.get_mut(vid.zero_index()).map_or_default(|slot| {
        slot.attrs.names = names;
        slot.sync_header();
        slot.header.flags
    });
    Ok(Sexp::vector(vid, flags))
}

/// Flattened atomic scalar element used during `c(...)` and `unlist(...)` coercion.
#[derive(Debug, Clone, Copy)]
enum FlatAtom {
    /// Raw byte.
    Raw(
        /// Raw byte payload.
        RRaw,
    ),
    /// Three-valued logical.
    Logical(
        /// Logical payload.
        RLogical,
    ),
    /// 32-bit integer.
    Int(
        /// Integer payload.
        RInteger,
    ),
    /// 64-bit IEEE-754 double.
    Double(
        /// Double payload.
        RDouble,
    ),
    /// Complex pair.
    Complex(
        /// Complex payload.
        RComplex,
    ),
    /// Character string.
    Str(
        /// Interned string payload.
        InternedStr,
    ),
}

impl FlatAtom {
    /// Returns R's coercion hierarchy rank (`1..=6`) for this scalar.
    ///
    /// # Returns
    /// Rank integer (`1` = `Raw` .. `6` = `Str`).
    const fn rank(self) -> u8 {
        match self {
            Self::Raw(_) => 1,
            Self::Logical(_) => 2,
            Self::Int(_) => 3,
            Self::Double(_) => 4,
            Self::Complex(_) => 5,
            Self::Str(_) => 6,
        }
    }

    /// Converts this [`FlatAtom`] back into a scalar/1-element [`Sexp`].
    ///
    /// # Arguments
    /// * `heap` - Mutable [`RtHeap`] (used to box `Complex` scalars).
    ///
    /// # Returns
    /// Scalar or 1-element [`Sexp`].
    fn into_sexp(self, heap: &mut RtHeap) -> Sexp {
        match self {
            Self::Raw(r) => Sexp::raw_byte(r),
            Self::Logical(l) => Sexp::logical(l),
            Self::Int(i) => Sexp::int(i),
            Self::Double(d) => Sexp::double(d),
            Self::Complex(z) => heap.alloc_vec(VecData::Complex(vec![z])).1,
            Self::Str(s) => Sexp::str_scalar(s),
        }
    }
}

/// Element collected during `c(...)` / `unlist(...)` flattening.
#[derive(Debug, Clone, Copy)]
enum CItem {
    /// Atomic scalar element.
    Atom(
        /// Flattened atomic value.
        FlatAtom,
    ),
    /// Non-atomic list/closure/environment/S4 element forcing `list` output mode.
    Boxed(
        /// Boxed runtime handle.
        Sexp,
    ),
}

/// Extracts atomic items from `items`, skipping non-atomic `Boxed` items (`unlist` on closures/envs).
///
/// # Arguments
/// * `items` - Flattened [`CItem`] vector.
///
/// # Returns
/// Filtered [`FlatAtom`] vector.
fn extract_flat_atoms(items: Vec<CItem>) -> Vec<FlatAtom> {
    items
        .into_iter()
        .filter_map(|it| match it {
            CItem::Atom(a) => Some(a),
            CItem::Boxed(_) => None,
        })
        .collect()
}

/// Concatenates `args` according to R's `c(...)` coercion hierarchy (`NULL < raw < logical <
/// integer < double < complex < character < list`).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `args` - Input [`Sexp`] slice.
/// * `interner` - Mutable [`SymbolInterner`] for character coercions.
///
/// # Returns
/// Concatenated [`Sexp`] (`Sexp::NULL` when all inputs are `NULL`).
///
/// # Errors
/// Propagates invalid handle or symbol interner errors.
pub fn prim_c(heap: &mut RtHeap, args: &[Sexp], interner: &mut SymbolInterner) -> RookResult<Sexp> {
    let mut items = Vec::new();
    let mut saw_list = false;
    flatten_for_c(heap, args, false, &mut items, &mut saw_list)?;
    if saw_list {
        let boxed: Vec<Sexp> = items
            .into_iter()
            .map(|it| match it {
                CItem::Atom(a) => a.into_sexp(heap),
                CItem::Boxed(s) => s,
            })
            .collect();
        return prim_list(heap, boxed, None);
    }
    let atoms = extract_flat_atoms(items);
    if atoms.is_empty() {
        return Ok(Sexp::NULL);
    }
    let target_rank = atoms.iter().map(|a| a.rank()).max().unwrap_or(1);
    build_coerced_atomic_vec(heap, &atoms, target_rank, interner)
}

/// Flattens `unlist(val)` recursively into a single atomic vector (coercing to highest atomic rank).
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `val` - Input list or vector [`Sexp`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Flattened atomic [`Sexp`] (`Sexp::NULL` if empty).
///
/// # Errors
/// Propagates heap or interner errors.
pub fn prim_unlist(
    heap: &mut RtHeap,
    val: Sexp,
    interner: &mut SymbolInterner,
) -> RookResult<Sexp> {
    let mut items = Vec::new();
    let mut saw_list = false;
    flatten_for_c(heap, &[val], true, &mut items, &mut saw_list)?;
    let atoms = extract_flat_atoms(items);
    if atoms.is_empty() {
        return Ok(Sexp::NULL);
    }
    let target_rank = atoms.iter().map(|a| a.rank()).max().unwrap_or(1);
    build_coerced_atomic_vec(heap, &atoms, target_rank, interner)
}

/// Expands nested vectors/sequences/lists into [`CItem`] elements.
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `inputs` - Input [`Sexp`] slice.
/// * `recursive_lists` - `true` for `unlist`, `false` to preserve `List` mode in `c`.
/// * `out` - Flattened [`CItem`] accumulator.
/// * `saw_list` - Set to `true` if a `List` or non-atomic object was encountered.
///
/// # Returns
/// `Ok(())` when all inputs are expanded into `out`.
///
/// # Errors
/// Propagates invalid handle errors.
fn flatten_for_c(
    heap: &RtHeap,
    inputs: &[Sexp],
    recursive_lists: bool,
    out: &mut Vec<CItem>,
    saw_list: &mut bool,
) -> RookResult<()> {
    for &item in inputs {
        let Some(dec) = item.decode() else {
            continue;
        };
        match dec {
            DecodedSexp::Null => {}
            DecodedSexp::Raw(r) => out.push(CItem::Atom(FlatAtom::Raw(r))),
            DecodedSexp::Logical(l) => out.push(CItem::Atom(FlatAtom::Logical(l))),
            DecodedSexp::Int(i) => out.push(CItem::Atom(FlatAtom::Int(i))),
            DecodedSexp::Double(d) => out.push(CItem::Atom(FlatAtom::Double(d))),
            DecodedSexp::Str(s) => out.push(CItem::Atom(FlatAtom::Str(s))),
            DecodedSexp::CompactSeq(sid) => {
                let seq_desc = *heap.seq_slot(sid)?;
                if let Some(ints) = seq_desc.materialize_i32() {
                    out.extend(ints.into_iter().map(|i| CItem::Atom(FlatAtom::Int(i))));
                } else {
                    for d in seq_desc.materialize_f64()? {
                        out.push(CItem::Atom(FlatAtom::Double(d)));
                    }
                }
            }
            DecodedSexp::Vector(vid) => {
                let slot = heap.vec_slot(vid)?;
                match &slot.data {
                    VecData::Raw(v) => {
                        out.extend(v.iter().copied().map(|r| CItem::Atom(FlatAtom::Raw(r))));
                    }
                    VecData::Logical(v) => {
                        out.extend(v.iter().copied().map(|l| CItem::Atom(FlatAtom::Logical(l))));
                    }
                    VecData::Int(v) => {
                        out.extend(v.iter().copied().map(|i| CItem::Atom(FlatAtom::Int(i))));
                    }
                    VecData::Double(v) => {
                        out.extend(v.iter().copied().map(|d| CItem::Atom(FlatAtom::Double(d))));
                    }
                    VecData::Complex(v) => {
                        out.extend(v.iter().copied().map(|z| CItem::Atom(FlatAtom::Complex(z))));
                    }
                    VecData::Character(v) => {
                        out.extend(v.iter().copied().map(|s| CItem::Atom(FlatAtom::Str(s))));
                    }
                    VecData::List(items) => {
                        if recursive_lists {
                            flatten_for_c(heap, items, true, out, saw_list)?;
                        } else {
                            *saw_list = true;
                            out.extend(items.iter().copied().map(CItem::Boxed));
                        }
                    }
                }
            }
            DecodedSexp::Environment(_)
            | DecodedSexp::Promise(_)
            | DecodedSexp::Closure(_)
            | DecodedSexp::S4Object(_) => {
                *saw_list = true;
                out.push(CItem::Boxed(item));
            }
        }
    }
    Ok(())
}

/// Coerces flattened [`FlatAtom`] items into a homogeneous [`VecData`] at `rank`.
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `items` - Flattened [`FlatAtom`] slice.
/// * `rank` - Coercion rank (`1..=6`).
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Allocated `Vector` [`Sexp`].
///
/// # Errors
/// Propagates symbol interner errors.
fn build_coerced_atomic_vec(
    heap: &mut RtHeap,
    items: &[FlatAtom],
    rank: u8,
    interner: &mut SymbolInterner,
) -> RookResult<Sexp> {
    let data = match rank {
        1 => VecData::Raw(
            items
                .iter()
                .map(|&a| prim_as_raw_scalar(a.into_sexp(heap)))
                .collect(),
        ),
        2 => VecData::Logical(
            items
                .iter()
                .map(|&a| prim_as_logical_scalar(a.into_sexp(heap)))
                .collect(),
        ),
        3 => VecData::Int(
            items
                .iter()
                .map(|&a| prim_as_int_scalar(a.into_sexp(heap)))
                .collect(),
        ),
        4 => VecData::Double(
            items
                .iter()
                .map(|&a| prim_as_double_scalar(a.into_sexp(heap)))
                .collect(),
        ),
        5 => VecData::Complex(
            items
                .iter()
                .map(|&a| coerce_atom_to_complex(heap, a))
                .collect(),
        ),
        _ => {
            let mut svec = Vec::with_capacity(items.len());
            for &a in items {
                svec.push(coerce_atom_to_str(a, interner)?);
            }
            VecData::Character(svec)
        }
    };
    Ok(heap.alloc_vec(data).1)
}

/// Coerces an atomic scalar [`Sexp`] to [`RRaw`] (`as.raw` scalar semantics, out-of-range -> `0x00`).
///
/// # Arguments
/// * `val` - Scalar [`Sexp`].
///
/// # Returns
/// Coerced [`RRaw`].
#[must_use]
pub fn prim_as_raw_scalar(val: Sexp) -> RRaw {
    match val.decode() {
        Some(DecodedSexp::Raw(r)) => r,
        Some(DecodedSexp::Logical(l)) => RRaw::new(u8::from(l.is_true())),
        Some(DecodedSexp::Int(i)) => i
            .to_finite_i32()
            .and_then(|v| u8::try_from(v).ok())
            .map_or(RRaw::ZERO, RRaw::new),
        _ => RRaw::ZERO,
    }
}

/// Coerces an atomic scalar [`Sexp`] to [`RLogical`] (`as.logical` scalar semantics).
///
/// # Arguments
/// * `val` - Scalar [`Sexp`].
///
/// # Returns
/// Coerced [`RLogical`].
#[must_use]
pub fn prim_as_logical_scalar(val: Sexp) -> RLogical {
    match val.decode() {
        Some(DecodedSexp::Logical(l)) => l,
        Some(DecodedSexp::Raw(r)) => RLogical::from_bool(r.byte() != 0),
        Some(DecodedSexp::Int(i)) => i.to_r_logical(),
        Some(DecodedSexp::Double(d)) => {
            if d.is_na_or_nan() {
                RLogical::Na
            } else {
                RLogical::from_bool(d.to_f64() != 0.0)
            }
        }
        _ => RLogical::Na,
    }
}

/// Coerces an atomic scalar [`Sexp`] to [`RInteger`] (`as.integer` scalar semantics).
///
/// # Arguments
/// * `val` - Scalar [`Sexp`].
///
/// # Returns
/// Coerced [`RInteger`].
#[must_use]
pub fn prim_as_int_scalar(val: Sexp) -> RInteger {
    match val.decode() {
        Some(DecodedSexp::Int(i)) => i,
        Some(DecodedSexp::Logical(l)) => l.to_r_integer(),
        Some(DecodedSexp::Raw(r)) => {
            RInteger::from_finite_i32(i32::from(r.byte())).unwrap_or(RInteger::ZERO)
        }
        _ => RInteger::NA,
    }
}

/// Coerces an atomic scalar [`Sexp`] to [`RDouble`] (`as.double` scalar semantics).
///
/// # Arguments
/// * `val` - Scalar [`Sexp`].
///
/// # Returns
/// Coerced [`RDouble`].
#[must_use]
pub fn prim_as_double_scalar(val: Sexp) -> RDouble {
    match val.decode() {
        Some(DecodedSexp::Double(d)) => d,
        Some(DecodedSexp::Int(i)) => i.to_r_double(),
        Some(DecodedSexp::Logical(l)) => l.to_r_double(),
        Some(DecodedSexp::Raw(r)) => RDouble::from_f64(f64::from(r.byte())),
        _ => RDouble::NA,
    }
}

/// Coerces a [`FlatAtom`] to [`RComplex`].
///
/// # Arguments
/// * `heap` - Mutable [`RtHeap`].
/// * `atom` - [`FlatAtom`].
///
/// # Returns
/// Coerced [`RComplex`].
fn coerce_atom_to_complex(heap: &mut RtHeap, atom: FlatAtom) -> RComplex {
    if let FlatAtom::Complex(z) = atom {
        z
    } else {
        let d = prim_as_double_scalar(atom.into_sexp(heap));
        let im = if d.is_na_real() {
            RDouble::NA
        } else {
            RDouble::ZERO
        };
        RComplex::new(d, im)
    }
}

/// Coerces a [`FlatAtom`] to [`InternedStr`].
///
/// # Arguments
/// * `atom` - [`FlatAtom`].
/// * `interner` - Mutable [`SymbolInterner`].
///
/// # Returns
/// Coerced [`InternedStr`].
///
/// # Errors
/// Propagates symbol interning errors.
fn coerce_atom_to_str(atom: FlatAtom, interner: &mut SymbolInterner) -> RookResult<InternedStr> {
    match atom {
        FlatAtom::Str(s) => Ok(s),
        FlatAtom::Logical(l) => {
            if l.is_na() {
                Ok(InternedStr::Na)
            } else {
                Ok(InternedStr::Present(interner.intern(&l.to_string())?))
            }
        }
        FlatAtom::Int(i) => match i.to_finite_i32() {
            None => Ok(InternedStr::Na),
            Some(n) => Ok(InternedStr::Present(interner.intern(&n.to_string())?)),
        },
        FlatAtom::Double(d) => {
            if d.is_na_real() {
                Ok(InternedStr::Na)
            } else {
                Ok(InternedStr::Present(interner.intern(&format_r_double(d))?))
            }
        }
        FlatAtom::Raw(r) => Ok(InternedStr::Present(interner.intern(&r.to_string())?)),
        FlatAtom::Complex(z) => {
            if z.re.is_na_real() || z.im.is_na_real() {
                Ok(InternedStr::Na)
            } else {
                Ok(InternedStr::Present(interner.intern(&z.to_string())?))
            }
        }
    }
}

/// Formats an [`RDouble`] in clean R print notation (`NaN`, `Inf`, `-Inf`, integer-valued floats
/// without trailing `.0`).
///
/// # Arguments
/// * `d` - [`RDouble`].
///
/// # Returns
/// Formatted string.
#[must_use]
pub fn format_r_double(d: RDouble) -> String {
    if d.is_na_real() {
        "NA".to_owned()
    } else if d.is_nan_not_na() {
        "NaN".to_owned()
    } else if d.to_f64() == f64::INFINITY {
        "Inf".to_owned()
    } else if d.to_f64() == f64::NEG_INFINITY {
        "-Inf".to_owned()
    } else {
        let fv = d.to_f64();
        if fv == 0.0 && fv.is_sign_negative() {
            "-0".to_owned()
        } else {
            format!("{fv}")
        }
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

/// Sets `names(val) <- new_names` under `COW` value semantics (padding shorter names with `NA_character_`).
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

/// Sets `dim(val) <- new_dims` under `COW` value semantics, validating product == `length(val)`
/// and dropping `names` per R rules when `dim` is assigned.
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

/// Evaluates `match(x, table, nomatch)` using exact R equality (distinguishing `NA_real_` from `NaN`!).
///
/// # Arguments
/// * `x` - Query keys.
/// * `table` - Lookup table keys.
/// * `nomatch` - Fallback [`RInteger`] when unfound (`RInteger::NA` by default).
///
/// # Returns
/// 1-based match positions (`Vec<RInteger>`).
#[must_use]
pub fn prim_match_keys<K: Eq + Hash + Clone>(
    x: &[K],
    table: &[K],
    nomatch: RInteger,
) -> Vec<RInteger> {
    let mut first_pos: HashMap<K, RInteger> = HashMap::with_capacity(table.len());
    for (idx, item) in table.iter().enumerate() {
        let one_based = idx
            .checked_add(1)
            .and_then(|p| i32::try_from(p).ok())
            .and_then(RInteger::from_finite_i32)
            .unwrap_or(RInteger::NA);
        first_pos.entry(item.clone()).or_insert(one_based);
    }
    x.iter()
        .map(|q| first_pos.get(q).copied().unwrap_or(nomatch))
        .collect()
}

/// Evaluates `duplicated(x)` preserving first occurrences (`FALSE`) and flagging subsequent
/// duplicates (`TRUE`), distinguishing `NA_real_` from `NaN`.
///
/// # Arguments
/// * `items` - Slice of hashable elements.
///
/// # Returns
/// `Vec<RLogical>` of `TRUE`/`FALSE` duplicate flags.
#[must_use]
pub fn prim_duplicated<K: Eq + Hash + Clone>(items: &[K]) -> Vec<RLogical> {
    let mut seen = HashSet::with_capacity(items.len());
    items
        .iter()
        .map(|k| RLogical::from_bool(!seen.insert(k.clone())))
        .collect()
}

/// Evaluates `unique(x)` preserving input encounter order.
///
/// # Arguments
/// * `items` - Slice of elements.
///
/// # Returns
/// Deduplicated `Vec<K>`.
#[must_use]
pub fn prim_unique<K: Eq + Hash + Clone>(items: &[K]) -> Vec<K> {
    let mut seen = HashSet::with_capacity(items.len());
    let mut out = Vec::new();
    for k in items {
        if seen.insert(k.clone()) {
            out.push(k.clone());
        }
    }
    out
}

/// Evaluates 1-based `order(x, decreasing, na_last)` over [`RDouble`] elements (`None` drops `NA`/`NaN`,
/// `Some(true)` places `NA`s last, `Some(false)` places `NA`s first).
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
    let mut finite_pairs: Vec<(usize, f64)> = Vec::new();
    let mut na_indices: Vec<usize> = Vec::new();
    for (idx, &v) in values.iter().enumerate() {
        if v.is_na_or_nan() {
            na_indices.push(idx);
        } else {
            finite_pairs.push((idx, v.to_f64()));
        }
    }
    finite_pairs.sort_by(|(ia, va), (ib, vb)| {
        let cmp = va.total_cmp(vb);
        let dir = if decreasing { cmp.reverse() } else { cmp };
        dir.then_with(|| ia.cmp(ib))
    });
    let mut ordered_zero = Vec::new();
    if na_last == Some(false) {
        ordered_zero.extend(na_indices.iter().copied());
    }
    ordered_zero.extend(finite_pairs.into_iter().map(|(i, _)| i));
    if na_last == Some(true) {
        ordered_zero.extend(na_indices);
    }
    ordered_zero
        .into_iter()
        .map(|z| {
            z.checked_add(1)
                .and_then(|o| i32::try_from(o).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)
        })
        .collect()
}

/// Evaluates `sort(x, decreasing, na_last)` over [`RDouble`] elements (`sort(x)` defaults to `na.last = NA`).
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
    prim_order_doubles(values, decreasing, na_last)
        .into_iter()
        .map(|one_idx| {
            let z = one_idx
                .to_finite_i32()
                .and_then(|o| o.checked_sub(1))
                .and_then(|o| usize::try_from(o).ok())
                .unwrap_or(0);
            values.get(z).copied().unwrap_or(RDouble::NA)
        })
        .collect()
}

/// Evaluates recycled `paste(..., sep = sep, collapse = collapse)`.
///
/// # Arguments
/// * `columns` - Character vectors (`&[Vec<String>]`) to recycle and join row-wise.
/// * `sep` - Intra-element separator (`" "` for `paste`, `""` for `paste0`).
/// * `collapse` - Optional inter-element collapse string (`Some` collapses to 1 string).
///
/// # Returns
/// Resulting `Vec<String>`.
#[must_use]
pub fn prim_paste(columns: &[Vec<String>], sep: &str, collapse: Option<&str>) -> Vec<String> {
    if columns.is_empty() || columns.iter().any(Vec::is_empty) {
        return if collapse.is_some() {
            vec![String::new()]
        } else {
            Vec::new()
        };
    }
    let max_len = columns.iter().map(Vec::len).max().unwrap_or(0);
    let mut rows = Vec::with_capacity(max_len);
    for r in 0..max_len {
        let mut parts = Vec::with_capacity(columns.len());
        for col in columns {
            let idx = r.checked_rem(col.len()).unwrap_or(0);
            parts.push(col.get(idx).map_or("", String::as_str));
        }
        rows.push(parts.join(sep));
    }
    match collapse {
        Some(csep) => vec![rows.join(csep)],
        None => rows,
    }
}

/// Typed scalar argument for clean-room [`prim_sprintf`].
#[derive(Debug, Clone, PartialEq)]
pub enum SprintfArg {
    /// Integer `%d` / `%i`.
    Int(
        /// Signed integer value.
        i64,
    ),
    /// Floating-point `%f` / `%.Nf` / `%e`.
    Float(
        /// `f64` value.
        f64,
    ),
    /// String `%s`.
    Str(
        /// UTF-8 string value.
        String,
    ),
}

/// Evaluates clean-room `sprintf(fmt, args)` supporting `%%`, `%s`, `%d`/`%i`, `%f`, and `%.<p>f`.
///
/// # Arguments
/// * `fmt_str` - Format template.
/// * `args` - Positional [`SprintfArg`] values.
///
/// # Returns
/// Formatted string.
///
/// # Errors
/// Returns [`RookError::Runtime`] on missing arguments or unsupported format specifiers.
pub fn prim_sprintf(fmt_str: &str, args: &[SprintfArg]) -> RookResult<String> {
    let mut out = String::new();
    let chars: Vec<char> = fmt_str.chars().collect();
    let mut pos = 0_usize;
    let mut arg_idx = 0_usize;

    while let Some(&ch) = chars.get(pos) {
        if ch != '%' {
            out.push(ch);
            pos = pos.saturating_add(1);
            continue;
        }
        pos = pos.saturating_add(1);
        if chars.get(pos) == Some(&'%') {
            out.push('%');
            pos = pos.saturating_add(1);
            continue;
        }
        let precision = if chars.get(pos) == Some(&'.') {
            pos = pos.saturating_add(1);
            let mut p_val = 0_usize;
            while let Some(d) = chars.get(pos).and_then(|c| c.to_digit(10)) {
                p_val = p_val
                    .saturating_mul(10)
                    .saturating_add(usize::try_from(d).unwrap_or(0));
                pos = pos.saturating_add(1);
            }
            Some(p_val)
        } else {
            None
        };
        let spec = chars.get(pos).copied().ok_or_else(|| RookError::Runtime {
            message: "unterminated '%' format in sprintf".to_owned(),
            span: None,
        })?;
        pos = pos.saturating_add(1);
        let arg = args.get(arg_idx).ok_or_else(|| RookError::Runtime {
            message: "too few arguments for sprintf format".to_owned(),
            span: None,
        })?;
        arg_idx = arg_idx.saturating_add(1);
        format_sprintf_spec(&mut out, spec, precision, arg)?;
    }
    Ok(out)
}

/// Renders one `sprintf` conversion specifier into `out`.
///
/// # Arguments
/// * `out` - Destination buffer.
/// * `spec` - Specifier character (`'d'`, `'i'`, `'f'`, `'s'`).
/// * `precision` - Optional `.N` precision.
/// * `arg` - [`SprintfArg`].
///
/// # Returns
/// `Ok(())` when `arg` is formatted into `out`.
///
/// # Errors
/// Returns [`RookError::Runtime`] on type mismatch or unknown specifier.
fn format_sprintf_spec(
    out: &mut String,
    spec: char,
    precision: Option<usize>,
    arg: &SprintfArg,
) -> RookResult<()> {
    match (spec, arg) {
        ('d' | 'i', SprintfArg::Int(v)) => {
            let _ = write!(out, "{v}");
            Ok(())
        }
        ('f', SprintfArg::Float(v)) => {
            let prec = precision.unwrap_or(6);
            let _ = write!(out, "{v:.prec$}");
            Ok(())
        }
        ('s', SprintfArg::Str(s)) => {
            out.push_str(s);
            Ok(())
        }
        _ => Err(RookError::Runtime {
            message: format!("invalid format '%{spec}' or argument type in sprintf"),
            span: None,
        }),
    }
}

/// Evaluates `sub(pattern, replacement, x)` replacing the **first** regex match in each element
/// (preserving `NA_character_`).
///
/// # Arguments
/// * `pattern` - Regular expression pattern.
/// * `replacement` - Replacement text.
/// * `inputs` - Input optional strings (`None` == `NA_character_`).
///
/// # Returns
/// Transformed optional strings.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `pattern` is an invalid regular expression.
pub fn prim_sub(
    pattern: &str,
    replacement: &str,
    inputs: &[Option<String>],
) -> RookResult<Vec<Option<String>>> {
    let re = Regex::new(pattern).map_err(|e| RookError::Runtime {
        message: format!("invalid regular expression '{pattern}': {e}"),
        span: None,
    })?;
    Ok(inputs
        .iter()
        .map(|opt| {
            opt.as_ref()
                .map(|s| re.replace(s, replacement).into_owned())
        })
        .collect())
}

/// Evaluates `gsub(pattern, replacement, x)` replacing **all** regex matches in each element.
///
/// # Arguments
/// * `pattern` - Regular expression pattern.
/// * `replacement` - Replacement text.
/// * `inputs` - Input optional strings (`None` == `NA_character_`).
///
/// # Returns
/// Transformed optional strings.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `pattern` is an invalid regular expression.
pub fn prim_gsub(
    pattern: &str,
    replacement: &str,
    inputs: &[Option<String>],
) -> RookResult<Vec<Option<String>>> {
    let re = Regex::new(pattern).map_err(|e| RookError::Runtime {
        message: format!("invalid regular expression '{pattern}': {e}"),
        span: None,
    })?;
    Ok(inputs
        .iter()
        .map(|opt| {
            opt.as_ref()
                .map(|s| re.replace_all(s, replacement).into_owned())
        })
        .collect())
}

/// Evaluates 1-based `grep(pattern, x)` returning indices of matching non-`NA` elements.
///
/// # Arguments
/// * `pattern` - Regular expression pattern.
/// * `inputs` - Input optional strings (`None` == `NA_character_`, never matched by `grep`).
///
/// # Returns
/// 1-based matching [`RInteger`] indices.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `pattern` is an invalid regular expression.
pub fn prim_grep(pattern: &str, inputs: &[Option<String>]) -> RookResult<Vec<RInteger>> {
    let re = Regex::new(pattern).map_err(|e| RookError::Runtime {
        message: format!("invalid regular expression '{pattern}': {e}"),
        span: None,
    })?;
    let mut hits = Vec::new();
    for (idx, item) in inputs.iter().enumerate() {
        if let Some(s) = item
            && re.is_match(s)
        {
            let ri = idx
                .checked_add(1)
                .and_then(|o| i32::try_from(o).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA);
            hits.push(ri);
        }
    }
    Ok(hits)
}

/// Formats `print(val)` into canonical R console text (`[1] ...`, `NULL`, `<environment>`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Formatted `print` string.
#[must_use]
pub fn prim_print(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> String {
    let Some(dec) = val.decode() else {
        return "NULL".to_owned();
    };
    match dec {
        DecodedSexp::Null => "NULL".to_owned(),
        DecodedSexp::Logical(l) => format!("[1] {l}"),
        DecodedSexp::Int(i) => i
            .to_finite_i32()
            .map_or_else(|| "[1] NA".to_owned(), |n| format!("[1] {n}")),
        DecodedSexp::Double(d) => format!("[1] {}", format_r_double(d)),
        DecodedSexp::Raw(r) => format!("[1] {r}"),
        DecodedSexp::Str(s) => format!("[1] {}", format_r_str(s, interner)),
        DecodedSexp::CompactSeq(sid) => heap.seq_slot(sid).map_or_else(
            |_| "integer(0)".to_owned(),
            |seq_desc| {
                let mut parts = Vec::new();
                for k in 0..seq_desc.len().min(16) {
                    let v = seq_desc.get_zero_based(k).unwrap_or(0);
                    parts.push(v.to_string());
                }
                format!("[1] {}", parts.join(" "))
            },
        ),
        DecodedSexp::Vector(vid) => format_vec_print(heap, vid, interner),
        DecodedSexp::Environment(eid) => format!("<environment: {eid}>"),
        DecodedSexp::Promise(pid) => format!("<promise: {pid}>"),
        DecodedSexp::Closure(cid) => format!("<function: {cid}>"),
        DecodedSexp::S4Object(oid) => format!("<S4 object: {oid}>"),
    }
}

/// Helper formatting a `Vector` slot for [`prim_print`].
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `vid` - [`VecId`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Formatted string.
fn format_vec_print(heap: &RtHeap, vid: VecId, interner: &SymbolInterner) -> String {
    let Ok(slot) = heap.vec_slot(vid) else {
        return "NULL".to_owned();
    };
    if slot.header.len == 0 {
        return format!(
            "{}(0)",
            prim_typeof(heap, Sexp::vector(vid, slot.header.flags))
        );
    }
    let elems: Vec<String> = match &slot.data {
        VecData::Logical(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Int(v) => v
            .iter()
            .map(|i| {
                i.to_finite_i32()
                    .map_or_else(|| "NA".to_owned(), |n| n.to_string())
            })
            .collect(),
        VecData::Double(v) => v.iter().copied().map(format_r_double).collect(),
        VecData::Complex(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Raw(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Character(v) => v
            .iter()
            .copied()
            .map(|s| format_r_str(s, interner))
            .collect(),
        VecData::List(items) => items
            .iter()
            .enumerate()
            .map(|(i, &it)| {
                format!(
                    "[[{}]]\n{}",
                    i.saturating_add(1),
                    prim_print(heap, it, interner)
                )
            })
            .collect(),
    };
    if matches!(slot.data, VecData::List(_)) {
        elems.join("\n\n")
    } else {
        format!("[1] {}", elems.join(" "))
    }
}

/// Formats an [`InternedStr`] as `"NA"` or `"\"...\""`.
///
/// # Arguments
/// * `s` - [`InternedStr`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Quoted string or `"NA"`.
fn format_r_str(s: InternedStr, interner: &SymbolInterner) -> String {
    match s {
        InternedStr::Na => "NA".to_owned(),
        InternedStr::Present(sym) => {
            let raw = interner.resolve(sym).unwrap_or("");
            format!("\"{}\"", raw.replace('\\', "\\\\").replace('"', "\\\""))
        }
    }
}

/// Formats compact structural summary `str(val)` (`int [1:4] 1 2 3 4`, `num [1:2] ...`, `List of N`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Concise `str()` summary line.
#[must_use]
pub fn prim_str(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> String {
    let ty = prim_typeof(heap, val);
    let len = prim_length(heap, val);
    let abbrev = match ty {
        "integer" => "int",
        "double" => "num",
        "logical" => "logi",
        "character" => "chr",
        "list" => return format!("List of {len}"),
        other => other,
    };
    if len <= 1 {
        format!("{abbrev} {}", prim_dput(heap, val, interner))
    } else {
        format!("{abbrev} [1:{len}]")
    }
}

/// Deparses `val` into parseable R literal syntax (`dput(val)`).
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `val` - Target [`Sexp`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Parseable R expression text (`NULL`, `1L`, `c(1L, 2L)`, `1:10`, etc.).
#[must_use]
pub fn prim_dput(heap: &RtHeap, val: Sexp, interner: &SymbolInterner) -> String {
    let Some(dec) = val.decode() else {
        return "NULL".to_owned();
    };
    match dec {
        DecodedSexp::Null => "NULL".to_owned(),
        DecodedSexp::Logical(l) => l.to_string(),
        DecodedSexp::Int(i) => i.to_string(),
        DecodedSexp::Double(d) => d.to_string(),
        DecodedSexp::Raw(r) => format!("as.raw(0x{r})"),
        DecodedSexp::Str(s) => match s {
            InternedStr::Na => "NA_character_".to_owned(),
            InternedStr::Present(_) => format_r_str(s, interner),
        },
        DecodedSexp::CompactSeq(sid) => match heap.seq_slot(sid) {
            Ok(d) if d.step == 1 => {
                let end = d
                    .get_zero_based(d.len().saturating_sub(1))
                    .unwrap_or(d.start);
                format!("{}:{end}", d.start)
            }
            Ok(d) => {
                let end = d
                    .get_zero_based(d.len().saturating_sub(1))
                    .unwrap_or(d.start);
                format!("seq.int({}, {end}, by = {})", d.start, d.step)
            }
            Err(_) => "integer(0)".to_owned(),
        },
        DecodedSexp::Vector(vid) => format_vec_dput(heap, vid, interner),
        DecodedSexp::Environment(_)
        | DecodedSexp::Promise(_)
        | DecodedSexp::Closure(_)
        | DecodedSexp::S4Object(_) => format!("<{}>", prim_typeof(heap, val)),
    }
}

/// Helper deparsing a `Vector` slot for [`prim_dput`].
///
/// # Arguments
/// * `heap` - [`RtHeap`].
/// * `vid` - [`VecId`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Parseable `c(...)` or `list(...)` text.
fn format_vec_dput(heap: &RtHeap, vid: VecId, interner: &SymbolInterner) -> String {
    let Ok(slot) = heap.vec_slot(vid) else {
        return "NULL".to_owned();
    };
    let parts: Vec<String> = match &slot.data {
        VecData::Logical(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Int(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Double(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Complex(v) => v.iter().map(ToString::to_string).collect(),
        VecData::Raw(v) => v.iter().map(|r| format!("as.raw(0x{r})")).collect(),
        VecData::Character(v) => v
            .iter()
            .copied()
            .map(|s| prim_dput(heap, Sexp::str_scalar(s), interner))
            .collect(),
        VecData::List(items) => {
            let inner: Vec<String> = items
                .iter()
                .map(|&it| prim_dput(heap, it, interner))
                .collect();
            return format!("list({})", inner.join(", "));
        }
    };
    format!("c({})", parts.join(", "))
}
