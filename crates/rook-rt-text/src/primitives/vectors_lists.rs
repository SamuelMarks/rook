// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `c`, `list`, `unlist`, scalar coercions, and hash-set `match` / `unique` / `duplicated`.

use super::format_r_double;
use rook_core::{InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw};
use rook_error::RookResult;
use rook_rt_core::abi::{DecodedSexp, Sexp};
use rook_rt_core::heap::{RtHeap, VecData};
use rook_source::SymbolInterner;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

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

/// Extracts atomic items from `items`, skipping non-atomic `Boxed` items.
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

/// Concatenates `args` according to R's `c(...)` coercion hierarchy.
///
/// Hierarchy: `NULL < raw < logical < integer < double < complex < character < list`.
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

/// Flattens `unlist(val)` recursively into a single atomic vector at the highest atomic rank.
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

/// Coerces an atomic scalar [`Sexp`] to [`RRaw`] (`as.raw` scalar semantics, OOB -> `0x00`).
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

/// Evaluates `match(x, table, nomatch)` using exact R equality (`NA_real_` distinct from `NaN`).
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

/// Evaluates `duplicated(x)` preserving first occurrences (`FALSE`) and flagging subsequent hits.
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
