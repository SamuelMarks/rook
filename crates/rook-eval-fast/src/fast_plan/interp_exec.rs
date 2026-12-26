// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pooled `FastExecStack`, `SelfCallFrame`, and register bytecode execution loop (`exec_fast_plan`).

use super::indices::{LocalSlotIdx, RegIdx, UpvalueIdx};
use super::pic_s3::{exec_load_upvalue, exec_store_upvalue, is_self_binding_unchanged};
use super::{CompiledClosurePlan, FastExecStack, SelfCallFrame};
use crate::fast_scalar::{
    I32RegIdx, SmallF64Slot, literal_finite_i32, literal_scalar_f64, set_slice_at,
    try_exec_unboxed_i32_self_program,
};
use rook_core::{RDouble, RInteger};
use rook_error::RookError;
use rook_eval_core::ports::FastPlanExecReq;
use rook_eval_core::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, EvalOutput, FlowResult, RVal,
};
use rook_eval_core::vm::{S3ActiveContext, Vm};
use rook_rt_core::CompactSeqDesc;
use std::rc::Rc;

/// Active `for`-loop iterator state on [`exec_fast_plan`]'s loop stack.
pub(super) enum ForIterState {
    /// Zero-allocation unboxed `i32` iterator (`1L:2L`, `(i + 1L):3L`).
    UnboxedInt {
        /// Target `i32` induction register.
        iv: I32RegIdx,
        /// Next value to store (`i64` avoids wraparound on `i32::MAX` bounds).
        cur: i64,
        /// Step (`+1` or `-1`).
        step: i64,
        /// Remaining trip count.
        rem: u64,
    },
    /// Zero-allocation `CompactSeqDesc` iterator (`1L:n`).
    Compact {
        /// Compact arithmetic progression descriptor.
        seq: CompactSeqDesc,
        /// Next 0-based index (`0..=seq.len`).
        idx: u64,
        /// Element mode (`Integer` vs `Double`).
        mode: CompactSeqMode,
    },
    /// Materialized element vector iterator.
    Materialized {
        /// Remaining elements.
        elems: Vec<RVal>,
        /// Next 0-based index (`0..=elems.len()`).
        idx: usize,
    },
}

/// Borrowed call-site metadata passed to `exec_fast_dynamic_call`.
#[derive(Clone, Copy)]
pub(super) struct DynamicCallSpec<'a> {
    /// Optional local/formal slot index if the callee name also matches a local slot.
    pub(super) local_callee: Option<LocalSlotIdx>,
    /// Interned callee symbol index in `plan.symbols`.
    pub(super) sym_idx: u16,
    /// Raw unevaluated `(optional_tag, expr)` call arguments.
    pub(super) raw_args: &'a [(Option<String>, RVal)],
}

/// Base offsets of the active closure frame inside [`FastExecStack`].
#[derive(Clone, Copy)]
pub(super) struct FrameBases {
    /// Base offset in `local_slots`.
    pub(super) slot: usize,
    /// Base offset in `f64_regs`.
    pub(super) f64_r: usize,
    /// Base offset in `i32_regs`.
    pub(super) i32_r: usize,
    /// Base offset in `small_vecs`.
    pub(super) sv: usize,
}

/// Borrowed caller activation context passed to PIC and dynamic call helpers.
#[derive(Clone, Copy)]
pub(super) struct FastCallActivation<'a> {
    /// Active caller closure handle.
    pub(super) cl: &'a Rc<ClosureVal>,
    /// Active caller bytecode plan.
    pub(super) plan: &'a CompiledClosurePlan,
    /// Active caller frame base offsets in [`FastExecStack`].
    pub(super) bases: FrameBases,
    /// Dynamic caller environment id of the root activation.
    pub(super) caller_env: u32,
    /// Optional S3 context of the root activation.
    pub(super) s3_ctx: Option<&'a S3ActiveContext>,
}

/// Immutable root-activation metadata threaded through `step_fast_reg_op`.
#[derive(Clone, Copy)]
pub(super) struct RootExecCtx<'a> {
    /// Active root closure handle.
    pub(super) cl: &'a Rc<ClosureVal>,
    /// Active compiled bytecode plan.
    pub(super) plan: &'a CompiledClosurePlan,
    /// Dynamic caller environment id of the root activation.
    pub(super) caller_env: u32,
    /// Optional S3 context of the root activation.
    pub(super) s3_ctx: Option<&'a S3ActiveContext>,
}

impl<'a> RootExecCtx<'a> {
    /// Combines `self` with active frame `bases` into a [`FastCallActivation`].
    ///
    /// # Arguments
    /// * `bases` - Active frame [`FrameBases`].
    ///
    /// # Returns
    /// Borrowed [`FastCallActivation`].
    pub(super) const fn activation(self, bases: FrameBases) -> FastCallActivation<'a> {
        FastCallActivation {
            cl: self.cl,
            plan: self.plan,
            bases,
            caller_env: self.caller_env,
            s3_ctx: self.s3_ctx,
        }
    }
}

/// Mutable program-counter and frame-cursor state threaded through `exec_fast_plan_on_stack`.
pub(super) struct ActivePlanState {
    /// Current frame base in `local_slots`.
    pub(super) slot_base: usize,
    /// Current frame base in `virt_regs`.
    pub(super) reg_base: usize,
    /// Current frame base in `f64_regs`.
    pub(super) f64_base: usize,
    /// Current frame base in `i32_regs`.
    pub(super) i32_base: usize,
    /// Current frame base in `bool_regs`.
    pub(super) bool_base: usize,
    /// Current frame base in `small_vecs`.
    pub(super) sv_base: usize,
    /// Active `for` iterator stack.
    pub(super) for_stack: Vec<ForIterState>,
    /// Cached flag indicating whether `plan.self_name` still points to `cl` in `.GlobalEnv`.
    pub(super) self_valid: bool,
    /// Result visibility flag of the last executed instruction.
    pub(super) last_vis: bool,
    /// Current instruction offset (`pc`).
    pub(super) pc: usize,
}

impl ActivePlanState {
    /// Snapshots the active [`FrameBases`].
    ///
    /// # Returns
    /// Current [`FrameBases`].
    pub(super) const fn bases(&self) -> FrameBases {
        FrameBases {
            slot: self.slot_base,
            f64_r: self.f64_base,
            i32_r: self.i32_base,
            sv: self.sv_base,
        }
    }

    /// Restores caller frame offsets from a popped [`SelfCallFrame`] and truncates `stack` slabs.
    ///
    /// # Arguments
    /// * `stack` - Mutable [`FastExecStack`].
    /// * `caller` - Popped [`SelfCallFrame`].
    pub(super) fn restore_caller_frame(
        &mut self,
        stack: &mut FastExecStack,
        caller: &SelfCallFrame,
    ) {
        stack.local_slots.truncate(self.slot_base);
        stack.virt_regs.truncate(self.reg_base);
        stack.f64_regs.truncate(self.f64_base);
        stack.i32_regs.truncate(self.i32_base);
        stack.bool_regs.truncate(self.bool_base);
        stack.small_vecs.truncate(self.sv_base);
        self.slot_base = caller.prev_slot_base;
        self.reg_base = caller.prev_reg_base;
        self.f64_base = caller.prev_f64_base;
        self.i32_base = caller.prev_i32_base;
        self.bool_base = caller.prev_bool_base;
        self.sv_base = caller.prev_sv_base;
        self.for_stack.truncate(caller.prev_for_depth);
        let _ = caller.prev_vis;
        self.pc = usize::try_from(caller.return_pc).unwrap_or(0);
    }
}

/// Borrows the `[slot_base .. slot_base + slot_len]` slice from `all_slots`.
///
/// # Arguments
/// * `all_slots` - Contiguous local slot slab.
/// * `slot_base` - Active frame base offset.
/// * `slot_len` - Number of local slots in the active frame.
///
/// # Returns
/// Shared slice of active frame local slots.
#[inline]
pub(super) fn frame_slots(
    all_slots: &[Option<RVal>],
    slot_base: usize,
    slot_len: usize,
) -> &[Option<RVal>] {
    all_slots
        .get(slot_base..slot_base.saturating_add(slot_len))
        .unwrap_or(&[])
}

/// Mutably borrows the `[slot_base .. slot_base + slot_len]` slice from `all_slots`.
///
/// # Arguments
/// * `all_slots` - Contiguous local slot slab.
/// * `slot_base` - Active frame base offset.
/// * `slot_len` - Number of local slots in the active frame.
///
/// # Returns
/// Mutable slice of active frame local slots.
#[inline]
pub(super) fn frame_slots_mut(
    all_slots: &mut [Option<RVal>],
    slot_base: usize,
    slot_len: usize,
) -> &mut [Option<RVal>] {
    all_slots
        .get_mut(slot_base..slot_base.saturating_add(slot_len))
        .unwrap_or(&mut [])
}

/// Moves `regs[reg_base + r]` out by ownership (`core::mem::replace` with `RVal::Null`).
///
/// # Arguments
/// * `regs` - Contiguous virtual register slab.
/// * `reg_base` - Active frame register base offset.
/// * `r` - Source [`RegIdx`].
///
/// # Returns
/// Moved [`RVal`].
#[inline]
pub(super) fn take_reg_at(regs: &mut [RVal], reg_base: usize, r: RegIdx) -> RVal {
    regs.get_mut(reg_base.saturating_add(r.index()))
        .map_or(RVal::Null, |slot| core::mem::replace(slot, RVal::Null))
}

/// Writes `val` into `regs[reg_base + r]`.
///
/// # Arguments
/// * `regs` - Contiguous virtual register slab.
/// * `reg_base` - Active frame register base offset.
/// * `r` - Destination [`RegIdx`].
/// * `val` - Value to store.
#[inline]
pub(super) fn set_reg_at(regs: &mut [RVal], reg_base: usize, r: RegIdx, val: RVal) {
    let _ = regs
        .get_mut(reg_base.saturating_add(r.index()))
        .map(|slot| *slot = val);
}

/// Updates `slot` with a finite `i32` loop counter, reusing its `VecBox` in place when unique.
///
/// # Arguments
/// * `slot` - Mutable local variable slot.
/// * `ri` - Next [`RInteger`] loop counter value.
#[inline]
fn write_slot_int_in_place(slot: &mut Option<RVal>, ri: RInteger) {
    if let Some(RVal::Atomic(rc)) = slot
        && rc.attrs.is_completely_empty()
        && let Some(vb) = Rc::get_mut(rc)
        && let AtomicStorage::Integer(vec) = &mut vb.storage
        && vec.len() == 1
    {
        let _ = vec.first_mut().map(|cell| *cell = ri);
        return;
    }
    *slot = Some(RVal::scalar_int(ri));
}

/// Updates `slot` with an `f64` loop counter, reusing its `VecBox` in place when unique.
///
/// # Arguments
/// * `slot` - Mutable local variable slot.
/// * `rd` - Next [`RDouble`] loop counter value.
#[inline]
fn write_slot_dbl_in_place(slot: &mut Option<RVal>, rd: RDouble) {
    if let Some(RVal::Atomic(rc)) = slot
        && rc.attrs.is_completely_empty()
        && let Some(vb) = Rc::get_mut(rc)
        && let AtomicStorage::Double(vec) = &mut vb.storage
        && vec.len() == 1
    {
        let _ = vec.first_mut().map(|cell| *cell = rd);
        return;
    }
    *slot = Some(RVal::scalar_dbl(rd));
}

/// Writes raw `CompactSeqDesc` element `raw_v` into `slot_opt` according to `mode`.
///
/// # Arguments
/// * `slot_opt` - Optional mutable local variable slot.
/// * `raw_v` - Raw 64-bit sequence value.
/// * `mode` - Element mode (`Integer` vs `Double`).
#[inline]
pub(super) fn write_compact_elem_to_slot(
    slot_opt: Option<&mut Option<RVal>>,
    raw_v: i64,
    mode: CompactSeqMode,
) {
    let _ = slot_opt.map(|slot_ref| match mode {
        CompactSeqMode::Integer => {
            if let Ok(v32) = i32::try_from(raw_v)
                && let Some(ri) = RInteger::from_finite_i32(v32)
            {
                write_slot_int_in_place(slot_ref, ri);
            } else {
                write_slot_dbl_in_place(
                    slot_ref,
                    RDouble::from_f64(rook_rt_core::seq::i64_to_f64_approx(raw_v)),
                );
            }
        }
        CompactSeqMode::Double => {
            write_slot_dbl_in_place(
                slot_ref,
                RDouble::from_f64(rook_rt_core::seq::i64_to_f64_approx(raw_v)),
            );
        }
    });
}

/// Evaluates `plan.entry_f64_formals` once per activation frame, populating `f64_regs` + `bool_regs`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `slot_base` - Frame base in `local_slots`.
/// * `f64_base` - Frame base in `f64_regs`.
/// * `bool_base` - Frame base in `bool_regs`.
pub(super) fn populate_entry_f64_formals(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    slot_base: usize,
    f64_base: usize,
    bool_base: usize,
) {
    for &(fslot, freg, breg) in &plan.entry_f64_formals {
        let unboxed = stack
            .local_slots
            .get(slot_base.saturating_add(fslot.index()))
            .and_then(Option::as_ref)
            .and_then(|v| {
                literal_scalar_f64(v)
                    .map(|d| f64::from_bits(d.to_bits()))
                    .or_else(|| literal_finite_i32(v).map(f64::from))
            });
        let ok = if let Some(val) = unboxed {
            set_slice_at(
                &mut stack.f64_regs,
                f64_base.saturating_add(freg.index()),
                val,
            );
            true
        } else {
            false
        };
        set_slice_at(
            &mut stack.bool_regs,
            bool_base.saturating_add(breg.index()),
            ok,
        );
    }
}

/// Unwraps `res` and flushes any accumulated `warns` via `Vm::flush_warnings`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `res` - Kernel computation result.
/// * `warns` - Accumulated warning messages.
/// * `env_id` - Active lexical environment id.
///
/// # Returns
/// Unwrapped [`RVal`].
///
/// # Errors
/// Propagates kernel errors or exiting warning handler transfers.
pub(super) fn finish_op_with_warns(
    vm: &mut Vm,
    res: rook_error::RookResult<RVal>,
    warns: Vec<&'static str>,
    env_id: u32,
) -> FlowResult<RVal> {
    let val = res?;
    if !warns.is_empty() {
        vm.flush_warnings(warns, env_id)?;
    }
    Ok(val)
}

/// Reads `slots[slot]` or resolves `plan.slot_names[slot]` in `enclosing_env` if unbound locally.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `slots` - Active local slot array.
/// * `slot` - Target [`LocalSlotIdx`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `enclosing_env` - Closure lexical environment id.
///
/// # Returns
/// Cloned [`RVal`].
///
/// # Errors
/// Propagates unbound-variable errors from `Vm::lookup_var`.
pub(super) fn read_local_or_enclosing(
    vm: &mut Vm,
    slots: &[Option<RVal>],
    slot: LocalSlotIdx,
    plan: &CompiledClosurePlan,
    enclosing_env: u32,
) -> FlowResult<RVal> {
    if let Some(Some(v)) = slots.get(slot.index()) {
        return Ok(v.clone());
    }
    let name = plan.slot_names.get(slot.index()).map_or("", String::as_str);
    vm.lookup_var(enclosing_env, name, false)
}

/// Moves `slots[slot]` out by ownership (`take()`) or resolves `plan.slot_names[slot]` in `enclosing_env`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `slots` - Mutable local slot array.
/// * `slot` - Target [`LocalSlotIdx`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `enclosing_env` - Closure lexical environment id.
///
/// # Returns
/// Owned [`RVal`].
///
/// # Errors
/// Propagates unbound-variable errors from `Vm::lookup_var`.
pub(super) fn take_local_or_enclosing(
    vm: &mut Vm,
    slots: &mut [Option<RVal>],
    slot: LocalSlotIdx,
    plan: &CompiledClosurePlan,
    enclosing_env: u32,
) -> FlowResult<RVal> {
    if let Some(val) = slots.get_mut(slot.index()).and_then(Option::take) {
        return Ok(val);
    }
    let name = plan.slot_names.get(slot.index()).map_or("", String::as_str);
    vm.lookup_var(enclosing_env, name, false)
}

/// Executes a [`CompiledClosurePlan`] against a pooled contiguous [`FastExecStack`] slab.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `req` - [`FastPlanExecReq`] activation descriptor.
///
/// # Returns
/// Closure [`FlowResult`].
///
/// # Errors
/// Propagates recursion-depth, runtime, and exiting `tryCatch` / `invokeRestart` transfers.
pub fn exec_fast_plan(vm: &mut Vm, req: FastPlanExecReq<'_>) -> FlowResult {
    let base_depth = vm.call_stack.len().saturating_add(vm.active_fast_plans);
    if base_depth >= vm.max_recursion_depth {
        return Err(RookError::RecursionDepthExceeded {
            limit: u32::try_from(vm.max_recursion_depth).unwrap_or(u32::MAX),
            span: None,
        }
        .into());
    }
    if let Some(ref sname) = req.plan.self_name
        && let Some(&(kid, _)) = vm.native_kernel_by_name.get(sname)
        && let Some(native_val) = vm.try_invoke_native_kernel(kid, &req.matched_args)
    {
        return Ok(EvalOutput::vis(native_val));
    }
    let mut stack = vm.acquire_fast_stack();
    if let Some(ref self_prog) = req.plan.unboxed_self_prog
        && is_self_binding_unchanged(vm, req.cl, req.plan)
        && let Some(fast_res) = try_exec_unboxed_i32_self_program(
            self_prog,
            &req.matched_args,
            &mut stack.i32_regs,
            base_depth.saturating_add(1),
            vm.max_recursion_depth,
        )
    {
        vm.release_fast_stack(stack);
        return fast_res;
    }
    vm.active_fast_plans = vm.active_fast_plans.saturating_add(1);
    let res = exec_fast_plan_on_stack(vm, req, &mut stack);
    vm.active_fast_plans = vm.active_fast_plans.saturating_sub(1);
    vm.release_fast_stack(stack);
    res
}

/// Inner bytecode execution loop operating over `stack` across zero-allocation `SelfCall` frames.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `req` - [`FastPlanExecReq`] activation descriptor.
/// * `stack` - Reusable contiguous [`FastExecStack`].
///
/// # Returns
/// Closure [`FlowResult`].
///
/// # Errors
/// Propagates runtime and control-flow errors.
fn exec_fast_plan_on_stack(
    vm: &mut Vm,
    req: FastPlanExecReq<'_>,
    stack: &mut FastExecStack,
) -> FlowResult {
    let plan = req.plan;
    for arg in req.matched_args {
        stack.local_slots.push(Some(arg));
    }
    stack
        .local_slots
        .resize_with(plan.slot_names.len(), || None);
    stack.virt_regs.resize_with(plan.reg_count, || RVal::Null);
    stack.f64_regs.resize(plan.f64_reg_count, 0.0);
    stack.i32_regs.resize(plan.i32_reg_count, 0);
    stack.bool_regs.resize(plan.bool_reg_count, false);
    stack
        .small_vecs
        .resize(plan.small_vec_count, SmallF64Slot::default());
    populate_entry_f64_formals(plan, stack, 0, 0, 0);

    let root = RootExecCtx {
        cl: req.cl,
        plan,
        caller_env: req.caller_env,
        s3_ctx: req.s3_ctx,
    };
    let mut st = ActivePlanState {
        slot_base: 0,
        reg_base: 0,
        f64_base: 0,
        i32_base: 0,
        bool_base: 0,
        sv_base: 0,
        for_stack: Vec::new(),
        self_valid: is_self_binding_unchanged(vm, req.cl, plan),
        last_vis: true,
        pc: 0,
    };

    while let Some(op) = plan.ops.get(st.pc) {
        let op_pc = st.pc;
        st.pc = st.pc.saturating_add(1);
        if let Some(done) =
            super::interp_dispatch::step_fast_reg_op(vm, root, stack, &mut st, op, op_pc)?
        {
            return Ok(done);
        }
    }
    Ok(EvalOutput::vis(RVal::Null))
}

/// Steps `FastRegOp::LoadConst`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `const_idx` - Constant pool index.
/// * `visible` - Result visibility flag.
#[inline]
pub(super) fn step_load_const(
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    const_idx: u16,
    visible: bool,
) {
    let v = plan
        .consts
        .get(usize::from(const_idx))
        .cloned()
        .unwrap_or(RVal::Null);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, v);
    st.last_vis = visible;
}

/// Steps `FastRegOp::MoveReg`.
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `src` - Source [`RegIdx`].
/// * `visible` - Result visibility flag.
#[inline]
pub(super) fn step_move_reg(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    src: RegIdx,
    visible: bool,
) {
    let v = take_reg_at(&mut stack.virt_regs, st.reg_base, src);
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, v);
    st.last_vis = visible;
}

/// Steps `FastRegOp::LoadLocal`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `slot` - Source [`LocalSlotIdx`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unbound variable errors from lexical fallback.
pub(super) fn step_load_local(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    slot: LocalSlotIdx,
) -> FlowResult<()> {
    let slots = frame_slots(&stack.local_slots, st.slot_base, root.plan.slot_names.len());
    let v = read_local_or_enclosing(vm, slots, slot, root.plan, root.cl.env_id)?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, v);
    st.last_vis = true;
    Ok(())
}

/// Steps `FastRegOp::TakeLocal`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `slot` - Source [`LocalSlotIdx`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unbound variable errors from lexical fallback.
pub(super) fn step_take_local(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    slot: LocalSlotIdx,
) -> FlowResult<()> {
    let slots = frame_slots_mut(
        &mut stack.local_slots,
        st.slot_base,
        root.plan.slot_names.len(),
    );
    let v = take_local_or_enclosing(vm, slots, slot, root.plan, root.cl.env_id)?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, v);
    st.last_vis = true;
    Ok(())
}

/// Steps `FastRegOp::LoadFree`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `sym_idx` - Symbol pool index.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unbound variable errors.
pub(super) fn step_load_free(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    sym_idx: u16,
) -> FlowResult<()> {
    let name = root
        .plan
        .symbols
        .get(usize::from(sym_idx))
        .map_or("", String::as_str);
    let v = vm.lookup_var(root.cl.env_id, name, false)?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, v);
    st.last_vis = true;
    Ok(())
}

/// Steps `FastRegOp::LoadUpvalue`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `dst` - Destination [`RegIdx`].
/// * `upval` - Captured [`UpvalueIdx`].
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates unbound variable or promise/active-binding evaluation errors.
pub(super) fn step_load_upvalue(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    dst: RegIdx,
    upval: UpvalueIdx,
) -> FlowResult<()> {
    let v = exec_load_upvalue(vm, root.plan, upval, root.cl.env_id)?;
    set_reg_at(&mut stack.virt_regs, st.reg_base, dst, v);
    st.last_vis = true;
    Ok(())
}

/// Steps `FastRegOp::StoreUpvalue`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `root` - [`RootExecCtx`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `operands` - `(upval, src, dst)` operands.
///
/// # Returns
/// `Ok(())` on success.
///
/// # Errors
/// Propagates locked-binding or active-binding setter errors.
pub(super) fn step_store_upvalue(
    vm: &mut Vm,
    root: RootExecCtx<'_>,
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    operands: (UpvalueIdx, RegIdx, Option<RegIdx>),
) -> FlowResult<()> {
    let (upval, src, dst) = operands;
    let v = take_reg_at(&mut stack.virt_regs, st.reg_base, src);
    if let Some(d) = dst {
        set_reg_at(&mut stack.virt_regs, st.reg_base, d, v.clone());
    }
    exec_store_upvalue(vm, root.plan, upval, root.cl.env_id, v)?;
    st.self_valid = is_self_binding_unchanged(vm, root.cl, root.plan);
    st.last_vis = false;
    Ok(())
}

/// Steps `FastRegOp::StoreLocal`.
///
/// # Arguments
/// * `stack` - Mutable [`FastExecStack`].
/// * `st` - Mutable [`ActivePlanState`].
/// * `slot` - Target [`LocalSlotIdx`].
/// * `src` - Source [`RegIdx`].
/// * `dst` - Optional output [`RegIdx`].
#[inline]
pub(super) fn step_store_local(
    stack: &mut FastExecStack,
    st: &mut ActivePlanState,
    slot: LocalSlotIdx,
    src: RegIdx,
    dst: Option<RegIdx>,
) {
    let v = take_reg_at(&mut stack.virt_regs, st.reg_base, src);
    if let Some(d) = dst {
        set_reg_at(&mut stack.virt_regs, st.reg_base, d, v.clone());
    }
    set_slice_at(
        &mut stack.local_slots,
        st.slot_base.saturating_add(slot.index()),
        Some(v),
    );
    st.last_vis = false;
}
