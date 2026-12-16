// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Zero-copy generational `RookHandle` table, RAII pin scopes, and C23 `extern "C"` ABI (`rook-rt::ffi_handle`).
//!
//! Implements the R 4.5-4.6 encapsulated foreign C23/C++/Rust interface (`rook_ext.h`) with:
//! - Opaque generational [`RookHandle`] and [`RookPinScope`] values (zero raw `SEXPREC` exposure).
//! - Direct zero-copy `*const T` borrows (`rook_ffi_ro_*_ptr`) and single-owner in-place `*mut T`
//!   Copy-On-Modify pointers (`rook_ffi_rw_*_ptr`).
//! - Structured `longjmp`-free [`RookFfiStatus`] error propagation across closures, lists,
//!   attributes, environments, `S4` slots, and `ExternalPtr` C finalizers.

use crate::abi::VecElemKind;
use crate::altrep::{
    RookAltRepClassVtable, RookAltRepExtractRegionF64Fn, RookAltRepFastSumF64Fn,
    RookAltRepGetF64Fn, RookAltRepGetI32Fn, RookAltRepGetUtf8Fn,
};
use crate::ffi_bridge::{MAX_FFI_ALLOC_ELEMS, RookFfiTypeTag, check_ffi_alloc_len};
use core::ffi::{c_char, c_void};
use core::num::NonZeroU32;
use rook_core::{
    AltRepClassId, FfiHandleId, FfiPinScopeId, PointerWidth, RDouble, RInteger, RLogical,
};
use rook_error::{RookError, RookResult};

/// Byte code representing `FALSE` (`0`) in [`rook_ffi_ro_lgl_ptr`] / [`rook_ffi_scalar_lgl`].
pub const ROOK_FFI_LGL_FALSE: u8 = 0;

/// Byte code representing `TRUE` (`1`) in [`rook_ffi_ro_lgl_ptr`] / [`rook_ffi_scalar_lgl`].
pub const ROOK_FFI_LGL_TRUE: u8 = 1;

/// Byte code representing `NA` (`2`) in [`rook_ffi_ro_lgl_ptr`] / [`rook_ffi_scalar_lgl`].
pub const ROOK_FFI_LGL_NA: u8 = 2;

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

/// Generational RAII scope token returned by [`rook_ffi_scope_push`] and consumed by [`rook_ffi_scope_pop`].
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

/// Structured `#[repr(u8)]` status code returned by fallible `rook_ffi_*` operations without `longjmp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum RookFfiStatus {
    /// Operation completed without error.
    #[default]
    Ok = 0,
    /// Passed `RookContext*` or required output pointer was null or inactive.
    NullContext = 1,
    /// Supplied [`RookHandle`] was zero, out-of-range, stale, or belonged to a popped scope (`E1405`).
    InvalidHandle = 2,
    /// Operation was invoked on a value of incompatible [`RookFfiTypeTag`].
    TypeMismatch = 3,
    /// Vector, list, or character element index exceeded bounds.
    IndexOutOfBounds = 4,
    /// Requested vector allocation exceeded [`MAX_FFI_ALLOC_ELEMS`] or address-space limits (`E0906`).
    AllocLimitExceeded = 5,
    /// [`rook_ffi_scope_pop`] received an out-of-order or invalid [`RookPinScope`].
    ScopeMismatch = 6,
    /// R closure evaluation, environment mutation, or S4/UTF-8 operation raised a runtime error.
    EvalError = 7,
}

/// C23 `#[repr(C)]` complex number layout matching [`rook_core::RComplex`] (`16` bytes, 8-byte aligned).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[repr(C)]
pub struct RookFfiComplex {
    /// Real IEEE-754 `f64` component.
    pub re: f64,
    /// Imaginary IEEE-754 `f64` component.
    pub im: f64,
}

/// Zero-copy UTF-8 string slice view returned by [`rook_ffi_str_utf8_view`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RookFfiUtf8View {
    /// Pointer to `len` UTF-8 bytes (null when `is_na` is `true` or `len == 0`).
    pub ptr: *const u8,
    /// Byte length of the UTF-8 string element (`0` for `NA_character_`).
    pub len: usize,
    /// `true` iff this element is `NA_character_`.
    pub is_na: bool,
}

impl Default for RookFfiUtf8View {
    /// Returns an empty `NA` [`RookFfiUtf8View`].
    ///
    /// # Returns
    /// Default `NA` string view.
    fn default() -> Self {
        Self {
            ptr: core::ptr::null(),
            len: 0,
            is_na: true,
        }
    }
}

/// Deterministic C external-pointer finalizer callback signature invoked when an `ExternalPtr` is released.
pub type RookExtPtrFinalizerFn = unsafe extern "C" fn(addr: *mut c_void);

/// C23 foreign `.Call` / `.External` / `.RookCall` zero-copy handle kernel entrypoint signature.
pub type RookHandleKernelFn =
    unsafe extern "C" fn(ctx: *mut RookContext, argc: usize, argv: *const RookHandle) -> RookHandle;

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
    /// Whether dynamic `dlsym` fallback remains enabled (`true` until `rook_ffi_use_dynamic_symbols(..., false)`).
    pub dynamic_symbols: bool,
    /// Whether callers must supply `NativeSymbolInfo` handles rather than bare strings (`R_forceSymbols`).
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

/// Generational scoped handle table managing zero-copy FFI handles and deterministic RAII pin scopes.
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

    /// Inserts `value` into the currently active pin scope and returns its generational [`RookHandle`].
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

    /// Resolves `handle` to a shared reference `&T`, validating non-zero words, bounds, and generation.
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

    /// Resolves `handle` to a mutable reference `&mut T`, validating non-zero words, bounds, and generation.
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

    /// Pops `scope` from the top of the scope stack, optionally escaping `escape` into the parent
    /// scope and freeing all other handles allocated in `scope`.
    ///
    /// # Arguments
    /// * `scope` - [`RookPinScope`] returned by the matching [`Self::scope_push`].
    /// * `escape` - Optional [`RookHandle`] (`RookHandle::NULL` to keep none) to promote to the parent scope.
    ///
    /// # Returns
    /// `(surviving_escape_handle, dropped_values_in_lifo_order)`.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] (`E1405`) if `scope` does not match the active
    /// top scope or if a non-null `escape` handle is invalid/stale.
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

/// Scans an [`RDouble`] slice in 4-wide SIMD-vectorizable chunks (`AVX2` / `NEON` / `WASM v128`)
/// to determine whether zero `NA_real_` (`1954`) lanes are present.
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

/// Hexagonal runtime session port backing all zero-copy [`RookContext`] C23 FFI operations.
pub trait FfiSessionPort {
    /// Checks whether `h` currently resolves to a live handle.
    ///
    /// # Arguments
    /// * `h` - Candidate [`RookHandle`].
    ///
    /// # Returns
    /// `true` if `h` is live.
    fn handle_is_valid(&self, h: RookHandle) -> bool;

    /// Returns the [`RookFfiTypeTag`] of `h`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Resolved [`RookFfiTypeTag`].
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_type(&self, h: RookHandle) -> RookResult<RookFfiTypeTag>;

    /// Returns the logical element length of `h` (`0` for `NULL`).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Element count as `u64`.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn handle_len(&self, h: RookHandle) -> RookResult<u64>;

    /// Returns the active Copy-On-Modify strong reference count (`1` when uniquely owned).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Reference count (`>= 1`).
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn cow_refcount(&self, h: RookHandle) -> RookResult<u32>;

    /// Returns `true` when `h` is a `double` vector currently proven free of `NA_real_`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `no_na` holds.
    ///
    /// # Errors
    /// Returns [`RookError::FfiStaleOrInvalidHandle`] if `h` is invalid.
    fn is_no_na_dbl(&self, h: RookHandle) -> RookResult<bool>;

    /// Pushes a nested RAII handle scope.
    ///
    /// # Returns
    /// Newly created [`RookPinScope`].
    fn scope_push(&mut self) -> RookPinScope;

    /// Pops `scope`, preserving `escape` in the enclosing scope and freeing other temporary handles.
    ///
    /// # Arguments
    /// * `scope` - Matching [`RookPinScope`].
    /// * `escape` - Optional [`RookHandle`] to promote.
    ///
    /// # Returns
    /// Escaped [`RookHandle`] (or [`RookHandle::NULL`]).
    ///
    /// # Errors
    /// Returns [`RookError`] on mismatched scope or invalid `escape`.
    fn scope_pop(&mut self, scope: RookPinScope, escape: RookHandle) -> RookResult<RookHandle>;

    /// Deep-clones the R value behind `h` into a uniquely-owned (`refcount == 1`) handle.
    ///
    /// # Arguments
    /// * `h` - Source [`RookHandle`].
    ///
    /// # Returns
    /// Fresh [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid.
    fn clone_value(&mut self, h: RookHandle) -> RookResult<RookHandle>;

    /// Returns a zero-copy read-only `*const f64` pointer into a `double` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const f64` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `double`.
    fn ro_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*const f64>;

    /// Returns a zero-copy read-only `*const i32` pointer into an `integer` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const i32` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `integer`.
    fn ro_int_ptr(&mut self, h: RookHandle) -> RookResult<*const i32>;

    /// Returns a zero-copy read-only `*const u8` pointer into a `logical` vector `h` (`0/1/2`).
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const u8` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `logical`.
    fn ro_lgl_ptr(&mut self, h: RookHandle) -> RookResult<*const u8>;

    /// Returns a zero-copy read-only `*const u8` pointer into a `raw` byte vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const u8` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `raw`.
    fn ro_raw_ptr(&mut self, h: RookHandle) -> RookResult<*const u8>;

    /// Returns a zero-copy read-only `*const RookFfiComplex` pointer into a `complex` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*const RookFfiComplex` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `complex`.
    fn ro_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*const RookFfiComplex>;

    /// Returns a writable `*mut f64` pointer into `h` (`0` COW copies when `strong_count == 1`,
    /// `1` automatic COW clone when `strong_count > 1`).
    ///
    /// # Arguments
    /// * `h` - Target `double` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut f64` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `double`.
    fn rw_dbl_ptr(&mut self, h: RookHandle) -> RookResult<*mut f64>;

    /// Returns a writable `*mut i32` pointer into `h` (`0` COW copies when `strong_count == 1`,
    /// `1` automatic COW clone when `strong_count > 1`).
    ///
    /// # Arguments
    /// * `h` - Target `integer` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut i32` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `integer`.
    fn rw_int_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32>;

    /// Returns a writable `*mut u8` pointer into `h` (`0` COW copies when `strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `raw` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut u8` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `raw`.
    fn rw_raw_ptr(&mut self, h: RookHandle) -> RookResult<*mut u8>;

    /// Returns a writable `*mut RookFfiComplex` pointer into `h` (`0` COW copies when `strong_count == 1`).
    ///
    /// # Arguments
    /// * `h` - Target `complex` [`RookHandle`].
    ///
    /// # Returns
    /// Direct `*mut RookFfiComplex` pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `complex`.
    fn rw_cplx_ptr(&mut self, h: RookHandle) -> RookResult<*mut RookFfiComplex>;

    /// Returns a staged `int32_t*` (`0 / 1 / INT32_MIN`) compatibility buffer for `LOGICAL(x)`,
    /// synchronized back into validated [`RLogical`] lanes upon return.
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    ///
    /// # Returns
    /// Writable `*mut i32` buffer pointer.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or not `logical`.
    fn compat_lgl_i32_ptr(&mut self, h: RookHandle) -> RookResult<*mut i32>;

    /// Allocates a zero-initialized uniquely-owned `double` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut f64)`.
    fn new_dbl(&mut self, len: usize) -> (RookHandle, *mut f64);

    /// Allocates a zero-initialized uniquely-owned `integer` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut i32)`.
    fn new_int(&mut self, len: usize) -> (RookHandle, *mut i32);

    /// Allocates a `FALSE`-initialized uniquely-owned `logical` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_lgl(&mut self, len: usize) -> RookHandle;

    /// Sets `index` (0-based) of logical vector `h` to `val` (triggering COW if shared).
    ///
    /// # Arguments
    /// * `h` - Target `logical` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `val` - Validated [`RLogical`] scalar.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, type mismatch, or out-of-bounds index.
    fn set_lgl_elem(&mut self, h: RookHandle, index: usize, val: RLogical) -> RookResult<()>;

    /// Allocates a zero-initialized uniquely-owned `raw` byte vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated byte count.
    ///
    /// # Returns
    /// `(RookHandle, *mut u8)`.
    fn new_raw(&mut self, len: usize) -> (RookHandle, *mut u8);

    /// Allocates a zero-initialized uniquely-owned `complex` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// `(RookHandle, *mut RookFfiComplex)`.
    fn new_cplx(&mut self, len: usize) -> (RookHandle, *mut RookFfiComplex);

    /// Allocates an empty-string-initialized `character` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_chr(&mut self, len: usize) -> RookHandle;

    /// Allocates a `NULL`-initialized generic `list` vector of length `len`.
    ///
    /// # Arguments
    /// * `len` - Validated element count.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn new_list(&mut self, len: usize) -> RookHandle;

    /// Allocates a 1-element `character` vector (`None` produces `NA_character_`).
    ///
    /// # Arguments
    /// * `text` - Optional UTF-8 string slice.
    ///
    /// # Returns
    /// Allocated [`RookHandle`].
    fn scalar_str(&mut self, text: Option<&str>) -> RookHandle;

    /// Returns a zero-copy UTF-8 slice view into element `index` (0-based) of `character` vector `h`.
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// [`RookFfiUtf8View`].
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-character type, or out-of-bounds index.
    fn str_utf8_view(&self, h: RookHandle, index: usize) -> RookResult<RookFfiUtf8View>;

    /// Sets element `index` (0-based) of `character` vector `h` to `text` (`None` = `NA_character_`).
    ///
    /// # Arguments
    /// * `h` - Target `character` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `text` - Optional UTF-8 string value.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-character type, or out-of-bounds index.
    fn set_str_elem(&mut self, h: RookHandle, index: usize, text: Option<&str>) -> RookResult<()>;

    /// Extracts element `index` (0-based) from generic `list` `list_h`.
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    ///
    /// # Returns
    /// [`RookHandle`] for the extracted element.
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-list type, or out-of-bounds index.
    fn list_get(&mut self, list_h: RookHandle, index: usize) -> RookResult<RookHandle>;

    /// Replaces element `index` (0-based) of generic `list` `list_h` with `elem_h` (COW-safe).
    ///
    /// # Arguments
    /// * `list_h` - Target `list` [`RookHandle`].
    /// * `index` - Zero-based element index.
    /// * `elem_h` - Replacement element [`RookHandle`] (`RookHandle::NULL` stores `RVal::Null`).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle, non-list type, or out-of-bounds index.
    fn list_set(&mut self, list_h: RookHandle, index: usize, elem_h: RookHandle) -> RookResult<()>;

    /// Reads attribute `attr_name` (`"names"`, `"dim"`, `"class"`, or custom) from `h`.
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `attr_name` - Attribute key name.
    ///
    /// # Returns
    /// Attribute [`RookHandle`] (`RookHandle::NULL` when absent).
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid.
    fn get_attr(&mut self, h: RookHandle, attr_name: &str) -> RookResult<RookHandle>;

    /// Sets or removes (`val_h.is_null()`) attribute `attr_name` on `h` (COW-safe).
    ///
    /// # Arguments
    /// * `h` - Target object [`RookHandle`].
    /// * `attr_name` - Attribute key name.
    /// * `val_h` - Attribute value [`RookHandle`] (`RookHandle::NULL` removes the attribute).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid handle or invalid attribute domain (`dim` product mismatch, etc.).
    fn set_attr(&mut self, h: RookHandle, attr_name: &str, val_h: RookHandle) -> RookResult<()>;

    /// Returns a [`RookHandle`] referencing `.GlobalEnv`.
    ///
    /// # Returns
    /// `.GlobalEnv` [`RookHandle`].
    fn global_env(&mut self) -> RookHandle;

    /// Looks up `sym` inside environment `env_h` (walking parents when `inherits` is `true`).
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Variable name to resolve.
    /// * `inherits` - Whether to search enclosing environments.
    ///
    /// # Returns
    /// Bound value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `env_h` is not an environment, `sym` is unbound, or forcing a promise fails.
    fn env_get(&mut self, env_h: RookHandle, sym: &str, inherits: bool) -> RookResult<RookHandle>;

    /// Binds `sym` to `val_h` inside environment `env_h` (respecting sealed/locked environments!).
    ///
    /// # Arguments
    /// * `env_h` - Environment [`RookHandle`].
    /// * `sym` - Binding symbol name.
    /// * `val_h` - Value [`RookHandle`] (`RookHandle::NULL` binds `RVal::Null`).
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] if `env_h` is invalid, not an environment, or sealed (`E1404`).
    fn env_set(&mut self, env_h: RookHandle, sym: &str, val_h: RookHandle) -> RookResult<()>;

    /// Invokes an R `closure` or `builtin` `fun_h` with positional `args` without `longjmp`.
    ///
    /// # Arguments
    /// * `fun_h` - Callable [`RookHandle`].
    /// * `args` - Positional argument [`RookHandle`] slice.
    ///
    /// # Returns
    /// Returned value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `fun_h` is not callable or the R call raises an uncaught error.
    fn call_closure(&mut self, fun_h: RookHandle, args: &[RookHandle]) -> RookResult<RookHandle>;

    /// Reads slot `slot_name` from an `S4` object `s4_h`.
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    ///
    /// # Returns
    /// Slot value [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `s4_h` is not `S4` or `slot_name` does not exist.
    fn s4_get_slot(&mut self, s4_h: RookHandle, slot_name: &str) -> RookResult<RookHandle>;

    /// Writes `val_h` into slot `slot_name` on `S4` object `s4_h` (COW-safe).
    ///
    /// # Arguments
    /// * `s4_h` - Target `S4` [`RookHandle`].
    /// * `slot_name` - Slot identifier.
    /// * `val_h` - Replacement slot value [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] if `s4_h` is not `S4` or `slot_name` is invalid.
    fn s4_set_slot(
        &mut self,
        s4_h: RookHandle,
        slot_name: &str,
        val_h: RookHandle,
    ) -> RookResult<()>;

    /// Creates an `ExternalPtr` wrapping `addr`, `tag_h`, `prot_h`, and optional deterministic C `finalizer`.
    ///
    /// # Arguments
    /// * `addr` - Opaque C pointer (`*mut c_void`).
    /// * `tag_h` - Optional R tag object handle (`RookHandle::NULL` for `NULL`).
    /// * `prot_h` - Optional R protected object handle (`RookHandle::NULL` for `NULL`).
    /// * `finalizer` - Optional deterministic C finalizer callback.
    ///
    /// # Returns
    /// `ExternalPtr` [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `tag_h` or `prot_h` is stale.
    fn make_extptr(
        &mut self,
        addr: *mut c_void,
        tag_h: RookHandle,
        prot_h: RookHandle,
        finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle>;

    /// Returns the raw `*mut c_void` stored inside `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Stored C pointer (`null_mut()` if cleared).
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_addr(&self, ext_h: RookHandle) -> RookResult<*mut c_void>;

    /// Clears `ext_h`'s pointer to `null_mut()` and runs its C finalizer deterministically if not yet run.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_clear(&mut self, ext_h: RookHandle) -> RookResult<()>;

    /// Returns the `tag` object handle attached to `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Tag [`RookHandle`] (`RookHandle::NULL` when `NULL`).
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_tag(&mut self, ext_h: RookHandle) -> RookResult<RookHandle>;

    /// Returns the `protected` object handle attached to `ext_h`.
    ///
    /// # Arguments
    /// * `ext_h` - `ExternalPtr` [`RookHandle`].
    ///
    /// # Returns
    /// Protected [`RookHandle`] (`RookHandle::NULL` when `NULL`).
    ///
    /// # Errors
    /// Returns [`RookError`] if `ext_h` is invalid or not an `ExternalPtr`.
    fn extptr_prot(&mut self, ext_h: RookHandle) -> RookResult<RookHandle>;

    /// Registers a custom `C23` foreign `AltRep` class descriptor and returns its [`AltRepClassId`].
    ///
    /// # Arguments
    /// * `class_name` - Non-empty `AltRep` class name.
    /// * `package_name` - Non-empty owning package name.
    /// * `vtable` - Foreign `C23` callback method table.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `class_name` or `package_name` is empty.
    fn register_altrep_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId>;

    /// Instantiates a registered `C23` foreign `AltRep` vector handle.
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `len` - Logical 64-bit element count.
    /// * `state_addr` - Opaque `void*` foreign state address.
    /// * `state_finalizer` - Optional deterministic C finalizer freeing `state_addr`.
    ///
    /// # Returns
    /// New `AltRep` vector [`RookHandle`].
    ///
    /// # Errors
    /// Returns [`RookError`] if `class_id` is unknown or not a foreign C23 class.
    fn make_altrep(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state_addr: usize,
        state_finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<RookHandle>;

    /// Queries whether `h` references an unmaterialized [`crate::altrep::AltRepVector`] or `CompactSeq`.
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// `true` when `h` is backed by an unmaterialized `AltRep` representation.
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or stale.
    fn is_altrep(&self, h: RookHandle) -> RookResult<bool>;

    /// Returns the raw 1-based [`AltRepClassId`] of `h` (`0` if `h` is not an `AltRep` vector).
    ///
    /// # Arguments
    /// * `h` - Target [`RookHandle`].
    ///
    /// # Returns
    /// Raw 1-based class id (`0` when eager/non-`AltRep`).
    ///
    /// # Errors
    /// Returns [`RookError`] if `h` is invalid or stale.
    fn altrep_class_id(&self, h: RookHandle) -> RookResult<u32>;

    /// Synchronizes any staged compatibility buffers and re-verifies `no_na` invariants on dirty `double` vectors.
    ///
    /// # Returns
    /// `Ok(())` on clean synchronization.
    ///
    /// # Errors
    /// Propagates synchronization errors.
    fn sync_dirty_buffers(&mut self) -> RookResult<()>;
}

/// Opaque C23 execution context passed as `RookContext*` to foreign C/C++/Rust/Fortran callables.
pub struct RookContext {
    /// Lifetime-scoped pointer to the active [`FfiSessionPort`], cleared immediately on return.
    port: Option<*mut (dyn FfiSessionPort + 'static)>,
    /// Most recent structured status code.
    last_status: RookFfiStatus,
    /// Pending structured error message raised by C or failed FFI operations.
    pending_error: Option<String>,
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
    /// Constructs an inactive [`RookContext`] (primarily for defensive unit-test coverage of detached contexts).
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

    /// Maps a [`RookError`] to its corresponding [`RookFfiStatus`], recording the diagnostic message.
    ///
    /// # Arguments
    /// * `err` - Encountered [`RookError`].
    /// * `fallback` - Default [`RookFfiStatus`] for runtime errors.
    ///
    /// # Returns
    /// Classified [`RookFfiStatus`].
    fn record_err(&mut self, err: &RookError, fallback: RookFfiStatus) -> RookFfiStatus {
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

/// Invokes a zero-copy [`RookHandleKernelFn`] against `port` and `args`, synchronizing dirty buffers
/// and converting any pending error into [`RookError`].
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
#[allow(clippy::transmute_ptr_to_ptr)]
pub fn invoke_handle_kernel<'p>(
    port: &'p mut (dyn FfiSessionPort + 'p),
    func: RookHandleKernelFn,
    args: &[RookHandle],
) -> RookResult<RookHandle> {
    let raw_port: *mut (dyn FfiSessionPort + 'p) = core::ptr::from_mut(port);
    // SAFETY: `raw_port` is only dereferenced while `func` runs synchronously below, and
    // `ContextPortResetGuard` unconditionally clears `ctx.port = None` before `port`'s `'p` borrow ends.
    let erased_port: *mut (dyn FfiSessionPort + 'static) =
        unsafe { core::mem::transmute(raw_port) };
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
unsafe fn borrow_ctx_ref<'a>(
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

/// Resolves a mutable `*mut RookContext` and runs `op` with `(&mut RookContext, &mut dyn FfiSessionPort)`.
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
unsafe fn with_ctx_mut<R>(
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
unsafe fn decode_c_utf8<'a>(ptr: *const u8, len: usize) -> RookResult<&'a str> {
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

// ============================================================================
// Exported C23 `rook_ext.h` Entrypoints
// ============================================================================

/// Returns the canonical null [`RookHandle`] (`{ 0, 0 }`).
///
/// # Returns
/// [`RookHandle::NULL`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn rook_ffi_null_handle() -> RookHandle {
    RookHandle::NULL
}

/// Returns `true` when `h` is [`RookHandle::NULL`] (`slot == 0 || generation == 0`).
///
/// # Arguments
/// * `h` - Handle to inspect.
///
/// # Returns
/// `true` if `h` is null.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const extern "C" fn rook_ffi_handle_is_null(h: RookHandle) -> bool {
    h.is_null()
}

/// Returns `true` when `ctx` is active and `h` resolves to a live, non-stale handle.
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Candidate [`RookHandle`].
///
/// # Returns
/// `true` if `h` is currently valid in `ctx`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_handle_is_valid(ctx: *const RookContext, h: RookHandle) -> bool {
    // SAFETY: Forwarded from caller precondition.
    unsafe { borrow_ctx_ref(ctx) }.is_some_and(|(_, port)| port.handle_is_valid(h))
}

/// Returns the most recent [`RookFfiStatus`] recorded on `ctx` (`NullContext` if `ctx` is null).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
///
/// # Returns
/// Most recent [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const unsafe extern "C" fn rook_ffi_last_status(ctx: *const RookContext) -> RookFfiStatus {
    if ctx.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookContext`.
    unsafe { (*ctx).last_status }
}

/// Records a structured UTF-8 runtime error on `ctx` without C `longjmp`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer (null-safe).
/// * `msg_ptr` - Optional UTF-8 error message byte pointer.
/// * `msg_len` - Byte length of `msg_ptr`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `msg_ptr` is
/// non-null and `msg_len > 0`, `msg_ptr` must reference `msg_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_raise_error(
    ctx: *mut RookContext,
    msg_ptr: *const u8,
    msg_len: usize,
) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookContext`.
    let c = unsafe { &mut *ctx };
    let msg = if msg_ptr.is_null() || msg_len == 0 {
        "foreign extension kernel error".to_owned()
    } else {
        // SAFETY: Caller guarantees `msg_ptr` points to `msg_len` readable bytes.
        let bytes = unsafe { core::slice::from_raw_parts(msg_ptr, msg_len) };
        String::from_utf8_lossy(bytes).into_owned()
    };
    c.last_status = RookFfiStatus::EvalError;
    c.pending_error = Some(msg);
}

/// Clears any pending error recorded on `ctx` and resets `last_status` to [`RookFfiStatus::Ok`].
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer (null-safe).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_clear_error(ctx: *mut RookContext) {
    if ctx.is_null() {
        return;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid mutable `RookContext`.
    let c = unsafe { &mut *ctx };
    c.pending_error = None;
    c.last_status = RookFfiStatus::Ok;
}

/// Queries whether `ctx` currently holds a pending error.
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
///
/// # Returns
/// `true` if `ctx` is non-null and has a pending error.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub const unsafe extern "C" fn rook_ffi_ctx_has_error(ctx: *const RookContext) -> bool {
    if ctx.is_null() {
        return false;
    }
    // SAFETY: Caller guarantees non-null `ctx` references a valid `RookContext`.
    unsafe { (*ctx).pending_error.is_some() }
}

/// Pushes a new RAII handle protection scope onto `ctx`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
///
/// # Returns
/// Generational [`RookPinScope`] (`RookPinScope::INVALID` if `ctx` is null/inactive).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scope_push(ctx: *mut RookContext) -> RookPinScope {
    // SAFETY: Forwarded from caller precondition.
    unsafe { with_ctx_mut(ctx, RookPinScope::INVALID, |_, port| port.scope_push()) }
}

/// Pops `scope` from `ctx`, promoting `escape` (`RookHandle::NULL` to keep none) to the parent scope
/// and deterministically freeing all other handles allocated within `scope`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `scope` - [`RookPinScope`] returned by [`rook_ffi_scope_push`].
/// * `escape` - Optional [`RookHandle`] to preserve in the enclosing scope.
///
/// # Returns
/// Escaped [`RookHandle`] (or [`RookHandle::NULL`] on error / null escape).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scope_pop(
    ctx: *mut RookContext,
    scope: RookPinScope,
    escape: RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.scope_pop(scope, escape).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::ScopeMismatch);
                RookHandle::NULL
            })
        })
    }
}

/// Deep-clones the R object referenced by `h` into a fresh single-owner (`refcount == 1`) handle.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Source [`RookHandle`].
///
/// # Returns
/// Cloned [`RookHandle`] (`RookHandle::NULL` on invalid handle or null `ctx`).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_clone_value(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.clone_value(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::InvalidHandle);
                RookHandle::NULL
            })
        })
    }
}

/// Returns the [`RookFfiTypeTag`] of `h` (`RookFfiTypeTag::Null` for `RookHandle::NULL`).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// [`RookFfiTypeTag`] (`RookFfiTypeTag::Other` if `ctx` is null or `h` is stale).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_handle_type(
    ctx: *const RookContext,
    h: RookHandle,
) -> RookFfiTypeTag {
    if h.is_null() {
        return RookFfiTypeTag::Null;
    }
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return RookFfiTypeTag::Other;
    };
    port.handle_type(h).unwrap_or(RookFfiTypeTag::Other)
}

/// Returns the element length of `h` (`0` for `NULL`, invalid handle, or null `ctx`).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// Element count as `u64`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_handle_len(ctx: *const RookContext, h: RookHandle) -> u64 {
    if h.is_null() {
        return 0;
    }
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return 0;
    };
    port.handle_len(h).unwrap_or(0)
}

/// Returns the Copy-On-Modify strong reference count of `h` (`1` = single-owner in-place mutable, `0` if invalid).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// Strong reference count (`0` on null/invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_cow_refcount(ctx: *const RookContext, h: RookHandle) -> u32 {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return 0;
    };
    port.cow_refcount(h).unwrap_or(0)
}

/// Returns `true` when `h` is a `double` vector currently proven free of `NA_real_` (`1954`).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer (null-safe).
/// * `h` - Target [`RookHandle`].
///
/// # Returns
/// `true` iff `no_na` fast-path invariant holds.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_is_no_na_dbl(ctx: *const RookContext, h: RookHandle) -> bool {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return false;
    };
    port.is_no_na_dbl(h).unwrap_or(false)
}

/// Returns a direct zero-copy read-only `*const f64` pointer into `double` vector `h` (`null` on mismatch).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `double` [`RookHandle`].
///
/// # Returns
/// Direct `*const f64` pointer into `VecBox::storage` (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_dbl_ptr(ctx: *mut RookContext, h: RookHandle) -> *const f64 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_dbl_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const i32` pointer into `integer` vector `h` (`null` on mismatch).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `integer` [`RookHandle`].
///
/// # Returns
/// Direct `*const i32` pointer into `VecBox::storage` (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_int_ptr(ctx: *mut RookContext, h: RookHandle) -> *const i32 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_int_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const u8` (`0 = FALSE, 1 = TRUE, 2 = NA`) pointer into `logical` vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `logical` [`RookHandle`].
///
/// # Returns
/// Direct `*const u8` pointer into `VecBox::storage` (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_lgl_ptr(ctx: *mut RookContext, h: RookHandle) -> *const u8 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_lgl_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const u8` pointer into `raw` byte vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `raw` [`RookHandle`].
///
/// # Returns
/// Direct `*const u8` pointer into `VecBox::storage` (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_raw_ptr(ctx: *mut RookContext, h: RookHandle) -> *const u8 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_raw_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a direct zero-copy read-only `*const RookFfiComplex` pointer into `complex` vector `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `complex` [`RookHandle`].
///
/// # Returns
/// Direct `*const RookFfiComplex` pointer into `VecBox::storage` (`null` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_ro_cplx_ptr(
    ctx: *mut RookContext,
    h: RookHandle,
) -> *const RookFfiComplex {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null(), |c, port| {
            port.ro_cplx_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null()
            })
        })
    }
}

/// Returns a writable `*mut f64` pointer into `double` vector `h` (`0` COW copies when `Rc::strong_count == 1`;
/// triggers a single automatic COW clone when `> 1` and re-verifies `no_na` upon return).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `double` [`RookHandle`].
///
/// # Returns
/// Writable `*mut f64` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_dbl_ptr(ctx: *mut RookContext, h: RookHandle) -> *mut f64 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_dbl_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a writable `*mut i32` pointer into `integer` vector `h` (`0` COW copies when `Rc::strong_count == 1`;
/// triggers a single automatic COW clone when `> 1`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `integer` [`RookHandle`].
///
/// # Returns
/// Writable `*mut i32` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_int_ptr(ctx: *mut RookContext, h: RookHandle) -> *mut i32 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_int_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a writable `*mut u8` pointer into `raw` vector `h` (`0` COW copies when `Rc::strong_count == 1`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `raw` [`RookHandle`].
///
/// # Returns
/// Writable `*mut u8` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_raw_ptr(ctx: *mut RookContext, h: RookHandle) -> *mut u8 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_raw_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a writable `*mut RookFfiComplex` pointer into `complex` vector `h` (`0` COW copies when `Rc::strong_count == 1`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `complex` [`RookHandle`].
///
/// # Returns
/// Writable `*mut RookFfiComplex` pointer (`null_mut()` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_rw_cplx_ptr(
    ctx: *mut RookContext,
    h: RookHandle,
) -> *mut RookFfiComplex {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.rw_cplx_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Returns a compatibility `int32_t*` (`0 / 1 / INT32_MIN`) logical pointer for `rook_compat_api.h` `LOGICAL(x)`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `logical` [`RookHandle`].
///
/// # Returns
/// Writable `*mut i32` pointer synchronized back into validated [`RLogical`] elements.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_compat_lgl_i32_ptr(
    ctx: *mut RookContext,
    h: RookHandle,
) -> *mut i32 {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, core::ptr::null_mut(), |c, port| {
            port.compat_lgl_i32_ptr(h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                core::ptr::null_mut()
            })
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `double` vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut f64` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut f64`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_dbl(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut f64,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 8, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_dbl length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_dbl(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `integer` vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut i32` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut i32`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_int(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut i32,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 4, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_int length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_int(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates a uniquely-owned `FALSE`-initialized `logical` vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_lgl(ctx: *mut RookContext, len: u64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 1, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_lgl length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            port.new_lgl(n)
        })
    }
}

/// Writes a validated logical byte code (`0 = FALSE, 1 = TRUE, >= 2 = NA`) at `index` (0-based) of `h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `logical` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `code` - Logical byte code (`0`, `1`, or `2`).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_lgl_elem(
    ctx: *mut RookContext,
    h: RookHandle,
    index: u64,
    code: u8,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            match port.set_lgl_elem(h, idx, RLogical::from_ffi_u8(code)) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::IndexOutOfBounds),
            }
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `raw` byte vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested byte length (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut u8` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut u8`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_raw(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut u8,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 1, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_raw length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_raw(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates a uniquely-owned zero-initialized `complex` vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
/// * `out_ptr` - Optional output pointer receiving the direct `*mut RookFfiComplex` buffer address.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `out_ptr` is non-null,
/// it must be writable for a single `*mut RookFfiComplex`.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_cplx(
    ctx: *mut RookContext,
    len: u64,
    out_ptr: *mut *mut RookFfiComplex,
) -> RookHandle {
    if !out_ptr.is_null() {
        // SAFETY: Caller guarantees non-null `out_ptr` is writable.
        unsafe { *out_ptr = core::ptr::null_mut() };
    }
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 16, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_cplx length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            let (h, ptr) = port.new_cplx(n);
            if !out_ptr.is_null() {
                *out_ptr = ptr;
            }
            h
        })
    }
}

/// Allocates an empty-string-initialized `character` vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_chr(ctx: *mut RookContext, len: u64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 8, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_chr length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            port.new_chr(n)
        })
    }
}

/// Allocates a `NULL`-initialized generic `list` vector of length `len` in the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `len` - Requested element count (`<= MAX_FFI_ALLOC_ELEMS`).
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_new_list(ctx: *mut RookContext, len: u64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let Ok(n) = check_ffi_alloc_len(len, 16, PointerWidth::host()) else {
                c.last_status = RookFfiStatus::AllocLimitExceeded;
                c.pending_error = Some(format!(
                    "rook_ffi_new_list length {len} exceeds maximum {MAX_FFI_ALLOC_ELEMS}"
                ));
                return RookHandle::NULL;
            };
            port.new_list(n)
        })
    }
}

/// Allocates a 1-element `double` vector initialized to `val`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `val` - IEEE-754 `f64` scalar (preserves `NA_real_` payload `1954`).
///
/// # Returns
/// Allocated [`RookHandle`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_dbl(ctx: *mut RookContext, val: f64) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |_, port| {
            let (h, ptr) = port.new_dbl(1);
            *ptr = f64::from_bits(RDouble::from_raw_bits_normalized(val.to_bits()).to_bits());
            h
        })
    }
}

/// Allocates a 1-element `integer` vector initialized to `val` (`INT32_MIN` == `NA_integer_`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `val` - Signed 32-bit integer scalar.
///
/// # Returns
/// Allocated [`RookHandle`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_int(ctx: *mut RookContext, val: i32) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |_, port| {
            let (h, ptr) = port.new_int(1);
            *ptr = RInteger::from_raw_abi(val).raw_abi();
            h
        })
    }
}

/// Allocates a 1-element `logical` vector initialized from `code` (`0 = FALSE, 1 = TRUE, >= 2 = NA`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `code` - 1-byte logical code.
///
/// # Returns
/// Allocated [`RookHandle`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_lgl(ctx: *mut RookContext, code: u8) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |_, port| {
            let h = port.new_lgl(1);
            let _ = port.set_lgl_elem(h, 0, RLogical::from_ffi_u8(code));
            h
        })
    }
}

/// Allocates a 1-element `character` vector from `(utf8_ptr, utf8_len)` (or `NA_character_` when `is_na`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `utf8_ptr` - UTF-8 string byte pointer (ignored when `is_na` or `utf8_len == 0`).
/// * `utf8_len` - UTF-8 byte length.
/// * `is_na` - `true` to allocate `NA_character_`.
///
/// # Returns
/// Allocated [`RookHandle`] (`RookHandle::NULL` on invalid UTF-8 or null `ctx`).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!is_na`,
/// `!utf8_ptr.is_null()`, and `utf8_len > 0`, `utf8_ptr` must reference `utf8_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_scalar_str(
    ctx: *mut RookContext,
    utf8_ptr: *const u8,
    utf8_len: usize,
    is_na: bool,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            if is_na {
                return port.scalar_str(None);
            }
            match decode_c_utf8(utf8_ptr, utf8_len) {
                Ok(s) => port.scalar_str(Some(s)),
                Err(e) => {
                    let _ = c.record_err(&e, RookFfiStatus::EvalError);
                    RookHandle::NULL
                }
            }
        })
    }
}

/// Inspects element `index` (0-based) of `character` vector `h` as a zero-copy [`RookFfiUtf8View`].
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer.
/// * `h` - Target `character` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `out_view` - Writable output pointer receiving [`RookFfiUtf8View`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`]. If `out_view` is non-null,
/// it must point to writable memory for one [`RookFfiUtf8View`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_str_utf8_view(
    ctx: *const RookContext,
    h: RookHandle,
    index: u64,
    out_view: *mut RookFfiUtf8View,
) -> RookFfiStatus {
    if out_view.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_view` is writable.
    unsafe { *out_view = RookFfiUtf8View::default() };
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return RookFfiStatus::NullContext;
    };
    let idx = usize::try_from(index).unwrap_or(usize::MAX);
    match port.str_utf8_view(h, idx) {
        Ok(view) => {
            // SAFETY: `out_view` was verified non-null above.
            unsafe { *out_view = view };
            RookFfiStatus::Ok
        }
        Err(RookError::FfiStaleOrInvalidHandle { .. }) => RookFfiStatus::InvalidHandle,
        Err(_) => {
            if port.handle_type(h).ok() == Some(RookFfiTypeTag::Character) {
                RookFfiStatus::IndexOutOfBounds
            } else {
                RookFfiStatus::TypeMismatch
            }
        }
    }
}

/// Replaces element `index` (0-based) of `character` vector `h` with `(utf8_ptr, utf8_len)` or `NA_character_`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target `character` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `utf8_ptr` - UTF-8 string byte pointer.
/// * `utf8_len` - UTF-8 byte length.
/// * `is_na` - `true` to store `NA_character_`.
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!is_na`,
/// `!utf8_ptr.is_null()`, and `utf8_len > 0`, `utf8_ptr` must reference `utf8_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_str_elem(
    ctx: *mut RookContext,
    h: RookHandle,
    index: u64,
    utf8_ptr: *const u8,
    utf8_len: usize,
    is_na: bool,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            let opt_str = if is_na {
                None
            } else {
                match decode_c_utf8(utf8_ptr, utf8_len) {
                    Ok(s) => Some(s),
                    Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
                }
            };
            match port.set_str_elem(h, idx, opt_str) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::IndexOutOfBounds),
            }
        })
    }
}

/// Extracts element `index` (0-based) from generic `list` `list_h` into the active pin scope.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `list_h` - Target `list` [`RookHandle`].
/// * `index` - Zero-based element index.
///
/// # Returns
/// Extracted element [`RookHandle`] (`RookHandle::NULL` for `NULL` elements or on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_list_get(
    ctx: *mut RookContext,
    list_h: RookHandle,
    index: u64,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            port.list_get(list_h, idx).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::IndexOutOfBounds);
                RookHandle::NULL
            })
        })
    }
}

/// Sets element `index` (0-based) of generic `list` `list_h` to `elem_h` (COW-safe).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `list_h` - Target `list` [`RookHandle`].
/// * `index` - Zero-based element index.
/// * `elem_h` - Element [`RookHandle`] (`RookHandle::NULL` stores `NULL`).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_list_set(
    ctx: *mut RookContext,
    list_h: RookHandle,
    index: u64,
    elem_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let idx = usize::try_from(index).unwrap_or(usize::MAX);
            match port.list_set(list_h, idx, elem_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::IndexOutOfBounds),
            }
        })
    }
}

/// Reads `names(h)` into the active pin scope (`RookHandle::NULL` if unnamed).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
///
/// # Returns
/// Character vector [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_names(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, h, b"names".as_ptr(), 5) }
}

/// Sets `names(h) <- names_h` (`RookHandle::NULL` removes `names`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `names_h` - Replacement `character` [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_names(
    ctx: *mut RookContext,
    h: RookHandle,
    names_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_set_attr(ctx, h, b"names".as_ptr(), 5, names_h) }
}

/// Reads `dim(h)` into the active pin scope (`RookHandle::NULL` if 1-D vector).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
///
/// # Returns
/// Integer vector [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_dim(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, h, b"dim".as_ptr(), 3) }
}

/// Sets `dim(h) <- dim_h` (`RookHandle::NULL` drops dimensions).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `dim_h` - Replacement `integer` [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_dim(
    ctx: *mut RookContext,
    h: RookHandle,
    dim_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_set_attr(ctx, h, b"dim".as_ptr(), 3, dim_h) }
}

/// Reads explicit `oldClass(h)` into the active pin scope (`RookHandle::NULL` if unclassed).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
///
/// # Returns
/// Character vector [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_class(ctx: *mut RookContext, h: RookHandle) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_get_attr(ctx, h, b"class".as_ptr(), 5) }
}

/// Sets `class(h) <- class_h` (`RookHandle::NULL` unclasses `h`).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `class_h` - Replacement `character` [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_class(
    ctx: *mut RookContext,
    h: RookHandle,
    class_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe { rook_ffi_set_attr(ctx, h, b"class".as_ptr(), 5, class_h) }
}

/// Reads arbitrary attribute `(name_ptr, name_len)` from `h` (`RookHandle::NULL` if absent).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `name_ptr` - UTF-8 attribute name pointer.
/// * `name_len` - UTF-8 attribute name byte length.
///
/// # Returns
/// Attribute value [`RookHandle`] or [`RookHandle::NULL`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!name_ptr.is_null()`
/// and `name_len > 0`, `name_ptr` must reference `name_len` readable bytes.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_get_attr(
    ctx: *mut RookContext,
    h: RookHandle,
    name_ptr: *const u8,
    name_len: usize,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            let attr_name = match decode_c_utf8(name_ptr, name_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookHandle::NULL;
                }
                Err(e) => {
                    let _ = c.record_err(&e, RookFfiStatus::EvalError);
                    return RookHandle::NULL;
                }
            };
            port.get_attr(h, attr_name).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::InvalidHandle);
                RookHandle::NULL
            })
        })
    }
}

/// Sets or removes (`val_h.is_null()`) attribute `(name_ptr, name_len)` on `h` (COW-safe).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `h` - Target object [`RookHandle`].
/// * `name_ptr` - UTF-8 attribute name pointer.
/// * `name_len` - UTF-8 attribute name byte length.
/// * `val_h` - Replacement attribute value [`RookHandle`] (`RookHandle::NULL` deletes attribute).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!name_ptr.is_null()`
/// and `name_len > 0`, `name_ptr` must reference `name_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_set_attr(
    ctx: *mut RookContext,
    h: RookHandle,
    name_ptr: *const u8,
    name_len: usize,
    val_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let attr_name = match decode_c_utf8(name_ptr, name_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.set_attr(h, attr_name, val_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Returns a [`RookHandle`] referencing the session's `.GlobalEnv`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
///
/// # Returns
/// `.GlobalEnv` [`RookHandle`] (`RookHandle::NULL` if `ctx` is null/inactive).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_global_env(ctx: *mut RookContext) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe { with_ctx_mut(ctx, RookHandle::NULL, |_, port| port.global_env()) }
}

/// Resolves symbol `(sym_ptr, sym_len)` inside environment `env_h`, writing the result to `*out_val`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `env_h` - Environment [`RookHandle`].
/// * `sym_ptr` - UTF-8 symbol name byte pointer.
/// * `sym_len` - UTF-8 symbol name byte length.
/// * `inherits` - `true` to search enclosing environments.
/// * `out_val` - Writable output pointer receiving the resolved [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!sym_ptr.is_null()`
/// and `sym_len > 0`, `sym_ptr` must reference `sym_len` readable bytes. If `out_val` is non-null,
/// it must be writable for one [`RookHandle`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_env_get(
    ctx: *mut RookContext,
    env_h: RookHandle,
    sym_ptr: *const u8,
    sym_len: usize,
    inherits: bool,
    out_val: *mut RookHandle,
) -> RookFfiStatus {
    if out_val.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_val` is writable.
    unsafe { *out_val = RookHandle::NULL };
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let sym = match decode_c_utf8(sym_ptr, sym_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.env_get(env_h, sym, inherits) {
                Ok(val_h) => {
                    *out_val = val_h;
                    RookFfiStatus::Ok
                }
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Binds symbol `(sym_ptr, sym_len)` to `val_h` inside environment `env_h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `env_h` - Environment [`RookHandle`].
/// * `sym_ptr` - UTF-8 symbol name byte pointer.
/// * `sym_len` - UTF-8 symbol name byte length.
/// * `val_h` - Value [`RookHandle`] (`RookHandle::NULL` binds `NULL`).
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!sym_ptr.is_null()`
/// and `sym_len > 0`, `sym_ptr` must reference `sym_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_env_set(
    ctx: *mut RookContext,
    env_h: RookHandle,
    sym_ptr: *const u8,
    sym_len: usize,
    val_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let sym = match decode_c_utf8(sym_ptr, sym_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.env_set(env_h, sym, val_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Evaluates R callable `fun_h` with `arg_count` positional arguments `arg_ptrs`, writing the return handle
/// to `*out_ret` and returning structured [`RookFfiStatus`] instead of `longjmp`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `fun_h` - R `closure` or `builtin` [`RookHandle`].
/// * `arg_count` - Positional argument count.
/// * `arg_ptrs` - Pointer to `arg_count` [`RookHandle`] arguments (`null` allowed when `arg_count == 0`).
/// * `out_ret` - Writable output pointer receiving the returned [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus::Ok`] on normal completion, or [`RookFfiStatus::EvalError`] if R raised an error.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `arg_count > 0` and
/// `!arg_ptrs.is_null()`, `arg_ptrs` must point to `arg_count` initialized [`RookHandle`]s. If `out_ret` is
/// non-null, it must be writable for one [`RookHandle`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_call_closure(
    ctx: *mut RookContext,
    fun_h: RookHandle,
    arg_count: usize,
    arg_ptrs: *const RookHandle,
    out_ret: *mut RookHandle,
) -> RookFfiStatus {
    if out_ret.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_ret` is writable.
    unsafe { *out_ret = RookHandle::NULL };
    if arg_count > 0 && arg_ptrs.is_null() {
        return RookFfiStatus::NullContext;
    }
    let arg_slice: &[RookHandle] = if arg_count == 0 {
        &[]
    } else {
        // SAFETY: `arg_count > 0 && !arg_ptrs.is_null()` verified above.
        unsafe { core::slice::from_raw_parts(arg_ptrs, arg_count) }
    };
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            match port.call_closure(fun_h, arg_slice) {
                Ok(ret_h) => {
                    *out_ret = ret_h;
                    RookFfiStatus::Ok
                }
                Err(e) => c.record_err(&e, RookFfiStatus::EvalError),
            }
        })
    }
}

/// Reads slot `(slot_ptr, slot_len)` from an `S4` instance `s4_h` into `*out_val`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `s4_h` - Target `S4` [`RookHandle`].
/// * `slot_ptr` - UTF-8 slot name byte pointer.
/// * `slot_len` - UTF-8 slot name byte length.
/// * `out_val` - Writable output pointer receiving the slot [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!slot_ptr.is_null()`
/// and `slot_len > 0`, `slot_ptr` must reference `slot_len` readable bytes. If `out_val` is non-null,
/// it must be writable for one [`RookHandle`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_s4_get_slot(
    ctx: *mut RookContext,
    s4_h: RookHandle,
    slot_ptr: *const u8,
    slot_len: usize,
    out_val: *mut RookHandle,
) -> RookFfiStatus {
    if out_val.is_null() {
        return RookFfiStatus::NullContext;
    }
    // SAFETY: Caller guarantees non-null `out_val` is writable.
    unsafe { *out_val = RookHandle::NULL };
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let slot_name = match decode_c_utf8(slot_ptr, slot_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.s4_get_slot(s4_h, slot_name) {
                Ok(val_h) => {
                    *out_val = val_h;
                    RookFfiStatus::Ok
                }
                Err(e) => c.record_err(&e, RookFfiStatus::TypeMismatch),
            }
        })
    }
}

/// Sets slot `(slot_ptr, slot_len)` on `S4` instance `s4_h` to `val_h` (COW-safe).
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `s4_h` - Target `S4` [`RookHandle`].
/// * `slot_ptr` - UTF-8 slot name byte pointer.
/// * `slot_len` - UTF-8 slot name byte length.
/// * `val_h` - Replacement slot value [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. When `!slot_ptr.is_null()`
/// and `slot_len > 0`, `slot_ptr` must reference `slot_len` readable bytes.
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_s4_set_slot(
    ctx: *mut RookContext,
    s4_h: RookHandle,
    slot_ptr: *const u8,
    slot_len: usize,
    val_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            let slot_name = match decode_c_utf8(slot_ptr, slot_len) {
                Ok(s) if !s.is_empty() => s,
                Ok(_) => {
                    c.last_status = RookFfiStatus::EvalError;
                    return RookFfiStatus::EvalError;
                }
                Err(e) => return c.record_err(&e, RookFfiStatus::EvalError),
            };
            match port.s4_set_slot(s4_h, slot_name, val_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::TypeMismatch),
            }
        })
    }
}

/// Allocates an `ExternalPtr` wrapping `addr`, `tag_h`, `prot_h`, and optional deterministic C `finalizer`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `addr` - Opaque C pointer (`*mut c_void`).
/// * `tag_h` - Optional R tag handle (`RookHandle::NULL` for `NULL`).
/// * `prot_h` - Optional R protected handle (`RookHandle::NULL` for `NULL`).
/// * `finalizer` - Optional deterministic C finalizer callback.
///
/// # Returns
/// `ExternalPtr` [`RookHandle`] (`RookHandle::NULL` on error).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`]. If `finalizer` is `Some`,
/// `addr` must satisfy the callback's ownership contract when finalized.
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_make_extptr(
    ctx: *mut RookContext,
    addr: *mut c_void,
    tag_h: RookHandle,
    prot_h: RookHandle,
    finalizer: Option<RookExtPtrFinalizerFn>,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.make_extptr(addr, tag_h, prot_h, finalizer)
                .unwrap_or_else(|e| {
                    let _ = c.record_err(&e, RookFfiStatus::InvalidHandle);
                    RookHandle::NULL
                })
        })
    }
}

/// Reads the raw `*mut c_void` stored inside `ExternalPtr` `ext_h` (`null_mut()` if cleared or invalid).
///
/// # Arguments
/// * `ctx` - Read-only [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// Stored `*mut c_void`.
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_addr(
    ctx: *const RookContext,
    ext_h: RookHandle,
) -> *mut c_void {
    // SAFETY: Forwarded from caller precondition.
    let Some((_, port)) = (unsafe { borrow_ctx_ref(ctx) }) else {
        return core::ptr::null_mut();
    };
    port.extptr_addr(ext_h).unwrap_or(core::ptr::null_mut())
}

/// Clears `ext_h` to `null_mut()` and runs its registered C finalizer deterministically if not yet invoked.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// [`RookFfiStatus`].
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_clear(
    ctx: *mut RookContext,
    ext_h: RookHandle,
) -> RookFfiStatus {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookFfiStatus::NullContext, |c, port| {
            match port.extptr_clear(ext_h) {
                Ok(()) => RookFfiStatus::Ok,
                Err(e) => c.record_err(&e, RookFfiStatus::TypeMismatch),
            }
        })
    }
}

/// Returns the `tag` object handle stored on `ExternalPtr` `ext_h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// Tag [`RookHandle`] (`RookHandle::NULL` if `NULL` or invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_tag(
    ctx: *mut RookContext,
    ext_h: RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.extptr_tag(ext_h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                RookHandle::NULL
            })
        })
    }
}

/// Returns the `protected` object handle stored on `ExternalPtr` `ext_h`.
///
/// # Arguments
/// * `ctx` - Mutable [`RookContext`] pointer.
/// * `ext_h` - Target `ExternalPtr` [`RookHandle`].
///
/// # Returns
/// Protected [`RookHandle`] (`RookHandle::NULL` if `NULL` or invalid).
///
/// # Safety
/// If `ctx` is non-null, it must point to a valid mutable [`RookContext`].
#[must_use]
#[cfg_attr(not(test), unsafe(no_mangle))]
pub unsafe extern "C" fn rook_ffi_extptr_prot(
    ctx: *mut RookContext,
    ext_h: RookHandle,
) -> RookHandle {
    // SAFETY: Forwarded from caller precondition.
    unsafe {
        with_ctx_mut(ctx, RookHandle::NULL, |c, port| {
            port.extptr_prot(ext_h).unwrap_or_else(|e| {
                let _ = c.record_err(&e, RookFfiStatus::TypeMismatch);
                RookHandle::NULL
            })
        })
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
#[allow(clippy::transmutes_expressible_as_ptr_casts)]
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
            // SAFETY: Function pointers have pointer-sized (`usize`) representation on all targets.
            let fn_addr: usize =
                unsafe { core::mem::transmute::<RookHandleKernelFn, usize>(fn_ptr) };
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

/// Registers `.C`, `.Call`, `.Fortran`, and `.External` routine tables inside `dll` (`R_registerRoutines`).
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
#[allow(clippy::fn_to_numeric_cast_any)]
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

/// Configures whether unregistered symbols in `dll` may still be resolved dynamically via `dlsym`
/// (`R_useDynamicSymbols`).
///
/// # Arguments
/// * `dll` - Mutable [`RookDllRegistrar`] pointer.
/// * `allow_dynamic` - `true` to allow dynamic `dlsym` lookup, `false` to restrict to registered tables.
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

/// Configures whether `dll` routines require registered symbol objects rather than character strings
/// (`R_forceSymbols`).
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

// ============================================================================
// Clean-Room `rook_compat_api.h` Runtime Helpers
// ============================================================================

/// Per-thread `RookContext*` address list (`(ThreadId, usize)`) for `rook_compat_api.h` translation units.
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

use core::ffi::c_int;

/// Binds `ctx` as the current thread's active compatibility context, returning the previous pointer.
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
/// * `sexp_type` - Clean-room `SXP` type constant (`REALSXP`, `INTSXP`, `LGLSXP`, `RAWSXP`, `CPLXSXP`, `STRSXP`, `VECSXP`).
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

/// C23 foreign `AltRep` class registration descriptor passed to [`rook_ffi_register_altrep_class`].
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

/// Registers a custom `C23` foreign `AltRep` class descriptor and writes its 1-based class id to `out_class_id`.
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
/// # Arguments
/// * `ctx` - Active mutable [`RookContext`] pointer.
/// * `class_id` - One-based `AltRepClassId` previously returned by [`rook_ffi_register_altrep_class`].
/// * `len` - Logical 64-bit element length.
/// * `state` - Opaque `void*` state pointer passed to `RookAltRepClassDef` callbacks.
/// * `state_finalizer` - Optional deterministic C finalizer freeing `state` when the vector is released.
///
/// # Returns
/// Newly allocated `AltRep` [`RookHandle`] (`RookHandle::NULL` on error; `state_finalizer` is NOT
/// run by `rook` on failed allocation so the caller retains ownership of `state`).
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
