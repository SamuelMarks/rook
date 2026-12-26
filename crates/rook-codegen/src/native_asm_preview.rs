// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust `x86_64` (`SysV`, AVX2/FMA) and `AArch64` (AAPCS64, NEON) assembly preview printers.
//!
//! Compiles 100% cleanly on freestanding `wasm32-unknown-unknown` with zero host subprocesses,
//! producing authentic vector loops (`vmulpd`/`vfmadd213pd` on `x86_64`, `fmla v0.2d` on `AArch64`),
//! `@rook_rt_*` / `bl _rook_rt_*` runtime calls, and exact `source_line -> asm_line_range` spans.

use crate::context::codegen_err;
use crate::line_corr::{LineCorrelationMap, OutputLineCursor, record_line_correlation};
use crate::mlir::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirFunc, MlirInst, MlirModule, MlirOp, MlirType,
    MlirVal,
};
use core::fmt::{self, Write as _};
use rook_error::RookResult;
use std::collections::BTreeMap;

/// Target native ISA and calling-convention flavor for pure-Rust assembly preview emission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NativeAsmArch {
    /// 64-bit `x86_64` System V AMD64 ABI with 256-bit `AVX2` + `FMA` (`%ymm0..%ymm3`).
    X86_64,
    /// 64-bit `AArch64` AAPCS64 ABI with 128-bit `NEON` (`v0.2d..v3.2d` / `v0.4s..v3.4s`).
    Aarch64,
}

impl NativeAsmArch {
    /// Assembler single-line comment prefix (`"#"` for `x86_64` GAS, `";"` for `AArch64`).
    ///
    /// # Returns
    /// Static comment marker string.
    #[must_use]
    pub const fn comment_prefix(self) -> &'static str {
        match self {
            Self::X86_64 => "#",
            Self::Aarch64 => ";",
        }
    }

    /// Formats an external or defined C-ABI symbol name (`rook_rt_*` on `SysV` ELF, `_rook_rt_*` on AAPCS64).
    ///
    /// # Arguments
    /// * `raw_sym` - Unprefixed C symbol identifier.
    ///
    /// # Returns
    /// Target-prefixed assembly symbol string.
    #[must_use]
    pub fn format_symbol(self, raw_sym: &str) -> String {
        match self {
            Self::X86_64 => raw_sym.to_owned(),
            Self::Aarch64 => format!("_{raw_sym}"),
        }
    }
}

impl fmt::Display for NativeAsmArch {
    /// Formats [`NativeAsmArch`] as `"x86_64"` or `"aarch64"`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::X86_64 => f.write_str("x86_64"),
            Self::Aarch64 => f.write_str("aarch64"),
        }
    }
}

/// Emits deterministic `x86_64` (`SysV` ABI, AVX2/FMA) `.s` assembly with line correlations.
///
/// # Arguments
/// * `module` - Optimized [`MlirModule`] to render.
///
/// # Returns
/// Pair `(x86_64_asm_text, line_correlations)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if `module.funcs` is empty.
pub fn emit_x86_64_asm_preview(module: &MlirModule) -> RookResult<(String, LineCorrelationMap)> {
    emit_native_asm_preview(module, NativeAsmArch::X86_64)
}

/// Emits deterministic `AArch64` (AAPCS64 ABI, NEON) `.s` assembly with line correlations.
///
/// # Arguments
/// * `module` - Optimized [`MlirModule`] to render.
///
/// # Returns
/// Pair `(aarch64_asm_text, line_correlations)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if `module.funcs` is empty.
pub fn emit_aarch64_asm_preview(module: &MlirModule) -> RookResult<(String, LineCorrelationMap)> {
    emit_native_asm_preview(module, NativeAsmArch::Aarch64)
}

/// Emits deterministic native `.s` assembly for `arch` from `module` with zero subprocess calls.
///
/// # Arguments
/// * `module` - Optimized [`MlirModule`] to render.
/// * `arch` - Target [`NativeAsmArch`] (`X86_64` or `Aarch64`).
///
/// # Returns
/// Pair `(asm_text, line_correlations)`.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if `module.funcs` is empty.
pub fn emit_native_asm_preview(
    module: &MlirModule,
    arch: NativeAsmArch,
) -> RookResult<(String, LineCorrelationMap)> {
    if module.funcs.is_empty() {
        return Err(codegen_err(
            "cannot emit native assembly preview for empty MlirModule",
        ));
    }

    let mut out = String::new();
    match arch {
        NativeAsmArch::X86_64 => {
            let _ = writeln!(
                out,
                "# Rook Clean-Room x86_64 Assembly Preview (SysV AMD64 ABI, AVX2+FMA)"
            );
            let _ = writeln!(out, "\t.text");
        }
        NativeAsmArch::Aarch64 => {
            let _ = writeln!(
                out,
                "; Rook Clean-Room AArch64 Assembly Preview (AAPCS64 ABI, NEON)"
            );
            let _ = writeln!(out, "\t.section\t__TEXT,__text,regular,pure_instructions");
        }
    }

    let mut line_map: BTreeMap<u32, u32> = BTreeMap::new();
    let mut label_seq: u32 = 0;
    let mut line_cursor = OutputLineCursor::new();
    for func in &module.funcs {
        emit_asm_func(
            func,
            arch,
            &mut out,
            &mut line_map,
            &mut label_seq,
            &mut line_cursor,
        );
    }

    let mut corr = LineCorrelationMap::new();
    for (&asm_line, &src_line) in &line_map {
        record_line_correlation(&mut corr, src_line, asm_line, asm_line);
    }
    Ok((out, corr))
}

/// Per-function native assembly preview emitter tracking 8-byte stack slot offsets for SSA values.
struct AsmFuncEmitter<'a> {
    /// Target ISA (`X86_64` or `Aarch64`).
    arch: NativeAsmArch,
    /// Output `.s` assembly buffer.
    out: &'a mut String,
    /// Map from 1-based emitted assembly line to 1-based R source line.
    line_map: &'a mut BTreeMap<u32, u32>,
    /// Incremental line counter over `out`.
    line_cursor: &'a mut OutputLineCursor,
    /// Monotonic local label counter across functions in the module.
    label_seq: &'a mut u32,
    /// Stack slot byte offset (`>= 8`, multiple of `8`) and [`MlirType`] for each [`MlirVal`].
    slots: BTreeMap<MlirVal, (u32, MlirType)>,
    /// Aligned 16-byte stack frame size in bytes.
    frame_bytes: u32,
    /// Enclosing function return [`MlirType`].
    fn_ret_ty: MlirType,
}

/// Collects all [`MlirVal`] definitions in `block` (including loop induction and `iter_args` values).
///
/// # Arguments
/// * `block` - [`MlirBlock`] to scan recursively.
/// * `tys` - Output map from [`MlirVal`] to [`MlirType`].
fn collect_asm_val_tys(block: &MlirBlock, tys: &mut BTreeMap<MlirVal, MlirType>) {
    for inst in &block.insts {
        if let Some((v, ty)) = inst.result {
            tys.insert(v, ty);
        }
        match &inst.op {
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                collect_asm_val_tys(then_body, tys);
                collect_asm_val_tys(else_body, tys);
            }
            MlirOp::ScfFor {
                iv,
                iter_args,
                body,
                ..
            } => {
                tys.insert(*iv, MlirType::Index);
                for &(pv, _, pty) in iter_args {
                    tys.insert(pv, pty);
                }
                collect_asm_val_tys(body, tys);
            }
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => {
                for &(pv, _, pty) in init_args {
                    tys.insert(pv, pty);
                }
                collect_asm_val_tys(cond_block, tys);
                collect_asm_val_tys(body_block, tys);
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

/// Emits prologue, body, and fallback epilogue for a single [`MlirFunc`].
///
/// # Arguments
/// * `func` - [`MlirFunc`] to render.
/// * `arch` - Target [`NativeAsmArch`].
/// * `out` - Output assembly buffer.
/// * `line_map` - 1-based assembly-line-to-source-line map.
/// * `label_seq` - Shared monotonic label counter.
/// * `line_cursor` - Incremental [`OutputLineCursor`] tracking emitted `out` lines.
fn emit_asm_func(
    func: &MlirFunc,
    arch: NativeAsmArch,
    out: &mut String,
    line_map: &mut BTreeMap<u32, u32>,
    label_seq: &mut u32,
    line_cursor: &mut OutputLineCursor,
) {
    let mut val_tys: BTreeMap<MlirVal, MlirType> = BTreeMap::new();
    for &(pv, pty) in &func.params {
        val_tys.insert(pv, pty);
    }
    collect_asm_val_tys(&func.body, &mut val_tys);

    let mut slots: BTreeMap<MlirVal, (u32, MlirType)> = BTreeMap::new();
    let mut next_off: u32 = 8;
    for (&v, &ty) in &val_tys {
        slots.insert(v, (next_off, ty));
        next_off = next_off.saturating_add(8);
    }
    // Scratch condition slot at `next_off`, rounded up to a 16-byte stack alignment boundary.
    let raw_bytes = next_off.saturating_add(8);
    let frame_bytes = raw_bytes.saturating_add(15) & !15_u32;

    let fn_sym = arch.format_symbol(&format!("rook_fn_{}", func.sym_name));
    let _ = writeln!(out);
    let _ = writeln!(out, "\t.globl\t{fn_sym}");
    match arch {
        NativeAsmArch::X86_64 => {
            let _ = writeln!(out, "\t.p2align\t4, 0x90");
            let _ = writeln!(out, "{fn_sym}:");
            let _ = writeln!(out, "\tpushq\t%rbp");
            let _ = writeln!(out, "\tmovq\t%rsp, %rbp");
            let _ = writeln!(out, "\tsubq\t${frame_bytes}, %rsp");
        }
        NativeAsmArch::Aarch64 => {
            let _ = writeln!(out, "\t.p2align\t2");
            let _ = writeln!(out, "{fn_sym}:");
            let _ = writeln!(out, "\tstp\tx29, x30, [sp, #-16]!");
            let _ = writeln!(out, "\tmov\tx29, sp");
            let _ = writeln!(out, "\tsub\tsp, sp, #{frame_bytes}");
        }
    }

    let mut emitter = AsmFuncEmitter {
        arch,
        out,
        line_map,
        line_cursor,
        label_seq,
        slots,
        frame_bytes,
        fn_ret_ty: func.ret_ty,
    };
    emitter.emit_param_spills(&func.params);
    let cond_off = next_off;
    let terminated = emitter.emit_block(&func.body, &[], cond_off);
    if !terminated {
        emitter.emit_zero_epilogue();
    }
}

impl AsmFuncEmitter<'_> {
    /// Allocates a fresh local assembly label number (`1`, `2`, ...).
    ///
    /// # Returns
    /// Monotonic label id.
    const fn fresh_label(&mut self) -> u32 {
        *self.label_seq = self.label_seq.saturating_add(1);
        *self.label_seq
    }

    /// Resolves `(stack_offset, MlirType)` for `v`.
    ///
    /// # Arguments
    /// * `v` - Target [`MlirVal`].
    ///
    /// # Returns
    /// `(offset_bytes, MlirType)`.
    fn slot_of(&self, v: MlirVal) -> (u32, MlirType) {
        self.slots
            .get(&v)
            .copied()
            .unwrap_or((8, MlirType::SexpStruct))
    }

    /// Formats a stack slot operand (`-<off>(%rbp)` on `x86_64`, `[sp, #<off>]` on `AArch64`).
    ///
    /// # Arguments
    /// * `offset` - Positive 8-byte slot offset.
    ///
    /// # Returns
    /// Addressing-mode operand string.
    fn mem_slot(&self, offset: u32) -> String {
        match self.arch {
            NativeAsmArch::X86_64 => format!("-{offset}(%rbp)"),
            NativeAsmArch::Aarch64 => {
                let adj = offset.saturating_sub(8);
                format!("[sp, #{adj}]")
            }
        }
    }

    /// Spills incoming ABI register parameters into their assigned stack slots.
    ///
    /// # Arguments
    /// * `params` - Function entry `(MlirVal, MlirType)` parameter list.
    fn emit_param_spills(&mut self, params: &[(MlirVal, MlirType)]) {
        const X64_GPRS: [&str; 6] = ["%rdi", "%rsi", "%rdx", "%rcx", "%r8", "%r9"];
        const X64_XMMS: [&str; 6] = ["%xmm0", "%xmm1", "%xmm2", "%xmm3", "%xmm4", "%xmm5"];
        const ARM_GPRS: [&str; 6] = ["x0", "x1", "x2", "x3", "x4", "x5"];
        const ARM_FPRS: [&str; 6] = ["d0", "d1", "d2", "d3", "d4", "d5"];

        let mut gpr_idx = 0usize;
        let mut fpr_idx = 0usize;
        for &(pv, pty) in params {
            let (off, _) = self.slot_of(pv);
            let slot_op = self.mem_slot(off);
            if pty == MlirType::F64 {
                match self.arch {
                    NativeAsmArch::X86_64 => {
                        if let Some(&xmm) = X64_XMMS.get(fpr_idx) {
                            let _ = writeln!(self.out, "\tvmovsd\t{xmm}, {slot_op}");
                        }
                    }
                    NativeAsmArch::Aarch64 => {
                        if let Some(&dreg) = ARM_FPRS.get(fpr_idx) {
                            let _ = writeln!(self.out, "\tstr\t{dreg}, {slot_op}");
                        }
                    }
                }
                fpr_idx = fpr_idx.saturating_add(1);
            } else {
                match self.arch {
                    NativeAsmArch::X86_64 => {
                        if let Some(&gpr) = X64_GPRS.get(gpr_idx) {
                            let _ = writeln!(self.out, "\tmovq\t{gpr}, {slot_op}");
                        }
                    }
                    NativeAsmArch::Aarch64 => {
                        if let Some(&xreg) = ARM_GPRS.get(gpr_idx) {
                            let _ = writeln!(self.out, "\tstr\t{xreg}, {slot_op}");
                        }
                    }
                }
                gpr_idx = gpr_idx.saturating_add(1);
            }
        }
    }

    /// Emits a zero-initialized function epilogue when control reaches the end of a body block.
    fn emit_zero_epilogue(&mut self) {
        match self.arch {
            NativeAsmArch::X86_64 => {
                if self.fn_ret_ty == MlirType::F64 {
                    let _ = writeln!(self.out, "\tvxorpd\t%xmm0, %xmm0, %xmm0");
                } else {
                    let _ = writeln!(self.out, "\txorl\t%eax, %eax");
                }
                let _ = writeln!(self.out, "\tleave");
                let _ = writeln!(self.out, "\tretq");
            }
            NativeAsmArch::Aarch64 => {
                if self.fn_ret_ty == MlirType::F64 {
                    let _ = writeln!(self.out, "\tfmov\td0, xzr");
                } else {
                    let _ = writeln!(self.out, "\tmov\tx0, #0");
                }
                let _ = writeln!(self.out, "\tadd\tsp, sp, #{}", self.frame_bytes);
                let _ = writeln!(self.out, "\tldp\tx29, x30, [sp], #16");
                let _ = writeln!(self.out, "\tret");
            }
        }
    }

    /// Emits a direct runtime/helper call instruction (`callq sym` on `x86_64`, `bl _sym` on `AArch64`).
    ///
    /// # Arguments
    /// * `raw_callee` - Unprefixed C runtime symbol name.
    fn emit_call_sym(&mut self, raw_callee: &str) {
        let sym = self.arch.format_symbol(raw_callee);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tcallq\t{sym}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tbl\t{sym}");
            }
        }
    }

    /// Loads `v`'s stack slot into a 64-bit scratch integer register (`x86_reg` or `arm_reg`).
    ///
    /// # Arguments
    /// * `v` - Source [`MlirVal`].
    /// * `x86_reg` - Destination `x86_64` register (`"%rdi"`, `"%rax"`, `"%r10"`, ...).
    /// * `arm_reg` - Destination `AArch64` register (`"x0"`, `"x9"`, `"x10"`, ...).
    fn emit_load_gpr(&mut self, v: MlirVal, x86_reg: &str, arm_reg: &str) {
        let (off, _) = self.slot_of(v);
        let slot = self.mem_slot(off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovq\t{slot}, {x86_reg}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tldr\t{arm_reg}, {slot}");
            }
        }
    }

    /// Stores a 64-bit scratch integer register (`x86_reg` or `arm_reg`) into `res_val` when `Some`.
    ///
    /// # Arguments
    /// * `res_val` - Optional destination [`MlirVal`].
    /// * `x86_reg` - Source `x86_64` register.
    /// * `arm_reg` - Source `AArch64` register.
    fn emit_store_gpr_opt(&mut self, res_val: Option<MlirVal>, x86_reg: &str, arm_reg: &str) {
        if let Some(rv) = res_val {
            let (off, _) = self.slot_of(rv);
            let slot = self.mem_slot(off);
            match self.arch {
                NativeAsmArch::X86_64 => {
                    let _ = writeln!(self.out, "\tmovq\t{x86_reg}, {slot}");
                }
                NativeAsmArch::Aarch64 => {
                    let _ = writeln!(self.out, "\tstr\t{arm_reg}, {slot}");
                }
            }
        }
    }

    /// Emits all instructions in `block` while recording 1-based source line correlations.
    ///
    /// # Arguments
    /// * `block` - [`MlirBlock`] to render.
    /// * `yield_vals` - Optional target [`MlirVal`]s receiving `scf.yield` / `scf.condition` operands.
    /// * `cond_off` - Scratch stack offset receiving `scf.condition` predicate.
    ///
    /// # Returns
    /// `true` when `block` terminated with `FuncReturn`.
    fn emit_block(&mut self, block: &MlirBlock, yield_vals: &[MlirVal], cond_off: u32) -> bool {
        let c_pfx = self.arch.comment_prefix();
        for inst in &block.insts {
            let start_line = self.line_cursor.next_line_1based(self.out);
            if let Some(ref loc) = inst.loc {
                let _ = writeln!(
                    self.out,
                    "\t{}",
                    loc.format_asm_loc_suffix(c_pfx).trim_start()
                );
            }
            let did_ret = self.emit_inst(inst, yield_vals, cond_off);
            if let Some(ref loc) = inst.loc {
                let end_line = self
                    .line_cursor
                    .last_written_line_1based(self.out, start_line);
                let src_line = loc.line.raw();
                for out_line in start_line..=end_line {
                    self.line_map.entry(out_line).or_insert(src_line);
                }
            }
            if did_ret {
                return true;
            }
        }
        false
    }

    /// Emits target assembly instructions for a single [`MlirInst`].
    ///
    /// # Arguments
    /// * `inst` - [`MlirInst`] to translate.
    /// * `yield_vals` - Enclosing loop/if yield target [`MlirVal`]s.
    /// * `cond_off` - Scratch stack offset for `scf.condition`.
    ///
    /// # Returns
    /// `true` if `inst` is `MlirOp::FuncReturn`.
    /// Emits assembly for a single [`MlirInst`].
    ///
    /// # Arguments
    /// * `inst` - Source [`MlirInst`].
    /// * `yield_vals` - Destination [`MlirVal`]s for `scf.yield` / `scf.condition`.
    /// * `cond_off` - Stack offset holding the `scf.condition` predicate.
    ///
    /// # Returns
    /// `true` if `inst` is `MlirOp::FuncReturn`.
    fn emit_inst(&mut self, inst: &MlirInst, yield_vals: &[MlirVal], cond_off: u32) -> bool {
        let res_v = inst.result.map(|(v, _)| v);
        let res_ty = inst.result.map_or(MlirType::Index, |(_, ty)| ty);
        match &inst.op {
            MlirOp::ArithConstant { literal } => self.emit_arith_constant(literal, res_v),
            MlirOp::MemRefAlloc { len, elem, no_na } => {
                self.emit_memref_alloc(*len, *elem, *no_na, res_v);
            }
            MlirOp::LinalgFill { dst, .. } => {
                self.emit_unary_rt_sym(*dst, "rook_rt_fill_zero", None);
            }
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                ..
            } => {
                self.emit_vector_kernel_loop(
                    *kernel,
                    *elem == MlirElemTy::F64,
                    inputs,
                    *output,
                    res_v,
                );
            }
            MlirOp::SimdElementalLoop {
                kernel,
                vec_ty,
                inputs,
                output,
                ..
            } => {
                let is_f64 = matches!(
                    vec_ty,
                    MlirType::Vector {
                        elem: MlirElemTy::F64,
                        ..
                    }
                );
                self.emit_vector_kernel_loop(*kernel, is_f64, inputs, *output, res_v);
            }
            MlirOp::LinalgMatmul { lhs, rhs } => {
                self.emit_load_gpr(*lhs, "%rdi", "x0");
                self.emit_load_gpr(*rhs, "%rsi", "x1");
                self.emit_call_sym("rook_rt_matmul_blas");
                self.emit_store_gpr_opt(res_v, "%rax", "x0");
            }
            MlirOp::MemRefDim { buffer } => {
                self.emit_unary_rt_sym(*buffer, "rook_rt_buf_len", res_v);
            }
            MlirOp::MemRefLoad { buffer, index } => self.emit_memref_load(*buffer, *index, res_v),
            MlirOp::MemRefStore {
                value,
                buffer,
                index,
            } => self.emit_memref_store(*value, *buffer, *index),
            MlirOp::ArithBinary { mnemonic, lhs, rhs } => {
                self.emit_arith_binary(mnemonic, *lhs, *rhs, res_ty, res_v);
            }
            MlirOp::UnaryIntrinsic { mnemonic, input } => {
                self.emit_unary_intrinsic(mnemonic, *input, res_v);
            }
            MlirOp::Retain { value } => self.emit_unary_rt_sym(*value, "rook_rt_retain", None),
            MlirOp::Release { value } => self.emit_unary_rt_sym(*value, "rook_rt_release", None),
            MlirOp::EnsureUnique { input } => {
                self.emit_unary_rt_sym(*input, "rook_rt_ensure_unique", res_v);
            }
            MlirOp::RuntimeCall { callee, args } => self.emit_runtime_call(callee, args, res_v),
            MlirOp::ScfIf {
                cond,
                then_body,
                else_body,
            } => self.emit_scf_if(*cond, then_body, else_body, res_v, cond_off),
            MlirOp::ScfFor {
                iv,
                lower,
                upper,
                iter_args,
                body,
            } => self.emit_scf_for((*iv, *lower, *upper), iter_args, body, res_v, cond_off),
            MlirOp::ScfWhile {
                init_args,
                cond_block,
                body_block,
            } => self.emit_scf_while(init_args, cond_block, body_block, res_v, cond_off),
            MlirOp::ScfYield { values } => self.emit_scf_yield_vals(values, yield_vals),
            MlirOp::ScfCondition { cond, args } => {
                self.emit_scf_condition(*cond, args, yield_vals, cond_off);
            }
            MlirOp::FuncReturn { value } => {
                self.emit_func_return(*value);
                return true;
            }
        }
        false
    }

    /// Loads one GPR argument into `%rdi`/`x0`, calls `sym`, and stores `%rax`/`x0` if `res_v` is `Some`.
    ///
    /// # Arguments
    /// * `arg` - First GPR operand [`MlirVal`].
    /// * `sym` - External C runtime symbol name.
    /// * `res_v` - Optional destination [`MlirVal`].
    fn emit_unary_rt_sym(&mut self, arg: MlirVal, sym: &str, res_v: Option<MlirVal>) {
        self.emit_load_gpr(arg, "%rdi", "x0");
        self.emit_call_sym(sym);
        self.emit_store_gpr_opt(res_v, "%rax", "x0");
    }

    /// Copies `scf.yield` values into enclosing region `yield_vals` slots.
    ///
    /// # Arguments
    /// * `values` - Yielded [`MlirVal`]s.
    /// * `yield_vals` - Destination region [`MlirVal`]s.
    fn emit_scf_yield_vals(&mut self, values: &[MlirVal], yield_vals: &[MlirVal]) {
        for (&yv, &dst_v) in values.iter().zip(yield_vals.iter()) {
            self.emit_load_gpr(yv, "%rax", "x9");
            self.emit_store_gpr_opt(Some(dst_v), "%rax", "x9");
        }
    }

    /// Stores the `scf.condition` predicate at `cond_off` and forwards `args` into `yield_vals`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`MlirVal`].
    /// * `args` - Loop-carried [`MlirVal`]s.
    /// * `yield_vals` - Destination loop-parameter [`MlirVal`]s.
    /// * `cond_off` - Stack offset holding the `scf.condition` predicate.
    fn emit_scf_condition(
        &mut self,
        cond: MlirVal,
        args: &[MlirVal],
        yield_vals: &[MlirVal],
        cond_off: u32,
    ) {
        self.emit_load_gpr(cond, "%rax", "x9");
        let cslot = self.mem_slot(cond_off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovq\t%rax, {cslot}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tstr\tx9, {cslot}");
            }
        }
        self.emit_scf_yield_vals(args, yield_vals);
    }

    /// Emits `MlirOp::ArithConstant` immediate materialization.
    ///
    /// # Arguments
    /// * `literal` - Immediate literal token.
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_arith_constant(&mut self, literal: &str, res_v: Option<MlirVal>) {
        let imm = parse_asm_imm64(literal);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovabsq\t${imm}, %rax");
            }
            NativeAsmArch::Aarch64 => {
                let lo = imm & 0xFFFF;
                let _ = writeln!(self.out, "\tmovz\tx9, #{lo}");
                for shift in [16_u32, 32, 48] {
                    let chunk = (imm.wrapping_shr(shift)) & 0xFFFF;
                    if chunk != 0 {
                        let _ = writeln!(self.out, "\tmovk\tx9, #{chunk}, lsl #{shift}");
                    }
                }
            }
        }
        self.emit_store_gpr_opt(res_v, "%rax", "x9");
    }

    /// Emits `MlirOp::MemRefAlloc` calling `rook_rt_alloc_vec`.
    ///
    /// # Arguments
    /// * `len` - Length [`MlirVal`].
    /// * `elem` - Element [`MlirElemTy`].
    /// * `no_na` - `no_na` header bit.
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_memref_alloc(
        &mut self,
        len: MlirVal,
        elem: MlirElemTy,
        no_na: bool,
        res_v: Option<MlirVal>,
    ) {
        let elem_code: u32 = match elem {
            MlirElemTy::I1 => 1,
            MlirElemTy::I8 => 2,
            MlirElemTy::I32 => 3,
            MlirElemTy::I64 => 4,
            MlirElemTy::F64 => 5,
        };
        let na_bit = u32::from(no_na);
        self.emit_load_gpr(len, "%rdi", "x0");
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovl\t${elem_code}, %esi");
                let _ = writeln!(self.out, "\tmovl\t${na_bit}, %edx");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tmov\tw1, #{elem_code}");
                let _ = writeln!(self.out, "\tmov\tw2, #{na_bit}");
            }
        }
        self.emit_call_sym("rook_rt_alloc_vec");
        self.emit_store_gpr_opt(res_v, "%rax", "x0");
    }

    /// Emits 1-based indexed `MlirOp::MemRefLoad`.
    ///
    /// # Arguments
    /// * `buffer` - Base buffer [`MlirVal`].
    /// * `index` - 1-based index [`MlirVal`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_memref_load(&mut self, buffer: MlirVal, index: MlirVal, res_v: Option<MlirVal>) {
        self.emit_load_gpr(buffer, "%r10", "x9");
        self.emit_load_gpr(index, "%r11", "x10");
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovq\t-8(%r10,%r11,8), %rax");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tsub\tx10, x10, #1");
                let _ = writeln!(self.out, "\tldr\tx9, [x9, x10, lsl #3]");
            }
        }
        self.emit_store_gpr_opt(res_v, "%rax", "x9");
    }

    /// Emits 1-based indexed `MlirOp::MemRefStore`.
    ///
    /// # Arguments
    /// * `value` - Stored [`MlirVal`].
    /// * `buffer` - Target buffer [`MlirVal`].
    /// * `index` - 1-based index [`MlirVal`].
    fn emit_memref_store(&mut self, value: MlirVal, buffer: MlirVal, index: MlirVal) {
        self.emit_load_gpr(buffer, "%r10", "x9");
        self.emit_load_gpr(index, "%r11", "x10");
        self.emit_load_gpr(value, "%rax", "x11");
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovq\t%rax, -8(%r10,%r11,8)");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tsub\tx10, x10, #1");
                let _ = writeln!(self.out, "\tstr\tx11, [x9, x10, lsl #3]");
            }
        }
    }

    /// Emits an AVX2/FMA (`x86_64`) or NEON (`AArch64`) hardware vector loop for `kernel`.
    ///
    /// # Arguments
    /// * `kernel` - [`ElementalKernelOp`] combinator.
    /// * `is_f64` - `true` for `f64` (`%ymm` `pd` / `v.2d`), `false` for `i32` (`%ymm` `d` / `v.4s`).
    /// * `inputs` - Input buffer [`MlirVal`]s.
    /// * `output` - Output buffer [`MlirVal`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_vector_kernel_loop(
        &mut self,
        kernel: ElementalKernelOp,
        is_f64: bool,
        inputs: &[MlirVal],
        output: MlirVal,
        res_v: Option<MlirVal>,
    ) {
        let lid = self.fresh_label();
        self.emit_load_gpr(output, "%rdi", "x0");
        self.emit_call_sym("rook_rt_buf_len");
        match self.arch {
            NativeAsmArch::X86_64 => {
                self.emit_x86_64_avx2_loop(lid, kernel, is_f64, inputs, output);
            }
            NativeAsmArch::Aarch64 => {
                self.emit_aarch64_neon_loop(lid, kernel, is_f64, inputs, output);
            }
        }
        self.emit_load_gpr(output, "%rax", "x9");
        self.emit_store_gpr_opt(res_v, "%rax", "x9");
    }

    /// Emits an `x86_64` 256-bit `AVX2`/`FMA` (`%ymm0..%ymm3`) vector loop body.
    ///
    /// # Arguments
    /// * `lid` - Unique local label number.
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `is_f64` - `true` for `4 x f64`, `false` for `8 x i32`.
    /// * `inputs` - Input buffer [`MlirVal`]s.
    /// * `output` - Output buffer [`MlirVal`].
    fn emit_x86_64_avx2_loop(
        &mut self,
        lid: u32,
        kernel: ElementalKernelOp,
        is_f64: bool,
        inputs: &[MlirVal],
        output: MlirVal,
    ) {
        const PTR_REGS: [&str; 4] = ["%r8", "%r9", "%r10", "%r11"];
        const YMM_REGS: [&str; 4] = ["%ymm0", "%ymm1", "%ymm2", "%ymm3"];
        for (in_v, &preg) in inputs.iter().zip(PTR_REGS.iter()) {
            self.emit_load_gpr(*in_v, preg, "x9");
        }
        self.emit_load_gpr(output, "%rdi", "x0");
        let _ = writeln!(self.out, "\txorq\t%rcx, %rcx");
        let _ = writeln!(self.out, "\ttestq\t%rax, %rax");
        let _ = writeln!(self.out, "\tje\t.Lvec_done_{lid}");
        let _ = writeln!(self.out, ".Lvec_loop_{lid}:");
        let elem_scale = if is_f64 { 8 } else { 4 };
        let load_mnem = if is_f64 { "vmovupd" } else { "vmovdqu" };
        for (idx, (&preg, &yreg)) in PTR_REGS.iter().zip(YMM_REGS.iter()).enumerate() {
            if idx < inputs.len() {
                let _ = writeln!(
                    self.out,
                    "\t{load_mnem}\t({preg},%rcx,{elem_scale}), {yreg}"
                );
            }
        }
        match (kernel, is_f64) {
            (ElementalKernelOp::Add, true) => {
                let _ = writeln!(self.out, "\tvaddpd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Add, false) => {
                let _ = writeln!(self.out, "\tvpaddd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Sub, true) => {
                let _ = writeln!(self.out, "\tvsubpd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Sub, false) => {
                let _ = writeln!(self.out, "\tvpsubd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Mul, true) => {
                let _ = writeln!(self.out, "\tvmulpd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Mul, false) => {
                let _ = writeln!(self.out, "\tvpmulld\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Div, _) => {
                let _ = writeln!(self.out, "\tvdivpd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Fma, _) => {
                let _ = writeln!(self.out, "\tvfmadd213pd\t%ymm2, %ymm1, %ymm0");
            }
            (ElementalKernelOp::Fms, _) => {
                let _ = writeln!(self.out, "\tvfmsub213pd\t%ymm2, %ymm1, %ymm0");
            }
            (ElementalKernelOp::SubAdd, _) => {
                let _ = writeln!(self.out, "\tvsubpd\t%ymm1, %ymm0, %ymm0");
                let _ = writeln!(self.out, "\tvaddpd\t%ymm2, %ymm0, %ymm0");
            }
            (ElementalKernelOp::ScaledMulAdd, _) => {
                let _ = writeln!(self.out, "\tvmulpd\t%ymm1, %ymm0, %ymm0");
                let _ = writeln!(self.out, "\tvfmadd213pd\t%ymm3, %ymm2, %ymm0");
            }
            (ElementalKernelOp::SumSq2, _) => {
                let _ = writeln!(self.out, "\tvmulpd\t%ymm1, %ymm1, %ymm1");
                let _ = writeln!(self.out, "\tvfmadd213pd\t%ymm1, %ymm0, %ymm0");
            }
            (ElementalKernelOp::Sqrt, _) => {
                let _ = writeln!(self.out, "\tvsqrtpd\t%ymm0, %ymm0");
            }
        }
        let step = if is_f64 { 4 } else { 8 };
        let _ = writeln!(self.out, "\t{load_mnem}\t%ymm0, (%rdi,%rcx,{elem_scale})");
        let _ = writeln!(self.out, "\taddq\t${step}, %rcx");
        let _ = writeln!(self.out, "\tcmpq\t%rax, %rcx");
        let _ = writeln!(self.out, "\tjb\t.Lvec_loop_{lid}");
        let _ = writeln!(self.out, "\tvzeroupper");
        let _ = writeln!(self.out, ".Lvec_done_{lid}:");
    }

    /// Emits an `AArch64` 128-bit `NEON` (`v0.2d..v3.2d` / `v0.4s..v3.4s`) vector loop body.
    ///
    /// # Arguments
    /// * `lid` - Unique local label number.
    /// * `kernel` - [`ElementalKernelOp`].
    /// * `is_f64` - `true` for `2 x f64` (`2d`), `false` for `4 x i32` (`4s`).
    /// * `inputs` - Input buffer [`MlirVal`]s.
    /// * `output` - Output buffer [`MlirVal`].
    fn emit_aarch64_neon_loop(
        &mut self,
        lid: u32,
        kernel: ElementalKernelOp,
        is_f64: bool,
        inputs: &[MlirVal],
        output: MlirVal,
    ) {
        const PTR_REGS: [&str; 4] = ["x9", "x10", "x11", "x12"];
        const V_2D: [&str; 4] = ["v0.2d", "v1.2d", "v2.2d", "v3.2d"];
        const V_4S: [&str; 4] = ["v0.4s", "v1.4s", "v2.4s", "v3.4s"];
        for (in_v, &preg) in inputs.iter().zip(PTR_REGS.iter()) {
            self.emit_load_gpr(*in_v, "%r8", preg);
        }
        self.emit_load_gpr(output, "%rdi", "x13");
        let _ = writeln!(self.out, "\tmov\tx8, #0");
        let _ = writeln!(self.out, "\tcbz\tx0, .Lvec_done_{lid}");
        let _ = writeln!(self.out, ".Lvec_loop_{lid}:");
        let vregs = if is_f64 { &V_2D } else { &V_4S };
        for (idx, (&preg, &vreg)) in PTR_REGS.iter().zip(vregs.iter()).enumerate() {
            if idx < inputs.len() {
                let _ = writeln!(self.out, "\tld1\t{{{vreg}}}, [{preg}], #16");
            }
        }
        match (kernel, is_f64) {
            (ElementalKernelOp::Add, true) => {
                let _ = writeln!(self.out, "\tfadd\tv0.2d, v0.2d, v1.2d");
            }
            (ElementalKernelOp::Add, false) => {
                let _ = writeln!(self.out, "\tadd\tv0.4s, v0.4s, v1.4s");
            }
            (ElementalKernelOp::Sub, true) => {
                let _ = writeln!(self.out, "\tfsub\tv0.2d, v0.2d, v1.2d");
            }
            (ElementalKernelOp::Sub, false) => {
                let _ = writeln!(self.out, "\tsub\tv0.4s, v0.4s, v1.4s");
            }
            (ElementalKernelOp::Mul, true) => {
                let _ = writeln!(self.out, "\tfmul\tv0.2d, v0.2d, v1.2d");
            }
            (ElementalKernelOp::Mul, false) => {
                let _ = writeln!(self.out, "\tmul\tv0.4s, v0.4s, v1.4s");
            }
            (ElementalKernelOp::Div, _) => {
                let _ = writeln!(self.out, "\tfdiv\tv0.2d, v0.2d, v1.2d");
            }
            (ElementalKernelOp::Fma, _) => {
                let _ = writeln!(self.out, "\tfmov\tv3.2d, v2.2d");
                let _ = writeln!(self.out, "\tfmla\tv3.2d, v0.2d, v1.2d");
                let _ = writeln!(self.out, "\tfmov\tv0.2d, v3.2d");
            }
            (ElementalKernelOp::Fms, _) => {
                let _ = writeln!(self.out, "\tfneg\tv2.2d, v2.2d");
                let _ = writeln!(self.out, "\tfmla\tv2.2d, v0.2d, v1.2d");
                let _ = writeln!(self.out, "\tfmov\tv0.2d, v2.2d");
            }
            (ElementalKernelOp::SubAdd, _) => {
                let _ = writeln!(self.out, "\tfsub\tv0.2d, v0.2d, v1.2d");
                let _ = writeln!(self.out, "\tfadd\tv0.2d, v0.2d, v2.2d");
            }
            (ElementalKernelOp::ScaledMulAdd, _) => {
                let _ = writeln!(self.out, "\tfmul\tv0.2d, v0.2d, v1.2d");
                let _ = writeln!(self.out, "\tfmla\tv3.2d, v0.2d, v2.2d");
                let _ = writeln!(self.out, "\tfmov\tv0.2d, v3.2d");
            }
            (ElementalKernelOp::SumSq2, _) => {
                let _ = writeln!(self.out, "\tfmul\tv1.2d, v1.2d, v1.2d");
                let _ = writeln!(self.out, "\tfmla\tv1.2d, v0.2d, v0.2d");
                let _ = writeln!(self.out, "\tfmov\tv0.2d, v1.2d");
            }
            (ElementalKernelOp::Sqrt, _) => {
                let _ = writeln!(self.out, "\tfsqrt\tv0.2d, v0.2d");
            }
        }
        let out_v = if is_f64 { "v0.2d" } else { "v0.4s" };
        let step = if is_f64 { 2 } else { 4 };
        let _ = writeln!(self.out, "\tst1\t{{{out_v}}}, [x13], #16");
        let _ = writeln!(self.out, "\tadd\tx8, x8, #{step}");
        let _ = writeln!(self.out, "\tcmp\tx8, x0");
        let _ = writeln!(self.out, "\tb.lo\t.Lvec_loop_{lid}");
        let _ = writeln!(self.out, ".Lvec_done_{lid}:");
    }

    /// Emits scalar binary arithmetic or comparison instructions for `MlirOp::ArithBinary`.
    ///
    /// # Arguments
    /// * `mnemonic` - Upstream MLIR `arith.*` mnemonic.
    /// * `lhs` - Left operand [`MlirVal`].
    /// * `rhs` - Right operand [`MlirVal`].
    /// * `res_ty` - Result [`MlirType`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_arith_binary(
        &mut self,
        mnemonic: &str,
        lhs: MlirVal,
        rhs: MlirVal,
        res_ty: MlirType,
        res_v: Option<MlirVal>,
    ) {
        if res_ty == MlirType::F64 || mnemonic.ends_with('f') {
            let (lo_off, _) = self.slot_of(lhs);
            let (ro_off, _) = self.slot_of(rhs);
            let ls = self.mem_slot(lo_off);
            let rs = self.mem_slot(ro_off);
            match self.arch {
                NativeAsmArch::X86_64 => {
                    let _ = writeln!(self.out, "\tvmovsd\t{ls}, %xmm0");
                    let op_x64 = match mnemonic {
                        "arith.subf" => "vsubsd",
                        "arith.mulf" => "vmulsd",
                        "arith.divf" => "vdivsd",
                        _ => "vaddsd",
                    };
                    let _ = writeln!(self.out, "\t{op_x64}\t{rs}, %xmm0, %xmm0");
                    if let Some(rv) = res_v {
                        let (doff, _) = self.slot_of(rv);
                        let ds = self.mem_slot(doff);
                        let _ = writeln!(self.out, "\tvmovsd\t%xmm0, {ds}");
                    }
                }
                NativeAsmArch::Aarch64 => {
                    let _ = writeln!(self.out, "\tldr\td0, {ls}");
                    let _ = writeln!(self.out, "\tldr\td1, {rs}");
                    let op_arm = match mnemonic {
                        "arith.subf" => "fsub",
                        "arith.mulf" => "fmul",
                        "arith.divf" => "fdiv",
                        _ => "fadd",
                    };
                    let _ = writeln!(self.out, "\t{op_arm}\td0, d0, d1");
                    if let Some(rv) = res_v {
                        let (doff, _) = self.slot_of(rv);
                        let ds = self.mem_slot(doff);
                        let _ = writeln!(self.out, "\tstr\td0, {ds}");
                    }
                }
            }
        } else {
            self.emit_load_gpr(lhs, "%rax", "x9");
            self.emit_load_gpr(rhs, "%rcx", "x10");
            match self.arch {
                NativeAsmArch::X86_64 => {
                    let op_x64 = match mnemonic {
                        "arith.subi" => "subq",
                        "arith.muli" => "imulq",
                        "arith.andi" => "andq",
                        "arith.ori" => "orq",
                        _ => "addq",
                    };
                    let _ = writeln!(self.out, "\t{op_x64}\t%rcx, %rax");
                }
                NativeAsmArch::Aarch64 => {
                    let op_arm = match mnemonic {
                        "arith.subi" => "sub",
                        "arith.muli" => "mul",
                        "arith.andi" => "and",
                        "arith.ori" => "orr",
                        _ => "add",
                    };
                    let _ = writeln!(self.out, "\t{op_arm}\tx9, x9, x10");
                }
            }
            self.emit_store_gpr_opt(res_v, "%rax", "x9");
        }
    }

    /// Emits scalar unary math/negation instructions for `MlirOp::UnaryIntrinsic`.
    ///
    /// # Arguments
    /// * `mnemonic` - Unary intrinsic mnemonic (`"math.sqrt"`, `"arith.negf"`, ...).
    /// * `input` - Input [`MlirVal`].
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_unary_intrinsic(&mut self, mnemonic: &str, input: MlirVal, res_v: Option<MlirVal>) {
        let (in_off, _) = self.slot_of(input);
        let ins = self.mem_slot(in_off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                if mnemonic == "math.sqrt" {
                    let _ = writeln!(self.out, "\tvsqrtsd\t{ins}, %xmm0, %xmm0");
                } else {
                    let _ = writeln!(self.out, "\tvmovsd\t{ins}, %xmm0");
                }
                if let Some(rv) = res_v {
                    let (doff, _) = self.slot_of(rv);
                    let ds = self.mem_slot(doff);
                    let _ = writeln!(self.out, "\tvmovsd\t%xmm0, {ds}");
                }
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tldr\td0, {ins}");
                if mnemonic == "math.sqrt" {
                    let _ = writeln!(self.out, "\tfsqrt\td0, d0");
                } else if mnemonic == "arith.negf" {
                    let _ = writeln!(self.out, "\tfneg\td0, d0");
                }
                if let Some(rv) = res_v {
                    let (doff, _) = self.slot_of(rv);
                    let ds = self.mem_slot(doff);
                    let _ = writeln!(self.out, "\tstr\td0, {ds}");
                }
            }
        }
    }

    /// Emits ABI-marshaled argument loads and `callq` / `bl` for `MlirOp::RuntimeCall`.
    ///
    /// # Arguments
    /// * `callee` - Runtime C symbol name.
    /// * `args` - Argument [`MlirVal`]s.
    /// * `res_v` - Optional result [`MlirVal`].
    fn emit_runtime_call(&mut self, callee: &str, args: &[MlirVal], res_v: Option<MlirVal>) {
        const X64_ARGS: [&str; 6] = ["%rdi", "%rsi", "%rdx", "%rcx", "%r8", "%r9"];
        const ARM_ARGS: [&str; 6] = ["x0", "x1", "x2", "x3", "x4", "x5"];
        for (&av, (&xr, &ar)) in args.iter().zip(X64_ARGS.iter().zip(ARM_ARGS.iter())) {
            self.emit_load_gpr(av, xr, ar);
        }
        self.emit_call_sym(callee);
        self.emit_store_gpr_opt(res_v, "%rax", "x0");
    }

    /// Emits structured branch labels for `MlirOp::ScfIf`.
    ///
    /// # Arguments
    /// * `cond` - Condition [`MlirVal`].
    /// * `then_body` - `then` [`MlirBlock`].
    /// * `else_body` - `else` [`MlirBlock`].
    /// * `res_v` - Optional result [`MlirVal`].
    /// * `cond_off` - Scratch condition slot offset.
    fn emit_scf_if(
        &mut self,
        cond: MlirVal,
        then_body: &MlirBlock,
        else_body: &MlirBlock,
        res_v: Option<MlirVal>,
        cond_off: u32,
    ) {
        let lid = self.fresh_label();
        let yields: Vec<MlirVal> = res_v.into_iter().collect();
        self.emit_load_gpr(cond, "%rax", "x9");
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\ttestq\t%rax, %rax");
                let _ = writeln!(self.out, "\tje\t.Lif_else_{lid}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tcbz\tx9, .Lif_else_{lid}");
            }
        }
        let _ = self.emit_block(then_body, &yields, cond_off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tjmp\t.Lif_end_{lid}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tb\t.Lif_end_{lid}");
            }
        }
        let _ = writeln!(self.out, ".Lif_else_{lid}:");
        let _ = self.emit_block(else_body, &yields, cond_off);
        let _ = writeln!(self.out, ".Lif_end_{lid}:");
    }

    /// Emits structured counted loop assembly for `MlirOp::ScfFor`.
    ///
    /// # Arguments
    /// Emits structured counted loop assembly for `MlirOp::ScfFor`.
    ///
    /// # Arguments
    /// * `bounds` - `(iv, lower, upper)` induction variable and inclusive range [`MlirVal`]s.
    /// * `iter_args` - `(param_val, init_val, ty)` triples.
    /// * `body` - Loop body [`MlirBlock`].
    /// * `res_v` - Optional result [`MlirVal`].
    /// * `cond_off` - Scratch condition slot offset.
    fn emit_scf_for(
        &mut self,
        bounds: (MlirVal, MlirVal, MlirVal),
        iter_args: &[(MlirVal, MlirVal, MlirType)],
        body: &MlirBlock,
        res_v: Option<MlirVal>,
        cond_off: u32,
    ) {
        let (iv, lower, upper) = bounds;
        let lid = self.fresh_label();
        self.emit_load_gpr(lower, "%rax", "x9");
        self.emit_store_gpr_opt(Some(iv), "%rax", "x9");
        let mut iter_params = Vec::with_capacity(iter_args.len());
        for &(pv, init_v, _) in iter_args {
            self.emit_load_gpr(init_v, "%rax", "x9");
            self.emit_store_gpr_opt(Some(pv), "%rax", "x9");
            iter_params.push(pv);
        }
        let _ = writeln!(self.out, ".Lfor_hdr_{lid}:");
        self.emit_load_gpr(iv, "%rax", "x9");
        self.emit_load_gpr(upper, "%rcx", "x10");
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tcmpq\t%rcx, %rax");
                let _ = writeln!(self.out, "\tjg\t.Lfor_end_{lid}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tcmp\tx9, x10");
                let _ = writeln!(self.out, "\tb.gt\t.Lfor_end_{lid}");
            }
        }
        let _ = self.emit_block(body, &iter_params, cond_off);
        self.emit_load_gpr(iv, "%rax", "x9");
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\taddq\t$1, %rax");
                self.emit_store_gpr_opt(Some(iv), "%rax", "x9");
                let _ = writeln!(self.out, "\tjmp\t.Lfor_hdr_{lid}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tadd\tx9, x9, #1");
                self.emit_store_gpr_opt(Some(iv), "%rax", "x9");
                let _ = writeln!(self.out, "\tb\t.Lfor_hdr_{lid}");
            }
        }
        let _ = writeln!(self.out, ".Lfor_end_{lid}:");
        if let (Some(rv), Some(&first_p)) = (res_v, iter_params.first()) {
            self.emit_load_gpr(first_p, "%rax", "x9");
            self.emit_store_gpr_opt(Some(rv), "%rax", "x9");
        }
    }

    /// Emits structured condition/body loop assembly for `MlirOp::ScfWhile`.
    ///
    /// # Arguments
    /// * `init_args` - `(param_val, init_val, ty)` triples.
    /// * `cond_block` - Condition [`MlirBlock`].
    /// * `body_block` - Body [`MlirBlock`].
    /// * `res_v` - Optional result [`MlirVal`].
    /// * `cond_off` - Scratch condition slot offset.
    fn emit_scf_while(
        &mut self,
        init_args: &[(MlirVal, MlirVal, MlirType)],
        cond_block: &MlirBlock,
        body_block: &MlirBlock,
        res_v: Option<MlirVal>,
        cond_off: u32,
    ) {
        let lid = self.fresh_label();
        let mut iter_params = Vec::with_capacity(init_args.len());
        for &(pv, init_v, _) in init_args {
            self.emit_load_gpr(init_v, "%rax", "x9");
            self.emit_store_gpr_opt(Some(pv), "%rax", "x9");
            iter_params.push(pv);
        }
        let _ = writeln!(self.out, ".Lwhile_hdr_{lid}:");
        let _ = self.emit_block(cond_block, &iter_params, cond_off);
        let cslot = self.mem_slot(cond_off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tmovq\t{cslot}, %rax");
                let _ = writeln!(self.out, "\ttestq\t%rax, %rax");
                let _ = writeln!(self.out, "\tje\t.Lwhile_end_{lid}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tldr\tx9, {cslot}");
                let _ = writeln!(self.out, "\tcbz\tx9, .Lwhile_end_{lid}");
            }
        }
        let _ = self.emit_block(body_block, &iter_params, cond_off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                let _ = writeln!(self.out, "\tjmp\t.Lwhile_hdr_{lid}");
            }
            NativeAsmArch::Aarch64 => {
                let _ = writeln!(self.out, "\tb\t.Lwhile_hdr_{lid}");
            }
        }
        let _ = writeln!(self.out, ".Lwhile_end_{lid}:");
        if let (Some(rv), Some(&first_p)) = (res_v, iter_params.first()) {
            self.emit_load_gpr(first_p, "%rax", "x9");
            self.emit_store_gpr_opt(Some(rv), "%rax", "x9");
        }
    }

    /// Emits return value load and frame epilogue for `MlirOp::FuncReturn`.
    ///
    /// # Arguments
    /// * `value` - Returned [`MlirVal`].
    fn emit_func_return(&mut self, value: MlirVal) {
        let (off, _) = self.slot_of(value);
        let slot = self.mem_slot(off);
        match self.arch {
            NativeAsmArch::X86_64 => {
                if self.fn_ret_ty == MlirType::F64 {
                    let _ = writeln!(self.out, "\tvmovsd\t{slot}, %xmm0");
                } else {
                    let _ = writeln!(self.out, "\tmovq\t{slot}, %rax");
                }
                let _ = writeln!(self.out, "\tleave");
                let _ = writeln!(self.out, "\tretq");
            }
            NativeAsmArch::Aarch64 => {
                if self.fn_ret_ty == MlirType::F64 {
                    let _ = writeln!(self.out, "\tldr\td0, {slot}");
                } else {
                    let _ = writeln!(self.out, "\tldr\tx0, {slot}");
                }
                let _ = writeln!(self.out, "\tadd\tsp, sp, #{}", self.frame_bytes);
                let _ = writeln!(self.out, "\tldp\tx29, x30, [sp], #16");
                let _ = writeln!(self.out, "\tret");
            }
        }
    }
}

/// Parses an MLIR constant literal (`"true"`, `"false"`, `"0x..."`, integer, or float) into its raw `u64` bits.
///
/// # Arguments
/// * `literal` - MLIR constant literal text.
///
/// # Returns
/// Raw 64-bit immediate encoding.
fn parse_asm_imm64(literal: &str) -> u64 {
    if literal == "true" {
        return 1;
    }
    if literal == "false" {
        return 0;
    }
    if let Some(hex) = literal
        .strip_prefix("0x")
        .or_else(|| literal.strip_prefix("0X"))
    {
        return u64::from_str_radix(hex, 16).unwrap_or(0);
    }
    if let Ok(signed) = literal.parse::<i64>() {
        return signed.cast_unsigned();
    }
    literal.parse::<f64>().map_or(0, f64::to_bits)
}
