// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unboxed `!rir.f64` / `!rir.i32` scalar accumulator lowering for `hlrir.scf.for`
//! (`rook-rir::bufferize::scalar_lanes`).

use super::{BufferizeCtx, lower_hl_type};
use crate::ir::{RirBlockParam, RirElemTy, RirOp, RirType, ValId};
use rook_core::{BlockId, RDouble, RInteger, RegionId, Span};
use rook_hlrir::{HlArithOp, HlBlockParam, HlInst, HlOp, HlScalar, HlType};
use rook_sema::{NaState, ObjectState, RDataType, ShapeState};
use std::collections::{BTreeMap, BTreeSet};

/// Bundled request for materializing an unboxed `!rir.f64` or `!rir.i32` scalar operand.
struct ScalarLaneRequest<'a> {
    /// Destination loop body [`BlockId`].
    rbb: BlockId,
    /// `HLRIR` operand [`ValId`].
    op_v: ValId,
    /// Target unboxed [`RirType`] (`F64` or `I32`).
    target_lane: RirType,
    /// Loop-local numeric constants table.
    const_scalars: &'a BTreeMap<ValId, LoopNumConst>,
    /// Optional source [`Span`].
    sp: Option<Span>,
}

/// Bundled specification for preparing unboxed `ScfFor` preheader loads and body parameters.
struct UnboxedForHeaderSpec<'a> {
    /// Preheader [`BlockId`].
    rbb: BlockId,
    /// Preheader `1` index [`ValId`].
    one_v: ValId,
    /// Source `HLRIR` `iter_args`.
    iter_args: &'a [ValId],
    /// Source body block parameters.
    hl_params: &'a [HlBlockParam],
    /// Promoted `iter_arg` indices -> `(RirElemTy, RirType)`.
    candidates: &'a BTreeMap<usize, (RirElemTy, RirType)>,
    /// Optional source [`Span`].
    sp: Option<Span>,
}

/// Bundled specification for emitting an unboxed `RirOp::ScfFor` and reboxing promoted outputs.
struct UnboxedForEmitSpec<'a> {
    /// Destination [`BlockId`].
    rbb: BlockId,
    /// Source `ScfFor` [`HlInst`].
    hinst: &'a HlInst,
    /// `(lower, upper, one_v)` index [`ValId`]s.
    bounds: (ValId, ValId, ValId),
    /// Lowered initial `iter_args`.
    rir_iter_args: Vec<ValId>,
    /// Lowered body [`RegionId`].
    rir_body_reg: RegionId,
    /// Promoted `iter_arg` indices -> `(RirElemTy, RirType)`.
    candidates: &'a BTreeMap<usize, (RirElemTy, RirType)>,
}

impl BufferizeCtx<'_> {
    /// Lowers single-block `hlrir.scf.for` loops carrying promoted `GuaranteedNoNa` scalar
    /// `Double`/`Int` accumulators directly to unboxed `!rir.f64` / `!rir.i32` `iter_args`.
    ///
    /// # Arguments
    /// * `rbb` - Destination preheader [`BlockId`].
    /// * `hinst` - Source `ScfFor` [`HlInst`].
    /// * `for_parts` - `(lower, upper, iter_args, body_region)`.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    ///
    /// # Returns
    /// `true` when at least one scalar `iter_arg` was lowered to `!rir.f64` / `!rir.i32`, else `false`.
    pub(super) fn try_lower_unboxed_scf_for(
        &mut self,
        rbb: BlockId,
        hinst: &HlInst,
        for_parts: (ValId, ValId, &[ValId], RegionId),
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) -> bool {
        let (lower, upper, iter_args, body) = for_parts;
        let &[hl_body_bb] = self.hl.region_blocks(body) else {
            return false;
        };
        let hl_params = self.hl.block_params(hl_body_bb).to_vec();
        let hl_insts = self.hl.collect_block_insts(hl_body_bb);

        let mut candidates: BTreeMap<usize, (RirElemTy, RirType)> = BTreeMap::new();
        for (idx, (&raw_init, (_, hty))) in iter_args.iter().zip(&hinst.results).enumerate() {
            if let Some((elem_ty, lane_ty)) = unboxable_scalar_accum_types(hty)
                && val_types
                    .get(&Self::map_v(raw_init, val_map))
                    .and_then(RirType::as_vec_box)
                    .is_some_and(|m| m.elem_ty == elem_ty)
            {
                candidates.insert(idx, (elem_ty, lane_ty));
            }
        }
        let Some(lane_vals) =
            analyze_unboxed_for_body(&hl_insts, &hl_params, &candidates, val_types, val_map)
        else {
            return false;
        };

        let sp = hinst.span;
        let one_v = self.emit_fresh(rbb, RirType::Index, RirOp::ConstIndex(1), sp, val_types);
        let (rir_iter_args, rir_body_params) = self.prepare_unboxed_for_header(
            &UnboxedForHeaderSpec {
                rbb,
                one_v,
                iter_args,
                hl_params: &hl_params,
                candidates: &candidates,
                sp,
            },
            val_types,
            val_map,
        );
        let rir_body_reg = self.build_unboxed_for_body_region(
            rir_body_params,
            &hl_insts,
            &lane_vals,
            val_types,
            val_map,
        );
        self.emit_unboxed_for_and_rebox(
            UnboxedForEmitSpec {
                rbb,
                hinst,
                bounds: (lower, upper, one_v),
                rir_iter_args,
                rir_body_reg,
                candidates: &candidates,
            },
            val_types,
            val_map,
        );
        true
    }

    /// Prepares preheader initial lane loads and body block parameters for an unboxed `ScfFor`.
    ///
    /// # Arguments
    /// * `spec` - [`UnboxedForHeaderSpec`] carrying preheader block, `iter_args`, params, and candidates.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    ///
    /// # Returns
    /// `(rir_iter_args, rir_body_params)`.
    fn prepare_unboxed_for_header(
        &mut self,
        spec: &UnboxedForHeaderSpec<'_>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &BTreeMap<ValId, ValId>,
    ) -> (Vec<ValId>, Vec<RirBlockParam>) {
        let mut rir_iter_args = Vec::with_capacity(spec.iter_args.len());
        let mut rir_body_params = Vec::with_capacity(spec.hl_params.len());
        for iv_p in spec.hl_params.iter().take(1) {
            val_types.insert(iv_p.val, RirType::Index);
            rir_body_params.push(RirBlockParam {
                val: iv_p.val,
                ty: RirType::Index,
            });
        }

        for (idx, &raw_init) in spec.iter_args.iter().enumerate() {
            let m_init = Self::map_v(raw_init, val_map);
            let p_info = spec.hl_params.get(idx.saturating_add(1));
            let p_val = p_info.map_or(ValId::MIN, |p| p.val);
            if let Some(&(_, lane_ty)) = spec.candidates.get(&idx) {
                let init_lane = self.emit_fresh(
                    spec.rbb,
                    lane_ty,
                    RirOp::VecLoadUnboxed {
                        base: m_init,
                        index: spec.one_v,
                    },
                    spec.sp,
                    val_types,
                );
                rir_iter_args.push(init_lane);
                val_types.insert(p_val, lane_ty);
                rir_body_params.push(RirBlockParam {
                    val: p_val,
                    ty: lane_ty,
                });
            } else {
                let p_ty = p_info.map_or(RirType::Sexp, |p| lower_hl_type(&p.ty));
                rir_iter_args.push(m_init);
                val_types.insert(p_val, p_ty);
                rir_body_params.push(RirBlockParam {
                    val: p_val,
                    ty: p_ty,
                });
            }
        }
        (rir_iter_args, rir_body_params)
    }

    /// Emits the body [`RegionId`] of an unboxed `ScfFor` loop.
    ///
    /// # Arguments
    /// * `rir_body_params` - Lowered body block parameters.
    /// * `hl_insts` - Source loop body [`HlInst`]s.
    /// * `lane_vals` - Promoted unboxed value map.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    ///
    /// # Returns
    /// Allocated loop body [`RegionId`].
    fn build_unboxed_for_body_region(
        &mut self,
        rir_body_params: Vec<RirBlockParam>,
        hl_insts: &[HlInst],
        lane_vals: &BTreeMap<ValId, RirType>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &mut BTreeMap<ValId, ValId>,
    ) -> RegionId {
        let rir_body_bb = self.rir.alloc_block(rir_body_params);
        let boxed_uses = collect_boxed_operand_uses(hl_insts, lane_vals);
        let mut const_scalars: BTreeMap<ValId, LoopNumConst> = BTreeMap::new();

        for binst in hl_insts {
            let b_out = binst.results.first().map_or(ValId::MIN, |(v, _)| *v);
            if let Some(lnc) = LoopNumConst::from_hl_op(&binst.op) {
                const_scalars.insert(b_out, lnc);
                if boxed_uses.contains(&b_out) {
                    self.lower_inst(rir_body_bb, binst, &BTreeMap::new(), val_types, val_map);
                }
            } else if let HlOp::Arith { op: aop, lhs, rhs } = binst.op
                && let Some(&out_lane) = lane_vals.get(&b_out)
            {
                let lhs_u = self.materialize_scalar_lane(
                    &ScalarLaneRequest {
                        rbb: rir_body_bb,
                        op_v: lhs,
                        target_lane: out_lane,
                        const_scalars: &const_scalars,
                        sp: binst.span,
                    },
                    val_types,
                    val_map,
                );
                let rhs_u = self.materialize_scalar_lane(
                    &ScalarLaneRequest {
                        rbb: rir_body_bb,
                        op_v: rhs,
                        target_lane: out_lane,
                        const_scalars: &const_scalars,
                        sp: binst.span,
                    },
                    val_types,
                    val_map,
                );
                val_types.insert(b_out, out_lane);
                self.emit_res(
                    rir_body_bb,
                    b_out,
                    out_lane,
                    RirOp::UnboxedArith {
                        op: aop,
                        lhs: lhs_u,
                        rhs: rhs_u,
                        checked_i32: out_lane == RirType::I32,
                    },
                    binst.span,
                );
            } else {
                self.lower_inst(rir_body_bb, binst, &BTreeMap::new(), val_types, val_map);
            }
        }
        self.rir.alloc_region(vec![rir_body_bb])
    }

    /// Emits the `RirOp::ScfFor` instruction and reboxes any unboxed scalar accumulator results.
    ///
    /// # Arguments
    /// * `spec` - [`UnboxedForEmitSpec`] carrying block, source `ScfFor`, bounds, `iter_args`, and body region.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    fn emit_unboxed_for_and_rebox(
        &mut self,
        spec: UnboxedForEmitSpec<'_>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &BTreeMap<ValId, ValId>,
    ) {
        let UnboxedForEmitSpec {
            rbb,
            hinst,
            bounds: (lower, upper, one_v),
            rir_iter_args,
            rir_body_reg,
            candidates,
        } = spec;
        let sp = hinst.span;
        let mut for_results = Vec::with_capacity(hinst.results.len());
        let mut post_boxes = Vec::new();
        for (idx, (orig_rv, orig_hty)) in hinst.results.iter().enumerate() {
            let orig_rty = lower_hl_type(orig_hty);
            if let Some(&(elem_ty, lane_ty)) = candidates.get(&idx) {
                let lane_rv = self.rir.fresh_val();
                val_types.insert(lane_rv, lane_ty);
                for_results.push((lane_rv, lane_ty));
                post_boxes.push((*orig_rv, orig_rty, elem_ty, lane_rv));
            } else {
                val_types.insert(*orig_rv, orig_rty);
                for_results.push((*orig_rv, orig_rty));
            }
        }

        let for_iid = self.rir.alloc_inst(
            for_results,
            RirOp::ScfFor {
                lower: Self::map_v(lower, val_map),
                upper: Self::map_v(upper, val_map),
                iter_args: rir_iter_args,
                body: rir_body_reg,
            },
            sp,
        );
        self.rir.push_inst_to_block(rbb, for_iid);

        for (orig_rv, orig_rty, elem_ty, lane_rv) in post_boxes {
            val_types.insert(orig_rv, orig_rty);
            self.emit_res(
                rbb,
                orig_rv,
                orig_rty,
                RirOp::AllocVec {
                    elem_ty,
                    len: one_v,
                    no_na: true,
                },
                sp,
            );
            self.emit_void(
                rbb,
                RirOp::VecStoreUnboxed {
                    base: orig_rv,
                    index: one_v,
                    value: lane_rv,
                },
                sp,
            );
        }
    }

    /// Materializes an unboxed `!rir.f64` or `!rir.i32` SSA operand inside an unboxed `ScfFor` body.
    ///
    /// # Arguments
    /// * `req` - [`ScalarLaneRequest`] describing block, operand, target lane, and constants.
    /// * `val_types` - Active `ValId -> RirType` map.
    /// * `val_map` - `ValId` remapping table.
    ///
    /// # Returns
    /// Unboxed [`ValId`] of type `req.target_lane`.
    fn materialize_scalar_lane(
        &mut self,
        req: &ScalarLaneRequest<'_>,
        val_types: &mut BTreeMap<ValId, RirType>,
        val_map: &BTreeMap<ValId, ValId>,
    ) -> ValId {
        if let Some(&sc) = req.const_scalars.get(&req.op_v) {
            let cop = match (sc, req.target_lane == RirType::F64) {
                (LoopNumConst::Double(d), _) => RirOp::ConstF64(d),
                (LoopNumConst::Int(i), true) => RirOp::ConstF64(i.to_r_double()),
                (LoopNumConst::Int(i), false) => RirOp::ConstI32(i),
            };
            return self.emit_fresh(req.rbb, req.target_lane, cop, req.sp, val_types);
        }
        let mapped = Self::map_v(req.op_v, val_map);
        if val_types.get(&mapped) == Some(&req.target_lane) {
            return mapped;
        }
        let one_v = self.emit_fresh(
            req.rbb,
            RirType::Index,
            RirOp::ConstIndex(1),
            req.sp,
            val_types,
        );
        self.emit_fresh(
            req.rbb,
            req.target_lane,
            RirOp::VecLoadUnboxed {
                base: mapped,
                index: one_v,
            },
            req.sp,
            val_types,
        )
    }
}

/// Numeric constant literal (`Double` or `Int`) encountered inside an unboxed `ScfFor` body.
#[derive(Debug, Clone, Copy)]
enum LoopNumConst {
    /// `f64` scalar literal.
    Double(
        /// Double payload.
        RDouble,
    ),
    /// `i32` scalar literal.
    Int(
        /// Integer payload.
        RInteger,
    ),
}

impl LoopNumConst {
    /// Extracts a [`LoopNumConst`] when `op` is a `Double` or `Int` [`HlOp::ConstScalar`].
    ///
    /// # Arguments
    /// * `op` - Candidate [`HlOp`].
    ///
    /// # Returns
    /// `Some(LoopNumConst)` for `Double` or `Int` scalar constants, else `None`.
    const fn from_hl_op(op: &HlOp) -> Option<Self> {
        match op {
            HlOp::ConstScalar(HlScalar::Double(d)) => Some(Self::Double(*d)),
            HlOp::ConstScalar(HlScalar::Int(i)) => Some(Self::Int(*i)),
            HlOp::ConstScalar(_)
            | HlOp::ConstVec { .. }
            | HlOp::CompactSeq { .. }
            | HlOp::ElemAt { .. }
            | HlOp::Unary { .. }
            | HlOp::Arith { .. }
            | HlOp::Math { .. }
            | HlOp::Elemental { .. }
            | HlOp::Reduce { .. }
            | HlOp::MatMul { .. }
            | HlOp::Transpose { .. }
            | HlOp::Subset { .. }
            | HlOp::Subassign { .. }
            | HlOp::EnvAlloc
            | HlOp::EnvLoad { .. }
            | HlOp::EnvStore { .. }
            | HlOp::PromiseCreate { .. }
            | HlOp::PromiseForce { .. }
            | HlOp::ClosureCreate { .. }
            | HlOp::Call { .. }
            | HlOp::DispatchS3 { .. }
            | HlOp::ScfIf { .. }
            | HlOp::ScfFor { .. }
            | HlOp::ScfWhile { .. }
            | HlOp::Return { .. }
            | HlOp::Yield { .. }
            | HlOp::Condition { .. }
            | HlOp::Br { .. }
            | HlOp::CondBr { .. } => None,
        }
    }
}

/// Checks if `hty` is an unclassed `GuaranteedNoNa` `Double` or `Int` scalar tensor.
///
/// # Arguments
/// * `hty` - Candidate [`HlType`].
///
/// # Returns
/// `Some((RirElemTy, RirType))` (`(Double, F64)` or `(Int, I32)`) when unboxable.
fn unboxable_scalar_accum_types(hty: &HlType) -> Option<(RirElemTy, RirType)> {
    hty.as_tensor().and_then(|lat| {
        if !matches!(lat.shape, ShapeState::Scalar)
            || lat.object != ObjectState::GuaranteedUnclassed
            || lat.na != NaState::GuaranteedNoNa
        {
            return None;
        }
        match lat.data_type {
            RDataType::Double => Some((RirElemTy::Double, RirType::F64)),
            RDataType::Int => Some((RirElemTy::Int, RirType::I32)),
            RDataType::Bottom
            | RDataType::Null
            | RDataType::Logical
            | RDataType::Complex
            | RDataType::Character
            | RDataType::Raw
            | RDataType::List
            | RDataType::Closure
            | RDataType::AnySexp => None,
        }
    })
}

/// Verifies that every `candidates` scalar accumulator in `hl_insts` stays unboxed across the loop body.
///
/// # Arguments
/// * `hl_insts` - Loop body instructions.
/// * `hl_params` - Loop body entry block parameters.
/// * `candidates` - Candidate `iter_arg` indices -> `(RirElemTy, RirType)`.
/// * `val_types` - Outer `ValId -> RirType` map.
/// * `val_map` - Outer `ValId` remapping table.
///
/// # Returns
/// `Some(lane_vals)` mapping unboxed `ValId`s in the body to `F64` / `I32`, or `None` when ineligible.
fn analyze_unboxed_for_body(
    hl_insts: &[HlInst],
    hl_params: &[HlBlockParam],
    candidates: &BTreeMap<usize, (RirElemTy, RirType)>,
    val_types: &BTreeMap<ValId, RirType>,
    val_map: &BTreeMap<ValId, ValId>,
) -> Option<BTreeMap<ValId, RirType>> {
    if candidates.is_empty() {
        return None;
    }
    let mut lane_vals: BTreeMap<ValId, RirType> = BTreeMap::new();
    for (&idx, &(_, lane_ty)) in candidates {
        let p_val = hl_params
            .get(idx.saturating_add(1))
            .map_or(ValId::MIN, |p| p.val);
        lane_vals.insert(p_val, lane_ty);
    }
    let mut local_consts: BTreeSet<ValId> = BTreeSet::new();

    for binst in hl_insts {
        let out_v = binst.results.first().map_or(ValId::MIN, |(v, _)| *v);
        if matches!(
            binst.op,
            HlOp::ConstScalar(HlScalar::Double(_) | HlScalar::Int(_))
        ) {
            local_consts.insert(out_v);
        } else if let HlOp::Arith { op: aop, lhs, rhs } = binst.op
            && (lane_vals.contains_key(&lhs) || lane_vals.contains_key(&rhs))
        {
            if !matches!(
                aop,
                HlArithOp::Add | HlArithOp::Sub | HlArithOp::Mul | HlArithOp::Div
            ) {
                return None;
            }
            let (_, out_lane) =
                binst
                    .results
                    .first()
                    .and_then(|(_, hty)| match hty.as_tensor() {
                        Some(lat)
                            if matches!(lat.shape, ShapeState::Scalar)
                                && lat.data_type == RDataType::Double =>
                        {
                            Some((RirElemTy::Double, RirType::F64))
                        }
                        Some(lat)
                            if matches!(lat.shape, ShapeState::Scalar)
                                && lat.data_type == RDataType::Int =>
                        {
                            Some((RirElemTy::Int, RirType::I32))
                        }
                        _ => None,
                    })?;
            if !can_supply_scalar_lane(lhs, out_lane, &lane_vals, &local_consts, val_types, val_map)
                || !can_supply_scalar_lane(
                    rhs,
                    out_lane,
                    &lane_vals,
                    &local_consts,
                    val_types,
                    val_map,
                )
            {
                return None;
            }
            lane_vals.insert(out_v, out_lane);
        } else if let HlOp::Yield { ref values } = binst.op {
            for (idx, yv) in values.iter().enumerate() {
                if let Some(&(_, req_lane)) = candidates.get(&idx) {
                    if lane_vals.get(yv) != Some(&req_lane) {
                        return None;
                    }
                } else if lane_vals.contains_key(yv) {
                    return None;
                }
            }
        } else if binst
            .op
            .direct_operands()
            .iter()
            .any(|v| lane_vals.contains_key(v))
        {
            return None;
        }
    }
    Some(lane_vals)
}

/// Checks whether `v` can be materialized as an unboxed `target_lane` (`F64` or `I32`) scalar.
///
/// # Arguments
/// * `v` - Candidate [`ValId`].
/// * `target_lane` - Required [`RirType`] (`F64` or `I32`).
/// * `lane_vals` - In-body unboxed `ValId -> RirType` map.
/// * `local_consts` - In-body numeric scalar constants.
/// * `val_types` - Outer `ValId -> RirType` map.
/// * `val_map` - Outer `ValId` remapping table.
///
/// # Returns
/// `true` if `v` supplies `target_lane` without boxing.
fn can_supply_scalar_lane(
    v: ValId,
    target_lane: RirType,
    lane_vals: &BTreeMap<ValId, RirType>,
    local_consts: &BTreeSet<ValId>,
    val_types: &BTreeMap<ValId, RirType>,
    val_map: &BTreeMap<ValId, ValId>,
) -> bool {
    if lane_vals.get(&v) == Some(&target_lane) || local_consts.contains(&v) {
        return true;
    }
    let mapped = val_map.get(&v).copied().unwrap_or(v);
    val_types
        .get(&mapped)
        .and_then(RirType::as_vec_box)
        .is_some_and(|m| {
            (target_lane == RirType::F64 && m.elem_ty == RirElemTy::Double)
                || (target_lane == RirType::I32 && m.elem_ty == RirElemTy::Int)
        })
}

/// Collects operand [`ValId`]s referenced by non-unboxed instructions inside `hl_insts`.
///
/// # Arguments
/// * `hl_insts` - Loop body instructions.
/// * `lane_vals` - Instructions lowered via `UnboxedArith`.
///
/// # Returns
/// Set of [`ValId`]s requiring boxed representations.
fn collect_boxed_operand_uses(
    hl_insts: &[HlInst],
    lane_vals: &BTreeMap<ValId, RirType>,
) -> BTreeSet<ValId> {
    let mut out = BTreeSet::new();
    for binst in hl_insts {
        let b_out = binst.results.first().map_or(ValId::MIN, |(v, _)| *v);
        if !lane_vals.contains_key(&b_out) {
            for op_v in binst.op.direct_operands() {
                out.insert(op_v);
            }
        }
    }
    out
}
