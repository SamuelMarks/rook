// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Typed unboxed scalar, SROA small-vector, self-call, and return opcode steppers.

use super::indices::{LocalSlotIdx, RegIdx};
use super::interp_burst::{BurstFrameWindow, UnboxedBurstCtx, exec_unboxed_burst};
use super::interp_exec::{
    ActivePlanState, DynamicCallSpec, FastCallActivation, ForIterState, RootExecCtx,
    finish_op_with_warns, frame_slots, frame_slots_mut, populate_entry_f64_formals,
    read_local_or_enclosing, set_reg_at, take_local_or_enclosing, take_reg_at,
};
use super::interp_kernels::{exec_fast_dynamic_call, spill_small_vecs_to_local_slots};
use super::opcodes::{FastArithKind, SelfCallPayload};
use super::pic_s3::is_self_binding_unchanged;
use super::{CompiledClosurePlan, FastExecStack, SelfCallFrame};
use crate::fast_scalar::{
    F64RegIdx, FastMath1Op, I32RegIdx, SmallF64Slot, SmallVecSlotIdx, eval_unboxed_f64_arith,
    eval_unboxed_i32_add_imm, literal_finite_i32, literal_scalar_f64, read_inline_small_vec_f64,
    read_vec_f64_by_i32, set_slice_at, write_inline_small_vec_f64, write_vec_f64_by_i32_in_place,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookError;
use rook_eval_core::subset::{apply_subassign_single, eval_subset_single};
use rook_eval_core::value::{EvalFlow, EvalOutput, FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;

/// Spilled small-vector frame context passed to [`read_spilled_vec_f64`] and [`write_spilled_vec_f64`].
#[derive(Clone, Copy)]
struct SpilledVecCtx<'a> {
    /// Active [`CompiledClosurePlan`].
    plan: &'a CompiledClosurePlan,
    /// Frame base in `local_slots`.
    slot_base: usize,
    /// Frame slot count.
    slot_len: usize,
    /// Frame base in `small_vecs`.
    sv_base: usize,
    /// Enclosing environment id.
    env_id: u32,
}

/// Steps [`super::opcodes::FastRegOp::SelfCall`] directly on `stack` or via dynamic fallback.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Caller destination [`RegIdx`].
/// * `payload` - [`SelfCallPayload`] arguments and fallback actuals.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates recursion-depth or dynamic callee errors.
pub(super) fn step_self_call_op(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    payload: &SelfCallPayload,
) -> FlowResult<()> {
    let plan = act.plan;
    if st.self_valid {
        let next_depth = vm
            .call_stack
            .len()
            .saturating_add(vm.active_fast_plans)
            .saturating_add(stack.self_frames.len());
        if next_depth >= vm.max_recursion_depth {
            return Err(RookError::RecursionDepthExceeded {
                limit: u32::try_from(vm.max_recursion_depth).unwrap_or(u32::MAX),
                span: None,
            }
            .into());
        }
        push_in_stack_self_frame(plan, stack, st, dst, payload);
        return Ok(());
    }
    for &areg in &payload.arg_regs {
        let _ = take_reg_at(&mut stack.virt_regs, st.reg_base, areg);
    }
    let spec = DynamicCallSpec {
        local_callee: None,
        sym_idx: payload.sym_idx,
        raw_args: &payload.raw_args,
    };
    let out = exec_fast_dynamic_call(vm, act, stack, spec)?;
    st.self_valid = is_self_binding_unchanged(vm, act.cl, plan);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = out.visible;
    Ok(())
}

/// Allocates and enters a zero-allocation in-stack [`SelfCallFrame`] on `stack`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Caller destination [`RegIdx`].
/// * `payload` - [`SelfCallPayload`] argument registers.
fn push_in_stack_self_frame(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    payload: &SelfCallPayload,
) {
    let new_slot_base = stack.local_slots.len();
    let new_reg_base = stack.virt_regs.len();
    let dbl_reg_base = stack.f64_regs.len();
    let int_reg_base = stack.i32_regs.len();
    let new_bool_base = stack.bool_regs.len();
    let new_sv_base = stack.small_vecs.len();
    for &areg in &payload.arg_regs {
        let aval = take_reg_at(&mut stack.virt_regs, st.reg_base, areg);
        stack.local_slots.push(Some(aval));
    }
    stack
        .local_slots
        .resize_with(new_slot_base.saturating_add(plan.slot_names.len()), || None);
    stack
        .virt_regs
        .resize_with(new_reg_base.saturating_add(plan.reg_count), || RVal::Null);
    stack
        .f64_regs
        .resize(dbl_reg_base.saturating_add(plan.f64_reg_count), 0.0);
    stack
        .i32_regs
        .resize(int_reg_base.saturating_add(plan.i32_reg_count), 0);
    stack
        .bool_regs
        .resize(new_bool_base.saturating_add(plan.bool_reg_count), false);
    stack.small_vecs.resize(
        new_sv_base.saturating_add(plan.small_vec_count),
        SmallF64Slot::default(),
    );
    populate_entry_f64_formals(plan, stack, new_slot_base, dbl_reg_base, new_bool_base);
    let fname = plan
        .symbols
        .get(usize::from(payload.sym_idx))
        .cloned()
        .unwrap_or_default();
    stack.self_frames.push(SelfCallFrame {
        return_pc: u32::try_from(st.pc).unwrap_or(0),
        dst_reg: dst,
        prev_slot_base: st.slot_base,
        prev_reg_base: st.reg_base,
        prev_f64_base: st.f64_base,
        prev_i32_base: st.i32_base,
        prev_bool_base: st.bool_base,
        prev_sv_base: st.sv_base,
        prev_for_depth: st.for_stack.len(),
        prev_vis: st.last_vis,
        call_expr: RVal::Symbol(fname),
    });
    st.slot_base = new_slot_base;
    st.reg_base = new_reg_base;
    st.f64_base = dbl_reg_base;
    st.i32_base = int_reg_base;
    st.bool_base = new_bool_base;
    st.sv_base = new_sv_base;
    st.last_vis = true;
    st.pc = 0;
}

/// Steps [`super::opcodes::FastRegOp::TailSelfCall`] in place or unwinds dynamic fallback.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `payload` - [`SelfCallPayload`] arguments and fallback actuals.
///
/// # Returns
/// `Ok(Some(out))` when a shadowed root tail call completes, else `Ok(None)`.
///
/// # Errors
/// Propagates dynamic callee errors.
pub(super) fn step_tail_self_call_op(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    payload: &SelfCallPayload,
) -> FlowResult<Option<EvalOutput>> {
    let plan = act.plan;
    if st.self_valid {
        let mut next_args = Vec::with_capacity(payload.arg_regs.len());
        for &areg in &payload.arg_regs {
            next_args.push(take_reg_at(&mut stack.virt_regs, st.reg_base, areg));
        }
        let slots_mut =
            frame_slots_mut(&mut stack.local_slots, st.slot_base, plan.slot_names.len());
        for (idx, slot_cell) in slots_mut.iter_mut().enumerate() {
            *slot_cell = next_args
                .get_mut(idx)
                .map(|v| core::mem::replace(v, RVal::Null));
        }
        populate_entry_f64_formals(plan, stack, st.slot_base, st.f64_base, st.bool_base);
        st.last_vis = true;
        st.pc = 0;
        return Ok(None);
    }
    for &areg in &payload.arg_regs {
        let _ = take_reg_at(&mut stack.virt_regs, st.reg_base, areg);
    }
    let spec = DynamicCallSpec {
        local_callee: None,
        sym_idx: payload.sym_idx,
        raw_args: &payload.raw_args,
    };
    let out = exec_fast_dynamic_call(vm, act, stack, spec)?;
    if let Some(caller_frame) = stack.self_frames.pop() {
        st.restore_caller_frame(stack, &caller_frame);
        st.self_valid = is_self_binding_unchanged(vm, act.cl, plan);
        set_reg_at(
            &mut stack.virt_regs,
            st.reg_base,
            caller_frame.dst_reg,
            out.value,
        );
        st.last_vis = out.visible;
        Ok(None)
    } else {
        Ok(Some(out))
    }
}

/// Steps [`super::opcodes::FastRegOp::Return`], popping an in-stack caller or exiting the root plan.
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `src` - Return value [`RegIdx`].
///
/// # Returns
/// `Some(EvalOutput)` on root return, `None` when returning to an in-stack `SelfCallFrame`.
#[inline]
pub(super) fn step_return_op(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    src: RegIdx,
) -> Option<EvalOutput> {
    let val = take_reg_at(&mut stack.virt_regs, st.reg_base, src);
    if let Some(caller_frame) = stack.self_frames.pop() {
        st.restore_caller_frame(stack, &caller_frame);
        set_reg_at(&mut stack.virt_regs, st.reg_base, caller_frame.dst_reg, val);
        st.last_vis = true;
        None
    } else {
        Some(EvalOutput {
            value: val,
            visible: st.last_vis,
        })
    }
}

/// Enters [`exec_unboxed_burst`] at `op_pc` and updates `st.pc` to the returned resume PC.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `op_pc` - Starting unboxed instruction offset.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates cold fallback arithmetic or warning handler errors.
pub(super) fn step_enter_unboxed_burst(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    op_pc: usize,
) -> FlowResult<()> {
    let plan = root.plan;
    let win = BurstFrameWindow {
        slot_base: st.slot_base,
        slot_len: plan.slot_names.len(),
        reg_base: st.reg_base,
        f64_base: st.f64_base,
        f64_len: plan.f64_reg_count,
        i32_base: st.i32_base,
        i32_len: plan.i32_reg_count,
        bool_base: st.bool_base,
        bool_len: plan.bool_reg_count,
        sv_base: st.sv_base,
        sv_len: plan.small_vec_count,
    };
    let mut bctx = UnboxedBurstCtx {
        plan,
        stack,
        for_stack: &mut st.for_stack,
        start_pc: op_pc,
        win,
        last_vis: &mut st.last_vis,
        env_id: root.cl.env_id,
    };
    st.pc = exec_unboxed_burst(vm, &mut bctx)?;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::F64Arith`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Enclosing environment id.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, kind, lhs, rhs)` unboxed `f64` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates exiting warning condition handler transfers.
pub(super) fn step_f64_arith(
    vm: &mut Vm,
    env_id: u32,
    stack: &mut FastExecStack,
    st: &ActivePlanState,
    operands: (F64RegIdx, FastArithKind, F64RegIdx, F64RegIdx),
) -> FlowResult<()> {
    let (dst, kind, lhs, rhs) = operands;
    let a = stack
        .f64_regs
        .get(st.f64_base.saturating_add(lhs.index()))
        .copied()
        .unwrap_or(0.0);
    let b = stack
        .f64_regs
        .get(st.f64_base.saturating_add(rhs.index()))
        .copied()
        .unwrap_or(0.0);
    let mut warns = Vec::new();
    let res = eval_unboxed_f64_arith(kind, a, b, &mut warns);
    if !warns.is_empty() {
        vm.flush_warnings(warns, env_id)?;
    }
    set_slice_at(
        &mut stack.f64_regs,
        st.f64_base.saturating_add(dst.index()),
        res,
    );
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::F64Math1`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Enclosing environment id.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, op, src)` unboxed math operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates domain `NaN` warning condition handler transfers.
pub(super) fn step_f64_math1(
    vm: &mut Vm,
    env_id: u32,
    stack: &mut FastExecStack,
    st: &ActivePlanState,
    operands: (F64RegIdx, FastMath1Op, F64RegIdx),
) -> FlowResult<()> {
    let (dst, op, src) = operands;
    let v = stack
        .f64_regs
        .get(st.f64_base.saturating_add(src.index()))
        .copied()
        .unwrap_or(0.0);
    let mut warns = Vec::new();
    let res = op.eval_f64(v, &mut warns);
    if !warns.is_empty() {
        vm.flush_warnings(warns, env_id)?;
    }
    set_slice_at(
        &mut stack.f64_regs,
        st.f64_base.saturating_add(dst.index()),
        res,
    );
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::I32AddImm`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `env_id` - Enclosing environment id.
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, src, imm)` unboxed `i32` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates integer overflow warning handler transfers.
pub(super) fn step_i32_add_imm(
    vm: &mut Vm,
    env_id: u32,
    stack: &mut FastExecStack,
    st: &ActivePlanState,
    operands: (I32RegIdx, I32RegIdx, i32),
) -> FlowResult<()> {
    let (dst, src, imm) = operands;
    let v = stack
        .i32_regs
        .get(st.i32_base.saturating_add(src.index()))
        .copied()
        .unwrap_or(0);
    let (res, overflowed) = eval_unboxed_i32_add_imm(v, imm);
    if overflowed {
        vm.flush_warnings(vec![rook_rt_core::kernels::INT_OVERFLOW_WARNING], env_id)?;
    }
    set_slice_at(
        &mut stack.i32_regs,
        st.i32_base.saturating_add(dst.index()),
        res,
    );
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::ForIntRangeInit`].
///
/// # Arguments
/// * `stack` - Shared [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `iv` - Loop induction [`I32RegIdx`].
/// * `start` - Start bound [`I32RegIdx`].
/// * `end` - End bound [`I32RegIdx`].
///
/// # Returns
/// `Ok(())` on finite endpoints.
///
/// # Errors
/// Signals `"NA/NaN argument"` when `start` or `end` is `NA_integer_`.
pub(super) fn step_for_int_range_init(
    stack: &FastExecStack,
    st: &mut ActivePlanState,
    iv: I32RegIdx,
    start: I32RegIdx,
    end: I32RegIdx,
) -> FlowResult<()> {
    let s = stack
        .i32_regs
        .get(st.i32_base.saturating_add(start.index()))
        .copied()
        .unwrap_or(i32::MIN);
    let e = stack
        .i32_regs
        .get(st.i32_base.saturating_add(end.index()))
        .copied()
        .unwrap_or(i32::MIN);
    if [s, e].contains(&i32::MIN) {
        return Err(rt_err("NA/NaN argument").into());
    }
    let s64 = i64::from(s);
    let e64 = i64::from(e);
    let step: i64 = if s64 <= e64 { 1 } else { -1 };
    let rem = e64.abs_diff(s64).saturating_add(1);
    st.for_stack.push(ForIterState::UnboxedInt {
        iv,
        cur: s64,
        step,
        rem,
    });
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::ForIntRangeStep`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `body_pc` - Loop body entry offset.
/// * `exit_pc` - Loop exit offset.
pub(super) fn step_for_int_range_step(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    body_pc: u32,
    exit_pc: u32,
) {
    let stepped = match st.for_stack.last_mut() {
        Some(ForIterState::UnboxedInt { iv, cur, step, rem }) => {
            if *rem > 0 {
                let v32 = i32::try_from(*cur).unwrap_or(0);
                set_slice_at(
                    &mut stack.i32_regs,
                    st.i32_base.saturating_add(iv.index()),
                    v32,
                );
                *cur = cur.saturating_add(*step);
                *rem = rem.saturating_sub(1);
                true
            } else {
                false
            }
        }
        Some(ForIterState::Compact { .. } | ForIterState::Materialized { .. }) | None => false,
    };
    if stepped {
        st.pc = usize::try_from(body_pc).unwrap_or(0);
    } else {
        let _ = st.for_stack.pop();
        st.pc = usize::try_from(exit_pc).unwrap_or(0);
    }
}

/// Steps [`super::opcodes::FastRegOp::BoxF64`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `src` - Source [`F64RegIdx`].
#[inline]
pub(super) fn step_box_f64(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    src: F64RegIdx,
) {
    let v = stack
        .f64_regs
        .get(st.f64_base.saturating_add(src.index()))
        .copied()
        .unwrap_or(0.0);
    set_reg_at(
        &mut stack.virt_regs,
        st.reg_base,
        dst,
        RVal::scalar_dbl(RDouble::from_raw_bits(v.to_bits())),
    );
    st.last_vis = true;
}

/// Steps [`super::opcodes::FastRegOp::BoxI32`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `src` - Source [`I32RegIdx`].
#[inline]
pub(super) fn step_box_i32(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    src: I32RegIdx,
) {
    let v = stack
        .i32_regs
        .get(st.i32_base.saturating_add(src.index()))
        .copied()
        .unwrap_or(i32::MIN);
    let ri = RInteger::from_finite_i32(v).unwrap_or(RInteger::NA);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, RVal::scalar_int(ri));
    st.last_vis = true;
}

/// Steps [`super::opcodes::FastRegOp::BoxSmallF64Vec`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, slot, sv)` destination register, fallback slot, and inline vector slot.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unbound variable errors if spilled and unset.
pub(super) fn step_box_small_f64_vec(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, LocalSlotIdx, SmallVecSlotIdx),
) -> FlowResult<()> {
    let (dst, slot, sv) = operands;
    let inline_v = stack
        .small_vecs
        .get(st.sv_base.saturating_add(sv.index()))
        .and_then(SmallF64Slot::to_rval);
    let val = if let Some(v) = inline_v {
        v
    } else {
        let slots = frame_slots(&stack.local_slots, st.slot_base, root.plan.slot_names.len());
        read_local_or_enclosing(vm, slots, slot, root.plan, root.cl.env_id)?
    };
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, val);
    st.last_vis = true;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::UnboxF64Guard`].
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`F64RegIdx`].
/// * `src` - Boxed source [`RegIdx`].
/// * `deopt_pc` - Fallback PC when `src` is not an unattributed scalar number.
pub(super) fn step_unbox_f64_guard(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: F64RegIdx,
    src: RegIdx,
    deopt_pc: u32,
) {
    let boxed = take_reg_at(&mut stack.virt_regs, st.reg_base, src);
    let unboxed = literal_scalar_f64(&boxed)
        .map(|d| f64::from_bits(d.to_bits()))
        .or_else(|| literal_finite_i32(&boxed).map(f64::from));
    if let Some(val) = unboxed {
        set_slice_at(
            &mut stack.f64_regs,
            st.f64_base.saturating_add(dst.index()),
            val,
        );
    } else {
        spill_small_vecs_to_local_slots(plan, stack, st.slot_base, st.sv_base);
        st.pc = usize::try_from(deopt_pc).unwrap_or(0);
    }
}

/// Steps [`super::opcodes::FastRegOp::ConstructSmallF64Vec`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `slot` - Backing [`LocalSlotIdx`] (cleared to `None`).
/// * `sv` - Target [`SmallVecSlotIdx`].
/// * `elems` - Lane [`F64RegIdx`] registers.
/// * `dst` - Optional boxed output [`RegIdx`].
pub(super) fn step_construct_small_f64_vec(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    slot: LocalSlotIdx,
    sv: SmallVecSlotIdx,
    elems: &[F64RegIdx],
    dst: Option<RegIdx>,
) {
    let boxed_out = stack
        .small_vecs
        .get_mut(st.sv_base.saturating_add(sv.index()))
        .and_then(|sv_slot| {
            for (lane, freg) in sv_slot.lanes.iter_mut().zip(elems.iter()) {
                *lane = stack
                    .f64_regs
                    .get(st.f64_base.saturating_add(freg.index()))
                    .copied()
                    .unwrap_or(0.0);
            }
            sv_slot.len = u8::try_from(elems.len()).unwrap_or(0);
            dst.and_then(|d| sv_slot.to_rval().map(|v| (d, v)))
        });
    if let Some((d, v)) = boxed_out {
        set_reg_at(&mut stack.virt_regs, st.reg_base, d, v);
    }
    set_slice_at(
        &mut stack.local_slots,
        st.slot_base.saturating_add(slot.index()),
        None,
    );
    st.last_vis = false;
}

/// Steps [`super::opcodes::FastRegOp::VecGetF64ByI32`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, base_slot, sv, idx)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates spilled subsetting errors.
pub(super) fn step_vec_get_f64_by_i32(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &ActivePlanState,
    operands: (F64RegIdx, LocalSlotIdx, SmallVecSlotIdx, I32RegIdx),
) -> FlowResult<()> {
    let (dst, base_slot, sv, idx) = operands;
    let idx_1 = stack
        .i32_regs
        .get(st.i32_base.saturating_add(idx.index()))
        .copied()
        .unwrap_or(i32::MIN);
    let fast_inline = stack
        .small_vecs
        .get(st.sv_base.saturating_add(sv.index()))
        .and_then(|sv_s| read_inline_small_vec_f64(sv_s, idx_1));
    let val = if let Some(v) = fast_inline {
        v
    } else {
        let sctx = SpilledVecCtx {
            plan: root.plan,
            slot_base: st.slot_base,
            slot_len: root.plan.slot_names.len(),
            sv_base: st.sv_base,
            env_id: root.cl.env_id,
        };
        read_spilled_vec_f64(vm, stack, sctx, base_slot, idx_1)?
    };
    set_slice_at(
        &mut stack.f64_regs,
        st.f64_base.saturating_add(dst.index()),
        val,
    );
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::VecSetF64ByI32InPlace`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(slot, sv, idx, val)` target vector slot, index, and value registers.
/// * `dst` - Optional boxed output [`RegIdx`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates spilled subassignment errors.
pub(super) fn step_vec_set_f64_by_i32(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (LocalSlotIdx, SmallVecSlotIdx, I32RegIdx, F64RegIdx),
    dst: Option<RegIdx>,
) -> FlowResult<()> {
    let (slot, sv, idx, val) = operands;
    let idx_1 = stack
        .i32_regs
        .get(st.i32_base.saturating_add(idx.index()))
        .copied()
        .unwrap_or(i32::MIN);
    let fv = stack
        .f64_regs
        .get(st.f64_base.saturating_add(val.index()))
        .copied()
        .unwrap_or(0.0);
    if let Some(d) = dst {
        set_reg_at(
            &mut stack.virt_regs,
            st.reg_base,
            d,
            RVal::scalar_dbl(RDouble::from_raw_bits(fv.to_bits())),
        );
    }
    let inline_ok = stack
        .small_vecs
        .get_mut(st.sv_base.saturating_add(sv.index()))
        .is_some_and(|sv_s| write_inline_small_vec_f64(sv_s, idx_1, fv));
    if !inline_ok {
        let sctx = SpilledVecCtx {
            plan: root.plan,
            slot_base: st.slot_base,
            slot_len: root.plan.slot_names.len(),
            sv_base: st.sv_base,
            env_id: root.cl.env_id,
        };
        write_spilled_vec_f64(vm, stack, sctx, slot, idx_1, fv)?;
    }
    st.last_vis = false;
    Ok(())
}

/// Reads 1-based element `idx_1` from a spilled `local_slots[base_slot]` vector or `[` fallback.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `stack` - Active [`FastExecStack`].
/// * `ctx` - [`SpilledVecCtx`] frame offsets.
/// * `base_slot` - Source vector [`LocalSlotIdx`].
/// * `idx_1` - 1-based R integer index.
///
/// # Returns
/// Extracted `f64` value (`NA_real_` on out-of-bounds or `NA`).
///
/// # Errors
/// Propagates subsetting or condition handler errors.
#[cold]
#[inline(never)]
fn read_spilled_vec_f64(
    vm: &mut Vm,
    stack: &FastExecStack,
    ctx: SpilledVecCtx<'_>,
    base_slot: LocalSlotIdx,
    idx_1: i32,
) -> Result<f64, EvalFlow> {
    let slot_opt = stack
        .local_slots
        .get(ctx.slot_base.saturating_add(base_slot.index()))
        .and_then(Option::as_ref);
    if let Some(fast_v) = read_vec_f64_by_i32(slot_opt, idx_1) {
        return Ok(fast_v);
    }
    let slots = frame_slots(&stack.local_slots, ctx.slot_base, ctx.slot_len);
    let bval = read_local_or_enclosing(vm, slots, base_slot, ctx.plan, ctx.env_id)?;
    let ri = RInteger::from_finite_i32(idx_1).unwrap_or(RInteger::NA);
    let mut warns = Vec::new();
    let sub = finish_op_with_warns(
        vm,
        eval_subset_single(&bval, &[RVal::scalar_int(ri)], true, &mut warns),
        warns,
        ctx.env_id,
    )?;
    Ok(literal_scalar_f64(&sub).map_or_else(
        || f64::from_bits(RDouble::NA.to_bits()),
        |d| f64::from_bits(d.to_bits()),
    ))
}

/// Spills inline small vectors and writes `fv` into `local_slots[slot]` at `idx_1`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `ctx` - [`SpilledVecCtx`] frame offsets.
/// * `slot` - Target [`LocalSlotIdx`].
/// * `idx_1` - 1-based R integer index.
/// * `fv` - Replacement `f64` value.
///
/// # Returns
/// `Ok(())` when complete.
///
/// # Errors
/// Propagates subassignment or warning handler errors.
#[cold]
#[inline(never)]
fn write_spilled_vec_f64(
    vm: &mut Vm,
    stack: &mut FastExecStack,
    ctx: SpilledVecCtx<'_>,
    slot: LocalSlotIdx,
    idx_1: i32,
    fv: f64,
) -> Result<(), EvalFlow> {
    spill_small_vecs_to_local_slots(ctx.plan, stack, ctx.slot_base, ctx.sv_base);
    let handled = stack
        .local_slots
        .get_mut(ctx.slot_base.saturating_add(slot.index()))
        .is_some_and(|slot_ref| {
            write_vec_f64_by_i32_in_place(slot_ref, idx_1, fv, &mut vm.cow_copies)
        });
    if !handled {
        let slots_mut = frame_slots_mut(&mut stack.local_slots, ctx.slot_base, ctx.slot_len);
        let mut target = take_local_or_enclosing(vm, slots_mut, slot, ctx.plan, ctx.env_id)?;
        let ri = RInteger::from_finite_i32(idx_1).unwrap_or(RInteger::NA);
        let rval = RVal::scalar_dbl(RDouble::from_raw_bits(fv.to_bits()));
        let mut warns = Vec::new();
        let raw_res = apply_subassign_single(
            &mut target,
            &[RVal::scalar_int(ri)],
            &rval,
            &mut vm.cow_copies,
            &mut warns,
        );
        set_slice_at(
            &mut stack.local_slots,
            ctx.slot_base.saturating_add(slot.index()),
            Some(target),
        );
        let _ = finish_op_with_warns(vm, raw_res.map(|()| RVal::Null), warns, ctx.env_id)?;
    }
    Ok(())
}
