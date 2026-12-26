// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Functional-to-in-place Copy-On-Modify (`COW`) elision across `iter_args` and closed-loop
//! scalar accumulator promotion (`rook-hlrir::passes::cow_scalar_promo`).

use super::const_shape_fold::refine_scalar_arith_no_na;
use super::{count_uses_in_region_tree, first_result_val};
use crate::ir::{HlInst, HlModule, HlOp, HlScalar, HlType, ValId};
use crate::verify::verify_hlrir;
use rook_core::{BlockId, InstId, RegionId, Unverified, Verified};
use rook_error::RookResult;
use rook_sema::{CowState, NaState, ObjectState, RDataType, ShapeState};
use std::collections::{BTreeMap, BTreeSet};

/// Marks `hlrir.subassign` and `hlrir.elemental` for destructive in-place buffer reuse.
///
/// Propagates `CowState::UniqueOwned` last-use provenance across straight-line code and
/// loop-carried `hlrir.scf.for` / `hlrir.scf.while` `iter_args`.
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// COW-elided and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass verification errors.
pub fn elide_cow_copies(verified: Verified<HlModule>) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    elide_cow_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs COW elision in-place across `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
pub(super) fn elide_cow_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let uses = count_uses_in_region_tree(module, root_reg);
        let mut unique_vals = BTreeSet::new();
        elide_cow_in_region(module, root_reg, &uses, &mut unique_vals);
    }
}

/// Recursively propagates `UniqueOwned` provenance and marks in-place updates inside `reg_id`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `uses` - Function-wide SSA use counts.
/// * `unique_vals` - Set of [`ValId`]s proven `CowState::UniqueOwned`.
fn elide_cow_in_region(
    module: &mut HlModule,
    reg_id: RegionId,
    uses: &BTreeMap<ValId, usize>,
    unique_vals: &mut BTreeSet<ValId>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        for p in module.block_params(bb_id) {
            if p.ty
                .as_tensor()
                .is_some_and(|l| l.cow == CowState::UniqueOwned)
            {
                unique_vals.insert(p.val);
            }
        }
        for inst in module.collect_block_insts(bb_id) {
            elide_cow_on_inst(module, &inst, uses, unique_vals);
        }
    }
}

/// Applies COW ownership transfer and in-place mutation elision on a single `inst`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `inst` - Snapshot [`HlInst`].
/// * `uses` - Function-wide SSA use counts.
/// * `unique_vals` - Set of [`ValId`]s proven `CowState::UniqueOwned`.
fn elide_cow_on_inst(
    module: &mut HlModule,
    inst: &HlInst,
    uses: &BTreeMap<ValId, usize>,
    unique_vals: &mut BTreeSet<ValId>,
) {
    for (rv, rty) in &inst.results {
        if rty
            .as_tensor()
            .is_some_and(|l| l.cow == CowState::UniqueOwned)
        {
            unique_vals.insert(*rv);
        }
    }

    if let HlOp::Subassign {
        kind,
        base,
        ref indices,
        value,
        ..
    } = inst.op
    {
        if unique_vals.contains(&base) && uses.get(&base).copied().unwrap_or(0) == 1 {
            let idx_copy = indices.clone();
            module.update_inst(inst.id, |slot| {
                slot.op = HlOp::Subassign {
                    kind,
                    base,
                    indices: idx_copy,
                    value,
                    in_place: true,
                };
                mark_first_result_unique(&mut slot.results, unique_vals);
            });
        }
    } else if let HlOp::Elemental {
        ref inputs,
        in_place_input,
        body,
    } = inst.op
    {
        if in_place_input.is_none()
            && let Some(idx) =
                find_reusable_elemental_input(module, inputs, body, uses, unique_vals)
        {
            let in_copy = inputs.clone();
            module.update_inst(inst.id, |slot| {
                slot.op = HlOp::Elemental {
                    inputs: in_copy,
                    in_place_input: Some(idx),
                    body,
                };
                mark_first_result_unique(&mut slot.results, unique_vals);
            });
        }
        elide_cow_in_region(module, body, uses, unique_vals);
    } else if let HlOp::ScfFor {
        ref iter_args,
        body,
        ..
    } = inst.op
    {
        propagate_scf_for_cow(module, inst.id, iter_args, body, uses, unique_vals);
    } else {
        for child in inst.op.child_regions() {
            elide_cow_in_region(module, child, uses, unique_vals);
        }
    }
}

/// Marks `results[0]` as `CowState::UniqueOwned` and inserts its [`ValId`] into `unique_vals`.
///
/// # Arguments
/// * `results` - Mutable instruction result list.
/// * `unique_vals` - Proven-unique [`ValId`] set.
fn mark_first_result_unique(results: &mut [(ValId, HlType)], unique_vals: &mut BTreeSet<ValId>) {
    let _ = results.first_mut().map(|(rv, rty)| {
        let _ = rty
            .as_tensor_mut()
            .map(|lat| lat.cow = CowState::UniqueOwned);
        unique_vals.insert(*rv);
    });
}

/// Checks if any `inputs[k]` of `hlrir.elemental` is uniquely owned and unshared outside `body`
/// for destructive buffer reuse.
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `inputs` - Elemental input [`ValId`]s.
/// * `body` - Elemental body [`RegionId`].
/// * `uses` - Function-wide SSA use counts.
/// * `unique_vals` - Proven-unique [`ValId`]s.
///
/// # Returns
/// `Some(input_index)` if reusable in-place, else `None`.
fn find_reusable_elemental_input(
    module: &HlModule,
    inputs: &[ValId],
    body: RegionId,
    uses: &BTreeMap<ValId, usize>,
    unique_vals: &BTreeSet<ValId>,
) -> Option<usize> {
    let body_uses = count_uses_in_region_tree(module, body);
    for (idx, &in_v) in inputs.iter().enumerate() {
        if !unique_vals.contains(&in_v) {
            continue;
        }
        let header_cnt = inputs.iter().filter(|&&x| x == in_v).count();
        let inner_cnt = body_uses.get(&in_v).copied().unwrap_or(0);
        let total_cnt = uses.get(&in_v).copied().unwrap_or(0);
        if total_cnt == header_cnt.saturating_add(inner_cnt) {
            return Some(idx);
        }
    }
    None
}

/// Preserves `CowState::UniqueOwned` across `hlrir.scf.for` `iter_args` when single-use on entry
/// and yielded back uniquely at the end of the loop body.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `for_iid` - `ScfFor` [`InstId`].
/// * `iter_args` - Initial `iter_args` [`ValId`]s.
/// * `body` - Loop body [`RegionId`].
/// * `uses` - Function-wide SSA use counts.
/// * `unique_vals` - Proven-unique [`ValId`]s.
fn propagate_scf_for_cow(
    module: &mut HlModule,
    for_iid: InstId,
    iter_args: &[ValId],
    body: RegionId,
    uses: &BTreeMap<ValId, usize>,
    unique_vals: &mut BTreeSet<ValId>,
) {
    let entry_bb = module
        .region_blocks(body)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);

    for (idx, &init_v) in iter_args.iter().enumerate() {
        if unique_vals.contains(&init_v) && uses.get(&init_v).copied().unwrap_or(0) == 1 {
            module.update_block(entry_bb, |bb| {
                let _ = bb.params.get_mut(idx.saturating_add(1)).map(|param| {
                    let _ = param
                        .ty
                        .as_tensor_mut()
                        .map(|lat| lat.cow = CowState::UniqueOwned);
                    unique_vals.insert(param.val);
                });
            });
        }
    }

    elide_cow_in_region(module, body, uses, unique_vals);

    let yielded_vals = module
        .collect_block_insts(entry_bb)
        .last()
        .and_then(|tinst| {
            if let HlOp::Yield { values } = &tinst.op {
                Some(values.clone())
            } else {
                None
            }
        })
        .unwrap_or_default();

    module.update_inst(for_iid, |for_slot| {
        for (idx, &yv) in yielded_vals.iter().enumerate() {
            let init_unique = iter_args.get(idx).is_some_and(|iv| {
                unique_vals.contains(iv) && uses.get(iv).copied().unwrap_or(0) == 1
            });
            if init_unique && unique_vals.contains(&yv) {
                let _ = for_slot.results.get_mut(idx).map(|(rv, rty)| {
                    let _ = rty
                        .as_tensor_mut()
                        .map(|lat| lat.cow = CowState::UniqueOwned);
                    unique_vals.insert(*rv);
                });
            }
        }
    });
}

/// Promotes eligible `hlrir.scf.for` scalar `Double`/`Int` loop accumulators to `GuaranteedNoNa`.
///
/// Enables `RIR` bufferization to lower scalar accumulators directly to `!rir.f64` / `!rir.i32`.
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Promoted and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass [`crate::verify::HlVerifier`] errors.
pub fn promote_scalar_loop_accumulators(
    verified: Verified<HlModule>,
) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    promote_scalar_accumulators_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs scalar loop-accumulator promotion in-place across every function in `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
pub(super) fn promote_scalar_accumulators_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let mut consts = BTreeMap::new();
        let mut types = BTreeMap::new();
        promote_accumulators_in_region(module, root_reg, &mut consts, &mut types);
    }
}

/// Checks if `hty` is an unclassed `GuaranteedNoNa` `Double` or `Int` scalar tensor.
///
/// # Arguments
/// * `hty` - Candidate [`HlType`].
///
/// # Returns
/// `Some(RDataType)` (`Double` or `Int`) when eligible for unboxed loop-accumulator promotion.
fn promotable_scalar_accum_dt(hty: &HlType) -> Option<RDataType> {
    hty.as_tensor().and_then(|lat| {
        (matches!(lat.data_type, RDataType::Double | RDataType::Int)
            && matches!(lat.shape, ShapeState::Scalar)
            && lat.object == ObjectState::GuaranteedUnclassed
            && lat.na == NaState::GuaranteedNoNa)
            .then_some(lat.data_type)
    })
}

/// Recursively promotes eligible `hlrir.scf.for` scalar `iter_args` and propagates `GuaranteedNoNa`
/// across scalar `Add`/`Sub`/`Mul` operations within `reg_id`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
fn promote_accumulators_in_region(
    module: &mut HlModule,
    reg_id: RegionId,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        for p in module.block_params(bb_id) {
            types.insert(p.val, p.ty.clone());
        }
        for mut inst in module.collect_block_insts(bb_id) {
            if let HlOp::ConstScalar(s) = inst.op {
                consts.insert(first_result_val(&inst), s);
            } else if let HlOp::Arith { op: aop, lhs, rhs } = inst.op {
                refine_scalar_arith_no_na(&mut inst, aop, lhs, rhs, consts, types);
                let iid = inst.id;
                let res_copy = inst.results.clone();
                module.update_inst(iid, |slot| slot.results = res_copy);
            } else if let HlOp::ScfFor {
                ref iter_args,
                body,
                ..
            } = inst.op
            {
                let ia_copy = iter_args.clone();
                promote_scf_for_accumulators(module, &mut inst, &ia_copy, body, consts, types);
            } else {
                for child in inst.op.child_regions() {
                    promote_accumulators_in_region(module, child, consts, types);
                }
            }
            for (rv, rty) in &inst.results {
                types.insert(*rv, rty.clone());
            }
        }
    }
}

/// Promotes loop-invariant scalar `(Double | Int, Scalar, GuaranteedUnclassed, GuaranteedNoNa)`
/// `iter_args` across a single-block `hlrir.scf.for` region, rolling back any candidate whose
/// yielded value fails to preserve the unboxed scalar invariant.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `for_inst` - Mutable `ScfFor` [`HlInst`].
/// * `iter_args` - Initial `iter_args` [`ValId`]s.
/// * `body` - Loop body [`RegionId`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
fn promote_scf_for_accumulators(
    module: &mut HlModule,
    for_inst: &mut HlInst,
    iter_args: &[ValId],
    body: RegionId,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
) {
    let &[entry_bb] = module.region_blocks(body) else {
        promote_accumulators_in_region(module, body, consts, types);
        return;
    };

    let orig_params = module.block_params(entry_bb).to_vec();
    let mut candidates: Vec<(usize, RDataType)> = Vec::new();
    for (idx, &init_v) in iter_args.iter().enumerate() {
        if let Some(dt) = types.get(&init_v).and_then(promotable_scalar_accum_dt) {
            candidates.push((idx, dt));
        }
    }

    if candidates.is_empty() {
        promote_accumulators_in_region(module, body, consts, types);
        return;
    }

    loop {
        module.update_block(entry_bb, |bb| {
            bb.params.clone_from(&orig_params);
            for &(idx, dt) in &candidates {
                let _ = bb.params.get_mut(idx.saturating_add(1)).map(|p| {
                    p.ty = HlType::scalar_tensor(dt, NaState::GuaranteedNoNa);
                });
            }
        });

        promote_accumulators_in_region(module, body, consts, types);

        let yielded_vals = module
            .collect_block_insts(entry_bb)
            .last()
            .map_or_default(|tinst| tinst.op.direct_operands());

        let prev_len = candidates.len();
        candidates.retain(|&(idx, dt)| {
            yielded_vals
                .get(idx)
                .and_then(|yv| types.get(yv))
                .and_then(promotable_scalar_accum_dt)
                == Some(dt)
        });
        if candidates.len() == prev_len {
            break;
        }
    }

    for &(idx, dt) in &candidates {
        let _ = for_inst.results.get_mut(idx).map(|(_, rty)| {
            *rty = HlType::scalar_tensor(dt, NaState::GuaranteedNoNa);
        });
    }
    let fid = for_inst.id;
    let updated_res = for_inst.results.clone();
    module.update_inst(fid, |slot| slot.results = updated_res);
}
