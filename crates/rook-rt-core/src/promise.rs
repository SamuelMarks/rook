// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lazy evaluation `Promise` slots with `UnderEvaluation` cycle detection (`rook-rt::promise`).
//!
//! Models R's call-by-need argument thunks (`PromiseId`):
//! - `Unevaluated`: retains expression metadata (`expr_tag`) and lexical [`rook_core::EnvId`].
//! - `UnderEvaluation`: guards re-entrant forcing (`f <- function(a = b, b = a) a`), raising
//!   `"promise already under evaluation: recursive default argument reference or earlier problems?"`.
//! - `Evaluated`: memoizes the forced [`Sexp`] while preserving `expr_tag` for `substitute()`.

use crate::abi::{RefCountWord, Sexp};
use rook_core::{EnvId, PromiseId};
use rook_error::{RookError, RookResult};

/// Canonical R error message for recursive promise forcing cycles.
pub const PROMISE_CYCLE_ERR: &str =
    "promise already under evaluation: recursive default argument reference or earlier problems?";

/// Explicit evaluation state machine of a [`PromiseSlot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromiseState {
    /// Thunk has not yet been forced.
    Unevaluated {
        /// Lexical environment in which the promise expression is evaluated.
        env: EnvId,
    },
    /// Thunk is actively being forced on the call stack (cycle guard active).
    UnderEvaluation {
        /// Original lexical environment restored if forcing unwinds via an error/restart.
        env: EnvId,
    },
    /// Thunk has completed evaluation and memoized `value`.
    Evaluated {
        /// Memoized result [`Sexp`].
        value: Sexp,
    },
}

/// Outcome of [`PromiseArena::begin_force`] enabling closure-free, borrow-safe trampoline loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromiseForceStep {
    /// Promise was already forced; returns memoized [`Sexp`] immediately in `O(1)`.
    Memoized(
        /// Cached [`Sexp`] value.
        Sexp,
    ),
    /// Promise transitioned `Unevaluated -> UnderEvaluation`; caller must evaluate `expr_tag` in `env`
    /// and finish with [`PromiseArena::complete_force`] (or [`PromiseArena::abort_force`] on unwind).
    Evaluate {
        /// Opaque AST/IR expression identifier for the thunk body (`substitute` metadata).
        expr_tag: u32,
        /// Captured lexical [`EnvId`].
        env: EnvId,
    },
}

/// Single heap-allocated promise record in [`PromiseArena`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromiseSlot {
    /// 1-based [`PromiseId`] handle.
    pub id: PromiseId,
    /// Preserved expression tag (`ExprId::raw()` or IR region id) inspectable by `substitute()`.
    pub expr_tag: u32,
    /// Current evaluation state (`Unevaluated`, `UnderEvaluation`, or `Evaluated`).
    pub state: PromiseState,
    /// Saturating reference count.
    pub refcount: RefCountWord,
    /// `true` while allocated; `false` once reclaimed.
    pub alive: bool,
}

/// Arena managing lazy [`PromiseSlot`] instances.
#[derive(Debug, Clone, Default)]
pub struct PromiseArena {
    /// Contiguous slot storage (`0`-based index == `id.zero_index()`).
    pub slots: Vec<PromiseSlot>,
}

impl PromiseArena {
    /// Creates an empty [`PromiseArena`].
    ///
    /// # Returns
    /// Empty [`PromiseArena`].
    #[must_use]
    pub const fn new() -> Self {
        Self { slots: Vec::new() }
    }

    /// Allocates a fresh `Unevaluated` promise capturing `(expr_tag, env)`.
    ///
    /// # Arguments
    /// * `expr_tag` - Expression identifier preserved for forcing and `substitute()`.
    /// * `env` - Captured lexical [`EnvId`].
    ///
    /// # Returns
    /// Fresh [`PromiseId`].
    pub fn alloc(&mut self, expr_tag: u32, env: EnvId) -> PromiseId {
        let id = PromiseId::from_zero_index(self.slots.len()).unwrap_or(PromiseId::MIN);
        self.slots.push(PromiseSlot {
            id,
            expr_tag,
            state: PromiseState::Unevaluated { env },
            refcount: RefCountWord::UNIQUE,
            alive: true,
        });
        id
    }

    /// Borrows a live [`PromiseSlot`] by [`PromiseId`].
    ///
    /// # Arguments
    /// * `id` - Target [`PromiseId`].
    ///
    /// # Returns
    /// Shared reference to [`PromiseSlot`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is invalid or freed.
    pub fn slot(&self, id: PromiseId) -> RookResult<&PromiseSlot> {
        self.slots
            .get(id.zero_index())
            .filter(|s| s.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed promise {id}"),
                span: None,
            })
    }

    /// Mutably borrows a live [`PromiseSlot`] by [`PromiseId`].
    ///
    /// # Arguments
    /// * `id` - Target [`PromiseId`].
    ///
    /// # Returns
    /// Mutable reference to [`PromiseSlot`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is invalid or freed.
    pub fn slot_mut(&mut self, id: PromiseId) -> RookResult<&mut PromiseSlot> {
        self.slots
            .get_mut(id.zero_index())
            .filter(|s| s.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed promise {id}"),
                span: None,
            })
    }

    /// Enters the promise trampoline for `id`: returns [`PromiseForceStep::Memoized`] if already
    /// evaluated, transitions `Unevaluated -> UnderEvaluation`, or errors on recursive re-entry!
    ///
    /// # Arguments
    /// * `id` - Target [`PromiseId`].
    ///
    /// # Returns
    /// [`PromiseForceStep`] instructing caller whether evaluation is required.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (`PROMISE_CYCLE_ERR`) if `id` is already `UnderEvaluation`
    /// or if `id` is invalid.
    pub fn begin_force(&mut self, id: PromiseId) -> RookResult<PromiseForceStep> {
        let slot = self.slot_mut(id)?;
        match slot.state {
            PromiseState::Evaluated { value } => Ok(PromiseForceStep::Memoized(value)),
            PromiseState::UnderEvaluation { .. } => Err(RookError::Runtime {
                message: PROMISE_CYCLE_ERR.to_owned(),
                span: None,
            }),
            PromiseState::Unevaluated { env } => {
                let expr_tag = slot.expr_tag;
                slot.state = PromiseState::UnderEvaluation { env };
                Ok(PromiseForceStep::Evaluate { expr_tag, env })
            }
        }
    }

    /// Memoizes `value` into an `UnderEvaluation` promise slot upon normal completion.
    ///
    /// # Arguments
    /// * `id` - Target [`PromiseId`].
    /// * `value` - Evaluated [`Sexp`] result.
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is invalid.
    pub fn complete_force(&mut self, id: PromiseId, value: Sexp) -> RookResult<()> {
        let slot = self.slot_mut(id)?;
        slot.state = PromiseState::Evaluated { value };
        Ok(())
    }

    /// Restores an `UnderEvaluation` promise back to `Unevaluated` when forcing unwinds via an error.
    ///
    /// # Arguments
    /// * `id` - Target [`PromiseId`].
    ///
    /// # Returns
    /// `Ok(())`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is invalid.
    pub fn abort_force(&mut self, id: PromiseId) -> RookResult<()> {
        let slot = self.slot_mut(id)?;
        if let PromiseState::UnderEvaluation { env } = slot.state {
            slot.state = PromiseState::Unevaluated { env };
        }
        Ok(())
    }
}
