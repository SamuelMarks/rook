// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Full AST semantic walker and `SemaModule` representation (`rook-sema::analyzer`).

/// Simple and complex canonical replacement assignment analysis.
mod assign_replacements;
/// Call resolution, `declare(...)` refinement, promise-elision proving, and builtin return-type inference.
mod calls_types;
/// Closure (`Lambda`), `{ ... }` block, `if`/`else`, and `for`-loop scope & dataflow walkers.
mod closures_cf;
/// Iterative formal-parameter strictness (`DemandClass`) and `substitute(...)` capture walker.
mod demand;
/// Core expression walker, standard-version gating, binary lattice rules, and replacement assignments.
mod expr_assign;

use crate::lattice::RTypeLattice;
use crate::purity::{
    FrameEscapeClass, GuardedPrimitive, PrimitiveGuardStatus, RecursionSummary, ScopePurity,
};
use crate::replacement::{CanonicalReplacement, ReplacementTempGen};
use crate::scope::{BindingCategory, ScopeGraph, ScopeKind, SymbolResolution};
use crate::strictness::{DemandClass, EffectSummary, PromiseEvalMode};
use rook_ast::{AstArena, AstModule, ExprKind};
use rook_core::{ArgId, BindingId, ExprId, ParamId, RLanguageVersion, ScopeId, SymbolId};
use rook_error::{RookError, RookResult};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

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

/// Bundled call-site context passed while scanning a function body for direct/tail self-recursion.
#[derive(Clone, Copy)]
struct CallRecursionSite {
    /// Enclosing function [`ScopeId`].
    fn_scope: ScopeId,
    /// Callee [`ExprId`].
    callee: ExprId,
    /// Whether this call sits in tail position.
    in_tail: bool,
    /// Optional assigned binding symbol naming `fn_scope`.
    self_sym: Option<SymbolId>,
}

/// Stateful AST walker building [`SemaModule`].
pub(crate) struct SemaBuilder<'arena, 'interner> {
    /// Read-only parsed [`AstArena`].
    pub(super) arena: &'arena AstArena,
    /// Mutable [`SymbolInterner`] for replacement `<fn><-` symbols and `"formula"`.
    pub(super) interner: &'interner mut SymbolInterner,
    /// Active R 4.0–4.6 language standard governing `base` symbol availability.
    pub(super) lang_version: RLanguageVersion,
    /// Constructed [`ScopeGraph`].
    pub(super) scopes: ScopeGraph,
    /// Compiler-internal replacement temporary generator.
    pub(super) temps: ReplacementTempGen,
    /// Pre-interned `"formula"` class symbol.
    pub(super) formula_sym: SymbolId,
    /// Active dataflow binding state (`BindingId -> RTypeLattice`).
    pub(super) flow_env: BTreeMap<BindingId, RTypeLattice>,
    /// Stack of piped LHS `(RTypeLattice, EffectSummary)` values for native `|>` RHS evaluation.
    pub(super) pipe_stack: Vec<(RTypeLattice, EffectSummary)>,
    /// Per-expression inferred [`RTypeLattice`].
    pub(super) expr_types: BTreeMap<ExprId, RTypeLattice>,
    /// Per-expression inferred [`EffectSummary`].
    pub(super) expr_effects: BTreeMap<ExprId, EffectSummary>,
    /// Per-expression lexical [`ScopeId`].
    pub(super) expr_scopes: BTreeMap<ExprId, ScopeId>,
    /// Variable and callable symbol resolutions.
    pub(super) symbol_resolutions: BTreeMap<ExprId, SymbolResolution>,
    /// Assignment target bindings.
    pub(super) assign_bindings: BTreeMap<ExprId, BindingId>,
    /// Complex replacement canonicalizations.
    pub(super) replacements: BTreeMap<ExprId, CanonicalReplacement>,
    /// Formal parameter demands.
    pub(super) param_demands: BTreeMap<ParamId, DemandClass>,
    /// Call-site argument `PromiseBox` bypass modes.
    pub(super) call_arg_modes: BTreeMap<ArgId, PromiseEvalMode>,
    /// Inferred return types of analyzed `ScopeKind::Function` scopes.
    pub(super) function_return_types: BTreeMap<ScopeId, RTypeLattice>,
    /// Ordered formal parameters per `ScopeKind::Function` scope.
    pub(super) function_params: BTreeMap<ScopeId, Vec<ParamId>>,
    /// Body [`ExprId`] recorded for each `ScopeKind::Function` scope.
    pub(super) function_bodies: BTreeMap<ScopeId, ExprId>,
    /// Finite `i32` constants recorded during literal analysis (`ExprKind::Integer`).
    pub(super) const_ints: BTreeMap<ExprId, i32>,
    /// Direct identifier symbols recorded during `ExprKind::Ident` analysis.
    pub(super) ident_syms: BTreeMap<ExprId, SymbolId>,
    /// Pending LHS symbol for an immediate `sym <- function(...)` assignment.
    pub(super) pending_lambda_name: Option<SymbolId>,
    /// Active stack of `(fn_scope, self_symbol)` pairs while analyzing self-named lambdas.
    pub(super) active_self_lambdas: Vec<(ScopeId, SymbolId)>,
    /// Accumulated [`FrameEscapeClass`] flags per frame [`ScopeId`].
    pub(super) frame_escape_flags: BTreeMap<ScopeId, FrameEscapeClass>,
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

    /// Joins `cls` into the [`FrameEscapeClass`] summary of `scope`'s owning frame.
    ///
    /// # Arguments
    /// * `scope` - Lexical [`ScopeId`] where the escaping construct occurred.
    /// * `cls` - Escape classification to join into the owning frame.
    pub(super) fn mark_frame_escape(&mut self, scope: ScopeId, cls: FrameEscapeClass) {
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
                    let site = CallRecursionSite {
                        fn_scope,
                        callee: *callee,
                        in_tail,
                        self_sym,
                    };
                    self.inspect_call_recursion(site, args, &mut summary, &mut work);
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
    /// * `site` - [`CallRecursionSite`] carrying enclosing function, callee, tail flag, and self symbol.
    /// * `args` - Call argument handles.
    /// * `summary` - Mutable [`RecursionSummary`] accumulator.
    /// * `work` - Iterative expression worklist.
    fn inspect_call_recursion(
        &self,
        site: CallRecursionSite,
        args: &[ArgId],
        summary: &mut RecursionSummary,
        work: &mut Vec<(ExprId, bool)>,
    ) {
        let callee_sym = self
            .arena
            .expr(site.callee)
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
            if cname == "return" && !self.frame_shadows_callable(site.fn_scope, sym) {
                self.push_arg_values(args, args.len() == 1, work);
                return;
            }
            let is_self = site.self_sym == Some(sym)
                || (cname == "Recall" && !self.frame_shadows_callable(site.fn_scope, sym));
            if is_self {
                summary.has_direct_self_call = true;
                if site.in_tail {
                    summary.has_tail_self_call = true;
                }
            }
        }

        work.push((site.callee, false));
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
