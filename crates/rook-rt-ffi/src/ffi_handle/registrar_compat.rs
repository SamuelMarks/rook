// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! DLL routine registrar ([`RookDllRegistrar`]), `rook_compat_*` shim, and `C23` `AltRep` ABI.

use super::arena::{borrow_ctx_ref, decode_c_utf8, with_ctx_mut};
use super::c23_attrs_objects::{
    rook_ffi_get_attr, rook_ffi_list_set, rook_ffi_scalar_str, rook_ffi_set_attr,
};
use super::c23_handles_vecs::{
    rook_ffi_handle_len, rook_ffi_new_chr, rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int,
    rook_ffi_new_lgl, rook_ffi_new_list, rook_ffi_new_raw, rook_ffi_raise_error,
};
use super::{RookContext, RookExtPtrFinalizerFn, RookFfiStatus, RookHandle, RookHandleKernelFn};
use crate::altrep::{
    RookAltRepClassVtable, RookAltRepExtractRegionF64Fn, RookAltRepFastSumF64Fn,
    RookAltRepGetF64Fn, RookAltRepGetI32Fn, RookAltRepGetUtf8Fn,
};
use crate::ffi_bridge::RookFfiTypeTag;
use core::ffi::{c_char, c_int, c_void};
use rook_core::AltRepClassId;
use rook_error::RookError;
use rook_rt_core::abi::VecElemKind;

/// C23 `.Call` / `.External` routine registration entry (`{ NULL, NULL, 0 }`-terminated array).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct RookCallMethodDef {
    /// NUL-terminated routine symbol name (`null` terminates the array).
    pub name: *const c_char,
    /// `.Call` / `.External` function pointer.
    pub fun: Option<RookHandleKernelFn>,
    /// Expected positional argument count (`-1` permits variadic arguments).
    pub num_args: i32,
}

impl core::fmt::Debug for RookCallMethodDef {
    /// Formats [`RookCallMethodDef`] without raw function addresses.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RookCallMethodDef")
            .field("has_name", &(!self.name.is_null()))
            .field("has_fun", &self.fun.is_some())
            .field("num_args", &self.num_args)
            .finish()
    }
}

/// C23 `.C` / `.Fortran` routine registration entry (`{ NULL, NULL, 0 }`-terminated array).
#[derive(Clone, Copy)]
#[repr(C)]
pub struct RookCMethodDef {
    /// NUL-terminated routine symbol name (`null` terminates the array).
    pub name: *const c_char,
    /// Raw function pointer to the `.C` or `.Fortran` void kernel.
    pub fun: *const c_void,
    /// Expected pointer argument count (`-1` permits variadic arguments).
    pub num_args: i32,
}

impl core::fmt::Debug for RookCMethodDef {
    /// Formats [`RookCMethodDef`] without raw addresses.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RookCMethodDef")
            .field("has_name", &(!self.name.is_null()))
            .field("has_fun", &(!self.fun.is_null()))
            .field("num_args", &self.num_args)
            .finish()
    }
}

/// Parsed routine entry accumulated by [`RookDllRegistrar`] during `Rook_init_<pkg>` / `R_init_<pkg>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredFfiSymbol {
    /// Exported routine name.
    pub name: String,
    /// Raw executable entrypoint address (`usize`).
    pub address: usize,
    /// Expected argument count (`-1` for variadic).
    pub num_args: i32,
}

/// Mutable registration sink passed as `DllInfo*` / `RookDllRegistrar*` to library init hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RookDllRegistrar {
    /// Logical DLL stem name.
    pub dll_name: String,
    /// Whether dynamic `dlsym` fallback remains enabled (`true` by default).
    pub dynamic_symbols: bool,
    /// Whether callers must supply `NativeSymbolInfo` handles rather than bare strings.
    pub force_symbols: bool,
    /// Registered `.C` routines.
    pub c_routines: Vec<RegisteredFfiSymbol>,
    /// Registered `.Call` routines.
    pub call_routines: Vec<RegisteredFfiSymbol>,
    /// Registered `.Fortran` routines.
    pub fortran_routines: Vec<RegisteredFfiSymbol>,
    /// Registered `.External` routines.
    pub external_routines: Vec<RegisteredFfiSymbol>,
}

impl RookDllRegistrar {
    /// Constructs a new [`RookDllRegistrar`] for `dll_name` with `dynamic_symbols = true`.
    ///
    /// # Arguments
    /// * `dll_name` - Canonical shared-library stem name.
    ///
    /// # Returns
    /// Fresh [`RookDllRegistrar`].
    #[must_use]
    pub fn new(dll_name: impl Into<String>) -> Self {
        Self {
            dll_name: dll_name.into(),
            dynamic_symbols: true,
            force_symbols: false,
            c_routines: Vec::new(),
            call_routines: Vec::new(),
            fortran_routines: Vec::new(),
            external_routines: Vec::new(),
        }
    }
}

/// Reads a `{ NULL, NULL, 0 }`-terminated [`RookCMethodDef`] array into `out`.
///
/// # Arguments
/// * `defs` - Optional pointer to `{ NULL, NULL, 0 }`-terminated [`RookCMethodDef`] records.
/// * `out` - Destination symbol vector.
///
/// # Safety
/// When non-null, `defs` must point to a contiguous sequence of [`RookCMethodDef`] entries
/// terminated by `name == null`, where each non-null `name` is a valid NUL-terminated C string.
unsafe fn collect_c_method_defs(defs: *const RookCMethodDef, out: &mut Vec<RegisteredFfiSymbol>) {
    if defs.is_null() {
        return;
    }
    let mut cur = defs;
    loop {
        // SAFETY: Caller guarantees `{ NULL, ... }`-terminated array.
        let entry = unsafe { *cur };
        if entry.name.is_null() {
            break;
        }
        // SAFETY: Non-null `entry.name` is a valid NUL-terminated C string.
        let name = unsafe { core::ffi::CStr::from_ptr(entry.name) }
            .to_string_lossy()
            .into_owned();
        if !entry.fun.is_null() && !name.is_empty() {
            out.push(RegisteredFfiSymbol {
                name,
                address: entry.fun.addr(),
                num_args: entry.num_args,
            });
        }
        // SAFETY: Advance to next element in sentinel-terminated table.
        cur = unsafe { cur.add(1) };
    }
}

/// Reads a `{ NULL, NULL, 0 }`-terminated [`RookCallMethodDef`] array into `out`.
///
/// # Arguments
/// * `defs` - Optional pointer to `{ NULL, NULL, 0 }`-terminated [`RookCallMethodDef`] records.
/// * `out` - Destination symbol vector.
///
/// # Safety
/// When non-null, `defs` must point to a contiguous sequence of [`RookCallMethodDef`] entries
/// terminated by `name == null`, where each non-null `name` is a valid NUL-terminated C string.
unsafe fn collect_call_method_defs(
    defs: *const RookCallMethodDef,
    out: &mut Vec<RegisteredFfiSymbol>,
) {
    if defs.is_null() {
        return;
    }
    let mut cur = defs;
    loop {
        // SAFETY: Caller guarantees `{ NULL, ... }`-terminated array.
        let entry = unsafe { *cur };
        if entry.name.is_null() {
            break;
        }
        // SAFETY: Non-null `entry.name` is a valid NUL-terminated C string.
        let name = unsafe { core::ffi::CStr::from_ptr(entry.name) }
            .to_string_lossy()
            .into_owned();
        if let Some(fn_ptr) = entry.fun
            && !name.is_empty()
        {
            const {
                assert!(
                    core::mem::size_of::<RookHandleKernelFn>()
                        == core::mem::size_of::<*const c_void>()
                );
                assert!(
                    core::mem::align_of::<RookHandleKernelFn>()
                        == core::mem::align_of::<*const c_void>()
                );
            }
            // SAFETY: `RookHandleKernelFn` is a pointer-sized C-ABI function pointer; reading it
            // via `.cast::<*const c_void>()` and `.addr()` extracts its executable address cleanly.
            let fn_addr: usize = unsafe { (*(&raw const fn_ptr).cast::<*const c_void>()).addr() };
            out.push(RegisteredFfiSymbol {
                name,
                address: fn_addr,
                num_args: entry.num_args,
            });
        }
        // SAFETY: Advance to next element in sentinel-terminated table.
        cur = unsafe { cur.add(1) };
    }
}

/// Registers `.C`, `.Call`, `.Fortran`, and `.External` routine tables inside `dll`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`] pointer supplied to `Rook_init_<pkg>` / `R_init_<pkg>`.
/// * `c_routines` - Optional `{ NULL, NULL, 0 }`-terminated `.C` table.
/// * `call_routines` - Optional `{ NULL, NULL, 0 }`-terminated `.Call` table.
/// * `fortran_routines` - Optional `{ NULL, NULL, 0 }`-terminated `.Fortran` table.
/// * `external_routines` - Optional `{ NULL, NULL, 0 }`-terminated `.External` table.
///
/// # Returns
/// [`RookFfiStatus::Ok`] on success, or [`RookFfiStatus::NullContext`] if `dll` is null.
///
/// # Safety
/// If `dll` is non-null, it must point to a valid mutable [`RookDllRegistrar`]. Any non-null
/// routine table pointer must be terminated by a sentinel entry with `name == NULL`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_register_routines(
    dll: *mut RookDllRegistrar,
    c_routines: *const RookCMethodDef,
    call_routines: *const RookCallMethodDef,
    fortran_routines: *const RookCMethodDef,
    external_routines: *const RookCallMethodDef,
) -> RookFfiStatus {
    if dll.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `dll` references a valid mutable `RookDllRegistrar`.
    let reg = unsafe { &mut *dll };
    // SAFETY: Caller guarantees sentinel-terminated routine arrays.
    unsafe {
        collect_c_method_defs(c_routines, &mut reg.c_routines);
        collect_call_method_defs(call_routines, &mut reg.call_routines);
        collect_c_method_defs(fortran_routines, &mut reg.fortran_routines);
        collect_call_method_defs(external_routines, &mut reg.external_routines);
    }
    RookFfiStatus::Ok
}

/// Configures whether unregistered symbols in `dll` may be resolved dynamically (`dlsym`).
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`] pointer.
/// * `allow_dynamic` - `true` to allow dynamic `dlsym` lookup, `false` to restrict to tables.
///
/// # Returns
/// Previous `dynamic_symbols` setting (`false` if `dll` is null).
///
/// # Safety
/// If `dll` is non-null, it must point to a valid mutable [`RookDllRegistrar`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_use_dynamic_symbols(
    dll: *mut RookDllRegistrar,
    allow_dynamic: bool,
) -> bool {
    if dll.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees non-null `dll` references a valid mutable `RookDllRegistrar`.
    let reg = unsafe { &mut *dll };
    let prev = reg.dynamic_symbols;
    reg.dynamic_symbols = allow_dynamic;
    prev
}

/// Configures whether `dll` routines require registered symbol objects (`R_forceSymbols`).
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`] pointer.
/// * `force` - `true` to require symbol objects, `false` to permit character string names.
///
/// # Returns
/// Previous `force_symbols` setting (`false` if `dll` is null).
///
/// # Safety
/// If `dll` is non-null, it must point to a valid mutable [`RookDllRegistrar`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_force_symbols(dll: *mut RookDllRegistrar, force: bool) -> bool {
    if dll.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees non-null `dll` references a valid mutable `RookDllRegistrar`.
    let reg = unsafe { &mut *dll };
    let prev = reg.force_symbols;
    reg.force_symbols = force;
    prev
}

/// Per-thread `RookContext*` address list (`(ThreadId, usize)`) for `rook_compat_api.h`.
static COMPAT_CTX_BY_THREAD: std::sync::Mutex<Vec<(std::thread::ThreadId, usize)>> =
    std::sync::Mutex::new(Vec::new());

/// Compatibility `SXP` type constant for `LGLSXP` (`10`).
pub const COMPAT_LGLSXP: c_int = 10;
/// Compatibility `SXP` type constant for `INTSXP` (`13`).
pub const COMPAT_INTSXP: c_int = 13;
/// Compatibility `SXP` type constant for `REALSXP` (`14`).
pub const COMPAT_REALSXP: c_int = 14;
/// Compatibility `SXP` type constant for `CPLXSXP` (`15`).
pub const COMPAT_CPLXSXP: c_int = 15;
/// Compatibility `SXP` type constant for `STRSXP` (`16`).
pub const COMPAT_STRSXP: c_int = 16;
/// Compatibility `SXP` type constant for `VECSXP` (`19`).
pub const COMPAT_VECSXP: c_int = 19;
/// Compatibility `SXP` type constant for `RAWSXP` (`24`).
pub const COMPAT_RAWSXP: c_int = 24;

/// Binds `ctx` as the current thread's active compatibility context, returning the previous one.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer (or null).
///
/// # Returns
/// Previously bound [`RookContext`] pointer for re-entrant restoration via [`rook_compat_leave_ctx`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_compat_enter_ctx(ctx: *mut RookContext) -> *mut RookContext {
    let tid = std::thread::current().id();
    let prev = {
        let mut list = COMPAT_CTX_BY_THREAD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = list.iter_mut().find(|(id, _)| *id == tid) {
            core::mem::replace(&mut entry.1, ctx.addr())
        } else {
            list.push((tid, ctx.addr()));
            0
        }
    };
    core::ptr::with_exposed_provenance_mut::<RookContext>(prev)
}

/// Restores `prev` as the current thread's active compatibility context.
///
/// # Arguments
/// * `prev` - Previous [`RookContext`] pointer returned by [`rook_compat_enter_ctx`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_compat_leave_ctx(prev: *mut RookContext) {
    let tid = std::thread::current().id();
    let mut list = COMPAT_CTX_BY_THREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    list.retain(|(id, _)| *id != tid);
    if !prev.is_null() {
        list.push((tid, prev.addr()));
    }
}

/// Returns the currently bound thread-local compatibility [`RookContext`] pointer.
///
/// # Returns
/// Active `*mut RookContext` (`null_mut()` when unbound).
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub extern "C" fn rook_compat_current_ctx() -> *mut RookContext {
    let tid = std::thread::current().id();
    let addr = COMPAT_CTX_BY_THREAD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|(id, _)| *id == tid)
        .map_or(0, |(_, a)| *a);
    core::ptr::with_exposed_provenance_mut::<RookContext>(addr)
}

/// Allocates a vector of compatibility `sexp_type` and length `len` (`Rf_allocVector`).
///
/// # Arguments
/// * `sexp_type` - Clean-room `SXP` type constant (`REALSXP`, `INTSXP`, `LGLSXP`, `RAWSXP`, etc.).
/// * `len` - Signed element count (`<= 0` allocates an empty vector).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on unsupported type or inactive context).
///
/// # Safety
/// The bound [`rook_compat_current_ctx`] (if non-null) must reference a live [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_alloc_vector(sexp_type: c_int, len: isize) -> RookHandle {
    let ctx = rook_compat_current_ctx();
    let ulen = u64::try_from(len).unwrap_or(0);
    // SAFETY: Caller upholds validity of the bound thread-local `RookContext`.
    unsafe {
        match sexp_type {
            COMPAT_REALSXP => rook_ffi_new_dbl(ctx, ulen, core::ptr::null_mut()),
            COMPAT_INTSXP => rook_ffi_new_int(ctx, ulen, core::ptr::null_mut()),
            COMPAT_LGLSXP => rook_ffi_new_lgl(ctx, ulen),
            COMPAT_RAWSXP => rook_ffi_new_raw(ctx, ulen, core::ptr::null_mut()),
            COMPAT_CPLXSXP => rook_ffi_new_cplx(ctx, ulen, core::ptr::null_mut()),
            COMPAT_STRSXP => rook_ffi_new_chr(ctx, ulen),
            COMPAT_VECSXP => rook_ffi_new_list(ctx, ulen),
            _ => {
                let msg = b"unsupported Rf_allocVector type";
                rook_ffi_raise_error(ctx, msg.as_ptr(), msg.len());
                RookHandle::NULL
            }
        }
    }
}

/// Returns the clamped 32-bit element length of `x` (`LENGTH(x)`).
///
/// # Arguments
/// * `x` - Target [`RookHandle`].
///
/// # Returns
/// 32-bit length (`INT32_MAX` when `len > i32::MAX`).
///
/// # Safety
/// The bound [`rook_compat_current_ctx`] (if non-null) must reference a live [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_length(x: RookHandle) -> c_int {
    let ctx = rook_compat_current_ctx();
    // SAFETY: Forwarded from caller precondition.
    let n = unsafe { rook_ffi_handle_len(ctx.cast_const(), x) };
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// Returns the 64-bit / pointer-sized element length of `x` (`XLENGTH(x)`).
///
/// # Arguments
/// * `x` - Target [`RookHandle`].
///
/// # Returns
/// Signed `isize` element count.
///
/// # Safety
/// The bound [`rook_compat_current_ctx`] (if non-null) must reference a live [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_xlength(x: RookHandle) -> isize {
    let ctx = rook_compat_current_ctx();
    // SAFETY: Forwarded from caller precondition.
    let n = unsafe { rook_ffi_handle_len(ctx.cast_const(), x) };
    isize::try_from(n).unwrap_or(isize::MAX)
}

/// Reads attribute `attr_name` (NUL-terminated C string) from `x` (`Rf_getAttrib`).
///
/// # Arguments
/// * `x` - Target [`RookHandle`].
/// * `attr_name` - NUL-terminated UTF-8 attribute name (`null` returns [`RookHandle::NULL`]).
///
/// # Returns
/// Attribute [`RookHandle`].
///
/// # Safety
/// `attr_name` (when non-null) must point to a valid NUL-terminated C string, and the bound
/// compatibility context must be valid.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_get_attrib_cstr(
    x: RookHandle,
    attr_name: *const c_char,
) -> RookHandle {
    if attr_name.is_null() {
        return RookHandle::NULL;
    }
    // SAFETY: Caller guarantees non-null `attr_name` is a valid C string.
    let bytes = unsafe { core::ffi::CStr::from_ptr(attr_name) }.to_bytes();
    let ctx = rook_compat_current_ctx();
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, x, bytes.as_ptr(), bytes.len()) }
}

/// Writes attribute `attr_name` = `val` onto `x` and returns `val` (`Rf_setAttrib`).
///
/// # Arguments
/// * `x` - Target [`RookHandle`].
/// * `attr_name` - NUL-terminated UTF-8 attribute name.
/// * `val` - Replacement attribute value [`RookHandle`].
///
/// # Returns
/// `val`.
///
/// # Safety
/// `attr_name` (when non-null) must point to a valid NUL-terminated C string, and the bound
/// compatibility context must be valid.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_set_attrib_cstr(
    x: RookHandle,
    attr_name: *const c_char,
    val: RookHandle,
) -> RookHandle {
    if !attr_name.is_null() {
        // SAFETY: Caller guarantees non-null `attr_name` is a valid C string.
        let bytes = unsafe { core::ffi::CStr::from_ptr(attr_name) }.to_bytes();
        let ctx = rook_compat_current_ctx();
        // SAFETY: Forwarded from caller precondition.
        let _ = unsafe { rook_ffi_set_attr(ctx, x, bytes.as_ptr(), bytes.len(), val) };
    }
    val
}

/// Sets generic list element `index` of `x` to `val` and returns `val` (`SET_VECTOR_ELT`).
///
/// # Arguments
/// * `x` - Target `list` [`RookHandle`].
/// * `index` - Zero-based signed index (`< 0` is ignored).
/// * `val` - Replacement element [`RookHandle`].
///
/// # Returns
/// `val`.
///
/// # Safety
/// The bound [`rook_compat_current_ctx`] (if non-null) must reference a live [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_set_vector_elt(
    x: RookHandle,
    index: isize,
    val: RookHandle,
) -> RookHandle {
    if let Ok(uidx) = u64::try_from(index) {
        let ctx = rook_compat_current_ctx();
        // SAFETY: Forwarded from caller precondition.
        let _ = unsafe { rook_ffi_list_set(ctx, x, uidx, val) };
    }
    val
}

/// Allocates a 1-element `STRSXP` from a NUL-terminated UTF-8 C string (`Rf_mkString`).
///
/// # Arguments
/// * `cstr` - NUL-terminated UTF-8 C string (`null` allocates `NA_character_`).
///
/// # Returns
/// 1-element character [`RookHandle`].
///
/// # Safety
/// `cstr` (when non-null) must point to a valid NUL-terminated C string, and the bound
/// compatibility context must be valid.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_mk_string(cstr: *const c_char) -> RookHandle {
    let ctx = rook_compat_current_ctx();
    if cstr.is_null() {
        // SAFETY: Forwarded from caller precondition.
        return unsafe { rook_ffi_scalar_str(ctx, core::ptr::null(), 0, true) };
    }
    // SAFETY: Caller guarantees non-null `cstr` is a valid C string.
    let bytes = unsafe { core::ffi::CStr::from_ptr(cstr) }.to_bytes();
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_scalar_str(ctx, bytes.as_ptr(), bytes.len(), false) }
}

/// Records a structured `longjmp`-free error on the active compatibility context (`Rf_error`).
///
/// # Arguments
/// * `msg` - NUL-terminated UTF-8 error message (`null` records a default message).
///
/// # Safety
/// `msg` (when non-null) must point to a valid NUL-terminated C string, and the bound
/// compatibility context must be valid.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_compat_error(msg: *const c_char) {
    let ctx = rook_compat_current_ctx();
    if msg.is_null() {
        let fallback = b"Rf_error invoked";
        // SAFETY: Forwarded from caller precondition.
        unsafe { rook_ffi_raise_error(ctx, fallback.as_ptr(), fallback.len()) };
    } else {
        // SAFETY: Caller guarantees non-null `msg` is a valid C string.
        let bytes = unsafe { core::ffi::CStr::from_ptr(msg) }.to_bytes();
        // SAFETY: Forwarded from caller precondition.
        unsafe { rook_ffi_raise_error(ctx, bytes.as_ptr(), bytes.len()) };
    }
}

/// C23 foreign `AltRep` class descriptor passed to [`rook_ffi_register_altrep_class`].
#[derive(Clone, Copy)]
#[repr(C)]
pub struct RookAltRepClassDef {
    /// UTF-8 class name byte pointer.
    pub class_name_ptr: *const u8,
    /// Byte length of `class_name_ptr`.
    pub class_name_len: usize,
    /// UTF-8 package name byte pointer.
    pub package_name_ptr: *const u8,
    /// Byte length of `package_name_ptr`.
    pub package_name_len: usize,
    /// Logical element type tag (`RookFfiTypeTag::Integer`, `Double`, `Logical`, or `Character`).
    pub elem_type: RookFfiTypeTag,
    /// Static `NO_NA` guarantee (`true` when elements are never missing/`NaN`).
    pub known_no_na: bool,
    /// Static [`crate::altrep::Sortedness`] byte (`0..=5`).
    pub sortedness: u8,
    /// Optional `double` element reader callback.
    pub get_f64: Option<RookAltRepGetF64Fn>,
    /// Optional `int32_t` element reader callback.
    pub get_i32: Option<RookAltRepGetI32Fn>,
    /// Optional UTF-8 `character` element reader callback.
    pub get_utf8: Option<RookAltRepGetUtf8Fn>,
    /// Optional `O(1)` fast `sum` callback.
    pub fast_sum_f64: Option<RookAltRepFastSumF64Fn>,
    /// Optional contiguous `double` region extractor callback.
    pub extract_region_f64: Option<RookAltRepExtractRegionF64Fn>,
}

impl core::fmt::Debug for RookAltRepClassDef {
    /// Formats [`RookAltRepClassDef`] metadata without raw callback addresses.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `core::fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("RookAltRepClassDef")
            .field("class_name_len", &self.class_name_len)
            .field("package_name_len", &self.package_name_len)
            .field("elem_type", &self.elem_type)
            .field("known_no_na", &self.known_no_na)
            .field("sortedness", &self.sortedness)
            .finish_non_exhaustive()
    }
}

/// Maps a [`RookFfiTypeTag`] to a supported `AltRep` [`VecElemKind`].
///
/// # Arguments
/// * `tag` - Requested FFI element type tag.
///
/// # Returns
/// `Some(VecElemKind)` for `Logical`, `Integer`, `Double`, or `Character`; `None` otherwise.
#[must_use]
pub const fn ffi_tag_to_altrep_elem_kind(tag: RookFfiTypeTag) -> Option<VecElemKind> {
    match tag {
        RookFfiTypeTag::Logical => Some(VecElemKind::Logical),
        RookFfiTypeTag::Integer => Some(VecElemKind::Int),
        RookFfiTypeTag::Double => Some(VecElemKind::Double),
        RookFfiTypeTag::Character => Some(VecElemKind::Character),
        RookFfiTypeTag::Null
        | RookFfiTypeTag::Complex
        | RookFfiTypeTag::Raw
        | RookFfiTypeTag::List
        | RookFfiTypeTag::Other
        | RookFfiTypeTag::Environment
        | RookFfiTypeTag::Closure
        | RookFfiTypeTag::S4
        | RookFfiTypeTag::ExternalPtr
        | RookFfiTypeTag::Symbol
        | RookFfiTypeTag::Language => None,
    }
}

/// Registers a custom `C23` foreign `AltRep` class descriptor and writes `*out_class_id`.
///
/// # Arguments
/// * `ctx` - Active mutable [`RookContext`] pointer.
/// * `def` - Non-null [`RookAltRepClassDef`] descriptor pointer.
/// * `out_class_id` - Non-null output pointer receiving the 1-based `uint32_t` class identifier.
///
/// # Returns
/// [`RookFfiStatus`] status code.
///
/// # Safety
/// `ctx`, `def`, `out_class_id`, and the UTF-8 slices inside `*def` must be valid pointers.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_register_altrep_class(
    ctx: *mut RookContext,
    def: *const RookAltRepClassDef,
    out_class_id: *mut u32,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            if def.is_null() || out_class_id.is_null() {
                c.last_status = RookFfiStatus::NullContext;
                return RookFfiStatus::NullContext;
            }
            let d = &*def;
            let Some(elem_kind) = ffi_tag_to_altrep_elem_kind(d.elem_type) else {
                c.last_status = RookFfiStatus::TypeMismatch;
                return RookFfiStatus::TypeMismatch;
            };
            let cname = match decode_c_utf8(d.class_name_ptr, d.class_name_len) {
                Ok(s) => s,
                Err(err) => return c.record_err(&err, RookFfiStatus::EvalError),
            };
            let pname = match decode_c_utf8(d.package_name_ptr, d.package_name_len) {
                Ok(s) => s,
                Err(err) => return c.record_err(&err, RookFfiStatus::EvalError),
            };
            let vtable = RookAltRepClassVtable {
                elem_kind,
                known_no_na: d.known_no_na,
                sortedness: d.sortedness,
                get_f64: d.get_f64,
                get_i32: d.get_i32,
                get_utf8: d.get_utf8,
                fast_sum_f64: d.fast_sum_f64,
                extract_region_f64: d.extract_region_f64,
            };
            match port.register_altrep_class(cname, pname, vtable) {
                Ok(cid) => {
                    *out_class_id = cid.raw();
                    RookFfiStatus::Ok
                }
                Err(err) => c.record_err(&err, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Allocates a custom `C23` foreign `AltRep` vector instance of length `len` for `class_id`.
///
/// On error, returns [`RookHandle::NULL`] without invoking `state_finalizer` so the caller
/// retains ownership of `state`.
///
/// # Arguments
/// * `ctx` - Active mutable [`RookContext`] pointer.
/// * `class_id` - One-based `AltRepClassId` returned by [`rook_ffi_register_altrep_class`].
/// * `len` - Logical 64-bit element length.
/// * `state` - Opaque `void*` state pointer passed to `RookAltRepClassDef` callbacks.
/// * `state_finalizer` - Optional deterministic C finalizer freeing `state` on release.
///
/// # Returns
/// Newly allocated `AltRep` [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// `ctx` (if non-null) must point to a valid active [`RookContext`], and `state` must satisfy the
/// registered callbacks' preconditions.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_make_altrep(
    ctx: *mut RookContext,
    class_id: u32,
    len: u64,
    state: *mut c_void,
    state_finalizer: Option<RookExtPtrFinalizerFn>,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Some(cid) = AltRepClassId::from_raw(class_id) else {
                let err = RookError::Runtime {
                    message: "AltRepClassId cannot be zero".to_owned(),
                    span: None,
                };
                let _ = c.record_err(&err, RookFfiStatus::InvalidHandle);
                return RookHandle::NULL;
            };
            match port.make_altrep(cid, len, state.addr(), state_finalizer) {
                Ok(h) => h,
                Err(err) => {
                    let _ = c.record_err(&err, RookFfiStatus::EvalError);
                    RookHandle::NULL
                }
            }
        })
    }
}

/// Queries whether `h` is backed by an unmaterialized `AltRep` or `CompactSeq` vector.
///
/// # Arguments
/// * `ctx` - Active const [`RookContext`] pointer.
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// `true` when `h` is an unmaterialized `AltRep` vector, `false` otherwise.
///
/// # Safety
/// `ctx` (if non-null) must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_is_altrep(ctx: *const RookContext, h: RookHandle) -> bool {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return false;
    };
    port.is_altrep(h).unwrap_or(false)
}

/// Returns the 1-based `AltRepClassId` of `h` (`0` if `h` is invalid or not an `AltRep` vector).
///
/// # Arguments
/// * `ctx` - Active const [`RookContext`] pointer.
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// Raw `u32` class id (`0` when not `AltRep`).
///
/// # Safety
/// `ctx` (if non-null) must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_altrep_class_id(ctx: *const RookContext, h: RookHandle) -> u32 {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return 0;
    };
    port.altrep_class_id(h).unwrap_or(0)
}
