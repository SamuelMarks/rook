// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic upstream MLIR textual assembly printer with `loc(...)` line correlations (`rook-codegen::mlir::printer`).

use super::{
    ElementalKernelOp, MlirBlock, MlirElemTy, MlirInst, MlirModule, MlirOp, MlirType, MlirVal,
};
use crate::line_corr::{
    LineCorrelationMap, MlirSourceLoc, OutputLineCursor, record_line_correlation,
};
use core::fmt::Write as _;

/// Mutable output accumulator threaded through [`MlirBlock`] pretty-printing.
struct MlirPrintCtx<'a> {
    /// Destination MLIR textual assembly string.
    out: &'a mut String,
    /// 1-based source-line-to-MLIR-line correlation table.
    corr: &'a mut LineCorrelationMap,
    /// Incremental newline counter over `out`.
    cursor: &'a mut OutputLineCursor,
}

/// Shared buffer operands (`inputs`, `output`, `tile_size`) for elemental MLIR print helpers.
#[derive(Clone, Copy)]
struct ElementalPrintIo<'a> {
    /// Input buffer SSA operands.
    inputs: &'a [MlirVal],
    /// Output buffer SSA operand.
    output: MlirVal,
    /// Optional cache-blocking tile size.
    tile_size: Option<u32>,
}

/// Per-instruction preformatted header tokens shared across instruction printers.
#[derive(Clone, Copy)]
struct InstPrintHead<'a> {
    /// Numeric leading space count.
    indent: usize,
    /// Leading space indentation string.
    pad: &'a str,
    /// Optional `"%m<id> = "` prefix.
    lhs: &'a str,
    /// Optional result [`MlirType`].
    res_ty: Option<MlirType>,
    /// Optional `" loc(...)"` suffix.
    loc_sfx: &'a str,
    /// 1-based R source line (`0` when unlocated).
    src_line: u32,
    /// 1-based starting MLIR output line.
    start_line: u32,
}

/// Emits deterministic upstream MLIR textual assembly for `module`.
///
/// # Arguments
/// * `module` - [`MlirModule`] to print.
///
/// # Returns
/// Formatted `.mlir` assembly string.
#[must_use]
pub fn print_mlir(module: &MlirModule) -> String {
    print_mlir_correlated(module).0
}

/// Emits deterministic upstream MLIR textual assembly for `module` alongside exact
/// `source_line -> mlir_line_range` correlations.
///
/// # Arguments
/// * `module` - [`MlirModule`] to print.
///
/// # Returns
/// Pair `(mlir_text, line_correlations)` with `loc("<file>":<line>:<col>)` suffixes on located instructions.
#[must_use]
pub fn print_mlir_correlated(module: &MlirModule) -> (String, LineCorrelationMap) {
    let mut out = String::new();
    let mut corr = LineCorrelationMap::new();
    let mut cursor = OutputLineCursor::new();
    let _ = writeln!(
        out,
        "module attributes {{llvm.target_triple = \"{}\"}} {{",
        module.target_triple
    );
    {
        let mut pctx = MlirPrintCtx {
            out: &mut out,
            corr: &mut corr,
            cursor: &mut cursor,
        };
        for func in &module.funcs {
            let params_str = func
                .params
                .iter()
                .map(|(v, ty)| format!("{v}: {ty}"))
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(
                pctx.out,
                "  func.func @{}({}) -> {} {{",
                func.sym_name, params_str, func.ret_ty
            );
            print_mlir_block(&func.body, 4, &mut pctx);
            let _ = writeln!(pctx.out, "  }}");
        }
    }
    let _ = writeln!(out, "}}");
    (out, corr)
}

/// Prints an [`MlirBlock`] at `indent` spaces while recording 1-based source-to-MLIR line spans.
///
/// # Arguments
/// * `block` - [`MlirBlock`] to render.
/// * `indent` - Leading space count.
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_mlir_block(block: &MlirBlock, indent: usize, pctx: &mut MlirPrintCtx<'_>) {
    let pad = " ".repeat(indent);
    for inst in &block.insts {
        print_single_mlir_inst(inst, indent, &pad, pctx);
    }
}

/// Formats a comma-separated list of [`MlirVal`] SSA operands.
///
/// # Arguments
/// * `vals` - Operand slice.
///
/// # Returns
/// Comma-separated operand string.
fn join_mlir_vals(vals: &[MlirVal]) -> String {
    vals.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Formats `iter_args` bindings (`%m1 = %m0 : f64, ...`) for `scf.for` / `scf.while`.
///
/// # Arguments
/// * `iter_args` - Slice of `(param, init, ty)` triples.
///
/// # Returns
/// Comma-separated `iter_args` binding text.
fn format_iter_args(iter_args: &[(MlirVal, MlirVal, MlirType)]) -> String {
    iter_args
        .iter()
        .map(|(p, init, t)| format!("{p} = {init} : {t}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Writes a single formatted MLIR line (`{pad}{body}{loc_sfx}`) and records its 1-based correlation.
///
/// # Arguments
/// * `pctx` - Mutable [`MlirPrintCtx`].
/// * `h` - [`InstPrintHead`] carrying padding, location suffix, and line coordinates.
/// * `body` - Formatted operation body string (including optional `%m<id> = ` prefix).
fn emit_inst_line(pctx: &mut MlirPrintCtx<'_>, h: InstPrintHead<'_>, body: &str) {
    let _ = writeln!(pctx.out, "{}{body}{}", h.pad, h.loc_sfx);
    record_line_correlation(pctx.corr, h.src_line, h.start_line, h.start_line);
}

/// Prints one [`MlirInst`] at `indent` / `pad` into `pctx`.
///
/// # Arguments
/// * `inst` - [`MlirInst`] to print.
/// * `indent` - Numeric space indentation count.
/// * `pad` - Precomputed space padding string.
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_single_mlir_inst(inst: &MlirInst, indent: usize, pad: &str, pctx: &mut MlirPrintCtx<'_>) {
    let start_line = pctx.cursor.next_line_1based(pctx.out);
    let loc_sfx = inst
        .loc
        .as_ref()
        .map_or_else(String::new, MlirSourceLoc::format_mlir_suffix);
    let src_line = inst.loc.as_ref().map_or(0, |l| l.line.raw());
    let lhs = inst
        .result
        .map_or_else(String::new, |(v, _)| format!("{v} = "));
    let res_ty = inst.result.map(|(_, ty)| ty);
    let h = InstPrintHead {
        indent,
        pad,
        lhs: &lhs,
        res_ty,
        loc_sfx: &loc_sfx,
        src_line,
        start_line,
    };
    dispatch_print_mlir_op(&inst.op, h, pctx);
}

/// Dispatches `op` formatting onto `pctx` using precomputed [`InstPrintHead`] metadata.
///
/// # Arguments
/// * `op` - [`MlirOp`] to render.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn dispatch_print_mlir_op(op: &MlirOp, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    match op {
        MlirOp::ArithConstant { literal } => print_const_line(literal, h, pctx),
        MlirOp::MemRefAlloc { len, elem, no_na } => {
            print_memref_alloc_line(*len, *elem, *no_na, h, pctx);
        }
        MlirOp::LinalgFill { value, dst } => print_fill_line(*value, *dst, h, pctx),
        MlirOp::LinalgGeneric1D {
            kernel,
            elem,
            inputs,
            output,
            tile_size,
        } => {
            print_generic_pack(*kernel, *elem, (inputs, *output, *tile_size), h, pctx);
        }
        MlirOp::SimdElementalLoop {
            kernel,
            vec_ty,
            inputs,
            output,
            tile_size,
        } => {
            print_simd_pack(*kernel, *vec_ty, (inputs, *output, *tile_size), h, pctx);
        }
        MlirOp::LinalgMatmul { lhs: a, rhs: b } => print_linalg_matmul_line(*a, *b, h, pctx),
        MlirOp::MemRefDim { buffer } => print_dim_line(*buffer, h, pctx),
        MlirOp::MemRefLoad { buffer, index } => print_load_line(*buffer, *index, h, pctx),
        MlirOp::MemRefStore {
            value,
            buffer,
            index,
        } => {
            print_store_line(*value, *buffer, *index, h, pctx);
        }
        MlirOp::ArithBinary {
            mnemonic,
            lhs: a,
            rhs: b,
        } => {
            print_bin_line(mnemonic, *a, *b, h, pctx);
        }
        MlirOp::UnaryIntrinsic { mnemonic, input } => print_unary_line(mnemonic, *input, h, pctx),
        MlirOp::Retain { value } => print_rc_line(*value, "retain", h, pctx),
        MlirOp::Release { value } => print_rc_line(*value, "release", h, pctx),
        MlirOp::EnsureUnique { input } => print_ensure_unique_line(*input, h, pctx),
        MlirOp::RuntimeCall { callee, args } => print_runtime_call_line(callee, args, h, pctx),
        MlirOp::ScfIf {
            cond,
            then_body,
            else_body,
        } => {
            print_scf_if_op(*cond, then_body, else_body, h, pctx);
        }
        MlirOp::ScfFor {
            iv,
            lower,
            upper,
            iter_args,
            body,
        } => {
            print_scf_for_op((*iv, *lower, *upper), iter_args, body, h, pctx);
        }
        MlirOp::ScfWhile {
            init_args,
            cond_block,
            body_block,
        } => {
            print_scf_while_op(init_args, cond_block, body_block, h, pctx);
        }
        MlirOp::ScfYield { values } => print_yield_line(values, h, pctx),
        MlirOp::ScfCondition { cond, args } => print_cond_line(*cond, args, h, pctx),
        MlirOp::FuncReturn { value } => emit_inst_line(pctx, h, &format!("func.return {value}")),
    }
}

/// Prints an `arith.constant` line.
///
/// # Arguments
/// * `lit` - Constant literal text.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_const_line(lit: &str, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    let ty = h.res_ty.unwrap_or(MlirType::Index);
    emit_inst_line(pctx, h, &format!("{}arith.constant {lit} : {ty}", h.lhs));
}

/// Prints a `linalg.fill` line.
///
/// # Arguments
/// * `val` - Fill value [`MlirVal`].
/// * `dst` - Destination [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_fill_line(val: MlirVal, dst: MlirVal, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    emit_inst_line(pctx, h, &format!("linalg.fill ins({val}) outs({dst})"));
}

/// Prints a `memref.dim` line.
///
/// # Arguments
/// * `buf` - Buffer [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_dim_line(buf: MlirVal, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    emit_inst_line(pctx, h, &format!("{}memref.dim {buf}, %c0 : index", h.lhs));
}

/// Prints a `memref.load` line.
///
/// # Arguments
/// * `buf` - Buffer [`MlirVal`].
/// * `idx` - Index [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_load_line(buf: MlirVal, idx: MlirVal, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    let ty = h.res_ty.unwrap_or(MlirType::F64);
    emit_inst_line(
        pctx,
        h,
        &format!("{}memref.load {buf}[{idx}] : {ty}", h.lhs),
    );
}

/// Prints a `memref.store` line.
///
/// # Arguments
/// * `val` - Value [`MlirVal`].
/// * `buf` - Buffer [`MlirVal`].
/// * `idx` - Index [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_store_line(
    val: MlirVal,
    buf: MlirVal,
    idx: MlirVal,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    emit_inst_line(pctx, h, &format!("memref.store {val}, {buf}[{idx}]"));
}

/// Prints a binary arithmetic line.
///
/// # Arguments
/// * `mnem` - Dialect mnemonic.
/// * `a` - Left [`MlirVal`].
/// * `b` - Right [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_bin_line(
    mnem: &str,
    a: MlirVal,
    b: MlirVal,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let ty = h.res_ty.unwrap_or(MlirType::F64);
    emit_inst_line(pctx, h, &format!("{}{mnem} {a}, {b} : {ty}", h.lhs));
}

/// Prints a unary intrinsic line.
///
/// # Arguments
/// * `mnem` - Dialect mnemonic.
/// * `x` - Input [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_unary_line(mnem: &str, x: MlirVal, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    let ty = h.res_ty.unwrap_or(MlirType::F64);
    emit_inst_line(pctx, h, &format!("{}{mnem} {x} : {ty}", h.lhs));
}

/// Prints a `@rook_rt_retain` or `@rook_rt_release` call line.
///
/// # Arguments
/// * `val` - Operand [`MlirVal`].
/// * `verb` - `"retain"` or `"release"`.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_rc_line(val: MlirVal, verb: &str, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    emit_inst_line(
        pctx,
        h,
        &format!("func.call @rook_rt_{verb}({val}) : () -> ()"),
    );
}

/// Prints an `scf.yield` line.
///
/// # Arguments
/// * `vals` - Yielded [`MlirVal`]s.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_yield_line(vals: &[MlirVal], h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    emit_inst_line(pctx, h, &format!("scf.yield {}", join_mlir_vals(vals)));
}

/// Prints an `scf.condition` line.
///
/// # Arguments
/// * `cond` - Condition [`MlirVal`].
/// * `args` - Forwarded [`MlirVal`]s.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_cond_line(
    cond: MlirVal,
    args: &[MlirVal],
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    emit_inst_line(
        pctx,
        h,
        &format!("scf.condition({cond}) {}", join_mlir_vals(args)),
    );
}

/// Unpacks `(inputs, output, tile_size)` and delegates to [`print_linalg_generic_line`].
///
/// # Arguments
/// * `k` - [`ElementalKernelOp`].
/// * `elem` - [`MlirElemTy`].
/// * `io` - `(inputs, output, tile_size)`.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_generic_pack(
    k: ElementalKernelOp,
    elem: MlirElemTy,
    io: (&[MlirVal], MlirVal, Option<u32>),
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let pio = ElementalPrintIo {
        inputs: io.0,
        output: io.1,
        tile_size: io.2,
    };
    print_linalg_generic_line(k, elem, pio, h, pctx);
}

/// Unpacks `(inputs, output, tile_size)` and delegates to [`print_simd_loop_line`].
///
/// # Arguments
/// * `k` - [`ElementalKernelOp`].
/// * `vec_ty` - SIMD [`MlirType`].
/// * `io` - `(inputs, output, tile_size)`.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_simd_pack(
    k: ElementalKernelOp,
    vec_ty: MlirType,
    io: (&[MlirVal], MlirVal, Option<u32>),
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let pio = ElementalPrintIo {
        inputs: io.0,
        output: io.1,
        tile_size: io.2,
    };
    print_simd_loop_line(k, vec_ty, pio, h, pctx);
}

/// Prints a `memref.alloc` operation line.
///
/// # Arguments
/// * `len` - Length [`MlirVal`].
/// * `elem` - [`MlirElemTy`].
/// * `no_na` - `rook.no_na` attribute flag.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_memref_alloc_line(
    len: MlirVal,
    elem: MlirElemTy,
    no_na: bool,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let lhs = h.lhs;
    emit_inst_line(
        pctx,
        h,
        &format!(
            "{lhs}memref.alloc({len}) {{rook.no_na = {no_na}}} : memref<?x{}>",
            elem.as_str()
        ),
    );
}

/// Prints a `linalg.matmul` operation line.
///
/// # Arguments
/// * `lhs_mat` - Left matrix [`MlirVal`].
/// * `rhs_mat` - Right matrix [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_linalg_matmul_line(
    lhs_mat: MlirVal,
    rhs_mat: MlirVal,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let lhs = h.lhs;
    let ty = h.res_ty.unwrap_or(MlirType::MemRef2D(MlirElemTy::F64));
    emit_inst_line(
        pctx,
        h,
        &format!(
            "{lhs}linalg.matmul ins({lhs_mat}, {rhs_mat} : memref<?x?xf64>, memref<?x?xf64>) -> {ty}"
        ),
    );
}

/// Prints a `func.call @rook_rt_ensure_unique` operation line.
///
/// # Arguments
/// * `input` - Operand [`MlirVal`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_ensure_unique_line(input: MlirVal, h: InstPrintHead<'_>, pctx: &mut MlirPrintCtx<'_>) {
    let lhs = h.lhs;
    let ty = h.res_ty.unwrap_or(MlirType::SexpStruct);
    emit_inst_line(
        pctx,
        h,
        &format!("{lhs}func.call @rook_rt_ensure_unique({input}) : ({ty}) -> {ty}"),
    );
}

/// Prints a `func.call @<callee>(...)` runtime call line.
///
/// # Arguments
/// * `callee` - Runtime function symbol.
/// * `args` - Call argument [`MlirVal`]s.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - Mutable [`MlirPrintCtx`].
fn print_runtime_call_line(
    callee: &str,
    args: &[MlirVal],
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let lhs = h.lhs;
    let ty_s = h.res_ty.map_or_else(|| "()".to_owned(), |t| t.to_string());
    emit_inst_line(
        pctx,
        h,
        &format!(
            "{lhs}func.call @{callee}({}) -> {ty_s}",
            join_mlir_vals(args)
        ),
    );
}

/// Prints a `linalg.generic` rank-1 elemental operation line.
///
/// # Arguments
/// * `kernel` - [`ElementalKernelOp`].
/// * `elem` - [`MlirElemTy`].
/// * `io` - [`ElementalPrintIo`] operands and tile metadata.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - [`MlirPrintCtx`].
fn print_linalg_generic_line(
    kernel: ElementalKernelOp,
    elem: MlirElemTy,
    io: ElementalPrintIo<'_>,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let ins_s = join_mlir_vals(io.inputs);
    let output = io.output;
    let tile_attr = io
        .tile_size
        .map_or_else(String::new, |t| format!(" {{tile = {t}}}"));
    let _ = writeln!(
        pctx.out,
        "{}{}linalg.generic {{kernel = \"{}\"}}{tile_attr} ins({ins_s}) outs({output}) : memref<?x{}>{}",
        h.pad,
        h.lhs,
        kernel.as_str(),
        elem.as_str(),
        h.loc_sfx
    );
    record_line_correlation(pctx.corr, h.src_line, h.start_line, h.start_line);
}

/// Prints a `scf.for.simd` vectorized elemental loop line.
///
/// # Arguments
/// * `kernel` - [`ElementalKernelOp`].
/// * `vec_ty` - SIMD [`MlirType`].
/// * `io` - [`ElementalPrintIo`] operands and tile metadata.
/// * `h` - [`InstPrintHead`].
/// * `pctx` - [`MlirPrintCtx`].
fn print_simd_loop_line(
    kernel: ElementalKernelOp,
    vec_ty: MlirType,
    io: ElementalPrintIo<'_>,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let ins_s = join_mlir_vals(io.inputs);
    let output = io.output;
    let tile_s = io
        .tile_size
        .map_or_else(String::new, |t| format!(", tile = {t}"));
    let vec_op = match kernel {
        ElementalKernelOp::Fma
        | ElementalKernelOp::Fms
        | ElementalKernelOp::ScaledMulAdd
        | ElementalKernelOp::SumSq2 => "vector.fma",
        ElementalKernelOp::Sqrt => "math.sqrt",
        ElementalKernelOp::Add
        | ElementalKernelOp::Sub
        | ElementalKernelOp::SubAdd
        | ElementalKernelOp::Mul
        | ElementalKernelOp::Div => "vector.arith",
    };
    let _ = writeln!(
        pctx.out,
        "{}{}scf.for.simd {{kernel = \"{}\"{tile_s}}} ins({ins_s}) outs({output}) {{ vector.load : {vec_ty}; {vec_op} : {vec_ty}; vector.store : {vec_ty} }}{}",
        h.pad,
        h.lhs,
        kernel.as_str(),
        h.loc_sfx
    );
    record_line_correlation(pctx.corr, h.src_line, h.start_line, h.start_line);
}

/// Prints a nested `scf.if` region operation.
///
/// # Arguments
/// * `cond` - Condition [`MlirVal`].
/// * `then_body` - `then` [`MlirBlock`].
/// * `else_body` - `else` [`MlirBlock`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - [`MlirPrintCtx`].
fn print_scf_if_op(
    cond: MlirVal,
    then_body: &MlirBlock,
    else_body: &MlirBlock,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let (pad, lhs, loc_sfx) = (h.pad, h.lhs, h.loc_sfx);
    let ty_s = h.res_ty.map_or_else(String::new, |t| format!(" -> ({t})"));
    let _ = writeln!(pctx.out, "{pad}{lhs}scf.if {cond}{ty_s} {{");
    record_line_correlation(pctx.corr, h.src_line, h.start_line, h.start_line);
    print_mlir_block(then_body, h.indent.saturating_add(2), pctx);
    let _ = writeln!(pctx.out, "{pad}}} else {{");
    print_mlir_block(else_body, h.indent.saturating_add(2), pctx);
    let close_line = pctx.cursor.next_line_1based(pctx.out);
    let _ = writeln!(pctx.out, "{pad}}}{loc_sfx}");
    record_line_correlation(
        pctx.corr,
        h.src_line,
        close_line,
        pctx.cursor.last_written_line_1based(pctx.out, close_line),
    );
}

/// Prints a nested `scf.for` region operation.
///
/// # Arguments
/// * `bounds` - `(iv, lower, upper)` [`MlirVal`] loop header triple.
/// * `iter_args` - Loop-carried bindings.
/// * `body` - Loop body [`MlirBlock`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - [`MlirPrintCtx`].
fn print_scf_for_op(
    bounds: (MlirVal, MlirVal, MlirVal),
    iter_args: &[(MlirVal, MlirVal, MlirType)],
    body: &MlirBlock,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let (iv, lower, upper) = bounds;
    let (pad, lhs, loc_sfx) = (h.pad, h.lhs, h.loc_sfx);
    let ia_s = format_iter_args(iter_args);
    let _ = writeln!(
        pctx.out,
        "{pad}{lhs}scf.for {iv} = {lower} to {upper} iter_args({ia_s}) {{"
    );
    record_line_correlation(pctx.corr, h.src_line, h.start_line, h.start_line);
    print_mlir_block(body, h.indent.saturating_add(2), pctx);
    let close_line = pctx.cursor.next_line_1based(pctx.out);
    let _ = writeln!(pctx.out, "{pad}}}{loc_sfx}");
    record_line_correlation(
        pctx.corr,
        h.src_line,
        close_line,
        pctx.cursor.last_written_line_1based(pctx.out, close_line),
    );
}

/// Prints a nested `scf.while` region operation.
///
/// # Arguments
/// * `init_args` - Loop-carried bindings.
/// * `cond_block` - Condition [`MlirBlock`].
/// * `body_block` - Body [`MlirBlock`].
/// * `h` - [`InstPrintHead`].
/// * `pctx` - [`MlirPrintCtx`].
fn print_scf_while_op(
    init_args: &[(MlirVal, MlirVal, MlirType)],
    cond_block: &MlirBlock,
    body_block: &MlirBlock,
    h: InstPrintHead<'_>,
    pctx: &mut MlirPrintCtx<'_>,
) {
    let (pad, lhs, loc_sfx) = (h.pad, h.lhs, h.loc_sfx);
    let ia_s = format_iter_args(init_args);
    let _ = writeln!(pctx.out, "{pad}{lhs}scf.while ({ia_s}) {{");
    record_line_correlation(pctx.corr, h.src_line, h.start_line, h.start_line);
    print_mlir_block(cond_block, h.indent.saturating_add(2), pctx);
    let _ = writeln!(pctx.out, "{pad}}} do {{");
    print_mlir_block(body_block, h.indent.saturating_add(2), pctx);
    let close_line = pctx.cursor.next_line_1based(pctx.out);
    let _ = writeln!(pctx.out, "{pad}}}{loc_sfx}");
    record_line_correlation(
        pctx.corr,
        h.src_line,
        close_line,
        pctx.cursor.last_written_line_1based(pctx.out, close_line),
    );
}
