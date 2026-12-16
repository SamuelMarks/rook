// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 dynamic shared-library builtins (`rook-eval::dynlib_builtins`).
//!
//! Implements `dyn.load`, `dyn.unload`, `is.loaded`, `getLoadedDLLs`, `getDLLRegisteredRoutines`,
//! `.C`, `.Fortran`, and `print.DLLInfo` atop [`rook_rt::DynLibPort`].

use crate::coerce::{to_chr_vec, to_lgl_vec};
use crate::ffi_eval::{EXTPTR_ATTR_KEY, FfiExtPtrTable, extract_extptr_id};
use crate::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, VecBox,
    materialize_compact_storage, rt_err,
};
use crate::vm::Vm;
use core::ffi::{CStr, c_char, c_void};
use rook_core::{RComplex, RDouble, RInteger, RLogical};
use rook_error::RookError;
use rook_rt::{
    DllInitHookFn, DynLibOpenFlags, ForeignRoutineAbi, LoadedDllRecord, RegisteredFfiSymbol,
    RookDllRegistrar, RookFfiComplex, extract_dll_stem, invoke_dot_c_pointers,
    normalize_fortran_symbol,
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
    /// `const char**` buffer for `.C` `character` vector paired with backing [`CString`] storage and [`RAttrs`].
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

    /// Reconstructs the post-call [`RVal`] preserving original vector attributes (`dim`, `names`, `class`).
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
                let no_na = rook_rt::verify_dbl_slice_no_na(&rds);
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
                            // SAFETY: Each non-null pointer either still points into `_keepalive` or a valid C string set by `.C`.
                            Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
                        }
                    })
                    .collect();
                RVal::Atomic(Rc::new(VecBox::new(AtomicStorage::Character(strs), attrs)))
            }
        }
    }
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
        AtomicStorage::Character(strs) => {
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
    }
}

/// Builds an S3 `"DLLInfo"` named list for `rec`.
///
/// # Arguments
/// * `extptrs` - Session external pointer table allocating the `handle` / `info` pointers.
/// * `rec` - Loaded DLL metadata record.
///
/// # Returns
/// S3 `"DLLInfo"` [`RVal::List`].
#[must_use]
pub fn build_dll_info_rval(extptrs: &mut FfiExtPtrTable, rec: &LoadedDllRecord) -> RVal {
    let (_, handle_ext) = extptrs.alloc_extptr(rec.raw_handle, RVal::Null, RVal::Null, None);
    RVal::List(Rc::new(ListBox {
        elems: vec![
            RVal::scalar_str(rec.name.clone()),
            RVal::scalar_str(rec.path.clone()),
            RVal::scalar_bool(rec.dynamic_lookup),
            handle_ext.clone(),
            handle_ext,
        ],
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: Some(vec![
                Some("name".to_owned()),
                Some("path".to_owned()),
                Some("dynamicLookup".to_owned()),
                Some("handle".to_owned()),
                Some("info".to_owned()),
            ]),
            class: Some(vec!["DLLInfo".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

/// Builds an S3 `"NativeRoutineList"` for one calling convention inside `getDLLRegisteredRoutines()`.
///
/// # Arguments
/// * `extptrs` - Session external pointer table.
/// * `dll_info` - Parent `"DLLInfo"` [`RVal`].
/// * `abi` - Routine calling convention.
/// * `routines` - Registered routine slice.
/// * `add_names` - Whether to attach routine names to the list.
///
/// # Returns
/// S3 `"NativeRoutineList"` [`RVal`].
fn build_routine_sublist(
    extptrs: &mut FfiExtPtrTable,
    dll_info: &RVal,
    abi: ForeignRoutineAbi,
    routines: &[RegisteredFfiSymbol],
    add_names: bool,
) -> RVal {
    let mut elems = Vec::with_capacity(routines.len());
    let mut names = Vec::with_capacity(routines.len());
    let cls_name = abi.s3_routine_class().to_owned();
    for r in routines {
        let (_, addr_ext) = extptrs.alloc_extptr(r.address, RVal::Null, RVal::Null, None);
        let entry = RVal::List(Rc::new(ListBox {
            elems: vec![
                RVal::scalar_str(r.name.clone()),
                addr_ext,
                dll_info.clone(),
                RVal::scalar_int(RInteger::from_raw_abi(r.num_args)),
            ],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some("name".to_owned()),
                    Some("address".to_owned()),
                    Some("dll".to_owned()),
                    Some("numParameters".to_owned()),
                ]),
                class: Some(vec![
                    cls_name.clone(),
                    "RegisteredNativeSymbol".to_owned(),
                    "NativeSymbolInfo".to_owned(),
                ]),
                ..RAttrs::default()
            },
        }));
        elems.push(entry);
        names.push(Some(r.name.clone()));
    }
    RVal::List(Rc::new(ListBox {
        elems,
        is_pairlist: false,
        is_expr_vec: false,
        attrs: RAttrs {
            names: if add_names && !names.is_empty() {
                Some(names)
            } else {
                None
            },
            class: Some(vec!["NativeRoutineList".to_owned()]),
            ..RAttrs::default()
        },
    }))
}

/// Extracts a scalar boolean flag from `opt_val`, defaulting to `default_val` when absent.
///
/// # Arguments
/// * `opt_val` - Optional argument [`RVal`].
/// * `default_val` - Fallback boolean.
/// * `arg_label` - Parameter name for error diagnostics.
///
/// # Returns
/// Extracted boolean.
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `opt_val` coerces to empty or `NA`.
fn parse_scalar_bool_arg(
    opt_val: Option<&RVal>,
    default_val: bool,
    arg_label: &str,
) -> FlowResult<bool> {
    let Some(v) = opt_val else {
        return Ok(default_val);
    };
    if matches!(v, RVal::MissingArg) {
        return Ok(default_val);
    }
    let lv = to_lgl_vec(v)?;
    match lv.first().copied() {
        Some(RLogical::True) => Ok(true),
        Some(RLogical::False) => Ok(false),
        _ => Err(rt_err(format!(
            "invalid '{arg_label}' argument (expected TRUE or FALSE)"
        ))
        .into()),
    }
}

impl Vm {
    /// Extracts `(address, optional_num_parameters)` when `val` is an `ExternalPtr` or
    /// `"NativeSymbolInfo"` / `"CallRoutine"` / `"CRoutine"` / `"FortranRoutine"` list.
    ///
    /// # Arguments
    /// * `val` - Candidate routine target [`RVal`].
    ///
    /// # Returns
    /// `Some((non_zero_address, optional_expected_arity))` if `val` wraps a native symbol address.
    #[must_use]
    pub fn extract_routine_addr_from_symbol_obj(&self, val: &RVal) -> Option<(usize, Option<i32>)> {
        if let Some(ext_id) = extract_extptr_id(val) {
            let addr = self.ffi_extptrs.get(ext_id)?.state.borrow().addr;
            return (addr != 0).then_some((addr, None));
        }
        let RVal::List(lb) = val else {
            return None;
        };
        let names = lb.attrs.names.as_ref()?;
        let addr_val = names
            .iter()
            .zip(lb.elems.iter())
            .find_map(|(n, e)| (n.as_deref() == Some("address")).then_some(e))?;
        let ext_id = extract_extptr_id(addr_val)?;
        let addr = self.ffi_extptrs.get(ext_id)?.state.borrow().addr;
        if addr == 0 {
            return None;
        }
        let num_params = names
            .iter()
            .zip(lb.elems.iter())
            .find_map(|(n, e)| (n.as_deref() == Some("numParameters")).then_some(e))
            .and_then(to_int_vec_opt);
        Some((addr, num_params))
    }

    /// Resolves `(address, optional_num_args)` for `sym_name` across `self.loaded_dlls`.
    ///
    /// # Arguments
    /// * `sym_name` - Routine symbol name.
    /// * `pkg_filter` - Optional `PACKAGE` DLL stem filter.
    /// * `abi` - Target [`ForeignRoutineAbi`].
    /// * `probe_only` - `true` when called by `is.loaded()` (skips `force_symbols` rejection).
    ///
    /// # Returns
    /// `Ok(Some((address, optional_num_args)))` if found, `Ok(None)` if absent.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `force_symbols` is enabled on the matching DLL during a string call.
    pub fn resolve_dll_routine_address(
        &self,
        sym_name: &str,
        pkg_filter: Option<&str>,
        abi: ForeignRoutineAbi,
        probe_only: bool,
    ) -> FlowResult<Option<(usize, Option<i32>)>> {
        for rec in self.loaded_dlls.iter().rev() {
            if let Some(pkg) = pkg_filter
                && rec.name != pkg
            {
                continue;
            }
            if let Some(reg) = rec.find_registered(abi, sym_name) {
                if rec.force_symbols && !probe_only {
                    return Err(rt_err(format!(
                        "symbol '{sym_name}' in DLL '{}' requires a registered NativeSymbolInfo handle",
                        rec.name
                    ))
                    .into());
                }
                return Ok(Some((reg.address, Some(reg.num_args))));
            }
            if rec.dynamic_lookup && (!rec.force_symbols || probe_only) {
                if abi == ForeignRoutineAbi::DotFortran {
                    let f_sym = normalize_fortran_symbol(sym_name);
                    if let Some(addr) = self
                        .dynlib_port
                        .lookup_symbol(rec.raw_handle, &f_sym)
                        .map_err(EvalFlow::Error)?
                    {
                        return Ok(Some((addr, None)));
                    }
                }
                if let Some(addr) = self
                    .dynlib_port
                    .lookup_symbol(rec.raw_handle, sym_name)
                    .map_err(EvalFlow::Error)?
                {
                    return Ok(Some((addr, None)));
                }
            }
        }
        Ok(None)
    }

    /// Evaluates `dyn.load(x, local = TRUE, now = TRUE, ...)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Visible S3 `"DLLInfo"` object.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] (`E1406` / `E0908`) if loading fails.
    pub fn eval_dyn_load(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut x_val: Option<&RVal> = None;
        let mut local_val: Option<&RVal> = None;
        let mut now_val: Option<&RVal> = None;
        let mut unnamed = Vec::new();
        for (tag, val) in args {
            match tag.as_deref() {
                Some("x") => x_val = Some(val),
                Some("local") => local_val = Some(val),
                Some("now") => now_val = Some(val),
                Some(_) => {}
                None => unnamed.push(val),
            }
        }
        let mut pos_iter = unnamed.into_iter();
        if x_val.is_none() {
            x_val = pos_iter.next();
        }
        if local_val.is_none() {
            local_val = pos_iter.next();
        }
        if now_val.is_none() {
            now_val = pos_iter.next();
        }
        let Some(xv) = x_val else {
            return Err(rt_err("argument \"x\" is missing in dyn.load()").into());
        };
        let paths = to_chr_vec(xv)?;
        let [Some(raw_path)] = paths.as_slice() else {
            return Err(
                rt_err("'x' must be a single non-NA character string in dyn.load()").into(),
            );
        };
        let local = parse_scalar_bool_arg(local_val, true, "local")?;
        let now = parse_scalar_bool_arg(now_val, true, "now")?;

        let vfs_resolved = self.io_host.vfs.resolve_path(raw_path);
        let target_path = if self.io_host.vfs.metadata(&vfs_resolved).is_some() {
            vfs_resolved
        } else {
            raw_path.clone()
        };

        if let Some(existing_pos) = self.loaded_dlls.iter().position(|r| r.path == target_path) {
            let old = self.loaded_dlls.remove(existing_pos);
            let _ = self.dynlib_port.close_library(old.raw_handle, &old.path);
        }

        let raw_handle = self
            .dynlib_port
            .open_library(&target_path, DynLibOpenFlags { local, now })
            .map_err(EvalFlow::Error)?;

        let dll_name = extract_dll_stem(&target_path);
        let sanitized = dll_name.replace('.', "_");
        let mut registrar = RookDllRegistrar::new(dll_name.clone());
        let init_addr = self
            .dynlib_port
            .lookup_symbol(raw_handle, &format!("Rook_init_{sanitized}"))
            .ok()
            .flatten()
            .or_else(|| {
                self.dynlib_port
                    .lookup_symbol(raw_handle, &format!("R_init_{sanitized}"))
                    .ok()
                    .flatten()
            });
        if let Some(addr) = init_addr {
            let raw_fn = core::ptr::with_exposed_provenance::<()>(addr);
            // SAFETY: Exported `Rook_init_<pkg>` / `R_init_<pkg>` obeys `DllInitHookFn` signature.
            let init_fn: DllInitHookFn = unsafe { core::mem::transmute(raw_fn) };
            // SAFETY: `registrar` is a valid stack-owned `RookDllRegistrar` for the hook call.
            unsafe { init_fn(&raw mut registrar) };
        }

        let record = LoadedDllRecord::from_registrar(dll_name, target_path, raw_handle, registrar);
        let info_rval = build_dll_info_rval(&mut self.ffi_extptrs, &record);
        self.loaded_dlls.push(record);
        Ok(EvalOutput::vis(info_rval))
    }

    /// Evaluates `dyn.unload(x)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `NULL`.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] (`E1406`) if `x` is not currently loaded or unloading fails.
    pub fn eval_dyn_unload(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let Some((_, xv)) = args.first() else {
            return Err(rt_err("argument \"x\" is missing in dyn.unload()").into());
        };
        let paths = to_chr_vec(xv)?;
        let [Some(raw_path)] = paths.as_slice() else {
            return Err(
                rt_err("'x' must be a single non-NA character string in dyn.unload()").into(),
            );
        };
        let vfs_resolved = self.io_host.vfs.resolve_path(raw_path);
        let stem = extract_dll_stem(raw_path);
        let Some(pos) = self
            .loaded_dlls
            .iter()
            .position(|r| r.path == *raw_path || r.path == vfs_resolved || r.name == stem)
        else {
            return Err(RookError::DynLibLoadFailed {
                library: raw_path.clone(),
                detail: "shared object was not loaded".to_owned(),
            }
            .into());
        };
        let rec = self.loaded_dlls.remove(pos);
        let sanitized = rec.name.replace('.', "_");
        let unload_addr = self
            .dynlib_port
            .lookup_symbol(rec.raw_handle, &format!("Rook_unload_{sanitized}"))
            .ok()
            .flatten()
            .or_else(|| {
                self.dynlib_port
                    .lookup_symbol(rec.raw_handle, &format!("R_unload_{sanitized}"))
                    .ok()
                    .flatten()
            });
        if let Some(addr) = unload_addr {
            let mut dummy_reg = RookDllRegistrar::new(rec.name.clone());
            let raw_fn = core::ptr::with_exposed_provenance::<()>(addr);
            // SAFETY: Exported `Rook_unload_<pkg>` / `R_unload_<pkg>` obeys `DllInitHookFn`.
            let unload_fn: DllInitHookFn = unsafe { core::mem::transmute(raw_fn) };
            // SAFETY: `dummy_reg` is valid for the duration of `unload_fn`.
            unsafe { unload_fn(&raw mut dummy_reg) };
        }
        self.dynlib_port
            .close_library(rec.raw_handle, &rec.path)
            .map_err(EvalFlow::Error)?;
        Ok(EvalOutput::invis(RVal::Null))
    }

    /// Evaluates `is.loaded(symbol, PACKAGE = "", type = "")`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Scalar `logical` (`TRUE` or `FALSE`).
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on malformed arguments.
    pub fn eval_is_loaded(&self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let mut sym_arg: Option<&RVal> = None;
        let mut pkg_arg: Option<&RVal> = None;
        let mut type_arg: Option<&RVal> = None;
        let mut unnamed = Vec::new();
        for (tag, val) in args {
            match tag.as_deref() {
                Some("symbol") => sym_arg = Some(val),
                Some("PACKAGE") => pkg_arg = Some(val),
                Some("type") => type_arg = Some(val),
                Some(_) => {}
                None => unnamed.push(val),
            }
        }
        let mut pos_iter = unnamed.into_iter();
        if sym_arg.is_none() {
            sym_arg = pos_iter.next();
        }
        if pkg_arg.is_none() {
            pkg_arg = pos_iter.next();
        }
        if type_arg.is_none() {
            type_arg = pos_iter.next();
        }
        let Some(sv) = sym_arg else {
            return Err(rt_err("argument \"symbol\" is missing in is.loaded()").into());
        };
        let syms = to_chr_vec(sv)?;
        let [Some(sym_name)] = syms.as_slice() else {
            return Err(rt_err("'symbol' must be a single non-NA string in is.loaded()").into());
        };
        let pkg_str = if let Some(pv) = pkg_arg
            && !matches!(pv, RVal::MissingArg)
        {
            let ps = to_chr_vec(pv)?;
            let [Some(p)] = ps.as_slice() else {
                return Err(rt_err("'PACKAGE' must be a single string in is.loaded()").into());
            };
            p.clone()
        } else {
            String::new()
        };
        let type_str = if let Some(tv) = type_arg
            && !matches!(tv, RVal::MissingArg)
        {
            let ts = to_chr_vec(tv)?;
            let [Some(t)] = ts.as_slice() else {
                return Err(rt_err("'type' must be a single string in is.loaded()").into());
            };
            t.clone()
        } else {
            String::new()
        };

        let abis_to_check: &[ForeignRoutineAbi] = match type_str.as_str() {
            "" => &[
                ForeignRoutineAbi::DotCall,
                ForeignRoutineAbi::DotC,
                ForeignRoutineAbi::DotFortran,
                ForeignRoutineAbi::DotExternal,
            ],
            "C" => &[ForeignRoutineAbi::DotC],
            "Call" => &[ForeignRoutineAbi::DotCall],
            "Fortran" => &[ForeignRoutineAbi::DotFortran],
            "External" => &[ForeignRoutineAbi::DotExternal],
            other => {
                return Err(rt_err(format!("invalid 'type' \"{other}\" in is.loaded()")).into());
            }
        };
        let pkg_filter = (!pkg_str.is_empty()).then_some(pkg_str.as_str());
        for &abi in abis_to_check {
            if self
                .resolve_dll_routine_address(sym_name, pkg_filter, abi, true)?
                .is_some()
            {
                return Ok(EvalOutput::vis(RVal::scalar_bool(true)));
            }
        }
        let allows_call = matches!(type_str.as_str(), "" | "Call" | "External");
        if allows_call
            && (pkg_str.is_empty() || pkg_str == "base")
            && self.foreign_callables.contains_key(sym_name)
        {
            return Ok(EvalOutput::vis(RVal::scalar_bool(true)));
        }
        Ok(EvalOutput::vis(RVal::scalar_bool(false)))
    }

    /// Evaluates `getLoadedDLLs()` returning a named `"DLLInfoList"` object.
    ///
    /// # Returns
    /// Visible `"DLLInfoList"` [`RVal::List`].
    ///
    /// # Errors
    /// Infallible under normal execution; returns [`FlowResult`] for builtin dispatch uniformity.
    pub fn eval_get_loaded_dlls(&mut self) -> FlowResult {
        let base_rec = LoadedDllRecord {
            name: "base".to_owned(),
            path: "(embedding)".to_owned(),
            raw_handle: 0,
            dynamic_lookup: false,
            force_symbols: false,
            c_routines: Vec::new(),
            call_routines: Vec::new(),
            fortran_routines: Vec::new(),
            external_routines: Vec::new(),
        };
        let mut elems = Vec::with_capacity(self.loaded_dlls.len().saturating_add(1));
        let mut names = Vec::with_capacity(self.loaded_dlls.len().saturating_add(1));
        elems.push(build_dll_info_rval(&mut self.ffi_extptrs, &base_rec));
        names.push(Some("base".to_owned()));
        for rec in &self.loaded_dlls {
            elems.push(build_dll_info_rval(&mut self.ffi_extptrs, rec));
            names.push(Some(rec.name.clone()));
        }
        Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(names),
                class: Some(vec!["DLLInfoList".to_owned()]),
                ..RAttrs::default()
            },
        }))))
    }

    /// Evaluates `getDLLRegisteredRoutines(dll, addNames = TRUE)`.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Visible `"DLLRegisteredRoutines"` [`RVal::List`].
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] if `dll` is invalid or refers to an unloaded library.
    pub fn eval_get_dll_registered_routines(
        &mut self,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let mut dll_arg: Option<&RVal> = None;
        let mut add_names_arg: Option<&RVal> = None;
        let mut unnamed = Vec::new();
        for (tag, val) in args {
            match tag.as_deref() {
                Some("dll") => dll_arg = Some(val),
                Some("addNames") => add_names_arg = Some(val),
                Some(_) => {}
                None => unnamed.push(val),
            }
        }
        let mut pos_iter = unnamed.into_iter();
        if dll_arg.is_none() {
            dll_arg = pos_iter.next();
        }
        if add_names_arg.is_none() {
            add_names_arg = pos_iter.next();
        }
        let Some(dv) = dll_arg else {
            return Err(rt_err("argument \"dll\" is missing in getDLLRegisteredRoutines()").into());
        };
        let add_names = parse_scalar_bool_arg(add_names_arg, true, "addNames")?;
        let dll_name = extract_dll_name_arg(dv)?;

        let rec = if dll_name == "base" {
            let mut call_routines = Vec::new();
            for fc in self.foreign_callables.values() {
                let num_args = fc.arity.map_or(-1, i32::from);
                call_routines.push(RegisteredFfiSymbol {
                    name: fc.name.clone(),
                    address: 1,
                    num_args,
                });
            }
            LoadedDllRecord {
                name: "base".to_owned(),
                path: "(embedding)".to_owned(),
                raw_handle: 0,
                dynamic_lookup: false,
                force_symbols: false,
                c_routines: Vec::new(),
                call_routines,
                fortran_routines: Vec::new(),
                external_routines: Vec::new(),
            }
        } else {
            self.loaded_dlls
                .iter()
                .rev()
                .find(|r| r.name == dll_name || r.path == dll_name)
                .cloned()
                .ok_or_else(|| RookError::DynLibLoadFailed {
                    library: dll_name,
                    detail: "DLL is not currently loaded".to_owned(),
                })?
        };

        let dll_info = build_dll_info_rval(&mut self.ffi_extptrs, &rec);
        let c_list = build_routine_sublist(
            &mut self.ffi_extptrs,
            &dll_info,
            ForeignRoutineAbi::DotC,
            &rec.c_routines,
            add_names,
        );
        let call_list = build_routine_sublist(
            &mut self.ffi_extptrs,
            &dll_info,
            ForeignRoutineAbi::DotCall,
            &rec.call_routines,
            add_names,
        );
        let fort_list = build_routine_sublist(
            &mut self.ffi_extptrs,
            &dll_info,
            ForeignRoutineAbi::DotFortran,
            &rec.fortran_routines,
            add_names,
        );
        let ext_list = build_routine_sublist(
            &mut self.ffi_extptrs,
            &dll_info,
            ForeignRoutineAbi::DotExternal,
            &rec.external_routines,
            add_names,
        );

        Ok(EvalOutput::vis(RVal::List(Rc::new(ListBox {
            elems: vec![c_list, call_list, fort_list, ext_list],
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names: Some(vec![
                    Some(".C".to_owned()),
                    Some(".Call".to_owned()),
                    Some(".Fortran".to_owned()),
                    Some(".External".to_owned()),
                ]),
                class: Some(vec!["DLLRegisteredRoutines".to_owned()]),
                ..RAttrs::default()
            },
        }))))
    }

    /// Evaluates `.C(.NAME, ..., NAOK = FALSE, DUP = TRUE, PACKAGE, ENCODING)` and
    /// `.Fortran(.NAME, ..., NAOK = FALSE, DUP = TRUE, PACKAGE, ENCODING)`.
    ///
    /// # Arguments
    /// * `is_fortran` - `true` for `.Fortran`, `false` for `.C`.
    /// * `args` - Evaluated `(optional_tag, RVal)` call arguments.
    ///
    /// # Returns
    /// Visible `list` of updated pointer argument vectors.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on missing symbol, unresolved routine, `NA` violation, or arity mismatch.
    pub fn eval_dot_c_or_fortran(
        &self,
        is_fortran: bool,
        args: &[(Option<String>, RVal)],
    ) -> FlowResult {
        let prim_label = if is_fortran { ".Fortran" } else { ".C" };
        let abi = if is_fortran {
            ForeignRoutineAbi::DotFortran
        } else {
            ForeignRoutineAbi::DotC
        };
        let mut naok = false;
        let mut pkg_filter: Option<String> = None;
        let mut payload_args: Vec<(Option<String>, &RVal)> = Vec::new();
        let mut target_val: Option<&RVal> = None;

        for (tag, val) in args {
            match tag.as_deref() {
                Some("NAOK") => naok = parse_scalar_bool_arg(Some(val), false, "NAOK")?,
                Some("DUP" | "ENCODING") => {}
                Some("PACKAGE") => {
                    let ch = to_chr_vec(val)?;
                    let [Some(p)] = ch.as_slice() else {
                        return Err(rt_err(format!(
                            "'{prim_label}' PACKAGE must be a single string"
                        ))
                        .into());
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

        let (fn_addr, expected_nargs) =
            if let Some(pair) = self.extract_routine_addr_from_symbol_obj(tv) {
                pair
            } else {
                let ch = to_chr_vec(tv)?;
                let [Some(sym_name)] = ch.as_slice() else {
                    return Err(rt_err(format!(
                        "'{prim_label}' first argument must be a single non-NA string or symbol"
                    ))
                    .into());
                };
                self.resolve_dll_routine_address(sym_name, pkg_filter.as_deref(), abi, false)?
                    .ok_or_else(|| RookError::DynLibLoadFailed {
                        library: pkg_filter.unwrap_or_else(|| "<any>".to_owned()),
                        detail: format!("symbol \"{sym_name}\" not resolved for {prim_label}()"),
                    })?
            };

        if let Some(exp) = expected_nargs
            && exp >= 0
            && payload_args.len() != usize::try_from(exp).unwrap_or(0)
        {
            return Err(rt_err(format!(
                "Incorrect number of arguments ({}), expecting {exp} for {prim_label}()",
                payload_args.len()
            ))
            .into());
        }

        let mut staged = Vec::with_capacity(payload_args.len());
        let mut out_names = Vec::with_capacity(payload_args.len());
        let mut any_named = false;
        for (tag, val) in payload_args {
            if tag.is_some() {
                any_named = true;
            }
            out_names.push(Some(tag.unwrap_or_default()));
            staged.push(stage_dot_c_arg(val, naok, is_fortran)?);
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

    /// Evaluates `print.DLLInfo(x, ...)` writing human-readable DLL summary lines to session stdout.
    ///
    /// # Arguments
    /// * `args` - Evaluated `(optional_tag, RVal)` arguments.
    ///
    /// # Returns
    /// Invisible `x`.
    ///
    /// # Errors
    /// Infallible under normal execution; returns [`FlowResult`] for builtin dispatch uniformity.
    pub fn eval_print_dll_info(&mut self, args: &[(Option<String>, RVal)]) -> FlowResult {
        let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
        if let RVal::List(lb) = &x {
            let name = list_str_field(lb, "name").unwrap_or_default();
            let path = list_str_field(lb, "path").unwrap_or_default();
            let dyn_lookup = list_bool_field(lb, "dynamicLookup");
            self.emit_stdout_str(&format!(
                "DLL name: {name}\nFilename: {path}\nDynamic lookup: {}\n",
                if dyn_lookup { "TRUE" } else { "FALSE" }
            ));
        }
        Ok(EvalOutput::invis(x))
    }
}

/// Extracts a scalar finite `i32` from `val` when `val` is a 1-element `Integer` vector.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Optional `i32`.
fn to_int_vec_opt(val: &RVal) -> Option<i32> {
    let RVal::Atomic(vb) = val else {
        return None;
    };
    let AtomicStorage::Integer(is) = &vb.storage else {
        return None;
    };
    is.first()?.to_finite_i32()
}

/// Extracts the canonical DLL name from either a `"DLLInfo"` list or a scalar character string.
///
/// # Arguments
/// * `val` - `dll` argument supplied to `getDLLRegisteredRoutines()`.
///
/// # Returns
/// DLL stem or path string.
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `val` is neither a `"DLLInfo"` list nor a scalar string.
fn extract_dll_name_arg(val: &RVal) -> FlowResult<String> {
    if let RVal::List(lb) = val
        && let Some(name) = list_str_field(lb, "name")
    {
        return Ok(name);
    }
    let ch = to_chr_vec(val)?;
    let [Some(name)] = ch.as_slice() else {
        return Err(
            rt_err("'dll' must be a DLLInfo object or a single non-NA character string").into(),
        );
    };
    Ok(name.clone())
}

/// Reads a named scalar string component `field` from a [`ListBox`].
///
/// # Arguments
/// * `lb` - Source [`ListBox`].
/// * `field` - Component name.
///
/// # Returns
/// Optional string value.
fn list_str_field(lb: &ListBox, field: &str) -> Option<String> {
    let elem = lb
        .attrs
        .names
        .as_ref()?
        .iter()
        .zip(lb.elems.iter())
        .find_map(|(n, e)| (n.as_deref() == Some(field)).then_some(e))?;
    let RVal::Atomic(vb) = elem else {
        return None;
    };
    let AtomicStorage::Character(cs) = &vb.storage else {
        return None;
    };
    cs.first()?.clone()
}

/// Reads a named scalar boolean component `field` from a [`ListBox`].
///
/// # Arguments
/// * `lb` - Source [`ListBox`].
/// * `field` - Component name.
///
/// # Returns
/// Boolean (`false` if absent or non-TRUE).
fn list_bool_field(lb: &ListBox, field: &str) -> bool {
    let Some(idx) = lb
        .attrs
        .names
        .as_ref()
        .and_then(|ns| ns.iter().position(|n| n.as_deref() == Some(field)))
    else {
        return false;
    };
    let Some(RVal::Atomic(vb)) = lb.elems.get(idx) else {
        return false;
    };
    let AtomicStorage::Logical(ls) = &vb.storage else {
        return false;
    };
    ls.first().copied() == Some(RLogical::True)
}
