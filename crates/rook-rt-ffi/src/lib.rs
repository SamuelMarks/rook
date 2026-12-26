// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Foreign C23/C-ABI extension runtime, `AltRep` virtual vectors, and `DynLibPort` (`rook-rt-ffi`).
//!
//! Provides:
//! - [`altrep`]: Extensible strongly-typed `AltRep` virtual vector protocol and C23 class registry.
//! - [`dynlib`]: Hexagonal `DynLibPort` dynamic shared-library loader (`dyn.load`, `.Call`, `.C`, `.Fortran`).
//! - [`ffi_bridge`]: Clean-room `#[repr(C)]` `Sexp`-marshaled foreign C-ABI extension interface.
//! - [`ffi_handle`]: Zero-copy generational [`RookHandle`] arena, RAII pin scopes, and C23 `rook_ext.h` ABI.

/// Extensible strongly-typed `AltRep` virtual vector protocol, built-in classes, and C23 registry.
///
pub mod altrep;
/// Hexagonal `DynLibPort` dynamic shared-library loader (`dyn.load`, `.Call`, `.C`, `.Fortran`).
///
pub mod dynlib;
/// Clean-room `#[repr(C)]` foreign C-ABI extension interface (`rook_ffi_*` and `ForeignCallable`).
///
pub mod ffi_bridge;
/// Zero-copy generational `RookHandle` table, RAII pin scopes, and C23 `rook_ext.h` entrypoints.
///
pub mod ffi_handle;

pub use altrep::{
    AltRepBacking, AltRepClassDescriptor, AltRepRegistry, AltRepStateDeserializer, AltRepVector,
    ArithSeqElemMode, CompactArithSeqAltRep, ConstantRepAltRep, ConstantRepScalar,
    DeferredCoerceAltRep, DeferredCoerceSource, DeferredCoerceTarget, ForeignCAltRepBacking,
    ReadOnlySliceViewAltRep, RookAltRepClassVtable, RookAltRepExtractRegionF64Fn,
    RookAltRepFastSumF64Fn, RookAltRepGetF64Fn, RookAltRepGetI32Fn, RookAltRepGetUtf8Fn,
    SliceViewPayload, Sortedness, rdouble_to_rinteger_lossy, u64_to_f64_lossless_hi_lo,
};
pub use dynlib::{
    DllInitHookFn, DynLibOpenFlags, DynLibPort, ForeignRoutineAbi, InMemoryDynLibAdapter,
    LoadedDllRecord, MAX_DOT_C_ARGS, PosixDlLoader, PosixDlcloseFn, PosixDlerrorFn, PosixDlopenFn,
    PosixDlsymFn, PosixRtldDialect, VirtualDynLibImage, WasmUnsupportedDynLibAdapter,
    Win32DllLoader, Win32FreeLibraryFn, Win32GetLastErrorFn, Win32GetProcAddressFn,
    Win32LoadLibraryExWFn, default_host_dynlib_port, extract_dll_stem, invoke_dot_c_pointers,
    normalize_fortran_symbol,
};
pub use ffi_bridge::{
    ForeignCFn, ForeignCallable, ForeignCallableTarget, MAX_FFI_ALLOC_ELEMS, RookFfiContext,
    RookFfiTypeTag, check_ffi_alloc_len, rook_ffi_alloc_dbl, rook_ffi_alloc_int, rook_ffi_dbl_ptr,
    rook_ffi_has_error, rook_ffi_int_ptr, rook_ffi_len, rook_ffi_set_error, rook_ffi_type_tag,
};
pub use ffi_handle::{
    COMPAT_CPLXSXP, COMPAT_INTSXP, COMPAT_LGLSXP, COMPAT_RAWSXP, COMPAT_REALSXP, COMPAT_STRSXP,
    COMPAT_VECSXP, FfiHandleArena, FfiSessionPort, ROOK_FFI_LGL_FALSE, ROOK_FFI_LGL_NA,
    ROOK_FFI_LGL_TRUE, RegisteredFfiSymbol, RookAltRepClassDef, RookCMethodDef, RookCallMethodDef,
    RookContext, RookDllRegistrar, RookExtPtrFinalizerFn, RookFfiComplex, RookFfiStatus,
    RookFfiUtf8View, RookHandle, RookHandleKernelFn, RookPinScope, ffi_tag_to_altrep_elem_kind,
    invoke_handle_kernel, rook_compat_alloc_vector, rook_compat_current_ctx, rook_compat_enter_ctx,
    rook_compat_error, rook_compat_get_attrib_cstr, rook_compat_leave_ctx, rook_compat_length,
    rook_compat_mk_string, rook_compat_set_attrib_cstr, rook_compat_set_vector_elt,
    rook_compat_xlength, rook_ffi_altrep_class_id, rook_ffi_call_closure, rook_ffi_clear_error,
    rook_ffi_clone_value, rook_ffi_compat_lgl_i32_ptr, rook_ffi_cow_refcount,
    rook_ffi_ctx_has_error, rook_ffi_env_get, rook_ffi_env_set, rook_ffi_extptr_addr,
    rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag, rook_ffi_force_symbols,
    rook_ffi_get_attr, rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names,
    rook_ffi_global_env, rook_ffi_handle_is_null, rook_ffi_handle_is_valid, rook_ffi_handle_len,
    rook_ffi_handle_type, rook_ffi_is_altrep, rook_ffi_is_no_na_dbl, rook_ffi_last_status,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_altrep, rook_ffi_make_extptr,
    rook_ffi_new_chr, rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl,
    rook_ffi_new_list, rook_ffi_new_raw, rook_ffi_null_handle, rook_ffi_raise_error,
    rook_ffi_register_altrep_class, rook_ffi_register_routines, rook_ffi_ro_cplx_ptr,
    rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr,
    rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr,
    rook_ffi_s4_get_slot, rook_ffi_s4_set_slot, rook_ffi_scalar_dbl, rook_ffi_scalar_int,
    rook_ffi_scalar_lgl, rook_ffi_scalar_str, rook_ffi_scope_pop, rook_ffi_scope_push,
    rook_ffi_set_attr, rook_ffi_set_class, rook_ffi_set_dim, rook_ffi_set_lgl_elem,
    rook_ffi_set_names, rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
    rook_ffi_use_dynamic_symbols, verify_dbl_slice_no_na,
};
