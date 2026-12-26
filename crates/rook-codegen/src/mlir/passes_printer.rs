// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! MLIR optimization pass pipeline (`CSE`, `LICM`, `linalg` fusion, SIMD vectorization, COW refcount audit) (`rook-codegen::mlir::passes_printer`).

use super::{ElementalKernelOp, MlirBlock, MlirElemTy, MlirModule, MlirOp, MlirType, MlirVal};
use crate::context::{CodegenContext, MlirDialect, OptLevel, codegen_err};
use rook_error::RookResult;
use std::collections::{BTreeMap, BTreeSet};

/// Runs the `rook-codegen` MLIR optimization pass pipeline:
/// 1. Canonicalization & dead-instruction cleanup (`>= -O1`),
/// 2. Common subexpression elimination (`CSE`, `>= -O1`),
/// 3. `linalg.generic` elementwise producer-consumer fusion (`mul` + `add` -> `fma`, `>= -O2`),
/// 4. Loop-invariant code motion (`LICM`) & loop tiling (`tile_size = 64` at `-O3`),
/// 5. SIMD super-vectorization (`vector<4xf64>` / `vector<8xi32>` at `>= -O2`),
/// 6. Balanced COW reference-count drop audit.
///
/// # Arguments
/// * `ctx` - [`CodegenContext`] supplying target SIMD widths and optimization level.
/// * `module` - Input [`MlirModule`].
///
/// # Returns
/// Optimized [`MlirModule`].
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if required dialects (`vector`, `llvm`) are missing
/// or if unbalanced COW reference-count drops are detected.
pub fn run_mlir_passes(ctx: &CodegenContext, module: &MlirModule) -> RookResult<MlirModule> {
    if ctx.opt_level.enables_vectorization() {
        ctx.require_dialect(MlirDialect::Vector)?;
    }
    ctx.require_dialect(MlirDialect::Llvm)?;

    let mut out = module.clone();
    for func in &mut out.funcs {
        verify_balanced_refcounts(&func.body)?;
        if ctx.opt_level >= OptLevel::O1 {
            cse_block(&mut func.body);
            licm_block(&mut func.body);
        }
        if ctx.opt_level >= OptLevel::O2 {
            fuse_linalg_elementwise(&mut func.body);
            let tile = ctx.opt_level.enables_tiling().then_some(64);
            vectorize_block(
                &mut func.body,
                ctx.target.f64_simd_lanes,
                ctx.target.i32_simd_lanes,
                tile,
            );
        }
    }
    Ok(out)
}

/// Verifies that every explicit `MlirOp::Retain` in a block has a matching `MlirOp::Release`
/// (zero-leak balanced reference-count drops).
///
/// # Arguments
/// * `block` - [`MlirBlock`] to audit recursively.
///
/// # Returns
/// `Ok(())` when every retained SSA handle is balanced by a release.
///
/// # Errors
/// Returns [`rook_error::RookError::Codegen`] if any `retain` lacks a balancing `release` or vice versa.
pub fn verify_balanced_refcounts(block: &MlirBlock) -> RookResult<()> {
    let mut counts: BTreeMap<MlirVal, i32> = BTreeMap::new();
    for inst in &block.insts {
        match &inst.op {
            MlirOp::Retain { value } => {
                let entry = counts.entry(*value).or_insert(0);
                *entry = entry.saturating_add(1);
            }
            MlirOp::Release { value } => {
                let entry = counts.entry(*value).or_insert(0);
                *entry = entry.saturating_sub(1);
            }
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                verify_balanced_refcounts(then_body)?;
                verify_balanced_refcounts(else_body)?;
            }
            MlirOp::ScfFor { body, .. } => verify_balanced_refcounts(body)?,
            MlirOp::ScfWhile {
                cond_block,
                body_block,
                ..
            } => {
                verify_balanced_refcounts(cond_block)?;
                verify_balanced_refcounts(body_block)?;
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
            | MlirOp::EnsureUnique { .. }
            | MlirOp::RuntimeCall { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
    for (val, balance) in counts {
        if balance != 0 {
            return Err(codegen_err(&format!(
                "unbalanced COW reference count on {val}: net retain-release delta = {balance}"
            )));
        }
    }
    Ok(())
}

/// Eliminates duplicate `arith.constant` definitions within `block` (`CSE` + canonicalization).
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
fn cse_block(block: &mut MlirBlock) {
    let mut const_table: BTreeMap<(MlirType, String), MlirVal> = BTreeMap::new();
    let mut subst: BTreeMap<MlirVal, MlirVal> = BTreeMap::new();
    let mut kept = Vec::with_capacity(block.insts.len());

    for mut inst in core::mem::take(&mut block.insts) {
        rewrite_inst_operands(&mut inst.op, &subst);
        if let (Some((v, ty)), MlirOp::ArithConstant { literal }) = (&inst.result, &inst.op) {
            let key = (*ty, literal.clone());
            if let Some(&canon) = const_table.get(&key) {
                subst.insert(*v, canon);
                continue;
            }
            const_table.insert(key, *v);
        }
        kept.push(inst);
    }
    block.insts = kept;
}

/// Hoists loop-invariant `arith.constant` ops out of `scf.for` bodies (`LICM`).
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
fn licm_block(block: &mut MlirBlock) {
    let mut out = Vec::with_capacity(block.insts.len());
    for mut inst in core::mem::take(&mut block.insts) {
        if let MlirOp::ScfFor { ref mut body, .. } = inst.op {
            licm_block(body);
            let mut hoisted = Vec::new();
            let mut body_kept = Vec::with_capacity(body.insts.len());
            for b_inst in core::mem::take(&mut body.insts) {
                if matches!(b_inst.op, MlirOp::ArithConstant { .. }) {
                    hoisted.push(b_inst);
                } else {
                    body_kept.push(b_inst);
                }
            }
            body.insts = body_kept;
            out.extend(hoisted);
        } else if let MlirOp::ScfIf {
            ref mut then_body,
            ref mut else_body,
            ..
        } = inst.op
        {
            licm_block(then_body);
            licm_block(else_body);
        }
        out.push(inst);
    }
    block.insts = out;
}

/// Fuses producer `LinalgGeneric1D(Mul, [a, b])` feeding consumer `LinalgGeneric1D(Add, [prod, c])`
/// into a single zero-intermediate `LinalgGeneric1D(Fma, [a, b, c])`.
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
fn fuse_linalg_elementwise(block: &mut MlirBlock) {
    let mut mul_producers: BTreeMap<MlirVal, (MlirElemTy, MlirVal, MlirVal)> = BTreeMap::new();
    let mut sub_producers: BTreeMap<MlirVal, (MlirElemTy, MlirVal, MlirVal)> = BTreeMap::new();
    let mut fused_dead: BTreeSet<MlirVal> = BTreeSet::new();

    for inst in &mut block.insts {
        match &mut inst.op {
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                fuse_linalg_elementwise(then_body);
                fuse_linalg_elementwise(else_body);
            }
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                ..
            } => {
                if *kernel == ElementalKernelOp::Mul
                    && let &[lhs, rhs] = inputs.as_slice()
                    && let Some((res_v, _)) = inst.result
                {
                    mul_producers.insert(res_v, (*elem, lhs, rhs));
                } else if *kernel == ElementalKernelOp::Sub
                    && let &[lhs, rhs] = inputs.as_slice()
                    && let Some((res_v, _)) = inst.result
                {
                    if *elem == MlirElemTy::F64
                        && let Some(&(_, a_buf, b_buf)) = mul_producers.get(&lhs)
                    {
                        *kernel = ElementalKernelOp::Fms;
                        *inputs = vec![a_buf, b_buf, rhs];
                        fused_dead.insert(lhs);
                    } else {
                        sub_producers.insert(res_v, (*elem, lhs, rhs));
                    }
                } else if *kernel == ElementalKernelOp::Add
                    && *elem == MlirElemTy::F64
                    && let &[p0, p1] = inputs.as_slice()
                {
                    if let (Some(&(_, a0, a1)), Some(&(_, b0, b1))) =
                        (mul_producers.get(&p0), mul_producers.get(&p1))
                        && a0 == a1
                        && b0 == b1
                    {
                        *kernel = ElementalKernelOp::SumSq2;
                        *inputs = vec![a0, b0];
                        fused_dead.insert(p0);
                        fused_dead.insert(p1);
                    } else if let Some(&(_, a_buf, b_buf)) = mul_producers.get(&p0) {
                        if let Some(&(_, c_buf, x_buf)) = mul_producers.get(&a_buf) {
                            *kernel = ElementalKernelOp::ScaledMulAdd;
                            *inputs = vec![c_buf, x_buf, b_buf, p1];
                            fused_dead.insert(p0);
                            fused_dead.insert(a_buf);
                        } else {
                            *kernel = ElementalKernelOp::Fma;
                            *inputs = vec![a_buf, b_buf, p1];
                            fused_dead.insert(p0);
                        }
                    } else if let Some(&(_, a_buf, b_buf)) = sub_producers.get(&p0) {
                        *kernel = ElementalKernelOp::SubAdd;
                        *inputs = vec![a_buf, b_buf, p1];
                        fused_dead.insert(p0);
                    }
                }
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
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
            | MlirOp::ScfFor { .. }
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
    if !fused_dead.is_empty() {
        prune_fused_dead_insts(block, &mut fused_dead);
    }
}

/// Removes single-use fused producer instructions from `block` while retaining any producer
/// whose [`MlirVal`] result is still referenced by a surviving instruction.
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
/// * `fused_dead` - Candidate fused producer [`MlirVal`] set.
fn prune_fused_dead_insts(block: &mut MlirBlock, fused_dead: &mut BTreeSet<MlirVal>) {
    for inst in block.insts.iter_mut().rev() {
        if !inst.result.is_some_and(|(v, _)| fused_dead.contains(&v)) {
            visit_inst_operands_mut(&mut inst.op, &mut |v| {
                fused_dead.remove(v);
            });
        }
    }
    block
        .insts
        .retain(|inst| !inst.result.is_some_and(|(v, _)| fused_dead.contains(&v)));
}

/// Converts `LinalgGeneric1D` ops over `f64` and `i32` into SIMD `SimdElementalLoop` ops
/// (`vector<4xf64>` / `vector<8xi32>`).
///
/// # Arguments
/// * `block` - Mutable [`MlirBlock`].
/// * `f64_lanes` - SIMD lane width for `f64` (`4`).
/// * `i32_lanes` - SIMD lane width for `i32` (`8`).
/// * `tile_size` - Optional `-O3` cache tile size.
fn vectorize_block(block: &mut MlirBlock, f64_lanes: u32, i32_lanes: u32, tile_size: Option<u32>) {
    for inst in &mut block.insts {
        match &mut inst.op {
            MlirOp::LinalgGeneric1D {
                kernel,
                elem,
                inputs,
                output,
                ..
            } => {
                let lanes = match elem {
                    MlirElemTy::F64 => f64_lanes,
                    MlirElemTy::I32 => i32_lanes,
                    MlirElemTy::I1 | MlirElemTy::I8 | MlirElemTy::I64 => continue,
                };
                inst.op = MlirOp::SimdElementalLoop {
                    kernel: *kernel,
                    vec_ty: MlirType::Vector { lanes, elem: *elem },
                    inputs: core::mem::take(inputs),
                    output: *output,
                    tile_size,
                };
            }
            MlirOp::ScfIf {
                then_body,
                else_body,
                ..
            } => {
                vectorize_block(then_body, f64_lanes, i32_lanes, tile_size);
                vectorize_block(else_body, f64_lanes, i32_lanes, tile_size);
            }
            MlirOp::ScfFor { body, .. } => {
                vectorize_block(body, f64_lanes, i32_lanes, tile_size);
            }
            MlirOp::ArithConstant { .. }
            | MlirOp::MemRefAlloc { .. }
            | MlirOp::LinalgFill { .. }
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
            | MlirOp::ScfWhile { .. }
            | MlirOp::ScfYield { .. }
            | MlirOp::ScfCondition { .. }
            | MlirOp::FuncReturn { .. } => {}
        }
    }
}

/// Visits every [`MlirVal`] operand inside `op` (recursing into nested region blocks).
///
/// # Arguments
/// * `op` - Mutable [`MlirOp`].
/// * `visit` - Visitor callback invoked on each [`MlirVal`] operand slot.
fn visit_inst_operands_mut(op: &mut MlirOp, visit: &mut dyn FnMut(&mut MlirVal)) {
    match op {
        MlirOp::ArithConstant { .. } => {}
        MlirOp::MemRefAlloc { len: v, .. }
        | MlirOp::MemRefDim { buffer: v }
        | MlirOp::UnaryIntrinsic { input: v, .. }
        | MlirOp::Retain { value: v }
        | MlirOp::Release { value: v }
        | MlirOp::EnsureUnique { input: v }
        | MlirOp::FuncReturn { value: v } => visit(v),
        MlirOp::LinalgFill { value: a, dst: b }
        | MlirOp::LinalgMatmul { lhs: a, rhs: b }
        | MlirOp::MemRefLoad {
            buffer: a,
            index: b,
        }
        | MlirOp::ArithBinary { lhs: a, rhs: b, .. } => {
            visit(a);
            visit(b);
        }
        MlirOp::MemRefStore {
            value,
            buffer,
            index,
        } => {
            visit(value);
            visit(buffer);
            visit(index);
        }
        MlirOp::LinalgGeneric1D { inputs, output, .. }
        | MlirOp::SimdElementalLoop { inputs, output, .. } => {
            for iv in inputs {
                visit(iv);
            }
            visit(output);
        }
        MlirOp::RuntimeCall { args, .. } | MlirOp::ScfYield { values: args } => {
            for av in args {
                visit(av);
            }
        }
        MlirOp::ScfCondition { cond, args } => {
            visit(cond);
            for av in args {
                visit(av);
            }
        }
        MlirOp::ScfIf {
            cond,
            then_body,
            else_body,
        } => {
            visit(cond);
            for i in &mut then_body.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
            for i in &mut else_body.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
        }
        MlirOp::ScfFor {
            lower,
            upper,
            iter_args,
            body,
            ..
        } => {
            visit(lower);
            visit(upper);
            for (_, init_v, _) in iter_args {
                visit(init_v);
            }
            for i in &mut body.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
        }
        MlirOp::ScfWhile {
            init_args,
            cond_block,
            body_block,
        } => {
            for (_, init_v, _) in init_args {
                visit(init_v);
            }
            for i in &mut cond_block.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
            for i in &mut body_block.insts {
                visit_inst_operands_mut(&mut i.op, visit);
            }
        }
    }
}

/// Rewrites direct [`MlirVal`] operands inside `op` using `subst`.
///
/// # Arguments
/// * `op` - Mutable [`MlirOp`].
/// * `subst` - Canonical replacement map.
fn rewrite_inst_operands(op: &mut MlirOp, subst: &BTreeMap<MlirVal, MlirVal>) {
    visit_inst_operands_mut(op, &mut |v| {
        if let Some(&nv) = subst.get(v) {
            *v = nv;
        }
    });
}
