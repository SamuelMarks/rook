// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Call resolution, `declare(...)` static refinement, `PromiseEvalMode` proving, and `base`
//! builtin signature lattice inference (`rook-sema::analyzer::calls_types`).

use super::SemaBuilder;
use crate::lattice::{CowState, NaState, ObjectState, RDataType, RTypeLattice, ShapeState};
use crate::purity::{BaseBuiltinClass, FrameEscapeClass, ScopePurity, classify_base_symbol};
use crate::scope::{BindingOrigin, ScopeKind, SymbolLookup, SymbolResolution};
use crate::strictness::{DemandClass, EffectSummary, PromiseEvalMode, decide_promise_eval};
use rook_ast::{ArgLabel, ExprKind, MemberField};
use rook_core::{ArgId, DimExtent, ExprId, Rank, ScopeId, SymbolId};
use rook_error::RookResult;

/// Pre-inspected metadata for a single call-site argument slot.
#[derive(Clone)]
pub(super) struct EvaluatedArg {
    /// Call-site [`ArgId`].
    pub(super) arg_id: ArgId,
    /// Optional argument label (`tag = ...`).
    pub(super) label: Option<ArgLabel>,
    /// Analyzed [`RTypeLattice`] (`None` for missing/empty slots `f(1, , 3)`).
    pub(super) ty: Option<RTypeLattice>,
    /// Analyzed [`EffectSummary`] (`PureNoError` for empty slots).
    pub(super) eff: EffectSummary,
    /// Direct identifier symbol when the argument is `ExprKind::Ident`.
    pub(super) ident_sym: Option<SymbolId>,
    /// Non-negative integer literal value when the argument is a non-negative `ExprKind::Integer`.
    pub(super) non_neg_int: Option<u64>,
}

/// Bundled call-site argument slice passed to call classifiers.
struct EvaluatedCallArgs<'a> {
    /// Ordered inspected arguments.
    items: &'a [EvaluatedArg],
    /// Combined [`EffectSummary`] of callee and arguments.
    combined_eff: EffectSummary,
}

impl SemaBuilder<'_, '_> {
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
    pub(super) fn analyze_call(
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
            let Some(ArgLabel::Ident { sym: var_sym, .. }) = arg_node.label else {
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
}
