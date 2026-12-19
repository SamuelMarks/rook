// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Full AST semantic walker and `SemaModule` representation (`rook-sema::analyzer`).

use crate::lattice::{
    CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeDims, ShapeState,
};
use crate::purity::{
    BaseBuiltinClass, FrameEscapeClass, GuardedPrimitive, PrimitiveGuardStatus, RecursionSummary,
    ScopePurity, base_symbol_required_version, classify_base_symbol,
};
use crate::replacement::{
    CanonicalReplacement, ReplacementRequest, ReplacementTempGen, canonicalize_replacement,
};
use crate::scope::{
    BindingCategory, BindingOrigin, ScopeGraph, ScopeKind, SymbolLookup, SymbolResolution,
};
use crate::strictness::{DemandClass, EffectSummary, PromiseEvalMode, decide_promise_eval};
use rook_ast::{
    AssignOp, AstArena, AstModule, BinaryOp, ExprKind, MemberField, ParamName, UnaryOp,
};
use rook_core::{
    ArgId, BindingId, DimExtent, ExprId, ParamId, RLanguageVersion, RLogical, Rank, ScopeId, Span,
    SymbolId,
};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

/// Complete semantic analysis artifact for an [`AstModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemaModule {
    /// Original parsed [`AstModule`].
    pub ast: AstModule,
    /// Target R 4.0–4.6 language standard verified during semantic analysis.
    pub lang_version: RLanguageVersion,
    /// Constructed lexical [`ScopeGraph`] (`BasePackage`, imports, `GlobalEnv`, functions, blocks, loops).
    pub scopes: ScopeGraph,
    /// Per-expression static [`RTypeLattice`] keyed by [`ExprId`].
    expr_types: BTreeMap<ExprId, RTypeLattice>,
    /// Per-expression [`EffectSummary`] keyed by [`ExprId`].
    expr_effects: BTreeMap<ExprId, EffectSummary>,
    /// Enclosing [`ScopeId`] for every [`ExprId`].
    expr_scopes: BTreeMap<ExprId, ScopeId>,
    /// Resolved variable reads (`Variable`) and call callees (`Callable`) keyed by [`ExprId`].
    pub symbol_resolutions: BTreeMap<ExprId, SymbolResolution>,
    /// Target [`BindingId`] written by every `ExprKind::Assign` node.
    pub assign_bindings: BTreeMap<ExprId, BindingId>,
    /// Canonical lowering plans for complex LHS replacement assignments (`f(g(x, i), j) <- rhs`).
    pub replacements: BTreeMap<ExprId, CanonicalReplacement>,
    /// Formal parameter strictness [`DemandClass`] for every [`ParamId`].
    pub param_demands: BTreeMap<ParamId, DemandClass>,
    /// Call-site argument `PromiseBox` elision proofs keyed by [`ArgId`].
    pub call_arg_modes: BTreeMap<ArgId, PromiseEvalMode>,
    /// Inferred return [`RTypeLattice`] of each `ScopeKind::Function` scope.
    pub function_return_types: BTreeMap<ScopeId, RTypeLattice>,
    /// Ordered formal [`ParamId`] list associated with each `ScopeKind::Function` scope.
    pub function_params: BTreeMap<ScopeId, Vec<ParamId>>,
    /// Static [`FrameEscapeClass`] computed for each `ScopeKind::Function` scope.
    pub function_frame_escapes: BTreeMap<ScopeId, FrameEscapeClass>,
    /// Static [`RecursionSummary`] computed for each `ScopeKind::Function` scope.
    pub function_recursions: BTreeMap<ScopeId, RecursionSummary>,
}

impl SemaModule {
    /// Looks up the inferred [`RTypeLattice`] of `expr`.
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    ///
    /// # Returns
    /// Shared reference to [`RTypeLattice`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `expr` was not analyzed.
    pub fn expr_type(&self, expr: ExprId) -> RookResult<&RTypeLattice> {
        self.expr_types.get(&expr).ok_or_else(|| RookError::Ir {
            stage: "Sema",
            message: format!("invalid {expr}"),
            span: None,
        })
    }

    /// Looks up the inferred [`EffectSummary`] of `expr`.
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    ///
    /// # Returns
    /// [`EffectSummary`] of `expr`.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `expr` was not analyzed.
    pub fn expr_effect(&self, expr: ExprId) -> RookResult<EffectSummary> {
        self.expr_effects
            .get(&expr)
            .copied()
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {expr}"),
                span: None,
            })
    }

    /// Looks up the enclosing lexical [`ScopeId`] of `expr`.
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    ///
    /// # Returns
    /// Enclosing [`ScopeId`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `expr` was not analyzed.
    pub fn expr_scope(&self, expr: ExprId) -> RookResult<ScopeId> {
        self.expr_scopes
            .get(&expr)
            .copied()
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("invalid {expr}"),
                span: None,
            })
    }

    /// Looks up both the inferred [`RTypeLattice`] and [`EffectSummary`] of `expr`.
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    ///
    /// # Returns
    /// `(&RTypeLattice, EffectSummary)` pair for `expr`.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `expr` was not analyzed.
    pub fn expr_type_and_effect(&self, expr: ExprId) -> RookResult<(&RTypeLattice, EffectSummary)> {
        let ty = self.expr_type(expr)?;
        let eff = self
            .expr_effects
            .get(&expr)
            .copied()
            .unwrap_or(EffectSummary::ArbitrarySideEffect);
        Ok((ty, eff))
    }

    /// Queries the [`PrimitiveGuardStatus`] of `prim` inside `scope` using the completed [`ScopeGraph`].
    ///
    /// # Arguments
    /// * `scope` - Lexical [`ScopeId`] to inspect.
    /// * `prim` - Tracked [`GuardedPrimitive`].
    /// * `interner` - [`SymbolInterner`] resolving `prim`.
    ///
    /// # Returns
    /// [`PrimitiveGuardStatus`] at `scope`.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `scope` is out of bounds.
    pub fn primitive_guard(
        &self,
        scope: ScopeId,
        prim: GuardedPrimitive,
        interner: &SymbolInterner,
    ) -> RookResult<PrimitiveGuardStatus> {
        self.scopes.primitive_guard_status(scope, prim, interner)
    }

    /// Looks up the inferred [`FrameEscapeClass`] of a `ScopeKind::Function` scope.
    ///
    /// # Arguments
    /// * `fn_scope` - Target function [`ScopeId`].
    ///
    /// # Returns
    /// [`FrameEscapeClass`] of `fn_scope`.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `fn_scope` is not a registered function scope.
    pub fn function_frame_escape(&self, fn_scope: ScopeId) -> RookResult<FrameEscapeClass> {
        self.function_frame_escapes
            .get(&fn_scope)
            .copied()
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("unknown function {fn_scope}"),
                span: None,
            })
    }

    /// Looks up the inferred [`RecursionSummary`] of a `ScopeKind::Function` scope.
    ///
    /// # Arguments
    /// * `fn_scope` - Target function [`ScopeId`].
    ///
    /// # Returns
    /// [`RecursionSummary`] of `fn_scope`.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `fn_scope` is not a registered function scope.
    pub fn function_recursion(&self, fn_scope: ScopeId) -> RookResult<RecursionSummary> {
        self.function_recursions
            .get(&fn_scope)
            .copied()
            .ok_or_else(|| RookError::Ir {
                stage: "Sema",
                message: format!("unknown function {fn_scope}"),
                span: None,
            })
    }
}

/// Worklist item processed iteratively by [`DemandWalker`] without call-stack recursion.
enum DemandTask {
    /// Inspect `expr` under `conditional` execution status.
    Visit {
        /// Target expression handle.
        expr: ExprId,
        /// `true` if `expr` executes conditionally or after a non-strict boundary.
        conditional: bool,
    },
    /// Check bare-symbol LHS shadowing after RHS evaluation in `target <- value`.
    ShadowAssignTarget {
        /// Assignment operator flavor.
        op: AssignOp,
        /// Syntactic target expression handle.
        target: ExprId,
        /// Conditional status of the enclosing assignment.
        conditional: bool,
    },
    /// Shadow loop induction variable if it is an unforced formal parameter before visiting `body`.
    ShadowLoopVar(
        /// Loop induction variable specification.
        ParamName,
    ),
    /// Remove inner-lambda parameter shadow upon exiting lambda body.
    Unshadow(
        /// Parameter symbol to unshadow.
        SymbolId,
    ),
    /// Mark `prior_effect = true` after completing a read, call, member, subset, or assignment.
    MarkEffect,
}

/// Mutable state used while computing formal parameter [`DemandClass`] inside a function body.
struct DemandWalker<'a> {
    /// AST arena being inspected.
    arena: &'a AstArena,
    /// Symbol interner for recognizing `substitute` and `..N`.
    interner: &'a SymbolInterner,
    /// Map from formal parameter symbol to `(ParamId, DemandClass)`.
    named_params: BTreeMap<SymbolId, (ParamId, DemandClass)>,
    /// Map from `..N` index to `(ParamId, DemandClass)`.
    dot_n_params: BTreeMap<u32, (ParamId, DemandClass)>,
    /// Optional `...` formal parameter `(ParamId, DemandClass)`.
    ellipsis_param: Option<(ParamId, DemandClass)>,
    /// Symbols locally assigned before first read, or shadowed by inner lambdas.
    shadowed: BTreeSet<SymbolId>,
    /// Whether an expression with observable order (`ReadsEnv` / warning / side effect) already ran.
    prior_effect: bool,
}

impl<'a> DemandWalker<'a> {
    /// Analyzes `params` over `body` and writes resulting [`DemandClass`] entries into `out`.
    ///
    /// # Arguments
    /// * `arena` - [`AstArena`] owning parameter and body nodes.
    /// * `interner` - [`SymbolInterner`] resolving builtin names.
    /// * `params` - Formal parameter handles of the lambda.
    /// * `body` - Lambda body [`ExprId`].
    /// * `out` - Destination map populated with `(ParamId, DemandClass)`.
    ///
    /// # Returns
    /// Ordered `(ParamId, ParamNode)` pairs resolved from `arena`.
    ///
    /// # Errors
    /// Propagates arena lookup errors.
    fn compute(
        arena: &'a AstArena,
        interner: &'a SymbolInterner,
        params: &[ParamId],
        body: ExprId,
        out: &mut BTreeMap<ParamId, DemandClass>,
    ) -> RookResult<Vec<(ParamId, rook_ast::ParamNode)>> {
        let mut walker = Self {
            arena,
            interner,
            named_params: BTreeMap::new(),
            dot_n_params: BTreeMap::new(),
            ellipsis_param: None,
            shadowed: BTreeSet::new(),
            prior_effect: false,
        };

        let mut resolved_params = Vec::with_capacity(params.len());
        for &pid in params {
            let pnode = *arena.param(pid)?;
            resolved_params.push((pid, pnode));
            match pnode.name {
                ParamName::Named { sym, .. } => {
                    walker
                        .named_params
                        .insert(sym, (pid, DemandClass::NeverForced));
                }
                ParamName::DotDotN(n) => {
                    walker
                        .dot_n_params
                        .insert(n, (pid, DemandClass::NeverForced));
                }
                ParamName::Ellipsis => {
                    walker.ellipsis_param = Some((pid, DemandClass::NeverForced));
                }
            }
        }

        walker.run_worklist(body)?;

        for (_, (pid, demand)) in walker.named_params {
            out.insert(pid, demand);
        }
        for (_, (pid, demand)) in walker.dot_n_params {
            out.insert(pid, demand);
        }
        if let Some((pid, demand)) = walker.ellipsis_param {
            out.insert(pid, demand);
        }
        Ok(resolved_params)
    }

    /// Collects non-empty value [`ExprId`]s from a call or subset [`ArgId`] slice.
    ///
    /// # Arguments
    /// * `args` - Argument slot handles.
    ///
    /// # Returns
    /// Ordered value [`ExprId`]s.
    ///
    /// # Errors
    /// Propagates invalid [`ArgId`] errors.
    fn collect_arg_values(&self, args: &[ArgId]) -> RookResult<Vec<ExprId>> {
        let mut vals = Vec::with_capacity(args.len());
        for &aid in args {
            if let Some(v) = self.arena.arg(aid)?.value {
                vals.push(v);
            }
        }
        Ok(vals)
    }

    /// Collects statement root [`ExprId`]s from a block [`rook_core::StmtId`] slice.
    ///
    /// # Arguments
    /// * `stmts` - Statement handles.
    ///
    /// # Returns
    /// Ordered statement [`ExprId`]s.
    ///
    /// # Errors
    /// Propagates invalid [`rook_core::StmtId`] errors.
    fn collect_stmt_exprs(&self, stmts: &[rook_core::StmtId]) -> RookResult<Vec<ExprId>> {
        let mut exprs = Vec::with_capacity(stmts.len());
        for &sid in stmts {
            exprs.push(self.arena.stmt(sid)?.expr);
        }
        Ok(exprs)
    }

    /// Records a value-forcing read of parameter `sym`.
    ///
    /// # Arguments
    /// * `sym` - Referenced [`SymbolId`].
    /// * `conditional` - Whether the current execution path is conditional.
    fn record_named_force(&mut self, sym: SymbolId, conditional: bool) {
        if self.shadowed.contains(&sym) {
            return;
        }
        if let Some((_, demand)) = self.named_params.get_mut(&sym)
            && *demand == DemandClass::NeverForced
        {
            *demand = if !conditional && !self.prior_effect {
                DemandClass::AlwaysForcedFirst
            } else {
                DemandClass::ConditionallyForced
            };
        }
    }

    /// Records a `..N` positional dots read inside a function body.
    ///
    /// # Arguments
    /// * `n` - 1-based positional dots index.
    /// * `conditional` - Whether the current execution path is conditional.
    fn record_dot_n_force(&mut self, n: u32, conditional: bool) {
        if let Some((_, demand)) = self.dot_n_params.get_mut(&n)
            && *demand == DemandClass::NeverForced
        {
            *demand = if !conditional && !self.prior_effect {
                DemandClass::AlwaysForcedFirst
            } else {
                DemandClass::ConditionallyForced
            };
        }
        if let Some((_, demand)) = &mut self.ellipsis_param
            && *demand == DemandClass::NeverForced
        {
            *demand = DemandClass::ForwardedViaDots;
        }
        self.prior_effect = true;
    }

    /// Iteratively marks any formal parameter referenced inside `substitute(arg)` as [`DemandClass::CapturedBySubstitute`].
    ///
    /// # Arguments
    /// * `root` - Expression passed to `substitute(...)`.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates arena lookup errors.
    fn mark_substitute_tree(&mut self, root: ExprId) -> RookResult<()> {
        let mut stack = vec![root];
        while let Some(cur) = stack.pop() {
            let node = self.arena.expr(cur)?;
            match &node.kind {
                ExprKind::Ident { sym, .. } => {
                    if !self.shadowed.contains(sym)
                        && let Some((_, demand)) = self.named_params.get_mut(sym)
                    {
                        *demand = DemandClass::CapturedBySubstitute;
                    }
                }
                ExprKind::Ellipsis => {
                    if let Some((_, demand)) = &mut self.ellipsis_param {
                        *demand = DemandClass::CapturedBySubstitute;
                    }
                }
                ExprKind::DotDotN(n) => {
                    if let Some((_, demand)) = self.dot_n_params.get_mut(n) {
                        *demand = DemandClass::CapturedBySubstitute;
                    }
                }
                ExprKind::Unary { operand, .. }
                | ExprKind::Member { base: operand, .. }
                | ExprKind::Repeat { body: operand } => stack.push(*operand),
                ExprKind::Binary { lhs, rhs, .. }
                | ExprKind::Pipe { lhs, rhs }
                | ExprKind::Assign { lhs, rhs, .. }
                | ExprKind::While {
                    cond: lhs,
                    body: rhs,
                }
                | ExprKind::For {
                    iter: lhs,
                    body: rhs,
                    ..
                } => {
                    stack.push(*rhs);
                    stack.push(*lhs);
                }
                ExprKind::Call { callee: head, args }
                | ExprKind::Subset {
                    base: head, args, ..
                } => {
                    stack.extend(self.collect_arg_values(args)?);
                    stack.push(*head);
                }
                ExprKind::Block { stmts } => {
                    stack.extend(self.collect_stmt_exprs(stmts)?);
                }
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch,
                } => {
                    if let Some(eb) = else_branch {
                        stack.push(*eb);
                    }
                    stack.push(*then_branch);
                    stack.push(*cond);
                }
                ExprKind::Null
                | ExprKind::Logical(_)
                | ExprKind::Integer(_)
                | ExprKind::Double(_)
                | ExprKind::ComplexImag(_)
                | ExprKind::NaComplex
                | ExprKind::NaCharacter
                | ExprKind::String(_)
                | ExprKind::Placeholder
                | ExprKind::Namespace { .. }
                | ExprKind::Lambda { .. }
                | ExprKind::Break
                | ExprKind::Next => {}
            }
        }
        Ok(())
    }

    /// Processes `root` in R left-to-right evaluation order using an explicit LIFO task stack.
    ///
    /// # Arguments
    /// * `root` - Function body root [`ExprId`].
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates arena lookup errors.
    fn run_worklist(&mut self, root: ExprId) -> RookResult<()> {
        let mut stack = vec![DemandTask::Visit {
            expr: root,
            conditional: false,
        }];

        while let Some(task) = stack.pop() {
            match task {
                DemandTask::Unshadow(sym) => {
                    self.shadowed.remove(&sym);
                }
                DemandTask::MarkEffect => {
                    self.prior_effect = true;
                }
                DemandTask::ShadowLoopVar(var) => {
                    if let ParamName::Named { sym, .. } = var
                        && self
                            .named_params
                            .get(&sym)
                            .is_some_and(|(_, d)| *d == DemandClass::NeverForced)
                    {
                        self.shadowed.insert(sym);
                    }
                }
                DemandTask::ShadowAssignTarget {
                    op,
                    target,
                    conditional,
                } => {
                    if !op.is_super()
                        && let ExprKind::Ident { sym, .. } = self.arena.expr(target)?.kind
                        && self
                            .named_params
                            .get(&sym)
                            .is_some_and(|(_, d)| *d == DemandClass::NeverForced)
                    {
                        self.shadowed.insert(sym);
                    } else {
                        stack.push(DemandTask::Visit {
                            expr: target,
                            conditional,
                        });
                    }
                }
                DemandTask::Visit { expr, conditional } => {
                    self.expand_visit_task(expr, conditional, &mut stack)?;
                }
            }
        }
        Ok(())
    }

    /// Pushes a [`DemandTask::Visit`] onto `stack`.
    ///
    /// # Arguments
    /// * `stack` - LIFO task stack.
    /// * `expr` - Expression to schedule.
    /// * `conditional` - Whether `expr` executes conditionally.
    fn push_visit(stack: &mut Vec<DemandTask>, expr: ExprId, conditional: bool) {
        stack.push(DemandTask::Visit { expr, conditional });
    }

    /// Schedules a nested lambda body onto `stack` while temporarily shadowing its formal parameters.
    ///
    /// # Arguments
    /// * `params` - Formal parameter handles of the nested lambda.
    /// * `body` - Body [`ExprId`] of the nested lambda.
    /// * `stack` - LIFO task stack.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates parameter arena lookup errors.
    fn expand_lambda_task(
        &mut self,
        params: &[ParamId],
        body: ExprId,
        stack: &mut Vec<DemandTask>,
    ) -> RookResult<()> {
        for &pid in params {
            if let ParamName::Named { sym, .. } = self.arena.param(pid)?.name
                && self.shadowed.insert(sym)
            {
                stack.push(DemandTask::Unshadow(sym));
            }
        }
        Self::push_visit(stack, body, true);
        Ok(())
    }

    /// Schedules an assignment expression onto `stack` in RHS-then-LHS evaluation order.
    ///
    /// # Arguments
    /// * `op` - Assignment operator (`<-`, `<<-`, `->`, etc.).
    /// * `lhs` - Syntactic LHS [`ExprId`].
    /// * `rhs` - Syntactic RHS [`ExprId`].
    /// * `conditional` - Whether the assignment executes conditionally.
    /// * `stack` - LIFO task stack.
    fn expand_assign_task(
        op: AssignOp,
        lhs: ExprId,
        rhs: ExprId,
        conditional: bool,
        stack: &mut Vec<DemandTask>,
    ) {
        let (target, value) = if op.is_rightward() {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        stack.push(DemandTask::MarkEffect);
        stack.push(DemandTask::ShadowAssignTarget {
            op,
            target,
            conditional,
        });
        Self::push_visit(stack, value, conditional);
    }

    /// Expands a single [`DemandTask::Visit`] item onto `stack` in reverse evaluation order.
    ///
    /// # Arguments
    /// * `expr` - Expression being visited.
    /// * `conditional` - Whether `expr` executes conditionally.
    /// * `stack` - LIFO task stack.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates arena lookup errors.
    #[allow(clippy::too_many_lines)]
    fn expand_visit_task(
        &mut self,
        expr: ExprId,
        conditional: bool,
        stack: &mut Vec<DemandTask>,
    ) -> RookResult<()> {
        let kind = self.arena.expr(expr)?.kind.clone();
        match kind {
            ExprKind::Null
            | ExprKind::Logical(_)
            | ExprKind::Integer(_)
            | ExprKind::Double(_)
            | ExprKind::ComplexImag(_)
            | ExprKind::NaComplex
            | ExprKind::NaCharacter
            | ExprKind::String(_)
            | ExprKind::Placeholder
            | ExprKind::Namespace { .. } => {}
            ExprKind::Ident { sym, .. } => {
                self.record_named_force(sym, conditional);
                self.prior_effect = true;
            }
            ExprKind::Ellipsis => {
                if let Some((_, demand)) = &mut self.ellipsis_param
                    && *demand != DemandClass::CapturedBySubstitute
                {
                    *demand = DemandClass::ForwardedViaDots;
                }
                self.prior_effect = true;
            }
            ExprKind::DotDotN(n) => self.record_dot_n_force(n, conditional),
            ExprKind::Unary { op, operand } => {
                if matches!(op, UnaryOp::Formula | UnaryOp::Help) {
                    self.prior_effect = true;
                } else {
                    Self::push_visit(stack, operand, conditional);
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if matches!(op, BinaryOp::Formula | BinaryOp::Help) {
                    self.prior_effect = true;
                } else {
                    let is_nc = if let BinaryOp::Special(sym) = op {
                        matches!(self.interner.resolve(sym).unwrap_or(""), "%||%" | "%|%")
                    } else {
                        false
                    };
                    let rhs_cond = conditional
                        || matches!(op, BinaryOp::LogicAnd | BinaryOp::LogicOr)
                        || is_nc;
                    Self::push_visit(stack, rhs, rhs_cond);
                    Self::push_visit(stack, lhs, conditional);
                }
            }
            ExprKind::Pipe { lhs, rhs } => {
                Self::push_visit(stack, rhs, conditional);
                Self::push_visit(stack, lhs, conditional);
            }
            ExprKind::Assign { op, lhs, rhs } => {
                Self::expand_assign_task(op, lhs, rhs, conditional, stack);
            }
            ExprKind::Member { base, .. } => {
                stack.push(DemandTask::MarkEffect);
                Self::push_visit(stack, base, conditional);
            }
            ExprKind::Subset { base, args, .. } => {
                stack.push(DemandTask::MarkEffect);
                for val in self.collect_arg_values(&args)?.into_iter().rev() {
                    Self::push_visit(stack, val, conditional);
                }
                Self::push_visit(stack, base, conditional);
            }
            ExprKind::Call { callee, args } => {
                self.expand_call_task(callee, &args, conditional, stack)?;
            }
            ExprKind::Lambda { params, body, .. } => {
                self.expand_lambda_task(&params, body, stack)?;
            }
            ExprKind::Block { stmts } => {
                for stmt_expr in self.collect_stmt_exprs(&stmts)?.into_iter().rev() {
                    Self::push_visit(stack, stmt_expr, conditional);
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                if let Some(eb) = else_branch {
                    Self::push_visit(stack, eb, true);
                }
                Self::push_visit(stack, then_branch, true);
                Self::push_visit(stack, cond, conditional);
            }
            ExprKind::While { cond, body } => {
                Self::push_visit(stack, body, true);
                Self::push_visit(stack, cond, conditional);
            }
            ExprKind::Repeat { body } => Self::push_visit(stack, body, true),
            ExprKind::For { var, iter, body } => {
                Self::push_visit(stack, body, true);
                stack.push(DemandTask::ShadowLoopVar(var));
                Self::push_visit(stack, iter, conditional);
            }
            ExprKind::Break | ExprKind::Next => self.prior_effect = true,
        }
        Ok(())
    }

    /// Expands a call expression onto `stack` (`substitute`, strict builtins, vs general calls).
    ///
    /// # Arguments
    /// * `callee` - Callee [`ExprId`].
    /// * `args` - Call-site argument handles.
    /// * `conditional` - Whether the call itself is conditional.
    /// * `stack` - LIFO task stack.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates arena lookup errors.
    fn expand_call_task(
        &mut self,
        callee: ExprId,
        args: &[ArgId],
        conditional: bool,
        stack: &mut Vec<DemandTask>,
    ) -> RookResult<()> {
        let mut visit_callee = false;
        let callee_name = if let ExprKind::Ident { sym, .. } | ExprKind::String(sym) =
            &self.arena.expr(callee)?.kind
        {
            Some(self.interner.resolve(*sym)?)
        } else {
            visit_callee = true;
            None
        };

        let arg_vals = self.collect_arg_values(args)?;
        if callee_name == Some("declare") {
            return Ok(());
        }
        if callee_name == Some("substitute") {
            if let Some(&first_val) = arg_vals.first() {
                self.mark_substitute_tree(first_val)?;
            }
            self.prior_effect = true;
            return Ok(());
        }

        let is_strict_builtin = callee_name
            .and_then(classify_base_symbol)
            .is_some_and(|cls| {
                matches!(
                    cls,
                    BaseBuiltinClass::StrictPureOrWarn | BaseBuiltinClass::Deparse
                )
            });

        stack.push(DemandTask::MarkEffect);
        for val in arg_vals.into_iter().rev() {
            stack.push(DemandTask::Visit {
                expr: val,
                conditional: conditional || !is_strict_builtin,
            });
        }
        if visit_callee {
            stack.push(DemandTask::Visit {
                expr: callee,
                conditional,
            });
        }
        Ok(())
    }
}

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

/// Pre-inspected metadata for a single call-site argument slot.
#[derive(Clone)]
struct EvaluatedArg {
    /// Call-site [`ArgId`].
    arg_id: ArgId,
    /// Optional argument label (`tag = ...`).
    label: Option<rook_ast::ArgLabel>,
    /// Analyzed [`RTypeLattice`] (`None` for missing/empty slots `f(1, , 3)`).
    ty: Option<RTypeLattice>,
    /// Analyzed [`EffectSummary`] (`PureNoError` for empty slots).
    eff: EffectSummary,
    /// Direct identifier symbol when the argument is `ExprKind::Ident`.
    ident_sym: Option<SymbolId>,
    /// Non-negative integer literal value when the argument is a non-negative `ExprKind::Integer`.
    non_neg_int: Option<u64>,
}

/// Bundled call-site argument slice passed to call classifiers.
struct EvaluatedCallArgs<'a> {
    /// Ordered inspected arguments.
    items: &'a [EvaluatedArg],
    /// Combined [`EffectSummary`] of callee and arguments.
    combined_eff: EffectSummary,
}

/// Stateful AST walker building [`SemaModule`].
pub(crate) struct SemaBuilder<'arena, 'interner> {
    /// Read-only parsed [`AstArena`].
    arena: &'arena AstArena,
    /// Mutable [`SymbolInterner`] for replacement `<fn><-` symbols and `"formula"`.
    interner: &'interner mut SymbolInterner,
    /// Active R 4.0–4.6 language standard governing `base` symbol availability.
    lang_version: RLanguageVersion,
    /// Constructed [`ScopeGraph`].
    scopes: ScopeGraph,
    /// Compiler-internal replacement temporary generator.
    temps: ReplacementTempGen,
    /// Pre-interned `"formula"` class symbol.
    formula_sym: SymbolId,
    /// Active dataflow binding state (`BindingId -> RTypeLattice`).
    flow_env: BTreeMap<BindingId, RTypeLattice>,
    /// Stack of piped LHS `(RTypeLattice, EffectSummary)` values for native `|>` RHS evaluation.
    pipe_stack: Vec<(RTypeLattice, EffectSummary)>,
    /// Per-expression inferred [`RTypeLattice`].
    expr_types: BTreeMap<ExprId, RTypeLattice>,
    /// Per-expression inferred [`EffectSummary`].
    expr_effects: BTreeMap<ExprId, EffectSummary>,
    /// Per-expression lexical [`ScopeId`].
    expr_scopes: BTreeMap<ExprId, ScopeId>,
    /// Variable and callable symbol resolutions.
    symbol_resolutions: BTreeMap<ExprId, SymbolResolution>,
    /// Assignment target bindings.
    assign_bindings: BTreeMap<ExprId, BindingId>,
    /// Complex replacement canonicalizations.
    replacements: BTreeMap<ExprId, CanonicalReplacement>,
    /// Formal parameter demands.
    param_demands: BTreeMap<ParamId, DemandClass>,
    /// Call-site argument `PromiseBox` bypass modes.
    call_arg_modes: BTreeMap<ArgId, PromiseEvalMode>,
    /// Inferred return types of analyzed `ScopeKind::Function` scopes.
    function_return_types: BTreeMap<ScopeId, RTypeLattice>,
    /// Ordered formal parameters per `ScopeKind::Function` scope.
    function_params: BTreeMap<ScopeId, Vec<ParamId>>,
    /// Body [`ExprId`] recorded for each `ScopeKind::Function` scope.
    function_bodies: BTreeMap<ScopeId, ExprId>,
    /// Finite `i32` constants recorded during literal analysis (`ExprKind::Integer`).
    const_ints: BTreeMap<ExprId, i32>,
    /// Direct identifier symbols recorded during `ExprKind::Ident` analysis.
    ident_syms: BTreeMap<ExprId, SymbolId>,
    /// Pending LHS symbol for an immediate `sym <- function(...)` assignment.
    pending_lambda_name: Option<SymbolId>,
    /// Active stack of `(fn_scope, self_symbol)` pairs while analyzing self-named lambdas.
    active_self_lambdas: Vec<(ScopeId, SymbolId)>,
    /// Accumulated [`FrameEscapeClass`] flags per frame [`ScopeId`].
    frame_escape_flags: BTreeMap<ScopeId, FrameEscapeClass>,
}

impl<'interner> SemaBuilder<'_, 'interner> {
    /// Analyzes `module` with optional package `imports` gated against `lang_version`.
    ///
    /// # Arguments
    /// * `module` - Parsed [`AstModule`].
    /// * `interner` - Mutable [`SymbolInterner`].
    /// * `imports` - Optional `(package_name, exported_symbols)` pairs.
    /// * `lang_version` - Selected [`RLanguageVersion`] (`R 4.0`..`R 4.6`).
    ///
    /// # Returns
    /// Completed [`SemaModule`].
    ///
    /// # Errors
    /// Returns [`RookError`] on invalid AST handles, replacement syntax errors, standard-version
    /// mismatches (`E1005`), or interner exhaustion.
    pub(crate) fn run_with_version(
        module: AstModule,
        interner: &'interner mut SymbolInterner,
        imports: &[(&str, &[&str])],
        lang_version: RLanguageVersion,
    ) -> RookResult<SemaModule> {
        let scopes = ScopeGraph::with_package_imports(interner, imports)?;
        let formula_sym = interner.lookup("formula").unwrap_or(SymbolId::MIN);
        let global = scopes.global_scope();

        let (
            scopes,
            expr_types,
            expr_effects,
            expr_scopes,
            symbol_resolutions,
            assign_bindings,
            replacements,
            param_demands,
            call_arg_modes,
            function_return_types,
            function_params,
            function_frame_escapes,
            function_recursions,
        ) = {
            let mut builder = SemaBuilder {
                arena: &module.arena,
                interner,
                lang_version,
                scopes,
                temps: ReplacementTempGen::new(),
                formula_sym,
                flow_env: BTreeMap::new(),
                pipe_stack: Vec::new(),
                expr_types: BTreeMap::new(),
                expr_effects: BTreeMap::new(),
                expr_scopes: BTreeMap::new(),
                symbol_resolutions: BTreeMap::new(),
                assign_bindings: BTreeMap::new(),
                replacements: BTreeMap::new(),
                param_demands: BTreeMap::new(),
                call_arg_modes: BTreeMap::new(),
                function_return_types: BTreeMap::new(),
                function_params: BTreeMap::new(),
                function_bodies: BTreeMap::new(),
                const_ints: BTreeMap::new(),
                ident_syms: BTreeMap::new(),
                pending_lambda_name: None,
                active_self_lambdas: Vec::new(),
                frame_escape_flags: BTreeMap::new(),
            };

            for &stmt_id in &module.top_stmts {
                let expr_id = builder.arena.stmt(stmt_id)?.expr;
                builder.analyze_expr(expr_id, global)?;
            }

            let (function_frame_escapes, function_recursions) =
                builder.finalize_function_summaries();

            (
                builder.scopes,
                builder.expr_types,
                builder.expr_effects,
                builder.expr_scopes,
                builder.symbol_resolutions,
                builder.assign_bindings,
                builder.replacements,
                builder.param_demands,
                builder.call_arg_modes,
                builder.function_return_types,
                builder.function_params,
                function_frame_escapes,
                function_recursions,
            )
        };

        Ok(SemaModule {
            ast: module,
            lang_version,
            scopes,
            expr_types,
            expr_effects,
            expr_scopes,
            symbol_resolutions,
            assign_bindings,
            replacements,
            param_demands,
            call_arg_modes,
            function_return_types,
            function_params,
            function_frame_escapes,
            function_recursions,
        })
    }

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
    fn analyze_expr(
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
    fn check_base_symbol_version(&self, name: &str, span: Span) -> RookResult<()> {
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
    const fn null_invisible_type() -> RTypeLattice {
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
    #[allow(clippy::too_many_lines)]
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

        match op {
            BinaryOp::Seq => Ok(self.analyze_seq_op(lhs, rhs, &lt, &rt, eff, scope)),
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Pow => {
                Ok(self.analyze_numeric_binary(op, &lt, &rt, eff, scope))
            }
            BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::EqEq
            | BinaryOp::Ne
            | BinaryOp::BitAnd
            | BinaryOp::BitOr => {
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
                    Ok((
                        RTypeLattice {
                            data_type: RDataType::Logical,
                            shape: lt.shape.recycle_binary(&rt.shape),
                            na,
                            object: ObjectState::GuaranteedUnclassed,
                            cow: CowState::UniqueOwned,
                        },
                        eff.join(EffectSummary::PureMayWarnOrError),
                    ))
                } else {
                    Ok((
                        RTypeLattice::top_any(),
                        eff.join(EffectSummary::ArbitrarySideEffect),
                    ))
                }
            }
            BinaryOp::Formula => {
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
            BinaryOp::Special(_) | BinaryOp::Help | BinaryOp::LogicAnd | BinaryOp::LogicOr => Ok((
                RTypeLattice::top_any(),
                eff.join(EffectSummary::ArbitrarySideEffect),
            )),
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
    /// * `lhs` - Start endpoint [`ExprId`].
    /// * `rhs` - End endpoint [`ExprId`].
    /// * `lt` - Start endpoint [`RTypeLattice`].
    /// * `rt` - End endpoint [`RTypeLattice`].
    /// * `eff` - Combined operand [`EffectSummary`].
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(RTypeLattice, EffectSummary)`.
    #[must_use]
    fn analyze_seq_op(
        &self,
        lhs: ExprId,
        rhs: ExprId,
        lt: &RTypeLattice,
        rt: &RTypeLattice,
        eff: EffectSummary,
        scope: ScopeId,
    ) -> (RTypeLattice, EffectSummary) {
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
    fn analyze_assign(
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

        let base_bid = if op.is_super() {
            self.scopes
                .resolve_super_assign(
                    scope,
                    base_sym,
                    BindingCategory::UnknownDynamic,
                    &RTypeLattice::top_any(),
                )
                .binding
        } else {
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
                        scope,
                        base_sym,
                        origin,
                        BindingCategory::UnknownDynamic,
                        &RTypeLattice::top_any(),
                        None,
                    )
                }
            }
        };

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
                .bind_in_frame(ctx.scope, ctx.sym, origin, cat, &val_ty, ctx.lambda_scope)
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
    const fn category_of_type(ty: &RTypeLattice) -> BindingCategory {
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
    fn analyze_lambda(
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
                fn_scope,
                sym,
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
    fn analyze_block(
        &mut self,
        block_expr: ExprId,
        stmts: &[rook_core::StmtId],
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
    fn analyze_if(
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
    fn merge_flow_env(&mut self, other: &BTreeMap<BindingId, RTypeLattice>) {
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
    fn analyze_for(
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
            frame_scope,
            sym,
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

    /// Analyzes a function call (`callee(args...)`), resolving `SymbolLookup::Callable`, classifying
    /// `ScopePurity`, proving call-site `PromiseEvalMode`s, and inferring return lattice types.
    ///
    /// # Arguments
    /// * `callee` - Callee [`ExprId`].
    /// * `args` - Ordered call-site argument handles.
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(return_type, call_effect)`.
    ///
    /// # Errors
    /// Propagates subexpression and interner lookup errors.
    fn analyze_call(
        &mut self,
        callee: ExprId,
        args: &[ArgId],
        scope: ScopeId,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        let callee_node = self.arena.expr(callee)?.clone();
        let mut call_eff = EffectSummary::PureNoError;

        let resolved_callable = match callee_node.kind {
            ExprKind::Ident { sym, .. } | ExprKind::String(sym) => {
                self.expr_scopes.insert(callee, scope);
                self.expr_types.insert(
                    callee,
                    RTypeLattice::scalar_const(RDataType::Closure, NaState::GuaranteedNoNa),
                );
                self.expr_effects.insert(callee, EffectSummary::ReadsEnv);
                let res = self
                    .scopes
                    .resolve_symbol(scope, sym, SymbolLookup::Callable);
                self.symbol_resolutions.insert(callee, res.clone());
                Some(res)
            }
            ExprKind::Namespace {
                pkg: MemberField::Ident { sym: pkg_sym, .. } | MemberField::String(pkg_sym),
                internal: false,
                member: MemberField::Ident { sym: mem_sym, .. } | MemberField::String(mem_sym),
            } => {
                self.expr_scopes.insert(callee, scope);
                self.expr_types.insert(callee, RTypeLattice::top_any());
                self.expr_effects.insert(callee, EffectSummary::ReadsEnv);
                if self.interner.resolve(pkg_sym)? == "base" {
                    Some(self.scopes.resolve_symbol(
                        self.scopes.base_scope(),
                        mem_sym,
                        SymbolLookup::Callable,
                    ))
                } else {
                    None
                }
            }
            ExprKind::Null
            | ExprKind::Logical(_)
            | ExprKind::Integer(_)
            | ExprKind::Double(_)
            | ExprKind::ComplexImag(_)
            | ExprKind::NaComplex
            | ExprKind::NaCharacter
            | ExprKind::Ellipsis
            | ExprKind::DotDotN(_)
            | ExprKind::Placeholder
            | ExprKind::Unary { .. }
            | ExprKind::Binary { .. }
            | ExprKind::Pipe { .. }
            | ExprKind::Assign { .. }
            | ExprKind::Namespace { .. }
            | ExprKind::Member { .. }
            | ExprKind::Call { .. }
            | ExprKind::Subset { .. }
            | ExprKind::Lambda { .. }
            | ExprKind::Block { .. }
            | ExprKind::If { .. }
            | ExprKind::While { .. }
            | ExprKind::Repeat { .. }
            | ExprKind::For { .. }
            | ExprKind::Break
            | ExprKind::Next => {
                let (_, ce, _) = self.analyze_expr(callee, scope)?;
                call_eff = call_eff.join(ce);
                None
            }
        };

        if let Some(
            SymbolResolution::Exact(bid)
            | SymbolResolution::CallableAfterSkipping { callable: bid, .. },
        ) = resolved_callable.as_ref()
            && let Some(bname) = self.scopes.builtin_name_of(*bid, self.interner)
        {
            self.check_base_symbol_version(bname, callee_node.span)?;
        }

        if let Some(SymbolResolution::Exact(bid)) = resolved_callable.as_ref()
            && self.scopes.builtin_name_of(*bid, self.interner) == Some("declare")
        {
            return Ok(self.analyze_declare_special(args, scope));
        }

        let (items, combined_eff) = self.evaluate_call_args(args, scope, call_eff)?;

        self.classify_and_type_call(
            scope,
            resolved_callable.as_ref(),
            &EvaluatedCallArgs {
                items: &items,
                combined_eff,
            },
        )
    }

    /// Processes an R 4.4-4.6 `declare(...)` special form (`type(x = double(1L))`, `no_na(x)`),
    /// refining flow-sensitive [`RTypeLattice`] facts in `scope` with zero runtime overhead.
    ///
    /// # Arguments
    /// * `args` - Declaration clause [`ArgId`]s.
    /// * `scope` - Enclosing [`ScopeId`].
    ///
    /// # Returns
    /// `(null_invisible_type, EffectSummary::PureNoError)`.
    fn analyze_declare_special(
        &mut self,
        args: &[ArgId],
        scope: ScopeId,
    ) -> (RTypeLattice, EffectSummary) {
        for &aid in args {
            let Some(clause_expr) = self.arena.arg(aid).ok().and_then(|a| a.value) else {
                continue;
            };
            let Some(ExprKind::Call {
                callee,
                args: clause_args,
            }) = self
                .arena
                .expr_slice()
                .get(clause_expr.zero_index())
                .map(|n| n.kind.clone())
            else {
                continue;
            };
            let Some(ExprKind::Ident { sym: head_sym, .. }) = self
                .arena
                .expr_slice()
                .get(callee.zero_index())
                .map(|n| n.kind.clone())
            else {
                continue;
            };
            let head_name = self.interner.resolve(head_sym).unwrap_or("").to_owned();
            if head_name == "type" {
                self.apply_declare_type_clauses(&clause_args, scope);
            } else if head_name == "no_na" {
                self.apply_declare_no_na_clauses(&clause_args, scope);
            }
        }
        (Self::null_invisible_type(), EffectSummary::PureNoError)
    }

    /// Applies `type(sym = <ctor>(<opt_len>), ...)` clauses from `declare(...)`.
    ///
    /// # Arguments
    /// * `clause_args` - Named `sym = ctor(...)` arguments inside `type(...)`.
    /// * `scope` - Active [`ScopeId`].
    fn apply_declare_type_clauses(&mut self, clause_args: &[ArgId], scope: ScopeId) {
        let frame_scope = self.scopes.owning_frame_of(scope);
        for arg_node in clause_args
            .iter()
            .filter_map(|&taid| self.arena.arg(taid).ok().copied())
        {
            let Some(rook_ast::ArgLabel::Ident { sym: var_sym, .. }) = arg_node.label else {
                continue;
            };
            let Some(spec_expr) = arg_node.value else {
                continue;
            };
            let Some((dt, shape)) = self.parse_declared_type_spec(spec_expr) else {
                continue;
            };
            if let SymbolResolution::Exact(bid) =
                self.scopes
                    .resolve_symbol(scope, var_sym, SymbolLookup::Variable)
                && self
                    .scopes
                    .bindings()
                    .get(bid.zero_index())
                    .is_some_and(|b| b.scope == frame_scope)
            {
                let prev_na = self
                    .flow_env
                    .get(&bid)
                    .map_or(NaState::MayContainNa, |t| t.na);
                let refined = RTypeLattice {
                    data_type: dt,
                    shape,
                    na: prev_na,
                    object: ObjectState::GuaranteedUnclassed,
                    cow: CowState::BorrowedReadOnly,
                };
                self.scopes.refine_binding_declaration(
                    bid,
                    refined.clone(),
                    Self::category_of_type(&refined),
                );
                self.flow_env.insert(bid, refined);
            }
        }
    }

    /// Parses a `<ctor>()` / `<ctor>(1L)` / `<ctor>(N)` type constructor expression inside `declare(type(...))`.
    ///
    /// # Arguments
    /// * `spec_expr` - Type specification [`ExprId`].
    ///
    /// # Returns
    /// `Some((RDataType, ShapeState))` for recognized constructors, else `None`.
    #[must_use]
    fn parse_declared_type_spec(&self, spec_expr: ExprId) -> Option<(RDataType, ShapeState)> {
        let Some(ExprKind::Call {
            callee,
            args: cargs,
        }) = self
            .arena
            .expr_slice()
            .get(spec_expr.zero_index())
            .map(|n| &n.kind)
        else {
            return None;
        };
        let Some(ExprKind::Ident { sym: ctor_sym, .. }) = self
            .arena
            .expr_slice()
            .get(callee.zero_index())
            .map(|n| &n.kind)
        else {
            return None;
        };
        let dt = match self.interner.resolve(*ctor_sym).unwrap_or("") {
            "double" | "numeric" => RDataType::Double,
            "integer" => RDataType::Int,
            "logical" => RDataType::Logical,
            "character" => RDataType::Character,
            "complex" => RDataType::Complex,
            "raw" => RDataType::Raw,
            "list" => RDataType::List,
            _ => return None,
        };
        let shape = cargs
            .first()
            .and_then(|&first_aid| self.arena.arg(first_aid).ok())
            .and_then(|a| a.value)
            .and_then(|len_eid| self.arena.expr_slice().get(len_eid.zero_index()))
            .and_then(|n| {
                if let ExprKind::Integer(ri) = &n.kind {
                    ri.to_finite_i32()
                } else {
                    None
                }
            })
            .and_then(|v| u64::try_from(v).ok())
            .map_or(ShapeState::DynamicRank(Rank::VECTOR), |n| {
                if n == 1 {
                    ShapeState::Scalar
                } else {
                    ShapeState::KnownLen(DimExtent::new(n))
                }
            });
        Some((dt, shape))
    }

    /// Applies `no_na(x, y, ...)` clauses from `declare(...)`.
    ///
    /// # Arguments
    /// * `clause_args` - Positional identifier arguments inside `no_na(...)`.
    /// * `scope` - Active [`ScopeId`].
    fn apply_declare_no_na_clauses(&mut self, clause_args: &[ArgId], scope: ScopeId) {
        let frame_scope = self.scopes.owning_frame_of(scope);
        for &naid in clause_args {
            let Some(veid) = self.arena.arg(naid).ok().and_then(|a| a.value) else {
                continue;
            };
            let Some(ExprKind::Ident { sym: var_sym, .. }) = self
                .arena
                .expr_slice()
                .get(veid.zero_index())
                .map(|n| n.kind.clone())
            else {
                continue;
            };
            if let SymbolResolution::Exact(bid) =
                self.scopes
                    .resolve_symbol(scope, var_sym, SymbolLookup::Variable)
                && let Some(cur_b) = self
                    .scopes
                    .bindings()
                    .get(bid.zero_index())
                    .filter(|b| b.scope == frame_scope)
                    .cloned()
            {
                let mut refined = self.flow_env.get(&bid).cloned().unwrap_or(cur_b.ty);
                refined.na = NaState::GuaranteedNoNa;
                self.scopes.refine_binding_declaration(
                    bid,
                    refined.clone(),
                    Self::category_of_type(&refined),
                );
                self.flow_env.insert(bid, refined);
            }
        }
    }

    /// Evaluates all call-site argument expressions in `args` and collects [`EvaluatedArg`] descriptors.
    ///
    /// # Arguments
    /// * `args` - Ordered call-site argument handles.
    /// * `scope` - Enclosing [`ScopeId`].
    /// * `initial_eff` - Callee [`EffectSummary`] accumulated prior to arguments.
    ///
    /// # Returns
    /// `(evaluated_items, combined_effect)`.
    ///
    /// # Errors
    /// Propagates argument lookup or subexpression analysis errors.
    fn evaluate_call_args(
        &mut self,
        args: &[ArgId],
        scope: ScopeId,
        initial_eff: EffectSummary,
    ) -> RookResult<(Vec<EvaluatedArg>, EffectSummary)> {
        let mut call_eff = initial_eff;
        let mut items = Vec::with_capacity(args.len());
        for &aid in args {
            let anode = *self.arena.arg(aid)?;
            if let Some(val) = anode.value {
                let (at, ae, _) = self.analyze_expr(val, scope)?;
                call_eff = call_eff.join(ae);
                let ident_sym = self.ident_syms.get(&val).copied();
                let non_neg_int = self
                    .const_ints
                    .get(&val)
                    .and_then(|&i| u64::try_from(i).ok());
                items.push(EvaluatedArg {
                    arg_id: aid,
                    label: anode.label,
                    ty: Some(at),
                    eff: ae,
                    ident_sym,
                    non_neg_int,
                });
            } else {
                items.push(EvaluatedArg {
                    arg_id: aid,
                    label: anode.label,
                    ty: None,
                    eff: EffectSummary::PureNoError,
                    ident_sym: None,
                    non_neg_int: None,
                });
            }
        }
        Ok((items, call_eff))
    }

    /// Applies purity, promise-elision, and return-type rules for a resolved or dynamic call.
    ///
    /// # Arguments
    /// * `scope` - Caller [`ScopeId`].
    /// * `resolved` - Optional [`SymbolResolution`] of a named/base callee.
    /// * `call_args` - [`EvaluatedCallArgs`] carrying analyzed argument types and effects.
    ///
    /// # Returns
    /// `(return_type, total_call_effect)`.
    ///
    /// # Errors
    /// Propagates interner lookup errors.
    fn classify_and_type_call(
        &mut self,
        scope: ScopeId,
        resolved: Option<&SymbolResolution>,
        call_args: &EvaluatedCallArgs<'_>,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        if let Some(
            SymbolResolution::Exact(bid)
            | SymbolResolution::CallableAfterSkipping { callable: bid, .. },
        ) = resolved
        {
            if let Some((bname, builtin_cls)) = self
                .scopes
                .builtin_name_of(*bid, self.interner)
                .and_then(|n| classify_base_symbol(n).map(|c| (n.to_owned(), c)))
            {
                return self.handle_base_builtin_call(scope, &bname, builtin_cls, call_args);
            }

            let (origin, known_lambda) = self
                .scopes
                .bindings()
                .get(bid.zero_index())
                .map_or((BindingOrigin::GlobalVar, None), |b| {
                    (b.origin, b.known_lambda_scope)
                });

            if let Some(fn_scope) = known_lambda {
                let callee_purity = self.scopes.purity_of(fn_scope);
                self.scopes.elevate_purity(scope, callee_purity);
                let formal_pids = self
                    .function_params
                    .get(&fn_scope)
                    .cloned()
                    .unwrap_or_default();
                for (idx, item) in call_args.items.iter().enumerate() {
                    let demand = formal_pids
                        .get(idx)
                        .and_then(|pid| self.param_demands.get(pid).copied())
                        .unwrap_or(DemandClass::ForwardedViaDots);
                    let mode = decide_promise_eval(demand, callee_purity, item.eff);
                    self.call_arg_modes.insert(item.arg_id, mode);
                }
                let ret_ty = self
                    .function_return_types
                    .get(&fn_scope)
                    .cloned()
                    .unwrap_or_else(RTypeLattice::top_any);
                let fn_eff = if callee_purity == ScopePurity::ClosedWellBehaved {
                    EffectSummary::ReadsEnv
                } else {
                    EffectSummary::ArbitrarySideEffect
                };
                return Ok((ret_ty, call_args.combined_eff.join(fn_eff)));
            }

            if matches!(origin, BindingOrigin::ImportedSymbol { .. }) {
                for item in call_args.items {
                    self.call_arg_modes
                        .insert(item.arg_id, PromiseEvalMode::LazyPromiseRequired);
                }
                return Ok((
                    RTypeLattice::top_any(),
                    call_args
                        .combined_eff
                        .join(EffectSummary::ArbitrarySideEffect),
                ));
            }
        }

        if let Some(SymbolResolution::UnboundDynamic(sym)) = resolved
            && let Some(&(fn_scope, _)) = self
                .active_self_lambdas
                .iter()
                .rfind(|&&(fn_s, s)| s == *sym && fn_s == self.scopes.owning_frame_of(scope))
        {
            let callee_purity = self.scopes.purity_of(fn_scope);
            let formal_pids = self
                .function_params
                .get(&fn_scope)
                .cloned()
                .unwrap_or_default();
            for (idx, item) in call_args.items.iter().enumerate() {
                let demand = formal_pids
                    .get(idx)
                    .and_then(|pid| self.param_demands.get(pid).copied())
                    .unwrap_or(DemandClass::ForwardedViaDots);
                let mode = decide_promise_eval(demand, callee_purity, item.eff);
                self.call_arg_modes.insert(item.arg_id, mode);
            }
            return Ok((
                RTypeLattice::top_any(),
                call_args.combined_eff.join(EffectSummary::ReadsEnv),
            ));
        }

        self.scopes
            .elevate_purity(scope, ScopePurity::DynamicNseEscape);
        for item in call_args.items {
            self.call_arg_modes
                .insert(item.arg_id, PromiseEvalMode::LazyPromiseRequired);
        }
        Ok((
            RTypeLattice::top_any(),
            call_args
                .combined_eff
                .join(EffectSummary::ArbitrarySideEffect),
        ))
    }

    /// Applies purity, promise-elision, and exact lattice transfer rules for a `base` builtin call.
    ///
    /// # Arguments
    /// * `scope` - Caller [`ScopeId`].
    /// * `name` - Resolved `base` builtin name.
    /// * `cls` - [`BaseBuiltinClass`] of the builtin.
    /// * `call_args` - [`EvaluatedCallArgs`] carrying analyzed argument types and effects.
    ///
    /// # Returns
    /// `(return_type, total_call_effect)`.
    ///
    /// # Errors
    /// Propagates interner lookup errors.
    fn handle_base_builtin_call(
        &mut self,
        scope: ScopeId,
        name: &str,
        cls: BaseBuiltinClass,
        call_args: &EvaluatedCallArgs<'_>,
    ) -> RookResult<(RTypeLattice, EffectSummary)> {
        match cls {
            BaseBuiltinClass::StrictPureOrWarn | BaseBuiltinClass::Deparse => {
                let mut prior_risky = false;
                for item in call_args.items {
                    let demand = if prior_risky {
                        DemandClass::ConditionallyForced
                    } else {
                        DemandClass::AlwaysForcedFirst
                    };
                    let mode =
                        decide_promise_eval(demand, ScopePurity::ClosedWellBehaved, item.eff);
                    self.call_arg_modes.insert(item.arg_id, mode);
                    if item.eff.has_observable_order() {
                        prior_risky = true;
                    }
                }
                let ret_ty = self.infer_strict_builtin_return(name, call_args.items)?;
                Ok((
                    ret_ty,
                    call_args
                        .combined_eff
                        .join(EffectSummary::PureMayWarnOrError),
                ))
            }
            BaseBuiltinClass::FrameMetadataReader => {
                self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                self.scopes
                    .elevate_purity(scope, ScopePurity::ReadsFrameOnly);
                for item in call_args.items {
                    self.call_arg_modes
                        .insert(item.arg_id, PromiseEvalMode::LazyPromiseRequired);
                }
                Ok((
                    RTypeLattice::top_any(),
                    call_args.combined_eff.join(EffectSummary::ReadsEnv),
                ))
            }
            BaseBuiltinClass::SubstituteSpecial => {
                self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                let purity = if self.is_substitute_of_formal_param(scope, call_args.items) {
                    ScopePurity::ReadsFrameOnly
                } else {
                    ScopePurity::DynamicNseEscape
                };
                self.scopes.elevate_purity(scope, purity);
                for item in call_args.items {
                    self.call_arg_modes
                        .insert(item.arg_id, PromiseEvalMode::LazyPromiseRequired);
                }
                Ok((RTypeLattice::top_any(), EffectSummary::ReadsEnv))
            }
            BaseBuiltinClass::DynamicNse => {
                self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                self.scopes
                    .elevate_purity(scope, ScopePurity::DynamicNseEscape);
                for item in call_args.items {
                    self.call_arg_modes
                        .insert(item.arg_id, PromiseEvalMode::LazyPromiseRequired);
                }
                Ok((RTypeLattice::top_any(), EffectSummary::ArbitrarySideEffect))
            }
            BaseBuiltinClass::EffectfulRuntime => {
                if matches!(
                    name,
                    "on.exit"
                        | "UseMethod"
                        | "NextMethod"
                        | "Recall"
                        | "tryCatch"
                        | "withCallingHandlers"
                        | "withRestarts"
                        | "invokeRestart"
                ) {
                    self.mark_frame_escape(scope, FrameEscapeClass::EscapesViaNseOrEnvReflect);
                }
                for item in call_args.items {
                    self.call_arg_modes
                        .insert(item.arg_id, PromiseEvalMode::LazyPromiseRequired);
                }
                Ok((
                    RTypeLattice::top_any(),
                    call_args
                        .combined_eff
                        .join(EffectSummary::ArbitrarySideEffect),
                ))
            }
        }
    }

    /// Checks whether `substitute(...)` has exactly 1 argument naming a formal parameter of the
    /// current enclosing function (`deparse(substitute(x))` -> `ReadsFrameOnly`!).
    ///
    /// # Arguments
    /// * `scope` - Enclosing [`ScopeId`].
    /// * `items` - Analyzed argument slots passed to `substitute`.
    ///
    /// # Returns
    /// `true` iff `substitute(param)` inspects a formal parameter of `scope`'s owning `Function`.
    #[must_use]
    fn is_substitute_of_formal_param(&self, scope: ScopeId, items: &[EvaluatedArg]) -> bool {
        let [single] = items else {
            return false;
        };
        let Some(sym) = single.ident_sym else {
            return false;
        };
        let frame = self.scopes.owning_frame_of(scope);
        self.scopes
            .scopes()
            .get(frame.zero_index())
            .filter(|frame_node| matches!(frame_node.kind, ScopeKind::Function { .. }))
            .and_then(|frame_node| frame_node.bindings.get(&sym))
            .and_then(|bid| self.scopes.bindings().get(bid.zero_index()))
            .is_some_and(|b| matches!(b.origin, BindingOrigin::Parameter(_)))
    }

    /// Computes exact static [`RTypeLattice`] return types for core `base` vector/array constructors
    /// (`c`, `length`, `sum`, `matrix`, `seq_len`, `deparse`).
    ///
    /// # Arguments
    /// * `name` - Resolved `base` builtin name.
    /// * `items` - Analyzed [`EvaluatedArg`] entries.
    ///
    /// # Returns
    /// Inferred return [`RTypeLattice`].
    ///
    /// # Errors
    /// Propagates interner lookup errors.
    fn infer_strict_builtin_return(
        &self,
        name: &str,
        items: &[EvaluatedArg],
    ) -> RookResult<RTypeLattice> {
        match name {
            "c" => Ok(Self::infer_c_return(items)),
            "length" => Ok(RTypeLattice::scalar_const(
                RDataType::Int,
                NaState::GuaranteedNoNa,
            )),
            "sum" | "prod" => {
                if let [
                    EvaluatedArg {
                        ty: Some(single), ..
                    },
                ] = items
                    && single.object == ObjectState::GuaranteedUnclassed
                {
                    let dt = RDataType::Int.promote_arithmetic(single.data_type);
                    return Ok(RTypeLattice {
                        data_type: dt,
                        shape: ShapeState::Scalar,
                        na: if dt == RDataType::Double && single.na == NaState::GuaranteedNoNa {
                            NaState::GuaranteedNoNa
                        } else {
                            NaState::MayContainNa
                        },
                        object: ObjectState::GuaranteedUnclassed,
                        cow: CowState::UniqueOwned,
                    });
                }
                Ok(RTypeLattice::top_any())
            }
            "deparse" => Ok(RTypeLattice::fresh_vector(
                RDataType::Character,
                ShapeState::DynamicRank(Rank::VECTOR),
                NaState::GuaranteedNoNa,
            )),
            "seq_len" => {
                let shape = match items {
                    [
                        EvaluatedArg {
                            non_neg_int: Some(n),
                            ..
                        },
                    ] => ShapeState::KnownLen(DimExtent::new(*n)),
                    _ => ShapeState::DynamicRank(Rank::VECTOR),
                };
                Ok(RTypeLattice::fresh_vector(
                    RDataType::Int,
                    shape,
                    NaState::GuaranteedNoNa,
                ))
            }
            "matrix" => self.infer_matrix_return(items),
            _ => Ok(RTypeLattice::top_any()),
        }
    }

    /// Infers the exact [`RTypeLattice`] of `c(a1, a2, ...)` when arguments are unclassed scalars/known-length vectors.
    ///
    /// # Arguments
    /// * `items` - Analyzed [`EvaluatedArg`] entries.
    ///
    /// # Returns
    /// Inferred [`RTypeLattice`] for `c(...)`.
    #[must_use]
    fn infer_c_return(items: &[EvaluatedArg]) -> RTypeLattice {
        if items.is_empty() {
            return Self::null_invisible_type();
        }
        let mut dt = RDataType::Null;
        let mut total_len: Option<u64> = Some(0);
        let mut all_no_na = true;

        for slot in items {
            let Some(ty) = &slot.ty else {
                return RTypeLattice::top_any();
            };
            if ty.object != ObjectState::GuaranteedUnclassed {
                return RTypeLattice::top_any();
            }
            dt = dt.promote_concat(ty.data_type);
            if ty.na != NaState::GuaranteedNoNa {
                all_no_na = false;
            }
            total_len = match (total_len, &ty.shape) {
                (Some(acc), ShapeState::Scalar) => acc.checked_add(1),
                (Some(acc), ShapeState::KnownLen(n)) => acc.checked_add(n.raw()),
                _ => None,
            };
        }

        if dt == RDataType::AnySexp {
            return RTypeLattice::top_any();
        }
        if dt == RDataType::Null {
            return Self::null_invisible_type();
        }
        let shape = total_len.map_or(ShapeState::DynamicRank(Rank::VECTOR), |n| {
            ShapeState::KnownLen(DimExtent::new(n))
        });
        let na = if all_no_na {
            NaState::GuaranteedNoNa
        } else {
            NaState::MayContainNa
        };
        RTypeLattice::fresh_vector(dt, shape, na)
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
    fn infer_matrix_return(&self, items: &[EvaluatedArg]) -> RookResult<RTypeLattice> {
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
                Some(rook_ast::ArgLabel::Ident { sym, .. } | rook_ast::ArgLabel::String(sym)) => {
                    self.interner.resolve(sym)? == label_name
                }
                Some(
                    rook_ast::ArgLabel::Null
                    | rook_ast::ArgLabel::Ellipsis
                    | rook_ast::ArgLabel::DotDotN(_),
                ) => false,
                None => idx == pos,
            };
            if matched && let Some(u) = item.non_neg_int {
                return Ok(Some(u));
            }
        }
        Ok(None)
    }

    /// Joins `cls` into the [`FrameEscapeClass`] summary of `scope`'s owning frame.
    ///
    /// # Arguments
    /// * `scope` - Lexical [`ScopeId`] where the escaping construct occurred.
    /// * `cls` - Escape classification to join into the owning frame.
    fn mark_frame_escape(&mut self, scope: ScopeId, cls: FrameEscapeClass) {
        let frame = self.scopes.owning_frame_of(scope);
        self.frame_escape_flags
            .entry(frame)
            .and_modify(|cur| *cur = cur.join(cls))
            .or_insert(cls);
    }

    /// Returns `true` when `fn_scope` defines a local/parameter binding for `sym` that is not
    /// statically proven non-callable (`Parameter`, `CallableKnown`, or `UnknownDynamic`).
    ///
    /// # Arguments
    /// * `fn_scope` - Function [`ScopeId`] to inspect.
    /// * `sym` - Candidate callable [`SymbolId`].
    ///
    /// # Returns
    /// `true` if `sym` may resolve to a local callable inside `fn_scope`.
    #[must_use]
    fn frame_shadows_callable(&self, fn_scope: ScopeId, sym: SymbolId) -> bool {
        self.scopes
            .scopes()
            .get(fn_scope.zero_index())
            .and_then(|s| s.bindings.get(&sym))
            .and_then(|bid| self.scopes.bindings().get(bid.zero_index()))
            .is_some_and(|b| b.category != BindingCategory::NonCallableKnown)
    }

    /// Finalizes [`FrameEscapeClass`] and [`RecursionSummary`] maps for every `ScopeKind::Function`.
    ///
    /// # Returns
    /// `(function_frame_escapes, function_recursions)` maps keyed by function [`ScopeId`].
    #[must_use]
    fn finalize_function_summaries(
        &self,
    ) -> (
        BTreeMap<ScopeId, FrameEscapeClass>,
        BTreeMap<ScopeId, RecursionSummary>,
    ) {
        let mut self_names: BTreeMap<ScopeId, SymbolId> = BTreeMap::new();
        for b in self.scopes.bindings() {
            if b.write_count == 1
                && let Some(fn_scope) = b.known_lambda_scope
                && !self.frame_shadows_callable(fn_scope, b.name)
            {
                self_names.insert(fn_scope, b.name);
            }
        }

        let mut escapes = BTreeMap::new();
        let mut recursions = BTreeMap::new();

        for snode in self.scopes.scopes() {
            if matches!(snode.kind, ScopeKind::Function { .. }) {
                let mut esc = self
                    .frame_escape_flags
                    .get(&snode.id)
                    .copied()
                    .unwrap_or(FrameEscapeClass::StackDisciplined);
                if snode.purity != ScopePurity::ClosedWellBehaved
                    || !snode.mutated_upvalues.is_empty()
                {
                    esc = esc.join(FrameEscapeClass::EscapesViaNseOrEnvReflect);
                }
                escapes.insert(snode.id, esc);

                let self_sym = self_names.get(&snode.id).copied();
                let rec = self
                    .function_bodies
                    .get(&snode.id)
                    .copied()
                    .map_or_else(RecursionSummary::default, |body| {
                        self.compute_recursion_for_fn(snode.id, body, self_sym)
                    });
                recursions.insert(snode.id, rec);
            }
        }

        (escapes, recursions)
    }

    /// Walks `body` iteratively (without descending into nested `Lambda`s) to compute [`RecursionSummary`].
    ///
    /// # Arguments
    /// * `fn_scope` - Enclosing function [`ScopeId`].
    /// * `body` - Function body [`ExprId`].
    /// * `self_sym` - Optional assigned binding symbol naming this function.
    ///
    /// # Returns
    /// Computed [`RecursionSummary`].
    #[must_use]
    fn compute_recursion_for_fn(
        &self,
        fn_scope: ScopeId,
        body: ExprId,
        self_sym: Option<SymbolId>,
    ) -> RecursionSummary {
        let mut summary = RecursionSummary::default();
        let mut work: Vec<(ExprId, bool)> = vec![(body, true)];

        while let Some((eid, in_tail)) = work.pop() {
            let _ = self.arena.expr(eid).map(|enode| match &enode.kind {
                ExprKind::Block { stmts } => {
                    let last_idx = stmts.len().saturating_sub(1);
                    for (idx, &sid) in stmts.iter().enumerate() {
                        let tail_here = in_tail && idx == last_idx;
                        let _ = self
                            .arena
                            .stmt(sid)
                            .map(|st| work.push((st.expr, tail_here)));
                    }
                }
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch,
                } => {
                    work.push((*cond, false));
                    work.push((*then_branch, in_tail));
                    let _ = else_branch.map(|eb| work.push((eb, in_tail)));
                }
                ExprKind::Call { callee, args } => {
                    self.inspect_call_recursion(
                        fn_scope,
                        *callee,
                        args,
                        in_tail,
                        self_sym,
                        &mut summary,
                        &mut work,
                    );
                }
                ExprKind::Pipe { lhs, rhs } => {
                    work.push((*lhs, false));
                    work.push((*rhs, in_tail));
                }
                ExprKind::Unary { operand, .. }
                | ExprKind::Member { base: operand, .. }
                | ExprKind::Repeat { body: operand } => {
                    work.push((*operand, false));
                }
                ExprKind::Binary { lhs: a, rhs: b, .. }
                | ExprKind::Assign { lhs: a, rhs: b, .. }
                | ExprKind::While { cond: a, body: b }
                | ExprKind::For {
                    iter: a, body: b, ..
                } => {
                    work.push((*a, false));
                    work.push((*b, false));
                }
                ExprKind::Subset { base, args, .. } => {
                    work.push((*base, false));
                    self.push_arg_values(args, false, &mut work);
                }
                ExprKind::Lambda { .. }
                | ExprKind::Null
                | ExprKind::Logical(_)
                | ExprKind::Integer(_)
                | ExprKind::Double(_)
                | ExprKind::ComplexImag(_)
                | ExprKind::NaComplex
                | ExprKind::NaCharacter
                | ExprKind::String(_)
                | ExprKind::Ident { .. }
                | ExprKind::Ellipsis
                | ExprKind::DotDotN(_)
                | ExprKind::Placeholder
                | ExprKind::Namespace { .. }
                | ExprKind::Break
                | ExprKind::Next => {}
            });
        }
        summary
    }

    /// Inspects a single `ExprKind::Call` node for `return(...)` tail forwarding and direct self/Recall recursion.
    ///
    /// # Arguments
    /// * `fn_scope` - Enclosing function [`ScopeId`].
    /// * `callee` - Call target [`ExprId`].
    /// * `args` - Call argument handles.
    /// * `in_tail` - Whether this call expression sits in tail position.
    /// * `self_sym` - Optional assigned binding symbol naming `fn_scope`.
    /// * `summary` - Mutable [`RecursionSummary`] accumulator.
    /// * `work` - Iterative expression worklist.
    #[allow(clippy::too_many_arguments)]
    fn inspect_call_recursion(
        &self,
        fn_scope: ScopeId,
        callee: ExprId,
        args: &[ArgId],
        in_tail: bool,
        self_sym: Option<SymbolId>,
        summary: &mut RecursionSummary,
        work: &mut Vec<(ExprId, bool)>,
    ) {
        let callee_sym = self
            .arena
            .expr(callee)
            .ok()
            .and_then(|enode| match enode.kind {
                ExprKind::Ident { sym, .. } | ExprKind::String(sym) => Some(sym),
                ExprKind::Null
                | ExprKind::Logical(_)
                | ExprKind::Integer(_)
                | ExprKind::Double(_)
                | ExprKind::ComplexImag(_)
                | ExprKind::NaComplex
                | ExprKind::NaCharacter
                | ExprKind::Ellipsis
                | ExprKind::DotDotN(_)
                | ExprKind::Placeholder
                | ExprKind::Unary { .. }
                | ExprKind::Binary { .. }
                | ExprKind::Pipe { .. }
                | ExprKind::Assign { .. }
                | ExprKind::Namespace { .. }
                | ExprKind::Member { .. }
                | ExprKind::Call { .. }
                | ExprKind::Subset { .. }
                | ExprKind::Lambda { .. }
                | ExprKind::Block { .. }
                | ExprKind::If { .. }
                | ExprKind::While { .. }
                | ExprKind::Repeat { .. }
                | ExprKind::For { .. }
                | ExprKind::Break
                | ExprKind::Next => None,
            });

        if let Some(sym) = callee_sym {
            let cname = self.interner.resolve(sym).unwrap_or("");
            if cname == "return" && !self.frame_shadows_callable(fn_scope, sym) {
                self.push_arg_values(args, args.len() == 1, work);
                return;
            }
            let is_self = self_sym == Some(sym)
                || (cname == "Recall" && !self.frame_shadows_callable(fn_scope, sym));
            if is_self {
                summary.has_direct_self_call = true;
                if in_tail {
                    summary.has_tail_self_call = true;
                }
            }
        }

        work.push((callee, false));
        self.push_arg_values(args, false, work);
    }

    /// Pushes all non-empty argument value expressions from `args` onto `work` with `tail_flag`.
    ///
    /// # Arguments
    /// * `args` - Call or subset [`ArgId`] slice.
    /// * `tail_flag` - Tail-position flag assigned to pushed argument expressions.
    /// * `work` - Iterative expression worklist.
    fn push_arg_values(&self, args: &[ArgId], tail_flag: bool, work: &mut Vec<(ExprId, bool)>) {
        for &aid in args {
            let _ = self
                .arena
                .arg(aid)
                .ok()
                .and_then(|a| a.value)
                .map(|v| work.push((v, tail_flag)));
        }
    }
}
