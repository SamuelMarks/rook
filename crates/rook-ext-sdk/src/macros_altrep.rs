// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Boxed `ExternalPtr` / `AltRep` wrappers, [`AltRepClassSpec`], [`run_ext_kernel`], and [`DllRoutineBuilder`] (`rook-ext-sdk::macros_altrep`).

use crate::ctx_handles::{ExtContext, check_ffi_status};
use core::ffi::c_void;
use rook_core::AltRepClassId;
use rook_error::{RookError, RookResult};
use rook_rt_ffi::{
    RookAltRepClassDef, RookCMethodDef, RookCallMethodDef, RookContext, RookDllRegistrar,
    RookExtPtrFinalizerFn, RookFfiTypeTag, RookHandle, RookHandleKernelFn, Sortedness,
    rook_ffi_altrep_class_id, rook_ffi_clear_error, rook_ffi_extptr_addr, rook_ffi_extptr_clear,
    rook_ffi_extptr_prot, rook_ffi_extptr_tag, rook_ffi_force_symbols, rook_ffi_is_altrep,
    rook_ffi_make_altrep, rook_ffi_make_extptr, rook_ffi_raise_error,
    rook_ffi_register_altrep_class, rook_ffi_register_routines, rook_ffi_use_dynamic_symbols,
};
use std::ffi::CString;

/// Deterministic `extern "C"` finalizer dropping a heap-allocated Rust `Box<T>` external pointer.
///
/// # Arguments
/// * `addr` - Raw `*mut c_void` previously produced by `Box::into_raw(Box::new(value))`.
///
/// # Safety
/// `addr` must be a uniquely owned `Box<T>` pointer created by [`ExtContext::make_boxed_extptr`]
/// or [`ExtContext::make_boxed_altrep`].
unsafe extern "C" fn drop_boxed_rust_payload<T: 'static>(addr: *mut c_void) {
    // SAFETY: `make_boxed_extptr::<T>` / `make_boxed_altrep::<T>` allocated non-null `addr` via
    // `Box::into_raw`, and `rook-rt` invokes this finalizer at most once.
    let _ = unsafe { Box::from_raw(addr.cast::<T>()) };
}

/// Strongly-typed specification for registering a foreign `C23`-compatible `AltRep` class via [`ExtContext::register_altrep_class`].
#[derive(Debug, Clone, Copy)]
pub struct AltRepClassSpec<'a> {
    /// Non-empty `AltRep` class name.
    pub class_name: &'a str,
    /// Non-empty owning package name.
    pub package_name: &'a str,
    /// Element [`RookFfiTypeTag`] (`Integer`, `Double`, `Logical`, or `Character`).
    pub elem_type: RookFfiTypeTag,
    /// Whether instances never produce `NA` or `NaN`.
    pub known_no_na: bool,
    /// Static [`Sortedness`] metadata.
    pub sortedness: Sortedness,
    /// Optional `double` element reader callback.
    pub get_f64: Option<rook_rt_ffi::RookAltRepGetF64Fn>,
    /// Optional `int32_t` element reader callback.
    pub get_i32: Option<rook_rt_ffi::RookAltRepGetI32Fn>,
}

impl ExtContext<'_> {
    /// Boxes a Rust `value: T` into an `ExternalPtr` whose C finalizer automatically drops `Box<T>`.
    ///
    /// # Arguments
    /// * `value` - Owned Rust payload to wrap.
    /// * `tag_h` - Optional R `tag` handle.
    /// * `prot_h` - Optional R `protected` handle.
    ///
    /// # Returns
    /// Allocated `ExternalPtr` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if handle creation fails (avoiding leaking `value`).
    pub fn make_boxed_extptr<T: 'static>(
        &mut self,
        value: T,
        tag_h: RookHandle,
        prot_h: RookHandle,
    ) -> RookResult<RookHandle> {
        let raw_t = Box::into_raw(Box::new(value));
        // SAFETY: `self.raw` is valid and `drop_boxed_rust_payload::<T>` matches `Box::into_raw`.
        let h = unsafe {
            rook_ffi_make_extptr(
                self.raw,
                raw_t.cast::<c_void>(),
                tag_h,
                prot_h,
                Some(drop_boxed_rust_payload::<T>),
            )
        };
        if h.is_null() {
            // SAFETY: Reclaim `raw_t` immediately since `rook_ffi_make_extptr` failed before registering.
            let _ = unsafe { Box::from_raw(raw_t) };
            return Err(RookError::Runtime {
                message: "rook_ffi_make_extptr failed".to_owned(),
                span: None,
            });
        }
        Ok(h)
    }

    /// Borrows `&T` from an `ExternalPtr` previously created via [`Self::make_boxed_extptr`].
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Shared reference `&T` (`Err` if cleared/null or non-`ExternalPtr`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `ext_h` is not a live non-null `ExternalPtr`.
    ///
    /// # Safety
    /// Caller must ensure `ext_h` was constructed for type `T` via [`Self::make_boxed_extptr`].
    pub unsafe fn borrow_boxed_extptr<T: 'static>(&self, ext_h: RookHandle) -> RookResult<&T> {
        if self.type_of(ext_h) != RookFfiTypeTag::ExternalPtr {
            return Err(RookError::Runtime {
                message: "expected ExternalPtr handle in borrow_boxed_extptr".to_owned(),
                span: None,
            });
        }
        // SAFETY: `self.raw` is valid.
        let addr = unsafe { rook_ffi_extptr_addr(self.raw.cast_const(), ext_h) };
        if addr.is_null() {
            return Err(RookError::Runtime {
                message: "ExternalPtr has been cleared (null address)".to_owned(),
                span: None,
            });
        }
        // SAFETY: Caller guarantees `ext_h` points to an initialized `T`.
        Ok(unsafe { &*addr.cast::<T>() })
    }

    /// Clears `ext_h`, running its deterministic finalizer immediately, and inspects `tag` / `prot`.
    ///
    /// # Arguments
    /// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// `(tag_handle, prot_handle)` captured prior to clearing.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `ext_h` is not a valid `ExternalPtr`.
    pub fn clear_extptr_and_meta(
        &mut self,
        ext_h: RookHandle,
    ) -> RookResult<(RookHandle, RookHandle)> {
        // SAFETY: `self.raw` is valid.
        let tag = unsafe { rook_ffi_extptr_tag(self.raw, ext_h) };
        // SAFETY: `self.raw` is valid.
        let prot = unsafe { rook_ffi_extptr_prot(self.raw, ext_h) };
        // SAFETY: `self.raw` is valid.
        let st = unsafe { rook_ffi_extptr_clear(self.raw, ext_h) };
        check_ffi_status(st, "rook_ffi_extptr_clear")?;
        Ok((tag, prot))
    }

    /// Registers a custom `C23`-compatible `AltRep` class descriptor and returns its [`AltRepClassId`].
    ///
    /// # Arguments
    /// * `spec` - Strongly-typed [`AltRepClassSpec`] configuration.
    ///
    /// # Returns
    /// Registered [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if registration fails.
    pub fn register_altrep_class(
        &mut self,
        spec: &AltRepClassSpec<'_>,
    ) -> RookResult<AltRepClassId> {
        let def = RookAltRepClassDef {
            class_name_ptr: spec.class_name.as_ptr(),
            class_name_len: spec.class_name.len(),
            package_name_ptr: spec.package_name.as_ptr(),
            package_name_len: spec.package_name.len(),
            elem_type: spec.elem_type,
            known_no_na: spec.known_no_na,
            sortedness: spec.sortedness.to_u8(),
            get_f64: spec.get_f64,
            get_i32: spec.get_i32,
            get_utf8: None,
            fast_sum_f64: None,
            extract_region_f64: None,
        };
        let mut raw_id: u32 = 0;
        // SAFETY: `self.raw`, `&def`, and `&mut raw_id` are valid pointers for this synchronous call.
        let st =
            unsafe { rook_ffi_register_altrep_class(self.raw, &raw const def, &raw mut raw_id) };
        check_ffi_status(st, "rook_ffi_register_altrep_class")?;
        Ok(AltRepClassId::from_raw(raw_id).unwrap_or(AltRepClassId::MIN))
    }

    /// Allocates a custom `AltRep` vector wrapping a heap-allocated Rust `Box<T>` state payload
    /// that is freed deterministically when the `AltRep` vector is released.
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `len` - Logical 64-bit element count.
    /// * `state` - Rust state payload boxed on the heap.
    ///
    /// # Returns
    /// Allocated `AltRep` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (reclaiming `state` without leaking!) if instantiation fails.
    pub fn make_boxed_altrep<T: 'static>(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state: T,
    ) -> RookResult<RookHandle> {
        let raw_t = Box::into_raw(Box::new(state));
        let fin: RookExtPtrFinalizerFn = drop_boxed_rust_payload::<T>;
        // SAFETY: `self.raw` is valid and `raw_t` is a uniquely owned `Box<T>` pointer.
        let h = unsafe {
            rook_ffi_make_altrep(
                self.raw,
                class_id.raw(),
                len,
                raw_t.cast::<c_void>(),
                Some(fin),
            )
        };
        if h.is_null() {
            // SAFETY: `rook_ffi_make_altrep` leaves ownership with the caller when returning `NULL`.
            let _ = unsafe { Box::from_raw(raw_t) };
            return Err(RookError::Runtime {
                message: "rook_ffi_make_altrep failed".to_owned(),
                span: None,
            });
        }
        Ok(h)
    }

    /// Queries whether `h` is backed by an unmaterialized `AltRep` vector.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `h` is an `AltRep` vector.
    #[must_use]
    pub fn is_altrep(&self, h: RookHandle) -> bool {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_is_altrep(self.raw.cast_const(), h) }
    }

    /// Returns the raw 1-based `AltRepClassId` of `h` (`0` if `h` is not `AltRep`).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Raw class id (`0` when not `AltRep`).
    #[must_use]
    pub fn altrep_class_id(&self, h: RookHandle) -> u32 {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_altrep_class_id(self.raw.cast_const(), h) }
    }
}

/// Executes a safe Rust extension closure inside an `extern "C"` [`RookHandleKernelFn`], converting
/// any [`RookError`] into `rook_ffi_raise_error` without unwinding across the C ABI boundary.
///
/// # Arguments
/// * `raw_ctx` - Raw [`RookContext`] pointer passed by `rook`.
/// * `arg_count` - Positional argument count.
/// * `arg_ptrs` - Positional [`RookHandle`] slice pointer.
/// * `kernel` - Safe Rust extension closure.
///
/// # Returns
/// Returned [`RookHandle`] (or [`RookHandle::NULL`] on error).
///
/// # Safety
/// `raw_ctx` and `(arg_ptrs, arg_count)` must obey [`RookHandleKernelFn`] C-ABI preconditions.
pub unsafe fn run_ext_kernel(
    raw_ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
    kernel: &mut dyn FnMut(&mut ExtContext<'_>, &[RookHandle]) -> RookResult<RookHandle>,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    let Ok(mut ext_ctx) = (unsafe { ExtContext::from_raw(raw_ctx) }) else {
        return RookHandle::NULL;
    };
    if arg_count > 0 && arg_ptrs.is_null() {
        let msg = b"null argv pointer with non-zero argc";
        // SAFETY: `raw_ctx` was verified non-null above.
        unsafe { rook_ffi_raise_error(raw_ctx, msg.as_ptr(), msg.len()) };
        return RookHandle::NULL;
    }
    let args: &[RookHandle] = if arg_count == 0 {
        &[]
    } else {
        // SAFETY: `arg_count > 0 && !arg_ptrs.is_null()` verified above.
        unsafe { core::slice::from_raw_parts(arg_ptrs, arg_count) }
    };
    match kernel(&mut ext_ctx, args) {
        Ok(ret) => {
            // Clear any intermediate C-status error that the Rust kernel intentionally caught and handled.
            // SAFETY: `raw_ctx` was verified non-null above.
            unsafe { rook_ffi_clear_error(raw_ctx) };
            ret
        }
        Err(err) => {
            let text = err.to_string();
            // SAFETY: `raw_ctx` is non-null and `text` is valid UTF-8.
            unsafe { rook_ffi_raise_error(raw_ctx, text.as_ptr(), text.len()) };
            RookHandle::NULL
        }
    }
}

/// Safe builder registering `.Call`, `.C`, `.Fortran`, and `.External` routines inside `Rook_init_<pkg>`.
#[derive(Debug, Default)]
pub struct DllRoutineBuilder {
    /// Pending `(c_name, fn_ptr, num_args)` `.Call` entries.
    calls: Vec<(CString, RookHandleKernelFn, i32)>,
    /// Pending `(c_name, fn_ptr, num_args)` `.C` entries.
    dot_cs: Vec<(CString, *const c_void, i32)>,
    /// Pending `(c_name, fn_ptr, num_args)` `.Fortran` entries.
    fortrans: Vec<(CString, *const c_void, i32)>,
    /// Pending `(c_name, fn_ptr, num_args)` `.External` entries.
    externals: Vec<(CString, RookHandleKernelFn, i32)>,
    /// Desired `R_useDynamicSymbols` flag (`false` by default for R 4.6 best-practice encapsulation).
    allow_dynamic_symbols: bool,
    /// Desired `R_forceSymbols` flag.
    force_symbols: bool,
}

impl DllRoutineBuilder {
    /// Constructs a new [`DllRoutineBuilder`] defaulting to `allow_dynamic_symbols = false`.
    ///
    /// # Returns
    /// Fresh [`DllRoutineBuilder`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            calls: Vec::new(),
            dot_cs: Vec::new(),
            fortrans: Vec::new(),
            externals: Vec::new(),
            allow_dynamic_symbols: false,
            force_symbols: false,
        }
    }

    /// Appends a `.Call` entrypoint to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.Call` routine name (NUL bytes stripped).
    /// * `fun` - Zero-copy [`RookHandleKernelFn`] entrypoint.
    /// * `num_args` - Expected positional argument count (`-1` for variadic).
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_call(mut self, name: &str, fun: RookHandleKernelFn, num_args: i32) -> Self {
        self.calls.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Appends a `.C` void pointer routine to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.C` routine name.
    /// * `fun` - Raw function pointer.
    /// * `num_args` - Expected pointer argument count.
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_c(mut self, name: &str, fun: *const c_void, num_args: i32) -> Self {
        self.dot_cs.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Appends a `.Fortran` void pointer subroutine to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.Fortran` routine name.
    /// * `fun` - Raw subroutine pointer.
    /// * `num_args` - Expected pointer argument count.
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_fortran(mut self, name: &str, fun: *const c_void, num_args: i32) -> Self {
        self.fortrans.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Appends a `.External` variadic entrypoint to the builder.
    ///
    /// # Arguments
    /// * `name` - Exported `.External` routine name.
    /// * `fun` - Zero-copy [`RookHandleKernelFn`] entrypoint.
    /// * `num_args` - Expected argument count (`-1` for variadic).
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub fn add_external(mut self, name: &str, fun: RookHandleKernelFn, num_args: i32) -> Self {
        self.externals.push((sanitize_cstr(name), fun, num_args));
        self
    }

    /// Sets `allow_dynamic_symbols` (`R_useDynamicSymbols`) and `force_symbols` (`R_forceSymbols`).
    ///
    /// # Arguments
    /// * `allow_dynamic` - Whether `dlsym` fallback remains enabled.
    /// * `force` - Whether string names are rejected in favor of `NativeSymbolInfo`.
    ///
    /// # Returns
    /// Updated [`DllRoutineBuilder`].
    #[must_use]
    pub const fn with_symbol_policy(mut self, allow_dynamic: bool, force: bool) -> Self {
        self.allow_dynamic_symbols = allow_dynamic;
        self.force_symbols = force;
        self
    }

    /// Applies all configured routine tables and symbol policies onto `dll`.
    ///
    /// # Arguments
    /// * `dll` - Mutable [`RookDllRegistrar`] pointer passed to `Rook_init_<pkg>`.
    ///
    /// # Returns
    /// `Ok(())` on registration success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `dll` is null.
    ///
    /// # Safety
    /// If `dll` is non-null, it must point to a valid mutable [`RookDllRegistrar`].
    pub unsafe fn apply(&self, dll: *mut RookDllRegistrar) -> RookResult<()> {
        let c_tbl = build_c_defs(&self.dot_cs);
        let call_tbl = build_call_defs(&self.calls);
        let fort_tbl = build_c_defs(&self.fortrans);
        let ext_tbl = build_call_defs(&self.externals);
        // SAFETY: Tables are sentinel-terminated with `{ null(), None/null(), 0 }`, and `dll` validity is upheld by caller.
        let st = unsafe {
            rook_ffi_register_routines(
                dll,
                c_tbl.as_ptr(),
                call_tbl.as_ptr(),
                fort_tbl.as_ptr(),
                ext_tbl.as_ptr(),
            )
        };
        check_ffi_status(st, "rook_ffi_register_routines")?;
        // SAFETY: `dll` was verified non-null by `rook_ffi_register_routines`.
        unsafe {
            let _ = rook_ffi_use_dynamic_symbols(dll, self.allow_dynamic_symbols);
            let _ = rook_ffi_force_symbols(dll, self.force_symbols);
        }
        Ok(())
    }
}

/// Converts `raw` into a NUL-sanitized [`CString`].
///
/// # Arguments
/// * `raw` - Raw routine name.
///
/// # Returns
/// Sanitized [`CString`].
fn sanitize_cstr(raw: &str) -> CString {
    CString::new(raw.replace('\0', "")).unwrap_or_default()
}

/// Materializes a `{ NULL, NULL, 0 }`-terminated [`RookCallMethodDef`] vector.
///
/// # Arguments
/// * `items` - Slice of `(c_name, fn_ptr, num_args)` tuples.
///
/// # Returns
/// Sentinel-terminated vector.
fn build_call_defs(items: &[(CString, RookHandleKernelFn, i32)]) -> Vec<RookCallMethodDef> {
    let mut out = Vec::with_capacity(items.len().saturating_add(1));
    for &(ref cs, fun, num_args) in items {
        out.push(RookCallMethodDef {
            name: cs.as_ptr(),
            fun: Some(fun),
            num_args,
        });
    }
    out.push(RookCallMethodDef {
        name: core::ptr::null(),
        fun: None,
        num_args: 0,
    });
    out
}

/// Materializes a `{ NULL, NULL, 0 }`-terminated [`RookCMethodDef`] vector.
///
/// # Arguments
/// * `items` - Slice of `(c_name, fn_ptr, num_args)` tuples.
///
/// # Returns
/// Sentinel-terminated vector.
fn build_c_defs(items: &[(CString, *const c_void, i32)]) -> Vec<RookCMethodDef> {
    let mut out = Vec::with_capacity(items.len().saturating_add(1));
    for &(ref cs, fun, num_args) in items {
        out.push(RookCMethodDef {
            name: cs.as_ptr(),
            fun,
            num_args,
        });
    }
    out.push(RookCMethodDef {
        name: core::ptr::null(),
        fun: core::ptr::null(),
        num_args: 0,
    });
    out
}
