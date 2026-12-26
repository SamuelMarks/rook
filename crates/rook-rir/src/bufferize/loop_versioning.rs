// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Speculative `rir.fast_guard` + fast/slow `rir.scf.if` loop versioning for `hlrir.elemental`
//! and `hlrir.reduce` (`rook-rir::bufferize::loop_versioning`).

use super::BufferizeCtx;
use crate::ir::{RirBlockParam, RirBoxMeta, RirElemTy, RirOp, RirType, ValId};
use rook_core::{BlockId, RDouble, RInteger, RegionId, Span};
use rook_hlrir::{HlArithOp, HlInst, HlOp, HlReduceKind, HlScalar, HlUnaryOp};
use rook_sema::CowState;
use std::collections::BTreeMap;

/// Bundled specification for building a fast-versioned `hlrir.elemental` unboxed loop region.
struct FastElementalSpec<'a> {
    /// Output [`RirBoxMeta`] descriptor.
    meta: RirBoxMeta,
    /// Unboxed lane [`RirType`] (`I32` or `F64`).
    lane_ty: RirType,
    /// Mapped input `!rir.vec_box` [`ValId`]s.
    inputs: &'a [ValId],
    /// Optional reusable input index for COW in-place buffer reuse.
    in_place_input: Option<usize>,
    /// Source elemental scalar [`RegionId`].
    hl_body: RegionId,
    /// Optional source [`Span`].
    sp: Option<Span>,
}

/// Bundled specification for building a fast-versioned `hlrir.reduce` (`Sum`/`Prod`) region.
struct FastReduceSpec {
    /// Scalar output `!rir.vec_box` [`RirType`].
    out_ty: RirType,
    /// Element storage type (`Int` or `Double`).
    elem_ty: RirElemTy,
    /// Unboxed lane [`RirType`] (`I32` or `F64`).
    lane_ty: RirType,
    /// Associative accumulation operator (`Add` or `Mul`).
    aop: HlArithOp,
    /// Input `!rir.vec_box` [`ValId`].
    input: ValId,
    /// Optional source [`Span`].
    sp: Option<Span>,
}

impl BufferizeCtx<'_> {
    /// Lowers `hlrir.elemental` into multi-versioned `rir.fast_guard` + fast/slow `rir.scf.if`
    /// when eligible, or `rir.slow_elemental` otherwise.
    ///
    /// # Arguments
    /// * `rbb` - Destination [`BlockId`].
    /// * `out` - `(out_val, out_rir_type)`.
    /// * `elem` - `(mapped_inputs, in_place_input, hl_body_region)`.
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    pub(super) fn lower_elemental(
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
                if Some(idx) != in_place_input {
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

            let spec = FastElementalSpec {
                meta,
                lane_ty,
                inputs,
                in_place_input,
                hl_body,
                sp,
            };
            let then_reg = self.build_fast_elemental_region(&spec, val_types);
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
    /// * `spec` - [`FastElementalSpec`] describing types, inputs, and body region.
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated fast-path [`RegionId`].
    fn build_fast_elemental_region(
        &mut self,
        spec: &FastElementalSpec<'_>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let mut fast_meta = spec.meta;
        fast_meta.cow = CowState::UniqueOwned;
        fast_meta.no_na = true;
        fast_meta.is_object = false;
        let fast_box_ty = RirType::VecBox(fast_meta);

        let fast_bb = self.rir.alloc_block(Vec::new());
        let len_v = self.emit_fresh(
            fast_bb,
            RirType::Index,
            RirOp::BroadcastLen {
                inputs: spec.inputs.to_vec(),
            },
            spec.sp,
            val_types,
        );
        let init_buf = match spec
            .in_place_input
            .and_then(|k| spec.inputs.get(k).copied())
        {
            Some(reuse_in) => self.emit_fresh(
                fast_bb,
                fast_box_ty,
                RirOp::EnsureUnique { input: reuse_in },
                spec.sp,
                val_types,
            ),
            None => self.emit_fresh(
                fast_bb,
                fast_box_ty,
                RirOp::AllocVec {
                    elem_ty: spec.meta.elem_ty,
                    len: len_v,
                    no_na: true,
                },
                spec.sp,
                val_types,
            ),
        };

        let one_v = self.emit_fresh(
            fast_bb,
            RirType::Index,
            RirOp::ConstIndex(1),
            spec.sp,
            val_types,
        );
        let loop_reg = self.build_unboxed_elemental_loop_body(
            (
                fast_box_ty,
                spec.lane_ty,
                spec.meta.elem_ty == RirElemTy::Int,
            ),
            spec.hl_body,
            spec.sp,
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
            spec.sp,
            val_types,
        );
        self.emit_void(
            fast_bb,
            RirOp::SetNoNa {
                target: filled_buf,
                no_na: true,
            },
            spec.sp,
        );
        self.emit_void(
            fast_bb,
            RirOp::Yield {
                values: vec![filled_buf],
            },
            spec.sp,
        );
        self.rir.alloc_region(vec![fast_bb])
    }

    /// Translates the scalar kernel instructions of `hl_body` into an unboxed `rir.scf.for` body region.
    ///
    /// # Arguments
    /// * `lane_spec` - `(fast_box_ty, lane_ty, checked_i32)` `!rir.vec_box`, unboxed lane type, and overflow flag.
    /// * `hl_body` - Source elemental [`RegionId`].
    /// * `sp` - Optional [`Span`].
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated loop body [`RegionId`].
    fn build_unboxed_elemental_loop_body(
        &mut self,
        lane_spec: (RirType, RirType, bool),
        hl_body: RegionId,
        sp: Option<Span>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let (fast_box_ty, lane_ty, checked_i32) = lane_spec;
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
        let _ = self
            .hl
            .block_params(src_bb)
            .first()
            .map(|src_idx| lane_map.insert(src_idx.val, iv));

        for kinst in self.hl.collect_block_insts(src_bb) {
            self.emit_unboxed_kernel_inst(
                loop_bb,
                (iv, cur_buf, lane_ty, checked_i32),
                (&kinst, sp),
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
    /// * `kinst_sp` - `(kinst, sp)` source kernel [`HlInst`] and optional [`Span`].
    /// * `lane_map` - Kernel `ValId -> unboxed ValId` map.
    /// * `val_types` - Active `ValId -> RirType` map.
    fn emit_unboxed_kernel_inst(
        &mut self,
        loop_bb: BlockId,
        loop_meta: (ValId, ValId, RirType, bool),
        kinst_sp: (&HlInst, Option<Span>),
        lane_map: &mut BTreeMap<ValId, ValId>,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) {
        let (iv, cur_buf, lane_ty, checked_i32) = loop_meta;
        let (kinst, sp) = kinst_sp;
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
        } else {
            let y0 = kinst
                .op
                .direct_operands()
                .first()
                .copied()
                .unwrap_or(ValId::MIN);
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
    pub(super) fn lower_reduce(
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
            let spec = FastReduceSpec {
                out_ty,
                elem_ty: out_meta.elem_ty,
                lane_ty,
                aop,
                input,
                sp,
            };
            let then_reg = self.build_fast_reduce_region(&spec, val_types);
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
    /// * `spec` - [`FastReduceSpec`] describing element, lane, operator, and input buffer.
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated fast reduction [`RegionId`].
    fn build_fast_reduce_region(
        &mut self,
        spec: &FastReduceSpec,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let fast_bb = self.rir.alloc_block(Vec::new());
        let len_v = self.emit_fresh(
            fast_bb,
            RirType::Index,
            RirOp::VecLen { input: spec.input },
            spec.sp,
            val_types,
        );
        let one_v = self.emit_fresh(
            fast_bb,
            RirType::Index,
            RirOp::ConstIndex(1),
            spec.sp,
            val_types,
        );
        let init_op = reduce_identity_const_op(spec.lane_ty, spec.aop);
        let init_acc = self.emit_fresh(fast_bb, spec.lane_ty, init_op, spec.sp, val_types);
        let loop_reg = self.build_fast_reduce_loop_body(spec, val_types);

        let final_acc = self.emit_fresh(
            fast_bb,
            spec.lane_ty,
            RirOp::ScfFor {
                lower: one_v,
                upper: len_v,
                iter_args: vec![init_acc],
                body: loop_reg,
            },
            spec.sp,
            val_types,
        );
        let box_v = self.emit_fresh(
            fast_bb,
            spec.out_ty,
            RirOp::AllocVec {
                elem_ty: spec.elem_ty,
                len: one_v,
                no_na: true,
            },
            spec.sp,
            val_types,
        );
        self.emit_void(
            fast_bb,
            RirOp::VecStoreUnboxed {
                base: box_v,
                index: one_v,
                value: final_acc,
            },
            spec.sp,
        );
        self.emit_void(
            fast_bb,
            RirOp::Yield {
                values: vec![box_v],
            },
            spec.sp,
        );
        self.rir.alloc_region(vec![fast_bb])
    }

    /// Builds the inner `rir.scf.for` accumulation loop body for fast `Sum` / `Prod`.
    ///
    /// # Arguments
    /// * `spec` - [`FastReduceSpec`] describing element, lane, operator, and input buffer.
    /// * `val_types` - Active `ValId -> RirType` map.
    ///
    /// # Returns
    /// Allocated loop body [`RegionId`].
    fn build_fast_reduce_loop_body(
        &mut self,
        spec: &FastReduceSpec,
        val_types: &mut BTreeMap<ValId, RirType>,
    ) -> RegionId {
        let iv = self.rir.fresh_val();
        let acc_p = self.rir.fresh_val();
        val_types.insert(iv, RirType::Index);
        val_types.insert(acc_p, spec.lane_ty);
        let loop_bb = self.rir.alloc_block(vec![
            RirBlockParam {
                val: iv,
                ty: RirType::Index,
            },
            RirBlockParam {
                val: acc_p,
                ty: spec.lane_ty,
            },
        ]);
        let elem_v = self.emit_fresh(
            loop_bb,
            spec.lane_ty,
            RirOp::VecLoadUnboxed {
                base: spec.input,
                index: iv,
            },
            spec.sp,
            val_types,
        );
        let next_acc = self.emit_fresh(
            loop_bb,
            spec.lane_ty,
            RirOp::UnboxedArith {
                op: spec.aop,
                lhs: acc_p,
                rhs: elem_v,
                checked_i32: spec.elem_ty == RirElemTy::Int,
            },
            spec.sp,
            val_types,
        );
        self.emit_void(
            loop_bb,
            RirOp::Yield {
                values: vec![next_acc],
            },
            spec.sp,
        );
        self.rir.alloc_region(vec![loop_bb])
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
