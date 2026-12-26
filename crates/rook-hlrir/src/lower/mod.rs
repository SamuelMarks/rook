// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Semantic AST (`Resolved<SemaModule>`) to High-Level R IR (`Verified<HlModule>`) lowering (`rook-hlrir::lower`).
//!
//! Translates R 4.x expressions analyzed by `rook-sema` into whole-vector SSA `HLRIR`:
//! - Closed lexical bindings lower directly to SSA [`ValId`]s threaded as `iter_args` through
//!   `hlrir.scf.if`, `hlrir.scf.for`, and `hlrir.scf.while`.
//! - `DynamicNseEscape` frames and `<<-` super-assignments materialize `!hlrir.env` frames.
//! - Vectorized unclassed operators and math intrinsics lower to `hlrir.elemental` regions.
//! - Lazy call arguments lower to `hlrir.promise.create` / `hlrir.promise.force`.
//! - Complex LHS replacements lower via `rook-sema`'s [`rook_sema::CanonicalReplacement`] plan.

/// Member, subset, direct/indirect call, and unshadowed `base` builtin lowering.
mod calls_builtins;
/// Structured control-flow (`hlrir.scf.if`, `hlrir.scf.for`, `hlrir.scf.while`) lowering.
mod control_flow;
/// Per-function SSA context, lexical binding / `!hlrir.env` slots, closures, promises, and replacements.
mod func_ctx;
/// Expression dispatch, elemental unary/binary operators, short-circuit logic, and `%|%`.
mod stmts_exprs;

use crate::ir::{HlBlockParam, HlModule, HlOp, HlScalar, HlType, ValId};
use crate::verify::verify_hlrir;
use func_ctx::FuncLowerCtx;
use rook_ast::{ArgNode, ExprKind};
use rook_core::{
    ArgId, BindingId, BytePos, ExprId, FileId, FuncId, ParamId, RegionId, Resolved, ScopeId, Span,
    StmtId, SymbolId, Unverified, Verified,
};
use rook_error::{RookError, RookResult};
use rook_sema::{
    BindingOrigin, DemandClass, NaState, RDataType, RTypeLattice, ScopeKind, SemaModule,
};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Lowers a semantically resolved [`SemaModule`] into a verified [`HlModule`].
///
/// # Arguments
/// * `resolved` - [`Resolved<SemaModule>`] produced by `rook-sema`.
/// * `interner` - Mutable [`SymbolInterner`] interning synthesized IR helper symbols (`"main"`, etc.).
///
/// # Returns
/// Typestate-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates AST/sema handle lookup, interner capacity, or `HlVerifier` errors.
pub fn lower_sema_module(
    resolved: &Resolved<SemaModule>,
    interner: &mut SymbolInterner,
) -> RookResult<Verified<HlModule>> {
    let sema = resolved.inner();
    let mut ctx = ModuleLowerer::new(sema, interner);
    ctx.lower_all();
    if let Some(err) = ctx.err {
        return Err(err);
    }
    verify_hlrir(Unverified::new(ctx.module))
}

/// Pre-computed metadata for a lowered lambda function (`ScopeKind::Function`).
#[derive(Clone)]
pub(super) struct LambdaPlan {
    /// Assigned `HLRIR` [`FuncId`].
    pub(super) func_id: FuncId,
    /// `rook-sema` function [`ScopeId`].
    pub(super) fn_scope: ScopeId,
    /// Originating `ExprKind::Lambda` [`ExprId`].
    pub(super) lambda_expr: ExprId,
    /// Optional single-assignment symbol naming this function for direct self-recursion.
    pub(super) self_sym: Option<SymbolId>,
    /// Ordered formal parameter `(ParamId, BindingId, is_lazy_promise, RTypeLattice)` descriptors.
    pub(super) params: Vec<(ParamId, BindingId, bool, RTypeLattice)>,
    /// Ordered captured outer [`BindingId`]s appended after formal parameters.
    pub(super) captures: Vec<BindingId>,
}

/// SSA slot representation for a lexical [`BindingId`] inside a function lowering context.
#[derive(Clone, Copy)]
pub(super) enum SsaSlot {
    /// Eagerly evaluated `!hlrir.tensor<...>` [`ValId`].
    Eager(
        /// Eager tensor [`ValId`].
        ValId,
    ),
    /// Unforced formal parameter `!hlrir.promise<...>` [`ValId`].
    LazyPromise(
        /// Lazy promise [`ValId`].
        ValId,
    ),
}

impl SsaSlot {
    /// Returns the underlying SSA [`ValId`] stored in this slot.
    ///
    /// # Returns
    /// Stored [`ValId`].
    pub(super) const fn val(self) -> ValId {
        match self {
            Self::Eager(v) | Self::LazyPromise(v) => v,
        }
    }
}

/// Module-wide lowering orchestrator owning the destination [`HlModule`] and sticky error slot.
pub(super) struct ModuleLowerer<'a> {
    /// Source [`SemaModule`].
    pub(super) sema: &'a SemaModule,
    /// Mutable [`SymbolInterner`].
    pub(super) interner: &'a mut SymbolInterner,
    /// Output [`HlModule`] under construction.
    pub(super) module: HlModule,
    /// Pre-registered lambda plans keyed by `ExprKind::Lambda` [`ExprId`].
    pub(super) lambdas_by_expr: BTreeMap<ExprId, LambdaPlan>,
    /// Pre-registered lambda plans keyed by `ScopeKind::Function` [`ScopeId`].
    pub(super) lambdas_by_scope: BTreeMap<ScopeId, LambdaPlan>,
    /// Sticky first [`RookError`] encountered during arena or interner operations.
    pub(super) err: Option<RookError>,
}

impl<'a> ModuleLowerer<'a> {
    /// Initializes [`ModuleLowerer`] and pre-assigns deterministic [`FuncId`]s for `@main` and all lambdas.
    ///
    /// # Arguments
    /// * `sema` - Resolved [`SemaModule`].
    /// * `interner` - Mutable [`SymbolInterner`].
    ///
    /// # Returns
    /// Initialized [`ModuleLowerer`].
    fn new(sema: &'a SemaModule, interner: &'a mut SymbolInterner) -> Self {
        let mut lowerer = Self {
            sema,
            interner,
            module: HlModule::new(),
            lambdas_by_expr: BTreeMap::new(),
            lambdas_by_scope: BTreeMap::new(),
            err: None,
        };
        let placeholder_reg = RegionId::MIN;
        let main_sym = lowerer.intern("main");
        let global_scope = sema.scopes.global_scope();
        let main_purity = sema.scopes.purity_of(global_scope);
        let _main_fid =
            lowerer
                .module
                .alloc_func(main_sym, HlType::any_tensor(), main_purity, placeholder_reg);

        let mut self_syms: BTreeMap<ScopeId, SymbolId> = BTreeMap::new();
        for b in sema.scopes.bindings() {
            if b.write_count == 1
                && let Some(fn_scope) = b.known_lambda_scope
            {
                let shadowed = sema
                    .scopes
                    .scopes()
                    .get(fn_scope.zero_index())
                    .is_some_and(|s| s.bindings.contains_key(&b.name));
                if !shadowed {
                    self_syms.insert(fn_scope, b.name);
                }
            }
        }

        for scope_node in sema.scopes.scopes() {
            if let ScopeKind::Function { expr: lambda_expr } = scope_node.kind {
                let fn_name = lowerer.intern(&format!("lambda_{}", scope_node.id.raw()));
                let ret_lat = sema
                    .function_return_types
                    .get(&scope_node.id)
                    .cloned()
                    .unwrap_or_else(RTypeLattice::top_any);
                let fid = lowerer.module.alloc_func(
                    fn_name,
                    HlType::Tensor(ret_lat),
                    scope_node.purity,
                    placeholder_reg,
                );
                let pids = sema
                    .function_params
                    .get(&scope_node.id)
                    .cloned()
                    .unwrap_or_default();
                let mut params = Vec::with_capacity(pids.len());
                for pid in pids {
                    let demand = sema
                        .param_demands
                        .get(&pid)
                        .copied()
                        .unwrap_or(DemandClass::ConditionallyForced);
                    let is_lazy = matches!(
                        demand,
                        DemandClass::ConditionallyForced
                            | DemandClass::NeverForced
                            | DemandClass::CapturedBySubstitute
                    );
                    let bid = Self::find_param_binding(sema, scope_node.id, pid);
                    params.push((pid, bid, is_lazy, RTypeLattice::top_any()));
                }
                let captures: Vec<BindingId> =
                    scope_node.captured_upvalues.iter().copied().collect();
                let plan = LambdaPlan {
                    func_id: fid,
                    fn_scope: scope_node.id,
                    lambda_expr,
                    self_sym: self_syms.get(&scope_node.id).copied(),
                    params,
                    captures,
                };
                lowerer.lambdas_by_expr.insert(lambda_expr, plan.clone());
                lowerer.lambdas_by_scope.insert(scope_node.id, plan);
            }
        }
        lowerer
    }

    /// Records the first [`RookError`] encountered during lowering.
    ///
    /// # Arguments
    /// * `e` - [`RookError`] to retain if none was previously recorded.
    fn record_err(&mut self, e: RookError) {
        let _ = self.err.get_or_insert(e);
    }

    /// Interns `text` into `self.interner`, recording any capacity [`RookError`].
    ///
    /// # Arguments
    /// * `text` - UTF-8 symbol text.
    ///
    /// # Returns
    /// Interned [`SymbolId`] (or `SymbolId::MIN` on recorded error).
    pub(super) fn intern(&mut self, text: &str) -> SymbolId {
        match self.interner.intern(text) {
            Ok(sym) => sym,
            Err(e) => {
                self.record_err(e);
                SymbolId::MIN
            }
        }
    }

    /// Resolves `sym` via `self.interner`, recording any lookup [`RookError`].
    ///
    /// # Arguments
    /// * `sym` - [`SymbolId`] to resolve.
    ///
    /// # Returns
    /// Owned string (empty on recorded error).
    pub(super) fn resolve_sym(&mut self, sym: SymbolId) -> String {
        match self.interner.resolve(sym) {
            Ok(s) => s.to_owned(),
            Err(e) => {
                self.record_err(e);
                String::new()
            }
        }
    }

    /// Fetches `(ExprKind, Span)` for `id` from `self.sema.ast.arena`, recording any lookup error.
    ///
    /// # Arguments
    /// * `id` - Target [`ExprId`].
    ///
    /// # Returns
    /// `(ExprKind, Span)`.
    pub(super) fn expr_node(&mut self, id: ExprId) -> (ExprKind, Span) {
        match self.sema.ast.arena.expr(id) {
            Ok(n) => (n.kind.clone(), n.span),
            Err(e) => {
                self.record_err(e);
                (ExprKind::Null, Span::point(FileId::MIN, BytePos::ZERO))
            }
        }
    }

    /// Fetches an [`ArgNode`] from `self.sema.ast.arena`, recording any lookup error.
    ///
    /// # Arguments
    /// * `id` - Target [`ArgId`].
    ///
    /// # Returns
    /// Copied [`ArgNode`].
    pub(super) fn arg_node(&mut self, id: ArgId) -> ArgNode {
        match self.sema.ast.arena.arg(id) {
            Ok(n) => *n,
            Err(e) => {
                self.record_err(e);
                ArgNode {
                    label: None,
                    value: None,
                    span: Span::point(FileId::MIN, BytePos::ZERO),
                }
            }
        }
    }

    /// Fetches the root [`ExprId`] of `StmtId` from `self.sema.ast.arena`.
    ///
    /// # Arguments
    /// * `id` - Target [`StmtId`].
    ///
    /// # Returns
    /// Root [`ExprId`].
    pub(super) fn stmt_expr(&mut self, id: StmtId) -> ExprId {
        match self.sema.ast.arena.stmt(id) {
            Ok(s) => s.expr,
            Err(e) => {
                self.record_err(e);
                ExprId::MIN
            }
        }
    }

    /// Fetches `(name, origin, known_lambda_scope)` for `BindingId` from `self.sema.scopes`.
    ///
    /// # Arguments
    /// * `id` - Target [`BindingId`].
    ///
    /// # Returns
    /// `(SymbolId, BindingOrigin, Option<ScopeId>)`.
    pub(super) fn binding_meta(
        &mut self,
        id: BindingId,
    ) -> (SymbolId, BindingOrigin, Option<ScopeId>) {
        match self.sema.scopes.binding(id) {
            Ok(b) => (b.name, b.origin, b.known_lambda_scope),
            Err(e) => {
                self.record_err(e);
                (SymbolId::MIN, BindingOrigin::BaseBuiltin, None)
            }
        }
    }

    /// Locates the [`BindingId`] owning `ParamId` inside `fn_scope`.
    ///
    /// # Arguments
    /// * `sema` - [`SemaModule`].
    /// * `fn_scope` - Function [`ScopeId`].
    /// * `pid` - Target [`ParamId`].
    ///
    /// # Returns
    /// Resolved [`BindingId`].
    fn find_param_binding(sema: &SemaModule, fn_scope: ScopeId, pid: ParamId) -> BindingId {
        sema.scopes
            .bindings()
            .iter()
            .find(|b| {
                b.scope == fn_scope && matches!(b.origin, BindingOrigin::Parameter(p) if p == pid)
            })
            .map_or(BindingId::MIN, |b| b.id)
    }

    /// Lowers `@main` and every pre-registered lambda function body.
    fn lower_all(&mut self) {
        self.lower_main();
        let plans: Vec<LambdaPlan> = self.lambdas_by_expr.values().cloned().collect();
        for plan in plans {
            self.lower_lambda(&plan);
        }
    }

    /// Lowers top-level module statements into `#fn1` (`"main"`).
    fn lower_main(&mut self) {
        let global_scope = self.sema.scopes.global_scope();
        let purity = self.sema.scopes.purity_of(global_scope);
        let entry_bb = self.module.alloc_block(Vec::new());
        let top_ids: Vec<StmtId> = self.sema.ast.top_stmts.clone();
        let top_exprs: Vec<ExprId> = top_ids.into_iter().map(|sid| self.stmt_expr(sid)).collect();
        let mut fctx = FuncLowerCtx::new(self, global_scope, purity, entry_bb);

        let mut last_val = None;
        let mut last_ty = HlType::scalar_tensor(RDataType::Null, NaState::GuaranteedNoNa);
        for expr_id in top_exprs {
            let (v, ty) = fctx.lower_expr(expr_id);
            last_val = Some(v);
            last_ty = ty;
        }
        let ret_val = last_val.unwrap_or_else(|| fctx.emit_const_scalar(HlScalar::Null, None));
        fctx.emit_no_result(HlOp::Return { value: ret_val }, None);
        let body_reg = fctx.finish_region();
        self.module.update_func(FuncId::MIN, |main_fn| {
            main_fn.return_type = last_ty;
            main_fn.body = body_reg;
        });
    }

    /// Lowers a single `ExprKind::Lambda` body into its pre-allocated [`crate::ir::HlFunc`].
    ///
    /// # Arguments
    /// * `plan` - Pre-registered [`LambdaPlan`].
    fn lower_lambda(&mut self, plan: &LambdaPlan) {
        let purity = self.sema.scopes.purity_of(plan.fn_scope);
        let mut block_params = Vec::new();
        let mut initial_slots = Vec::new();

        for &(_pid, bid, is_lazy, ref lat) in &plan.params {
            let v = self.module.fresh_val();
            let ty = if is_lazy {
                HlType::Promise(lat.clone())
            } else {
                HlType::Tensor(lat.clone())
            };
            block_params.push(HlBlockParam {
                val: v,
                ty: ty.clone(),
            });
            let slot = if is_lazy {
                SsaSlot::LazyPromise(v)
            } else {
                SsaSlot::Eager(v)
            };
            initial_slots.push((bid, slot, ty, lat.clone()));
        }
        for &cap_bid in &plan.captures {
            let v = self.module.fresh_val();
            let lat = RTypeLattice::top_any();
            let ty = HlType::Tensor(lat.clone());
            block_params.push(HlBlockParam {
                val: v,
                ty: ty.clone(),
            });
            initial_slots.push((cap_bid, SsaSlot::Eager(v), ty, lat));
        }

        let body = if let ExprKind::Lambda { body, .. } = self.expr_node(plan.lambda_expr).0 {
            body
        } else {
            ExprId::MIN
        };
        let entry_bb = self.module.alloc_block(block_params);
        let mut fctx = FuncLowerCtx::new(self, plan.fn_scope, purity, entry_bb);
        for (bid, slot, ty, lat) in initial_slots {
            fctx.register_initial_param(bid, slot, ty, lat);
        }

        let (ret_val, ret_ty) = fctx.lower_expr(body);
        fctx.emit_no_result(HlOp::Return { value: ret_val }, None);
        let body_reg = fctx.finish_region();
        self.module.update_func(plan.func_id, |fn_node| {
            fn_node.return_type = ret_ty;
            fn_node.body = body_reg;
        });
    }
}
