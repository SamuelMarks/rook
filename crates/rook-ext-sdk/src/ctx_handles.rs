// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core [`ExtContext`] handle wrapper, RAII pin scopes, scalars, lists, attributes, environments, and S4 slots (`rook-ext-sdk::ctx_handles`).

use core::marker::PhantomData;
use rook_core::RLogical;
use rook_error::{RookError, RookResult};
use rook_rt_ffi::{
    RookContext, RookFfiStatus, RookFfiTypeTag, RookHandle, rook_ffi_call_closure,
    rook_ffi_clone_value, rook_ffi_cow_refcount, rook_ffi_env_get, rook_ffi_env_set,
    rook_ffi_get_attr, rook_ffi_get_class, rook_ffi_get_dim, rook_ffi_get_names,
    rook_ffi_global_env, rook_ffi_handle_is_valid, rook_ffi_handle_len, rook_ffi_handle_type,
    rook_ffi_is_no_na_dbl, rook_ffi_list_get, rook_ffi_list_set, rook_ffi_new_list,
    rook_ffi_s4_get_slot, rook_ffi_s4_set_slot, rook_ffi_scalar_dbl, rook_ffi_scalar_int,
    rook_ffi_scalar_lgl, rook_ffi_scalar_str, rook_ffi_scope_pop, rook_ffi_scope_push,
    rook_ffi_set_attr, rook_ffi_set_class, rook_ffi_set_dim, rook_ffi_set_names,
};

/// Converts a non-`Ok` [`RookFfiStatus`] into a descriptive [`RookError::Runtime`].
///
/// # Arguments
/// * `status` - Status returned by an underlying `rook_ffi_*` function.
/// * `context_op` - Human-readable SDK operation name.
///
/// # Returns
/// `Ok(())` when `status == RookFfiStatus::Ok`.
///
/// # Errors
/// Returns [`RookError::Runtime`] describing `status` and `context_op`.
pub fn check_ffi_status(status: RookFfiStatus, context_op: &'static str) -> RookResult<()> {
    if status == RookFfiStatus::Ok {
        Ok(())
    } else {
        Err(RookError::Runtime {
            message: format!("rook-ext-sdk {context_op} failed with status {status:?}"),
            span: None,
        })
    }
}

/// Safe, lifetime-bound Rust extension wrapper around an active [`RookContext`] pointer.
#[derive(Debug)]
pub struct ExtContext<'ctx> {
    /// Non-null active context pointer.
    pub(super) raw: *mut RookContext,
    /// Invariant lifetime tying borrowed vector slices to the active FFI invocation.
    _marker: PhantomData<&'ctx mut RookContext>,
}

impl ExtContext<'_> {
    /// Wraps a raw `*mut RookContext` passed to a [`rook_rt_ffi::RookHandleKernelFn`] entrypoint.
    ///
    /// # Arguments
    /// * `raw` - Raw mutable [`RookContext`] pointer.
    ///
    /// # Returns
    /// Validated [`ExtContext`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `raw` is null.
    ///
    /// # Safety
    /// When non-null, `raw` must point to an active [`RookContext`] valid for `'ctx`.
    pub unsafe fn from_raw(raw: *mut RookContext) -> RookResult<Self> {
        if raw.is_null() {
            return Err(RookError::Runtime {
                message: "null RookContext pointer passed to ExtContext::from_raw".to_owned(),
                span: None,
            });
        }
        Ok(Self {
            raw,
            _marker: PhantomData,
        })
    }

    /// Returns the underlying raw `*mut RookContext` pointer.
    ///
    /// # Returns
    /// Non-null `*mut RookContext`.
    #[must_use]
    pub const fn as_raw_ptr(&mut self) -> *mut RookContext {
        self.raw
    }

    /// Executes `body` inside a nested RAII pin scope, automatically popping temporary handles on
    /// both `Ok` (escaping the returned [`RookHandle`]) and `Err` (escaping nothing).
    ///
    /// # Arguments
    /// * `body` - Closure allocating temporary handles inside the nested scope.
    ///
    /// # Returns
    /// Escaped [`RookHandle`] promoted into the enclosing scope.
    ///
    /// # Errors
    /// Propagates any [`RookError`] returned by `body` or scope-stack validation.
    pub fn with_scope(
        &mut self,
        body: &mut dyn FnMut(&mut Self) -> RookResult<RookHandle>,
    ) -> RookResult<RookHandle> {
        // SAFETY: `self.raw` is a valid active `RookContext`.
        let scope = unsafe { rook_ffi_scope_push(self.raw) };
        if scope.is_invalid() {
            return Err(RookError::Runtime {
                message: "rook_ffi_scope_push returned invalid scope".to_owned(),
                span: None,
            });
        }
        match body(self) {
            Ok(escape) => {
                // SAFETY: `self.raw` is valid and `scope` is on top of the scope stack.
                let out = unsafe { rook_ffi_scope_pop(self.raw, scope, escape) };
                Ok(out)
            }
            Err(err) => {
                // SAFETY: Always unwind our pushed pin scope cleanly on error.
                let _ = unsafe { rook_ffi_scope_pop(self.raw, scope, RookHandle::NULL) };
                Err(err)
            }
        }
    }

    /// Queries whether `h` resolves to a live value handle in this context.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `h` is live.
    #[must_use]
    pub fn is_valid(&self, h: RookHandle) -> bool {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_handle_is_valid(self.raw.cast_const(), h) }
    }

    /// Returns the [`RookFfiTypeTag`] of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// [`RookFfiTypeTag`].
    #[must_use]
    pub fn type_of(&self, h: RookHandle) -> RookFfiTypeTag {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_handle_type(self.raw.cast_const(), h) }
    }

    /// Returns the `usize` element count of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub fn len_of(&self, h: RookHandle) -> usize {
        // SAFETY: `self.raw` is valid.
        let n = unsafe { rook_ffi_handle_len(self.raw.cast_const(), h) };
        usize::try_from(n).unwrap_or(0)
    }

    /// Returns the active Copy-On-Modify strong reference count of `h` (`1` = single owner).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Strong reference count.
    #[must_use]
    pub fn cow_refcount(&self, h: RookHandle) -> u32 {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_cow_refcount(self.raw.cast_const(), h) }
    }

    /// Queries whether `h` is a `double` vector proven free of `NA_real_`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `no_na` fast-path flag is set.
    #[must_use]
    pub fn is_no_na_dbl(&self, h: RookHandle) -> bool {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_is_no_na_dbl(self.raw.cast_const(), h) }
    }

    /// Deep-clones `h` into a fresh single-owner (`refcount == 1`) handle.
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Cloned [`RookHandle`].
    pub fn clone_handle(&mut self, h: RookHandle) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_clone_value(self.raw, h) }
    }

    /// Allocates a 1-element `double` [`RookHandle`].
    ///
    /// # Arguments
    /// * `val` - Scalar `f64`.
    ///
    /// # Returns
    /// Allocated 1-element `double` [`RookHandle`].
    pub fn scalar_dbl(&mut self, val: f64) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_scalar_dbl(self.raw, val) }
    }

    /// Allocates a 1-element `integer` [`RookHandle`].
    ///
    /// # Arguments
    /// * `val` - Scalar `i32`.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    pub fn scalar_int(&mut self, val: i32) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_scalar_int(self.raw, val) }
    }

    /// Allocates a 1-element `logical` [`RookHandle`].
    ///
    /// # Arguments
    /// * `val` - [`RLogical`] scalar.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    pub fn scalar_lgl(&mut self, val: RLogical) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_scalar_lgl(self.raw, val.to_ffi_u8()) }
    }

    /// Allocates a 1-element `character` [`RookHandle`] (`None` == `NA_character_`).
    ///
    /// # Arguments
    /// * `text` - Optional UTF-8 string.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    pub fn scalar_str(&mut self, text: Option<&str>) -> RookHandle {
        match text {
            None => {
                // SAFETY: `self.raw` is valid.
                unsafe { rook_ffi_scalar_str(self.raw, core::ptr::null(), 0, true) }
            }
            Some(s) => {
                // SAFETY: `self.raw` and `s` bytes are valid.
                unsafe { rook_ffi_scalar_str(self.raw, s.as_ptr(), s.len(), false) }
            }
        }
    }

    /// Allocates a generic `list` initialized from `elems`.
    ///
    /// # Arguments
    /// * `elems` - Slice of element [`RookHandle`]s.
    ///
    /// # Returns
    /// Allocated `list` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if allocation or element assignment fails.
    pub fn alloc_list_from_slice(&mut self, elems: &[RookHandle]) -> RookResult<RookHandle> {
        let ulen = u64::try_from(elems.len()).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        let list_h = unsafe { rook_ffi_new_list(self.raw, ulen) };
        if list_h.is_null() {
            return Err(RookError::Runtime {
                message: "rook_ffi_new_list allocation failed".to_owned(),
                span: None,
            });
        }
        for (idx, &eh) in elems.iter().enumerate() {
            self.list_set(list_h, idx, eh)?;
        }
        Ok(list_h)
    }

    /// Extracts element `index` (0-based) from `list_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// Element [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `list_h` is not a list or `index` is out of bounds.
    pub fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle> {
        if self.type_of(list_h) != RookFfiTypeTag::List || index >= self.len_of(list_h) {
            return Err(RookError::Runtime {
                message: "list_get invalid list handle or index out of bounds".to_owned(),
                span: None,
            });
        }
        let uidx = u64::try_from(index).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        Ok(unsafe { rook_ffi_list_get(self.raw, list_h, uidx) })
    }

    /// Sets element `index` (0-based) of `list_h` to `elem_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `elem_h` - Replacement [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid handle, non-list type, or out-of-bounds index.
    pub fn list_set(
        &mut self,
        list_h: RookHandle,
        index: usize,
        elem_h: RookHandle,
    ) -> RookResult<()> {
        let uidx = u64::try_from(index).unwrap_or(u64::MAX);
        // SAFETY: `self.raw` is valid.
        let st = unsafe { rook_ffi_list_set(self.raw, list_h, uidx, elem_h) };
        check_ffi_status(st, "rook_ffi_list_set")
    }

    /// Reads `names(h)`, `dim(h)`, `class(h)`, or arbitrary attribute `name` from `h`.
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `name` - Attribute key (`"names"`, `"dim"`, `"class"`, or custom).
    ///
    /// # Returns
    /// Attribute [`RookHandle`] (`RookHandle::NULL` if absent).
    pub fn get_attr(&mut self, h: RookHandle, name: &str) -> RookHandle {
        // SAFETY: `self.raw` and `name` UTF-8 bytes are valid.
        unsafe {
            match name {
                "names" => rook_ffi_get_names(self.raw, h),
                "dim" => rook_ffi_get_dim(self.raw, h),
                "class" => rook_ffi_get_class(self.raw, h),
                other => rook_ffi_get_attr(self.raw, h, other.as_ptr(), other.len()),
            }
        }
    }

    /// Sets or clears (`val_h.is_null()`) `names`, `dim`, `class`, or arbitrary attribute `name` on `h`.
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `name` - Attribute key.
    /// * `val_h` - Replacement attribute value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if setting the attribute fails.
    pub fn set_attr(&mut self, h: RookHandle, name: &str, val_h: RookHandle) -> RookResult<()> {
        // SAFETY: `self.raw` and `name` UTF-8 bytes are valid.
        let st = unsafe {
            match name {
                "names" => rook_ffi_set_names(self.raw, h, val_h),
                "dim" => rook_ffi_set_dim(self.raw, h, val_h),
                "class" => rook_ffi_set_class(self.raw, h, val_h),
                other => rook_ffi_set_attr(self.raw, h, other.as_ptr(), other.len(), val_h),
            }
        };
        check_ffi_status(st, "set_attr")
    }

    /// Returns a [`RookHandle`] referencing `.GlobalEnv`.
    ///
    /// # Returns
    /// `.GlobalEnv` [`RookHandle`].
    pub fn global_env(&mut self) -> RookHandle {
        // SAFETY: `self.raw` is valid.
        unsafe { rook_ffi_global_env(self.raw) }
    }

    /// Resolves `sym` inside environment `env_h`.
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Symbol name.
    /// * `inherits` - Whether to search enclosing environments.
    ///
    /// # Returns
    /// Resolved [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `sym` is not found or `env_h` is invalid.
    pub fn env_get(
        &mut self,
        env_h: RookHandle,
        sym: &str,
        inherits: bool,
    ) -> RookResult<RookHandle> {
        let mut out = RookHandle::NULL;
        // SAFETY: `self.raw`, `sym`, and `&raw mut out` are valid.
        let st = unsafe {
            rook_ffi_env_get(
                self.raw,
                env_h,
                sym.as_ptr(),
                sym.len(),
                inherits,
                &raw mut out,
            )
        };
        check_ffi_status(st, "rook_ffi_env_get")?;
        Ok(out)
    }

    /// Binds `sym` to `val_h` inside environment `env_h`.
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Symbol name.
    /// * `val_h` - Value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `env_h` is invalid or sealed.
    pub fn env_set(&mut self, env_h: RookHandle, sym: &str, val_h: RookHandle) -> RookResult<()> {
        // SAFETY: `self.raw` and `sym` bytes are valid.
        let st = unsafe { rook_ffi_env_set(self.raw, env_h, sym.as_ptr(), sym.len(), val_h) };
        check_ffi_status(st, "rook_ffi_env_set")
    }

    /// Invokes R callable `fun_h` with positional `args` without C `longjmp`.
    ///
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    ///
    /// # Returns
    /// Returned [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if R signals an error during evaluation.
    pub fn call_closure(
        &mut self,
        fun_h: RookHandle,
        args: &[RookHandle],
    ) -> RookResult<RookHandle> {
        let mut out = RookHandle::NULL;
        let ptr = if args.is_empty() {
            core::ptr::null()
        } else {
            args.as_ptr()
        };
        // SAFETY: `self.raw`, `ptr`, and `&raw mut out` are valid.
        let st = unsafe { rook_ffi_call_closure(self.raw, fun_h, args.len(), ptr, &raw mut out) };
        check_ffi_status(st, "rook_ffi_call_closure")?;
        Ok(out)
    }

    /// Reads slot `slot_name` from `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    ///
    /// # Returns
    /// Slot value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `s4_h` is not `S4` or lacks `slot_name`.
    pub fn s4_get_slot(&mut self, s4_h: RookHandle, slot_name: &str) -> RookResult<RookHandle> {
        let mut out = RookHandle::NULL;
        // SAFETY: `self.raw`, `slot_name`, and `&raw mut out` are valid.
        let st = unsafe {
            rook_ffi_s4_get_slot(
                self.raw,
                s4_h,
                slot_name.as_ptr(),
                slot_name.len(),
                &raw mut out,
            )
        };
        check_ffi_status(st, "rook_ffi_s4_get_slot")?;
        Ok(out)
    }

    /// Writes `val_h` into slot `slot_name` on `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    /// * `val_h` - Replacement slot [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `s4_h` is not `S4` or lacks `slot_name`.
    pub fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        slot_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()> {
        // SAFETY: `self.raw` and `slot_name` are valid.
        let st = unsafe {
            rook_ffi_s4_set_slot(self.raw, s4_h, slot_name.as_ptr(), slot_name.len(), val_h)
        };
        check_ffi_status(st, "rook_ffi_s4_set_slot")
    }
}
