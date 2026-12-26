// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! High-Level R IR optimization passes (`rook-hlrir::passes`).
//!
//! Implements six `Verified<HlModule> -> RookResult<Verified<HlModule>>` passes:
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

/// Compile-time scalar constant folding, `scf.if` branch simplification, and shape/`GuaranteedNoNa` propagation.
mod const_shape_fold;
/// Functional-to-in-place Copy-On-Modify (`COW`) elision and scalar loop-accumulator promotion.
mod cow_scalar_promo;
/// Producer-consumer `hlrir.elemental` loop fusion.
mod elemental_fusion;
/// Pure promise thunk inlining, direct-call parameter unboxing, and dead-thunk elimination.
mod promise_inlining;
/// Small constant-trip `hlrir.scf.for` unrolling and non-escaping small-vector `SROA`.
mod sroa_unroll;

pub use const_shape_fold::fold_constants_and_propagate_facts;
pub use cow_scalar_promo::{elide_cow_copies, promote_scalar_loop_accumulators};
pub use elemental_fusion::fuse_elementals;
pub use promise_inlining::inline_and_elide_promises;
pub use sroa_unroll::{scalarize_small_vectors, scalarize_small_vectors_in_module};

use crate::ir::{HlCallee, HlInst, HlModule, HlOp, ValId};
use crate::verify::verify_hlrir;
use const_shape_fold::fold_in_module;
use cow_scalar_promo::{elide_cow_in_module, promote_scalar_accumulators_in_module};
use elemental_fusion::fuse_elementals_in_module;
use promise_inlining::inline_promises_in_module;
use rook_core::{RegionId, Unverified, Verified};
use rook_error::RookResult;
use std::collections::BTreeMap;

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
pub(super) fn first_result_val(inst: &HlInst) -> ValId {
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
pub(super) fn count_uses_in_region_tree(
    module: &HlModule,
    func_body: RegionId,
) -> BTreeMap<ValId, usize> {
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
pub(super) fn map_val(v: &mut ValId, subst: &BTreeMap<ValId, ValId>) {
    while let Some(&nv) = subst.get(v) {
        *v = nv;
    }
}

/// Resolves transitive `subst` mappings across a slice of [`ValId`]s.
///
/// # Arguments
/// * `list` - Mutable [`ValId`] slice.
/// * `subst` - Acyclic substitution table.
pub(super) fn map_val_slice(list: &mut [ValId], subst: &BTreeMap<ValId, ValId>) {
    for x in list {
        map_val(x, subst);
    }
}

/// Rewrites operand [`ValId`]s inside `op` according to `subst`.
///
/// # Arguments
/// * `op` - Mutable [`HlOp`] to update.
/// * `subst` - Substitution map `old_val -> new_val`.
pub(super) fn substitute_operands(op: &mut HlOp, subst: &BTreeMap<ValId, ValId>) {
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
