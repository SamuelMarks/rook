// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Generational environment & promise arenas, lexical lookup, and super-assignment (`<<-`).

use super::Vm;
use crate::fast_ir::is_guarded_base_primitive;
use crate::oop::is_s3_dotted_binding;
use crate::value::{FlowResult, RAttrs, RVal, rt_err};
use rook_core::ActiveBindingId;
use rook_error::RookResult;
use std::collections::{BTreeMap, BTreeSet};

/// Generational handle to a lexical [`EnvSlot`] in [`Vm::envs`], detecting stale `ABA` slot reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(C)]
pub struct EnvGenId {
    /// Zero-based arena slot index in `Vm::envs`.
    pub slot: u32,
    /// Monotonic slot generation counter at allocation time.
    pub generation: u32,
}

impl EnvGenId {
    /// Constructs a new [`EnvGenId`] from `slot` and `generation`.
    ///
    /// # Arguments
    /// * `slot` - Zero-based arena slot index.
    /// * `generation` - Slot generation counter.
    ///
    /// # Returns
    /// Typed [`EnvGenId`].
    #[must_use]
    pub const fn new(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }

    /// Converts `self.slot` into a `usize` slice index without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::try_from(self.slot).unwrap_or(usize::MAX)
    }
}

/// Generational handle to a lazy [`PromiseEntry`] in [`Vm::promises`], detecting stale `ABA` slot reuse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(C)]
pub struct PromiseGenId {
    /// Zero-based arena slot index in `Vm::promises`.
    pub slot: u32,
    /// Monotonic slot generation counter at allocation time.
    pub generation: u32,
}

impl PromiseGenId {
    /// Constructs a new [`PromiseGenId`] from `slot` and `generation`.
    ///
    /// # Arguments
    /// * `slot` - Zero-based arena slot index.
    /// * `generation` - Slot generation counter.
    ///
    /// # Returns
    /// Typed [`PromiseGenId`].
    #[must_use]
    pub const fn new(slot: u32, generation: u32) -> Self {
        Self { slot, generation }
    }

    /// Converts `self.slot` into a `usize` slice index without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::try_from(self.slot).unwrap_or(usize::MAX)
    }
}

/// Binding stored inside an [`EnvSlot`] frame.
#[derive(Debug, Clone)]
pub enum VarSlot {
    /// Already-evaluated R value.
    Eager(
        /// Stored [`RVal`].
        RVal,
    ),
    /// Lazy promise thunk (`pid` into `Vm::promises`).
    Promise {
        /// Promise table index.
        pid: u32,
        /// `true` when created from a formal parameter's default expression (`missing()` stays `TRUE`).
        is_default: bool,
    },
    /// Unsupplied formal parameter with no default (`missing()` is `TRUE`; forcing errors).
    Missing,
    /// Variadic `...` list of `(optional_tag, promise_id)` entries.
    Dots(
        /// Ordered variadic promise entries.
        Vec<(Option<String>, u32)>,
    ),
    /// Active binding invoking `func()` on read (`0` args) and `func(rhs)` on write (`1` arg).
    ActiveBinding {
        /// Monotonic active binding identifier.
        id: ActiveBindingId,
        /// Callable (`Closure` or `Builtin`) invoked on variable read and assignment.
        func: RVal,
        /// `true` when locked via `lockBinding` or `lockEnvironment(..., bindings = TRUE)`.
        locked: bool,
    },
}

/// Lexical environment frame in `Vm::envs`.
#[derive(Debug, Clone)]
pub struct EnvSlot {
    /// Optional lexical enclosing parent environment (`None` only for `emptyenv()`).
    pub parent: Option<u32>,
    /// Symbol-to-[`VarSlot`] map.
    pub bindings: BTreeMap<String, VarSlot>,
    /// When `true`, user-initiated mutations or deletions raise `NamespaceSealedMutation` (`E1404`).
    pub is_sealed: bool,
    /// When `true` (`lockEnvironment`), adding or removing bindings in this frame is prohibited.
    pub is_locked: bool,
    /// Set of binding names locked via `lockBinding` or `lockEnvironment(..., bindings = TRUE)`.
    pub locked_bindings: BTreeSet<String>,
    /// Optional R attributes attached directly to this environment (`class`, custom attributes).
    pub env_attrs: RAttrs,
    /// Optional canonical display name returned by `environmentName()`.
    pub label: Option<String>,
}

/// Evaluation lifecycle of a lazy [`PromiseEntry`].
#[derive(Debug, Clone)]
pub enum PromiseStatus {
    /// Thunk has never been forced.
    Unevaluated,
    /// Thunk is currently on the evaluation stack (cycle guard).
    UnderEvaluation,
    /// Thunk has completed and memoized its value.
    Evaluated(
        /// Memoized [`RVal`].
        RVal,
    ),
}

/// Lazy promise thunk pairing unevaluated expression, evaluation environment, and [`PromiseStatus`].
#[derive(Debug, Clone)]
pub struct PromiseEntry {
    /// Unevaluated homoiconic expression.
    pub expr: RVal,
    /// Environment id in which `expr` is evaluated when forced.
    pub env_id: u32,
    /// Current lifecycle state.
    pub state: PromiseStatus,
}

impl Vm {
    /// Returns shared [`RAttrs`] attached to environment `eid`, if `eid` is valid.
    ///
    /// # Arguments
    /// * `eid` - Environment slot index in `self.envs`.
    ///
    /// # Returns
    /// Optional `&RAttrs`.
    #[must_use]
    pub fn env_attrs(&self, eid: u32) -> Option<&RAttrs> {
        usize::try_from(eid)
            .ok()
            .and_then(|i| self.envs.get(i))
            .map(|e| &e.env_attrs)
    }

    /// Returns mutable [`RAttrs`] attached to environment `eid`, enforcing sealed namespace protection.
    ///
    /// # Arguments
    /// * `eid` - Environment slot index in `self.envs`.
    ///
    /// # Returns
    /// Mutable `&mut RAttrs`.
    ///
    /// # Errors
    /// Returns `E1404` if `eid` is sealed, or runtime error if invalid.
    pub fn env_attrs_mut(&mut self, eid: u32) -> RookResult<&mut RAttrs> {
        self.check_env_mutable(eid, "<attributes>")?;
        let idx = usize::try_from(eid).unwrap_or(usize::MAX);
        self.envs
            .get_mut(idx)
            .map(|e| &mut e.env_attrs)
            .ok_or_else(|| rt_err("invalid environment"))
    }

    /// Returns shared [`RAttrs`] attached to `val` (resolving [`EnvSlot::env_attrs`] for [`RVal::Env`]).
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// Optional `&RAttrs`.
    #[must_use]
    pub fn val_attrs<'a>(&'a self, val: &'a RVal) -> Option<&'a RAttrs> {
        if let RVal::Env(eid) = val {
            self.env_attrs(*eid)
        } else {
            val.attrs()
        }
    }

    /// Returns `true` when R's `is.object(val)` holds (including classed [`RVal::Env`] instances).
    ///
    /// # Arguments
    /// * `val` - Inspected [`RVal`].
    ///
    /// # Returns
    /// `true` iff `val` is [`RVal::S4`] or carries a non-empty `class` attribute.
    #[must_use]
    pub fn val_is_object(&self, val: &RVal) -> bool {
        if matches!(val, RVal::S4(_)) {
            return true;
        }
        self.val_attrs(val)
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| !c.is_empty())
    }

    /// Allocates a new lexical environment with `parent`, reusing swept `free_env_ids` slots in `O(1)`.
    ///
    /// # Arguments
    /// * `parent` - Optional enclosing environment id.
    ///
    /// # Returns
    /// Newly allocated environment id.
    pub fn alloc_env(&mut self, parent: Option<u32>) -> u32 {
        if let Some(reused) = self.free_env_ids.pop() {
            let idx = usize::try_from(reused).unwrap_or(0);
            let _ = self.envs.get_mut(idx).map(|slot| {
                slot.parent = parent;
                slot.bindings.clear();
                slot.is_sealed = false;
                slot.is_locked = false;
                slot.locked_bindings.clear();
                slot.env_attrs = RAttrs::default();
                slot.label = None;
            });
            let _ = self.live_env_bitmap.get_mut(idx).map(|live| *live = true);
            return reused;
        }
        let id = u32::try_from(self.envs.len()).unwrap_or(u32::MAX);
        self.envs.push(EnvSlot {
            parent,
            bindings: BTreeMap::new(),
            is_sealed: false,
            is_locked: false,
            locked_bindings: BTreeSet::new(),
            env_attrs: RAttrs::default(),
            label: None,
        });
        self.live_env_bitmap.push(true);
        self.env_generations.push(0);
        id
    }

    /// Captures the current generational [`EnvGenId`] for a live `slot` (`None` if out-of-bounds or freed).
    ///
    /// # Arguments
    /// * `slot` - Environment arena slot index.
    ///
    /// # Returns
    /// `Some(EnvGenId)` when `slot` is live, else `None`.
    #[must_use]
    pub fn env_gen_id(&self, slot: u32) -> Option<EnvGenId> {
        let idx = usize::try_from(slot).unwrap_or(usize::MAX);
        if !self.live_env_bitmap.get(idx).copied().unwrap_or(false) {
            return None;
        }
        let cur_gen = self.env_generations.get(idx).copied().unwrap_or(0);
        Some(EnvGenId::new(slot, cur_gen))
    }

    /// Resolves a generational [`EnvGenId`] into its live [`EnvSlot`] (`None` if swept or `ABA`-reused).
    ///
    /// # Arguments
    /// * `id` - Generational environment handle.
    ///
    /// # Returns
    /// `Some(&EnvSlot)` when `id` matches the active slot generation, else `None`.
    #[must_use]
    pub fn resolve_env_gen(&self, id: EnvGenId) -> Option<&EnvSlot> {
        let idx = id.index();
        if !self.live_env_bitmap.get(idx).copied().unwrap_or(false)
            || self.env_generations.get(idx).copied() != Some(id.generation)
        {
            return None;
        }
        self.envs.get(idx)
    }

    /// Immediately reclaims an unreachable ephemeral `env_id` (`>= 3`) onto `free_env_ids` in `O(1)`.
    ///
    /// # Arguments
    /// * `env_id` - Ephemeral call-frame environment id proven non-escaping.
    pub fn recycle_ephemeral_env(&mut self, env_id: u32) {
        if env_id > Self::GLOBAL_ENV {
            let idx = usize::try_from(env_id).unwrap_or(usize::MAX);
            if self.live_env_bitmap.get(idx).copied().unwrap_or(false) {
                let _ = self.envs.get_mut(idx).map(|slot| {
                    slot.parent = None;
                    slot.bindings.clear();
                    slot.is_sealed = false;
                    slot.is_locked = false;
                    slot.locked_bindings.clear();
                    slot.env_attrs = RAttrs::default();
                    slot.label = None;
                });
                let _ = self.live_env_bitmap.get_mut(idx).map(|live| *live = false);
                let _ = self
                    .env_generations
                    .get_mut(idx)
                    .map(|g| *g = g.saturating_add(1));
                self.free_env_ids.push(env_id);
            }
        }
    }

    /// Allocates a [`PromiseEntry`] with `state`, reusing swept `free_promise_ids` slots in `O(1)`.
    ///
    /// # Arguments
    /// * `expr` - Unevaluated or value expression.
    /// * `env_id` - Evaluation environment id.
    /// * `state` - Initial [`PromiseStatus`].
    ///
    /// # Returns
    /// Promise table id.
    pub(super) fn alloc_promise_with_state(
        &mut self,
        expr: RVal,
        env_id: u32,
        state: PromiseStatus,
    ) -> u32 {
        if let Some(reused) = self.free_promise_ids.pop() {
            let idx = usize::try_from(reused).unwrap_or(0);
            let _ = self.promises.get_mut(idx).map(|slot| {
                slot.expr = expr;
                slot.env_id = env_id;
                slot.state = state;
            });
            let _ = self
                .live_promise_bitmap
                .get_mut(idx)
                .map(|live| *live = true);
            return reused;
        }
        let pid = u32::try_from(self.promises.len()).unwrap_or(u32::MAX);
        self.promises.push(PromiseEntry {
            expr,
            env_id,
            state,
        });
        self.live_promise_bitmap.push(true);
        self.promise_generations.push(0);
        pid
    }

    /// Captures the current generational [`PromiseGenId`] for a live `slot` (`None` if out-of-bounds or swept).
    ///
    /// # Arguments
    /// * `slot` - Promise arena slot index.
    ///
    /// # Returns
    /// `Some(PromiseGenId)` when `slot` is live, else `None`.
    #[must_use]
    pub fn promise_gen_id(&self, slot: u32) -> Option<PromiseGenId> {
        let idx = usize::try_from(slot).unwrap_or(usize::MAX);
        if !self.live_promise_bitmap.get(idx).copied().unwrap_or(false) {
            return None;
        }
        let cur_gen = self.promise_generations.get(idx).copied().unwrap_or(0);
        Some(PromiseGenId::new(slot, cur_gen))
    }

    /// Resolves a generational [`PromiseGenId`] into its live [`PromiseEntry`] (`None` if swept or `ABA`-reused).
    ///
    /// # Arguments
    /// * `id` - Generational promise handle.
    ///
    /// # Returns
    /// `Some(&PromiseEntry)` when `id` matches the active slot generation, else `None`.
    #[must_use]
    pub fn resolve_promise_gen(&self, id: PromiseGenId) -> Option<&PromiseEntry> {
        let idx = id.index();
        if !self.live_promise_bitmap.get(idx).copied().unwrap_or(false)
            || self.promise_generations.get(idx).copied() != Some(id.generation)
        {
            return None;
        }
        self.promises.get(idx)
    }

    /// Allocates a lazy [`PromiseEntry`] for `(expr, env_id)`.
    ///
    /// # Arguments
    /// * `expr` - Unevaluated expression.
    /// * `env_id` - Evaluation environment id.
    ///
    /// # Returns
    /// Promise table id.
    pub fn alloc_promise(&mut self, expr: RVal, env_id: u32) -> u32 {
        self.alloc_promise_with_state(expr, env_id, PromiseStatus::Unevaluated)
    }

    /// Sets `name <- Eager(val)` in `env_id`.
    ///
    /// # Arguments
    /// * `env_id` - Target environment id.
    /// * `name` - Variable symbol name.
    /// * `val` - Value to bind.
    pub fn set_var(&mut self, env_id: u32, name: String, mut val: RVal) {
        if env_id != Self::BASE_ENV
            && is_guarded_base_primitive(&name)
            && matches!(val, RVal::Closure(_) | RVal::Builtin(_))
        {
            self.base_guard_epoch.bump();
        }
        if env_id == Self::GLOBAL_ENV {
            if let RVal::Closure(ref mut cl) = val {
                if let Some(rec) = self
                    .native_kernel_by_name
                    .get(&name)
                    .and_then(|&(kid, _)| self.native_kernels.get_mut(kid.index()))
                {
                    match rec.bound_closure_id {
                        None if !rec.shadowed => rec.bound_closure_id = Some(cl.id),
                        Some(prev) if prev == cl.id => {}
                        _ => rec.shadowed = true,
                    }
                }
                self.domain_ports.fast.try_upgrade_self_plan_with_kernels(
                    cl,
                    &name,
                    self.base_guard_epoch,
                    &self.native_kernel_by_name,
                );
            } else if let Some(rec) = self
                .native_kernel_by_name
                .get(&name)
                .and_then(|&(kid, _)| self.native_kernels.get_mut(kid.index()))
            {
                rec.shadowed = true;
            }
        }
        let idx = usize::try_from(env_id).unwrap_or(usize::MAX);
        let s3_dotted = env_id != Self::BASE_ENV && is_s3_dotted_binding(&name);
        let new_is_callable = matches!(val, RVal::Closure(_) | RVal::Builtin(_));
        let mut bump_s3 = s3_dotted && new_is_callable;
        let prev_opt = self
            .envs
            .get_mut(idx)
            .and_then(|env| env.bindings.insert(name, VarSlot::Eager(val)));
        if s3_dotted
            && prev_opt.is_some_and(|prev| {
                matches!(
                    prev,
                    VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_)) | VarSlot::Promise { .. }
                )
            })
        {
            bump_s3 = true;
        }
        if bump_s3 {
            self.s3_dispatch_epoch.bump();
        }
    }

    /// Returns `true` when `name` is bound directly in `env_id` as a [`VarSlot::ActiveBinding`].
    ///
    /// # Arguments
    /// * `env_id` - Environment slot index.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// `true` iff `env_id` holds an active binding for `name`.
    #[must_use]
    pub fn is_active_binding_in_env(&self, env_id: u32, name: &str) -> bool {
        usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.bindings.get(name))
            .is_some_and(|slot| matches!(slot, VarSlot::ActiveBinding { .. }))
    }

    /// Validates that `name` in `env_id` is neither in a sealed namespace (`E1404`), nor a locked
    /// binding, nor a new binding added to a locked environment.
    ///
    /// # Arguments
    /// * `env_id` - Target environment slot index.
    /// * `name` - Binding symbol name.
    ///
    /// # Returns
    /// `Ok(())` when `name` may be modified or inserted in `env_id`.
    ///
    /// # Errors
    /// Returns `E1404` or runtime error on locked frames/bindings.
    pub fn check_binding_writable(&self, env_id: u32, name: &str) -> RookResult<()> {
        self.check_env_mutable(env_id, name)?;
        if let Some(env) = usize::try_from(env_id).ok().and_then(|i| self.envs.get(i)) {
            if env.locked_bindings.contains(name)
                || matches!(
                    env.bindings.get(name),
                    Some(VarSlot::ActiveBinding { locked: true, .. })
                )
            {
                return Err(rt_err(format!(
                    "cannot change value of locked binding for '{name}'"
                )));
            }
            if !env.bindings.contains_key(name) && env.is_locked {
                return Err(rt_err("cannot add bindings to a locked environment"));
            }
        }
        Ok(())
    }

    /// Writes `val` to `name` in `env_id`, enforcing sealed namespaces (`E1404`), locked
    /// environments/bindings, and invoking active bindings (`func(val)`) with 1 argument.
    ///
    /// # Arguments
    /// * `env_id` - Target environment id.
    /// * `name` - Variable symbol name.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates lock violations or active-binding callback errors.
    pub fn write_var_checked(&mut self, env_id: u32, name: String, val: RVal) -> FlowResult<()> {
        self.check_binding_writable(env_id, &name)?;
        let active_cb = usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| match e.bindings.get(&name) {
                Some(VarSlot::ActiveBinding { func, .. }) => Some(func.clone()),
                _ => None,
            });
        if let Some(cb) = active_cb {
            let _ = self.invoke_evaluated_callable(cb, vec![(None, val)], env_id)?;
            return Ok(());
        }
        self.set_var(env_id, name, val);
        Ok(())
    }

    /// Performs user-level super-assignment `<<-` starting from `parent(start_env)`.
    ///
    /// # Arguments
    /// * `start_env` - Current environment id.
    /// * `name` - Variable name.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns `E1404` if the owning enclosing namespace is sealed.
    pub fn super_set_var_checked(
        &mut self,
        start_env: u32,
        name: String,
        val: RVal,
    ) -> FlowResult<()> {
        let first_parent = usize::try_from(start_env)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|e| e.parent);
        self.super_set_from_parent_checked(first_parent, name, val)
    }

    /// Walks `cur` along lexical parents, enforcing `E1404` if a sealed namespace owns `name` and
    /// falling back to `.GlobalEnv` before sealed attached `search()` environments.
    ///
    /// # Arguments
    /// * `cur` - First candidate enclosing environment id (`parent(frame_env)`).
    /// * `name` - Variable name.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns `E1404` when mutating a sealed binding.
    pub fn super_set_from_parent_checked(
        &mut self,
        cur: Option<u32>,
        name: String,
        val: RVal,
    ) -> FlowResult<()> {
        let target_eid = cur.map_or(Self::GLOBAL_ENV, |p| {
            self.find_binding_env_for_super_or_inherits(p, &name)
        });
        self.write_var_checked(target_eid, name, val)
    }

    /// Performs super-assignment `<<-` starting from the parent of `start_env` (falling back to `.GlobalEnv`).
    ///
    /// # Arguments
    /// * `start_env` - Current environment id.
    /// * `name` - Variable name.
    /// * `val` - Assigned [`RVal`].
    pub fn super_set_var(&mut self, start_env: u32, name: String, val: RVal) {
        let _ = self.super_set_var_checked(start_env, name, val);
    }

    /// Finds the environment id along the parent chain that owns `name` (`super_search = true` starts at parent).
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Variable name.
    /// * `super_search` - When `true`, starts at `parent(start_env)` and falls back to `.GlobalEnv`.
    ///
    /// # Returns
    /// Owning environment id.
    #[must_use]
    pub fn find_binding_env(&self, start_env: u32, name: &str, super_search: bool) -> u32 {
        let mut cur = if super_search {
            usize::try_from(start_env)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.parent)
        } else {
            Some(start_env)
        };
        if super_search {
            let Some(p) = cur else {
                return Self::GLOBAL_ENV;
            };
            return self.find_binding_env_for_super_or_inherits(p, name);
        }
        while let Some(eid) = cur {
            let idx = usize::try_from(eid).unwrap_or(usize::MAX);
            if let Some(env) = self.envs.get(idx) {
                if env.bindings.contains_key(name) {
                    return eid;
                }
                cur = env.parent;
            } else {
                break;
            }
        }
        start_env
    }

    /// Checks `missing(name)` in `env_id` without forcing promises.
    ///
    /// # Arguments
    /// * `env_id` - Frame environment id.
    /// * `name` - Formal parameter symbol name.
    ///
    /// # Returns
    /// `true` iff `name` is missing in `env_id`.
    #[must_use]
    pub fn is_var_missing(&self, env_id: u32, name: &str) -> bool {
        let Some(env) = usize::try_from(env_id).ok().and_then(|i| self.envs.get(i)) else {
            return false;
        };
        match env.bindings.get(name) {
            Some(VarSlot::Missing) => true,
            Some(VarSlot::Dots(d)) => d.is_empty(),
            Some(VarSlot::Promise { pid, is_default }) => {
                if *is_default {
                    return true;
                }
                if let Some(PromiseEntry {
                    expr: RVal::Symbol(outer_sym),
                    env_id: p_env,
                    ..
                }) = usize::try_from(*pid)
                    .ok()
                    .and_then(|i| self.promises.get(i))
                    && *p_env != env_id
                {
                    return self.is_var_missing(*p_env, outer_sym);
                }
                false
            }
            Some(VarSlot::Eager(_) | VarSlot::ActiveBinding { .. }) | None => false,
        }
    }

    /// Looks up a callable (`Closure` or `Builtin`) without side effects if already eager (`None` if unbound).
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    /// * `name` - Function name.
    ///
    /// # Returns
    /// `Some(RVal)` when an eager callable binding exists along the lexical chain.
    #[must_use]
    pub fn lookup_callable_opt(&self, env_id: u32, name: &str) -> Option<RVal> {
        let mut cur = Some(env_id);
        while let Some(eid) = cur {
            let env = usize::try_from(eid).ok().and_then(|i| self.envs.get(i))?;
            if let Some(VarSlot::Eager(v)) = env.bindings.get(name)
                && matches!(v, RVal::Closure(_) | RVal::Builtin(_))
            {
                return Some(v.clone());
            }
            cur = env.parent;
        }
        None
    }

    /// Resolves `name` starting at `env_id`, forcing promises and optionally filtering to callables.
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    /// * `name` - Symbol name (including `..1`, `..2`, `.GlobalEnv`).
    /// * `callable_only` - When `true`, skips non-function bindings (R's callable lookup rule).
    ///
    /// # Returns
    /// Resolved [`RVal`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if `name` is unbound or missing with no default.
    pub fn lookup_var(&mut self, env_id: u32, name: &str, callable_only: bool) -> FlowResult<RVal> {
        if name == ".GlobalEnv" {
            return Ok(RVal::Env(Self::GLOBAL_ENV));
        }
        if let Some(num_str) = name.strip_prefix("..")
            && !num_str.is_empty()
            && num_str.chars().all(|c| c.is_ascii_digit())
            && let Ok(pos1) = num_str.parse::<usize>()
        {
            return self.eval_dot_elt(env_id, pos1);
        }

        let mut cur = Some(env_id);
        while let Some(eid) = cur {
            let slot_opt = usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.bindings.get(name).cloned());
            let parent_opt = usize::try_from(eid)
                .ok()
                .and_then(|i| self.envs.get(i))
                .and_then(|e| e.parent);
            if let Some(slot) = slot_opt {
                match slot {
                    VarSlot::Missing => {
                        return Err(rt_err(format!(
                            "argument \"{name}\" is missing, with no default"
                        ))
                        .into());
                    }
                    VarSlot::Dots(_) => {
                        return Err(rt_err("'...' used in an incorrect context").into());
                    }
                    VarSlot::Eager(v) => {
                        if !callable_only || matches!(v, RVal::Closure(_) | RVal::Builtin(_)) {
                            return Ok(v);
                        }
                    }
                    VarSlot::Promise { pid, .. } => {
                        let forced = self.force_promise(pid)?;
                        if !callable_only || matches!(forced, RVal::Closure(_) | RVal::Builtin(_)) {
                            return Ok(forced);
                        }
                    }
                    VarSlot::ActiveBinding { func, .. } => {
                        let computed = self.invoke_evaluated_callable(func, Vec::new(), eid)?.value;
                        if !callable_only || matches!(computed, RVal::Closure(_) | RVal::Builtin(_))
                        {
                            return Ok(computed);
                        }
                    }
                }
            }
            cur = parent_opt;
        }
        Err(rt_err(format!("object '{name}' not found")).into())
    }

    /// Forces and returns the 1-based `n`-th `...` element (`...elt(n)` / `..N`).
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    /// * `n_one_based` - 1-based variadic index.
    ///
    /// # Returns
    /// Forced `n`-th variadic argument [`RVal`].
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if `...` is out of scope or `n` is out of bounds.
    pub fn eval_dot_elt(&mut self, env_id: u32, n_one_based: usize) -> FlowResult<RVal> {
        let dots = self.find_dots(env_id)?;
        if n_one_based == 0 || n_one_based > dots.len() {
            return Err(rt_err("the ... list contains fewer elements than requested").into());
        }
        let (_, pid) = dots
            .get(n_one_based.saturating_sub(1))
            .cloned()
            .unwrap_or((None, u32::MAX));
        self.force_promise(pid)
    }

    /// Locates the nearest `...` binding along `env_id`'s lexical chain without forcing promises.
    ///
    /// # Arguments
    /// * `env_id` - Starting environment id.
    ///
    /// # Returns
    /// Ordered `(optional_tag, promise_id)` pairs.
    ///
    /// # Errors
    /// Returns [`crate::value::EvalFlow::Error`] if `...` is not bound in any enclosing frame.
    pub fn find_dots(&self, env_id: u32) -> FlowResult<Vec<(Option<String>, u32)>> {
        let mut cur = Some(env_id);
        while let Some(eid) = cur {
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            if let Some(VarSlot::Dots(d)) = env.bindings.get("...") {
                return Ok(d.clone());
            }
            cur = env.parent;
        }
        Err(rt_err("'...' used in an incorrect context").into())
    }

    /// Forces all `...` promises in `env_id` into `(Option<String>, RVal)` pairs.
    ///
    /// # Arguments
    /// * `env_id` - Environment id.
    ///
    /// # Returns
    /// Forced `(tag, RVal)` vector.
    ///
    /// # Errors
    /// Propagates missing `...` or promise forcing errors.
    pub fn expand_dots_values(&mut self, env_id: u32) -> FlowResult<Vec<(Option<String>, RVal)>> {
        let dots = self.find_dots(env_id)?;
        let mut out = Vec::with_capacity(dots.len());
        for (tag, pid) in dots {
            out.push((tag, self.force_promise(pid)?));
        }
        Ok(out)
    }

    /// Removes `name` from `env_id` (promoting forced promises to eager) so single-owner `Rc` has `strong_count == 1`.
    ///
    /// # Arguments
    /// * `env_id` - Owning environment id.
    /// * `name` - Variable name.
    ///
    /// # Returns
    /// Uniquely detached [`RVal`].
    ///
    /// # Errors
    /// Propagates missing-variable or promise errors.
    pub(super) fn take_eager_var(&mut self, env_id: u32, name: &str) -> FlowResult<RVal> {
        let taken = usize::try_from(env_id)
            .ok()
            .and_then(|i| self.envs.get_mut(i))
            .and_then(|env| {
                matches!(env.bindings.get(name), Some(VarSlot::Eager(_)))
                    .then(|| env.bindings.remove(name))
                    .flatten()
            });
        if let Some(VarSlot::Eager(v)) = taken {
            return Ok(v);
        }
        self.lookup_var(env_id, name, false)
    }
}
