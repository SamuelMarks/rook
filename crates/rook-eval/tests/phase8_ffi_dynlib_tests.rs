// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% function, line, region, and branch coverage integration tests for Phase 8:
//! Zero-copy `VmFfiSession`, COW in-place vs shared vector mutation, object-graph FFI,
//! deterministic `ExternalPtr` C finalizers, and `dyn.load` / `.Call` / `.C` / `.Fortran` / `.External`.
#![allow(
    clippy::too_many_lines,
    clippy::needless_raw_string_hashes,
    clippy::transmutes_expressible_as_ptr_casts
)]

use core::ffi::{c_char, c_void};
use rook_core::{FileId, NA_REAL_BITS};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::ffi_eval::{
    EXTPTR_ATTR_KEY, VmFfiSession, eval_flow_to_rook_error, extract_extptr_id, make_extptr_rval,
    raw_mut_storage_ptr,
};
use rook_eval::value::{AtomicStorage, CompactSeqMode, EvalFlow, RAttrs, RVal, VecBox};
use rook_rt::{
    CompactSeqDesc, FfiSessionPort, ForeignCallable, InMemoryDynLibAdapter, ROOK_FFI_LGL_FALSE,
    ROOK_FFI_LGL_NA, ROOK_FFI_LGL_TRUE, RookCMethodDef, RookCallMethodDef, RookContext,
    RookDllRegistrar, RookFfiComplex, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View, RookHandle,
    RookHandleKernelFn, RookPinScope, VirtualDynLibImage, WasmUnsupportedDynLibAdapter,
    rook_ffi_call_closure, rook_ffi_clear_error, rook_ffi_clone_value, rook_ffi_compat_lgl_i32_ptr,
    rook_ffi_cow_refcount, rook_ffi_env_get, rook_ffi_env_set, rook_ffi_extptr_addr,
    rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag, rook_ffi_force_symbols,
    rook_ffi_get_attr, rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names,
    rook_ffi_global_env, rook_ffi_handle_len, rook_ffi_handle_type, rook_ffi_is_no_na_dbl,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_extptr, rook_ffi_new_chr,
    rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl, rook_ffi_new_list,
    rook_ffi_new_raw, rook_ffi_raise_error, rook_ffi_register_routines, rook_ffi_ro_cplx_ptr,
    rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr,
    rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr,
    rook_ffi_s4_get_slot, rook_ffi_s4_set_slot, rook_ffi_scalar_dbl, rook_ffi_scalar_int,
    rook_ffi_scalar_lgl, rook_ffi_scalar_str, rook_ffi_scope_pop, rook_ffi_scope_push,
    rook_ffi_set_attr, rook_ffi_set_class, rook_ffi_set_dim, rook_ffi_set_lgl_elem,
    rook_ffi_set_names, rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
    rook_ffi_use_dynamic_symbols,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Deterministic invocation counter for `ExternalPtr` C finalizers.
static FINALIZER_HITS: AtomicUsize = AtomicUsize::new(0);
/// Deterministic invocation counter for `R_unload_<pkg>` hooks during `dyn.unload`.
static UNLOAD_HOOK_HITS: AtomicUsize = AtomicUsize::new(0);

/// Deterministic C finalizer incrementing [`FINALIZER_HITS`].
///
/// # Arguments
/// * `addr` - Opaque token (`addr.addr()` added to counter).
unsafe extern "C" fn c_test_finalizer(addr: *mut c_void) {
    let _ = FINALIZER_HITS.fetch_add(addr.addr().max(1), Ordering::Relaxed);
}

/// Zero-copy double scaling kernel mutating `arg_ptrs[0]` via `rook_ffi_rw_dbl_ptr`.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptrs` - Argument handles.
///
/// # Returns
/// Returned `double` vector [`RookHandle`].
///
/// # Safety
/// Valid `ctx` and `arg_ptrs` supplied by `.Call`.
unsafe extern "C" fn c_inplace_scale_dbl(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs` are valid.
    unsafe {
        if arg_count == 0 || arg_ptrs.is_null() {
            return RookHandle::NULL;
        }
        let x = *arg_ptrs;
        let _ro_keepalive = rook_ffi_ro_dbl_ptr(ctx, x);
        let len = usize::try_from(rook_ffi_handle_len(ctx.cast_const(), x)).unwrap_or(0);
        let ptr = rook_ffi_rw_dbl_ptr(ctx, x);
        // Second call hits `!dirty_dbl_handles.contains(&h)` false branch!
        let _ptr2 = rook_ffi_rw_dbl_ptr(ctx, x);
        if ptr.is_null() {
            return RookHandle::NULL;
        }
        let inject_na = arg_count >= 2
            && rook_ffi_handle_type(ctx.cast_const(), *arg_ptrs.add(1)) == RookFfiTypeTag::Logical;
        for i in 0..len {
            if inject_na && i == 0 {
                *ptr.add(i) = f64::from_bits(NA_REAL_BITS);
            } else {
                *ptr.add(i) *= 3.0;
            }
        }
        x
    }
}

/// Comprehensive object-graph C23 kernel exercising every `VmFfiSession` branch from R.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptrs` - Argument handles.
///
/// # Returns
/// Selected [`RookHandle`].
///
/// # Safety
/// Valid `ctx` and `arg_ptrs` supplied by `.Call`.
unsafe extern "C" fn c_object_graph_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs` are valid.
    unsafe {
        if arg_count == 0 || arg_ptrs.is_null() {
            return RookHandle::NULL;
        }
        let mode_ptr = rook_ffi_ro_int_ptr(ctx, *arg_ptrs);
        let mode = if mode_ptr.is_null() { 0 } else { *mode_ptr };
        match mode {
            1 => {
                // Read-only & read-write across int, lgl, raw, cplx, compact_seq, compat_lgl_i32_ptr
                let seq_i = *arg_ptrs.add(1);
                let seq_d = *arg_ptrs.add(2);
                let lgl_v = *arg_ptrs.add(3);
                let raw_v = *arg_ptrs.add(4);
                let cplx_v = *arg_ptrs.add(5);
                let _ = rook_ffi_handle_type(ctx.cast_const(), seq_i);
                let _ = rook_ffi_handle_type(ctx.cast_const(), raw_v);
                let _ = rook_ffi_handle_type(ctx.cast_const(), cplx_v);
                let _ = rook_ffi_is_no_na_dbl(ctx.cast_const(), seq_d);
                let _ = rook_ffi_is_no_na_dbl(ctx.cast_const(), seq_i);
                let _ = rook_ffi_ro_int_ptr(ctx, seq_i);
                let _ = rook_ffi_handle_type(ctx.cast_const(), seq_i);
                let _ = rook_ffi_ro_dbl_ptr(ctx, seq_d);
                let _ = rook_ffi_ro_lgl_ptr(ctx, lgl_v);
                let _ = rook_ffi_ro_raw_ptr(ctx, raw_v);
                let _ = rook_ffi_ro_cplx_ptr(ctx, cplx_v);

                let pi = rook_ffi_rw_int_ptr(ctx, seq_i);
                let _pi2 = rook_ffi_rw_int_ptr(ctx, seq_i); // hits `!dirty_dbl_handles.contains(&h)` false!
                let solo_int = rook_ffi_new_int(ctx, 1, core::ptr::null_mut());
                let _ = rook_ffi_rw_int_ptr(ctx, solo_int); // unshared int in `dirty_dbl_handles`!
                *pi = 99;
                let pr = rook_ffi_rw_raw_ptr(ctx, raw_v);
                *pr = 0x7f;
                let pz = rook_ffi_rw_cplx_ptr(ctx, cplx_v);
                (*pz).im = -5.0;

                // Compat logical i32 staged buffer (call twice to hit cache reuse!)
                let pl1 = rook_ffi_compat_lgl_i32_ptr(ctx, lgl_v);
                let pl2 = rook_ffi_compat_lgl_i32_ptr(ctx, lgl_v);
                if pl1 == pl2 && !pl1.is_null() {
                    *pl1 = 0;
                    *pl1.add(1) = i32::MIN;
                }
                let out = rook_ffi_new_list(ctx, 4);
                let _ = rook_ffi_list_set(ctx, out, 0, seq_i);
                let _ = rook_ffi_list_set(ctx, out, 1, lgl_v);
                let _ = rook_ffi_list_set(ctx, out, 2, raw_v);
                let _ = rook_ffi_list_set(ctx, out, 3, cplx_v);
                out
            }
            2 => {
                // Character views, replacements, attributes, list COW, clone_value across all tags
                let shared_list = *arg_ptrs.add(1);
                let sym_call_list = *arg_ptrs.add(2);
                let _ = rook_ffi_cow_refcount(ctx.cast_const(), shared_list);
                let _ = rook_ffi_clone_value(ctx, RookHandle::NULL);
                let _ = rook_ffi_clone_value(ctx, shared_list);
                let e_sym = rook_ffi_list_get(ctx, sym_call_list, 0);
                let e_call = rook_ffi_list_get(ctx, sym_call_list, 1);
                let e_null = rook_ffi_list_get(ctx, sym_call_list, 2);
                let e_seq = rook_ffi_list_get(ctx, sym_call_list, 3);
                let _ = rook_ffi_handle_type(ctx.cast_const(), e_sym);
                let _ = rook_ffi_handle_type(ctx.cast_const(), e_call);
                let _ = rook_ffi_cow_refcount(ctx.cast_const(), e_call);
                let _ = rook_ffi_cow_refcount(ctx.cast_const(), e_sym);
                let _ = rook_ffi_cow_refcount(ctx.cast_const(), e_seq);
                let _ = rook_ffi_clone_value(ctx, e_sym);
                let _ = rook_ffi_clone_value(ctx, e_call);
                let _ = rook_ffi_clone_value(ctx, e_seq);
                let _ = e_null;

                // Mutate shared_list -> triggers COW on list!
                let ch = rook_ffi_new_chr(ctx, 3);
                let _ = rook_ffi_set_str_elem(ctx, ch, 0, b"hello".as_ptr(), 5, false);
                let _ = rook_ffi_set_str_elem(ctx, ch, 0, b"world".as_ptr(), 5, false); // retires "hello"!
                let _ = rook_ffi_set_str_elem(ctx, ch, 1, core::ptr::null(), 0, true);
                let _ = rook_ffi_set_str_elem(ctx, ch, 1, core::ptr::null(), 0, true); // replaces `None` (`retired.is_none()`)!
                let mut v0 = RookFfiUtf8View::default();
                let mut v1 = RookFfiUtf8View::default();
                let mut v2 = RookFfiUtf8View::default();
                let _ = rook_ffi_str_utf8_view(ctx.cast_const(), ch, 0, &raw mut v0);
                let _ = rook_ffi_str_utf8_view(ctx.cast_const(), ch, 1, &raw mut v1);
                let _ = rook_ffi_str_utf8_view(ctx.cast_const(), ch, 2, &raw mut v2);
                let _ = rook_ffi_set_str_elem(ctx, ch, 99, b"oob".as_ptr(), 3, false);
                let _ = rook_ffi_set_str_elem(ctx, shared_list, 0, b"bad".as_ptr(), 3, false);
                let _ = rook_ffi_list_get(ctx, shared_list, 99);
                let _ = rook_ffi_list_get(ctx, ch, 0);
                let _ = rook_ffi_list_set(ctx, shared_list, 99, ch);
                let _ = rook_ffi_list_set(ctx, ch, 0, ch);

                // Attributes: names, dim, class, custom + removal + invalid dim/names/overflow errors
                let mat = rook_ffi_new_dbl(ctx, 4, core::ptr::null_mut());
                let mut big_dp: *mut i32 = core::ptr::null_mut();
                let huge_dim = rook_ffi_new_int(ctx, 8, &raw mut big_dp);
                for k in 0..8 {
                    *big_dp.add(k) = i32::MAX;
                }
                let _ = rook_ffi_set_dim(ctx, mat, huge_dim); // error: dim product overflow!
                let short_nm = rook_ffi_scalar_str(ctx, b"n1".as_ptr(), 2, false);
                let _ = rook_ffi_set_names(ctx, mat, short_nm);
                let _ = rook_ffi_get_names(ctx, mat);
                let _ = rook_ffi_set_names(ctx, mat, RookHandle::NULL);
                let _ = rook_ffi_get_names(ctx, mat);

                let long_nm = rook_ffi_new_chr(ctx, 6);
                let _ = rook_ffi_set_names(ctx, mat, long_nm); // error: > obj_len

                let empty_dim = rook_ffi_new_int(ctx, 0, core::ptr::null_mut());
                let _ = rook_ffi_set_dim(ctx, mat, empty_dim); // error: length 0
                let neg_dim = rook_ffi_scalar_int(ctx, -2);
                let _ = rook_ffi_set_dim(ctx, mat, neg_dim); // error: negative
                let bad_prod = rook_ffi_scalar_int(ctx, 3);
                let _ = rook_ffi_set_dim(ctx, mat, bad_prod); // error: 3 != 4
                let mut dp: *mut i32 = core::ptr::null_mut();
                let ok_dim = rook_ffi_new_int(ctx, 2, &raw mut dp);
                *dp = 2;
                *dp.add(1) = 2;
                let _ = rook_ffi_set_dim(ctx, mat, ok_dim);
                let _ = rook_ffi_get_dim(ctx, mat);
                let _ = rook_ffi_set_dim(ctx, mat, RookHandle::NULL);
                let _ = rook_ffi_get_dim(ctx, mat);

                let empty_cls = rook_ffi_scalar_str(ctx, core::ptr::null(), 0, true);
                let _ = rook_ffi_set_class(ctx, mat, empty_cls);
                let cls = rook_ffi_scalar_str(ctx, b"custom_m".as_ptr(), 8, false);
                let _ = rook_ffi_set_class(ctx, mat, cls);
                let _ = rook_ffi_get_class(ctx, mat);
                let _ = rook_ffi_set_class(ctx, mat, RookHandle::NULL);

                let tag_v = rook_ffi_scalar_int(ctx, 7);
                let _ = rook_ffi_set_attr(ctx, mat, b"meta".as_ptr(), 4, tag_v);
                let _ = rook_ffi_get_attr(ctx, mat, b"meta".as_ptr(), 4);
                let _ = rook_ffi_set_attr(ctx, mat, b"meta".as_ptr(), 4, RookHandle::NULL);
                let _ = rook_ffi_get_attr(ctx, mat, b"meta".as_ptr(), 4);
                rook_ffi_clear_error(ctx);

                let _ = rook_ffi_list_set(ctx, shared_list, 0, ch);
                shared_list
            }
            3 => {
                // Environments (global, local, promise, missing, sealed), closures (success & caught stop()), S4 COW
                let local_env = *arg_ptrs.add(1);
                let sealed_env = *arg_ptrs.add(2);
                let ok_clos = *arg_ptrs.add(3);
                let fail_clos = *arg_ptrs.add(4);
                let null_clos = *arg_ptrs.add(5);
                let shared_s4 = *arg_ptrs.add(6);

                let _ = rook_ffi_global_env(ctx);
                let _ = rook_ffi_new_lgl(ctx, 1);
                let _ = rook_ffi_new_raw(ctx, 1, core::ptr::null_mut());
                let _ = rook_ffi_new_cplx(ctx, 1, core::ptr::null_mut());
                let _ = rook_ffi_handle_type(ctx.cast_const(), local_env);
                let _ = rook_ffi_handle_type(ctx.cast_const(), ok_clos);
                let _ = rook_ffi_handle_type(ctx.cast_const(), shared_s4);
                let _ = rook_ffi_cow_refcount(ctx.cast_const(), ok_clos);
                let _ = rook_ffi_cow_refcount(ctx.cast_const(), shared_s4);
                let _ = rook_ffi_get_attr(ctx, local_env, b"names".as_ptr(), 5);

                let mut out_h = RookHandle::NULL;
                let _ =
                    rook_ffi_env_get(ctx, local_env, b"prom_x".as_ptr(), 6, false, &raw mut out_h);
                let _ = rook_ffi_env_get(
                    ctx,
                    local_env,
                    b"prom_err".as_ptr(),
                    8,
                    false,
                    &raw mut out_h,
                );
                let _ =
                    rook_ffi_env_get(ctx, local_env, b"null_x".as_ptr(), 6, false, &raw mut out_h);
                let _ =
                    rook_ffi_env_get(ctx, local_env, b"miss_x".as_ptr(), 6, false, &raw mut out_h);
                let _ =
                    rook_ffi_env_get(ctx, local_env, b"absent".as_ptr(), 6, false, &raw mut out_h);
                let _ =
                    rook_ffi_env_get(ctx, local_env, b"absent".as_ptr(), 6, true, &raw mut out_h);
                let _ = rook_ffi_env_get(ctx, local_env, b"pi".as_ptr(), 2, true, &raw mut out_h);
                let _ = rook_ffi_env_set(ctx, sealed_env, b"locked".as_ptr(), 6, out_h);

                // Closure callbacks: caught error (zero longjmp!), null return, normal return
                let mut ret_h = RookHandle::NULL;
                let st_err =
                    rook_ffi_call_closure(ctx, fail_clos, 0, core::ptr::null(), &raw mut ret_h);
                if st_err == RookFfiStatus::EvalError {
                    rook_ffi_clear_error(ctx);
                }
                let _ = rook_ffi_call_closure(ctx, null_clos, 0, core::ptr::null(), &raw mut ret_h);
                let arg10 = rook_ffi_scalar_dbl(ctx, 10.0);
                let _ = rook_ffi_call_closure(ctx, ok_clos, 1, &raw const arg10, &raw mut ret_h);

                // S4 get/set (valid, null slot, missing slot, COW on shared_s4)
                let mut s4_slot = RookHandle::NULL;
                let _ =
                    rook_ffi_s4_get_slot(ctx, shared_s4, b"missing".as_ptr(), 7, &raw mut s4_slot);
                let _ = rook_ffi_s4_set_slot(ctx, shared_s4, b"missing".as_ptr(), 7, ret_h);
                rook_ffi_clear_error(ctx);
                let _ = rook_ffi_s4_set_slot(ctx, shared_s4, b"val".as_ptr(), 3, RookHandle::NULL);
                let _ = rook_ffi_s4_get_slot(ctx, shared_s4, b"val".as_ptr(), 3, &raw mut s4_slot);
                let _ = rook_ffi_s4_set_slot(ctx, shared_s4, b"val".as_ptr(), 3, ret_h);
                let _ = rook_ffi_clone_value(ctx, shared_s4);
                let _ = rook_ffi_clone_value(ctx, ok_clos);
                shared_s4
            }
            4 => {
                // Ephemeral vs escaped vs env-bound vs attr-bound `ExternalPtr` deterministic finalizers
                let sc = rook_ffi_scope_push(ctx);
                let _popped_dirty_dbl = rook_ffi_new_dbl(ctx, 2, core::ptr::null_mut());
                let shared_dirty_dbl = rook_ffi_new_dbl(ctx, 1, core::ptr::null_mut());
                let holder_list = rook_ffi_new_list(ctx, 1);
                let _ = rook_ffi_list_set(ctx, holder_list, 0, shared_dirty_dbl);
                let _ephemeral = rook_ffi_make_extptr(
                    ctx,
                    core::ptr::with_exposed_provenance_mut(10),
                    RookHandle::NULL,
                    RookHandle::NULL,
                    Some(c_test_finalizer),
                );
                let env_kept = rook_ffi_make_extptr(
                    ctx,
                    core::ptr::with_exposed_provenance_mut(5),
                    RookHandle::NULL,
                    RookHandle::NULL,
                    Some(c_test_finalizer),
                );
                let genv = rook_ffi_global_env(ctx);
                let _ = rook_ffi_env_set(ctx, genv, b"env_ep".as_ptr(), 6, env_kept);
                let attr_kept = rook_ffi_make_extptr(
                    ctx,
                    core::ptr::with_exposed_provenance_mut(7),
                    RookHandle::NULL,
                    RookHandle::NULL,
                    Some(c_test_finalizer),
                );
                let escaped = rook_ffi_make_extptr(
                    ctx,
                    core::ptr::with_exposed_provenance_mut(100),
                    RookHandle::NULL,
                    RookHandle::NULL,
                    Some(c_test_finalizer),
                );
                let _ = rook_ffi_set_attr(ctx, escaped, b"sub_ep".as_ptr(), 6, attr_kept);
                let _ = rook_ffi_set_attr(ctx, holder_list, b"ep".as_ptr(), 2, escaped);
                let clearable = rook_ffi_make_extptr(
                    ctx,
                    core::ptr::with_exposed_provenance_mut(3),
                    RookHandle::NULL,
                    RookHandle::NULL,
                    Some(c_test_finalizer),
                );
                let _ = rook_ffi_extptr_addr(ctx, clearable);
                let _ = rook_ffi_extptr_clear(ctx, clearable);
                // Second clear verifies idempotent finalizer (no double-finalize)!
                let _ = rook_ffi_extptr_clear(ctx, clearable);
                // Calling raw vector ops on extptr must reject cleanly!
                let _ = rook_ffi_ro_raw_ptr(ctx, escaped);
                let _ = rook_ffi_rw_raw_ptr(ctx, escaped);
                rook_ffi_clear_error(ctx);
                let out = rook_ffi_scope_pop(ctx, sc, escaped);
                let _ = rook_ffi_handle_type(ctx.cast_const(), out);
                let _ = rook_ffi_extptr_addr(ctx, out);
                let _ = rook_ffi_extptr_tag(ctx, out);
                let _ = rook_ffi_extptr_prot(ctx, out);
                out
            }
            6 => RookHandle::NULL,
            7 => {
                rook_ffi_raise_error(ctx, b"kfail".as_ptr(), 5);
                RookHandle::NULL
            }
            _ => {
                // Logical set_lgl_elem on non-logical & out-of-bounds
                let d = rook_ffi_scalar_dbl(ctx, 1.0);
                let l = rook_ffi_scalar_lgl(ctx, ROOK_FFI_LGL_FALSE);
                let _ = rook_ffi_set_lgl_elem(ctx, d, 0, ROOK_FFI_LGL_TRUE);
                let _ = rook_ffi_set_lgl_elem(ctx, l, 5, ROOK_FFI_LGL_NA);
                rook_ffi_clear_error(ctx);
                l
            }
        }
    }
}

/// Sample `.C` routine mutating double, int, logical, raw, complex, and character pointer args.
///
/// # Arguments
/// * `dbl_p` - `double*`.
/// * `int_p` - `int32_t*`.
/// * `lgl_p` - `int32_t*`.
/// * `raw_p` - `uint8_t*`.
/// * `cplx_p` - `RookFfiComplex*`.
/// * `chr_p` - `const char**`.
///
/// # Safety
/// Staged pointers supplied by `eval_dot_c_or_fortran`.
unsafe extern "C" fn sample_dot_c_all(
    dbl_p: *mut f64,
    int_p: *mut i32,
    lgl_p: *mut i32,
    raw_p: *mut u8,
    cplx_p: *mut RookFfiComplex,
    chr_p: *mut *const c_char,
) {
    // SAFETY: Each staged buffer has at least 1 element.
    unsafe {
        *dbl_p += 10.0;
        *int_p = (*int_p).saturating_mul(2);
        *lgl_p = 1;
        *raw_p ^= 0xff;
        (*cplx_p).re += 1.0;
        *chr_p = c"updated_from_c".as_ptr();
    }
}

/// Sample `.Fortran` subroutine `daxpy_step_(x, n)` scaling `x[0..*n]` by `2.0`.
///
/// # Arguments
/// * `x` - `double*` array.
/// * `n` - `const int32_t*` length.
///
/// # Safety
/// Staged pointers supplied by `.Fortran`.
unsafe extern "C" fn sample_fortran_daxpy_step(x: *mut f64, n: *const i32) {
    // SAFETY: `n` points to 1 `i32` and `x` has `*n` elements.
    unsafe {
        let len = usize::try_from(*n).unwrap_or(0);
        for i in 0..len {
            *x.add(i) *= 2.0;
        }
    }
}

/// Virtual DLL init hook `Rook_init_virt_ext` registering `.C`, `.Call`, `.Fortran`, and `.External`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`].
///
/// # Safety
/// Valid `RookDllRegistrar` passed by `dyn.load`.
unsafe extern "C" fn virt_ext_init(dll: *mut RookDllRegistrar) {
    // SAFETY: Function pointers transmuted to `*const c_void` for `RookCMethodDef`.
    let (c_all_ptr, fort_ptr) = unsafe {
        (
            core::mem::transmute::<
                unsafe extern "C" fn(
                    *mut f64,
                    *mut i32,
                    *mut i32,
                    *mut u8,
                    *mut RookFfiComplex,
                    *mut *const c_char,
                ),
                *const c_void,
            >(sample_dot_c_all),
            core::mem::transmute::<unsafe extern "C" fn(*mut f64, *const i32), *const c_void>(
                sample_fortran_daxpy_step,
            ),
        )
    };
    let c_tbl = [
        RookCMethodDef {
            name: c"c_all".as_ptr(),
            fun: c_all_ptr,
            num_args: 6,
        },
        RookCMethodDef {
            name: c"c_var".as_ptr(),
            fun: fort_ptr,
            num_args: -1,
        },
        RookCMethodDef {
            name: core::ptr::null(),
            fun: core::ptr::null(),
            num_args: 0,
        },
    ];
    let call_tbl = [
        RookCallMethodDef {
            name: c"inplace_scale".as_ptr(),
            fun: Some(c_inplace_scale_dbl),
            num_args: -1,
        },
        RookCallMethodDef {
            name: c"fixed2".as_ptr(),
            fun: Some(c_inplace_scale_dbl),
            num_args: 2,
        },
        RookCallMethodDef {
            name: core::ptr::null(),
            fun: None,
            num_args: 0,
        },
    ];
    let fort_tbl = [
        RookCMethodDef {
            name: c"daxpy_step_".as_ptr(),
            fun: fort_ptr,
            num_args: 2,
        },
        RookCMethodDef {
            name: core::ptr::null(),
            fun: core::ptr::null(),
            num_args: 0,
        },
    ];
    let ext_tbl = [
        RookCallMethodDef {
            name: c"obj_graph".as_ptr(),
            fun: Some(c_object_graph_kernel),
            num_args: -1,
        },
        RookCallMethodDef {
            name: core::ptr::null(),
            fun: None,
            num_args: 0,
        },
    ];
    // SAFETY: Sentinel-terminated static arrays on stack.
    unsafe {
        let _ = rook_ffi_register_routines(
            dll,
            c_tbl.as_ptr(),
            call_tbl.as_ptr(),
            fort_tbl.as_ptr(),
            ext_tbl.as_ptr(),
        );
    }
}

/// Virtual DLL init hook enabling `force_symbols = true` and `dynamic_symbols = false`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`].
///
/// # Safety
/// Valid `RookDllRegistrar`.
unsafe extern "C" fn strict_dll_init(dll: *mut RookDllRegistrar) {
    // SAFETY: Function pointer transmuted for `.C` registration.
    let fort_ptr = unsafe {
        core::mem::transmute::<unsafe extern "C" fn(*mut f64, *const i32), *const c_void>(
            sample_fortran_daxpy_step,
        )
    };
    let c_tbl = [
        RookCMethodDef {
            name: c"strict_c".as_ptr(),
            fun: fort_ptr,
            num_args: 2,
        },
        RookCMethodDef {
            name: core::ptr::null(),
            fun: core::ptr::null(),
            num_args: 0,
        },
    ];
    let call_tbl = [
        RookCallMethodDef {
            name: c"strict_scale".as_ptr(),
            fun: Some(c_inplace_scale_dbl),
            num_args: 1,
        },
        RookCallMethodDef {
            name: core::ptr::null(),
            fun: None,
            num_args: 0,
        },
    ];
    // SAFETY: Sentinel-terminated table.
    unsafe {
        let _ = rook_ffi_register_routines(
            dll,
            c_tbl.as_ptr(),
            call_tbl.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
        );
        let _ = rook_ffi_use_dynamic_symbols(dll, false);
        let _ = rook_ffi_force_symbols(dll, true);
    }
}

/// Virtual DLL init hook enabling BOTH `dynamic_symbols = true` AND `force_symbols = true`.
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`].
///
/// # Safety
/// Valid `RookDllRegistrar`.
unsafe extern "C" fn force_dyn_dll_init(dll: *mut RookDllRegistrar) {
    // SAFETY: `dll` is valid.
    unsafe {
        let _ = rook_ffi_use_dynamic_symbols(dll, true);
        let _ = rook_ffi_force_symbols(dll, true);
    }
}

/// Virtual DLL unload hook incrementing [`UNLOAD_HOOK_HITS`].
///
/// # Arguments
/// * `_dll` - Unused registrar pointer.
unsafe extern "C" fn virt_ext_unload(_dll: *mut RookDllRegistrar) {
    let _ = UNLOAD_HOOK_HITS.fetch_add(1, Ordering::Relaxed);
}

/// Verifies zero-copy COW invariants (`0` copies on single-owner vs `1` copy on shared), full
/// object-graph FFI, and deterministic `ExternalPtr` finalizers.
#[test]
fn zero_copy_cow_object_graph_and_extptr_finalizers_cover_all_branches() -> RookResult<()> {
    FINALIZER_HITS.store(0, Ordering::Relaxed);
    let mut s = RSession::with_in_memory_io(Vec::new());
    s.register_foreign_callable(ForeignCallable::new_handle(
        "inplace_scale",
        None,
        c_inplace_scale_dbl,
    ));
    s.register_foreign_callable(ForeignCallable::new_handle(
        "obj_graph",
        None,
        c_object_graph_kernel,
    ));

    // 1. Single-owner temporary `c(2.0, 4.0)` mutates in-place with ZERO COW copies!
    // 2. Shared `shared_x` triggers 1 COW copy and leaves `shared_x` intact!
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        c0 <- .rook_cow_copies()
        res_unique <- .Call("inplace_scale", c(2.0, 4.0))
        c1 <- .rook_cow_copies()
        stopifnot(c1 == c0, identical(res_unique, c(6.0, 12.0)))

        shared_x <- c(5.0, 10.0)
        res_shared <- .Call("inplace_scale", shared_x)
        c2 <- .rook_cow_copies()
        stopifnot(c2 == c1 + 1L, identical(shared_x, c(5.0, 10.0)), identical(res_shared, c(15.0, 30.0)))

        res_na <- .Call("inplace_scale", c(1.0, 2.0), TRUE)
        stopifnot(is.na(res_na[1L]), res_na[2L] == 6.0)
        "#,
    )?;

    // Mode 1..5 object-graph checks
    let _ = s.eval_source(
        FileId::MIN,
        r#"
        m1 <- .RookCall("obj_graph", 1L, 1L:3L, as.numeric(1L:3L), c(TRUE, FALSE), as.raw(c(1L, 2L)), complex(real = 2.0, imaginary = 3.0))
        stopifnot(m1[[1L]][1L] == 99L, m1[[2L]][1L] == FALSE, is.na(m1[[2L]][2L]), Im(m1[[4L]][1L]) == -5.0)

        sh_lst <- list("orig", 2L)
        meta_lst <- list(quote(sym_a), quote(1L + 2L), NULL, 1L:4L)
        m2 <- .Call("obj_graph", 2L, sh_lst, meta_lst)
        stopifnot(sh_lst[[1L]] == "orig", m2[[1L]][1L] == "world", is.na(m2[[1L]][2L]))

        setClass("FfiNode", slots = c(val = "ANY"))
        node <- new("FfiNode", val = 4.0)
        mk_env <- function(miss_x) {
            null_x <- NULL
            delayedAssign("prom_x", 42L)
            delayedAssign("prom_err", stop("pfail"))
            environment()
        }
        le <- mk_env()
        ok_fn <- function(v) v + 5.0
        bad_fn <- function() stop("inner error caught without longjmp")
        null_fn <- function() NULL
        m3 <- .Call("obj_graph", 3L, le, asNamespace("stats"), ok_fn, bad_fn, null_fn, node)
        stopifnot(node@val == 4.0, m3@val == 15.0)

        ext <- .Call("obj_graph", 4L)
        print(ext)
        m5 <- .Call("obj_graph", 5L, NULL)
        m6 <- .Call("obj_graph", 6L)
        stopifnot(m5 == FALSE, is.null(m6))
        "#,
    )?;
    let printed = s.take_stdout();
    ensure(
        printed.contains("<pointer: 0x64>"),
        "print.externalptr formatted pointer hex",
    )?;
    // Explicit `clearable` (`3`) + ephemeral (`10`) = `13` finalized on `rook_ffi_scope_pop`,
    // while `env_kept` (`5`), `attr_kept` (`7`), and `escaped` (`100`) remain live!
    ensure(
        FINALIZER_HITS.load(Ordering::Relaxed) == 13,
        "cleared and ephemeral extptrs finalized deterministically while env/attr/escaped handles remained live",
    )?;
    drop(s);
    ensure(
        FINALIZER_HITS.load(Ordering::Relaxed) == 125,
        "env, attr, and escaped extptrs finalized deterministically on RSession shutdown",
    )?;

    // Direct helper edge branches (`eval_flow_to_rook_error`, `extract_extptr_id` malformed attr, `FfiExtPtrState` Debug)
    ensure(
        eval_flow_to_rook_error(EvalFlow::Break)
            .to_string()
            .contains("non-local"),
        "non-local flow across FFI rejected",
    )?;
    let mut bad_custom = BTreeMap::new();
    bad_custom.insert(EXTPTR_ATTR_KEY.to_owned(), RVal::Null);
    let fake1 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Raw(vec![]),
        RAttrs {
            custom: bad_custom,
            ..RAttrs::default()
        },
    )));
    let mut bad_custom2 = BTreeMap::new();
    bad_custom2.insert(EXTPTR_ATTR_KEY.to_owned(), RVal::scalar_str("bad"));
    let fake2 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Raw(vec![]),
        RAttrs {
            custom: bad_custom2,
            ..RAttrs::default()
        },
    )));
    let mut bad_custom3 = BTreeMap::new();
    bad_custom3.insert(
        EXTPTR_ATTR_KEY.to_owned(),
        RVal::int_vec(vec![rook_core::RInteger::NA]),
    );
    let fake3 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Raw(vec![]),
        RAttrs {
            custom: bad_custom3,
            ..RAttrs::default()
        },
    )));
    let mut bad_custom4 = BTreeMap::new();
    bad_custom4.insert(EXTPTR_ATTR_KEY.to_owned(), RVal::int_vec(vec![]));
    let fake4 = RVal::Atomic(Rc::new(VecBox::new(
        AtomicStorage::Raw(vec![]),
        RAttrs {
            custom: bad_custom4,
            ..RAttrs::default()
        },
    )));
    ensure(
        extract_extptr_id(&fake1).is_none()
            && extract_extptr_id(&fake2).is_none()
            && extract_extptr_id(&fake3).is_none()
            && extract_extptr_id(&fake4).is_none(),
        "malformed extptr id attributes ignored",
    )?;
    let mut lgl_st = AtomicStorage::Logical(vec![rook_core::RLogical::True]);
    let mut chr_st = AtomicStorage::Character(vec![Some("a".to_owned())]);
    ensure(
        !raw_mut_storage_ptr(&mut lgl_st).is_null() && !raw_mut_storage_ptr(&mut chr_st).is_null(),
        "raw_mut_storage_ptr covers Logical and Character",
    )?;

    let mut vm_tmp = rook_eval::RSession::with_in_memory_io(Vec::new());
    vm_tmp.vm.ffi_extptrs.remove_and_finalize(9999);
    let (eid, erval) = vm_tmp.vm.ffi_extptrs.alloc_extptr(
        0x20,
        RVal::scalar_int(rook_core::RInteger::ONE),
        RVal::scalar_int(rook_core::RInteger::ONE),
        None,
    );
    ensure(
        format!("{:?}", vm_tmp.vm.ffi_extptrs).contains("FfiExtPtrState"),
        "FfiExtPtrTable Debug",
    )?;
    // Test `VmFfiSession` direct stale-handle (`?`) and type-mismatch branches across every `FfiSessionPort` method
    let mut sess = VmFfiSession::new(&mut vm_tmp.vm);
    let h_null = sess.arena.insert(RVal::Null);
    let h_dbl = sess.arena.insert(RVal::scalar_dbl(rook_core::RDouble::ONE));
    let seq_desc = CompactSeqDesc::colon(1, 3)?;
    let h_dbl_seq = sess.arena.insert(RVal::CompactSeq(
        seq_desc,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    ));
    let s4_holder = RVal::S4(Rc::new(rook_eval::value::S4Box {
        class_name: "C".to_owned(),
        slots: BTreeMap::from([("ep".to_owned(), erval.clone())]),
    }));
    let _h_s4 = sess.arena.insert(s4_holder.clone());
    let over_seq = CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?;
    let h_over_seq = sess.arena.insert(RVal::CompactSeq(
        over_seq,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    ));
    let h_bad_env = sess.arena.insert(RVal::Env(999_999));
    let h_dangling_ext = sess.arena.insert(make_extptr_rval(9999));
    let h_ext = sess.arena.insert(erval.clone());
    let h_env = sess.global_env();
    let sc_ok = sess.scope_push();
    let _ = sess.scope_pop(sc_ok, RookHandle::NULL)?;
    ensure(
        sess.ro_int_ptr(h_over_seq).is_err()
            && sess.env_set(h_env, "a", bad_handle()).is_err()
            && sess.env_set(h_bad_env, "a", RookHandle::NULL).is_err()
            && sess.extptr_clear(h_dangling_ext).is_ok()
            && sess.handle_is_valid(h_dbl)
            && sess.handle_type(h_null)? == RookFfiTypeTag::Null
            && sess.handle_type(h_dbl_seq)? == RookFfiTypeTag::Double
            && sess.handle_type(RookHandle::NULL).is_err()
            && sess.handle_len(RookHandle::NULL).is_err()
            && sess.cow_refcount(RookHandle::NULL).is_err()
            && sess.is_no_na_dbl(RookHandle::NULL).is_err()
            && sess
                .scope_pop(RookPinScope::INVALID, RookHandle::NULL)
                .is_err()
            && sess.clone_value(h_null).is_ok()
            && sess.clone_value(bad_handle()).is_err()
            && sess.ro_dbl_ptr(RookHandle::NULL).is_err()
            && sess.ro_dbl_ptr(h_null).is_err()
            && sess.ro_int_ptr(RookHandle::NULL).is_err()
            && sess.ro_int_ptr(h_null).is_err()
            && sess.ro_lgl_ptr(RookHandle::NULL).is_err()
            && sess.ro_lgl_ptr(h_null).is_err()
            && sess.ro_raw_ptr(RookHandle::NULL).is_err()
            && sess.ro_raw_ptr(h_null).is_err()
            && sess.ro_raw_ptr(h_dbl).is_err()
            && sess.ro_cplx_ptr(RookHandle::NULL).is_err()
            && sess.ro_cplx_ptr(h_null).is_err()
            && sess.rw_dbl_ptr(RookHandle::NULL).is_err()
            && sess.rw_dbl_ptr(h_null).is_err()
            && sess.rw_int_ptr(RookHandle::NULL).is_err()
            && sess.rw_int_ptr(h_null).is_err()
            && sess.rw_int_ptr(h_dbl).is_err()
            && sess.rw_raw_ptr(RookHandle::NULL).is_err()
            && sess.rw_raw_ptr(h_null).is_err()
            && sess.rw_raw_ptr(h_dbl).is_err()
            && sess.rw_cplx_ptr(RookHandle::NULL).is_err()
            && sess.rw_cplx_ptr(h_null).is_err()
            && sess.rw_cplx_ptr(h_dbl).is_err()
            && sess.compat_lgl_i32_ptr(RookHandle::NULL).is_err()
            && sess.compat_lgl_i32_ptr(h_null).is_err()
            && sess.compat_lgl_i32_ptr(h_dbl).is_err()
            && sess
                .set_lgl_elem(RookHandle::NULL, 0, rook_core::RLogical::True)
                .is_err()
            && sess.str_utf8_view(RookHandle::NULL, 0).is_err()
            && sess.str_utf8_view(h_null, 0).is_err()
            && sess.str_utf8_view(h_dbl, 0).is_err()
            && sess.set_str_elem(RookHandle::NULL, 0, None).is_err()
            && sess.set_str_elem(h_dbl, 0, None).is_err()
            && sess.list_get(RookHandle::NULL, 0).is_err()
            && sess
                .list_set(RookHandle::NULL, 0, RookHandle::NULL)
                .is_err()
            && sess.list_set(h_dbl, 0, bad_handle()).is_err()
            && sess.get_attr(RookHandle::NULL, "a").is_err()
            && sess
                .set_attr(RookHandle::NULL, "a", RookHandle::NULL)
                .is_err()
            && sess.set_attr(h_dbl, "a", bad_handle()).is_err()
            && sess.set_attr(h_null, "a", h_dbl).is_err()
            && sess.set_attr(h_dbl, "names", h_env).is_err()
            && sess.set_attr(h_dbl, "dim", h_env).is_err()
            && sess.set_attr(h_dbl, "class", h_env).is_err()
            && sess.env_get(RookHandle::NULL, "a", false).is_err()
            && sess.env_get(h_null, "a", false).is_err()
            && sess
                .env_set(RookHandle::NULL, "a", RookHandle::NULL)
                .is_err()
            && sess.env_set(h_null, "a", RookHandle::NULL).is_err()
            && sess.env_set(h_dbl, "a", bad_handle()).is_err()
            && sess.call_closure(RookHandle::NULL, &[]).is_err()
            && sess.call_closure(h_dbl, &[bad_handle()]).is_err()
            && sess.call_closure(h_null, &[]).is_err()
            && sess.s4_get_slot(RookHandle::NULL, "a").is_err()
            && sess.s4_get_slot(h_null, "a").is_err()
            && sess
                .s4_set_slot(RookHandle::NULL, "a", RookHandle::NULL)
                .is_err()
            && sess.s4_set_slot(h_null, "a", RookHandle::NULL).is_err()
            && sess.s4_set_slot(h_dbl, "a", bad_handle()).is_err()
            && sess
                .make_extptr(core::ptr::null_mut(), bad_handle(), RookHandle::NULL, None)
                .is_err()
            && sess
                .make_extptr(core::ptr::null_mut(), RookHandle::NULL, bad_handle(), None)
                .is_err()
            && sess.extptr_tag(h_ext).is_ok()
            && sess.extptr_prot(h_ext).is_ok()
            && sess.extptr_tag(RookHandle::NULL).is_err()
            && sess.extptr_tag(h_null).is_err()
            && sess.extptr_prot(RookHandle::NULL).is_err()
            && sess.extptr_prot(h_null).is_err()
            && sess.extptr_addr(RookHandle::NULL).is_err()
            && sess.extptr_addr(h_null).is_err()
            && sess.extptr_clear(RookHandle::NULL).is_err()
            && sess.extptr_clear(h_null).is_err(),
        "direct VmFfiSession guards",
    )?;
    sess.finalize_dropped_extptrs(&[erval], Some(&s4_holder));
    drop(sess);
    vm_tmp.vm.ffi_extptrs.remove_and_finalize(eid);
    Ok(())
}

/// Helper returning an unregistered [`RookHandle`].
///
/// # Returns
/// Stale/unregistered [`RookHandle`].
const fn bad_handle() -> RookHandle {
    RookHandle {
        slot: 999,
        generation: 99,
    }
}

/// Exercises `dyn.load`, `dyn.unload`, `is.loaded`, `getLoadedDLLs`, `getDLLRegisteredRoutines`,
/// `print.DLLInfo`, `.Call`, `.External`, `.C`, `.Fortran`, and WASM `E0908` errors.
#[test]
fn dyn_load_registered_routines_dot_c_and_fortran_cover_all_branches() -> RookResult<()> {
    UNLOAD_HOOK_HITS.store(0, Ordering::Relaxed);
    // SAFETY: Function pointers transmuted to `*const c_void` to extract code addresses.
    let (init_addr, unload_addr, scale_addr, fort_addr, strict_init_addr, force_dyn_addr) = unsafe {
        (
            core::mem::transmute::<unsafe extern "C" fn(*mut RookDllRegistrar), *const c_void>(
                virt_ext_init,
            )
            .addr(),
            core::mem::transmute::<unsafe extern "C" fn(*mut RookDllRegistrar), *const c_void>(
                virt_ext_unload,
            )
            .addr(),
            core::mem::transmute::<RookHandleKernelFn, *const c_void>(c_inplace_scale_dbl).addr(),
            core::mem::transmute::<unsafe extern "C" fn(*mut f64, *const i32), *const c_void>(
                sample_fortran_daxpy_step,
            )
            .addr(),
            core::mem::transmute::<unsafe extern "C" fn(*mut RookDllRegistrar), *const c_void>(
                strict_dll_init,
            )
            .addr(),
            core::mem::transmute::<unsafe extern "C" fn(*mut RookDllRegistrar), *const c_void>(
                force_dyn_dll_init,
            )
            .addr(),
        )
    };
    let mut adapter = InMemoryDynLibAdapter::new();
    adapter.register_image(
        "/work/virt.ext.so",
        VirtualDynLibImage::new()
            .with_symbol("Rook_init_virt_ext", init_addr)
            .with_symbol("R_unload_virt_ext", unload_addr)
            .with_symbol("dyn_unreg_call", scale_addr)
            .with_symbol("dyn_fort_", fort_addr),
    );
    adapter.register_image(
        "/work/strict_pkg.so",
        VirtualDynLibImage::new().with_symbol("R_init_strict_pkg", strict_init_addr),
    );
    adapter.register_image(
        "/work/force_dyn.so",
        VirtualDynLibImage::new()
            .with_symbol("R_init_force_dyn", force_dyn_addr)
            .with_symbol("dyn_in_forced", scale_addr),
    );

    let mut s = RSession::with_in_memory_io(Vec::new());
    let _ = s.vm.io_host.vfs.create_dir("/work", true, 0o755);
    s.vm.io_host
        .vfs
        .write_file("/work/virt.ext.so", b"placeholder", false)?;
    let _ = s.vm.io_host.vfs.setwd("/work")?;
    s.set_dynlib_port(Box::new(adapter));
    s.register_foreign_callable(ForeignCallable::new_handle(
        "base_registered_fn",
        Some(1),
        c_inplace_scale_dbl,
    ));

    let _ = s.eval_source(
        FileId::MIN,
        r#"
        info1 <- dyn.load("virt.ext.so", TRUE, TRUE, extra = 1L)
        info1 <- dyn.load("virt.ext.so", , )
        info1 <- dyn.load(x = "virt.ext.so", local = FALSE, now = FALSE)
        print(info1)
        info2 <- dyn.load("/work/strict_pkg.so")
        info3 <- dyn.load("/work/force_dyn.so")
        print(info2)
        print.DLLInfo(123L)
        print.DLLInfo(list())
        print.DLLInfo(list(name = character(0)))
        print.DLLInfo(list(name = 1L, path = list(), dynamicLookup = 1L))
        print.DLLInfo(list(name = "m", path = "p", dynamicLookup = list()))

        dlls <- getLoadedDLLs()
        stopifnot(inherits(dlls, "DLLInfoList"), "virt.ext" %in% names(dlls), "base" %in% names(dlls))

        reg1 <- getDLLRegisteredRoutines(info1)
        reg1_pos <- getDLLRegisteredRoutines("virt.ext", FALSE, extra = 1L)
        reg_base <- getDLLRegisteredRoutines("base", addNames = FALSE)
        stopifnot(inherits(reg1, "DLLRegisteredRoutines"), length(reg1$.Call) == 2L)

        # is.loaded across positional, missing, registered, dynamic, strict, Fortran, base, and PACKAGE filters
        stopifnot(
            is.loaded("inplace_scale"),
            is.loaded("inplace_scale", , ),
            is.loaded("c_all", "virt.ext", "C", extra = 1L),
            is.loaded(symbol = "c_all", PACKAGE = "virt.ext", type = "C"),
            is.loaded("strict_scale"),
            is.loaded("dyn_in_forced", PACKAGE = "force_dyn"),
            !is.loaded("missing_in_strict", PACKAGE = "strict_pkg"),
            is.loaded("inplace_scale", PACKAGE = "virt.ext", type = "Call"),
            is.loaded("c_all", type = "C"),
            is.loaded("daxpy_step", type = "Fortran"),
            is.loaded("dyn_fort", type = "Fortran"),
            is.loaded("dyn_unreg_call", PACKAGE = "virt.ext"),
            is.loaded("obj_graph", type = "External"),
            is.loaded("base_registered_fn"),
            is.loaded("base_registered_fn", PACKAGE = "base", type = "Call"),
            !is.loaded("base_registered_fn", type = "C"),
            !is.loaded("unregistered_sym"),
            !is.loaded("nonexistent_sym", PACKAGE = "virt.ext")
        )

        # .Call by name, empty PACKAGE, NativeSymbolInfo (with bad/non-int numParameters), ExternalPtr, and base fallback
        custom_sym1 <- list(address = reg1$.Call$inplace_scale$address, numParameters = "bad")
        custom_sym2 <- list(address = reg1$.Call$inplace_scale$address, numParameters = list())
        custom_sym3 <- list(address = reg1$.Call$inplace_scale$address, numParameters = NA_integer_)
        custom_sym4 <- list(address = reg1$.Call$inplace_scale$address, numParameters = integer(0))
        stopifnot(
            identical(.Call("inplace_scale", c(2.0, 3.0), PACKAGE = ""), c(6.0, 9.0)),
            identical(.Call("inplace_scale", c(2.0, 3.0), PACKAGE = "virt.ext"), c(6.0, 9.0)),
            is.na(.Call("fixed2", c(2.0), TRUE, PACKAGE = "virt.ext")[1L]),
            identical(.Call("dyn_unreg_call", c(4.0)), c(12.0)),
            identical(.Call(reg1$.Call$inplace_scale, c(5.0)), c(15.0)),
            identical(.Call(custom_sym1, c(5.0)), c(15.0)),
            identical(.Call(custom_sym2, c(5.0)), c(15.0)),
            identical(.Call(custom_sym3, c(5.0)), c(15.0)),
            identical(.Call(custom_sym4, c(5.0)), c(15.0)),
            identical(.Call(reg1$.Call$inplace_scale$address, c(7.0)), c(21.0)),
            identical(.Call("base_registered_fn", c(1.0)), c(3.0)),
            identical(.Call(reg2_sym <- getDLLRegisteredRoutines(dll = info2, addNames = TRUE)$.Call$strict_scale, c(8.0)), c(24.0))
        )

        # .External
        ext_res <- .External("obj_graph", 5L, PACKAGE = "virt.ext")
        stopifnot(ext_res == FALSE)

        # .C across all 6 atomic types, CompactSeq, empty PACKAGE, variadic num_args = -1, & NativeSymbolInfo
        cres <- .C(
            "c_all",
            d = c(1.5, NA_real_),
            i = 1L:2L,
            l = c(FALSE, NA),
            r = as.raw(0L),
            z = complex(real = 2.0, imaginary = 1.0),
            s = c("old", NA_character_),
            NAOK = TRUE,
            DUP = TRUE,
            PACKAGE = ""
        )
        stopifnot(cres$d[1L] == 11.5, cres$i[1L] == 2L, cres$l[1L] == TRUE, cres$s[1L] == "updated_from_c", is.na(cres$s[2L]))
        cres2 <- .C(.NAME = reg1$.C$c_all, c(1.0), 1L, TRUE, as.raw(1L), complex(real = 0.0, imaginary = 0.0), "a")
        stopifnot(cres2[[1L]] == 11.0)
        cvar_res <- .C("c_var", as.numeric(1L:2L), 2L, PACKAGE = "virt.ext")
        stopifnot(identical(cvar_res[[1L]], c(2.0, 4.0)))

        # .Fortran (registered & dynamic Fortran trailing-underscore lookup)
        fres1 <- .Fortran("daxpy_step", x = as.numeric(1L:3L), n = 3L, PACKAGE = "virt.ext")
        fres2 <- .Fortran("dyn_fort", as.double(c(5.0, 6.0)), 2L)
        stopifnot(identical(fres1$x, c(2.0, 4.0, 6.0)), identical(fres2[[1L]], c(10.0, 12.0)))

        dyn.unload("virt.ext.so")
        dyn.unload("strict_pkg")
        dyn.unload("force_dyn")
        "#,
    )?;
    let out = s.take_stdout();
    ensure(
        out.contains("DLL name: virt.ext") && UNLOAD_HOOK_HITS.load(Ordering::Relaxed) == 1,
        "print.DLLInfo and unload hook executed",
    )?;

    // Reload strict_pkg + fail_close.so to test `force_symbols` rejection, `fail_on_close`, null extptr address, + all error branches
    let (_, null_ext_rval) =
        s.vm.ffi_extptrs
            .alloc_extptr(0, RVal::Null, RVal::Null, None);
    s.vm.set_var(0, "null_ext".to_owned(), null_ext_rval);
    s.vm.set_var(0, "dangling_ext".to_owned(), make_extptr_rval(9999));
    let over_seq2 = CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?;
    s.vm.set_var(
        0,
        "huge_int_seq".to_owned(),
        RVal::CompactSeq(
            over_seq2,
            CompactSeqMode::Integer,
            Rc::new(RAttrs::default()),
        ),
    );
    let mut adapter2 = InMemoryDynLibAdapter::new();
    adapter2.register_image(
        "/work/strict_pkg.so",
        VirtualDynLibImage::new().with_symbol("R_init_strict_pkg", strict_init_addr),
    );
    adapter2.register_image(
        "/work/force_dyn.so",
        VirtualDynLibImage::new()
            .with_symbol("R_init_force_dyn", force_dyn_addr)
            .with_symbol("dyn_in_forced", scale_addr),
    );
    adapter2.register_image(
        "/work/bad_close.so",
        VirtualDynLibImage {
            symbols: BTreeMap::new(),
            fail_on_open: None,
            fail_on_close: Some("close fault".to_owned()),
        },
    );
    s.set_dynlib_port(Box::new(adapter2));
    let _ = s.eval_source(
        FileId::MIN,
        "s_info <- dyn.load('/work/strict_pkg.so')\nf_info <- dyn.load('/work/force_dyn.so')\nb_info <- dyn.load('/work/bad_close.so')\n",
    )?;

    for bad_r in [
        "dyn.load()\n",
        "dyn.load(environment())\n",
        "dyn.load(c('a', 'b'))\n",
        "dyn.load('a.so', local = NA)\n",
        "dyn.load('a.so', local = environment())\n",
        "dyn.load('a.so', now = NA)\n",
        "dyn.load('missing.so')\n",
        "dyn.unload()\n",
        "dyn.unload(environment())\n",
        "dyn.unload(NA_character_)\n",
        "dyn.unload('not_loaded.so')\n",
        "dyn.unload('/work/bad_close.so')\n",
        "is.loaded()\n",
        "is.loaded(environment())\n",
        "is.loaded(NA_character_)\n",
        "is.loaded('a', PACKAGE = environment())\n",
        "is.loaded('a', PACKAGE = c('x', 'y'))\n",
        "is.loaded('a', type = environment())\n",
        "is.loaded('a', type = c('C', 'Call'))\n",
        "is.loaded('a', type = 'UnknownABI')\n",
        "getDLLRegisteredRoutines()\n",
        "getDLLRegisteredRoutines(123L)\n",
        "getDLLRegisteredRoutines(list(other = 'x'))\n",
        "getDLLRegisteredRoutines(NA_character_)\n",
        "getDLLRegisteredRoutines(environment())\n",
        "getDLLRegisteredRoutines('base', addNames = NA)\n",
        "getDLLRegisteredRoutines('unloaded_dll')\n",
        ".Call()\n",
        ".Call(123L)\n",
        ".Call(NA_character_)\n",
        ".Call(environment())\n",
        ".Call(null_ext)\n",
        ".Call(dangling_ext)\n",
        ".Call(list())\n",
        ".Call(list(other = 1L))\n",
        ".Call(list(address = 1L))\n",
        ".Call(list(address = null_ext))\n",
        ".Call(list(address = dangling_ext))\n",
        ".Call('x', PACKAGE = NA_character_)\n",
        ".Call('x', PACKAGE = environment())\n",
        ".Call('base_registered_fn', c(1.0), PACKAGE = 'other_pkg')\n",
        ".Call('unregistered_call')\n",
        ".Call('strict_scale', c(1.0))\n",
        ".Call('dyn_in_forced', c(1.0), PACKAGE = 'force_dyn')\n",
        ".Call(getDLLRegisteredRoutines(s_info)$.Call$strict_scale, 1.0, 2.0)\n",
        ".C()\n",
        ".C(x = 1.0)\n",
        ".C(123L)\n",
        ".C(NA_character_)\n",
        ".C(environment())\n",
        ".C('x', NAOK = NA)\n",
        ".C('x', PACKAGE = NA_character_)\n",
        ".C('x', PACKAGE = environment())\n",
        ".C(.NAME = 'missing_c', .NAME = 1.0)\n",
        ".C('missing_c', 1.0)\n",
        ".C('strict_c', 1.0, 1L)\n",
    ] {
        ensure(
            s.eval_source(FileId::MIN, bad_r).is_err(),
            "expected foreign interface validation error",
        )?;
    }

    // Also test NAOK = FALSE rejection across double, int, lgl, complex, character, and arity mismatch on .C / .Call
    let mut adapter3 = InMemoryDynLibAdapter::new();
    adapter3.register_image(
        "/work/virt.ext.so",
        VirtualDynLibImage::new().with_symbol("Rook_init_virt_ext", init_addr),
    );
    s.set_dynlib_port(Box::new(adapter3));
    let _ = s.eval_source(FileId::MIN, "v_info <- dyn.load('/work/virt.ext.so')\n")?;
    for na_bad in [
        ".Call('fixed2', 1.0)\n",
        ".External('obj_graph', 7L, PACKAGE = 'virt.ext')\n",
        ".External(getDLLRegisteredRoutines(v_info)$.External$obj_graph, 7L)\n",
        ".C('c_all', 1.0)\n",
        ".C('c_var', list())\n",
        ".C('c_var', huge_int_seq)\n",
        ".C('c_var', 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0)\n",
        ".Fortran('daxpy_step', 'chr_forbidden', 1L)\n",
        ".C('c_all', NA_real_, 1L, TRUE, as.raw(0L), 0i, 'a')\n",
        ".C('c_all', 1.0, NA_integer_, TRUE, as.raw(0L), 0i, 'a')\n",
        ".C('c_all', 1.0, 1L, NA, as.raw(0L), 0i, 'a')\n",
        ".C('c_all', 1.0, 1L, TRUE, as.raw(0L), complex(real = NA_real_, imaginary = 0), 'a')\n",
        ".C('c_all', 1.0, 1L, TRUE, as.raw(0L), 0i, NA_character_)\n",
        ".C('c_all', v_info$handle, 1L, TRUE, as.raw(0L), 0i, 'a')\n",
    ] {
        ensure(
            s.eval_source(FileId::MIN, na_bad).is_err(),
            "expected NAOK=FALSE or arity mismatch rejection",
        )?;
    }

    // Freestanding WASM `E0908` rejection via `WasmUnsupportedDynLibAdapter` (including dynamic symbol lookup on open DLL!)
    s.set_dynlib_port(Box::new(WasmUnsupportedDynLibAdapter));
    ensure(
        s.eval_source(FileId::MIN, "is.loaded('unreg_fort', type = 'Fortran')\n")
            .is_err()
            && s.eval_source(FileId::MIN, "is.loaded('unreg_call', type = 'Call')\n")
                .is_err(),
        "dynamic lookup propagates E0908 when port fails",
    )?;
    let wasm_err = s.eval_source(FileId::MIN, "dyn.load('any.so')\n");
    ensure(
        matches!(
            wasm_err,
            Err(rook_error::RookError::WasmUnsupportedOperation { .. })
        ),
        "dyn.load returns E0908 on freestanding WASM",
    )
}
