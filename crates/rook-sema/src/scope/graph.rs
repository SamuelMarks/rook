// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Arena-backed `ScopeGraph`, variable/callable lookup, and `<<-`/`->>` resolution (`rook-sema::scope::graph`).

use super::base_catalog::DEFAULT_BASE_SYMBOLS;
use super::base_ext_catalog::EXTENDED_BASE_SYMBOLS;
use super::types::{
    BindingCategory, BindingNode, BindingOrigin, ScopeKind, ScopeNode, SuperAssignTarget,
    SymbolLookup, SymbolResolution,
};
use crate::lattice::{NaState, RDataType, RTypeLattice};
use crate::purity::ScopePurity;
use rook_core::{BindingId, ScopeId, SymbolId};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

/// Strongly-typed arena-backed lexical scope and binding graph for an R module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeGraph {
    /// Contiguous scope arena (`ScopeId(n)` -> `scopes[n - 1]`).
    scopes: Vec<ScopeNode>,
    /// Contiguous binding arena (`BindingId(n)` -> `bindings[n - 1]`).
    bindings: Vec<BindingNode>,
    /// Root `BasePackage` [`ScopeId`].
    base_scope: ScopeId,
    /// Top-level `.GlobalEnv` [`ScopeId`].
    global_scope: ScopeId,
}

impl ScopeGraph {
    /// Constructs a new [`ScopeGraph`] initialized with `BasePackage` builtins and an empty `GlobalEnv`.
    ///
    /// # Arguments
    /// * `interner` - Mutable [`SymbolInterner`] used to intern standard `base` builtin names.
    ///
    /// # Returns
    /// Initialized [`ScopeGraph`].
    ///
    /// # Errors
    /// Propagates symbol table capacity errors from `interner`.
    pub fn new(interner: &mut SymbolInterner) -> RookResult<Self> {
        Self::with_package_imports(interner, &[])
    }

    /// Constructs a [`ScopeGraph`] with optional imported package namespaces chained between
    /// `BasePackage` and `GlobalEnv`.
    ///
    /// # Arguments
    /// * `interner` - Mutable [`SymbolInterner`] used to intern builtin and imported symbol names.
    /// * `imports` - Slice of `(package_name, exported_callable_symbols)` pairs.
    ///
    /// # Returns
    /// Initialized [`ScopeGraph`].
    ///
    /// # Errors
    /// Propagates symbol interner capacity errors.
    pub fn with_package_imports(
        interner: &mut SymbolInterner,
        imports: &[(&str, &[&str])],
    ) -> RookResult<Self> {
        let mut graph = Self {
            scopes: Vec::new(),
            bindings: Vec::new(),
            base_scope: ScopeId::MIN,
            global_scope: ScopeId::MIN,
        };
        let base_id = ScopeId::MIN;
        let builtin_ty = RTypeLattice::scalar_const(RDataType::Closure, NaState::GuaranteedNoNa);

        let mut base_map = BTreeMap::new();
        for &name in DEFAULT_BASE_SYMBOLS.iter().chain(EXTENDED_BASE_SYMBOLS) {
            let sym = interner.intern(name)?;
            let bid = graph.push_binding_node(
                (base_id, sym),
                BindingOrigin::BaseBuiltin,
                BindingCategory::CallableKnown,
                builtin_ty.clone(),
                None,
            );
            base_map.insert(sym, bid);
        }
        let allocated_base =
            graph.alloc_scope_with_bindings(ScopeKind::BasePackage, None, base_map);
        graph.base_scope = allocated_base;

        let mut chain_parent = allocated_base;
        for &(pkg_name, exports) in imports {
            let pkg_sym = interner.intern(pkg_name)?;
            let pkg_scope = ScopeId::from_zero_index(graph.scopes.len()).unwrap_or(ScopeId::MIN);
            let mut pkg_map = BTreeMap::new();
            for &export_name in exports {
                let sym = interner.intern(export_name)?;
                let bid = graph.push_binding_node(
                    (pkg_scope, sym),
                    BindingOrigin::ImportedSymbol { package: pkg_sym },
                    BindingCategory::CallableKnown,
                    builtin_ty.clone(),
                    None,
                );
                pkg_map.insert(sym, bid);
            }
            let _ = graph.alloc_scope_with_bindings(
                ScopeKind::PackageImport { package: pkg_sym },
                Some(chain_parent),
                pkg_map,
            );
            chain_parent = pkg_scope;
        }

        let global_id = graph.alloc_scope(ScopeKind::GlobalEnv, Some(chain_parent));
        graph.global_scope = global_id;
        Ok(graph)
    }

    /// Returns the root `BasePackage` [`ScopeId`].
    ///
    /// # Returns
    /// `BasePackage` [`ScopeId`].
    #[must_use]
    pub const fn base_scope(&self) -> ScopeId {
        self.base_scope
    }

    /// Returns the module's `.GlobalEnv` [`ScopeId`].
    ///
    /// # Returns
    /// `GlobalEnv` [`ScopeId`].
    #[must_use]
    pub const fn global_scope(&self) -> ScopeId {
        self.global_scope
    }

    /// Returns all allocated [`ScopeNode`]s in arena order.
    ///
    /// # Returns
    /// Shared slice of [`ScopeNode`]s.
    #[must_use]
    pub fn scopes(&self) -> &[ScopeNode] {
        &self.scopes
    }

    /// Returns all allocated [`BindingNode`]s in arena order.
    ///
    /// # Returns
    /// Shared slice of [`BindingNode`]s.
    #[must_use]
    pub fn bindings(&self) -> &[BindingNode] {
        &self.bindings
    }

    /// Looks up a [`ScopeNode`] by [`ScopeId`].
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Shared reference to [`ScopeNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn scope(&self, id: ScopeId) -> RookResult<&ScopeNode> {
        self.scopes
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a mutable [`ScopeNode`] by [`ScopeId`].
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Mutable reference to [`ScopeNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn scope_mut(&mut self, id: ScopeId) -> RookResult<&mut ScopeNode> {
        self.scopes
            .get_mut(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a [`BindingNode`] by [`BindingId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BindingId`].
    ///
    /// # Returns
    /// Shared reference to [`BindingNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn binding(&self, id: BindingId) -> RookResult<&BindingNode> {
        self.bindings
            .get(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Looks up a mutable [`BindingNode`] by [`BindingId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BindingId`].
    ///
    /// # Returns
    /// Mutable reference to [`BindingNode`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn binding_mut(&mut self, id: BindingId) -> RookResult<&mut BindingNode> {
        self.bindings
            .get_mut(id.zero_index())
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {id}"),
                span: None,
            })
    }

    /// Allocates a new child [`ScopeNode`] with `kind` and `parent`.
    ///
    /// # Arguments
    /// * `kind` - [`ScopeKind`] of the new scope.
    /// * `parent` - Optional lexical parent [`ScopeId`].
    ///
    /// # Returns
    /// Newly assigned [`ScopeId`].
    pub fn alloc_scope(&mut self, kind: ScopeKind, parent: Option<ScopeId>) -> ScopeId {
        self.alloc_scope_with_bindings(kind, parent, BTreeMap::new())
    }

    /// Allocates a new [`ScopeNode`] with pre-populated `bindings`.
    ///
    /// # Arguments
    /// * `kind` - [`ScopeKind`] of the new scope.
    /// * `parent` - Optional lexical parent [`ScopeId`].
    /// * `bindings` - Initial symbol-to-binding table for the scope.
    ///
    /// # Returns
    /// Newly assigned [`ScopeId`].
    fn alloc_scope_with_bindings(
        &mut self,
        kind: ScopeKind,
        parent: Option<ScopeId>,
        bindings: BTreeMap<SymbolId, BindingId>,
    ) -> ScopeId {
        let id = ScopeId::from_zero_index(self.scopes.len()).unwrap_or(ScopeId::MIN);
        self.scopes.push(ScopeNode {
            id,
            kind,
            parent,
            bindings,
            captured_upvalues: BTreeSet::new(),
            mutated_upvalues: BTreeSet::new(),
            purity: ScopePurity::ClosedWellBehaved,
        });
        id
    }

    /// Returns `owning_frame()` for `id` (defaulting to `id` if out of bounds).
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Owning frame [`ScopeId`].
    #[must_use]
    pub fn owning_frame_of(&self, id: ScopeId) -> ScopeId {
        self.scopes
            .get(id.zero_index())
            .map_or(id, ScopeNode::owning_frame)
    }

    /// Returns the [`ScopePurity`] of `id` (defaulting to `ClosedWellBehaved` if out of bounds).
    ///
    /// # Arguments
    /// * `id` - Target [`ScopeId`].
    ///
    /// # Returns
    /// Active [`ScopePurity`].
    #[must_use]
    pub fn purity_of(&self, id: ScopeId) -> ScopePurity {
        self.scopes
            .get(id.zero_index())
            .map_or(ScopePurity::ClosedWellBehaved, |s| s.purity)
    }

    /// Inserts or updates a local/frame binding in the owning frame of `target.0`.
    ///
    /// # Arguments
    /// * `target` - `(in_scope, name)` current [`ScopeId`] and symbol being bound.
    /// * `origin` - [`BindingOrigin`] if creating a new binding.
    /// * `category` - [`BindingCategory`] of the value being bound.
    /// * `ty` - Static [`RTypeLattice`] of the assigned value.
    /// * `lambda_scope` - Optional [`ScopeId`] if binding a literal closure.
    ///
    /// # Returns
    /// Created or updated [`BindingId`].
    pub fn bind_in_frame(
        &mut self,
        target: (ScopeId, SymbolId),
        origin: BindingOrigin,
        category: BindingCategory,
        ty: &RTypeLattice,
        lambda_scope: Option<ScopeId>,
    ) -> BindingId {
        let (in_scope, name) = target;
        let frame_id = self.owning_frame_of(in_scope);
        let existing = self
            .scopes
            .get(frame_id.zero_index())
            .and_then(|s| s.bindings.get(&name).copied());
        if let Some(b) = existing.and_then(|bid| self.bindings.get_mut(bid.zero_index())) {
            let id = b.id;
            b.category = b.category.join(category);
            b.ty = b.ty.join(ty);
            b.known_lambda_scope = if b.write_count == 0 || b.known_lambda_scope == lambda_scope {
                lambda_scope
            } else {
                None
            };
            b.write_count = b.write_count.saturating_add(1);
            return id;
        }

        let bid =
            self.push_binding_node((frame_id, name), origin, category, ty.clone(), lambda_scope);
        for s in &mut self.scopes {
            if s.id == frame_id {
                s.bindings.insert(name, bid);
            }
        }
        bid
    }

    /// Elevates `purity` on `scope` and its owning frame scope.
    ///
    /// # Arguments
    /// * `scope` - Target [`ScopeId`].
    /// * `purity` - Discovered [`ScopePurity`] requirement.
    pub fn elevate_purity(&mut self, scope: ScopeId, purity: ScopePurity) {
        let frame = self.owning_frame_of(scope);
        for s in &mut self.scopes {
            if s.id == scope || s.id == frame {
                s.purity = s.purity.join(purity);
            }
        }
    }

    /// Refines an existing parameter or local [`BindingNode`] with an explicit R 4.4-4.6 `declare()`
    /// static type/shape/`no_na` contract.
    ///
    /// # Arguments
    /// * `bid` - Target [`BindingId`] to refine.
    /// * `ty` - Declared [`RTypeLattice`] state.
    /// * `category` - Updated [`BindingCategory`] derived from `ty`.
    pub fn refine_binding_declaration(
        &mut self,
        bid: BindingId,
        ty: RTypeLattice,
        category: BindingCategory,
    ) {
        if let Some(b) = self.bindings.get_mut(bid.zero_index())
            && b.write_count == 0
        {
            b.ty = ty;
            b.category = category;
        }
    }

    /// Appends a fresh [`BindingNode`] to `self.bindings` and returns its [`BindingId`].
    ///
    /// # Arguments
    /// * `target` - `(frame_scope, name)` frame [`ScopeId`] and interned symbol name.
    /// * `origin` - [`BindingOrigin`] classification.
    /// * `category` - Initial [`BindingCategory`].
    /// * `ty` - Initial [`RTypeLattice`].
    /// * `known_lambda_scope` - Initial literal closure scope, if any.
    ///
    /// # Returns
    /// Newly created [`BindingId`].
    fn push_binding_node(
        &mut self,
        target: (ScopeId, SymbolId),
        origin: BindingOrigin,
        category: BindingCategory,
        ty: RTypeLattice,
        known_lambda_scope: Option<ScopeId>,
    ) -> BindingId {
        let (frame_scope, name) = target;
        let bid = BindingId::from_zero_index(self.bindings.len()).unwrap_or(BindingId::MIN);
        let write_count = u32::from(!matches!(
            origin,
            BindingOrigin::Parameter(_)
                | BindingOrigin::BaseBuiltin
                | BindingOrigin::ImportedSymbol { .. }
        ));
        self.bindings.push(BindingNode {
            id: bid,
            name,
            scope: frame_scope,
            origin,
            category,
            ty,
            known_lambda_scope,
            write_count,
            is_captured: false,
            is_mutated_by_super_assign: false,
        });
        bid
    }

    /// Resolves `sym` starting at `start_scope` under `mode` (`Variable` vs `Callable`),
    /// recording closure captures when crossing `Function` boundaries.
    ///
    /// # Arguments
    /// * `start_scope` - Lexical [`ScopeId`] where the symbol reference occurs.
    /// * `sym` - Interned [`SymbolId`] to resolve.
    /// * `mode` - [`SymbolLookup::Variable`] or [`SymbolLookup::Callable`].
    ///
    /// # Returns
    /// Detailed [`SymbolResolution`].
    pub fn resolve_symbol(
        &mut self,
        start_scope: ScopeId,
        sym: SymbolId,
        mode: SymbolLookup,
    ) -> SymbolResolution {
        let mut cursor = Some(start_scope);
        let mut crossed_functions: Vec<ScopeId> = Vec::new();
        let mut skipped_non_functions: Vec<BindingId> = Vec::new();
        let mut dynamic_candidate: Option<BindingId> = None;

        while let Some(s) = cursor.and_then(|sid| self.scopes.get(sid.zero_index())) {
            let sid = s.id;
            let kind = s.kind;
            let parent = s.parent;
            let found_bid = s.bindings.get(&sym).copied();

            if let Some((bid, cat)) = found_bid.and_then(|bid| {
                self.bindings
                    .get(bid.zero_index())
                    .map(|b| (bid, b.category))
            }) {
                match mode {
                    SymbolLookup::Variable => {
                        self.record_upvalue_capture(&crossed_functions, bid);
                        return SymbolResolution::Exact(bid);
                    }
                    SymbolLookup::Callable => match cat {
                        BindingCategory::NonCallableKnown => {
                            if dynamic_candidate.is_none() {
                                skipped_non_functions.push(bid);
                            }
                        }
                        BindingCategory::UnknownDynamic => {
                            self.record_upvalue_capture(&crossed_functions, bid);
                            if dynamic_candidate.is_none() {
                                dynamic_candidate = Some(bid);
                            }
                        }
                        BindingCategory::CallableKnown => {
                            self.record_upvalue_capture(&crossed_functions, bid);
                            return if let Some(dyn_cand) = dynamic_candidate {
                                SymbolResolution::DynamicCallableWithFallback {
                                    dynamic_candidate: dyn_cand,
                                    outer_callable: Some(bid),
                                    skipped_non_functions,
                                }
                            } else if skipped_non_functions.is_empty() {
                                SymbolResolution::Exact(bid)
                            } else {
                                SymbolResolution::CallableAfterSkipping {
                                    callable: bid,
                                    skipped_non_functions,
                                }
                            };
                        }
                    },
                }
            }

            if matches!(kind, ScopeKind::Function { .. }) {
                crossed_functions.push(sid);
            }
            cursor = parent;
        }

        dynamic_candidate.map_or(SymbolResolution::UnboundDynamic(sym), |dyn_cand| {
            SymbolResolution::DynamicCallableWithFallback {
                dynamic_candidate: dyn_cand,
                outer_callable: None,
                skipped_non_functions,
            }
        })
    }

    /// Resolves and updates a `<<-` or `->>` super-assignment target from `from_scope`.
    ///
    /// Searches enclosing lexical frames starting at the parent of `from_scope`'s owning frame,
    /// stopping at `GlobalEnv` (creating a new `.GlobalEnv` binding if absent in all enclosing
    /// lexical frames, matching R's exact `<<-` rule).
    ///
    /// # Arguments
    /// * `from_scope` - Scope where `<<-` or `->>` appears.
    /// * `name` - Target variable [`SymbolId`].
    /// * `category` - [`BindingCategory`] of the assigned RHS value.
    /// * `ty` - [`RTypeLattice`] of the assigned RHS value.
    ///
    /// # Returns
    /// [`SuperAssignTarget`] describing the mutated outer/global binding.
    pub fn resolve_super_assign(
        &mut self,
        from_scope: ScopeId,
        name: SymbolId,
        category: BindingCategory,
        ty: &RTypeLattice,
    ) -> SuperAssignTarget {
        let origin_frame = self.owning_frame_of(from_scope);
        let mut crossed_scopes = vec![from_scope];
        if origin_frame != from_scope {
            crossed_scopes.push(origin_frame);
        }

        let mut cursor = if origin_frame == self.global_scope {
            Some(self.global_scope)
        } else {
            self.scopes
                .get(origin_frame.zero_index())
                .and_then(|s| s.parent)
        };

        while let Some(s) = cursor.and_then(|sid| self.scopes.get(sid.zero_index())) {
            let sid = s.id;
            let kind = s.kind;
            let parent = s.parent;
            let existing_bid = s.bindings.get(&name).copied();

            if !matches!(
                kind,
                ScopeKind::BasePackage | ScopeKind::PackageImport { .. }
            ) {
                if let Some(bid) = existing_bid {
                    self.mark_super_mutation(&crossed_scopes, bid, category, ty);
                    return SuperAssignTarget {
                        binding: bid,
                        target_frame: sid,
                        created_in_global: false,
                    };
                }

                if matches!(kind, ScopeKind::Function { .. }) {
                    crossed_scopes.push(sid);
                }
            }
            cursor = parent;
        }

        let global_id = self.global_scope;
        let bid = self.push_binding_node(
            (global_id, name),
            BindingOrigin::GlobalVar,
            category,
            ty.clone(),
            None,
        );
        for s in &mut self.scopes {
            if s.id == global_id {
                s.bindings.insert(name, bid);
            }
        }
        self.mark_super_mutation(&crossed_scopes, bid, category, ty);
        SuperAssignTarget {
            binding: bid,
            target_frame: global_id,
            created_in_global: true,
        }
    }

    /// Marks `bid` as captured when accessed across one or more `Function` boundaries.
    ///
    /// # Arguments
    /// * `crossed_functions` - Enclosing `Function` scopes traversed before reaching `bid`.
    /// * `bid` - Resolved [`BindingId`].
    fn record_upvalue_capture(&mut self, crossed_functions: &[ScopeId], bid: BindingId) {
        if crossed_functions.is_empty() {
            return;
        }
        let mut should_capture = false;
        for b in &mut self.bindings {
            if b.id == bid
                && !matches!(
                    b.origin,
                    BindingOrigin::BaseBuiltin | BindingOrigin::ImportedSymbol { .. }
                )
            {
                b.is_captured = true;
                should_capture = true;
            }
        }
        if should_capture {
            for s in &mut self.scopes {
                if crossed_functions.contains(&s.id) {
                    s.captured_upvalues.insert(bid);
                }
            }
        }
    }

    /// Updates `bid` and intermediate scopes to reflect `<<-` / `->>` super-assignment mutation.
    ///
    /// # Arguments
    /// * `crossed_scopes` - Inner scopes traversed from the `<<-` site outward.
    /// * `bid` - Mutated [`BindingId`].
    /// * `category` - Assigned RHS [`BindingCategory`].
    /// * `ty` - Assigned RHS [`RTypeLattice`].
    fn mark_super_mutation(
        &mut self,
        crossed_scopes: &[ScopeId],
        bid: BindingId,
        category: BindingCategory,
        ty: &RTypeLattice,
    ) {
        for b in &mut self.bindings {
            if b.id == bid {
                b.is_captured = true;
                b.is_mutated_by_super_assign = true;
                b.category = b.category.join(category);
                b.ty = b.ty.join(ty);
                b.known_lambda_scope = None;
                b.write_count = b.write_count.saturating_add(1);
            }
        }
        for s in &mut self.scopes {
            if crossed_scopes.contains(&s.id) {
                s.mutated_upvalues.insert(bid);
                if matches!(s.kind, ScopeKind::Function { .. }) {
                    s.captured_upvalues.insert(bid);
                }
            }
        }
    }
}
