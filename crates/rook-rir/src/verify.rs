// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Typestate SSA dominance, descriptor, and region verifier (`rook-rir::verify`).
//!
//! Consumes [`rook_core::Unverified<RirModule>`] and produces [`rook_core::Verified<RirModule>`] after validating:
//! - Non-empty regions with unique [`rook_core::BlockId`] memberships and reachable CFG blocks.
//! - Global SSA single-assignment uniqueness across block parameters and instruction results.
//! - Strict SSA dominance across multi-block CFG regions and nested child regions.
//! - Descriptor and handle type invariants (`PromiseForce` requires `!rir.promise_ref`,
//!   `EnvLoad`/`EnvStore` require `!rir.env_ref`, `Retain`/`Release` require reference-counted
//!   descriptors, `EnsureUnique`/`SetNoNa` require `!rir.vec_box`, `ClosureCreate`/`Call(Direct)`
//!   have valid [`rook_core::FuncId`]s).
//! - Block termination, `Br`/`CondBr` target membership and parameter arity, and structured
//!   `Return`/`Yield`/`Condition` arities.

use crate::ir::{RirBlock, RirInst, RirModule, RirOp, RirType, ValId, rir_err};
use rook_core::{BlockId, RegionId, Unverified, Verified};
use rook_error::RookResult;
use rook_hlrir::HlCallee;
use std::collections::{BTreeMap, BTreeSet};

/// Resolved per-block SSA definitions, instruction slices, and intra-region CFG successor indices.
struct RegionSchedule<'a> {
    /// Per-block `(ValId, RirType)` definitions (params + instruction results).
    block_defs: Vec<Vec<(ValId, RirType)>>,
    /// Per-block resolved `&'a RirInst` schedule.
    block_insts: Vec<Vec<&'a RirInst>>,
    /// Per-block CFG successor indices.
    succs: Vec<Vec<usize>>,
}

/// Expected terminator discipline of a structured [`crate::ir::RirRegion`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RegionExitKind {
    /// Function root region terminated by `rir.return`.
    FuncReturn,
    /// Structured region terminated by `rir.yield` with `expected_arity` values.
    StructuredYield {
        /// Required number of yielded SSA values.
        expected_arity: usize,
    },
    /// `rir.scf.while` condition region terminated by `rir.condition` with `expected_arity` values.
    WhileCondition {
        /// Required number of forwarded loop-state values.
        expected_arity: usize,
    },
}

/// Linked lexical dominance environment avoiding `O(|outer|)` map clones across nested regions.
struct DomTypes<'a> {
    /// Optional enclosing region dominance scope.
    parent: Option<&'a Self>,
    /// Dominator-visible `(ValId, RirType)` bindings defined within the active region.
    locals: BTreeMap<ValId, RirType>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
impl<'a> DomTypes<'a> {
    /// Creates an empty [`DomTypes`] inheriting dominating types from `parent`.
    ///
    /// # Arguments
    /// * `parent` - Enclosing [`DomTypes`] reference, or `None` at function root.
    ///
    /// # Returns
    /// Initialized [`DomTypes`].
    const fn with_parent(parent: Option<&'a Self>) -> Self {
        Self {
            parent,
            locals: BTreeMap::new(),
        }
    }

    /// Resolves `v` across `locals` and enclosing `parent` scopes.
    ///
    /// # Arguments
    /// * `v` - Target [`ValId`].
    ///
    /// # Returns
    /// `Some(RirType)` if `v` dominates the current point, else `None`.
    fn get(&self, v: &ValId) -> Option<RirType> {
        let mut cur = Some(self);
        while let Some(scope) = cur {
            if let Some(&ty) = scope.locals.get(v) {
                return Some(ty);
            }
            cur = scope.parent;
        }
        None
    }

    /// Checks whether `v` dominates the current point.
    ///
    /// # Arguments
    /// * `v` - Target [`ValId`].
    ///
    /// # Returns
    /// `true` when `v` is present in `self` or an ancestor scope.
    fn contains_key(&self, v: &ValId) -> bool {
        self.get(v).is_some()
    }
}

/// Stateless typestate verifier upgrading [`Unverified<RirModule>`] to [`Verified<RirModule>`].
#[derive(Debug, Clone, Copy, Default)]
pub struct RirVerifier;

impl RirVerifier {
    /// Validates all SSA, CFG, region, and descriptor invariants of `unverified`.
    ///
    /// # Arguments
    /// * `unverified` - [`Unverified<RirModule>`] candidate.
    ///
    /// # Returns
    /// [`Verified<RirModule>`] witness on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] (`stage = "RIR"`) if any invariant fails.
    pub fn verify(unverified: Unverified<RirModule>) -> RookResult<Verified<RirModule>> {
        let module = unverified.into_inner();
        for func in &module.funcs {
            let mut global_defs: BTreeSet<ValId> = BTreeSet::new();
            verify_region(
                &module,
                func.body,
                None,
                RegionExitKind::FuncReturn,
                None,
                &mut global_defs,
            )?;
        }
        Ok(Verified::new(module))
    }
}

/// Convenience wrapper around [`RirVerifier::verify`].
///
/// # Arguments
/// * `unverified` - [`Unverified<RirModule>`] candidate.
///
/// # Returns
/// [`Verified<RirModule>`] witness on success.
///
/// # Errors
/// Propagates [`RirVerifier::verify`] diagnostics.
pub fn verify_rir(unverified: Unverified<RirModule>) -> RookResult<Verified<RirModule>> {
    RirVerifier::verify(unverified)
}

/// Verifies a single region and recursively verifies all child regions owned by its instructions.
///
/// # Arguments
/// * `module` - Enclosing [`RirModule`].
/// * `reg_id` - Target [`RegionId`].
/// * `expected_entry_arity` - Required entry-block parameter count for structured regions (`None` for functions).
/// * `exit_kind` - Expected [`RegionExitKind`].
/// * `outer_types` - Dominator-visible [`ValId`] types inherited from enclosing regions.
/// * `global_defs` - Function-wide set of all defined [`ValId`]s enforcing single-assignment.
///
/// # Returns
/// `Ok(())` when `reg_id` satisfies all invariants.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on structural, dominance, or type failure.
fn verify_region(
    module: &RirModule,
    reg_id: RegionId,
    expected_entry_arity: Option<usize>,
    exit_kind: RegionExitKind,
    outer_types: Option<&DomTypes<'_>>,
    global_defs: &mut BTreeSet<ValId>,
) -> RookResult<()> {
    let reg = module.region(reg_id)?;
    let Some(&entry_bb) = reg.blocks.first() else {
        return Err(rir_err(format!("{reg_id} has zero basic blocks"), None));
    };

    let mut block_index_map: BTreeMap<BlockId, usize> = BTreeMap::new();
    let mut resolved_blocks: Vec<&RirBlock> = Vec::with_capacity(reg.blocks.len());
    for (idx, &bb_id) in reg.blocks.iter().enumerate() {
        let blk = module.block(bb_id)?;
        if block_index_map.insert(bb_id, idx).is_some() {
            return Err(rir_err(format!("duplicate {bb_id} in {reg_id}"), None));
        }
        resolved_blocks.push(blk);
    }

    if let Some(req_arity) = expected_entry_arity {
        let actual = module.block_params(entry_bb).len();
        if actual != req_arity {
            return Err(rir_err(
                format!("{reg_id} entry {entry_bb} expected {req_arity} params, got {actual}"),
                None,
            ));
        }
    }

    let sched =
        collect_region_defs_and_cfg(module, &resolved_blocks, &block_index_map, global_defs)?;
    let doms = compute_dominators(resolved_blocks.len(), &sched.succs)?;

    for (b_idx, (&blk, insts)) in resolved_blocks
        .iter()
        .zip(sched.block_insts.iter())
        .enumerate()
    {
        let mut visible = DomTypes::with_parent(outer_types);
        for &d_idx in doms.get(b_idx).into_iter().flatten() {
            if d_idx != b_idx {
                for (v, ty) in sched.block_defs.get(d_idx).into_iter().flatten() {
                    visible.locals.insert(*v, *ty);
                }
            }
        }
        for p in &blk.params {
            visible.locals.insert(p.val, p.ty);
        }
        for &inst in insts {
            verify_inst(
                module,
                inst,
                exit_kind,
                &block_index_map,
                &visible,
                global_defs,
            )?;
            for (rv, rty) in &inst.results {
                visible.locals.insert(*rv, *rty);
            }
        }
    }
    Ok(())
}

/// Registers SSA definitions per block, validates terminator placement, and extracts CFG edges.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `blocks` - Ordered resolved [`RirBlock`]s in the region.
/// * `block_index_map` - Intra-region `BlockId -> index` lookup table.
/// * `global_defs` - Function-wide defined [`ValId`] set.
///
/// # Returns
/// [`RegionSchedule`] containing resolved instructions, definitions, and CFG edges.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on duplicate `ValId`s, missing/misplaced terminators, or invalid CFG targets.
fn collect_region_defs_and_cfg<'a>(
    module: &'a RirModule,
    blocks: &[&'a RirBlock],
    block_index_map: &BTreeMap<BlockId, usize>,
    global_defs: &mut BTreeSet<ValId>,
) -> RookResult<RegionSchedule<'a>> {
    let mut block_defs = Vec::with_capacity(blocks.len());
    let mut block_insts = Vec::with_capacity(blocks.len());
    let mut succs = Vec::with_capacity(blocks.len());

    for &blk in blocks {
        let bb_id = blk.id;
        let mut defs = Vec::new();
        for p in &blk.params {
            if !global_defs.insert(p.val) {
                return Err(rir_err(format!("duplicate SSA definition {}", p.val), None));
            }
            defs.push((p.val, p.ty));
        }

        let mut insts_vec = Vec::with_capacity(blk.insts.len());
        for (pos, &iid) in blk.insts.iter().enumerate() {
            let inst = module.inst(iid)?;
            let is_last = pos.saturating_add(1) == blk.insts.len();
            if inst.op.is_terminator() != is_last {
                return Err(rir_err(
                    format!("invalid terminator placement at {iid} in {bb_id}"),
                    inst.span,
                ));
            }
            for &(rv, rty) in &inst.results {
                if !global_defs.insert(rv) {
                    return Err(rir_err(format!("duplicate SSA definition {rv}"), inst.span));
                }
                defs.push((rv, rty));
            }
            insts_vec.push(inst);
        }

        let Some(&term) = insts_vec.last() else {
            return Err(rir_err(
                format!("{bb_id} is empty (missing terminator)"),
                None,
            ));
        };
        let edges = extract_terminator_succs(&term.op, block_index_map)?;
        block_defs.push(defs);
        block_insts.push(insts_vec);
        succs.push(edges);
    }

    Ok(RegionSchedule {
        block_defs,
        block_insts,
        succs,
    })
}

/// Resolves intra-region successor indices for a terminator instruction.
///
/// # Arguments
/// * `op` - Terminator [`RirOp`].
/// * `block_index_map` - Region `BlockId -> index` table.
///
/// # Returns
/// Successor block indices.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if a `Br` or `CondBr` target lies outside the region.
fn extract_terminator_succs(
    op: &RirOp,
    block_index_map: &BTreeMap<BlockId, usize>,
) -> RookResult<Vec<usize>> {
    if let RirOp::Br { target, .. } = op {
        let Some(&idx) = block_index_map.get(target) else {
            return Err(rir_err(
                format!("branch target {target} outside region"),
                None,
            ));
        };
        Ok(vec![idx])
    } else if let RirOp::CondBr {
        then_bb, else_bb, ..
    } = op
    {
        let (Some(&ti), Some(&ei)) = (block_index_map.get(then_bb), block_index_map.get(else_bb))
        else {
            return Err(rir_err("cond_br target outside region", None));
        };
        Ok(vec![ti, ei])
    } else {
        Ok(Vec::new())
    }
}

/// Computes reachability and dominator sets for `num_blocks` (`0` is entry).
///
/// # Arguments
/// * `num_blocks` - Block count (`>= 1`).
/// * `succs` - Successor adjacency list.
///
/// # Returns
/// Dominator sets `doms[b]`.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if any block in the region is unreachable from entry `0`.
fn compute_dominators(num_blocks: usize, succs: &[Vec<usize>]) -> RookResult<Vec<BTreeSet<usize>>> {
    let mut reachable = BTreeSet::new();
    let mut work = vec![0usize];
    while let Some(cur) = work.pop() {
        if reachable.insert(cur) {
            for &ch in succs.get(cur).into_iter().flatten() {
                work.push(ch);
            }
        }
    }
    if reachable.len() != num_blocks {
        return Err(rir_err("unreachable basic block in region", None));
    }

    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); num_blocks];
    for (u, children) in succs.iter().enumerate() {
        for &v in children {
            let _ = preds.get_mut(v).map(|p| p.push(u));
        }
    }

    let all_set: BTreeSet<usize> = (0..num_blocks).collect();
    let mut doms: Vec<BTreeSet<usize>> = vec![all_set; num_blocks];
    let _ = doms.first_mut().map(|entry| {
        entry.clear();
        entry.insert(0);
    });

    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..num_blocks {
            let mut next_dom: Option<BTreeSet<usize>> = None;
            for &p in preds.get(b).into_iter().flatten() {
                let _ = doms.get(p).map(|p_dom| {
                    next_dom = Some(next_dom.take().map_or_else(
                        || p_dom.clone(),
                        |acc| acc.intersection(p_dom).copied().collect(),
                    ));
                });
            }
            let mut merged = next_dom.unwrap_or_default();
            merged.insert(b);
            if doms.get(b) != Some(&merged) {
                let _ = doms.get_mut(b).map(|slot| *slot = merged);
                changed = true;
            }
        }
    }
    Ok(doms)
}

/// Verifies operand dominance, result arity, descriptor types, and nested regions for `inst`.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `inst` - [`RirInst`] under inspection.
/// * `exit_kind` - Enclosing [`RegionExitKind`].
/// * `block_index_map` - Intra-region block map for branch arity checks.
/// * `visible` - Dominator-visible `ValId -> RirType` map at `inst`.
/// * `global_defs` - Function-wide defined `ValId` set.
///
/// # Returns
/// `Ok(())` when valid.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] if any dominance, arity, or descriptor rule is violated.
fn verify_inst(
    module: &RirModule,
    inst: &RirInst,
    exit_kind: RegionExitKind,
    block_index_map: &BTreeMap<BlockId, usize>,
    visible: &DomTypes<'_>,
    global_defs: &mut BTreeSet<ValId>,
) -> RookResult<()> {
    for op_val in inst.op.direct_operands() {
        if !visible.contains_key(&op_val) {
            return Err(rir_err(
                format!("operand {op_val} does not dominate {}", inst.id),
                inst.span,
            ));
        }
    }

    verify_result_arity(inst)?;
    verify_descriptor_and_callee_contracts(module, inst, visible)?;
    verify_structured_regions_and_terminators(
        module,
        inst,
        exit_kind,
        block_index_map,
        visible,
        global_defs,
    )
}

/// Verifies result count invariants on `inst`.
///
/// # Arguments
/// * `inst` - [`RirInst`] to check.
///
/// # Returns
/// `Ok(())` when `inst.results.len()` matches the operation contract.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on result arity mismatch.
fn verify_result_arity(inst: &RirInst) -> RookResult<()> {
    let n = inst.results.len();
    if inst.op.is_terminator() || inst.op.is_zero_result_side_effect() {
        if n != 0 {
            return Err(rir_err(
                format!("{} expected 0 results, got {n}", inst.id),
                inst.span,
            ));
        }
    } else if let RirOp::ScfFor { iter_args, .. } = &inst.op {
        if n != iter_args.len() {
            return Err(rir_err("scf.for result count != iter_args", inst.span));
        }
    } else if let RirOp::ScfWhile { init_args, .. } = &inst.op {
        if n != init_args.len() {
            return Err(rir_err("scf.while result count != init_args", inst.span));
        }
    } else if !matches!(inst.op, RirOp::ScfIf { .. }) && n != 1 {
        return Err(rir_err(
            format!("{} expected 1 result, got {n}", inst.id),
            inst.span,
        ));
    }
    Ok(())
}

/// Verifies descriptor operand types and direct function handles on `inst`.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `inst` - [`RirInst`].
/// * `visible` - Dominator-visible `ValId -> RirType` map.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on descriptor or [`rook_core::FuncId`] contract violations.
fn verify_descriptor_and_callee_contracts(
    module: &RirModule,
    inst: &RirInst,
    visible: &DomTypes<'_>,
) -> RookResult<()> {
    if let RirOp::Retain { value } | RirOp::Release { value } = &inst.op {
        if !visible.get(value).is_some_and(|t| t.is_refcounted()) {
            return Err(rir_err(
                format!("retain/release operand {value} is not a reference-counted descriptor"),
                inst.span,
            ));
        }
    } else if let RirOp::EnsureUnique { input } | RirOp::SetNoNa { target: input, .. } = &inst.op {
        if visible.get(input).is_none_or(|t| t.as_vec_box().is_none()) {
            return Err(rir_err(
                format!("vec_box operation operand {input} is not !rir.vec_box"),
                inst.span,
            ));
        }
    } else if let RirOp::EnvLoad { env, .. } | RirOp::EnvStore { env, .. } = &inst.op {
        if visible.get(env) != Some(RirType::EnvRef) {
            return Err(rir_err(format!("{env} is not !rir.env_ref"), inst.span));
        }
    } else if let RirOp::PromiseForce { promise } = &inst.op {
        if visible.get(promise) != Some(RirType::PromiseRef) {
            return Err(rir_err(
                format!("{promise} is not !rir.promise_ref"),
                inst.span,
            ));
        }
    } else if let RirOp::ClosureCreate { func, .. }
    | RirOp::Call {
        callee: HlCallee::Direct(func),
        ..
    } = &inst.op
    {
        let _ = module.func(*func)?;
    }
    Ok(())
}

/// Verifies nested `PromiseCreate` / `ScfIf` / `ScfFor` / `ScfWhile` child regions and terminators.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `inst` - [`RirInst`].
/// * `exit_kind` - Enclosing [`RegionExitKind`].
/// * `block_index_map` - Region `BlockId -> index` table.
/// * `visible` - Visible `ValId -> RirType` map.
/// * `global_defs` - Function-wide defined `ValId` set.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on region or terminator contract violations.
fn verify_structured_regions_and_terminators(
    module: &RirModule,
    inst: &RirInst,
    exit_kind: RegionExitKind,
    block_index_map: &BTreeMap<BlockId, usize>,
    visible: &DomTypes<'_>,
    global_defs: &mut BTreeSet<ValId>,
) -> RookResult<()> {
    if let RirOp::PromiseCreate { body, .. } = &inst.op {
        if inst.results.first().map(|p| p.1) != Some(RirType::PromiseRef) {
            return Err(rir_err(
                "promise.create must define !rir.promise_ref",
                inst.span,
            ));
        }
        verify_region(
            module,
            *body,
            Some(0),
            RegionExitKind::StructuredYield { expected_arity: 1 },
            Some(visible),
            global_defs,
        )
    } else if let RirOp::ScfIf {
        then_region,
        else_region,
        ..
    } = &inst.op
    {
        let arity = inst.results.len();
        verify_region(
            module,
            *then_region,
            Some(0),
            RegionExitKind::StructuredYield {
                expected_arity: arity,
            },
            Some(visible),
            global_defs,
        )?;
        verify_region(
            module,
            *else_region,
            Some(0),
            RegionExitKind::StructuredYield {
                expected_arity: arity,
            },
            Some(visible),
            global_defs,
        )
    } else if let RirOp::ScfFor {
        iter_args, body, ..
    } = &inst.op
    {
        verify_region(
            module,
            *body,
            Some(iter_args.len().saturating_add(1)),
            RegionExitKind::StructuredYield {
                expected_arity: iter_args.len(),
            },
            Some(visible),
            global_defs,
        )
    } else if let RirOp::ScfWhile {
        init_args,
        cond_region,
        body_region,
    } = &inst.op
    {
        let arity = init_args.len();
        verify_region(
            module,
            *cond_region,
            Some(arity),
            RegionExitKind::WhileCondition {
                expected_arity: arity,
            },
            Some(visible),
            global_defs,
        )?;
        verify_region(
            module,
            *body_region,
            Some(arity),
            RegionExitKind::StructuredYield {
                expected_arity: arity,
            },
            Some(visible),
            global_defs,
        )
    } else {
        verify_terminator_contracts(module, inst, exit_kind, block_index_map)
    }
}

/// Verifies `Return`, `Yield`, `Condition`, `Br`, and `CondBr` region-exit and block-param arity rules.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `inst` - [`RirInst`].
/// * `exit_kind` - Expected [`RegionExitKind`].
/// * `block_index_map` - Intra-region block map.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on mismatched exit terminator or block argument arity.
fn verify_terminator_contracts(
    module: &RirModule,
    inst: &RirInst,
    exit_kind: RegionExitKind,
    block_index_map: &BTreeMap<BlockId, usize>,
) -> RookResult<()> {
    if matches!(inst.op, RirOp::Return { .. }) {
        if exit_kind != RegionExitKind::FuncReturn {
            return Err(rir_err(
                "rir.return only valid in function region",
                inst.span,
            ));
        }
    } else if let RirOp::Yield { values } = &inst.op {
        if exit_kind
            != (RegionExitKind::StructuredYield {
                expected_arity: values.len(),
            })
        {
            return Err(rir_err("rir.yield arity or region mismatch", inst.span));
        }
    } else if let RirOp::Condition { args, .. } = &inst.op {
        if exit_kind
            != (RegionExitKind::WhileCondition {
                expected_arity: args.len(),
            })
        {
            return Err(rir_err("rir.condition arity or region mismatch", inst.span));
        }
    } else if let RirOp::Br { target, args } = &inst.op {
        check_branch_arity(module, *target, args.len(), block_index_map)?;
    } else if let RirOp::CondBr {
        then_bb,
        then_args,
        else_bb,
        else_args,
        ..
    } = &inst.op
    {
        check_branch_arity(module, *then_bb, then_args.len(), block_index_map)?;
        check_branch_arity(module, *else_bb, else_args.len(), block_index_map)?;
    }
    Ok(())
}

/// Checks that branching to `target` passes `arg_count` matching `target.params.len()`.
///
/// # Arguments
/// * `module` - [`RirModule`].
/// * `target` - Target [`BlockId`].
/// * `arg_count` - Number of branch arguments passed.
/// * `block_index_map` - Intra-region block map.
///
/// # Returns
/// `Ok(())` when `target` is in-region and `arg_count` matches.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] on parameter count mismatch.
fn check_branch_arity(
    module: &RirModule,
    target: BlockId,
    arg_count: usize,
    block_index_map: &BTreeMap<BlockId, usize>,
) -> RookResult<()> {
    let _ = block_index_map.get(&target);
    let expected = module.block_params(target).len();
    if arg_count != expected {
        return Err(rir_err(
            format!("branch to {target} passed {arg_count} args, expected {expected}"),
            None,
        ));
    }
    Ok(())
}
