// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `is.loaded`, `getLoadedDLLs`, `getDLLRegisteredRoutines`, and `print.DLLInfo` inspection.

use super::{build_dll_info_rval, parse_scalar_bool_arg, resolve_dll_routine_address};
use rook_core::{RInteger, RLogical};
use rook_error::RookError;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::core_types::FfiExtPtrTable;
use rook_eval_core::value::{AtomicStorage, EvalOutput, FlowResult, ListBox, RAttrs, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_ffi::{ForeignRoutineAbi, LoadedDllRecord, RegisteredFfiSymbol};
use std::rc::Rc;

/// Evaluates `is.loaded(symbol, PACKAGE = "", type = "")`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Scalar `logical` (`TRUE` or `FALSE`).
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] on malformed arguments.
pub fn eval_is_loaded(vm: &Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let (sym_name, pkg_str, type_str) = parse_is_loaded_args(args)?;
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
        if resolve_dll_routine_address(vm, &sym_name, pkg_filter, abi, true)?.is_some() {
            return Ok(EvalOutput::vis(RVal::scalar_bool(true)));
        }
    }
    let allows_call = matches!(type_str.as_str(), "" | "Call" | "External");
    if allows_call
        && (pkg_str.is_empty() || pkg_str == "base")
        && vm.foreign_callables.contains_key(&sym_name)
    {
        return Ok(EvalOutput::vis(RVal::scalar_bool(true)));
    }
    Ok(EvalOutput::vis(RVal::scalar_bool(false)))
}

/// Parses `(symbol, PACKAGE, type)` arguments for `is.loaded`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `(symbol_name, package_str, type_str)`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `symbol`, `PACKAGE`, or `type` is bad.
fn parse_is_loaded_args(args: &[(Option<String>, RVal)]) -> FlowResult<(String, String, String)> {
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
    let pkg_str = parse_opt_single_str(pkg_arg, "PACKAGE", "is.loaded()")?;
    let type_str = parse_opt_single_str(type_arg, "type", "is.loaded()")?;
    Ok((sym_name.clone(), pkg_str, type_str))
}

/// Parses an optional single-string argument (`""` when absent or `MissingArg`).
///
/// # Arguments
/// * `opt_arg` - Optional [`RVal`].
/// * `param` - Parameter name for diagnostics.
/// * `fn_label` - Enclosing function name for diagnostics.
///
/// # Returns
/// Extracted string (`""` if omitted).
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if supplied value is not `character(1)`.
fn parse_opt_single_str(opt_arg: Option<&RVal>, param: &str, fn_label: &str) -> FlowResult<String> {
    let Some(val) = opt_arg.filter(|v| !matches!(v, RVal::MissingArg)) else {
        return Ok(String::new());
    };
    let chrs = to_chr_vec(val)?;
    let [Some(s)] = chrs.as_slice() else {
        return Err(rt_err(format!("'{param}' must be a single string in {fn_label}")).into());
    };
    Ok(s.clone())
}

/// Evaluates `getLoadedDLLs()` returning a named `"DLLInfoList"` object.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
///
/// # Returns
/// Visible `"DLLInfoList"` [`RVal::List`].
///
/// # Errors
/// Infallible under normal execution; returns [`FlowResult`] for builtin dispatch uniformity.
pub fn eval_get_loaded_dlls(vm: &mut Vm) -> FlowResult {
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
    let mut elems = Vec::with_capacity(vm.loaded_dlls.len().saturating_add(1));
    let mut names = Vec::with_capacity(vm.loaded_dlls.len().saturating_add(1));
    elems.push(build_dll_info_rval(&mut vm.ffi_extptrs, &base_rec));
    names.push(Some("base".to_owned()));
    for rec in &vm.loaded_dlls {
        elems.push(build_dll_info_rval(&mut vm.ffi_extptrs, rec));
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
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Visible `"DLLRegisteredRoutines"` [`RVal::List`].
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `dll` is invalid or unloaded.
pub fn eval_get_dll_registered_routines(
    vm: &mut Vm,
    args: &[(Option<String>, RVal)],
) -> FlowResult {
    let (dll_name, add_names) = parse_get_registered_routines_args(args)?;
    let rec = lookup_registered_dll_record(vm, &dll_name)?;
    let dll_info = build_dll_info_rval(&mut vm.ffi_extptrs, &rec);
    let c_list = build_routine_sublist(
        &mut vm.ffi_extptrs,
        &dll_info,
        ForeignRoutineAbi::DotC,
        &rec.c_routines,
        add_names,
    );
    let call_list = build_routine_sublist(
        &mut vm.ffi_extptrs,
        &dll_info,
        ForeignRoutineAbi::DotCall,
        &rec.call_routines,
        add_names,
    );
    let fort_list = build_routine_sublist(
        &mut vm.ffi_extptrs,
        &dll_info,
        ForeignRoutineAbi::DotFortran,
        &rec.fortran_routines,
        add_names,
    );
    let ext_list = build_routine_sublist(
        &mut vm.ffi_extptrs,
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

/// Parses `(dll, addNames)` arguments for `getDLLRegisteredRoutines()`.
///
/// # Arguments
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `(dll_name, add_names)`.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] when `dll` is missing or invalid.
fn parse_get_registered_routines_args(
    args: &[(Option<String>, RVal)],
) -> FlowResult<(String, bool)> {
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
    Ok((dll_name, add_names))
}

/// Resolves `dll_name` (`"base"` or loaded library stem/path) to its [`LoadedDllRecord`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `dll_name` - DLL stem or path.
///
/// # Returns
/// Matching [`LoadedDllRecord`].
///
/// # Errors
/// Returns [`RookError::DynLibLoadFailed`] if `dll_name` is not loaded.
fn lookup_registered_dll_record(vm: &Vm, dll_name: &str) -> FlowResult<LoadedDllRecord> {
    if dll_name == "base" {
        let mut call_routines = Vec::new();
        for fc in vm.foreign_callables.values() {
            let num_args = fc.arity.map_or(-1, i32::from);
            call_routines.push(RegisteredFfiSymbol {
                name: fc.name.clone(),
                address: 1,
                num_args,
            });
        }
        return Ok(LoadedDllRecord {
            name: "base".to_owned(),
            path: "(embedding)".to_owned(),
            raw_handle: 0,
            dynamic_lookup: false,
            force_symbols: false,
            c_routines: Vec::new(),
            call_routines,
            fortran_routines: Vec::new(),
            external_routines: Vec::new(),
        });
    }
    vm.loaded_dlls
        .iter()
        .rev()
        .find(|r| r.name == dll_name || r.path == dll_name)
        .cloned()
        .ok_or_else(|| {
            RookError::DynLibLoadFailed {
                library: dll_name.to_owned(),
                detail: "DLL is not currently loaded".to_owned(),
            }
            .into()
        })
}

/// Evaluates `print.DLLInfo(x, ...)` writing human-readable DLL summary lines to stdout.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
///
/// # Errors
/// Infallible under normal execution; returns [`FlowResult`] for builtin dispatch uniformity.
pub fn eval_print_dll_info(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    if let RVal::List(lb) = &x {
        let name = list_str_field(lb, "name").unwrap_or_default();
        let path = list_str_field(lb, "path").unwrap_or_default();
        let dyn_lookup = list_bool_field(lb, "dynamicLookup");
        vm.emit_stdout_str(&format!(
            "DLL name: {name}\nFilename: {path}\nDynamic lookup: {}\n",
            if dyn_lookup { "TRUE" } else { "FALSE" }
        ));
    }
    Ok(EvalOutput::invis(x))
}

/// Builds an S3 `"NativeRoutineList"` for one calling convention in `getDLLRegisteredRoutines()`.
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

/// Extracts the canonical DLL name from either a `"DLLInfo"` list or a scalar string.
///
/// # Arguments
/// * `val` - `dll` argument supplied to `getDLLRegisteredRoutines()`.
///
/// # Returns
/// DLL stem or path string.
///
/// # Errors
/// Returns [`rook_eval_core::value::EvalFlow::Error`] if `val` is neither `"DLLInfo"` nor scalar string.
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
