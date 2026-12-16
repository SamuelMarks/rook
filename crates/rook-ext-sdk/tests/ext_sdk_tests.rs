// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! 100% branch-coverage unit tests for `rook-ext-sdk` (`ExtContext`, `run_ext_kernel`, `DllRoutineBuilder`).
#![allow(clippy::too_many_lines, clippy::transmutes_expressible_as_ptr_casts)]

use core::ffi::c_void;
use rook_core::{AltRepClassId, FileId, RLogical};
use rook_error::{RookError, RookResult, ensure};
use rook_eval::RSession;
use rook_ext_sdk::{
    DllRoutineBuilder, ExtContext, ROOK_COMPAT_API_H_SOURCE, ROOK_EXT_H_SOURCE, check_ffi_status,
    run_ext_kernel,
};
use rook_rt::{
    FfiHandleArena, FfiSessionPort, ForeignCallable, RookContext, RookDllRegistrar,
    RookExtPtrFinalizerFn, RookFfiComplex, RookFfiStatus, RookFfiTypeTag, RookFfiUtf8View,
    RookHandle, RookPinScope, Sortedness, invoke_handle_kernel, u64_to_f64_lossless_hi_lo,
};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Deterministic drop counter for boxed Rust [`RustModelState`] finalizers.
static RUST_BOX_DROPS: AtomicUsize = AtomicUsize::new(0);

/// Sample Rust state wrapped inside an `ExternalPtr` via [`ExtContext::make_boxed_extptr`].
struct RustModelState {
    /// Stored model weight.
    weight: f64,
}

impl Drop for RustModelState {
    /// Increments [`RUST_BOX_DROPS`] deterministically when finalized.
    fn drop(&mut self) {
        let _ = RUST_BOX_DROPS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Foreign `get_f64` callback reading [`RustModelState::weight`] + `idx_0`.
///
/// # Arguments
/// * `state` - Const pointer to boxed [`RustModelState`].
/// * `idx_0` - Zero-based element index.
/// * `out_val` - Output `f64` pointer.
///
/// # Returns
/// [`RookFfiStatus::Ok`].
///
/// # Safety
/// `state` must point to a live [`RustModelState`] and `out_val` to a writable `f64`.
unsafe extern "C" fn sdk_altrep_get_f64(
    state: *const c_void,
    idx_0: u64,
    out_val: *mut f64,
) -> RookFfiStatus {
    // SAFETY: `make_boxed_altrep` passes a valid `Box<RustModelState>` pointer.
    let w = unsafe { (*state.cast::<RustModelState>()).weight };
    // SAFETY: Caller passes a valid `&mut f64`.
    unsafe { *out_val = w + u64_to_f64_lossless_hi_lo(idx_0) };
    RookFfiStatus::Ok
}

/// Comprehensive `rook-ext-sdk` kernel exercising every `ExtContext` method on valid & invalid inputs.
///
/// # Arguments
/// * `raw_ctx` - Active [`RookContext`] pointer.
/// * `arg_count` - Argument count.
/// * `arg_ptrs` - Argument handle array.
///
/// # Returns
/// Output [`RookHandle`].
///
/// # Safety
/// Invoked by `rook-eval` with valid context and handles.
unsafe extern "C" fn sdk_showcase_kernel(
    raw_ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from `rook-eval` handle bridge.
    unsafe {
        run_ext_kernel(raw_ctx, arg_count, arg_ptrs, &mut |ctx, args| {
            let _ = ctx.as_raw_ptr();
            let mode = if let Some(&m) = args.first() {
                ctx.ro_int_slice(m)?.first().copied().unwrap_or(0)
            } else {
                0
            };
            if mode == -1 {
                // Error inside `with_scope` to verify automatic scope unwinding on `Err`!
                return ctx.with_scope(&mut |inner| {
                    let _tmp = inner.scalar_int(99);
                    Err(RookError::Runtime {
                        message: "intentional sdk error".to_owned(),
                        span: None,
                    })
                });
            }

            ctx.with_scope(&mut |sc| {
                // Empty and non-empty allocations & slices across all atomic types
                let d0 = sc.alloc_dbl_with(0, &mut |_| {})?;
                let d2 = sc.alloc_dbl_with(2, &mut |s| {
                    s.copy_from_slice(&[2.5, 7.5]);
                })?;
                ensure(
                    sc.is_valid(d2)
                        && sc.type_of(d2) == RookFfiTypeTag::Double
                        && sc.len_of(d0) == 0
                        && sc.len_of(d2) == 2
                        && sc.cow_refcount(d2) == 1
                        && !sc.is_no_na_dbl(d0)
                        && sc.ro_dbl_slice(d0)?.is_empty()
                        && sc.rw_dbl_slice(d0)?.is_empty(),
                    "double empty & non-empty",
                )?;
                if let Some(first_d) = sc.rw_dbl_slice(d2)?.first_mut() {
                    *first_d = 10.0;
                }
                let check_d0 = sc.ro_dbl_slice(d2)?.first().copied().unwrap_or(0.0);
                ensure((check_d0 - 10.0).abs() < 1e-12, "rw_dbl")?;

                let i0 = sc.alloc_int_with(0, &mut |_| {})?;
                let i2 = sc.alloc_int_with(2, &mut |s| {
                    s.copy_from_slice(&[3, 4]);
                })?;
                if let Some(sec_i) = sc.rw_int_slice(i2)?.get_mut(1) {
                    *sec_i = 9;
                }
                ensure(
                    sc.ro_int_slice(i0)?.is_empty()
                        && sc.rw_int_slice(i0)?.is_empty()
                        && sc.ro_int_slice(i2)? == [3, 9],
                    "int empty & non-empty",
                )?;

                let l0 = sc.alloc_lgl_from_slice(&[])?;
                let l2 = sc.alloc_lgl_from_slice(&[RLogical::True, RLogical::Na])?;
                ensure(
                    sc.ro_lgl_slice(l0)?.is_empty() && sc.ro_lgl_slice(l2)?.len() == 2,
                    "lgl slices",
                )?;

                let r0 = sc.alloc_raw_from_slice(&[])?;
                let r2 = sc.alloc_raw_from_slice(&[0xaa, 0xbb])?;
                if let Some(first_r) = sc.rw_raw_slice(r2)?.first_mut() {
                    *first_r = 0xcc;
                }
                ensure(
                    sc.ro_raw_slice(r0)?.is_empty()
                        && sc.rw_raw_slice(r0)?.is_empty()
                        && sc.ro_raw_slice(r2)?.first().copied() == Some(0xcc),
                    "raw slices",
                )?;

                let z0 = sc.alloc_cplx_from_slice(&[])?;
                let z1 = sc.alloc_cplx_from_slice(&[RookFfiComplex { re: 3.0, im: 4.0 }])?;
                if let Some(first_z) = sc.rw_cplx_slice(z1)?.first_mut() {
                    first_z.re = 6.0;
                }
                let cplx_real0 = sc.ro_cplx_slice(z1)?.first().map_or(0.0, |zv| zv.re);
                ensure(
                    sc.ro_cplx_slice(z0)?.is_empty()
                        && sc.rw_cplx_slice(z0)?.is_empty()
                        && (cplx_real0 - 6.0).abs() < 1e-12,
                    "cplx slices",
                )?;

                // Type mismatch branches on all slice helpers
                ensure(
                    sc.ro_dbl_slice(i2).is_err()
                        && sc.rw_dbl_slice(i2).is_err()
                        && sc.ro_int_slice(d2).is_err()
                        && sc.rw_int_slice(d2).is_err()
                        && sc.ro_lgl_slice(d2).is_err()
                        && sc.ro_raw_slice(d2).is_err()
                        && sc.rw_raw_slice(d2).is_err()
                        && sc.ro_cplx_slice(d2).is_err()
                        && sc.rw_cplx_slice(d2).is_err(),
                    "slice type-mismatch branches",
                )?;

                // Character, scalars, clone, list, attributes
                let ch = sc.alloc_chr_from_slice(&[Some("alpha"), Some(""), None])?;
                ensure(
                    sc.str_elem(ch, 0)? == Some("alpha")
                        && sc.str_elem(ch, 1)? == Some("")
                        && sc.str_elem(ch, 2)?.is_none()
                        && sc.str_elem(ch, 99).is_err(),
                    "str_elem views",
                )?;
                let sd = sc.scalar_dbl(1.0);
                let si = sc.scalar_int(2);
                let sl = sc.scalar_lgl(RLogical::False);
                let ss1 = sc.scalar_str(Some("tag_val"));
                let ss_na = sc.scalar_str(None);
                let dup = sc.clone_handle(sd);

                let lst = sc.alloc_list_from_slice(&[sd, si, sl, ss1, ss_na, dup])?;
                ensure(
                    !sc.list_get(lst, 0)?.is_null()
                        && sc.list_get(lst, 99).is_err()
                        && sc.list_get(sd, 0).is_err(),
                    "list_get & bounds",
                )?;

                let nm = sc.alloc_chr_from_slice(&[Some("a"), Some("b")])?;
                let dm = sc.alloc_int_with(2, &mut |s| {
                    s.copy_from_slice(&[1, 2]);
                })?;
                let cls = sc.scalar_str(Some("my_mat"));
                sc.set_attr(d2, "names", nm)?;
                sc.set_attr(d2, "dim", dm)?;
                sc.set_attr(d2, "class", cls)?;
                sc.set_attr(d2, "note", ss1)?;
                ensure(
                    !sc.get_attr(d2, "names").is_null()
                        && !sc.get_attr(d2, "dim").is_null()
                        && !sc.get_attr(d2, "class").is_null()
                        && !sc.get_attr(d2, "note").is_null(),
                    "get/set names, dim, class, custom attr",
                )?;

                // GlobalEnv, closure call, S4 slots, and Rust Box<T> ExternalPtr
                let genv = sc.global_env();
                sc.env_set(genv, "sdk_var", si)?;
                let got_var = sc.env_get(genv, "sdk_var", false)?;
                ensure(sc.ro_int_slice(got_var)? == [2], "env_get/set")?;

                let r_fn = sc.env_get(genv, "sdk_cb", true)?;
                let cb0_fn = sc.env_get(genv, "sdk_cb0", true)?;
                let cb_empty = sc.call_closure(cb0_fn, &[])?;
                let cb_res = sc.call_closure(r_fn, &[si])?;
                ensure(
                    sc.ro_int_slice(cb_empty)? == [77] && sc.ro_int_slice(cb_res)? == [20],
                    "call_closure 0-arg and 1-arg",
                )?;

                if let Some(&s4_h) = args.get(1) {
                    let cur = sc.s4_get_slot(s4_h, "v")?;
                    let cur_v = sc.ro_dbl_slice(cur)?.first().copied().unwrap_or(0.0);
                    let doubled = sc.scalar_dbl(cur_v * 2.0);
                    sc.s4_set_slot(s4_h, "v", doubled)?;
                }

                // Boxed Rust `ExternalPtr` lifecycle (create, borrow, clear, borrow-after-clear error)
                let bad_tag = RookHandle {
                    slot: 999,
                    generation: 1,
                };
                ensure(
                    sc.make_boxed_extptr(RustModelState { weight: 1.0 }, bad_tag, RookHandle::NULL)
                        .is_err(),
                    "failed make_boxed_extptr reclaims Box without leak",
                )?;
                let ext = sc.make_boxed_extptr(RustModelState { weight: 42.0 }, ss1, si)?;
                ensure(
                    sc.borrow_boxed_extptr::<RustModelState>(sd).is_err(),
                    "non-extptr borrow rejected",
                )?;
                let borrowed = sc.borrow_boxed_extptr::<RustModelState>(ext)?;
                ensure(
                    (borrowed.weight - 42.0).abs() < 1e-12,
                    "borrow_boxed_extptr",
                )?;
                let (t_out, p_out) = sc.clear_extptr_and_meta(ext)?;
                ensure(!t_out.is_null() && !p_out.is_null(), "tag & prot preserved")?;
                ensure(
                    sc.borrow_boxed_extptr::<RustModelState>(ext).is_err(),
                    "cleared extptr borrow rejected",
                )?;

                // Boxed Rust `AltRep` lifecycle (`register_altrep_class`, `make_boxed_altrep`, `is_altrep`, `altrep_class_id`)
                ensure(
                    sc.register_altrep_class(
                        "",
                        "sdkpkg",
                        RookFfiTypeTag::Double,
                        true,
                        Sortedness::Increasing,
                        Some(sdk_altrep_get_f64),
                        None,
                    )
                    .is_err(),
                    "empty AltRep class name rejected",
                )?;
                let alt_cid = sc.register_altrep_class(
                    "sdk_alt",
                    "sdkpkg",
                    RookFfiTypeTag::Double,
                    true,
                    Sortedness::Increasing,
                    Some(sdk_altrep_get_f64),
                    None,
                )?;
                let bad_alt_cid = AltRepClassId::from_raw(999).unwrap_or(AltRepClassId::MIN);
                ensure(
                    sc.make_boxed_altrep(bad_alt_cid, 3, RustModelState { weight: 9.0 })
                        .is_err(),
                    "failed make_boxed_altrep reclaims Box without leak",
                )?;
                let alt_h = sc.make_boxed_altrep(alt_cid, 3, RustModelState { weight: 5.0 })?;
                ensure(
                    sc.is_altrep(alt_h)
                        && !sc.is_altrep(sd)
                        && sc.altrep_class_id(alt_h) == alt_cid.raw()
                        && sc.altrep_class_id(sd) == 0,
                    "ExtContext AltRep predicates and class id match",
                )?;
                sc.env_set(genv, "sdk_alt_vec", alt_h)?;

                // Error propagation branches across `alloc_list_from_slice`, `env_get`, `call_closure`, `s4_get_slot`, and `clear_extptr_and_meta`
                ensure(
                    sc.alloc_list_from_slice(&[bad_tag]).is_err()
                        && sc
                            .env_get(genv, "definitely_unbound_sdk_sym", false)
                            .is_err()
                        && sc.call_closure(sd, &[]).is_err()
                        && sc.s4_get_slot(sd, "v").is_err()
                        && sc.clear_extptr_and_meta(sd).is_err(),
                    "ExtContext error branches return Err cleanly",
                )?;

                // Oversized allocation branches
                let huge = usize::try_from(rook_rt::MAX_FFI_ALLOC_ELEMS.saturating_add(1))
                    .unwrap_or(usize::MAX);
                ensure(
                    sc.alloc_dbl_with(huge, &mut |_| {}).is_err()
                        && sc.alloc_int_with(huge, &mut |_| {}).is_err(),
                    "oversized alloc_dbl_with / alloc_int_with rejected",
                )?;

                Ok(d2)
            })
        })
    }
}

/// Minimal mock [`FfiSessionPort`] returning invalid UTF-8 bytes `[0xff]` to test `ExtContext::str_elem` decode failure.
struct InvalidUtf8MockPort {
    /// Arena storing mock character handle.
    arena: FfiHandleArena<()>,
    /// Invalid UTF-8 byte buffer.
    bad_bytes: [u8; 1],
}

impl FfiSessionPort for InvalidUtf8MockPort {
    /// Checks handle liveness.
    ///
    /// # Arguments
    /// * `h` - Handle.
    ///
    /// # Returns
    /// `true` if live.
    fn handle_is_valid(&self, h: RookHandle) -> bool {
        self.arena.contains(h)
    }
    /// Returns `Character`.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `Ok(RookFfiTypeTag::Character)`.
    ///
    /// # Errors
    /// Infallible mock.
    fn handle_type(&self, _h: RookHandle) -> RookResult<RookFfiTypeTag> {
        Ok(RookFfiTypeTag::Character)
    }
    /// Returns `1`.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `Ok(1)`.
    ///
    /// # Errors
    /// Infallible mock.
    fn handle_len(&self, _h: RookHandle) -> RookResult<u64> {
        Ok(1)
    }
    /// Returns `1`.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `Ok(1)`.
    ///
    /// # Errors
    /// Infallible mock.
    fn cow_refcount(&self, _h: RookHandle) -> RookResult<u32> {
        Ok(1)
    }
    /// Returns `false`.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `Ok(false)`.
    ///
    /// # Errors
    /// Infallible mock.
    fn is_no_na_dbl(&self, _h: RookHandle) -> RookResult<bool> {
        Ok(false)
    }
    /// Pushes scope.
    ///
    /// # Returns
    /// Scope token.
    fn scope_push(&mut self) -> RookPinScope {
        self.arena.scope_push()
    }
    /// Pops scope.
    ///
    /// # Arguments
    /// * `s` - Scope.
    /// * `e` - Escape handle.
    ///
    /// # Returns
    /// Escaped handle.
    ///
    /// # Errors
    /// Propagates scope errors.
    fn scope_pop(&mut self, s: RookPinScope, e: RookHandle) -> RookResult<RookHandle> {
        Ok(self.arena.scope_pop(s, e)?.0)
    }
    /// Returns `h`.
    ///
    /// # Arguments
    /// * `h` - Handle.
    ///
    /// # Returns
    /// `Ok(h)`.
    ///
    /// # Errors
    /// Infallible mock.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle> {
        Ok(h)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn ro_dbl_ptr(&mut self, _h: RookHandle) -> RookResult<*const f64> {
        Ok(core::ptr::null())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn ro_int_ptr(&mut self, _h: RookHandle) -> RookResult<*const i32> {
        Ok(core::ptr::null())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn ro_lgl_ptr(&mut self, _h: RookHandle) -> RookResult<*const u8> {
        Ok(core::ptr::null())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn ro_raw_ptr(&mut self, _h: RookHandle) -> RookResult<*const u8> {
        Ok(core::ptr::null())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn ro_cplx_ptr(&mut self, _h: RookHandle) -> RookResult<*const RookFfiComplex> {
        Ok(core::ptr::null())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn rw_dbl_ptr(&mut self, _h: RookHandle) -> RookResult<*mut f64> {
        Ok(core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn rw_int_ptr(&mut self, _h: RookHandle) -> RookResult<*mut i32> {
        Ok(core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn rw_raw_ptr(&mut self, _h: RookHandle) -> RookResult<*mut u8> {
        Ok(core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn rw_cplx_ptr(&mut self, _h: RookHandle) -> RookResult<*mut RookFfiComplex> {
        Ok(core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn compat_lgl_i32_ptr(&mut self, _h: RookHandle) -> RookResult<*mut i32> {
        Ok(core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null pair.
    fn new_dbl(&mut self, _len: usize) -> (RookHandle, *mut f64) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null pair.
    fn new_int(&mut self, _len: usize) -> (RookHandle, *mut i32) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null.
    fn new_lgl(&mut self, _len: usize) -> RookHandle {
        RookHandle::NULL
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    /// * `_v` - Value.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn set_lgl_elem(&mut self, _h: RookHandle, _i: usize, _v: RLogical) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null pair.
    fn new_raw(&mut self, _len: usize) -> (RookHandle, *mut u8) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null pair.
    fn new_cplx(&mut self, _len: usize) -> (RookHandle, *mut RookFfiComplex) {
        (RookHandle::NULL, core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null.
    fn new_chr(&mut self, _len: usize) -> RookHandle {
        RookHandle::NULL
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_len` - Length.
    ///
    /// # Returns
    /// Null.
    fn new_list(&mut self, _len: usize) -> RookHandle {
        RookHandle::NULL
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_t` - Text.
    ///
    /// # Returns
    /// Null.
    fn scalar_str(&mut self, _t: Option<&str>) -> RookHandle {
        RookHandle::NULL
    }
    /// Returns `[0xff]` invalid UTF-8 view!
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_idx` - Index.
    ///
    /// # Returns
    /// Invalid UTF-8 [`RookFfiUtf8View`].
    ///
    /// # Errors
    /// Infallible mock.
    fn str_utf8_view(&self, _h: RookHandle, _idx: usize) -> RookResult<RookFfiUtf8View> {
        Ok(RookFfiUtf8View {
            ptr: self.bad_bytes.as_ptr(),
            len: 1,
            is_na: false,
        })
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    /// * `_t` - Text.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn set_str_elem(&mut self, _h: RookHandle, _i: usize, _t: Option<&str>) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn list_get(&mut self, _h: RookHandle, _i: usize) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_i` - Index.
    /// * `_e` - Elem.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn list_set(&mut self, _h: RookHandle, _i: usize, _e: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_n` - Name.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn get_attr(&mut self, _h: RookHandle, _n: &str) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    /// * `_n` - Name.
    /// * `_v` - Val.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn set_attr(&mut self, _h: RookHandle, _n: &str, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Returns
    /// Null.
    fn global_env(&mut self) -> RookHandle {
        RookHandle::NULL
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_e` - Env.
    /// * `_s` - Sym.
    /// * `_inh` - Inherits.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn env_get(&mut self, _e: RookHandle, _s: &str, _inh: bool) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_e` - Env.
    /// * `_s` - Sym.
    /// * `_v` - Val.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn env_set(&mut self, _e: RookHandle, _s: &str, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_f` - Fun.
    /// * `_a` - Args.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn call_closure(&mut self, _f: RookHandle, _a: &[RookHandle]) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_s` - S4.
    /// * `_n` - Name.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn s4_get_slot(&mut self, _s: RookHandle, _n: &str) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_s` - S4.
    /// * `_n` - Name.
    /// * `_v` - Val.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn s4_set_slot(&mut self, _s: RookHandle, _n: &str, _v: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_a` - Addr.
    /// * `_t` - Tag.
    /// * `_p` - Prot.
    /// * `_f` - Fin.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn make_extptr(
        &mut self,
        _a: *mut c_void,
        _t: RookHandle,
        _p: RookHandle,
        _f: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn extptr_addr(&self, _h: RookHandle) -> RookResult<*mut c_void> {
        Ok(core::ptr::null_mut())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn extptr_clear(&mut self, _h: RookHandle) -> RookResult<()> {
        Ok(())
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn extptr_tag(&mut self, _h: RookHandle) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// Null.
    ///
    /// # Errors
    /// Infallible mock.
    fn extptr_prot(&mut self, _h: RookHandle) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused mock `register_altrep_class`.
    ///
    /// # Arguments
    /// * `_class_name` - Class name.
    /// * `_package_name` - Package name.
    /// * `_vtable` - Foreign vtable.
    ///
    /// # Returns
    /// Minimum [`rook_core::AltRepClassId`].
    ///
    /// # Errors
    /// Infallible mock.
    fn register_altrep_class(
        &mut self,
        _class_name: &str,
        _package_name: &str,
        _vtable: rook_rt::RookAltRepClassVtable,
    ) -> RookResult<rook_core::AltRepClassId> {
        Ok(rook_core::AltRepClassId::MIN)
    }
    /// Unused mock `make_altrep`.
    ///
    /// # Arguments
    /// * `_class_id` - Class id.
    /// * `_len` - Length.
    /// * `_state_addr` - State address.
    /// * `_state_finalizer` - Finalizer.
    ///
    /// # Returns
    /// Null handle.
    ///
    /// # Errors
    /// Infallible mock.
    fn make_altrep(
        &mut self,
        _class_id: rook_core::AltRepClassId,
        _len: u64,
        _state_addr: usize,
        _state_finalizer: Option<rook_rt::RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle> {
        Ok(RookHandle::NULL)
    }
    /// Unused mock `is_altrep`.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `false`.
    ///
    /// # Errors
    /// Infallible mock.
    fn is_altrep(&self, _h: RookHandle) -> RookResult<bool> {
        Ok(false)
    }
    /// Unused mock `altrep_class_id`.
    ///
    /// # Arguments
    /// * `_h` - Handle.
    ///
    /// # Returns
    /// `0`.
    ///
    /// # Errors
    /// Infallible mock.
    fn altrep_class_id(&self, _h: RookHandle) -> RookResult<u32> {
        Ok(0)
    }
    /// Unused.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Infallible mock.
    fn sync_dirty_buffers(&mut self) -> RookResult<()> {
        Ok(())
    }
}

/// Kernel testing `ExtContext::str_elem` invalid UTF-8 error propagation.
///
/// # Arguments
/// * `raw_ctx` - Active context.
/// * `arg_count` - Count.
/// * `arg_ptrs` - Handles.
///
/// # Returns
/// Null handle (raises error).
///
/// # Safety
/// Valid context and args.
unsafe extern "C" fn invalid_utf8_kernel(
    raw_ctx: *mut RookContext,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from `invoke_handle_kernel`.
    unsafe {
        run_ext_kernel(raw_ctx, arg_count, arg_ptrs, &mut |ctx, args| {
            let h = args.first().copied().unwrap_or(RookHandle::NULL);
            let _ = ctx.str_elem(h, 0)?;
            Ok(RookHandle::NULL)
        })
    }
}

/// Dummy `.C` void function for [`DllRoutineBuilder`] testing.
const unsafe extern "C" fn dummy_dot_c() {}

/// Exercises 100% of `rook-ext-sdk` including `ExtContext`, `run_ext_kernel`, `DllRoutineBuilder`,
/// and embedded C23 header constants.
#[test]
fn ext_sdk_wrappers_boxed_finalizers_and_routine_builder_cover_all_branches() -> RookResult<()> {
    ensure(
        ROOK_EXT_H_SOURCE.contains("RookHandle rook_ffi_new_dbl")
            && ROOK_COMPAT_API_H_SOURCE.contains("#define Rf_allocVector"),
        "embedded C23 headers present",
    )?;
    check_ffi_status(RookFfiStatus::Ok, "ok")?;
    ensure(
        check_ffi_status(RookFfiStatus::TypeMismatch, "bad").is_err(),
        "non-Ok status maps to Err",
    )?;

    // Null context & null argv guards in `ExtContext::from_raw` and `run_ext_kernel`
    let mut inactive = RookContext::inactive();
    // SAFETY: Null and inactive contexts tested deterministically.
    unsafe {
        ensure(
            ExtContext::from_raw(core::ptr::null_mut()).is_err(),
            "null raw ctx",
        )?;
        let mut ext_inact = ExtContext::from_raw(&raw mut inactive)?;
        ensure(
            ext_inact.with_scope(&mut |_| Ok(RookHandle::NULL)).is_err()
                && ext_inact.alloc_lgl_from_slice(&[RLogical::True]).is_err()
                && ext_inact.alloc_raw_from_slice(&[1]).is_err()
                && ext_inact
                    .alloc_cplx_from_slice(&[RookFfiComplex { re: 0.0, im: 0.0 }])
                    .is_err()
                && ext_inact.alloc_chr_from_slice(&[Some("a")]).is_err()
                && ext_inact.alloc_list_from_slice(&[]).is_err(),
            "inactive context alloc failures handled cleanly",
        )?;
        ensure(
            run_ext_kernel(core::ptr::null_mut(), 0, core::ptr::null(), &mut |_, _| {
                Ok(RookHandle::NULL)
            })
            .is_null()
                && run_ext_kernel(&raw mut inactive, 1, core::ptr::null(), &mut |_, _| {
                    Ok(RookHandle::NULL)
                })
                .is_null(),
            "run_ext_kernel null ctx & null argv guards",
        )?;
    }

    RUST_BOX_DROPS.store(0, Ordering::Relaxed);
    let mut bad_utf8_port = InvalidUtf8MockPort {
        arena: FfiHandleArena::new(),
        bad_bytes: [0xff],
    };
    let bad_h = bad_utf8_port.arena.insert(());
    ensure(
        invoke_handle_kernel(&mut bad_utf8_port, invalid_utf8_kernel, &[bad_h]).is_err(),
        "invalid UTF-8 str_elem rejected",
    )?;
    let mut session = RSession::with_in_memory_io(Vec::new());
    session.register_foreign_callable(ForeignCallable::new_handle(
        "sdk_showcase",
        None,
        sdk_showcase_kernel,
    ));
    let _ = session.eval_source(
        FileId::MIN,
        r#"
        sdk_cb0 <- function() 77L
        sdk_cb <- function(z) z * 10L
        setClass("SdkBox", slots = c(v = "numeric"))
        b <- new("SdkBox", v = 3.5)
        res0 <- .Call("sdk_showcase")
        res <- .Call("sdk_showcase", 1L, b)
        stopifnot(inherits(res, "my_mat"), sum(res) == 17.5, sdk_var == 2L, .rook_is_altrep(sdk_alt_vec), sum(sdk_alt_vec) == 18.0)
        "#,
    )?;
    ensure(
        session
            .eval_source(FileId::MIN, ".Call('sdk_showcase', -1L)\n")
            .is_err(),
        "kernel Err surfaces as R runtime error",
    )?;
    drop(session);
    ensure(
        RUST_BOX_DROPS.load(Ordering::Relaxed) >= 4,
        "boxed Rust ExternalPtr and AltRep payloads dropped deterministically",
    )?;

    // `DllRoutineBuilder`
    // SAFETY: `dummy_dot_c` is a valid `unsafe extern "C" fn()` pointer.
    let dummy_c_ptr =
        unsafe { core::mem::transmute::<unsafe extern "C" fn(), *const c_void>(dummy_dot_c) };
    let builder = DllRoutineBuilder::new()
        .add_call("sdk_call", sdk_showcase_kernel, 2)
        .add_c("sdk_c", dummy_c_ptr, 0)
        .add_fortran("sdk_f_", dummy_c_ptr, 0)
        .add_external("sdk_ext", sdk_showcase_kernel, -1)
        .with_symbol_policy(true, false);
    let mut reg = RookDllRegistrar::new("sdkpkg");
    // SAFETY: Null and valid stack registrar pointers tested.
    unsafe {
        ensure(
            builder.apply(core::ptr::null_mut()).is_err(),
            "null registrar",
        )?;
        builder.apply(&raw mut reg)?;
    }
    ensure(
        reg.call_routines.len() == 1
            && reg.c_routines.len() == 1
            && reg.fortran_routines.len() == 1
            && reg.external_routines.len() == 1
            && reg.dynamic_symbols
            && !reg.force_symbols,
        "DllRoutineBuilder registered all 4 tables",
    )
}
