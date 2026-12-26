// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Translation of upstream [`MlirModule`] into target-configured LLVM IR (`.ll`) (`rook-codegen::llvm_ir`).
//!
//! Emits valid opaque-pointer LLVM IR configured with host `datalayout`, `triple`, CPU features
//! (`apple-m1` `+neon` / `x86-64-v3` `+avx2,+fma`), `<4 x double>` and `<8 x i32>` SIMD vector loops,
//! `@cblas_dgemm` / `@rook_rt_matmul_blas` BLAS dispatches, and balanced `@rook_rt_retain` /
//! `@rook_rt_release` COW reference-count calls.

/// Per-function [`MlirBlock`] and [`MlirInst`] translation into LLVM IR.
mod inst_translate;
/// Strip-mined hardware SIMD vector + scalar remainder LLVM IR emitters.
mod simd_loops;
/// Lowered LLVM IR type lattice, `%rook.sexp` ABI call helpers, and intrinsic header formatters.
mod types_abi;

pub use types_abi::format_extern_sexp_abi_call;

use crate::context::{CodegenContext, OptLevel, codegen_err};
use crate::line_corr::{
    LineCorrelationMap, OutputLineCursor, next_output_line_1based, record_line_correlation,
    shift_line_correlations,
};
use crate::mlir::{MlirFunc, MlirModule, MlirType, MlirVal};
use crate::target_spec::{BinaryObjectFormat, CallingConvAbi};
use core::fmt::Write as _;
use inst_translate::LlvmFuncEmitter;
use rook_error::RookResult;
use std::collections::BTreeMap;
use types_abi::{
    FuncEmitEnv, LlvmTy, TargetLoweringFlags, collect_block_val_tys, emit_vec_intrinsic_decls,
};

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

    {
        let mut env = FuncEmitEnv {
            defined_funcs: &defined_funcs,
            out: &mut body_ir,
            ext_decls: &mut ext_decls,
            used_f64_vec_lanes: &mut used_f64_vec_lanes,
            body_line_map: &mut body_line_map,
            line_cursor: &mut line_cursor,
        };
        for func in &module.funcs {
            emit_llvm_func(func, flags, &mut env);
        }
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

/// Emits a single [`MlirFunc`] as a `define ... @rook_fn_<sym_name>(...) #0` in LLVM IR.
///
/// # Arguments
/// * `func` - [`MlirFunc`].
/// * `flags` - [`TargetLoweringFlags`] controlling pointer width, WASM exports, FMA, and tail calls.
/// * `env` - Mutable [`FuncEmitEnv`] holding module-wide output buffers and declaration maps.
fn emit_llvm_func(func: &MlirFunc, flags: TargetLoweringFlags, env: &mut FuncEmitEnv<'_>) {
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
        env.out,
        "define {} @{fn_sym}({params_sig}) #0{wasm_export_attr} {{",
        ret_lty.as_llvm_str(),
    );
    let _ = writeln!(env.out, "entry:");

    for (&v, &lty) in &val_tys {
        let ts = lty.as_llvm_str();
        let _ = writeln!(env.out, "  %slot_m{} = alloca {ts}", v.0);
        let _ = writeln!(
            env.out,
            "  store {ts} {}, ptr %slot_m{}",
            lty.zero_lit(),
            v.0
        );
    }
    for &(pv, pty) in &func.params {
        let lty = LlvmTy::from_mlir(pty);
        let _ = writeln!(
            env.out,
            "  store {} %arg_m{}, ptr %slot_m{}",
            lty.as_llvm_str(),
            pv.0,
            pv.0
        );
    }

    let terminated = {
        let mut emitter = LlvmFuncEmitter {
            out: env.out,
            current_fn_sym: fn_sym,
            flags,
            val_tys,
            defined_funcs: env.defined_funcs,
            ext_decls: env.ext_decls,
            used_f64_vec_lanes: env.used_f64_vec_lanes,
            body_line_map: env.body_line_map,
            line_cursor: env.line_cursor,
            tmp_id: 0,
        };
        emitter.emit_block(&func.body, ret_lty, &[], None)
    };
    if !terminated {
        let _ = writeln!(
            env.out,
            "  ret {} {}",
            ret_lty.as_llvm_str(),
            ret_lty.zero_lit()
        );
    }
    let _ = writeln!(env.out, "}}\n");
}
