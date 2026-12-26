// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lexical scope graph, `Variable` vs `Callable` lookup, and upvalue tracking (`rook-sema::scope`).

/// Canonical `DEFAULT_BASE_SYMBOLS` catalog pre-populated into `BasePackage`.
mod base_catalog;
/// Extended standard-package symbols pre-populated into `BasePackage`.
mod base_ext_catalog;
/// `ScopeGraph` arena, lexical/callable lookup, and `<<-`/`->>` super-assignment resolution.
mod graph;
/// Scope, binding, lookup, and super-assignment domain types.
mod types;

pub use graph::ScopeGraph;
pub use types::{
    BindingCategory, BindingNode, BindingOrigin, ScopeKind, ScopeNode, SuperAssignTarget,
    SymbolLookup, SymbolResolution,
};

use crate::purity::{
    BaseBuiltinClass, GuardedPrimitive, PrimitiveGuardStatus, ScopePurity, classify_base_symbol,
};
use rook_core::{BindingId, ScopeId, SymbolId};
use rook_error::RookResult;
use rook_source::SymbolInterner;

impl ScopeGraph {
    /// Computes the [`PrimitiveGuardStatus`] of `prim` at `at_scope`.
    ///
    /// Respects R's callable lookup rule: non-callable local/global bindings (`c <- 42`) are
    /// skipped and do *not* shadow `base::c`!
    ///
    /// # Arguments
    /// * `at_scope` - [`ScopeId`] where `prim` is used.
    /// * `prim` - [`GuardedPrimitive`] to check.
    /// * `interner` - [`SymbolInterner`] used to look up `prim.symbol_name()`.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`] proving unshadowed status, requiring an epoch guard, or identifying a static shadow.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if `at_scope` is invalid.
    pub fn primitive_guard_status(
        &self,
        at_scope: ScopeId,
        prim: GuardedPrimitive,
        interner: &SymbolInterner,
    ) -> RookResult<PrimitiveGuardStatus> {
        let _ = self.scope(at_scope)?;
        Ok(self.guard_status(at_scope, prim, interner))
    }

    /// Computes [`PrimitiveGuardStatus`] at a known-valid [`ScopeId`] without returning a `Result`.
    ///
    /// # Arguments
    /// * `at_scope` - Known-valid [`ScopeId`].
    /// * `prim` - [`GuardedPrimitive`] to check.
    /// * `interner` - [`SymbolInterner`] resolving `prim.symbol_name()`.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`].
    #[must_use]
    pub fn guard_status(
        &self,
        at_scope: ScopeId,
        prim: GuardedPrimitive,
        interner: &SymbolInterner,
    ) -> PrimitiveGuardStatus {
        if prim == GuardedPrimitive::NullCoalesce {
            for candidate in ["%||%", "%|%"] {
                if let Some(sym) = interner.lookup(candidate) {
                    let st = self.guard_status_for_symbol(at_scope, sym);
                    if st != PrimitiveGuardStatus::ProvenUnshadowed {
                        return st;
                    }
                }
            }
            return PrimitiveGuardStatus::ProvenUnshadowed;
        }
        let Some(sym) = interner.lookup(prim.symbol_name()) else {
            return PrimitiveGuardStatus::ProvenUnshadowed;
        };
        self.guard_status_for_symbol(at_scope, sym)
    }

    /// Computes [`PrimitiveGuardStatus`] for an interned `base` symbol `sym` at `at_scope`.
    ///
    /// # Arguments
    /// * `at_scope` - Known-valid [`ScopeId`].
    /// * `sym` - Interned `base` symbol identifier.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`] reflecting lexical callable shadowing or `DynamicNseEscape`.
    #[must_use]
    pub fn guard_status_for_symbol(
        &self,
        at_scope: ScopeId,
        sym: SymbolId,
    ) -> PrimitiveGuardStatus {
        let mut cursor = Some(at_scope);
        let mut any_dynamic_escape = false;

        while let Some(s) = cursor.and_then(|sid| self.scopes().get(sid.zero_index())) {
            if s.purity == ScopePurity::DynamicNseEscape {
                any_dynamic_escape = true;
            }
            if !matches!(s.kind, ScopeKind::BasePackage)
                && let Some(b) = s
                    .bindings
                    .get(&sym)
                    .and_then(|bid| self.bindings().get(bid.zero_index()))
            {
                match b.category {
                    BindingCategory::NonCallableKnown => {}
                    BindingCategory::CallableKnown => {
                        return PrimitiveGuardStatus::StaticallyShadowed(b.id);
                    }
                    BindingCategory::UnknownDynamic => {
                        return PrimitiveGuardStatus::RequiresRuntimeEpochGuard;
                    }
                }
            }
            cursor = s.parent;
        }

        if any_dynamic_escape {
            PrimitiveGuardStatus::RequiresRuntimeEpochGuard
        } else {
            PrimitiveGuardStatus::ProvenUnshadowed
        }
    }

    /// Resolves the `base` builtin name for `bid` if `bid` is a `BindingOrigin::BaseBuiltin`.
    ///
    /// # Arguments
    /// * `bid` - Candidate [`BindingId`].
    /// * `interner` - [`SymbolInterner`] resolving the binding's symbol name.
    ///
    /// # Returns
    /// `Some(&str)` when `bid` is a `BaseBuiltin`, otherwise `None`.
    #[must_use]
    pub fn builtin_name_of<'a>(
        &self,
        bid: BindingId,
        interner: &'a SymbolInterner,
    ) -> Option<&'a str> {
        self.bindings()
            .get(bid.zero_index())
            .filter(|b| b.origin == BindingOrigin::BaseBuiltin)
            .and_then(|b| interner.resolve(b.name).ok())
    }

    /// Returns the [`BaseBuiltinClass`] if `bid` is a `BaseBuiltin` in `BasePackage`.
    ///
    /// # Arguments
    /// * `bid` - Candidate [`BindingId`].
    /// * `interner` - [`SymbolInterner`] resolving the binding's symbol name.
    ///
    /// # Returns
    /// `Some(BaseBuiltinClass)` when `bid` is a known `base` builtin, otherwise `None`.
    #[must_use]
    pub fn builtin_class_of(
        &self,
        bid: BindingId,
        interner: &SymbolInterner,
    ) -> Option<BaseBuiltinClass> {
        self.builtin_name_of(bid, interner)
            .and_then(classify_base_symbol)
    }
}
