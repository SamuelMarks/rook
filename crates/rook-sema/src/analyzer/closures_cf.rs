// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Closure (`Lambda`), `{ ... }` block, `if`/`else` branch merging, and `for`-loop semantic walkers
//! (`rook-sema::analyzer::closures_cf`).

use super::SemaBuilder;
use super::demand::DemandWalker;
use crate::lattice::{CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeState};
use crate::purity::FrameEscapeClass;
use crate::scope::{BindingCategory, BindingOrigin, ScopeKind};
use crate::strictness::EffectSummary;
use rook_ast::ParamName;
use rook_core::{BindingId, ExprId, ParamId, ScopeId, StmtId};
use rook_error::RookResult;
use std::collections::BTreeMap;

impl SemaBuilder<'_, '_> {
    /// Analyzes a `Lambda` expression, creating its `ScopeKind::Function` frame, parameter demands,
    /// default expressions, and return type.
    ///
    /// # Arguments
    /// * `lambda_expr` - Originating [`ExprId`].
    /// * `params` - Formal parameter handles.
    /// * `body` - Body [`ExprId`].
    /// * `enclosing_scope` - Lexical parent [`ScopeId`].
    ///
    /// # Returns
    /// Newly created function [`ScopeId`].
    ///
    /// # Errors
    /// Propagates arena/interner lookup errors.
    pub(super) fn analyze_lambda(
        &mut self,
        lambda_expr: ExprId,
        params: &[ParamId],
        body: ExprId,
        enclosing_scope: ScopeId,
    ) -> RookResult<ScopeId> {
        let resolved_params = DemandWalker::compute(
            self.arena,
            self.interner,
            params,
            body,
            &mut self.param_demands,
        )?;

        let self_sym = self.pending_lambda_name.take();
        self.mark_frame_escape(enclosing_scope, FrameEscapeClass::CapturedByInnerClosure);

        let fn_scope = self.scopes.alloc_scope(
            ScopeKind::Function { expr: lambda_expr },
            Some(enclosing_scope),
        );
        self.function_params.insert(fn_scope, params.to_vec());
        self.function_bodies.insert(fn_scope, body);

        let saved_flow = core::mem::take(&mut self.flow_env);

        for (pid, pnode) in resolved_params {
            let sym = match pnode.name {
                ParamName::Named { sym, .. } => sym,
                ParamName::Ellipsis => {
                    self.mark_frame_escape(fn_scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                    self.interner.intern("...")?
                }
                ParamName::DotDotN(n) => {
                    self.mark_frame_escape(fn_scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                    self.interner.intern(&format!("..{n}"))?
                }
            };
            let param_ty = RTypeLattice {
                data_type: RDataType::AnySexp,
                shape: ShapeState::UnknownShape,
                na: NaState::MayContainNa,
                object: ObjectState::MayBeObject,
                cow: CowState::BorrowedReadOnly,
            };
            let bid = self.scopes.bind_in_frame(
                (fn_scope, sym),
                BindingOrigin::Parameter(pid),
                BindingCategory::UnknownDynamic,
                &param_ty,
                None,
            );
            self.flow_env.insert(bid, param_ty);
            if let Some(def_expr) = pnode.default {
                self.analyze_expr(def_expr, fn_scope)?;
            }
        }

        if let Some(sym) = self_sym {
            self.active_self_lambdas.push((fn_scope, sym));
        }
        let body_res = self.analyze_expr(body, fn_scope);
        if self_sym.is_some() {
            let _ = self.active_self_lambdas.pop();
        }
        let (ret_ty, _, _) = body_res?;
        self.function_return_types.insert(fn_scope, ret_ty);
        self.flow_env = saved_flow;
        Ok(fn_scope)
    }

    /// Analyzes a `{ ... }` compound block inside its own `ScopeKind::Block` scope.
    ///
    /// # Arguments
    /// * `block_expr` - Originating [`ExprId`].
    /// * `stmts` - Ordered statement handles inside `{ ... }`.
    /// * `enclosing_scope` - Lexical parent [`ScopeId`].
    ///
    /// # Returns
    /// `(last_stmt_type_or_null, combined_effect)`.
    ///
    /// # Errors
    /// Propagates subexpression errors.
    pub(super) fn analyze_block(
        &mut self,
        block_expr: ExprId,
        stmts: &[StmtId],
        enclosing_scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        let frame_scope = self.scopes.owning_frame_of(enclosing_scope);
        let block_scope = self.scopes.alloc_scope(
            ScopeKind::Block {
                expr: block_expr,
                frame_scope,
            },
            Some(enclosing_scope),
        );

        let mut last_ty = Self::null_invisible_type();
        let mut eff = EffectSummary::PureNoError;
        for &sid in stmts {
            let expr = self.arena.stmt(sid)?.expr;
            let (t, e, _) = self.analyze_expr(expr, block_scope)?;
            last_ty = t;
            eff = eff.join(e);
        }

        let block_purity = self.scopes.purity_of(block_scope);
        self.scopes.elevate_purity(enclosing_scope, block_purity);
        Ok((last_ty, eff))
    }

    /// Analyzes `if (cond) then_branch [else else_branch]` joining branch types and dataflow states.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ExprId`].
    /// * `then_branch` - Consequent [`ExprId`].
    /// * `else_branch` - Optional alternative [`ExprId`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(joined_type, combined_effect)`.
    ///
    /// # Errors
    /// Propagates subexpression errors.
    pub(super) fn analyze_if(
        &mut self,
        cond: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        let (_, cond_eff, _) = self.analyze_expr(cond, scope)?;
        let entry_env = self.flow_env.clone();

        let (then_ty, then_eff, _) = self.analyze_expr(then_branch, scope)?;
        let then_env = core::mem::replace(&mut self.flow_env, entry_env);

        let (else_ty, else_eff) = if let Some(eb) = else_branch {
            let (t, e, _) = self.analyze_expr(eb, scope)?;
            (t, e)
        } else {
            (Self::null_invisible_type(), EffectSummary::PureNoError)
        };

        self.merge_flow_env(&then_env);
        Ok((
            then_ty.join(&else_ty),
            cond_eff
                .join(then_eff)
                .join(else_eff)
                .join(EffectSummary::PureMayWarnOrError),
        ))
    }

    /// Joins `other` branch flow bindings into `self.flow_env`.
    ///
    /// # Arguments
    /// * `other` - Sibling control-flow branch map.
    pub(super) fn merge_flow_env(&mut self, other: &BTreeMap<BindingId, RTypeLattice>) {
        for (&bid, other_ty) in other {
            self.flow_env
                .entry(bid)
                .and_modify(|cur| *cur = cur.join(other_ty))
                .or_insert_with(RTypeLattice::top_any);
        }
    }

    /// Analyzes `for (var in iter) body`, binding `var` in the enclosing frame and creating `ScopeKind::ForLoop`.
    ///
    /// # Arguments
    /// * `for_expr` - Originating [`ExprId`].
    /// * `var` - Loop variable [`ParamName`].
    /// * `iter` - Sequence [`ExprId`].
    /// * `body` - Loop body [`ExprId`].
    /// * `enclosing_scope` - Lexical parent [`ScopeId`].
    ///
    /// # Returns
    /// Combined [`EffectSummary`].
    ///
    /// # Errors
    /// Propagates arena/interner lookup errors.
    pub(super) fn analyze_for(
        &mut self,
        for_expr: ExprId,
        var: ParamName,
        iter: ExprId,
        body: ExprId,
        enclosing_scope: ScopeId,
    ) -> RookResult<EffectSummary> {
        let (iter_ty, iter_eff, _) = self.analyze_expr(iter, enclosing_scope)?;
        let elem_ty = if iter_ty.object == ObjectState::GuaranteedUnclassed
            && matches!(
                iter_ty.data_type,
                RDataType::Logical
                    | RDataType::Int
                    | RDataType::Double
                    | RDataType::Complex
                    | RDataType::Character
                    | RDataType::Raw
            ) {
            RTypeLattice {
                data_type: iter_ty.data_type,
                shape: ShapeState::Scalar,
                na: iter_ty.na,
                object: ObjectState::GuaranteedUnclassed,
                cow: CowState::BorrowedReadOnly,
            }
        } else {
            RTypeLattice::top_any()
        };

        let sym = match var {
            ParamName::Named { sym, .. } => sym,
            ParamName::Ellipsis => {
                self.mark_frame_escape(
                    enclosing_scope,
                    FrameEscapeClass::EscapesViaNseOrEnvReflect,
                );
                self.interner.intern("...")?
            }
            ParamName::DotDotN(n) => {
                self.mark_frame_escape(
                    enclosing_scope,
                    FrameEscapeClass::EscapesViaNseOrEnvReflect,
                );
                self.interner.intern(&format!("..{n}"))?
            }
        };
        let frame_scope = self.scopes.owning_frame_of(enclosing_scope);
        let loop_bid = self.scopes.bind_in_frame(
            (frame_scope, sym),
            BindingOrigin::LoopVar,
            Self::category_of_type(&elem_ty),
            &elem_ty,
            None,
        );
        self.flow_env.insert(loop_bid, elem_ty);

        let loop_scope = self.scopes.alloc_scope(
            ScopeKind::ForLoop {
                expr: for_expr,
                frame_scope,
                loop_var: Some(loop_bid),
            },
            Some(enclosing_scope),
        );
        let (_, body_eff, _) = self.analyze_expr(body, loop_scope)?;
        let loop_purity = self.scopes.purity_of(loop_scope);
        self.scopes.elevate_purity(enclosing_scope, loop_purity);

        Ok(iter_eff.join(body_eff).join(EffectSummary::MutatesEnv))
    }
}
