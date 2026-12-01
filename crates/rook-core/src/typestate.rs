// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Compiler pipeline phantom typestate markers and Copy-On-Modify (`COW`) ownership state machine.
//!
//! Enforces static invariants across compiler passes (`UnresolvedAst` -> `ResolvedAst`,
//! `UnverifiedIr` -> `VerifiedIr`) and models R's saturating reference-count ownership
//! transitions (`RefState::{Unique, Shared, Immutable}`).

use core::fmt;
use core::marker::PhantomData;
use core::num::NonZeroU32;

/// Zero-sized typestate marker for an AST prior to scope/binding resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnresolvedAst;

/// Zero-sized typestate marker for an AST that has completed `rook-sema` resolution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ResolvedAst;

/// Zero-sized typestate marker for an `HLRIR` or `RIR` module prior to structural verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UnverifiedIr;

/// Zero-sized typestate marker for an `HLRIR` or `RIR` module that passed SSA/type verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VerifiedIr;

/// Generic zero-overhead typestate wrapper tagging `T` with its verified pipeline `Stage`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageTagged<T, Stage> {
    /// Underlying compiler artifact (`AstModule`, `HlModule`, `RirModule`, etc.).
    value: T,
    /// Zero-sized invariant marker tying `T` to `Stage`.
    marker: PhantomData<fn() -> Stage>,
}

/// Alias for an unresolved AST artifact (`StageTagged<T, UnresolvedAst>`).
pub type Unresolved<T> = StageTagged<T, UnresolvedAst>;

/// Alias for a semantically resolved AST artifact (`StageTagged<T, ResolvedAst>`).
pub type Resolved<T> = StageTagged<T, ResolvedAst>;

/// Alias for an unverified IR module (`StageTagged<T, UnverifiedIr>`).
pub type Unverified<T> = StageTagged<T, UnverifiedIr>;

/// Alias for a verified IR module (`StageTagged<T, VerifiedIr>`).
pub type Verified<T> = StageTagged<T, VerifiedIr>;

impl<T, Stage> StageTagged<T, Stage> {
    /// Wraps `value` in the given `Stage` typestate.
    ///
    /// # Arguments
    /// * `value` - Artifact to wrap.
    ///
    /// # Returns
    /// `StageTagged<T, Stage>` owning `value`.
    #[must_use]
    pub const fn new(value: T) -> Self {
        Self {
            value,
            marker: PhantomData,
        }
    }

    /// Borrows the inner artifact `T`.
    ///
    /// # Returns
    /// Shared reference `&T`.
    #[must_use]
    pub const fn inner(&self) -> &T {
        &self.value
    }

    /// Consumes the typestate wrapper and returns the owned inner `T`.
    ///
    /// # Returns
    /// Unwrapped `T`.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.value
    }

    /// Transitions `self` into `NextStage` without copying `T`.
    ///
    /// # Returns
    /// Re-tagged `StageTagged<T, NextStage>`.
    #[must_use]
    pub fn transition<NextStage>(self) -> StageTagged<T, NextStage> {
        StageTagged {
            value: self.value,
            marker: PhantomData,
        }
    }
}

/// Action required when releasing one strong reference to a Copy-On-Modify R vector/object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReleaseOutcome {
    /// Object remains live under the updated [`RefState`].
    Retained(
        /// Updated post-decrement [`RefState`].
        RefState,
    ),
    /// Last unique reference was dropped; backing buffer must now be deallocated.
    Deallocate,
}

/// Strongly-typed Copy-On-Modify (`COW`) reference-count state machine for R values.
///
/// Mirrors modern R's reference counting (`Unique` = 1 owner -> safe in-place destructive update;
/// `Shared(n)` with `n >= 2` -> must clone before mutating; `Immutable` -> immortal/saturated
/// literal or static pool value that is never freed or mutated in place).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefState {
    /// Exactly `1` owner; destructive in-place subassignment (`x[i] <- v`) is sound without copying!
    Unique,
    /// Shared across `count >= 2` live bindings; any mutation MUST copy first.
    Shared(
        /// Exact reference count in `2..=u32::MAX - 1`.
        NonZeroU32,
    ),
    /// Immortal / saturated read-only constant (`u32::MAX`); `retain` and `release` are no-ops.
    Immutable,
}

impl RefState {
    /// Constructs a shared state from `count` (`1 -> Unique`, `u32::MAX -> Immutable`, `2.. -> Shared`).
    ///
    /// # Arguments
    /// * `count` - Non-zero reference count (`1..=u32::MAX`).
    ///
    /// # Returns
    /// Canonical [`RefState`].
    #[must_use]
    pub const fn from_count(count: NonZeroU32) -> Self {
        let raw = count.get();
        if raw == 1 {
            Self::Unique
        } else if raw == u32::MAX {
            Self::Immutable
        } else {
            Self::Shared(count)
        }
    }

    /// Returns `true` iff `self == RefState::Unique` (safe for zero-copy in-place mutation).
    ///
    /// # Returns
    /// `true` only when uniquely owned (`count == 1`).
    #[must_use]
    pub const fn is_unique(self) -> bool {
        matches!(self, Self::Unique)
    }

    /// Increments the reference count (`Unique -> Shared(2)`, `Shared(u32::MAX - 1) -> Immutable`).
    ///
    /// # Returns
    /// Updated [`RefState`] after acquiring an additional alias.
    #[must_use]
    pub const fn retain(self) -> Self {
        match self {
            Self::Unique => Self::Shared(NonZeroU32::MIN.saturating_add(1)),
            Self::Shared(n) => {
                let next = n.saturating_add(1);
                if next.get() == u32::MAX {
                    Self::Immutable
                } else {
                    Self::Shared(next)
                }
            }
            Self::Immutable => Self::Immutable,
        }
    }

    /// Decrements one reference (`Unique -> Deallocate`, `Shared(2) -> Unique`, `Immutable -> Immutable`).
    ///
    /// # Returns
    /// [`ReleaseOutcome::Deallocate`] when the final owner drops, otherwise [`ReleaseOutcome::Retained`].
    #[must_use]
    pub const fn release(self) -> ReleaseOutcome {
        match self {
            Self::Unique => ReleaseOutcome::Deallocate,
            Self::Shared(n) => match NonZeroU32::new(n.get().saturating_sub(1)) {
                Some(nz) if nz.get() > 1 => ReleaseOutcome::Retained(Self::Shared(nz)),
                Some(_) | None => ReleaseOutcome::Retained(Self::Unique),
            },
            Self::Immutable => ReleaseOutcome::Retained(Self::Immutable),
        }
    }
}

impl fmt::Display for RefState {
    /// Formats [`RefState`] as `"unique"`, `"shared(<n>)"`, or `"immutable"`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unique => f.write_str("unique"),
            Self::Shared(n) => write!(f, "shared({})", n.get()),
            Self::Immutable => f.write_str("immutable"),
        }
    }
}
