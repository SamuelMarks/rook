// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Typestate SSA dominance, region termination, and type verifier (`rook-hlrir::verify`).
//!
//! Consumes [`rook_core::Unverified<HlModule>`] and produces [`rook_core::Verified<HlModule>`] only after proving:
//! 1. Unique single-assignment [`ValId`] definitions across every function.
//! 2. Non-empty regions and exact single-terminator basic-block structure.
//! 3. Intra-region CFG dominance and nested-region lexical SSA dominance for every operand.
//! 4. Block-argument arity/kind matching and structured operation contracts (`elemental`,
//!    `promise.create`, `promise.force`, `scf.if`, `scf.for`, `scf.while`, `env.*`).

use crate::ir::{HlCallee, HlFunc, HlInst, HlModule, HlOp, HlRegion, HlType, ValId, hlrir_err};
use rook_core::{BlockId, RegionId, Unverified, Verified};
use rook_error::RookResult;
use std::collections::{BTreeMap, BTreeSet};

/// Coarse structural value category used for fast structural compatibility checks in [`HlVerifier`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKindTag {
    /// `!hlrir.tensor<...>` value.
    Tensor,
    /// `!hlrir.promise<...>` thunk.
    Promise,
    /// `!hlrir.index` induction/elemental coordinate.
    Index,
    /// `!hlrir.env` lexical frame handle.
    Env,
}

impl ValueKindTag {
    /// Extracts the [`ValueKindTag`] of an [`HlType`].
    ///
    /// # Arguments
    /// * `ty` - Target [`HlType`].
    ///
    /// # Returns
    /// Corresponding [`ValueKindTag`].
    #[must_use]
    const fn of(ty: &HlType) -> Self {
        match ty {
            HlType::Tensor(_) => Self::Tensor,
            HlType::Promise(_) => Self::Promise,
            HlType::Index => Self::Index,
            HlType::Env => Self::Env,
        }
    }
}

/// Structural termination and entry-parameter contract expected of a verified [`HlRegion`].
#[derive(Clone)]
enum RegionContract {
    /// Root function body terminating in `hlrir.return` matching `ret_kind`.
    FunctionBody {
        /// Expected [`ValueKindTag`] of returned values.
        ret_kind: ValueKindTag,
    },
    /// Structured region (`elemental`, `promise.create`, `scf.if`, `scf.for`, `scf.while` body)
    /// terminating in `hlrir.yield`.
    StructuredYield {
        /// Expected [`ValueKindTag`]s of entry-block parameters.
        entry_params: Vec<ValueKindTag>,
        /// Expected [`ValueKindTag`]s of `hlrir.yield` operands.
        yield_kinds: Vec<ValueKindTag>,
    },
    /// Header region of `hlrir.scf.while` terminating in `hlrir.condition`.
    WhileCond {
        /// Expected [`ValueKindTag`]s of entry-block parameters and forwarded `condition` args.
        iter_kinds: Vec<ValueKindTag>,
    },
}

/// Pre-validated block view inside [`HlVerifier::verify_region`].
struct ValidatedBlock<'a> {
    /// Block reference.
    block: &'a crate::ir::HlBlock,
    /// Validated instruction references in execution order.
    insts: Vec<&'a HlInst>,
    /// All `(ValId, ValueKindTag)` pairs defined by block params and instructions.
    defs: Vec<(ValId, ValueKindTag)>,
}

/// Linked lexical dominance environment avoiding `O(|outer|)` map clones across nested regions.
struct DomScope<'a> {
    /// Optional enclosing region dominance scope.
    parent: Option<&'a Self>,
    /// Dominating `(ValId, ValueKindTag)` bindings defined within the active region.
    locals: BTreeMap<ValId, ValueKindTag>,
}

impl<'a> DomScope<'a> {
    /// Creates an empty [`DomScope`] inheriting dominating values from `parent`.
    ///
    /// # Arguments
    /// * `parent` - Enclosing [`DomScope`] reference, or `None` at function root.
    ///
    /// # Returns
    /// Initialized [`DomScope`].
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
    /// `Some(ValueKindTag)` if `v` dominates the current point, else `None`.
    fn get(&self, v: ValId) -> Option<ValueKindTag> {
        let mut cur = Some(self);
        while let Some(scope) = cur {
            if let Some(&tag) = scope.locals.get(&v) {
                return Some(tag);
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
    fn contains_key(&self, v: ValId) -> bool {
        self.get(v).is_some()
    }
}

/// Stateless High-Level R IR verifier transitioning [`Unverified<HlModule>`] to [`Verified<HlModule>`].
pub struct HlVerifier {
    /// Borrowed module under verification.
    module: HlModule,
}

/// Verifies all SSA dominance, control-flow, and type invariants on `unverified`.
///
/// # Arguments
/// * `unverified` - [`Unverified<HlModule>`] candidate.
///
/// # Returns
/// [`Verified<HlModule>`] guaranteed to satisfy `HLRIR` invariants.
///
/// # Errors
/// Returns [`rook_error::RookError::Ir`] (`stage = "HLRIR"`) if any invariant is violated.
pub fn verify_hlrir(unverified: Unverified<HlModule>) -> RookResult<Verified<HlModule>> {
    HlVerifier::verify(unverified)
}

impl HlVerifier {
    /// Consumes `unverified`, validates every function in [`HlModule`], and returns [`Verified<HlModule>`].
    ///
    /// # Arguments
    /// * `unverified` - Unverified [`HlModule`] wrapper.
    ///
    /// # Returns
    /// Typestate-verified [`Verified<HlModule>`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid handles, duplicate SSA definitions,
    /// dominance violations, unterminated blocks, or arity/type mismatches.
    pub fn verify(unverified: Unverified<HlModule>) -> RookResult<Verified<HlModule>> {
        let verifier = Self {
            module: unverified.into_inner(),
        };
        for func in &verifier.module.funcs {
            verifier.verify_func(func)?;
        }
        Ok(Verified::new(verifier.module))
    }

    /// Verifies a single [`HlFunc`] definition.
    ///
    /// # Arguments
    /// * `func` - Function node to verify.
    ///
    /// # Returns
    /// `Ok(())` when `func` satisfies all SSA and region invariants.
    ///
    /// # Errors
    /// Propagates verification failures.
    fn verify_func(&self, func: &HlFunc) -> RookResult<()> {
        let mut defined = BTreeSet::new();
        let contract = RegionContract::FunctionBody {
            ret_kind: ValueKindTag::of(&func.return_type),
        };
        self.verify_region(func.body, &contract, None, &mut defined)
    }

    /// Verifies `region_id` against `contract` under outer dominating values `outer_dom`.
    ///
    /// # Arguments
    /// * `region_id` - Target [`RegionId`].
    /// * `contract` - Expected [`RegionContract`].
    /// * `outer_dom` - Dominating `(ValId, ValueKindTag)` bindings from enclosing regions.
    /// * `defined` - Function-wide set of defined [`ValId`]s enforcing single assignment.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if the region is empty or violates SSA/CFG rules.
    fn verify_region(
        &self,
        region_id: RegionId,
        contract: &RegionContract,
        outer_dom: Option<&DomScope<'_>>,
        defined: &mut BTreeSet<ValId>,
    ) -> RookResult<()> {
        let region = self.module.region(region_id)?;
        let vblocks = self.collect_region_blocks(region, defined)?;
        let Some((&entry_bb_id, entry_vb)) = vblocks.iter().next() else {
            return Err(hlrir_err(
                format!("region {region_id} has zero blocks"),
                None,
            ));
        };

        Self::check_entry_params(&entry_vb.block.params, contract, region_id)?;
        let dom_sets = Self::compute_dominators(region, entry_bb_id, &vblocks);

        for &bb_id in &region.blocks {
            let mut avail = DomScope::with_parent(outer_dom);
            let doms = dom_sets.get(&bb_id).cloned().unwrap_or_default();
            for dom_bb in doms {
                if dom_bb != bb_id {
                    let _ = vblocks
                        .get(&dom_bb)
                        .map(|vb| avail.locals.extend(vb.defs.iter().copied()));
                }
            }
            let _ = vblocks
                .get(&bb_id)
                .map(|vb| self.verify_block(vb, (&vblocks, region, contract), &mut avail, defined))
                .transpose()?;
        }
        Ok(())
    }

    /// Checks entry-block parameter types when `contract` mandates a fixed signature.
    ///
    /// # Arguments
    /// * `params` - Entry block parameters.
    /// * `contract` - Active [`RegionContract`].
    /// * `region_id` - Region identifier for diagnostics.
    ///
    /// # Returns
    /// `Ok(())` when parameter arity and kinds match.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on parameter mismatch.
    fn check_entry_params(
        params: &[crate::ir::HlBlockParam],
        contract: &RegionContract,
        region_id: RegionId,
    ) -> RookResult<()> {
        let expected = match contract {
            RegionContract::FunctionBody { .. } => return Ok(()),
            RegionContract::StructuredYield { entry_params, .. } => entry_params,
            RegionContract::WhileCond { iter_kinds } => iter_kinds,
        };
        let actual: Vec<ValueKindTag> = params.iter().map(|p| ValueKindTag::of(&p.ty)).collect();
        if &actual != expected {
            return Err(hlrir_err(
                format!(
                    "region {region_id} entry parameter mismatch: expected {} params, found {}",
                    expected.len(),
                    actual.len()
                ),
                None,
            ));
        }
        Ok(())
    }

    /// Validates all blocks and instructions in `region` once while checking duplicate `BlockId`s and `ValId`s.
    ///
    /// # Arguments
    /// * `region` - [`HlRegion`] being inspected.
    /// * `defined` - Function-wide defined [`ValId`] set.
    ///
    /// # Returns
    /// Map from each [`BlockId`] in `region` to its [`ValidatedBlock`].
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on invalid handles or duplicate [`BlockId`]/[`ValId`].
    fn collect_region_blocks<'a>(
        &'a self,
        region: &HlRegion,
        defined: &mut BTreeSet<ValId>,
    ) -> RookResult<BTreeMap<BlockId, ValidatedBlock<'a>>> {
        let mut out = BTreeMap::new();
        for &bb_id in &region.blocks {
            let bb = self.module.block(bb_id)?;
            if out.contains_key(&bb_id) {
                return Err(hlrir_err(
                    format!("duplicate block {bb_id} in {}", region.id),
                    None,
                ));
            }
            let mut defs = Vec::new();
            for p in &bb.params {
                if !defined.insert(p.val) {
                    return Err(hlrir_err(
                        format!("duplicate SSA value definition {}", p.val),
                        None,
                    ));
                }
                defs.push((p.val, ValueKindTag::of(&p.ty)));
            }
            let mut insts = Vec::with_capacity(bb.insts.len());
            for &inst_id in &bb.insts {
                let inst = self.module.inst(inst_id)?;
                for (v, ty) in &inst.results {
                    if !defined.insert(*v) {
                        return Err(hlrir_err(
                            format!("duplicate SSA value definition {v}"),
                            inst.span,
                        ));
                    }
                    defs.push((*v, ValueKindTag::of(ty)));
                }
                insts.push(inst);
            }
            out.insert(
                bb_id,
                ValidatedBlock {
                    block: bb,
                    insts,
                    defs,
                },
            );
        }
        Ok(out)
    }

    /// Computes CFG dominator sets for all reachable blocks in `region` starting from `entry_bb`.
    ///
    /// # Arguments
    /// * `region` - Enclosing [`HlRegion`].
    /// * `entry_bb` - Entry [`BlockId`] (`region.blocks[0]`).
    /// * `vblocks` - Pre-validated blocks in `region`.
    ///
    /// # Returns
    /// Map `BlockId -> BTreeSet<BlockId>` of dominating blocks.
    fn compute_dominators(
        region: &HlRegion,
        entry_bb: BlockId,
        vblocks: &BTreeMap<BlockId, ValidatedBlock<'_>>,
    ) -> BTreeMap<BlockId, BTreeSet<BlockId>> {
        let region_set: BTreeSet<BlockId> = region.blocks.iter().copied().collect();
        let mut preds: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
        for &bb_id in &region.blocks {
            preds.insert(bb_id, Vec::new());
        }
        for (&bb_id, vb) in vblocks {
            if let Some(term) = vb.insts.last() {
                if let HlOp::Br { target, .. } = &term.op {
                    let _ = preds.get_mut(target).map(|p| p.push(bb_id));
                } else if let HlOp::CondBr {
                    then_bb, else_bb, ..
                } = &term.op
                {
                    let _ = preds.get_mut(then_bb).map(|p| p.push(bb_id));
                    let _ = preds.get_mut(else_bb).map(|p| p.push(bb_id));
                }
            }
        }

        let mut dom: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
        let mut entry_dom = BTreeSet::new();
        entry_dom.insert(entry_bb);
        dom.insert(entry_bb, entry_dom);
        for &bb_id in region.blocks.iter().skip(1) {
            dom.insert(bb_id, region_set.clone());
        }

        let mut changed = true;
        while changed {
            changed = false;
            for &bb_id in region.blocks.iter().skip(1) {
                let pred_list = preds.get(&bb_id).cloned().unwrap_or_default();
                let mut new_dom = if let Some((&first_p, rest_p)) = pred_list.split_first() {
                    let mut inter = dom.get(&first_p).cloned().unwrap_or_default();
                    for &p in rest_p {
                        let p_dom = dom.get(&p).cloned().unwrap_or_default();
                        inter.retain(|x| p_dom.contains(x));
                    }
                    inter
                } else {
                    BTreeSet::new()
                };
                new_dom.insert(bb_id);
                if dom.get(&bb_id) != Some(&new_dom) {
                    dom.insert(bb_id, new_dom);
                    changed = true;
                }
            }
        }
        dom
    }

    /// Verifies instructions sequentially inside `vb`, enforcing terminator placement and dominance.
    ///
    /// # Arguments
    /// * `vb` - Pre-validated [`ValidatedBlock`].
    /// * `region_ctx` - `(vblocks, region, contract)` enclosing region blocks and contract.
    /// * `avail` - Dominating `(ValId, ValueKindTag)` map updated as instructions execute.
    /// * `defined` - Function-wide defined [`ValId`] set passed down to nested regions.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on missing/misplaced terminators, dominance violations,
    /// or invalid operations.
    fn verify_block(
        &self,
        vb: &ValidatedBlock<'_>,
        region_ctx: (
            &BTreeMap<BlockId, ValidatedBlock<'_>>,
            &HlRegion,
            &RegionContract,
        ),
        avail: &mut DomScope<'_>,
        defined: &mut BTreeSet<ValId>,
    ) -> RookResult<()> {
        let (_, region, _) = region_ctx;
        let bb_id = vb.block.id;
        if vb.insts.is_empty() {
            return Err(hlrir_err(
                format!(
                    "block {bb_id} in {} is empty (missing terminator)",
                    region.id
                ),
                None,
            ));
        }
        for p in &vb.block.params {
            avail.locals.insert(p.val, ValueKindTag::of(&p.ty));
        }

        let last_pos = vb.insts.len().saturating_sub(1);
        for (idx, &inst) in vb.insts.iter().enumerate() {
            let is_last = idx == last_pos;
            if !is_last && inst.op.is_terminator() {
                return Err(hlrir_err(
                    format!("terminator {} appears before end of block {bb_id}", inst.id),
                    inst.span,
                ));
            }
            if is_last && !inst.op.is_terminator() {
                return Err(hlrir_err(
                    format!("block {bb_id} does not end with a terminator"),
                    inst.span,
                ));
            }
            for used in inst.op.direct_operands() {
                if !avail.contains_key(used) {
                    return Err(hlrir_err(
                        format!(
                            "use of {used} in {} is not dominated by a definition",
                            inst.id
                        ),
                        inst.span,
                    ));
                }
            }
            self.verify_inst(inst, region_ctx, avail, defined)?;
            for (v, ty) in &inst.results {
                avail.locals.insert(*v, ValueKindTag::of(ty));
            }
        }
        Ok(())
    }

    /// Validates operation-specific result arity, operand types, and nested regions on `inst`.
    ///
    /// # Arguments
    /// * `inst` - [`HlInst`] to check.
    /// * `region_ctx` - `(vblocks, region, contract)` enclosing region blocks and contract.
    /// * `avail` - Dominating values available at `inst`.
    /// * `defined` - Function-wide defined [`ValId`] set.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if any operation contract is violated.
    fn verify_inst(
        &self,
        inst: &HlInst,
        region_ctx: (
            &BTreeMap<BlockId, ValidatedBlock<'_>>,
            &HlRegion,
            &RegionContract,
        ),
        avail: &DomScope<'_>,
        defined: &mut BTreeSet<ValId>,
    ) -> RookResult<()> {
        let (vblocks, region, contract) = region_ctx;
        match &inst.op {
            HlOp::Elemental {
                inputs,
                in_place_input,
                body,
            } => {
                Self::require_single_result(inst, ValueKindTag::Tensor)?;
                if let Some(ip_idx) = in_place_input
                    && *ip_idx >= inputs.len()
                {
                    return Err(hlrir_err(
                        "elemental in_place_input out of bounds",
                        inst.span,
                    ));
                }
                let sub = RegionContract::StructuredYield {
                    entry_params: vec![ValueKindTag::Index],
                    yield_kinds: vec![ValueKindTag::Tensor],
                };
                self.verify_region(*body, &sub, Some(avail), defined)
            }
            HlOp::PromiseCreate { body, .. } => {
                Self::require_single_result(inst, ValueKindTag::Promise)?;
                let sub = RegionContract::StructuredYield {
                    entry_params: Vec::new(),
                    yield_kinds: vec![ValueKindTag::Tensor],
                };
                self.verify_region(*body, &sub, Some(avail), defined)
            }
            HlOp::PromiseForce { promise } => {
                Self::require_single_result(inst, ValueKindTag::Tensor)?;
                Self::require_operand_kind(*promise, ValueKindTag::Promise, avail, inst)
            }
            HlOp::ClosureCreate { func, .. }
            | HlOp::Call {
                callee: HlCallee::Direct(func),
                ..
            } => {
                Self::require_single_result(inst, ValueKindTag::Tensor)?;
                let _ = self.module.func(*func)?;
                Ok(())
            }
            HlOp::EnvAlloc => Self::require_single_result(inst, ValueKindTag::Env),
            HlOp::EnvLoad { env, .. } => {
                Self::require_single_result(inst, ValueKindTag::Tensor)?;
                Self::require_operand_kind(*env, ValueKindTag::Env, avail, inst)
            }
            HlOp::EnvStore { env, .. } => {
                Self::require_zero_results(inst)?;
                Self::require_operand_kind(*env, ValueKindTag::Env, avail, inst)
            }
            HlOp::ScfIf {
                then_region,
                else_region,
                ..
            } => {
                let res_kinds = Self::result_kinds(inst);
                let sub = RegionContract::StructuredYield {
                    entry_params: Vec::new(),
                    yield_kinds: res_kinds,
                };
                self.verify_region(*then_region, &sub, Some(avail), defined)?;
                self.verify_region(*else_region, &sub, Some(avail), defined)
            }
            HlOp::ScfFor {
                iter_args, body, ..
            } => self.verify_scf_for(inst, iter_args, *body, avail, defined),
            HlOp::ScfWhile {
                init_args,
                cond_region,
                body_region,
            } => self.verify_scf_while(
                inst,
                init_args,
                (*cond_region, *body_region),
                avail,
                defined,
            ),
            HlOp::Return { .. }
            | HlOp::Yield { .. }
            | HlOp::Condition { .. }
            | HlOp::Br { .. }
            | HlOp::CondBr { .. } => {
                Self::verify_terminator(inst, vblocks, region, contract, avail)
            }
            HlOp::ConstScalar(_)
            | HlOp::ConstVec { .. }
            | HlOp::CompactSeq { .. }
            | HlOp::ElemAt { .. }
            | HlOp::Arith { .. }
            | HlOp::Unary { .. }
            | HlOp::Math { .. }
            | HlOp::Reduce { .. }
            | HlOp::MatMul { .. }
            | HlOp::Transpose { .. }
            | HlOp::Subset { .. }
            | HlOp::Subassign { .. }
            | HlOp::Call { .. }
            | HlOp::DispatchS3 { .. } => Self::require_single_result(inst, ValueKindTag::Tensor),
        }
    }

    /// Verifies `hlrir.scf.for` `iter_args` arity and body region contract.
    ///
    /// # Arguments
    /// * `inst` - `ScfFor` instruction.
    /// * `iter_args` - Initial loop-carried operands.
    /// * `body` - Loop body [`RegionId`].
    /// * `avail` - Dominating values map.
    /// * `defined` - Function-wide defined [`ValId`] set.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on `iter_args` arity/kind mismatch.
    fn verify_scf_for(
        &self,
        inst: &HlInst,
        iter_args: &[ValId],
        body: RegionId,
        avail: &DomScope<'_>,
        defined: &mut BTreeSet<ValId>,
    ) -> RookResult<()> {
        let res_kinds = Self::result_kinds(inst);
        let arg_kinds = Self::lookup_kinds(iter_args, avail);
        if res_kinds != arg_kinds {
            return Err(hlrir_err(
                format!("scf.for {} result kinds do not match iter_args", inst.id),
                inst.span,
            ));
        }
        let mut entry_params = Vec::with_capacity(arg_kinds.len().saturating_add(1));
        entry_params.push(ValueKindTag::Index);
        entry_params.extend_from_slice(&arg_kinds);
        let sub = RegionContract::StructuredYield {
            entry_params,
            yield_kinds: res_kinds,
        };
        self.verify_region(body, &sub, Some(avail), defined)
    }

    /// Verifies `hlrir.scf.while` `init_args`, `cond_region`, and `body_region` contracts.
    ///
    /// # Arguments
    /// * `inst` - `ScfWhile` instruction.
    /// * `init_args` - Initial loop-carried operands.
    /// * `regions` - `(cond_region, body_region)` header and body [`RegionId`]s.
    /// * `avail` - Dominating values map.
    /// * `defined` - Function-wide defined [`ValId`] set.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on `init_args` or region mismatches.
    fn verify_scf_while(
        &self,
        inst: &HlInst,
        init_args: &[ValId],
        regions: (RegionId, RegionId),
        avail: &DomScope<'_>,
        defined: &mut BTreeSet<ValId>,
    ) -> RookResult<()> {
        let (cond_region, body_region) = regions;
        let res_kinds = Self::result_kinds(inst);
        let init_kinds = Self::lookup_kinds(init_args, avail);
        if res_kinds != init_kinds {
            return Err(hlrir_err(
                format!("scf.while {} result kinds do not match init_args", inst.id),
                inst.span,
            ));
        }
        let cond_c = RegionContract::WhileCond {
            iter_kinds: init_kinds.clone(),
        };
        let body_c = RegionContract::StructuredYield {
            entry_params: init_kinds,
            yield_kinds: res_kinds,
        };
        self.verify_region(cond_region, &cond_c, Some(avail), defined)?;
        self.verify_region(body_region, &body_c, Some(avail), defined)
    }

    /// Verifies terminator instructions (`return`, `yield`, `condition`, `br`, `cond_br`).
    ///
    /// # Arguments
    /// * `inst` - Terminator [`HlInst`].
    /// * `vblocks` - Pre-validated blocks in `region`.
    /// * `region` - Enclosing [`HlRegion`].
    /// * `contract` - Active [`RegionContract`].
    /// * `avail` - Dominating values map.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if terminator kind or branch target arguments mismatch.
    fn verify_terminator(
        inst: &HlInst,
        vblocks: &BTreeMap<BlockId, ValidatedBlock<'_>>,
        region: &HlRegion,
        contract: &RegionContract,
        avail: &DomScope<'_>,
    ) -> RookResult<()> {
        Self::require_zero_results(inst)?;
        match (&inst.op, contract) {
            (HlOp::Return { value }, RegionContract::FunctionBody { ret_kind }) => {
                Self::require_operand_kind(*value, *ret_kind, avail, inst)
            }
            (HlOp::Yield { values }, RegionContract::StructuredYield { yield_kinds, .. }) => {
                if &Self::lookup_kinds(values, avail) != yield_kinds {
                    return Err(hlrir_err("hlrir.yield operand mismatch", inst.span));
                }
                Ok(())
            }
            (HlOp::Condition { args, .. }, RegionContract::WhileCond { iter_kinds }) => {
                if &Self::lookup_kinds(args, avail) != iter_kinds {
                    return Err(hlrir_err("hlrir.condition operand mismatch", inst.span));
                }
                Ok(())
            }
            (HlOp::Br { target, args }, _) => {
                Self::verify_branch_edge(*target, args, vblocks, region, avail, inst)
            }
            (
                HlOp::CondBr {
                    then_bb,
                    then_args,
                    else_bb,
                    else_args,
                    ..
                },
                _,
            ) => {
                Self::verify_branch_edge(*then_bb, then_args, vblocks, region, avail, inst)?;
                Self::verify_branch_edge(*else_bb, else_args, vblocks, region, avail, inst)
            }
            _ => Err(hlrir_err(
                format!(
                    "terminator {} is invalid for enclosing region {}",
                    inst.id, region.id
                ),
                inst.span,
            )),
        }
    }

    /// Verifies that a CFG branch edge targets a block inside `region` with matching parameter arity/kinds.
    ///
    /// # Arguments
    /// * `target` - Destination [`BlockId`].
    /// * `args` - Passed [`ValId`] arguments.
    /// * `vblocks` - Pre-validated blocks in `region`.
    /// * `region` - Enclosing [`HlRegion`].
    /// * `avail` - Dominating values map.
    /// * `inst` - Branch [`HlInst`] for span reporting.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if `target` is outside `region` or arguments mismatch.
    fn verify_branch_edge(
        target: BlockId,
        args: &[ValId],
        vblocks: &BTreeMap<BlockId, ValidatedBlock<'_>>,
        region: &HlRegion,
        avail: &DomScope<'_>,
        inst: &HlInst,
    ) -> RookResult<()> {
        let Some(target_vb) = vblocks.get(&target) else {
            return Err(hlrir_err(
                format!("branch target {target} is not in region {}", region.id),
                inst.span,
            ));
        };
        let expected: Vec<ValueKindTag> = target_vb
            .block
            .params
            .iter()
            .map(|p| ValueKindTag::of(&p.ty))
            .collect();
        if Self::lookup_kinds(args, avail) != expected {
            return Err(hlrir_err(
                format!("branch to {target} argument mismatch"),
                inst.span,
            ));
        }
        Ok(())
    }

    /// Asserts `inst` defines zero results.
    ///
    /// # Arguments
    /// * `inst` - Instruction to check.
    ///
    /// # Returns
    /// `Ok(())` when `inst.results.is_empty()`.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] if `inst` defines results.
    fn require_zero_results(inst: &HlInst) -> RookResult<()> {
        if inst.results.is_empty() {
            Ok(())
        } else {
            Err(hlrir_err(
                format!("instruction {} must define 0 results", inst.id),
                inst.span,
            ))
        }
    }

    /// Asserts `inst` defines exactly 1 result of `expected` [`ValueKindTag`].
    ///
    /// # Arguments
    /// * `inst` - Instruction to check.
    /// * `expected` - Required [`ValueKindTag`].
    ///
    /// # Returns
    /// `Ok(())` when matched.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on arity or kind mismatch.
    fn require_single_result(inst: &HlInst, expected: ValueKindTag) -> RookResult<()> {
        match inst.results.as_slice() {
            [(_, ty)] if ValueKindTag::of(ty) == expected => Ok(()),
            _ => Err(hlrir_err(
                format!("instruction {} expected 1 {expected:?} result", inst.id),
                inst.span,
            )),
        }
    }

    /// Asserts `operand` has `expected` [`ValueKindTag`] in `avail`.
    ///
    /// # Arguments
    /// * `operand` - Operand [`ValId`].
    /// * `expected` - Expected [`ValueKindTag`].
    /// * `avail` - Dominating values map.
    /// * `inst` - Enclosing [`HlInst`].
    ///
    /// # Returns
    /// `Ok(())` when matched.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Ir`] on kind mismatch.
    fn require_operand_kind(
        operand: ValId,
        expected: ValueKindTag,
        avail: &DomScope<'_>,
        inst: &HlInst,
    ) -> RookResult<()> {
        if avail.get(operand) == Some(expected) {
            Ok(())
        } else {
            Err(hlrir_err(
                format!("operand {operand} in {} expected {expected:?}", inst.id),
                inst.span,
            ))
        }
    }

    /// Extracts [`ValueKindTag`]s for all results of `inst`.
    ///
    /// # Arguments
    /// * `inst` - Target [`HlInst`].
    ///
    /// # Returns
    /// Ordered result [`ValueKindTag`]s.
    fn result_kinds(inst: &HlInst) -> Vec<ValueKindTag> {
        inst.results
            .iter()
            .map(|(_, ty)| ValueKindTag::of(ty))
            .collect()
    }

    /// Resolves [`ValueKindTag`]s for a slice of already dominance-checked [`ValId`]s.
    ///
    /// # Arguments
    /// * `vals` - Dominated [`ValId`] slice.
    /// * `avail` - Dominating values map.
    ///
    /// # Returns
    /// Ordered [`ValueKindTag`] vector.
    fn lookup_kinds(vals: &[ValId], avail: &DomScope<'_>) -> Vec<ValueKindTag> {
        vals.iter().filter_map(|&v| avail.get(v)).collect()
    }
}
