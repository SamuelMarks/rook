// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Integration and 100%-branch-coverage tests for Phase 8 zero-copy `VmFfiSession`, COW in-place
//! vs shared vector mutation, object-graph FFI, and deterministic `ExternalPtr` C finalizers.

use core::ffi::c_void;
use rook_core::{FileId, NA_REAL_BITS, RDouble, RInteger, RLogical};
use rook_error::{RookResult, ensure};
use rook_eval::RSession;
use rook_eval::ffi_eval::{
    EXTPTR_ATTR_KEY, VmFfiSession, eval_flow_to_rook_error, extract_extptr_id, make_extptr_rval,
    raw_mut_storage_ptr,
};
use rook_eval::value::{AtomicStorage, CompactSeqMode, EvalFlow, RAttrs, RVal, S4Box, VecBox};
use rook_rt::{
    CompactSeqDesc, FfiSessionPort, ForeignCallable, ROOK_FFI_LGL_FALSE, ROOK_FFI_LGL_NA,
    ROOK_FFI_LGL_TRUE, RookContext, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View, RookHandle,
    RookPinScope, rook_ffi_call_closure, rook_ffi_clear_error, rook_ffi_clone_value,
    rook_ffi_compat_lgl_i32_ptr, rook_ffi_cow_refcount, rook_ffi_env_get, rook_ffi_env_set,
    rook_ffi_extptr_addr, rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag,
    rook_ffi_get_attr, rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names,
    rook_ffi_global_env, rook_ffi_handle_len, rook_ffi_handle_type, rook_ffi_is_no_na_dbl,
    rook_ffi_list_get, rook_ffi_list_set, rook_ffi_make_extptr, rook_ffi_new_chr,
    rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int, rook_ffi_new_lgl, rook_ffi_new_list,
    rook_ffi_new_raw, rook_ffi_raise_error, rook_ffi_ro_cplx_ptr, rook_ffi_ro_dbl_ptr,
    rook_ffi_ro_int_ptr, rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr, rook_ffi_rw_cplx_ptr,
    rook_ffi_rw_dbl_ptr, rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr, rook_ffi_s4_get_slot,
    rook_ffi_s4_set_slot, rook_ffi_scalar_dbl, rook_ffi_scalar_int, rook_ffi_scalar_lgl,
    rook_ffi_scalar_str, rook_ffi_scope_pop, rook_ffi_scope_push, rook_ffi_set_attr,
    rook_ffi_set_class, rook_ffi_set_dim, rook_ffi_set_lgl_elem, rook_ffi_set_names,
    rook_ffi_set_str_elem, rook_ffi_str_utf8_view,
};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Deterministic invocation counter for `ExternalPtr` C finalizers.
static FINALIZER_HITS: AtomicUsize = AtomicUsize::new(0);

/// Deterministic C finalizer incrementing [`FINALIZER_HITS`].
///
/// # Arguments
/// * `addr` - Opaque token (`addr.addr()` added to counter).
///
/// # Safety
/// Safe for any `addr` provenance; never dereferences `addr`.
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
pub(super) unsafe extern "C" fn c_inplace_scale_dbl(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs` are valid for `arg_count` handles during `.Call`.
    unsafe {
        if arg_count == 0 || arg_ptrs.is_null() {
            return RookHandle::NULL;
        }
        let x = *arg_ptrs;
        let _ro_keepalive = rook_ffi_ro_dbl_ptr(ctx, x);
        let len = usize::try_from(rook_ffi_handle_len(ctx.cast_const(), x)).unwrap_or(0);
        let ptr = rook_ffi_rw_dbl_ptr(ctx, x);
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

/// Executes object-graph mode 1: read-only/read-write pointers across atomic & `CompactSeq` buffers.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_ptrs` - Pointer to at least 6 [`RookHandle`] arguments.
///
/// # Returns
/// Output 4-element list [`RookHandle`].
///
/// # Safety
/// `ctx` must be valid and `arg_ptrs` must reference at least 6 valid [`RookHandle`] slots.
unsafe fn run_obj_graph_mode_1(ctx: *mut RookContext, arg_ptrs: *const RookHandle) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs[0..6]` are valid FFI handles supplied by the caller.
    unsafe {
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
        let _pi2 = rook_ffi_rw_int_ptr(ctx, seq_i);
        let solo_int = rook_ffi_new_int(ctx, 1, core::ptr::null_mut());
        let _ = rook_ffi_rw_int_ptr(ctx, solo_int);
        *pi = 99;
        let pr = rook_ffi_rw_raw_ptr(ctx, raw_v);
        *pr = 0x7f;
        let pz = rook_ffi_rw_cplx_ptr(ctx, cplx_v);
        (*pz).im = -5.0;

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
}

/// Exercises attribute getters/setters (`names`, `dim`, `class`, custom) and validation errors in mode 2.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
///
/// # Safety
/// `ctx` must point to a valid active [`RookContext`].
unsafe fn exercise_mode_2_attributes(ctx: *mut RookContext) {
    // SAFETY: `ctx` is a valid FFI context and allocated handles belong to its pin scope.
    unsafe {
        let mat = rook_ffi_new_dbl(ctx, 4, core::ptr::null_mut());
        let mut big_dp: *mut i32 = core::ptr::null_mut();
        let huge_dim = rook_ffi_new_int(ctx, 8, &raw mut big_dp);
        for k in 0..8 {
            *big_dp.add(k) = i32::MAX;
        }
        let _ = rook_ffi_set_dim(ctx, mat, huge_dim);
        let short_nm = rook_ffi_scalar_str(ctx, b"n1".as_ptr(), 2, false);
        let _ = rook_ffi_set_names(ctx, mat, short_nm);
        let _ = rook_ffi_get_names(ctx, mat);
        let _ = rook_ffi_set_names(ctx, mat, RookHandle::NULL);
        let _ = rook_ffi_get_names(ctx, mat);

        let long_nm = rook_ffi_new_chr(ctx, 6);
        let _ = rook_ffi_set_names(ctx, mat, long_nm);

        let empty_dim = rook_ffi_new_int(ctx, 0, core::ptr::null_mut());
        let _ = rook_ffi_set_dim(ctx, mat, empty_dim);
        let neg_dim = rook_ffi_scalar_int(ctx, -2);
        let _ = rook_ffi_set_dim(ctx, mat, neg_dim);
        let bad_prod = rook_ffi_scalar_int(ctx, 3);
        let _ = rook_ffi_set_dim(ctx, mat, bad_prod);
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
    }
}

/// Executes object-graph mode 2: UTF-8 string views, list COW, `clone_value`, and attributes.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_ptrs` - Pointer to at least 3 [`RookHandle`] arguments.
///
/// # Returns
/// Mutated `shared_list` [`RookHandle`].
///
/// # Safety
/// `ctx` must be valid and `arg_ptrs` must reference at least 3 valid [`RookHandle`] slots.
unsafe fn run_obj_graph_mode_2(ctx: *mut RookContext, arg_ptrs: *const RookHandle) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs[0..3]` are valid FFI handles supplied by the caller.
    unsafe {
        let shared_list = *arg_ptrs.add(1);
        let sym_call_list = *arg_ptrs.add(2);
        let _ = rook_ffi_cow_refcount(ctx.cast_const(), shared_list);
        let _ = rook_ffi_clone_value(ctx, RookHandle::NULL);
        let _ = rook_ffi_clone_value(ctx, shared_list);
        let e_sym = rook_ffi_list_get(ctx, sym_call_list, 0);
        let e_call = rook_ffi_list_get(ctx, sym_call_list, 1);
        let _e_null = rook_ffi_list_get(ctx, sym_call_list, 2);
        let e_seq = rook_ffi_list_get(ctx, sym_call_list, 3);
        let _ = rook_ffi_handle_type(ctx.cast_const(), e_sym);
        let _ = rook_ffi_handle_type(ctx.cast_const(), e_call);
        let _ = rook_ffi_cow_refcount(ctx.cast_const(), e_call);
        let _ = rook_ffi_cow_refcount(ctx.cast_const(), e_sym);
        let _ = rook_ffi_cow_refcount(ctx.cast_const(), e_seq);
        let _ = rook_ffi_clone_value(ctx, e_sym);
        let _ = rook_ffi_clone_value(ctx, e_call);
        let _ = rook_ffi_clone_value(ctx, e_seq);

        let ch = rook_ffi_new_chr(ctx, 3);
        let _ = rook_ffi_set_str_elem(ctx, ch, 0, b"hello".as_ptr(), 5, false);
        let _ = rook_ffi_set_str_elem(ctx, ch, 0, b"world".as_ptr(), 5, false);
        let _ = rook_ffi_set_str_elem(ctx, ch, 1, core::ptr::null(), 0, true);
        let _ = rook_ffi_set_str_elem(ctx, ch, 1, core::ptr::null(), 0, true);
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

        exercise_mode_2_attributes(ctx);
        let _ = rook_ffi_list_set(ctx, shared_list, 0, ch);
        shared_list
    }
}

/// Executes object-graph mode 3: environments, promises, caught closure callbacks, and S4 COW slots.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_ptrs` - Pointer to at least 7 [`RookHandle`] arguments.
///
/// # Returns
/// Mutated `shared_s4` [`RookHandle`].
///
/// # Safety
/// `ctx` must be valid and `arg_ptrs` must reference at least 7 valid [`RookHandle`] slots.
unsafe fn run_obj_graph_mode_3(ctx: *mut RookContext, arg_ptrs: *const RookHandle) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs[0..7]` are valid FFI handles supplied by the caller.
    unsafe {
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
        let _ = rook_ffi_env_get(ctx, local_env, b"prom_x".as_ptr(), 6, false, &raw mut out_h);
        let _ = rook_ffi_env_get(
            ctx,
            local_env,
            b"prom_err".as_ptr(),
            8,
            false,
            &raw mut out_h,
        );
        let _ = rook_ffi_env_get(ctx, local_env, b"null_x".as_ptr(), 6, false, &raw mut out_h);
        let _ = rook_ffi_env_get(ctx, local_env, b"miss_x".as_ptr(), 6, false, &raw mut out_h);
        let _ = rook_ffi_env_get(ctx, local_env, b"absent".as_ptr(), 6, false, &raw mut out_h);
        let _ = rook_ffi_env_get(ctx, local_env, b"absent".as_ptr(), 6, true, &raw mut out_h);
        let _ = rook_ffi_env_get(ctx, local_env, b"pi".as_ptr(), 2, true, &raw mut out_h);
        let _ = rook_ffi_env_set(ctx, sealed_env, b"locked".as_ptr(), 6, out_h);

        let mut ret_h = RookHandle::NULL;
        let st_err = rook_ffi_call_closure(ctx, fail_clos, 0, core::ptr::null(), &raw mut ret_h);
        if st_err == RookFfiStatus::EvalError {
            rook_ffi_clear_error(ctx);
        }
        let _ = rook_ffi_call_closure(ctx, null_clos, 0, core::ptr::null(), &raw mut ret_h);
        let arg10 = rook_ffi_scalar_dbl(ctx, 10.0);
        let _ = rook_ffi_call_closure(ctx, ok_clos, 1, &raw const arg10, &raw mut ret_h);

        let mut s4_slot = RookHandle::NULL;
        let _ = rook_ffi_s4_get_slot(ctx, shared_s4, b"missing".as_ptr(), 7, &raw mut s4_slot);
        let _ = rook_ffi_s4_set_slot(ctx, shared_s4, b"missing".as_ptr(), 7, ret_h);
        rook_ffi_clear_error(ctx);
        let _ = rook_ffi_s4_set_slot(ctx, shared_s4, b"val".as_ptr(), 3, RookHandle::NULL);
        let _ = rook_ffi_s4_get_slot(ctx, shared_s4, b"val".as_ptr(), 3, &raw mut s4_slot);
        let _ = rook_ffi_s4_set_slot(ctx, shared_s4, b"val".as_ptr(), 3, ret_h);
        let _ = rook_ffi_clone_value(ctx, shared_s4);
        let _ = rook_ffi_clone_value(ctx, ok_clos);
        shared_s4
    }
}

/// Executes object-graph mode 4: ephemeral, env-bound, attr-bound, and escaped `ExternalPtr` finalizers.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
///
/// # Returns
/// Escaped `ExternalPtr` [`RookHandle`].
///
/// # Safety
/// `ctx` must point to a valid active [`RookContext`].
unsafe fn run_obj_graph_mode_4(ctx: *mut RookContext) -> RookHandle {
    // SAFETY: `ctx` is a valid FFI context; all handles are allocated within `sc` and popped cleanly.
    unsafe {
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
        let _ = rook_ffi_extptr_clear(ctx, clearable);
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
/// Valid `ctx` and `arg_ptrs` supplied by `.Call` or `.External`.
pub(super) unsafe extern "C" fn c_object_graph_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` and `arg_ptrs` are valid for `arg_count` handles during `.Call`/`.External`.
    unsafe {
        if arg_count == 0 || arg_ptrs.is_null() {
            return RookHandle::NULL;
        }
        let mode_ptr = rook_ffi_ro_int_ptr(ctx, *arg_ptrs);
        let mode = if mode_ptr.is_null() { 0 } else { *mode_ptr };
        match mode {
            1 => run_obj_graph_mode_1(ctx, arg_ptrs),
            2 => run_obj_graph_mode_2(ctx, arg_ptrs),
            3 => run_obj_graph_mode_3(ctx, arg_ptrs),
            4 => run_obj_graph_mode_4(ctx),
            6 => RookHandle::NULL,
            7 => {
                rook_ffi_raise_error(ctx, b"kfail".as_ptr(), 5);
                RookHandle::NULL
            }
            _ => {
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

/// Verifies zero-copy COW invariants, object-graph modes 1–6, and deterministic `ExternalPtr` finalization.
///
/// # Returns
/// `Ok(())` when all COW, object-graph, and finalizer-count checks pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
fn verify_cow_object_graph_and_finalizer_lifecycle() -> RookResult<()> {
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
    ensure(
        FINALIZER_HITS.load(Ordering::Relaxed) == 13,
        "cleared and ephemeral extptrs finalized deterministically while env/attr/escaped handles remained live",
    )?;
    drop(s);
    ensure(
        FINALIZER_HITS.load(Ordering::Relaxed) == 125,
        "env, attr, and escaped extptrs finalized deterministically on RSession shutdown",
    )
}

/// Verifies direct Rust helper edge cases (`eval_flow_to_rook_error`, `extract_extptr_id`, `raw_mut_storage_ptr`).
///
/// # Returns
/// `Ok(())` when all malformed `ExternalPtr` attribute and storage-pointer checks pass.
///
/// # Errors
/// Propagates assertion errors.
fn verify_ffi_eval_rust_helper_edges() -> RookResult<()> {
    ensure(
        eval_flow_to_rook_error(EvalFlow::Break)
            .to_string()
            .contains("non-local"),
        "non-local flow across FFI rejected",
    )?;
    for bad_attr in [
        RVal::Null,
        RVal::scalar_str("bad"),
        RVal::int_vec(vec![RInteger::NA]),
        RVal::int_vec(vec![]),
    ] {
        let mut bad_custom = BTreeMap::new();
        bad_custom.insert(EXTPTR_ATTR_KEY.to_owned(), bad_attr);
        let fake = RVal::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Raw(vec![]),
            RAttrs {
                custom: bad_custom,
                ..RAttrs::default()
            },
        )));
        ensure(
            extract_extptr_id(&fake).is_none(),
            "malformed extptr id attributes ignored",
        )?;
    }
    let mut lgl_st = AtomicStorage::Logical(vec![RLogical::True]);
    let mut chr_st = AtomicStorage::Character(vec![Some("a".to_owned())]);
    ensure(
        !raw_mut_storage_ptr(&mut lgl_st).is_null() && !raw_mut_storage_ptr(&mut chr_st).is_null(),
        "raw_mut_storage_ptr covers Logical and Character",
    )
}

/// Verifies stale-handle and type-mismatch guards on [`VmFfiSession`] pointer, string, list, and attribute ports.
///
/// # Arguments
/// * `sess` - Active [`VmFfiSession`].
/// * `h_null` - Handle to `RVal::Null`.
/// * `h_dbl` - Handle to scalar `double`.
/// * `h_dbl_seq` - Handle to `CompactSeq` `double`.
/// * `h_over_seq` - Handle to overflowing `i32` `CompactSeq`.
/// * `h_env` - Global environment handle.
///
/// # Returns
/// `Ok(())` when all vector/list/attribute guard checks pass.
///
/// # Errors
/// Propagates unexpected port results.
fn verify_vm_ffi_session_vector_and_attr_guards(
    sess: &mut VmFfiSession<'_>,
    h_null: RookHandle,
    h_dbl: RookHandle,
    h_dbl_seq: RookHandle,
    h_over_seq: RookHandle,
    h_env: RookHandle,
) -> RookResult<()> {
    ensure(
        sess.ro_int_ptr(h_over_seq).is_err()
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
                .set_lgl_elem(RookHandle::NULL, 0, RLogical::True)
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
            && sess.set_attr(h_dbl, "class", h_env).is_err(),
        "direct VmFfiSession vector and attr guards",
    )
}

/// Verifies stale-handle and type-mismatch guards on [`VmFfiSession`] env, closure, S4, and `ExternalPtr` methods.
///
/// # Arguments
/// * `sess` - Active [`VmFfiSession`].
/// * `base_handles` - `(h_null, h_dbl)` `NULL` and scalar double handles.
/// * `env_handles` - `(h_env, h_bad_env)` `.GlobalEnv` and nonexistent environment handles.
/// * `ext_handles` - `(h_dangling_ext, h_ext)` unregistered and live `ExternalPtr` handles.
///
/// # Returns
/// `Ok(())` when all env, closure, S4, and `ExternalPtr` error guards hold.
///
/// # Errors
/// Propagates assertion errors.
fn verify_vm_ffi_session_env_s4_extptr_guards(
    sess: &mut VmFfiSession<'_>,
    base_handles: (RookHandle, RookHandle),
    env_handles: (RookHandle, RookHandle),
    ext_handles: (RookHandle, RookHandle),
) -> RookResult<()> {
    let (h_null, h_dbl) = base_handles;
    let (h_env, h_bad_env) = env_handles;
    let (h_dangling_ext, h_ext) = ext_handles;
    ensure(
        sess.env_set(h_env, "a", bad_handle()).is_err()
            && sess.env_set(h_bad_env, "a", RookHandle::NULL).is_err()
            && sess.extptr_clear(h_dangling_ext).is_ok()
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
        "direct VmFfiSession env, closure, S4, and extptr guards",
    )
}

/// Verifies stale-handle and type-mismatch guards on [`VmFfiSession`] env, closure, S4, and `ExternalPtr` ports.
///
/// # Returns
/// `Ok(())` when all direct [`FfiSessionPort`] error-guard assertions pass.
///
/// # Errors
/// Propagates assertion or port errors.
fn verify_vm_ffi_session_direct_port_guards() -> RookResult<()> {
    let mut vm_tmp = RSession::with_in_memory_io(Vec::new());
    vm_tmp.vm.ffi_extptrs.remove_and_finalize(9999);
    let (eid, erval) = vm_tmp.vm.ffi_extptrs.alloc_extptr(
        0x20,
        RVal::scalar_int(RInteger::ONE),
        RVal::scalar_int(RInteger::ONE),
        None,
    );
    ensure(
        format!("{:?}", vm_tmp.vm.ffi_extptrs).contains("FfiExtPtrState"),
        "FfiExtPtrTable Debug",
    )?;

    let mut sess = VmFfiSession::new(&mut vm_tmp.vm);
    let h_null = sess.arena.insert(RVal::Null);
    let h_dbl = sess.arena.insert(RVal::scalar_dbl(RDouble::ONE));
    let h_dbl_seq = sess.arena.insert(RVal::CompactSeq(
        CompactSeqDesc::colon(1, 3)?,
        CompactSeqMode::Double,
        Rc::new(RAttrs::default()),
    ));
    let s4_holder = RVal::S4(Rc::new(S4Box {
        class_name: "C".to_owned(),
        slots: BTreeMap::from([("ep".to_owned(), erval.clone())]),
    }));
    let _h_s4 = sess.arena.insert(s4_holder.clone());
    let h_over_seq = sess.arena.insert(RVal::CompactSeq(
        CompactSeqDesc::colon(3_000_000_000, 3_000_000_001)?,
        CompactSeqMode::Integer,
        Rc::new(RAttrs::default()),
    ));
    let h_bad_env = sess.arena.insert(RVal::Env(999_999));
    let h_dangling_ext = sess.arena.insert(make_extptr_rval(9999));
    let h_ext = sess.arena.insert(erval.clone());
    let h_env = sess.global_env();
    let sc_ok = sess.scope_push();
    let _ = sess.scope_pop(sc_ok, RookHandle::NULL)?;

    verify_vm_ffi_session_vector_and_attr_guards(
        &mut sess, h_null, h_dbl, h_dbl_seq, h_over_seq, h_env,
    )?;
    verify_vm_ffi_session_env_s4_extptr_guards(
        &mut sess,
        (h_null, h_dbl),
        (h_env, h_bad_env),
        (h_dangling_ext, h_ext),
    )?;
    sess.finalize_dropped_extptrs(&[erval], Some(&s4_holder));
    drop(sess);
    vm_tmp.vm.ffi_extptrs.remove_and_finalize(eid);
    Ok(())
}

/// Verifies zero-copy COW invariants, full object-graph FFI, and deterministic `ExternalPtr` finalizers.
///
/// # Returns
/// `Ok(())` when all zero-copy FFI handle, COW, finalizer, and direct port-guard tests pass.
///
/// # Errors
/// Propagates evaluation or assertion errors.
#[test]
fn zero_copy_cow_object_graph_and_extptr_finalizers_cover_all_branches() -> RookResult<()> {
    verify_cow_object_graph_and_finalizer_lifecycle()?;
    verify_ffi_eval_rust_helper_edges()?;
    verify_vm_ffi_session_direct_port_guards()
}
