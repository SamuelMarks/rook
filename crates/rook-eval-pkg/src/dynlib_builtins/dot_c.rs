// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Staged `.C` and `.Fortran` pointer-buffer marshaling and execution.

use super::{
    extract_routine_addr_from_symbol_obj, parse_scalar_bool_arg, resolve_dll_routine_address,
};
use core::ffi::{CStr, c_char, c_void};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookError;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::core_types::EXTPTR_ATTR_KEY;
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, RAttrs, RVal, VecBox,
    materialize_compact_storage, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_ffi::{
    ForeignRoutineAbi, RookFfiComplex, invoke_dot_c_pointers, verify_dbl_slice_no_na,
};
use std::ffi::CString;
use std::rc::Rc;

/// Staged mutable buffer for a single `.C` or `.Fortran` pointer argument.
enum DotCArgBuffer {
    /// `double*` buffer paired with original [`RAttrs`].
    Double(
        /// Contiguous `f64` elements.
        Vec<f64>,
        /// Original vector attributes.
        RAttrs,
    ),
    /// `int32_t*` buffer for `integer` vector paired with original [`RAttrs`].
    Integer(
        /// Contiguous `i32` elements.
        Vec<i32>,
        /// Original vector attributes.
        RAttrs,
    ),
    /// `int32_t*` (`0/1/INT32_MIN`) buffer for `logical` vector paired with original [`RAttrs`].
    Logical(
        /// Contiguous `i32` compatibility logical elements.
        Vec<i32>,
        /// Original vector attributes.
        RAttrs,
    ),
    /// `uint8_t*` buffer for `raw` vector paired with original [`RAttrs`].
    Raw(
        /// Contiguous raw byte elements.
        Vec<u8>,
        /// Original vector attributes.
        RAttrs,
    ),
    /// `RookFfiComplex*` buffer for `complex` vector paired with original [`RAttrs`].
    Complex(
        /// Contiguous complex pair elements.
        Vec<RookFfiComplex>,
        /// Original vector attributes.
        RAttrs,
    ),
    /// `const char**` buffer for `.C` `character` vector paired with [`CString`] storage.
    Character(
        /// Owned NUL-terminated C string storage kept alive across `.C`.
        Vec<CString>,
        /// Mutable array of C string pointers passed to `.C`.
        Vec<*const c_char>,
        /// Original vector attributes.
        RAttrs,
    ),
}

impl DotCArgBuffer {
    /// Returns the raw `*mut c_void` data pointer passed across `.C` / `.Fortran`.
    ///
    /// # Returns
    /// Mutable void pointer to the contiguous staged elements.
    const fn as_void_ptr(&mut self) -> *mut c_void {
        match self {
            Self::Double(v, _) => v.as_mut_ptr().cast::<c_void>(),
            Self::Integer(v, _) | Self::Logical(v, _) => v.as_mut_ptr().cast::<c_void>(),
            Self::Raw(v, _) => v.as_mut_ptr().cast::<c_void>(),
            Self::Complex(v, _) => v.as_mut_ptr().cast::<c_void>(),
            Self::Character(_, ptrs, _) => ptrs.as_mut_ptr().cast::<c_void>(),
        }
    }

    /// Reconstructs the post-call [`RVal`] preserving original vector attributes.
    ///
    /// # Returns
    /// Reconstructed [`RVal`].
    fn into_rval(self) -> RVal {
        match self {
            Self::Double(v, attrs) => {
                let rds: Vec<RDouble> = v
                    .into_iter()
                    .map(|x| RDouble::from_raw_bits_normalized(x.to_bits()))
                    .collect();
                let no_na = verify_dbl_slice_no_na(&rds);
                RVal::Atomic(Rc::new(VecBox::with_no_na(
                    AtomicStorage::Double(rds),
                    attrs,
                    no_na,
                )))
            }
            Self::Integer(v, attrs) => {
                let ris: Vec<RInteger> = v.into_iter().map(RInteger::from_raw_abi).collect();
                RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Integer(ris), attrs)))
            }
            Self::Logical(v, attrs) => {
                let rls: Vec<RLogical> = v.into_iter().map(RLogical::from_compat_i32).collect();
                RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Logical(rls), attrs)))
            }
            Self::Raw(v, attrs) => RVal::Atomic(Rc::new(VecBox::with_no_na(
                AtomicStorage::Raw(v),
                attrs,
                true,
            ))),
            Self::Complex(v, attrs) => {
                let rcs: Vec<RComplex> = v
                    .into_iter()
                    .map(|c| {
                        RComplex::new(
                            RDouble::from_raw_bits_normalized(c.re.to_bits()),
                            RDouble::from_raw_bits_normalized(c.im.to_bits()),
                        )
                    })
                    .collect();
                RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Complex(rcs), attrs)))
            }
            Self::Character(_keepalive, ptrs, attrs) => {
                let strs: Vec<Option<String>> = ptrs
                    .into_iter()
                    .map(|p| {
                        if p.is_null() {
                            None
                        } else {
                            // SAFETY: Non-null pointer points into `_keepalive` or a valid C string set by `.C`.
                            Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
                        }
                    })
                    .collect();
                RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Character(strs), attrs)))
            }
        }
    }
}

/// Parsed `.C` / `.Fortran` invocation header and payload slice.
struct ParsedDotCCall<'a> {
    /// Routine name or symbol object.
    target_val: &'a RVal,
    /// Whether `NAOK = TRUE` was passed.
    naok: bool,
    /// Optional `PACKAGE` restriction.
    pkg_filter: Option<String>,
    /// Positional or named payload vector arguments.
    payload_args: Vec<(Option<String>, &'a RVal)>,
}

/// Evaluates `.C(.NAME, ..., NAOK = FALSE, DUP = TRUE, PACKAGE, ENCODING)` and `.Fortran(...)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_fortran` - `true` for `.Fortran`, `false` for `.C`.
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
///
/// # Returns
/// Visible `list` of updated pointer argument vectors.
///
/// # Errors
/// Returns [`EvalFlow::Error`] on missing symbol, unresolved routine, `NA` violation, or arity error.
pub fn eval_dot_c_or_fortran(
    vm: &Vm,
    is_fortran: bool,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let prim_label = if is_fortran { ".Fortran" } else { ".C" };
    let abi = if is_fortran {
        ForeignRoutineAbi::DotFortran
    } else {
        ForeignRoutineAbi::DotC
    };
    let parsed = parse_dot_c_call_args(prim_label, args)?;

    let (fn_addr, expected_nargs) =
        if let Some(pair) = extract_routine_addr_from_symbol_obj(vm, parsed.target_val) {
            pair
        } else {
            let ch = to_chr_vec(parsed.target_val)?;
            let [Some(sym_name)] = ch.as_slice() else {
                return Err(rt_err(format!(
                    "'{prim_label}' first argument must be a single non-NA string or symbol"
                ))
                .into());
            };
            resolve_dll_routine_address(vm, sym_name, parsed.pkg_filter.as_deref(), abi, false)?
                .ok_or_else(|| RookError::DynLibLoadFailed {
                    library: parsed.pkg_filter.unwrap_or_else(|| "<any>".to_owned()),
                    detail: format!("symbol \"{sym_name}\" not resolved for {prim_label}()"),
                })?
        };

    if let Some(exp) = expected_nargs
        && exp >= 0
        && parsed.payload_args.len() != usize::try_from(exp).unwrap_or(0)
    {
        return Err(rt_err(format!(
            "Incorrect number of arguments ({}), expecting {exp} for {prim_label}()",
            parsed.payload_args.len()
        ))
        .into());
    }

    let mut staged = Vec::with_capacity(parsed.payload_args.len());
    let mut out_names = Vec::with_capacity(parsed.payload_args.len());
    let mut any_named = false;
    for (tag, val) in parsed.payload_args {
        if tag.is_some() {
            any_named = true;
        }
        out_names.push(Some(tag.unwrap_or_default()));
        staged.push(stage_dot_c_arg(val, parsed.naok, is_fortran)?);
    }

    let ptrs: Vec<*mut c_void> = staged.iter_mut().map(DotCArgBuffer::as_void_ptr).collect();
    // SAFETY: `fn_addr` is a resolved `.C` / `.Fortran` routine expecting `ptrs` buffers.
    unsafe { invoke_dot_c_pointers(fn_addr, &ptrs) }.map_err(EvalFlow::Error)?;

    let out_elems: Vec<RVal> = staged.into_iter().map(DotCArgBuffer::into_rval).collect();
    let names_attr = any_named.then_some(out_names);
    Ok(EvalOutput::vis(RVal::list_with_names(
        out_elems, names_attr,
    )))
}

/// Parses `.NAME`, `NAOK`, `DUP`, `ENCODING`, `PACKAGE`, and payload arguments for `.C`/`.Fortran`.
///
/// # Arguments
/// * `prim_label` - `".C"` or `".Fortran"` for diagnostics.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// [`ParsedDotCCall`] bundle.
///
/// # Errors
/// Returns [`EvalFlow::Error`] on missing routine target or invalid `NAOK` / `PACKAGE`.
fn parse_dot_c_call_args<'a>(
    prim_label: &str,
    args: &'a [(Option<String>, RVal)],
) -> FlowResult<ParsedDotCCall<'a>> {
    let mut naok = false;
    let mut pkg_filter: Option<String> = None;
    let mut payload_args: Vec<(Option<String>, &'a RVal)> = Vec::new();
    let mut target_val: Option<&'a RVal> = None;

    for (tag, val) in args {
        match tag.as_deref() {
            Some("NAOK") => naok = parse_scalar_bool_arg(Some(val), false, "NAOK")?,
            Some("DUP" | "ENCODING") => {}
            Some("PACKAGE") => {
                let ch = to_chr_vec(val)?;
                let [Some(p)] = ch.as_slice() else {
                    return Err(
                        rt_err(format!("'{prim_label}' PACKAGE must be a single string")).into(),
                    );
                };
                if !p.is_empty() {
                    pkg_filter = Some(p.clone());
                }
            }
            Some(".NAME") if target_val.is_none() => target_val = Some(val),
            _ => {
                if target_val.is_none() && tag.is_none() {
                    target_val = Some(val);
                } else {
                    payload_args.push((tag.clone(), val));
                }
            }
        }
    }

    let Some(tv) = target_val else {
        return Err(rt_err(format!("'{prim_label}' requires a routine name or symbol")).into());
    };
    Ok(ParsedDotCCall {
        target_val: tv,
        naok,
        pkg_filter,
        payload_args,
    })
}

/// Stages a single `.C` or `.Fortran` argument into a [`DotCArgBuffer`], enforcing `naok` checks.
///
/// # Arguments
/// * `val` - Input [`RVal`].
/// * `naok` - Whether `NA`/`NaN` values are permitted (`NAOK = TRUE`).
/// * `is_fortran` - `true` for `.Fortran` (which rejects `character` vectors).
///
/// # Returns
/// Staged [`DotCArgBuffer`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] on unsupported type or `NA` presence when `!naok`.
fn stage_dot_c_arg(val: &RVal, naok: bool, is_fortran: bool) -> FlowResult<DotCArgBuffer> {
    let prim_name = if is_fortran { ".Fortran" } else { ".C" };
    let owned_atomic: Option<(AtomicStorage, RAttrs)> = if let RVal::Atomic(vb) = val {
        if vb.attrs.custom.contains_key(EXTPTR_ATTR_KEY) {
            None
        } else {
            Some((vb.storage.clone(), vb.attrs.clone()))
        }
    } else if let RVal::CompactSeq(seq, mode, attrs) = val {
        Some((materialize_compact_storage(seq, *mode)?, (**attrs).clone()))
    } else {
        None
    };
    let Some((storage, attrs)) = owned_atomic else {
        return Err(rt_err(format!(
            "unsupported argument type '{}' passed to {prim_name}()",
            val.typeof_str()
        ))
        .into());
    };

    match storage {
        AtomicStorage::Double(ds) => {
            if !naok && ds.iter().any(|d| d.is_na_or_nan()) {
                return Err(
                    rt_err(format!("NAs in foreign function call (arg in {prim_name})")).into(),
                );
            }
            let buf: Vec<f64> = ds
                .into_iter()
                .map(|d| f64::from_bits(d.to_bits()))
                .collect();
            Ok(DotCArgBuffer::Double(buf, attrs))
        }
        AtomicStorage::Integer(is) => {
            if !naok && is.iter().any(|i| i.is_na()) {
                return Err(
                    rt_err(format!("NAs in foreign function call (arg in {prim_name})")).into(),
                );
            }
            let buf: Vec<i32> = is.into_iter().map(RInteger::raw_abi).collect();
            Ok(DotCArgBuffer::Integer(buf, attrs))
        }
        AtomicStorage::Logical(ls) => {
            if !naok && ls.iter().any(|l| l.is_na()) {
                return Err(
                    rt_err(format!("NAs in foreign function call (arg in {prim_name})")).into(),
                );
            }
            let buf: Vec<i32> = ls.into_iter().map(RLogical::to_compat_i32).collect();
            Ok(DotCArgBuffer::Logical(buf, attrs))
        }
        AtomicStorage::Raw(rs) => Ok(DotCArgBuffer::Raw(rs, attrs)),
        AtomicStorage::Complex(cs) => {
            if !naok && cs.iter().any(|z| z.is_na()) {
                return Err(
                    rt_err(format!("NAs in foreign function call (arg in {prim_name})")).into(),
                );
            }
            let buf: Vec<RookFfiComplex> = cs
                .into_iter()
                .map(|z| RookFfiComplex {
                    re: f64::from_bits(z.re.to_bits()),
                    im: f64::from_bits(z.im.to_bits()),
                })
                .collect();
            Ok(DotCArgBuffer::Complex(buf, attrs))
        }
        AtomicStorage::Character(strs) => stage_dot_c_chr_arg(strs, attrs, naok, is_fortran),
    }
}

/// Stages a `character` vector for `.C` (or rejects it for `.Fortran`).
///
/// # Arguments
/// * `strs` - Character vector storage.
/// * `attrs` - Original vector attributes.
/// * `naok` - Whether `NA_character_` entries are permitted.
/// * `is_fortran` - `true` for `.Fortran`.
///
/// # Returns
/// [`DotCArgBuffer::Character`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] for `.Fortran` or `NA_character_` when `!naok`.
fn stage_dot_c_chr_arg(
    strs: Vec<Option<String>>,
    attrs: RAttrs,
    naok: bool,
    is_fortran: bool,
) -> FlowResult<DotCArgBuffer> {
    if is_fortran {
        return Err(rt_err(
            "character variables are not supported in .Fortran(); use .C() or .Call()",
        )
        .into());
    }
    if !naok && strs.iter().any(Option::is_none) {
        return Err(rt_err("NAs in foreign function call (character arg in .C)").into());
    }
    let mut cstrings = Vec::with_capacity(strs.len());
    let mut ptrs = Vec::with_capacity(strs.len());
    for item in strs {
        if let Some(text) = item {
            let clean = text.replace('\0', "");
            let cs = CString::new(clean).unwrap_or_default();
            ptrs.push(cs.as_ptr());
            cstrings.push(cs);
        } else {
            ptrs.push(core::ptr::null());
        }
    }
    Ok(DotCArgBuffer::Character(cstrings, ptrs, attrs))
}
