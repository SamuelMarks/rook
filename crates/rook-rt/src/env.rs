// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexical environment frames and base-primitive epoch guards (`rook-rt::env`).
//!
//! Architectural design:
//! - Small lexical frames (`<= INLINE_ENV_CAP` bindings) keep `(SymbolId, Sexp, locked)` entries in
//!   a contiguous inline vector for cache-friendly linear lookups with zero tree/hash overhead.
//! - Frames exceeding [`INLINE_ENV_CAP`] bindings promote seamlessly to `BTreeMap` storage.
//! - Reassigning a watched base primitive name in `.GlobalEnv` or any enclosing lexical frame
//!   monotonically increments `base_guard_epoch`, allowing JIT/AOT fast-path guards to detect
//!   shadowed `+`, `-`, `*`, `[`, `c`, `sum`, or `length` bindings in `O(1)` time.

use crate::abi::{RefCountWord, Sexp, SexpTag};
use rook_core::{EnvId, SymbolId};
use rook_error::{RookError, RookResult};
use std::collections::{BTreeMap, BTreeSet};

/// Inline binding slot threshold before promoting an [`EnvFrame`] to indexed `BTreeMap` storage.
pub const INLINE_ENV_CAP: usize = 8;

/// Single symbol binding inside an inline [`EnvFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InlineBinding {
    /// Bound identifier [`SymbolId`].
    pub sym: SymbolId,
    /// Bound runtime [`Sexp`] value.
    pub value: Sexp,
    /// Whether the binding is locked via `lockBinding`.
    pub locked: bool,
}

/// Hybrid small-frame / large-frame binding table inside an [`EnvFrame`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvBindings {
    /// Cache-local contiguous array for small scopes (`<= INLINE_ENV_CAP`).
    Inline(
        /// Inline binding entries.
        Vec<InlineBinding>,
    ),
    /// Promoted ordered table for large scopes (`> INLINE_ENV_CAP`).
    Indexed(
        /// Map from `SymbolId` to `(value, locked)`.
        BTreeMap<SymbolId, (Sexp, bool)>,
    ),
}

impl Default for EnvBindings {
    /// Starts every new [`EnvFrame`] in zero-allocation [`EnvBindings::Inline`] mode.
    ///
    /// # Returns
    /// Empty [`EnvBindings::Inline`].
    fn default() -> Self {
        Self::Inline(Vec::new())
    }
}

impl EnvBindings {
    /// Looks up `sym` in this single frame without walking enclosing environments.
    ///
    /// # Arguments
    /// * `sym` - Target [`SymbolId`].
    ///
    /// # Returns
    /// `Some(Sexp)` if bound locally, else `None`.
    #[must_use]
    pub fn get(&self, sym: SymbolId) -> Option<Sexp> {
        match self {
            Self::Inline(slots) => slots.iter().find(|b| b.sym == sym).map(|b| b.value),
            Self::Indexed(map) => map.get(&sym).map(|(v, _)| *v),
        }
    }

    /// Returns `true` iff this frame uses promoted [`Self::Indexed`] storage.
    ///
    /// # Returns
    /// `true` when promoted past [`INLINE_ENV_CAP`].
    #[must_use]
    pub const fn is_indexed(&self) -> bool {
        matches!(self, Self::Indexed(_))
    }

    /// Inserts or updates `sym -> value`, promoting from `Inline` to `Indexed` once distinct
    /// bindings exceed [`INLINE_ENV_CAP`].
    ///
    /// # Arguments
    /// * `sym` - Target [`SymbolId`].
    /// * `value` - New [`Sexp`] value.
    ///
    /// # Returns
    /// `Ok(previous_opt)` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `sym` is already locked in this frame.
    pub fn insert(&mut self, sym: SymbolId, value: Sexp) -> RookResult<Option<Sexp>> {
        match self {
            Self::Inline(slots) => {
                if let Some(existing) = slots.iter_mut().find(|b| b.sym == sym) {
                    if existing.locked {
                        return Err(RookError::Runtime {
                            message: "cannot change value of locked binding".to_owned(),
                            span: None,
                        });
                    }
                    let prev = existing.value;
                    existing.value = value;
                    return Ok(Some(prev));
                }
                if slots.len() < INLINE_ENV_CAP {
                    slots.push(InlineBinding {
                        sym,
                        value,
                        locked: false,
                    });
                } else {
                    let mut promoted = BTreeMap::new();
                    for entry in slots.drain(..) {
                        promoted.insert(entry.sym, (entry.value, entry.locked));
                    }
                    promoted.insert(sym, (value, false));
                    *self = Self::Indexed(promoted);
                }
            }
            Self::Indexed(map) => {
                if let Some((existing_val, locked)) = map.get_mut(&sym) {
                    if *locked {
                        return Err(RookError::Runtime {
                            message: "cannot change value of locked binding".to_owned(),
                            span: None,
                        });
                    }
                    let prev = *existing_val;
                    *existing_val = value;
                    return Ok(Some(prev));
                }
                map.insert(sym, (value, false));
            }
        }
        Ok(None)
    }

    /// Locks an existing binding `sym` against future mutation (`lockBinding`).
    ///
    /// # Arguments
    /// * `sym` - Target [`SymbolId`].
    ///
    /// # Returns
    /// `Ok(())` when found and locked.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `sym` is not bound in this frame.
    pub fn lock(&mut self, sym: SymbolId) -> RookResult<()> {
        match self {
            Self::Inline(slots) => {
                let Some(entry) = slots.iter_mut().find(|b| b.sym == sym) else {
                    return Err(RookError::Runtime {
                        message: "no binding for symbol in lockBinding".to_owned(),
                        span: None,
                    });
                };
                entry.locked = true;
            }
            Self::Indexed(map) => {
                let Some((_, locked)) = map.get_mut(&sym) else {
                    return Err(RookError::Runtime {
                        message: "no binding for symbol in lockBinding".to_owned(),
                        span: None,
                    });
                };
                *locked = true;
            }
        }
        Ok(())
    }

    /// Collects all `(SymbolId, Sexp)` bindings currently stored in this frame.
    ///
    /// # Returns
    /// Ordered vector of `(SymbolId, Sexp)` pairs.
    #[must_use]
    pub fn all_values(&self) -> Vec<(SymbolId, Sexp)> {
        match self {
            Self::Inline(slots) => slots.iter().map(|b| (b.sym, b.value)).collect(),
            Self::Indexed(map) => map.iter().map(|(&k, &(v, _))| (k, v)).collect(),
        }
    }
}

/// First-class R lexical environment frame managed inside [`EnvArena`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvFrame {
    /// Arena identifier of this frame.
    pub id: EnvId,
    /// Optional lexical parent (`None` for the root `emptyenv` / base root).
    pub parent: Option<EnvId>,
    /// Hybrid inline / indexed symbol bindings.
    pub bindings: EnvBindings,
    /// Reference-count state (`Immortal` for `BaseEnv` and `GlobalEnv`).
    pub refcount: RefCountWord,
    /// `true` while allocated; `false` once reclaimed by reference counting or cycle collection.
    pub alive: bool,
}

/// Arena of lexical [`EnvFrame`]s plus global base-primitive invalidation epoch tracking.
#[derive(Debug, Clone)]
pub struct EnvArena {
    /// Backing arena slots (`0`-based index = `id.zero_index()`).
    pub frames: Vec<EnvFrame>,
    /// Immortal `base` environment [`EnvId`] (`env#1`).
    pub base_env: EnvId,
    /// Immortal `.GlobalEnv` [`EnvId`] (`env#2`, parent = `base_env`).
    pub global_env: EnvId,
    /// Watched base primitive symbols (`+`, `-`, `*`, `[`, `c`, `sum`, `length`, etc.).
    pub watched_primitives: BTreeSet<SymbolId>,
    /// Monotonically increasing invalidation epoch bumped whenever a watched primitive is shadowed.
    pub base_guard_epoch: u64,
}

impl Default for EnvArena {
    /// Initializes an [`EnvArena`] containing immortal `base_env` (`env#1`) and `global_env` (`env#2`).
    ///
    /// # Returns
    /// Fresh [`EnvArena`].
    fn default() -> Self {
        Self::new()
    }
}

impl EnvArena {
    /// Creates a fresh [`EnvArena`] with `base_env` (`env#1`) and `global_env` (`env#2`).
    ///
    /// # Returns
    /// Initialized [`EnvArena`].
    #[must_use]
    pub fn new() -> Self {
        let base_id = EnvId::MIN;
        let global_id = EnvId::from_zero_index(1).unwrap_or(EnvId::MIN);
        let base_frame = EnvFrame {
            id: base_id,
            parent: None,
            bindings: EnvBindings::default(),
            refcount: RefCountWord::IMMORTAL,
            alive: true,
        };
        let global_frame = EnvFrame {
            id: global_id,
            parent: Some(base_id),
            bindings: EnvBindings::default(),
            refcount: RefCountWord::IMMORTAL,
            alive: true,
        };
        Self {
            frames: vec![base_frame, global_frame],
            base_env: base_id,
            global_env: global_id,
            watched_primitives: BTreeSet::new(),
            base_guard_epoch: 0,
        }
    }

    /// Registers `sym` as a watched base primitive so shadowing assignments bump `base_guard_epoch`.
    ///
    /// # Arguments
    /// * `sym` - Interned [`SymbolId`] of a base primitive (e.g., `+`, `sum`, `c`).
    pub fn watch_base_primitive(&mut self, sym: SymbolId) {
        self.watched_primitives.insert(sym);
    }

    /// Allocates a new child [`EnvFrame`] enclosed by `parent`.
    ///
    /// # Arguments
    /// * `parent` - Enclosing [`EnvId`] (`Some(self.global_env)` for top-level closures).
    ///
    /// # Returns
    /// Fresh [`RefCountWord::UNIQUE`] [`EnvId`].
    pub fn alloc_env(&mut self, parent: Option<EnvId>) -> EnvId {
        let id = EnvId::from_zero_index(self.frames.len()).unwrap_or(EnvId::MIN);
        self.frames.push(EnvFrame {
            id,
            parent,
            bindings: EnvBindings::default(),
            refcount: RefCountWord::UNIQUE,
            alive: true,
        });
        id
    }

    /// Borrows a live [`EnvFrame`] by [`EnvId`].
    ///
    /// # Arguments
    /// * `id` - Target [`EnvId`].
    ///
    /// # Returns
    /// Shared reference to [`EnvFrame`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is out of bounds or already reclaimed.
    pub fn frame(&self, id: EnvId) -> RookResult<&EnvFrame> {
        self.frames
            .get(id.zero_index())
            .filter(|f| f.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed environment {id}"),
                span: None,
            })
    }

    /// Mutably borrows a live [`EnvFrame`] by [`EnvId`].
    ///
    /// # Arguments
    /// * `id` - Target [`EnvId`].
    ///
    /// # Returns
    /// Mutable reference to [`EnvFrame`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `id` is out of bounds or already reclaimed.
    pub fn frame_mut(&mut self, id: EnvId) -> RookResult<&mut EnvFrame> {
        self.frames
            .get_mut(id.zero_index())
            .filter(|f| f.alive)
            .ok_or_else(|| RookError::Runtime {
                message: format!("invalid or freed environment {id}"),
                span: None,
            })
    }

    /// Defines or updates `sym <- value` in `env_id`, bumping `base_guard_epoch` if `sym` shadows
    /// a watched base primitive outside `base_env`.
    ///
    /// # Arguments
    /// * `env_id` - Target [`EnvId`].
    /// * `sym` - Bound [`SymbolId`].
    /// * `value` - Assigned [`Sexp`].
    ///
    /// # Returns
    /// Previous [`Sexp`] bound to `sym` in `env_id` (so caller can decrement its refcount if needed).
    ///
    /// # Errors
    /// Propagates invalid `EnvId` or locked-binding errors.
    pub fn define(
        &mut self,
        env_id: EnvId,
        sym: SymbolId,
        value: Sexp,
    ) -> RookResult<Option<Sexp>> {
        let should_bump = env_id != self.base_env && self.watched_primitives.contains(&sym);
        let prev = self.frame_mut(env_id)?.bindings.insert(sym, value)?;
        if should_bump {
            self.base_guard_epoch = self.base_guard_epoch.saturating_add(1);
        }
        Ok(prev)
    }

    /// Performs R super-assignment (`sym <<- value`), updating the nearest enclosing frame starting
    /// at `env_id`'s parent that already binds `sym`, or defining `sym` in `.GlobalEnv` if none does.
    ///
    /// # Arguments
    /// * `env_id` - Current lexical [`EnvId`].
    /// * `sym` - Target [`SymbolId`].
    /// * `value` - Assigned [`Sexp`].
    ///
    /// # Returns
    /// Previous [`Sexp`] overwritten by super-assignment, if any.
    ///
    /// # Errors
    /// Propagates invalid `EnvId` or locked-binding errors.
    pub fn super_assign(
        &mut self,
        env_id: EnvId,
        sym: SymbolId,
        value: Sexp,
    ) -> RookResult<Option<Sexp>> {
        let mut cursor = self.frame(env_id)?.parent;
        while let Some(cur_id) = cursor {
            let cur_frame = self.frame(cur_id)?;
            if cur_id != self.base_env && cur_frame.bindings.get(sym).is_some() {
                return self.define(cur_id, sym, value);
            }
            cursor = cur_frame.parent;
        }
        let g = self.global_env;
        self.define(g, sym, value)
    }

    /// Resolves `sym` along the lexical parent chain starting at `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Starting [`EnvId`].
    /// * `sym` - Variable [`SymbolId`].
    ///
    /// # Returns
    /// Bound [`Sexp`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (`"object not found"`) if `sym` is unbound across the chain.
    pub fn lookup(&self, env_id: EnvId, sym: SymbolId) -> RookResult<Sexp> {
        let mut cursor = Some(env_id);
        while let Some(cur_id) = cursor {
            let f = self.frame(cur_id)?;
            if let Some(val) = f.bindings.get(sym) {
                return Ok(val);
            }
            cursor = f.parent;
        }
        Err(RookError::Runtime {
            message: format!("object '{sym}' not found"),
            span: None,
        })
    }

    /// Resolves `sym` in function-call position, skipping non-`Closure` bindings (`c <- 42; c(1, 2)`
    /// resolves `base::c`).
    ///
    /// # Arguments
    /// * `env_id` - Starting [`EnvId`].
    /// * `sym` - Callable [`SymbolId`].
    ///
    /// # Returns
    /// Resolved `Closure`-tagged [`Sexp`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] (`"could not find function"`) if no closure binding exists.
    pub fn lookup_callable(&self, env_id: EnvId, sym: SymbolId) -> RookResult<Sexp> {
        let mut cursor = Some(env_id);
        while let Some(cur_id) = cursor {
            let f = self.frame(cur_id)?;
            if let Some(val) = f.bindings.get(sym)
                && val.tag == SexpTag::Closure
            {
                return Ok(val);
            }
            cursor = f.parent;
        }
        Err(RookError::Runtime {
            message: format!("could not find function '{sym}'"),
            span: None,
        })
    }
}
