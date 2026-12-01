// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `HLRIR`-to-`RIR` bufferization and speculative fast/slow loop versioning (`rook-rir::bufferize`).
//!
//! Lowers whole-vector [`Verified<HlModule>`] into explicit descriptor [`Verified<RirModule>`]:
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

use crate::ir::{RirBlockParam, RirBoxMeta, RirElemTy, RirModule, RirOp, RirRank, RirType, ValId};
use crate::verify::verify_rir;
use rook_core::{
    BlockId, FuncId, RDouble, RInteger, Rank, RegionId, Span, SymbolId, Unverified, Verified,
};
use rook_error::{RookError, RookResult};
use rook_hlrir::{
    HlArithOp, HlCallee, HlFunc, HlInst, HlModule, HlOp, HlReduceKind, HlScalar, HlType, HlUnaryOp,
};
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

/// Module-wide `HLRIR` → `RIR` bufferization state.
struct BufferizeCtx<'a> {
    /// Input [`HlModule`].
    hl: &'a HlModule,
    /// Symbol interner.
    interner: &'a mut SymbolInterner,
    /// Output [`RirModule`].
    rir: RirModule,
    /// Map from `HLRIR` [`FuncId`] to `RIR` [`FuncId`].
    func_map: BTreeMap<FuncId, FuncId>,
    /// Sticky first [`RookError`] encountered during interning.
    err: Option<RookError>,
}

impl BufferizeCtx<'_> {
    /// Interns `name` in `self.interner`, recording any error into `self.err`.
    ///
    /// # Arguments
    /// * `name` - UTF-8 symbol string.
    ///
    /// # Returns
    /// Interned [`SymbolId`] (or `SymbolId::MIN` on recorded error).
    fn intern(&mut self, name: &str) -> SymbolId {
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
    fn lower_region(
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
    fn map_v(v: ValId, val_map: &BTreeMap<ValId, ValId>) -> ValId {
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
    fn map_vs(vals: &[ValId], val_map: &BTreeMap<ValId, ValId>) -> Vec<ValId> {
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
    fn emit_res(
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
    fn emit_fresh(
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
    fn emit_void(&mut self, bb: BlockId, op: RirOp, span: Option<Span>) {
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
    fn lower_inst(
        &mut self,
        rbb: BlockId,
        hinst: &HlInst,
        bb_map: &BTreeMap<BlockId, BlockId>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) {
        let sp = hinst.span;
        let out_pair = hinst.results.first().map(|(v, t)| (*v, lower_hl_type(t)));

        if let HlOp::Elemental {
            inputs,
            in_place_input,
            body,
        } = &hinst.op
        {
            if let Some((out_v, out_ty)) = out_pair {
                let mapped_in = Self::map_vs(inputs, val_map);
                self.lower_elemental(
                    rbb,
                    (out_v, out_ty),
                    (&mapped_in, *in_place_input, *body),
                    sp,
                    val_types,
                );
            }
        } else if let HlOp::Reduce { kind, input, na_rm } = &hinst.op {
            if let Some((out_v, out_ty)) = out_pair {
                let mv = Self::map_v(*input, val_map);
                self.lower_reduce(rbb, (out_v, out_ty), (*kind, mv, *na_rm), sp, val_types);
            }
        } else if let HlOp::Subassign {
            kind,
            base,
            indices,
            value,
            in_place,
        } = &hinst.op
        {
            if let Some((out_v, out_ty)) = out_pair {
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
            }
        } else if let HlOp::CompactSeq { start, end } = &hinst.op {
            if let Some((out_v, _)) = out_pair {
                self.lower_compact_seq(rbb, out_v, *start, *end, sp, val_types, val_map);
            }
        } else {
            self.lower_direct_or_cf_inst(rbb, hinst, bb_map, val_types, val_map);
        }
    }

    /// Lowers `hlrir.compact_seq` into `!rir.seq_box`.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `out_v` - Result [`ValId`].
    /// * `start` - Start [`ValId`].
    /// * `end` - End [`ValId`].
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    #[allow(clippy::too_many_arguments)]
    fn lower_compact_seq(
        &mut self,
        rbb: BlockId,
        out_v: ValId,
        start: ValId,
        end: ValId,
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &BTreeMap<ValId, ValId>,
    ) {
        let ms = Self::map_v(start, val_map);
        let me = Self::map_v(end, val_map);
        let step_ty = RirType::VecBox(RirBoxMeta::vector_1d(
            RirElemTy::Int,
            CowState::UniqueOwned,
            true,
        ));
        let step = self.emit_fresh(
            rbb,
            step_ty,
            RirOp::ConstScalar(HlScalar::Int(RInteger::ONE)),
            sp,
            val_types,
        );
        val_types.insert(out_v, RirType::SeqBox);
        self.emit_res(
            rbb,
            out_v,
            RirType::SeqBox,
            RirOp::SeqBoxCreate {
                start: ms,
                end: me,
                step,
            },
            sp,
        );
    }

    /// Lowers `hlrir.elemental` into multi-versioned `rir.fast_guard` + fast/slow `rir.scf.if`
    /// when eligible, or `rir.slow_elemental` otherwise.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `out` - `(out_val, out_rir_type)`.
    /// * `elem` - `(mapped_inputs, in_place_input, hl_body_region)`.
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    fn lower_elemental(
        &mut self,
        rbb: BlockId,
        out: (ValId, RirType),
        elem: (&[ValId], Option<usize>, RegionId),
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) {
        let (out_v, out_ty) = out;
        let (inputs, in_place_input, hl_body) = elem;

        if let Some(meta) = out_ty.as_vec_box().copied()
            && let Some(lane_ty) = meta.elem_ty.unboxed_lane_type()
            && !inputs.is_empty()
            && self.is_fast_versionable_kernel(hl_body, inputs, val_types)
        {
            let mut retained_borrows = Vec::new();
            for (idx, &iv) in inputs.iter().enumerate() {
                if Some(idx) != in_place_input
                    && val_types.get(&iv).is_some_and(RirType::is_refcounted)
                {
                    self.emit_void(rbb, RirOp::Retain { value: iv }, sp);
                    retained_borrows.push(iv);
                }
            }

            let guard = self.emit_fresh(
                rbb,
                RirType::I1,
                RirOp::FastGuard {
                    inputs: inputs.to_vec(),
                    unshadowed: true,
                },
                sp,
                val_types,
            );

            let then_reg = self.build_fast_elemental_region(
                meta,
                lane_ty,
                inputs,
                in_place_input,
                hl_body,
                sp,
                val_types,
            );
            let else_reg = self.build_slow_elemental_region(out_ty, inputs, sp, val_types);

            val_types.insert(out_v, out_ty);
            self.emit_res(
                rbb,
                out_v,
                out_ty,
                RirOp::ScfIf {
                    cond: guard,
                    then_region: then_reg,
                    else_region: else_reg,
                },
                sp,
            );

            for bv in retained_borrows.into_iter().rev() {
                self.emit_void(rbb, RirOp::Release { value: bv }, sp);
            }
            return;
        }

        let ksym = self.intern("elemental_slow");
        val_types.insert(out_v, out_ty);
        self.emit_res(
            rbb,
            out_v,
            out_ty,
            RirOp::SlowElemental {
                kernel: ksym,
                inputs: inputs.to_vec(),
            },
            sp,
        );
    }

    /// Checks whether `hl_body` can be lowered into a single-block unboxed SIMD fast loop.
    ///
    /// # Arguments
    /// * `hl_body` - Elemental `HLRIR` [`RegionId`].
    /// * `inputs` - Mapped input [`ValId`]s.
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// `true` when all inputs are numeric `!rir.vec_box`es and `hl_body` uses only unboxable scalar ops.
    fn is_fast_versionable_kernel(
        &self,
        hl_body: RegionId,
        inputs: &[ValId],
        val_types: &BTreeMap<ValId, RirType>,
    ) -> bool {
        let all_numeric_boxes = inputs.iter().all(|iv| {
            val_types
                .get(iv)
                .and_then(RirType::as_vec_box)
                .and_then(|m| m.elem_ty.unboxed_lane_type())
                .is_some()
        });
        if !all_numeric_boxes {
            return false;
        }
        let [only_bb] = self.hl.region_blocks(hl_body) else {
            return false;
        };
        for inst in self.hl.collect_block_insts(*only_bb) {
            if !is_unboxable_kernel_op(&inst.op) {
                return false;
            }
        }
        true
    }

    /// Builds the contiguous unboxed `then` fast-path [`RegionId`] for a versioned `hlrir.elemental`.
    ///
    /// # Arguments
    /// * `meta` - Output [`RirBoxMeta`].
    /// * `lane_ty` - Unboxed lane [`RirType`] (`I32` or `F64`).
    /// * `inputs` - Input [`ValId`]s.
    /// * `in_place_input` - Optional reusable input index.
    /// * `hl_body` - Source elemental [`RegionId`].
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated fast-path [`RegionId`].
    #[allow(clippy::too_many_arguments)]
    fn build_fast_elemental_region(
        &mut self,
        meta: RirBoxMeta,
        lane_ty: RirType,
        inputs: &[ValId],
        in_place_input: Option<usize>,
        hl_body: RegionId,
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let mut fast_meta = meta;
        fast_meta.cow = CowState::UniqueOwned;
        fast_meta.no_na = true;
        fast_meta.is_object = false;
        let fast_box_ty = RirType::VecBox(fast_meta);

        let fast_bb = self.rir.alloc_block(Vec::new());
        let len_v = self.emit_fresh(
            fast_bb,
            RirType::Index,
            RirOp::BroadcastLen {
                inputs: inputs.to_vec(),
            },
            sp,
            val_types,
        );
        let init_buf = match in_place_input.and_then(|k| inputs.get(k).copied()) {
            Some(reuse_in) => self.emit_fresh(
                fast_bb,
                fast_box_ty,
                RirOp::EnsureUnique { input: reuse_in },
                sp,
                val_types,
            ),
            None => self.emit_fresh(
                fast_bb,
                fast_box_ty,
                RirOp::AllocVec {
                    elem_ty: meta.elem_ty,
                    len: len_v,
                    no_na: true,
                },
                sp,
                val_types,
            ),
        };

        let one_v = self.emit_fresh(fast_bb, RirType::Index, RirOp::ConstIndex(1), sp, val_types);
        let loop_reg = self.build_unboxed_elemental_loop_body(
            fast_box_ty,
            lane_ty,
            meta.elem_ty == RirElemTy::Int,
            hl_body,
            sp,
            val_types,
        );
        let filled_buf = self.emit_fresh(
            fast_bb,
            fast_box_ty,
            RirOp::ScfFor {
                lower: one_v,
                upper: len_v,
                iter_args: vec![init_buf],
                body: loop_reg,
            },
            sp,
            val_types,
        );
        self.emit_void(
            fast_bb,
            RirOp::SetNoNa {
                target: filled_buf,
                no_na: true,
            },
            sp,
        );
        self.emit_void(
            fast_bb,
            RirOp::Yield {
                values: vec![filled_buf],
            },
            sp,
        );
        self.rir.alloc_region(vec![fast_bb])
    }

    /// Translates the scalar kernel instructions of `hl_body` into an unboxed `rir.scf.for` body region.
    ///
    /// # Arguments
    /// * `fast_box_ty` - Loop-carried `!rir.vec_box` [`RirType`].
    /// * `lane_ty` - Unboxed lane [`RirType`] (`I32` or `F64`).
    /// * `checked_i32` - Whether `i32` overflow checking applies.
    /// * `hl_body` - Source elemental [`RegionId`].
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated loop body [`RegionId`].
    fn build_unboxed_elemental_loop_body(
        &mut self,
        fast_box_ty: RirType,
        lane_ty: RirType,
        checked_i32: bool,
        hl_body: RegionId,
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let iv = self.rir.fresh_val();
        let cur_buf = self.rir.fresh_val();
        val_types.insert(iv, RirType::Index);
        val_types.insert(cur_buf, fast_box_ty);
        let loop_bb = self.rir.alloc_block(vec![
            RirBlockParam {
                val: iv,
                ty: RirType::Index,
            },
            RirBlockParam {
                val: cur_buf,
                ty: fast_box_ty,
            },
        ]);

        let src_bb = self
            .hl
            .region_blocks(hl_body)
            .first()
            .copied()
            .unwrap_or(BlockId::MIN);
        let mut lane_map: BTreeMap<ValId, ValId> = BTreeMap::new();
        if let Some(src_idx) = self.hl.block_params(src_bb).first() {
            lane_map.insert(src_idx.val, iv);
        }

        for kinst in self.hl.collect_block_insts(src_bb) {
            self.emit_unboxed_kernel_inst(
                loop_bb,
                (iv, cur_buf, lane_ty, checked_i32),
                &kinst,
                sp,
                &mut lane_map,
                val_types,
            );
        }
        self.rir.alloc_region(vec![loop_bb])
    }

    /// Emits a single unboxed scalar instruction inside the fast elemental loop body.
    ///
    /// # Arguments
    /// * `loop_bb` - Loop body [`BlockId`].
    /// * `loop_meta` - `(iv, cur_buf, lane_ty, checked_i32)`.
    /// * `kinst` - Source kernel [`HlInst`].
    /// * `sp` - Optional [`Span`].
    /// * `lane_map` - Kernel `ValId -> unboxed ValId` map.
    /// * `val_types` - Active `ValId -> RirType` map.
    fn emit_unboxed_kernel_inst(
        &mut self,
        loop_bb: BlockId,
        loop_meta: (ValId, ValId, RirType, bool),
        kinst: &HlInst,
        sp: Option<Span>,
        lane_map: &mut BTreeMap<ValId, ValId>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) {
        let (iv, cur_buf, lane_ty, checked_i32) = loop_meta;
        let old_res = kinst.results.first().map_or(ValId::MIN, |p| p.0);
        if let HlOp::ConstScalar(HlScalar::Int(i)) = kinst.op {
            let op = if lane_ty == RirType::F64 {
                RirOp::ConstF64(i.to_r_double())
            } else {
                RirOp::ConstI32(i)
            };
            let lv = self.emit_fresh(loop_bb, lane_ty, op, sp, val_types);
            lane_map.insert(old_res, lv);
        } else if let HlOp::ConstScalar(HlScalar::Double(d)) = kinst.op {
            let lv = self.emit_fresh(loop_bb, RirType::F64, RirOp::ConstF64(d), sp, val_types);
            lane_map.insert(old_res, lv);
        } else if let HlOp::ElemAt { base, index } = kinst.op {
            let idx_v = Self::map_v(index, lane_map);
            let lv = self.emit_fresh(
                loop_bb,
                lane_ty,
                RirOp::VecLoadUnboxed { base, index: idx_v },
                sp,
                val_types,
            );
            lane_map.insert(old_res, lv);
        } else if let HlOp::Arith { op, lhs, rhs } = kinst.op {
            let ml = Self::map_v(lhs, lane_map);
            let mr = Self::map_v(rhs, lane_map);
            let lv = self.emit_fresh(
                loop_bb,
                lane_ty,
                RirOp::UnboxedArith {
                    op,
                    lhs: ml,
                    rhs: mr,
                    checked_i32,
                },
                sp,
                val_types,
            );
            lane_map.insert(old_res, lv);
        } else if let HlOp::Unary { op, input } = kinst.op {
            let mi = Self::map_v(input, lane_map);
            let lv = self.emit_fresh(
                loop_bb,
                lane_ty,
                RirOp::UnboxedUnary { op, input: mi },
                sp,
                val_types,
            );
            lane_map.insert(old_res, lv);
        } else if let HlOp::Math { op, input } = kinst.op {
            let mi = Self::map_v(input, lane_map);
            let lv = self.emit_fresh(
                loop_bb,
                RirType::F64,
                RirOp::UnboxedMath { op, input: mi },
                sp,
                val_types,
            );
            lane_map.insert(old_res, lv);
        } else if let HlOp::Yield { values } = &kinst.op {
            let y0 = values.first().copied().unwrap_or(ValId::MIN);
            let lane_val = Self::map_v(y0, lane_map);
            self.emit_void(
                loop_bb,
                RirOp::VecStoreUnboxed {
                    base: cur_buf,
                    index: iv,
                    value: lane_val,
                },
                sp,
            );
            self.emit_void(
                loop_bb,
                RirOp::Yield {
                    values: vec![cur_buf],
                },
                sp,
            );
        }
    }

    /// Builds the `else` slow-path fallback [`RegionId`] calling `rir.slow_elemental`.
    ///
    /// # Arguments
    /// * `out_ty` - Result [`RirType`].
    /// * `inputs` - Input [`ValId`]s.
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated slow-path [`RegionId`].
    fn build_slow_elemental_region(
        &mut self,
        out_ty: RirType,
        inputs: &[ValId],
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let slow_bb = self.rir.alloc_block(Vec::new());
        let ksym = self.intern("elemental_slow");
        let slow_v = self.emit_fresh(
            slow_bb,
            out_ty,
            RirOp::SlowElemental {
                kernel: ksym,
                inputs: inputs.to_vec(),
            },
            sp,
            val_types,
        );
        self.emit_void(
            slow_bb,
            RirOp::Yield {
                values: vec![slow_v],
            },
            sp,
        );
        self.rir.alloc_region(vec![slow_bb])
    }

    /// Lowers `hlrir.reduce` into fast/slow versioned reduction (`Sum`/`Prod` on `f64`/`i32`)
    /// or `rir.slow_reduce`.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `out` - `(out_val, out_rir_type)`.
    /// * `red` - `(kind, input_val, na_rm)`.
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    fn lower_reduce(
        &mut self,
        rbb: BlockId,
        out: (ValId, RirType),
        red: (HlReduceKind, ValId, bool),
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) {
        let (out_v, out_ty) = out;
        let (kind, input, na_rm) = red;
        let acc_arith = match kind {
            HlReduceKind::Sum => Some(HlArithOp::Add),
            HlReduceKind::Prod => Some(HlArithOp::Mul),
            HlReduceKind::Min | HlReduceKind::Max | HlReduceKind::Any | HlReduceKind::All => None,
        };

        if let (Some(aop), Some(in_meta), Some(out_meta)) = (
            acc_arith,
            val_types.get(&input).and_then(RirType::as_vec_box).copied(),
            out_ty.as_vec_box().copied(),
        ) && let Some(lane_ty) = in_meta.elem_ty.unboxed_lane_type()
            && out_meta.elem_ty == in_meta.elem_ty
        {
            self.emit_void(rbb, RirOp::Retain { value: input }, sp);
            let guard = self.emit_fresh(
                rbb,
                RirType::I1,
                RirOp::FastGuard {
                    inputs: vec![input],
                    unshadowed: true,
                },
                sp,
                val_types,
            );
            let then_reg = self.build_fast_reduce_region(
                out_ty,
                out_meta.elem_ty,
                lane_ty,
                aop,
                input,
                sp,
                val_types,
            );
            let slow_bb = self.rir.alloc_block(Vec::new());
            let slow_v = self.emit_fresh(
                slow_bb,
                out_ty,
                RirOp::SlowReduce { kind, input, na_rm },
                sp,
                val_types,
            );
            self.emit_void(
                slow_bb,
                RirOp::Yield {
                    values: vec![slow_v],
                },
                sp,
            );
            let else_reg = self.rir.alloc_region(vec![slow_bb]);

            val_types.insert(out_v, out_ty);
            self.emit_res(
                rbb,
                out_v,
                out_ty,
                RirOp::ScfIf {
                    cond: guard,
                    then_region: then_reg,
                    else_region: else_reg,
                },
                sp,
            );
            self.emit_void(rbb, RirOp::Release { value: input }, sp);
            return;
        }

        val_types.insert(out_v, out_ty);
        self.emit_res(
            rbb,
            out_v,
            out_ty,
            RirOp::SlowReduce { kind, input, na_rm },
            sp,
        );
    }

    /// Builds the unboxed `rir.scf.for` accumulation region for `Sum` / `Prod` reductions.
    ///
    /// # Arguments
    /// * `out_ty` - Scalar `!rir.vec_box` [`RirType`].
    /// * `elem_ty` - [`RirElemTy`] (`Int` or `Double`).
    /// * `lane_ty` - [`RirType`] (`I32` or `F64`).
    /// * `aop` - `Add` or `Mul`.
    /// * `input` - Input `!rir.vec_box` [`ValId`].
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated fast reduction [`RegionId`].
    #[allow(clippy::too_many_arguments)]
    fn build_fast_reduce_region(
        &mut self,
        out_ty: RirType,
        elem_ty: RirElemTy,
        lane_ty: RirType,
        aop: HlArithOp,
        input: ValId,
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let fast_bb = self.rir.alloc_block(Vec::new());
        let len_v = self.emit_fresh(
            fast_bb,
            RirType::Index,
            RirOp::VecLen { input },
            sp,
            val_types,
        );
        let one_v = self.emit_fresh(fast_bb, RirType::Index, RirOp::ConstIndex(1), sp, val_types);
        let init_op = reduce_identity_const_op(lane_ty, aop);
        let init_acc = self.emit_fresh(fast_bb, lane_ty, init_op, sp, val_types);
        let loop_reg =
            self.build_fast_reduce_loop_body(elem_ty, lane_ty, aop, input, sp, val_types);

        let final_acc = self.emit_fresh(
            fast_bb,
            lane_ty,
            RirOp::ScfFor {
                lower: one_v,
                upper: len_v,
                iter_args: vec![init_acc],
                body: loop_reg,
            },
            sp,
            val_types,
        );
        let box_v = self.emit_fresh(
            fast_bb,
            out_ty,
            RirOp::AllocVec {
                elem_ty,
                len: one_v,
                no_na: true,
            },
            sp,
            val_types,
        );
        self.emit_void(
            fast_bb,
            RirOp::VecStoreUnboxed {
                base: box_v,
                index: one_v,
                value: final_acc,
            },
            sp,
        );
        self.emit_void(
            fast_bb,
            RirOp::Yield {
                values: vec![box_v],
            },
            sp,
        );
        self.rir.alloc_region(vec![fast_bb])
    }

    /// Builds the inner `rir.scf.for` accumulation loop body for fast `Sum` / `Prod`.
    ///
    /// # Arguments
    /// * `elem_ty` - [`RirElemTy`].
    /// * `lane_ty` - Unboxed lane [`RirType`].
    /// * `aop` - `Add` or `Mul`.
    /// * `input` - Input `!rir.vec_box` [`ValId`].
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated loop body [`RegionId`].
    fn build_fast_reduce_loop_body(
        &mut self,
        elem_ty: RirElemTy,
        lane_ty: RirType,
        aop: HlArithOp,
        input: ValId,
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let iv = self.rir.fresh_val();
        let acc_p = self.rir.fresh_val();
        val_types.insert(iv, RirType::Index);
        val_types.insert(acc_p, lane_ty);
        let loop_bb = self.rir.alloc_block(vec![
            RirBlockParam {
                val: iv,
                ty: RirType::Index,
            },
            RirBlockParam {
                val: acc_p,
                ty: lane_ty,
            },
        ]);
        let elem_v = self.emit_fresh(
            loop_bb,
            lane_ty,
            RirOp::VecLoadUnboxed {
                base: input,
                index: iv,
            },
            sp,
            val_types,
        );
        let next_acc = self.emit_fresh(
            loop_bb,
            lane_ty,
            RirOp::UnboxedArith {
                op: aop,
                lhs: acc_p,
                rhs: elem_v,
                checked_i32: elem_ty == RirElemTy::Int,
            },
            sp,
            val_types,
        );
        self.emit_void(
            loop_bb,
            RirOp::Yield {
                values: vec![next_acc],
            },
            sp,
        );
        self.rir.alloc_region(vec![loop_bb])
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

/// Returns `true` iff `op` is a pure scalar arithmetic/math/load/yield op unboxable into `i32`/`f64`.
///
/// # Arguments
/// * `op` - Candidate [`HlOp`].
///
/// # Returns
/// `true` when supported inside a fast-versioned `rir.scf.for` loop body.
const fn is_unboxable_kernel_op(op: &HlOp) -> bool {
    if let HlOp::Arith { op: aop, .. } = op {
        matches!(
            aop,
            HlArithOp::Add
                | HlArithOp::Sub
                | HlArithOp::Mul
                | HlArithOp::Div
                | HlArithOp::Pow
                | HlArithOp::IntDiv
                | HlArithOp::Modulo
        )
    } else {
        matches!(
            op,
            HlOp::ConstScalar(HlScalar::Int(_) | HlScalar::Double(_))
                | HlOp::ElemAt { .. }
                | HlOp::Unary {
                    op: HlUnaryOp::Plus | HlUnaryOp::Neg,
                    ..
                }
                | HlOp::Math { .. }
                | HlOp::Yield { .. }
        )
    }
}

/// Returns the unboxed identity constant [`RirOp`] (`0` for `Add`, `1` for `Mul`) for `lane_ty`.
///
/// # Arguments
/// * `lane_ty` - [`RirType`] (`F64` or `I32`).
/// * `aop` - `Add` or `Mul`.
///
/// # Returns
/// `ConstF64` or `ConstI32` identity operation.
fn reduce_identity_const_op(lane_ty: RirType, aop: HlArithOp) -> RirOp {
    if lane_ty == RirType::F64 {
        RirOp::ConstF64(if aop == HlArithOp::Add {
            RDouble::ZERO
        } else {
            RDouble::ONE
        })
    } else {
        RirOp::ConstI32(if aop == HlArithOp::Add {
            RInteger::ZERO
        } else {
            RInteger::ONE
        })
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
const fn map_data_type(dt: RDataType) -> RirElemTy {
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
