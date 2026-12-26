// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Iterative formal-parameter strictness (`DemandClass`) and `substitute(...)` capture walker
//! (`rook-sema::analyzer::demand`).

use crate::purity::{BaseBuiltinClass, classify_base_symbol};
use crate::strictness::DemandClass;
use rook_ast::{AssignOp, AstArena, BinaryOp, ExprKind, ParamName, ParamNode, UnaryOp};
use rook_core::{ArgId, ExprId, ParamId, StmtId, SymbolId};
use rook_error::RookResult;
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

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
pub(super) struct DemandWalker<'a> {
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
    pub(super) fn compute(
        arena: &'a AstArena,
        interner: &'a SymbolInterner,
        params: &[ParamId],
        body: ExprId,
        out: &mut BTreeMap<ParamId, DemandClass>,
    ) -> RookResult<Vec<(ParamId, ParamNode)>> {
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

    /// Collects statement root [`ExprId`]s from a block [`StmtId`] slice.
    ///
    /// # Arguments
    /// * `stmts` - Statement handles.
    ///
    /// # Returns
    /// Ordered statement [`ExprId`]s.
    ///
    /// # Errors
    /// Propagates invalid [`StmtId`] errors.
    fn collect_stmt_exprs(&self, stmts: &[StmtId]) -> RookResult<Vec<ExprId>> {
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
                self.expand_binary_task(op, lhs, rhs, conditional, stack);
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
            ExprKind::If { .. }
            | ExprKind::While { .. }
            | ExprKind::Repeat { .. }
            | ExprKind::For { .. }
            | ExprKind::Break
            | ExprKind::Next => self.expand_cf_visit_task(&kind, conditional, stack),
        }
        Ok(())
    }

    /// Schedules a binary operator's operands onto `stack`, propagating conditional demand across `&&`, `||`, and `%||%`.
    ///
    /// # Arguments
    /// * `op` - [`BinaryOp`] variant.
    /// * `lhs` - Left operand [`ExprId`].
    /// * `rhs` - Right operand [`ExprId`].
    /// * `conditional` - Enclosing conditional flag.
    /// * `stack` - LIFO task stack.
    fn expand_binary_task(
        &mut self,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        conditional: bool,
        stack: &mut Vec<DemandTask>,
    ) {
        if matches!(op, BinaryOp::Formula | BinaryOp::Help) {
            self.prior_effect = true;
            return;
        }
        let is_nc = if let BinaryOp::Special(sym) = op {
            matches!(self.interner.resolve(sym).unwrap_or(""), "%||%" | "%|%")
        } else {
            false
        };
        let rhs_cond = conditional || matches!(op, BinaryOp::LogicAnd | BinaryOp::LogicOr) || is_nc;
        Self::push_visit(stack, rhs, rhs_cond);
        Self::push_visit(stack, lhs, conditional);
    }

    /// Schedules `if`, `while`, `repeat`, `for`, `break`, and `next` nodes onto `stack`.
    ///
    /// # Arguments
    /// * `kind` - Control-flow [`ExprKind`] node.
    /// * `conditional` - Enclosing conditional flag.
    /// * `stack` - LIFO task stack.
    fn expand_cf_visit_task(
        &mut self,
        kind: &ExprKind,
        conditional: bool,
        stack: &mut Vec<DemandTask>,
    ) {
        if let ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } = kind
        {
            if let Some(eb) = else_branch {
                Self::push_visit(stack, *eb, true);
            }
            Self::push_visit(stack, *then_branch, true);
            Self::push_visit(stack, *cond, conditional);
        } else if let ExprKind::While { cond, body } = kind {
            Self::push_visit(stack, *body, true);
            Self::push_visit(stack, *cond, conditional);
        } else if let ExprKind::Repeat { body } = kind {
            Self::push_visit(stack, *body, true);
        } else if let ExprKind::For { var, iter, body } = kind {
            Self::push_visit(stack, *body, true);
            stack.push(DemandTask::ShadowLoopVar(*var));
            Self::push_visit(stack, *iter, conditional);
        } else {
            self.prior_effect = true;
        }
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
