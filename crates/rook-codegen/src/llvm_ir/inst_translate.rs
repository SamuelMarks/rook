// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Per-function [`MlirBlock`] and [`MlirInst`] translation into LLVM IR (`rook-codegen::llvm_ir::inst_translate`).

use super::types_abi::{LlvmTy, ScfForSpec, TargetLoweringFlags, normalize_llvm_const};
use crate::line_corr::OutputLineCursor;
use crate::mlir::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirInst, MlirOp, MlirType, MlirVal, sanitize_ident,
};
use core::fmt::Write as _;
use rook_core::PointerWidth;
use std::collections::BTreeMap;

/// Stateful per-function LLVM IR emitter using entry-block `alloca` slots (`mem2reg`-ready).
pub(super) struct LlvmFuncEmitter<'a> {
    /// Output LLVM IR text buffer.
    pub(super) out: &'a mut String,
    /// Full symbol name (`"rook_fn_<name>"`) of the function currently being emitted.
    pub(super) current_fn_sym: String,
    /// Target lowering flags (`PointerWidth`, WASM / Relaxed-SIMD / Tail-Call mode).
    pub(super) flags: TargetLoweringFlags,
    /// Recorded [`LlvmTy`] for every [`MlirVal`] in the function.
    pub(super) val_tys: BTreeMap<MlirVal, LlvmTy>,
    /// Signatures `(ret_ty, param_tys)` of in-module `@rook_fn_*` functions for direct/tail calls.
    pub(super) defined_funcs: &'a BTreeMap<String, (LlvmTy, Vec<LlvmTy>)>,
    /// External runtime helper declarations `(symbol, ret_ty, arg_tys)` collected across calls.
    pub(super) ext_decls: &'a mut BTreeMap<String, (String, Vec<String>)>,
    /// Distinct `f64` SIMD lane widths referenced by `@llvm.fma.v<N>f64` / `@llvm.sqrt.v<N>f64`.
    pub(super) used_f64_vec_lanes: &'a mut Vec<u32>,
    /// Mapping from 1-based `body_ir` line number to 1-based R source line number.
    pub(super) body_line_map: &'a mut BTreeMap<u32, u32>,
    /// Incremental line counter over `out`.
    pub(super) line_cursor: &'a mut OutputLineCursor,
    /// Counter for unique local temporary registers (`%t1`, `%t2`, ...) and basic-block labels.
    pub(super) tmp_id: u32,
}

impl LlvmFuncEmitter<'_> {
    /// Allocates a fresh temporary SSA register name (`%t1`, `%t2`, ...).
    ///
    /// # Returns
    /// Fresh `%t<N>` string.
    pub(super) fn fresh_reg(&mut self) -> String {
        self.tmp_id = self.tmp_id.saturating_add(1);
        format!("%t{}", self.tmp_id)
    }

    /// Allocates a fresh basic-block label suffix (`1`, `2`, ...).
    ///
    /// # Returns
    /// Monotonic label ID.
    pub(super) const fn fresh_label_id(&mut self) -> u32 {
        self.tmp_id = self.tmp_id.saturating_add(1);
        self.tmp_id
    }

    /// Looks up the [`LlvmTy`] of `v` (defaulting to `Ptr` for untyped handles).
    ///
    /// # Arguments
    /// * `v` - [`MlirVal`].
    ///
    /// # Returns
    /// [`LlvmTy`].
    pub(super) fn ty_of(&self, v: MlirVal) -> LlvmTy {
        self.val_tys.get(&v).copied().unwrap_or(LlvmTy::Ptr)
    }

    /// Emits a `load` from `%slot_m<id>` and returns `(reg_name, LlvmTy)`.
    ///
    /// # Arguments
    /// * `v` - [`MlirVal`] to read.
    ///
    /// # Returns
    /// `(loaded_ssa_reg, LlvmTy)`.
    pub(super) fn load_val(&mut self, v: MlirVal) -> (String, LlvmTy) {
        let ty = self.ty_of(v);
        let reg = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {reg} = load {}, ptr %slot_m{}",
            ty.as_llvm_str(),
            v.0
        );
        (reg, ty)
    }

    /// Emits a `store` of `reg` into `%slot_m<id>`.
    ///
    /// # Arguments
    /// * `v` - Destination [`MlirVal`].
    /// * `ty` - Stored [`LlvmTy`].
    /// * `reg` - Source SSA register/literal.
    pub(super) fn store_val(&mut self, v: MlirVal, ty: LlvmTy, reg: &str) {
        let _ = writeln!(
            self.out,
            "  store {} {reg}, ptr %slot_m{}",
            ty.as_llvm_str(),
            v.0
        );
    }

    /// Stores `reg` into `res_info` when `Some`.
    ///
    /// # Arguments
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result binding.
    /// * `reg` - Computed SSA register or literal.
    pub(super) fn store_opt(&mut self, res_info: Option<(MlirVal, LlvmTy)>, reg: &str) {
        if let Some((rv, rty)) = res_info {
            self.store_val(rv, rty, reg);
        }
    }

    /// Coerces a loop bound register `reg` of type `ty` into an `i64` SSA register.
    ///
    /// On 32-bit pointer targets (`PointerWidth::Bits32` such as `wasm32-*`), converts via
    /// `ptrtoint ptr %r to i32` followed by `zext i32 %p to i64` to preserve WebAssembly
    /// 32-bit address-mode folding in LLVM's selection DAG.
    ///
    /// # Arguments
    /// * `reg` - Loaded SSA register name.
    /// * `ty` - Source [`LlvmTy`] (`I64` for unboxed indices or `Ptr` for boxed `Sexp` bounds).
    ///
    /// # Returns
    /// `i64`-typed SSA register name.
    pub(super) fn as_i64_reg(&mut self, reg: String, ty: LlvmTy) -> String {
        if ty == LlvmTy::I64 {
            reg
        } else if self.flags.pointer_width == PointerWidth::Bits32 {
            let p32 = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {p32} = ptrtoint {} {reg} to i32",
                ty.as_llvm_str()
            );
            let conv = self.fresh_reg();
            let _ = writeln!(self.out, "  {conv} = zext i32 {p32} to i64");
            conv
        } else {
            let conv = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {conv} = ptrtoint {} {reg} to i64",
                ty.as_llvm_str()
            );
            conv
        }
    }

    /// Emits all instructions in `block`, storing any yielded values into `yield_targets`.
    ///
    /// # Arguments
    /// * `block` - [`MlirBlock`] to emit.
    /// * `fn_ret_ty` - Enclosing function return [`LlvmTy`].
    /// * `yield_targets` - Optional `alloca` slot names receiving `scf.yield` / `scf.condition` results.
    /// * `cond_slot` - Optional `i1` `alloca` slot name receiving `scf.condition` predicate.
    ///
    /// # Returns
    /// `true` if `block` ended with a `ret` terminator.
    pub(super) fn emit_block(
        &mut self,
        block: &MlirBlock,
        fn_ret_ty: LlvmTy,
        yield_targets: &[String],
        cond_slot: Option<&str>,
    ) -> bool {
        let mut idx = 0usize;
        while let Some(inst) = block.insts.get(idx) {
            let start_line = self.line_cursor.next_line_1based(self.out);
            if let Some(ref loc) = inst.loc {
                let _ = writeln!(self.out, " {}", loc.format_llvm_dbg_suffix());
            }
            let res_info = inst.result.map(|(v, mty)| (v, LlvmTy::from_mlir(mty)));
            let is_musttail = if let MlirOp::RuntimeCall { callee, args } = &inst.op
                && self.flags.has_tail_call
                && *callee == self.current_fn_sym
                && let Some((rv, rty)) = res_info
                && rty == fn_ret_ty
                && let Some(next_inst) = block.insts.get(idx.saturating_add(1))
                && matches!(next_inst.op, MlirOp::FuncReturn { value } if value == rv)
            {
                self.emit_musttail_self_return(callee, args, rty);
                true
            } else {
                false
            };
            idx = idx.saturating_add(1);
            let did_ret = if is_musttail {
                true
            } else {
                self.emit_single_inst_op(inst, res_info, fn_ret_ty, yield_targets, cond_slot)
            };
            if let Some(ref loc) = inst.loc {
                let end_line = self
                    .line_cursor
                    .last_written_line_1based(self.out, start_line);
                let src_line = loc.line.raw();
                for out_line in start_line..=end_line {
                    self.body_line_map.entry(out_line).or_insert(src_line);
                }
            }
            if did_ret {
                return true;
            }
        }
        false
    }

    /// Lowers the operation body of a single [`MlirInst`] into `self.out`.
    ///
    /// # Arguments
    /// * `inst` - Source [`MlirInst`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot binding.
    /// * `fn_ret_ty` - Enclosing function return [`LlvmTy`].
    /// * `yield_targets` - Optional `alloca` slot names for `scf.yield` / `scf.condition`.
    /// * `cond_slot` - Optional `i1` `alloca` slot name for `scf.condition`.
    ///
    /// # Returns
    /// `true` when `inst` emitted an unconditional `ret` terminator.
    fn emit_single_inst_op(
        &mut self,
        inst: &MlirInst,
        res_info: Option<(MlirVal, LlvmTy)>,
        fn_ret_ty: LlvmTy,
        yield_targets: &[String],
        cond_slot: Option<&str>,
    ) -> bool {
        let rty_or_ptr = res_info.map_or(LlvmTy::Ptr, |(_, t)| t);
        match &inst.op {
            MlirOp::ArithConstant { literal } => {
                let lit = normalize_llvm_const(literal, rty_or_ptr);
                self.store_opt(res_info, &lit);
            }
            MlirOp::MemRefAlloc { len, elem, no_na } => {
                self.emit_memref_alloc_op(*len, *elem, *no_na, res_info);
            }
            MlirOp::LinalgFill { value, dst } => self.emit_linalg_fill_op(*value, *dst),
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                ..
            } => self.emit_linalg_generic_comment(*kernel, *elem, inputs, *output, res_info),
            MlirOp::SimdElementalLoop {
                kernel,
                vec_ty,
                inputs,
                output,
                ..
            } => self.emit_simd_loop(*kernel, *vec_ty, inputs, *output, res_info),
            MlirOp::LinalgMatmul { lhs, rhs } => self.emit_linalg_matmul_op(*lhs, *rhs, res_info),
            MlirOp::MemRefDim { buffer } => self.emit_memref_dim_op(*buffer, res_info),
            MlirOp::MemRefLoad { buffer, index } => {
                self.emit_memref_load_op(*buffer, *index, rty_or_ptr, res_info);
            }
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => self.emit_memref_store_op(*value, *buffer, *index),
            MlirOp::ArithBinary { mnemonic, lhs, rhs } => {
                self.emit_arith_binary_op(mnemonic, *lhs, *rhs, rty_or_ptr, res_info);
            }
            MlirOp::UnaryIntrinsic { mnemonic, input } => {
                self.emit_unary_intrinsic_op(mnemonic, *input, res_info);
            }
            MlirOp::Retain { value } => self.emit_refcount_void_call("rook_rt_retain", *value),
            MlirOp::Release { value } => self.emit_refcount_void_call("rook_rt_release", *value),
            MlirOp::EnsureUnique { input } => self.emit_ensure_unique_op(*input, res_info),
            MlirOp::RuntimeCall { callee, args } => self.emit_runtime_call(callee, args, res_info),
            MlirOp::ScfIf {
                cond,
                then_body,
                else_body,
            } => self.emit_scf_if(*cond, then_body, else_body, fn_ret_ty, res_info),
            MlirOp::ScfFor {
                iv,
                lower,
                upper,
                iter_args,
                body,
            } => self.emit_scf_for(&ScfForSpec {
                iv: *iv,
                lower: *lower,
                upper: *upper,
                iter_args,
                body,
                fn_ret_ty,
                res_info,
            }),
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => self.emit_scf_while(init_args, cond_block, body_block, fn_ret_ty, res_info),
            MlirOp::ScfYield { values } => self.emit_scf_yield_op(values, yield_targets),
            MlirOp::ScfCondition { cond, args } => {
                self.emit_scf_condition_op(*cond, args, yield_targets, cond_slot);
            }
            MlirOp::FuncReturn { value } => return self.emit_func_return_op(*value, fn_ret_ty),
        }
        false
    }

    /// Emits `@rook_rt_fill_zero` for `MlirOp::LinalgFill`.
    ///
    /// # Arguments
    /// * `value` - Fill scalar [`MlirVal`].
    /// * `dst` - Destination buffer [`MlirVal`].
    fn emit_linalg_fill_op(&mut self, value: MlirVal, dst: MlirVal) {
        let (dst_r, _) = self.load_val(dst);
        let _ = self.load_val(value);
        let _ = writeln!(self.out, "  call void @rook_rt_fill_zero(ptr {dst_r})");
    }

    /// Emits scalar `linalg.generic` fallback comment and stores `output` into `res_info`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `elem` - [`MlirElemTy`].
    /// * `inputs` - Input buffer operands.
    /// * `output` - Output buffer operand.
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_linalg_generic_comment(
        &mut self,
        kernel: ElementalKernelOp,
        elem: MlirElemTy,
        inputs: &[MlirVal],
        output: MlirVal,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (out_r, _) = self.load_val(output);
        for &iv in inputs {
            let _ = self.load_val(iv);
        }
        let _ = writeln!(
            self.out,
            "  ; scalar linalg.generic {} ({})",
            kernel.as_str(),
            elem.as_str()
        );
        self.store_opt(res_info, &out_r);
    }

    /// Emits `@rook_rt_buf_len` for `MlirOp::MemRefDim`.
    ///
    /// # Arguments
    /// * `buffer` - Buffer [`MlirVal`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_memref_dim_op(&mut self, buffer: MlirVal, res_info: Option<(MlirVal, LlvmTy)>) {
        let (br, _) = self.load_val(buffer);
        let reg = self.fresh_reg();
        let _ = writeln!(self.out, "  {reg} = call i64 @rook_rt_buf_len(ptr {br})");
        self.store_opt(res_info, &reg);
    }

    /// Emits a scalar binary LLVM instruction for `MlirOp::ArithBinary`.
    ///
    /// # Arguments
    /// * `mnemonic` - MLIR arithmetic mnemonic.
    /// * `lhs` - Left [`MlirVal`].
    /// * `rhs` - Right [`MlirVal`].
    /// * `rty_or_ptr` - Result [`LlvmTy`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_arith_binary_op(
        &mut self,
        mnemonic: &str,
        lhs: MlirVal,
        rhs: MlirVal,
        rty_or_ptr: LlvmTy,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (lr, lty) = self.load_val(lhs);
        let (rr, _) = self.load_val(rhs);
        let reg = self.emit_llvm_binary(mnemonic, &lr, &rr, lty, rty_or_ptr);
        self.store_opt(res_info, &reg);
    }

    /// Emits a scalar unary LLVM instruction for `MlirOp::UnaryIntrinsic`.
    ///
    /// # Arguments
    /// * `mnemonic` - MLIR unary/math mnemonic.
    /// * `input` - Operand [`MlirVal`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_unary_intrinsic_op(
        &mut self,
        mnemonic: &str,
        input: MlirVal,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (ir, ity) = self.load_val(input);
        let reg = self.emit_llvm_unary(mnemonic, &ir, ity);
        self.store_opt(res_info, &reg);
    }

    /// Emits `call void @<callee>(ptr ...)` for `Retain` or `Release`.
    ///
    /// # Arguments
    /// * `callee` - Runtime symbol (`"rook_rt_retain"` or `"rook_rt_release"`).
    /// * `value` - Refcounted [`MlirVal`].
    fn emit_refcount_void_call(&mut self, callee: &str, value: MlirVal) {
        let (vr, _) = self.load_val(value);
        let _ = writeln!(self.out, "  call void @{callee}(ptr {vr})");
    }

    /// Emits `@rook_rt_ensure_unique` for `MlirOp::EnsureUnique`.
    ///
    /// # Arguments
    /// * `input` - Input [`MlirVal`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_ensure_unique_op(&mut self, input: MlirVal, res_info: Option<(MlirVal, LlvmTy)>) {
        let (ir, _) = self.load_val(input);
        let reg = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {reg} = call ptr @rook_rt_ensure_unique(ptr {ir})"
        );
        self.store_opt(res_info, &reg);
    }

    /// Emits `store` instructions writing `scf.yield` operands into `yield_targets`.
    ///
    /// # Arguments
    /// * `values` - Yielded [`MlirVal`]s.
    /// * `yield_targets` - Destination `alloca` slot names.
    fn emit_scf_yield_op(&mut self, values: &[MlirVal], yield_targets: &[String]) {
        for (yv, slot_name) in values.iter().zip(yield_targets.iter()) {
            let (yr, yty) = self.load_val(*yv);
            let _ = writeln!(
                self.out,
                "  store {} {yr}, ptr {slot_name}",
                yty.as_llvm_str()
            );
        }
    }

    /// Emits `@rook_rt_alloc_vec` for `MlirOp::MemRefAlloc`.
    ///
    /// # Arguments
    /// * `len` - Length [`MlirVal`].
    /// * `elem` - Element type [`MlirElemTy`].
    /// * `no_na` - `no_na` buffer header invariant.
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_memref_alloc_op(
        &mut self,
        len: MlirVal,
        elem: MlirElemTy,
        no_na: bool,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (len_r, _) = self.load_val(len);
        let elem_code = match elem {
            MlirElemTy::I1 => 1,
            MlirElemTy::I8 => 2,
            MlirElemTy::I32 => 3,
            MlirElemTy::I64 => 4,
            MlirElemTy::F64 => 5,
        };
        let reg = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {reg} = call ptr @rook_rt_alloc_vec(i64 {len_r}, i32 {elem_code}, i1 {no_na})"
        );
        self.store_opt(res_info, &reg);
    }

    /// Emits `@rook_rt_matmul_blas` (and native `@cblas_dgemm` symbol reference) for `LinalgMatmul`.
    ///
    /// # Arguments
    /// * `lhs` - Left matrix [`MlirVal`].
    /// * `rhs` - Right matrix [`MlirVal`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_linalg_matmul_op(
        &mut self,
        lhs: MlirVal,
        rhs: MlirVal,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (lr, _) = self.load_val(lhs);
        let (rr, _) = self.load_val(rhs);
        let dst = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {dst} = call ptr @rook_rt_matmul_blas(ptr {lr}, ptr {rr}) ; dispatches cblas_dgemm"
        );
        if !self.flags.is_wasm {
            self.ext_decls.insert(
                "cblas_dgemm".to_owned(),
                (
                    "void".to_owned(),
                    vec![
                        "i32".to_owned(),
                        "i32".to_owned(),
                        "i32".to_owned(),
                        "i32".to_owned(),
                        "i32".to_owned(),
                        "i32".to_owned(),
                        "double".to_owned(),
                        "ptr".to_owned(),
                        "i32".to_owned(),
                        "ptr".to_owned(),
                        "i32".to_owned(),
                        "double".to_owned(),
                        "ptr".to_owned(),
                        "i32".to_owned(),
                    ],
                ),
            );
            let _ = writeln!(
                self.out,
                "  call void @cblas_dgemm(i32 102, i32 111, i32 111, i32 0, i32 0, i32 0, double 1.0, ptr {lr}, i32 1, ptr {rr}, i32 1, double 0.0, ptr {dst}, i32 1)"
            );
        }
        self.store_opt(res_info, &dst);
    }

    /// Emits `getelementptr` + `load` for `MlirOp::MemRefLoad`.
    ///
    /// # Arguments
    /// * `buffer` - Source buffer [`MlirVal`].
    /// * `index` - Element index [`MlirVal`].
    /// * `rty_or_ptr` - Loaded [`LlvmTy`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result slot.
    fn emit_memref_load_op(
        &mut self,
        buffer: MlirVal,
        index: MlirVal,
        rty_or_ptr: LlvmTy,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (br, _) = self.load_val(buffer);
        let (ir, _) = self.load_val(index);
        let ptr_r = self.fresh_reg();
        let val_r = self.fresh_reg();
        let ts = rty_or_ptr.as_llvm_str();
        let _ = writeln!(
            self.out,
            "  {ptr_r} = getelementptr inbounds {ts}, ptr {br}, i64 {ir}"
        );
        let _ = writeln!(self.out, "  {val_r} = load {ts}, ptr {ptr_r}");
        self.store_opt(res_info, &val_r);
    }

    /// Emits `getelementptr` + `store` for `MlirOp::MemRefStore`.
    ///
    /// # Arguments
    /// * `value` - Value [`MlirVal`].
    /// * `buffer` - Target buffer [`MlirVal`].
    /// * `index` - Target index [`MlirVal`].
    fn emit_memref_store_op(&mut self, value: MlirVal, buffer: MlirVal, index: MlirVal) {
        let (vr, vty) = self.load_val(value);
        let (br, _) = self.load_val(buffer);
        let (ir, _) = self.load_val(index);
        let ptr_r = self.fresh_reg();
        let ts = vty.as_llvm_str();
        let _ = writeln!(
            self.out,
            "  {ptr_r} = getelementptr inbounds {ts}, ptr {br}, i64 {ir}"
        );
        let _ = writeln!(self.out, "  store {ts} {vr}, ptr {ptr_r}");
    }

    /// Emits predicate and loop-carried stores for `MlirOp::ScfCondition`.
    ///
    /// # Arguments
    /// * `cond` - Continuation predicate [`MlirVal`].
    /// * `args` - Forwarded [`MlirVal`]s.
    /// * `yield_targets` - Target `alloca` slot names.
    /// * `cond_slot` - Optional condition `alloca` slot name.
    fn emit_scf_condition_op(
        &mut self,
        cond: MlirVal,
        args: &[MlirVal],
        yield_targets: &[String],
        cond_slot: Option<&str>,
    ) {
        let (cr, cty) = self.load_val(cond);
        let cslot = cond_slot.unwrap_or("%slot_m1");
        if cty == LlvmTy::I1 {
            let _ = writeln!(self.out, "  store i1 {cr}, ptr {cslot}");
        } else {
            let _ = writeln!(self.out, "  store i1 false, ptr {cslot}");
        }
        for (av, slot_name) in args.iter().zip(yield_targets.iter()) {
            let (ar, aty) = self.load_val(*av);
            let _ = writeln!(
                self.out,
                "  store {} {ar}, ptr {slot_name}",
                aty.as_llvm_str()
            );
        }
    }

    /// Emits `ret` terminator for `MlirOp::FuncReturn`.
    ///
    /// # Arguments
    /// * `value` - Returned [`MlirVal`].
    /// * `fn_ret_ty` - Enclosing function return [`LlvmTy`].
    ///
    /// # Returns
    /// Always `true`.
    fn emit_func_return_op(&mut self, value: MlirVal, fn_ret_ty: LlvmTy) -> bool {
        let (vr, vty) = self.load_val(value);
        if vty == fn_ret_ty {
            let _ = writeln!(self.out, "  ret {} {vr}", fn_ret_ty.as_llvm_str());
        } else {
            let _ = writeln!(
                self.out,
                "  ret {} {}",
                fn_ret_ty.as_llvm_str(),
                fn_ret_ty.zero_lit()
            );
        }
        true
    }

    /// Emits a scalar binary `arith.*` instruction in LLVM IR.
    ///
    /// # Arguments
    /// * `mnemonic` - MLIR `arith.*` mnemonic.
    /// * `lr` - Left register.
    /// * `rr` - Right register.
    /// * `lty` - Operand [`LlvmTy`].
    /// * `rty` - Result [`LlvmTy`].
    ///
    /// # Returns
    /// Result SSA register name.
    fn emit_llvm_binary(
        &mut self,
        mnemonic: &str,
        lr: &str,
        rr: &str,
        lty: LlvmTy,
        rty: LlvmTy,
    ) -> String {
        let reg = self.fresh_reg();
        let ts = lty.as_llvm_str();
        match mnemonic {
            "arith.addf" => {
                let _ = writeln!(self.out, "  {reg} = fadd {ts} {lr}, {rr}");
            }
            "arith.subf" => {
                let _ = writeln!(self.out, "  {reg} = fsub {ts} {lr}, {rr}");
            }
            "arith.mulf" => {
                let _ = writeln!(self.out, "  {reg} = fmul {ts} {lr}, {rr}");
            }
            "arith.divf" => {
                let _ = writeln!(self.out, "  {reg} = fdiv {ts} {lr}, {rr}");
            }
            "arith.divsi" => {
                let _ = writeln!(self.out, "  {reg} = sdiv {ts} {lr}, {rr}");
            }
            "arith.addi" => {
                let _ = writeln!(self.out, "  {reg} = add {ts} {lr}, {rr}");
            }
            "arith.subi" => {
                let _ = writeln!(self.out, "  {reg} = sub {ts} {lr}, {rr}");
            }
            "arith.muli" => {
                let _ = writeln!(self.out, "  {reg} = mul {ts} {lr}, {rr}");
            }
            "arith.cmpf" => {
                let cmp_r = self.fresh_reg();
                let _ = writeln!(self.out, "  {cmp_r} = fcmp oeq {ts} {lr}, {rr}");
                if rty == LlvmTy::I1 {
                    return cmp_r;
                }
                let _ = writeln!(
                    self.out,
                    "  {reg} = zext i1 {cmp_r} to {}",
                    rty.as_llvm_str()
                );
            }
            "arith.cmpi" => {
                let cmp_r = self.fresh_reg();
                let _ = writeln!(self.out, "  {cmp_r} = icmp eq {ts} {lr}, {rr}");
                if rty == LlvmTy::I1 {
                    return cmp_r;
                }
                let _ = writeln!(
                    self.out,
                    "  {reg} = zext i1 {cmp_r} to {}",
                    rty.as_llvm_str()
                );
            }
            _ => {
                let op_kw = if rty == LlvmTy::Double { "fadd" } else { "add" };
                let _ = writeln!(
                    self.out,
                    "  {reg} = {op_kw} {} {}, {}",
                    rty.as_llvm_str(),
                    rty.zero_lit(),
                    rty.zero_lit()
                );
            }
        }
        reg
    }

    /// Emits a scalar unary `math.*` / `arith.negf` intrinsic in LLVM IR.
    ///
    /// # Arguments
    /// * `mnemonic` - MLIR mnemonic.
    /// * `ir` - Input register.
    /// * `ity` - Input [`LlvmTy`].
    ///
    /// # Returns
    /// Result SSA register name.
    fn emit_llvm_unary(&mut self, mnemonic: &str, ir: &str, ity: LlvmTy) -> String {
        let reg = self.fresh_reg();
        if ity == LlvmTy::Double {
            match mnemonic {
                "arith.negf" => {
                    let _ = writeln!(self.out, "  {reg} = fneg double {ir}");
                }
                "math.sqrt" => {
                    let _ = writeln!(
                        self.out,
                        "  {reg} = call double @llvm.sqrt.f64(double {ir})"
                    );
                }
                _ => {
                    let _ = writeln!(self.out, "  {reg} = fadd double {ir}, 0.0");
                }
            }
        } else {
            let ts = ity.as_llvm_str();
            let _ = writeln!(self.out, "  {reg} = sub {ts} {}, {ir}", ity.zero_lit());
        }
        reg
    }

    /// Emits a `musttail call` + immediate `ret` sequence for self-recursive tail calls when
    /// `+tail-call` is enabled (lowering directly to WebAssembly `return_call`).
    ///
    /// # Arguments
    /// * `callee` - Current function symbol name (`"rook_fn_<name>"`).
    /// * `args` - Argument [`MlirVal`]s.
    /// * `rty` - Enclosing function return [`LlvmTy`].
    fn emit_musttail_self_return(&mut self, callee: &str, args: &[MlirVal], rty: LlvmTy) {
        let mut call_args = Vec::with_capacity(args.len());
        for &av in args {
            let (ar, aty) = self.load_val(av);
            call_args.push(format!("{} {ar}", aty.as_llvm_str()));
        }
        let rts = rty.as_llvm_str();
        let reg = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {reg} = musttail call {rts} @{callee}({})",
            call_args.join(", ")
        );
        let _ = writeln!(self.out, "  ret {rts} {reg}");
    }

    /// Emits a `call` to a runtime C helper, recording its signature in `ext_decls`.
    ///
    /// # Arguments
    /// * `callee` - Symbol name.
    /// * `args` - Argument [`MlirVal`]s.
    /// * `res_info` - Optional `(MlirVal, LlvmTy)`.
    fn emit_runtime_call(
        &mut self,
        callee: &str,
        args: &[MlirVal],
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let mut call_args = Vec::with_capacity(args.len());
        let mut sig_tys = Vec::with_capacity(args.len());
        let mut arg_ltys = Vec::with_capacity(args.len());
        for &av in args {
            let (ar, aty) = self.load_val(av);
            let ts = aty.as_llvm_str();
            call_args.push(format!("{ts} {ar}"));
            sig_tys.push(ts);
            arg_ltys.push(aty);
        }
        let args_joined = call_args.join(", ");
        if let Some((rv, rty)) = res_info
            && self
                .defined_funcs
                .get(callee)
                .is_some_and(|(dr, dp)| *dr == rty && dp.as_slice() == arg_ltys.as_slice())
        {
            let rts = rty.as_llvm_str();
            let reg = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {reg} = tail call {rts} @{callee}({args_joined})"
            );
            self.store_val(rv, rty, &reg);
            return;
        }
        let arg_sig = sanitize_ident(&sig_tys.join("_"));
        if let Some((rv, rty)) = res_info {
            let rts = rty.as_llvm_str();
            let sym = format!(
                "{callee}_a{}_{}_{arg_sig}",
                args.len(),
                sanitize_ident(&rts)
            );
            self.ext_decls
                .entry(sym.clone())
                .or_insert_with(|| (rts.clone(), sig_tys));
            let reg = self.fresh_reg();
            let _ = writeln!(self.out, "  {reg} = call {rts} @{sym}({args_joined})");
            self.store_val(rv, rty, &reg);
        } else {
            let sym = format!("{callee}_a{}_void_{arg_sig}", args.len());
            self.ext_decls
                .entry(sym.clone())
                .or_insert_with(|| ("void".to_owned(), sig_tys));
            let _ = writeln!(self.out, "  call void @{sym}({args_joined})");
        }
    }

    /// Emits an `scf.if` diamond (`br i1 %cond, label %if_then, label %if_else`).
    ///
    /// # Arguments
    /// * `cond` - `i1` condition [`MlirVal`].
    /// * `then_body` - `then` [`MlirBlock`].
    /// * `else_body` - `else` [`MlirBlock`].
    /// * `fn_ret_ty` - Enclosing function return [`LlvmTy`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result.
    fn emit_scf_if(
        &mut self,
        cond: MlirVal,
        then_body: &MlirBlock,
        else_body: &MlirBlock,
        fn_ret_ty: LlvmTy,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (cr, cty) = self.load_val(cond);
        let i1_reg = if cty == LlvmTy::I1 {
            cr
        } else {
            let tmp = self.fresh_reg();
            let _ = writeln!(self.out, "  {tmp} = icmp ne ptr {cr}, null");
            tmp
        };
        let lid = self.fresh_label_id();
        let target_slots: Vec<String> =
            res_info.map_or_default(|(rv, _)| vec![format!("%slot_m{}", rv.0)]);
        let _ = writeln!(
            self.out,
            "  br i1 {i1_reg}, label %if_then_{lid}, label %if_else_{lid}"
        );
        let _ = writeln!(self.out, "if_then_{lid}:");
        let term_t = self.emit_block(then_body, fn_ret_ty, &target_slots, None);
        if !term_t {
            let _ = writeln!(self.out, "  br label %if_end_{lid}");
        }
        let _ = writeln!(self.out, "if_else_{lid}:");
        let term_e = self.emit_block(else_body, fn_ret_ty, &target_slots, None);
        if !term_e {
            let _ = writeln!(self.out, "  br label %if_end_{lid}");
        }
        let _ = writeln!(self.out, "if_end_{lid}:");
    }

    /// Emits a counted `scf.for` loop in LLVM IR.
    ///
    /// # Arguments
    /// * `spec` - [`ScfForSpec`] bundling induction variable, bounds, `iter_args`, body, and result.
    fn emit_scf_for(&mut self, spec: &ScfForSpec<'_>) {
        let (lb_r, lb_ty) = self.load_val(spec.lower);
        let lb_i64 = self.as_i64_reg(lb_r, lb_ty);
        self.store_val(spec.iv, LlvmTy::I64, &lb_i64);
        let mut iter_slots = Vec::with_capacity(spec.iter_args.len());
        for &(pv, init_v, mty) in spec.iter_args {
            let lty = LlvmTy::from_mlir(mty);
            let (ir, _) = self.load_val(init_v);
            self.store_val(pv, lty, &ir);
            iter_slots.push(format!("%slot_m{}", pv.0));
        }
        let lid = self.fresh_label_id();
        let _ = writeln!(self.out, "  br label %for_hdr_{lid}");
        let _ = writeln!(self.out, "for_hdr_{lid}:");
        let (cur_iv, _) = self.load_val(spec.iv);
        let (ub_r, ub_ty) = self.load_val(spec.upper);
        let ub_i64 = self.as_i64_reg(ub_r, ub_ty);
        let cmp_r = self.fresh_reg();
        let _ = writeln!(self.out, "  {cmp_r} = icmp sle i64 {cur_iv}, {ub_i64}");
        let _ = writeln!(
            self.out,
            "  br i1 {cmp_r}, label %for_body_{lid}, label %for_exit_{lid}"
        );
        let _ = writeln!(self.out, "for_body_{lid}:");
        let term = self.emit_block(spec.body, spec.fn_ret_ty, &iter_slots, None);
        if !term {
            let (iv2, _) = self.load_val(spec.iv);
            let next_iv = self.fresh_reg();
            let _ = writeln!(self.out, "  {next_iv} = add i64 {iv2}, 1");
            self.store_val(spec.iv, LlvmTy::I64, &next_iv);
            let _ = writeln!(self.out, "  br label %for_hdr_{lid}");
        }
        let _ = writeln!(self.out, "for_exit_{lid}:");
        if let (Some((rv, rty)), Some(&(pv, _, _))) = (spec.res_info, spec.iter_args.first()) {
            let (pr, _) = self.load_val(pv);
            self.store_val(rv, rty, &pr);
        }
    }

    /// Emits a structured `scf.while` loop in LLVM IR.
    ///
    /// # Arguments
    /// * `init_args` - `(param, init, ty)` loop-carried arguments.
    /// * `cond_block` - Condition [`MlirBlock`].
    /// * `body_block` - Body [`MlirBlock`].
    /// * `fn_ret_ty` - Enclosing function return [`LlvmTy`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)`.
    fn emit_scf_while(
        &mut self,
        init_args: &[(MlirVal, MlirVal, MlirType)],
        cond_block: &MlirBlock,
        body_block: &MlirBlock,
        fn_ret_ty: LlvmTy,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let mut iter_slots = Vec::with_capacity(init_args.len());
        for &(pv, init_v, mty) in init_args {
            let lty = LlvmTy::from_mlir(mty);
            let (ir, _) = self.load_val(init_v);
            self.store_val(pv, lty, &ir);
            iter_slots.push(format!("%slot_m{}", pv.0));
        }
        let lid = self.fresh_label_id();
        let cond_slot = format!("%wcond_{lid}");
        let _ = writeln!(self.out, "  {cond_slot} = alloca i1");
        let _ = writeln!(self.out, "  store i1 false, ptr {cond_slot}");
        let _ = writeln!(self.out, "  br label %while_cond_{lid}");
        let _ = writeln!(self.out, "while_cond_{lid}:");
        let _ = self.emit_block(cond_block, fn_ret_ty, &iter_slots, Some(&cond_slot));
        let cr = self.fresh_reg();
        let _ = writeln!(self.out, "  {cr} = load i1, ptr {cond_slot}");
        let _ = writeln!(
            self.out,
            "  br i1 {cr}, label %while_body_{lid}, label %while_exit_{lid}"
        );
        let _ = writeln!(self.out, "while_body_{lid}:");
        let term = self.emit_block(body_block, fn_ret_ty, &iter_slots, None);
        if !term {
            let _ = writeln!(self.out, "  br label %while_cond_{lid}");
        }
        let _ = writeln!(self.out, "while_exit_{lid}:");
        if let (Some((rv, rty)), Some(&(pv, _, _))) = (res_info, init_args.first()) {
            let (pr, _) = self.load_val(pv);
            self.store_val(rv, rty, &pr);
        }
    }
}
