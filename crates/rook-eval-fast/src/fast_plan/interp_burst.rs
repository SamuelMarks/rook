// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Tight slice-pinned unboxed scalar/SROA burst interpreter and spilled small-vector fallbacks.

use super::indices::{LocalSlotIdx, RegIdx};
use super::interp_exec::{
    ForIterState, finish_op_with_warns, frame_slots, frame_slots_mut, read_local_or_enclosing,
    set_reg_at,
};
use super::interp_kernels::spill_small_vecs_to_local_slots;
use super::opcodes::FastRegOp;
use super::{CompiledClosurePlan, FastExecStack};
use crate::fast_scalar::{
    BoolRegIdx, F64RegIdx, FastMath1Op, I32RegIdx, SmallF64Slot, SmallVecSlotIdx,
    eval_unboxed_f64_fma, eval_unboxed_f64_neg, eval_unboxed_f64_sub, eval_unboxed_scaled_prod_acc,
    eval_unboxed_sum_sq3_eps, exec_inline_small_axpy, exec_small_f64_axpy_slots,
    read_inline_small_vec_f64, read_vec_f64_by_i32, set_slice_at, write_inline_small_vec_f64,
    write_vec_f64_by_i32_in_place,
};
use rook_core::RDouble;
use rook_eval_core::arith::eval_binary_arith_owned;
use rook_eval_core::value::{EvalFlow, RVal};
use rook_eval_core::vm::Vm;

/// Frame slice offsets passed into [`exec_unboxed_burst`].
#[derive(Clone, Copy)]
pub(super) struct BurstFrameWindow {
    /// Base offset in `local_slots`.
    pub(super) slot_base: usize,
    /// Slot count in `local_slots`.
    pub(super) slot_len: usize,
    /// Base offset in `virt_regs`.
    pub(super) reg_base: usize,
    /// Base offset in `f64_regs`.
    pub(super) f64_base: usize,
    /// Register count in `f64_regs`.
    pub(super) f64_len: usize,
    /// Base offset in `i32_regs`.
    pub(super) i32_base: usize,
    /// Register count in `i32_regs`.
    pub(super) i32_len: usize,
    /// Base offset in `bool_regs`.
    pub(super) bool_base: usize,
    /// Register count in `bool_regs`.
    pub(super) bool_len: usize,
    /// Base offset in `small_vecs`.
    pub(super) sv_base: usize,
    /// Slot count in `small_vecs`.
    pub(super) sv_len: usize,
}

/// Execution bundle passed by mutable reference to [`exec_unboxed_burst`].
pub(super) struct UnboxedBurstCtx<'a> {
    /// Active [`CompiledClosurePlan`].
    pub(super) plan: &'a CompiledClosurePlan,
    /// Active [`FastExecStack`].
    pub(super) stack: &'a mut FastExecStack,
    /// Active `for`-loop iterator stack.
    pub(super) for_stack: &'a mut [ForIterState],
    /// First unboxed instruction index.
    pub(super) start_pc: usize,
    /// Active frame [`BurstFrameWindow`] slice bounds.
    pub(super) win: BurstFrameWindow,
    /// Mutable visibility flag.
    pub(super) last_vis: &'a mut bool,
    /// Enclosing environment id.
    pub(super) env_id: u32,
}

/// Disjoint `noalias` frame register slices pinned during [`run_unboxed_slice_loop`].
struct UnboxedFrameSlices<'a> {
    /// Unboxed `f64` register slice (`0..f64_len`).
    floats: &'a mut [f64],
    /// Unboxed `i32` register slice (`0..i32_len`).
    ints: &'a mut [i32],
    /// Unboxed `bool` guard register slice (`0..bool_len`).
    bools: &'a [bool],
    /// Inline small-vector slot slice (`0..sv_len`).
    vecs: &'a mut [SmallF64Slot],
}

/// Spilled fallback descriptor emitted when `VecAddScaledProdInPlace` misses inline storage.
#[derive(Clone, Copy)]
struct ScaledProdSpillSpec {
    /// Target local slot.
    slot: LocalSlotIdx,
    /// Target 1-based index.
    i_1: i32,
    /// Multiplier local slot.
    m_slot: LocalSlotIdx,
    /// Multiplier `SmallVecSlotIdx`.
    m_sv: SmallVecSlotIdx,
    /// Multiplier 1-based index.
    mi_1: i32,
    /// First scalar factor.
    va: f64,
    /// Second scalar factor.
    vb: f64,
    /// Whether to subtract term.
    negate: bool,
    /// Instruction PC after `VecAddScaledProdInPlace`.
    resume_pc: usize,
}

/// Boxed-output or spilled fallback descriptor emitted by `SmallF64AxpyLocal`.
#[derive(Clone, Copy)]
struct AxpyStopSpec {
    /// Destination local slot.
    dst_slot: LocalSlotIdx,
    /// Destination inline small-vector slot.
    dst_sv: SmallVecSlotIdx,
    /// Base vector local slot.
    x_slot: LocalSlotIdx,
    /// Scaled vector local slot.
    y_slot: LocalSlotIdx,
    /// Scalar multiplier.
    av: f64,
    /// Whether to subtract term.
    negate_term: bool,
    /// Optional boxed output register.
    dst: Option<RegIdx>,
    /// Whether inline AXPY already succeeded.
    inline_ok: bool,
    /// Instruction PC after `SmallF64AxpyLocal`.
    resume_pc: usize,
}

/// Termination reason returned by [`run_unboxed_slice_loop`].
#[derive(Clone, Copy)]
enum BurstStop {
    /// Exits burst at `usize` (next opcode requires boxed/VM state or loop ended).
    Done(
        /// Resume PC in `exec_fast_plan_on_stack`.
        usize,
    ),
    /// `F64InvR3` encountered non-positive or `NA`/`NaN` input.
    InvR3Slow {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Input `f64` value.
        vr: f64,
        /// Instruction PC after `F64InvR3`.
        resume_pc: usize,
    },
    /// `VecSubPairF64` encountered a spilled `SmallF64Slot`.
    VecSubPairSpilled {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Fallback local slot.
        base_slot: LocalSlotIdx,
        /// First 1-based index.
        ia: i32,
        /// Second 1-based index.
        ib: i32,
        /// Instruction PC after `VecSubPairF64`.
        resume_pc: usize,
    },
    /// `VecAddScaledProdInPlace` encountered a spilled `SmallF64Slot`.
    ScaledProdSpilled(
        /// Spilled fallback descriptor.
        ScaledProdSpillSpec,
    ),
    /// `SmallF64AxpyLocal`'s entry formal guard evaluated to `false`.
    AxpyGuardFailed {
        /// Cold fallback target PC.
        deopt_pc: usize,
    },
    /// `SmallF64AxpyLocal` needs boxed output register materialization or spilled fallback.
    AxpyBoxedOrSpilled(
        /// Boxed or spilled AXPY continuation descriptor.
        AxpyStopSpec,
    ),
}

/// Control decision returned by [`handle_burst_stop`] after servicing a [`BurstStop`].
enum BurstAction {
    /// Re-enter [`run_unboxed_slice_loop`] at `usize`.
    Resume(
        /// Next unboxed PC.
        usize,
    ),
    /// Return to `exec_fast_plan_on_stack` at `usize`.
    Exit(
        /// Next boxed/general PC.
        usize,
    ),
}

/// Executes a contiguous burst of unboxed scalar and inline `SmallF64Slot` instructions.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ctx` - Mutable [`UnboxedBurstCtx`] frame slices and PC cursor.
///
/// # Returns
/// Next instruction offset `pc` to resume in `exec_fast_plan_on_stack`.
///
/// # Errors
/// Propagates arithmetic or warning handler errors from cold fallback paths.
pub(super) fn exec_unboxed_burst(
    vm: &mut Vm,
    ctx: &mut UnboxedBurstCtx<'_>,
) -> Result<usize, EvalFlow> {
    let mut cur_pc = ctx.start_pc;
    let win = ctx.win;
    loop {
        let stop = {
            let f64_s = ctx
                .stack
                .f64_regs
                .get_mut(win.f64_base..win.f64_base.saturating_add(win.f64_len))
                .unwrap_or(&mut []);
            let i32_s = ctx
                .stack
                .i32_regs
                .get_mut(win.i32_base..win.i32_base.saturating_add(win.i32_len))
                .unwrap_or(&mut []);
            let bool_s = ctx
                .stack
                .bool_regs
                .get(win.bool_base..win.bool_base.saturating_add(win.bool_len))
                .unwrap_or(&[]);
            let sv_s = ctx
                .stack
                .small_vecs
                .get_mut(win.sv_base..win.sv_base.saturating_add(win.sv_len))
                .unwrap_or(&mut []);
            run_unboxed_slice_loop(
                &ctx.plan.ops,
                UnboxedFrameSlices {
                    floats: f64_s,
                    ints: i32_s,
                    bools: bool_s,
                    vecs: sv_s,
                },
                ctx.for_stack,
                cur_pc,
                ctx.last_vis,
            )
        };
        match handle_burst_stop(vm, ctx, &stop)? {
            BurstAction::Resume(next_pc) => cur_pc = next_pc,
            BurstAction::Exit(exit_pc) => return Ok(exit_pc),
        }
    }
}

/// Services a cold [`BurstStop`] slow path or exits the burst loop cleanly.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `ctx` - Mutable [`UnboxedBurstCtx`].
/// * `stop` - [`BurstStop`] exit reason from [`run_unboxed_slice_loop`].
///
/// # Returns
/// [`BurstAction`] indicating whether to resume the burst or exit to the main loop.
///
/// # Errors
/// Propagates arithmetic or warning handler errors.
fn handle_burst_stop(
    vm: &mut Vm,
    ctx: &mut UnboxedBurstCtx<'_>,
    stop: &BurstStop,
) -> Result<BurstAction, EvalFlow> {
    let win = ctx.win;
    match *stop {
        BurstStop::Done(next_pc) => Ok(BurstAction::Exit(next_pc)),
        BurstStop::InvR3Slow { dst, vr, resume_pc } => {
            let res = eval_f64_inv_r3_slow(vm, vr, ctx.env_id)?;
            set_slice_at(
                &mut ctx.stack.f64_regs,
                win.f64_base.saturating_add(dst.index()),
                res,
            );
            Ok(BurstAction::Resume(resume_pc))
        }
        BurstStop::VecSubPairSpilled {
            dst,
            base_slot,
            ia,
            ib,
            resume_pc,
        } => {
            let slot_opt = ctx
                .stack
                .local_slots
                .get(win.slot_base.saturating_add(base_slot.index()))
                .and_then(Option::as_ref);
            let na_f64 = f64::from_bits(RDouble::NA.to_bits());
            let va = read_vec_f64_by_i32(slot_opt, ia).unwrap_or(na_f64);
            let vb = read_vec_f64_by_i32(slot_opt, ib).unwrap_or(na_f64);
            set_slice_at(
                &mut ctx.stack.f64_regs,
                win.f64_base.saturating_add(dst.index()),
                eval_unboxed_f64_sub(va, vb),
            );
            Ok(BurstAction::Resume(resume_pc))
        }
        BurstStop::ScaledProdSpilled(sp) => {
            exec_spilled_vec_add_scaled_prod(vm, ctx.plan, ctx.stack, win, sp);
            Ok(BurstAction::Resume(sp.resume_pc))
        }
        BurstStop::AxpyGuardFailed { deopt_pc } => {
            spill_small_vecs_to_local_slots(ctx.plan, ctx.stack, win.slot_base, win.sv_base);
            Ok(BurstAction::Exit(deopt_pc))
        }
        BurstStop::AxpyBoxedOrSpilled(ax) => {
            if ax.inline_ok {
                let _ = ax
                    .dst
                    .and_then(|d| {
                        ctx.stack
                            .small_vecs
                            .get(win.sv_base.saturating_add(ax.dst_sv.index()))
                            .and_then(SmallF64Slot::to_rval)
                            .map(|v| (d, v))
                    })
                    .map(|(d, v)| set_reg_at(&mut ctx.stack.virt_regs, win.reg_base, d, v));
            } else {
                exec_spilled_small_axpy(vm, ctx.plan, ctx.stack, win, ax, ctx.env_id)?;
            }
            Ok(BurstAction::Resume(ax.resume_pc))
        }
    }
}

/// Step outcome returned by [`step_one_burst_op`] inside [`run_unboxed_slice_loop`].
enum BurstStep {
    /// Advance `pc` to `usize` and stay inside the burst loop.
    Next(
        /// Next unboxed PC.
        usize,
    ),
    /// Exit the inner slice loop with [`BurstStop`].
    Stop(
        /// Burst exit reason.
        BurstStop,
    ),
}

/// Tight slice-pinned inner interpreter loop executing unboxed scalar and `SmallF64Slot` bursts.
///
/// # Arguments
/// * `ops` - Instruction stream.
/// * `slices` - Disjoint [`UnboxedFrameSlices`].
/// * `for_stack` - Active `for` iterator stack.
/// * `start_pc` - Initial instruction offset.
/// * `last_vis` - Mutable visibility flag.
///
/// # Returns
/// [`BurstStop`] describing how to resume in [`exec_unboxed_burst`].
fn run_unboxed_slice_loop(
    ops: &[FastRegOp],
    mut slices: UnboxedFrameSlices<'_>,
    for_stack: &mut [ForIterState],
    start_pc: usize,
    last_vis: &mut bool,
) -> BurstStop {
    let mut pc = start_pc;
    while let Some(op) = ops.get(pc) {
        let next_pc = pc.saturating_add(1);
        match step_one_burst_op(op, &mut slices, for_stack, pc, next_pc, last_vis) {
            BurstStep::Next(resume) => pc = resume,
            BurstStep::Stop(stop) => return stop,
        }
    }
    BurstStop::Done(pc)
}

/// Steps one [`FastRegOp`] inside [`run_unboxed_slice_loop`] exhaustively across all 58 variants.
///
/// # Arguments
/// * `op` - Current instruction.
/// * `slices` - Mutable [`UnboxedFrameSlices`].
/// * `for_stack` - Active `for` iterator stack.
/// * `pc` - Current instruction PC.
/// * `next_pc` - Sequential next PC (`pc + 1`).
/// * `last_vis` - Mutable visibility flag.
///
/// # Returns
/// [`BurstStep::Next`] on inline completion, [`BurstStep::Stop`] to exit or service a cold path.
fn step_one_burst_op(
    op: &FastRegOp,
    slices: &mut UnboxedFrameSlices<'_>,
    for_stack: &mut [ForIterState],
    pc: usize,
    next_pc: usize,
    last_vis: &mut bool,
) -> BurstStep {
    let scalar_step = step_one_burst_scalar(op, slices, for_stack, pc, next_pc);
    let vec_step = step_one_burst_vec(op, slices, pc, next_pc, last_vis);
    scalar_step.unwrap_or(vec_step)
}

/// Steps scalar/control-flow unboxed burst ops, returning `None` for small-vec or non-burst ops.
///
/// # Arguments
/// * `op` - Current instruction.
/// * `slices` - Mutable [`UnboxedFrameSlices`].
/// * `for_stack` - Active `for` iterator stack.
/// * `pc` - Current instruction PC.
/// * `next_pc` - Sequential next PC (`pc + 1`).
///
/// # Returns
/// `Some(step)` when handled as a scalar/control burst op, or `None` otherwise.
fn step_one_burst_scalar(
    op: &FastRegOp,
    slices: &mut UnboxedFrameSlices<'_>,
    for_stack: &mut [ForIterState],
    pc: usize,
    next_pc: usize,
) -> Option<BurstStep> {
    match op {
        FastRegOp::LoadConstF64 { dst, bits } => {
            set_slice_at(slices.floats, dst.index(), f64::from_bits(*bits));
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::LoadConstI32 { dst, raw } => {
            set_slice_at(slices.ints, dst.index(), *raw);
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::MoveF64 { dst, src } => {
            let v = slices.floats.get(src.index()).copied().unwrap_or(0.0);
            set_slice_at(slices.floats, dst.index(), v);
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::MoveI32 { dst, src } => {
            let v = slices.ints.get(src.index()).copied().unwrap_or(0);
            set_slice_at(slices.ints, dst.index(), v);
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::F64UnaryNeg { dst, src } => {
            let v = slices.floats.get(src.index()).copied().unwrap_or(0.0);
            set_slice_at(slices.floats, dst.index(), eval_unboxed_f64_neg(v));
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::F64Fma { dst, a, b, c } => {
            step_burst_fma(slices.floats, *dst, (*a, *b, *c));
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::F64SumSq3Eps {
            dst,
            a,
            b,
            c,
            eps_bits,
        } => {
            step_burst_sum_sq3(slices.floats, *dst, (*a, *b, *c), *eps_bits);
            Some(BurstStep::Next(next_pc))
        }
        FastRegOp::F64InvR3 { dst, src } => {
            Some(step_burst_inv_r3(slices.floats, *dst, *src, next_pc))
        }
        FastRegOp::Jump { target_pc } => {
            Some(BurstStep::Next(usize::try_from(*target_pc).unwrap_or(0)))
        }
        FastRegOp::ForRangeStep {
            write_var: false,
            body_pc,
            ..
        } => Some(step_burst_for_count(for_stack, *body_pc, pc)),
        FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::VecSubPairF64 { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. }
        | FastRegOp::LoadConst { .. }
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
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep {
            write_var: true, ..
        }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::Return { .. }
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
        | FastRegOp::VecSetF64ByI32InPlace { .. } => None,
    }
}

/// Steps small-vector unboxed burst ops, returning [`BurstStep::Stop`] for non-vec ops.
///
/// # Arguments
/// * `op` - Current instruction.
/// * `slices` - Mutable [`UnboxedFrameSlices`].
/// * `pc` - Current instruction PC.
/// * `next_pc` - Sequential next PC (`pc + 1`).
/// * `last_vis` - Mutable visibility flag.
///
/// # Returns
/// [`BurstStep::Next`] for small-vector burst ops, or [`BurstStep::Stop`] otherwise.
fn step_one_burst_vec(
    op: &FastRegOp,
    slices: &mut UnboxedFrameSlices<'_>,
    pc: usize,
    next_pc: usize,
    last_vis: &mut bool,
) -> BurstStep {
    match op {
        FastRegOp::ResetZeroSmallF64Vec { sv, len } => {
            step_burst_reset_sv(slices.vecs, *sv, *len, last_vis);
            BurstStep::Next(next_pc)
        }
        FastRegOp::VecSubPairF64 {
            dst,
            base_slot,
            sv,
            idx_a,
            idx_b,
        } => step_burst_sub_pair(slices, (*dst, *base_slot, *sv), (*idx_a, *idx_b), next_pc),
        FastRegOp::VecAddScaledProdInPlace {
            slot,
            sv,
            idx,
            m_slot,
            m_sv,
            m_idx,
            a,
            b,
            negate,
        } => step_burst_scaled_prod(
            slices,
            (*slot, *sv, *idx),
            (*m_slot, *m_sv, *m_idx),
            (*a, *b, *negate),
            next_pc,
            last_vis,
        ),
        FastRegOp::SmallF64AxpyLocal {
            dst_slot,
            dst_sv,
            x_slot,
            x_sv,
            alpha,
            y_slot,
            y_sv,
            negate_term,
            guard_bool,
            dst,
        } => step_burst_axpy(
            slices,
            (*dst_slot, *dst_sv, *x_slot, *x_sv, *y_slot, *y_sv),
            (*alpha, *negate_term, *guard_bool, *dst),
            next_pc,
            last_vis,
        ),
        FastRegOp::LoadConstF64 { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::F64UnaryNeg { .. }
        | FastRegOp::F64Fma { .. }
        | FastRegOp::F64SumSq3Eps { .. }
        | FastRegOp::F64InvR3 { .. }
        | FastRegOp::Jump { .. }
        | FastRegOp::ForRangeStep {
            write_var: false, ..
        }
        | FastRegOp::LoadConst { .. }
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
        | FastRegOp::JumpIfFalse { .. }
        | FastRegOp::JumpIfNotCmp { .. }
        | FastRegOp::ShortCircuitJump { .. }
        | FastRegOp::ShortCircuitCombine { .. }
        | FastRegOp::ForRangeInit { .. }
        | FastRegOp::ForRangeStep {
            write_var: true, ..
        }
        | FastRegOp::ForRangePop { .. }
        | FastRegOp::CallBuiltin { .. }
        | FastRegOp::CallDynamic { .. }
        | FastRegOp::CallGeneric { .. }
        | FastRegOp::SelfCall { .. }
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::CallNativeKernel { .. }
        | FastRegOp::MandelbrotRecurrenceLoop { .. }
        | FastRegOp::CountLeF64 { .. }
        | FastRegOp::Return { .. }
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
        | FastRegOp::VecSetF64ByI32InPlace { .. } => BurstStep::Stop(BurstStop::Done(pc)),
    }
}

/// Evaluates [`FastRegOp::F64Fma`] inside [`step_one_burst_op`].
///
/// # Arguments
/// * `floats` - Unboxed `f64` register slice.
/// * `dst` - Destination register.
/// * `abc` - `(a, b, c)` source registers.
#[inline]
fn step_burst_fma(floats: &mut [f64], dst: F64RegIdx, abc: (F64RegIdx, F64RegIdx, F64RegIdx)) {
    let va = floats.get(abc.0.index()).copied().unwrap_or(0.0);
    let vb = floats.get(abc.1.index()).copied().unwrap_or(0.0);
    let vc = floats.get(abc.2.index()).copied().unwrap_or(0.0);
    set_slice_at(floats, dst.index(), eval_unboxed_f64_fma(va, vb, vc));
}

/// Evaluates [`FastRegOp::F64SumSq3Eps`] inside [`step_one_burst_op`].
///
/// # Arguments
/// * `floats` - Unboxed `f64` register slice.
/// * `dst` - Destination register.
/// * `abc` - `(a, b, c)` source coordinate registers.
/// * `eps_bits` - Softening constant bits.
#[inline]
fn step_burst_sum_sq3(
    floats: &mut [f64],
    dst: F64RegIdx,
    abc: (F64RegIdx, F64RegIdx, F64RegIdx),
    eps_bits: u64,
) {
    let va = floats.get(abc.0.index()).copied().unwrap_or(0.0);
    let vb = floats.get(abc.1.index()).copied().unwrap_or(0.0);
    let vc = floats.get(abc.2.index()).copied().unwrap_or(0.0);
    let res = eval_unboxed_sum_sq3_eps(va, vb, vc, f64::from_bits(eps_bits));
    set_slice_at(floats, dst.index(), res);
}

/// Evaluates [`FastRegOp::F64InvR3`] on the positive fast path or exits via [`BurstStop::InvR3Slow`].
///
/// # Arguments
/// * `floats` - Unboxed `f64` register slice.
/// * `dst` - Destination register.
/// * `src` - Input squared-distance register.
/// * `next_pc` - Next sequential PC.
///
/// # Returns
/// [`BurstStep::Next`] when `vr > 0.0`, else [`BurstStep::Stop`].
#[inline]
fn step_burst_inv_r3(
    floats: &mut [f64],
    dst: F64RegIdx,
    src: F64RegIdx,
    next_pc: usize,
) -> BurstStep {
    let vr = floats.get(src.index()).copied().unwrap_or(0.0);
    if vr > 0.0 {
        set_slice_at(floats, dst.index(), 1.0 / (vr * vr.sqrt()));
        BurstStep::Next(next_pc)
    } else {
        BurstStep::Stop(BurstStop::InvR3Slow {
            dst,
            vr,
            resume_pc: next_pc,
        })
    }
}

/// Advances a pure trip-counter `ForRangeStep { write_var: false, .. }` inside [`step_one_burst_op`].
///
/// # Arguments
/// * `for_stack` - Active `for` iterator stack.
/// * `body_pc` - Loop body entry offset.
/// * `pc` - Current instruction PC (returned on loop completion to finalize last value).
///
/// # Returns
/// [`BurstStep::Next`] while trips remain, else [`BurstStep::Stop`].
#[inline]
fn step_burst_for_count(for_stack: &mut [ForIterState], body_pc: u32, pc: usize) -> BurstStep {
    if let Some(ForIterState::Compact { seq, idx, .. }) = for_stack.last_mut()
        && *idx < seq.len
    {
        *idx = idx.saturating_add(1);
        BurstStep::Next(usize::try_from(body_pc).unwrap_or(0))
    } else {
        BurstStep::Stop(BurstStop::Done(pc))
    }
}

/// Resets `vecs[sv]` to `len` zero lanes in L1 cache (`ResetZeroSmallF64Vec`).
///
/// # Arguments
/// * `vecs` - Inline [`SmallF64Slot`] slice.
/// * `sv` - Target [`SmallVecSlotIdx`].
/// * `len` - Active lane count.
/// * `last_vis` - Mutable visibility flag.
#[inline]
fn step_burst_reset_sv(
    vecs: &mut [SmallF64Slot],
    sv: SmallVecSlotIdx,
    len: u8,
    last_vis: &mut bool,
) {
    let _ = vecs.get_mut(sv.index()).map(|sv_slot| {
        if len == 3 {
            let [d0, d1, d2, ..] = &mut sv_slot.lanes;
            *d0 = 0.0;
            *d1 = 0.0;
            *d2 = 0.0;
        } else {
            for lane in sv_slot.lanes.iter_mut().take(usize::from(len)) {
                *lane = 0.0;
            }
        }
        sv_slot.len = len;
    });
    *last_vis = false;
}

/// Evaluates [`FastRegOp::VecSubPairF64`] inline or exits via [`BurstStop::VecSubPairSpilled`].
///
/// # Arguments
/// * `slices` - Mutable [`UnboxedFrameSlices`].
/// * `target` - `(dst, base_slot, sv)` destination and vector slot.
/// * `indices` - `(idx_a, idx_b)` 1-based index registers.
/// * `next_pc` - Next sequential PC.
///
/// # Returns
/// [`BurstStep::Next`] on inline hit, [`BurstStep::Stop`] when spilled.
#[inline]
fn step_burst_sub_pair(
    slices: &mut UnboxedFrameSlices<'_>,
    target: (F64RegIdx, LocalSlotIdx, SmallVecSlotIdx),
    indices: (I32RegIdx, I32RegIdx),
    next_pc: usize,
) -> BurstStep {
    let (dst, base_slot, sv) = target;
    let ia = slices
        .ints
        .get(indices.0.index())
        .copied()
        .unwrap_or(i32::MIN);
    let ib = slices
        .ints
        .get(indices.1.index())
        .copied()
        .unwrap_or(i32::MIN);
    let pair = slices.vecs.get(sv.index()).and_then(|sv_slot| {
        read_inline_small_vec_f64(sv_slot, ia).zip(read_inline_small_vec_f64(sv_slot, ib))
    });
    if let Some((va, vb)) = pair {
        set_slice_at(slices.floats, dst.index(), eval_unboxed_f64_sub(va, vb));
        BurstStep::Next(next_pc)
    } else {
        BurstStep::Stop(BurstStop::VecSubPairSpilled {
            dst,
            base_slot,
            ia,
            ib,
            resume_pc: next_pc,
        })
    }
}

/// Evaluates [`FastRegOp::VecAddScaledProdInPlace`] inline or exits via [`BurstStop::ScaledProdSpilled`].
///
/// # Arguments
/// * `slices` - Mutable [`UnboxedFrameSlices`].
/// * `lhs` - `(slot, sv, idx)` target vector and index register.
/// * `mult` - `(m_slot, m_sv, m_idx)` multiplier vector and index register.
/// * `factors` - `(a, b, negate)` scalar factor registers and sign.
/// * `next_pc` - Next sequential PC.
/// * `last_vis` - Mutable visibility flag.
///
/// # Returns
/// [`BurstStep::Next`] on inline hit, [`BurstStep::Stop`] when spilled.
#[inline]
fn step_burst_scaled_prod(
    slices: &mut UnboxedFrameSlices<'_>,
    lhs: (LocalSlotIdx, SmallVecSlotIdx, I32RegIdx),
    mult: (LocalSlotIdx, SmallVecSlotIdx, I32RegIdx),
    factors: (F64RegIdx, F64RegIdx, bool),
    next_pc: usize,
    last_vis: &mut bool,
) -> BurstStep {
    let (slot, sv, idx) = lhs;
    let (m_slot, m_sv, m_idx) = mult;
    let (a, b, negate) = factors;
    let i_1 = slices.ints.get(idx.index()).copied().unwrap_or(i32::MIN);
    let mi_1 = slices.ints.get(m_idx.index()).copied().unwrap_or(i32::MIN);
    let va = slices.floats.get(a.index()).copied().unwrap_or(0.0);
    let vb = slices.floats.get(b.index()).copied().unwrap_or(0.0);
    let inline_done = slices
        .vecs
        .get(m_sv.index())
        .and_then(|ms| read_inline_small_vec_f64(ms, mi_1))
        .and_then(|m_val| {
            slices.vecs.get_mut(sv.index()).and_then(|sv_slot| {
                let cur = read_inline_small_vec_f64(sv_slot, i_1)?;
                let next = eval_unboxed_scaled_prod_acc(cur, m_val, va, vb, negate);
                write_inline_small_vec_f64(sv_slot, i_1, next).then_some(())
            })
        })
        .is_some();
    *last_vis = false;
    if inline_done {
        BurstStep::Next(next_pc)
    } else {
        BurstStep::Stop(BurstStop::ScaledProdSpilled(ScaledProdSpillSpec {
            slot,
            i_1,
            m_slot,
            m_sv,
            mi_1,
            va,
            vb,
            negate,
            resume_pc: next_pc,
        }))
    }
}

/// Evaluates [`FastRegOp::SmallF64AxpyLocal`] inline or exits for guard failure / spilled fallback.
///
/// # Arguments
/// * `slices` - Mutable [`UnboxedFrameSlices`].
/// * `vecs` - `(dst_slot, dst_sv, x_slot, x_sv, y_slot, y_sv)` vector slot descriptors.
/// * `tail` - `(alpha, negate_term, guard_bool, dst)` scalar multiplier and guard metadata.
/// * `next_pc` - Next sequential PC.
/// * `last_vis` - Mutable visibility flag.
///
/// # Returns
/// [`BurstStep::Next`] on pure inline completion, [`BurstStep::Stop`] otherwise.
#[inline]
fn step_burst_axpy(
    slices: &mut UnboxedFrameSlices<'_>,
    vecs: (
        LocalSlotIdx,
        SmallVecSlotIdx,
        LocalSlotIdx,
        SmallVecSlotIdx,
        LocalSlotIdx,
        SmallVecSlotIdx,
    ),
    tail: (F64RegIdx, bool, Option<(BoolRegIdx, u32)>, Option<RegIdx>),
    next_pc: usize,
    last_vis: &mut bool,
) -> BurstStep {
    let (dst_slot, dst_sv, x_slot, x_sv, y_slot, y_sv) = vecs;
    let (alpha, negate_term, guard_bool, dst) = tail;
    if let Some((breg, deopt_pc)) = guard_bool
        && !slices.bools.get(breg.index()).copied().unwrap_or(false)
    {
        return BurstStep::Stop(BurstStop::AxpyGuardFailed {
            deopt_pc: usize::try_from(deopt_pc).unwrap_or(0),
        });
    }
    let av = slices.floats.get(alpha.index()).copied().unwrap_or(0.0);
    let inline_ok = exec_inline_small_axpy(slices.vecs, dst_sv, x_sv, av, y_sv, negate_term);
    *last_vis = false;
    if inline_ok && dst.is_none() {
        BurstStep::Next(next_pc)
    } else {
        BurstStep::Stop(BurstStop::AxpyBoxedOrSpilled(AxpyStopSpec {
            dst_slot,
            dst_sv,
            x_slot,
            y_slot,
            av,
            negate_term,
            dst,
            inline_ok,
            resume_pc: next_pc,
        }))
    }
}

/// Evaluates `1.0 / (vr * sqrt(vr))` on non-positive or `NA`/`NaN` inputs, flushing warnings.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `vr` - Input `f64` (`<= 0.0` or `NaN`).
/// * `env_id` - Enclosing environment id for warning dispatch.
///
/// # Returns
/// Resulting `f64` (`Inf`, `NaN`, or `NA_real_`).
///
/// # Errors
/// Propagates any error signaled by an active warning condition handler.
#[cold]
#[inline(never)]
fn eval_f64_inv_r3_slow(vm: &mut Vm, vr: f64, env_id: u32) -> Result<f64, EvalFlow> {
    let mut warns = Vec::new();
    let sr = FastMath1Op::Sqrt.eval_f64(vr, &mut warns);
    if !warns.is_empty() {
        vm.flush_warnings(warns, env_id)?;
    }
    let den = RDouble::from_raw_bits(vr.to_bits()).r_mul(RDouble::from_raw_bits(sr.to_bits()));
    Ok(f64::from_bits(RDouble::ONE.r_div(den).to_bits()))
}

/// Spills inline small vectors and executes `VecAddScaledProdInPlace` on `local_slots`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `win` - Frame [`BurstFrameWindow`].
/// * `sp` - [`ScaledProdSpillSpec`] coordinates and factors.
#[cold]
#[inline(never)]
fn exec_spilled_vec_add_scaled_prod(
    vm: &mut Vm,
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    win: BurstFrameWindow,
    sp: ScaledProdSpillSpec,
) {
    let na_f64 = f64::from_bits(RDouble::NA.to_bits());
    let m_inline = stack
        .small_vecs
        .get(win.sv_base.saturating_add(sp.m_sv.index()))
        .and_then(|ms| read_inline_small_vec_f64(ms, sp.mi_1));
    spill_small_vecs_to_local_slots(plan, stack, win.slot_base, win.sv_base);
    let m_val = m_inline
        .or_else(|| {
            read_vec_f64_by_i32(
                stack
                    .local_slots
                    .get(win.slot_base.saturating_add(sp.m_slot.index()))
                    .and_then(Option::as_ref),
                sp.mi_1,
            )
        })
        .unwrap_or(na_f64);
    let cur = read_vec_f64_by_i32(
        stack
            .local_slots
            .get(win.slot_base.saturating_add(sp.slot.index()))
            .and_then(Option::as_ref),
        sp.i_1,
    )
    .unwrap_or(na_f64);
    let next = eval_unboxed_scaled_prod_acc(cur, m_val, sp.va, sp.vb, sp.negate);
    let _ = stack
        .local_slots
        .get_mut(win.slot_base.saturating_add(sp.slot.index()))
        .map(|slot_ref| write_vec_f64_by_i32_in_place(slot_ref, sp.i_1, next, &mut vm.cow_copies));
}

/// Spills inline small vectors and executes `SmallF64AxpyLocal` against `local_slots`.
///
/// # Arguments
/// * `vm` - Active [`Vm`].
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `win` - Frame [`BurstFrameWindow`].
/// * `ax` - [`AxpyStopSpec`] slots and scalar multiplier.
/// * `env_id` - Enclosing environment id.
///
/// # Returns
/// `Ok(())` when complete.
///
/// # Errors
/// Propagates arithmetic or warning handler errors.
#[cold]
#[inline(never)]
fn exec_spilled_small_axpy(
    vm: &mut Vm,
    plan: &CompiledClosurePlan,
    stack: &mut FastExecStack,
    win: BurstFrameWindow,
    ax: AxpyStopSpec,
    env_id: u32,
) -> Result<(), EvalFlow> {
    spill_small_vecs_to_local_slots(plan, stack, win.slot_base, win.sv_base);
    let fslots = frame_slots_mut(&mut stack.local_slots, win.slot_base, win.slot_len);
    if !exec_small_f64_axpy_slots(
        fslots,
        ax.dst_slot,
        ax.x_slot,
        ax.av,
        ax.y_slot,
        ax.negate_term,
    ) {
        let slots = frame_slots(&stack.local_slots, win.slot_base, win.slot_len);
        let xv = read_local_or_enclosing(vm, slots, ax.x_slot, plan, env_id)?;
        let yv = read_local_or_enclosing(vm, slots, ax.y_slot, plan, env_id)?;
        let aval = RVal::scalar_dbl(RDouble::from_raw_bits(ax.av.to_bits()));
        let mut warns = Vec::new();
        let scaled = eval_binary_arith_owned("*", aval, yv, &mut warns)?;
        let add_op = if ax.negate_term { "-" } else { "+" };
        let comb = eval_binary_arith_owned(add_op, xv, scaled, &mut warns);
        let res = finish_op_with_warns(vm, comb, warns, env_id)?;
        set_slice_at(
            &mut stack.local_slots,
            win.slot_base.saturating_add(ax.dst_slot.index()),
            Some(res),
        );
    }
    let _ = ax
        .dst
        .and_then(|d| {
            stack
                .local_slots
                .get(win.slot_base.saturating_add(ax.dst_slot.index()))
                .cloned()
                .flatten()
                .map(|v| (d, v))
        })
        .map(|(d, v)| set_reg_at(&mut stack.virt_regs, win.reg_base, d, v));
    Ok(())
}
