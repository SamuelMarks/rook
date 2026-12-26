// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-copy `RookHandle` evaluator bridge for `.Call`, `.External`, `.RookCall`, and `ExternalPtr`.
//!
//! Exposes zero-copy read-only slices, Copy-On-Modify single-owner mutable pointers, RAII pin
//! scopes, structured closure callbacks, and legacy `Sexp` marshaling over [`Vm`] and [`RVal`].

/// Scoped `VmFfiSession` storage, zero-copy pin helpers, and COW buffer management.
///
pub mod session_ops;
/// `VmFfiSession` implementing `rook_rt_ffi::FfiSessionPort`.
///
pub mod session_port;
/// Legacy `Sexp` <-> `RVal` marshaling codecs and session buffer helpers.
///
pub mod sexp_marshal;

pub use rook_eval_core::core_types::{
    EXTPTR_ATTR_KEY, FfiExtPtrObj, FfiExtPtrState, FfiExtPtrTable, extract_extptr_id,
    make_extptr_rval,
};
pub use session_port::VmFfiSession;
pub use sexp_marshal::{
    eval_flow_to_rook_error, marshal_rval_to_sexp, marshal_sexp_to_rval, raw_mut_storage_ptr,
};

use crate::dynlib_builtins::{extract_routine_addr_from_symbol_obj, resolve_dll_routine_address};
use rook_error::RookError;
use rook_eval_core::coerce::to_chr_vec;
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;
use rook_rt_ffi::{
    ForeignCallableTarget, ForeignRoutineAbi, RookFfiContext, RookHandle, RookHandleKernelFn,
    invoke_handle_kernel,
};

/// Builtin names handled by [`eval_ffi_eval_builtin`].
pub const FFI_EVAL_BUILTIN_NAMES: &[&str] =
    &[".RookCall", ".Call", ".External", "print.externalptr"];

/// Returns `true` when `name` is an FFI builtin handled by `ffi_eval`.
///
/// # Arguments
/// * `name` - Candidate builtin name.
///
/// # Returns
/// `true` iff `name` belongs to [`FFI_EVAL_BUILTIN_NAMES`].
#[must_use]
pub fn is_ffi_eval_builtin(name: &str) -> bool {
    FFI_EVAL_BUILTIN_NAMES.contains(&name)
}

/// Dispatches `.RookCall`, `.Call`, `.External`, and `print.externalptr`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `name` - Builtin function name.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments moved by value.
///
/// # Returns
/// Builtin [`FlowResult`].
///
/// # Errors
/// Propagates unresolved routine, arity mismatch, or foreign kernel errors.
pub fn eval_ffi_eval_builtin(
    vm: &mut Vm,
    name: &str,
    args: Vec<(Option<String>, RVal)>,
) -> FlowResult {
    match name {
        ".RookCall" => eval_rook_call(vm, args),
        ".Call" => eval_dot_call_or_external(vm, false, args),
        ".External" => eval_dot_call_or_external(vm, true, args),
        "print.externalptr" => eval_print_externalptr(vm, &args),
        _ => Err(rt_err(format!("unknown FFI builtin '{name}'")).into()),
    }
}

/// Executes a zero-copy [`RookHandleKernelFn`] moving `owned_args` directly into [`VmFfiSession`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `kernel` - Zero-copy handle-table kernel entrypoint.
/// * `owned_args` - Evaluated [`RVal`] arguments moved by value (`Rc::strong_count == 1`).
///
/// # Returns
/// Returned [`RVal`].
///
/// # Errors
/// Propagates structured [`RookError`]s raised by `kernel`.
pub fn exec_zero_copy_handle_kernel(
    vm: &mut Vm,
    kernel: RookHandleKernelFn,
    owned_args: Vec<RVal>,
) -> FlowResult<RVal> {
    let mut session = VmFfiSession::new(vm);
    let mut arg_handles = Vec::with_capacity(owned_args.len());
    for aval in owned_args {
        if matches!(aval, RVal::Null) {
            arg_handles.push(RookHandle::NULL);
        } else {
            arg_handles.push(session.arena.insert(aval));
        }
    }
    let ret_handle = invoke_handle_kernel(&mut session, kernel, &arg_handles)?;
    let out_rval = if ret_handle.is_null() {
        RVal::Null
    } else {
        session.arena.get(ret_handle).cloned().unwrap_or(RVal::Null)
    };
    let remaining = session.arena.drain_all();
    session.finalize_dropped_extptrs(&remaining, Some(&out_rval));
    Ok(out_rval)
}

/// Evaluates `.RookCall(name, ...)` moving arguments without `O(N)` copies on `Handle` targets.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments moved by value.
///
/// # Returns
/// Visible [`EvalOutput`] wrapping the foreign return value.
///
/// # Errors
/// Returns [`EvalFlow::Error`] on missing/invalid kernel name, unregistered symbol, arity
/// mismatch, or foreign kernel error.
pub fn eval_rook_call(vm: &mut Vm, mut args: Vec<(Option<String>, RVal)>) -> FlowResult {
    if args.is_empty() {
        return Err(rt_err("'.RookCall' requires a character kernel name").into());
    }
    let (_, name_val) = args.remove(0);
    let names = to_chr_vec(&name_val)?;
    let [Some(kname)] = names.as_slice() else {
        return Err(rt_err("'.RookCall' first argument must be a single non-NA string").into());
    };
    let Some(callable) = vm.foreign_callables.get(kname).cloned() else {
        return Err(rt_err(format!("foreign callable '{kname}' is not registered")).into());
    };
    if let Some(expected) = callable.arity
        && args.len() != usize::from(expected)
    {
        return Err(rt_err(format!(
            "foreign callable '{kname}' expects {expected} arguments, got {}",
            args.len()
        ))
        .into());
    }
    match callable.target {
        ForeignCallableTarget::Handle(kernel) => {
            let owned: Vec<RVal> = args.into_iter().map(|(_, v)| v).collect();
            let out = exec_zero_copy_handle_kernel(vm, kernel, owned)?;
            Ok(EvalOutput::vis(out))
        }
        ForeignCallableTarget::LegacySexp(func) => {
            let mut ctx = RookFfiContext::new();
            let mut sexp_args = Vec::with_capacity(args.len());
            for (_, aval) in &args {
                sexp_args.push(marshal_rval_to_sexp(aval, &mut ctx)?);
            }
            let ret_sexp = ctx.invoke(func, &sexp_args).map_err(EvalFlow::Error)?;
            let out_rval = marshal_sexp_to_rval(ret_sexp, &ctx)?;
            Ok(EvalOutput::vis(out_rval))
        }
    }
}

/// Evaluates `.Call(.NAME, ..., PACKAGE)` or `.External(.NAME, ..., PACKAGE)`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `is_external` - `true` for `.External`, `false` for `.Call`.
/// * `args` - Evaluated `(optional_tag, RVal)` call arguments moved by value.
///
/// # Returns
/// Visible [`EvalOutput`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] on missing target, unresolved symbol, arity mismatch, or C error.
pub fn eval_dot_call_or_external(
    vm: &mut Vm,
    is_external: bool,
    args: Vec<(Option<String>, RVal)>,
) -> FlowResult {
    let prim_label = if is_external { ".External" } else { ".Call" };
    let abi = if is_external {
        ForeignRoutineAbi::DotExternal
    } else {
        ForeignRoutineAbi::DotCall
    };
    let (target_val, pkg_filter, payload_vals) = extract_dot_call_parts(prim_label, args)?;

    if let Some((addr, expected_nargs)) = extract_routine_addr_from_symbol_obj(vm, &target_val) {
        return invoke_checked_addr_kernel(vm, addr, expected_nargs, payload_vals, "routine");
    }

    let names = to_chr_vec(&target_val)?;
    let [Some(sym_name)] = names.as_slice() else {
        return Err(rt_err(format!(
            "'{prim_label}' first argument must be a single non-NA string or NativeSymbolInfo"
        ))
        .into());
    };

    if let Some((addr, expected_nargs)) =
        resolve_dll_routine_address(vm, sym_name, pkg_filter.as_deref(), abi, false)?
    {
        let label = format!("'{sym_name}'");
        return invoke_checked_addr_kernel(vm, addr, expected_nargs, payload_vals, &label);
    }

    if matches!(pkg_filter.as_deref(), None | Some("base"))
        && let Some(callable) = vm.foreign_callables.get(sym_name).cloned()
    {
        let mut forwarded = Vec::with_capacity(payload_vals.len().saturating_add(1));
        forwarded.push((None, RVal::scalar_str(callable.name)));
        for v in payload_vals {
            forwarded.push((None, v));
        }
        return eval_rook_call(vm, forwarded);
    }

    Err(RookError::DynLibLoadFailed {
        library: pkg_filter.unwrap_or_else(|| "<any>".to_owned()),
        detail: format!("symbol \"{sym_name}\" not resolved for {prim_label}()"),
    }
    .into())
}

/// Splits `.Call`/`.External` arguments into `(target_val, pkg_filter, payload_vals)`.
///
/// # Arguments
/// * `prim_label` - `".Call"` or `".External"` for diagnostics.
/// * `args` - Evaluated `(optional_tag, RVal)` arguments.
///
/// # Returns
/// `(target_val, optional_package, payload_vals)`.
///
/// # Errors
/// Returns [`EvalFlow::Error`] on missing target or invalid `PACKAGE`.
fn extract_dot_call_parts(
    prim_label: &str,
    args: Vec<(Option<String>, RVal)>,
) -> FlowResult<(RVal, Option<String>, Vec<RVal>)> {
    let mut pkg_filter: Option<String> = None;
    let mut positional = Vec::with_capacity(args.len());
    for (tag, val) in args {
        if tag.as_deref() == Some("PACKAGE") {
            let ch = to_chr_vec(&val)?;
            let [Some(p)] = ch.as_slice() else {
                return Err(
                    rt_err(format!("'{prim_label}' PACKAGE must be a single string")).into(),
                );
            };
            if !p.is_empty() {
                pkg_filter = Some(p.clone());
            }
        } else {
            positional.push((tag, val));
        }
    }
    if positional.is_empty() {
        return Err(rt_err(format!("'{prim_label}' requires a symbol or routine name")).into());
    }
    let (_, target_val) = positional.remove(0);
    let payload_vals: Vec<RVal> = positional.into_iter().map(|(_, v)| v).collect();
    Ok((target_val, pkg_filter, payload_vals))
}

/// Verifies `expected_nargs` (when `>= 0`) and invokes the resolved handle kernel at `addr`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `addr` - Validated non-zero C function pointer address.
/// * `expected_nargs` - Optional registered parameter count (`< 0` means variadic).
/// * `payload_vals` - Evaluated payload arguments moved by value.
/// * `target_label` - Routine label for error diagnostics.
///
/// # Returns
/// Visible [`EvalOutput`].
///
/// # Errors
/// Returns [`EvalFlow::Error`] on arity mismatch or foreign kernel error.
fn invoke_checked_addr_kernel(
    vm: &mut Vm,
    addr: usize,
    expected_nargs: Option<i32>,
    payload_vals: Vec<RVal>,
    target_label: &str,
) -> FlowResult {
    if let Some(exp) = expected_nargs
        && exp >= 0
        && payload_vals.len() != usize::try_from(exp).unwrap_or(0)
    {
        return Err(rt_err(format!(
            "Incorrect number of arguments ({}), expecting {exp} for {target_label}",
            payload_vals.len()
        ))
        .into());
    }
    let raw_fn = core::ptr::with_exposed_provenance::<()>(addr);
    // SAFETY: Routine address was validated at registration or lookup time for `.Call`/`.External`.
    let kernel: RookHandleKernelFn = unsafe { core::mem::transmute(raw_fn) };
    let out = exec_zero_copy_handle_kernel(vm, kernel, payload_vals)?;
    Ok(EvalOutput::vis(out))
}

/// Evaluates `print.externalptr(x, ...)` writing `<pointer: 0x...>` to session stdout.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `args` - Evaluated `(tag, RVal)` arguments.
///
/// # Returns
/// Invisible `x`.
///
/// # Errors
/// Infallible under normal execution; returns [`FlowResult`] for builtin dispatch uniformity.
pub fn eval_print_externalptr(vm: &mut Vm, args: &[(Option<String>, RVal)]) -> FlowResult {
    let x = args.first().map_or(RVal::Null, |(_, v)| v.clone());
    let addr = extract_extptr_id(&x)
        .and_then(|id| vm.ffi_extptrs.get(id))
        .map_or(0, |obj| obj.state.borrow().addr);
    vm.emit_stdout_str(&format!("<pointer: 0x{addr:x}>\n"));
    Ok(EvalOutput::invis(x))
}
