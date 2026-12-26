// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Generational [`RookHandle`] arena, RAII [`RookPinScope`] stack, and [`RookContext`] execution.

use super::{FfiSessionPort, RookFfiStatus, RookHandleKernelFn};
use core::num::NonZeroU32;
use rook_core::{FfiHandleId, FfiPinScopeId, RDouble};
use rook_error::{RookError, RookResult};

/// Generational opaque runtime value handle passed by value across the C23 foreign ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(C)]
pub struct RookHandle {
    /// One-based slot index in the active [`FfiHandleArena`] (`0` denotes [`Self::NULL`]).
    pub slot: u32,
    /// Monotonic non-zero slot generation counter (`0` denotes [`Self::NULL`]).
    pub generation: u32,
}

impl RookHandle {
    /// Null sentinel handle (`slot = 0, generation = 0`).
    pub const NULL: Self = Self {
        slot: 0,
        generation: 0,
    };

    /// Returns `true` when either `slot == 0` or `generation == 0`.
    ///
    /// # Returns
    /// `true` for null/uninitialized handles.
    #[must_use]
    pub const fn is_null(self) -> bool {
        self.slot == 0 || self.generation == 0
    }

    /// Converts a validated [`FfiHandleId`] into its C-ABI [`RookHandle`] representation.
    ///
    /// # Arguments
    /// * `id` - Validated generational [`FfiHandleId`].
    ///
    /// # Returns
    /// Corresponding non-null [`RookHandle`].
    #[must_use]
    pub const fn from_id(id: FfiHandleId) -> Self {
        Self {
            slot: id.slot().get(),
            generation: id.generation().get(),
        }
    }

    /// Validates this [`RookHandle`] into an [`FfiHandleId`] when non-null.
    ///
    /// # Returns
    /// `Some(FfiHandleId)` when both words are non-zero, else `None`.
    #[must_use]
    pub const fn to_id(self) -> Option<FfiHandleId> {
        FfiHandleId::from_raw_parts(self.slot, self.generation)
    }

    /// Packs `(generation << 32) | slot` into a single `u64` diagnostic integer.
    ///
    /// # Returns
    /// Packed 64-bit word.
    #[must_use]
    pub fn pack_u64(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.slot)
    }

    /// Unpacks a 64-bit word created by [`Self::pack_u64`] back into a [`RookHandle`].
    ///
    /// # Arguments
    /// * `packed` - Packed `(generation << 32) | slot` word.
    ///
    /// # Returns
    /// Unpacked [`RookHandle`].
    #[must_use]
    pub fn unpack_u64(packed: u64) -> Self {
        let slot = u32::try_from(packed & 0xffff_ffff).unwrap_or(0);
        let generation = u32::try_from(packed >> 32).unwrap_or(0);
        Self { slot, generation }
    }
}

/// Generational RAII scope token returned by [`super::rook_ffi_scope_push`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(C)]
pub struct RookPinScope {
    /// One-based scope depth index (`0` denotes [`Self::INVALID`]).
    pub slot: u32,
    /// Monotonic scope generation counter (`0` denotes [`Self::INVALID`]).
    pub generation: u32,
}

impl RookPinScope {
    /// Invalid sentinel scope token (`slot = 0, generation = 0`).
    pub const INVALID: Self = Self {
        slot: 0,
        generation: 0,
    };

    /// Returns `true` when this scope token is invalid (`slot == 0 || generation == 0`).
    ///
    /// # Returns
    /// `true` if invalid.
    #[must_use]
    pub const fn is_invalid(self) -> bool {
        self.slot == 0 || self.generation == 0
    }

    /// Wraps a validated [`FfiPinScopeId`] into its C-ABI [`RookPinScope`] representation.
    ///
    /// # Arguments
    /// * `id` - Validated [`FfiPinScopeId`].
    ///
    /// # Returns
    /// Non-invalid [`RookPinScope`].
    #[must_use]
    pub const fn from_id(id: FfiPinScopeId) -> Self {
        Self {
            slot: id.slot().get(),
            generation: id.generation().get(),
        }
    }

    /// Converts this [`RookPinScope`] into an [`FfiPinScopeId`] if non-zero.
    ///
    /// # Returns
    /// `Some(FfiPinScopeId)` when valid, else `None`.
    #[must_use]
    pub const fn to_id(self) -> Option<FfiPinScopeId> {
        FfiPinScopeId::from_raw_parts(self.slot, self.generation)
    }
}

/// Single generational slot in [`FfiHandleArena`].
#[derive(Debug, Clone)]
struct ArenaSlot<T> {
    /// Current non-zero generation counter.
    generation: NonZeroU32,
    /// Stored value (`None` when vacant after `scope_pop` or `drain_all`).
    value: Option<T>,
}

/// Pushed nested pin-scope frame on [`FfiHandleArena::nested_scopes`].
#[derive(Debug, Clone)]
struct NestedScopeFrame {
    /// Generational scope token.
    token: FfiPinScopeId,
    /// Ordered handles allocated while this scope was on top of the stack.
    owned_handles: Vec<FfiHandleId>,
}

/// Generational scoped handle table managing zero-copy FFI handles and RAII pin scopes.
#[derive(Debug, Clone)]
pub struct FfiHandleArena<T> {
    /// Arena slots (`FfiHandleId::zero_index()`).
    slots: Vec<ArenaSlot<T>>,
    /// LIFO free-list of 1-based slot indices reclaimed by [`Self::scope_pop`].
    free_slots: Vec<NonZeroU32>,
    /// Nested pushed scopes (`0` elements at root frame).
    nested_scopes: Vec<NestedScopeFrame>,
    /// Monotonic counter generating unique [`FfiPinScopeId`] generations.
    next_scope_gen: u32,
}

impl<T> Default for FfiHandleArena<T> {
    /// Constructs an empty [`FfiHandleArena`] initialized with its root invocation scope.
    ///
    /// # Returns
    /// Initialized [`FfiHandleArena`].
    fn default() -> Self {
        Self::new()
    }
}

impl<T> FfiHandleArena<T> {
    /// Constructs an empty [`FfiHandleArena`] at root scope (`depth == 0`).
    ///
    /// # Returns
    /// Fresh [`FfiHandleArena`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            free_slots: Vec::new(),
            nested_scopes: Vec::new(),
            next_scope_gen: 1,
        }
    }

    /// Returns the active nested scope depth (`0` at root frame, `>= 1` after [`Self::scope_push`]).
    ///
    /// # Returns
    /// Current nested scope depth.
    #[must_use]
    pub const fn scope_depth(&self) -> usize {
        self.nested_scopes.len()
    }

    /// Inserts `value` into the currently active pin scope and returns its [`RookHandle`].
    ///
    /// # Arguments
    /// * `value` - Value to bind to a fresh generational handle.
    ///
    /// # Returns
    /// Non-null [`RookHandle`].
    pub fn insert(&mut self, value: T) -> RookHandle {
        let mut pending = Some(value);
        let id = if let Some(reused_slot) = self.free_slots.pop() {
            let idx = usize::try_from(reused_slot.get().saturating_sub(1)).unwrap_or(0);
            let gen_now = self.slots.get_mut(idx).map_or(NonZeroU32::MIN, |slot_ref| {
                slot_ref.value = pending.take();
                slot_ref.generation
            });
            FfiHandleId::new(reused_slot, gen_now)
        } else {
            let slot_nz = u32::try_from(self.slots.len())
                .ok()
                .and_then(|n| n.checked_add(1))
                .and_then(NonZeroU32::new)
                .unwrap_or(NonZeroU32::MAX);
            let init_gen = NonZeroU32::MIN;
            self.slots.push(ArenaSlot {
                generation: init_gen,
                value: pending.take(),
            });
            FfiHandleId::new(slot_nz, init_gen)
        };
        if let Some(top) = self.nested_scopes.last_mut() {
            top.owned_handles.push(id);
        }
        RookHandle::from_id(id)
    }

    /// Returns `true` iff `handle` resolves to a currently live slot with matching generation.
    ///
    /// # Arguments
    /// * `handle` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `handle` is valid and live.
    #[must_use]
    pub fn contains(&self, handle: RookHandle) -> bool {
        self.get(handle).is_ok()
    }

    /// Resolves `handle` to `&T`, validating non-zero words, bounds, and generation.
    ///
    /// # Arguments
    /// * `handle` - Generational [`RookHandle`] to resolve.
    ///
    /// # Returns
    /// Shared reference to the stored value.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] (`E1405`) if `handle` is zero, out-of-range,
    /// popped, or has a stale generation.
    pub fn get(&self, handle: RookHandle) -> RookResult<&T> {
        let Some(id) = handle.to_id() else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "zero",
            });
        };
        let Some(slot) = self.slots.get(id.zero_index()) else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "unregistered",
            });
        };
        if slot.generation != id.generation() {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "stale generation",
            });
        }
        let Some(val) = slot.value.as_ref() else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "scope popped",
            });
        };
        Ok(val)
    }

    /// Resolves `handle` to `&mut T`, validating non-zero words, bounds, and generation.
    ///
    /// # Arguments
    /// * `handle` - Generational [`RookHandle`] to resolve mutably.
    ///
    /// # Returns
    /// Mutable reference to the stored value.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] (`E1405`) if `handle` is invalid or stale.
    pub fn get_mut(&mut self, handle: RookHandle) -> RookResult<&mut T> {
        let Some(id) = handle.to_id() else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "zero",
            });
        };
        let Some(slot) = self.slots.get_mut(id.zero_index()) else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "unregistered",
            });
        };
        if slot.generation != id.generation() {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "stale generation",
            });
        }
        let Some(val) = slot.value.as_mut() else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: handle.pack_u64(),
                reason: "scope popped",
            });
        };
        Ok(val)
    }

    /// Pushes a new nested RAII pin scope onto the scope stack and returns its [`RookPinScope`].
    ///
    /// # Returns
    /// Generational [`RookPinScope`] token required by [`Self::scope_pop`].
    pub fn scope_push(&mut self) -> RookPinScope {
        let depth_u32 =
            u32::try_from(self.nested_scopes.len().saturating_add(1)).unwrap_or(u32::MAX);
        let slot_nz = NonZeroU32::new(depth_u32).unwrap_or(NonZeroU32::MAX);
        let gen_raw = self.next_scope_gen;
        self.next_scope_gen = self.next_scope_gen.checked_add(1).unwrap_or(1);
        let gen_nz = NonZeroU32::new(gen_raw).unwrap_or(NonZeroU32::MIN);
        let id = FfiPinScopeId::new(slot_nz, gen_nz);
        self.nested_scopes.push(NestedScopeFrame {
            token: id,
            owned_handles: Vec::new(),
        });
        RookPinScope::from_id(id)
    }

    /// Pops `scope` from the top of the scope stack, optionally escaping `escape` into the parent.
    ///
    /// # Arguments
    /// * `scope` - [`RookPinScope`] returned by the matching [`Self::scope_push`].
    /// * `escape` - Optional [`RookHandle`] (`RookHandle::NULL` to keep none) to promote.
    ///
    /// # Returns
    /// `(surviving_escape_handle, dropped_values_in_lifo_order)`.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] (`E1405`) if `scope` does not match the top
    /// scope or if a non-null `escape` handle is invalid/stale.
    pub fn scope_pop(
        &mut self,
        scope: RookPinScope,
        escape: RookHandle,
    ) -> RookResult<(RookHandle, Vec<T>)> {
        let Some(expected_id) = scope.to_id() else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: 0,
                reason: "invalid zero pin scope",
            });
        };
        let escape_id = if escape.is_null() {
            None
        } else {
            let _ = self.get(escape)?;
            escape.to_id()
        };
        let Some(frame) = self.nested_scopes.pop() else {
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: expected_id.pack_u64(),
                reason: "pin scope mismatch",
            });
        };
        if frame.token != expected_id {
            self.nested_scopes.push(frame);
            return Err(RookError::FfiStaleOrInvalidHandle {
                raw_handle: expected_id.pack_u64(),
                reason: "pin scope mismatch",
            });
        }

        let mut dropped = Vec::new();
        for hid in frame.owned_handles.into_iter().rev() {
            if Some(hid) == escape_id {
                if let Some(parent_frame) = self.nested_scopes.last_mut() {
                    parent_frame.owned_handles.push(hid);
                }
                continue;
            }
            let prev = self.slots.get_mut(hid.zero_index()).and_then(|slot| {
                let next_gen = slot
                    .generation
                    .get()
                    .checked_add(1)
                    .and_then(NonZeroU32::new)
                    .unwrap_or(NonZeroU32::MIN);
                slot.generation = next_gen;
                slot.value.take()
            });
            self.free_slots.push(hid.slot());
            dropped.extend(prev);
        }
        Ok((escape, dropped))
    }

    /// Drains and invalidates every remaining slot at the conclusion of an FFI call.
    ///
    /// # Returns
    /// Vector of all remaining live values in reverse slot order.
    pub fn drain_all(&mut self) -> Vec<T> {
        self.nested_scopes.clear();
        self.slots
            .iter_mut()
            .rev()
            .filter_map(|slot| slot.value.take())
            .collect()
    }
}

/// Scans an [`RDouble`] slice in 4-wide SIMD-vectorizable chunks for `NA_real_` (`1954`) lanes.
///
/// # Arguments
/// * `slice` - Contiguous [`RDouble`] buffer after potential C mutation.
///
/// # Returns
/// `true` iff no element in `slice` is `NA_real_`.
#[must_use]
pub fn verify_dbl_slice_no_na(slice: &[RDouble]) -> bool {
    let (chunks, remainder) = slice.as_chunks::<4>();
    for quad in chunks {
        let mut any_na = false;
        for d in quad {
            any_na |= d.is_na_real();
        }
        if any_na {
            return false;
        }
    }
    for rem in remainder {
        if rem.is_na_real() {
            return false;
        }
    }
    true
}

/// Opaque C23 execution context passed as `RookContext*` to foreign C/C++/Rust/Fortran callables.
pub struct RookContext {
    /// Lifetime-scoped pointer to the active [`FfiSessionPort`], cleared immediately on return.
    pub(super) port: Option<*mut (dyn FfiSessionPort + 'static)>,
    /// Most recent structured status code.
    pub(super) last_status: RookFfiStatus,
    /// Pending structured error message raised by C or failed FFI operations.
    pub(super) pending_error: Option<String>,
}

impl core::fmt::Debug for RookContext {
    /// Formats [`RookContext`] status and error state without raw trait-object addresses.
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
        f.debug_struct("RookContext")
            .field("active", &self.port.is_some())
            .field("last_status", &self.last_status)
            .field("pending_error", &self.pending_error)
            .finish()
    }
}

/// RAII guard guaranteeing [`RookContext::port`] is cleared before [`invoke_handle_kernel`] exits.
struct ContextPortResetGuard<'a>(
    /// Guarded context reference.
    &'a mut RookContext,
);

impl Drop for ContextPortResetGuard<'_> {
    /// Clears `self.0.port` so no stale pointer can ever survive the dynamic call extent.
    fn drop(&mut self) {
        self.0.port = None;
    }
}

impl RookContext {
    /// Constructs an inactive [`RookContext`] (for defensive detached-context unit testing).
    ///
    /// # Returns
    /// Inactive [`RookContext`].
    #[must_use]
    pub const fn inactive() -> Self {
        Self {
            port: None,
            last_status: RookFfiStatus::Ok,
            pending_error: None,
        }
    }

    /// Maps a [`RookError`] to its corresponding [`RookFfiStatus`], recording the diagnostic text.
    ///
    /// # Arguments
    /// * `err` - Encountered [`RookError`].
    /// * `fallback` - Default [`RookFfiStatus`] for runtime errors.
    ///
    /// # Returns
    /// Classified [`RookFfiStatus`].
    pub(super) fn record_err(&mut self, err: &RookError, fallback: RookFfiStatus) -> RookFfiStatus {
        let code = if let RookError::FfiStaleOrInvalidHandle { reason, .. } = err {
            if *reason == "invalid zero pin scope" || *reason == "pin scope mismatch" {
                RookFfiStatus::ScopeMismatch
            } else {
                RookFfiStatus::InvalidHandle
            }
        } else if matches!(err, RookError::WasmMemoryLimitExceeded { .. }) {
            RookFfiStatus::AllocLimitExceeded
        } else {
            fallback
        };
        self.last_status = code;
        self.pending_error = Some(err.to_string());
        code
    }
}

/// Invokes a zero-copy [`RookHandleKernelFn`] against `port` and `args`, syncing dirty buffers.
///
/// # Arguments
/// * `port` - Active mutable [`FfiSessionPort`] implementation.
/// * `func` - Foreign `extern "C"` handle kernel entrypoint.
/// * `args` - Positional [`RookHandle`] arguments registered in `port`.
///
/// # Returns
/// Returned [`RookHandle`] (`RookHandle::NULL` represents `NULL`).
///
/// # Errors
/// Returns [`RookError::Runtime`] (or [`RookError::FfiStaleOrInvalidHandle`]) if the kernel raised
/// an error or returned a stale/popped handle.
pub fn invoke_handle_kernel<'p>(
    port: &'p mut (dyn FfiSessionPort + 'p),
    func: RookHandleKernelFn,
    args: &[RookHandle],
) -> RookResult<RookHandle> {
    let raw_port: *mut (dyn FfiSessionPort + 'p) = core::ptr::from_mut(port);
    // SAFETY: `*mut (dyn FfiSessionPort + 'p)` and `*mut (dyn FfiSessionPort + 'static)` share
    // identical fat-pointer layout, `raw_port` is only dereferenced synchronously during `func`,
    // and `ContextPortResetGuard` unconditionally clears `ctx.port = None` before `'p` ends.
    let erased_port: *mut (dyn FfiSessionPort + 'static) =
        unsafe { *(&raw const raw_port).cast::<*mut (dyn FfiSessionPort + 'static)>() };
    let mut ctx = RookContext {
        port: Some(erased_port),
        last_status: RookFfiStatus::Ok,
        pending_error: None,
    };
    let argv_ptr = if args.is_empty() {
        core::ptr::null()
    } else {
        args.as_ptr()
    };
    let ret = {
        let guard = ContextPortResetGuard(&mut ctx);
        let ctx_ptr = core::ptr::from_mut(guard.0);
        // SAFETY: `ctx_ptr` is valid for the duration of `func`, and `argv_ptr` references `args.len()` handles.
        unsafe { func(ctx_ptr, args.len(), argv_ptr) }
    };
    port.sync_dirty_buffers()?;
    if let Some(msg) = ctx.pending_error.take() {
        return Err(RookError::Runtime {
            message: msg,
            span: None,
        });
    }
    if !ret.is_null() && !port.handle_is_valid(ret) {
        return Err(RookError::FfiStaleOrInvalidHandle {
            raw_handle: ret.pack_u64(),
            reason: "returned stale or popped handle",
        });
    }
    Ok(ret)
}

/// Resolves a read-only `*const RookContext` into `(&RookContext, &dyn FfiSessionPort)`.
///
/// # Arguments
/// * `ctx` - Raw context pointer.
///
/// # Returns
/// `Some((&RookContext, &dyn FfiSessionPort))` when non-null and active, else `None`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
pub(super) unsafe fn borrow_ctx_ref<'a>(
    ctx: *const RookContext,
) -> Option<(&'a RookContext, &'a dyn FfiSessionPort)> {
    if ctx.is_null() {
        return None;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookContext`.
    let c = unsafe { &*ctx };
    let raw_p = c.port?;
    // SAFETY: Non-null `c.port` is valid throughout `invoke_handle_kernel`.
    let p = unsafe { &*raw_p };
    Some((c, p))
}

/// Resolves `*mut RookContext` and runs `op` with `(&mut RookContext, &mut dyn FfiSessionPort)`.
///
/// # Arguments
/// * `ctx` - Raw mutable context pointer.
/// * `on_null` - Fallback value returned when `ctx` is null or inactive.
/// * `op` - Closure receiving the active context and session port.
///
/// # Returns
/// Result of `op`, or `on_null` when `ctx` is null/inactive.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid uniquely borrowed [`RookContext`].
pub(super) unsafe fn with_ctx_mut<R>(
    ctx: *mut RookContext,
    on_null: R,
    op: impl FnOnce(&mut RookContext, &mut dyn FfiSessionPort) -> R,
) -> R {
    if ctx.is_null() {
        return on_null;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookContext`.
    let c = unsafe { &mut *ctx };
    let Some(raw_p) = c.port else {
        c.last_status = RookFfiStatus::NullContext;
        return on_null;
    };
    c.last_status = RookFfiStatus::Ok;
    // SAFETY: `raw_p` points to the live `FfiSessionPort` owned by `invoke_handle_kernel`.
    let p = unsafe { &mut *raw_p };
    op(c, p)
}

/// Decodes a UTF-8 `(ptr, len)` slice passed across C FFI.
///
/// # Arguments
/// * `ptr` - Raw byte pointer.
/// * `len` - Byte length.
///
/// # Returns
/// Borrowed `&str` when valid UTF-8 (`""` when `len == 0`).
///
/// # Errors
/// Returns [`RookError::Runtime`] if `len > 0 && ptr.is_null()` or bytes are not valid UTF-8.
///
/// # Safety
/// When `!ptr.is_null()` and `len > 0`, `ptr` must reference `len` readable bytes.
pub(super) unsafe fn decode_c_utf8<'a>(ptr: *const u8, len: usize) -> RookResult<&'a str> {
    if len == 0 {
        return Ok("");
    }
    if ptr.is_null() {
        return Err(RookError::Runtime {
            message: "null UTF-8 pointer with non-zero length in FFI call".to_owned(),
            span: None,
        });
    }
    // SAFETY: Caller upholds readable byte slice invariant.
    let bytes = unsafe { core::slice::from_raw_parts(ptr, len) };
    core::str::from_utf8(bytes).map_err(|e| RookError::Runtime {
        message: format!("invalid UTF-8 string in FFI call: {e}"),
        span: None,
    })
}
