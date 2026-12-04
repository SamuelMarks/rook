// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Copy-On-Modify (`COW`) reference-count and loop-invariant bounds optimization passes (`rook-rir::cow_opt`).
//!
//! Performs three sound, semantics-preserving transformations on [`rook_core::Verified<RirModule>`]:
//! 1. **Loop-Invariant `VecLen` Hoisting ([`hoist_invariant_vec_len_and_bounds`])**: Hoists
//!    loop-invariant `rir.vec_len` queries out of `rir.scf.for` bodies into enclosing preheader
//!    blocks so LLVM's `LoopVectorize` and `IndVarSimplify` see invariant trip counts cleanly.
//! 2. **Single-Owner `EnsureUnique` Elision**: Eliminates `rir.ensure_unique %v` when `%v` is
//!    statically proven `CowState::UniqueOwned` (`refcount == 1`) and has only that single SSA use.
//! 3. **Loop-Invariant & Balanced Borrow `Retain`/`Release` Elision**: Eliminates matched
//!    `rir.retain %v` / `rir.release %v` pairs within a basic block (including inside
//!    `rir.scf.for` / `rir.scf.while` bodies for loop-invariant borrows) whenever no intervening
//!    instruction mutates `%v` in place or passes `%v` to an escaping call.

use crate::ir::{RirInst, RirModule, RirOp, RirType, ValId};
use crate::verify::verify_rir;
use rook_core::{BlockId, InstId, RegionId, Unverified, Verified};
use rook_error::RookResult;
use rook_hlrir::HlCallee;
use rook_sema::CowState;
use std::collections::{BTreeMap, BTreeSet};

/// Runs the full `RIR` optimization pipeline (`hoist_invariant_vec_len_and_bounds` -> `elide_redundant_rc`) on `verified`.
///
/// # Arguments
/// * `verified` - Input [`Verified<RirModule>`].
///
/// # Returns
/// Optimized and re-verified [`Verified<RirModule>`].
///
/// # Errors
/// Propagates post-pass [`verify_rir`] errors.
pub fn optimize_rir(verified: Verified<RirModule>) -> RookResult<Verified<RirModule>> {
    hoist_invariant_vec_len_and_bounds(verified).and_then(elide_redundant_rc)
}

/// Hoists loop-invariant `rir.vec_len` queries out of `rir.scf.for` bodies into preheader blocks.
///
/// # Arguments
/// * `verified` - Input [`Verified<RirModule>`].
///
/// # Returns
/// Hoisted and re-verified [`Verified<RirModule>`].
///
/// # Errors
/// Propagates post-pass [`verify_rir`] errors.
pub fn hoist_invariant_vec_len_and_bounds(
    verified: Verified<RirModule>,
) -> RookResult<Verified<RirModule>> {
    let mut module = verified.into_inner();
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    let empty_defs = BTreeSet::new();
    for root_reg in func_bodies {
        hoist_vec_len_in_region(&mut module, root_reg, &empty_defs);
    }
    verify_rir(Unverified::new(module))
}

/// Recursively hoists loop-invariant `RirOp::VecLen` instructions from `RirOp::ScfFor` entry blocks
/// into enclosing preheaders whenever the queried vector dominates the loop.
///
/// # Arguments
/// * `module` - Mutable [`RirModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `outer_defs` - [`ValId`]s dominating `reg_id`.
fn hoist_vec_len_in_region(module: &mut RirModule, reg_id: RegionId, outer_defs: &BTreeSet<ValId>) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        let mut dom_defs = outer_defs.clone();
        for p in module.block_params(bb_id) {
            dom_defs.insert(p.val);
        }
        let orig = module.collect_block_insts(bb_id);
        let mut rewritten = Vec::with_capacity(orig.len());
        for inst in orig {
            for child in inst.op.child_regions() {
                let mut child_outer = dom_defs.clone();
                let child_entry = module
                    .region_blocks(child)
                    .first()
                    .copied()
                    .unwrap_or(BlockId::MIN);
                for cp in module.block_params(child_entry) {
                    child_outer.insert(cp.val);
                }
                hoist_vec_len_in_region(module, child, &child_outer);
            }
            if let RirOp::ScfFor { body, .. } = inst.op {
                let entry_bb = module
                    .region_blocks(body)
                    .first()
                    .copied()
                    .unwrap_or(BlockId::MIN);
                let body_insts = module.collect_block_insts(entry_bb);
                let mut hoisted = Vec::new();
                let mut kept = Vec::with_capacity(body_insts.len());
                for binst in body_insts {
                    if let RirOp::VecLen { input } = binst.op
                        && dom_defs.contains(&input)
                    {
                        for (rv, _) in &binst.results {
                            dom_defs.insert(*rv);
                        }
                        hoisted.push(binst.id);
                    } else {
                        kept.push(binst.id);
                    }
                }
                if !hoisted.is_empty() {
                    module.set_block_insts(entry_bb, kept);
                    rewritten.extend(hoisted);
                }
            }
            for (rv, _) in &inst.results {
                dom_defs.insert(*rv);
            }
            rewritten.push(inst.id);
        }
        module.set_block_insts(bb_id, rewritten);
    }
}

/// Elides redundant `rir.ensure_unique` checks on unique single-use descriptors and eliminates
/// balanced borrow `rir.retain` / `rir.release` pairs across blocks and loops.
///
/// # Arguments
/// * `verified` - Input [`Verified<RirModule>`].
///
/// # Returns
/// Optimized and re-verified [`Verified<RirModule>`].
///
/// # Errors
/// Propagates post-pass [`verify_rir`] errors.
pub fn elide_redundant_rc(verified: Verified<RirModule>) -> RookResult<Verified<RirModule>> {
    let mut module = verified.into_inner();
    let func_bodies: Vec<RegionId> = module.funcs.iter().map(|f| f.body).collect();
    for root_reg in func_bodies {
        elide_unique_checks_in_tree(&mut module, root_reg);
        elide_balanced_borrows_in_tree(&mut module, root_reg);
    }
    verify_rir(Unverified::new(module))
}

/// Elides `rir.ensure_unique %in` when `%in` has `CowState::UniqueOwned` and single SSA use.
///
/// # Arguments
/// * `module` - Mutable [`RirModule`].
/// * `root_reg` - Function root [`RegionId`].
fn elide_unique_checks_in_tree(module: &mut RirModule, root_reg: RegionId) {
    let (types, uses) = collect_types_and_uses(module, root_reg);
    let mut subst: BTreeMap<ValId, ValId> = BTreeMap::new();
    rewrite_unique_in_region(module, root_reg, &types, &uses, &mut subst);
}

/// Recursively rewrites `EnsureUnique` instructions across `reg_id` and its child regions.
///
/// # Arguments
/// * `module` - Mutable [`RirModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `types` - Function-wide `ValId -> RirType` map.
/// * `uses` - Function-wide SSA use counts.
/// * `subst` - Value substitution map.
fn rewrite_unique_in_region(
    module: &mut RirModule,
    reg_id: RegionId,
    types: &BTreeMap<ValId, RirType>,
    uses: &BTreeMap<ValId, usize>,
    subst: &mut BTreeMap<ValId, ValId>,
) {
    let bbs = module.region_blocks(reg_id).to_vec();
    for bb_id in bbs {
        let orig = module.collect_block_insts(bb_id);
        let mut kept = Vec::with_capacity(orig.len());
        for mut inst in orig {
            substitute_op(&mut inst.op, subst);
            if let RirOp::EnsureUnique { input } = inst.op
                && types
                    .get(&input)
                    .and_then(RirType::as_vec_box)
                    .is_some_and(|m| m.cow == CowState::UniqueOwned)
                && uses.get(&input).copied().unwrap_or(0) == 1
            {
                let out_v = inst.results.first().map_or(ValId::MIN, |p| p.0);
                subst.insert(out_v, input);
                continue;
            }
            for child in inst.op.child_regions() {
                rewrite_unique_in_region(module, child, types, uses, subst);
            }
            let iid = inst.id;
            let updated_op = inst.op;
            let _ = module.inst_mut(iid).map(|slot| slot.op = updated_op);
            kept.push(iid);
        }
        module.set_block_insts(bb_id, kept);
    }
}

/// Elides balanced `rir.retain %v` / `rir.release %v` borrow pairs across all blocks in `root_reg`.
///
/// # Arguments
/// * `module` - Mutable [`RirModule`].
/// * `root_reg` - Function root [`RegionId`].
fn elide_balanced_borrows_in_tree(module: &mut RirModule, root_reg: RegionId) {
    let mut stack = vec![root_reg];
    while let Some(rid) = stack.pop() {
        let bbs = module.region_blocks(rid).to_vec();
        for bb_id in bbs {
            let insts = module.collect_block_insts(bb_id);
            for inst in &insts {
                for child in inst.op.child_regions() {
                    stack.push(child);
                }
            }
            let filtered = elide_borrows_in_block(&insts);
            module.set_block_insts(bb_id, filtered);
        }
    }
}

/// Removes matched `(rir.retain %v, rir.release %v)` pairs in `insts` when `%v` is neither
/// mutated nor passed to an arbitrary call between the pair.
///
/// # Arguments
/// * `insts` - Ordered block instructions.
///
/// # Returns
/// Filtered `Vec<InstId>` schedule.
fn elide_borrows_in_block(insts: &[RirInst]) -> Vec<InstId> {
    let mut active_retains: BTreeMap<ValId, Vec<InstId>> = BTreeMap::new();
    let mut drop_ids: BTreeSet<InstId> = BTreeSet::new();

    for inst in insts {
        if let RirOp::Retain { value } = &inst.op {
            active_retains.entry(*value).or_default().push(inst.id);
        } else if let RirOp::Release { value } = &inst.op {
            if let Some(ret_id) = active_retains.get_mut(value).and_then(Vec::pop) {
                drop_ids.insert(ret_id);
                drop_ids.insert(inst.id);
            }
        } else {
            for invalidated in invalidated_borrows_for_op(&inst.op) {
                active_retains.remove(&invalidated);
            }
        }
    }

    insts
        .iter()
        .map(|i| i.id)
        .filter(|id| !drop_ids.contains(id))
        .collect()
}

/// Returns [`ValId`]s whose open borrow `Retain` cannot be elided across `op`.
///
/// # Arguments
/// * `op` - Intervening [`RirOp`].
///
/// # Returns
/// Invalidated [`ValId`] list.
fn invalidated_borrows_for_op(op: &RirOp) -> Vec<ValId> {
    if let RirOp::EnsureUnique { input } = op {
        vec![*input]
    } else if let RirOp::VecStoreUnboxed { base, .. } | RirOp::Subassign { base, .. } = op {
        vec![*base]
    } else if let RirOp::Call { callee, args } = op {
        let mut out = args.clone();
        if let HlCallee::Indirect(fv) = callee {
            out.push(*fv);
        }
        out
    } else if let RirOp::DispatchS3 { args, .. } = op {
        args.clone()
    } else if let RirOp::EnvStore { value, .. } = op {
        vec![*value]
    } else {
        Vec::new()
    }
}

/// Collects `ValId -> RirType` and total operand use counts across `root_reg` and its children.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `root_reg` - Root [`RegionId`].
///
/// # Returns
/// `(types, use_counts)` maps.
fn collect_types_and_uses(
    module: &RirModule,
    root_reg: RegionId,
) -> (BTreeMap<ValId, RirType>, BTreeMap<ValId, usize>) {
    let mut types = BTreeMap::new();
    let mut uses: BTreeMap<ValId, usize> = BTreeMap::new();
    let mut stack = vec![root_reg];
    while let Some(rid) = stack.pop() {
        for &bb_id in module.region_blocks(rid) {
            for p in module.block_params(bb_id) {
                types.insert(p.val, p.ty);
            }
            for inst in module.collect_block_insts(bb_id) {
                for (rv, rty) in &inst.results {
                    types.insert(*rv, *rty);
                }
                for op_v in inst.op.direct_operands() {
                    let slot = uses.entry(op_v).or_insert(0);
                    *slot = slot.saturating_add(1);
                }
                for child in inst.op.child_regions() {
                    stack.push(child);
                }
            }
        }
    }
    (types, uses)
}

/// Replaces `*v` with `subst[v]` if present.
///
/// # Arguments
/// * `v` - Mutable [`ValId`].
/// * `subst` - Substitution map.
fn map_val(v: &mut ValId, subst: &BTreeMap<ValId, ValId>) {
    if let Some(&rep) = subst.get(v) {
        *v = rep;
    }
}

/// Replaces every [`ValId`] in `vs` using `subst`.
///
/// # Arguments
/// * `vs` - Mutable [`ValId`] slice.
/// * `subst` - Substitution map.
fn map_vals(vs: &mut [ValId], subst: &BTreeMap<ValId, ValId>) {
    for v in vs {
        map_val(v, subst);
    }
}

/// Applies SSA value substitutions `subst` in-place on all direct operands of `op`.
///
/// # Arguments
/// * `op` - Mutable [`RirOp`].
/// * `subst` - Value substitution map.
fn substitute_op(op: &mut RirOp, subst: &BTreeMap<ValId, ValId>) {
    if subst.is_empty() {
        return;
    }
    match op {
        RirOp::ConstScalar(_)
        | RirOp::ConstIndex(_)
        | RirOp::ConstI1(_)
        | RirOp::ConstI32(_)
        | RirOp::ConstF64(_)
        | RirOp::ConstVec { .. }
        | RirOp::PromiseCreate { .. }
        | RirOp::EnvAlloc => {}
        RirOp::SeqBoxCreate {
            start: a,
            end: b,
            step: c,
        }
        | RirOp::VecStoreUnboxed {
            base: a,
            index: b,
            value: c,
        } => {
            map_val(a, subst);
            map_val(b, subst);
            map_val(c, subst);
        }
        RirOp::AllocVec { len: x, .. }
        | RirOp::VecLen { input: x }
        | RirOp::SetNoNa { target: x, .. }
        | RirOp::BoxSexp { input: x }
        | RirOp::UnboxVec { input: x, .. }
        | RirOp::Retain { value: x }
        | RirOp::Release { value: x }
        | RirOp::EnsureUnique { input: x }
        | RirOp::UnboxedUnary { input: x, .. }
        | RirOp::UnboxedMath { input: x, .. }
        | RirOp::SlowReduce { input: x, .. }
        | RirOp::Transpose { input: x }
        | RirOp::EnvLoad { env: x, .. }
        | RirOp::PromiseForce { promise: x }
        | RirOp::ScfIf { cond: x, .. }
        | RirOp::Return { value: x } => map_val(x, subst),
        RirOp::FastGuard { inputs: xs, .. }
        | RirOp::BroadcastLen { inputs: xs }
        | RirOp::SlowElemental { inputs: xs, .. }
        | RirOp::ClosureCreate { captures: xs, .. }
        | RirOp::DispatchS3 { args: xs, .. }
        | RirOp::ScfWhile { init_args: xs, .. }
        | RirOp::Yield { values: xs }
        | RirOp::Br { args: xs, .. } => map_vals(xs, subst),
        RirOp::VecLoadUnboxed { base: a, index: b }
        | RirOp::UnboxedArith { lhs: a, rhs: b, .. }
        | RirOp::MatMul { lhs: a, rhs: b }
        | RirOp::EnvStore {
            env: a, value: b, ..
        } => {
            map_val(a, subst);
            map_val(b, subst);
        }
        RirOp::Subset { base, indices, .. }
        | RirOp::Condition {
            cond: base,
            args: indices,
        } => {
            map_val(base, subst);
            map_vals(indices, subst);
        }
        RirOp::Subassign {
            base: a,
            indices,
            value: b,
            ..
        }
        | RirOp::ScfFor {
            lower: a,
            upper: b,
            iter_args: indices,
            ..
        } => {
            map_val(a, subst);
            map_val(b, subst);
            map_vals(indices, subst);
        }
        RirOp::Call { callee, args } => {
            if let HlCallee::Indirect(fv) = callee {
                map_val(fv, subst);
            }
            map_vals(args, subst);
        }
        RirOp::CondBr {
            cond,
            then_args,
            else_args,
            ..
        } => {
            map_val(cond, subst);
            map_vals(then_args, subst);
            map_vals(else_args, subst);
        }
    }
}
