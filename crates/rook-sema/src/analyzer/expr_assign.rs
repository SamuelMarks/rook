// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Core expression walker, standard-version gating, binary lattice rules, and replacement
//! canonicalization (`rook-sema::analyzer::expr_assign`).

use super::SemaBuilder;
use crate::lattice::{CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeState};
use crate::purity::{
    FrameEscapeClass, GuardedPrimitive, PrimitiveGuardStatus, base_symbol_required_version,
};
use crate::scope::{SymbolLookup, SymbolResolution};
use crate::strictness::EffectSummary;
use rook_ast::{BinaryOp, ExprKind, MemberField, UnaryOp};
use rook_core::{ArgId, DimExtent, ExprId, RLogical, Rank, ScopeId, Span, SymbolId};
use rook_error::{RookError, RookResult};

impl SemaBuilder<'_, '_> {
    /// Analyzes `expr` within `scope`, recording its scope, type, and effect in arena tables.
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    /// * `scope` - Enclosing lexical [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary, Option<ScopeId>)` where the third element is `Some(fn_scope)`
    /// when `expr` is a literal closure.
    ///
    /// # Errors
    /// Propagates semantic or arena lookup errors.
    pub(super) fn analyze_expr(
        &mut self,
        expr: ExprId,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary, Option<ScopeId>)> {
        let node = self.arena.expr(expr)?.clone();
        let (ty, effect, fn_scope) = match node.kind {
            ExprKind::Null => (
                Self::null_invisible_type(),
                EffectSummary::PureNoError,
                None,
            ),
            ExprKind::Logical(v) => Self::const_outcome(RDataType::Logical, v == RLogical::Na),
            ExprKind::Integer(v) => {
                if let Some(fin) = v.to_finite_i32() {
                    self.const_ints.insert(expr, fin);
                }
                Self::const_outcome(RDataType::Int, v.is_na())
            }
            ExprKind::Double(v) => Self::const_outcome(RDataType::Double, v.to_f64().is_nan()),
            ExprKind::ComplexImag(v) => {
                Self::const_outcome(RDataType::Complex, v.to_f64().is_nan())
            }
            ExprKind::NaComplex => Self::const_outcome(RDataType::Complex, true),
            ExprKind::NaCharacter => Self::const_outcome(RDataType::Character, true),
            ExprKind::String(_) => Self::const_outcome(RDataType::Character, false),
            ExprKind::Ident { sym, .. } => {
                self.ident_syms.insert(expr, sym);
                self.analyze_ident_read(expr, sym, node.span, scope)?
            }
            ExprKind::Ellipsis => self.analyze_dots_read(expr, "...", scope)?,
            ExprKind::DotDotN(n) => self.analyze_dots_read(expr, &format!("..{n}"), scope)?,
            ExprKind::Placeholder => self.analyze_placeholder(),
            ExprKind::Unary { op, operand } => {
                let (t, e) = self.analyze_unary(op, operand, scope)?;
                (t, e, None)
            }
            ExprKind::Binary { op, lhs, rhs } => {
                let (t, e) = self.analyze_binary(op, lhs, rhs, node.span, scope)?;
                (t, e, None)
            }
            ExprKind::Pipe { lhs, rhs } => self.analyze_pipe(lhs, rhs, scope)?,
            ExprKind::Assign { op, lhs, rhs } => {
                let (t, e) = self.analyze_assign(expr, op, lhs, rhs, scope)?;
                (t, e, None)
            }
            ExprKind::Namespace { pkg, member, .. } => {
                self.check_namespace_base_version(pkg, member, node.span)?;
                (RTypeLattice::top_any(), EffectSummary::ReadsEnv, None)
            }
            ExprKind::Member { base, .. } => self.analyze_member(base, scope)?,
            ExprKind::Subset {
                base,
                kind: _,
                args,
            } => {
                let (t, e) = self.analyze_subset_expr(base, &args, scope)?;
                (t, e, None)
            }
            ExprKind::Call { callee, args } => {
                let (t, e) = self.analyze_call(callee, &args, scope)?;
                (t, e, None)
            }
            ExprKind::Lambda { params, body, .. } => {
                let fn_sid = self.analyze_lambda(expr, &params, body, scope)?;
                Self::closure_outcome(fn_sid)
            }
            ExprKind::Block { stmts } => {
                let (t, e) = self.analyze_block(expr, &stmts, scope)?;
                (t, e, None)
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let (t, e) = self.analyze_if(cond, then_branch, else_branch, scope)?;
                (t, e, None)
            }
            ExprKind::While { cond, body } => {
                let (_, ce, _) = self.analyze_expr(cond, scope)?;
                let (_, be, _) = self.analyze_expr(body, scope)?;
                (Self::null_invisible_type(), ce.join(be), None)
            }
            ExprKind::Repeat { body } => {
                let (_, be, _) = self.analyze_expr(body, scope)?;
                (Self::null_invisible_type(), be, None)
            }
            ExprKind::For { var, iter, body } => {
                let e = self.analyze_for(expr, var, iter, body, scope)?;
                (Self::null_invisible_type(), e, None)
            }
            ExprKind::Break | ExprKind::Next => (
                RTypeLattice::bottom(),
                EffectSummary::ArbitrarySideEffect,
                None,
            ),
        };

        self.expr_types.insert(expr, ty.clone());
        self.expr_effects.insert(expr, effect);
        self.expr_scopes.insert(expr, scope);
        Ok((ty, effect, fn_scope))
    }

    /// Resolves the active `_` pipe placeholder type and effect from `self.pipe_stack`.
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary, None)` for the innermost active pipe LHS.
    #[must_use]
    fn analyze_placeholder(&self) -> (RTypeLattice, EffectSummary, Option<ScopeId>) {
        let (pty, peff) = self
            .pipe_stack
            .last()
            .cloned()
            .unwrap_or((RTypeLattice::top_any(), EffectSummary::ReadsEnv));
        (pty, peff, None)
    }

    /// Analyzes a `$` or `@` member extraction expression.
    ///
    /// # Arguments
    /// * `base` - Receiver [`ExprId`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice::top_any(), combined_effect, None)`.
    ///
    /// # Errors
    /// Propagates receiver analysis errors.
    fn analyze_member(
        &mut self,
        base: ExprId,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary, Option<ScopeId>)> {
        let (_, base_eff, _) = self.analyze_expr(base, scope)?;
        Ok((
            RTypeLattice::top_any(),
            base_eff.join(EffectSummary::PureMayWarnOrError),
            None,
        ))
    }

    /// Builds the `(RTypeLattice, EffectSummary::PureNoError, None)` tuple for a scalar literal.
    ///
    /// # Arguments
    /// * `dt` - Concrete scalar [`RDataType`].
    /// * `is_na` - `true` when the constant is missing (`NA` / `NaN`).
    ///
    /// # Returns
    /// Literal outcome tuple.
    #[must_use]
    const fn const_outcome(
        dt: RDataType,
        is_na: bool,
    ) -> (RTypeLattice, EffectSummary, Option<ScopeId>) {
        let na = if is_na {
            NaState::AlwaysNa
        } else {
            NaState::GuaranteedNoNa
        };
        (
            RTypeLattice::scalar_const(dt, na),
            EffectSummary::PureNoError,
            None,
        )
    }

    /// Builds the `(RTypeLattice, EffectSummary::PureNoError, Some(fn_sid))` tuple for a literal closure.
    ///
    /// # Arguments
    /// * `fn_sid` - Allocated function [`ScopeId`].
    ///
    /// # Returns
    /// Closure outcome tuple.
    #[must_use]
    const fn closure_outcome(fn_sid: ScopeId) -> (RTypeLattice, EffectSummary, Option<ScopeId>) {
        (
            RTypeLattice {
                data_type: RDataType::Closure,
                shape: ShapeState::Scalar,
                na: NaState::GuaranteedNoNa,
                object: ObjectState::GuaranteedUnclassed,
                cow: CowState::UniqueOwned,
            },
            EffectSummary::PureNoError,
            Some(fn_sid),
        )
    }

    /// Resolves `...` or `..N` reads in `scope`.
    ///
    /// # Arguments
    /// * `expr` - Dots [`ExprId`].
    /// * `dots_name` - `"..."` or `"..N"`.
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice::top_any(), EffectSummary::ReadsEnv, None)`.
    ///
    /// # Errors
    /// Propagates interner or scope errors.
    fn analyze_dots_read(
        &mut self,
        expr: ExprId,
        dots_name: &str,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary, Option<ScopeId>)> {
        self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
        let sym = self.interner.intern(dots_name)?;
        let res = self
            .scopes
            .resolve_symbol(scope, sym, SymbolLookup::Variable);
        self.symbol_resolutions.insert(expr, res);
        Ok((RTypeLattice::top_any(), EffectSummary::ReadsEnv, None))
    }

    /// Validates that a `base` builtin symbol `name` is available under `self.lang_version`.
    ///
    /// # Arguments
    /// * `name` - `base` package symbol name.
    /// * `span` - Source [`Span`] of the reference or call.
    ///
    /// # Returns
    /// `Ok(())` when `self.lang_version` supports `name`.
    ///
    /// # Errors
    /// Returns [`RookError::FeatureRequiresNewerRVersion`] (`E1005`) if `name` was introduced after `self.lang_version`.
    pub(super) fn check_base_symbol_version(&self, name: &str, span: Span) -> RookResult<()> {
        if let Some((feature, required)) = base_symbol_required_version(name)
            && !self.lang_version.supports(required)
        {
            return Err(RookError::FeatureRequiresNewerRVersion {
                feature,
                required,
                selected: self.lang_version,
                span,
            });
        }
        Ok(())
    }

    /// Validates `base::member` / `base:::member` references against `self.lang_version`.
    ///
    /// # Arguments
    /// * `pkg` - Package [`MemberField`].
    /// * `member` - Exported or internal [`MemberField`].
    /// * `span` - Expression [`Span`].
    ///
    /// # Returns
    /// `Ok(())` when `pkg != "base"` or `self.lang_version` supports `member`.
    ///
    /// # Errors
    /// Returns [`RookError::FeatureRequiresNewerRVersion`] (`E1005`) on gated `base` members.
    fn check_namespace_base_version(
        &self,
        pkg: MemberField,
        member: MemberField,
        span: Span,
    ) -> RookResult<()> {
        if let (
            MemberField::Ident { sym: pkg_sym, .. } | MemberField::String(pkg_sym),
            MemberField::Ident { sym: mem_sym, .. } | MemberField::String(mem_sym),
        ) = (pkg, member)
            && self.interner.resolve(pkg_sym).unwrap_or("") == "base"
        {
            let mname = self.interner.resolve(mem_sym).unwrap_or("");
            self.check_base_symbol_version(mname, span)?;
        }
        Ok(())
    }

    /// Evaluates `lhs |> rhs` with `lhs` pushed onto `pipe_stack` for `_` placeholder typing.
    ///
    /// # Arguments
    /// * `lhs` - Piped input [`ExprId`].
    /// * `rhs` - Call [`ExprId`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(rhs_ty, joined_effect, None)`.
    ///
    /// # Errors
    /// Propagates subexpression errors.
    fn analyze_pipe(
        &mut self,
        lhs: ExprId,
        rhs: ExprId,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary, Option<ScopeId>)> {
        let (lhs_ty, lhs_eff, _) = self.analyze_expr(lhs, scope)?;
        self.pipe_stack.push((lhs_ty, lhs_eff));
        let (rhs_ty, rhs_eff, _) = self.analyze_expr(rhs, scope)?;
        self.pipe_stack.pop();
        Ok((rhs_ty, lhs_eff.join(rhs_eff), None))
    }

    /// Analyzes `[...]` / `[[...]]` subsetting expressions.
    ///
    /// # Arguments
    /// * `base` - Receiver [`ExprId`].
    /// * `args` - Subscript [`ArgId`]s.
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    ///
    /// # Errors
    /// Propagates subexpression errors.
    fn analyze_subset_expr(
        &mut self,
        base: ExprId,
        args: &[ArgId],
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        let (base_ty, mut eff, _) = self.analyze_expr(base, scope)?;
        for &aid in args {
            if let Some(v) = self.arena.arg(aid)?.value {
                let (_, ae, _) = self.analyze_expr(v, scope)?;
                eff = eff.join(ae);
            }
        }
        let out_ty = if base_ty.object == ObjectState::GuaranteedUnclassed {
            RTypeLattice {
                data_type: base_ty.data_type,
                shape: ShapeState::UnknownShape,
                na: NaState::MayContainNa,
                object: ObjectState::GuaranteedUnclassed,
                cow: CowState::UniqueOwned,
            }
        } else {
            RTypeLattice::top_any()
        };
        Ok((out_ty, eff.join(EffectSummary::PureMayWarnOrError)))
    }

    /// Returns the `NULL` lattice value produced by `while`, `repeat`, `for`, and untaken `if`.
    ///
    /// # Returns
    /// Unclassed `NULL` [`RTypeLattice`].
    #[must_use]
    pub(super) const fn null_invisible_type() -> RTypeLattice {
        RTypeLattice {
            data_type: RDataType::Null,
            shape: ShapeState::KnownLen(DimExtent::ZERO),
            na: NaState::GuaranteedNoNa,
            object: ObjectState::GuaranteedUnclassed,
            cow: CowState::BorrowedReadOnly,
        }
    }

    /// Resolves a value-position symbol read and looks up its active dataflow lattice state.
    ///
    /// # Arguments
    /// * `expr` - Identifier [`ExprId`].
    /// * `sym` - Referenced [`SymbolId`].
    /// * `span` - Source [`Span`] of the identifier read.
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary::ReadsEnv, Option<ScopeId>)`.
    ///
    /// # Errors
    /// Returns [`RookError::FeatureRequiresNewerRVersion`] if `sym` resolves to a newer `base` builtin.
    fn analyze_ident_read(
        &mut self,
        expr: ExprId,
        sym: SymbolId,
        span: Span,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary, Option<ScopeId>)> {
        let res = self
            .scopes
            .resolve_symbol(scope, sym, SymbolLookup::Variable);
        if let SymbolResolution::Exact(bid) = &res
            && let Some(bname) = self.scopes.builtin_name_of(*bid, self.interner)
        {
            self.check_base_symbol_version(bname, span)?;
        }
        let (ty, fn_scope) = match res
            .primary_binding()
            .and_then(|bid| self.scopes.bindings().get(bid.zero_index()))
        {
            Some(b) => {
                let mut current = self
                    .flow_env
                    .get(&b.id)
                    .cloned()
                    .unwrap_or_else(|| b.ty.clone());
                if b.is_captured {
                    current.cow = CowState::MaybeShared;
                }
                (current, b.known_lambda_scope)
            }
            None => (RTypeLattice::top_any(), None),
        };
        self.symbol_resolutions.insert(expr, res);
        Ok((ty, EffectSummary::ReadsEnv, fn_scope))
    }

    /// Analyzes a prefix unary expression (`+x`, `-x`, `!x`, `~x`, `?x`).
    ///
    /// # Arguments
    /// * `op` - [`UnaryOp`] variant.
    /// * `operand` - Operand [`ExprId`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    ///
    /// # Errors
    /// Propagates subexpression errors.
    fn analyze_unary(
        &mut self,
        op: UnaryOp,
        operand: ExprId,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        let (op_ty, op_eff, _) = self.analyze_expr(operand, scope)?;
        match op {
            UnaryOp::Plus | UnaryOp::Minus => {
                let prim = if op == UnaryOp::Plus {
                    GuardedPrimitive::Add
                } else {
                    GuardedPrimitive::Sub
                };
                let guard = self.scopes.guard_status(scope, prim, self.interner);
                if guard == PrimitiveGuardStatus::ProvenUnshadowed
                    && op_ty.object == ObjectState::GuaranteedUnclassed
                {
                    let dt = RDataType::Int.promote_arithmetic(op_ty.data_type);
                    Ok((
                        RTypeLattice {
                            data_type: dt,
                            shape: op_ty.shape,
                            na: op_ty.na,
                            object: ObjectState::GuaranteedUnclassed,
                            cow: CowState::UniqueOwned,
                        },
                        op_eff.join(EffectSummary::PureMayWarnOrError),
                    ))
                } else {
                    Ok((
                        RTypeLattice::top_any(),
                        op_eff.join(EffectSummary::ArbitrarySideEffect),
                    ))
                }
            }
            UnaryOp::Not => {
                if op_ty.object == ObjectState::GuaranteedUnclassed {
                    Ok((
                        RTypeLattice {
                            data_type: RDataType::Logical,
                            shape: op_ty.shape,
                            na: op_ty.na,
                            object: ObjectState::GuaranteedUnclassed,
                            cow: CowState::UniqueOwned,
                        },
                        op_eff.join(EffectSummary::PureMayWarnOrError),
                    ))
                } else {
                    Ok((
                        RTypeLattice::top_any(),
                        op_eff.join(EffectSummary::ArbitrarySideEffect),
                    ))
                }
            }
            UnaryOp::Formula => {
                self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                Ok((
                    RTypeLattice {
                        data_type: RDataType::AnySexp,
                        shape: ShapeState::UnknownShape,
                        na: NaState::GuaranteedNoNa,
                        object: ObjectState::KnownClass(self.formula_sym),
                        cow: CowState::UniqueOwned,
                    },
                    EffectSummary::ReadsEnv,
                ))
            }
            UnaryOp::Help => Ok((RTypeLattice::top_any(), EffectSummary::ArbitrarySideEffect)),
        }
    }

    /// Analyzes a binary infix expression across all 18 R precedence tiers.
    ///
    /// # Arguments
    /// * `op` - [`BinaryOp`] variant.
    /// * `lhs` - Left operand [`ExprId`].
    /// * `rhs` - Right operand [`ExprId`].
    /// * `span` - Binary expression [`Span`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    ///
    /// # Errors
    /// Propagates subexpression or standard-version errors.
    fn analyze_binary(
        &mut self,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        span: Span,
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        if matches!(op, BinaryOp::LogicAnd | BinaryOp::LogicOr) {
            let (_, le, _) = self.analyze_expr(lhs, scope)?;
            let saved = self.flow_env.clone();
            let (_, re, _) = self.analyze_expr(rhs, scope)?;
            self.merge_flow_env(&saved);
            return Ok((
                RTypeLattice {
                    data_type: RDataType::Logical,
                    shape: ShapeState::Scalar,
                    na: NaState::MayContainNa,
                    object: ObjectState::GuaranteedUnclassed,
                    cow: CowState::BorrowedReadOnly,
                },
                le.join(re).join(EffectSummary::PureMayWarnOrError),
            ));
        }

        if let BinaryOp::Special(sym) = op {
            let res = self
                .scopes
                .resolve_symbol(scope, sym, SymbolLookup::Callable);
            if let SymbolResolution::Exact(bid)
            | SymbolResolution::CallableAfterSkipping { callable: bid, .. } = res
                && let Some(bname) = self.scopes.builtin_name_of(bid, self.interner)
            {
                self.check_base_symbol_version(bname, span)?;
            }
        }

        let is_null_coal = matches!(
            op,
            BinaryOp::Special(sym)
                if matches!(self.interner.resolve(sym).unwrap_or(""), "%||%" | "%|%")
                    && self.scopes.guard_status_for_symbol(scope, sym)
                        == PrimitiveGuardStatus::ProvenUnshadowed
        );
        let (lt, le, _) = self.analyze_expr(lhs, scope)?;
        let saved_flow = is_null_coal.then(|| self.flow_env.clone());
        let (rt, re, _) = self.analyze_expr(rhs, scope)?;
        if let Some(saved) = saved_flow {
            self.merge_flow_env(&saved);
            let out_ty = if lt.data_type == RDataType::Null {
                rt
            } else if !matches!(lt.data_type, RDataType::AnySexp | RDataType::Bottom) {
                lt
            } else {
                lt.join(&rt)
            };
            return Ok((out_ty, le.join(re)));
        }
        let eff = le.join(re);

        Ok(match op {
            BinaryOp::Seq => self.analyze_seq_op((lhs, rhs), (&lt, &rt), eff, scope),
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Pow => {
                self.analyze_numeric_binary(op, &lt, &rt, eff, scope)
            }
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::EqEq
            | BinaryOp::Ne
            | BinaryOp::BitAnd
            | BinaryOp::BitOr => Self::analyze_cmp_or_bit_logic(op, &lt, &rt, eff),
            BinaryOp::Formula => {
                self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                (
                    RTypeLattice {
                        data_type: RDataType::AnySexp,
                        shape: ShapeState::UnknownShape,
                        na: NaState::GuaranteedNoNa,
                        object: ObjectState::KnownClass(self.formula_sym),
                        cow: CowState::UniqueOwned,
                    },
                    EffectSummary::ReadsEnv,
                )
            }
            BinaryOp::Special(_) | BinaryOp::Help | BinaryOp::LogicAnd | BinaryOp::LogicOr => (
                RTypeLattice::top_any(),
                eff.join(EffectSummary::ArbitrarySideEffect),
            ),
        })
    }

    /// Infers logical result types for comparison (`<`, `<=`, `>`, `>=`, `==`, `!=`) and `&` / `|` operators.
    ///
    /// # Arguments
    /// * `op` - Relational or elementwise logical [`BinaryOp`].
    /// * `lt` - Left operand [`RTypeLattice`].
    /// * `rt` - Right operand [`RTypeLattice`].
    /// * `eff` - Combined operand [`EffectSummary`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    #[must_use]
    fn analyze_cmp_or_bit_logic(
        op: BinaryOp,
        lt: &RTypeLattice,
        rt: &RTypeLattice,
        eff: EffectSummary,
    ) -> (RTypeLattice, EffectSummary) {
        if lt.object == ObjectState::GuaranteedUnclassed
            && rt.object == ObjectState::GuaranteedUnclassed
        {
            let na = if matches!(op, BinaryOp::BitAnd | BinaryOp::BitOr)
                && lt.data_type == RDataType::Logical
                && rt.data_type == RDataType::Logical
                && lt.na == NaState::GuaranteedNoNa
                && rt.na == NaState::GuaranteedNoNa
            {
                NaState::GuaranteedNoNa
            } else {
                NaState::MayContainNa
            };
            (
                RTypeLattice {
                    data_type: RDataType::Logical,
                    shape: lt.shape.recycle_binary(&rt.shape),
                    na,
                    object: ObjectState::GuaranteedUnclassed,
                    cow: CowState::UniqueOwned,
                },
                eff.join(EffectSummary::PureMayWarnOrError),
            )
        } else {
            (
                RTypeLattice::top_any(),
                eff.join(EffectSummary::ArbitrarySideEffect),
            )
        }
    }

    /// Analyzes binary arithmetic (`+`, `-`, `*`, `/`, `^`) under primitive shadowing guards.
    ///
    /// # Arguments
    /// * `op` - Arithmetic [`BinaryOp`].
    /// * `lt` - Left operand [`RTypeLattice`].
    /// * `rt` - Right operand [`RTypeLattice`].
    /// * `eff` - Joined operand [`EffectSummary`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    #[must_use]
    fn analyze_numeric_binary(
        &self,
        op: BinaryOp,
        lt: &RTypeLattice,
        rt: &RTypeLattice,
        eff: EffectSummary,
        scope: ScopeId,
    ) -> (RTypeLattice, EffectSummary) {
        let guarded = match op {
            BinaryOp::Add => Some(GuardedPrimitive::Add),
            BinaryOp::Sub => Some(GuardedPrimitive::Sub),
            BinaryOp::Mul => Some(GuardedPrimitive::Mul),
            BinaryOp::Div => Some(GuardedPrimitive::Div),
            BinaryOp::Pow
            | BinaryOp::Seq
            | BinaryOp::Special(_)
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::EqEq
            | BinaryOp::Ne
            | BinaryOp::BitAnd
            | BinaryOp::LogicAnd
            | BinaryOp::BitOr
            | BinaryOp::LogicOr
            | BinaryOp::Formula
            | BinaryOp::Help => None,
        };
        let unshadowed = guarded.is_none_or(|p| {
            self.scopes.guard_status(scope, p, self.interner)
                == PrimitiveGuardStatus::ProvenUnshadowed
        });
        if unshadowed
            && lt.object == ObjectState::GuaranteedUnclassed
            && rt.object == ObjectState::GuaranteedUnclassed
        {
            let base_dt = lt.data_type.promote_arithmetic(rt.data_type);
            let dt = if matches!(op, BinaryOp::Div | BinaryOp::Pow) && base_dt == RDataType::Int {
                RDataType::Double
            } else {
                base_dt
            };
            let na = if lt.na == NaState::AlwaysNa || rt.na == NaState::AlwaysNa {
                NaState::AlwaysNa
            } else {
                NaState::MayContainNa
            };
            (
                RTypeLattice {
                    data_type: dt,
                    shape: lt.shape.recycle_binary(&rt.shape),
                    na,
                    object: ObjectState::GuaranteedUnclassed,
                    cow: CowState::UniqueOwned,
                },
                eff.join(EffectSummary::PureMayWarnOrError),
            )
        } else {
            (
                RTypeLattice::top_any(),
                eff.join(EffectSummary::ArbitrarySideEffect),
            )
        }
    }

    /// Analyzes the `:` compact sequence operator (`1L:10L` -> `Int[KnownLen(10), GuaranteedNoNa, UniqueOwned]`).
    ///
    /// # Arguments
    /// * `endpoints` - `(lhs, rhs)` start and end endpoint [`ExprId`]s.
    /// * `types` - `(lt, rt)` start and end endpoint [`RTypeLattice`]s.
    /// * `eff` - Combined operand [`EffectSummary`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    #[must_use]
    fn analyze_seq_op(
        &self,
        endpoints: (ExprId, ExprId),
        types: (&RTypeLattice, &RTypeLattice),
        eff: EffectSummary,
        scope: ScopeId,
    ) -> (RTypeLattice, EffectSummary) {
        let (lhs, rhs) = endpoints;
        let (lt, rt) = types;
        let guard = self
            .scopes
            .guard_status(scope, GuardedPrimitive::Seq, self.interner);
        if guard != PrimitiveGuardStatus::ProvenUnshadowed
            || lt.object != ObjectState::GuaranteedUnclassed
            || rt.object != ObjectState::GuaranteedUnclassed
        {
            return (
                RTypeLattice::top_any(),
                eff.join(EffectSummary::ArbitrarySideEffect),
            );
        }

        if let (Some(&ia), Some(&ib)) = (self.const_ints.get(&lhs), self.const_ints.get(&rhs)) {
            let diff = i64::from(ia).abs_diff(i64::from(ib));
            let len = DimExtent::new(diff.saturating_add(1));
            return (
                RTypeLattice::fresh_vector(
                    RDataType::Int,
                    ShapeState::KnownLen(len),
                    NaState::GuaranteedNoNa,
                ),
                eff,
            );
        }

        (
            RTypeLattice::fresh_vector(
                RDataType::Int,
                ShapeState::DynamicRank(Rank::VECTOR),
                NaState::GuaranteedNoNa,
            ),
            eff.join(EffectSummary::PureMayWarnOrError),
        )
    }
}
