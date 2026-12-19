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

use crate::ir::{
    HlArithOp, HlBlockParam, HlCallee, HlMathOp, HlModule, HlOp, HlReduceKind, HlScalar,
    HlSubsetKind, HlType, HlUnaryOp, ValId,
};
use crate::verify::verify_hlrir;
use rook_ast::{
    ArgLabel, ArgNode, AssignOp, BinaryOp, ExprKind, MemberField, ParamName, SubsetKind, UnaryOp,
};
use rook_core::{
    ArgId, BindingId, BlockId, BytePos, ExprId, FileId, FuncId, InternedStr, ParamId, RComplex,
    RDouble, RInteger, RLogical, RegionId, Resolved, ScopeId, Span, StmtId, SymbolId, Unverified,
    Verified,
};
use rook_error::{RookError, RookResult};
use rook_sema::{
    BindingOrigin, CanonicalReplacement, CowState, DemandClass, NaState, ObjectState,
    PrimitiveGuardStatus, RDataType, RTypeLattice, ReplacementAccessor, ReplacementTempId,
    ScopeKind, ScopePurity, SemaModule, ShapeState, SymbolResolution,
};
use rook_source::SymbolInterner;
use std::collections::{BTreeMap, BTreeSet};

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
struct LambdaPlan {
    /// Assigned `HLRIR` [`FuncId`].
    func_id: FuncId,
    /// `rook-sema` function [`ScopeId`].
    fn_scope: ScopeId,
    /// Originating `ExprKind::Lambda` [`ExprId`].
    lambda_expr: ExprId,
    /// Optional single-assignment symbol naming this function for direct self-recursion.
    self_sym: Option<SymbolId>,
    /// Ordered formal parameter `(ParamId, BindingId, is_lazy_promise, RTypeLattice)` descriptors.
    params: Vec<(ParamId, BindingId, bool, RTypeLattice)>,
    /// Ordered captured outer [`BindingId`]s appended after formal parameters.
    captures: Vec<BindingId>,
}

/// SSA slot representation for a lexical [`BindingId`] inside a function lowering context.
#[derive(Clone, Copy)]
enum SsaSlot {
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
    const fn val(self) -> ValId {
        match self {
            Self::Eager(v) | Self::LazyPromise(v) => v,
        }
    }
}

/// Module-wide lowering orchestrator owning the destination [`HlModule`] and sticky error slot.
struct ModuleLowerer<'a> {
    /// Source [`SemaModule`].
    sema: &'a SemaModule,
    /// Mutable [`SymbolInterner`].
    interner: &'a mut SymbolInterner,
    /// Output [`HlModule`] under construction.
    module: HlModule,
    /// Pre-registered lambda plans keyed by `ExprKind::Lambda` [`ExprId`].
    lambdas_by_expr: BTreeMap<ExprId, LambdaPlan>,
    /// Pre-registered lambda plans keyed by `ScopeKind::Function` [`ScopeId`].
    lambdas_by_scope: BTreeMap<ScopeId, LambdaPlan>,
    /// Sticky first [`RookError`] encountered during arena or interner operations.
    err: Option<RookError>,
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
    fn intern(&mut self, text: &str) -> SymbolId {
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
    fn resolve_sym(&mut self, sym: SymbolId) -> String {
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
    fn expr_node(&mut self, id: ExprId) -> (ExprKind, Span) {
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
    fn arg_node(&mut self, id: ArgId) -> ArgNode {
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
    fn stmt_expr(&mut self, id: StmtId) -> ExprId {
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
    fn binding_meta(&mut self, id: BindingId) -> (SymbolId, BindingOrigin, Option<ScopeId>) {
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

    /// Lowers a single `ExprKind::Lambda` body into its pre-allocated [`HlFunc`].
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

/// Per-function/per-region SSA builder lowering resolved AST expressions into basic blocks.
struct FuncLowerCtx<'m, 'a> {
    /// Parent [`ModuleLowerer`].
    ml: &'m mut ModuleLowerer<'a>,
    /// Owning function/global [`ScopeId`].
    frame_scope: ScopeId,
    /// Current active [`BlockId`].
    cur_bb: BlockId,
    /// Ordered blocks accumulated for the current region.
    region_blocks: Vec<BlockId>,
    /// Materialized `!hlrir.env` [`ValId`] when `purity == ScopePurity::DynamicNseEscape` (or on demand).
    env_val: Option<ValId>,
    /// Active SSA bindings (`BindingId -> (SsaSlot, HlType)`).
    ssa_vars: BTreeMap<BindingId, (SsaSlot, HlType)>,
    /// Active `_` pipe placeholder stack `(ValId, HlType)`.
    pipe_vals: Vec<(ValId, HlType)>,
}

impl<'m, 'a> FuncLowerCtx<'m, 'a> {
    /// Creates a new [`FuncLowerCtx`] positioned at `entry_bb`.
    ///
    /// # Arguments
    /// * `ml` - Parent [`ModuleLowerer`].
    /// * `frame_scope` - Function or global [`ScopeId`].
    /// * `purity` - [`ScopePurity`] of `frame_scope`.
    /// * `entry_bb` - Entry [`BlockId`].
    ///
    /// # Returns
    /// Initialized [`FuncLowerCtx`].
    fn new(
        ml: &'m mut ModuleLowerer<'a>,
        frame_scope: ScopeId,
        purity: ScopePurity,
        entry_bb: BlockId,
    ) -> Self {
        let mut ctx = Self {
            ml,
            frame_scope,
            cur_bb: entry_bb,
            region_blocks: vec![entry_bb],
            env_val: None,
            ssa_vars: BTreeMap::new(),
            pipe_vals: Vec::new(),
        };
        if purity == ScopePurity::DynamicNseEscape {
            let env = ctx.emit_one(HlType::Env, HlOp::EnvAlloc, None);
            ctx.env_val = Some(env);
        }
        ctx
    }

    /// Registers an entry formal parameter or captured upvalue in `self.ssa_vars` (and `env_val` if NSE).
    ///
    /// # Arguments
    /// * `bid` - Parameter/upvalue [`BindingId`].
    /// * `slot` - Initial [`SsaSlot`].
    /// * `ty` - Parameter [`HlType`].
    /// * `inner_lat` - Underlying value [`RTypeLattice`].
    fn register_initial_param(
        &mut self,
        bid: BindingId,
        slot: SsaSlot,
        ty: HlType,
        inner_lat: RTypeLattice,
    ) {
        if let Some(env) = self.env_val {
            let sym = self.ml.binding_meta(bid).0;
            let eager_val = match slot {
                SsaSlot::Eager(v) => v,
                SsaSlot::LazyPromise(pv) => self.emit_one(
                    HlType::Tensor(inner_lat),
                    HlOp::PromiseForce { promise: pv },
                    None,
                ),
            };
            self.emit_no_result(
                HlOp::EnvStore {
                    env,
                    sym,
                    value: eager_val,
                    is_super: false,
                },
                None,
            );
        } else {
            self.ssa_vars.insert(bid, (slot, ty));
        }
    }

    /// Finalizes `self.region_blocks` into an [`crate::ir::HlRegion`] in `self.ml.module`.
    ///
    /// # Returns
    /// Allocated [`RegionId`].
    fn finish_region(self) -> RegionId {
        self.ml.module.alloc_region(self.region_blocks)
    }

    /// Emits a 1-result instruction into `self.cur_bb`.
    ///
    /// # Arguments
    /// * `ty` - Result [`HlType`].
    /// * `op` - [`HlOp`] payload.
    /// * `span` - Optional source [`Span`].
    ///
    /// # Returns
    /// Freshly defined result [`ValId`].
    fn emit_one(&mut self, ty: HlType, op: HlOp, span: Option<Span>) -> ValId {
        let v = self.ml.module.fresh_val();
        let inst_id = self.ml.module.alloc_inst(vec![(v, ty)], op, span);
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        v
    }

    /// Emits a 0-result instruction (e.g., terminator or `EnvStore`) into `self.cur_bb`.
    ///
    /// # Arguments
    /// * `op` - [`HlOp`] payload.
    /// * `span` - Optional source [`Span`].
    fn emit_no_result(&mut self, op: HlOp, span: Option<Span>) {
        let inst_id = self.ml.module.alloc_inst(Vec::new(), op, span);
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
    }

    /// Emits a `ConstScalar` instruction inferring its exact scalar [`HlType`].
    ///
    /// # Arguments
    /// * `scalar` - [`HlScalar`] constant.
    /// * `span` - Optional source [`Span`].
    ///
    /// # Returns
    /// Defined [`ValId`].
    fn emit_const_scalar(&mut self, scalar: HlScalar, span: Option<Span>) -> ValId {
        let (dt, na) = scalar.lattice_type_and_na();
        self.emit_one(
            HlType::scalar_tensor(dt, na),
            HlOp::ConstScalar(scalar),
            span,
        )
    }

    /// Ensures a `!hlrir.env` handle exists in `self.env_val` (allocating one at the region entry header).
    ///
    /// # Returns
    /// Active `!hlrir.env` [`ValId`].
    fn ensure_env(&mut self) -> ValId {
        if let Some(e) = self.env_val {
            return e;
        }
        let e = self.ml.module.fresh_val();
        let inst_id = self
            .ml
            .module
            .alloc_inst(vec![(e, HlType::Env)], HlOp::EnvAlloc, None);
        let entry_bb = self.region_blocks.first().copied().unwrap_or(self.cur_bb);
        self.ml.module.prepend_inst_to_block(entry_bb, inst_id);
        self.env_val = Some(e);
        e
    }

    /// Looks up the inferred [`RTypeLattice`] for `expr` from `rook-sema` (defaulting to `top_any`).
    ///
    /// # Arguments
    /// * `expr` - Target [`ExprId`].
    ///
    /// # Returns
    /// Cloned [`RTypeLattice`].
    fn expr_lattice(&self, expr: ExprId) -> RTypeLattice {
        self.ml
            .sema
            .expr_type(expr)
            .cloned()
            .unwrap_or_else(|_| RTypeLattice::top_any())
    }

    /// Lowers `expr` into `self.cur_bb` and returns `(ValId, HlType)`.
    ///
    /// # Arguments
    /// * `expr` - AST [`ExprId`] to lower.
    ///
    /// # Returns
    /// `(result_val, result_type)`.
    fn lower_expr(&mut self, expr: ExprId) -> (ValId, HlType) {
        let (kind, node_span) = self.ml.expr_node(expr);
        let lat = self.expr_lattice(expr);
        let sp = Some(node_span);

        match kind {
            ExprKind::Null | ExprKind::Break | ExprKind::Next => {
                self.lower_scalar_lit(HlScalar::Null, sp)
            }
            ExprKind::Logical(v) => self.lower_scalar_lit(HlScalar::Logical(v), sp),
            ExprKind::Integer(v) => self.lower_scalar_lit(HlScalar::Int(v), sp),
            ExprKind::Double(v) => self.lower_scalar_lit(HlScalar::Double(v), sp),
            ExprKind::ComplexImag(im) => {
                self.lower_scalar_lit(HlScalar::Complex(RComplex::new(RDouble::ZERO, im)), sp)
            }
            ExprKind::NaComplex => self.lower_scalar_lit(HlScalar::Complex(RComplex::NA), sp),
            ExprKind::NaCharacter => self.lower_scalar_lit(HlScalar::Str(InternedStr::Na), sp),
            ExprKind::String(sym) => {
                self.lower_scalar_lit(HlScalar::Str(InternedStr::Present(sym)), sp)
            }
            ExprKind::Ident { sym, .. } => self.lower_ident_read(expr, sym, lat, sp),
            ExprKind::Ellipsis => {
                let sym = self.ml.intern("...");
                self.lower_ident_read(expr, sym, lat, sp)
            }
            ExprKind::DotDotN(n) => {
                let sym = self.ml.intern(&format!("..{n}"));
                self.lower_ident_read(expr, sym, lat, sp)
            }
            ExprKind::Placeholder => self
                .pipe_vals
                .last()
                .cloned()
                .unwrap_or_else(|| self.lower_scalar_lit(HlScalar::Null, sp)),
            ExprKind::Unary { op, operand } => self.lower_unary(op, operand, &lat, sp),
            ExprKind::Binary { op, lhs, rhs } => self.lower_binary(op, lhs, rhs, lat, sp),
            ExprKind::Pipe { lhs, rhs } => {
                let lhs_pair = self.lower_expr(lhs);
                self.pipe_vals.push(lhs_pair);
                let out = self.lower_expr(rhs);
                let _ = self.pipe_vals.pop();
                out
            }
            ExprKind::Assign { op, lhs, rhs } => self.lower_assign(expr, op, lhs, rhs, sp),
            ExprKind::Namespace { pkg, member, .. } => self.lower_namespace_expr(pkg, member, sp),
            ExprKind::Member { base, field, .. } => self.lower_member_expr(base, field, lat, sp),
            ExprKind::Subset { base, kind, args } => {
                self.lower_subset_expr(base, kind, &args, lat, sp)
            }
            ExprKind::Call { callee, args } => self.lower_call_expr(callee, &args, &lat, sp),
            ExprKind::Lambda { .. } => self.lower_closure_create(expr, lat, sp),
            ExprKind::Block { stmts } => self.lower_block_stmts(&stmts, sp),
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => self.lower_scf_if(cond, then_branch, else_branch, lat, sp),
            ExprKind::For { var, iter, body } => self.lower_scf_for(expr, var, iter, body, sp),
            ExprKind::While { cond, body } => self.lower_scf_while(cond, body, sp),
            ExprKind::Repeat { body } => self.lower_scf_repeat(body, sp),
        }
    }

    /// Emits a literal [`HlScalar`] returning `(ValId, HlType)`.
    ///
    /// # Arguments
    /// * `scalar` - Constant payload.
    /// * `sp` - Source [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_scalar_lit(&mut self, scalar: HlScalar, sp: Option<Span>) -> (ValId, HlType) {
        let (dt, na) = scalar.lattice_type_and_na();
        let ty = HlType::scalar_tensor(dt, na);
        let v = self.emit_one(ty.clone(), HlOp::ConstScalar(scalar), sp);
        (v, ty)
    }

    /// Lowers a variable read via SSA slot (forcing lazy promises on demand) or `!hlrir.env`.
    ///
    /// # Arguments
    /// * `expr` - Identifier [`ExprId`].
    /// * `sym` - Variable [`SymbolId`].
    /// * `lat` - Inferred [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_ident_read(
        &mut self,
        expr: ExprId,
        sym: SymbolId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let out_ty = HlType::Tensor(lat);
        if let Some(bid) = self
            .ml
            .sema
            .symbol_resolutions
            .get(&expr)
            .and_then(rook_sema::SymbolResolution::primary_binding)
            && let Some((slot, slot_ty)) = self.ssa_vars.get(&bid).cloned()
        {
            return match slot {
                SsaSlot::Eager(v) => (v, slot_ty),
                SsaSlot::LazyPromise(pv) => {
                    let forced =
                        self.emit_one(out_ty.clone(), HlOp::PromiseForce { promise: pv }, sp);
                    self.ssa_vars
                        .insert(bid, (SsaSlot::Eager(forced), out_ty.clone()));
                    (forced, out_ty)
                }
            };
        }
        let env = self.ensure_env();
        let v = self.emit_one(out_ty.clone(), HlOp::EnvLoad { env, sym }, sp);
        (v, out_ty)
    }

    /// Lowers unary operators (`+`, `-`, `!`, `~`, `?`) into scalar, `hlrir.elemental`, or builtin calls.
    ///
    /// # Arguments
    /// * `op` - [`UnaryOp`].
    /// * `operand` - Operand [`ExprId`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: ExprId,
        lat: &RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (in_val, in_ty) = self.lower_expr(operand);
        let out_ty = HlType::Tensor(lat.clone());
        let mapped = match op {
            UnaryOp::Plus => Some(HlUnaryOp::Plus),
            UnaryOp::Minus => Some(HlUnaryOp::Neg),
            UnaryOp::Not => Some(HlUnaryOp::Not),
            UnaryOp::Formula | UnaryOp::Help => None,
        };
        let in_unclassed = in_ty
            .as_tensor()
            .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);
        if let Some(uop) = mapped
            && in_unclassed
        {
            if matches!(lat.shape, ShapeState::Scalar) {
                let v = self.emit_one(
                    out_ty.clone(),
                    HlOp::Unary {
                        op: uop,
                        input: in_val,
                    },
                    sp,
                );
                return (v, out_ty);
            }
            return self.emit_unary_elemental(in_val, out_ty, sp, |b_ctx, elem_v, elem_ty| {
                b_ctx.emit_one(
                    elem_ty,
                    HlOp::Unary {
                        op: uop,
                        input: elem_v,
                    },
                    sp,
                )
            });
        }
        let sym = self.ml.intern(op.as_str());
        if in_ty
            .as_tensor()
            .is_some_and(|t| matches!(t.object, ObjectState::KnownClass(_)))
        {
            let v = self.emit_one(
                out_ty.clone(),
                HlOp::DispatchS3 {
                    generic: sym,
                    args: vec![in_val],
                },
                sp,
            );
            return (v, out_ty);
        }
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Builtin(sym),
                args: vec![in_val],
            },
            sp,
        );
        (v, out_ty)
    }

    /// Emits a 1-input `hlrir.elemental` kernel wrapping `build_scalar`.
    ///
    /// # Arguments
    /// * `in_val` - Vector input [`ValId`].
    /// * `out_ty` - Elemental output [`HlType`].
    /// * `sp` - Optional [`Span`].
    /// * `build_scalar` - Callback building the scalar operation inside the elemental body.
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn emit_unary_elemental<F>(
        &mut self,
        in_val: ValId,
        out_ty: HlType,
        sp: Option<Span>,
        build_scalar: F,
    ) -> (ValId, HlType)
    where
        F: FnOnce(&mut Self, ValId, HlType) -> ValId,
    {
        let elem_dt = out_ty
            .as_tensor()
            .map_or(RDataType::AnySexp, |l| l.data_type);
        let elem_na = out_ty.as_tensor().map_or(NaState::MayContainNa, |l| l.na);
        let elem_ty = HlType::scalar_tensor(elem_dt, elem_na);

        let idx_val = self.ml.module.fresh_val();
        let body_bb = self.ml.module.alloc_block(vec![HlBlockParam {
            val: idx_val,
            ty: HlType::Index,
        }]);
        let saved_bb = self.cur_bb;
        self.cur_bb = body_bb;
        let elem_in = self.emit_one(
            elem_ty.clone(),
            HlOp::ElemAt {
                base: in_val,
                index: idx_val,
            },
            sp,
        );
        let res = build_scalar(self, elem_in, elem_ty);
        self.emit_no_result(HlOp::Yield { values: vec![res] }, sp);
        self.cur_bb = saved_bb;
        let body_reg = self.ml.module.alloc_region(vec![body_bb]);

        let out_v = self.emit_one(
            out_ty.clone(),
            HlOp::Elemental {
                inputs: vec![in_val],
                in_place_input: None,
                body: body_reg,
            },
            sp,
        );
        (out_v, out_ty)
    }

    /// Lowers binary operators (`:`, `%*%`, vectorized `hlrir.elemental`, short-circuit `&&`/`||`, S3 `Ops`).
    ///
    /// # Arguments
    /// * `op` - [`BinaryOp`].
    /// * `lhs` - LHS [`ExprId`].
    /// * `rhs` - RHS [`ExprId`].
    /// * `lat` - Inferred result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_binary(
        &mut self,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        if matches!(op, BinaryOp::LogicAnd | BinaryOp::LogicOr) {
            return self.lower_short_circuit_logic(op, lhs, rhs, lat, sp);
        }
        if let BinaryOp::Special(sym) = op
            && matches!(self.ml.resolve_sym(sym).as_str(), "%||%" | "%|%")
            && self.is_unshadowed(rook_sema::GuardedPrimitive::NullCoalesce)
        {
            return self.lower_null_coalesce(lhs, rhs, lat, sp);
        }
        let (lv, lty) = self.lower_expr(lhs);
        let (rv, rty) = self.lower_expr(rhs);
        let out_ty = HlType::Tensor(lat.clone());
        let both_unclassed = lty
            .as_tensor()
            .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed)
            && rty
                .as_tensor()
                .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);

        if op == BinaryOp::Seq
            && both_unclassed
            && self.is_unshadowed(rook_sema::GuardedPrimitive::Seq)
        {
            let v = self.emit_one(out_ty.clone(), HlOp::CompactSeq { start: lv, end: rv }, sp);
            return (v, out_ty);
        }
        if let BinaryOp::Special(sym) = op
            && both_unclassed
            && self.ml.resolve_sym(sym) == "%*%"
        {
            let v = self.emit_one(out_ty.clone(), HlOp::MatMul { lhs: lv, rhs: rv }, sp);
            return (v, out_ty);
        }
        if let Some(aop) = self.resolve_binary_arith_op(op)
            && both_unclassed
            && self.binary_op_unshadowed(op)
        {
            let both_scalar = lty
                .as_tensor()
                .is_some_and(|t| matches!(t.shape, ShapeState::Scalar))
                && rty
                    .as_tensor()
                    .is_some_and(|t| matches!(t.shape, ShapeState::Scalar));
            if both_scalar {
                let mut scalar_lat = lat;
                scalar_lat.shape = ShapeState::Scalar;
                let scalar_ty = HlType::Tensor(scalar_lat);
                let v = self.emit_one(
                    scalar_ty.clone(),
                    HlOp::Arith {
                        op: aop,
                        lhs: lv,
                        rhs: rv,
                    },
                    sp,
                );
                return (v, scalar_ty);
            }
            return self.emit_binary_elemental(aop, lv, rv, out_ty, sp);
        }

        let op_sym = if let BinaryOp::Special(sym) = op {
            sym
        } else {
            let txt = op.as_str(self.ml.interner).to_owned();
            self.ml.intern(&txt)
        };
        let any_classed = lty
            .as_tensor()
            .is_some_and(|t| matches!(t.object, ObjectState::KnownClass(_)))
            || rty
                .as_tensor()
                .is_some_and(|t| matches!(t.object, ObjectState::KnownClass(_)));
        let call_op = if any_classed {
            HlOp::DispatchS3 {
                generic: op_sym,
                args: vec![lv, rv],
            }
        } else {
            HlOp::Call {
                callee: HlCallee::Builtin(op_sym),
                args: vec![lv, rv],
            }
        };
        let v = self.emit_one(out_ty.clone(), call_op, sp);
        (v, out_ty)
    }

    /// Emits a 2-input `hlrir.elemental` kernel computing `aop` per element.
    ///
    /// # Arguments
    /// * `aop` - [`HlArithOp`].
    /// * `lv` - LHS vector/scalar [`ValId`].
    /// * `rv` - RHS vector/scalar [`ValId`].
    /// * `out_ty` - Elemental output [`HlType`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn emit_binary_elemental(
        &mut self,
        aop: HlArithOp,
        lv: ValId,
        rv: ValId,
        out_ty: HlType,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let elem_dt = out_ty
            .as_tensor()
            .map_or(RDataType::AnySexp, |l| l.data_type);
        let elem_na = out_ty.as_tensor().map_or(NaState::MayContainNa, |l| l.na);
        let elem_ty = HlType::scalar_tensor(elem_dt, elem_na);

        let idx_val = self.ml.module.fresh_val();
        let body_bb = self.ml.module.alloc_block(vec![HlBlockParam {
            val: idx_val,
            ty: HlType::Index,
        }]);
        let saved_bb = self.cur_bb;
        self.cur_bb = body_bb;
        let el = self.emit_one(
            elem_ty.clone(),
            HlOp::ElemAt {
                base: lv,
                index: idx_val,
            },
            sp,
        );
        let er = self.emit_one(
            elem_ty.clone(),
            HlOp::ElemAt {
                base: rv,
                index: idx_val,
            },
            sp,
        );
        let sum = self.emit_one(
            elem_ty,
            HlOp::Arith {
                op: aop,
                lhs: el,
                rhs: er,
            },
            sp,
        );
        self.emit_no_result(HlOp::Yield { values: vec![sum] }, sp);
        self.cur_bb = saved_bb;
        let body_reg = self.ml.module.alloc_region(vec![body_bb]);

        let out_v = self.emit_one(
            out_ty.clone(),
            HlOp::Elemental {
                inputs: vec![lv, rv],
                in_place_input: None,
                body: body_reg,
            },
            sp,
        );
        (out_v, out_ty)
    }

    /// Lowers short-circuit `&&` and `||` using `hlrir.scf.if`.
    ///
    /// # Arguments
    /// * `op` - `LogicAnd` or `LogicOr`.
    /// * `lhs` - LHS [`ExprId`].
    /// * `rhs` - Conditionally evaluated RHS [`ExprId`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_short_circuit_logic(
        &mut self,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (lv, _) = self.lower_expr(lhs);
        let out_ty = HlType::Tensor(lat);
        let saved_bb = self.cur_bb;

        let then_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = then_bb;
        let then_v = if op == BinaryOp::LogicAnd {
            self.lower_expr(rhs).0
        } else {
            self.emit_const_scalar(HlScalar::Logical(RLogical::True), sp)
        };
        self.emit_no_result(
            HlOp::Yield {
                values: vec![then_v],
            },
            sp,
        );
        let then_region = self.ml.module.alloc_region(vec![then_bb]);

        let else_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = else_bb;
        let else_v = if op == BinaryOp::LogicAnd {
            self.emit_const_scalar(HlScalar::Logical(RLogical::False), sp)
        } else {
            self.lower_expr(rhs).0
        };
        self.emit_no_result(
            HlOp::Yield {
                values: vec![else_v],
            },
            sp,
        );
        let else_region = self.ml.module.alloc_region(vec![else_bb]);

        self.cur_bb = saved_bb;
        let res = self.emit_one(
            out_ty.clone(),
            HlOp::ScfIf {
                cond: lv,
                then_region,
                else_region,
            },
            sp,
        );
        (res, out_ty)
    }

    /// Lowers R 4.4-4.6 null-coalescing `lhs %|% rhs` to `is.null(lhs)` + `hlrir.scf.if`,
    /// evaluating `lhs` once and lazily evaluating `rhs` only when `is.null(lhs)` is `TRUE`.
    ///
    /// # Arguments
    /// * `lhs` - Left-hand [`ExprId`].
    /// * `rhs` - Lazily evaluated fallback [`ExprId`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_null_coalesce(
        &mut self,
        lhs: ExprId,
        rhs: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (lv, _) = self.lower_expr(lhs);
        let is_null_sym = self.ml.intern("is.null");
        let cond_ty = HlType::scalar_tensor(RDataType::Logical, NaState::GuaranteedNoNa);
        let cond_v = self.emit_one(
            cond_ty,
            HlOp::Call {
                callee: HlCallee::Builtin(is_null_sym),
                args: vec![lv],
            },
            sp,
        );

        let out_ty = HlType::Tensor(lat);
        let saved_bb = self.cur_bb;

        let then_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = then_bb;
        let rhs_v = self.lower_expr(rhs).0;
        self.emit_no_result(
            HlOp::Yield {
                values: vec![rhs_v],
            },
            sp,
        );
        let then_region = self.ml.module.alloc_region(vec![then_bb]);

        let else_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = else_bb;
        self.emit_no_result(HlOp::Yield { values: vec![lv] }, sp);
        let else_region = self.ml.module.alloc_region(vec![else_bb]);

        self.cur_bb = saved_bb;
        let res = self.emit_one(
            out_ty.clone(),
            HlOp::ScfIf {
                cond: cond_v,
                then_region,
                else_region,
            },
            sp,
        );
        (res, out_ty)
    }

    /// Maps `op` (including `%/%` and `%%`) to [`HlArithOp`] when representable.
    ///
    /// # Arguments
    /// * `op` - AST [`BinaryOp`].
    ///
    /// # Returns
    /// `Some(HlArithOp)` or `None`.
    fn resolve_binary_arith_op(&mut self, op: BinaryOp) -> Option<HlArithOp> {
        if let BinaryOp::Special(sym) = op {
            return match self.ml.resolve_sym(sym).as_str() {
                "%/%" => Some(HlArithOp::IntDiv),
                "%%" => Some(HlArithOp::Modulo),
                _ => None,
            };
        }
        Self::map_arith_op(op)
    }

    /// Maps an AST [`BinaryOp`] to [`HlArithOp`] when directly representable.
    ///
    /// # Arguments
    /// * `op` - AST [`BinaryOp`].
    ///
    /// # Returns
    /// `Some(HlArithOp)` or `None`.
    const fn map_arith_op(op: BinaryOp) -> Option<HlArithOp> {
        match op {
            BinaryOp::Add => Some(HlArithOp::Add),
            BinaryOp::Sub => Some(HlArithOp::Sub),
            BinaryOp::Mul => Some(HlArithOp::Mul),
            BinaryOp::Div => Some(HlArithOp::Div),
            BinaryOp::Pow => Some(HlArithOp::Pow),
            BinaryOp::EqEq => Some(HlArithOp::Eq),
            BinaryOp::Ne => Some(HlArithOp::Ne),
            BinaryOp::Lt => Some(HlArithOp::Lt),
            BinaryOp::Le => Some(HlArithOp::Le),
            BinaryOp::Gt => Some(HlArithOp::Gt),
            BinaryOp::Ge => Some(HlArithOp::Ge),
            BinaryOp::BitAnd | BinaryOp::LogicAnd => Some(HlArithOp::And),
            BinaryOp::BitOr | BinaryOp::LogicOr => Some(HlArithOp::Or),
            BinaryOp::Seq | BinaryOp::Special(_) | BinaryOp::Formula | BinaryOp::Help => None,
        }
    }

    /// Checks whether a tracked primitive is proven unshadowed in `self.frame_scope`.
    ///
    /// # Arguments
    /// * `prim` - [`rook_sema::GuardedPrimitive`].
    ///
    /// # Returns
    /// `true` when proven unshadowed.
    fn is_unshadowed(&self, prim: rook_sema::GuardedPrimitive) -> bool {
        self.ml
            .sema
            .primitive_guard(self.frame_scope, prim, self.ml.interner)
            .is_ok_and(|s| s == PrimitiveGuardStatus::ProvenUnshadowed)
    }

    /// Checks whether `op`'s underlying `base` primitive is unshadowed in `self.frame_scope`.
    ///
    /// # Arguments
    /// * `op` - [`BinaryOp`].
    ///
    /// # Returns
    /// `true` when unshadowed.
    fn binary_op_unshadowed(&self, op: BinaryOp) -> bool {
        match op {
            BinaryOp::Add => self.is_unshadowed(rook_sema::GuardedPrimitive::Add),
            BinaryOp::Sub => self.is_unshadowed(rook_sema::GuardedPrimitive::Sub),
            BinaryOp::Mul => self.is_unshadowed(rook_sema::GuardedPrimitive::Mul),
            BinaryOp::Div => self.is_unshadowed(rook_sema::GuardedPrimitive::Div),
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
            | BinaryOp::Help => true,
        }
    }

    /// Lowers simple assignments (`x <- rhs`, `x <<- rhs`) and complex `CanonicalReplacement` updates.
    ///
    /// # Arguments
    /// * `assign_expr` - Enclosing `Assign` [`ExprId`].
    /// * `op` - [`AssignOp`].
    /// * `lhs` - Syntactic LHS [`ExprId`].
    /// * `rhs` - Syntactic RHS [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(rhs_val, rhs_ty)` (matching R's rule that assignments evaluate to their RHS!).
    fn lower_assign(
        &mut self,
        assign_expr: ExprId,
        op: AssignOp,
        lhs: ExprId,
        rhs: ExprId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (target, value) = if op.is_rightward() {
            (rhs, lhs)
        } else {
            (lhs, rhs)
        };
        let (rhs_val, rhs_ty) = self.lower_expr(value);

        if let Some(repl) = self.ml.sema.replacements.get(&assign_expr).cloned() {
            self.lower_replacement(&repl, rhs_val, &rhs_ty, sp);
            return (rhs_val, rhs_ty);
        }

        let target_kind = self.ml.expr_node(target).0;
        let sym = if let ExprKind::Ident { sym, .. } | ExprKind::String(sym) = target_kind {
            sym
        } else {
            self.ml.intern("_assign_tmp")
        };
        let bid = self
            .ml
            .sema
            .assign_bindings
            .get(&assign_expr)
            .copied()
            .unwrap_or(BindingId::MIN);
        self.write_binding(bid, sym, rhs_val, rhs_ty.clone(), op.is_super(), sp);
        (rhs_val, rhs_ty)
    }

    /// Executes a [`CanonicalReplacement`] plan (`x[i] <- v` or `f(g(x, i), j) <- v`) in SSA/Env form.
    ///
    /// # Arguments
    /// * `repl` - [`CanonicalReplacement`] plan from `rook-sema`.
    /// * `rhs_val` - Already-evaluated RHS [`ValId`].
    /// * `rhs_ty` - RHS [`HlType`].
    /// * `sp` - Optional [`Span`].
    fn lower_replacement(
        &mut self,
        repl: &CanonicalReplacement,
        rhs_val: ValId,
        rhs_ty: &HlType,
        sp: Option<Span>,
    ) {
        let (base_val, base_ty) =
            self.read_binding_for_update(repl.base_binding, repl.base_symbol, sp);
        let mut temps: BTreeMap<ReplacementTempId, (ValId, HlType)> = BTreeMap::new();
        temps.insert(repl.rhs_temp, (rhs_val, rhs_ty.clone()));

        let mut step_args: Vec<Vec<ValId>> = Vec::with_capacity(repl.steps.len());
        let mut cur_recv = base_val;
        for step in &repl.steps {
            let mut evaluated = Vec::with_capacity(step.extra_args.len());
            for extra in &step.extra_args {
                let v = match extra.evaluated {
                    Some((_tid, e)) => self.lower_expr(e).0,
                    None => self.emit_const_scalar(HlScalar::Null, sp),
                };
                evaluated.push(v);
            }
            if let Some(mid_tmp) = step.extracted_receiver {
                let mid_val =
                    self.emit_replacement_getter(&step.accessor, cur_recv, &evaluated, sp);
                temps.insert(mid_tmp, (mid_val, HlType::any_tensor()));
                cur_recv = mid_val;
            }
            step_args.push(evaluated);
        }

        let mut incoming_val = rhs_val;
        let mut final_ty = HlType::any_tensor();
        for (idx, step) in repl.steps.iter().enumerate().rev() {
            let recv = if idx == 0 {
                base_val
            } else {
                repl.steps
                    .get(idx.saturating_sub(1))
                    .and_then(|prev| prev.extracted_receiver)
                    .and_then(|tid| temps.get(&tid).map(|p| p.0))
                    .unwrap_or(base_val)
            };
            let args = step_args.get(idx).cloned().unwrap_or_default();
            let updated_ty = if idx == 0 {
                Self::promote_subassign_type(&base_ty, rhs_ty, &step.accessor)
            } else {
                HlType::any_tensor()
            };
            let updated = self.emit_replacement_setter(
                &step.accessor,
                recv,
                &args,
                incoming_val,
                updated_ty.clone(),
                sp,
            );
            temps.insert(step.updated_result, (updated, updated_ty.clone()));
            incoming_val = updated;
            final_ty = updated_ty;
        }

        self.write_binding(
            repl.base_binding,
            repl.base_symbol,
            incoming_val,
            final_ty,
            repl.is_super,
            sp,
        );
    }

    /// Computes the container [`HlType`] produced by a single-level `[<-` / `[[<-` subassignment.
    ///
    /// # Arguments
    /// * `base_ty` - Previous container [`HlType`].
    /// * `rhs_ty` - Assigned element [`HlType`].
    /// * `accessor` - [`ReplacementAccessor`].
    ///
    /// # Returns
    /// Updated container [`HlType`].
    fn promote_subassign_type(
        base_ty: &HlType,
        rhs_ty: &HlType,
        accessor: &ReplacementAccessor,
    ) -> HlType {
        let bl = base_ty
            .as_tensor()
            .cloned()
            .unwrap_or_else(RTypeLattice::top_any);
        let rl = rhs_ty
            .as_tensor()
            .cloned()
            .unwrap_or_else(RTypeLattice::top_any);
        if matches!(
            accessor,
            ReplacementAccessor::SubsetSingle | ReplacementAccessor::SubsetDouble
        ) && bl.object == ObjectState::GuaranteedUnclassed
            && rl.object == ObjectState::GuaranteedUnclassed
        {
            return HlType::Tensor(RTypeLattice {
                data_type: bl.data_type.promote_concat(rl.data_type),
                shape: bl.shape,
                na: bl.na.join(rl.na),
                object: ObjectState::GuaranteedUnclassed,
                cow: CowState::UniqueOwned,
            });
        }
        HlType::any_tensor()
    }

    /// Emits an intermediate getter operation for a nested [`ReplacementAccessor`].
    ///
    /// # Arguments
    /// * `acc` - [`ReplacementAccessor`].
    /// * `recv` - Receiver [`ValId`].
    /// * `extra_args` - Evaluated selector arguments.
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// Extracted intermediate [`ValId`].
    fn emit_replacement_getter(
        &mut self,
        acc: &ReplacementAccessor,
        recv: ValId,
        extra_args: &[ValId],
        sp: Option<Span>,
    ) -> ValId {
        let op = match acc {
            ReplacementAccessor::SubsetSingle => HlOp::Subset {
                kind: HlSubsetKind::Single,
                base: recv,
                indices: extra_args.to_vec(),
            },
            ReplacementAccessor::SubsetDouble => HlOp::Subset {
                kind: HlSubsetKind::Double,
                base: recv,
                indices: extra_args.to_vec(),
            },
            ReplacementAccessor::MemberDollar { field: f }
            | ReplacementAccessor::MemberSlot { slot: f } => {
                let f_val = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(*f)), sp);
                let g_sym =
                    self.ml
                        .intern(if matches!(acc, ReplacementAccessor::MemberDollar { .. }) {
                            "$"
                        } else {
                            "@"
                        });
                HlOp::Call {
                    callee: HlCallee::Builtin(g_sym),
                    args: vec![recv, f_val],
                }
            }
            ReplacementAccessor::NamedCall { getter, .. }
            | ReplacementAccessor::NamespaceCall { getter, .. } => {
                let mut args = Vec::with_capacity(extra_args.len().saturating_add(1));
                args.push(recv);
                args.extend_from_slice(extra_args);
                HlOp::Call {
                    callee: HlCallee::Builtin(*getter),
                    args,
                }
            }
        };
        self.emit_one(HlType::any_tensor(), op, sp)
    }

    /// Emits a setter (`hlrir.subassign` or `<fn><-` call) for a [`ReplacementAccessor`] step.
    ///
    /// # Arguments
    /// * `acc` - [`ReplacementAccessor`].
    /// * `recv` - Container [`ValId`].
    /// * `extra_args` - Evaluated selector arguments.
    /// * `val` - Replacement value [`ValId`].
    /// * `out_ty` - Result [`HlType`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// Updated container [`ValId`].
    fn emit_replacement_setter(
        &mut self,
        acc: &ReplacementAccessor,
        recv: ValId,
        extra_args: &[ValId],
        val: ValId,
        out_ty: HlType,
        sp: Option<Span>,
    ) -> ValId {
        let op = match acc {
            ReplacementAccessor::SubsetSingle => HlOp::Subassign {
                kind: HlSubsetKind::Single,
                base: recv,
                indices: extra_args.to_vec(),
                value: val,
                in_place: false,
            },
            ReplacementAccessor::SubsetDouble => HlOp::Subassign {
                kind: HlSubsetKind::Double,
                base: recv,
                indices: extra_args.to_vec(),
                value: val,
                in_place: false,
            },
            ReplacementAccessor::MemberDollar { field: f }
            | ReplacementAccessor::MemberSlot { slot: f } => {
                let f_val = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(*f)), sp);
                let setter_sym =
                    self.ml
                        .intern(if matches!(acc, ReplacementAccessor::MemberDollar { .. }) {
                            "$<-"
                        } else {
                            "@<-"
                        });
                HlOp::Call {
                    callee: HlCallee::Builtin(setter_sym),
                    args: vec![recv, f_val, val],
                }
            }
            ReplacementAccessor::NamedCall { setter, .. }
            | ReplacementAccessor::NamespaceCall { setter, .. } => {
                let mut args = Vec::with_capacity(extra_args.len().saturating_add(2));
                args.push(recv);
                args.extend_from_slice(extra_args);
                args.push(val);
                HlOp::Call {
                    callee: HlCallee::Builtin(*setter),
                    args,
                }
            }
        };
        self.emit_one(out_ty, op, sp)
    }

    /// Reads the current container value of `bid` prior to a complex subassignment.
    ///
    /// # Arguments
    /// * `bid` - Target [`BindingId`].
    /// * `sym` - Variable [`SymbolId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn read_binding_for_update(
        &mut self,
        bid: BindingId,
        sym: SymbolId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        if let Some((slot, ty)) = self.ssa_vars.get(&bid).cloned() {
            return match slot {
                SsaSlot::Eager(v) => (v, ty),
                SsaSlot::LazyPromise(pv) => {
                    let forced =
                        self.emit_one(HlType::any_tensor(), HlOp::PromiseForce { promise: pv }, sp);
                    (forced, HlType::any_tensor())
                }
            };
        }
        let env = self.ensure_env();
        let v = self.emit_one(HlType::any_tensor(), HlOp::EnvLoad { env, sym }, sp);
        (v, HlType::any_tensor())
    }

    /// Writes `val` to `bid` either as an SSA binding update or an `hlrir.env.store`.
    ///
    /// # Arguments
    /// * `bid` - Target [`BindingId`].
    /// * `sym` - Variable [`SymbolId`].
    /// * `val` - Stored [`ValId`].
    /// * `ty` - Stored [`HlType`].
    /// * `is_super` - `true` for `<<-` / `->>`.
    /// * `sp` - Optional [`Span`].
    fn write_binding(
        &mut self,
        bid: BindingId,
        sym: SymbolId,
        val: ValId,
        ty: HlType,
        is_super: bool,
        sp: Option<Span>,
    ) {
        let mutated_by_super = self
            .ml
            .sema
            .scopes
            .binding(bid)
            .is_ok_and(|b| b.is_mutated_by_super_assign);
        if is_super
            || mutated_by_super
            || self.env_val.is_some() && !self.ssa_vars.contains_key(&bid)
        {
            let env = self.ensure_env();
            self.emit_no_result(
                HlOp::EnvStore {
                    env,
                    sym,
                    value: val,
                    is_super,
                },
                sp,
            );
            return;
        }
        self.ssa_vars.insert(bid, (SsaSlot::Eager(val), ty));
    }

    /// Lowers `pkg::member` / `pkg:::member` expressions as a `::` builtin lookup call.
    ///
    /// # Arguments
    /// * `pkg` - Package [`MemberField`].
    /// * `member` - Export [`MemberField`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_namespace_expr(
        &mut self,
        pkg: MemberField,
        member: MemberField,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let pkg_sym = self.member_sym(pkg);
        let mem_sym = self.member_sym(member);
        let pv = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(pkg_sym)), sp);
        let mv = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(mem_sym)), sp);
        let ns_fn = self.ml.intern("::");
        let ty = HlType::any_tensor();
        let v = self.emit_one(
            ty.clone(),
            HlOp::Call {
                callee: HlCallee::Builtin(ns_fn),
                args: vec![pv, mv],
            },
            sp,
        );
        (v, ty)
    }

    /// Lowers `$` / `@` member access into a builtin extraction call.
    ///
    /// # Arguments
    /// * `base` - Receiver [`ExprId`].
    /// * `field` - [`MemberField`].
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_member_expr(
        &mut self,
        base: ExprId,
        field: MemberField,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (bv, _) = self.lower_expr(base);
        let fsym = self.member_sym(field);
        let fv = self.emit_const_scalar(HlScalar::Str(InternedStr::Present(fsym)), sp);
        let get_sym = self.ml.intern("$");
        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Builtin(get_sym),
                args: vec![bv, fv],
            },
            sp,
        );
        (v, out_ty)
    }

    /// Converts a [`MemberField`] into an interned [`SymbolId`].
    ///
    /// # Arguments
    /// * `field` - [`MemberField`].
    ///
    /// # Returns
    /// Interned [`SymbolId`].
    fn member_sym(&mut self, field: MemberField) -> SymbolId {
        match field {
            MemberField::Ident { sym, .. } | MemberField::String(sym) => sym,
            MemberField::Ellipsis => self.ml.intern("..."),
            MemberField::DotDotN(n) => self.ml.intern(&format!("..{n}")),
        }
    }

    /// Lowers `x[...]` and `x[[...]]` into `hlrir.subset`.
    ///
    /// # Arguments
    /// * `base` - Container [`ExprId`].
    /// * `kind` - [`SubsetKind`].
    /// * `args` - Index [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_subset_expr(
        &mut self,
        base: ExprId,
        kind: SubsetKind,
        args: &[ArgId],
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (bv, _) = self.lower_expr(base);
        let indices = self.lower_eager_args(args, sp);
        let sk = match kind {
            SubsetKind::Single => HlSubsetKind::Single,
            SubsetKind::Double => HlSubsetKind::Double,
        };
        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Subset {
                kind: sk,
                base: bv,
                indices,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Lowers calls (`hlrir.const_vec`, `hlrir.math`, `hlrir.reduce`, `hlrir.transpose`,
    /// `hlrir.dispatch_s3`, direct lambda calls with promises, and indirect/builtin calls).
    ///
    /// # Arguments
    /// * `callee` - Callee [`ExprId`].
    /// * `args` - Argument [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_call_expr(
        &mut self,
        callee: ExprId,
        args: &[ArgId],
        lat: &RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        if let Some(res) = self.ml.sema.symbol_resolutions.get(&callee).cloned() {
            match res {
                SymbolResolution::UnboundDynamic(sym) => {
                    if let Some(plan) = self
                        .ml
                        .lambdas_by_scope
                        .get(&self.frame_scope)
                        .filter(|p| p.self_sym == Some(sym) && args.len() == p.params.len())
                        .cloned()
                    {
                        return self.lower_direct_lambda_call(&plan, args, lat.clone(), sp);
                    }
                }
                SymbolResolution::Exact(bid)
                | SymbolResolution::CallableAfterSkipping { callable: bid, .. }
                | SymbolResolution::DynamicCallableWithFallback {
                    dynamic_candidate: bid,
                    ..
                } => {
                    let (bname, borigin, known_lambda_scope) = self.ml.binding_meta(bid);
                    if let Some(plan) = known_lambda_scope
                        .and_then(|fn_scope| self.ml.lambdas_by_scope.get(&fn_scope))
                        .cloned()
                    {
                        return self.lower_direct_lambda_call(&plan, args, lat.clone(), sp);
                    }
                    if matches!(borigin, BindingOrigin::BaseBuiltin) {
                        let name = self.ml.resolve_sym(bname);
                        return self.lower_base_builtin_call(&name, bname, args, lat, sp);
                    }
                }
            }
        }

        let (callee_val, _) = self.lower_expr(callee);
        let eval_args = self.lower_eager_args(args, sp);
        let out_ty = HlType::Tensor(lat.clone());
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Indirect(callee_val),
                args: eval_args,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Lowers a direct call to a known lambda, emitting `hlrir.promise.create` for lazy parameters.
    ///
    /// # Arguments
    /// * `plan` - Target [`LambdaPlan`].
    /// * `args` - Call-site [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_direct_lambda_call(
        &mut self,
        plan: &LambdaPlan,
        args: &[ArgId],
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let mut call_vals =
            Vec::with_capacity(plan.params.len().saturating_add(plan.captures.len()));
        for (idx, &(_pid, _bid, is_lazy, _)) in plan.params.iter().enumerate() {
            let expr_opt = args.get(idx).and_then(|&aid| self.ml.arg_node(aid).value);

            if is_lazy {
                let prom_v = self.emit_arg_promise(expr_opt, sp);
                call_vals.push(prom_v);
            } else {
                let eager_v = match expr_opt {
                    Some(e) => self.lower_expr(e).0,
                    None => self.emit_const_scalar(HlScalar::Null, sp),
                };
                call_vals.push(eager_v);
            }
        }
        for &cap_bid in &plan.captures {
            let cap_sym = self.ml.binding_meta(cap_bid).0;
            let (cv, _) = self.read_binding_for_update(cap_bid, cap_sym, sp);
            call_vals.push(cv);
        }

        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::Call {
                callee: HlCallee::Direct(plan.func_id),
                args: call_vals,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Resolves `target_eid` to a known [`LambdaPlan`] of matching `arity` for `Tailcall(FUN, ...)`.
    ///
    /// # Arguments
    /// * `target_eid` - First argument [`ExprId`] of `Tailcall`.
    /// * `arity` - Number of forwarded arguments following `target_eid`.
    ///
    /// # Returns
    /// `Some(LambdaPlan)` when `target_eid` names the enclosing self-function or a statically known lambda.
    fn resolve_direct_tailcall_plan(
        &mut self,
        target_eid: ExprId,
        arity: usize,
    ) -> Option<LambdaPlan> {
        let res = self.ml.sema.symbol_resolutions.get(&target_eid)?;
        match res {
            SymbolResolution::UnboundDynamic(sym) => self
                .ml
                .lambdas_by_scope
                .get(&self.frame_scope)
                .filter(|p| p.self_sym == Some(*sym) && p.params.len() == arity)
                .cloned(),
            SymbolResolution::Exact(bid)
            | SymbolResolution::CallableAfterSkipping { callable: bid, .. }
            | SymbolResolution::DynamicCallableWithFallback {
                dynamic_candidate: bid,
                ..
            } => self
                .ml
                .binding_meta(*bid)
                .2
                .and_then(|fn_scope| self.ml.lambdas_by_scope.get(&fn_scope))
                .filter(|p| p.params.len() == arity)
                .cloned(),
        }
    }

    /// Emits `hlrir.promise.create` for a lazy formal parameter slot.
    ///
    /// # Arguments
    /// * `expr_opt` - Optional argument [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `!hlrir.promise<...>` [`ValId`].
    fn emit_arg_promise(&mut self, expr_opt: Option<ExprId>, sp: Option<Span>) -> ValId {
        let inner_lat = expr_opt.map_or_else(
            || RTypeLattice::scalar_const(RDataType::Null, NaState::GuaranteedNoNa),
            |e| self.expr_lattice(e),
        );
        let saved_bb = self.cur_bb;
        let p_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = p_bb;
        let yielded = match expr_opt {
            Some(e) => self.lower_expr(e).0,
            None => self.emit_const_scalar(HlScalar::Null, sp),
        };
        self.emit_no_result(
            HlOp::Yield {
                values: vec![yielded],
            },
            sp,
        );
        self.cur_bb = saved_bb;
        let body = self.ml.module.alloc_region(vec![p_bb]);

        self.emit_one(
            HlType::Promise(inner_lat),
            HlOp::PromiseCreate {
                expr_hint: None,
                body,
            },
            sp,
        )
    }

    /// Lowers unshadowed `base` builtin calls to dedicated `HLRIR` operations when applicable.
    ///
    /// # Arguments
    /// * `name` - Resolved `base` builtin name.
    /// * `sym` - Builtin [`SymbolId`].
    /// * `args` - Call-site [`ArgId`]s.
    /// * `lat` - Result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_base_builtin_call(
        &mut self,
        name: &str,
        sym: SymbolId,
        args: &[ArgId],
        lat: &RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let out_ty = HlType::Tensor(lat.clone());

        if name == "declare" {
            return self.lower_scalar_lit(HlScalar::Null, sp);
        }

        if name == "Tailcall"
            && let Some((&first_aid, tail_args)) = args.split_first()
            && let Some(target_eid) = self.ml.arg_node(first_aid).value
            && let Some(plan) = self.resolve_direct_tailcall_plan(target_eid, tail_args.len())
        {
            return self.lower_direct_lambda_call(&plan, tail_args, lat.clone(), sp);
        }

        if name == "c"
            && let Some(const_op) = self.try_build_const_vec(args, lat)
        {
            let v = self.emit_one(out_ty.clone(), const_op, sp);
            return (v, out_ty);
        }

        if let Some(mop) = HlMathOp::from_mnemonic(name)
            && let [only_aid] = args
            && let Some(arg_e) = self.ml.arg_node(*only_aid).value
        {
            let (in_v, in_ty) = self.lower_expr(arg_e);
            if in_ty
                .as_tensor()
                .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed)
            {
                let in_scalar = in_ty
                    .as_tensor()
                    .is_some_and(|t| matches!(t.shape, ShapeState::Scalar));
                if in_scalar {
                    let scalar_ty = HlType::scalar_tensor(RDataType::Double, lat.na);
                    let v = self.emit_one(
                        scalar_ty.clone(),
                        HlOp::Math {
                            op: mop,
                            input: in_v,
                        },
                        sp,
                    );
                    return (v, scalar_ty);
                }
                return self.emit_unary_elemental(in_v, out_ty, sp, |b_ctx, ev, ety| {
                    b_ctx.emit_one(ety, HlOp::Math { op: mop, input: ev }, sp)
                });
            }
        }

        if let Some(rkind) = HlReduceKind::from_mnemonic(name)
            && let Some((in_v, na_rm, unclassed)) = self.try_lower_reduce_args(args)
            && unclassed
        {
            let v = self.emit_one(
                out_ty.clone(),
                HlOp::Reduce {
                    kind: rkind,
                    input: in_v,
                    na_rm,
                },
                sp,
            );
            return (v, out_ty);
        }

        if name == "t"
            && let [only_aid] = args
            && let Some(arg_e) = self.ml.arg_node(*only_aid).value
        {
            let (in_v, in_ty) = self.lower_expr(arg_e);
            if in_ty
                .as_tensor()
                .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed)
            {
                let v = self.emit_one(out_ty.clone(), HlOp::Transpose { input: in_v }, sp);
                return (v, out_ty);
            }
        }

        let eval_args = self.lower_eager_args(args, sp);
        let op = if name == "print" {
            HlOp::DispatchS3 {
                generic: sym,
                args: eval_args,
            }
        } else {
            HlOp::Call {
                callee: HlCallee::Builtin(sym),
                args: eval_args,
            }
        };
        let v = self.emit_one(out_ty.clone(), op, sp);
        (v, out_ty)
    }

    /// Attempts to fold `c(lit1, lit2, ...)` of homogeneous scalar literals into `HlOp::ConstVec`.
    ///
    /// # Arguments
    /// * `args` - Call-site [`ArgId`]s.
    /// * `lat` - Inferred result [`RTypeLattice`].
    ///
    /// # Returns
    /// `Some(HlOp::ConstVec)` when all arguments are homogeneous literal scalars, else `None`.
    fn try_build_const_vec(&mut self, args: &[ArgId], lat: &RTypeLattice) -> Option<HlOp> {
        if args.is_empty()
            || !matches!(
                lat.data_type,
                RDataType::Logical | RDataType::Int | RDataType::Double | RDataType::Character
            )
        {
            return None;
        }
        let mut elems = Vec::with_capacity(args.len());
        for &aid in args {
            let anode = self.ml.arg_node(aid);
            let val_id = anode.value.filter(|_| anode.label.is_none())?;
            let scalar = match (self.ml.expr_node(val_id).0, lat.data_type) {
                (ExprKind::Logical(l), RDataType::Logical) => HlScalar::Logical(l),
                (ExprKind::Integer(i), RDataType::Int) => HlScalar::Int(i),
                (ExprKind::Double(d), RDataType::Double) => HlScalar::Double(d),
                (ExprKind::Integer(i), RDataType::Double) => HlScalar::Double(i.to_r_double()),
                (ExprKind::String(s), RDataType::Character) => {
                    HlScalar::Str(InternedStr::Present(s))
                }
                (ExprKind::NaCharacter, RDataType::Character) => HlScalar::Str(InternedStr::Na),
                _ => return None,
            };
            elems.push(scalar);
        }
        Some(HlOp::ConstVec {
            elem_type: lat.data_type,
            elements: elems,
        })
    }

    /// Parses `(x[, na.rm = TRUE/FALSE])` arguments for `hlrir.reduce`.
    ///
    /// # Arguments
    /// * `args` - Call-site [`ArgId`]s.
    ///
    /// # Returns
    /// `Some((input_val, na_rm, is_unclassed))` when compatible with `hlrir.reduce`, else `None`.
    fn try_lower_reduce_args(&mut self, args: &[ArgId]) -> Option<(ValId, bool, bool)> {
        match args {
            [a0] => {
                let anode = self.ml.arg_node(*a0);
                let e0 = anode.value.filter(|_| anode.label.is_none())?;
                let (v, ty) = self.lower_expr(e0);
                let uncl = ty
                    .as_tensor()
                    .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);
                Some((v, false, uncl))
            }
            [a0, a1] => {
                let n0 = self.ml.arg_node(*a0);
                let n1 = self.ml.arg_node(*a1);
                let e0 = n0.value?;
                let e1 = n1.value?;
                let is_narm = match n1.label {
                    Some(ArgLabel::Ident { sym, .. } | ArgLabel::String(sym)) => {
                        self.ml.resolve_sym(sym) == "na.rm"
                    }
                    _ => false,
                };
                let na_rm_flag = if let ExprKind::Logical(l) = self.ml.expr_node(e1).0 {
                    l.to_opt_bool()
                } else {
                    None
                };
                let flag = na_rm_flag.filter(|_| is_narm)?;
                let (v, ty) = self.lower_expr(e0);
                let uncl = ty
                    .as_tensor()
                    .is_some_and(|t| t.object == ObjectState::GuaranteedUnclassed);
                Some((v, flag, uncl))
            }
            _ => None,
        }
    }

    /// Evaluates a slice of call-site [`ArgId`]s eagerly in left-to-right order.
    ///
    /// # Arguments
    /// * `args` - Call-site [`ArgId`]s.
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// Evaluated [`ValId`] vector.
    fn lower_eager_args(&mut self, args: &[ArgId], sp: Option<Span>) -> Vec<ValId> {
        let mut out = Vec::with_capacity(args.len());
        for &aid in args {
            let anode = self.ml.arg_node(aid);
            let v = match anode.value {
                Some(e) => self.lower_expr(e).0,
                None => self.emit_const_scalar(HlScalar::Null, sp),
            };
            out.push(v);
        }
        out
    }

    /// Emits `hlrir.closure.create` for `lambda_expr` capturing enclosing SSA/Env upvalues.
    ///
    /// # Arguments
    /// * `lambda_expr` - `ExprKind::Lambda` [`ExprId`].
    /// * `lat` - Closure [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_closure_create(
        &mut self,
        lambda_expr: ExprId,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (func_id, captures) = self
            .ml
            .lambdas_by_expr
            .get(&lambda_expr)
            .map_or((FuncId::MIN, Vec::new()), |p| {
                (p.func_id, p.captures.clone())
            });
        let mut caps = Vec::with_capacity(captures.len());
        for cap_bid in captures {
            let sym = self.ml.binding_meta(cap_bid).0;
            let (cv, _) = self.read_binding_for_update(cap_bid, sym, sp);
            caps.push(cv);
        }
        let out_ty = HlType::Tensor(lat);
        let v = self.emit_one(
            out_ty.clone(),
            HlOp::ClosureCreate {
                func: func_id,
                captures: caps,
            },
            sp,
        );
        (v, out_ty)
    }

    /// Lowers `{ stmt1; stmt2; ... }` returning the last statement value (or `NULL` when empty).
    ///
    /// # Arguments
    /// * `stmts` - Block [`StmtId`]s.
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_block_stmts(&mut self, stmts: &[StmtId], sp: Option<Span>) -> (ValId, HlType) {
        let mut last = None;
        for &sid in stmts {
            let e = self.ml.stmt_expr(sid);
            last = Some(self.lower_expr(e));
        }
        last.unwrap_or_else(|| self.lower_scalar_lit(HlScalar::Null, sp))
    }

    /// Collects existing eager SSA [`BindingId`]s mutated within `roots`.
    ///
    /// # Arguments
    /// * `roots` - Root [`ExprId`]s of the conditional or loop construct.
    ///
    /// # Returns
    /// Deterministic sorted `Vec<BindingId>` of mutated SSA bindings.
    fn collect_mutated_ssa_bindings(&mut self, roots: &[ExprId]) -> Vec<BindingId> {
        let mut mutated = BTreeSet::new();
        let mut stack: Vec<ExprId> = roots.to_vec();
        while let Some(cur) = stack.pop() {
            if let Some(&bid) = self.ml.sema.assign_bindings.get(&cur)
                && matches!(self.ssa_vars.get(&bid), Some((SsaSlot::Eager(_), _)))
            {
                mutated.insert(bid);
            }
            match self.ml.expr_node(cur).0 {
                ExprKind::Null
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
                | ExprKind::Lambda { .. }
                | ExprKind::Break
                | ExprKind::Next => {}
                ExprKind::Unary { operand, .. }
                | ExprKind::Member { base: operand, .. }
                | ExprKind::Repeat { body: operand } => stack.push(operand),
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
                    stack.push(lhs);
                    stack.push(rhs);
                }
                ExprKind::Call { callee: h, args } | ExprKind::Subset { base: h, args, .. } => {
                    stack.push(h);
                    for aid in args {
                        if let Some(v) = self.ml.arg_node(aid).value {
                            stack.push(v);
                        }
                    }
                }
                ExprKind::Block { stmts } => {
                    for sid in stmts {
                        stack.push(self.ml.stmt_expr(sid));
                    }
                }
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch,
                } => {
                    stack.push(cond);
                    stack.push(then_branch);
                    if let Some(eb) = else_branch {
                        stack.push(eb);
                    }
                }
            }
        }
        mutated.into_iter().collect()
    }

    /// Reads the eager `(ValId, HlType)` pair of a known carried SSA binding.
    ///
    /// # Arguments
    /// * `bid` - Carried [`BindingId`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn read_eager_slot(&self, bid: BindingId) -> (ValId, HlType) {
        self.ssa_vars
            .get(&bid)
            .map_or((ValId::MIN, HlType::any_tensor()), |(s, t)| {
                (s.val(), t.clone())
            })
    }

    /// Lowers `if (cond) then_branch [else else_branch]` into `hlrir.scf.if` threading mutated SSA vars.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ExprId`].
    /// * `then_branch` - `then` [`ExprId`].
    /// * `else_branch` - Optional `else` [`ExprId`].
    /// * `lat` - Joined result [`RTypeLattice`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(ValId, HlType)`.
    fn lower_scf_if(
        &mut self,
        cond: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        lat: RTypeLattice,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (cond_v, _) = self.lower_expr(cond);
        let mut roots = vec![then_branch];
        if let Some(eb) = else_branch {
            roots.push(eb);
        }
        let carried = self.collect_mutated_ssa_bindings(&roots);
        let snapshot = self.ssa_vars.clone();
        let saved_bb = self.cur_bb;

        let then_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = then_bb;
        let (tv, _) = self.lower_expr(then_branch);
        let mut then_yield = Vec::with_capacity(carried.len().saturating_add(1));
        then_yield.push(tv);
        let mut then_tys = Vec::with_capacity(carried.len());
        for &bid in &carried {
            let (v, ty) = self.read_eager_slot(bid);
            then_yield.push(v);
            then_tys.push(ty);
        }
        self.emit_no_result(HlOp::Yield { values: then_yield }, sp);
        let then_region = self.ml.module.alloc_region(vec![then_bb]);

        self.ssa_vars.clone_from(&snapshot);
        let else_bb = self.ml.module.alloc_block(Vec::new());
        self.cur_bb = else_bb;
        let ev = match else_branch {
            Some(eb) => self.lower_expr(eb).0,
            None => self.emit_const_scalar(HlScalar::Null, sp),
        };
        let mut else_yield = Vec::with_capacity(carried.len().saturating_add(1));
        else_yield.push(ev);
        let mut merged_tys = Vec::with_capacity(carried.len());
        for (idx, &bid) in carried.iter().enumerate() {
            let (v, ety) = self.read_eager_slot(bid);
            else_yield.push(v);
            let joined = then_tys
                .get(idx)
                .and_then(HlType::as_tensor)
                .zip(ety.as_tensor())
                .map(|(a, b)| HlType::Tensor(a.join(b)))
                .unwrap_or(ety);
            merged_tys.push(joined);
        }
        self.emit_no_result(HlOp::Yield { values: else_yield }, sp);
        let else_region = self.ml.module.alloc_region(vec![else_bb]);

        self.cur_bb = saved_bb;
        self.ssa_vars = snapshot;
        let out_ty = HlType::Tensor(lat);
        let mut results = Vec::with_capacity(carried.len().saturating_add(1));
        let main_res = self.ml.module.fresh_val();
        results.push((main_res, out_ty.clone()));
        for mty in &merged_tys {
            results.push((self.ml.module.fresh_val(), mty.clone()));
        }
        let inst_id = self.ml.module.alloc_inst(
            results.clone(),
            HlOp::ScfIf {
                cond: cond_v,
                then_region,
                else_region,
            },
            sp,
        );
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        for (idx, &bid) in carried.iter().enumerate() {
            let _ = results.get(idx.saturating_add(1)).map(|(rv, rty)| {
                self.ssa_vars
                    .insert(bid, (SsaSlot::Eager(*rv), rty.clone()));
            });
        }
        (main_res, out_ty)
    }

    /// Lowers `for (var in iter) body` into `hlrir.scf.for` carrying mutated SSA locals as `iter_args`.
    ///
    /// # Arguments
    /// * `for_expr` - Enclosing `For` [`ExprId`].
    /// * `var` - Loop induction [`ParamName`].
    /// * `iter` - Sequence [`ExprId`].
    /// * `body` - Loop body [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(null_val, null_ty)` (matching R's `invisible(NULL)` return value for `for`).
    fn lower_scf_for(
        &mut self,
        for_expr: ExprId,
        var: ParamName,
        iter: ExprId,
        body: ExprId,
        sp: Option<Span>,
    ) -> (ValId, HlType) {
        let (lo_val, hi_val, seq_opt) = self.lower_for_bounds(iter, sp);
        let loop_var_bid = self.ml.sema.assign_bindings.get(&for_expr).copied();
        let carried: Vec<BindingId> = self
            .collect_mutated_ssa_bindings(&[body])
            .into_iter()
            .filter(|b| Some(*b) != loop_var_bid)
            .collect();

        let mut init_vals = Vec::with_capacity(carried.len());
        let mut iter_tys = Vec::with_capacity(carried.len());
        for &bid in &carried {
            let (v, ty) = self.read_eager_slot(bid);
            init_vals.push(v);
            iter_tys.push(ty);
        }

        let iv = self.ml.module.fresh_val();
        let mut body_params = Vec::with_capacity(carried.len().saturating_add(1));
        body_params.push(HlBlockParam {
            val: iv,
            ty: HlType::Index,
        });
        let snapshot = self.ssa_vars.clone();
        for (idx, &bid) in carried.iter().enumerate() {
            let pv = self.ml.module.fresh_val();
            let pty = iter_tys
                .get(idx)
                .cloned()
                .unwrap_or_else(HlType::any_tensor);
            body_params.push(HlBlockParam {
                val: pv,
                ty: pty.clone(),
            });
            self.ssa_vars.insert(bid, (SsaSlot::Eager(pv), pty));
        }

        let saved_bb = self.cur_bb;
        let body_bb = self.ml.module.alloc_block(body_params);
        self.cur_bb = body_bb;
        self.bind_for_induction_var(var, loop_var_bid, iv, seq_opt, sp);
        let _ = self.lower_expr(body);

        let mut yielded = Vec::with_capacity(carried.len());
        for &bid in &carried {
            yielded.push(self.read_eager_slot(bid).0);
        }
        self.emit_no_result(HlOp::Yield { values: yielded }, sp);
        let body_reg = self.ml.module.alloc_region(vec![body_bb]);

        self.cur_bb = saved_bb;
        self.ssa_vars = snapshot;
        let mut results = Vec::with_capacity(carried.len());
        for ty in &iter_tys {
            results.push((self.ml.module.fresh_val(), ty.clone()));
        }
        let inst_id = self.ml.module.alloc_inst(
            results.clone(),
            HlOp::ScfFor {
                lower: lo_val,
                upper: hi_val,
                iter_args: init_vals,
                body: body_reg,
            },
            sp,
        );
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        for (idx, &bid) in carried.iter().enumerate() {
            let _ = results.get(idx).map(|(rv, rty)| {
                self.ssa_vars
                    .insert(bid, (SsaSlot::Eager(*rv), rty.clone()));
            });
        }
        self.lower_scalar_lit(HlScalar::Null, sp)
    }

    /// Computes `(lower, upper, optional_container)` bounds for `for (v in iter)`.
    ///
    /// # Arguments
    /// * `iter` - Sequence [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(lower_val, upper_val, Option<seq_container_val>)`.
    fn lower_for_bounds(
        &mut self,
        iter: ExprId,
        sp: Option<Span>,
    ) -> (ValId, ValId, Option<ValId>) {
        if let ExprKind::Binary {
            op: BinaryOp::Seq,
            lhs,
            rhs,
        } = self.ml.expr_node(iter).0
            && self.is_unshadowed(rook_sema::GuardedPrimitive::Seq)
        {
            let (lo, _) = self.lower_expr(lhs);
            let (hi, _) = self.lower_expr(rhs);
            return (lo, hi, None);
        }
        let (seq_v, _) = self.lower_expr(iter);
        let one = self.emit_const_scalar(HlScalar::Int(RInteger::ONE), sp);
        let len_sym = self.ml.intern("length");
        let hi = self.emit_one(
            HlType::scalar_tensor(RDataType::Int, NaState::GuaranteedNoNa),
            HlOp::Call {
                callee: HlCallee::Builtin(len_sym),
                args: vec![seq_v],
            },
            sp,
        );
        (one, hi, Some(seq_v))
    }

    /// Binds the loop induction variable inside `for` body (`elem_at` when iterating a general vector).
    ///
    /// # Arguments
    /// * `var` - [`ParamName`] of loop variable.
    /// * `bid_opt` - Optional resolved [`BindingId`].
    /// * `iv` - `!hlrir.index` induction [`ValId`].
    /// * `seq_opt` - `None` when iterating `lo:hi` directly, or `Some(seq_val)` when indexing `seq_val[iv]`.
    /// * `sp` - Optional [`Span`].
    fn bind_for_induction_var(
        &mut self,
        var: ParamName,
        bid_opt: Option<BindingId>,
        iv: ValId,
        seq_opt: Option<ValId>,
        sp: Option<Span>,
    ) {
        let sym = match var {
            ParamName::Named { sym, .. } => sym,
            ParamName::Ellipsis => self.ml.intern("..."),
            ParamName::DotDotN(n) => self.ml.intern(&format!("..{n}")),
        };
        let (elem_v, elem_ty) = if let Some(seq_v) = seq_opt {
            let ty = HlType::any_tensor();
            let v = self.emit_one(
                ty.clone(),
                HlOp::ElemAt {
                    base: seq_v,
                    index: iv,
                },
                sp,
            );
            (v, ty)
        } else {
            let ty = HlType::scalar_tensor(RDataType::Int, NaState::GuaranteedNoNa);
            let zero = self.emit_const_scalar(HlScalar::Int(RInteger::ZERO), sp);
            let v = self.emit_one(
                ty.clone(),
                HlOp::Arith {
                    op: HlArithOp::Add,
                    lhs: iv,
                    rhs: zero,
                },
                sp,
            );
            (v, ty)
        };
        let bid = bid_opt.unwrap_or(BindingId::MIN);
        self.write_binding(bid, sym, elem_v, elem_ty, false, sp);
    }

    /// Lowers `while (cond) body` into `hlrir.scf.while` threading mutated SSA locals.
    ///
    /// # Arguments
    /// * `cond` - Condition [`ExprId`].
    /// * `body` - Loop body [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(null_val, null_ty)`.
    fn lower_scf_while(&mut self, cond: ExprId, body: ExprId, sp: Option<Span>) -> (ValId, HlType) {
        let carried = self.collect_mutated_ssa_bindings(&[cond, body]);
        self.emit_while_skeleton(&carried, sp, |ctx| ctx.lower_expr(cond).0, body)
    }

    /// Lowers `repeat body` as `hlrir.scf.while` with constant `TRUE` header condition.
    ///
    /// # Arguments
    /// * `body` - Loop body [`ExprId`].
    /// * `sp` - Optional [`Span`].
    ///
    /// # Returns
    /// `(null_val, null_ty)`.
    fn lower_scf_repeat(&mut self, body: ExprId, sp: Option<Span>) -> (ValId, HlType) {
        let carried = self.collect_mutated_ssa_bindings(&[body]);
        self.emit_while_skeleton(
            &carried,
            sp,
            |ctx| ctx.emit_const_scalar(HlScalar::Logical(RLogical::True), sp),
            body,
        )
    }

    /// Shared `hlrir.scf.while` region builder for `while` and `repeat`.
    ///
    /// # Arguments
    /// * `carried` - Loop-carried [`BindingId`]s.
    /// * `sp` - Optional [`Span`].
    /// * `build_cond` - Header condition builder.
    /// * `body` - Loop body [`ExprId`].
    ///
    /// # Returns
    /// `(null_val, null_ty)`.
    fn emit_while_skeleton<F>(
        &mut self,
        carried: &[BindingId],
        sp: Option<Span>,
        build_cond: F,
        body: ExprId,
    ) -> (ValId, HlType)
    where
        F: FnOnce(&mut Self) -> ValId,
    {
        let mut init_vals = Vec::with_capacity(carried.len());
        let mut iter_tys = Vec::with_capacity(carried.len());
        for &bid in carried {
            let (v, ty) = self.read_eager_slot(bid);
            init_vals.push(v);
            iter_tys.push(ty);
        }
        let snapshot = self.ssa_vars.clone();
        let saved_bb = self.cur_bb;

        let mut cond_params = Vec::with_capacity(carried.len());
        let mut cond_pass = Vec::with_capacity(carried.len());
        for (idx, &bid) in carried.iter().enumerate() {
            let pv = self.ml.module.fresh_val();
            let pty = iter_tys
                .get(idx)
                .cloned()
                .unwrap_or_else(HlType::any_tensor);
            cond_params.push(HlBlockParam {
                val: pv,
                ty: pty.clone(),
            });
            cond_pass.push(pv);
            self.ssa_vars.insert(bid, (SsaSlot::Eager(pv), pty));
        }
        let cond_bb = self.ml.module.alloc_block(cond_params);
        self.cur_bb = cond_bb;
        let cv = build_cond(self);
        self.emit_no_result(
            HlOp::Condition {
                cond: cv,
                args: cond_pass,
            },
            sp,
        );
        let cond_region = self.ml.module.alloc_region(vec![cond_bb]);

        self.ssa_vars.clone_from(&snapshot);
        let mut body_params = Vec::with_capacity(carried.len());
        for (idx, &bid) in carried.iter().enumerate() {
            let pv = self.ml.module.fresh_val();
            let pty = iter_tys
                .get(idx)
                .cloned()
                .unwrap_or_else(HlType::any_tensor);
            body_params.push(HlBlockParam {
                val: pv,
                ty: pty.clone(),
            });
            self.ssa_vars.insert(bid, (SsaSlot::Eager(pv), pty));
        }
        let body_bb = self.ml.module.alloc_block(body_params);
        self.cur_bb = body_bb;
        let _ = self.lower_expr(body);
        let mut yielded = Vec::with_capacity(carried.len());
        for &bid in carried {
            yielded.push(self.read_eager_slot(bid).0);
        }
        self.emit_no_result(HlOp::Yield { values: yielded }, sp);
        let body_region = self.ml.module.alloc_region(vec![body_bb]);

        self.cur_bb = saved_bb;
        self.ssa_vars = snapshot;
        let mut results = Vec::with_capacity(carried.len());
        for ty in &iter_tys {
            results.push((self.ml.module.fresh_val(), ty.clone()));
        }
        let inst_id = self.ml.module.alloc_inst(
            results.clone(),
            HlOp::ScfWhile {
                init_args: init_vals,
                cond_region,
                body_region,
            },
            sp,
        );
        self.ml.module.push_inst_to_block(self.cur_bb, inst_id);
        for (idx, &bid) in carried.iter().enumerate() {
            let _ = results.get(idx).map(|(rv, rty)| {
                self.ssa_vars
                    .insert(bid, (SsaSlot::Eager(*rv), rty.clone()));
            });
        }
        self.lower_scalar_lit(HlScalar::Null, sp)
    }
}
