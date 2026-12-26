// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Simple variable assignments (`<-`, `:=`, `<<-`, `=`, `->`, `->>`) and complex canonical
//! replacement (`f(g(x, i), j) <- rhs`) semantic analysis (`rook-sema::analyzer::assign_replacements`).

use super::SemaBuilder;
use super::calls_types::EvaluatedArg;
use crate::lattice::{
    CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeDims, ShapeState,
};
use crate::purity::FrameEscapeClass;
use crate::replacement::{ReplacementRequest, canonicalize_replacement};
use crate::scope::{BindingCategory, BindingOrigin, SymbolLookup, SymbolResolution};
use crate::strictness::EffectSummary;
use rook_ast::{ArgLabel, AssignOp, ExprKind};
use rook_core::{BindingId, DimExtent, ExprId, Rank, ScopeId, SymbolId};
use rook_error::RookResult;

/// Bundled handles for a bare-symbol assignment (`x <- rhs` or `x <<- rhs`).
#[derive(Clone, Copy)]
struct SimpleAssignCtx {
    /// Enclosing `ExprKind::Assign` [`ExprId`].
    assign_expr: ExprId,
    /// Assignment operator flavor.
    op: AssignOp,
    /// Target identifier [`ExprId`].
    target: ExprId,
    /// Value [`ExprId`].
    value: ExprId,
    /// Bound [`SymbolId`].
    sym: SymbolId,
    /// Optional function [`ScopeId`] if RHS was a literal closure.
    lambda_scope: Option<ScopeId>,
    /// Enclosing [`ScopeId`].
    scope: ScopeId,
}

impl SemaBuilder<'_, '_> {
    /// Analyzes simple and complex replacement assignments (`<-`, `:=`, `<<-`, `=`, `->`, `->>`).
    ///
    /// # Arguments
    /// * `assign_expr` - Enclosing assignment [`ExprId`].
    /// * `op` - [`AssignOp`] flavor.
    /// * `lhs` - Left syntactic operand [`ExprId`].
    /// * `rhs` - Right syntactic operand [`ExprId`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)` where the value of the assignment expression is `rhs`'s value.
    ///
    /// # Errors
    /// Propagates replacement canonicalization or scope lookup errors.
    pub(super) fn analyze_assign(
        &mut self,
        assign_expr: ExprId,
        op: AssignOp,
        lhs: ExprId,
        rhs: ExprId,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        let (target, value) = if op.is_rightward() {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };

        if op.is_super() {
            self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
        }

        let target_kind = self.arena.expr(target)?.kind.clone();
        if !op.is_super()
            && let ExprKind::Ident { sym, .. } | ExprKind::String(sym) = target_kind
            && matches!(self.arena.expr(value)?.kind, ExprKind::Lambda { .. })
        {
            self.pending_lambda_name = Some(sym);
        }

        let (val_ty, val_eff, lambda_scope) = self.analyze_expr(value, scope)?;
        self.pending_lambda_name = None;

        if let ExprKind::Ident { sym, .. } | ExprKind::String(sym) = target_kind {
            return Ok(self.analyze_simple_assign(
                SimpleAssignCtx {
                    assign_expr,
                    op,
                    target,
                    value,
                    sym,
                    lambda_scope,
                    scope,
                },
                val_ty,
                val_eff,
            ));
        }

        let is_subset_target = matches!(target_kind, ExprKind::Subset { .. });
        let (_, target_eff, _) = self.analyze_expr(target, scope)?;
        let mut canon = canonicalize_replacement(
            self.arena,
            ReplacementRequest {
                assign_expr,
                target,
                rhs_expr: value,
                is_super: op.is_super(),
                base_binding: BindingId::MIN,
            },
            &mut self.temps,
            self.interner,
        )?;
        let base_sym = canon.base_symbol;
        let base_bid = self.resolve_or_create_replacement_binding(op, base_sym, scope);

        let updated_container_ty =
            self.compute_subassign_container_type(base_bid, is_subset_target, &val_ty);
        self.flow_env.insert(base_bid, updated_container_ty.clone());
        let _ = self.scopes.binding_mut(base_bid).map(|b| {
            b.ty = b.ty.join(&updated_container_ty);
            b.write_count = b.write_count.saturating_add(1);
        });

        canon.base_binding = base_bid;
        self.assign_bindings.insert(assign_expr, base_bid);
        self.replacements.insert(assign_expr, canon);

        Ok((
            val_ty,
            val_eff
                .join(target_eff)
                .join(EffectSummary::MutatesEnv)
                .join(EffectSummary::PureMayWarnOrError),
        ))
    }

    /// Resolves or creates the base container [`BindingId`] mutated by a complex replacement LHS.
    ///
    /// # Arguments
    /// * `op` - Assignment operator flavor (`is_super()` uses `<<-` lexical walk).
    /// * `base_sym` - Root variable symbol extracted from the replacement target.
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// Mutated container [`BindingId`].
    fn resolve_or_create_replacement_binding(
        &mut self,
        op: AssignOp,
        base_sym: SymbolId,
        scope: ScopeId,
    ) -> BindingId {
        if op.is_super() {
            return self
                .scopes
                .resolve_super_assign(
                    scope,
                    base_sym,
                    BindingCategory::UnknownDynamic,
                    &RTypeLattice::top_any(),
                )
                .binding;
        }
        let existing = self
            .scopes
            .resolve_symbol(scope, base_sym, SymbolLookup::Variable);
        let frame = self.scopes.owning_frame_of(scope);
        match existing
            .primary_binding()
            .and_then(|bid| self.scopes.bindings().get(bid.zero_index()))
        {
            Some(b) if b.scope == frame => b.id,
            _ => {
                let origin = if frame == self.scopes.global_scope() {
                    BindingOrigin::GlobalVar
                } else {
                    BindingOrigin::LocalVar
                };
                self.scopes.bind_in_frame(
                    (scope, base_sym),
                    origin,
                    BindingCategory::UnknownDynamic,
                    &RTypeLattice::top_any(),
                    None,
                )
            }
        }
    }

    /// Analyzes a bare-symbol variable or super-assignment (`x <- rhs`, `x <<- rhs`).
    ///
    /// # Arguments
    /// * `ctx` - [`SimpleAssignCtx`] handles for the assignment.
    /// * `val_ty` - Evaluated RHS [`RTypeLattice`].
    /// * `val_eff` - Evaluated RHS [`EffectSummary`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    fn analyze_simple_assign(
        &mut self,
        ctx: SimpleAssignCtx,
        mut val_ty: RTypeLattice,
        val_eff: EffectSummary,
    ) -> (RTypeLattice, EffectSummary) {
        if self.ident_syms.contains_key(&ctx.value)
            && let Some(SymbolResolution::Exact(src_bid)) =
                self.symbol_resolutions.get(&ctx.value).cloned()
        {
            val_ty.cow = CowState::MaybeShared;
            if let Some(src_flow) = self.flow_env.get_mut(&src_bid) {
                src_flow.cow = CowState::MaybeShared;
            }
            let _ = self
                .scopes
                .binding_mut(src_bid)
                .map(|b| b.ty.cow = CowState::MaybeShared);
        }

        let cat = Self::category_of_type(&val_ty);
        let bid = if ctx.op.is_super() {
            let sup = self
                .scopes
                .resolve_super_assign(ctx.scope, ctx.sym, cat, &val_ty);
            val_ty.cow = CowState::MaybeShared;
            sup.binding
        } else {
            let frame = self.scopes.owning_frame_of(ctx.scope);
            let origin = if frame == self.scopes.global_scope() {
                BindingOrigin::GlobalVar
            } else {
                BindingOrigin::LocalVar
            };
            self.scopes
                .bind_in_frame((ctx.scope, ctx.sym), origin, cat, &val_ty, ctx.lambda_scope)
        };

        let is_cap = self
            .scopes
            .bindings()
            .get(bid.zero_index())
            .is_some_and(|b| b.is_captured);
        let store_ty = if is_cap {
            val_ty.with_cow(CowState::MaybeShared)
        } else {
            val_ty.clone()
        };
        self.flow_env.insert(bid, store_ty);
        self.assign_bindings.insert(ctx.assign_expr, bid);
        self.expr_scopes.insert(ctx.target, ctx.scope);
        self.expr_types.insert(ctx.target, val_ty.clone());
        self.expr_effects
            .insert(ctx.target, EffectSummary::PureNoError);
        (val_ty, val_eff.join(EffectSummary::MutatesEnv))
    }

    /// Computes the updated container [`RTypeLattice`] after `x[...] <- rhs`, preserving `UniqueOwned`
    /// when `x` was uniquely owned and uncaptured!
    ///
    /// # Arguments
    /// * `base_bid` - Target container [`BindingId`].
    /// * `is_subset_target` - `true` when the outermost target layer is `[...]` or `[[...]]`.
    /// * `rhs_ty` - Assigned element/slice [`RTypeLattice`].
    ///
    /// # Returns
    /// Updated container [`RTypeLattice`].
    #[must_use]
    fn compute_subassign_container_type(
        &self,
        base_bid: BindingId,
        is_subset_target: bool,
        rhs_ty: &RTypeLattice,
    ) -> RTypeLattice {
        let Some(prev) = self
            .scopes
            .bindings()
            .get(base_bid.zero_index())
            .filter(|b| is_subset_target && !b.is_captured)
            .map(|b| self.flow_env.get(&base_bid).unwrap_or(&b.ty))
            .filter(|prev| {
                prev.object == ObjectState::GuaranteedUnclassed
                    && rhs_ty.object == ObjectState::GuaranteedUnclassed
            })
        else {
            return RTypeLattice::top_any();
        };
        let promoted_dt = prev.data_type.promote_concat(rhs_ty.data_type);
        RTypeLattice {
            data_type: promoted_dt,
            shape: prev.shape.clone(),
            na: prev.na.join(rhs_ty.na),
            object: ObjectState::GuaranteedUnclassed,
            cow: CowState::UniqueOwned,
        }
    }

    /// Maps an [`RTypeLattice`] to its static [`BindingCategory`] for R's callable-skipping lookup rule.
    ///
    /// # Arguments
    /// * `ty` - Assigned [`RTypeLattice`].
    ///
    /// # Returns
    /// [`BindingCategory::CallableKnown`], [`BindingCategory::NonCallableKnown`], or [`BindingCategory::UnknownDynamic`].
    #[must_use]
    pub(super) const fn category_of_type(ty: &RTypeLattice) -> BindingCategory {
        match ty.data_type {
            RDataType::Closure => BindingCategory::CallableKnown,
            RDataType::Null
            | RDataType::Logical
            | RDataType::Int
            | RDataType::Double
            | RDataType::Complex
            | RDataType::Character
            | RDataType::Raw
            | RDataType::List => BindingCategory::NonCallableKnown,
            RDataType::Bottom | RDataType::AnySexp => BindingCategory::UnknownDynamic,
        }
    }

    /// Infers `KnownDims([nrow, ncol])` or `DynamicRank(MATRIX)` for unshadowed `matrix(data, nrow, ncol)`.
    ///
    /// # Arguments
    /// * `items` - Analyzed [`EvaluatedArg`] entries.
    ///
    /// # Returns
    /// Inferred matrix [`RTypeLattice`].
    ///
    /// # Errors
    /// Propagates interner lookup errors.
    pub(super) fn infer_matrix_return(&self, items: &[EvaluatedArg]) -> RookResult<RTypeLattice> {
        let dt = items
            .first()
            .and_then(|a| a.ty.as_ref())
            .map_or(RDataType::Logical, |t| t.data_type);

        let nrow = self.extract_positive_int_arg(items, 1, "nrow")?;
        let ncol = self.extract_positive_int_arg(items, 2, "ncol")?;

        let shape = if let (Some(r), Some(c)) = (nrow, ncol) {
            ShapeState::KnownDims(ShapeDims::Rank2([DimExtent::new(r), DimExtent::new(c)]))
        } else {
            ShapeState::DynamicRank(Rank::MATRIX)
        };

        Ok(RTypeLattice {
            data_type: dt,
            shape,
            na: NaState::MayContainNa,
            object: ObjectState::GuaranteedUnclassed,
            cow: CowState::UniqueOwned,
        })
    }

    /// Extracts a non-negative integer constant from positional slot `pos` or named label `label_name`.
    ///
    /// # Arguments
    /// * `items` - Analyzed [`EvaluatedArg`] entries.
    /// * `pos` - Zero-based positional argument index.
    /// * `label_name` - Parameter name (`"nrow"` or `"ncol"`).
    ///
    /// # Returns
    /// `Ok(Some(u64))` when statically constant, otherwise `Ok(None)`.
    ///
    /// # Errors
    /// Propagates interner lookup errors.
    fn extract_positive_int_arg(
        &self,
        items: &[EvaluatedArg],
        pos: usize,
        label_name: &str,
    ) -> RookResult<Option<u64>> {
        for (idx, item) in items.iter().enumerate() {
            let matched = match item.label {
                Some(ArgLabel::Ident { sym, .. } | ArgLabel::String(sym)) => {
                    self.interner.resolve(sym)? == label_name
                }
                Some(ArgLabel::Null | ArgLabel::Ellipsis | ArgLabel::DotDotN(_)) => false,
                None => idx == pos,
            };
            if matched && let Some(u) = item.non_neg_int {
                return Ok(Some(u));
            }
        }
        Ok(None)
    }
}
