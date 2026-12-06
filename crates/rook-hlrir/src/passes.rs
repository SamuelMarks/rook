// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! High-Level R IR optimization passes (`rook-hlrir::passes`).
//!
//! Implements Phase 6.3's four `Verified<HlModule> -> RookResult<Verified<HlModule>>` passes:
//! 1. [`fuse_elementals`]: Producer-consumer `hlrir.elemental` loop fusion (`a + b * c`,
//!    `sqrt(x * x + y * y)`) eliminating intermediate heap vector allocations.
//! 2. [`inline_and_elide_promises`]: Intraprocedural and interprocedural pure promise inlining
//!    and dead `hlrir.promise.create` elimination.
//! 3. [`elide_cow_copies`]: Functional-to-in-place Copy-On-Modify (`COW`) elision across
//!    straight-line code and loop-carried `hlrir.scf.for` / `hlrir.scf.while` `iter_args`.
//! 4. [`fold_constants_and_propagate_facts`]: Scalar constant folding (preserving `NA_real_`
//!    payload `1954` and checked `NA_integer_` overflow), constant `scf.if` folding, shape
//!    inference (`compact_seq`, `transpose`, `matmul`), and `GuaranteedNoNa` propagation.
//! 5. [`promote_scalar_loop_accumulators`]: Unboxed scalar (`f64`/`i32`) `hlrir.scf.for`
//!    loop-accumulator promotion and `GuaranteedNoNa` propagation across scalar `Add`/`Sub`/`Mul`.
//! 6. [`scalarize_small_vectors`]: Constant small-trip (`<= 4`) `hlrir.scf.for` unrolling and
//!    non-escaping small-vector (`k <= 8`) Scalar Replacement of Aggregates (`SROA`).

use crate::ir::{
    HlArithOp, HlBlockParam, HlCallee, HlInst, HlMathOp, HlModule, HlOp, HlScalar, HlType,
    HlUnaryOp, ValId,
};
use crate::verify::verify_hlrir;
use rook_core::{
    BlockId, DimExtent, FuncId, InstId, RDouble, RInteger, RLogical, RegionId, SymbolId,
    Unverified, Verified,
};
use rook_error::RookResult;
use rook_sema::{CowState, NaState, ObjectState, RDataType, ShapeDims, ShapeState};
use std::collections::{BTreeMap, BTreeSet};

/// Runs the standard `HLRIR` high-level optimization pipeline (`fold` -> `promises` -> `fusion` -> `fold` -> `scalar_accum` -> `cow`).
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Optimized and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates any post-pass [`crate::verify::HlVerifier`] error.
pub fn optimize_hlrir(verified: Verified<HlModule>) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    fold_in_module(&mut module);
    inline_promises_in_module(&mut module);
    fuse_elementals_in_module(&mut module);
    fold_in_module(&mut module);
    promote_scalar_accumulators_in_module(&mut module);
    elide_cow_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Returns the first SSA result [`ValId`] of a single-result verified instruction.
///
/// # Arguments
/// * `inst` - Verified single-result [`HlInst`].
///
/// # Returns
/// Primary result [`ValId`].
fn first_result_val(inst: &HlInst) -> ValId {
    inst.results.first().map_or(ValId::MIN, |(v, _)| *v)
}

/// Counts total SSA operand references for every [`ValId`] across `func_body` and all nested regions.
///
/// # Arguments
/// * `module` - Verified [`HlModule`].
/// * `func_body` - Root [`RegionId`] to traverse.
///
/// # Returns
/// Map `ValId -> use_count`.
fn count_uses_in_region_tree(module: &HlModule, func_body: RegionId) -> BTreeMap<ValId, usize> {
    let mut counts: BTreeMap<ValId, usize> = BTreeMap::new();
    let mut reg_stack = vec![func_body];
    while let Some(rid) = reg_stack.pop() {
        for &bb_id in module.region_blocks(rid) {
            for inst in module.collect_block_insts(bb_id) {
                for v in inst.op.direct_operands() {
                    let entry = counts.entry(v).or_insert(0);
                    *entry = entry.saturating_add(1);
                }
                for child_r in inst.op.child_regions() {
                    reg_stack.push(child_r);
                }
            }
        }
    }
    counts
}

/// Resolves transitive `subst` mappings on a single [`ValId`].
///
/// # Arguments
/// * `v` - Mutable [`ValId`].
/// * `subst` - Acyclic substitution table.
fn map_val(v: &mut ValId, subst: &BTreeMap<ValId, ValId>) {
    while let Some(&nv) = subst.get(v) {
        *v = nv;
    }
}

/// Resolves transitive `subst` mappings across a slice of [`ValId`]s.
///
/// # Arguments
/// * `list` - Mutable [`ValId`] slice.
/// * `subst` - Acyclic substitution table.
fn map_val_slice(list: &mut [ValId], subst: &BTreeMap<ValId, ValId>) {
    for x in list {
        map_val(x, subst);
    }
}

/// Rewrites operand [`ValId`]s inside `op` according to `subst`.
///
/// # Arguments
/// * `op` - Mutable [`HlOp`] to update.
/// * `subst` - Substitution map `old_val -> new_val`.
fn substitute_operands(op: &mut HlOp, subst: &BTreeMap<ValId, ValId>) {
    match op {
        HlOp::ConstScalar(_)
        | HlOp::ConstVec { .. }
        | HlOp::PromiseCreate { .. }
        | HlOp::EnvAlloc => {}
        HlOp::CompactSeq { start: a, end: b }
        | HlOp::ElemAt { base: a, index: b }
        | HlOp::Arith { lhs: a, rhs: b, .. }
        | HlOp::MatMul { lhs: a, rhs: b }
        | HlOp::EnvStore {
            env: a, value: b, ..
        } => {
            map_val(a, subst);
            map_val(b, subst);
        }
        HlOp::Unary { input: a, .. }
        | HlOp::Math { input: a, .. }
        | HlOp::Reduce { input: a, .. }
        | HlOp::Transpose { input: a }
        | HlOp::PromiseForce { promise: a }
        | HlOp::EnvLoad { env: a, .. }
        | HlOp::ScfIf { cond: a, .. }
        | HlOp::Return { value: a } => map_val(a, subst),
        HlOp::Elemental { inputs: list, .. }
        | HlOp::ClosureCreate { captures: list, .. }
        | HlOp::DispatchS3 { args: list, .. }
        | HlOp::ScfWhile {
            init_args: list, ..
        }
        | HlOp::Yield { values: list }
        | HlOp::Br { args: list, .. } => map_val_slice(list, subst),
        HlOp::Subset { base, indices, .. } => {
            map_val(base, subst);
            map_val_slice(indices, subst);
        }
        HlOp::Subassign {
            base,
            indices,
            value,
            ..
        } => {
            map_val(base, subst);
            map_val_slice(indices, subst);
            map_val(value, subst);
        }
        HlOp::Call { callee, args } => {
            if let HlCallee::Indirect(fv) = callee {
                map_val(fv, subst);
            }
            map_val_slice(args, subst);
        }
        HlOp::ScfFor {
            lower,
            upper,
            iter_args,
            ..
        } => {
            map_val(lower, subst);
            map_val(upper, subst);
            map_val_slice(iter_args, subst);
        }
        HlOp::Condition { cond, args } => {
            map_val(cond, subst);
            map_val_slice(args, subst);
        }
        HlOp::CondBr {
            cond,
            then_args,
            else_args,
            ..
        } => {
            map_val(cond, subst);
            map_val_slice(then_args, subst);
            map_val_slice(else_args, subst);
        }
    }
}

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
fn fuse_elementals_in_module(module: &mut HlModule) {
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
fn inline_promises_in_module(module: &mut HlModule) {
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
fn elide_cow_in_module(module: &mut HlModule) {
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

/// Folds scalar constants (preserving `NA_real_` `1954` and checked `i32` overflow), folds constant
/// `hlrir.scf.if` branches, and propagates static shapes and `GuaranteedNoNa` facts.
///
/// # Arguments
/// * `verified` - Input [`Verified<HlModule>`].
///
/// # Returns
/// Folded and re-verified [`Verified<HlModule>`].
///
/// # Errors
/// Propagates post-pass verification errors.
pub fn fold_constants_and_propagate_facts(
    verified: Verified<HlModule>,
) -> RookResult<Verified<HlModule>> {
    let mut module = verified.into_inner();
    fold_in_module(&mut module);
    verify_hlrir(Unverified::new(module))
}

/// Runs constant folding, shape inference, and `GuaranteedNoNa` propagation in-place across `module`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
fn fold_in_module(module: &mut HlModule) {
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        let mut consts = BTreeMap::new();
        let mut types = BTreeMap::new();
        let mut subst = BTreeMap::new();
        fold_region(module, root_reg, &mut consts, &mut types, &mut subst);
    }
}

/// Recursively folds constants and refines result types across `reg_id`.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `consts` - Known scalar constant table `ValId -> HlScalar`.
/// * `types` - Known SSA [`HlType`] table `ValId -> HlType`.
/// * `subst` - Function-wide SSA substitution map from folded `scf.if` results.
fn fold_region(
    module: &mut HlModule,
    reg_id: RegionId,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        for p in module.block_params(bb_id) {
            types.insert(p.val, p.ty.clone());
        }
        let orig = module.collect_block_insts(bb_id);
        let mut updated_insts = Vec::with_capacity(orig.len());

        for mut inst in orig {
            substitute_operands(&mut inst.op, subst);
            if let HlOp::ScfIf {
                cond,
                then_region,
                else_region,
            } = inst.op
                && let Some(HlScalar::Logical(RLogical::True | RLogical::False)) =
                    consts.get(&cond).copied()
            {
                let chosen = if consts.get(&cond) == Some(&HlScalar::Logical(RLogical::True)) {
                    then_region
                } else {
                    else_region
                };
                if let Some(inlined) =
                    try_inline_const_scf_if(module, chosen, &inst.results, subst, consts, types)
                {
                    updated_insts.extend(inlined);
                    continue;
                }
            }

            if let Some(folded_scalar) = try_fold_scalar_op(&inst.op, consts) {
                let (dt, na) = folded_scalar.lattice_type_and_na();
                inst.op = HlOp::ConstScalar(folded_scalar);
                let _ = inst
                    .results
                    .first_mut()
                    .map(|(_, rty)| *rty = HlType::scalar_tensor(dt, na));
            } else {
                refine_inst_types_and_children(module, &mut inst, consts, types, subst);
            }

            if let HlOp::ConstScalar(s) = inst.op {
                consts.insert(first_result_val(&inst), s);
            }
            for (rv, rty) in &inst.results {
                types.insert(*rv, rty.clone());
            }
            let iid = inst.id;
            module.update_inst(iid, |slot| *slot = inst);
            updated_insts.push(iid);
        }
        module.set_block_insts(bb_id, updated_insts);
    }
}

/// Inlines the selected arm of a constant-condition `hlrir.scf.if` when single-block.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `chosen_reg` - Taken branch [`RegionId`].
/// * `if_results` - `(ValId, HlType)` results of the `ScfIf`.
/// * `subst` - Function-wide value substitution map.
/// * `consts` - Scalar constant map.
/// * `types` - SSA type map.
///
/// # Returns
/// `Some(inlined_inst_ids)` when single-block, else `None`.
fn try_inline_const_scf_if(
    module: &mut HlModule,
    chosen_reg: RegionId,
    if_results: &[(ValId, HlType)],
    subst: &mut BTreeMap<ValId, ValId>,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
) -> Option<Vec<InstId>> {
    fold_region(module, chosen_reg, consts, types, subst);
    let [only_bb] = module.region_blocks(chosen_reg) else {
        return None;
    };
    let mut inlined = Vec::new();
    for binst in module.collect_block_insts(*only_bb) {
        if let HlOp::Yield { values } = &binst.op {
            for ((out_v, _), &yv) in if_results.iter().zip(values.iter()) {
                let mut resolved = yv;
                map_val(&mut resolved, subst);
                subst.insert(*out_v, resolved);
            }
        } else {
            inlined.push(binst.id);
        }
    }
    Some(inlined)
}

/// Evaluates compile-time scalar folding for `Unary`, `Arith`, and `Math` operations.
///
/// # Arguments
/// * `op` - Candidate [`HlOp`].
/// * `consts` - Known scalar constants.
///
/// # Returns
/// `Some(HlScalar)` when foldable at compile time, otherwise `None`.
fn try_fold_scalar_op(op: &HlOp, consts: &BTreeMap<ValId, HlScalar>) -> Option<HlScalar> {
    if let HlOp::Unary { op: uop, input } = op {
        fold_unary_scalar(*uop, *consts.get(input)?)
    } else if let HlOp::Arith { op: aop, lhs, rhs } = op {
        fold_binary_scalar(*aop, *consts.get(lhs)?, *consts.get(rhs)?)
    } else if let HlOp::Math { op: mop, input } = op {
        fold_math_scalar(*mop, *consts.get(input)?)
    } else {
        None
    }
}

/// Folds unary scalar constants (`+`, `-`, `!`).
///
/// # Arguments
/// * `op` - [`HlUnaryOp`].
/// * `val` - Input [`HlScalar`].
///
/// # Returns
/// `Some(HlScalar)` when foldable.
fn fold_unary_scalar(op: HlUnaryOp, val: HlScalar) -> Option<HlScalar> {
    match (op, val) {
        (HlUnaryOp::Plus, HlScalar::Int(i)) => Some(HlScalar::Int(i)),
        (HlUnaryOp::Plus, HlScalar::Double(d)) => Some(HlScalar::Double(d)),
        (HlUnaryOp::Plus, HlScalar::Logical(l)) => Some(HlScalar::Int(l.to_r_integer())),
        (HlUnaryOp::Neg, HlScalar::Int(i)) => Some(HlScalar::Int(i.r_neg())),
        (HlUnaryOp::Neg, HlScalar::Double(d)) => Some(HlScalar::Double(d.r_neg())),
        (HlUnaryOp::Not, HlScalar::Logical(l)) => Some(HlScalar::Logical(l.kleene_not())),
        (HlUnaryOp::Not, HlScalar::Int(i)) => {
            Some(HlScalar::Logical(i.to_r_logical().kleene_not()))
        }
        _ => None,
    }
}

/// Folds binary scalar constants (`+`, `-`, `*`, `/`, `%/%`, `%%`, comparisons, Kleene `&`/`|`).
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `lhs` - Left [`HlScalar`].
/// * `rhs` - Right [`HlScalar`].
///
/// # Returns
/// `Some(HlScalar)` when foldable.
fn fold_binary_scalar(op: HlArithOp, lhs: HlScalar, rhs: HlScalar) -> Option<HlScalar> {
    match (lhs, rhs) {
        (HlScalar::Int(a), HlScalar::Int(b)) => fold_int_pair(op, a, b),
        (HlScalar::Double(a), HlScalar::Double(b)) => fold_double_pair(op, a, b),
        (HlScalar::Int(a), HlScalar::Double(b)) => fold_double_pair(op, a.to_r_double(), b),
        (HlScalar::Double(a), HlScalar::Int(b)) => fold_double_pair(op, a, b.to_r_double()),
        (HlScalar::Logical(a), HlScalar::Logical(b)) => {
            if op == HlArithOp::And {
                Some(HlScalar::Logical(a.kleene_and(b)))
            } else if op == HlArithOp::Or {
                Some(HlScalar::Logical(a.kleene_or(b)))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Folds binary operations over two [`RInteger`] scalars (with checked `NA_integer_` overflow).
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `a` - Left [`RInteger`].
/// * `b` - Right [`RInteger`].
///
/// # Returns
/// `Some(HlScalar)` when supported.
fn fold_int_pair(op: HlArithOp, a: RInteger, b: RInteger) -> Option<HlScalar> {
    match op {
        HlArithOp::Add => Some(HlScalar::Int(a.checked_r_add(b).0)),
        HlArithOp::Sub => Some(HlScalar::Int(a.checked_r_sub(b).0)),
        HlArithOp::Mul => Some(HlScalar::Int(a.checked_r_mul(b).0)),
        HlArithOp::Div => Some(HlScalar::Double(a.to_r_double().r_div(b.to_r_double()))),
        HlArithOp::IntDiv => Some(HlScalar::Int(a.r_div_floor(b))),
        HlArithOp::Modulo => Some(HlScalar::Int(a.r_mod_floor(b))),
        HlArithOp::Eq => Some(fold_int_cmp(a, b, |x, y| x == y)),
        HlArithOp::Ne => Some(fold_int_cmp(a, b, |x, y| x != y)),
        HlArithOp::Lt => Some(fold_int_cmp(a, b, |x, y| x < y)),
        HlArithOp::Le => Some(fold_int_cmp(a, b, |x, y| x <= y)),
        HlArithOp::Gt => Some(fold_int_cmp(a, b, |x, y| x > y)),
        HlArithOp::Ge => Some(fold_int_cmp(a, b, |x, y| x >= y)),
        HlArithOp::Pow | HlArithOp::And | HlArithOp::Or => None,
    }
}

/// Evaluates an `RInteger` relational predicate, yielding `RLogical::Na` if either operand is `NA_integer_`.
///
/// # Arguments
/// * `a` - Left [`RInteger`].
/// * `b` - Right [`RInteger`].
/// * `pred` - Finite `i32` comparison function pointer.
///
/// # Returns
/// [`HlScalar::Logical`].
fn fold_int_cmp(a: RInteger, b: RInteger, pred: fn(i32, i32) -> bool) -> HlScalar {
    let (Some(fa), Some(fb)) = (a.to_finite_i32(), b.to_finite_i32()) else {
        return HlScalar::Logical(RLogical::Na);
    };
    HlScalar::Logical(RLogical::from_bool(pred(fa, fb)))
}

/// Folds binary operations over two [`RDouble`] scalars (preserving `NA_real_` `1954` > `NaN`).
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `a` - Left [`RDouble`].
/// * `b` - Right [`RDouble`].
///
/// # Returns
/// `Some(HlScalar)` when supported.
fn fold_double_pair(op: HlArithOp, a: RDouble, b: RDouble) -> Option<HlScalar> {
    match op {
        HlArithOp::Add => Some(HlScalar::Double(a.r_add(b))),
        HlArithOp::Sub => Some(HlScalar::Double(a.r_sub(b))),
        HlArithOp::Mul => Some(HlScalar::Double(a.r_mul(b))),
        HlArithOp::Div => Some(HlScalar::Double(a.r_div(b))),
        HlArithOp::Pow
        | HlArithOp::IntDiv
        | HlArithOp::Modulo
        | HlArithOp::Eq
        | HlArithOp::Ne
        | HlArithOp::Lt
        | HlArithOp::Le
        | HlArithOp::Gt
        | HlArithOp::Ge
        | HlArithOp::And
        | HlArithOp::Or => None,
    }
}

/// Folds unary math intrinsics (`sqrt`, `abs`, `sin`, `cos`, `exp`, `log`, `floor`, `ceiling`, `trunc`) on constant scalars.
///
/// # Arguments
/// * `op` - [`HlMathOp`].
/// * `val` - Input [`HlScalar`].
///
/// # Returns
/// `Some(HlScalar::Double)` when foldable.
fn fold_math_scalar(op: HlMathOp, val: HlScalar) -> Option<HlScalar> {
    let d = match val {
        HlScalar::Double(d) => d,
        HlScalar::Int(i) => i.to_r_double(),
        HlScalar::Null
        | HlScalar::Logical(_)
        | HlScalar::Complex(_)
        | HlScalar::Str(_)
        | HlScalar::Raw(_) => return None,
    };
    if d.is_na_real() {
        return Some(HlScalar::Double(RDouble::NA));
    }
    if d.is_nan_not_na() {
        return Some(HlScalar::Double(RDouble::NAN));
    }
    let f = d.to_f64();
    let res = match op {
        HlMathOp::Sqrt => f.sqrt(),
        HlMathOp::Abs => f.abs(),
        HlMathOp::Sin => f.sin(),
        HlMathOp::Cos => f.cos(),
        HlMathOp::Exp => f.exp(),
        HlMathOp::Log => f.ln(),
        HlMathOp::Floor => f.floor(),
        HlMathOp::Ceiling => f.ceil(),
        HlMathOp::Trunc => f.trunc(),
    };
    Some(HlScalar::Double(RDouble::from_f64(res)))
}

/// Propagates refined `ShapeState` and `GuaranteedNoNa` facts across non-constant instructions
/// and recurses into nested regions.
///
/// # Arguments
/// * `module` - Mutable [`HlModule`].
/// * `inst` - Mutable [`HlInst`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
/// * `subst` - Function-wide SSA substitution map.
fn refine_inst_types_and_children(
    module: &mut HlModule,
    inst: &mut HlInst,
    consts: &mut BTreeMap<ValId, HlScalar>,
    types: &mut BTreeMap<ValId, HlType>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    for child in inst.op.child_regions() {
        fold_region(module, child, consts, types, subst);
    }

    if let HlOp::CompactSeq { start, end } = inst.op {
        if let (Some(HlScalar::Int(a)), Some(HlScalar::Int(b))) =
            (consts.get(&start), consts.get(&end))
            && let (Some(fa), Some(fb)) = (a.to_finite_i32(), b.to_finite_i32())
        {
            let diff = i64::from(fb).saturating_sub(i64::from(fa)).unsigned_abs();
            let len = diff.saturating_add(1);
            let _ = inst.results.first_mut().map(|(_, rty)| {
                let _ = rty.as_tensor_mut().map(|lat| {
                    lat.shape = ShapeState::KnownLen(DimExtent::new(len));
                    lat.na = NaState::GuaranteedNoNa;
                });
            });
        }
    } else if let HlOp::Transpose { input } = inst.op {
        if let Some(in_lat) = types.get(&input).and_then(HlType::as_tensor)
            && let ShapeState::KnownDims(dims) = &in_lat.shape
            && let [r, c] = dims.as_slice()
        {
            let na = in_lat.na;
            let transposed = ShapeState::KnownDims(ShapeDims::Rank2([*c, *r]));
            let _ = inst.results.first_mut().map(|(_, rty)| {
                let _ = rty.as_tensor_mut().map(|out_lat| {
                    out_lat.shape = transposed;
                    out_lat.na = na;
                });
            });
        }
    } else if let HlOp::Arith { op: aop, lhs, rhs } = inst.op {
        refine_scalar_arith_no_na(inst, aop, lhs, rhs, consts, types);
    } else if let HlOp::MatMul { lhs, rhs } = inst.op {
        refine_matmul_shape_and_na(inst, lhs, rhs, types);
    } else if let HlOp::Elemental {
        ref inputs, body, ..
    } = inst.op
    {
        let in_copy = inputs.clone();
        refine_elemental_shape_and_na(module, inst, &in_copy, body, types);
    }
}

/// Checks whether `val` is a finite scalar constant or an unclassed `GuaranteedNoNa` `Double` scalar.
///
/// # Arguments
/// * `val` - Operand [`ValId`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
///
/// # Returns
/// `Some(RDataType)` (`Double` or `Int`) when `val` cannot introduce `NA` or `NaN` in `Double` `+`/`-`/`*`.
fn finite_or_no_na_double_scalar_dt(
    val: ValId,
    consts: &BTreeMap<ValId, HlScalar>,
    types: &BTreeMap<ValId, HlType>,
) -> Option<RDataType> {
    if let Some(&sc) = consts.get(&val) {
        return match sc {
            HlScalar::Double(d) if !d.is_na_or_nan() && !d.is_infinite() => Some(RDataType::Double),
            HlScalar::Int(i) if !i.is_na() => Some(RDataType::Int),
            HlScalar::Null
            | HlScalar::Logical(_)
            | HlScalar::Int(_)
            | HlScalar::Double(_)
            | HlScalar::Complex(_)
            | HlScalar::Str(_)
            | HlScalar::Raw(_) => None,
        };
    }
    let lat = types.get(&val).and_then(HlType::as_tensor)?;
    (lat.data_type == RDataType::Double
        && matches!(lat.shape, ShapeState::Scalar)
        && lat.object == ObjectState::GuaranteedUnclassed
        && lat.na == NaState::GuaranteedNoNa)
        .then_some(RDataType::Double)
}

/// Propagates `ShapeState::Scalar`, `ObjectState::GuaranteedUnclassed`, and `NaState::GuaranteedNoNa`
/// across `HlOp::Arith` (`Add`, `Sub`, `Mul`) on finite constants or `GuaranteedNoNa` `Double` scalars.
///
/// # Arguments
/// * `inst` - Mutable `Arith` [`HlInst`].
/// * `aop` - Arithmetic opcode.
/// * `lhs` - Left operand [`ValId`].
/// * `rhs` - Right operand [`ValId`].
/// * `consts` - Known scalar constants.
/// * `types` - Known SSA types.
fn refine_scalar_arith_no_na(
    inst: &mut HlInst,
    aop: HlArithOp,
    lhs: ValId,
    rhs: ValId,
    consts: &BTreeMap<ValId, HlScalar>,
    types: &BTreeMap<ValId, HlType>,
) {
    if !matches!(aop, HlArithOp::Add | HlArithOp::Sub | HlArithOp::Mul) {
        return;
    }
    let (Some(ldt), Some(rdt)) = (
        finite_or_no_na_double_scalar_dt(lhs, consts, types),
        finite_or_no_na_double_scalar_dt(rhs, consts, types),
    ) else {
        return;
    };
    if ldt == RDataType::Double || rdt == RDataType::Double {
        let _ = inst.results.first_mut().map(|(_, rty)| {
            *rty = HlType::scalar_tensor(RDataType::Double, NaState::GuaranteedNoNa);
        });
    }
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
fn promote_scalar_accumulators_in_module(module: &mut HlModule) {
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

/// Refines `hlrir.matmul` output shape (`[M, K] x [K, N] -> [M, N]`).
///
/// # Arguments
/// * `inst` - Mutable `MatMul` [`HlInst`].
/// * `lhs` - LHS [`ValId`].
/// * `rhs` - RHS [`ValId`].
/// * `types` - Known SSA types.
fn refine_matmul_shape_and_na(
    inst: &mut HlInst,
    lhs: ValId,
    rhs: ValId,
    types: &BTreeMap<ValId, HlType>,
) {
    if let Some((ll, rl)) = types
        .get(&lhs)
        .and_then(HlType::as_tensor)
        .zip(types.get(&rhs).and_then(HlType::as_tensor))
        && let (ShapeState::KnownDims(ld), ShapeState::KnownDims(rd)) = (&ll.shape, &rl.shape)
        && let ([m, k1], [k2, n]) = (ld.as_slice(), rd.as_slice())
        && k1 == k2
    {
        let prod_shape = ShapeState::KnownDims(ShapeDims::Rank2([*m, *n]));
        let _ = inst.results.first_mut().map(|(_, rty)| {
            let _ = rty
                .as_tensor_mut()
                .map(|out_lat| out_lat.shape = prod_shape);
        });
    }
}

/// Propagates recycled shape and `GuaranteedNoNa` from elemental inputs and body yield onto `inst`.
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `inst` - Mutable `Elemental` [`HlInst`].
/// * `inputs` - Input [`ValId`]s.
/// * `body` - Elemental [`RegionId`].
/// * `types` - Known SSA types.
fn refine_elemental_shape_and_na(
    module: &HlModule,
    inst: &mut HlInst,
    inputs: &[ValId],
    body: RegionId,
    types: &BTreeMap<ValId, HlType>,
) {
    let mut acc_shape: Option<ShapeState> = None;
    let mut all_inputs_no_na = !inputs.is_empty();
    for &iv in inputs {
        let _ = types.get(&iv).and_then(HlType::as_tensor).map(|ilat| {
            acc_shape = Some(acc_shape.clone().map_or_else(
                || ilat.shape.clone(),
                |prev| prev.recycle_binary(&ilat.shape),
            ));
            if ilat.na != NaState::GuaranteedNoNa {
                all_inputs_no_na = false;
            }
        });
    }

    let body_preserve_no_na = elemental_body_preserves_no_na(module, body);
    let _ = inst.results.first_mut().map(|(_, rty)| {
        let _ = rty.as_tensor_mut().map(|out_lat| {
            if let Some(s) = acc_shape {
                out_lat.shape = s;
            }
            if all_inputs_no_na
                && body_preserve_no_na
                && out_lat.object == ObjectState::GuaranteedUnclassed
            {
                out_lat.na = NaState::GuaranteedNoNa;
            }
        });
    });
}

/// Checks whether an `hlrir.elemental` body only uses operations that preserve `GuaranteedNoNa`
/// on `double` (`+`, `-`, `*`, `abs`, `exp`, `floor`, `ceiling`, `trunc`).
///
/// # Arguments
/// * `module` - [`HlModule`].
/// * `body` - Elemental [`RegionId`].
///
/// # Returns
/// `true` if `GuaranteedNoNa` is preserved unconditionally.
fn elemental_body_preserves_no_na(module: &HlModule, body: RegionId) -> bool {
    for &bb_id in module.region_blocks(body) {
        for inst in module.collect_block_insts(bb_id) {
            let op = &inst.op;
            if let HlOp::ConstScalar(s) = op {
                if s.lattice_type_and_na().1 != NaState::GuaranteedNoNa {
                    return false;
                }
            } else if let HlOp::Arith { op: aop, .. } = op {
                if matches!(aop, HlArithOp::Div | HlArithOp::IntDiv | HlArithOp::Modulo) {
                    return false;
                }
            } else if let HlOp::Math { op: mop, .. } = op {
                if matches!(
                    mop,
                    HlMathOp::Sqrt | HlMathOp::Log | HlMathOp::Sin | HlMathOp::Cos
                ) {
                    return false;
                }
            } else if !matches!(
                op,
                HlOp::ElemAt { .. } | HlOp::Unary { .. } | HlOp::Yield { .. }
            ) {
                return false;
            }
        }
    }
    true
}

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
                let unrolled =
                    expand_unrolled_scf_for(module, &inst, (lo, hi), &ia_copy, body, consts, subst);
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
/// * `iter_args` - Initial `iter_args` [`ValId`]s.
/// * `body` - Single-block loop body [`RegionId`].
/// * `consts` - Known finite `i32` constants.
/// * `subst` - Function-wide SSA substitution map.
///
/// # Returns
/// Emitted [`InstId`] sequence replacing `for_inst`.
fn expand_unrolled_scf_for(
    module: &mut HlModule,
    for_inst: &HlInst,
    bounds: (i32, i32),
    iter_args: &[ValId],
    body: RegionId,
    consts: &mut BTreeMap<ValId, i32>,
    subst: &mut BTreeMap<ValId, ValId>,
) -> Vec<InstId> {
    let (lo, hi) = bounds;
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
            let valid = indices.as_slice().first().is_some_and(|&iv| {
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
                && indices.as_slice().first().is_some_and(|&iv| {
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
