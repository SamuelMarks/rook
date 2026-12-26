// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Intraprocedural & interprocedural pure promise inlining, parameter unboxing, and dead-thunk
//! elimination (`rook-hlrir::passes::promise_inlining`).

use super::{count_uses_in_region_tree, first_result_val, substitute_operands};
use crate::ir::{HlCallee, HlModule, HlOp, HlType, ValId};
use crate::verify::verify_hlrir;
use rook_core::{BlockId, FuncId, InstId, RegionId, SymbolId, Unverified, Verified};
use rook_error::RookResult;
use std::collections::{BTreeMap, BTreeSet};

/// Inlines pure `hlrir.promise.create` bodies into `hlrir.promise.force` sites, promotes pure
/// direct-call promise parameters to eager tensors, and eliminates dead pure promises.
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Optimized and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass verification errors.
pub fn inline_and_elide_promises(verified: Verified<HlModule>) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    inline_promises_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs promise unboxing, local inlining, and pure promise DCE in-place across `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
pub(super) fn inline_promises_in_module(module: &mut HlModule) {
    promote_direct_call_pure_promises(module);

    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let mut reg_stack = vec![root_reg];
        while let Some(rid) = reg_stack.pop() {
            let bbs = module.region_blocks(rid).to_vec();
            for bb_id in bbs {
                inline_local_promises_in_block(module, bb_id);
                for inst in module.collect_block_insts(bb_id) {
                    for child in inst.op.child_regions() {
                        reg_stack.push(child);
                    }
                }
            }
        }
        dce_unused_pure_promises(module, root_reg);
    }
}

/// Checks whether a `PromiseCreate` region is a single-block pure body (`expr_hint == None`).
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `expr_hint` - Optional symbol hint (`Some` blocks elision to preserve `substitute`).
/// * `body_reg` - Promise [`RegionId`].
///
/// # Returns
/// `true` when safe to inline/unbox.
fn is_pure_promise_region(
    module: &HlModule,
    expr_hint: Option<SymbolId>,
    body_reg: RegionId,
) -> bool {
    if expr_hint.is_some() {
        return false;
    }
    let [bb_id] = module.region_blocks(body_reg) else {
        return false;
    };
    for inst in module.collect_block_insts(*bb_id) {
        if !inst.op.is_pure_value_op() && !matches!(inst.op, HlOp::Yield { .. }) {
            return false;
        }
    }
    true
}

/// Clones the non-terminator instructions of a single-block pure promise `body_reg`, returning
/// `(cloned_inst_ids, yielded_val)`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `body_reg` - Pure promise [`RegionId`].
///
/// # Returns
/// `(Vec<InstId>, ValId)`.
fn clone_pure_promise_body(module: &mut HlModule, body_reg: RegionId) -> (Vec<InstId>, ValId) {
    let bb_id = module
        .region_blocks(body_reg)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);
    let src_insts = module.collect_block_insts(bb_id);

    let mut cloned_ids = Vec::new();
    let mut local_map: BTreeMap<ValId, ValId> = BTreeMap::new();
    let mut yielded_val = ValId::MIN;

    for pinst in &src_insts {
        if let HlOp::Yield { values } = &pinst.op {
            let yv = values.first().copied().unwrap_or(ValId::MIN);
            yielded_val = local_map.get(&yv).copied().unwrap_or(yv);
        } else {
            let mut op = pinst.op.clone();
            substitute_operands(&mut op, &local_map);
            let mut res = Vec::with_capacity(pinst.results.len());
            for (ov, rty) in &pinst.results {
                let fv = module.fresh_val();
                local_map.insert(*ov, fv);
                res.push((fv, rty.clone()));
            }
            cloned_ids.push(module.alloc_inst(res, op, pinst.span));
        }
    }
    (cloned_ids, yielded_val)
}

/// Inlines `PromiseForce(%p)` where `%p` was defined by a pure `PromiseCreate` in `bb_id`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `bb_id` - Target [`BlockId`].
fn inline_local_promises_in_block(module: &mut HlModule, bb_id: BlockId) {
    let orig = module.collect_block_insts(bb_id);
    let mut pure_proms: BTreeMap<ValId, RegionId> = BTreeMap::new();
    let mut rewritten = Vec::with_capacity(orig.len());
    let mut subst: BTreeMap<ValId, ValId> = BTreeMap::new();

    for mut inst in orig {
        substitute_operands(&mut inst.op, &subst);
        if let HlOp::PromiseCreate { expr_hint, body } = inst.op
            && is_pure_promise_region(module, expr_hint, body)
        {
            pure_proms.insert(first_result_val(&inst), body);
        }
        if let HlOp::PromiseForce { promise } = inst.op
            && let Some(&p_body) = pure_proms.get(&promise)
        {
            let out_v = first_result_val(&inst);
            let (cloned, yv) = clone_pure_promise_body(module, p_body);
            rewritten.extend(cloned);
            subst.insert(out_v, yv);
            continue;
        }
        for child in inst.op.child_regions() {
            substitute_in_region_tree(module, child, &subst);
        }
        let iid = inst.id;
        let updated_op = inst.op;
        module.update_inst(iid, |slot| slot.op = updated_op);
        rewritten.push(iid);
    }
    module.set_block_insts(bb_id, rewritten);
}

/// Applies `subst` recursively to all instructions inside `root_reg` and its child regions.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `root_reg` - Root [`RegionId`] to rewrite.
/// * `subst` - Value substitution map.
fn substitute_in_region_tree(
    module: &mut HlModule,
    root_reg: RegionId,
    subst: &BTreeMap<ValId, ValId>,
) {
    if subst.is_empty() {
        return;
    }
    let mut stack = vec![root_reg];
    while let Some(rid) = stack.pop() {
        let bbs = module.region_blocks(rid).to_vec();
        for bb_id in bbs {
            for mut inst in module.collect_block_insts(bb_id) {
                substitute_operands(&mut inst.op, subst);
                for child in inst.op.child_regions() {
                    stack.push(child);
                }
                let iid = inst.id;
                let updated_op = inst.op;
                module.update_inst(iid, |slot| slot.op = updated_op);
            }
        }
    }
}

/// Promotes `!hlrir.promise<T>` parameters on non-escaped `Direct`-called functions when all call sites
/// supply pure `hlrir.promise.create` thunks.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
fn promote_direct_call_pure_promises(module: &mut HlModule) {
    let mut escaped_funcs = BTreeSet::new();
    let mut call_sites: BTreeMap<FuncId, Vec<(BlockId, InstId, Vec<ValId>)>> = BTreeMap::new();
    let mut pure_defs: BTreeMap<ValId, RegionId> = BTreeMap::new();

    let all_bbs: Vec<BlockId> = module.blocks.iter().map(|b| b.id).collect();
    for bb_id in all_bbs {
        for inst in module.collect_block_insts(bb_id) {
            if let HlOp::ClosureCreate { func, .. } = &inst.op {
                escaped_funcs.insert(*func);
            } else if let HlOp::PromiseCreate { expr_hint, body } = &inst.op {
                if is_pure_promise_region(module, *expr_hint, *body) {
                    pure_defs.insert(first_result_val(&inst), *body);
                }
            } else if let HlOp::Call {
                callee: HlCallee::Direct(fid),
                args,
            } = &inst.op
            {
                call_sites
                    .entry(*fid)
                    .or_default()
                    .push((bb_id, inst.id, args.clone()));
            }
        }
    }

    let funcs: Vec<(FuncId, RegionId)> = module.funcs.iter().map(|f| (f.id, f.body)).collect();
    for (fid, fn_body) in funcs {
        if escaped_funcs.contains(&fid) {
            continue;
        }
        let Some(sites) = call_sites.get(&fid).cloned() else {
            continue;
        };
        unbox_promotable_params_for_func(module, fid, fn_body, &sites, &pure_defs);
    }
}

/// Unboxes eligible `!hlrir.promise` formal parameters of `fn_body` across its body and `sites`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `fid` - Callee [`FuncId`].
/// * `fn_body` - Callee body [`RegionId`].
/// * `sites` - All direct call sites `(BlockId, InstId, args)`.
/// * `pure_defs` - Map of pure `PromiseCreate` `ValId -> RegionId`.
fn unbox_promotable_params_for_func(
    module: &mut HlModule,
    fid: FuncId,
    fn_body: RegionId,
    sites: &[(BlockId, InstId, Vec<ValId>)],
    pure_defs: &BTreeMap<ValId, RegionId>,
) {
    let entry_bb_id = module
        .region_blocks(fn_body)
        .first()
        .copied()
        .unwrap_or(BlockId::MIN);
    let entry_params = module.block_params(entry_bb_id).to_vec();
    let mut site_args: Vec<(BlockId, InstId, Vec<ValId>)> = sites.to_vec();
    let mut prefixes_by_bb: BTreeMap<BlockId, BTreeMap<InstId, Vec<InstId>>> = BTreeMap::new();

    for (p_idx, param) in entry_params.iter().enumerate() {
        let HlType::Promise(inner_lat) = &param.ty else {
            continue;
        };
        let all_pure = site_args
            .iter()
            .all(|(_, _, args)| args.get(p_idx).is_some_and(|av| pure_defs.contains_key(av)));
        if !all_pure {
            continue;
        }

        let promoted_ty = HlType::Tensor(inner_lat.clone());
        module.update_block(entry_bb_id, |bb| {
            let _ = bb.params.get_mut(p_idx).map(|p| p.ty = promoted_ty);
        });
        strip_param_forces_in_region(module, fn_body, param.val);

        for (call_bb, call_iid, args) in &mut site_args {
            let prom_arg = args.get(p_idx).copied().unwrap_or(ValId::MIN);
            let p_reg = pure_defs.get(&prom_arg).copied().unwrap_or(RegionId::MIN);
            let (cloned, eager_v) = clone_pure_promise_body(module, p_reg);
            prefixes_by_bb
                .entry(*call_bb)
                .or_default()
                .entry(*call_iid)
                .or_default()
                .extend(cloned);
            let _ = args.get_mut(p_idx).map(|slot| *slot = eager_v);
            let updated_args = args.clone();
            module.update_inst(*call_iid, |c_inst| {
                c_inst.op = HlOp::Call {
                    callee: HlCallee::Direct(fid),
                    args: updated_args,
                };
            });
        }
    }

    for (bb_id, inst_prefixes) in prefixes_by_bb {
        splice_prefixes_in_block(module, bb_id, &inst_prefixes);
    }
}

/// Inserts batched `inst_prefixes` immediately before their anchor instructions inside `bb_id`
/// in a single `O(|bb|)` pass.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `bb_id` - Enclosing [`BlockId`].
/// * `inst_prefixes` - Map from anchor [`InstId`] to instructions inserted immediately before it.
fn splice_prefixes_in_block(
    module: &mut HlModule,
    bb_id: BlockId,
    inst_prefixes: &BTreeMap<InstId, Vec<InstId>>,
) {
    let orig = module.block_insts(bb_id).to_vec();
    let mut updated = Vec::with_capacity(orig.len());
    for iid in orig {
        if let Some(prefix) = inst_prefixes.get(&iid) {
            updated.extend_from_slice(prefix);
        }
        updated.push(iid);
    }
    module.set_block_insts(bb_id, updated);
}

/// Replaces `hlrir.promise.force %param_val` with `%param_val` throughout `root_reg`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `root_reg` - Function root [`RegionId`].
/// * `param_val` - Promoted eager parameter [`ValId`].
fn strip_param_forces_in_region(module: &mut HlModule, root_reg: RegionId, param_val: ValId) {
    let mut subst = BTreeMap::new();
    let mut reg_stack = vec![root_reg];
    while let Some(rid) = reg_stack.pop() {
        let bbs = module.region_blocks(rid).to_vec();
        for bb_id in bbs {
            let orig = module.collect_block_insts(bb_id);
            let mut kept = Vec::with_capacity(orig.len());
            for mut inst in orig {
                substitute_operands(&mut inst.op, &subst);
                if let HlOp::PromiseForce { promise } = inst.op
                    && promise == param_val
                {
                    subst.insert(first_result_val(&inst), param_val);
                    continue;
                }
                for child in inst.op.child_regions() {
                    reg_stack.push(child);
                }
                let iid = inst.id;
                let updated_op = inst.op;
                module.update_inst(iid, |slot| slot.op = updated_op);
                kept.push(iid);
            }
            module.set_block_insts(bb_id, kept);
        }
    }
}

/// Removes unused pure `hlrir.promise.create` instructions across `root_reg`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `root_reg` - Function root [`RegionId`].
fn dce_unused_pure_promises(module: &mut HlModule, root_reg: RegionId) {
    let uses = count_uses_in_region_tree(module, root_reg);
    let mut reg_stack = vec![root_reg];
    while let Some(rid) = reg_stack.pop() {
        let bbs = module.region_blocks(rid).to_vec();
        for bb_id in bbs {
            let orig = module.collect_block_insts(bb_id);
            let mut kept = Vec::with_capacity(orig.len());
            for inst in orig {
                if let HlOp::PromiseCreate { expr_hint, body } = inst.op
                    && uses.get(&first_result_val(&inst)).copied().unwrap_or(0) == 0
                    && is_pure_promise_region(module, expr_hint, body)
                {
                    continue;
                }
                for child in inst.op.child_regions() {
                    reg_stack.push(child);
                }
                kept.push(inst.id);
            }
            module.set_block_insts(bb_id, kept);
        }
    }
}
