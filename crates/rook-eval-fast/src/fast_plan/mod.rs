// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Epoch-guarded register bytecode closure plans, 4-way PIC dispatch, and indexed frame slots.

/// Expression, arithmetic, subsetting, assignment, and closure-plan lowering entrypoints.
///
pub mod compiler_expr;

/// Loop (`for`/`while`/`repeat`), Mandelbrot recurrence, elemental fusion, and self-call lowering.
///
pub mod compiler_loops;

/// Unboxed scalar (`f64`/`i32`) and inline `SmallF64Slot` SROA lowering helpers on `PlanBuilder`.
///
mod compiler_sroa;

/// Closure purity scanner, lexical upvalue resolver, and strict/eager argument helpers.
///
pub mod eligibility;

/// Strongly-typed epoch, slot, virtual-register, upvalue, and PIC index newtypes.
///
pub mod indices;

/// Tight slice-pinned unboxed scalar/SROA burst interpreter and spilled small-vector fallbacks.
///
mod interp_burst;

/// Exhaustive 58-variant `FastRegOp` instruction dispatcher for `exec_fast_plan`.
///
mod interp_dispatch;

/// Pooled `FastExecStack`, `SelfCallFrame`, and register bytecode execution loop.
///
pub mod interp_exec;

/// Elemental SIMD vector kernels, Mandelbrot/CountLe loops, and shadow parent-frame materializer.
///
pub mod interp_kernels;

/// Typed boxed data, arithmetic, subsetting, branch, and call opcode steppers.
///
mod interp_ops;

/// Typed unboxed scalar, SROA small-vector, self-call, and return opcode steppers.
///
mod interp_ops_scalar;

/// Register-bytecode instruction set (`FastRegOp`) and fused loop/call payloads.
///
pub mod opcodes;

/// Polymorphic inline cache (`PIC`), `BaseGuardEpoch` revalidation, and S3/S4 fast dispatch.
///
pub mod pic_s3;

pub use crate::fast_scalar::{
    BoolRegIdx, F64RegIdx, FastMath1Op, I32ArithKind, I32RegIdx, I32SelfOp, SlotStaticRep,
    SmallF64Slot, SmallVecSlotIdx, UnboxedI32SelfProgram, UnboxedSlotSync,
};
pub use compiler_expr::{
    FullPlanCompileReq, compile_closure_plan, compile_closure_plan_for_env,
    compile_closure_plan_full, compile_closure_plan_with_kernels, compile_closure_plan_with_name,
};
pub use compiler_loops::{
    eval_compile_time_i32_expr, try_upgrade_self_plan, try_upgrade_self_plan_with_kernels,
};
pub use eligibility::{
    MAX_FAST_PLAN_SLOTS, classify_closure_purity, collect_free_upvalue_names,
    eval_verified_eager_arg, is_any_guarded_sym_shadowed, is_eager_safe_raw_arg, match_strict_args,
    resolve_lexical_upvalues, try_eval_pure_call_arg,
};
pub use indices::{
    BaseGuardEpoch, ClosurePurityTier, LocalSlotIdx, PicSlotIdx, RegIdx, UpvalueIdx, UpvalueSlot,
};
pub use interp_exec::exec_fast_plan;
pub use opcodes::{
    ElementalKernelOp, FastArithKind, FastCmpKind, FastRegOp, FastUnaryKind, MandelbrotLoopPayload,
    NativeCallPayload, SelfCallPayload,
};
pub use pic_s3::{
    can_enter_fast_plan, eval_fast_dollar, resolve_or_recompile_fast_plan,
    upgrade_closure_fast_plan_in_place,
};
pub use rook_eval_core::fast_ir::{
    CompiledClosurePlan, FastExecStack, SelfCallFrame, is_guarded_base_primitive,
};

use crate::fast_scalar::unwrap_parens;
use eligibility::sym_str;
use rook_eval_core::value::RVal;
use rook_eval_core::vm::EnvGenId;
use std::collections::{BTreeMap, BTreeSet};

/// Active loop patch context during [`PlanBuilder`] bytecode lowering.
pub(super) struct LoopPatchCtx {
    /// `for_stack` depth at loop entry (used to pop inner `for` iterators on `break`).
    pub(super) for_depth_on_entry: u16,
    /// `next` target instruction offset (`Some(pc)` for `while`/`repeat`, `None` for `for`).
    pub(super) continue_target: Option<u32>,
    /// Instruction indices of forward `Jump`s emitted for `next`.
    pub(super) next_jumps: Vec<usize>,
    /// Instruction indices of forward `Jump`s emitted for `break`.
    pub(super) break_jumps: Vec<usize>,
}

/// Deferred cold fallback stub emitted after `Return` for guarded `SmallF64AxpyLocal` instructions.
pub(super) struct DeferredAxpyStub {
    /// Instruction index of the guarded `SmallF64AxpyLocal` op.
    pub(super) axpy_inst_idx: usize,
    /// Target local variable slot.
    pub(super) slot: LocalSlotIdx,
    /// Target local variable name.
    pub(super) var_name: String,
    /// Original RHS expression (`x +/- alpha * y`).
    pub(super) rhs: RVal,
    /// Optional output register when assignment value is consumed.
    pub(super) dst: Option<RegIdx>,
    /// Instruction PC immediately following the guarded `SmallF64AxpyLocal` op.
    pub(super) resume_pc: u32,
}

/// Infallible bytecode builder lowering a pre-validated `(params, body)` pair into [`FastRegOp`]s.
pub(super) struct PlanBuilder {
    /// Root closure body expression (used to check post-loop variable liveness).
    pub(super) closure_body: RVal,
    /// Generational [`EnvGenId`] of the closure's enclosing lexical scope.
    pub(super) enclosing_env: EnvGenId,
    /// Pre-resolved lexical upvalue environment hints (`symbol_name -> target_env_gen`).
    pub(super) upvalue_env_hints: BTreeMap<String, EnvGenId>,
    /// Interned generational upvalue capture table.
    pub(super) upvalues: Vec<UpvalueSlot>,
    /// Optional `.GlobalEnv` self-binding symbol for direct recursive calls.
    pub(super) self_name: Option<String>,
    /// Registered `.GlobalEnv` native `@rook_fn_*` kernel `(KernelId, arity)` descriptors.
    pub(super) known_kernels: BTreeMap<String, (rook_rt_core::KernelId, u16)>,
    /// Ordered local variable names (`0..param_count` are formals).
    pub(super) slot_names: Vec<String>,
    /// Inferred static representation per local slot (`0..slot_names.len()`).
    pub(super) slot_reps: Vec<SlotStaticRep>,
    /// Formal parameter slots never mutated inside the closure body.
    pub(super) unmutated_formals: BTreeSet<LocalSlotIdx>,
    /// Entry-cached formal `f64` guards `(formal_slot, f64_reg, bool_reg)`.
    pub(super) entry_f64_formals: Vec<(LocalSlotIdx, F64RegIdx, BoolRegIdx)>,
    /// Compile-time constant `i32` values bound during small-trip `for` loop unrolling (`<= 4`).
    pub(super) const_i32_bindings: BTreeMap<LocalSlotIdx, i32>,
    /// Number of dedicated `f64` registers reserved for `UnboxedF64` local slots.
    pub(super) reserved_f64_regs: u16,
    /// Formal parameter count.
    pub(super) param_count: usize,
    /// Next boxed virtual register id (`0` reserved as unused sink register).
    pub(super) next_reg: u16,
    /// Next unboxed `f64` scalar register id.
    pub(super) next_f64_reg: u16,
    /// Next unboxed `i32` scalar register id.
    pub(super) next_i32_reg: u16,
    /// Next unboxed `bool` guard register id.
    pub(super) next_bool_reg: u16,
    /// Next 4-way S3/S4 call-site PIC index.
    pub(super) next_pic_slot: u16,
    /// Constant pool.
    pub(super) consts: Vec<RVal>,
    /// Interned symbol/builtin name pool.
    pub(super) symbols: Vec<String>,
    /// Emitted bytecode instructions.
    pub(super) ops: Vec<FastRegOp>,
    /// Cold AXPY deopt stubs emitted after the main `Return` instruction.
    pub(super) deferred_axpy_stubs: Vec<DeferredAxpyStub>,
    /// Active enclosing loop contexts for `break` / `next`.
    pub(super) loop_stack: Vec<LoopPatchCtx>,
    /// Current nesting depth of active `for` iterators.
    pub(super) active_for_depth: u16,
}

/// Returns the argument slice of `expr` (after stripping parentheses) when `expr` is an [`RVal::Call`].
///
/// # Arguments
/// * `expr` - Candidate call expression.
///
/// # Returns
/// Slice of `(Option<String>, RVal)` arguments, or `&[]`.
#[must_use]
pub fn call_args_slice(expr: &RVal) -> &[(Option<String>, RVal)] {
    if let RVal::Call(lc) = unwrap_parens(expr) {
        &lc.args
    } else {
        &[]
    }
}

/// Matches a 1-argument untagged call `op(a0)` (stripping outer `(` wrappers).
///
/// # Arguments
/// * `expr` - Candidate unary call expression.
/// * `op` - Required operator or function head symbol.
///
/// # Returns
/// `Some(a0)` when matched, otherwise `None`.
pub(super) fn as_unary_call<'a>(expr: &'a RVal, op: &str) -> Option<&'a RVal> {
    let RVal::Call(lc) = unwrap_parens(expr) else {
        return None;
    };
    if sym_str(&lc.head) != op {
        return None;
    }
    let [(None, a0)] = lc.args.as_slice() else {
        return None;
    };
    Some(a0)
}

/// Matches a 2-argument untagged call `op(a0, a1)` (stripping outer `(` wrappers).
///
/// # Arguments
/// * `expr` - Candidate binary call expression.
/// * `op` - Required operator or function head symbol.
///
/// # Returns
/// `Some((a0, a1))` when matched, otherwise `None`.
pub(super) fn as_binary_call<'a>(expr: &'a RVal, op: &str) -> Option<(&'a RVal, &'a RVal)> {
    let RVal::Call(lc) = unwrap_parens(expr) else {
        return None;
    };
    if sym_str(&lc.head) != op {
        return None;
    }
    let [(None, a0), (None, a1)] = lc.args.as_slice() else {
        return None;
    };
    Some((a0, a1))
}

/// Matches `x * x` returning `Some(x)`.
///
/// # Arguments
/// * `expr` - Candidate square expression.
///
/// # Returns
/// `Some(x)` when `expr` is `x * x`.
pub(super) fn extract_self_square(expr: &RVal) -> Option<&RVal> {
    let (l, r) = as_binary_call(expr, "*")?;
    (l == r).then_some(l)
}

/// Extracts `(lhs_symbol_name, rhs_expr)` from a `<-` / `=` / `:=` assignment expression.
///
/// # Arguments
/// * `stmt` - Candidate assignment statement.
///
/// # Returns
/// `Some((lhs_name, rhs_expr))` when `stmt` assigns directly to a symbol.
pub(super) fn as_assign_pair(stmt: &RVal) -> Option<(&str, &RVal)> {
    let RVal::Call(lc) = unwrap_parens(stmt) else {
        return None;
    };
    if !matches!(sym_str(&lc.head), "<-" | ":=" | "=") {
        return None;
    }
    let [(_, RVal::Symbol(lhs)), (_, rhs)] = lc.args.as_slice() else {
        return None;
    };
    Some((lhs.as_str(), rhs))
}

/// Rewrites the destination register of an unboxed `f64`-producing instruction from `old_dst` to `new_dst`.
///
/// # Arguments
/// * `op` - Last emitted [`FastRegOp`].
/// * `old_dst` - Temporary destination register to replace.
/// * `new_dst` - Target slot `f64` register.
///
/// # Returns
/// `true` when `op` wrote `old_dst` and was updated in place.
pub fn rewrite_f64_dst(op: &mut FastRegOp, old_dst: F64RegIdx, new_dst: F64RegIdx) -> bool {
    let dst_slot = match op {
        FastRegOp::LoadConstF64 { dst, .. }
        | FastRegOp::F64UnaryNeg { dst, .. }
        | FastRegOp::F64Arith { dst, .. }
        | FastRegOp::F64Fma { dst, .. }
        | FastRegOp::F64Math1 { dst, .. }
        | FastRegOp::F64SumSq3Eps { dst, .. }
        | FastRegOp::F64InvR3 { dst, .. }
        | FastRegOp::VecGetF64ByI32 { dst, .. }
        | FastRegOp::VecSubPairF64 { dst, .. } => Some(dst),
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
        | FastRegOp::TailSelfCall { .. }
        | FastRegOp::Return { .. }
        | FastRegOp::LoadConstI32 { .. }
        | FastRegOp::MoveF64 { .. }
        | FastRegOp::MoveI32 { .. }
        | FastRegOp::I32AddImm { .. }
        | FastRegOp::ForIntRangeInit { .. }
        | FastRegOp::ForIntRangeStep { .. }
        | FastRegOp::BoxF64 { .. }
        | FastRegOp::BoxI32 { .. }
        | FastRegOp::BoxSmallF64Vec { .. }
        | FastRegOp::UnboxF64Guard { .. }
        | FastRegOp::ResetZeroSmallF64Vec { .. }
        | FastRegOp::ConstructSmallF64Vec { .. }
        | FastRegOp::VecSetF64ByI32InPlace { .. }
        | FastRegOp::VecAddScaledProdInPlace { .. }
        | FastRegOp::SmallF64AxpyLocal { .. } => None,
    };
    if let Some(dst) = dst_slot
        && *dst == old_dst
    {
        *dst = new_dst;
        true
    } else {
        false
    }
}
