// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Structured `RirModule` to `MlirModule` lowering and scalar/vector instruction translation (`rook-codegen::mlir::lower_rir`).

use super::{
    MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType, MlirVal,
    sanitize_ident,
};
use crate::context::{CodegenContext, MlirDialect};
use crate::line_corr::MlirSourceLoc;
use rook_core::Verified;
use rook_error::{EmptySourceProvider, RookResult, SourceProvider};
use rook_hlrir::{HlArithOp, HlMathOp, HlScalar, HlUnaryOp};
use rook_rir::{
    RirBlock, RirElemTy, RirFunc, RirInst, RirModule, RirOp, RirRegion, RirType, ValId,
};
use rook_source::SymbolInterner;
use std::collections::BTreeMap;

/// Parameter bundle for lowering a structured `RirOp::ScfFor` into `linalg.generic` or `scf.for`.
pub(super) struct ScfForLowerSpec<'a> {
    /// Lower bound [`ValId`].
    pub(super) lower: ValId,
    /// Upper bound [`ValId`].
    pub(super) upper: ValId,
    /// Initial loop-carried [`ValId`]s.
    pub(super) iter_args: &'a [ValId],
    /// Body [`rook_core::RegionId`].
    pub(super) body: rook_core::RegionId,
    /// Optional primary result `(MlirVal, MlirType)`.
    pub(super) res_pair: Option<(MlirVal, MlirType)>,
    /// Full `(ValId, RirType)` result list of the `ScfFor` instruction.
    pub(super) all_results: &'a [(ValId, RirType)],
}

/// Appends an `MlirOp::ArithConstant` instruction with `literal` to `out`.
///
/// # Arguments
/// * `out` - Destination [`MlirBlock`].
/// * `result` - Optional `(MlirVal, MlirType)` result pair.
/// * `literal` - Constant literal string.
fn push_const_lit(out: &mut MlirBlock, result: Option<(MlirVal, MlirType)>, literal: String) {
    push_op(out, result, MlirOp::ArithConstant { literal });
}

/// Appends a hex-encoded `f64` `MlirOp::ArithConstant` instruction to `out`.
///
/// # Arguments
/// * `out` - Destination [`MlirBlock`].
/// * `result` - Optional `(MlirVal, MlirType)` result pair.
/// * `val` - `RDouble` literal.
fn push_f64_lit(out: &mut MlirBlock, result: Option<(MlirVal, MlirType)>, val: rook_core::RDouble) {
    push_const_lit(out, result, format!("0x{:016x}", val.to_bits()));
}

/// Safe SSA value allocator and RIR-to-MLIR function lowering state.
pub(super) struct FuncLowerer<'a> {
    /// Shared [`SymbolInterner`].
    pub(super) interner: &'a SymbolInterner,
    /// Source map / provider resolving instruction byte spans into 1-based `(file, line, col)`.
    pub(super) sources: &'a dyn SourceProvider,
    /// Full [`RirModule`] for region/block/inst lookups.
    pub(super) rir: &'a RirModule,
    /// Mapping from RIR [`ValId`] to lowered `(MlirVal, MlirType)`.
    pub(super) val_map: BTreeMap<ValId, (MlirVal, MlirType)>,
    /// Next fresh 1-based [`MlirVal`] ID.
    pub(super) next_id: u32,
}

impl FuncLowerer<'_> {
    /// Allocates a fresh [`MlirVal`].
    ///
    /// # Returns
    /// Fresh [`MlirVal`].
    pub(super) const fn fresh_val(&mut self) -> MlirVal {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        MlirVal(id)
    }

    /// Binds an RIR [`ValId`] to a fresh [`MlirVal`] with lowered `rir_ty`.
    ///
    /// # Arguments
    /// * `vid` - Source RIR [`ValId`].
    /// * `rir_ty` - Source [`RirType`].
    ///
    /// # Returns
    /// `(MlirVal, MlirType)` pair.
    pub(super) fn bind_rir_val(&mut self, vid: ValId, rir_ty: RirType) -> (MlirVal, MlirType) {
        let mty = MlirType::from_rir_type(&rir_ty);
        let mv = self.fresh_val();
        self.val_map.insert(vid, (mv, mty));
        (mv, mty)
    }

    /// Resolves a previously bound RIR [`ValId`] (verified in-bounds by [`rook_rir::RirVerifier`]).
    ///
    /// # Arguments
    /// * `vid` - RIR [`ValId`].
    ///
    /// # Returns
    /// Lowered `(MlirVal, MlirType)`.
    pub(super) fn lookup_val(&self, vid: ValId) -> (MlirVal, MlirType) {
        self.val_map
            .get(&vid)
            .copied()
            .unwrap_or((MlirVal(1), MlirType::SexpStruct))
    }

    /// Resolves a slice of RIR [`ValId`]s into lowered [`MlirVal`]s.
    ///
    /// # Arguments
    /// * `ids` - Slice of RIR [`ValId`]s.
    ///
    /// # Returns
    /// Ordered `Vec<MlirVal>`.
    pub(super) fn lookup_many(&self, ids: &[ValId]) -> Vec<MlirVal> {
        ids.iter().map(|&id| self.lookup_val(id).0).collect()
    }

    /// Lowers an [`RirRegion`] into a single structured [`MlirBlock`].
    ///
    /// # Arguments
    /// * `reg_id` - Source [`rook_core::RegionId`].
    /// * `prebound_entry_params` - Optional pre-allocated [`MlirVal`]s for entry block parameters.
    ///
    /// # Returns
    /// Lowered [`MlirBlock`].
    pub(super) fn lower_region(
        &mut self,
        reg_id: rook_core::RegionId,
        prebound_entry_params: Option<&[(MlirVal, MlirType)]>,
    ) -> MlirBlock {
        let mut out = MlirBlock::default();
        let blocks: Vec<rook_core::BlockId> = self
            .rir
            .regions
            .get(reg_id.zero_index())
            .map_or_default(|r: &RirRegion| r.blocks.clone());
        for (b_idx, bb_id) in blocks.into_iter().enumerate() {
            let (params, inst_ids) = self
                .rir
                .blocks
                .get(bb_id.zero_index())
                .map_or_default(|b: &RirBlock| (b.params.clone(), b.insts.clone()));
            if b_idx == 0
                && let Some(pre) = prebound_entry_params
            {
                for (p, &mapped) in params.iter().zip(pre.iter()) {
                    self.val_map.insert(p.val, mapped);
                }
            } else {
                for p in &params {
                    let _ = self.bind_rir_val(p.val, p.ty);
                }
            }
            for inst in inst_ids
                .into_iter()
                .filter_map(|iid| self.rir.insts.get(iid.zero_index()).cloned())
            {
                self.lower_inst(&inst, &mut out);
            }
        }
        out
    }

    /// Lowers a single [`RirInst`] and appends corresponding [`MlirInst`]s to `out`.
    ///
    /// # Arguments
    /// * `inst` - Source [`RirInst`].
    /// * `out` - Destination [`MlirBlock`].
    fn lower_inst(&mut self, inst: &RirInst, out: &mut MlirBlock) {
        let start_len = out.insts.len();
        let loc = MlirSourceLoc::from_span(inst.span, self.sources);
        let res = inst
            .results
            .first()
            .map(|&(v, ty)| self.bind_rir_val(v, ty));
        self.dispatch_rir_op(inst, res, out);
        if loc.is_some() {
            for emitted in out.insts.iter_mut().skip(start_len) {
                emitted.loc.clone_from(&loc);
            }
        }
    }

    /// Dispatches `inst.op` to its corresponding MLIR lowering routine.
    ///
    /// # Arguments
    /// * `inst` - Source [`RirInst`].
    /// * `res` - Optional bound primary `(MlirVal, MlirType)` result.
    /// * `out` - Destination [`MlirBlock`].
    fn dispatch_rir_op(
        &mut self,
        inst: &RirInst,
        res: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        match &inst.op {
            RirOp::ConstIndex(n) => push_const_lit(out, res, n.to_string()),
            RirOp::ConstI1(b) => push_const_lit(out, res, b.to_string()),
            RirOp::ConstI32(ri) => push_const_lit(out, res, ri.raw_abi().to_string()),
            RirOp::ConstF64(rd) => push_f64_lit(out, res, *rd),
            RirOp::ConstScalar(sc) => self.lower_const_scalar_op(sc, res, out),
            RirOp::ConstVec { elem_ty, elements } => {
                self.lower_const_vec_op(*elem_ty, elements.len(), res, out);
            }
            RirOp::AllocVec {
                elem_ty,
                len,
                no_na,
            } => {
                self.lower_alloc_vec_op(*elem_ty, *len, *no_na, res, out);
            }
            RirOp::VecLen { input } => self.lower_vec_len_op(*input, res, out),
            RirOp::Retain { value } => self.lower_refcount_op(*value, true, None, out),
            RirOp::Release { value } => self.lower_refcount_op(*value, false, None, out),
            RirOp::EnsureUnique { input } => self.lower_ensure_unique_op(*input, res, out),
            RirOp::VecLoadUnboxed { base, index } => {
                self.lower_vec_load_op(*base, *index, res, out);
            }
            RirOp::VecStoreUnboxed { base, index, value } => {
                self.lower_vec_store_op(*base, *index, *value, out);
            }
            RirOp::UnboxedArith {
                op,
                lhs,
                rhs,
                checked_i32,
            } => {
                self.lower_unboxed_arith_op((*op, *lhs, *rhs, *checked_i32), res, out);
            }
            RirOp::UnboxedUnary { op, input } => self.lower_unboxed_unary_op(*op, *input, res, out),
            RirOp::UnboxedMath { op, input } => self.lower_unboxed_math_op(*op, *input, res, out),
            RirOp::MatMul { lhs, rhs } => self.lower_matmul_op(*lhs, *rhs, res, out),
            RirOp::ScfIf {
                cond,
                then_region,
                else_region,
            } => {
                self.lower_scf_if_op(*cond, *then_region, *else_region, res, out);
            }
            RirOp::ScfFor {
                lower,
                upper,
                iter_args,
                body,
            } => {
                self.lower_for((*lower, *upper, *body), iter_args, &inst.results, res, out);
            }
            RirOp::ScfWhile {
                init_args,
                cond_region,
                body_region,
            } => {
                self.lower_scf_while(init_args, *cond_region, *body_region, res, out);
            }
            RirOp::Yield { values } => self.lower_yield(values, out),
            RirOp::Condition { cond, args } => self.lower_scf_condition_op(*cond, args, out),
            RirOp::Return { value } => self.lower_ret(*value, out),
            other @ (RirOp::SeqBoxCreate { .. }
            | RirOp::SetNoNa { .. }
            | RirOp::BoxSexp { .. }
            | RirOp::UnboxVec { .. }
            | RirOp::FastGuard { .. }
            | RirOp::BroadcastLen { .. }
            | RirOp::SlowElemental { .. }
            | RirOp::SlowReduce { .. }
            | RirOp::Transpose { .. }
            | RirOp::Subset { .. }
            | RirOp::Subassign { .. }
            | RirOp::EnvAlloc
            | RirOp::EnvLoad { .. }
            | RirOp::EnvStore { .. }
            | RirOp::PromiseCreate { .. }
            | RirOp::PromiseForce { .. }
            | RirOp::ClosureCreate { .. }
            | RirOp::Call { .. }
            | RirOp::DispatchS3 { .. }
            | RirOp::Br { .. }
            | RirOp::CondBr { .. }) => self.lower_runtime_op(other, res, out),
        }
    }

    /// Lowers `RirOp::Retain` or `RirOp::Release`.
    ///
    /// # Arguments
    /// * `value` - Refcounted [`ValId`].
    /// * `is_retain` - `true` for `Retain`, `false` for `Release`.
    /// * `res` - Unused result slot (`None`).
    /// * `out` - Destination [`MlirBlock`].
    fn lower_refcount_op(
        &self,
        value: ValId,
        is_retain: bool,
        res: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (mv, _) = self.lookup_val(value);
        let op = if is_retain {
            MlirOp::Retain { value: mv }
        } else {
            MlirOp::Release { value: mv }
        };
        push_op(out, res, op);
    }

    /// Lowers `RirOp::EnsureUnique`.
    ///
    /// # Arguments
    /// * `input` - Input [`ValId`].
    /// * `res` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_ensure_unique_op(
        &self,
        input: ValId,
        res: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (mv, _) = self.lookup_val(input);
        push_op(out, res, MlirOp::EnsureUnique { input: mv });
    }

    /// Lowers `RirOp::UnboxedMath` into `MlirOp::UnaryIntrinsic`.
    ///
    /// # Arguments
    /// * `op` - [`HlMathOp`].
    /// * `input` - Operand [`ValId`].
    /// * `res` - Optional result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_unboxed_math_op(
        &self,
        op: HlMathOp,
        input: ValId,
        res: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (iv, _) = self.lookup_val(input);
        push_op(
            out,
            res,
            MlirOp::UnaryIntrinsic {
                mnemonic: math_op_mnemonic(op),
                input: iv,
            },
        );
    }

    /// Lowers `RirOp::ConstScalar` into a `@rook_rt_const_*` runtime call.
    ///
    /// # Arguments
    /// * `sc` - Scalar literal [`HlScalar`].
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_const_scalar_op(
        &self,
        sc: &HlScalar,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let lit = format_hl_scalar_const(sc, self.interner);
        push_op(
            out,
            res_pair,
            MlirOp::RuntimeCall {
                callee: format!("rook_rt_const_{lit}"),
                args: Vec::new(),
            },
        );
    }

    /// Lowers `RirOp::VecLoadUnboxed` into `MlirOp::MemRefLoad`.
    ///
    /// # Arguments
    /// * `base` - Base buffer [`ValId`].
    /// * `index` - Element index [`ValId`].
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_vec_load_op(
        &self,
        base: ValId,
        index: ValId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (bv, _) = self.lookup_val(base);
        let (iv, _) = self.lookup_val(index);
        push_op(
            out,
            res_pair,
            MlirOp::MemRefLoad {
                buffer: bv,
                index: iv,
            },
        );
    }

    /// Lowers `RirOp::VecStoreUnboxed` into `MlirOp::MemRefStore`.
    ///
    /// # Arguments
    /// * `base` - Base buffer [`ValId`].
    /// * `index` - Element index [`ValId`].
    /// * `value` - Stored scalar [`ValId`].
    /// * `out` - Destination [`MlirBlock`].
    fn lower_vec_store_op(&self, base: ValId, index: ValId, value: ValId, out: &mut MlirBlock) {
        let (bv, _) = self.lookup_val(base);
        let (iv, _) = self.lookup_val(index);
        let (vv, _) = self.lookup_val(value);
        push_op(
            out,
            None,
            MlirOp::MemRefStore {
                value: vv,
                buffer: bv,
                index: iv,
            },
        );
    }

    /// Lowers `RirOp::ConstVec` into `arith.constant` + `memref.alloc`.
    ///
    /// # Arguments
    /// * `elem_ty` - Element [`RirElemTy`].
    /// * `elem_count` - Constant element length.
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_const_vec_op(
        &mut self,
        elem_ty: RirElemTy,
        elem_count: usize,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let len_v = self.fresh_val();
        out.insts.push(MlirInst {
            result: Some((len_v, MlirType::Index)),
            op: MlirOp::ArithConstant {
                literal: elem_count.to_string(),
            },
            loc: None,
        });
        push_op(
            out,
            res_pair,
            MlirOp::MemRefAlloc {
                len: len_v,
                elem: MlirElemTy::from_rir_elem(elem_ty),
                no_na: true,
            },
        );
    }

    /// Lowers `RirOp::AllocVec` into `memref.alloc` + zero `linalg.fill`.
    ///
    /// # Arguments
    /// * `elem_ty` - Element [`RirElemTy`].
    /// * `len` - Length [`ValId`].
    /// * `no_na` - `no_na` buffer header invariant.
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_alloc_vec_op(
        &mut self,
        elem_ty: RirElemTy,
        len: ValId,
        no_na: bool,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (lv, _) = self.lookup_val(len);
        let melem = MlirElemTy::from_rir_elem(elem_ty);
        push_op(
            out,
            res_pair,
            MlirOp::MemRefAlloc {
                len: lv,
                elem: melem,
                no_na,
            },
        );
        let zero_v = self.fresh_val();
        let (z_ty, z_lit) = match melem {
            MlirElemTy::F64 => (MlirType::F64, "0.000000e+00"),
            MlirElemTy::I1 | MlirElemTy::I8 | MlirElemTy::I32 => (MlirType::I32, "0"),
            MlirElemTy::I64 => (MlirType::I64, "0"),
        };
        out.insts.push(MlirInst {
            result: Some((zero_v, z_ty)),
            op: MlirOp::ArithConstant {
                literal: z_lit.to_owned(),
            },
            loc: None,
        });
        let dst_v = res_pair.map_or(zero_v, |(dv, _)| dv);
        out.insts.push(MlirInst {
            result: None,
            op: MlirOp::LinalgFill {
                value: zero_v,
                dst: dst_v,
            },
            loc: None,
        });
    }

    /// Lowers `RirOp::VecLen` into `memref.dim` or `@rook_rt_vec_len`.
    ///
    /// # Arguments
    /// * `input` - Input vector [`ValId`].
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_vec_len_op(
        &self,
        input: ValId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (iv, ity) = self.lookup_val(input);
        if matches!(ity, MlirType::MemRef1D(_) | MlirType::MemRef2D(_)) {
            push_op(out, res_pair, MlirOp::MemRefDim { buffer: iv });
        } else {
            push_op(
                out,
                res_pair,
                MlirOp::RuntimeCall {
                    callee: "rook_rt_vec_len".to_owned(),
                    args: vec![iv],
                },
            );
        }
    }

    /// Lowers `RirOp::UnboxedArith` into `arith.*` or checked `@rook_rt_i32_*`.
    ///
    /// # Arguments
    /// * `spec` - `(op, lhs, rhs, checked_i32)` arithmetic operation and operands.
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_unboxed_arith_op(
        &self,
        spec: (HlArithOp, ValId, ValId, bool),
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (op, lhs, rhs, checked_i32) = spec;
        let (lv, lty) = self.lookup_val(lhs);
        let (rv, _) = self.lookup_val(rhs);
        if checked_i32 {
            push_op(
                out,
                res_pair,
                MlirOp::RuntimeCall {
                    callee: format!("rook_rt_i32_{}", op.as_str()),
                    args: vec![lv, rv],
                },
            );
        } else {
            let mnem = arith_op_mnemonic(op, lty == MlirType::F64);
            push_op(
                out,
                res_pair,
                MlirOp::ArithBinary {
                    mnemonic: mnem,
                    lhs: lv,
                    rhs: rv,
                },
            );
        }
    }

    /// Lowers `RirOp::UnboxedUnary` into `MlirOp::UnaryIntrinsic`.
    ///
    /// # Arguments
    /// * `op` - [`HlUnaryOp`].
    /// * `input` - Input [`ValId`].
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_unboxed_unary_op(
        &self,
        op: HlUnaryOp,
        input: ValId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (iv, ity) = self.lookup_val(input);
        let mnem = match (op, ity == MlirType::F64) {
            (HlUnaryOp::Neg, true) => "arith.negf",
            (HlUnaryOp::Neg, false) => "rook.negi",
            (HlUnaryOp::Plus, _) => "rook.pos",
            (HlUnaryOp::Not, _) => "rook.not",
        };
        push_op(
            out,
            res_pair,
            MlirOp::UnaryIntrinsic {
                mnemonic: mnem,
                input: iv,
            },
        );
    }

    /// Lowers `RirOp::MatMul` into `linalg.matmul` or `@rook_rt_matmul_sexp`.
    ///
    /// # Arguments
    /// * `lhs` - Left matrix [`ValId`].
    /// * `rhs` - Right matrix [`ValId`].
    /// * `res_pair` - Result `(MlirVal, MlirType)`.
    /// * `out` - Destination [`MlirBlock`].
    fn lower_matmul_op(
        &self,
        lhs: ValId,
        rhs: ValId,
        res_pair: Option<(MlirVal, MlirType)>,
        out: &mut MlirBlock,
    ) {
        let (lv, lty) = self.lookup_val(lhs);
        let (rv, rty) = self.lookup_val(rhs);
        if matches!(
            lty,
            MlirType::MemRef1D(MlirElemTy::F64) | MlirType::MemRef2D(MlirElemTy::F64)
        ) && matches!(
            rty,
            MlirType::MemRef1D(MlirElemTy::F64) | MlirType::MemRef2D(MlirElemTy::F64)
        ) {
            push_op(out, res_pair, MlirOp::LinalgMatmul { lhs: lv, rhs: rv });
        } else {
            push_op(
                out,
                res_pair,
                MlirOp::RuntimeCall {
                    callee: "rook_rt_matmul_sexp".to_owned(),
                    args: vec![lv, rv],
                },
            );
        }
    }
}

/// Appends an [`MlirInst`] to `out`.
///
/// # Arguments
/// * `out` - Destination [`MlirBlock`].
/// * `result` - Optional `(MlirVal, MlirType)`.
/// * `op` - [`MlirOp`].
pub(super) fn push_op(out: &mut MlirBlock, result: Option<(MlirVal, MlirType)>, op: MlirOp) {
    out.insts.push(MlirInst {
        result,
        op,
        loc: None,
    });
}

/// Lowers a verified [`RirModule`] into an upstream [`MlirModule`].
///
/// # Arguments
/// * `ctx` - Validated [`CodegenContext`] checking required dialects.
/// * `rir` - Typestate-verified [`RirModule`].
/// * `interner` - Shared [`SymbolInterner`].
///
/// # Returns
/// Unoptimized [`MlirModule`].
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if required dialects are missing or an RIR function is malformed.
pub fn lower_rir_to_mlir(
    ctx: &CodegenContext,
    rir: &Verified<RirModule>,
    interner: &SymbolInterner,
) -> RookResult<MlirModule> {
    lower_rir_to_mlir_with_sources(ctx, rir, interner, &EmptySourceProvider)
}

/// Lowers a verified [`RirModule`] into an upstream [`MlirModule`] while resolving 1-based
/// `loc("<file>":<line>:<col>)` source coordinates from `sources`.
///
/// # Arguments
/// * `ctx` - Validated [`CodegenContext`] checking required dialects.
/// * `rir` - Typestate-verified [`RirModule`].
/// * `interner` - Shared [`SymbolInterner`].
/// * `sources` - [`SourceProvider`] mapping instruction byte [`rook_core::Span`]s to `(file, line, col)`.
///
/// # Returns
/// Unoptimized [`MlirModule`] with populated [`MlirInst::loc`] provenance.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if required dialects are missing or an RIR function is malformed.
pub fn lower_rir_to_mlir_with_sources(
    ctx: &CodegenContext,
    rir: &Verified<RirModule>,
    interner: &SymbolInterner,
    sources: &dyn SourceProvider,
) -> RookResult<MlirModule> {
    for d in [
        MlirDialect::Func,
        MlirDialect::Arith,
        MlirDialect::Math,
        MlirDialect::Scf,
        MlirDialect::MemRef,
        MlirDialect::Linalg,
    ] {
        ctx.require_dialect(d)?;
    }
    let module = rir.inner();
    let funcs = module
        .funcs
        .iter()
        .map(|f| lower_rir_func(module, f, interner, sources))
        .collect();
    Ok(MlirModule {
        target_triple: ctx.target.triple.clone(),
        funcs,
    })
}

/// Lowers a single verified [`RirFunc`] into an [`MlirFunc`].
///
/// # Arguments
/// * `module` - Enclosing [`RirModule`].
/// * `func` - Source [`RirFunc`].
/// * `interner` - [`SymbolInterner`].
/// * `sources` - [`SourceProvider`] for resolving instruction source coordinates.
///
/// # Returns
/// Lowered [`MlirFunc`].
fn lower_rir_func(
    module: &RirModule,
    func: &RirFunc,
    interner: &SymbolInterner,
    sources: &dyn SourceProvider,
) -> MlirFunc {
    let mut lowerer = FuncLowerer {
        interner,
        sources,
        rir: module,
        val_map: BTreeMap::new(),
        next_id: 1,
    };
    let entry_params_rir = module
        .regions
        .get(func.body.zero_index())
        .and_then(|r| r.blocks.first().copied())
        .and_then(|bb_id| module.blocks.get(bb_id.zero_index()))
        .map_or_default(|bb| bb.params.clone());

    let mut params = Vec::with_capacity(entry_params_rir.len());
    for p in &entry_params_rir {
        params.push(lowerer.bind_rir_val(p.val, p.ty));
    }
    let body = lowerer.lower_region(func.body, Some(&params));
    let raw_name = sanitize_ident(interner.resolve(func.name).unwrap_or("fn_anon"));

    MlirFunc {
        sym_name: raw_name,
        params,
        ret_ty: MlirType::from_rir_type(&func.return_type),
        body,
        next_val: lowerer.next_id,
    }
}

/// Maps an [`HlArithOp`] to its upstream `arith` dialect mnemonic.
///
/// # Arguments
/// * `op` - [`HlArithOp`].
/// * `is_float` - `true` for `f64` lanes, `false` for integer/logical lanes.
///
/// # Returns
/// Static MLIR mnemonic.
const fn arith_op_mnemonic(op: HlArithOp, is_float: bool) -> &'static str {
    match (op, is_float) {
        (HlArithOp::Add, true) => "arith.addf",
        (HlArithOp::Add, false) => "arith.addi",
        (HlArithOp::Sub, true) => "arith.subf",
        (HlArithOp::Sub, false) => "arith.subi",
        (HlArithOp::Mul, true) => "arith.mulf",
        (HlArithOp::Mul, false) => "arith.muli",
        (HlArithOp::Div, true) => "arith.divf",
        (HlArithOp::Div | HlArithOp::IntDiv, false) => "arith.divsi",
        (HlArithOp::Pow, _) => "math.powf",
        (HlArithOp::IntDiv, true) => "rook.idivf",
        (HlArithOp::Modulo, true) => "arith.remf",
        (HlArithOp::Modulo, false) => "arith.remsi",
        (
            HlArithOp::Eq
            | HlArithOp::Ne
            | HlArithOp::Lt
            | HlArithOp::Le
            | HlArithOp::Gt
            | HlArithOp::Ge,
            true,
        ) => "arith.cmpf",
        (
            HlArithOp::Eq
            | HlArithOp::Ne
            | HlArithOp::Lt
            | HlArithOp::Le
            | HlArithOp::Gt
            | HlArithOp::Ge,
            false,
        ) => "arith.cmpi",
        (HlArithOp::And, _) => "arith.andi",
        (HlArithOp::Or, _) => "arith.ori",
    }
}

/// Maps an [`HlMathOp`] to its upstream `math` dialect mnemonic.
///
/// # Arguments
/// * `op` - [`HlMathOp`].
///
/// # Returns
/// Static `math.*` mnemonic.
const fn math_op_mnemonic(op: HlMathOp) -> &'static str {
    match op {
        HlMathOp::Sqrt => "math.sqrt",
        HlMathOp::Log => "math.log",
        HlMathOp::Exp => "math.exp",
        HlMathOp::Sin => "math.sin",
        HlMathOp::Cos => "math.cos",
        HlMathOp::Abs => "math.absf",
        HlMathOp::Floor => "math.floor",
        HlMathOp::Ceiling => "math.ceil",
        HlMathOp::Trunc => "math.trunc",
    }
}

/// Formats a compact alphanumeric tag for [`HlScalar`] constants.
///
/// # Arguments
/// * `sc` - [`HlScalar`].
/// * `interner` - [`SymbolInterner`].
///
/// # Returns
/// Sanitized scalar tag.
fn format_hl_scalar_const(sc: &HlScalar, interner: &SymbolInterner) -> String {
    match sc {
        HlScalar::Null => "null".to_owned(),
        HlScalar::Logical(l) => format!("log_{l:?}").to_lowercase(),
        HlScalar::Int(i) => format!("i32_{}", u32::from_ne_bytes(i.raw_abi().to_ne_bytes())),
        HlScalar::Double(d) => format!("f64_{:016x}", d.to_bits()),
        HlScalar::Complex(_) => "cplx".to_owned(),
        HlScalar::Raw(r) => format!("raw_{:02x}", r.byte()),
        HlScalar::Str(rook_core::InternedStr::Na) => "str_na".to_owned(),
        HlScalar::Str(rook_core::InternedStr::Present(sym)) => {
            let s = interner.resolve(*sym).unwrap_or("s");
            format!("str_{}", sanitize_ident(s))
        }
    }
}
