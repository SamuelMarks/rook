// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strip-mined hardware SIMD vector + scalar remainder LLVM IR emitters (`rook-codegen::llvm_ir::simd_loops`).

use super::inst_translate::LlvmFuncEmitter;
use super::types_abi::LlvmTy;
use crate::mlir::{ElementalKernelOp, MlirType, MlirVal};
use core::fmt::Write as _;

impl LlvmFuncEmitter<'_> {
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
    pub(super) fn emit_vec_mul_add(
        &mut self,
        vts: &str,
        lanes: u32,
        a: &str,
        b: &str,
        c: &str,
    ) -> String {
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
    pub(super) fn emit_scalar_mul_add(&mut self, a: &str, b: &str, c: &str) -> String {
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

    /// Emits a strip-mined hardware SIMD loop (`<N x double>` / `<N x i32>`) plus scalar remainder
    /// cleanup loop for `SimdElementalLoop`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `vec_ty` - SIMD [`MlirType`].
    /// * `inputs` - Input buffer [`MlirVal`]s.
    /// * `output` - Output buffer [`MlirVal`].
    /// * `res_info` - Optional `(MlirVal, LlvmTy)` result.
    pub(super) fn emit_simd_loop(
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
        let loaded_vecs = self.load_simd_vector_inputs(&in_ptrs, scalar_ts, &vts, &vec_pos);
        let z = llvm_vty.zero_lit();
        let vec_ops = [
            loaded_vecs.first().map_or(z, String::as_str),
            loaded_vecs.get(1).map_or(z, String::as_str),
            loaded_vecs.get(2).map_or(z, String::as_str),
            loaded_vecs.get(3).map_or(z, String::as_str),
        ];
        let res_vec = self.emit_simd_vec_kernel_op(kernel, is_f64, &vts, lanes, vec_ops);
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
        let loaded_scalars = self.load_simd_scalar_inputs(&in_ptrs, scalar_ts, &rem_pos);
        let sc_ops = [
            loaded_scalars.first().map_or(scalar_zero, String::as_str),
            loaded_scalars.get(1).map_or(scalar_zero, String::as_str),
            loaded_scalars.get(2).map_or(scalar_zero, String::as_str),
            loaded_scalars.get(3).map_or(scalar_zero, String::as_str),
        ];
        let res_sc = self.emit_simd_rem_scalar_op(kernel, is_f64, sc_ops);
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

    /// Loads `in_ptrs` at `vec_pos` as aligned SIMD vector SSA registers.
    ///
    /// # Arguments
    /// * `in_ptrs` - Input buffer pointer SSA names.
    /// * `scalar_ts` - Scalar element LLVM type (`"double"` or `"i32"`).
    /// * `vts` - Vector LLVM type (`"<4 x double>"` etc.).
    /// * `vec_pos` - Induction register name.
    ///
    /// # Returns
    /// Loaded vector SSA register names.
    fn load_simd_vector_inputs(
        &mut self,
        in_ptrs: &[String],
        scalar_ts: &str,
        vts: &str,
        vec_pos: &str,
    ) -> Vec<String> {
        let mut loaded_vecs = Vec::with_capacity(in_ptrs.len());
        for in_ptr in in_ptrs {
            let gep = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {gep} = getelementptr inbounds {scalar_ts}, ptr {in_ptr}, i64 {vec_pos}"
            );
            let vreg = self.fresh_reg();
            let _ = writeln!(self.out, "  {vreg} = load {vts}, ptr {gep}, align 8");
            loaded_vecs.push(vreg);
        }
        loaded_vecs
    }

    /// Loads `in_ptrs` at `rem_pos` as scalar remainder SSA registers.
    ///
    /// # Arguments
    /// * `in_ptrs` - Input buffer pointer SSA names.
    /// * `scalar_ts` - Scalar element LLVM type (`"double"` or `"i32"`).
    /// * `rem_pos` - Scalar remainder induction register name.
    ///
    /// # Returns
    /// Loaded scalar SSA register names.
    fn load_simd_scalar_inputs(
        &mut self,
        in_ptrs: &[String],
        scalar_ts: &str,
        rem_pos: &str,
    ) -> Vec<String> {
        let mut loaded_scalars = Vec::with_capacity(in_ptrs.len());
        for in_ptr in in_ptrs {
            let sgep = self.fresh_reg();
            let _ = writeln!(
                self.out,
                "  {sgep} = getelementptr inbounds {scalar_ts}, ptr {in_ptr}, i64 {rem_pos}"
            );
            let sreg = self.fresh_reg();
            let _ = writeln!(self.out, "  {sreg} = load {scalar_ts}, ptr {sgep}, align 4");
            loaded_scalars.push(sreg);
        }
        loaded_scalars
    }

    /// Emits the vector ALU/FMA instruction sequence for `kernel`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `is_f64` - `true` for floating-point vectors, `false` for `i32` vectors.
    /// * `vts` - LLVM vector type token.
    /// * `lanes` - SIMD lane count.
    /// * `ops` - Four vector operand registers `[v0, v1, v2, v3]`.
    ///
    /// # Returns
    /// Result vector SSA register name.
    fn emit_simd_vec_kernel_op(
        &mut self,
        kernel: ElementalKernelOp,
        is_f64: bool,
        vts: &str,
        lanes: u32,
        ops: [&str; 4],
    ) -> String {
        let [v0, v1, v2, v3] = ops;
        match (kernel, is_f64) {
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
            (ElementalKernelOp::Fma, _) => self.emit_vec_mul_add(vts, lanes, v0, v1, v2),
            (ElementalKernelOp::Fms, _) => {
                let neg_c = self.fresh_reg();
                let _ = writeln!(self.out, "  {neg_c} = fneg {vts} {v2}");
                self.emit_vec_mul_add(vts, lanes, v0, v1, &neg_c)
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
                self.emit_vec_mul_add(vts, lanes, &prod_v, v2, v3)
            }
            (ElementalKernelOp::SumSq2, _) => {
                let sq1 = self.fresh_reg();
                let _ = writeln!(self.out, "  {sq1} = fmul {vts} {v1}, {v1}");
                self.emit_vec_mul_add(vts, lanes, v0, v0, &sq1)
            }
            (ElementalKernelOp::Sqrt, _) => {
                let r = self.fresh_reg();
                let _ = writeln!(
                    self.out,
                    "  {r} = call {vts} @llvm.sqrt.v{lanes}f64({vts} {v0})"
                );
                r
            }
        }
    }

    /// Emits the scalar remainder ALU/FMA instruction sequence for `kernel`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `is_f64` - `true` for `double`, `false` for `i32`.
    /// * `ops` - Four scalar operand registers `[s0, s1, s2, s3]`.
    ///
    /// # Returns
    /// Result scalar SSA register name.
    fn emit_simd_rem_scalar_op(
        &mut self,
        kernel: ElementalKernelOp,
        is_f64: bool,
        ops: [&str; 4],
    ) -> String {
        let [s0, s1, s2, s3] = ops;
        match (kernel, is_f64) {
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
        }
    }
}
