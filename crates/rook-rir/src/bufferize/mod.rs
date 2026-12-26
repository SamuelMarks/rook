// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `HLRIR`-to-`RIR` bufferization and speculative fast/slow loop versioning (`rook-rir::bufferize`).
//!
//! Lowers whole-vector [`rook_core::Verified<HlModule>`] into explicit descriptor [`rook_core::Verified<RirModule>`]:
//! - Maps `!hlrir.tensor<...>` to `!rir.vec_box<ElemTy, Rank, ...>` or `!rir.sexp`.
//! - Lowers `hlrir.compact_seq` to `O(1)` `!rir.seq_box` (`rir.seq_box.create`).
//! - Lowers numeric `hlrir.elemental` and `hlrir.reduce` operations to multi-versioned
//!   `rir.fast_guard` + `rir.scf.if` regions:
//!   - **Fast Version**: Contiguous unboxed `f64`/`i32` `rir.scf.for` loop using
//!     `rir.vec_load_unboxed`, `rir.unboxed_arith`/`unary`/`math`, `rir.vec_store_unboxed`,
//!     and `rir.set_no_na %buf, true` (reusing `in_place` buffers via `rir.ensure_unique`).
//!   - **Slow Version**: Runtime fallback (`rir.slow_elemental` / `rir.slow_reduce`) preserving
//!     `NA_real_` (`1954`), `NA_integer_` overflow warnings, recycling warnings, attributes,
//!     and `S3`/`S4` dispatch.
//! - Inserts explicit `rir.retain`, `rir.release`, and `rir.ensure_unique` operations for COW.

/// Speculative fast/slow `hlrir.elemental` and `hlrir.reduce` loop versioning.
mod loop_versioning;
/// Unboxed `!rir.f64` / `!rir.i32` scalar `iter_args` lowering for `hlrir.scf.for`.
mod scalar_lanes;

use crate::ir::{RirBlockParam, RirBoxMeta, RirElemTy, RirModule, RirOp, RirRank, RirType, ValId};
use crate::verify::verify_rir;
use rook_core::{BlockId, FuncId, RInteger, Rank, RegionId, Span, SymbolId, Unverified, Verified};
use rook_error::{RookError, RookResult};
use rook_hlrir::{HlCallee, HlFunc, HlInst, HlModule, HlOp, HlScalar, HlType};
use rook_sema::{CowState, NaState, ObjectState, RDataType, ShapeState};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Bufferizes a [`Verified<HlModule>`] into a verified [`Verified<RirModule>`].
///
/// # Arguments
/// * `hl` - Verified `HLRIR` module.
/// * `interner` - Mutable [`SymbolInterner`] for slow-path kernel symbols.
///
/// # Returns
/// Bufferized and verified [`Verified<RirModule>`].
///
/// # Errors
/// Propagates symbol interner capacity or `RirVerifier` errors.
pub fn bufferize_hlrir(
    hl: &Verified<HlModule>,
    interner: &mut SymbolInterner,
) -> RookResult<Verified<RirModule>> {
    let mut ctx = BufferizeCtx {
        hl: hl.inner(),
        interner,
        rir: RirModule::new(),
        func_map: BTreeMap::new(),
        err: None,
    };
    ctx.lower_module();
    if let Some(err) = ctx.err {
        return Err(err);
    }
    verify_rir(Unverified::new(ctx.rir))
}

/// Bundled `hlrir.compact_seq` operands lowered into `!rir.seq_box`.
#[derive(Clone, Copy)]
struct CompactSeqSpec {
    /// Destination SSA [`ValId`].
    out_v: ValId,
    /// Range start [`ValId`].
    start: ValId,
    /// Range end [`ValId`].
    end: ValId,
    /// Optional source [`Span`].
    sp: Option<Span>,
}

/// Module-wide `HLRIR` → `RIR` bufferization state.
pub(super) struct BufferizeCtx<'a> {
    /// Input [`HlModule`].
    pub(super) hl: &'a HlModule,
    /// Symbol interner.
    pub(super) interner: &'a mut SymbolInterner,
    /// Output [`RirModule`].
    pub(super) rir: RirModule,
    /// Map from `HLRIR` [`FuncId`] to `RIR` [`FuncId`].
    pub(super) func_map: BTreeMap<FuncId, FuncId>,
    /// Sticky first [`RookError`] encountered during interning.
    pub(super) err: Option<RookError>,
}

impl BufferizeCtx<'_> {
    /// Interns `name` in `self.interner`, recording any error into `self.err`.
    ///
    /// # Arguments
    /// * `name` - UTF-8 symbol string.
    ///
    /// # Returns
    /// Interned [`SymbolId`] (or `SymbolId::MIN` on recorded error).
    pub(super) fn intern(&mut self, name: &str) -> SymbolId {
        match self.interner.intern(name) {
            Ok(sym) => sym,
            Err(e) => {
                let _ = self.err.get_or_insert(e);
                SymbolId::MIN
            }
        }
    }

    /// Pre-allocates all functions in `self.rir` and bufferizes every function body.
    fn lower_module(&mut self) {
        self.rir.next_val_raw = self.hl.next_val_raw.max(1);
        for hfunc in &self.hl.funcs {
            let ret_ty = lower_hl_type(&hfunc.return_type);
            let rfid = self
                .rir
                .alloc_func(hfunc.name, ret_ty, hfunc.purity, RegionId::MIN);
            self.func_map.insert(hfunc.id, rfid);
        }

        let funcs: Vec<HlFunc> = self.hl.funcs.clone();
        for hfunc in funcs {
            let rfid = self.func_map.get(&hfunc.id).copied().unwrap_or(FuncId::MIN);
            let mut val_types: BTreeMap<ValId, RirType> = BTreeMap::new();
            let mut val_map: BTreeMap<ValId, ValId> = BTreeMap::new();
            let body_reg = self.lower_region(hfunc.body, &mut val_types, &mut val_map);
            let _ = self.rir.func_mut(rfid).map(|f| f.body = body_reg);
        }
    }

    /// Bufferizes a structured or CFG [`RegionId`] from `self.hl` into `self.rir`.
    ///
    /// # Arguments
    /// * `hl_reg` - Source `HLRIR` [`RegionId`].
    /// * `val_types` - Active `ValId -> RirType` table.
    /// * `val_map` - Remapped `HLRIR` `ValId -> RIR ValId` table.
    ///
    /// # Returns
    /// Newly allocated `RIR` [`RegionId`].
    pub(super) fn lower_region(
        &mut self,
        hl_reg: RegionId,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) -> RegionId {
        let hl_bbs = self.hl.region_blocks(hl_reg).to_vec();
        let mut rir_bbs = Vec::with_capacity(hl_bbs.len());
        let mut bb_map: BTreeMap<BlockId, BlockId> = BTreeMap::new();

        for &hbb in &hl_bbs {
            let mut rparams = Vec::new();
            for p in self.hl.block_params(hbb) {
                let rty = lower_hl_type(&p.ty);
                val_types.insert(p.val, rty);
                rparams.push(RirBlockParam {
                    val: p.val,
                    ty: rty,
                });
            }
            let rbb = self.rir.alloc_block(rparams);
            bb_map.insert(hbb, rbb);
            rir_bbs.push(rbb);
        }

        for (&hbb, &rbb) in hl_bbs.iter().zip(rir_bbs.iter()) {
            for hinst in self.hl.collect_block_insts(hbb) {
                self.lower_inst(rbb, &hinst, &bb_map, val_types, val_map);
            }
        }

        self.rir.alloc_region(rir_bbs)
    }

    /// Resolves a possibly remapped `HLRIR` [`ValId`].
    ///
    /// # Arguments
    /// * `v` - Source [`ValId`].
    /// * `val_map` - Remapping table.
    ///
    /// # Returns
    /// Resolved `RIR` [`ValId`].
    pub(super) fn map_v(v: ValId, val_map: &BTreeMap<ValId, ValId>) -> ValId {
        val_map.get(&v).copied().unwrap_or(v)
    }

    /// Maps a slice of `HLRIR` [`ValId`]s through `val_map`.
    ///
    /// # Arguments
    /// * `vals` - Source [`ValId`] slice.
    /// * `val_map` - Remapping table.
    ///
    /// # Returns
    /// Remapped `Vec<ValId>`.
    pub(super) fn map_vs(vals: &[ValId], val_map: &BTreeMap<ValId, ValId>) -> Vec<ValId> {
        vals.iter().map(|&v| Self::map_v(v, val_map)).collect()
    }

    /// Emits a 1-result instruction into `bb`.
    ///
    /// # Arguments
    /// * `bb` - Destination [`BlockId`].
    /// * `res_v` - Result [`ValId`].
    /// * `res_ty` - Result [`RirType`].
    /// * `op` - [`RirOp`] payload.
    /// * `span` - Optional source [`Span`].
    pub(super) fn emit_res(
        &mut self,
        bb: BlockId,
        res_v: ValId,
        res_ty: RirType,
        op: RirOp,
        span: Option<Span>,
    ) {
        let iid = self.rir.alloc_inst(vec![(res_v, res_ty)], op, span);
        self.rir.push_inst_to_block(bb, iid);
    }

    /// Emits a fresh 1-result instruction into `bb`.
    ///
    /// # Arguments
    /// * `bb` - Destination [`BlockId`].
    /// * `res_ty` - Result [`RirType`].
    /// * `op` - [`RirOp`] payload.
    /// * `span` - Optional [`Span`].
    /// * `val_types` - Type map receiving `(v, res_ty)`.
    ///
    /// # Returns
    /// Fresh result [`ValId`].
    pub(super) fn emit_fresh(
        &mut self,
        bb: BlockId,
        res_ty: RirType,
        op: RirOp,
        span: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> ValId {
        let v = self.rir.fresh_val();
        val_types.insert(v, res_ty);
        let iid = self.rir.alloc_inst(vec![(v, res_ty)], op, span);
        self.rir.push_inst_to_block(bb, iid);
        v
    }

    /// Emits a 0-result instruction into `bb`.
    ///
    /// # Arguments
    /// * `bb` - Destination [`BlockId`].
    /// * `op` - [`RirOp`] payload.
    /// * `span` - Optional [`Span`].
    pub(super) fn emit_void(&mut self, bb: BlockId, op: RirOp, span: Option<Span>) {
        let iid = self.rir.alloc_inst(Vec::new(), op, span);
        self.rir.push_inst_to_block(bb, iid);
    }

    /// Lowers one [`HlInst`] into `rbb`.
    ///
    /// # Arguments
    /// * `rbb` - Destination `RIR` [`BlockId`].
    /// * `hinst` - Source [`HlInst`].
    /// * `bb_map` - Intra-region `BlockId` map.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    pub(super) fn lower_inst(
        &mut self,
        rbb: BlockId,
        hinst: &HlInst,
        bb_map: &BTreeMap<BlockId, BlockId>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) {
        let sp = hinst.span;
        let (out_v, out_ty) = hinst
            .results
            .first()
            .map_or((ValId::MIN, RirType::Sexp), |(v, t)| (*v, lower_hl_type(t)));

        if let HlOp::Elemental {
            inputs,
            in_place_input,
            body,
        } = &hinst.op
        {
            let mapped_in = Self::map_vs(inputs, val_map);
            self.lower_elemental(
                rbb,
                (out_v, out_ty),
                (&mapped_in, *in_place_input, *body),
                sp,
                val_types,
            );
        } else if let HlOp::Reduce { kind, input, na_rm } = &hinst.op {
            let mv = Self::map_v(*input, val_map);
            self.lower_reduce(rbb, (out_v, out_ty), (*kind, mv, *na_rm), sp, val_types);
        } else if let HlOp::Subassign {
            kind,
            base,
            indices,
            value,
            in_place,
        } = &hinst.op
        {
            let mb = Self::map_v(*base, val_map);
            let mi = Self::map_vs(indices, val_map);
            let mv = Self::map_v(*value, val_map);
            self.lower_subassign(
                rbb,
                (out_v, out_ty),
                (*kind, mb, mi, mv, *in_place),
                sp,
                val_types,
            );
        } else if let HlOp::CompactSeq { start, end } = &hinst.op {
            let spec = CompactSeqSpec {
                out_v,
                start: *start,
                end: *end,
                sp,
            };
            self.lower_compact_seq(rbb, spec, val_types, val_map);
        } else if let HlOp::ScfFor {
            lower,
            upper,
            iter_args,
            body,
        } = &hinst.op
            && self.try_lower_unboxed_scf_for(
                rbb,
                hinst,
                (*lower, *upper, iter_args, *body),
                val_types,
                val_map,
            )
        {
            // Lowered directly with unboxed `!rir.f64` / `!rir.i32` scalar `iter_args`.
        } else {
            self.lower_direct_or_cf_inst(rbb, hinst, bb_map, val_types, val_map);
        }
    }

    /// Lowers `hlrir.compact_seq` into `!rir.seq_box`.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `spec` - [`CompactSeqSpec`] containing result, bounds, and span.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    fn lower_compact_seq(
        &mut self,
        rbb: BlockId,
        spec: CompactSeqSpec,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &BTreeMap<ValId, ValId>,
    ) {
        let ms = Self::map_v(spec.start, val_map);
        let me = Self::map_v(spec.end, val_map);
        let step_ty = RirType::VecBox(RirBoxMeta::vector_1d(
            RirElemTy::Int,
            CowState::UniqueOwned,
            true,
        ));
        let step = self.emit_fresh(
            rbb,
            step_ty,
            RirOp::ConstScalar(HlScalar::Int(RInteger::ONE)),
            spec.sp,
            val_types,
        );
        val_types.insert(spec.out_v, RirType::SeqBox);
        self.emit_res(
            rbb,
            spec.out_v,
            RirType::SeqBox,
            RirOp::SeqBoxCreate {
                start: ms,
                end: me,
                step,
            },
            spec.sp,
        );
    }

    /// Lowers `hlrir.subassign` into `rir.ensure_unique` (materializing `!rir.vec_box` if needed)
    /// followed by `rir.subassign`.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `out` - `(out_val, out_rir_type)`.
    /// * `sub` - `(kind, base, indices, value, in_place)`.
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    fn lower_subassign(
        &mut self,
        rbb: BlockId,
        out: (ValId, RirType),
        sub: (rook_hlrir::HlSubsetKind, ValId, Vec<ValId>, ValId, bool),
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) {
        let (out_v, out_ty) = out;
        let (kind, base, indices, value, _in_place) = sub;
        let base_ty = val_types.get(&base).copied().unwrap_or(RirType::Sexp);
        let vec_base = if base_ty.as_vec_box().is_some() {
            base
        } else {
            let box_ty = RirType::VecBox(RirBoxMeta::vector_1d(
                RirElemTy::Sexp,
                CowState::MaybeShared,
                false,
            ));
            self.emit_fresh(
                rbb,
                box_ty,
                RirOp::UnboxVec {
                    elem_ty: RirElemTy::Sexp,
                    input: base,
                },
                sp,
                val_types,
            )
        };
        let uniq_ty = val_types.get(&vec_base).copied().unwrap_or(out_ty);
        let uniq_base = self.emit_fresh(
            rbb,
            uniq_ty,
            RirOp::EnsureUnique { input: vec_base },
            sp,
            val_types,
        );
        val_types.insert(out_v, out_ty);
        self.emit_res(
            rbb,
            out_v,
            out_ty,
            RirOp::Subassign {
                kind,
                base: uniq_base,
                indices,
                value,
            },
            sp,
        );
    }

    /// Lowers remaining scalar, matrix, env, promise, closure, call, `scf`, and terminator `HlInst`s.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `hinst` - Source [`HlInst`].
    /// * `bb_map` - Intra-region `BlockId` map.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    fn lower_direct_or_cf_inst(
        &mut self,
        rbb: BlockId,
        hinst: &HlInst,
        bb_map: &BTreeMap<BlockId, BlockId>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) {
        let sp = hinst.span;
        let mut rresults = Vec::with_capacity(hinst.results.len());
        for (rv, hty) in &hinst.results {
            let rty = lower_hl_type(hty);
            val_types.insert(*rv, rty);
            rresults.push((*rv, rty));
        }

        let op = if let HlOp::ConstScalar(s) = &hinst.op {
            RirOp::ConstScalar(*s)
        } else if let HlOp::ConstVec {
            elem_type,
            elements,
        } = &hinst.op
        {
            RirOp::ConstVec {
                elem_ty: map_data_type(*elem_type),
                elements: elements.clone(),
            }
        } else if let HlOp::ElemAt { base, index } = &hinst.op {
            RirOp::Subset {
                kind: rook_hlrir::HlSubsetKind::Single,
                base: Self::map_v(*base, val_map),
                indices: vec![Self::map_v(*index, val_map)],
            }
        } else if let HlOp::Arith { op, lhs, rhs } = &hinst.op {
            RirOp::SlowElemental {
                kernel: self.intern(op.as_str()),
                inputs: vec![Self::map_v(*lhs, val_map), Self::map_v(*rhs, val_map)],
            }
        } else if let HlOp::Unary { op, input } = &hinst.op {
            RirOp::SlowElemental {
                kernel: self.intern(op.as_str()),
                inputs: vec![Self::map_v(*input, val_map)],
            }
        } else if let HlOp::Math { op, input } = &hinst.op {
            RirOp::SlowElemental {
                kernel: self.intern(op.as_str()),
                inputs: vec![Self::map_v(*input, val_map)],
            }
        } else if let HlOp::MatMul { lhs, rhs } = &hinst.op {
            RirOp::MatMul {
                lhs: Self::map_v(*lhs, val_map),
                rhs: Self::map_v(*rhs, val_map),
            }
        } else if let HlOp::Transpose { input } = &hinst.op {
            RirOp::Transpose {
                input: Self::map_v(*input, val_map),
            }
        } else if let HlOp::Subset {
            kind,
            base,
            indices,
        } = &hinst.op
        {
            RirOp::Subset {
                kind: *kind,
                base: Self::map_v(*base, val_map),
                indices: Self::map_vs(indices, val_map),
            }
        } else {
            self.lower_env_call_scf_or_term_op(&hinst.op, bb_map, val_types, val_map)
        };
        let iid = self.rir.alloc_inst(rresults, op, sp);
        self.rir.push_inst_to_block(rbb, iid);
    }

    /// Translates environment, promise, closure, call, `scf`, and terminator [`HlOp`]s to [`RirOp`].
    ///
    /// # Arguments
    /// * `hop` - Source [`HlOp`].
    /// * `bb_map` - Intra-region `BlockId` map.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    ///
    /// # Returns
    /// Lowered [`RirOp`].
    fn lower_env_call_scf_or_term_op(
        &mut self,
        hop: &HlOp,
        bb_map: &BTreeMap<BlockId, BlockId>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) -> RirOp {
        if let HlOp::EnvLoad { env, sym } = hop {
            RirOp::EnvLoad {
                env: Self::map_v(*env, val_map),
                sym: *sym,
            }
        } else if let HlOp::EnvStore {
            env,
            sym,
            value,
            is_super,
        } = hop
        {
            RirOp::EnvStore {
                env: Self::map_v(*env, val_map),
                sym: *sym,
                value: Self::map_v(*value, val_map),
                is_super: *is_super,
            }
        } else if let HlOp::PromiseCreate { expr_hint, body } = hop {
            let rbody = self.lower_region(*body, val_types, val_map);
            RirOp::PromiseCreate {
                expr_hint: *expr_hint,
                body: rbody,
            }
        } else if let HlOp::PromiseForce { promise } = hop {
            RirOp::PromiseForce {
                promise: Self::map_v(*promise, val_map),
            }
        } else if let HlOp::ClosureCreate { func, captures } = hop {
            RirOp::ClosureCreate {
                func: self.func_map.get(func).copied().unwrap_or(*func),
                captures: Self::map_vs(captures, val_map),
            }
        } else if let HlOp::Call { callee, args } = hop {
            let rcallee = match callee {
                HlCallee::Direct(fid) => {
                    HlCallee::Direct(self.func_map.get(fid).copied().unwrap_or(*fid))
                }
                HlCallee::Builtin(sym) => HlCallee::Builtin(*sym),
                HlCallee::Indirect(fv) => HlCallee::Indirect(Self::map_v(*fv, val_map)),
            };
            RirOp::Call {
                callee: rcallee,
                args: Self::map_vs(args, val_map),
            }
        } else if let HlOp::DispatchS3 { generic, args } = hop {
            RirOp::DispatchS3 {
                generic: *generic,
                args: Self::map_vs(args, val_map),
            }
        } else {
            self.lower_scf_or_term_op(hop, bb_map, val_types, val_map)
        }
    }

    /// Translates `ScfIf`, `ScfFor`, `ScfWhile`, `Return`, `Yield`, `Condition`, `Br`, `CondBr`, and `EnvAlloc`.
    ///
    /// # Arguments
    /// * `hop` - Source [`HlOp`].
    /// * `bb_map` - Intra-region `BlockId` map.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    ///
    /// # Returns
    /// Lowered [`RirOp`].
    fn lower_scf_or_term_op(
        &mut self,
        hop: &HlOp,
        bb_map: &BTreeMap<BlockId, BlockId>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) -> RirOp {
        if let HlOp::ScfIf {
            cond,
            then_region,
            else_region,
        } = hop
        {
            RirOp::ScfIf {
                cond: Self::map_v(*cond, val_map),
                then_region: self.lower_region(*then_region, val_types, val_map),
                else_region: self.lower_region(*else_region, val_types, val_map),
            }
        } else if let HlOp::ScfFor {
            lower,
            upper,
            iter_args,
            body,
        } = hop
        {
            RirOp::ScfFor {
                lower: Self::map_v(*lower, val_map),
                upper: Self::map_v(*upper, val_map),
                iter_args: Self::map_vs(iter_args, val_map),
                body: self.lower_region(*body, val_types, val_map),
            }
        } else if let HlOp::ScfWhile {
            init_args,
            cond_region,
            body_region,
        } = hop
        {
            RirOp::ScfWhile {
                init_args: Self::map_vs(init_args, val_map),
                cond_region: self.lower_region(*cond_region, val_types, val_map),
                body_region: self.lower_region(*body_region, val_types, val_map),
            }
        } else if let HlOp::Return { value } = hop {
            RirOp::Return {
                value: Self::map_v(*value, val_map),
            }
        } else if let HlOp::Yield { values } = hop {
            RirOp::Yield {
                values: Self::map_vs(values, val_map),
            }
        } else if let HlOp::Condition { cond, args } = hop {
            RirOp::Condition {
                cond: Self::map_v(*cond, val_map),
                args: Self::map_vs(args, val_map),
            }
        } else if let HlOp::Br { target, args } = hop {
            RirOp::Br {
                target: bb_map.get(target).copied().unwrap_or(*target),
                args: Self::map_vs(args, val_map),
            }
        } else if let HlOp::CondBr {
            cond,
            then_bb,
            then_args,
            else_bb,
            else_args,
        } = hop
        {
            RirOp::CondBr {
                cond: Self::map_v(*cond, val_map),
                then_bb: bb_map.get(then_bb).copied().unwrap_or(*then_bb),
                then_args: Self::map_vs(then_args, val_map),
                else_bb: bb_map.get(else_bb).copied().unwrap_or(*else_bb),
                else_args: Self::map_vs(else_args, val_map),
            }
        } else {
            RirOp::EnvAlloc
        }
    }
}

/// Lowers an `HLRIR` [`HlType`] into its explicit [`RirType`] descriptor.
///
/// # Arguments
/// * `hty` - Source [`HlType`].
///
/// # Returns
/// Corresponding [`RirType`].
#[must_use]
pub fn lower_hl_type(hty: &HlType) -> RirType {
    match hty {
        HlType::Index => RirType::Index,
        HlType::Env => RirType::EnvRef,
        HlType::Promise(_) => RirType::PromiseRef,
        HlType::Tensor(lat) => match lat.data_type {
            RDataType::Closure => RirType::ClosureRef,
            RDataType::Bottom | RDataType::Null | RDataType::AnySexp => RirType::Sexp,
            RDataType::Logical
            | RDataType::Int
            | RDataType::Double
            | RDataType::Complex
            | RDataType::Raw
            | RDataType::Character
            | RDataType::List => {
                let elem_ty = map_data_type(lat.data_type);
                let rank = match &lat.shape {
                    ShapeState::Scalar | ShapeState::KnownLen(_) => RirRank::Known(Rank::VECTOR),
                    ShapeState::KnownDims(d) => RirRank::Known(d.rank()),
                    ShapeState::DynamicRank(r) => RirRank::Known(*r),
                    ShapeState::UnknownShape => RirRank::Dynamic,
                };
                let is_object = lat.object != ObjectState::GuaranteedUnclassed;
                let has_attrs =
                    is_object || !matches!(lat.shape, ShapeState::Scalar | ShapeState::KnownLen(_));
                RirType::VecBox(RirBoxMeta {
                    elem_ty,
                    rank,
                    cow: lat.cow,
                    no_na: lat.na == NaState::GuaranteedNoNa,
                    is_object,
                    has_attrs,
                })
            }
        },
    }
}

/// Maps an [`RDataType`] to its [`RirElemTy`] storage representation.
///
/// # Arguments
/// * `dt` - Source [`RDataType`].
///
/// # Returns
/// Corresponding [`RirElemTy`].
pub(super) const fn map_data_type(dt: RDataType) -> RirElemTy {
    match dt {
        RDataType::Logical => RirElemTy::Logical,
        RDataType::Int => RirElemTy::Int,
        RDataType::Double => RirElemTy::Double,
        RDataType::Complex => RirElemTy::Complex,
        RDataType::Raw => RirElemTy::Raw,
        RDataType::Character => RirElemTy::Character,
        RDataType::List
        | RDataType::Bottom
        | RDataType::Null
        | RDataType::Closure
        | RDataType::AnySexp => RirElemTy::Sexp,
    }
}
