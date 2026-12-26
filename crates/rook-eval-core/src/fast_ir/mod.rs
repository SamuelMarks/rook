// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Bytecode closure plan IR, `FastExecStack`, and guarded `base` primitive registry (`rook-eval-core::fast_ir`).

/// Strongly-typed epoch, slot, register, upvalue, and PIC index newtypes.
///
pub mod indices;
/// Register-bytecode instruction set (`FastRegOp`) and loop/call payloads.
///
pub mod opcodes;
/// Unboxed scalar (`f64`/`i32`/`bool`) registers, small-vector SROA slots, and `i32` self-recursion IR.
///
pub mod scalar_ir;

pub use indices::{
    BaseGuardEpoch, ClosurePurityTier, LocalSlotIdx, PicSlotIdx, RegIdx, UpvalueIdx, UpvalueSlot,
};
pub use opcodes::{
    ElementalKernelOp, FastArithKind, FastCmpKind, FastRegOp, FastUnaryKind, MandelbrotLoopPayload,
    NativeCallPayload, SelfCallPayload,
};
pub use scalar_ir::{
    BoolRegIdx, F64RegIdx, FastMath1Op, I32ArithKind, I32RegIdx, I32SelfOp, MAX_SMALL_F64_VEC_LEN,
    SlotStaticRep, SlotStoragePlan, SmallF64Slot, SmallVecSlotIdx, UnboxedI32SelfProgram,
    UnboxedSlotSync, literal_finite_i32, literal_scalar_f64,
};

use crate::oop::PicTable;
use crate::value::RVal;
use crate::vm::EnvGenId;

/// Saved caller activation metadata for an in-stack [`FastRegOp::SelfCall`] frame.
#[derive(Debug, Clone)]
pub struct SelfCallFrame {
    /// Caller resume instruction offset.
    pub return_pc: u32,
    /// Caller destination register receiving the return value.
    pub dst_reg: RegIdx,
    /// Caller base offset inside [`FastExecStack::local_slots`].
    pub prev_slot_base: usize,
    /// Caller base offset inside [`FastExecStack::virt_regs`].
    pub prev_reg_base: usize,
    /// Caller base offset inside [`FastExecStack::f64_regs`].
    pub prev_f64_base: usize,
    /// Caller base offset inside [`FastExecStack::i32_regs`].
    pub prev_i32_base: usize,
    /// Caller base offset inside [`FastExecStack::bool_regs`].
    pub prev_bool_base: usize,
    /// Caller base offset inside [`FastExecStack::small_vecs`].
    pub prev_sv_base: usize,
    /// Caller `for_stack` depth prior to the self-call.
    pub prev_for_depth: usize,
    /// Caller `last_vis` flag prior to the self-call.
    pub prev_vis: bool,
    /// Synthetic call expression `(sym)(raw_args...)` used only if shadow `CallFrame` materialization occurs.
    pub call_expr: RVal,
}

/// Reusable contiguous activation slab for [`CompiledClosurePlan`] calls, eliminating per-call
/// heap `Vec` allocations across deep recursive closure executions.
#[derive(Debug, Clone, Default)]
pub struct FastExecStack {
    /// Contiguous local-variable slot slab sliced across active frames.
    pub local_slots: Vec<Option<RVal>>,
    /// Contiguous virtual-register slab sliced across active frames.
    pub virt_regs: Vec<RVal>,
    /// Contiguous unboxed `f64` scalar register slab sliced across active frames.
    pub f64_regs: Vec<f64>,
    /// Contiguous unboxed `i32` scalar register slab sliced across active frames.
    pub i32_regs: Vec<i32>,
    /// Contiguous unboxed `bool` guard register slab sliced across active frames.
    pub bool_regs: Vec<bool>,
    /// Contiguous inline [`SmallF64Slot`] vector slab sliced across active frames.
    pub small_vecs: Vec<SmallF64Slot>,
    /// Active self-recursive caller return records.
    pub self_frames: Vec<SelfCallFrame>,
}

impl FastExecStack {
    /// Clears all active slots, virtual/unboxed registers, and self-call frames while retaining heap capacity.
    pub fn clear(&mut self) {
        self.local_slots.clear();
        self.virt_regs.clear();
        self.f64_regs.clear();
        self.i32_regs.clear();
        self.bool_regs.clear();
        self.small_vecs.clear();
        self.self_frames.clear();
    }
}

/// Pre-compiled flat register bytecode plan attached to an eligible [`crate::value::ClosureVal`].
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledClosurePlan {
    /// `BaseGuardEpoch` captured when this plan was compiled or last re-validated.
    pub compiled_epoch: BaseGuardEpoch,
    /// Generational [`EnvGenId`] of the closure's enclosing lexical environment.
    pub enclosing_env: EnvGenId,
    /// Optional `.GlobalEnv` binding name enabling [`FastRegOp::SelfCall`] / [`FastRegOp::TailSelfCall`].
    pub self_name: Option<String>,
    /// Ordered local slot names (`0..param_count` are formals, `param_count..` are assigned locals).
    pub slot_names: Vec<String>,
    /// Generational upvalue capture descriptors referenced by `LoadUpvalue` / `StoreUpvalue`.
    pub upvalues: Vec<UpvalueSlot>,
    /// Guarded `base` operator/primitive names assumed unshadowed by this bytecode plan.
    pub guarded_syms: Vec<String>,
    /// Per-call-site 4-way S3/S4 polymorphic inline caches indexed by [`PicSlotIdx`].
    pub pics: PicTable,
    /// Number of formal parameters (`0..=slot_names.len()`).
    pub param_count: usize,
    /// Total boxed virtual registers required during execution.
    pub reg_count: usize,
    /// Total unboxed `f64` registers required per activation frame.
    pub f64_reg_count: usize,
    /// Total unboxed `i32` registers required per activation frame.
    pub i32_reg_count: usize,
    /// Total unboxed `bool` registers required per activation frame.
    pub bool_reg_count: usize,
    /// Total inline [`SmallF64Slot`] entries required per activation frame.
    pub small_vec_count: usize,
    /// Unmutated formal parameters unboxed once at frame entry (`(formal_slot, f64_reg, valid_bool_reg)`).
    pub entry_f64_formals: Vec<(LocalSlotIdx, F64RegIdx, BoolRegIdx)>,
    /// Mapping of unboxed local slots to their backing unboxed registers.
    pub slot_unboxed_sync: Vec<(LocalSlotIdx, UnboxedSlotSync)>,
    /// Optional zero-allocation unboxed `i32` self-recursion program (`fib(28L)`).
    pub unboxed_self_prog: Option<UnboxedI32SelfProgram>,
    /// Constant literal pool.
    pub consts: Vec<RVal>,
    /// Interned symbol/builtin name pool.
    pub symbols: Vec<String>,
    /// Flat bytecode instruction stream.
    pub ops: Vec<FastRegOp>,
}

/// Returns `true` when `name` is a guarded `base` operator or primitive whose shadowing must
/// bump [`BaseGuardEpoch`] and deoptimize [`CompiledClosurePlan`]s.
///
/// # Arguments
/// * `name` - Binding symbol name.
///
/// # Returns
/// `true` iff `name` is a guarded `base` primitive or operator.
#[must_use]
pub fn is_guarded_base_primitive(name: &str) -> bool {
    matches!(
        name,
        "+" | "-"
            | "*"
            | "/"
            | "%%"
            | "%/%"
            | "^"
            | "=="
            | "!="
            | "<"
            | "<="
            | ">"
            | ">="
            | "&"
            | "|"
            | "!"
            | ":"
            | "["
            | "[["
            | "[<-"
            | "[[<-"
            | "$"
            | "$<-"
            | "%*%"
            | "%|%"
            | "%||%"
            | "c"
            | "list"
            | "sum"
            | "mean"
            | "sqrt"
            | "abs"
            | "sin"
            | "cos"
            | "floor"
            | "ceiling"
            | "trunc"
            | "round"
            | "min"
            | "max"
            | "all"
            | "any"
            | "length"
            | "numeric"
            | "double"
            | "integer"
            | "logical"
            | "rep"
            | "seq"
            | "seq.int"
            | "seq_len"
            | "as.numeric"
            | "as.double"
            | "as.integer"
            | "as.logical"
            | "is.na"
            | "is.nan"
            | "sort"
            | "attr"
            | "unclass"
            | "structure"
            | "inherits"
            | "exists"
            | "invisible"
            | "matrix"
            | "diag"
            | "crossprod"
            | "solve"
            | "qr"
            | "qr.Q"
            | "qr.R"
            | "det"
            | ".rook_cow_copies"
            | ".rook_is_compact_seq"
            | ".RookCall"
            | ".Call"
            | ".External"
            | ".C"
            | ".Fortran"
            | "dyn.load"
            | "dyn.unload"
            | "is.loaded"
            | "getLoadedDLLs"
            | "getDLLRegisteredRoutines"
    )
}
