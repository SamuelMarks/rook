// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! R 4.6 dynamic shared-library builtins (`dyn.load`, `dyn.unload`, `is.loaded`, `.C`, `.Fortran`).
//!
//! Implements `dyn.load`, `dyn.unload`, `is.loaded`, `getLoadedDLLs`, `getDLLRegisteredRoutines`,
//! `.C`, `.Fortran`, and `print.DLLInfo` atop [`rook_rt_ffi::DynLibPort`].

/// Staged `.C` and `.Fortran` pointer-buffer marshaling and execution.
///
pub mod dot_c;
/// `is.loaded`, `getLoadedDLLs`, `getDLLRegisteredRoutines`, and `print.DLLInfo` inspection.
///
pub mod registry;

pub use dot_c::eval_dot_c_or_fortran;
pub use registry::{
    eval_get_dll_registered_routines, eval_get_loaded_dlls, eval_is_loaded, eval_print_dll_info,
};

use rook_core::RLogical;
use rook_error::RookError;
use rook_eval_core::coerce::{to_chr_vec, to_lgl_vec};
use rook_eval_core::core_types::{FfiExtPtrTable, extract_extptr_id};
use rook_eval_core::value::{
    AtomicStorage, EvalFlow, EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err,
};
use rook_eval_core::vm::Vm;
use rook_rt_ffi::{
    DllInitHookFn, DynLibOpenFlags, ForeignRoutineAbi, LoadedDllRecord, RookDllRegistrar,
    extract_dll_stem, normalize_fortran_symbol,
};
use std::rc::Rc;

/// Builtin names handled by [`eval_dynlib_builtin`].
pub const DYNLIB_BUILTIN_NAMES: &[&str] = &[
    ".C",
    ".Fortran",
    "dyn.load",
    "dyn.unload",
    "is.loaded",
    "getLoadedDLLs",
    "getDLLRegisteredRoutines",
    "print.DLLInfo",
];

/// Returns `true` when `name` is a dynamic shared-library builtin owned by `dynlib_builtins`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` iff `name` belongs to [`DYNLIB_BUILTIN_NAMES`].
#[must_use]
pub fn is_dynlib_builtin(name: &str) -> bool {
    DYNLIB_BUILTIN_NAMES.contains(&name)
}

/// Dispatches dynamic shared-library builtins (`dyn.load`, `.C`, `.Fortran`, `is.loaded`, etc.).
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates dynamic library load, symbol lookup, or `.C`/`.Fortran` errors.
pub fn eval_dynlib_builtin(vm: &mut Vm, name: &str, args: &[(Option<String>, RVal)]) -> FlowResult {
    match name {
        ".C" => eval_dot_c_or_fortran(vm, false, args),
        ".Fortran" => eval_dot_c_or_fortran(vm, true, args),
        "dyn.load" => eval_dyn_load(vm, args),
        "dyn.unload" => eval_dyn_unload(vm, args),
        "is.loaded" => eval_is_loaded(vm, args),
        "getLoadedDLLs" => eval_get_loaded_dlls(vm),
        "getDLLRegisteredRoutines" => eval_get_dll_registered_routines(vm, args),
        "print.DLLInfo" => eval_print_dll_info(vm, args),
        _ => Err(rt_err(format!("unknown dynlib builtin '{name}'")).into()),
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

/// Extracts `(address, optional_num_parameters)` when `val` is an `ExternalPtr` or routine list.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `val` - Candidate routine target [`RVal`].
///
/// # Returns
/// `Some((non_zero_address, optional_expected_arity))` if `val` wraps a native symbol address.
#[must_use]
pub fn extract_routine_addr_from_symbol_obj(vm: &Vm, val: &RVal) -> Option<(usize, Option<i32>)> {
    if let Some(ext_id) = extract_extptr_id(val) {
        let addr = vm.ffi_extptrs.get(ext_id)?.state.borrow().addr;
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
    let addr = vm.ffi_extptrs.get(ext_id)?.state.borrow().addr;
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

/// Resolves `(address, optional_num_args)` for `sym_name` across `vm.loaded_dlls`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `sym_name` - Routine symbol name.
/// * `pkg_filter` - Optional `PACKAGE` DLL stem filter.
/// * `abi` - Target [`ForeignRoutineAbi`].
/// * `probe_only` - `true` when called by `is.loaded()` (skips `force_symbols` rejection).
///
/// # Returns
/// `Ok(Some((address, optional_num_args)))` if found, `Ok(None)` if absent.
///
/// # Errors
/// Returns [`EvalFlow::Error`] if `force_symbols` is enabled on the matching DLL during a call.
pub fn resolve_dll_routine_address(
    vm: &Vm,
    sym_name: &str,
    pkg_filter: Option<&str>,
    abi: ForeignRoutineAbi,
    probe_only: bool,
) -> FlowResult<Option<(usize, Option<i32>)>> {
    for rec in vm.loaded_dlls.iter().rev() {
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
                if let Some(addr) = vm
                    .dynlib_port
                    .lookup_symbol(rec.raw_handle, &f_sym)
                    .map_err(EvalFlow::Error)?
                {
                    return Ok(Some((addr, None)));
                }
            }
            if let Some(addr) = vm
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
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Visible S3 `"DLLInfo"` object.
///
/// # Errors
/// Returns [`EvalFlow::Error`] (`E1406` / `E0908`) if loading fails.
pub fn eval_dyn_load(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let (raw_path, flags) = parse_dyn_load_args(args)?;
    let vfs_resolved = vm.io_host.vfs.resolve_path(&raw_path);
    let target_path = if vm.io_host.vfs.metadata(&vfs_resolved).is_some() {
        vfs_resolved
    } else {
        raw_path
    };

    if let Some(existing_pos) = vm.loaded_dlls.iter().position(|r| r.path == target_path) {
        let old = vm.loaded_dlls.remove(existing_pos);
        let _ = vm.dynlib_port.close_library(old.raw_handle, &old.path);
    }

    let raw_handle = vm
        .dynlib_port
        .open_library(&target_path, flags)
        .map_err(EvalFlow::Error)?;

    let dll_name = extract_dll_stem(&target_path);
    let sanitized = dll_name.replace('.', "_");
    let mut registrar = RookDllRegistrar::new(dll_name.clone());
    let init_addr = vm
        .dynlib_port
        .lookup_symbol(raw_handle, &format!("Rook_init_{sanitized}"))
        .ok()
        .flatten()
        .or_else(|| {
            vm.dynlib_port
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
    let info_rval = build_dll_info_rval(&mut vm.ffi_extptrs, &record);
    vm.loaded_dlls.push(record);
    Ok(EvalOutput::vis(info_rval))
}

/// Parses `(x, local, now)` arguments passed to `dyn.load`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `(raw_path, DynLibOpenFlags)`.
///
/// # Errors
/// Returns [`EvalFlow::Error`] on missing `x`, non-scalar character `x`, or invalid flags.
fn parse_dyn_load_args(args: &[(Option<String>, RVal)]) -> FlowResult<(String, DynLibOpenFlags)> {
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
        return Err(rt_err("'x' must be a single non-NA character string in dyn.load()").into());
    };
    let local = parse_scalar_bool_arg(local_val, true, "local")?;
    let now = parse_scalar_bool_arg(now_val, true, "now")?;
    Ok((raw_path.clone(), DynLibOpenFlags { local, now }))
}

/// Evaluates `dyn.unload(x)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `NULL`.
///
/// # Errors
/// Returns [`EvalFlow::Error`] (`E1406`) if `x` is not currently loaded or unloading fails.
pub fn eval_dyn_unload(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let Some((_, xv)) = args.first() else {
        return Err(rt_err("argument \"x\" is missing in dyn.unload()").into());
    };
    let paths = to_chr_vec(xv)?;
    let [Some(raw_path)] = paths.as_slice() else {
        return Err(rt_err("'x' must be a single non-NA character string in dyn.unload()").into());
    };
    let vfs_resolved = vm.io_host.vfs.resolve_path(raw_path);
    let stem = extract_dll_stem(raw_path);
    let Some(pos) = vm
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
    let rec = vm.loaded_dlls.remove(pos);
    let sanitized = rec.name.replace('.', "_");
    let unload_addr = vm
        .dynlib_port
        .lookup_symbol(rec.raw_handle, &format!("Rook_unload_{sanitized}"))
        .ok()
        .flatten()
        .or_else(|| {
            vm.dynlib_port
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
    vm.dynlib_port
        .close_library(rec.raw_handle, &rec.path)
        .map_err(EvalFlow::Error)?;
    Ok(EvalOutput::invis(RVal::Null))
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
pub(super) fn parse_scalar_bool_arg(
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
