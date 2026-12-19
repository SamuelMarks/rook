// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Generational `NonZeroU32` handle arena for WASM ABI safety (`rook-wasm::arena`).
//!
//! Packs a non-zero 12-bit generation (`1..=0x0FFF`) in bits `20..32` and a 20-bit slot index
//! (`0..=0x000F_FFFF`) in bits `0..20` so stale, freed, zero, or out-of-range handles passed from
//! JavaScript or WASI hosts deterministically return [`rook_error::RookError::WasmInvalidHandle`] (`E0907`).

use core::num::NonZeroU32;
use rook_error::{RookError, RookResult};

/// Maximum 20-bit slot index (`1_048_575`).
const SLOT_MASK: u32 = 0x000F_FFFF;

/// Maximum 20-bit slot index as `usize` (`1_048_575`).
const SLOT_MASK_USIZE: usize = 0x000F_FFFF;

/// Default maximum live slots per arena (`1_048_576`).
pub const DEFAULT_MAX_ARENA_SLOTS: usize = SLOT_MASK_USIZE + 1;

/// Maximum 12-bit generation counter (`4_095`).
const MAX_GENERATION: u16 = 0x0FFF;

/// Strongly-typed generational handle referencing an isolated `RSession` inside `rook-wasm`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WasmSessionId(
    /// Non-zero packed `(gen12 << 20) | slot20` word.
    pub NonZeroU32,
);

/// Strongly-typed generational handle referencing a linear-memory byte buffer inside `rook-wasm`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WasmBufferId(
    /// Non-zero packed `(gen12 << 20) | slot20` word.
    pub NonZeroU32,
);

/// Strongly-typed generational handle referencing an evaluated `RVal` inside a `rook-wasm` session.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WasmValueId(
    /// Non-zero packed `(gen12 << 20) | slot20` word.
    pub NonZeroU32,
);

/// Strongly-typed generational handle referencing a checkpointing step-debugger session inside `rook-wasm`.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WasmDebugSessionId(
    /// Non-zero packed `(gen12 << 20) | slot20` word.
    pub NonZeroU32,
);

/// Packs `(generation, slot_idx)` into a guaranteed non-zero 32-bit handle word.
///
/// # Arguments
/// * `generation` - Non-zero 12-bit generation (`1..=0x0FFF`).
/// * `slot_idx` - Zero-based 20-bit slot index (`<= 0x000F_FFFF`).
///
/// # Returns
/// Non-zero `NonZeroU32` handle word (`None` if `slot_idx > SLOT_MASK`).
#[must_use]
pub fn pack_handle(generation: u16, slot_idx: usize) -> Option<NonZeroU32> {
    if slot_idx > SLOT_MASK_USIZE {
        return None;
    }
    let slot_u32 = u32::try_from(slot_idx).unwrap_or(0);
    let gen_clamped = u32::from(generation.clamp(1, MAX_GENERATION));
    let raw = gen_clamped.wrapping_shl(20) | slot_u32;
    NonZeroU32::new(raw)
}

/// Unpacks a raw 32-bit handle word into `(generation_12bit, slot_usize)`.
///
/// # Arguments
/// * `raw` - Raw 32-bit handle passed across the WASM C-ABI.
///
/// # Returns
/// `Some((generation, slot_idx))` when `raw != 0` and generation bits are non-zero.
#[must_use]
pub fn unpack_handle(raw: u32) -> Option<(u16, usize)> {
    if raw == 0 {
        return None;
    }
    let gen_u32 = raw.wrapping_shr(20);
    if gen_u32 == 0 {
        return None;
    }
    let gen_u16 = u16::try_from(gen_u32).unwrap_or(1);
    let slot_usize = usize::try_from(raw & SLOT_MASK).unwrap_or(0);
    Some((gen_u16, slot_usize))
}

/// Advances a 12-bit generation counter, wrapping `0x0FFF -> 1` so generation `0` never occurs.
///
/// # Arguments
/// * `gen_cur` - Current 12-bit generation.
///
/// # Returns
/// Next non-zero 12-bit generation in `1..=0x0FFF`.
#[must_use]
pub const fn next_generation(gen_cur: u16) -> u16 {
    if gen_cur >= MAX_GENERATION || gen_cur == 0 {
        1
    } else {
        gen_cur.saturating_add(1)
    }
}

/// Single slot entry in a [`GenerationalArena`].
#[derive(Debug)]
struct ArenaSlot<T> {
    /// Active generation (`1..=0x0FFF`).
    generation: u16,
    /// Stored value (`None` when slot is on the free-list).
    payload: Option<T>,
}

/// ABA-resistant generational arena keyed by packed 32-bit `NonZeroU32` handles.
#[derive(Debug)]
pub struct GenerationalArena<T> {
    /// Logical domain label (`"session"`, `"buffer"`, or `"value"`) for `E0907` diagnostics.
    kind_name: &'static str,
    /// Maximum simultaneously live slots (`<= 1_048_576`).
    max_slots: usize,
    /// Backing slot table.
    slots: Vec<ArenaSlot<T>>,
    /// Free-list of vacated slot indices for `O(1)` reuse.
    free_list: Vec<usize>,
}

/// Clamps a requested arena slot cap to `<= DEFAULT_MAX_ARENA_SLOTS`.
///
/// # Arguments
/// * `max_slots` - Requested slot ceiling.
///
/// # Returns
/// Clamped slot ceiling in `0..=DEFAULT_MAX_ARENA_SLOTS`.
#[must_use]
const fn clamp_arena_slots(max_slots: usize) -> usize {
    if max_slots > DEFAULT_MAX_ARENA_SLOTS {
        DEFAULT_MAX_ARENA_SLOTS
    } else {
        max_slots
    }
}

impl<T> GenerationalArena<T> {
    /// Creates an empty [`GenerationalArena`] tagged with `kind_name` and [`DEFAULT_MAX_ARENA_SLOTS`].
    ///
    /// # Arguments
    /// * `kind_name` - Domain label (`"session"`, `"buffer"`, or `"value"`).
    ///
    /// # Returns
    /// Empty [`GenerationalArena`].
    #[must_use]
    pub const fn new(kind_name: &'static str) -> Self {
        Self::with_max_slots(kind_name, DEFAULT_MAX_ARENA_SLOTS)
    }

    /// Creates an empty [`GenerationalArena`] capped at `max_slots` live entries (`<= 1_048_576`).
    ///
    /// # Arguments
    /// * `kind_name` - Domain label (`"session"`, `"buffer"`, or `"value"`).
    /// * `max_slots` - Maximum simultaneously live slots (clamped to `<= DEFAULT_MAX_ARENA_SLOTS`).
    ///
    /// # Returns
    /// Empty [`GenerationalArena`].
    #[must_use]
    pub const fn with_max_slots(kind_name: &'static str, max_slots: usize) -> Self {
        Self {
            kind_name,
            max_slots: clamp_arena_slots(max_slots),
            slots: Vec::new(),
            free_list: Vec::new(),
        }
    }

    /// Updates the maximum simultaneously live slot cap (`<= 1_048_576`).
    ///
    /// # Arguments
    /// * `max_slots` - New live-slot ceiling (clamped to `<= DEFAULT_MAX_ARENA_SLOTS`).
    pub const fn set_max_slots(&mut self, max_slots: usize) {
        self.max_slots = clamp_arena_slots(max_slots);
    }

    /// Invokes `f` on every currently live `&mut T` in the arena.
    ///
    /// # Arguments
    /// * `f` - Visitor closure applied to each live payload.
    pub fn for_each_live_mut(&mut self, f: impl FnMut(&mut T)) {
        self.slots
            .iter_mut()
            .filter_map(|slot| slot.payload.as_mut())
            .for_each(f);
    }

    /// Inserts `item` into the arena and returns its packed [`NonZeroU32`] handle.
    ///
    /// # Arguments
    /// * `item` - Value to store.
    ///
    /// # Returns
    /// Fresh [`NonZeroU32`] handle.
    ///
    /// # Errors
    /// Returns [`RookError::WasmMemoryLimitExceeded`] (`E0906`) if `max_slots` live entries are reached.
    pub fn insert(&mut self, item: T) -> RookResult<NonZeroU32> {
        let live_count = self.slots.len().saturating_sub(self.free_list.len());
        if live_count >= self.max_slots {
            return Err(RookError::WasmMemoryLimitExceeded {
                requested_bytes: u64::try_from(live_count.saturating_add(1)).unwrap_or(u64::MAX),
                max_bytes: u64::try_from(self.max_slots).unwrap_or(u64::MAX),
            });
        }
        if let Some(reuse_idx) = self.free_list.pop() {
            let gen_cur = self.slots.get_mut(reuse_idx).map_or(1, |slot| {
                slot.payload = Some(item);
                slot.generation
            });
            return Ok(pack_handle(gen_cur, reuse_idx).unwrap_or(NonZeroU32::MIN));
        }
        let fresh_idx = self.slots.len();
        let handle = pack_handle(1, fresh_idx).unwrap_or(NonZeroU32::MIN);
        self.slots.push(ArenaSlot {
            generation: 1,
            payload: Some(item),
        });
        Ok(handle)
    }

    /// Resolves `raw_handle` to an immutable reference `&T`.
    ///
    /// # Arguments
    /// * `raw_handle` - Raw 32-bit handle word.
    ///
    /// # Returns
    /// Shared reference `&T`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmInvalidHandle`] (`E0907`) on zero, out-of-range, freed, or stale handle.
    pub fn get(&self, raw_handle: u32) -> RookResult<&T> {
        let Some((gen_req, idx)) = unpack_handle(raw_handle) else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "zero or malformed handle word",
            });
        };
        let Some(slot) = self.slots.get(idx) else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "slot index out of range",
            });
        };
        if slot.generation != gen_req {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "stale handle generation (ABA detected)",
            });
        }
        slot.payload.as_ref().ok_or(RookError::WasmInvalidHandle {
            kind: self.kind_name,
            raw_handle,
            reason: "handle already freed",
        })
    }

    /// Resolves `raw_handle` to a mutable reference `&mut T`.
    ///
    /// # Arguments
    /// * `raw_handle` - Raw 32-bit handle word.
    ///
    /// # Returns
    /// Mutable reference `&mut T`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmInvalidHandle`] (`E0907`) on zero, out-of-range, freed, or stale handle.
    pub fn get_mut(&mut self, raw_handle: u32) -> RookResult<&mut T> {
        let Some((gen_req, idx)) = unpack_handle(raw_handle) else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "zero or malformed handle word",
            });
        };
        let Some(slot) = self.slots.get_mut(idx) else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "slot index out of range",
            });
        };
        if slot.generation != gen_req {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "stale handle generation (ABA detected)",
            });
        }
        slot.payload.as_mut().ok_or(RookError::WasmInvalidHandle {
            kind: self.kind_name,
            raw_handle,
            reason: "handle already freed",
        })
    }

    /// Removes and returns the value associated with `raw_handle`, bumping the slot's generation.
    ///
    /// # Arguments
    /// * `raw_handle` - Raw 32-bit handle word.
    ///
    /// # Returns
    /// Owned value `T`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmInvalidHandle`] (`E0907`) on zero, out-of-range, freed, or stale handle.
    pub fn remove(&mut self, raw_handle: u32) -> RookResult<T> {
        let Some((gen_req, idx)) = unpack_handle(raw_handle) else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "zero or malformed handle word",
            });
        };
        let Some(slot) = self.slots.get_mut(idx) else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "slot index out of range",
            });
        };
        if slot.generation != gen_req {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "stale handle generation (ABA detected)",
            });
        }
        let Some(val) = slot.payload.take() else {
            return Err(RookError::WasmInvalidHandle {
                kind: self.kind_name,
                raw_handle,
                reason: "handle already freed",
            });
        };
        slot.generation = next_generation(slot.generation);
        self.free_list.push(idx);
        Ok(val)
    }
}
