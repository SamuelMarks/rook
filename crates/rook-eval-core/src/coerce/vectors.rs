// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Typed `as.*` vector coercions with R 4.x truncation and warnings (`rook-eval-core::coerce::vectors`).

use super::materialize_altrep_to_atomic;
use crate::core_types::is_sparse_s4;
use crate::format::{deparse_val, double_to_char_opt, format_complex_slice};
use crate::ports::default_domain_ports;
use crate::value::{AtomicStorage, ListBox, RVal, VecBox, rt_err};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookResult;

/// Converts an [`AtomicStorage`] payload into raw bytes (`0` with `oor = true` on `NA` or overflow).
///
/// # Arguments
/// * `val` - Enclosing [`RVal`] (for complex/character integer pre-coercion).
/// * `storage` - Source [`AtomicStorage`].
/// * `oor` - Set to `true` when any element is `NA` or outside `0..=255`.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Raw byte vector.
fn atomic_to_raw_vec(
    val: &RVal,
    storage: &AtomicStorage,
    oor: &mut bool,
    warns: &mut Vec<&'static str>,
) -> Vec<u8> {
    match storage {
        AtomicStorage::Raw(v) => v.clone(),
        AtomicStorage::Logical(v) => v
            .iter()
            .map(|l| match l {
                RLogical::False => 0,
                RLogical::True => 1,
                RLogical::Na => {
                    *oor = true;
                    0
                }
            })
            .collect(),
        AtomicStorage::Integer(v) => ints_to_raw_bytes(v, oor),
        AtomicStorage::Double(v) => v
            .iter()
            .map(|d| {
                if d.is_na_or_nan() || d.is_infinite() {
                    *oor = true;
                    0
                } else {
                    f64_trunc_to_rint(d.to_f64())
                        .and_then(|ri| u8::try_from(ri.raw_abi()).ok())
                        .unwrap_or_else(|| {
                            *oor = true;
                            0
                        })
                }
            })
            .collect(),
        AtomicStorage::Complex(_) | AtomicStorage::Character(_) => {
            let ints = to_int_vec(val, warns).unwrap_or_default();
            ints_to_raw_bytes(&ints, oor)
        }
    }
}

/// Clamps [`RInteger`] elements into `u8` bytes, marking `oor` on `NA` or values outside `0..=255`.
///
/// # Arguments
/// * `ints` - Source [`RInteger`] slice.
/// * `oor` - Set to `true` on out-of-range elements.
///
/// # Returns
/// Converted `Vec<u8>`.
fn ints_to_raw_bytes(ints: &[RInteger], oor: &mut bool) -> Vec<u8> {
    ints.iter()
        .map(|i| {
            i.to_finite_i32()
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or_else(|| {
                    *oor = true;
                    0
                })
        })
        .collect()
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
        RVal::Atomic(vb) => atomic_to_raw_vec(val, &vb.storage, &mut oor, warns),
        RVal::CompactSeq(seq, ..) => {
            let ints = seq
                .materialize_i32()
                .ok_or_else(|| rt_err("sequence too long"))?;
            ints_to_raw_bytes(&ints, &mut oor)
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
        RVal::S4(_) if is_sparse_s4(val) => default_domain_ports()
            .stats
            .sparse_as_matrix(val)
            .and_then(|m| to_lgl_vec(&m)),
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

/// Coerces an [`RDouble`] slice into `Vec<RInteger>` with range warnings.
///
/// # Arguments
/// * `vals` - Source [`RDouble`] slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RInteger`] vector.
fn dbl_slice_to_int_vec(vals: &[RDouble], warns: &mut Vec<&'static str>) -> Vec<RInteger> {
    let mut range_warn = false;
    let out = vals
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
    out
}

/// Coerces an [`RComplex`] slice into `Vec<RInteger>` with discarded-imaginary and range warnings.
///
/// # Arguments
/// * `vals` - Source [`RComplex`] slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RInteger`] vector.
fn cplx_slice_to_int_vec(vals: &[RComplex], warns: &mut Vec<&'static str>) -> Vec<RInteger> {
    let mut range_warn = false;
    let mut imag_warn = false;
    let out = vals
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
    out
}

/// Coerces a character slice into `Vec<RInteger>` with parse warnings.
///
/// # Arguments
/// * `vals` - Source character slice.
/// * `warns` - Warning accumulator.
///
/// # Returns
/// Coerced [`RInteger`] vector.
fn chr_slice_to_int_vec(vals: &[Option<String>], warns: &mut Vec<&'static str>) -> Vec<RInteger> {
    let mut na_warn = false;
    let out = vals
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
    out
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
pub fn to_int_vec(val: &RVal, warns: &mut Vec<&'static str>) -> RookResult<Vec<RInteger>> {
    match val {
        RVal::Null => Ok(Vec::new()),
        RVal::CompactSeq(seq, ..) => seq
            .materialize_i32()
            .ok_or_else(|| rt_err("sequence too long")),
        RVal::Atomic(vb) => Ok(match &vb.storage {
            AtomicStorage::Raw(v) => v
                .iter()
                .map(|&b| RInteger::from_finite_i32(i32::from(b)).unwrap_or(RInteger::NA))
                .collect(),
            AtomicStorage::Logical(v) => v
                .iter()
                .map(|l| match l {
                    RLogical::False => RInteger::ZERO,
                    RLogical::True => RInteger::ONE,
                    RLogical::Na => RInteger::NA,
                })
                .collect(),
            AtomicStorage::Integer(v) => v.clone(),
            AtomicStorage::Double(v) => dbl_slice_to_int_vec(v, warns),
            AtomicStorage::Complex(v) => cplx_slice_to_int_vec(v, warns),
            AtomicStorage::Character(v) => chr_slice_to_int_vec(v, warns),
        }),
        RVal::AltRep(ab) => to_int_vec(&materialize_altrep_to_atomic(ab)?, warns),
        RVal::S4(_) if is_sparse_s4(val) => default_domain_ports()
            .stats
            .sparse_as_matrix(val)
            .and_then(|m| to_int_vec(&m, warns)),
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
        RVal::S4(_) if is_sparse_s4(val) => default_domain_ports()
            .stats
            .sparse_as_matrix(val)
            .and_then(|m| to_dbl_vec(&m, warns)),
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

/// Formats an integer [`VecBox`] (`factor`, `octmode`, or plain `integer`) into character strings.
///
/// # Arguments
/// * `vb` - Source [`VecBox`] carrying class and custom attributes.
/// * `ints` - Integer payload slice.
///
/// # Returns
/// Formatted optional string vector.
fn int_vb_to_chr_vec(vb: &VecBox, ints: &[RInteger]) -> Vec<Option<String>> {
    if vb
        .attrs
        .class
        .as_ref()
        .is_some_and(|cls| cls.iter().any(|c| c == "factor"))
        && let Some(RVal::Atomic(lvl_vb)) = vb.attrs.custom.get("levels")
        && let AtomicStorage::Character(lvls) = &lvl_vb.storage
    {
        return ints
            .iter()
            .map(|i| {
                i.to_finite_i32()
                    .filter(|&c| c >= 1)
                    .and_then(|c| usize::try_from(c.saturating_sub(1)).ok())
                    .and_then(|idx| lvls.get(idx).cloned().flatten())
            })
            .collect();
    }
    if vb
        .attrs
        .class
        .as_ref()
        .is_some_and(|cls| cls.iter().any(|c| c == "octmode"))
    {
        return ints
            .iter()
            .map(|i| {
                i.to_finite_i32()
                    .and_then(|n| u32::try_from(n).ok())
                    .map(|u| format!("{u:03o}"))
            })
            .collect();
    }
    ints.iter()
        .map(|i| i.to_finite_i32().map(|n| n.to_string()))
        .collect()
}

/// Coerces a [`ListBox`] (`POSIXlt` or generic list) into `Vec<Option<String>>`.
///
/// # Arguments
/// * `val` - Enclosing [`RVal`].
/// * `lb` - Underlying [`ListBox`].
///
/// # Returns
/// Formatted character vector.
fn list_to_chr_vec(val: &RVal, lb: &ListBox) -> Vec<Option<String>> {
    if let Some(posix_strs) = default_domain_ports().data.format_posixt_vec_default(val) {
        return posix_strs;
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
    out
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
            AtomicStorage::Integer(v) => int_vb_to_chr_vec(vb, v),
            AtomicStorage::Double(v) => {
                let data_port = default_domain_ports().data;
                data_port
                    .format_date_vec_default(val)
                    .or_else(|| data_port.format_posixt_vec_default(val))
                    .unwrap_or_else(|| v.iter().map(|&d| double_to_char_opt(d)).collect())
            }
            AtomicStorage::Complex(v) => {
                let strs = format_complex_slice(v);
                v.iter()
                    .zip(strs)
                    .map(|(z, s)| (!z.is_na()).then(|| s.replace(' ', "")))
                    .collect()
            }
            AtomicStorage::Character(v) => v.clone(),
        }),
        RVal::List(lb) => Ok(list_to_chr_vec(val, lb)),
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
