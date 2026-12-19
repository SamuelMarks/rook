// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Translation of upstream [`MlirModule`] into target-configured LLVM IR (`.ll`) (`rook-codegen::llvm_ir`).
//!
//! Emits valid opaque-pointer LLVM IR configured with host `datalayout`, `triple`, CPU features
//! (`apple-m1` `+neon` / `x86-64-v3` `+avx2,+fma`), `<4 x double>` and `<8 x i32>` SIMD vector loops,
//! `@cblas_dgemm` / `@rook_rt_matmul_blas` BLAS dispatches, and balanced `@rook_rt_retain` /
//! `@rook_rt_release` COW reference-count calls.

use crate::context::{CodegenContext, OptLevel, codegen_err};
use crate::line_corr::{
    LineCorrelationMap, OutputLineCursor, next_output_line_1based, record_line_correlation,
    shift_line_correlations,
};
use crate::mlir::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType,
    MlirVal, sanitize_ident,
};
use crate::target_spec::{BinaryObjectFormat, CallingConvAbi};
use core::fmt::Write as _;
use rook_core::PointerWidth;
use rook_error::RookResult;
use std::collections::BTreeMap;

/// Lowered LLVM IR type corresponding to an [`MlirType`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum LlvmTy {
    /// `i1` boolean.
    I1,
    /// `i32` 32-bit integer.
    I32,
    /// `i64` 64-bit integer / index.
    I64,
    /// `double` 64-bit IEEE-754 float.
    Double,
    /// `ptr` opaque pointer (`memref` buffer / runtime handle / `Sexp*`).
    Ptr,
    /// `<4 x double>` 256-bit `f64` SIMD vector.
    VecF64(
        /// Lane count.
        u32,
    ),
    /// `<8 x i32>` 256-bit `i32` SIMD vector.
    VecI32(
        /// Lane count.
        u32,
    ),
}

impl LlvmTy {
    /// Maps an [`MlirType`] to its [`LlvmTy`] representation.
    ///
    /// # Arguments
    /// * `ty` - Source [`MlirType`].
    ///
    /// # Returns
    /// Lowered [`LlvmTy`].
    const fn from_mlir(ty: MlirType) -> Self {
        match ty {
            MlirType::Index | MlirType::I64 => Self::I64,
            MlirType::I1 => Self::I1,
            MlirType::I32 => Self::I32,
            MlirType::F64 => Self::Double,
            MlirType::MemRef1D(_)
            | MlirType::MemRef2D(_)
            | MlirType::SexpStruct
            | MlirType::LlvmPtr => Self::Ptr,
            MlirType::Vector {
                lanes,
                elem: MlirElemTy::F64,
            } => Self::VecF64(lanes),
            MlirType::Vector { lanes, elem: _ } => Self::VecI32(lanes),
        }
    }

    /// Formats the LLVM IR type token (`"double"`, `"ptr"`, `"<4 x double>"`, `"<8 x i32>"`).
    ///
    /// # Returns
    /// LLVM IR type string.
    fn as_llvm_str(self) -> String {
        match self {
            Self::I1 => "i1".to_owned(),
            Self::I32 => "i32".to_owned(),
            Self::I64 => "i64".to_owned(),
            Self::Double => "double".to_owned(),
            Self::Ptr => "ptr".to_owned(),
            Self::VecF64(n) => format!("<{n} x double>"),
            Self::VecI32(n) => format!("<{n} x i32>"),
        }
    }

    /// Zero/null initializer literal in LLVM IR for fallback initialization.
    ///
    /// # Returns
    /// Valid LLVM IR zero literal (`"0"`, `"0.0"`, `"null"`, `"zeroinitializer"`).
    const fn zero_lit(self) -> &'static str {
        match self {
            Self::I1 => "false",
            Self::I32 | Self::I64 => "0",
            Self::Double => "0.0",
            Self::Ptr => "null",
            Self::VecF64(_) | Self::VecI32(_) => "zeroinitializer",
        }
    }

    /// Total lane count for SIMD vector types (`1` for scalar types).
    ///
    /// # Returns
    /// Lane count (`>= 1`).
    const fn simd_lanes(self) -> u32 {
        match self {
            Self::VecF64(n) | Self::VecI32(n) => n,
            Self::I1 | Self::I32 | Self::I64 | Self::Double | Self::Ptr => 1,
        }
    }
}

/// Target lowering flags shared across per-function LLVM IR emission.
#[derive(Debug, Clone, Copy)]
struct TargetLoweringFlags {
    /// Target pointer width (`Bits32` on `wasm32`, `Bits64` on 64-bit targets).
    pointer_width: PointerWidth,
    /// `true` when emitting LLVM IR for a WebAssembly target (`wasm32-*` / `wasm64-*`).
    is_wasm: bool,
    /// `true` when `+relaxed-simd` is enabled in `target-features`.
    has_relaxed_simd: bool,
    /// `true` when `+tail-call` is enabled in `target-features`.
    has_tail_call: bool,
}

/// Stateful per-function LLVM IR emitter using entry-block `alloca` slots (`mem2reg`-ready).
struct LlvmFuncEmitter<'a> {
    /// Output LLVM IR text buffer.
    out: &'a mut String,
    /// Full symbol name (`"rook_fn_<name>"`) of the function currently being emitted.
    current_fn_sym: String,
    /// Target lowering flags (`PointerWidth`, WASM / Relaxed-SIMD / Tail-Call mode).
    flags: TargetLoweringFlags,
    /// Recorded [`LlvmTy`] for every [`MlirVal`] in the function.
    val_tys: BTreeMap<MlirVal, LlvmTy>,
    /// Signatures `(ret_ty, param_tys)` of in-module `@rook_fn_*` functions for direct/tail calls.
    defined_funcs: &'a BTreeMap<String, (LlvmTy, Vec<LlvmTy>)>,
    /// External runtime helper declarations `(symbol, ret_ty, arg_tys)` collected across calls.
    ext_decls: &'a mut BTreeMap<String, (String, Vec<String>)>,
    /// Distinct `f64` SIMD lane widths referenced by `@llvm.fma.v<N>f64` / `@llvm.sqrt.v<N>f64`.
    used_f64_vec_lanes: &'a mut Vec<u32>,
    /// Mapping from 1-based `body_ir` line number to 1-based R source line number.
    body_line_map: &'a mut BTreeMap<u32, u32>,
    /// Incremental line counter over `out`.
    line_cursor: &'a mut OutputLineCursor,
    /// Counter for unique local temporary registers (`%t1`, `%t2`, ...) and basic-block labels.
    tmp_id: u32,
}

impl LlvmFuncEmitter<'_> {
    /// Allocates a fresh temporary SSA register name (`%t1`, `%t2`, ...).
    ///
    /// # Returns
    /// Fresh `%t<N>` string.
    fn fresh_reg(&mut self) -> String {
        self.tmp_id = self.tmp_id.saturating_add(1);
        format!("%t{}", self.tmp_id)
    }

    /// Allocates a fresh basic-block label suffix (`1`, `2`, ...).
    ///
    /// # Returns
    /// Monotonic label ID.
    const fn fresh_label_id(&mut self) -> u32 {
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
    fn ty_of(&self, v: MlirVal) -> LlvmTy {
        self.val_tys.get(&v).copied().unwrap_or(LlvmTy::Ptr)
    }

    /// Emits a `load` from `%slot_m<id>` and returns `(reg_name, LlvmTy)`.
    ///
    /// # Arguments
    /// * `v` - [`MlirVal`] to read.
    ///
    /// # Returns
    /// `(loaded_ssa_reg, LlvmTy)`.
    fn load_val(&mut self, v: MlirVal) -> (String, LlvmTy) {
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
    fn store_val(&mut self, v: MlirVal, ty: LlvmTy, reg: &str) {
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
    fn store_opt(&mut self, res_info: Option<(MlirVal, LlvmTy)>, reg: &str) {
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
    fn as_i64_reg(&mut self, reg: String, ty: LlvmTy) -> String {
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

    /// Emits a target-optimal `f64` SIMD vector multiply-add `(a * b) + c`.
    ///
    /// - Native targets (`x86_64`, `aarch64`): `@llvm.fma.v<lanes>f64`.
    /// - WebAssembly `+relaxed-simd`: `@llvm.fmuladd.v<lanes>f64` (`f64x2.relaxed_madd`).
    /// - WebAssembly baseline (`+simd128` / `mvp`): contracted `fmul` + `fadd` (zero `libm::fma` trap).
    ///
    /// # Arguments
    /// * `vts` - LLVM vector type token (e.g., `"<2 x double>"` or `"<4 x double>"`).
    /// * `lanes` - Vector lane count.
    /// * `a` - Multiplicand register.
    /// * `b` - Multiplier register.
    /// * `c` - Addend register.
    ///
    /// # Returns
    /// Result vector SSA register name.
    fn emit_vec_mul_add(&mut self, vts: &str, lanes: u32, a: &str, b: &str, c: &str) -> String {
        if self.flags.is_wasm {
            if self.flags.has_relaxed_simd {
                let res = self.fresh_reg();
                let _ = writeln!(
                    self.out,
                    "  {res} = call {vts} @llvm.fmuladd.v{lanes}f64({vts} {a}, {vts} {b}, {vts} {c})"
                );
                res
            } else {
                let prod = self.fresh_reg();
                let _ = writeln!(self.out, "  {prod} = fmul contract {vts} {a}, {b}");
                let res = self.fresh_reg();
                let _ = writeln!(self.out, "  {res} = fadd contract {vts} {prod}, {c}");
                res
            }
        } else {
            let res = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {res} = call {vts} @llvm.fma.v{lanes}f64({vts} {a}, {vts} {b}, {vts} {c})"
            );
            res
        }
    }

    /// Emits a target-optimal scalar `double` multiply-add `(a * b) + c`.
    ///
    /// # Arguments
    /// * `a` - Multiplicand register.
    /// * `b` - Multiplier register.
    /// * `c` - Addend register.
    ///
    /// # Returns
    /// Result `double` SSA register name.
    fn emit_scalar_mul_add(&mut self, a: &str, b: &str, c: &str) -> String {
        if self.flags.is_wasm {
            let prod = self.fresh_reg();
            let _ = writeln!(self.out, "  {prod} = fmul contract double {a}, {b}");
            let res = self.fresh_reg();
            let _ = writeln!(self.out, "  {res} = fadd contract double {prod}, {c}");
            res
        } else {
            let res = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {res} = call double @llvm.fma.f64(double {a}, double {b}, double {c})"
            );
            res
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
    #[allow(clippy::too_many_lines)]
    fn emit_block(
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
    #[allow(clippy::too_many_lines)]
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
                let (len_r, _) = self.load_val(*len);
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
                    "  {reg} = call ptr @rook_rt_alloc_vec(i64 {len_r}, i32 {elem_code}, i1 {})",
                    *no_na
                );
                self.store_opt(res_info, &reg);
            }
            MlirOp::LinalgFill { value, dst } => {
                let (dst_r, _) = self.load_val(*dst);
                let _ = self.load_val(*value);
                let _ = writeln!(self.out, "  call void @rook_rt_fill_zero(ptr {dst_r})");
            }
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                ..
            } => {
                let (out_r, _) = self.load_val(*output);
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
            MlirOp::SimdElementalLoop {
                kernel,
                vec_ty,
                inputs,
                output,
                ..
            } => self.emit_simd_loop(*kernel, *vec_ty, inputs, *output, res_info),
            MlirOp::LinalgMatmul { lhs, rhs } => {
                let (lr, _) = self.load_val(*lhs);
                let (rr, _) = self.load_val(*rhs);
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
            MlirOp::MemRefDim { buffer } => {
                let (br, _) = self.load_val(*buffer);
                let reg = self.fresh_reg();
                let _ = writeln!(self.out, "  {reg} = call i64 @rook_rt_buf_len(ptr {br})");
                self.store_opt(res_info, &reg);
            }
            MlirOp::MemRefLoad { buffer, index } => {
                let (br, _) = self.load_val(*buffer);
                let (ir, _) = self.load_val(*index);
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
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => {
                let (vr, vty) = self.load_val(*value);
                let (br, _) = self.load_val(*buffer);
                let (ir, _) = self.load_val(*index);
                let ptr_r = self.fresh_reg();
                let ts = vty.as_llvm_str();
                let _ = writeln!(
                    self.out,
                    "  {ptr_r} = getelementptr inbounds {ts}, ptr {br}, i64 {ir}"
                );
                let _ = writeln!(self.out, "  store {ts} {vr}, ptr {ptr_r}");
            }
            MlirOp::ArithBinary { mnemonic, lhs, rhs } => {
                let (lr, lty) = self.load_val(*lhs);
                let (rr, _) = self.load_val(*rhs);
                let reg = self.emit_llvm_binary(mnemonic, &lr, &rr, lty, rty_or_ptr);
                self.store_opt(res_info, &reg);
            }
            MlirOp::UnaryIntrinsic { mnemonic, input } => {
                let (ir, ity) = self.load_val(*input);
                let reg = self.emit_llvm_unary(mnemonic, &ir, ity);
                self.store_opt(res_info, &reg);
            }
            MlirOp::Retain { value } => {
                let (vr, _) = self.load_val(*value);
                let _ = writeln!(self.out, "  call void @rook_rt_retain(ptr {vr})");
            }
            MlirOp::Release { value } => {
                let (vr, _) = self.load_val(*value);
                let _ = writeln!(self.out, "  call void @rook_rt_release(ptr {vr})");
            }
            MlirOp::EnsureUnique { input } => {
                let (ir, _) = self.load_val(*input);
                let reg = self.fresh_reg();
                let _ = writeln!(
                    self.out,
                    "  {reg} = call ptr @rook_rt_ensure_unique(ptr {ir})"
                );
                self.store_opt(res_info, &reg);
            }
            MlirOp::RuntimeCall { callee, args } => {
                self.emit_runtime_call(callee, args, res_info);
            }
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
            } => self.emit_scf_for(*iv, *lower, *upper, iter_args, body, fn_ret_ty, res_info),
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => self.emit_scf_while(init_args, cond_block, body_block, fn_ret_ty, res_info),
            MlirOp::ScfYield { values } => {
                for (yv, slot_name) in values.iter().zip(yield_targets.iter()) {
                    let (yr, yty) = self.load_val(*yv);
                    let _ = writeln!(
                        self.out,
                        "  store {} {yr}, ptr {slot_name}",
                        yty.as_llvm_str()
                    );
                }
            }
            MlirOp::ScfCondition { cond, args } => {
                let (cr, cty) = self.load_val(*cond);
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
            MlirOp::FuncReturn { value } => {
                let (vr, vty) = self.load_val(*value);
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
                return true;
            }
        }
        false
    }

    /// Emits a strip-mined hardware SIMD loop (`<N x double>` / `<N x i32>`) plus scalar remainder
    /// cleanup loop for `SimdElementalLoop`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `vec_ty` - SIMD [`MlirType`].
    /// * `inputs` - Input buffer [`MlirVal`]s.
    /// * `output` - Output buffer [`MlirVal`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result.
    #[allow(clippy::too_many_lines)]
    fn emit_simd_loop(
        &mut self,
        kernel: ElementalKernelOp,
        vec_ty: MlirType,
        inputs: &[MlirVal],
        output: MlirVal,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let llvm_vty = LlvmTy::from_mlir(vec_ty);
        let lanes = llvm_vty.simd_lanes().max(1);
        let is_f64 = matches!(llvm_vty, LlvmTy::VecF64(_));
        if is_f64 && !self.used_f64_vec_lanes.contains(&lanes) {
            self.used_f64_vec_lanes.push(lanes);
        }
        let vts = llvm_vty.as_llvm_str();
        let scalar_ts = if is_f64 { "double" } else { "i32" };
        let scalar_zero = if is_f64 { "0.0" } else { "0" };
        let (out_ptr, _) = self.load_val(output);
        let mut in_ptrs = Vec::with_capacity(inputs.len());
        for &in_buf in inputs {
            let (in_ptr, _) = self.load_val(in_buf);
            in_ptrs.push(in_ptr);
        }

        let lid = self.fresh_label_id();
        let idx_slot = format!("%simd_idx_{lid}");
        let _ = writeln!(self.out, "  {idx_slot} = alloca i64");
        let _ = writeln!(self.out, "  store i64 0, ptr {idx_slot}");
        let n_reg = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {n_reg} = call i64 @rook_rt_buf_len(ptr {out_ptr})"
        );
        let vec_end = self.fresh_reg();
        let lanes_i64 = i64::from(lanes);
        let mask_i64 = lanes_i64.wrapping_neg();
        let _ = writeln!(self.out, "  {vec_end} = and i64 {n_reg}, {mask_i64}");
        let _ = writeln!(self.out, "  br label %simd_vec_hdr_{lid}");

        let _ = writeln!(self.out, "simd_vec_hdr_{lid}:");
        let vec_pos = self.fresh_reg();
        let _ = writeln!(self.out, "  {vec_pos} = load i64, ptr {idx_slot}");
        let vcmp = self.fresh_reg();
        let _ = writeln!(self.out, "  {vcmp} = icmp slt i64 {vec_pos}, {vec_end}");
        let _ = writeln!(
            self.out,
            "  br i1 {vcmp}, label %simd_vec_body_{lid}, label %simd_rem_hdr_{lid}"
        );

        let _ = writeln!(self.out, "simd_vec_body_{lid}:");
        let mut loaded_vecs = Vec::with_capacity(in_ptrs.len());
        for in_ptr in &in_ptrs {
            let gep = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {gep} = getelementptr inbounds {scalar_ts}, ptr {in_ptr}, i64 {vec_pos}"
            );
            let vreg = self.fresh_reg();
            let _ = writeln!(self.out, "  {vreg} = load {vts}, ptr {gep}, align 8");
            loaded_vecs.push(vreg);
        }
        let z = llvm_vty.zero_lit();
        let v0 = loaded_vecs.first().map_or(z, String::as_str);
        let v1 = loaded_vecs.get(1).map_or(z, String::as_str);
        let v2 = loaded_vecs.get(2).map_or(z, String::as_str);
        let v3 = loaded_vecs.get(3).map_or(z, String::as_str);
        let res_vec = match (kernel, is_f64) {
            (ElementalKernelOp::Add, true) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fadd {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Add, false) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = add {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Sub, true) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fsub {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Sub, false) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = sub {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Mul, true) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fmul {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Mul, false) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = mul {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Div, _) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fdiv {vts} {v0}, {v1}");
                r
            }
            (ElementalKernelOp::Fma, _) => self.emit_vec_mul_add(&vts, lanes, v0, v1, v2),
            (ElementalKernelOp::Fms, _) => {
                let neg_c = self.fresh_reg();
                let _ = writeln!(self.out, "  {neg_c} = fneg {vts} {v2}");
                self.emit_vec_mul_add(&vts, lanes, v0, v1, &neg_c)
            }
            (ElementalKernelOp::SubAdd, _) => {
                let diff_v = self.fresh_reg();
                let _ = writeln!(self.out, "  {diff_v} = fsub {vts} {v0}, {v1}");
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fadd {vts} {diff_v}, {v2}");
                r
            }
            (ElementalKernelOp::ScaledMulAdd, _) => {
                let prod_v = self.fresh_reg();
                let _ = writeln!(self.out, "  {prod_v} = fmul {vts} {v0}, {v1}");
                self.emit_vec_mul_add(&vts, lanes, &prod_v, v2, v3)
            }
            (ElementalKernelOp::SumSq2, _) => {
                let sq1 = self.fresh_reg();
                let _ = writeln!(self.out, "  {sq1} = fmul {vts} {v1}, {v1}");
                self.emit_vec_mul_add(&vts, lanes, v0, v0, &sq1)
            }
            (ElementalKernelOp::Sqrt, _) => {
                let r = self.fresh_reg();
                let _ = writeln!(
                    self.out,
                    "  {r} = call {vts} @llvm.sqrt.v{lanes}f64({vts} {v0})"
                );
                r
            }
        };
        let out_gep = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {out_gep} = getelementptr inbounds {scalar_ts}, ptr {out_ptr}, i64 {vec_pos}"
        );
        let _ = writeln!(self.out, "  store {vts} {res_vec}, ptr {out_gep}, align 8");
        let next_vec_pos = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {next_vec_pos} = add i64 {vec_pos}, {lanes_i64}"
        );
        let _ = writeln!(self.out, "  store i64 {next_vec_pos}, ptr {idx_slot}");
        let _ = writeln!(self.out, "  br label %simd_vec_hdr_{lid}, !llvm.loop !0");

        let _ = writeln!(self.out, "simd_rem_hdr_{lid}:");
        let rem_pos = self.fresh_reg();
        let _ = writeln!(self.out, "  {rem_pos} = load i64, ptr {idx_slot}");
        let rcmp = self.fresh_reg();
        let _ = writeln!(self.out, "  {rcmp} = icmp slt i64 {rem_pos}, {n_reg}");
        let _ = writeln!(
            self.out,
            "  br i1 {rcmp}, label %simd_rem_body_{lid}, label %simd_exit_{lid}"
        );

        let _ = writeln!(self.out, "simd_rem_body_{lid}:");
        let mut loaded_scalars = Vec::with_capacity(in_ptrs.len());
        for in_ptr in &in_ptrs {
            let sgep = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {sgep} = getelementptr inbounds {scalar_ts}, ptr {in_ptr}, i64 {rem_pos}"
            );
            let sreg = self.fresh_reg();
            let _ = writeln!(self.out, "  {sreg} = load {scalar_ts}, ptr {sgep}, align 4");
            loaded_scalars.push(sreg);
        }
        let s0 = loaded_scalars.first().map_or(scalar_zero, String::as_str);
        let s1 = loaded_scalars.get(1).map_or(scalar_zero, String::as_str);
        let s2 = loaded_scalars.get(2).map_or(scalar_zero, String::as_str);
        let s3 = loaded_scalars.get(3).map_or(scalar_zero, String::as_str);
        let res_sc = match (kernel, is_f64) {
            (ElementalKernelOp::Add, true) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fadd double {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Add, false) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = add i32 {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Sub, true) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fsub double {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Sub, false) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = sub i32 {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Mul, true) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fmul double {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Mul, false) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = mul i32 {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Div, _) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fdiv double {s0}, {s1}");
                r
            }
            (ElementalKernelOp::Fma, _) => self.emit_scalar_mul_add(s0, s1, s2),
            (ElementalKernelOp::Fms, _) => {
                let neg_c = self.fresh_reg();
                let _ = writeln!(self.out, "  {neg_c} = fneg double {s2}");
                self.emit_scalar_mul_add(s0, s1, &neg_c)
            }
            (ElementalKernelOp::SubAdd, _) => {
                let diff_s = self.fresh_reg();
                let _ = writeln!(self.out, "  {diff_s} = fsub double {s0}, {s1}");
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = fadd double {diff_s}, {s2}");
                r
            }
            (ElementalKernelOp::ScaledMulAdd, _) => {
                let prod_s = self.fresh_reg();
                let _ = writeln!(self.out, "  {prod_s} = fmul double {s0}, {s1}");
                self.emit_scalar_mul_add(&prod_s, s2, s3)
            }
            (ElementalKernelOp::SumSq2, _) => {
                let sq1 = self.fresh_reg();
                let _ = writeln!(self.out, "  {sq1} = fmul double {s1}, {s1}");
                self.emit_scalar_mul_add(s0, s0, &sq1)
            }
            (ElementalKernelOp::Sqrt, _) => {
                let r = self.fresh_reg();
                let _ = writeln!(self.out, "  {r} = call double @llvm.sqrt.f64(double {s0})");
                r
            }
        };
        let sout_gep = self.fresh_reg();
        let _ = writeln!(
            self.out,
            "  {sout_gep} = getelementptr inbounds {scalar_ts}, ptr {out_ptr}, i64 {rem_pos}"
        );
        let _ = writeln!(
            self.out,
            "  store {scalar_ts} {res_sc}, ptr {sout_gep}, align 4"
        );
        let next_rem_pos = self.fresh_reg();
        let _ = writeln!(self.out, "  {next_rem_pos} = add i64 {rem_pos}, 1");
        let _ = writeln!(self.out, "  store i64 {next_rem_pos}, ptr {idx_slot}");
        let _ = writeln!(self.out, "  br label %simd_rem_hdr_{lid}");

        let _ = writeln!(self.out, "simd_exit_{lid}:");
        self.store_opt(res_info, &out_ptr);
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
    /// * `iv` - Induction variable [`MlirVal`].
    /// * `lower` - Lower bound [`MlirVal`].
    /// * `upper` - Upper bound [`MlirVal`].
    /// * `iter_args` - `(param, init, ty)` loop-carried arguments.
    /// * `body` - Loop body [`MlirBlock`].
    /// * `fn_ret_ty` - Enclosing function return [`LlvmTy`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result.
    #[allow(clippy::too_many_arguments)]
    fn emit_scf_for(
        &mut self,
        iv: MlirVal,
        lower: MlirVal,
        upper: MlirVal,
        iter_args: &[(MlirVal, MlirVal, MlirType)],
        body: &MlirBlock,
        fn_ret_ty: LlvmTy,
        res_info: Option<(MlirVal, LlvmTy)>,
    ) {
        let (lb_r, lb_ty) = self.load_val(lower);
        let lb_i64 = self.as_i64_reg(lb_r, lb_ty);
        self.store_val(iv, LlvmTy::I64, &lb_i64);
        let mut iter_slots = Vec::with_capacity(iter_args.len());
        for &(pv, init_v, mty) in iter_args {
            let lty = LlvmTy::from_mlir(mty);
            let (ir, _) = self.load_val(init_v);
            self.store_val(pv, lty, &ir);
            iter_slots.push(format!("%slot_m{}", pv.0));
        }
        let lid = self.fresh_label_id();
        let _ = writeln!(self.out, "  br label %for_hdr_{lid}");
        let _ = writeln!(self.out, "for_hdr_{lid}:");
        let (cur_iv, _) = self.load_val(iv);
        let (ub_r, ub_ty) = self.load_val(upper);
        let ub_i64 = self.as_i64_reg(ub_r, ub_ty);
        let cmp_r = self.fresh_reg();
        let _ = writeln!(self.out, "  {cmp_r} = icmp sle i64 {cur_iv}, {ub_i64}");
        let _ = writeln!(
            self.out,
            "  br i1 {cmp_r}, label %for_body_{lid}, label %for_exit_{lid}"
        );
        let _ = writeln!(self.out, "for_body_{lid}:");
        let term = self.emit_block(body, fn_ret_ty, &iter_slots, None);
        if !term {
            let (iv2, _) = self.load_val(iv);
            let next_iv = self.fresh_reg();
            let _ = writeln!(self.out, "  {next_iv} = add i64 {iv2}, 1");
            self.store_val(iv, LlvmTy::I64, &next_iv);
            let _ = writeln!(self.out, "  br label %for_hdr_{lid}");
        }
        let _ = writeln!(self.out, "for_exit_{lid}:");
        if let (Some((rv, rty)), Some(&(pv, _, _))) = (res_info, iter_args.first()) {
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

/// Translates an [`MlirModule`] into standalone, target-configured LLVM IR (`.ll`).
///
/// # Arguments
/// * `ctx` - [`CodegenContext`] supplying target datalayout, triple, CPU, and [`OptLevel`].
/// * `module` - Lowered/optimized [`MlirModule`].
///
/// # Returns
/// Complete `.ll` LLVM IR text accepted directly by `clang -x ir` / `opt` / `llc`.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if `module.funcs` is empty.
pub fn translate_mlir_to_llvm_ir(ctx: &CodegenContext, module: &MlirModule) -> RookResult<String> {
    translate_mlir_to_llvm_ir_correlated(ctx, module).map(|(ir, _)| ir)
}

/// Translates a non-empty [`MlirModule`] into standalone LLVM IR (`.ll`) with `; !dbg` provenance
/// comments and exact `source_line -> llvm_line_range` spans.
///
/// # Arguments
/// * `ctx` - [`CodegenContext`] supplying target datalayout, triple, ABI, and SIMD features.
/// * `module` - Optimized [`MlirModule`] to translate.
///
/// # Returns
/// Pair `(llvm_ir_text, line_correlations)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if `module.funcs` is empty.
pub fn translate_mlir_to_llvm_ir_correlated(
    ctx: &CodegenContext,
    module: &MlirModule,
) -> RookResult<(String, LineCorrelationMap)> {
    if module.funcs.is_empty() {
        return Err(codegen_err("cannot translate empty MlirModule to LLVM IR"));
    }
    Ok(translate_mlir_nonempty_correlated(ctx, module))
}

/// Formats a target-ABI-accurate LLVM IR call sequence to an `extern "C"` function returning
/// and/or accepting 16-byte `#[repr(C)]` `%rook.sexp` values.
///
/// - On [`CallingConvAbi::Win64Msvc`] (`x86_64-pc-windows-msvc`), returns `void` via a hidden
///   `ptr dead_on_unwind noalias writable sret(%rook.sexp) align 8` first parameter (`RCX`) and
///   passes each `%rook.sexp` argument indirectly by `ptr noundef nonnull align 8`.
/// - On [`CallingConvAbi::SysVAmd64`] and [`CallingConvAbi::Aapcs64`], returns `%rook.sexp`
///   directly in two 64-bit registers (`RAX`+`RDX` / `X0`+`X1`) and passes `%rook.sexp` values directly.
///
/// # Arguments
/// * `abi` - Target [`CallingConvAbi`].
/// * `callee` - Unmangled `extern "C"` symbol name.
/// * `arg_slots` - Stack `ptr` slot names holding `%rook.sexp` operands.
/// * `sret_slot` - Stack `ptr` slot receiving the returned `%rook.sexp`.
///
/// # Returns
/// Multi-line LLVM IR snippet (`declare` + `call`/`load`/`store` instructions).
#[must_use]
pub fn format_extern_sexp_abi_call(
    abi: CallingConvAbi,
    callee: &str,
    arg_slots: &[&str],
    sret_slot: &str,
) -> String {
    let mut ir = String::new();
    if abi.passes_16byte_struct_indirectly() {
        let mut decl_tys = vec!["ptr sret(%rook.sexp) align 8"];
        decl_tys.extend(core::iter::repeat_n(
            "ptr noundef nonnull align 8",
            arg_slots.len(),
        ));
        let _ = writeln!(ir, "declare void @{callee}({})", decl_tys.join(", "));
        let mut call_ops = vec![format!(
            "ptr dead_on_unwind noalias writable sret(%rook.sexp) align 8 {sret_slot}"
        )];
        for &slot in arg_slots {
            call_ops.push(format!("ptr noundef nonnull align 8 {slot}"));
        }
        let _ = writeln!(ir, "  call void @{callee}({})", call_ops.join(", "));
    } else {
        let decl_tys: Vec<&str> = core::iter::repeat_n("%rook.sexp", arg_slots.len()).collect();
        let _ = writeln!(ir, "declare %rook.sexp @{callee}({})", decl_tys.join(", "));
        let mut call_ops = Vec::with_capacity(arg_slots.len());
        for (idx, &slot) in arg_slots.iter().enumerate() {
            let val_reg = format!("%sexp_arg_{idx}");
            let _ = writeln!(ir, "  {val_reg} = load %rook.sexp, ptr {slot}, align 8");
            call_ops.push(format!("%rook.sexp {val_reg}"));
        }
        let _ = writeln!(
            ir,
            "  %sexp_ret = call %rook.sexp @{callee}({})",
            call_ops.join(", ")
        );
        let _ = writeln!(ir, "  store %rook.sexp %sexp_ret, ptr {sret_slot}, align 8");
    }
    ir
}

/// Translates a non-empty [`MlirModule`] into standalone LLVM IR (`.ll`).
///
/// # Arguments
/// * `ctx` - [`CodegenContext`].
/// * `module` - Non-empty [`MlirModule`].
///
/// # Returns
/// Complete `.ll` LLVM IR text.
pub(crate) fn translate_mlir_nonempty(ctx: &CodegenContext, module: &MlirModule) -> String {
    translate_mlir_nonempty_correlated(ctx, module).0
}

/// Translates a non-empty [`MlirModule`] into standalone LLVM IR (`.ll`) and returns exact
/// `source_line -> llvm_line_range` spans.
///
/// # Arguments
/// * `ctx` - [`CodegenContext`].
/// * `module` - Non-empty [`MlirModule`].
///
/// # Returns
/// Pair `(llvm_ir_text, line_correlations)`.
fn translate_mlir_nonempty_correlated(
    ctx: &CodegenContext,
    module: &MlirModule,
) -> (String, LineCorrelationMap) {
    let mut header = String::new();
    let is_wasm = ctx.target.is_wasm();
    let flags = TargetLoweringFlags {
        pointer_width: ctx.target.pointer_width,
        is_wasm,
        has_relaxed_simd: ctx.target.features.contains("+relaxed-simd"),
        has_tail_call: ctx.target.features.contains("+tail-call"),
    };
    let abi_tag = match ctx.target.calling_conv_abi() {
        CallingConvAbi::SysVAmd64 => "sysv-amd64",
        CallingConvAbi::Win64Msvc => "win64-msvc-sret",
        CallingConvAbi::Aapcs64 => "aapcs64",
        CallingConvAbi::WasmBasicCAbi => "wasm-basic-c-sret",
    };
    let _ = writeln!(
        header,
        "; Rook Clean-Room LLVM IR ({}, abi={abi_tag})",
        ctx.opt_level
    );
    let _ = writeln!(header, "target datalayout = \"{}\"", ctx.target.data_layout);
    let _ = writeln!(header, "target triple = \"{}\"\n", ctx.target.triple);
    let _ = writeln!(header, "%rook.sexp = type {{ i64, i64 }}\n");

    // Core intrinsic & runtime ABI declarations
    let _ = writeln!(header, "declare void @rook_rt_retain(ptr)");
    let _ = writeln!(header, "declare void @rook_rt_release(ptr)");
    let _ = writeln!(header, "declare ptr @rook_rt_ensure_unique(ptr)");
    let _ = writeln!(
        header,
        "declare noalias ptr @rook_rt_alloc_vec(i64, i32, i1)"
    );
    let _ = writeln!(header, "declare void @rook_rt_fill_zero(ptr)");
    let _ = writeln!(header, "declare i64 @rook_rt_buf_len(ptr)");
    let _ = writeln!(header, "declare noalias ptr @rook_rt_matmul_blas(ptr, ptr)");
    let _ = writeln!(header, "declare double @llvm.sqrt.f64(double)");
    if !is_wasm {
        let _ = writeln!(
            header,
            "declare double @llvm.fma.f64(double, double, double)"
        );
    }

    let mut defined_funcs: BTreeMap<String, (LlvmTy, Vec<LlvmTy>)> = BTreeMap::new();
    for func in &module.funcs {
        let param_ltys = func
            .params
            .iter()
            .map(|&(_, pty)| LlvmTy::from_mlir(pty))
            .collect();
        defined_funcs.insert(
            format!("rook_fn_{}", func.sym_name),
            (LlvmTy::from_mlir(func.ret_ty), param_ltys),
        );
    }

    let mut body_ir = String::new();
    let mut ext_decls: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    let mut used_f64_vec_lanes = vec![ctx.target.f64_simd_lanes];
    let mut body_line_map: BTreeMap<u32, u32> = BTreeMap::new();
    let mut line_cursor = OutputLineCursor::new();

    for func in &module.funcs {
        emit_llvm_func(
            func,
            flags,
            &defined_funcs,
            &mut body_ir,
            &mut ext_decls,
            &mut used_f64_vec_lanes,
            &mut body_line_map,
            &mut line_cursor,
        );
    }

    emit_vec_intrinsic_decls(&mut header, &mut used_f64_vec_lanes, flags);
    for (sym, (ret_s, arg_tys)) in &ext_decls {
        let _ = writeln!(header, "declare {ret_s} @{sym}({})", arg_tys.join(", "));
    }
    let _ = writeln!(header);
    let header_line_offset = next_output_line_1based(&header).saturating_sub(1);
    header.push_str(&body_ir);

    let mut body_corr = LineCorrelationMap::new();
    for (&out_line, &src_line) in &body_line_map {
        record_line_correlation(&mut body_corr, src_line, out_line, out_line);
    }
    let shifted_corr = shift_line_correlations(&body_corr, header_line_offset);

    let opt_attr = if ctx.opt_level == OptLevel::O0 {
        "noinline optnone"
    } else {
        "nounwind"
    };
    let seh_attr = if ctx.target.object_format() == BinaryObjectFormat::PeCoff {
        " uwtable"
    } else {
        ""
    };
    let _ = writeln!(
        header,
        "attributes #0 = {{ {opt_attr}{seh_attr} \"target-cpu\"=\"{}\" \"target-features\"=\"{}\" }}",
        ctx.target.cpu, ctx.target.features
    );
    let _ = writeln!(header, "!0 = distinct !{{!0, !1}}");
    let _ = writeln!(header, "!1 = !{{!\"llvm.loop.vectorize.enable\", i1 true}}");
    (header, shifted_corr)
}

/// Appends deduplicated vector math intrinsic declarations (`@llvm.fma.*` / `@llvm.fmuladd.*` /
/// `@llvm.sqrt.*`) to `header`.
///
/// # Arguments
/// * `header` - Module header string buffer.
/// * `used_f64_vec_lanes` - Collected `f64` SIMD lane widths.
/// * `flags` - Target lowering flags.
fn emit_vec_intrinsic_decls(
    header: &mut String,
    used_f64_vec_lanes: &mut Vec<u32>,
    flags: TargetLoweringFlags,
) {
    used_f64_vec_lanes.sort_unstable();
    used_f64_vec_lanes.dedup();
    for lanes in &*used_f64_vec_lanes {
        if flags.is_wasm {
            if flags.has_relaxed_simd {
                let _ = writeln!(
                    header,
                    "declare <{lanes} x double> @llvm.fmuladd.v{lanes}f64(<{lanes} x double>, <{lanes} x double>, <{lanes} x double>)"
                );
            }
        } else {
            let _ = writeln!(
                header,
                "declare <{lanes} x double> @llvm.fma.v{lanes}f64(<{lanes} x double>, <{lanes} x double>, <{lanes} x double>)"
            );
        }
        let _ = writeln!(
            header,
            "declare <{lanes} x double> @llvm.sqrt.v{lanes}f64(<{lanes} x double>)"
        );
    }
}

/// Emits a single [`MlirFunc`] as a `define ... @rook_fn_<sym_name>(...) #0` in LLVM IR.
///
/// # Arguments
/// * `func` - [`MlirFunc`].
/// * `flags` - [`TargetLoweringFlags`] controlling pointer width, WASM exports, FMA, and tail calls.
/// * `defined_funcs` - In-module function signature map for direct/tail call resolution.
/// * `out` - Destination LLVM IR body string.
/// * `ext_decls` - Collected external runtime symbol signatures.
/// * `used_f64_vec_lanes` - Collected `f64` SIMD lane widths for intrinsic declarations.
/// * `body_line_map` - Body-relative 1-based output-line-to-source-line provenance map.
/// * `line_cursor` - Incremental [`OutputLineCursor`] tracking emitted `body_ir` lines.
#[allow(clippy::too_many_arguments)]
fn emit_llvm_func(
    func: &MlirFunc,
    flags: TargetLoweringFlags,
    defined_funcs: &BTreeMap<String, (LlvmTy, Vec<LlvmTy>)>,
    out: &mut String,
    ext_decls: &mut BTreeMap<String, (String, Vec<String>)>,
    used_f64_vec_lanes: &mut Vec<u32>,
    body_line_map: &mut BTreeMap<u32, u32>,
    line_cursor: &mut OutputLineCursor,
) {
    let mut val_tys: BTreeMap<MlirVal, LlvmTy> = BTreeMap::new();
    for &(pv, pty) in &func.params {
        val_tys.insert(pv, LlvmTy::from_mlir(pty));
    }
    collect_block_val_tys(&func.body, &mut val_tys);

    let ret_lty = LlvmTy::from_mlir(func.ret_ty);
    let params_sig = func
        .params
        .iter()
        .map(|(pv, pty)| {
            if matches!(pty, MlirType::MemRef1D(_) | MlirType::MemRef2D(_)) {
                format!("ptr noalias %arg_m{}", pv.0)
            } else {
                format!("{} %arg_m{}", LlvmTy::from_mlir(*pty).as_llvm_str(), pv.0)
            }
        })
        .collect::<Vec<_>>()
        .join(", ");

    let fn_sym = format!("rook_fn_{}", func.sym_name);
    let wasm_export_attr = if flags.is_wasm {
        format!(" \"wasm-export-name\"=\"{fn_sym}\"")
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "define {} @{fn_sym}({params_sig}) #0{wasm_export_attr} {{",
        ret_lty.as_llvm_str(),
    );
    let _ = writeln!(out, "entry:");

    for (&v, &lty) in &val_tys {
        let ts = lty.as_llvm_str();
        let _ = writeln!(out, "  %slot_m{} = alloca {ts}", v.0);
        let _ = writeln!(out, "  store {ts} {}, ptr %slot_m{}", lty.zero_lit(), v.0);
    }
    for &(pv, pty) in &func.params {
        let lty = LlvmTy::from_mlir(pty);
        let _ = writeln!(
            out,
            "  store {} %arg_m{}, ptr %slot_m{}",
            lty.as_llvm_str(),
            pv.0,
            pv.0
        );
    }

    let mut emitter = LlvmFuncEmitter {
        out,
        current_fn_sym: fn_sym,
        flags,
        val_tys,
        defined_funcs,
        ext_decls,
        used_f64_vec_lanes,
        body_line_map,
        line_cursor,
        tmp_id: 0,
    };
    let terminated = emitter.emit_block(&func.body, ret_lty, &[], None);
    if !terminated {
        let _ = writeln!(
            out,
            "  ret {} {}",
            ret_lty.as_llvm_str(),
            ret_lty.zero_lit()
        );
    }
    let _ = writeln!(out, "}}\n");
}

/// Recursively collects `(MlirVal, LlvmTy)` definitions inside `block` for entry `alloca` generation.
///
/// # Arguments
/// * `block` - [`MlirBlock`].
/// * `val_tys` - Output map.
fn collect_block_val_tys(block: &MlirBlock, val_tys: &mut BTreeMap<MlirVal, LlvmTy>) {
    for inst in &block.insts {
        if let Some((v, mty)) = inst.result {
            val_tys.insert(v, LlvmTy::from_mlir(mty));
        }
        match &inst.op {
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                collect_block_val_tys(then_body, val_tys);
                collect_block_val_tys(else_body, val_tys);
            }
            MlirOp::ScfFor {
                iv,
                iter_args,
                body,
                ..
            } => {
                val_tys.insert(*iv, LlvmTy::I64);
                for &(pv, _, mty) in iter_args {
                    val_tys.insert(pv, LlvmTy::from_mlir(mty));
                }
                collect_block_val_tys(body, val_tys);
            }
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => {
                for &(pv, _, mty) in init_args {
                    val_tys.insert(pv, LlvmTy::from_mlir(mty));
                }
                collect_block_val_tys(cond_block, val_tys);
                collect_block_val_tys(body_block, val_tys);
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
            | MlirOp::LinalgGeneric1D { .. }
            | MlirOp::SimdElementalLoop { .. }
            | MlirOp::LinalgMatmul { .. }
            | MlirOp::MemRefDim { .. }
            | MlirOp::MemRefLoad { .. }
            | MlirOp::MemRefStore { .. }
            | MlirOp::ArithBinary { .. }
            | MlirOp::UnaryIntrinsic { .. }
            | MlirOp::Retain { .. }
            | MlirOp::Release { .. }
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
}

/// Normalizes an MLIR constant literal (`0x...`, `0.000000e+00`, `true`, integer) for LLVM IR.
///
/// # Arguments
/// * `lit` - Raw MLIR literal text.
/// * `ty` - Target [`LlvmTy`].
///
/// # Returns
/// Valid LLVM IR constant token.
fn normalize_llvm_const(lit: &str, ty: LlvmTy) -> String {
    match ty {
        LlvmTy::Double => {
            if lit.starts_with("0x") {
                lit.to_uppercase().replacen("0X", "0x", 1)
            } else {
                lit.to_owned()
            }
        }
        LlvmTy::I1 | LlvmTy::I32 | LlvmTy::I64 => lit.to_owned(),
        LlvmTy::Ptr | LlvmTy::VecF64(_) | LlvmTy::VecI32(_) => ty.zero_lit().to_owned(),
    }
}
