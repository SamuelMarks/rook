// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage tests for [`FfiHandleArena`], `C23` `rook_ffi_*`, and `rook_compat_*`.

use super::mock_ffi_session::MockSessionPort;
use rook_core::{FfiHandleId, FfiPinScopeId, RDouble};
use rook_error::{RookResult, ensure};
use rook_rt_ffi::{
    COMPAT_CPLXSXP, COMPAT_INTSXP, COMPAT_LGLSXP, COMPAT_RAWSXP, COMPAT_REALSXP, COMPAT_STRSXP,
    COMPAT_VECSXP, FfiHandleArena, ForeignCallable, MAX_FFI_ALLOC_ELEMS, ROOK_FFI_LGL_FALSE,
    ROOK_FFI_LGL_NA, ROOK_FFI_LGL_TRUE, RookContext, RookFfiComplex, RookFfiTypeTag,
    RookFfiUtf8View, RookHandle, RookPinScope, invoke_handle_kernel, rook_compat_alloc_vector,
    rook_compat_current_ctx, rook_compat_enter_ctx, rook_compat_error, rook_compat_get_attrib_cstr,
    rook_compat_leave_ctx, rook_compat_length, rook_compat_mk_string, rook_compat_set_attrib_cstr,
    rook_compat_set_vector_elt, rook_compat_xlength, rook_ffi_call_closure, rook_ffi_clear_error,
    rook_ffi_clone_value, rook_ffi_compat_lgl_i32_ptr, rook_ffi_cow_refcount,
    rook_ffi_ctx_has_error, rook_ffi_env_get, rook_ffi_env_set, rook_ffi_extptr_addr,
    rook_ffi_extptr_clear, rook_ffi_extptr_prot, rook_ffi_extptr_tag, rook_ffi_get_attr,
    rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names, rook_ffi_global_env,
    rook_ffi_handle_is_null, rook_ffi_handle_is_valid, rook_ffi_handle_len, rook_ffi_handle_type,
    rook_ffi_is_no_na_dbl, rook_ffi_last_status, rook_ffi_list_get, rook_ffi_list_set,
    rook_ffi_make_extptr, rook_ffi_new_chr, rook_ffi_new_cplx, rook_ffi_new_dbl, rook_ffi_new_int,
    rook_ffi_new_lgl, rook_ffi_new_list, rook_ffi_new_raw, rook_ffi_null_handle,
    rook_ffi_raise_error, rook_ffi_ro_cplx_ptr, rook_ffi_ro_dbl_ptr, rook_ffi_ro_int_ptr,
    rook_ffi_ro_lgl_ptr, rook_ffi_ro_raw_ptr, rook_ffi_rw_cplx_ptr, rook_ffi_rw_dbl_ptr,
    rook_ffi_rw_int_ptr, rook_ffi_rw_raw_ptr, rook_ffi_s4_get_slot, rook_ffi_s4_set_slot,
    rook_ffi_scalar_dbl, rook_ffi_scalar_int, rook_ffi_scalar_lgl, rook_ffi_scalar_str,
    rook_ffi_scope_pop, rook_ffi_scope_push, rook_ffi_set_attr, rook_ffi_set_class,
    rook_ffi_set_dim, rook_ffi_set_lgl_elem, rook_ffi_set_names, rook_ffi_set_str_elem,
    rook_ffi_str_utf8_view, verify_dbl_slice_no_na,
};

/// Verifies `RookHandle`, `RookPinScope`, and `FfiHandleArena` CRUD and stale/invalid errors.
#[test]
fn handle_arena_crud_and_error_reasons_cover_all_branches() -> RookResult<()> {
    ensure(
        rook_ffi_null_handle().is_null()
            && rook_ffi_handle_is_null(RookHandle::NULL)
            && RookHandle::NULL.to_id().is_none()
            && RookPinScope::INVALID.is_invalid()
            && RookPinScope::INVALID.to_id().is_none()
            && RookHandle {
                slot: 1,
                generation: 0,
            }
            .is_null(),
        "null handle & scope predicates",
    )?;
    let rh = RookHandle::from_id(FfiHandleId::MIN);
    ensure(
        !rh.is_null()
            && RookHandle::unpack_u64(rh.pack_u64()) == rh
            && !RookPinScope::from_id(FfiPinScopeId::MIN).is_invalid(),
        "handle & scope roundtrip",
    )?;

    let mut arena: FfiHandleArena<i32> = FfiHandleArena::default();
    ensure(arena.scope_depth() == 0, "root depth 0")?;
    let root_h = arena.insert(10);
    ensure(
        arena.contains(root_h) && *arena.get(root_h)? == 10,
        "root insert",
    )?;
    *arena.get_mut(root_h)? = 11;
    ensure(*arena.get(root_h)? == 11, "get_mut")?;

    let unreg = RookHandle {
        slot: 99,
        generation: 1,
    };
    let stale_gen = RookHandle {
        slot: root_h.slot,
        generation: 99,
    };
    ensure(
        arena.get(RookHandle::NULL).is_err()
            && arena.get(unreg).is_err()
            && arena.get(stale_gen).is_err()
            && arena.get_mut(RookHandle::NULL).is_err()
            && arena.get_mut(unreg).is_err()
            && arena.get_mut(stale_gen).is_err(),
        "get & get_mut error reasons",
    )
}

/// Verifies `FfiHandleArena` nested RAII pin scopes, slot reuse, `drain_all`, and SIMD `no_na` scan.
#[test]
fn handle_arena_nested_scopes_and_simd_scan_cover_all_branches() -> RookResult<()> {
    let mut arena: FfiHandleArena<i32> = FfiHandleArena::new();
    let root_h = arena.insert(11);
    let unreg = RookHandle {
        slot: 99,
        generation: 1,
    };
    ensure(
        arena
            .scope_pop(RookPinScope::INVALID, RookHandle::NULL)
            .is_err()
            && arena
                .scope_pop(RookPinScope::from_id(FfiPinScopeId::MIN), RookHandle::NULL)
                .is_err(),
        "cannot pop root or invalid scope",
    )?;
    let sc1 = arena.scope_push();
    let temp1 = arena.insert(20);
    let keep1 = arena.insert(30);
    let sc2 = arena.scope_push();
    let inner_keep = arena.insert(25);
    ensure(
        arena.scope_pop(sc1, RookHandle::NULL).is_err() && arena.scope_pop(sc2, unreg).is_err(),
        "out-of-order pop and invalid escape rejected",
    )?;
    let (esc_inner, _) = arena.scope_pop(sc2, inner_keep)?;
    ensure(esc_inner == inner_keep, "inner handle promoted to parent")?;
    let sc3 = arena.scope_push();
    let (esc_root, _) = arena.scope_pop(sc3, root_h)?;
    ensure(esc_root == root_h, "outer handle survives inner pop")?;

    let (survived, dropped) = arena.scope_pop(sc1, keep1)?;
    ensure(
        survived == keep1
            && dropped == vec![25, 20]
            && !arena.contains(temp1)
            && arena.get(temp1).is_err()
            && arena.get_mut(temp1).is_err(),
        "popped handle marked vacant with bumped generation",
    )?;
    let reused = arena.insert(40);
    ensure(
        reused.slot == temp1.slot && reused.generation != temp1.generation,
        "freed slot reused with incremented generation",
    )?;
    let drained = arena.drain_all();
    ensure(
        drained.len() == 3 && arena.get(reused).is_err() && arena.get_mut(reused).is_err(),
        "drain_all collects live slots and marks slots vacant",
    )?;

    let clean5 = [RDouble::ONE; 5];
    let chunk_na = [
        RDouble::ONE,
        RDouble::ONE,
        RDouble::NA,
        RDouble::ONE,
        RDouble::ONE,
    ];
    let rem_na = [
        RDouble::ONE,
        RDouble::ONE,
        RDouble::ONE,
        RDouble::ONE,
        RDouble::NA,
    ];
    ensure(
        verify_dbl_slice_no_na(&[])
            && verify_dbl_slice_no_na(&clean5)
            && !verify_dbl_slice_no_na(&chunk_na)
            && !verify_dbl_slice_no_na(&rem_na),
        "verify_dbl_slice_no_na chunk and remainder branches",
    )
}

/// Sample vector handles allocated inside [`exhaustive_c23_kernel`].
struct SampleHandles {
    /// Allocated `double` vector handle.
    hd: RookHandle,
    /// Allocated `integer` vector handle.
    hi: RookHandle,
    /// Allocated `logical` vector handle.
    hl: RookHandle,
    /// Allocated `raw` vector handle.
    hr: RookHandle,
    /// Allocated `complex` vector handle.
    hz: RookHandle,
    /// Allocated `character` vector handle.
    hc: RookHandle,
    /// Allocated `list` vector handle.
    hlst: RookHandle,
}

/// Exercises all `rook_ffi_new_*` (including oversized limits) and `rook_ffi_scalar_*` functions.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
///
/// # Returns
/// Populated [`SampleHandles`] bundle.
///
/// # Safety
/// `ctx` must reference an active [`RookContext`].
unsafe fn exercise_c23_allocs_and_scalars(ctx: *mut RookContext) -> SampleHandles {
    let over = MAX_FFI_ALLOC_ELEMS.saturating_add(1);
    let mut d_out: *mut f64 = core::ptr::dangling_mut();
    let mut i_out: *mut i32 = core::ptr::dangling_mut();
    let mut r_out: *mut u8 = core::ptr::dangling_mut();
    let mut z_out: *mut RookFfiComplex = core::ptr::dangling_mut();
    // SAFETY: Valid `ctx` and local output pointers.
    unsafe {
        let _ = rook_ffi_new_dbl(ctx, over, &raw mut d_out);
        let _ = rook_ffi_new_int(ctx, over, &raw mut i_out);
        let _ = rook_ffi_new_lgl(ctx, over);
        let _ = rook_ffi_new_raw(ctx, over, &raw mut r_out);
        let _ = rook_ffi_new_cplx(ctx, over, &raw mut z_out);
        let _ = rook_ffi_new_chr(ctx, over);
        let _ = rook_ffi_new_list(ctx, over);
        rook_ffi_clear_error(ctx);

        let hd = rook_ffi_new_dbl(ctx, 2, &raw mut d_out);
        let _ = rook_ffi_new_dbl(ctx, 1, core::ptr::null_mut());
        let hi = rook_ffi_new_int(ctx, 2, &raw mut i_out);
        let _ = rook_ffi_new_int(ctx, 1, core::ptr::null_mut());
        let hl = rook_ffi_new_lgl(ctx, 2);
        let hr = rook_ffi_new_raw(ctx, 2, &raw mut r_out);
        let _ = rook_ffi_new_raw(ctx, 1, core::ptr::null_mut());
        let hz = rook_ffi_new_cplx(ctx, 2, &raw mut z_out);
        let _ = rook_ffi_new_cplx(ctx, 1, core::ptr::null_mut());
        let hc = rook_ffi_new_chr(ctx, 2);
        let hlst = rook_ffi_new_list(ctx, 2);

        let _ = rook_ffi_scalar_dbl(ctx, 3.25);
        let _ = rook_ffi_scalar_int(ctx, -9);
        let _ = rook_ffi_scalar_lgl(ctx, ROOK_FFI_LGL_NA);
        let _ = rook_ffi_scalar_lgl(ctx, ROOK_FFI_LGL_FALSE);
        let _ = rook_ffi_scalar_str(ctx, b"abc".as_ptr(), 3, false);
        let _ = rook_ffi_scalar_str(ctx, core::ptr::null(), 0, false);
        let _ = rook_ffi_scalar_str(ctx, core::ptr::null(), 0, true);
        let _ = rook_ffi_scalar_str(ctx, core::ptr::null(), 2, false);
        let _ = rook_ffi_scalar_str(ctx, [0xff_u8].as_ptr(), 1, false);
        rook_ffi_clear_error(ctx);
        SampleHandles {
            hd,
            hi,
            hl,
            hr,
            hz,
            hc,
            hlst,
        }
    }
}

/// Exercises `rook_ffi_ro_*_ptr`, `rook_ffi_rw_*_ptr`, logical elements, and UTF-8 string views.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `h` - Sample vector handles.
///
/// # Safety
/// `ctx` must reference an active [`RookContext`].
unsafe fn exercise_c23_ptrs_and_elements(ctx: *mut RookContext, h: &SampleHandles) {
    // SAFETY: Valid `ctx` and handles in `h`.
    unsafe {
        let _ = rook_ffi_ro_dbl_ptr(ctx, h.hd);
        let _ = rook_ffi_ro_dbl_ptr(ctx, h.hi);
        let _ = rook_ffi_ro_int_ptr(ctx, h.hi);
        let _ = rook_ffi_ro_int_ptr(ctx, h.hd);
        let _ = rook_ffi_ro_lgl_ptr(ctx, h.hl);
        let _ = rook_ffi_ro_lgl_ptr(ctx, h.hd);
        let _ = rook_ffi_ro_raw_ptr(ctx, h.hr);
        let _ = rook_ffi_ro_raw_ptr(ctx, h.hd);
        let _ = rook_ffi_ro_cplx_ptr(ctx, h.hz);
        let _ = rook_ffi_ro_cplx_ptr(ctx, h.hd);

        let _ = rook_ffi_rw_dbl_ptr(ctx, h.hd);
        let _ = rook_ffi_rw_dbl_ptr(ctx, h.hi);
        let _ = rook_ffi_rw_int_ptr(ctx, h.hi);
        let _ = rook_ffi_rw_int_ptr(ctx, h.hd);
        let _ = rook_ffi_rw_raw_ptr(ctx, h.hr);
        let _ = rook_ffi_rw_raw_ptr(ctx, h.hd);
        let _ = rook_ffi_rw_cplx_ptr(ctx, h.hz);
        let _ = rook_ffi_rw_cplx_ptr(ctx, h.hd);
        let _ = rook_ffi_compat_lgl_i32_ptr(ctx, h.hl);
        let _ = rook_ffi_compat_lgl_i32_ptr(ctx, h.hd);
        rook_ffi_clear_error(ctx);

        let _ = rook_ffi_set_lgl_elem(ctx, h.hl, 0, ROOK_FFI_LGL_TRUE);
        let _ = rook_ffi_set_lgl_elem(ctx, h.hl, 99, ROOK_FFI_LGL_TRUE);
        let mut view = RookFfiUtf8View::default();
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), h.hc, 0, core::ptr::null_mut());
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), h.hc, 0, &raw mut view);
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), h.hc, 99, &raw mut view);
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), h.hd, 0, &raw mut view);
        let _ = rook_ffi_str_utf8_view(ctx.cast_const(), RookHandle::NULL, 0, &raw mut view);
        let _ = rook_ffi_set_str_elem(ctx, h.hc, 0, b"hi".as_ptr(), 2, false);
        let _ = rook_ffi_set_str_elem(ctx, h.hc, 1, core::ptr::null(), 0, true);
        let _ = rook_ffi_set_str_elem(ctx, h.hc, 0, [0xff_u8].as_ptr(), 1, false);
        let _ = rook_ffi_set_str_elem(ctx, h.hc, 99, b"x".as_ptr(), 1, false);
    }
}

/// Exercises list accessors, object attributes (`names`, `dim`, `class`, custom), and environments.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `h` - Sample vector handles.
///
/// # Safety
/// `ctx` must reference an active [`RookContext`].
unsafe fn exercise_c23_lists_attrs_and_env(ctx: *mut RookContext, h: &SampleHandles) {
    // SAFETY: Valid `ctx` and handles in `h`.
    unsafe {
        let _ = rook_ffi_list_set(ctx, h.hlst, 0, h.hi);
        let _ = rook_ffi_list_set(ctx, h.hlst, 99, h.hi);
        let _ = rook_ffi_list_get(ctx, h.hlst, 0);
        let _ = rook_ffi_list_get(ctx, h.hlst, 99);
        let _ = rook_ffi_set_names(ctx, h.hd, h.hc);
        let _ = rook_ffi_get_names(ctx, h.hd);
        let _ = rook_ffi_set_dim(ctx, h.hd, h.hi);
        let _ = rook_ffi_get_dim(ctx, h.hd);
        let _ = rook_ffi_set_class(ctx, h.hd, h.hc);
        let _ = rook_ffi_get_class(ctx, h.hd);
        let _ = rook_ffi_get_attr(ctx, h.hd, core::ptr::null(), 0);
        let _ = rook_ffi_get_attr(ctx, h.hd, [0xff_u8].as_ptr(), 1);
        let _ = rook_ffi_get_attr(ctx, RookHandle::NULL, b"k".as_ptr(), 1);
        let _ = rook_ffi_set_attr(ctx, h.hd, core::ptr::null(), 0, h.hi);
        let _ = rook_ffi_set_attr(ctx, h.hd, [0xff_u8].as_ptr(), 1, h.hi);
        let _ = rook_ffi_set_attr(ctx, RookHandle::NULL, b"k".as_ptr(), 1, h.hi);

        let genv = rook_ffi_global_env(ctx);
        let mut env_out = RookHandle::NULL;
        let _ = rook_ffi_env_set(ctx, genv, b"v".as_ptr(), 1, h.hi);
        let _ = rook_ffi_env_set(ctx, genv, core::ptr::null(), 0, h.hi);
        let _ = rook_ffi_env_set(ctx, genv, [0xff_u8].as_ptr(), 1, h.hi);
        let _ = rook_ffi_env_set(ctx, h.hd, b"v".as_ptr(), 1, h.hi);
        let _ = rook_ffi_env_get(ctx, genv, b"v".as_ptr(), 1, true, &raw mut env_out);
        let _ = rook_ffi_env_get(ctx, genv, b"v".as_ptr(), 1, true, core::ptr::null_mut());
        let _ = rook_ffi_env_get(ctx, genv, core::ptr::null(), 0, true, &raw mut env_out);
        let _ = rook_ffi_env_get(ctx, genv, [0xff_u8].as_ptr(), 1, true, &raw mut env_out);
        let _ = rook_ffi_env_get(ctx, h.hd, b"v".as_ptr(), 1, true, &raw mut env_out);
    }
}

/// Exercises `rook_ffi_call_closure`, `rook_ffi_s4_*_slot`, and `rook_ffi_*extptr*` entrypoints.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `h` - Sample vector handles.
/// * `arg_count` - Kernel argument count.
/// * `arg_ptrs` - Kernel argument pointer.
///
/// # Safety
/// `ctx` and `(arg_ptrs, arg_count)` must be valid.
unsafe fn exercise_c23_closures_s4_and_extptr(
    ctx: *mut RookContext,
    h: &SampleHandles,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) {
    // SAFETY: Valid `ctx` and `(arg_ptrs, arg_count)` from test harness.
    unsafe {
        let mut call_out = RookHandle::NULL;
        let _ = rook_ffi_call_closure(ctx, h.hd, 0, core::ptr::null(), &raw mut call_out);
        let _ = rook_ffi_call_closure(ctx, h.hd, 0, core::ptr::null(), core::ptr::null_mut());
        let _ = rook_ffi_call_closure(ctx, h.hd, 1, core::ptr::null(), &raw mut call_out);
        if arg_count >= 3 && !arg_ptrs.is_null() {
            let clos_h = *arg_ptrs.add(1);
            let s4_h = *arg_ptrs.add(2);
            let _ = rook_ffi_call_closure(ctx, clos_h, 1, &raw const h.hi, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, b"x".as_ptr(), 1, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, b"x".as_ptr(), 1, core::ptr::null_mut());
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, core::ptr::null(), 0, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, s4_h, [0xff_u8].as_ptr(), 1, &raw mut call_out);
            let _ = rook_ffi_s4_get_slot(ctx, h.hd, b"x".as_ptr(), 1, &raw mut call_out);
            let _ = rook_ffi_s4_set_slot(ctx, s4_h, b"x".as_ptr(), 1, h.hd);
            let _ = rook_ffi_s4_set_slot(ctx, s4_h, core::ptr::null(), 0, h.hd);
            let _ = rook_ffi_s4_set_slot(ctx, s4_h, [0xff_u8].as_ptr(), 1, h.hd);
            let _ = rook_ffi_s4_set_slot(ctx, h.hd, b"x".as_ptr(), 1, h.hd);
        }

        let ext = rook_ffi_make_extptr(ctx, core::ptr::null_mut(), h.hi, h.hl, None);
        let _ = rook_ffi_make_extptr(
            ctx,
            core::ptr::null_mut(),
            RookHandle {
                slot: 777,
                generation: 1,
            },
            RookHandle::NULL,
            None,
        );
        let _ = rook_ffi_extptr_addr(ctx.cast_const(), ext);
        let _ = rook_ffi_extptr_tag(ctx, ext);
        let _ = rook_ffi_extptr_tag(ctx, h.hd);
        let _ = rook_ffi_extptr_prot(ctx, ext);
        let _ = rook_ffi_extptr_prot(ctx, h.hd);
        let _ = rook_ffi_extptr_clear(ctx, ext);
        let _ = rook_ffi_extptr_clear(ctx, h.hd);
    }
}

/// Exercises `rook_ffi_clone_value`, RAII pin scopes, and all `rook_compat_*` shim functions.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`] pointer.
/// * `h` - Sample vector handles.
///
/// # Returns
/// Surviving escaped [`RookHandle`].
///
/// # Safety
/// `ctx` must reference an active [`RookContext`].
unsafe fn exercise_c23_scopes_and_compat(ctx: *mut RookContext, h: &SampleHandles) -> RookHandle {
    // SAFETY: Valid `ctx` and handles in `h`.
    unsafe {
        let _ = rook_ffi_clone_value(ctx, h.hd);
        let _ = rook_ffi_clone_value(
            ctx,
            RookHandle {
                slot: 888,
                generation: 1,
            },
        );
        let sc = rook_ffi_scope_push(ctx);
        let tmp = rook_ffi_scalar_int(ctx, 123);
        let survived = rook_ffi_scope_pop(ctx, sc, tmp);
        let _ = rook_ffi_scope_pop(ctx, RookPinScope::INVALID, RookHandle::NULL);

        let prev_tls = rook_compat_enter_ctx(ctx);
        let _ = rook_compat_current_ctx();
        for ty in [
            COMPAT_REALSXP,
            COMPAT_INTSXP,
            COMPAT_LGLSXP,
            COMPAT_RAWSXP,
            COMPAT_CPLXSXP,
            COMPAT_STRSXP,
            COMPAT_VECSXP,
            999,
        ] {
            let _ = rook_compat_alloc_vector(ty, 2);
        }
        rook_ffi_clear_error(ctx);
        let _ = rook_compat_length(survived);
        let _ = rook_compat_xlength(survived);
        let _ = rook_compat_get_attrib_cstr(h.hd, core::ptr::null());
        let _ = rook_compat_get_attrib_cstr(h.hd, c"names".as_ptr());
        let _ = rook_compat_set_attrib_cstr(h.hd, core::ptr::null(), h.hc);
        let _ = rook_compat_set_attrib_cstr(h.hd, c"names".as_ptr(), h.hc);
        let _ = rook_compat_set_vector_elt(h.hlst, -1, h.hi);
        let _ = rook_compat_set_vector_elt(h.hlst, 0, h.hi);
        let _ = rook_compat_mk_string(core::ptr::null());
        let _ = rook_compat_mk_string(c"hello".as_ptr());
        rook_compat_error(core::ptr::null());
        rook_compat_error(c"custom".as_ptr());
        let _ = rook_ffi_ctx_has_error(ctx.cast_const());
        let _ = rook_ffi_last_status(ctx.cast_const());
        rook_ffi_clear_error(ctx);
        rook_compat_leave_ctx(prev_tls);
        survived
    }
}

/// Kernel exercising every `rook_ffi_*` and `rook_compat_*` entrypoint against [`MockSessionPort`].
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `arg_count` - Argument count.
/// * `arg_ptrs` - Argument handle pointer.
///
/// # Returns
/// Escaped [`RookHandle`].
///
/// # Safety
/// Test harness passes valid `ctx` and `arg_ptrs`.
pub(super) unsafe extern "C" fn exhaustive_c23_kernel(
    ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: Test kernel exercises every valid, mismatch, and error branch deterministically.
    unsafe {
        let first = if arg_count > 0 && !arg_ptrs.is_null() {
            *arg_ptrs
        } else {
            RookHandle::NULL
        };
        let _ = rook_ffi_handle_is_valid(ctx.cast_const(), first);
        let _ = rook_ffi_handle_type(ctx.cast_const(), RookHandle::NULL);
        let _ = rook_ffi_handle_type(ctx.cast_const(), first);
        let _ = rook_ffi_handle_type(
            ctx.cast_const(),
            RookHandle {
                slot: 999,
                generation: 1,
            },
        );
        let _ = rook_ffi_handle_len(ctx.cast_const(), RookHandle::NULL);
        let _ = rook_ffi_handle_len(ctx.cast_const(), first);
        let _ = rook_ffi_cow_refcount(ctx.cast_const(), first);
        let _ = rook_ffi_is_no_na_dbl(ctx.cast_const(), first);

        let handles = exercise_c23_allocs_and_scalars(ctx);
        exercise_c23_ptrs_and_elements(ctx, &handles);
        exercise_c23_lists_attrs_and_env(ctx, &handles);
        exercise_c23_closures_s4_and_extptr(ctx, &handles, arg_count, arg_ptrs);
        exercise_c23_scopes_and_compat(ctx, &handles)
    }
}

/// Kernel returning a popped stale handle to test `invoke_handle_kernel`'s stale-return guard.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `_argc` - Unused.
/// * `_argv` - Unused.
///
/// # Returns
/// Stale popped [`RookHandle`].
///
/// # Safety
/// Valid `ctx` passed by harness.
unsafe extern "C" fn stale_return_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid.
    unsafe {
        let sc = rook_ffi_scope_push(ctx);
        let dead = rook_ffi_scalar_int(ctx, 1);
        let _ = rook_ffi_scope_pop(ctx, sc, RookHandle::NULL);
        dead
    }
}

/// Kernel calling `rook_ffi_raise_error` with both empty and non-empty messages.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `argc` - Mode selector (`0` -> empty msg, `> 0` -> UTF-8 msg).
/// * `_argv` - Unused.
///
/// # Returns
/// [`RookHandle::NULL`].
///
/// # Safety
/// Valid `ctx` passed by harness.
unsafe extern "C" fn error_raising_kernel(
    ctx: *mut RookContext,
    argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: `ctx` is valid.
    unsafe {
        if argc == 0 {
            rook_ffi_raise_error(ctx, core::ptr::null(), 0);
        } else {
            rook_ffi_raise_error(ctx, b"boom".as_ptr(), 4);
        }
        RookHandle::NULL
    }
}

/// Kernel returning `RookHandle::NULL` cleanly and testing nested compatibility contexts.
///
/// # Arguments
/// * `ctx` - Active [`RookContext`].
/// * `_argc` - Unused count.
/// * `_argv` - Unused handles.
///
/// # Returns
/// [`RookHandle::NULL`].
///
/// # Safety
/// Valid `ctx` passed by harness.
unsafe extern "C" fn null_return_kernel(
    ctx: *mut RookContext,
    _argc: usize,
    _argv: *const RookHandle,
) -> RookHandle {
    // SAFETY: Tests out-of-order scope_pop, zero-len non-null raise_error, and nested compat enter/leave.
    unsafe {
        let s1 = rook_ffi_scope_push(ctx);
        let s2 = rook_ffi_scope_push(ctx);
        let _ = rook_ffi_scope_pop(ctx, s1, RookHandle::NULL);
        rook_ffi_raise_error(ctx, b"empty".as_ptr(), 0);
        rook_ffi_clear_error(ctx);
        let _ = rook_ffi_scope_pop(ctx, s2, RookHandle::NULL);
        let _ = rook_ffi_scope_pop(ctx, s1, RookHandle::NULL);
        let p1 = rook_compat_enter_ctx(ctx);
        let p2 = rook_compat_enter_ctx(ctx);
        let _ = std::thread::spawn(|| {
            let pt = rook_compat_enter_ctx(core::ptr::null_mut());
            let _ = rook_compat_current_ctx();
            rook_compat_leave_ctx(pt);
        })
        .join();
        rook_compat_leave_ctx(p2);
        rook_compat_leave_ctx(p1);
        RookHandle::NULL
    }
}

/// Calls handle-metadata, scope, and slice-pointer functions against a null or inactive `ptr`.
///
/// # Arguments
/// * `ptr` - Null or inactive `*mut RookContext`.
///
/// # Safety
/// `ptr` must be either null or point to a valid [`RookContext`].
unsafe fn exercise_null_or_inactive_handles_and_ptrs(ptr: *mut RookContext) {
    let cptr = ptr.cast_const();
    let sample = RookHandle {
        slot: 1,
        generation: 1,
    };
    // SAFETY: `ptr` is null or a valid inactive stack `RookContext`.
    unsafe {
        let _ = rook_ffi_handle_is_valid(cptr, RookHandle::NULL);
        let _ = rook_ffi_last_status(cptr);
        rook_ffi_raise_error(ptr, core::ptr::null(), 0);
        rook_ffi_clear_error(ptr);
        let _ = rook_ffi_ctx_has_error(cptr);
        let _ = rook_ffi_scope_push(ptr);
        let _ = rook_ffi_scope_pop(ptr, RookPinScope::INVALID, RookHandle::NULL);
        let _ = rook_ffi_clone_value(ptr, RookHandle::NULL);
        let _ = rook_ffi_handle_type(cptr, sample);
        let _ = rook_ffi_handle_len(cptr, sample);
        let _ = rook_ffi_cow_refcount(cptr, RookHandle::NULL);
        let _ = rook_ffi_is_no_na_dbl(cptr, RookHandle::NULL);
        let _ = rook_ffi_ro_dbl_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_ro_int_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_ro_lgl_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_ro_raw_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_ro_cplx_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_rw_dbl_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_rw_int_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_rw_raw_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_rw_cplx_ptr(ptr, RookHandle::NULL);
        let _ = rook_ffi_compat_lgl_i32_ptr(ptr, RookHandle::NULL);
    }
}

/// Calls vector-allocation, attribute, environment, closure, S4, and `ExternalPtr` functions on `ptr`.
///
/// # Arguments
/// * `ptr` - Null or inactive `*mut RookContext`.
///
/// # Safety
/// `ptr` must be either null or point to a valid [`RookContext`].
unsafe fn exercise_null_or_inactive_allocs_and_objects(ptr: *mut RookContext) {
    let cptr = ptr.cast_const();
    // SAFETY: `ptr` is null or a valid inactive stack `RookContext`.
    unsafe {
        let _ = rook_ffi_new_dbl(ptr, 1, core::ptr::null_mut());
        let _ = rook_ffi_new_int(ptr, 1, core::ptr::null_mut());
        let _ = rook_ffi_new_lgl(ptr, 1);
        let _ = rook_ffi_set_lgl_elem(ptr, RookHandle::NULL, 0, 0);
        let _ = rook_ffi_new_raw(ptr, 1, core::ptr::null_mut());
        let _ = rook_ffi_new_cplx(ptr, 1, core::ptr::null_mut());
        let _ = rook_ffi_new_chr(ptr, 1);
        let _ = rook_ffi_new_list(ptr, 1);
        let _ = rook_ffi_scalar_dbl(ptr, 1.0);
        let _ = rook_ffi_scalar_int(ptr, 1);
        let _ = rook_ffi_scalar_lgl(ptr, 0);
        let _ = rook_ffi_scalar_str(ptr, core::ptr::null(), 0, true);
        let mut v = RookFfiUtf8View::default();
        let _ = rook_ffi_str_utf8_view(cptr, RookHandle::NULL, 0, &raw mut v);
        let _ = rook_ffi_set_str_elem(ptr, RookHandle::NULL, 0, core::ptr::null(), 0, true);
        let _ = rook_ffi_list_get(ptr, RookHandle::NULL, 0);
        let _ = rook_ffi_list_set(ptr, RookHandle::NULL, 0, RookHandle::NULL);
        let _ = rook_ffi_get_names(ptr, RookHandle::NULL);
        let _ = rook_ffi_set_names(ptr, RookHandle::NULL, RookHandle::NULL);
        let _ = rook_ffi_get_dim(ptr, RookHandle::NULL);
        let _ = rook_ffi_set_dim(ptr, RookHandle::NULL, RookHandle::NULL);
        let _ = rook_ffi_get_class(ptr, RookHandle::NULL);
        let _ = rook_ffi_set_class(ptr, RookHandle::NULL, RookHandle::NULL);
        let _ = rook_ffi_global_env(ptr);
        let mut out = RookHandle::NULL;
        let _ = rook_ffi_env_get(ptr, RookHandle::NULL, b"a".as_ptr(), 1, true, &raw mut out);
        let _ = rook_ffi_env_set(ptr, RookHandle::NULL, b"a".as_ptr(), 1, RookHandle::NULL);
        let _ = rook_ffi_call_closure(ptr, RookHandle::NULL, 0, core::ptr::null(), &raw mut out);
        let _ = rook_ffi_s4_get_slot(ptr, RookHandle::NULL, b"a".as_ptr(), 1, &raw mut out);
        let _ = rook_ffi_s4_set_slot(ptr, RookHandle::NULL, b"a".as_ptr(), 1, RookHandle::NULL);
        let _ = rook_ffi_make_extptr(
            ptr,
            core::ptr::null_mut(),
            RookHandle::NULL,
            RookHandle::NULL,
            None,
        );
        let _ = rook_ffi_extptr_addr(cptr, RookHandle::NULL);
        let _ = rook_ffi_extptr_clear(ptr, RookHandle::NULL);
        let _ = rook_ffi_extptr_tag(ptr, RookHandle::NULL);
        let _ = rook_ffi_extptr_prot(ptr, RookHandle::NULL);
    }
}

/// Exercises every null and inactive context guard across all exported `rook_ffi_*` entrypoints.
#[test]
fn c23_null_and_inactive_context_guards_cover_all_branches() -> RookResult<()> {
    let mut inactive = RookContext::inactive();
    ensure(format!("{inactive:?}").contains("RookContext"), "Debug")?;
    let inact_ptr = &raw mut inactive;
    // SAFETY: Null and valid stack `RookContext` pointers tested deterministically.
    unsafe {
        for ptr in [core::ptr::null_mut::<RookContext>(), inact_ptr] {
            exercise_null_or_inactive_handles_and_ptrs(ptr);
            exercise_null_or_inactive_allocs_and_objects(ptr);
        }
    }
    Ok(())
}

/// Exercises active `C23` kernel invocation, stale-return detection, and `sync_dirty_buffers` errors.
#[test]
fn c23_active_kernels_and_error_surfaces_cover_all_branches() -> RookResult<()> {
    let mut mock = MockSessionPort::new();
    let a0 = mock.arena.insert((RookFfiTypeTag::Double, 3_000_000_000));
    let a1 = mock.arena.insert((RookFfiTypeTag::Closure, 1));
    let a2 = mock.arena.insert((RookFfiTypeTag::S4, 1));
    let ret = invoke_handle_kernel(&mut mock, exhaustive_c23_kernel, &[a0, a1, a2])?;
    ensure(!ret.is_null(), "exhaustive C23 kernel succeeded")?;
    let null_ret = invoke_handle_kernel(&mut mock, null_return_kernel, &[])?;
    ensure(null_ret.is_null(), "null return kernel succeeded")?;
    let _ = invoke_handle_kernel(&mut mock, exhaustive_c23_kernel, &[])?;
    ensure(
        invoke_handle_kernel(&mut mock, stale_return_kernel, &[]).is_err()
            && invoke_handle_kernel(&mut mock, error_raising_kernel, &[]).is_err()
            && invoke_handle_kernel(&mut mock, error_raising_kernel, &[a0]).is_err(),
        "stale return and raised errors surface as RookError",
    )?;
    mock.fail_sync = true;
    ensure(
        invoke_handle_kernel(&mut mock, exhaustive_c23_kernel, &[]).is_err(),
        "sync_dirty_buffers failure propagated",
    )?;

    let fc_h = ForeignCallable::new_handle("kern_h", Some(2), exhaustive_c23_kernel);
    ensure(
        format!("{fc_h:?}").contains("handle"),
        "ForeignCallable handle Debug",
    )
}
