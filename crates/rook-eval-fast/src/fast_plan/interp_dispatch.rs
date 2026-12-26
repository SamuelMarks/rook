// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Exhaustive 58-variant [`FastRegOp`] instruction dispatcher for `exec_fast_plan`.

use super::interp_exec::{
    ActivePlanState, RootExecCtx, step_load_const, step_load_free, step_load_local,
    step_load_upvalue, step_move_reg, step_store_local, step_store_upvalue, step_take_local,
};
use super::opcodes::FastRegOp;
use super::{FastExecStack, interp_ops, interp_ops_scalar};
use rook_eval_core::value::{EvalOutput, FlowResult};
use rook_eval_core::vm::Vm;

/// Executes one [`FastRegOp`] exhaustively across all 58 variants without wildcard arms.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
/// * `op_pc` - Instruction offset of `op`.
///
/// # Returns
/// `Ok(Some(out))` on root return, `Ok(None)` to continue stepping.
///
/// # Errors
/// Propagates runtime evaluation or control-flow errors.
pub(super) fn step_fast_reg_op(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
    op_pc: usize,
) -> FlowResult<Option<EvalOutput>> {
    step_fast_reg_op_a(vm, root, stack, st, op)?;
    step_fast_reg_op_b1(vm, root, stack, st, op)?;
    step_fast_reg_op_b2(vm, root, stack, st, op)?;
    step_fast_reg_op_c1(vm, root, stack, st, op)?;
    step_fast_reg_op_c2(vm, root, stack, st, op)?;
    step_fast_reg_op_d(vm, root, stack, st, op, op_pc)
}

/// Steps boxed register, local/upvalue, and arithmetic [`FastRegOp`] instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates runtime evaluation errors.
fn step_fast_reg_op_a(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
) -> FlowResult<()> {
    match op {
        FastRegOp::LoadConst {
            dst,
            const_idx,
            visible,
        } => step_load_const(root.plan, stack, st, *dst, *const_idx, *visible),
        FastRegOp::MoveReg { dst, src, visible } => step_move_reg(stack, st, *dst, *src, *visible),
        FastRegOp::LoadLocal { dst, slot } => step_load_local(vm, root, stack, st, *dst, *slot)?,
        FastRegOp::TakeLocal { dst, slot } => step_take_local(vm, root, stack, st, *dst, *slot)?,
        FastRegOp::LoadFree { dst, sym_idx } => {
            step_load_free(vm, root, stack, st, *dst, *sym_idx)?;
        }
        FastRegOp::LoadUpvalue { dst, upval } => {
            step_load_upvalue(vm, root, stack, st, *dst, *upval)?;
        }
        FastRegOp::StoreUpvalue { upval, src, dst } => {
            step_store_upvalue(vm, root, stack, st, (*upval, *src, *dst))?;
        }
        FastRegOp::StoreLocal { slot, src, dst } => step_store_local(stack, st, *slot, *src, *dst),
        FastRegOp::Unary { dst, kind, src } => {
            interp_ops::step_unary(vm, root, stack, st, (*dst, *kind, *src))?;
        }
        FastRegOp::BinArith {
            dst,
            kind,
            lhs,
            rhs,
        } => {
            interp_ops::step_bin_arith(vm, root, stack, st, (*dst, *kind, *lhs, *rhs))?;
        }
        FastRegOp::Elemental {
            dst,
            kernel,
            a,
            b,
            c,
        } => {
            interp_ops::step_elemental(vm, root, stack, st, (*dst, *kernel), (*a, *b, *c))?;
        }
        FastRegOp::Cmp {
            dst,
            kind,
            lhs,
            rhs,
        } => {
            interp_ops::step_cmp(vm, root, stack, st, (*dst, *kind, *lhs, *rhs))?;
        }
        FastRegOp::VecLogic { .. }
        | FastRegOp::Colon { .. }
        | FastRegOp::Subset1D { .. }
        | FastRegOp::SubassignLocal1D { .. }
        | FastRegOp::Dollar { .. }
        | FastRegOp::Jump { .. }
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep { .. }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::Return { .. }
        | FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. }
        | FastRegOp::F64Arith { .. }
        | FastRegOp::F64Math1 { .. }
        | FastRegOp::I32AddImm { .. }
        | FastRegOp::ForIntRangeInit { .. }
        | FastRegOp::ForIntRangeStep { .. }
        | FastRegOp::BoxF64 { .. }
        | FastRegOp::BoxI32 { .. }
        | FastRegOp::BoxSmallF64Vec { .. }
        | FastRegOp::UnboxF64Guard { .. }
        | FastRegOp::ConstructSmallF64Vec { .. }
        | FastRegOp::VecGetF64ByI32 { .. }
        | FastRegOp::VecSetF64ByI32InPlace { .. } => {}
    }
    Ok(())
}

/// Steps logic, colon, and 1-D subsetting [`FastRegOp`] instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates runtime evaluation errors.
fn step_fast_reg_op_b1(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
) -> FlowResult<()> {
    match op {
        FastRegOp::VecLogic {
            dst,
            is_or,
            lhs,
            rhs,
        } => {
            interp_ops::step_vec_logic(vm, root, stack, st, (*dst, *is_or, *lhs, *rhs))?;
        }
        FastRegOp::Colon { dst, start, end } => {
            interp_ops::step_colon(vm, root, stack, st, (*dst, *start, *end))?;
        }
        FastRegOp::Subset1D {
            dst,
            is_double_bracket,
            base,
            index,
        } => {
            interp_ops::step_subset_1d(
                vm,
                root,
                stack,
                st,
                (*dst, *is_double_bracket, *base, *index),
            )?;
        }
        FastRegOp::SubassignLocal1D {
            slot,
            is_double_bracket,
            index,
            value,
            dst,
        } => {
            interp_ops::step_subassign_local_1d(
                vm,
                root,
                stack,
                st,
                (*slot, *is_double_bracket),
                (*index, *value, *dst),
            )?;
        }
        FastRegOp::Dollar {
            dst,
            base,
            field_sym_idx,
        } => {
            interp_ops::step_dollar(vm, root, stack, st, (*dst, *base, *field_sym_idx))?;
        }
        FastRegOp::LoadConst { .. }
        | FastRegOp::MoveReg { .. }
        | FastRegOp::LoadLocal { .. }
        | FastRegOp::TakeLocal { .. }
        | FastRegOp::LoadFree { .. }
        | FastRegOp::LoadUpvalue { .. }
        | FastRegOp::StoreUpvalue { .. }
        | FastRegOp::StoreLocal { .. }
        | FastRegOp::Unary { .. }
        | FastRegOp::BinArith { .. }
        | FastRegOp::Elemental { .. }
        | FastRegOp::Cmp { .. }
        | FastRegOp::Jump { .. }
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep { .. }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::Return { .. }
        | FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. }
        | FastRegOp::F64Arith { .. }
        | FastRegOp::F64Math1 { .. }
        | FastRegOp::I32AddImm { .. }
        | FastRegOp::ForIntRangeInit { .. }
        | FastRegOp::ForIntRangeStep { .. }
        | FastRegOp::BoxF64 { .. }
        | FastRegOp::BoxI32 { .. }
        | FastRegOp::BoxSmallF64Vec { .. }
        | FastRegOp::UnboxF64Guard { .. }
        | FastRegOp::ConstructSmallF64Vec { .. }
        | FastRegOp::VecGetF64ByI32 { .. }
        | FastRegOp::VecSetF64ByI32InPlace { .. } => {}
    }
    Ok(())
}

/// Steps branch, short-circuit, and `for`-range [`FastRegOp`] instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates runtime evaluation errors.
fn step_fast_reg_op_b2(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
) -> FlowResult<()> {
    match op {
        FastRegOp::Jump { target_pc } => st.pc = usize::try_from(*target_pc).unwrap_or(0),
        FastRegOp::JumpIfFalse { cond, target_pc } => {
            interp_ops::step_jump_if_false(vm, stack, st, *cond, *target_pc)?;
        }
        FastRegOp::JumpIfNotCmp {
            kind,
            lhs,
            rhs,
            target_pc,
        } => {
            interp_ops::step_jump_if_not_cmp(vm, root, stack, st, (*kind, *lhs, *rhs, *target_pc))?;
        }
        FastRegOp::ShortCircuitJump {
            lhs,
            is_or,
            dst,
            done_pc,
        } => {
            interp_ops::step_short_circuit_jump(stack, st, (*lhs, *is_or, *dst, *done_pc))?;
        }
        FastRegOp::ShortCircuitCombine {
            lhs,
            rhs,
            is_or,
            dst,
        } => {
            interp_ops::step_short_circuit_combine(stack, st, (*lhs, *rhs, *is_or, *dst))?;
        }
        FastRegOp::ForRangeInit {
            seq_src,
            var_slot,
            exit_pc,
        } => interp_ops::step_for_range_init(stack, st, *seq_src, *var_slot, *exit_pc),
        FastRegOp::ForRangeStep {
            var_slot,
            write_var,
            body_pc,
            exit_pc,
        } => {
            interp_ops::step_for_range_iter(stack, st, *var_slot, *write_var, (*body_pc, *exit_pc));
        }
        FastRegOp::ForRangePop { target_depth } => {
            interp_ops::step_for_range_pop(stack, st, *target_depth);
        }
        FastRegOp::LoadConst { .. }
        | FastRegOp::MoveReg { .. }
        | FastRegOp::LoadLocal { .. }
        | FastRegOp::TakeLocal { .. }
        | FastRegOp::LoadFree { .. }
        | FastRegOp::LoadUpvalue { .. }
        | FastRegOp::StoreUpvalue { .. }
        | FastRegOp::StoreLocal { .. }
        | FastRegOp::Unary { .. }
        | FastRegOp::BinArith { .. }
        | FastRegOp::Elemental { .. }
        | FastRegOp::Cmp { .. }
        | FastRegOp::VecLogic { .. }
        | FastRegOp::Colon { .. }
        | FastRegOp::Subset1D { .. }
        | FastRegOp::SubassignLocal1D { .. }
        | FastRegOp::Dollar { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::Return { .. }
        | FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. }
        | FastRegOp::F64Arith { .. }
        | FastRegOp::F64Math1 { .. }
        | FastRegOp::I32AddImm { .. }
        | FastRegOp::ForIntRangeInit { .. }
        | FastRegOp::ForIntRangeStep { .. }
        | FastRegOp::BoxF64 { .. }
        | FastRegOp::BoxI32 { .. }
        | FastRegOp::BoxSmallF64Vec { .. }
        | FastRegOp::UnboxF64Guard { .. }
        | FastRegOp::ConstructSmallF64Vec { .. }
        | FastRegOp::VecGetF64ByI32 { .. }
        | FastRegOp::VecSetF64ByI32InPlace { .. } => {}
    }
    Ok(())
}

/// Steps builtin, dynamic, generic, native-kernel, and fused-loop [`FastRegOp`] instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates runtime evaluation or control-flow errors.
fn step_fast_reg_op_c1(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
) -> FlowResult<()> {
    match op {
        FastRegOp::CallBuiltin { dst, sym_idx, args } => {
            interp_ops::step_call_builtin(vm, root, stack, st, (*dst, *sym_idx), args)?;
        }
        FastRegOp::CallDynamic {
            dst,
            local_callee,
            sym_idx,
            raw_args,
        } => {
            interp_ops::step_call_dynamic(
                vm,
                root,
                stack,
                st,
                (*dst, *local_callee, *sym_idx),
                raw_args,
            )?;
        }
        FastRegOp::CallGeneric {
            dst,
            pic,
            sym_idx,
            raw_args,
        } => {
            interp_ops::step_call_generic(vm, root, stack, st, (*dst, *pic, *sym_idx), raw_args)?;
        }
        FastRegOp::CallNativeKernel { dst, payload } => {
            interp_ops::step_call_native_kernel(vm, root, stack, st, *dst, payload)?;
        }
        FastRegOp::MandelbrotRecurrenceLoop { payload } => {
            interp_ops::step_mandelbrot_loop(vm, stack, st, payload);
        }
        FastRegOp::CountLeF64 {
            dst,
            vec_reg,
            lim_reg,
            masked_non_nan,
        } => {
            interp_ops::step_count_le_f64(
                vm,
                root,
                stack,
                st,
                (*dst, *vec_reg, *lim_reg, *masked_non_nan),
            )?;
        }
        FastRegOp::LoadConst { .. }
        | FastRegOp::MoveReg { .. }
        | FastRegOp::LoadLocal { .. }
        | FastRegOp::TakeLocal { .. }
        | FastRegOp::LoadFree { .. }
        | FastRegOp::LoadUpvalue { .. }
        | FastRegOp::StoreUpvalue { .. }
        | FastRegOp::StoreLocal { .. }
        | FastRegOp::Unary { .. }
        | FastRegOp::BinArith { .. }
        | FastRegOp::Elemental { .. }
        | FastRegOp::Cmp { .. }
        | FastRegOp::VecLogic { .. }
        | FastRegOp::Colon { .. }
        | FastRegOp::Subset1D { .. }
        | FastRegOp::SubassignLocal1D { .. }
        | FastRegOp::Dollar { .. }
        | FastRegOp::Jump { .. }
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep { .. }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::Return { .. }
        | FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. }
        | FastRegOp::F64Arith { .. }
        | FastRegOp::F64Math1 { .. }
        | FastRegOp::I32AddImm { .. }
        | FastRegOp::ForIntRangeInit { .. }
        | FastRegOp::ForIntRangeStep { .. }
        | FastRegOp::BoxF64 { .. }
        | FastRegOp::BoxI32 { .. }
        | FastRegOp::BoxSmallF64Vec { .. }
        | FastRegOp::UnboxF64Guard { .. }
        | FastRegOp::ConstructSmallF64Vec { .. }
        | FastRegOp::VecGetF64ByI32 { .. }
        | FastRegOp::VecSetF64ByI32InPlace { .. } => {}
    }
    Ok(())
}

/// Steps self-call, unboxed scalar arithmetic/math, and int-range [`FastRegOp`] instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates runtime evaluation or control-flow errors.
fn step_fast_reg_op_c2(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
) -> FlowResult<()> {
    match op {
        FastRegOp::SelfCall { dst, payload } => {
            interp_ops_scalar::step_self_call_op(
                vm,
                root.activation(st.bases()),
                stack,
                st,
                *dst,
                payload,
            )?;
        }
        FastRegOp::F64Arith {
            dst,
            kind,
            lhs,
            rhs,
        } => {
            interp_ops_scalar::step_f64_arith(
                vm,
                root.cl.env_id,
                stack,
                st,
                (*dst, *kind, *lhs, *rhs),
            )?;
        }
        FastRegOp::F64Math1 { dst, op, src } => {
            interp_ops_scalar::step_f64_math1(vm, root.cl.env_id, stack, st, (*dst, *op, *src))?;
        }
        FastRegOp::I32AddImm { dst, src, imm } => {
            interp_ops_scalar::step_i32_add_imm(vm, root.cl.env_id, stack, st, (*dst, *src, *imm))?;
        }
        FastRegOp::ForIntRangeInit { iv, start, end } => {
            interp_ops_scalar::step_for_int_range_init(stack, st, *iv, *start, *end)?;
        }
        FastRegOp::ForIntRangeStep { body_pc, exit_pc } => {
            interp_ops_scalar::step_for_int_range_step(stack, st, *body_pc, *exit_pc);
        }
        FastRegOp::LoadConst { .. }
        | FastRegOp::MoveReg { .. }
        | FastRegOp::LoadLocal { .. }
        | FastRegOp::TakeLocal { .. }
        | FastRegOp::LoadFree { .. }
        | FastRegOp::LoadUpvalue { .. }
        | FastRegOp::StoreUpvalue { .. }
        | FastRegOp::StoreLocal { .. }
        | FastRegOp::Unary { .. }
        | FastRegOp::BinArith { .. }
        | FastRegOp::Elemental { .. }
        | FastRegOp::Cmp { .. }
        | FastRegOp::VecLogic { .. }
        | FastRegOp::Colon { .. }
        | FastRegOp::Subset1D { .. }
        | FastRegOp::SubassignLocal1D { .. }
        | FastRegOp::Dollar { .. }
        | FastRegOp::Jump { .. }
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep { .. }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::Return { .. }
        | FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. }
        | FastRegOp::BoxF64 { .. }
        | FastRegOp::BoxI32 { .. }
        | FastRegOp::BoxSmallF64Vec { .. }
        | FastRegOp::UnboxF64Guard { .. }
        | FastRegOp::ConstructSmallF64Vec { .. }
        | FastRegOp::VecGetF64ByI32 { .. }
        | FastRegOp::VecSetF64ByI32InPlace { .. } => {}
    }
    Ok(())
}

/// Steps return, tail-self-call, unboxed burst entry, and small-vector [`FastRegOp`] instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`] root closure and plan metadata.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op` - Current bytecode instruction.
/// * `op_pc` - Instruction offset of `op`.
///
/// # Returns
/// `Ok(Some(out))` on root return, `Ok(None)` to continue stepping.
///
/// # Errors
/// Propagates runtime evaluation or control-flow errors.
fn step_fast_reg_op_d(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op: &FastRegOp,
    op_pc: usize,
) -> FlowResult<Option<EvalOutput>> {
    match op {
        FastRegOp::TailSelfCall { payload } => {
            return interp_ops_scalar::step_tail_self_call_op(
                vm,
                root.activation(st.bases()),
                stack,
                st,
                payload,
            );
        }
        FastRegOp::Return { src } => return Ok(interp_ops_scalar::step_return_op(stack, st, *src)),
        FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. } => {
            interp_ops_scalar::step_enter_unboxed_burst(vm, root, stack, st, op_pc)?;
        }
        FastRegOp::BoxF64 { dst, src } => interp_ops_scalar::step_box_f64(stack, st, *dst, *src),
        FastRegOp::BoxI32 { dst, src } => interp_ops_scalar::step_box_i32(stack, st, *dst, *src),
        FastRegOp::BoxSmallF64Vec { dst, slot, sv } => {
            interp_ops_scalar::step_box_small_f64_vec(vm, root, stack, st, (*dst, *slot, *sv))?;
        }
        FastRegOp::UnboxF64Guard { dst, src, deopt_pc } => {
            interp_ops_scalar::step_unbox_f64_guard(root.plan, stack, st, *dst, *src, *deopt_pc);
        }
        FastRegOp::ConstructSmallF64Vec {
            slot,
            sv,
            elems,
            dst,
        } => {
            interp_ops_scalar::step_construct_small_f64_vec(stack, st, *slot, *sv, elems, *dst);
        }
        FastRegOp::VecGetF64ByI32 {
            dst,
            base_slot,
            sv,
            idx,
        } => {
            interp_ops_scalar::step_vec_get_f64_by_i32(
                vm,
                root,
                stack,
                st,
                (*dst, *base_slot, *sv, *idx),
            )?;
        }
        FastRegOp::VecSetF64ByI32InPlace {
            slot,
            sv,
            idx,
            val,
            dst,
        } => {
            interp_ops_scalar::step_vec_set_f64_by_i32(
                vm,
                root,
                stack,
                st,
                (*slot, *sv, *idx, *val),
                *dst,
            )?;
        }
        FastRegOp::LoadConst { .. }
        | FastRegOp::MoveReg { .. }
        | FastRegOp::LoadLocal { .. }
        | FastRegOp::TakeLocal { .. }
        | FastRegOp::LoadFree { .. }
        | FastRegOp::LoadUpvalue { .. }
        | FastRegOp::StoreUpvalue { .. }
        | FastRegOp::StoreLocal { .. }
        | FastRegOp::Unary { .. }
        | FastRegOp::BinArith { .. }
        | FastRegOp::Elemental { .. }
        | FastRegOp::Cmp { .. }
        | FastRegOp::VecLogic { .. }
        | FastRegOp::Colon { .. }
        | FastRegOp::Subset1D { .. }
        | FastRegOp::SubassignLocal1D { .. }
        | FastRegOp::Dollar { .. }
        | FastRegOp::Jump { .. }
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep { .. }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::F64Arith { .. }
        | FastRegOp::F64Math1 { .. }
        | FastRegOp::I32AddImm { .. }
        | FastRegOp::ForIntRangeInit { .. }
        | FastRegOp::ForIntRangeStep { .. } => {}
    }
    Ok(None)
}
