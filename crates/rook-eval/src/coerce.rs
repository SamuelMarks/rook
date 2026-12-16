// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.x coercion hierarchy, `as.*` conversions, `c()` flattening, and attribute propagation (`rook-eval::coerce`).
//!
//! Enforces R's exact promotion ladder (`NULL < raw < logical < integer < double < complex <
//! character < list < expression`), coercion warning messages, and binary attribute precedence.

use crate::format::{deparse_val, double_to_char_opt, format_complex_slice};
use crate::value::{
    AltRepBox, AtomicStorage, CompactSeqMode, ListBox, RAttrs, RVal, VecBox, rt_err,
};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;
use rook_rt::VecElemKind;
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

/// Coerces `val` into a `Vec<u8>` (`as.raw`), appending R coercion warnings to `warns`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Raw byte vector (`0x00` with warning on out-of-range or `NA`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` cannot be coerced to `raw`.
pub fn to_raw_vec(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<u8>> {
    const RAW_WARN: &str = "out-of-range values treated as 0 in coercion to raw";
    let mut oor = false;
    let out = match val {
        RVal::Null => Vec::new(),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Raw(v) => v.clone(),
            AtomicStorage::Logical(v) => v
                .iter()
                .map(|l| match l {
                    RLogical::False => 0,
                    RLogical::True => 1,
                    RLogical::Na => {
                        oor = true;
                        0
                    }
                })
                .collect(),
            AtomicStorage::Integer(v) => v
                .iter()
                .map(|i| {
                    i.to_finite_i32()
                        .and_then(|n| u8::try_from(n).ok())
                        .unwrap_or_else(|| {
                            oor = true;
                            0
                        })
                })
                .collect(),
            AtomicStorage::Double(v) => v
                .iter()
                .map(|d| {
                    if d.is_na_or_nan() || d.is_infinite() {
                        oor = true;
                        0
                    } else {
                        f64_trunc_to_rint(d.to_f64())
                            .and_then(|ri| u8::try_from(ri.raw_abi()).ok())
                            .unwrap_or_else(|| {
                                oor = true;
                                0
                            })
                    }
                })
                .collect(),
            AtomicStorage::Complex(_) | AtomicStorage::Character(_) => {
                let ints = to_int_vec(val, warns).unwrap_or_default();
                ints.iter()
                    .map(|i| {
                        i.to_finite_i32()
                            .and_then(|n| u8::try_from(n).ok())
                            .unwrap_or_else(|| {
                                oor = true;
                                0
                            })
                    })
                    .collect()
            }
        },
        RVal::CompactSeq(seq, ..) => {
            let ints = seq
                .materialize_i32()
                .ok_or_else(|| rt_err("sequence too long"))?;
            ints.iter()
                .map(|i| {
                    i.to_finite_i32()
                        .and_then(|n| u8::try_from(n).ok())
                        .unwrap_or_else(|| {
                            oor = true;
                            0
                        })
                })
                .collect()
        }
        RVal::AltRep(ab) => return to_raw_vec(&materialize_altrep_to_atomic(ab)?, warns),
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {
            return Err(rt_err(format!(
                "cannot coerce type '{}' to vector of type 'raw'",
                val.typeof_str()
            )));
        }
    };
    if oor {
        warns.push(RAW_WARN);
    }
    Ok(out)
}

/// Coerces `val` into `Vec<RLogical>` (`as.logical`).
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Coerced [`RLogical`] vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` cannot be coerced to `logical`.
pub fn to_lgl_vec(val: &RVal) -> RookResult<Vec<RLogical>> {
    match val {
        RVal::Null => Ok(Vec::new()),
        RVal::Atomic(vb) => Ok(match &vb.storage {
            AtomicStorage::Raw(v) => v.iter().map(|&b| RLogical::from_bool(b != 0)).collect(),
            AtomicStorage::Logical(v) => v.clone(),
            AtomicStorage::Integer(v) => v.iter().map(|i| i.to_r_logical()).collect(),
            AtomicStorage::Double(v) => v
                .iter()
                .map(|d| {
                    if d.is_na_or_nan() {
                        RLogical::Na
                    } else {
                        RLogical::from_bool(d.to_f64() != 0.0)
                    }
                })
                .collect(),
            AtomicStorage::Complex(v) => v
                .iter()
                .map(|z| {
                    if z.is_na() {
                        RLogical::Na
                    } else {
                        RLogical::from_bool(z.re.to_f64() != 0.0 || z.im.to_f64() != 0.0)
                    }
                })
                .collect(),
            AtomicStorage::Character(v) => v
                .iter()
                .map(|opt| match opt.as_deref() {
                    Some("T" | "TRUE" | "True" | "true") => RLogical::True,
                    Some("F" | "FALSE" | "False" | "false") => RLogical::False,
                    _ => RLogical::Na,
                })
                .collect(),
        }),
        RVal::CompactSeq(seq, ..) => {
            let ints = seq
                .materialize_i32()
                .ok_or_else(|| rt_err("sequence too long"))?;
            Ok(ints.iter().map(|i| i.to_r_logical()).collect())
        }
        RVal::AltRep(ab) => to_lgl_vec(&materialize_altrep_to_atomic(ab)?),
        RVal::S4(_) if crate::linalg_sparse_builtins::is_sparse_s4(val) => {
            crate::linalg_sparse_builtins::sparse_as_matrix(val).and_then(|m| to_lgl_vec(&m))
        }
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err(format!(
            "cannot coerce type '{}' to vector of type 'logical'",
            val.typeof_str()
        ))),
    }
}

/// Truncates a finite `f64` into an [`RInteger`] or returns `None` when outside `[-2147483647, 2147483647]`.
///
/// # Arguments
/// * `v` - Finite `f64` value.
///
/// # Returns
/// `Some(RInteger)` when in range, `None` on overflow.
fn f64_trunc_to_rint(v: f64) -> Option<RInteger> {
    let t = v.trunc();
    if !(-2_147_483_647.0..=2_147_483_647.0).contains(&t) {
        return None;
    }
    if t == 0.0 {
        return Some(RInteger::ZERO);
    }
    let bits = t.to_bits();
    let neg = (bits >> 63) != 0;
    let exp = u32::try_from((bits >> 52) & 0x7FF)
        .unwrap_or(0)
        .saturating_sub(1023);
    let mant = (bits & 0x000F_FFFF_FFFF_FFFF) | 0x0010_0000_0000_0000;
    let mag = i32::try_from(mant >> 52_u32.saturating_sub(exp)).unwrap_or(0);
    let signed = if neg { mag.wrapping_neg() } else { mag };
    RInteger::from_finite_i32(signed)
}

/// Coerces `val` into `Vec<RInteger>` (`as.integer`), recording range/parse warnings in `warns`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RInteger`] vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` cannot be coerced to `integer`.
#[allow(clippy::too_many_lines)]
pub fn to_int_vec(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<RInteger>> {
    match val {
        RVal::Null => Ok(Vec::new()),
        RVal::CompactSeq(seq, ..) => seq
            .materialize_i32()
            .ok_or_else(|| rt_err("sequence too long")),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Raw(v) => Ok(v
                .iter()
                .map(|&b| RInteger::from_finite_i32(i32::from(b)).unwrap_or(RInteger::NA))
                .collect()),
            AtomicStorage::Logical(v) => Ok(v
                .iter()
                .map(|l| match l {
                    RLogical::False => RInteger::ZERO,
                    RLogical::True => RInteger::ONE,
                    RLogical::Na => RInteger::NA,
                })
                .collect()),
            AtomicStorage::Integer(v) => Ok(v.clone()),
            AtomicStorage::Double(v) => {
                let mut range_warn = false;
                let out = v
                    .iter()
                    .map(|d| {
                        if d.is_na_real() {
                            RInteger::NA
                        } else if d.is_nan_not_na() || d.is_infinite() {
                            range_warn = true;
                            RInteger::NA
                        } else if let Some(ri) = f64_trunc_to_rint(d.to_f64()) {
                            ri
                        } else {
                            range_warn = true;
                            RInteger::NA
                        }
                    })
                    .collect();
                if range_warn {
                    warns.push("NAs introduced by coercion to integer range");
                }
                Ok(out)
            }
            AtomicStorage::Complex(v) => {
                let mut range_warn = false;
                let mut imag_warn = false;
                let out = v
                    .iter()
                    .map(|z| {
                        if z.is_na() {
                            RInteger::NA
                        } else {
                            if z.im.to_f64() != 0.0 {
                                imag_warn = true;
                            }
                            f64_trunc_to_rint(z.re.to_f64()).unwrap_or_else(|| {
                                range_warn = true;
                                RInteger::NA
                            })
                        }
                    })
                    .collect();
                if imag_warn {
                    warns.push("imaginary parts discarded in coercion");
                }
                if range_warn {
                    warns.push("NAs introduced by coercion to integer range");
                }
                Ok(out)
            }
            AtomicStorage::Character(v) => {
                let mut na_warn = false;
                let out = v
                    .iter()
                    .map(|opt| {
                        opt.as_deref().map(str::trim).map_or(RInteger::NA, |s| {
                            if let Ok(i) = s.parse::<i32>()
                                && let Some(ri) = RInteger::from_finite_i32(i)
                            {
                                ri
                            } else if let Ok(f) = s.parse::<f64>()
                                && f.is_finite()
                                && let Some(ri) = f64_trunc_to_rint(f)
                            {
                                ri
                            } else {
                                na_warn = true;
                                RInteger::NA
                            }
                        })
                    })
                    .collect();
                if na_warn {
                    warns.push("NAs introduced by coercion");
                }
                Ok(out)
            }
        },
        RVal::AltRep(ab) => to_int_vec(&materialize_altrep_to_atomic(ab)?, warns),
        RVal::S4(_) if crate::linalg_sparse_builtins::is_sparse_s4(val) => {
            crate::linalg_sparse_builtins::sparse_as_matrix(val).and_then(|m| to_int_vec(&m, warns))
        }
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err(format!(
            "cannot coerce type '{}' to vector of type 'integer'",
            val.typeof_str()
        ))),
    }
}

/// Parses a trimmed string into an [`RDouble`] (`None` on unparseable string).
///
/// # Arguments
/// * `s` - Trimmed input string.
///
/// # Returns
/// `Some(RDouble)` when valid, `None` when invalid.
fn parse_str_to_rdouble(s: &str) -> Option<RDouble> {
    match s {
        "Inf" | "+Inf" => Some(RDouble::POS_INF),
        "-Inf" => Some(RDouble::NEG_INF),
        "NaN" => Some(RDouble::NAN),
        _ => {
            if s.eq_ignore_ascii_case("inf") || s.eq_ignore_ascii_case("nan") || s.is_empty() {
                return None;
            }
            s.parse::<f64>().ok().map(RDouble::from_f64)
        }
    }
}

/// Coerces `val` into `Vec<RDouble>` (`as.double` / `as.numeric`), recording warnings in `warns`.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RDouble`] vector.
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` cannot be coerced to `double`.
pub fn to_dbl_vec(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<RDouble>> {
    match val {
        RVal::Null => Ok(Vec::new()),
        RVal::CompactSeq(seq, ..) => seq.materialize_f64(),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Raw(v) => {
                Ok(v.iter().map(|&b| RDouble::from_f64(f64::from(b))).collect())
            }
            AtomicStorage::Logical(v) => Ok(v
                .iter()
                .map(|l| match l {
                    RLogical::False => RDouble::ZERO,
                    RLogical::True => RDouble::ONE,
                    RLogical::Na => RDouble::NA,
                })
                .collect()),
            AtomicStorage::Integer(v) => Ok(v.iter().map(|i| i.to_r_double()).collect()),
            AtomicStorage::Double(v) => Ok(v.clone()),
            AtomicStorage::Complex(v) => {
                let mut imag_warn = false;
                let out = v
                    .iter()
                    .map(|z| {
                        if z.is_na() {
                            RDouble::NA
                        } else {
                            if z.im.to_f64() != 0.0 {
                                imag_warn = true;
                            }
                            z.re
                        }
                    })
                    .collect();
                if imag_warn {
                    warns.push("imaginary parts discarded in coercion");
                }
                Ok(out)
            }
            AtomicStorage::Character(v) => {
                let mut na_warn = false;
                let out = v
                    .iter()
                    .map(|opt| {
                        opt.as_deref().map_or(RDouble::NA, |raw| {
                            parse_str_to_rdouble(raw.trim()).unwrap_or_else(|| {
                                na_warn = true;
                                RDouble::NA
                            })
                        })
                    })
                    .collect();
                if na_warn {
                    warns.push("NAs introduced by coercion");
                }
                Ok(out)
            }
        },
        RVal::AltRep(ab) => to_dbl_vec(&materialize_altrep_to_atomic(ab)?, warns),
        RVal::S4(_) if crate::linalg_sparse_builtins::is_sparse_s4(val) => {
            crate::linalg_sparse_builtins::sparse_as_matrix(val).and_then(|m| to_dbl_vec(&m, warns))
        }
        RVal::MissingArg
        | RVal::Symbol(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err(format!(
            "cannot coerce type '{}' to vector of type 'double'",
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

/// Coerces `val` into `Vec<Option<String>>` (`as.character`).
///
/// # Arguments
/// * `val` - Input [`RVal`].
///
/// # Returns
/// Coerced character vector (`None` == `NA_character_`).
///
/// # Errors
/// Returns [`rook_error::RookError::Runtime`] if `val` cannot be coerced to `character`.
#[allow(clippy::too_many_lines)]
pub fn to_chr_vec(val: &RVal) -> RookResult<Vec<Option<String>>> {
    match val {
        RVal::Null => Ok(Vec::new()),
        RVal::Symbol(s) => Ok(vec![Some(s.clone())]),
        RVal::CompactSeq(seq, ..) => {
            let ints = seq
                .materialize_i32()
                .ok_or_else(|| rt_err("sequence too long"))?;
            Ok(ints
                .into_iter()
                .map(|i| i.to_finite_i32().map(|n| n.to_string()))
                .collect())
        }
        RVal::Atomic(vb) => Ok(match &vb.storage {
            AtomicStorage::Raw(v) => v.iter().map(|b| Some(format!("{b:02x}"))).collect(),
            AtomicStorage::Logical(v) => v
                .iter()
                .map(|l| match l {
                    RLogical::True => Some("TRUE".to_owned()),
                    RLogical::False => Some("FALSE".to_owned()),
                    RLogical::Na => None,
                })
                .collect(),
            AtomicStorage::Integer(v) => {
                if vb
                    .attrs
                    .class
                    .as_ref()
                    .is_some_and(|cls| cls.iter().any(|c| c == "factor"))
                    && let Some(RVal::Atomic(lvl_vb)) = vb.attrs.custom.get("levels")
                    && let AtomicStorage::Character(lvls) = &lvl_vb.storage
                {
                    v.iter()
                        .map(|i| {
                            i.to_finite_i32()
                                .filter(|&c| c >= 1)
                                .and_then(|c| usize::try_from(c.saturating_sub(1)).ok())
                                .and_then(|idx| lvls.get(idx).cloned().flatten())
                        })
                        .collect()
                } else if vb
                    .attrs
                    .class
                    .as_ref()
                    .is_some_and(|cls| cls.iter().any(|c| c == "octmode"))
                {
                    v.iter()
                        .map(|i| {
                            i.to_finite_i32()
                                .and_then(|n| u32::try_from(n).ok())
                                .map(|u| format!("{u:03o}"))
                        })
                        .collect()
                } else {
                    v.iter()
                        .map(|i| i.to_finite_i32().map(|n| n.to_string()))
                        .collect()
                }
            }
            AtomicStorage::Double(v) => crate::temporal::format_date_vec_default(val)
                .or_else(|| crate::temporal::format_posixt_vec_default(val))
                .unwrap_or_else(|| v.iter().map(|&d| double_to_char_opt(d)).collect()),
            AtomicStorage::Complex(v) => {
                let strs = format_complex_slice(v);
                v.iter()
                    .zip(strs)
                    .map(|(z, s)| {
                        if z.is_na() {
                            None
                        } else {
                            Some(s.replace(' ', ""))
                        }
                    })
                    .collect()
            }
            AtomicStorage::Character(v) => v.clone(),
        }),
        RVal::List(lb) => {
            if let Some(posix_strs) = crate::temporal::format_posixt_vec_default(val) {
                return Ok(posix_strs);
            }
            let mut out = Vec::with_capacity(lb.elems.len());
            for elem in &lb.elems {
                if elem.r_len_u64() == 1
                    && let Ok(mut ch) = to_chr_vec(elem)
                {
                    out.push(ch.pop().flatten());
                } else {
                    out.push(Some(deparse_val(elem)));
                }
            }
            Ok(out)
        }
        RVal::AltRep(ab) => to_chr_vec(&materialize_altrep_to_atomic(ab)?),
        RVal::Call(_) => Ok(vec![Some(deparse_val(val))]),
        RVal::MissingArg
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Err(rt_err(format!(
            "cannot coerce type '{}' to vector of type 'character'",
            val.typeof_str()
        ))),
    }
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
#[allow(clippy::too_many_lines)]
pub fn combine_c(
    args: &[(Option<String>, RVal)],
    warns: &mut Vec<&'static str>,
) -> RookResult<RVal> {
    let mut top_rank = CoerceRank::Null;
    for (_, v) in args {
        top_rank = top_rank.max(rank_of(v)?);
        if v.r_len_u64() > rook_rt::CompactSeqDesc::MAX_MATERIALIZE_LEN {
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
        CoerceRank::Double => {
            let mut buf = Vec::new();
            let mut all_no_na = true;
            for (_, v) in args {
                all_no_na &= v.is_no_na_dbl();
                buf.extend(to_dbl_vec(v, warns).unwrap_or_default());
            }
            Ok(RVal::Atomic(Rc::new(VecBox::with_no_na(
                AtomicStorage::Double(buf),
                attrs,
                all_no_na,
            ))))
        }
        CoerceRank::Complex => {
            let mut buf = Vec::new();
            for (_, v) in args {
                buf.extend(to_cplx_vec(v, warns).unwrap_or_default());
            }
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Complex(buf),
                attrs,
            ))))
        }
        CoerceRank::Character => {
            let mut buf = Vec::new();
            for (_, v) in args {
                buf.extend(to_chr_vec(v).unwrap_or_default());
            }
            Ok(RVal::Atomic(Rc::new(VecBox::new(
                AtomicStorage::Character(buf),
                attrs,
            ))))
        }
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

/// Propagates `names`, `dim`, `dimnames`, `class`, and custom attributes across binary vector ops.
///
/// Rules:
/// - Two arrays with unequal `dim` fail with `"non-conformable arrays"`.
/// - Longer operand's `names` and custom attributes win exclusively (`short_named + long_unnamed`
///   has `names == NULL`!).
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
    let la = lhs.attrs();
    let ra = rhs.attrs();
    let n1 = usize::try_from(lhs.r_len_u64()).unwrap_or(0);
    let n2 = usize::try_from(rhs.r_len_u64()).unwrap_or(0);

    let l_dim = la.and_then(|a| a.dim.as_ref());
    let r_dim = ra.and_then(|a| a.dim.as_ref());
    let (dim, dimnames) = match (l_dim, r_dim) {
        (Some(d1), Some(d2)) => {
            if d1 != d2 {
                return Err(rt_err("non-conformable arrays"));
            }
            let dn = la
                .and_then(|a| a.dimnames.clone())
                .or_else(|| ra.and_then(|a| a.dimnames.clone()));
            (Some(d1.clone()), dn)
        }
        (Some(d1), None) => {
            if out_len == n1 || out_len == 0 {
                (Some(d1.clone()), la.and_then(|a| a.dimnames.clone()))
            } else {
                (None, None)
            }
        }
        (None, Some(d2)) => {
            if out_len == n2 || out_len == 0 {
                (Some(d2.clone()), ra.and_then(|a| a.dimnames.clone()))
            } else {
                (None, None)
            }
        }
        (None, None) => (None, None),
    };

    let names = if dim.is_some() || out_len == 0 {
        None
    } else if n1 > n2 {
        la.and_then(|a| a.names.clone())
    } else if n2 > n1 {
        ra.and_then(|a| a.names.clone())
    } else {
        la.and_then(|a| a.names.clone())
            .or_else(|| ra.and_then(|a| a.names.clone()))
    };

    let (class, custom) = match n1.cmp(&n2) {
        core::cmp::Ordering::Greater => (
            la.and_then(|a| a.class.clone()),
            la.map_or_else(BTreeMap::new, |a| a.custom.clone()),
        ),
        core::cmp::Ordering::Less => (
            ra.and_then(|a| a.class.clone()),
            ra.map_or_else(BTreeMap::new, |a| a.custom.clone()),
        ),
        core::cmp::Ordering::Equal => {
            let cls = la
                .and_then(|a| a.class.clone())
                .or_else(|| ra.and_then(|a| a.class.clone()));
            let mut merged = ra.map_or_else(BTreeMap::new, |a| a.custom.clone());
            if let Some(l_at) = la {
                for (k, v) in &l_at.custom {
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
