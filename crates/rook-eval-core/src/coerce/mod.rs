// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x coercion hierarchy, `c()` flattening, and binary attribute propagation (`rook-eval-core::coerce`).
//!
//! Enforces R's promotion ladder (`NULL < raw < logical < integer < double < complex < character <
//! list < expression`) and binary attribute precedence rules.

/// Typed `as.*` vector coercion routines (`to_raw_vec`, `to_lgl_vec`, `to_int_vec`, `to_dbl_vec`, `to_chr_vec`).
///
pub mod vectors;

pub use vectors::{to_chr_vec, to_dbl_vec, to_int_vec, to_lgl_vec, to_raw_vec};

use crate::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_core::{RComplex, RDouble};
use rook_error::RookResult;
use rook_rt_core::{CompactSeqDesc, VecElemKind};
use std::collections::BTreeMap;
use std::rc::Rc;

/// Materializes an [`AltRepBox`] into an [`RVal::Atomic`] preserving its [`RAttrs`] and `no_na` flag.
///
/// # Arguments
/// * `ab` - Source [`AltRepBox`].
///
/// # Returns
/// Materialized [`RVal::Atomic`].
///
/// # Errors
/// Propagates materialization bounds or backing errors.
pub fn materialize_altrep_to_atomic(ab: &AltRepBox) -> RookResult<RVal> {
    let storage = ab.materialize_storage()?;
    Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
        storage,
        ab.attrs.clone(),
        ab.vec.backing.is_known_no_na(),
    ))))
}

/// R's total ordering of vector types for implicit `c()` and binary promotion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CoerceRank {
    /// `NULL` (`0`).
    Null,
    /// `raw` (`1`).
    Raw,
    /// `logical` (`2`).
    Logical,
    /// `integer` (`3`).
    Integer,
    /// `double` (`4`).
    Double,
    /// `complex` (`5`).
    Complex,
    /// `character` (`6`).
    Character,
    /// `list` (`7`).
    List,
    /// `expression` (`8`).
    Expression,
}

/// Computes the [`CoerceRank`] of `val` for `c()` and binary promotion.
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Corresponding [`CoerceRank`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-vector types (`closure`, `environment`, `S4`).
pub fn rank_of(val: &RVal) -> RookResult<CoerceRank> {
    match val {
        RVal::Null => Ok(CoerceRank::Null),
        RVal::Atomic(vb) => Ok(match &vb.storage {
            AtomicStorage::Raw(_) => CoerceRank::Raw,
            AtomicStorage::Logical(_) => CoerceRank::Logical,
            AtomicStorage::Integer(_) => CoerceRank::Integer,
            AtomicStorage::Double(_) => CoerceRank::Double,
            AtomicStorage::Complex(_) => CoerceRank::Complex,
            AtomicStorage::Character(_) => CoerceRank::Character,
        }),
        RVal::CompactSeq(_, CompactSeqMode::Integer, _) => Ok(CoerceRank::Integer),
        RVal::CompactSeq(_, CompactSeqMode::Double, _) => Ok(CoerceRank::Double),
        RVal::AltRep(ab) => Ok(match ab.vec.elem_kind() {
            VecElemKind::Raw => CoerceRank::Raw,
            VecElemKind::Logical => CoerceRank::Logical,
            VecElemKind::Int => CoerceRank::Integer,
            VecElemKind::Double => CoerceRank::Double,
            VecElemKind::Complex => CoerceRank::Complex,
            VecElemKind::Character => CoerceRank::Character,
            VecElemKind::List => CoerceRank::List,
        }),
        RVal::List(lb) => Ok(if lb.is_expr_vec {
            CoerceRank::Expression
        } else {
            CoerceRank::List
        }),
        RVal::Symbol(_) | RVal::Call(_) | RVal::MissingArg => Ok(CoerceRank::List),
        RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err(format!(
            "cannot coerce type '{}' to vector",
            val.typeof_str()
        ))),
    }
}

/// Coerces `val` into `Vec<RComplex>` (`as.complex`), recording warnings in `warns`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RComplex`] vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` cannot be coerced to `complex`.
pub fn to_cplx_vec(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<RComplex>> {
    if let RVal::Atomic(vb) = val
        && let AtomicStorage::Complex(v) = &vb.storage
    {
        return Ok(v.clone());
    }
    let dbls = to_dbl_vec(val, warns)?;
    Ok(dbls
        .into_iter()
        .map(|re| {
            if re.is_na_real() {
                RComplex::NA
            } else {
                RComplex::new(re, RDouble::ZERO)
            }
        })
        .collect())
}

/// Coerces `val` into a `Vec<RVal>` of 1-element scalars (`as.list` / `c()` list promotion).
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Vector of scalar/element [`RVal`]s.
///
/// # Errors
/// Propagates materialization errors on oversized sequences.
pub fn to_list_elems(val: &RVal) -> RookResult<Vec<RVal>> {
    match val {
        RVal::Null => Ok(Vec::new()),
        RVal::List(lb) => Ok(lb.elems.clone()),
        RVal::CompactSeq(seq, CompactSeqMode::Integer, _) => {
            let ints = seq
                .materialize_i32()
                .ok_or_else(|| rt_err("sequence too long"))?;
            Ok(ints.into_iter().map(RVal::scalar_int).collect())
        }
        RVal::CompactSeq(seq, CompactSeqMode::Double, _) => {
            let dbls = seq.materialize_f64()?;
            Ok(dbls.into_iter().map(RVal::scalar_dbl).collect())
        }
        RVal::Atomic(vb) => Ok(match &vb.storage {
            AtomicStorage::Raw(v) => v.iter().map(|&b| RVal::raw_vec(vec![b])).collect(),
            AtomicStorage::Logical(v) => v.iter().copied().map(RVal::scalar_lgl).collect(),
            AtomicStorage::Integer(v) => v.iter().copied().map(RVal::scalar_int).collect(),
            AtomicStorage::Double(v) => v.iter().copied().map(RVal::scalar_dbl).collect(),
            AtomicStorage::Complex(v) => v.iter().copied().map(RVal::scalar_cplx).collect(),
            AtomicStorage::Character(v) => v.iter().cloned().map(RVal::scalar_chr).collect(),
        }),
        RVal::AltRep(ab) => to_list_elems(&materialize_altrep_to_atomic(ab)?),
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Ok(vec![val.clone()]),
    }
}

/// Combines outer call tag `outer_tag` and element `inner_names` for `c(...)` name construction.
///
/// # Arguments
/// * `outer_tag` - Optional argument tag passed to `c(tag = val)`.
/// * `inner_names` - Optional element names on `val`.
/// * `elem_count` - Number of elements contributed by `val`.
/// * `any_named` - Set to `true` if any non-empty name is produced.
///
/// # Returns
/// `elem_count` optional element names.
fn build_c_item_names(
    outer_tag: Option<&str>,
    inner_names: Option<&[Option<String>]>,
    elem_count: usize,
    any_named: &mut bool,
) -> Vec<Option<String>> {
    let mut res = Vec::with_capacity(elem_count);
    for idx in 0..elem_count {
        let inner = inner_names
            .and_then(|n| n.get(idx))
            .and_then(Option::as_deref)
            .unwrap_or("");
        let outer = outer_tag.unwrap_or("");
        let combined = match (!outer.is_empty(), !inner.is_empty()) {
            (false, false) => String::new(),
            (false, true) => inner.to_owned(),
            (true, false) => {
                if elem_count > 1 {
                    format!("{outer}{}", idx.saturating_add(1))
                } else {
                    outer.to_owned()
                }
            }
            (true, true) => format!("{outer}.{inner}"),
        };
        if !combined.is_empty() {
            *any_named = true;
        }
        res.push(Some(combined));
    }
    res
}

/// Materializes the flattened `c(...)` payload at target promotion tier `top_rank`.
///
/// # Arguments
/// * `top_rank` - Highest [`CoerceRank`] across all `args`.
/// * `args` - Evaluated `(optional_tag, value)` pairs.
/// * `attrs` - Assembled output `names` attributes.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Combined [`RVal`] at `top_rank`.
///
/// # Errors
/// Propagates element coercion errors.
fn combine_c_at_rank(
    top_rank: CoerceRank,
    args: &[(Option<String>, RVal)],
    attrs: RAttrs,
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    match top_rank {
        CoerceRank::Null => Ok(RVal::Null),
        CoerceRank::Raw => {
            let mut buf = Vec::new();
            for (_, v) in args {
                buf.extend(to_raw_vec(v, warns).unwrap_or_default());
            }
            Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                AtomicStorage::Raw(buf),
                attrs,
                true,
            ))))
        }
        CoerceRank::Logical => {
            let mut buf = Vec::new();
            for (_, v) in args {
                buf.extend(to_lgl_vec(v).unwrap_or_default());
            }
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Logical(buf),
                attrs,
            ))))
        }
        CoerceRank::Integer => {
            let mut buf = Vec::new();
            for (_, v) in args {
                buf.extend(to_int_vec(v, warns)?);
            }
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Integer(buf),
                attrs,
            ))))
        }
        CoerceRank::Double => Ok(combine_c_double(args, attrs, warns)),
        CoerceRank::Complex => Ok(combine_c_complex(args, attrs, warns)),
        CoerceRank::Character => Ok(combine_c_character(args, attrs)),
        CoerceRank::List | CoerceRank::Expression => {
            let mut buf = Vec::new();
            for (_, v) in args {
                buf.extend(to_list_elems(v)?);
            }
            Ok(RVal::List(Rc::new(ListBox {
                elems: buf,
                is_pairlist: false,
                is_expr_vec: top_rank == CoerceRank::Expression,
                attrs,
            })))
        }
    }
}

/// Flattens `args` into a combined `double` vector while tracking `all_finite_or_no_na`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, value)` pairs (`rank <= Double`, length pre-checked).
/// * `attrs` - Output attributes.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Combined `double` [`RVal`].
fn combine_c_double(
    args: &[(Option<String>, RVal)],
    attrs: RAttrs,
    warns: &mut Vec<&'static str>,
) -> RVal {
    let mut buf = Vec::new();
    let mut all_no_na = true;
    for (_, v) in args {
        all_no_na &= v.is_no_na_dbl();
        buf.extend(to_dbl_vec(v, warns).unwrap_or_default());
    }
    RVal::Atomic(Rc::new(VecBox::with_no_na(
        AtomicStorage::Double(buf),
        attrs,
        all_no_na,
    )))
}

/// Flattens `args` into a combined `complex` vector.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, value)` pairs (`rank <= Complex`, length pre-checked).
/// * `attrs` - Output attributes.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Combined `complex` [`RVal`].
fn combine_c_complex(
    args: &[(Option<String>, RVal)],
    attrs: RAttrs,
    warns: &mut Vec<&'static str>,
) -> RVal {
    let mut buf = Vec::new();
    for (_, v) in args {
        buf.extend(to_cplx_vec(v, warns).unwrap_or_default());
    }
    RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Complex(buf), attrs)))
}

/// Flattens `args` into a combined `character` vector.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, value)` pairs (`rank <= Character`, length pre-checked).
/// * `attrs` - Output attributes.
///
/// # Returns
/// Combined `character` [`RVal`].
fn combine_c_character(args: &[(Option<String>, RVal)], attrs: RAttrs) -> RVal {
    let mut buf = Vec::new();
    for (_, v) in args {
        buf.extend(to_chr_vec(v).unwrap_or_default());
    }
    RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Character(buf), attrs)))
}

/// Implements base `c(...)` across arbitrary arguments using R's promotion hierarchy.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, value)` pairs.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Combined [`RVal`] (`RVal::Null` when all inputs are `NULL`).
///
/// # Errors
/// Propagates coercion errors on non-vector arguments.
pub fn combine_c(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mut top_rank = CoerceRank::Null;
    for (_, v) in args {
        top_rank = top_rank.max(rank_of(v)?);
        if v.r_len_u64() > CompactSeqDesc::MAX_MATERIALIZE_LEN {
            return Err(rt_err("vector too large to combine in memory"));
        }
    }

    let mut all_names = Vec::new();
    let mut any_named = false;
    for (tag, v) in args {
        let cnt = usize::try_from(v.r_len_u64()).unwrap_or(0);
        let in_nms = v.attrs().and_then(|a| a.names.as_deref());
        all_names.extend(build_c_item_names(
            tag.as_deref(),
            in_nms,
            cnt,
            &mut any_named,
        ));
    }
    let final_names = if any_named { Some(all_names) } else { None };
    let attrs = RAttrs {
        names: final_names,
        ..RAttrs::default()
    };
    combine_c_at_rank(top_rank, args, attrs, warns)
}

/// Propagates `names`, `dim`, `dimnames`, `class`, and custom attributes across binary vector ops.
///
/// Rules:
/// - Two arrays with unequal `dim` fail with `"non-conformable arrays"`.
/// - Longer operand's `names` and custom attributes win exclusively (`short_named + long_unnamed`
///   has `names == NULL`).
/// - Equal-length operands merge custom attributes with **LHS overriding RHS**.
///
/// # Arguments
/// * `lhs` - Left-hand [`RVal`].
/// * `rhs` - Right-hand [`RVal`].
/// * `out_len` - Recycled output vector length.
///
/// # Returns
/// Propagated [`RAttrs`].
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] on non-conformable array dimensions.
pub fn propagate_binary_attrs(lhs: &RVal, rhs: &RVal, out_len: usize) -> RookResult<RAttrs> {
    let lhs_at = lhs.attrs();
    let rhs_at = rhs.attrs();
    let len_lhs = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let len_rhs = usize::try_from(rhs.r_len_u64()).unwrap_or(0);

    let lhs_dim = lhs_at.and_then(|a| a.dim.as_ref());
    let rhs_dim = rhs_at.and_then(|a| a.dim.as_ref());
    let (dim, dimnames) = match (lhs_dim, rhs_dim) {
        (Some(d1), Some(d2)) => {
            if d1 != d2 {
                return Err(rt_err("non-conformable arrays"));
            }
            let dn = lhs_at
                .and_then(|a| a.dimnames.clone())
                .or_else(|| rhs_at.and_then(|a| a.dimnames.clone()));
            (Some(d1.clone()), dn)
        }
        (Some(d1), None) => {
            if out_len == len_lhs || out_len == 0 {
                (Some(d1.clone()), lhs_at.and_then(|a| a.dimnames.clone()))
            } else {
                (None, None)
            }
        }
        (None, Some(d2)) => {
            if out_len == len_rhs || out_len == 0 {
                (Some(d2.clone()), rhs_at.and_then(|a| a.dimnames.clone()))
            } else {
                (None, None)
            }
        }
        (None, None) => (None, None),
    };

    let names = if dim.is_some() || out_len == 0 {
        None
    } else if len_lhs > len_rhs {
        lhs_at.and_then(|a| a.names.clone())
    } else if len_rhs > len_lhs {
        rhs_at.and_then(|a| a.names.clone())
    } else {
        lhs_at
            .and_then(|a| a.names.clone())
            .or_else(|| rhs_at.and_then(|a| a.names.clone()))
    };

    let (class, custom) = match len_lhs.cmp(&len_rhs) {
        core::cmp::Ordering::Greater => (
            lhs_at.and_then(|a| a.class.clone()),
            lhs_at.map_or_else(BTreeMap::new, |a| a.custom.clone()),
        ),
        core::cmp::Ordering::Less => (
            rhs_at.and_then(|a| a.class.clone()),
            rhs_at.map_or_else(BTreeMap::new, |a| a.custom.clone()),
        ),
        core::cmp::Ordering::Equal => {
            let cls = lhs_at
                .and_then(|a| a.class.clone())
                .or_else(|| rhs_at.and_then(|a| a.class.clone()));
            let mut merged = rhs_at.map_or_else(BTreeMap::new, |a| a.custom.clone());
            if let Some(left_attrs) = lhs_at {
                for (k, v) in &left_attrs.custom {
                    merged.insert(k.clone(), v.clone());
                }
            }
            (cls, merged)
        }
    };

    Ok(RAttrs {
        names,
        dim,
        dimnames,
        class,
        custom,
    })
}
