// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Typed boxed arithmetic, subsetting, branch, `ForRange*`, and call opcode steppers.

use super::FastExecStack;
use super::indices::{LocalSlotIdx, PicSlotIdx, RegIdx};
use super::interp_exec::{
    ActivePlanState, DynamicCallSpec, ForIterState, RootExecCtx, finish_op_with_warns,
    frame_slots_mut, set_reg_at, take_local_or_enclosing, take_reg_at, write_compact_elem_to_slot,
};
use super::interp_kernels::{
    exec_count_le_f64, exec_fast_dynamic_call, exec_fast_elemental, exec_mandelbrot_loop_op,
};
use super::opcodes::{
    ElementalKernelOp, FastArithKind, FastCmpKind, FastUnaryKind, MandelbrotLoopPayload,
    NativeCallPayload,
};
use super::pic_s3::{
    eval_fast_cmp_cond, eval_fast_dollar, exec_fast_call_generic, is_self_binding_unchanged,
};
use crate::fast_scalar::set_slice_at;
use rook_core::RLogical;
use rook_eval_core::arith::{
    eval_binary_arith_owned, eval_relational, eval_unary_op, eval_vec_logic,
};
use rook_eval_core::coerce::{to_lgl_vec, to_list_elems};
use rook_eval_core::subset::{
    apply_subassign_double, apply_subassign_single, eval_subset_double, eval_subset_single,
    vec_gather_contiguous_int_fast, vec_get_scalar_fast, vec_set_scalar_fast,
};
use rook_eval_core::value::{FlowResult, RVal, rt_err};
use rook_eval_core::vm::Vm;

/// Steps [`super::opcodes::FastRegOp::Unary`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, kind, src)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unary arithmetic or S3/S4 `Ops` errors.
pub(super) fn step_unary(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, FastUnaryKind, RegIdx),
) -> FlowResult<()> {
    let (dst, kind, src) = operands;
    let arg = take_reg_at(&mut stack.virt_regs, st.reg_base, src);
    let op_s = kind.as_op_str();
    if let Some(out) = vm
        .domain_ports
        .pkg
        .try_oop_unary_op(vm, op_s, &arg, root.cl.env_id)?
    {
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
        st.last_vis = out.visible;
    } else {
        let mut warns = Vec::new();
        let res = finish_op_with_warns(
            vm,
            eval_unary_op(op_s, &arg, &mut warns),
            warns,
            root.cl.env_id,
        )?;
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, res);
        st.last_vis = true;
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::BinArith`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, kind, lhs, rhs)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates binary arithmetic, S3 `Ops`, or warning handler errors.
pub(super) fn step_bin_arith(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, FastArithKind, RegIdx, RegIdx),
) -> FlowResult<()> {
    let (dst, kind, lhs, rhs) = operands;
    let left_val = take_reg_at(&mut stack.virt_regs, st.reg_base, lhs);
    let right_val = take_reg_at(&mut stack.virt_regs, st.reg_base, rhs);
    let op_s = kind.as_op_str();
    if (left_val.is_object() || right_val.is_object())
        && let Some(out) = vm.try_s3_binary_ops(op_s, &left_val, &right_val, root.cl.env_id)?
    {
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
        st.last_vis = out.visible;
    } else {
        let mut warns = Vec::new();
        let raw_res = eval_binary_arith_owned(op_s, left_val, right_val, &mut warns);
        let res = finish_op_with_warns(vm, raw_res, warns, root.cl.env_id)?;
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, res);
        st.last_vis = true;
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::Elemental`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `target` - `(dst, kernel)` output register and elemental kernel kind.
/// * `abc` - `(a, b, c)` source registers.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates elemental kernel, S3 `Ops`, or warning handler errors.
pub(super) fn step_elemental(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    target: (RegIdx, ElementalKernelOp),
    abc: (RegIdx, RegIdx, RegIdx),
) -> FlowResult<()> {
    let va = take_reg_at(&mut stack.virt_regs, st.reg_base, abc.0);
    let vb = take_reg_at(&mut stack.virt_regs, st.reg_base, abc.1);
    let vc = take_reg_at(&mut stack.virt_regs, st.reg_base, abc.2);
    let out = exec_fast_elemental(
        vm,
        target.1,
        (va, vb, vc),
        root.cl,
        root.plan,
        &mut st.self_valid,
    )?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, target.0, out.value);
    st.last_vis = out.visible;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::Cmp`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, kind, lhs, rhs)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates relational, S3 `Ops`, or warning handler errors.
pub(super) fn step_cmp(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, FastCmpKind, RegIdx, RegIdx),
) -> FlowResult<()> {
    let (dst, kind, lhs, rhs) = operands;
    let left_val = take_reg_at(&mut stack.virt_regs, st.reg_base, lhs);
    let right_val = take_reg_at(&mut stack.virt_regs, st.reg_base, rhs);
    let op_s = kind.as_op_str();
    if (left_val.is_object() || right_val.is_object())
        && let Some(out) = vm.try_s3_binary_ops(op_s, &left_val, &right_val, root.cl.env_id)?
    {
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
        st.last_vis = out.visible;
    } else {
        let mut warns = Vec::new();
        let raw_res = eval_relational(op_s, &left_val, &right_val, &mut warns);
        let res = finish_op_with_warns(vm, raw_res, warns, root.cl.env_id)?;
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, res);
        st.last_vis = true;
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::VecLogic`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, is_or, lhs, rhs)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates vector logical, S3 `Ops`, or warning handler errors.
pub(super) fn step_vec_logic(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, bool, RegIdx, RegIdx),
) -> FlowResult<()> {
    let (dst, is_or, lhs, rhs) = operands;
    let left_val = take_reg_at(&mut stack.virt_regs, st.reg_base, lhs);
    let right_val = take_reg_at(&mut stack.virt_regs, st.reg_base, rhs);
    let op_s = if is_or { "|" } else { "&" };
    if (left_val.is_object() || right_val.is_object())
        && let Some(out) = vm.try_s3_binary_ops(op_s, &left_val, &right_val, root.cl.env_id)?
    {
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
        st.last_vis = out.visible;
    } else {
        let mut warns = Vec::new();
        let raw_res = eval_vec_logic(op_s, &left_val, &right_val, &mut warns);
        let res = finish_op_with_warns(vm, raw_res, warns, root.cl.env_id)?;
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, res);
        st.last_vis = true;
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::Colon`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, start, end)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates `NA/NaN` or non-numeric colon endpoint errors.
pub(super) fn step_colon(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, RegIdx, RegIdx),
) -> FlowResult<()> {
    let (dst, start, end) = operands;
    let start_val = take_reg_at(&mut stack.virt_regs, st.reg_base, start);
    let end_val = take_reg_at(&mut stack.virt_regs, st.reg_base, end);
    let out = vm.eval_colon_op(&[(None, start_val), (None, end_val)], root.cl.env_id)?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = true;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::Subset1D`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, is_double_bracket, base, index)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates subsetting or S3/S4 `[` / `[[` method errors.
pub(super) fn step_subset_1d(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, bool, RegIdx, RegIdx),
) -> FlowResult<()> {
    let (dst, is_double_bracket, base, index) = operands;
    let base_val = take_reg_at(&mut stack.virt_regs, st.reg_base, base);
    let index_val = take_reg_at(&mut stack.virt_regs, st.reg_base, index);
    let op_s = if is_double_bracket { "[[" } else { "[" };
    if !is_double_bracket
        && let Some(fast_v) = vec_get_scalar_fast(&base_val, &index_val)
            .or_else(|| vec_gather_contiguous_int_fast(&base_val, &index_val))
    {
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, fast_v);
        st.last_vis = true;
    } else if base_val.is_object() {
        let out = vm.call_builtin(
            op_s,
            vec![(None, base_val), (None, index_val)],
            root.cl.env_id,
        )?;
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
        st.last_vis = out.visible;
    } else {
        let mut warns = Vec::new();
        let raw_res = if is_double_bracket {
            eval_subset_double(&base_val, &[index_val], true, &mut warns)
        } else {
            eval_subset_single(&base_val, &[index_val], true, &mut warns)
        };
        let res = finish_op_with_warns(vm, raw_res, warns, root.cl.env_id)?;
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, res);
        st.last_vis = true;
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::SubassignLocal1D`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `target_spec` - `(slot, is_double_bracket)` target container slot and bracket mode.
/// * `operands` - `(index, value, dst)` subscript, RHS, and optional output register.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates subassignment or S3/S4 `[<-` / `[[<-` method errors.
pub(super) fn step_subassign_local_1d(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    target_spec: (LocalSlotIdx, bool),
    operands: (RegIdx, RegIdx, Option<RegIdx>),
) -> FlowResult<()> {
    let (slot, is_double_bracket) = target_spec;
    let (index, value, dst) = operands;
    let index_val = take_reg_at(&mut stack.virt_regs, st.reg_base, index);
    let rhs_val = take_reg_at(&mut stack.virt_regs, st.reg_base, value);
    let slots_mut = frame_slots_mut(
        &mut stack.local_slots,
        st.slot_base,
        root.plan.slot_names.len(),
    );
    let mut target = take_local_or_enclosing(vm, slots_mut, slot, root.plan, root.cl.env_id)?;
    if let Some(d) = dst {
        set_reg_at(&mut stack.virt_regs, st.reg_base, d, rhs_val.clone());
    }
    let setter = if is_double_bracket { "[[<-" } else { "[<-" };
    if !is_double_bracket
        && vec_set_scalar_fast(&mut target, &index_val, &rhs_val, &mut vm.cow_copies)
    {
        set_slice_at(
            &mut stack.local_slots,
            st.slot_base.saturating_add(slot.index()),
            Some(target),
        );
    } else if target.is_object() {
        let updated = vm
            .call_builtin(
                setter,
                vec![
                    (None, target),
                    (None, index_val),
                    (Some("value".to_owned()), rhs_val),
                ],
                root.cl.env_id,
            )?
            .value;
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_slice_at(
            &mut stack.local_slots,
            st.slot_base.saturating_add(slot.index()),
            Some(updated),
        );
    } else {
        let mut warns = Vec::new();
        let raw_res = if is_double_bracket {
            apply_subassign_double(
                &mut target,
                &index_val,
                &rhs_val,
                &mut vm.cow_copies,
                &mut warns,
            )
        } else {
            apply_subassign_single(
                &mut target,
                &[index_val],
                &rhs_val,
                &mut vm.cow_copies,
                &mut warns,
            )
        };
        set_slice_at(
            &mut stack.local_slots,
            st.slot_base.saturating_add(slot.index()),
            Some(target),
        );
        let _ = finish_op_with_warns(vm, raw_res.map(|()| RVal::Null), warns, root.cl.env_id)?;
    }
    st.last_vis = false;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::Dollar`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, base, field_sym_idx)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates `$` extraction or S3/S4/RefClass `$` method errors.
pub(super) fn step_dollar(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, RegIdx, u16),
) -> FlowResult<()> {
    let (dst, base, field_sym_idx) = operands;
    let base_val = take_reg_at(&mut stack.virt_regs, st.reg_base, base);
    let fname = root
        .plan
        .symbols
        .get(usize::from(field_sym_idx))
        .map_or("", String::as_str);
    let out = eval_fast_dollar(vm, base_val, fname, root.cl.env_id)?;
    st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = out.visible;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::JumpIfFalse`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `cond` - Condition [`RegIdx`].
/// * `target_pc` - Target instruction offset when `FALSE`.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates non-scalar, `NA`, or non-logical condition errors.
pub(super) fn step_jump_if_false(
    vm: &Vm,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    cond: RegIdx,
    target_pc: u32,
) -> FlowResult<()> {
    let cond_val = take_reg_at(&mut stack.virt_regs, st.reg_base, cond);
    if !vm.eval_scalar_cond(&cond_val)? {
        st.pc = usize::try_from(target_pc).unwrap_or(0);
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::JumpIfNotCmp`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(kind, lhs, rhs, target_pc)` comparison operands and branch target.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates relational, S3 `Ops`, or `NA` condition errors.
pub(super) fn step_jump_if_not_cmp(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (FastCmpKind, RegIdx, RegIdx, u32),
) -> FlowResult<()> {
    let (kind, lhs, rhs, target_pc) = operands;
    let left_val = take_reg_at(&mut stack.virt_regs, st.reg_base, lhs);
    let right_val = take_reg_at(&mut stack.virt_regs, st.reg_base, rhs);
    let was_obj = left_val.is_object() || right_val.is_object();
    let cond_ok = eval_fast_cmp_cond(vm, kind, &left_val, &right_val, root.cl.env_id)?;
    if was_obj {
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
    }
    if !cond_ok {
        st.pc = usize::try_from(target_pc).unwrap_or(0);
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::ShortCircuitJump`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(lhs, is_or, dst, done_pc)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates scalar `logical(1)` coercion errors.
pub(super) fn step_short_circuit_jump(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, bool, RegIdx, u32),
) -> FlowResult<()> {
    let (lhs, is_or, dst, done_pc) = operands;
    let lref = stack
        .virt_regs
        .get(st.reg_base.saturating_add(lhs.index()))
        .unwrap_or(&RVal::Null);
    let lvec = to_lgl_vec(lref)?;
    if lvec.len() != 1 {
        return Err(rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into());
    }
    let a = lvec.first().copied().unwrap_or(RLogical::Na);
    if (!is_or && a == RLogical::False) || (is_or && a == RLogical::True) {
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, RVal::scalar_lgl(a));
        st.last_vis = true;
        st.pc = usize::try_from(done_pc).unwrap_or(0);
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::ShortCircuitCombine`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(lhs, rhs, is_or, dst)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates scalar `logical(1)` coercion errors on `rhs`.
pub(super) fn step_short_circuit_combine(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, RegIdx, bool, RegIdx),
) -> FlowResult<()> {
    let (lhs, rhs, is_or, dst) = operands;
    let left_val = take_reg_at(&mut stack.virt_regs, st.reg_base, lhs);
    let right_val = take_reg_at(&mut stack.virt_regs, st.reg_base, rhs);
    let a = to_lgl_vec(&left_val)
        .ok()
        .and_then(|v| v.first().copied())
        .unwrap_or(RLogical::Na);
    let rvec = to_lgl_vec(&right_val)?;
    if rvec.len() != 1 {
        return Err(rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into());
    }
    let b = rvec.first().copied().unwrap_or(RLogical::Na);
    let res = if is_or {
        a.kleene_or(b)
    } else {
        a.kleene_and(b)
    };
    set_reg_at(
        &mut stack.virt_regs,
        st.reg_base,
        dst,
        RVal::scalar_lgl(res),
    );
    st.last_vis = true;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::ForRangeInit`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `seq_src` - Sequence [`RegIdx`].
/// * `var_slot` - Induction variable [`LocalSlotIdx`].
/// * `exit_pc` - Exit offset on empty sequence.
pub(super) fn step_for_range_init(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    seq_src: RegIdx,
    var_slot: LocalSlotIdx,
    exit_pc: u32,
) {
    let seq_val = take_reg_at(&mut stack.virt_regs, st.reg_base, seq_src);
    if seq_val.r_len_u64() == 0 {
        set_slice_at(
            &mut stack.local_slots,
            st.slot_base.saturating_add(var_slot.index()),
            Some(RVal::Null),
        );
        st.pc = usize::try_from(exit_pc).unwrap_or(0);
    } else if let RVal::CompactSeq(seq, mode, _) = seq_val {
        st.for_stack
            .push(ForIterState::Compact { seq, idx: 0, mode });
    } else {
        let elems = to_list_elems(&seq_val).unwrap_or_default();
        st.for_stack
            .push(ForIterState::Materialized { elems, idx: 0 });
    }
}

/// Advances the top boxed `ForIterState` for [`super::opcodes::FastRegOp::ForRangeStep`].
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `var_slot` - Induction variable [`LocalSlotIdx`].
/// * `write_var` - Whether `var_slot` is written on each iteration.
/// * `targets` - `(body_pc, exit_pc)` loop body and exit offsets.
pub(super) fn step_for_range_iter(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    var_slot: LocalSlotIdx,
    write_var: bool,
    targets: (u32, u32),
) {
    let (body_pc, exit_pc) = targets;
    let slot_idx = st.slot_base.saturating_add(var_slot.index());
    let stepped = match st.for_stack.last_mut() {
        Some(ForIterState::Compact { seq, idx, mode }) => {
            if *idx < seq.len {
                if write_var {
                    let raw_v = seq.get_zero_based(*idx).unwrap_or(0);
                    *idx = idx.saturating_add(1);
                    write_compact_elem_to_slot(stack.local_slots.get_mut(slot_idx), raw_v, *mode);
                } else {
                    *idx = idx.saturating_add(1);
                }
                true
            } else {
                if !write_var {
                    let last_v = seq.get_zero_based(seq.len.saturating_sub(1)).unwrap_or(0);
                    write_compact_elem_to_slot(stack.local_slots.get_mut(slot_idx), last_v, *mode);
                }
                false
            }
        }
        Some(ForIterState::Materialized { elems, idx }) => {
            if *idx < elems.len() {
                let elem = elems
                    .get_mut(*idx)
                    .map_or(RVal::Null, |e| core::mem::replace(e, RVal::Null));
                *idx = idx.saturating_add(1);
                set_slice_at(&mut stack.local_slots, slot_idx, Some(elem));
                true
            } else {
                false
            }
        }
        Some(ForIterState::UnboxedInt { .. }) | None => false,
    };
    if stepped {
        st.pc = usize::try_from(body_pc).unwrap_or(0);
    } else {
        let _ = st.for_stack.pop();
        st.pc = usize::try_from(exit_pc).unwrap_or(0);
    }
}

/// Steps [`super::opcodes::FastRegOp::ForRangePop`].
///
/// # Arguments
/// * `stack` - Shared [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `target_depth` - Retained outer loop depth.
#[inline]
pub(super) fn step_for_range_pop(
    stack: &FastExecStack,
    st: &mut ActivePlanState,
    target_depth: u16,
) {
    let frame_for_base = stack.self_frames.last().map_or(0, |f| f.prev_for_depth);
    st.for_stack
        .truncate(frame_for_base.saturating_add(usize::from(target_depth)));
}

/// Steps [`super::opcodes::FastRegOp::CallBuiltin`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `target` - `(dst, sym_idx)` destination register and builtin symbol index.
/// * `args` - Tagged argument registers.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates builtin evaluation errors.
pub(super) fn step_call_builtin(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    target: (RegIdx, u16),
    args: &[(Option<String>, RegIdx)],
) -> FlowResult<()> {
    let (dst, sym_idx) = target;
    let bname = root
        .plan
        .symbols
        .get(usize::from(sym_idx))
        .cloned()
        .unwrap_or_default();
    let mut eval_args = Vec::with_capacity(args.len());
    for (tag, reg) in args {
        eval_args.push((
            tag.clone(),
            take_reg_at(&mut stack.virt_regs, st.reg_base, *reg),
        ));
    }
    let out = vm.call_builtin(&bname, eval_args, root.cl.env_id)?;
    st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = out.visible;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::CallDynamic`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `target` - `(dst, local_callee, sym_idx)` call target metadata.
/// * `raw_args` - Raw unevaluated `(tag, expr)` actuals.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates dynamic callee evaluation errors.
pub(super) fn step_call_dynamic(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    target: (RegIdx, Option<LocalSlotIdx>, u16),
    raw_args: &[(Option<String>, RVal)],
) -> FlowResult<()> {
    let (dst, local_callee, sym_idx) = target;
    let spec = DynamicCallSpec {
        local_callee,
        sym_idx,
        raw_args,
    };
    let out = exec_fast_dynamic_call(vm, root.activation(st.bases()), stack, spec)?;
    st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = out.visible;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::CallGeneric`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `target` - `(dst, pic, sym_idx)` destination, PIC index, and generic symbol index.
/// * `raw_args` - Raw unevaluated `(tag, expr)` actuals.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates S3/S4 generic or method evaluation errors.
pub(super) fn step_call_generic(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    target: (RegIdx, PicSlotIdx, u16),
    raw_args: &[(Option<String>, RVal)],
) -> FlowResult<()> {
    let (dst, pic, sym_idx) = target;
    let out = exec_fast_call_generic(
        vm,
        root.activation(st.bases()),
        stack,
        pic,
        sym_idx,
        raw_args,
    )?;
    st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = out.visible;
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::CallNativeKernel`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `payload` - [`NativeCallPayload`] kernel id, argument registers, and fallback actuals.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates dynamic fallback evaluation errors when native shape guards miss.
pub(super) fn step_call_native_kernel(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    payload: &NativeCallPayload,
) -> FlowResult<()> {
    let mut eval_args = Vec::with_capacity(payload.arg_regs.len());
    for &areg in &payload.arg_regs {
        eval_args.push(take_reg_at(&mut stack.virt_regs, st.reg_base, areg));
    }
    if let Some(native_val) = vm.try_invoke_native_kernel(payload.kernel_id, &eval_args) {
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, native_val);
        st.last_vis = true;
    } else {
        let spec = DynamicCallSpec {
            local_callee: None,
            sym_idx: payload.sym_idx,
            raw_args: &payload.raw_args,
        };
        let out = exec_fast_dynamic_call(vm, root.activation(st.bases()), stack, spec)?;
        st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
        set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
        st.last_vis = out.visible;
    }
    Ok(())
}

/// Steps [`super::opcodes::FastRegOp::MandelbrotRecurrenceLoop`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `payload` - [`MandelbrotLoopPayload`] slot indices and fallback target.
pub(super) fn step_mandelbrot_loop(
    vm: &mut Vm,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    payload: &MandelbrotLoopPayload,
) {
    let max_val = take_reg_at(&mut stack.virt_regs, st.reg_base, payload.max_iter_reg);
    if !exec_mandelbrot_loop_op(vm, &mut stack.local_slots, st.slot_base, payload, &max_val) {
        st.pc = usize::try_from(payload.fallback_pc).unwrap_or(0);
    }
}

/// Steps [`super::opcodes::FastRegOp::CountLeF64`].
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(dst, vec_reg, lim_reg, masked_non_nan)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates R fallback comparison/reduction errors.
pub(super) fn step_count_le_f64(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (RegIdx, RegIdx, RegIdx, bool),
) -> FlowResult<()> {
    let (dst, vec_reg, lim_reg, masked_non_nan) = operands;
    let v_val = take_reg_at(&mut stack.virt_regs, st.reg_base, vec_reg);
    let l_val = take_reg_at(&mut stack.virt_regs, st.reg_base, lim_reg);
    let out = exec_count_le_f64(
        vm,
        (v_val, l_val, masked_non_nan),
        root.cl,
        root.plan,
        &mut st.self_valid,
    )?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, out.value);
    st.last_vis = out.visible;
    Ok(())
}
