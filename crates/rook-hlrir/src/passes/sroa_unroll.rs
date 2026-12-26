// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Constant small-trip (`<= 4`) `hlrir.scf.for` loop unrolling and non-escaping small-vector
//! (`k <= 8`) Scalar Replacement of Aggregates (`SROA`) (`rook-hlrir::passes::sroa_unroll`).

use super::const_shape_fold::fold_in_module;
use super::{first_result_val, map_val, substitute_operands};
use crate::ir::{HlBlockParam, HlInst, HlModule, HlOp, HlScalar, HlType, ValId};
use crate::verify::verify_hlrir;
use rook_core::{BlockId, InstId, RInteger, RegionId, Unverified, Verified};
use rook_error::RookResult;
use rook_sema::{NaState, RDataType};
use std::collections::BTreeMap;

/// Maximum constant trip count eligible for `hlrir.scf.for` loop unrolling (`<= 4`).
const MAX_SMALL_FOR_UNROLL_TRIPS: u64 = 4;

/// Maximum `hlrir.const_vec` element count eligible for scalar replacement (`k <= 8`).
const MAX_SROA_VEC_LEN: usize = 8;

/// Unrolls constant small-bound (`<= 4`) pure `hlrir.scf.for` loops and replaces non-escaping
/// small `hlrir.const_vec` (`k <= 8`) + constant-index `Subset`/`ElemAt`/`Subassign` chains with
/// scalar SSA values (`SROA`).
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Scalarized and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass [`crate::verify::HlVerifier`] errors.
pub fn scalarize_small_vectors(verified: Verified<HlModule>) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    scalarize_small_vectors_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs small-loop unrolling and non-escaping small-vector `SROA` in-place across `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
pub fn scalarize_small_vectors_in_module(module: &mut HlModule) {
    for _ in 0..2 {
        unroll_small_const_for_in_module(module);
        fold_in_module(module);
    }
    sroa_small_const_vecs_in_module(module);
    fold_in_module(module);
}

/// Unrolls eligible constant small-trip (`1..=4`) `hlrir.scf.for` loops across all functions in `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
fn unroll_small_const_for_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let mut consts = BTreeMap::new();
        let mut subst = BTreeMap::new();
        unroll_small_for_in_region(module, root_reg, &mut consts, &mut subst);
    }
}

/// Recursively unrolls constant small-bound pure `hlrir.scf.for` operations within `reg_id`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `consts` - Known finite `i32` scalar constants (`ValId -> i32`).
/// * `subst` - Function-wide SSA value substitution map.
fn unroll_small_for_in_region(
    module: &mut HlModule,
    reg_id: RegionId,
    consts: &mut BTreeMap<ValId, i32>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        let orig = module.collect_block_insts(bb_id);
        let mut rewritten = Vec::with_capacity(orig.len());
        for mut inst in orig {
            substitute_operands(&mut inst.op, subst);
            if let HlOp::ConstScalar(HlScalar::Int(ri)) = inst.op
                && let Some(v32) = ri.to_finite_i32()
            {
                consts.insert(first_result_val(&inst), v32);
            }
            if let HlOp::ScfFor {
                lower,
                upper,
                ref iter_args,
                body,
            } = inst.op
                && let (Some(&lo), Some(&hi)) = (consts.get(&lower), consts.get(&upper))
                && lo <= hi
                && i64::from(hi).abs_diff(i64::from(lo)).saturating_add(1)
                    <= MAX_SMALL_FOR_UNROLL_TRIPS
                && is_pure_unrollable_for_region(module, body)
            {
                let ia_copy = iter_args.clone();
                let unrolled = expand_unrolled_scf_for(
                    module,
                    &inst,
                    (lo, hi),
                    (&ia_copy, body),
                    consts,
                    subst,
                );
                rewritten.extend(unrolled);
                continue;
            }
            for child in inst.op.child_regions() {
                unroll_small_for_in_region(module, child, consts, subst);
            }
            let iid = inst.id;
            let updated_op = inst.op;
            module.update_inst(iid, |slot| slot.op = updated_op);
            rewritten.push(iid);
        }
        module.set_block_insts(bb_id, rewritten);
    }
}

/// Checks whether a `ScfFor` `body` is a single-block pure scalar/small-vector region (possibly containing nested pure `ScfFor`s).
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `reg_id` - Candidate `ScfFor` body [`RegionId`].
///
/// # Returns
/// `true` when safe to duplicate across unrolled iterations.
fn is_pure_unrollable_for_region(module: &HlModule, reg_id: RegionId) -> bool {
    let [only_bb] = module.region_blocks(reg_id) else {
        return false;
    };
    for inst in module.collect_block_insts(*only_bb) {
        if matches!(inst.op, HlOp::Yield { .. }) {
            continue;
        }
        if let HlOp::ScfFor { body: child_b, .. } = inst.op {
            if !is_pure_unrollable_for_region(module, child_b) {
                return false;
            }
        } else if !matches!(
            inst.op,
            HlOp::Subset { .. }
                | HlOp::Subassign {
                    in_place: false,
                    ..
                }
        ) && !inst.op.is_pure_value_op()
        {
            return false;
        }
    }
    true
}

/// Expands `lo..=hi` trips of a validated single-block `ScfFor` into straight-line instructions,
/// binding `for_inst.results` to the final iteration's yielded SSA values in `subst`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `for_inst` - Original `ScfFor` [`HlInst`].
/// * `bounds` - Inclusive `(lo, hi)` `i32` bounds (`lo <= hi`).
/// * `iter_body` - `(iter_args, body)` initial `iter_args` [`ValId`]s and loop body [`RegionId`].
/// * `consts` - Known finite `i32` constants.
/// * `subst` - Function-wide SSA substitution map.
///
/// # Returns
/// Emitted [`InstId`] sequence replacing `for_inst`.
fn expand_unrolled_scf_for(
    module: &mut HlModule,
    for_inst: &HlInst,
    bounds: (i32, i32),
    iter_body: (&[ValId], RegionId),
    consts: &mut BTreeMap<ValId, i32>,
    subst: &mut BTreeMap<ValId, ValId>,
) -> Vec<InstId> {
    let (lo, hi) = bounds;
    let (iter_args, body) = iter_body;
    let body_bb = module
        .region_blocks(body)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);
    let body_params = module.block_params(body_bb).to_vec();
    let body_insts = module.collect_block_insts(body_bb);

    let mut emitted = Vec::new();
    let mut cur_iters: Vec<ValId> = iter_args.to_vec();
    for k in lo..=hi {
        let iv_val = module.fresh_val();
        let ri = RInteger::from_finite_i32(k).unwrap_or(RInteger::ZERO);
        let iv_ty = HlType::scalar_tensor(RDataType::Int, NaState::GuaranteedNoNa);
        let iv_iid = module.alloc_inst(
            vec![(iv_val, iv_ty)],
            HlOp::ConstScalar(HlScalar::Int(ri)),
            for_inst.span,
        );
        emitted.push(iv_iid);
        consts.insert(iv_val, k);

        let mut local_map = subst.clone();
        let _ = body_params
            .first()
            .map(|iv_p| local_map.insert(iv_p.val, iv_val));
        for (p, &iter_v) in body_params.iter().skip(1).zip(cur_iters.iter()) {
            local_map.insert(p.val, iter_v);
        }

        for binst in &body_insts {
            if let HlOp::Yield { values } = &binst.op {
                cur_iters = values
                    .iter()
                    .map(|&yv| {
                        let mut mv = yv;
                        map_val(&mut mv, &local_map);
                        mv
                    })
                    .collect();
            } else {
                emitted.push(clone_unrolled_inst(module, binst, &mut local_map));
            }
        }
    }

    for ((out_v, _), final_v) in for_inst.results.iter().zip(cur_iters) {
        subst.insert(*out_v, final_v);
    }
    emitted
}

/// Clones a pure instruction (or nested validated `ScfFor`) with fresh SSA [`ValId`]s under `local_map`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `src_inst` - Instruction to clone.
/// * `local_map` - Active SSA substitution map updated with cloned results.
///
/// # Returns
/// Newly allocated [`InstId`].
fn clone_unrolled_inst(
    module: &mut HlModule,
    src_inst: &HlInst,
    local_map: &mut BTreeMap<ValId, ValId>,
) -> InstId {
    let mut cloned_op = src_inst.op.clone();
    substitute_operands(&mut cloned_op, local_map);
    if let HlOp::ScfFor { ref mut body, .. } = cloned_op {
        *body = clone_single_block_for_region(module, *body, local_map);
    }
    let mut cloned_res = Vec::with_capacity(src_inst.results.len());
    for (old_v, rty) in &src_inst.results {
        let fv = module.fresh_val();
        local_map.insert(*old_v, fv);
        cloned_res.push((fv, rty.clone()));
    }
    module.alloc_inst(cloned_res, cloned_op, src_inst.span)
}

/// Deep-clones a validated single-block `ScfFor` body [`RegionId`] with fresh block parameters and SSA values.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `src_reg` - Source single-block [`RegionId`].
/// * `outer_map` - Enclosing SSA substitution map.
///
/// # Returns
/// Cloned [`RegionId`].
fn clone_single_block_for_region(
    module: &mut HlModule,
    src_reg: RegionId,
    outer_map: &BTreeMap<ValId, ValId>,
) -> RegionId {
    let src_bb = module
        .region_blocks(src_reg)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);
    let mut inner_map = outer_map.clone();
    let mut new_params = Vec::new();
    for p in module.block_params(src_bb).to_vec() {
        let fv = module.fresh_val();
        inner_map.insert(p.val, fv);
        new_params.push(HlBlockParam { val: fv, ty: p.ty });
    }
    let new_bb = module.alloc_block(new_params);
    let mut new_insts = Vec::new();
    for inst in module.collect_block_insts(src_bb) {
        new_insts.push(clone_unrolled_inst(module, &inst, &mut inner_map));
    }
    module.set_block_insts(new_bb, new_insts);
    module.alloc_region(vec![new_bb])
}

/// Replaces non-escaping small `HlOp::ConstVec` (`1 <= k <= 8`) + constant-index `ElemAt` / `Subset`
/// / `Subassign` chains across every function in `module` with scalar SSA [`ValId`]s.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
fn sroa_small_const_vecs_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let (int_consts, mut vec_lens) = collect_sroa_candidates(module, root_reg);
        prune_escaping_small_vecs(module, root_reg, &int_consts, &mut vec_lens);
        if !vec_lens.is_empty() {
            let mut lane_map: BTreeMap<ValId, Vec<ValId>> = BTreeMap::new();
            let mut subst: BTreeMap<ValId, ValId> = BTreeMap::new();
            rewrite_sroa_in_region(
                module,
                root_reg,
                &int_consts,
                &vec_lens,
                &mut lane_map,
                &mut subst,
            );
        }
    }
}

/// Collects finite `i32` scalar constants and candidate `ConstVec` / `Subassign` vector lengths (`1..=8`)
/// within `root_reg`.
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `root_reg` - Function body [`RegionId`].
///
/// # Returns
/// `(int_consts, candidate_vec_lens)`.
fn collect_sroa_candidates(
    module: &HlModule,
    root_reg: RegionId,
) -> (BTreeMap<ValId, i32>, BTreeMap<ValId, usize>) {
    let mut int_consts = BTreeMap::new();
    let mut vec_lens = BTreeMap::new();
    let mut stack = vec![root_reg];
    while let Some(rid) = stack.pop() {
        for &bb_id in module.region_blocks(rid) {
            for inst in module.collect_block_insts(bb_id) {
                if let HlOp::ConstScalar(HlScalar::Int(ri)) = inst.op
                    && let Some(v32) = ri.to_finite_i32()
                {
                    int_consts.insert(first_result_val(&inst), v32);
                } else if let HlOp::ConstVec { ref elements, .. } = inst.op
                    && !elements.is_empty()
                    && elements.len() <= MAX_SROA_VEC_LEN
                {
                    vec_lens.insert(first_result_val(&inst), elements.len());
                } else if let HlOp::Subassign { base, .. } = inst.op
                    && let Some(&len) = vec_lens.get(&base)
                {
                    vec_lens.insert(first_result_val(&inst), len);
                }
                for child in inst.op.child_regions() {
                    stack.push(child);
                }
            }
        }
    }
    (int_consts, vec_lens)
}

/// Resolves `idx_val` to a 0-based lane index `0..len` when `idx_val` is a constant 1-based integer in `1..=len`.
///
/// # Arguments
/// * `int_consts` - Known finite `i32` scalar constants.
/// * `idx_val` - Index operand [`ValId`].
/// * `len` - Vector length (`1..=8`).
///
/// # Returns
/// `Some(zero_based_lane)` when in bounds, else `None`.
fn const_1based_lane(
    int_consts: &BTreeMap<ValId, i32>,
    idx_val: ValId,
    len: usize,
) -> Option<usize> {
    let idx_1 = int_consts.get(&idx_val).copied().unwrap_or(0);
    if idx_1 < 1 {
        return None;
    }
    let lane = usize::try_from(idx_1.saturating_sub(1)).unwrap_or(usize::MAX);
    (lane < len).then_some(lane)
}

/// Iteratively removes any candidate vector [`ValId`] from `vec_lens` that escapes via returns,
/// calls, region terminators, dynamic indices, or out-of-bounds accesses.
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `root_reg` - Function body [`RegionId`].
/// * `int_consts` - Known finite `i32` constants.
/// * `vec_lens` - Mutable map of candidate `ValId -> vector_len`.
fn prune_escaping_small_vecs(
    module: &HlModule,
    root_reg: RegionId,
    int_consts: &BTreeMap<ValId, i32>,
    vec_lens: &mut BTreeMap<ValId, usize>,
) {
    loop {
        let prev_len = vec_lens.len();
        let mut stack = vec![root_reg];
        while let Some(rid) = stack.pop() {
            for &bb_id in module.region_blocks(rid) {
                for inst in module.collect_block_insts(bb_id) {
                    prune_inst_vec_escapes(&inst, int_consts, vec_lens);
                    for child in inst.op.child_regions() {
                        stack.push(child);
                    }
                }
            }
        }
        if vec_lens.len() == prev_len {
            break;
        }
    }
}

/// Removes operands of `inst` from `vec_lens` unless `inst` is a valid constant-index `SROA` operation.
///
/// # Arguments
/// * `inst` - Inspected [`HlInst`].
/// * `int_consts` - Known finite `i32` constants.
/// * `vec_lens` - Candidate vector lengths.
fn prune_inst_vec_escapes(
    inst: &HlInst,
    int_consts: &BTreeMap<ValId, i32>,
    vec_lens: &mut BTreeMap<ValId, usize>,
) {
    match &inst.op {
        HlOp::ElemAt { base, index } => {
            if vec_lens
                .get(base)
                .and_then(|&len| const_1based_lane(int_consts, *index, len))
                .is_none()
            {
                vec_lens.remove(base);
            }
            vec_lens.remove(index);
        }
        HlOp::Subset { base, indices, .. } => {
            let valid = indices.first().is_some_and(|&iv| {
                indices.len() == 1
                    && vec_lens
                        .get(base)
                        .and_then(|&len| const_1based_lane(int_consts, iv, len))
                        .is_some()
            });
            if !valid {
                vec_lens.remove(base);
            }
            for iv in indices {
                vec_lens.remove(iv);
            }
        }
        HlOp::Subassign {
            base,
            indices,
            value,
            ..
        } => {
            let out_v = first_result_val(inst);
            let valid = vec_lens.contains_key(&out_v)
                && indices.first().is_some_and(|&iv| {
                    indices.len() == 1
                        && vec_lens
                            .get(base)
                            .and_then(|&len| const_1based_lane(int_consts, iv, len))
                            .is_some()
                });
            if !valid {
                vec_lens.remove(base);
                vec_lens.remove(&out_v);
            }
            for iv in indices {
                vec_lens.remove(iv);
            }
            vec_lens.remove(value);
        }
        HlOp::ConstScalar(_)
        | HlOp::ConstVec { .. }
        | HlOp::CompactSeq { .. }
        | HlOp::Arith { .. }
        | HlOp::Unary { .. }
        | HlOp::Math { .. }
        | HlOp::Elemental { .. }
        | HlOp::Reduce { .. }
        | HlOp::MatMul { .. }
        | HlOp::Transpose { .. }
        | HlOp::PromiseCreate { .. }
        | HlOp::PromiseForce { .. }
        | HlOp::ClosureCreate { .. }
        | HlOp::Call { .. }
        | HlOp::DispatchS3 { .. }
        | HlOp::EnvAlloc
        | HlOp::EnvLoad { .. }
        | HlOp::EnvStore { .. }
        | HlOp::ScfIf { .. }
        | HlOp::ScfFor { .. }
        | HlOp::ScfWhile { .. }
        | HlOp::Return { .. }
        | HlOp::Yield { .. }
        | HlOp::Condition { .. }
        | HlOp::Br { .. }
        | HlOp::CondBr { .. } => {
            for op_v in inst.op.direct_operands() {
                vec_lens.remove(&op_v);
            }
        }
    }
}

/// Rewrites validated non-escaping `ConstVec`, `Subassign`, `Subset`, and `ElemAt` chains inside
/// `reg_id` into scalar `ConstScalar` SSA values.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `int_consts` - Known finite `i32` constants.
/// * `vec_lens` - Validated non-escaping small-vector [`ValId`]s.
/// * `lane_map` - Active scalar lane SSA table `vec_val -> [lane_0, ..., lane_k]`.
/// * `subst` - Scalar replacement map `extracted_val -> lane_val`.
fn rewrite_sroa_in_region(
    module: &mut HlModule,
    reg_id: RegionId,
    int_consts: &BTreeMap<ValId, i32>,
    vec_lens: &BTreeMap<ValId, usize>,
    lane_map: &mut BTreeMap<ValId, Vec<ValId>>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        let orig = module.collect_block_insts(bb_id);
        let mut rewritten = Vec::with_capacity(orig.len());
        for mut inst in orig {
            let out_v = first_result_val(&inst);
            if let HlOp::ConstVec { ref elements, .. } = inst.op
                && vec_lens.contains_key(&out_v)
            {
                let mut lanes = Vec::with_capacity(elements.len());
                for &sc in elements {
                    let lv = module.fresh_val();
                    let (dt, na) = sc.lattice_type_and_na();
                    let lty = HlType::scalar_tensor(dt, na);
                    rewritten.push(module.alloc_inst(
                        vec![(lv, lty)],
                        HlOp::ConstScalar(sc),
                        inst.span,
                    ));
                    lanes.push(lv);
                }
                lane_map.insert(out_v, lanes);
                continue;
            }
            if let HlOp::Subassign {
                base,
                ref indices,
                mut value,
                ..
            } = inst.op
                && let Some(&len) = vec_lens.get(&out_v)
            {
                map_val(&mut value, subst);
                let iv = indices.first().copied().unwrap_or(ValId::MIN);
                let lane = const_1based_lane(int_consts, iv, len).unwrap_or(0);
                let mut next_lanes = lane_map.get(&base).cloned().unwrap_or_default();
                let _ = next_lanes.get_mut(lane).map(|slot| *slot = value);
                lane_map.insert(out_v, next_lanes);
                continue;
            }
            if let HlOp::ElemAt { base, index } = inst.op
                && let Some(&len) = vec_lens.get(&base)
            {
                let lane = const_1based_lane(int_consts, index, len).unwrap_or(0);
                let lv = lane_map
                    .get(&base)
                    .and_then(|ls| ls.get(lane))
                    .copied()
                    .unwrap_or(ValId::MIN);
                subst.insert(out_v, lv);
                continue;
            }
            if let HlOp::Subset {
                base, ref indices, ..
            } = inst.op
                && let Some(&len) = vec_lens.get(&base)
            {
                let iv = indices.first().copied().unwrap_or(ValId::MIN);
                let lane = const_1based_lane(int_consts, iv, len).unwrap_or(0);
                let lv = lane_map
                    .get(&base)
                    .and_then(|ls| ls.get(lane))
                    .copied()
                    .unwrap_or(ValId::MIN);
                subst.insert(out_v, lv);
                continue;
            }

            substitute_operands(&mut inst.op, subst);
            for child in inst.op.child_regions() {
                rewrite_sroa_in_region(module, child, int_consts, vec_lens, lane_map, subst);
            }
            let iid = inst.id;
            let updated_op = inst.op;
            module.update_inst(iid, |slot| slot.op = updated_op);
            rewritten.push(iid);
        }
        module.set_block_insts(bb_id, rewritten);
    }
}
