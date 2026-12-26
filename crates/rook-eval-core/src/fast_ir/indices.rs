// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed epoch, slot, virtual-register, upvalue, and PIC index newtypes for `FastPlan`.

use crate::vm::EnvGenId;

/// Monotonic speculative epoch incremented whenever a guarded `base` operator or primitive is
/// shadowed in `.GlobalEnv` or a lexical parent frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct BaseGuardEpoch(
    /// Raw monotonic 64-bit guard epoch counter.
    u64,
);

impl BaseGuardEpoch {
    /// Initial unshadowed `base` guard epoch (`0`).
    pub const INITIAL: Self = Self(0);

    /// Wraps a raw `u64` epoch value.
    ///
    /// # Arguments
    /// * `raw` - Raw epoch counter.
    ///
    /// # Returns
    /// Typed [`BaseGuardEpoch`].
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw `u64` epoch value.
    ///
    /// # Returns
    /// Raw epoch counter.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Increments this epoch saturatingly by `1` to invalidate speculative plans.
    pub const fn bump(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// Validated 16-bit index into a closure's contiguous local variable slot array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct LocalSlotIdx(
    /// Raw zero-based 16-bit local slot index.
    u16,
);

impl LocalSlotIdx {
    /// Wraps a raw `u16` local slot index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based slot index.
    ///
    /// # Returns
    /// Typed [`LocalSlotIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit virtual register index inside a [`super::CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct RegIdx(
    /// Raw zero-based 16-bit virtual register index.
    u16,
);

impl RegIdx {
    /// Wraps a raw `u16` virtual register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based virtual register index.
    ///
    /// # Returns
    /// Typed [`RegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
    ///
    /// # Returns
    /// Zero-based `u16` register index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this register index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into [`super::CompiledClosurePlan::upvalues`] for captured lexical variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct UpvalueIdx(
    /// Raw zero-based 16-bit upvalue descriptor index.
    u16,
);

impl UpvalueIdx {
    /// Wraps a raw `u16` upvalue slot index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based upvalue index.
    ///
    /// # Returns
    /// Typed [`UpvalueIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` upvalue index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this upvalue index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into [`super::CompiledClosurePlan::pics`] for 4-way S3/S4 generic call sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct PicSlotIdx(
    /// Raw zero-based 16-bit call-site PIC index.
    u16,
);

impl PicSlotIdx {
    /// Wraps a raw `u16` PIC call-site index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based PIC index.
    ///
    /// # Returns
    /// Typed [`PicSlotIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` PIC index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this PIC index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Generational lexical upvalue capture descriptor stored on [`super::CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpvalueSlot {
    /// Generational handle of the lexical [`crate::vm::EnvSlot`] expected to own this upvalue.
    pub env_gen: EnvGenId,
    /// Symbol name index inside [`super::CompiledClosurePlan::symbols`].
    pub sym_idx: u16,
}

/// Static eligibility classification determining whether an R closure can execute via [`super::CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosurePurityTier {
    /// Closure body is free of NSE, frame-escaping inner closures, and variadic/default formals.
    EligibleFastPlan,
    /// Closure requires dynamic [`crate::vm::EnvSlot`] + [`crate::vm::CallFrame`] AST evaluation.
    DynamicFallbackOnly,
}
