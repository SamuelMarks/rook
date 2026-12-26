// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lowered LLVM IR type lattice, ABI call helpers, and module-header intrinsic declarations (`rook-codegen::llvm_ir::types_abi`).

use crate::line_corr::OutputLineCursor;
use crate::mlir::{MlirBlock, MlirElemTy, MlirOp, MlirType, MlirVal};
use crate::target_spec::CallingConvAbi;
use core::fmt::Write as _;
use rook_core::PointerWidth;
use std::collections::BTreeMap;

/// Lowered LLVM IR type corresponding to an [`MlirType`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum LlvmTy {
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
    /// `<N x double>` `f64` SIMD vector.
    VecF64(
        /// Lane count.
        u32,
    ),
    /// `<N x i32>` `i32` SIMD vector.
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
    pub(super) const fn from_mlir(ty: MlirType) -> Self {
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
    pub(super) fn as_llvm_str(self) -> String {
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
    pub(super) const fn zero_lit(self) -> &'static str {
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
    pub(super) const fn simd_lanes(self) -> u32 {
        match self {
            Self::VecF64(n) | Self::VecI32(n) => n,
            Self::I1 | Self::I32 | Self::I64 | Self::Double | Self::Ptr => 1,
        }
    }
}

/// Target lowering flags shared across per-function LLVM IR emission.
#[derive(Debug, Clone, Copy)]
pub(super) struct TargetLoweringFlags {
    /// Target pointer width (`Bits32` on `wasm32`, `Bits64` on 64-bit targets).
    pub(super) pointer_width: PointerWidth,
    /// `true` when emitting LLVM IR for a WebAssembly target (`wasm32-*` / `wasm64-*`).
    pub(super) is_wasm: bool,
    /// `true` when `+relaxed-simd` is enabled in `target-features`.
    pub(super) has_relaxed_simd: bool,
    /// `true` when `+tail-call` is enabled in `target-features`.
    pub(super) has_tail_call: bool,
}

/// Borrowed module-wide mutable accumulators threaded through per-function LLVM IR emission.
pub(super) struct FuncEmitEnv<'a> {
    /// Signatures `(ret_ty, param_tys)` of in-module `@rook_fn_*` functions for direct/tail calls.
    pub(super) defined_funcs: &'a BTreeMap<String, (LlvmTy, Vec<LlvmTy>)>,
    /// Destination LLVM IR body buffer.
    pub(super) out: &'a mut String,
    /// Collected external runtime symbol signatures.
    pub(super) ext_decls: &'a mut BTreeMap<String, (String, Vec<String>)>,
    /// Distinct `f64` SIMD lane widths referenced by vector intrinsics.
    pub(super) used_f64_vec_lanes: &'a mut Vec<u32>,
    /// Body-relative 1-based output-line-to-source-line provenance map.
    pub(super) body_line_map: &'a mut BTreeMap<u32, u32>,
    /// Incremental [`OutputLineCursor`] tracking emitted `body_ir` lines.
    pub(super) line_cursor: &'a mut OutputLineCursor,
}

/// Strongly-typed parameter bundle for emitting a counted `scf.for` loop in LLVM IR.
pub(super) struct ScfForSpec<'a> {
    /// Induction variable [`MlirVal`].
    pub(super) iv: MlirVal,
    /// Lower bound [`MlirVal`].
    pub(super) lower: MlirVal,
    /// Upper bound [`MlirVal`].
    pub(super) upper: MlirVal,
    /// `(param, init, ty)` loop-carried arguments.
    pub(super) iter_args: &'a [(MlirVal, MlirVal, MlirType)],
    /// Loop body [`MlirBlock`].
    pub(super) body: &'a MlirBlock,
    /// Enclosing function return [`LlvmTy`].
    pub(super) fn_ret_ty: LlvmTy,
    /// Optional `(MlirVal, LlvmTy)` result slot.
    pub(super) res_info: Option<(MlirVal, LlvmTy)>,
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

/// Appends deduplicated vector math intrinsic declarations (`@llvm.fma.*` / `@llvm.fmuladd.*` /
/// `@llvm.sqrt.*`) to `header`.
///
/// # Arguments
/// * `header` - Module header string buffer.
/// * `used_f64_vec_lanes` - Collected `f64` SIMD lane widths.
/// * `flags` - Target lowering flags.
pub(super) fn emit_vec_intrinsic_decls(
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

/// Recursively collects `(MlirVal, LlvmTy)` definitions inside `block` for entry `alloca` generation.
///
/// # Arguments
/// * `block` - [`MlirBlock`].
/// * `val_tys` - Output map.
pub(super) fn collect_block_val_tys(block: &MlirBlock, val_tys: &mut BTreeMap<MlirVal, LlvmTy>) {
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
pub(super) fn normalize_llvm_const(lit: &str, ty: LlvmTy) -> String {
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
