// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Elemental SIMD vector kernels, Mandelbrot/CountLe loops, and shadow parent-frame materializer.

use super::eligibility::{is_disqualifying_head, match_strict_args};
use super::interp_exec::{
    DynamicCallSpec, FastCallActivation, FrameBases, exec_fast_plan, finish_op_with_warns,
    frame_slots,
};
use super::opcodes::{ElementalKernelOp, MandelbrotLoopPayload};
use super::pic_s3::{
    is_self_binding_unchanged, resolve_or_recompile_fast_plan, try_eval_pure_fast_args,
};
use super::{CompiledClosurePlan, FastExecStack};
use crate::fast_scalar::{
    MAX_SMALL_F64_VEC_LEN, SmallF64Slot, UnboxedSlotSync, literal_finite_i32, literal_scalar_f64,
    set_slice_at,
};
use rook_core::{RDouble, RInteger};
use rook_eval_core::arith::{
    TernaryF64Op, eval_count_le_f64_fast, eval_mandelbrot_recurrence_in_place, eval_sum_sq2_owned,
    eval_ternary_f64_owned,
};
use rook_eval_core::ports::FastPlanExecReq;
use rook_eval_core::value::{AtomicStorage, ClosureVal, EvalOutput, FlowResult, RVal};
use rook_eval_core::vm::{CallFrame, S3ActiveContext, VarSlot, Vm};
use std::rc::Rc;

/// Executes `FastRegOp::Elemental` across all 5 fused vector kernels with S3 `Ops` fallback.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `kernel` - Fused [`ElementalKernelOp`].
/// * `operands` - `(va, vb, vc)` operand values (`vc` unused for `SumSq2`).
/// * `cl` - Active [`ClosureVal`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `self_valid` - Mutable self-binding validity cache.
///
/// # Returns
/// Resulting [`FlowResult`].
///
/// # Errors
/// Propagates arithmetic, S3 method, or warning handler errors.
pub(super) fn exec_fast_elemental(
    vm: &mut Vm,
    kernel: ElementalKernelOp,
    operands: (RVal, RVal, RVal),
    cl: &Rc<ClosureVal>,
    plan: &CompiledClosurePlan,
    self_valid: &mut bool,
) -> FlowResult {
    let (va, vb, vc) = operands;
    let top = match kernel {
        ElementalKernelOp::SumSq2 => {
            if va.is_object() || vb.is_object() {
                let a2 = vm
                    .call_builtin("*", vec![(None, va.clone()), (None, va)], cl.env_id)?
                    .value;
                let b2 = vm
                    .call_builtin("*", vec![(None, vb.clone()), (None, vb)], cl.env_id)?
                    .value;
                let out = vm.call_builtin("+", vec![(None, a2), (None, b2)], cl.env_id)?;
                *self_valid = is_self_binding_unchanged(vm, cl, plan);
                return Ok(out);
            }
            let mut warns = Vec::new();
            let raw_res = eval_sum_sq2_owned(va, vb, &mut warns);
            let res = finish_op_with_warns(vm, raw_res, warns, cl.env_id)?;
            return Ok(EvalOutput::vis(res));
        }
        ElementalKernelOp::Fma => TernaryF64Op::Fma,
        ElementalKernelOp::Fms => TernaryF64Op::Fms,
        ElementalKernelOp::SubAdd => TernaryF64Op::SubAdd,
        ElementalKernelOp::ScaledMulAdd { scale_bits } => TernaryF64Op::ScaledMulAdd(scale_bits),
    };
    if va.is_object() || vb.is_object() || vc.is_object() {
        let out = eval_ternary_object_fallback(vm, top, (va, vb, vc), cl.env_id)?;
        *self_valid = is_self_binding_unchanged(vm, cl, plan);
        return Ok(out);
    }
    let mut warns = Vec::new();
    let raw_res = eval_ternary_f64_owned(top, va, vb, vc, &mut warns);
    let res = finish_op_with_warns(vm, raw_res, warns, cl.env_id)?;
    Ok(EvalOutput::vis(res))
}

/// Evaluates a ternary elemental kernel via sequential R builtin arithmetic when any operand is an object.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `top` - [`TernaryF64Op`] kernel kind.
/// * `operands` - `(va, vb, vc)` operands.
/// * `env_id` - Enclosing environment id.
///
/// # Returns
/// Resulting [`FlowResult`].
///
/// # Errors
/// Propagates S3/S4 `Ops` method errors.
fn eval_ternary_object_fallback(
    vm: &mut Vm,
    top: TernaryF64Op,
    operands: (RVal, RVal, RVal),
    env_id: u32,
) -> FlowResult {
    let (va, vb, vc) = operands;
    match top {
        TernaryF64Op::Fma => {
            let prod = vm
                .call_builtin("*", vec![(None, va), (None, vb)], env_id)?
                .value;
            vm.call_builtin("+", vec![(None, prod), (None, vc)], env_id)
        }
        TernaryF64Op::Fms => {
            let prod = vm
                .call_builtin("*", vec![(None, va), (None, vb)], env_id)?
                .value;
            vm.call_builtin("-", vec![(None, prod), (None, vc)], env_id)
        }
        TernaryF64Op::SubAdd => {
            let diff = vm
                .call_builtin("-", vec![(None, va), (None, vb)], env_id)?
                .value;
            vm.call_builtin("+", vec![(None, diff), (None, vc)], env_id)
        }
        TernaryF64Op::ScaledMulAdd(bits) => {
            let sc = RVal::scalar_dbl(RDouble::from_raw_bits(bits));
            let sa = vm
                .call_builtin("*", vec![(None, sc), (None, va)], env_id)?
                .value;
            let prod = vm
                .call_builtin("*", vec![(None, sa), (None, vb)], env_id)?
                .value;
            vm.call_builtin("+", vec![(None, prod), (None, vc)], env_id)
        }
    }
}

/// Executes `FastRegOp::MandelbrotRecurrenceLoop` in place when `max_val >= 1` and vectors conform.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `local_slots` - Frame local slot slab.
/// * `slot_base` - Current frame offset in `local_slots`.
/// * `payload` - [`MandelbrotLoopPayload`] slot indices and scale bits.
/// * `max_val` - Evaluated `max_iter` bound [`RVal`].
///
/// # Returns
/// `true` when executed in place, `false` to branch to `payload.fallback_pc`.
pub(super) fn exec_mandelbrot_loop_op(
    vm: &mut Vm,
    local_slots: &mut [Option<RVal>],
    slot_base: usize,
    payload: &MandelbrotLoopPayload,
    max_val: &RVal,
) -> bool {
    let Some(max_i) = literal_finite_i32(max_val) else {
        return false;
    };
    let Ok(trips) = usize::try_from(max_i) else {
        return false;
    };
    if trips == 0 {
        return false;
    }
    let const_real = local_slots
        .get(slot_base.saturating_add(payload.cr_slot.index()))
        .cloned()
        .flatten()
        .unwrap_or(RVal::Null);
    let const_imag = local_slots
        .get(slot_base.saturating_add(payload.ci_slot.index()))
        .cloned()
        .flatten()
        .unwrap_or(RVal::Null);
    let mut z_real = local_slots
        .get_mut(slot_base.saturating_add(payload.zr_slot.index()))
        .and_then(Option::take)
        .unwrap_or(RVal::Null);
    let mut z_imag = local_slots
        .get_mut(slot_base.saturating_add(payload.zi_slot.index()))
        .and_then(Option::take)
        .unwrap_or(RVal::Null);
    let ok = eval_mandelbrot_recurrence_in_place(
        trips,
        (&mut z_real, &mut z_imag),
        (&const_real, &const_imag),
        payload.scale_bits,
        &mut vm.cow_copies,
    );
    set_slice_at(
        local_slots,
        slot_base.saturating_add(payload.zr_slot.index()),
        Some(z_real),
    );
    set_slice_at(
        local_slots,
        slot_base.saturating_add(payload.zi_slot.index()),
        Some(z_imag),
    );
    if ok {
        set_slice_at(
            local_slots,
            slot_base.saturating_add(payload.iv_slot.index()),
            Some(RVal::scalar_int(RInteger::from_raw_abi(max_i))),
        );
    }
    ok
}

/// Executes `FastRegOp::CountLeF64` via streaming SIMD reduction or R builtin fallback.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `operands` - `(vec_val, limit_val, masked_non_nan)` operands.
/// * `cl` - Active [`ClosureVal`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `self_valid` - Mutable self-binding validity cache.
///
/// # Returns
/// Resulting [`FlowResult`].
///
/// # Errors
/// Propagates relational, logical, or `sum` errors from R fallback.
pub(super) fn exec_count_le_f64(
    vm: &mut Vm,
    operands: (RVal, RVal, bool),
    cl: &Rc<ClosureVal>,
    plan: &CompiledClosurePlan,
    self_valid: &mut bool,
) -> FlowResult {
    let (v_val, l_val, masked_non_nan) = operands;
    if let Some(fast_res) = eval_count_le_f64_fast(&v_val, &l_val, masked_non_nan) {
        return Ok(EvalOutput::vis(fast_res));
    }
    let call_mask = |vm: &mut Vm, op: &str, args: Vec<(Option<String>, RVal)>| -> RVal {
        vm.call_builtin(op, args, cl.env_id)
            .map_or(RVal::Null, |o| o.value)
    };
    let le_mask = vm
        .call_builtin("<=", vec![(None, v_val.clone()), (None, l_val)], cl.env_id)?
        .value;
    let pred = if masked_non_nan {
        let is_missing = call_mask(vm, "is.na", vec![(None, v_val.clone())]);
        let non_missing = call_mask(vm, "!", vec![(None, is_missing)]);
        let is_nan_mask = call_mask(vm, "is.nan", vec![(None, v_val)]);
        let non_nan_mask = call_mask(vm, "!", vec![(None, is_nan_mask)]);
        let finite_mask = call_mask(vm, "&", vec![(None, non_missing), (None, non_nan_mask)]);
        call_mask(vm, "&", vec![(None, finite_mask), (None, le_mask)])
    } else {
        le_mask
    };
    let res = vm.call_builtin("sum", vec![(None, pred)], cl.env_id);
    *self_valid = is_self_binding_unchanged(vm, cl, plan);
    res
}

/// Spills all active inline [`SmallF64Slot`] entries into `stack.local_slots` and sets `len = 0`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `slot_base` - Frame base in `local_slots`.
/// * `sv_base` - Frame base in `small_vecs`.
pub(super) fn spill_small_vecs_to_local_slots(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    slot_base: usize,
    sv_base: usize,
) {
    for &(slot, sync_kind) in &plan.slot_unboxed_sync {
        if let UnboxedSlotSync::SmallVec(sv) = sync_kind
            && let Some(rval) = stack
                .small_vecs
                .get_mut(sv_base.saturating_add(sv.index()))
                .and_then(|sv_s| {
                    let v = sv_s.to_rval()?;
                    sv_s.len = 0;
                    Some(v)
                })
        {
            set_slice_at(
                &mut stack.local_slots,
                slot_base.saturating_add(slot.index()),
                Some(rval),
            );
        }
    }
}

/// Materializes unboxed `f64` / `i32` / `SmallVec` slots into `stack.local_slots` before a dynamic call.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `bases` - Frame [`FrameBases`].
pub(super) fn sync_unboxed_frame_slots(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    bases: FrameBases,
) {
    for &(slot, sync_kind) in &plan.slot_unboxed_sync {
        let boxed = match sync_kind {
            UnboxedSlotSync::F64(freg) => {
                let v = stack
                    .f64_regs
                    .get(bases.f64_r.saturating_add(freg.index()))
                    .copied()
                    .unwrap_or(0.0);
                Some(RVal::scalar_dbl(RDouble::from_raw_bits(v.to_bits())))
            }
            UnboxedSlotSync::I32(ireg) => {
                let v = stack
                    .i32_regs
                    .get(bases.i32_r.saturating_add(ireg.index()))
                    .copied()
                    .unwrap_or(i32::MIN);
                Some(RVal::scalar_int(
                    RInteger::from_finite_i32(v).unwrap_or(RInteger::NA),
                ))
            }
            UnboxedSlotSync::SmallVec(sv) => stack
                .small_vecs
                .get(bases.sv.saturating_add(sv.index()))
                .and_then(SmallF64Slot::to_rval),
        };
        if let Some(v) = boxed {
            set_slice_at(
                &mut stack.local_slots,
                bases.slot.saturating_add(slot.index()),
                Some(v),
            );
        }
    }
}

/// Copies any `parent.frame()`-mutated local slots back into `f64_regs`, `i32_regs`, or `small_vecs`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `bases` - Frame [`FrameBases`].
fn sync_local_slots_to_unboxed(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    bases: FrameBases,
) {
    for &(slot, sync_kind) in &plan.slot_unboxed_sync {
        let slot_val = stack
            .local_slots
            .get(bases.slot.saturating_add(slot.index()))
            .and_then(Option::as_ref);
        match sync_kind {
            UnboxedSlotSync::F64(freg) => {
                if let Some(rd) = slot_val.and_then(literal_scalar_f64) {
                    set_slice_at(
                        &mut stack.f64_regs,
                        bases.f64_r.saturating_add(freg.index()),
                        f64::from_bits(rd.to_bits()),
                    );
                }
            }
            UnboxedSlotSync::I32(ireg) => {
                if let Some(ri) = slot_val.and_then(literal_finite_i32) {
                    set_slice_at(
                        &mut stack.i32_regs,
                        bases.i32_r.saturating_add(ireg.index()),
                        ri,
                    );
                }
            }
            UnboxedSlotSync::SmallVec(sv) => {
                let next_sv = if let Some(RVal::Atomic(vb)) = slot_val
                    && vb.attrs.is_completely_empty()
                    && let AtomicStorage::Double(ds) = &vb.storage
                    && !ds.is_empty()
                    && ds.len() <= MAX_SMALL_F64_VEC_LEN
                {
                    let mut s = SmallF64Slot {
                        lanes: [0.0; MAX_SMALL_F64_VEC_LEN],
                        len: u8::try_from(ds.len()).unwrap_or(0),
                    };
                    for (dst, src) in s.lanes.iter_mut().zip(ds.iter()) {
                        *dst = f64::from_bits(src.to_bits());
                    }
                    s
                } else {
                    SmallF64Slot::default()
                };
                set_slice_at(
                    &mut stack.small_vecs,
                    bases.sv.saturating_add(sv.index()),
                    next_sv,
                );
            }
        }
    }
}

/// Resolves and invokes a dynamic user/local callable, materializing shadow `CallFrame`s on demand.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Active [`FastExecStack`] owning current and ancestor self-call frames.
/// * `call_spec` - [`DynamicCallSpec`] call metadata.
///
/// # Returns
/// Callee [`FlowResult`].
///
/// # Errors
/// Propagates lookup, argument-matching, or callee evaluation errors.
pub(super) fn exec_fast_dynamic_call(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &mut FastExecStack,
    call_spec: DynamicCallSpec<'_>,
) -> FlowResult {
    let FastCallActivation {
        cl,
        plan,
        bases,
        caller_env,
        ..
    } = act;
    let slot_base = bases.slot;
    sync_all_active_unboxed_frames(plan, stack, bases);
    let slot_len = plan.slot_names.len();
    let DynamicCallSpec {
        local_callee,
        sym_idx,
        raw_args,
    } = call_spec;
    let fname = plan
        .symbols
        .get(usize::from(sym_idx))
        .cloned()
        .unwrap_or_default();

    let local_callable = local_callee
        .and_then(|s| stack.local_slots.get(slot_base.saturating_add(s.index())))
        .and_then(Option::as_ref)
        .filter(|v| matches!(v, RVal::Closure(_) | RVal::Builtin(_)))
        .cloned();
    let callee = match local_callable {
        Some(c) => c,
        None => vm.lookup_var(cl.env_id, &fname, true)?,
    };

    let cur_slots = frame_slots(&stack.local_slots, slot_base, slot_len);
    if let RVal::Builtin(ref bname) = callee
        && !is_disqualifying_head(bname)
        && let Some(eval_args) = try_eval_pure_fast_args(vm, raw_args, cur_slots, plan, cl.env_id)
    {
        return vm.call_builtin(bname, eval_args, cl.env_id);
    }
    if let RVal::Closure(ref target_cl) = callee
        && let Some(eval_args) = try_eval_pure_fast_args(vm, raw_args, cur_slots, plan, cl.env_id)
    {
        if let Some(sub_plan) = resolve_or_recompile_fast_plan(vm, target_cl)
            && let Some(matched) = match_strict_args(&target_cl.params, eval_args.clone())
        {
            return exec_fast_plan(
                vm,
                FastPlanExecReq {
                    cl: target_cl,
                    plan: &sub_plan,
                    matched_args: matched,
                    caller_env,
                    s3_ctx: None,
                },
            );
        }
        if let [(None, recv)] = eval_args.as_slice()
            && let Some(s3_res) = vm.try_fast_s3_generic_call(target_cl, recv, caller_env)
        {
            return s3_res;
        }
    }

    invoke_with_materialized_shadow_frames(vm, act, stack, &callee, (&fname, raw_args))
}

/// Synchronizes unboxed registers into `local_slots` across active and ancestor `self_frames`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `bases` - Active frame [`FrameBases`].
fn sync_all_active_unboxed_frames(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    bases: FrameBases,
) {
    sync_unboxed_frame_slots(plan, stack, bases);
    for sframe in &stack.self_frames.clone() {
        sync_unboxed_frame_slots(
            plan,
            stack,
            FrameBases {
                slot: sframe.prev_slot_base,
                f64_r: sframe.prev_f64_base,
                i32_r: sframe.prev_i32_base,
                sv: sframe.prev_sv_base,
            },
        );
    }
}

/// Materializes shadow `EnvSlot` + `CallFrame` entries for ancestor `self_frames` onto `vm.call_stack`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Shared [`FastExecStack`].
/// * `materialized_frames` - Output `(slot_base, env_id)` pairs.
///
/// # Returns
/// Environment id of the innermost materialized ancestor (or `act.caller_env` when none).
fn push_ancestor_shadow_frames(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &FastExecStack,
    materialized_frames: &mut Vec<(usize, u32)>,
) -> u32 {
    let mut prev_caller_env = act.caller_env;
    for (depth_idx, sframe) in stack.self_frames.iter().enumerate() {
        let anc_base = sframe.prev_slot_base;
        let anc_env = vm.alloc_env(Some(act.cl.env_id));
        for (idx, name) in act.plan.slot_names.iter().enumerate() {
            if let Some(Some(val)) = stack.local_slots.get(anc_base.saturating_add(idx)) {
                vm.set_var(anc_env, name.clone(), val.clone());
            }
        }
        let anc_caller_num = vm
            .call_stack
            .iter()
            .rposition(|f| f.env_id == prev_caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let root_s3: Option<&S3ActiveContext> = act.s3_ctx;
        vm.call_stack.push(CallFrame {
            env_id: anc_env,
            caller_frame_num: anc_caller_num,
            func: RVal::Closure(act.cl.clone()),
            call_expr: RVal::make_call(sframe.call_expr.clone(), Vec::new()),
            on_exit: Vec::new(),
            s3_ctx: (depth_idx == 0).then(|| root_s3.cloned()).flatten(),
            s4_ctx: None,
            srcref: act.cl.attrs.custom.get("srcref").cloned(),
        });
        materialized_frames.push((anc_base, anc_env));
        prev_caller_env = anc_env;
    }
    prev_caller_env
}

/// Materializes shadow `EnvSlot` + `CallFrame` entries for active and ancestor frames, invokes
/// `callee`, and syncs `parent.frame()` mutations back into `stack`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `act` - Active caller [`FastCallActivation`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `callee` - Resolved dynamic callee [`RVal`].
/// * `call_site` - `(fname, raw_args)` call-site expression parts.
///
/// # Returns
/// Callee [`FlowResult`].
///
/// # Errors
/// Propagates callee evaluation errors.
fn invoke_with_materialized_shadow_frames(
    vm: &mut Vm,
    act: FastCallActivation<'_>,
    stack: &mut FastExecStack,
    callee: &RVal,
    call_site: (&str, &[(Option<String>, RVal)]),
) -> FlowResult {
    let (fname, raw_args) = call_site;
    let mut materialized_frames: Vec<(usize, u32)> =
        Vec::with_capacity(stack.self_frames.len().saturating_add(1));
    let prev_caller_env = push_ancestor_shadow_frames(vm, act, stack, &mut materialized_frames);

    let frame_env = vm.alloc_env(Some(act.cl.env_id));
    for (idx, name) in act.plan.slot_names.iter().enumerate() {
        if let Some(Some(val)) = stack.local_slots.get(act.bases.slot.saturating_add(idx)) {
            vm.set_var(frame_env, name.clone(), val.clone());
        }
    }
    let caller_frame_num = vm
        .call_stack
        .iter()
        .rposition(|f| f.env_id == prev_caller_env)
        .map_or(0, |pos| pos.saturating_add(1));
    let synth_call = RVal::make_call(RVal::Symbol(fname.to_owned()), raw_args.to_vec());
    vm.call_stack.push(CallFrame {
        env_id: frame_env,
        caller_frame_num,
        func: RVal::Closure(act.cl.clone()),
        call_expr: synth_call.clone(),
        on_exit: Vec::new(),
        s3_ctx: stack
            .self_frames
            .is_empty()
            .then(|| act.s3_ctx.cloned())
            .flatten(),
        s4_ctx: None,
        srcref: act.cl.attrs.custom.get("srcref").cloned(),
    });
    materialized_frames.push((act.bases.slot, frame_env));

    let pin_mark = vm.gc_pinned_rvals.len();
    vm.gc_pinned_rvals.extend(
        stack
            .virt_regs
            .iter()
            .filter(|v| !matches!(v, RVal::Null))
            .cloned(),
    );
    let call_res = vm.invoke_raw_call(callee, raw_args, &synth_call, frame_env);
    vm.gc_pinned_rvals.truncate(pin_mark);

    for _ in 0..materialized_frames.len() {
        let _ = vm.call_stack.pop();
    }
    sync_materialized_envs_back_to_stack(vm, act.plan, stack, act.bases, &materialized_frames);
    vm.maybe_collect_garbage_with_fast_stack(&call_res, stack);
    call_res
}

/// Copies any bindings mutated via `parent.frame()` / `<<-` back into `stack.local_slots` and unboxed slabs.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `bases` - Active frame [`FrameBases`].
/// * `materialized_frames` - `(slot_base, env_id)` pairs created before the dynamic call.
fn sync_materialized_envs_back_to_stack(
    vm: &Vm,
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    bases: FrameBases,
    materialized_frames: &[(usize, u32)],
) {
    for &(f_base, f_env) in materialized_frames {
        let env_idx = usize::try_from(f_env).unwrap_or(usize::MAX);
        for (idx, name) in plan.slot_names.iter().enumerate() {
            let updated = vm
                .envs
                .get(env_idx)
                .and_then(|e| e.bindings.get(name))
                .and_then(|vs| match vs {
                    VarSlot::Eager(v) => Some(v.clone()),
                    VarSlot::Promise { .. }
                    | VarSlot::Missing
                    | VarSlot::Dots(_)
                    | VarSlot::ActiveBinding { .. } => None,
                });
            set_slice_at(&mut stack.local_slots, f_base.saturating_add(idx), updated);
        }
    }
    sync_local_slots_to_unboxed(plan, stack, bases);
    for sframe in &stack.self_frames.clone() {
        sync_local_slots_to_unboxed(
            plan,
            stack,
            FrameBases {
                slot: sframe.prev_slot_base,
                f64_r: sframe.prev_f64_base,
                i32_r: sframe.prev_i32_base,
                sv: sframe.prev_sv_base,
            },
        );
    }
}
