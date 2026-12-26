// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Single-use producer-consumer `hlrir.elemental` loop fusion (`rook-hlrir::passes::elemental_fusion`).

use super::{count_uses_in_region_tree, first_result_val, substitute_operands};
use crate::ir::{HlModule, HlOp, ValId};
use crate::verify::verify_hlrir;
use rook_core::{BlockId, InstId, RegionId, Unverified, Verified};
use rook_error::RookResult;
use std::collections::{BTreeMap, BTreeSet};

/// Fuses producer-consumer `hlrir.elemental` chains into single loop-fused kernels without intermediate vectors.
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Fused and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass verification errors.
pub fn fuse_elementals(verified: Verified<HlModule>) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    fuse_elementals_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs elemental loop fusion in-place across `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
pub(super) fn fuse_elementals_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let mut reg_stack = vec![root_reg];
        while let Some(rid) = reg_stack.pop() {
            let bbs = module.region_blocks(rid).to_vec();
            for bb_id in bbs {
                fuse_elementals_in_block(module, root_reg, bb_id);
                for inst in module.collect_block_insts(bb_id) {
                    for child in inst.op.child_regions() {
                        reg_stack.push(child);
                    }
                }
            }
        }
    }
}

/// Iteratively fuses producer-consumer `hlrir.elemental` pairs inside `bb_id` until fixed point.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `func_root` - Enclosing function body [`RegionId`].
/// * `bb_id` - Target [`BlockId`].
fn fuse_elementals_in_block(module: &mut HlModule, func_root: RegionId, bb_id: BlockId) {
    loop {
        let insts = module.collect_block_insts(bb_id);
        let mut producers: BTreeMap<ValId, (InstId, Vec<ValId>, RegionId)> = BTreeMap::new();
        for inst in &insts {
            if let HlOp::Elemental {
                inputs,
                in_place_input: None,
                body,
            } = &inst.op
                && is_fusible_single_block_kernel(module, *body)
            {
                producers.insert(first_result_val(inst), (inst.id, inputs.clone(), *body));
            }
        }
        if producers.is_empty() {
            return;
        }

        let uses = count_uses_in_region_tree(module, func_root);
        let mut dead_prods: BTreeSet<InstId> = BTreeSet::new();
        for cons_inst in &insts {
            let HlOp::Elemental {
                inputs: cons_inputs,
                in_place_input: cons_ip,
                body: cons_body,
            } = &cons_inst.op
            else {
                continue;
            };
            if !is_fusible_single_block_kernel(module, *cons_body) {
                continue;
            }
            if let Some(prod_iid) = try_fuse_one_producer(
                module,
                (cons_inst.id, cons_inputs, *cons_ip, *cons_body),
                &producers,
                &uses,
            ) {
                dead_prods.insert(prod_iid);
                producers.remove(&first_result_val(cons_inst));
            }
        }

        if dead_prods.is_empty() {
            return;
        }
        module.update_block(bb_id, |bb| bb.insts.retain(|x| !dead_prods.contains(x)));
    }
}

/// Checks whether an `hlrir.elemental` body region has 1 block with only pure scalar ops.
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `body_reg` - Elemental [`RegionId`].
///
/// # Returns
/// `true` when fusible.
fn is_fusible_single_block_kernel(module: &HlModule, body_reg: RegionId) -> bool {
    let [only_bb] = module.region_blocks(body_reg) else {
        return false;
    };
    for inst in module.collect_block_insts(*only_bb) {
        if !matches!(
            inst.op,
            HlOp::ConstScalar(_)
                | HlOp::ElemAt { .. }
                | HlOp::Arith { .. }
                | HlOp::Unary { .. }
                | HlOp::Math { .. }
                | HlOp::Yield { .. }
        ) {
            return false;
        }
    }
    true
}

/// Attempts to inline one fusible producer `Elemental` into consumer `cons`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `cons` - `(cons_iid, cons_inputs, cons_in_place, cons_body)`.
/// * `producers` - Candidate producer elementals in the same block.
/// * `uses` - Function-wide SSA use counts.
///
/// # Returns
/// `Some(producer_inst_id)` if fused, else `None`.
fn try_fuse_one_producer(
    module: &mut HlModule,
    cons: (InstId, &[ValId], Option<usize>, RegionId),
    producers: &BTreeMap<ValId, (InstId, Vec<ValId>, RegionId)>,
    uses: &BTreeMap<ValId, usize>,
) -> Option<InstId> {
    let (cons_iid, cons_inputs, cons_ip, cons_body) = cons;
    let cons_bb_id = module
        .region_blocks(cons_body)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);
    let cons_idx_param = module
        .block_params(cons_bb_id)
        .first()
        .map_or(ValId::MIN, |p| p.val);
    let cons_insts = module.collect_block_insts(cons_bb_id);

    for &cand_val in cons_inputs {
        let Some((prod_iid, prod_inputs, prod_body)) = producers.get(&cand_val).cloned() else {
            continue;
        };
        let header_refs = cons_inputs.iter().filter(|&&v| v == cand_val).count();
        let elem_at_count = cons_insts
            .iter()
            .filter(|i| {
                matches!(
                    i.op,
                    HlOp::ElemAt { base, index } if base == cand_val && index == cons_idx_param
                )
            })
            .count();
        let total_uses = uses.get(&cand_val).copied().unwrap_or(0);
        if elem_at_count == 0 || total_uses != header_refs.saturating_add(elem_at_count) {
            continue;
        }

        let mut merged_inputs: Vec<ValId> = cons_inputs
            .iter()
            .copied()
            .filter(|&v| v != cand_val)
            .collect();
        for &pin in &prod_inputs {
            if !merged_inputs.contains(&pin) {
                merged_inputs.push(pin);
            }
        }
        inline_producer_into_consumer(
            module,
            (prod_body, cand_val),
            (cons_iid, cons_bb_id, cons_idx_param, cons_body),
            (merged_inputs, cons_ip),
        );
        return Some(prod_iid);
    }
    None
}

/// Splices producer kernel instructions into `cons_bb_id` and sets merged `inputs` on `cons_iid`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `prod` - `(prod_body_reg, prod_val)`.
/// * `cons` - `(cons_inst_id, cons_bb_id, cons_idx_val, cons_body_reg)`.
/// * `new_header` - `(merged_inputs, in_place_input)`.
fn inline_producer_into_consumer(
    module: &mut HlModule,
    prod: (RegionId, ValId),
    cons: (InstId, BlockId, ValId, RegionId),
    new_header: (Vec<ValId>, Option<usize>),
) {
    let (prod_body, prod_val) = prod;
    let (cons_iid, cons_bb_id, cons_idx_val, cons_body) = cons;

    let prod_bb_id = module
        .region_blocks(prod_body)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);
    let prod_idx_val = module
        .block_params(prod_bb_id)
        .first()
        .map_or(cons_idx_val, |p| p.val);
    let prod_insts = module.collect_block_insts(prod_bb_id);

    let orig_cons_insts = module.collect_block_insts(cons_bb_id);
    let mut new_cons_insts = Vec::new();
    let mut val_subst: BTreeMap<ValId, ValId> = BTreeMap::new();

    for mut cinst in orig_cons_insts {
        substitute_operands(&mut cinst.op, &val_subst);
        if let HlOp::ElemAt { base, .. } = cinst.op
            && base == prod_val
        {
            let elem_out = first_result_val(&cinst);
            let mut local_map = BTreeMap::new();
            local_map.insert(prod_idx_val, cons_idx_val);
            for pinst in &prod_insts {
                if let HlOp::Yield { values } = &pinst.op {
                    let yv = values.first().copied().unwrap_or(ValId::MIN);
                    let mapped_y = local_map.get(&yv).copied().unwrap_or(yv);
                    val_subst.insert(elem_out, mapped_y);
                } else {
                    let mut cloned_op = pinst.op.clone();
                    substitute_operands(&mut cloned_op, &local_map);
                    let mut cloned_res = Vec::with_capacity(pinst.results.len());
                    for (old_v, rty) in &pinst.results {
                        let fv = module.fresh_val();
                        local_map.insert(*old_v, fv);
                        cloned_res.push((fv, rty.clone()));
                    }
                    let niid = module.alloc_inst(cloned_res, cloned_op, pinst.span);
                    new_cons_insts.push(niid);
                }
            }
        } else {
            let cid = cinst.id;
            let new_op = cinst.op;
            module.update_inst(cid, |slot| slot.op = new_op);
            new_cons_insts.push(cid);
        }
    }

    module.set_block_insts(cons_bb_id, new_cons_insts);
    let (inputs, in_place_input) = new_header;
    module.update_inst(cons_iid, |cslot| {
        cslot.op = HlOp::Elemental {
            inputs,
            in_place_input,
            body: cons_body,
        };
    });
}
