// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Structured `scf` control-flow, elemental `linalg.generic` loop lifting, and `@rook_rt_*` runtime-call lowering (`rook-codegen::mlir::lower_loops_rt`).

use super::lower_rir::{FuncLowerer, ScfForLowerSpec, push_op};
use super::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirInst, MlirOp, MlirType, MlirVal, sanitize_ident,
};
use rook_hlrir::{HlCallee, HlReduceKind};
use rook_rir::{RirOp, ValId};
use std::collections::BTreeMap;

impl FuncLowerer<'_> {
    /// Lowers `RirOp::ScfIf` into `MlirOp::ScfIf`.
    ///
    /// # Arguments
    /// * `cond` - Predicate [`ValId`].
    /// * `then_region` - `then` [`rook_core::RegionId`].
    /// * `else_region` - `else` [`rook_core::RegionId`].
    /// * `res_pair` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_scf_if_op(
        &mut self,
        cond: ValId,
        then_region: rook_core::RegionId,
        else_region: rook_core::RegionId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (cv, _) = self.lookup_val(cond);
        let then_b = self.lower_region(then_region, None);
        let else_b = self.lower_region(else_region, None);
        push_op(
            out,
            res_pair,
            MlirOp::ScfIf {
                cond: cv,
                then_body: then_b,
                else_body: else_b,
            },
        );
    }

    /// Lowers `RirOp::Condition` into `MlirOp::ScfCondition`.
    ///
    /// # Arguments
    /// * `cond` - Loop predicate [`ValId`].
    /// * `args` - Forwarded [`ValId`] arguments.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_scf_condition_op(&self, cond: ValId, args: &[ValId], out: &mut MlirBlock) {
        let (cv, _) = self.lookup_val(cond);
        let mvals = self.lookup_many(args);
        push_op(
            out,
            None,
            MlirOp::ScfCondition {
                cond: cv,
                args: mvals,
            },
        );
    }

    /// Lowers `RirOp::ScfFor` from compact tuple bounds `(lower, upper, body)`.
    ///
    /// # Arguments
    /// * `bounds` - `(lower, upper, body)` identifiers.
    /// * `iter_args` - Initial loop-carried [`ValId`]s.
    /// * `all_results` - Full `(ValId, RirType)` result list of the `ScfFor` instruction.
    /// * `res_pair` - Optional primary result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_for(
        &mut self,
        bounds: (ValId, ValId, rook_core::RegionId),
        iter_args: &[ValId],
        all_results: &[(ValId, rook_rir::RirType)],
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        self.lower_scf_for(
            &ScfForLowerSpec {
                lower: bounds.0,
                upper: bounds.1,
                iter_args,
                body: bounds.2,
                res_pair,
                all_results,
            },
            out,
        );
    }

    /// Lowers `RirOp::Yield` into `MlirOp::ScfYield`.
    ///
    /// # Arguments
    /// * `values` - Yielded [`ValId`]s.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_yield(&self, values: &[ValId], out: &mut MlirBlock) {
        push_op(
            out,
            None,
            MlirOp::ScfYield {
                values: self.lookup_many(values),
            },
        );
    }

    /// Lowers `RirOp::Return` into `MlirOp::FuncReturn`.
    ///
    /// # Arguments
    /// * `value` - Returned [`ValId`].
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_ret(&self, value: ValId, out: &mut MlirBlock) {
        push_op(
            out,
            None,
            MlirOp::FuncReturn {
                value: self.lookup_val(value).0,
            },
        );
    }

    /// Lowers `RirOp::ScfFor`, lifting canonical fast-path elemental loops directly into
    /// `linalg.generic` when eligible, or `scf.for` otherwise.
    ///
    /// # Arguments
    /// * `spec` - [`ScfForLowerSpec`] bundling bounds, `iter_args`, body region, and results.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_scf_for(&mut self, spec: &ScfForLowerSpec<'_>, out: &mut MlirBlock) {
        let (lb, _) = self.lookup_val(spec.lower);
        let (ub, _) = self.lookup_val(spec.upper);
        let iv = self.fresh_val();
        let mut entry_params = vec![(iv, MlirType::Index)];
        let mut mlir_iters = Vec::with_capacity(spec.iter_args.len());
        for &init_v in spec.iter_args {
            let (m_init, m_ty) = self.lookup_val(init_v);
            let p_val = self.fresh_val();
            entry_params.push((p_val, m_ty));
            mlir_iters.push((p_val, m_init, m_ty));
        }
        for (&(rv, _), &(pv, _, mty)) in spec.all_results.iter().zip(mlir_iters.iter()).skip(1) {
            self.val_map.insert(rv, (pv, mty));
        }
        let body_block = self.lower_region(spec.body, Some(&entry_params));
        if let Some((kernel, elem, inputs, init_buf)) =
            recognize_elemental_for_loop(iv, &mlir_iters, &body_block)
        {
            out.insts.push(MlirInst {
                result: spec.res_pair,
                op: MlirOp::LinalgGeneric1D {
                    kernel,
                    elem,
                    inputs,
                    output: init_buf,
                    tile_size: None,
                },
                loc: None,
            });
            return;
        }
        push_op(
            out,
            spec.res_pair,
            MlirOp::ScfFor {
                iv,
                lower: lb,
                upper: ub,
                iter_args: mlir_iters,
                body: body_block,
            },
        );
    }

    /// Lowers `RirOp::ScfWhile` into `MlirOp::ScfWhile`.
    ///
    /// # Arguments
    /// * `init_args` - Initial loop-carried [`ValId`]s.
    /// * `cond_region` - Condition [`rook_core::RegionId`].
    /// * `body_region` - Body [`rook_core::RegionId`].
    /// * `res_pair` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_scf_while(
        &mut self,
        init_args: &[ValId],
        cond_region: rook_core::RegionId,
        body_region: rook_core::RegionId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let mut mlir_inits = Vec::with_capacity(init_args.len());
        let mut cond_params = Vec::with_capacity(init_args.len());
        for &iv in init_args {
            let (m_init, m_ty) = self.lookup_val(iv);
            let pv = self.fresh_val();
            cond_params.push((pv, m_ty));
            mlir_inits.push((pv, m_init, m_ty));
        }
        let cond_block = self.lower_region(cond_region, Some(&cond_params));
        let body_block = self.lower_region(body_region, Some(&cond_params));
        push_op(
            out,
            res_pair,
            MlirOp::ScfWhile {
                init_args: mlir_inits,
                cond_block,
                body_block,
            },
        );
    }

    /// Lowers runtime-delegated `RirOp` variants (`FastGuard`, `SlowElemental`, `SlowReduce`,
    /// `Subset`, `Subassign`, `Env*`, `Promise*`, `ClosureCreate`, `Call`, `DispatchS3`, etc.)
    /// into `func.call @rook_rt_*` operations.
    ///
    /// # Arguments
    /// * `op` - Source [`RirOp`].
    /// * `res_pair` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    pub(super) fn lower_runtime_op(
        &mut self,
        op: &RirOp,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let operands = self.lookup_many(&op.direct_operands());
        let callee = self.format_runtime_callee(op);
        let effective_res = if op.is_zero_result_side_effect() {
            None
        } else {
            res_pair
        };
        push_op(
            out,
            effective_res,
            MlirOp::RuntimeCall {
                callee,
                args: operands,
            },
        );
    }

    /// Resolves the `@rook_rt_*` or `@rook_fn_*` callee symbol name for a runtime-delegated [`RirOp`].
    ///
    /// # Arguments
    /// * `op` - Source [`RirOp`].
    ///
    /// # Returns
    /// Mangled runtime callee symbol.
    fn format_runtime_callee(&mut self, op: &RirOp) -> String {
        match op {
            RirOp::FastGuard { unshadowed, .. } => {
                format!("rook_rt_fast_guard_u{}", u8::from(*unshadowed))
            }
            RirOp::BroadcastLen { .. } => "rook_rt_broadcast_len".to_owned(),
            RirOp::SetNoNa { no_na, .. } => format!("rook_rt_set_no_na_{}", u8::from(*no_na)),
            RirOp::BoxSexp { .. } => "rook_rt_box_sexp".to_owned(),
            RirOp::UnboxVec { elem_ty, .. } => format!("rook_rt_unbox_{}", elem_ty.as_str()),
            RirOp::SeqBoxCreate { .. } => "rook_rt_seq_create".to_owned(),
            RirOp::SlowElemental { kernel, .. } => {
                let kname = self.interner.resolve(*kernel).unwrap_or("slow_op");
                format!("rook_rt_slow_{}", sanitize_ident(kname))
            }
            RirOp::SlowReduce { kind, na_rm, .. } => format!(
                "rook_rt_reduce_{}_narm{}",
                reduce_name(*kind),
                u8::from(*na_rm)
            ),
            RirOp::Transpose { .. } => "rook_rt_transpose".to_owned(),
            RirOp::Subset { .. } => "rook_rt_subset".to_owned(),
            RirOp::Subassign { .. } => "rook_rt_subassign".to_owned(),
            RirOp::EnvAlloc => "rook_rt_env_alloc".to_owned(),
            RirOp::EnvLoad { sym, .. } => {
                let s = self.interner.resolve(*sym).unwrap_or("sym");
                format!("rook_rt_env_load_{}", sanitize_ident(s))
            }
            RirOp::EnvStore { sym, is_super, .. } => {
                let s = self.interner.resolve(*sym).unwrap_or("sym");
                format!(
                    "rook_rt_env_store_{}_s{}",
                    sanitize_ident(s),
                    u8::from(*is_super)
                )
            }
            RirOp::PromiseCreate { body, .. } => {
                let _ = self.lower_region(*body, None);
                "rook_rt_promise_create".to_owned()
            }
            RirOp::PromiseForce { .. } => "rook_rt_promise_force".to_owned(),
            RirOp::ClosureCreate { func, .. } => format!("rook_rt_closure_fn{}", func.raw()),
            RirOp::Call { callee, .. } => self.resolve_call_callee(*callee),
            RirOp::DispatchS3 { generic, .. } => {
                let g = self.interner.resolve(*generic).unwrap_or("s3");
                format!("rook_rt_dispatch_s3_{}", sanitize_ident(g))
            }
            RirOp::ConstScalar(_)
            | RirOp::ConstIndex(_)
            | RirOp::ConstI1(_)
            | RirOp::ConstI32(_)
            | RirOp::ConstF64(_)
            | RirOp::ConstVec { .. }
            | RirOp::AllocVec { .. }
            | RirOp::VecLen { .. }
            | RirOp::Retain { .. }
            | RirOp::Release { .. }
            | RirOp::EnsureUnique { .. }
            | RirOp::VecLoadUnboxed { .. }
            | RirOp::VecStoreUnboxed { .. }
            | RirOp::UnboxedArith { .. }
            | RirOp::UnboxedUnary { .. }
            | RirOp::UnboxedMath { .. }
            | RirOp::MatMul { .. }
            | RirOp::ScfIf { .. }
            | RirOp::ScfFor { .. }
            | RirOp::ScfWhile { .. }
            | RirOp::Return { .. }
            | RirOp::Yield { .. }
            | RirOp::Condition { .. }
            | RirOp::Br { .. }
            | RirOp::CondBr { .. } => "rook_rt_cfg_step".to_owned(),
        }
    }

    /// Formats the lowered callee symbol for an [`HlCallee`].
    ///
    /// # Arguments
    /// * `callee` - Target [`HlCallee`].
    ///
    /// # Returns
    /// Mangled callee symbol name.
    fn resolve_call_callee(&self, callee: HlCallee) -> String {
        match callee {
            HlCallee::Direct(fid) => {
                let raw = self
                    .rir
                    .funcs
                    .get(fid.zero_index())
                    .and_then(|f| self.interner.resolve(f.name).ok())
                    .unwrap_or("fn_anon");
                format!("rook_fn_{}", sanitize_ident(raw))
            }
            HlCallee::Builtin(sym) => {
                let s = self.interner.resolve(sym).unwrap_or("call");
                format!("rook_rt_call_{}", sanitize_ident(s))
            }
            HlCallee::Indirect(vid) => {
                let _ = self.lookup_val(vid);
                "rook_rt_call_indirect".to_owned()
            }
        }
    }
}

/// Recognizes a pure unboxed fast-path elemental `scf.for` body (`memref.load`s + `arith`/`math` + `memref.store` + `scf.yield`)
/// so it lowers directly to `linalg.generic` over 1-D `memref<?xf64>` / `memref<?xi32>`.
///
/// # Arguments
/// * `iv` - Induction variable [`MlirVal`].
/// * `iter_args` - Loop `iter_args` `(param, init_buf, ty)`.
/// * `body` - Lowered loop body [`MlirBlock`].
///
/// # Returns
/// `Some((kernel, elem_ty, input_buffers, init_output_buf))` when matched.
fn recognize_elemental_for_loop(
    iv: MlirVal,
    iter_args: &[(MlirVal, MlirVal, MlirType)],
    body: &MlirBlock,
) -> Option<(ElementalKernelOp, MlirElemTy, Vec<MlirVal>, MlirVal)> {
    let &[(out_param, init_buf, MlirType::MemRef1D(elem))] = iter_args else {
        return None;
    };
    if !matches!(elem, MlirElemTy::F64 | MlirElemTy::I32) {
        return None;
    }
    let mut loaded_from: BTreeMap<MlirVal, MlirVal> = BTreeMap::new();
    let mut computed: Option<(MlirVal, ElementalKernelOp, Vec<MlirVal>)> = None;
    let mut stored_ok = false;

    for inst in &body.insts {
        match &inst.op {
            MlirOp::MemRefLoad { buffer, index } => {
                if *index != iv || *buffer == out_param {
                    return None;
                }
                let res_v = inst.result.map_or(MlirVal(1), |(v, _)| v);
                loaded_from.insert(res_v, *buffer);
            }
            MlirOp::ArithBinary { mnemonic, lhs, rhs } => {
                let res_v = inst.result.map_or(MlirVal(1), |(v, _)| v);
                let b_lhs = *loaded_from.get(lhs)?;
                let b_rhs = *loaded_from.get(rhs)?;
                let k = match *mnemonic {
                    "arith.addf" | "arith.addi" => ElementalKernelOp::Add,
                    "arith.subf" | "arith.subi" => ElementalKernelOp::Sub,
                    "arith.mulf" | "arith.muli" => ElementalKernelOp::Mul,
                    "arith.divf" => ElementalKernelOp::Div,
                    _ => return None,
                };
                computed = Some((res_v, k, vec![b_lhs, b_rhs]));
            }
            MlirOp::UnaryIntrinsic {
                mnemonic: "math.sqrt",
                input,
            } => {
                let res_v = inst.result.map_or(MlirVal(1), |(v, _)| v);
                let b_in = *loaded_from.get(input)?;
                computed = Some((res_v, ElementalKernelOp::Sqrt, vec![b_in]));
            }
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => {
                if *buffer != out_param || *index != iv {
                    return None;
                }
                stored_ok = computed.as_ref().is_some_and(|(cv, _, _)| *cv == *value);
            }
            MlirOp::ScfYield { values } => {
                if values != &[out_param] {
                    return None;
                }
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgGeneric1D { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfIf { .. }
            | MlirOp::ScfFor { .. }
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => return None,
        }
    }
    let (_, kernel, inputs) = computed?;
    stored_ok.then_some((kernel, elem, inputs, init_buf))
}

/// Returns the short reduction suffix for [`HlReduceKind`].
///
/// # Arguments
/// * `kind` - [`HlReduceKind`].
///
/// # Returns
/// Static reduction name.
const fn reduce_name(kind: HlReduceKind) -> &'static str {
    match kind {
        HlReduceKind::Sum => "sum",
        HlReduceKind::Prod => "prod",
        HlReduceKind::Min => "min",
        HlReduceKind::Max => "max",
        HlReduceKind::Any => "any",
        HlReduceKind::All => "all",
    }
}
