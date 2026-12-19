// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Epoch-guarded register bytecode closure plans and indexed frame slots (`rook-eval::fast_plan`).
//!
//! Compiles eligible NSE-free R closures into flat [`crate::fast_plan::CompiledClosurePlan`]
//! instruction arrays operating over contiguous indexed local slots (`Vec<Option<RVal>>`) and
//! virtual registers (`Vec<RVal>`). Eliminates per-iteration [`std::collections::BTreeMap`] string
//! lookups, `PromiseEntry` allocations on pure actuals, intermediate vector allocations (via
//! `TakeLocal` and fused [`crate::fast_plan::ElementalKernelOp::Fma`]), and `for`-loop scalar counter boxing.

use crate::arith::{
    TernaryF64Op, eval_binary_arith_owned, eval_count_le_f64_fast,
    eval_mandelbrot_recurrence_in_place, eval_relational, eval_sum_sq2_owned,
    eval_ternary_f64_owned, eval_unary_op, eval_vec_logic,
};
use crate::coerce::{to_lgl_vec, to_list_elems};
pub use crate::fast_scalar::{
    BoolRegIdx, F64RegIdx, FastMath1Op, I32ArithKind, I32RegIdx, I32SelfOp, SlotStaticRep,
    SmallF64Slot, SmallVecSlotIdx, UnboxedI32SelfProgram, UnboxedSlotSync,
};
use crate::fast_scalar::{
    classify_closure_slots, compile_unboxed_i32_self_program, eval_unboxed_f64_arith,
    eval_unboxed_f64_fma, eval_unboxed_f64_neg, eval_unboxed_f64_sub, eval_unboxed_i32_add_imm,
    eval_unboxed_scaled_prod_acc, eval_unboxed_sum_sq3_eps, exec_inline_small_axpy,
    exec_small_f64_axpy_slots, literal_finite_i32, literal_scalar_f64, match_small_axpy_reps,
    read_inline_small_vec_f64, read_vec_f64_by_i32, set_slice_at,
    try_exec_unboxed_i32_self_program, unwrap_parens, write_inline_small_vec_f64,
    write_vec_f64_by_i32_in_place,
};
use crate::oop::{ClassSignatureId, PicGenericKind, PicTable, S3PicEntry};
use crate::subset::{
    apply_subassign_double, apply_subassign_single, eval_subset_double, eval_subset_single,
    match_name_index, vec_gather_contiguous_int_fast, vec_get_scalar_fast, vec_set_scalar_fast,
};
use crate::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, FormalSpec,
    LangCall, RAttrs, RVal, rt_err,
};
use crate::vm::{CallFrame, EnvGenId, HandlerEntry, S3ActiveContext, VarSlot, Vm};
use rook_core::{RDouble, RInteger, RLogical};
use rook_error::RookError;
use rook_rt::CompactSeqDesc;
use std::rc::Rc;

/// Monotonic speculative epoch incremented whenever a guarded `base` operator or primitive is
/// shadowed in `.GlobalEnv` or a lexical parent frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct BaseGuardEpoch(
    /// Raw monotonic 64-bit guard epoch counter.
    u64,
);

impl BaseGuardEpoch {
    /// Initial unshadowed `base` guard epoch (`0`).
    pub const INITIAL: Self = Self(0);

    /// Wraps a raw `u64` epoch value.
    ///
    /// # Arguments
    /// * `raw` - Raw epoch counter.
    ///
    /// # Returns
    /// Typed [`BaseGuardEpoch`].
    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// Returns the raw `u64` epoch value.
    ///
    /// # Returns
    /// Raw epoch counter.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Increments this epoch saturatingly by `1` to invalidate speculative plans.
    pub const fn bump(&mut self) {
        self.0 = self.0.saturating_add(1);
    }
}

/// Validated 16-bit index into a closure's contiguous local variable slot array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct LocalSlotIdx(
    /// Raw zero-based 16-bit local slot index.
    u16,
);

impl LocalSlotIdx {
    /// Wraps a raw `u16` local slot index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based slot index.
    ///
    /// # Returns
    /// Typed [`LocalSlotIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit virtual register index inside a [`CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct RegIdx(
    /// Raw zero-based 16-bit virtual register index.
    u16,
);

impl RegIdx {
    /// Wraps a raw `u16` virtual register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based virtual register index.
    ///
    /// # Returns
    /// Typed [`RegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
    ///
    /// # Returns
    /// Zero-based `u16` register index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this register index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into [`CompiledClosurePlan::upvalues`] for captured lexical variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct UpvalueIdx(
    /// Raw zero-based 16-bit upvalue descriptor index.
    u16,
);

impl UpvalueIdx {
    /// Wraps a raw `u16` upvalue slot index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based upvalue index.
    ///
    /// # Returns
    /// Typed [`UpvalueIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` upvalue index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this upvalue index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Validated 16-bit index into [`CompiledClosurePlan::pics`] for 4-way S3/S4 generic call sites.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct PicSlotIdx(
    /// Raw zero-based 16-bit call-site PIC index.
    u16,
);

impl PicSlotIdx {
    /// Wraps a raw `u16` PIC call-site index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based PIC index.
    ///
    /// # Returns
    /// Typed [`PicSlotIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` PIC index.
    ///
    /// # Returns
    /// Zero-based `u16` index.
    #[must_use]
    pub const fn raw(self) -> u16 {
        self.0
    }

    /// Converts this PIC index into `usize` without `as` casts.
    ///
    /// # Returns
    /// Zero-based `usize` index.
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// Generational lexical upvalue capture descriptor stored on [`CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpvalueSlot {
    /// Generational handle of the lexical [`crate::vm::EnvSlot`] expected to own this upvalue.
    pub env_gen: EnvGenId,
    /// Symbol name index inside [`CompiledClosurePlan::symbols`].
    pub sym_idx: u16,
}

/// Static eligibility classification determining whether an R closure can execute via [`CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosurePurityTier {
    /// Closure body is free of NSE, frame-escaping inner closures, and variadic/default formals.
    EligibleFastPlan,
    /// Closure requires dynamic [`EnvSlot`](crate::vm::EnvSlot) + [`CallFrame`] AST evaluation.
    DynamicFallbackOnly,
}

/// Fused elemental vector kernel opcodes executed inside [`CompiledClosurePlan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElementalKernelOp {
    /// Fused single-pass multiply-add (`a * b + c` via `f64::mul_add` with in-place reuse).
    Fma,
    /// Fused single-pass multiply-subtract (`a * b - c` with in-place reuse).
    Fms,
    /// Fused single-pass subtract-add (`(a - b) + c` with in-place reuse).
    SubAdd,
    /// Fused single-pass scaled multiply-add (`(scale * a) * b + c` with in-place reuse).
    ScaledMulAdd {
        /// Raw IEEE-754 `u64` bits of the constant scalar multiplier.
        scale_bits: u64,
    },
    /// Fused single-pass sum of two squares (`a * a + b * b` with in-place reuse).
    SumSq2,
}

/// Binary arithmetic opcode inside [`FastRegOp::BinArith`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastArithKind {
    /// `+` addition.
    Add,
    /// `-` subtraction.
    Sub,
    /// `*` multiplication.
    Mul,
    /// `/` IEEE-754 division.
    Div,
    /// `^` exponentiation.
    Pow,
    /// `%%` R floored modulo.
    Mod,
    /// `%/%` R floored integer division.
    IntDiv,
}

impl FastArithKind {
    /// Parses an arithmetic operator spelling into [`FastArithKind`].
    ///
    /// # Arguments
    /// * `op` - Operator symbol text.
    ///
    /// # Returns
    /// `Some(FastArithKind)` for binary arithmetic operators, else `None`.
    #[must_use]
    pub fn from_op_str(op: &str) -> Option<Self> {
        match op {
            "+" => Some(Self::Add),
            "-" => Some(Self::Sub),
            "*" => Some(Self::Mul),
            "/" => Some(Self::Div),
            "^" => Some(Self::Pow),
            "%%" => Some(Self::Mod),
            "%/%" => Some(Self::IntDiv),
            _ => None,
        }
    }

    /// Returns the canonical R operator spelling.
    ///
    /// # Returns
    /// Static operator string.
    #[must_use]
    pub const fn as_op_str(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Pow => "^",
            Self::Mod => "%%",
            Self::IntDiv => "%/%",
        }
    }
}

/// Relational comparison opcode inside [`FastRegOp::Cmp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastCmpKind {
    /// `==` equality.
    Eq,
    /// `!=` inequality.
    Ne,
    /// `<` less-than.
    Lt,
    /// `<=` less-or-equal.
    Le,
    /// `>` greater-than.
    Gt,
    /// `>=` greater-or-equal.
    Ge,
}

impl FastCmpKind {
    /// Parses a relational operator spelling into [`FastCmpKind`].
    ///
    /// # Arguments
    /// * `op` - Operator symbol text.
    ///
    /// # Returns
    /// `Some(FastCmpKind)` for relational operators, else `None`.
    #[must_use]
    pub fn from_op_str(op: &str) -> Option<Self> {
        match op {
            "==" => Some(Self::Eq),
            "!=" => Some(Self::Ne),
            "<" => Some(Self::Lt),
            "<=" => Some(Self::Le),
            ">" => Some(Self::Gt),
            ">=" => Some(Self::Ge),
            _ => None,
        }
    }

    /// Returns the canonical R relational operator spelling.
    ///
    /// # Returns
    /// Static operator string.
    #[must_use]
    pub const fn as_op_str(self) -> &'static str {
        match self {
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
        }
    }
}

/// Unary arithmetic / logical opcode inside [`FastRegOp::Unary`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastUnaryKind {
    /// Unary `+x`.
    Plus,
    /// Unary `-x`.
    Neg,
    /// Logical `!x`.
    Not,
}

impl FastUnaryKind {
    /// Parses a unary operator spelling into [`FastUnaryKind`].
    ///
    /// # Arguments
    /// * `op` - Operator symbol text.
    ///
    /// # Returns
    /// `Some(FastUnaryKind)` for unary `+`, `-`, or `!`, else `None`.
    #[must_use]
    pub fn from_op_str(op: &str) -> Option<Self> {
        match op {
            "+" => Some(Self::Plus),
            "-" => Some(Self::Neg),
            "!" => Some(Self::Not),
            _ => None,
        }
    }

    /// Returns the canonical R unary operator spelling.
    ///
    /// # Returns
    /// Static operator string.
    #[must_use]
    pub const fn as_op_str(self) -> &'static str {
        match self {
            Self::Plus => "+",
            Self::Neg => "-",
            Self::Not => "!",
        }
    }
}

/// Heap-allocated cold fallback metadata for [`FastRegOp::SelfCall`] and [`FastRegOp::TailSelfCall`],
/// keeping `size_of::<FastRegOp>()` compact (`<= 24` bytes) inside L1 cache.
#[derive(Debug, Clone, PartialEq)]
pub struct SelfCallPayload {
    /// Callee symbol index in `symbols`.
    pub sym_idx: u16,
    /// Evaluated positional argument registers matching `0..param_count`.
    pub arg_regs: Box<[RegIdx]>,
    /// Original `(optional_tag, raw_expr)` arguments used if the self-binding was shadowed.
    pub raw_args: Box<[(Option<String>, RVal)]>,
}

/// Boxed payload for [`FastRegOp::CallNativeKernel`] carrying pre-evaluated register arguments
/// and fallback AST actuals for transparent deoptimization.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeCallPayload {
    /// Registered native [`rook_rt::KernelId`].
    pub kernel_id: rook_rt::KernelId,
    /// Callee symbol index in `symbols`.
    pub sym_idx: u16,
    /// Evaluated positional argument registers (`0..arity`).
    pub arg_regs: Box<[RegIdx]>,
    /// Original `(optional_tag, raw_expr)` arguments used on deoptimization.
    pub raw_args: Box<[(Option<String>, RVal)]>,
}

/// Boxed payload for [`FastRegOp::MandelbrotRecurrenceLoop`] fusing coupled 2-D vector recurrences
/// (`zr2 <- zr * zr; zi2 <- zi * zi; zi <- scale * zr * zi + ci; zr <- zr2 - zi2 + cr`) in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MandelbrotLoopPayload {
    /// Register holding the upper bound `max_iter` of `1L:max_iter`.
    pub max_iter_reg: RegIdx,
    /// Induction variable slot (`step`), updated to `max_iter` on completion.
    pub iv_slot: LocalSlotIdx,
    /// Mutable `zr` vector local slot.
    pub zr_slot: LocalSlotIdx,
    /// Mutable `zi` vector local slot.
    pub zi_slot: LocalSlotIdx,
    /// Read-only `cr` vector local slot.
    pub cr_slot: LocalSlotIdx,
    /// Read-only `ci` vector local slot.
    pub ci_slot: LocalSlotIdx,
    /// Raw IEEE-754 `u64` bits of the scalar multiplier (`2.0`).
    pub scale_bits: u64,
    /// Instruction offset of the standard loop fallback when runtime guards fail.
    pub fallback_pc: u32,
}

/// Flat register-based bytecode instruction inside a [`CompiledClosurePlan`].
#[derive(Debug, Clone, PartialEq)]
pub enum FastRegOp {
    /// Loads `consts[const_idx]` into `dst` and sets `last_vis = visible`.
    LoadConst {
        /// Destination virtual register.
        dst: RegIdx,
        /// Constant pool index.
        const_idx: u16,
        /// Resulting visibility flag.
        visible: bool,
    },
    /// Moves `regs[src]` into `regs[dst]` and sets `last_vis = visible`.
    MoveReg {
        /// Destination virtual register.
        dst: RegIdx,
        /// Source virtual register.
        src: RegIdx,
        /// Resulting visibility flag.
        visible: bool,
    },
    /// Loads `slots[slot]` (falling back to lexical parent lookup if still unbound) into `dst`.
    LoadLocal {
        /// Destination virtual register.
        dst: RegIdx,
        /// Local variable slot index.
        slot: LocalSlotIdx,
    },
    /// Moves `slots[slot]` out by ownership (`Rc::strong_count == 1`) into `dst` for self-updating ops.
    TakeLocal {
        /// Destination virtual register.
        dst: RegIdx,
        /// Local variable slot index.
        slot: LocalSlotIdx,
    },
    /// Resolves free lexical variable `symbols[sym_idx]` in `cl.env_id` into `dst`.
    LoadFree {
        /// Destination virtual register.
        dst: RegIdx,
        /// Symbol pool index.
        sym_idx: u16,
    },
    /// Loads a captured lexical upvalue via generational [`UpvalueSlot`] `upval` into `dst`.
    LoadUpvalue {
        /// Destination virtual register.
        dst: RegIdx,
        /// Captured upvalue descriptor index.
        upval: UpvalueIdx,
    },
    /// Mutates a captured lexical upvalue (`var <<- rhs`) via generational [`UpvalueSlot`] `upval`.
    StoreUpvalue {
        /// Captured upvalue descriptor index.
        upval: UpvalueIdx,
        /// Source value register.
        src: RegIdx,
        /// Optional destination register when `<<-` appears in value position.
        dst: Option<RegIdx>,
    },
    /// Stores `regs[src]` into `slots[slot]` (copying to `dst` only when assignment result is read).
    StoreLocal {
        /// Target local variable slot index.
        slot: LocalSlotIdx,
        /// Source value register.
        src: RegIdx,
        /// Optional destination register when assignment appears in value position.
        dst: Option<RegIdx>,
    },
    /// Evaluates unary `+`, `-`, or `!`.
    Unary {
        /// Destination virtual register.
        dst: RegIdx,
        /// Unary operator kind.
        kind: FastUnaryKind,
        /// Operand register.
        src: RegIdx,
    },
    /// Evaluates binary arithmetic with S3 `Ops` check and `Rc::get_mut` in-place vector reuse.
    BinArith {
        /// Destination virtual register.
        dst: RegIdx,
        /// Arithmetic operator kind.
        kind: FastArithKind,
        /// Left operand register.
        lhs: RegIdx,
        /// Right operand register.
        rhs: RegIdx,
    },
    /// Evaluates a fused elemental kernel (`ElementalKernelOp::Fma`: `a * b + c`).
    Elemental {
        /// Destination virtual register.
        dst: RegIdx,
        /// Fused kernel kind.
        kernel: ElementalKernelOp,
        /// First multiplicative operand register.
        a: RegIdx,
        /// Second multiplicative operand register.
        b: RegIdx,
        /// Additive operand register.
        c: RegIdx,
    },
    /// Evaluates relational comparison (`==`, `!=`, `<`, `<=`, `>`, `>=`).
    Cmp {
        /// Destination virtual register.
        dst: RegIdx,
        /// Relational operator kind.
        kind: FastCmpKind,
        /// Left operand register.
        lhs: RegIdx,
        /// Right operand register.
        rhs: RegIdx,
    },
    /// Evaluates vectorized `&` or `|`.
    VecLogic {
        /// Destination virtual register.
        dst: RegIdx,
        /// `true` for `|`, `false` for `&`.
        is_or: bool,
        /// Left operand register.
        lhs: RegIdx,
        /// Right operand register.
        rhs: RegIdx,
    },
    /// Evaluates R's colon sequence `start:end`.
    Colon {
        /// Destination virtual register.
        dst: RegIdx,
        /// Start endpoint register.
        start: RegIdx,
        /// End endpoint register.
        end: RegIdx,
    },
    /// Evaluates 1-D `base[index]` or `base[[index]]`.
    Subset1D {
        /// Destination virtual register.
        dst: RegIdx,
        /// `true` for `[[`, `false` for `[`.
        is_double_bracket: bool,
        /// Base container register.
        base: RegIdx,
        /// Subscript register.
        index: RegIdx,
    },
    /// Performs zero-copy single-owner 1-D subassignment `slot[index] <- value` / `slot[[index]] <- value`.
    SubassignLocal1D {
        /// Target local container slot.
        slot: LocalSlotIdx,
        /// `true` for `[[<-`, `false` for `[<-`.
        is_double_bracket: bool,
        /// Subscript register.
        index: RegIdx,
        /// Replacement RHS register.
        value: RegIdx,
        /// Optional destination register when subassignment appears in value position.
        dst: Option<RegIdx>,
    },
    /// Evaluates `base$field`.
    Dollar {
        /// Destination virtual register.
        dst: RegIdx,
        /// Base object register.
        base: RegIdx,
        /// Field name symbol pool index.
        field_sym_idx: u16,
    },
    /// Unconditional control-flow jump to `target_pc`.
    Jump {
        /// Target instruction offset.
        target_pc: u32,
    },
    /// Jumps to `target_pc` when scalar condition `regs[cond]` evaluates to `FALSE`.
    JumpIfFalse {
        /// Condition register.
        cond: RegIdx,
        /// Target instruction offset when `FALSE`.
        target_pc: u32,
    },
    /// Jumps to `target_pc` when `!(regs[lhs] <kind> regs[rhs])`, avoiding scalar `RVal` boxing.
    JumpIfNotCmp {
        /// Relational comparison operator kind.
        kind: FastCmpKind,
        /// Left operand register.
        lhs: RegIdx,
        /// Right operand register.
        rhs: RegIdx,
        /// Target instruction offset when comparison evaluates to `FALSE`.
        target_pc: u32,
    },
    /// Short-circuit `&&` / `||` LHS check jumping to `done_pc` when determined.
    ShortCircuitJump {
        /// Evaluated LHS register.
        lhs: RegIdx,
        /// `true` for `||`, `false` for `&&`.
        is_or: bool,
        /// Output register written on short-circuit exit.
        dst: RegIdx,
        /// Target instruction offset skipping RHS evaluation.
        done_pc: u32,
    },
    /// Combines non-short-circuited scalar logical LHS and evaluated RHS for `&&` / `||`.
    ShortCircuitCombine {
        /// Validated LHS register.
        lhs: RegIdx,
        /// Evaluated RHS register.
        rhs: RegIdx,
        /// `true` for `||`, `false` for `&&`.
        is_or: bool,
        /// Destination register.
        dst: RegIdx,
    },
    /// Initializes a `for` loop iterator on `for_stack` (jumping to `exit_pc` when empty).
    ForRangeInit {
        /// Sequence register.
        seq_src: RegIdx,
        /// Loop induction variable slot.
        var_slot: LocalSlotIdx,
        /// Instruction offset following the loop on empty sequence.
        exit_pc: u32,
    },
    /// Advances the top `for_stack` iterator, writing `slots[var_slot]` in place (or once on exit when `!write_var`) or jumping to `exit_pc`.
    ForRangeStep {
        /// Loop induction variable slot.
        var_slot: LocalSlotIdx,
        /// Whether the loop body reads `var_slot` or may exit early (`break` / `return`).
        write_var: bool,
        /// Loop body entry offset.
        body_pc: u32,
        /// Loop exit offset.
        exit_pc: u32,
    },
    /// Truncates `for_stack` to `target_depth` on `break` or early `return` from nested loops.
    ForRangePop {
        /// Number of outer `for_stack` iterators to retain.
        target_depth: u16,
    },
    /// Invokes a guarded eager `base` builtin directly without lexical symbol lookup.
    CallBuiltin {
        /// Destination virtual register.
        dst: RegIdx,
        /// Builtin name index in `symbols`.
        sym_idx: u16,
        /// Ordered `(optional_tag, arg_reg)` pairs.
        args: Box<[(Option<String>, RegIdx)]>,
    },
    /// Invokes a user or local callable (routing fast-plan callees directly or materializing caller frame on demand).
    CallDynamic {
        /// Destination virtual register.
        dst: RegIdx,
        /// Optional local slot if the callee symbol also names a local/formal slot.
        local_callee: Option<LocalSlotIdx>,
        /// Callee symbol index in `symbols`.
        sym_idx: u16,
        /// Original `(optional_tag, raw_expr)` call arguments.
        raw_args: Box<[(Option<String>, RVal)]>,
    },
    /// Invokes a 1-argument S3/S4 generic (or user closure) equipped with a 4-way [`crate::oop::S3CallSitePic`].
    CallGeneric {
        /// Destination virtual register.
        dst: RegIdx,
        /// Call-site 4-way PIC index in `plan.pics`.
        pic: PicSlotIdx,
        /// Callee symbol index in `symbols`.
        sym_idx: u16,
        /// Original `(optional_tag, raw_expr)` call argument slice (`len == 1`).
        raw_args: Box<[(Option<String>, RVal)]>,
    },
    /// Invokes the enclosing closure directly on [`FastExecStack`] when its `.GlobalEnv` binding is unchanged.
    SelfCall {
        /// Destination virtual register receiving the recursive return value.
        dst: RegIdx,
        /// Boxed self-call argument registers and fallback AST payload.
        payload: Box<SelfCallPayload>,
    },
    /// Tail-recursively rebinds `0..param_count` local slots in place and restarts at `pc = 0`.
    TailSelfCall {
        /// Boxed self-call argument registers and fallback AST payload.
        payload: Box<SelfCallPayload>,
    },
    /// Invokes a registered `@rook_fn_*` machine-code kernel when `BaseGuardEpoch` and shape guards hold,
    /// transparently deoptimizing to dynamic call evaluation otherwise.
    CallNativeKernel {
        /// Destination virtual register.
        dst: RegIdx,
        /// Boxed native kernel call descriptor and fallback AST actuals.
        payload: Box<NativeCallPayload>,
    },
    /// Executes a coupled Mandelbrot vector recurrence loop in place with zero heap allocations,
    /// or branches to `payload.fallback_pc` if vector shapes/types require R fallback.
    MandelbrotRecurrenceLoop {
        /// Boxed recurrence slot indices and fallback target.
        payload: Box<MandelbrotLoopPayload>,
    },
    /// Allocation-free streaming predicate count reduction (`sum(v <= limit)` or `sum(!is.na(v) & !is.nan(v) & v <= limit)`).
    CountLeF64 {
        /// Destination virtual register.
        dst: RegIdx,
        /// Vector operand register.
        vec_reg: RegIdx,
        /// Scalar threshold operand register.
        lim_reg: RegIdx,
        /// `true` for `sum(!is.na(v) & !is.nan(v) & v <= limit)`, `false` for `sum(v <= limit)`.
        masked_non_nan: bool,
    },
    /// Exits the closure returning `regs[src]` with current `last_vis`.
    Return {
        /// Return value register.
        src: RegIdx,
    },
    /// Loads raw IEEE-754 `f64` bits into an unboxed [`F64RegIdx`].
    LoadConstF64 {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Raw IEEE-754 64-bit payload (`RDouble::to_bits()`).
        bits: u64,
    },
    /// Loads a raw R `i32` constant into an unboxed [`I32RegIdx`].
    LoadConstI32 {
        /// Destination `i32` register.
        dst: I32RegIdx,
        /// Raw `i32` payload (`i32::MIN` == `NA_integer_`).
        raw: i32,
    },
    /// Copies an unboxed `f64` register `src` into `dst`.
    MoveF64 {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Source `f64` register.
        src: F64RegIdx,
    },
    /// Copies an unboxed `i32` register `src` into `dst`.
    MoveI32 {
        /// Destination `i32` register.
        dst: I32RegIdx,
        /// Source `i32` register.
        src: I32RegIdx,
    },
    /// Evaluates unary `-x` on an unboxed `f64` register (preserving `NA_real_` `1954` payload).
    F64UnaryNeg {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Source `f64` register.
        src: F64RegIdx,
    },
    /// Evaluates binary scalar `f64` arithmetic on unboxed registers.
    F64Arith {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Binary arithmetic operator.
        kind: FastArithKind,
        /// Left `f64` register.
        lhs: F64RegIdx,
        /// Right `f64` register.
        rhs: F64RegIdx,
    },
    /// Evaluates fused scalar multiply-add (`a * b + c`) on unboxed `f64` registers.
    F64Fma {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// First multiplicative `f64` register.
        a: F64RegIdx,
        /// Second multiplicative `f64` register.
        b: F64RegIdx,
        /// Additive `f64` register.
        c: F64RegIdx,
    },
    /// Evaluates a 1-argument math intrinsic (`sqrt`, `abs`, `sin`, `cos`, `exp`, `log`, `floor`, `ceiling`, `trunc`) on an unboxed `f64` register.
    F64Math1 {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Math intrinsic opcode.
        op: FastMath1Op,
        /// Input `f64` register.
        src: F64RegIdx,
    },
    /// Computes `dst <- a * a + b * b + c * c + eps` in a single unboxed `f64` superinstruction.
    F64SumSq3Eps {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// First coordinate register (`dx`).
        a: F64RegIdx,
        /// Second coordinate register (`dy`).
        b: F64RegIdx,
        /// Third coordinate register (`dz`).
        c: F64RegIdx,
        /// Raw IEEE-754 bits of softening constant (`1e-9`).
        eps_bits: u64,
    },
    /// Computes `dst <- 1.0 / (src * sqrt(src))` in a single unboxed `f64` superinstruction.
    F64InvR3 {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Squared-distance `f64` register (`r2`).
        src: F64RegIdx,
    },
    /// Evaluates checked R `i32` immediate addition (`src + imm`).
    I32AddImm {
        /// Destination `i32` register.
        dst: I32RegIdx,
        /// Source `i32` register.
        src: I32RegIdx,
        /// Signed immediate addend.
        imm: i32,
    },
    /// Pushes an unboxed integer progression `start:end` onto `for_stack` bound to `iv`.
    ForIntRangeInit {
        /// Loop induction `i32` register.
        iv: I32RegIdx,
        /// Start bound `i32` register.
        start: I32RegIdx,
        /// End bound `i32` register.
        end: I32RegIdx,
    },
    /// Advances the top `ForIterState::UnboxedInt` iterator into `iv` or jumps to `exit_pc`.
    ForIntRangeStep {
        /// Loop body entry offset.
        body_pc: u32,
        /// Loop exit offset.
        exit_pc: u32,
    },
    /// Boxes an unboxed [`F64RegIdx`] into an [`RVal::Atomic`] `Double` scalar in `dst`.
    BoxF64 {
        /// Destination boxed virtual register.
        dst: RegIdx,
        /// Source unboxed `f64` register.
        src: F64RegIdx,
    },
    /// Boxes an unboxed [`I32RegIdx`] into an [`RVal::Atomic`] `Integer` scalar in `dst`.
    BoxI32 {
        /// Destination boxed virtual register.
        dst: RegIdx,
        /// Source unboxed `i32` register.
        src: I32RegIdx,
    },
    /// Boxes an inline [`SmallF64Slot`] (or spilled `local_slots[slot]`) into `dst`.
    BoxSmallF64Vec {
        /// Destination boxed virtual register.
        dst: RegIdx,
        /// Fallback local slot when spilled.
        slot: LocalSlotIdx,
        /// Inline small-vector slot index.
        sv: SmallVecSlotIdx,
    },
    /// Unboxes an unattributed scalar `Double` (or finite `Integer`) in `src` into `dst`, or jumps to `deopt_pc`.
    UnboxF64Guard {
        /// Destination unboxed `f64` register.
        dst: F64RegIdx,
        /// Source boxed virtual register.
        src: RegIdx,
        /// Fallback instruction offset when `src` is non-scalar, attributed, or non-numeric.
        deopt_pc: u32,
    },
    /// Resets `small_vecs[sv]` to `len` zero (`0.0`) lanes in L1 cache (`c(0.0, ..., 0.0)`).
    ResetZeroSmallF64Vec {
        /// Target inline small-vector slot.
        sv: SmallVecSlotIdx,
        /// Active vector length (`1..=8`).
        len: u8,
    },
    /// Writes `c(e1, ..., ek)` (`k <= 8`) into `small_vecs[sv]` with zero heap allocations!
    ConstructSmallF64Vec {
        /// Backing local variable slot (cleared to `None`).
        slot: LocalSlotIdx,
        /// Target inline small-vector slot.
        sv: SmallVecSlotIdx,
        /// Ordered lane `f64` registers.
        elems: Box<[F64RegIdx]>,
        /// Optional destination boxed register when assignment value is consumed.
        dst: Option<RegIdx>,
    },
    /// Reads 1-based element `sv[idx]` (or `base_slot[idx]` if spilled) directly into `dst`.
    VecGetF64ByI32 {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Source vector local slot (used if spilled).
        base_slot: LocalSlotIdx,
        /// Source inline small-vector slot.
        sv: SmallVecSlotIdx,
        /// 1-based `i32` index register.
        idx: I32RegIdx,
    },
    /// Computes `dst <- sv[idx_a] - sv[idx_b]` in a single L1 superinstruction (`dx <- px[j] - px[i]`).
    VecSubPairF64 {
        /// Destination `f64` register.
        dst: F64RegIdx,
        /// Source vector local slot (used if spilled).
        base_slot: LocalSlotIdx,
        /// Source inline small-vector slot.
        sv: SmallVecSlotIdx,
        /// First 1-based `i32` index register (`j`).
        idx_a: I32RegIdx,
        /// Second 1-based `i32` index register (`i`).
        idx_b: I32RegIdx,
    },
    /// Writes unboxed `f64` `val` into 1-based `sv[idx]` in place.
    VecSetF64ByI32InPlace {
        /// Target vector local slot (used if spilled or resized).
        slot: LocalSlotIdx,
        /// Target inline small-vector slot.
        sv: SmallVecSlotIdx,
        /// 1-based `i32` index register.
        idx: I32RegIdx,
        /// Replacement `f64` value register.
        val: F64RegIdx,
        /// Optional destination boxed register when subassignment value is consumed.
        dst: Option<RegIdx>,
    },
    /// Updates `sv[idx] <- sv[idx] +/- (m_sv[m_idx] * a) * b` in a single L1 superinstruction!
    VecAddScaledProdInPlace {
        /// Target vector local slot (used if spilled).
        slot: LocalSlotIdx,
        /// Target inline small-vector slot (`ax`).
        sv: SmallVecSlotIdx,
        /// 1-based index into `sv` (`i` or `j`).
        idx: I32RegIdx,
        /// Multiplier vector local slot (`mass`, used if spilled).
        m_slot: LocalSlotIdx,
        /// Multiplier inline small-vector slot (`mass`).
        m_sv: SmallVecSlotIdx,
        /// 1-based index into `m_sv` (`j` or `i`).
        m_idx: I32RegIdx,
        /// First scalar factor (`dx`).
        a: F64RegIdx,
        /// Second scalar factor (`inv_r3`).
        b: F64RegIdx,
        /// `true` for `-`, `false` for `+`.
        negate: bool,
    },
    /// Fuses `dst_sv <- x_sv +/- alpha * y_sv` directly in inline [`SmallF64Slot`]s.
    SmallF64AxpyLocal {
        /// Destination local slot (used if spilled).
        dst_slot: LocalSlotIdx,
        /// Destination inline small-vector slot.
        dst_sv: SmallVecSlotIdx,
        /// Base vector local slot `x`.
        x_slot: LocalSlotIdx,
        /// Base inline small-vector slot `x`.
        x_sv: SmallVecSlotIdx,
        /// Unboxed scalar multiplier `alpha`.
        alpha: F64RegIdx,
        /// Scaled vector local slot `y`.
        y_slot: LocalSlotIdx,
        /// Scaled inline small-vector slot `y`.
        y_sv: SmallVecSlotIdx,
        /// `true` for `x - alpha * y`, `false` for `x + alpha * y`.
        negate_term: bool,
        /// Optional entry-cached formal guard `(cond_bool, deopt_pc)` jumping to a cold fallback stub when `false`.
        guard_bool: Option<(BoolRegIdx, u32)>,
        /// Optional destination boxed register when assignment value is consumed.
        dst: Option<RegIdx>,
    },
}

impl FastRegOp {
    /// Updates the forward branch target offset when `self` is a control-flow jump instruction.
    ///
    /// # Arguments
    /// * `new_target` - Resolved destination instruction offset.
    pub const fn patch_target(&mut self, new_target: u32) {
        match self {
            Self::Jump { target_pc }
            | Self::JumpIfFalse { target_pc, .. }
            | Self::JumpIfNotCmp { target_pc, .. }
            | Self::ShortCircuitJump {
                done_pc: target_pc, ..
            }
            | Self::ForRangeInit {
                exit_pc: target_pc, ..
            }
            | Self::ForRangeStep {
                exit_pc: target_pc, ..
            }
            | Self::ForIntRangeStep {
                exit_pc: target_pc, ..
            }
            | Self::UnboxF64Guard {
                deopt_pc: target_pc,
                ..
            }
            | Self::SmallF64AxpyLocal {
                guard_bool: Some((_, target_pc)),
                ..
            } => *target_pc = new_target,
            Self::MandelbrotRecurrenceLoop { payload } => payload.fallback_pc = new_target,
            Self::LoadConst { .. }
            | Self::MoveReg { .. }
            | Self::LoadLocal { .. }
            | Self::TakeLocal { .. }
            | Self::LoadFree { .. }
            | Self::LoadUpvalue { .. }
            | Self::StoreUpvalue { .. }
            | Self::StoreLocal { .. }
            | Self::Unary { .. }
            | Self::BinArith { .. }
            | Self::Elemental { .. }
            | Self::Cmp { .. }
            | Self::VecLogic { .. }
            | Self::Colon { .. }
            | Self::Subset1D { .. }
            | Self::SubassignLocal1D { .. }
            | Self::Dollar { .. }
            | Self::ShortCircuitCombine { .. }
            | Self::ForRangePop { .. }
            | Self::CallBuiltin { .. }
            | Self::CallDynamic { .. }
            | Self::CallGeneric { .. }
            | Self::CallNativeKernel { .. }
            | Self::CountLeF64 { .. }
            | Self::SelfCall { .. }
            | Self::TailSelfCall { .. }
            | Self::Return { .. }
            | Self::LoadConstF64 { .. }
            | Self::LoadConstI32 { .. }
            | Self::MoveF64 { .. }
            | Self::MoveI32 { .. }
            | Self::F64UnaryNeg { .. }
            | Self::F64Arith { .. }
            | Self::F64Fma { .. }
            | Self::F64Math1 { .. }
            | Self::F64SumSq3Eps { .. }
            | Self::F64InvR3 { .. }
            | Self::I32AddImm { .. }
            | Self::ForIntRangeInit { .. }
            | Self::BoxF64 { .. }
            | Self::BoxI32 { .. }
            | Self::BoxSmallF64Vec { .. }
            | Self::ResetZeroSmallF64Vec { .. }
            | Self::ConstructSmallF64Vec { .. }
            | Self::VecGetF64ByI32 { .. }
            | Self::VecSubPairF64 { .. }
            | Self::VecSetF64ByI32InPlace { .. }
            | Self::VecAddScaledProdInPlace { .. }
            | Self::SmallF64AxpyLocal {
                guard_bool: None, ..
            } => {}
        }
    }
}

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

/// Pre-compiled flat register bytecode plan attached to an eligible [`ClosureVal`].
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
    /// Mapping of unboxed local slots to their backing unboxed registers (synced on dynamic frame materialization).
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

/// Returns `true` when `name` is a guarded `base` builtin dispatched directly via [`FastRegOp::CallBuiltin`].
///
/// # Arguments
/// * `name` - Candidate builtin symbol.
///
/// # Returns
/// `true` when eligible for [`FastRegOp::CallBuiltin`].
fn is_direct_fast_builtin(name: &str) -> bool {
    is_guarded_base_primitive(name) && !matches!(name, "[" | "[[" | "[<-" | "[[<-" | "$" | "$<-")
}

/// Returns `true` when `name` is an NSE, introspection, condition-frame, or escaping special form.
///
/// # Arguments
/// * `name` - Call head symbol.
///
/// # Returns
/// `true` when `name` forces [`ClosurePurityTier::DynamicFallbackOnly`].
fn is_disqualifying_head(name: &str) -> bool {
    name.starts_with("sys.")
        || matches!(
            name,
            "function"
                | "eval"
                | "evalq"
                | "local"
                | "substitute"
                | "bquote"
                | "quote"
                | "expression"
                | "missing"
                | "assign"
                | "delayedAssign"
                | "makeActiveBinding"
                | "bindingIsActive"
                | "lockEnvironment"
                | "environmentIsLocked"
                | "lockBinding"
                | "unlockBinding"
                | "bindingIsLocked"
                | "gc"
                | "get"
                | "rm"
                | "ls"
                | "environment"
                | "parent.frame"
                | "on.exit"
                | "UseMethod"
                | "NextMethod"
                | "~"
                | "::"
                | ":::"
                | "@"
                | "@<-"
                | "slot"
                | "slot<-"
                | "Recall"
                | "Tailcall"
                | "declare"
                | "match.call"
                | "do.call"
                | "standardGeneric"
                | "callNextMethod"
                | "callGeneric"
                | "callSuper"
                | "switch"
                | "tryCatch"
                | "withCallingHandlers"
                | "withRestarts"
                | "suppressWarnings"
                | "suppressMessages"
                | "invokeRestart"
                | "globalCallingHandlers"
                | "browser"
                | "browserText"
                | "browserCondition"
                | "debug"
                | "debugonce"
                | "undebug"
                | "isdebugged"
                | "trace"
                | "untrace"
                | "traceback"
                | "recover"
                | "Rprof"
                | "summaryRprof"
                | "Rprofmem"
                | "tracemem"
                | "untracemem"
                | "retracemem"
                | "with"
                | "within"
                | "subset"
                | "transform"
                | "curve"
                | "xtabs"
                | "aggregate"
                | "system.time"
                | "eapply"
                | ".rook_vectorize_exec"
                | "...length"
                | "...elt"
                | "...names"
        )
}

/// Maximum number of local slots compiled into a [`CompiledClosurePlan`].
pub const MAX_FAST_PLAN_SLOTS: usize = 512;

/// Checks whether `name` is a valid non-dotted, non-primitive-shadowing local slot identifier.
///
/// # Arguments
/// * `name` - Candidate variable name.
///
/// # Returns
/// `true` when safe to store in an indexed local slot.
fn is_valid_local_slot_name(name: &str) -> bool {
    !name.is_empty() && !name.contains('.') && !is_guarded_base_primitive(name)
}

/// Pushes `name` onto `slot_names` if not already present.
///
/// # Arguments
/// * `slot_names` - Ordered unique local slot names.
/// * `name` - Variable name to register.
fn register_slot_name(slot_names: &mut Vec<String>, name: &str) {
    if !slot_names.iter().any(|s| s == name) {
        slot_names.push(name.to_owned());
    }
}

/// Extracts the string text of an `RVal::Symbol`, returning `""` for non-symbols.
///
/// # Arguments
/// * `val` - Candidate [`RVal`].
///
/// # Returns
/// Symbol text or `""`.
const fn sym_str(val: &RVal) -> &str {
    match val {
        RVal::Symbol(s) => s.as_str(),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => "",
    }
}

/// Extracts the field name from a 2-argument `base$field` [`LangCall`] when valid.
///
/// # Arguments
/// * `lc` - Dollar [`LangCall`].
///
/// # Returns
/// `Some(field_name)` when `lc.args` is `[base, non_empty_symbol_or_string]`, else `None`.
fn dollar_field_name(lc: &LangCall) -> Option<&str> {
    let [_, (_, field_arg)] = lc.args.as_slice() else {
        return None;
    };
    match field_arg {
        RVal::Symbol(s) => (!s.is_empty()).then_some(s.as_str()),
        RVal::Atomic(vb) => match &vb.storage {
            AtomicStorage::Character(v) => match v.as_slice() {
                [Some(s)] if !s.is_empty() => Some(s.as_str()),
                _ => None,
            },
            AtomicStorage::Raw(_)
            | AtomicStorage::Logical(_)
            | AtomicStorage::Integer(_)
            | AtomicStorage::Double(_)
            | AtomicStorage::Complex(_) => None,
        },
        RVal::Null
        | RVal::MissingArg
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => None,
    }
}

/// Extracts `(bracket_op, target_var_name, index_expr)` from a 1-D `var[idx]` or `var[[idx]]` LHS.
///
/// # Arguments
/// * `lhs` - Assignment left-hand side expression.
///
/// # Returns
/// `Some((op_str, var_name, idx_expr))` when `lhs` is an untagged 1-D local subscript call.
fn extract_subassign_lhs(lhs: &RVal) -> Option<(&str, &str, &RVal)> {
    let RVal::Call(sub_lc) = lhs else {
        return None;
    };
    let sub_head = sym_str(&sub_lc.head);
    if !matches!(sub_head, "[" | "[[") {
        return None;
    }
    let [(None, RVal::Symbol(var_name)), (None, idx_expr)] = sub_lc.args.as_slice() else {
        return None;
    };
    Some((sub_head, var_name.as_str(), idx_expr))
}

/// Walks `expr` checking [`ClosurePurityTier`] eligibility and collecting local variable names.
///
/// # Arguments
/// * `expr` - Closure body sub-expression.
/// * `loop_depth` - Enclosing loop depth (`> 0` required for `break`/`next`).
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected literal string arguments passed to `exists(...)`.
///
/// # Returns
/// `true` when `expr` is eligible for fast-plan lowering.
fn scan_expr_eligibility(
    expr: &RVal,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    match expr {
        RVal::MissingArg => false,
        RVal::Symbol(s) => {
            !s.is_empty()
                && s != "..."
                && s != ".Generic"
                && s != ".Method"
                && s != ".Class"
                && !s.starts_with("..")
        }
        RVal::Call(lc) => scan_call_eligibility(lc, loop_depth, slot_names, exists_probes),
        RVal::Null
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => true,
    }
}

/// Walks a [`LangCall`] checking fast-plan eligibility and registering assigned local variables.
///
/// # Arguments
/// * `lc` - Call node.
/// * `loop_depth` - Enclosing loop depth.
/// * `slot_names` - Mutable local slot table.
/// * `exists_probes` - Collected literal string arguments passed to `exists(...)`.
///
/// # Returns
/// `true` when `lc` is eligible for fast-plan lowering.
#[allow(clippy::too_many_lines)]
fn scan_call_eligibility(
    lc: &LangCall,
    loop_depth: usize,
    slot_names: &mut Vec<String>,
    exists_probes: &mut Vec<String>,
) -> bool {
    let head = sym_str(&lc.head);
    if head.is_empty() || is_disqualifying_head(head) {
        return false;
    }

    match head {
        "<<-" => {
            if lc.args.len() != 2 {
                return false;
            }
            let lhs = lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v);
            let rhs = lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v);
            let RVal::Symbol(var_name) = lhs else {
                return false;
            };
            is_valid_local_slot_name(var_name)
                && scan_expr_eligibility(rhs, loop_depth, slot_names, exists_probes)
        }
        "<-" | ":=" | "=" => {
            if lc.args.len() != 2 {
                return false;
            }
            let lhs = lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v);
            let rhs = lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v);
            if let RVal::Symbol(var_name) = lhs {
                if !is_valid_local_slot_name(var_name) {
                    return false;
                }
                register_slot_name(slot_names, var_name);
                return scan_expr_eligibility(rhs, loop_depth, slot_names, exists_probes);
            }
            let Some((_, var_name, idx_expr)) = extract_subassign_lhs(lhs) else {
                return false;
            };
            if !is_valid_local_slot_name(var_name) {
                return false;
            }
            register_slot_name(slot_names, var_name);
            scan_expr_eligibility(idx_expr, loop_depth, slot_names, exists_probes)
                && scan_expr_eligibility(rhs, loop_depth, slot_names, exists_probes)
        }
        "if" => {
            (2..=3).contains(&lc.args.len())
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "while" => {
            lc.args.len() == 2
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth,
                    slot_names,
                    exists_probes,
                )
                && scan_expr_eligibility(
                    lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth.saturating_add(1),
                    slot_names,
                    exists_probes,
                )
        }
        "repeat" => {
            lc.args.len() == 1
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth.saturating_add(1),
                    slot_names,
                    exists_probes,
                )
        }
        "for" => {
            if lc.args.len() != 3 {
                return false;
            }
            let Some((_, RVal::Symbol(vname))) = lc.args.first() else {
                return false;
            };
            if !is_valid_local_slot_name(vname) {
                return false;
            }
            register_slot_name(slot_names, vname);
            let seq_e = lc.args.get(1).map_or(&RVal::MissingArg, |(_, v)| v);
            let body_e = lc.args.get(2).map_or(&RVal::MissingArg, |(_, v)| v);
            scan_expr_eligibility(seq_e, loop_depth, slot_names, exists_probes)
                && scan_expr_eligibility(
                    body_e,
                    loop_depth.saturating_add(1),
                    slot_names,
                    exists_probes,
                )
        }
        "break" | "next" => loop_depth > 0 && lc.args.is_empty(),
        "return" => {
            lc.args.len() <= 1
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "(" => {
            lc.args.len() == 1
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth,
                    slot_names,
                    exists_probes,
                )
        }
        "&&" | "||" => {
            lc.args.len() == 2
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "$" => {
            dollar_field_name(lc).is_some()
                && scan_expr_eligibility(
                    lc.args.first().map_or(&RVal::MissingArg, |(_, v)| v),
                    loop_depth,
                    slot_names,
                    exists_probes,
                )
        }
        "exists" => {
            let Some((tag0, RVal::Atomic(vb))) = lc.args.first() else {
                return false;
            };
            if tag0.as_deref().is_some_and(|t| t != "x") || lc.args.len() > 2 {
                return false;
            }
            if let Some((t1, _)) = lc.args.get(1)
                && t1.as_deref() != Some("mode")
            {
                return false;
            }
            let AtomicStorage::Character(chrs) = &vb.storage else {
                return false;
            };
            let [Some(probed_sym)] = chrs.as_slice() else {
                return false;
            };
            exists_probes.push(probed_sym.clone());
            lc.args
                .iter()
                .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "[" | "[[" => {
            lc.args.len() == 2
                && lc.args.first().is_some_and(|(t, _)| t.is_none())
                && lc.args.get(1).is_some_and(|(t, _)| t.is_none())
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "!" => {
            lc.args.len() == 1
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "+" | "-" => {
            (1..=2).contains(&lc.args.len())
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        "*" | "/" | "^" | "%%" | "%/%" | "==" | "!=" | "<" | "<=" | ">" | ">=" | "&" | "|"
        | ":" => {
            lc.args.len() == 2
                && lc
                    .args
                    .iter()
                    .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes))
        }
        _ => lc
            .args
            .iter()
            .all(|(_, a)| scan_expr_eligibility(a, loop_depth, slot_names, exists_probes)),
    }
}

/// Classifies whether `(params, body)` qualifies for [`ClosurePurityTier::EligibleFastPlan`].
///
/// # Arguments
/// * `params` - Formal parameter list.
/// * `body` - Closure body expression.
///
/// # Returns
/// [`ClosurePurityTier::EligibleFastPlan`] or [`ClosurePurityTier::DynamicFallbackOnly`].
#[must_use]
pub fn classify_closure_purity(params: &[FormalSpec], body: &RVal) -> ClosurePurityTier {
    let mut slots = Vec::new();
    if collect_eligible_slots(params, body, &mut slots) {
        ClosurePurityTier::EligibleFastPlan
    } else {
        ClosurePurityTier::DynamicFallbackOnly
    }
}

/// Validates `params` and `body`, populating `slot_names` when eligible.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `slot_names` - Output ordered local slot names.
///
/// # Returns
/// `true` when eligible for [`CompiledClosurePlan`] compilation.
fn collect_eligible_slots(
    params: &[FormalSpec],
    body: &RVal,
    slot_names: &mut Vec<String>,
) -> bool {
    for p in params {
        if p.is_dots
            || p.default_expr.is_some()
            || !is_valid_local_slot_name(&p.name)
            || slot_names.iter().any(|s| s == &p.name)
        {
            return false;
        }
        slot_names.push(p.name.clone());
    }
    let mut exists_probes = Vec::new();
    if !scan_expr_eligibility(body, 0, slot_names, &mut exists_probes) {
        return false;
    }
    slot_names.len() <= MAX_FAST_PLAN_SLOTS
        && exists_probes
            .iter()
            .all(|lit| !slot_names.iter().any(|s| s == lit))
}

/// Collects all guarded `base` operator/primitive names referenced in `expr` into `out`.
///
/// # Arguments
/// * `expr` - Closure body expression subtree.
/// * `out` - Deduplicated output list of guarded `base` symbols.
fn collect_guarded_syms(expr: &RVal, out: &mut Vec<String>) {
    let RVal::Call(lc) = expr else {
        return;
    };
    let head = sym_str(&lc.head);
    if is_guarded_base_primitive(head) && !out.iter().any(|s| s == head) {
        out.push(head.to_owned());
    }
    if matches!(head, "<-" | ":=" | "=")
        && let Some((sub_op, _, _)) = lc.args.first().and_then(|(_, v)| extract_subassign_lhs(v))
    {
        let setter = if sub_op == "[[" { "[[<-" } else { "[<-" };
        if !out.iter().any(|s| s == setter) {
            out.push(setter.to_owned());
        }
    }
    for (_, a) in &lc.args {
        collect_guarded_syms(a, out);
    }
}

/// Collects all non-local free variable names read or `<<-`-mutated inside `expr` into `out`.
///
/// # Arguments
/// * `expr` - Closure body expression subtree.
/// * `slot_names` - Closure formal and local variable slot names.
/// * `out` - Deduplicated output list of captured free symbol names.
pub fn collect_free_upvalue_names(expr: &RVal, slot_names: &[String], out: &mut Vec<String>) {
    match expr {
        RVal::Symbol(s) => {
            if !s.is_empty() && !slot_names.iter().any(|n| n == s) && !out.iter().any(|n| n == s) {
                out.push(s.clone());
            }
        }
        RVal::Call(lc) => {
            let head = sym_str(&lc.head);
            if head == "<<-" {
                if let Some((_, RVal::Symbol(lhs_s))) = lc.args.first()
                    && !out.iter().any(|n| n == lhs_s)
                {
                    out.push(lhs_s.clone());
                }
                if let Some((_, rhs)) = lc.args.get(1) {
                    collect_free_upvalue_names(rhs, slot_names, out);
                }
            } else if head == "$" {
                if let Some((_, base_e)) = lc.args.first() {
                    collect_free_upvalue_names(base_e, slot_names, out);
                }
            } else {
                for (_, a) in &lc.args {
                    collect_free_upvalue_names(a, slot_names, out);
                }
            }
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => {}
    }
}

/// Compiles `(params, body)` into an `Rc<CompiledClosurePlan>` stamped with `compiled_epoch`
/// in `.GlobalEnv` whenever [`classify_closure_purity`] returns [`ClosurePurityTier::EligibleFastPlan`].
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_with_name(params, body, compiled_epoch, None)
}

/// Compiles `(params, body)` for a specific lexical `enclosing_env` and pre-resolved `upvalue_envs`.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `enclosing_env` - Generational [`EnvGenId`] of the enclosing lexical environment.
/// * `upvalue_envs` - Pre-resolved `(symbol_name, target_env_gen)` pairs for captured upvalues.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_for_env(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    enclosing_env: EnvGenId,
    upvalue_envs: &[(String, EnvGenId)],
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_full(
        params,
        body,
        compiled_epoch,
        enclosing_env,
        None,
        &std::collections::BTreeMap::new(),
        upvalue_envs,
    )
}

/// Compiles `(params, body)` into an `Rc<CompiledClosurePlan>` stamped with `compiled_epoch` and
/// optional `.GlobalEnv` `self_name` enabling [`FastRegOp::SelfCall`] / [`FastRegOp::TailSelfCall`].
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `self_name` - Optional bound `.GlobalEnv` variable name for direct self-recursion.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_with_name(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    self_name: Option<&str>,
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_with_kernels(
        params,
        body,
        compiled_epoch,
        self_name,
        &std::collections::BTreeMap::new(),
    )
}

/// Compiles `(params, body)` into an `Rc<CompiledClosurePlan>` stamped with `compiled_epoch`,
/// optional `.GlobalEnv` `self_name`, and registered native `@rook_fn_*` kernel descriptors.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `self_name` - Optional bound `.GlobalEnv` variable name for self-recursion or native entry.
/// * `known_kernels` - Registered `.GlobalEnv` native kernel `(KernelId, arity)` map.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_with_kernels(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    self_name: Option<&str>,
    known_kernels: &std::collections::BTreeMap<String, (rook_rt::KernelId, u16)>,
) -> Option<Rc<CompiledClosurePlan>> {
    compile_closure_plan_full(
        params,
        body,
        compiled_epoch,
        EnvGenId::new(Vm::GLOBAL_ENV, 0),
        self_name,
        known_kernels,
        &[],
    )
}

/// Compiles `(params, body)` with full generational lexical `enclosing_env`, upvalue descriptors,
/// optional `self_name`, and registered `@rook_fn_*` native kernel metadata.
///
/// # Arguments
/// * `params` - Closure formal parameters.
/// * `body` - Closure body expression.
/// * `compiled_epoch` - Current [`BaseGuardEpoch`].
/// * `enclosing_env` - Generational [`EnvGenId`] of the enclosing lexical scope.
/// * `self_name` - Optional `.GlobalEnv` self-binding symbol.
/// * `known_kernels` - Registered `.GlobalEnv` native kernel `(KernelId, arity)` map.
/// * `upvalue_envs` - Pre-resolved `(symbol_name, target_env_gen)` pairs for captured upvalues.
///
/// # Returns
/// `Some(Rc<CompiledClosurePlan>)` when eligible, otherwise `None`.
#[must_use]
pub fn compile_closure_plan_full(
    params: &[FormalSpec],
    body: &RVal,
    compiled_epoch: BaseGuardEpoch,
    enclosing_env: EnvGenId,
    self_name: Option<&str>,
    known_kernels: &std::collections::BTreeMap<String, (rook_rt::KernelId, u16)>,
    upvalue_envs: &[(String, EnvGenId)],
) -> Option<Rc<CompiledClosurePlan>> {
    let mut slot_names = Vec::new();
    if !collect_eligible_slots(params, body, &mut slot_names) {
        return None;
    }
    let mut guarded_syms = Vec::new();
    collect_guarded_syms(body, &mut guarded_syms);
    let valid_self = (enclosing_env.slot == Vm::GLOBAL_ENV)
        .then_some(self_name)
        .flatten()
        .filter(|nm| is_valid_local_slot_name(nm) && !slot_names.iter().any(|s| s == *nm))
        .map(str::to_owned);
    let unboxed_self_prog =
        compile_unboxed_i32_self_program(valid_self.as_deref(), params.len(), &slot_names, body);
    let slot_plan = classify_closure_slots(body, params.len(), &slot_names);
    let mut builder = PlanBuilder {
        closure_body: body.clone(),
        enclosing_env,
        upvalue_env_hints: upvalue_envs.iter().map(|(k, v)| (k.clone(), *v)).collect(),
        upvalues: Vec::new(),
        self_name: valid_self.clone(),
        known_kernels: if enclosing_env.slot == Vm::GLOBAL_ENV {
            known_kernels.clone()
        } else {
            std::collections::BTreeMap::new()
        },
        param_count: params.len(),
        slot_names,
        slot_reps: slot_plan.reps,
        unmutated_formals: slot_plan.unmutated_formals,
        entry_f64_formals: Vec::new(),
        const_i32_bindings: std::collections::BTreeMap::new(),
        reserved_f64_regs: slot_plan.reserved_f64_regs,
        next_reg: 1,
        next_f64_reg: slot_plan.reserved_f64_regs,
        next_i32_reg: slot_plan.reserved_i32_regs,
        next_bool_reg: 0,
        next_pic_slot: 0,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: Vec::new(),
        deferred_axpy_stubs: Vec::new(),
        loop_stack: Vec::new(),
        active_for_depth: 0,
    };
    let ret_reg = builder.lower_expr(body, true, true);
    builder.ops.push(FastRegOp::Return { src: ret_reg });
    builder.emit_deferred_axpy_stubs();
    Some(Rc::new(CompiledClosurePlan {
        compiled_epoch,
        enclosing_env,
        self_name: valid_self,
        slot_names: builder.slot_names,
        upvalues: builder.upvalues,
        guarded_syms,
        pics: PicTable::with_count(usize::from(builder.next_pic_slot)),
        param_count: builder.param_count,
        reg_count: usize::from(builder.next_reg),
        f64_reg_count: usize::from(builder.next_f64_reg),
        i32_reg_count: usize::from(builder.next_i32_reg),
        bool_reg_count: usize::from(builder.next_bool_reg),
        small_vec_count: usize::from(slot_plan.small_vec_count),
        entry_f64_formals: builder.entry_f64_formals,
        slot_unboxed_sync: slot_plan.sync_entries,
        unboxed_self_prog,
        consts: builder.consts,
        symbols: builder.symbols,
        ops: builder.ops,
    }))
}

/// Upgrades `cl.fast_plan` in place with `SelfCall` / `TailSelfCall` opcodes when `cl` is bound
/// to `bound_name` in `.GlobalEnv` at [`BaseGuardEpoch::INITIAL`] and mentions `bound_name`.
///
/// # Arguments
/// * `cl` - Mutable reference-counted [`ClosureVal`] being bound in `.GlobalEnv`.
/// * `bound_name` - Assigned `.GlobalEnv` symbol name.
/// * `epoch` - Current [`BaseGuardEpoch`].
pub fn try_upgrade_self_plan(cl: &mut Rc<ClosureVal>, bound_name: &str, epoch: BaseGuardEpoch) {
    try_upgrade_self_plan_with_kernels(cl, bound_name, epoch, &std::collections::BTreeMap::new());
}

/// Upgrades `cl.fast_plan` in place with `SelfCall` / `TailSelfCall` and `CallNativeKernel` opcodes
/// when `cl` is bound in `.GlobalEnv` at [`BaseGuardEpoch::INITIAL`].
///
/// # Arguments
/// * `cl` - Mutable reference-counted [`ClosureVal`] being bound in `.GlobalEnv`.
/// * `bound_name` - Assigned `.GlobalEnv` symbol name.
/// * `epoch` - Current [`BaseGuardEpoch`].
/// * `known_kernels` - Registered `.GlobalEnv` native kernel `(KernelId, arity)` map.
pub fn try_upgrade_self_plan_with_kernels(
    cl: &mut Rc<ClosureVal>,
    bound_name: &str,
    epoch: BaseGuardEpoch,
    known_kernels: &std::collections::BTreeMap<String, (rook_rt::KernelId, u16)>,
) {
    if cl.env_id == Vm::GLOBAL_ENV
        && epoch == BaseGuardEpoch::INITIAL
        && cl.purity_tier == ClosurePurityTier::EligibleFastPlan
        && is_valid_local_slot_name(bound_name)
        && (expr_mentions_symbol(&cl.body, bound_name) || !known_kernels.is_empty())
        && cl
            .fast_plan
            .as_ref()
            .is_none_or(|p| p.self_name.as_deref() != Some(bound_name))
    {
        Rc::make_mut(cl).fast_plan = compile_closure_plan_with_kernels(
            &cl.params,
            &cl.body,
            epoch,
            Some(bound_name),
            known_kernels,
        );
    }
}

/// Counts total occurrences of `Symbol(target_sym)` inside `expr`.
///
/// # Arguments
/// * `expr` - Candidate expression subtree.
/// * `target_sym` - Symbol name to count.
///
/// # Returns
/// Total occurrence count of `Symbol(target_sym)` inside `expr`.
fn count_symbol_mentions(expr: &RVal, target_sym: &str) -> usize {
    match expr {
        RVal::Symbol(s) => usize::from(s == target_sym),
        RVal::Call(lc) => lc.args.iter().fold(
            count_symbol_mentions(&lc.head, target_sym),
            |acc, (_, a)| acc.saturating_add(count_symbol_mentions(a, target_sym)),
        ),
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => 0,
    }
}

/// Returns `true` if `expr` references `target_sym` anywhere in its subtree.
///
/// # Arguments
/// * `expr` - Candidate expression.
/// * `target_sym` - Variable name to check.
///
/// # Returns
/// `true` iff `Symbol(target_sym)` appears inside `expr`.
fn expr_mentions_symbol(expr: &RVal, target_sym: &str) -> bool {
    match expr {
        RVal::Symbol(s) => s == target_sym,
        RVal::Call(lc) => {
            expr_mentions_symbol(&lc.head, target_sym)
                || lc
                    .args
                    .iter()
                    .any(|(_, a)| expr_mentions_symbol(a, target_sym))
        }
        RVal::Null
        | RVal::MissingArg
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => false,
    }
}

/// Active loop patch context during [`PlanBuilder`] bytecode lowering.
struct LoopPatchCtx {
    /// `for_stack` depth at loop entry (used to pop inner `for` iterators on `break`).
    for_depth_on_entry: u16,
    /// `next` target instruction offset (`Some(pc)` for `while`/`repeat`, `None` for `for`).
    continue_target: Option<u32>,
    /// Instruction indices of forward `Jump`s emitted for `next`.
    next_jumps: Vec<usize>,
    /// Instruction indices of forward `Jump`s emitted for `break`.
    break_jumps: Vec<usize>,
}

/// Deferred cold fallback stub emitted at the end of `PlanBuilder::ops` when an entry formal
/// `f64` guard on `SmallF64AxpyLocal` fails at runtime.
struct DeferredAxpyStub {
    /// Instruction index of the guarded `SmallF64AxpyLocal` op.
    axpy_inst_idx: usize,
    /// Target local variable slot.
    slot: LocalSlotIdx,
    /// Target local variable name.
    var_name: String,
    /// Original RHS expression (`x +/- alpha * y`).
    rhs: RVal,
    /// Optional output register when assignment value is consumed.
    dst: Option<RegIdx>,
    /// Instruction PC immediately following the guarded `SmallF64AxpyLocal` op.
    resume_pc: u32,
}

/// Infallible bytecode builder lowering a pre-validated `(params, body)` pair into [`FastRegOp`]s.
struct PlanBuilder {
    /// Root closure body expression (used to check post-loop variable liveness).
    closure_body: RVal,
    /// Generational [`EnvGenId`] of the closure's enclosing lexical scope.
    enclosing_env: EnvGenId,
    /// Pre-resolved lexical upvalue environment hints (`symbol_name -> target_env_gen`).
    upvalue_env_hints: std::collections::BTreeMap<String, EnvGenId>,
    /// Interned generational upvalue capture table.
    upvalues: Vec<UpvalueSlot>,
    /// Optional `.GlobalEnv` self-binding symbol for direct recursive calls.
    self_name: Option<String>,
    /// Registered `.GlobalEnv` native `@rook_fn_*` kernel `(KernelId, arity)` descriptors.
    known_kernels: std::collections::BTreeMap<String, (rook_rt::KernelId, u16)>,
    /// Ordered local variable names (`0..param_count` are formals).
    slot_names: Vec<String>,
    /// Inferred static representation per local slot (`0..slot_names.len()`).
    slot_reps: Vec<SlotStaticRep>,
    /// Formal parameter slots never mutated inside the closure body.
    unmutated_formals: std::collections::BTreeSet<LocalSlotIdx>,
    /// Entry-cached formal `f64` guards `(formal_slot, f64_reg, bool_reg)`.
    entry_f64_formals: Vec<(LocalSlotIdx, F64RegIdx, BoolRegIdx)>,
    /// Compile-time constant `i32` values bound during small-trip `for` loop unrolling (`<= 4`).
    const_i32_bindings: std::collections::BTreeMap<LocalSlotIdx, i32>,
    /// Number of dedicated `f64` registers reserved for `UnboxedF64` local slots.
    reserved_f64_regs: u16,
    /// Formal parameter count.
    param_count: usize,
    /// Next boxed virtual register id (`0` reserved as unused sink register).
    next_reg: u16,
    /// Next unboxed `f64` scalar register id.
    next_f64_reg: u16,
    /// Next unboxed `i32` scalar register id.
    next_i32_reg: u16,
    /// Next unboxed `bool` guard register id.
    next_bool_reg: u16,
    /// Next 4-way S3/S4 call-site PIC index.
    next_pic_slot: u16,
    /// Constant pool.
    consts: Vec<RVal>,
    /// Interned symbol/builtin name pool.
    symbols: Vec<String>,
    /// Emitted bytecode instructions.
    ops: Vec<FastRegOp>,
    /// Cold AXPY deopt stubs emitted after the main `Return` instruction.
    deferred_axpy_stubs: Vec<DeferredAxpyStub>,
    /// Active enclosing loop contexts for `break` / `next`.
    loop_stack: Vec<LoopPatchCtx>,
    /// Current nesting depth of active `for` iterators.
    active_for_depth: u16,
}

impl PlanBuilder {
    /// Allocates a fresh virtual register [`RegIdx`].
    ///
    /// # Returns
    /// Fresh [`RegIdx`].
    const fn alloc_reg(&mut self) -> RegIdx {
        let id = self.next_reg;
        self.next_reg = self.next_reg.saturating_add(1);
        RegIdx::from_raw(id)
    }

    /// Allocates a fresh unboxed `f64` register [`F64RegIdx`].
    ///
    /// # Returns
    /// Fresh [`F64RegIdx`].
    const fn alloc_f64_reg(&mut self) -> F64RegIdx {
        let id = self.next_f64_reg;
        self.next_f64_reg = self.next_f64_reg.saturating_add(1);
        F64RegIdx::from_raw(id)
    }

    /// Allocates a fresh unboxed `i32` register [`I32RegIdx`].
    ///
    /// # Returns
    /// Fresh [`I32RegIdx`].
    const fn alloc_i32_reg(&mut self) -> I32RegIdx {
        let id = self.next_i32_reg;
        self.next_i32_reg = self.next_i32_reg.saturating_add(1);
        I32RegIdx::from_raw(id)
    }

    /// Allocates a fresh 4-way [`PicSlotIdx`] for a 1-argument generic/user call site.
    ///
    /// # Returns
    /// Fresh [`PicSlotIdx`].
    const fn alloc_pic(&mut self) -> PicSlotIdx {
        let id = self.next_pic_slot;
        self.next_pic_slot = self.next_pic_slot.saturating_add(1);
        PicSlotIdx::from_raw(id)
    }

    /// Interns a captured lexical upvalue symbol `sym`, associating it with its pre-resolved
    /// generational [`EnvGenId`] (defaulting to `self.enclosing_env`).
    ///
    /// # Arguments
    /// * `sym` - Captured lexical variable name.
    ///
    /// # Returns
    /// Interned [`UpvalueIdx`].
    fn intern_upvalue(&mut self, sym: &str) -> UpvalueIdx {
        let sym_idx = self.add_symbol(sym);
        let env_gen = self
            .upvalue_env_hints
            .get(sym)
            .copied()
            .unwrap_or(self.enclosing_env);
        if let Some(pos) = self
            .upvalues
            .iter()
            .position(|u| u.sym_idx == sym_idx && u.env_gen == env_gen)
        {
            return UpvalueIdx::from_raw(u16::try_from(pos).unwrap_or(0));
        }
        let idx = u16::try_from(self.upvalues.len()).unwrap_or(0);
        self.upvalues.push(UpvalueSlot { env_gen, sym_idx });
        UpvalueIdx::from_raw(idx)
    }

    /// Allocates or reuses an entry-cached `(F64RegIdx, BoolRegIdx)` pair for an unmutated formal `expr`.
    ///
    /// # Arguments
    /// * `expr` - Candidate formal symbol expression.
    ///
    /// # Returns
    /// `Some((f64_reg, bool_reg))` when `expr` names an unmutated formal parameter.
    fn get_or_alloc_entry_formal_f64(&mut self, expr: &RVal) -> Option<(F64RegIdx, BoolRegIdx)> {
        let RVal::Symbol(s) = expr else {
            return None;
        };
        let slot = self.find_slot(s)?;
        if !self.unmutated_formals.contains(&slot) {
            return None;
        }
        if let Some(&(_, freg, breg)) = self.entry_f64_formals.iter().find(|&&(fs, ..)| fs == slot)
        {
            return Some((freg, breg));
        }
        let freg = self.alloc_f64_reg();
        let bid = self.next_bool_reg;
        self.next_bool_reg = self.next_bool_reg.saturating_add(1);
        let breg = BoolRegIdx::from_raw(bid);
        self.entry_f64_formals.push((slot, freg, breg));
        Some((freg, breg))
    }

    /// Looks up the inferred [`SlotStaticRep`] of `slot`.
    ///
    /// # Arguments
    /// * `slot` - Target [`LocalSlotIdx`].
    ///
    /// # Returns
    /// [`SlotStaticRep`] (`Dynamic` when out of range).
    fn slot_rep(&self, slot: LocalSlotIdx) -> SlotStaticRep {
        self.slot_reps
            .get(slot.index())
            .copied()
            .unwrap_or(SlotStaticRep::Dynamic)
    }

    /// Interns `val` in `self.consts`.
    ///
    /// # Arguments
    /// * `val` - Constant literal [`RVal`].
    ///
    /// # Returns
    /// Constant pool index.
    fn add_const(&mut self, val: RVal) -> u16 {
        if let Some(pos) = self.consts.iter().position(|c| c == &val) {
            return u16::try_from(pos).unwrap_or(0);
        }
        let idx = u16::try_from(self.consts.len()).unwrap_or(0);
        self.consts.push(val);
        idx
    }

    /// Interns `sym` in `self.symbols`.
    ///
    /// # Arguments
    /// * `sym` - Symbol or builtin string.
    ///
    /// # Returns
    /// Symbol pool index.
    fn add_symbol(&mut self, sym: &str) -> u16 {
        if let Some(pos) = self.symbols.iter().position(|s| s == sym) {
            return u16::try_from(pos).unwrap_or(0);
        }
        let idx = u16::try_from(self.symbols.len()).unwrap_or(0);
        self.symbols.push(sym.to_owned());
        idx
    }

    /// Looks up `name` in `self.slot_names`.
    ///
    /// # Arguments
    /// * `name` - Variable name.
    ///
    /// # Returns
    /// `Some(LocalSlotIdx)` if `name` is a formal or local variable.
    fn find_slot(&self, name: &str) -> Option<LocalSlotIdx> {
        self.slot_names
            .iter()
            .position(|s| s == name)
            .map(|i| LocalSlotIdx::from_raw(u16::try_from(i).unwrap_or(0)))
    }

    /// Current instruction offset as `u32`.
    ///
    /// # Returns
    /// Next instruction PC (`u32`).
    fn current_pc(&self) -> u32 {
        u32::try_from(self.ops.len()).unwrap_or(0)
    }

    /// Patches the target PC of a previously emitted jump instruction at `inst_idx`.
    ///
    /// # Arguments
    /// * `inst_idx` - Index in `self.ops`.
    /// * `new_target` - Resolved target PC.
    fn patch_jump(&mut self, inst_idx: usize, new_target: u32) {
        let _ = self
            .ops
            .get_mut(inst_idx)
            .map(|op| op.patch_target(new_target));
    }

    /// Lowers `expr` into `self.ops`, returning the result [`RegIdx`].
    ///
    /// # Arguments
    /// * `expr` - Pre-validated homoiconic R expression.
    /// * `need_val` - Whether the caller reads the resulting [`RegIdx`].
    /// * `in_tail` - Whether `expr` sits in tail return position of the closure.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    fn lower_expr(&mut self, expr: &RVal, need_val: bool, in_tail: bool) -> RegIdx {
        match expr {
            RVal::Symbol(s) => {
                let dst = self.alloc_reg();
                if let Some(slot) = self.find_slot(s) {
                    match self.slot_rep(slot) {
                        SlotStaticRep::UnboxedF64(freg) => {
                            self.ops.push(FastRegOp::BoxF64 { dst, src: freg });
                        }
                        SlotStaticRep::UnboxedI32 { reg, .. } => {
                            self.ops.push(FastRegOp::BoxI32 { dst, src: reg });
                        }
                        SlotStaticRep::FixedF64Vec { sv, .. } => {
                            self.ops.push(FastRegOp::BoxSmallF64Vec { dst, slot, sv });
                        }
                        SlotStaticRep::Dynamic => {
                            self.ops.push(FastRegOp::LoadLocal { dst, slot });
                        }
                    }
                } else if self.enclosing_env.slot == Vm::GLOBAL_ENV {
                    let sym_idx = self.add_symbol(s);
                    self.ops.push(FastRegOp::LoadFree { dst, sym_idx });
                } else {
                    let upval = self.intern_upvalue(s);
                    self.ops.push(FastRegOp::LoadUpvalue { dst, upval });
                }
                dst
            }
            RVal::Call(lc) => self.lower_call(lc, need_val, in_tail),
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => {
                let dst = self.alloc_reg();
                let const_idx = self.add_const(expr.clone());
                self.ops.push(FastRegOp::LoadConst {
                    dst,
                    const_idx,
                    visible: true,
                });
                dst
            }
        }
    }

    /// Lowers an operand taking `take_slot` by move when `expr` is `Symbol(slot_name)` or `(Symbol(slot_name) <op> k)`.
    ///
    /// # Arguments
    /// * `expr` - Operand expression.
    /// * `take_slot` - Optional `(slot_name, LocalSlotIdx)` eligible for `TakeLocal`.
    ///
    /// # Returns
    /// Operand [`RegIdx`].
    fn lower_operand_with_take(
        &mut self,
        expr: &RVal,
        take_slot: Option<(&str, LocalSlotIdx)>,
    ) -> RegIdx {
        if let (RVal::Symbol(s), Some((target_name, slot))) = (expr, take_slot)
            && s == target_name
        {
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::TakeLocal { dst, slot });
            return dst;
        }
        if let (RVal::Call(lc), Some((target_name, slot))) = (expr, take_slot)
            && let Some(kind) = FastArithKind::from_op_str(sym_str(&lc.head))
            && let [(_, a0), (_, a1)] = lc.args.as_slice()
            && matches!(a0, RVal::Symbol(s) if s == target_name)
            && !expr_mentions_symbol(a1, target_name)
        {
            let lhs = self.alloc_reg();
            self.ops.push(FastRegOp::TakeLocal { dst: lhs, slot });
            let rhs = self.lower_expr(a1, true, false);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            });
            return dst;
        }
        self.lower_expr(expr, true, false)
    }

    /// Lowers fused elemental (`Fma`, `Fms`, `SubAdd`, `ScaledMulAdd`, `SumSq2`) or binary arithmetic expressions.
    ///
    /// # Arguments
    /// * `rhs_expr` - Expression to lower.
    /// * `self_slot` - Optional `(lhs_name, LocalSlotIdx)` when lowering `lhs_name <- rhs_expr`.
    ///
    /// # Returns
    /// Computed [`RegIdx`].
    #[allow(clippy::too_many_lines)]
    fn lower_rhs_with_self_update(
        &mut self,
        rhs_expr: &RVal,
        self_slot: Option<(&str, LocalSlotIdx)>,
    ) -> RegIdx {
        if let RVal::Call(lc) = rhs_expr
            && let [(_, a0), (_, a1)] = lc.args.as_slice()
        {
            let head = sym_str(&lc.head);
            if head == "+" {
                if let (Some((x0, x1)), Some((y0, y1))) =
                    (as_binary_call(a0, "*"), as_binary_call(a1, "*"))
                    && let (
                        RVal::Symbol(sx0),
                        RVal::Symbol(sx1),
                        RVal::Symbol(sy0),
                        RVal::Symbol(sy1),
                    ) = (x0, x1, y0, y1)
                    && sx0 == sx1
                    && sy0 == sy1
                {
                    let ra = self.lower_expr(x0, true, false);
                    let rb = self.lower_expr(y0, true, false);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::Elemental {
                        dst,
                        kernel: ElementalKernelOp::SumSq2,
                        a: ra,
                        b: rb,
                        c: RegIdx::from_raw(0),
                    });
                    return dst;
                }
                if let RVal::Call(mul_lc) = a0
                    && sym_str(&mul_lc.head) == "*"
                {
                    let ma = mul_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let mb = mul_lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                    if let Some((lit_e, inner_a)) = as_binary_call(ma, "*")
                        && let Some(sc_rd) = literal_scalar_f64(lit_e)
                    {
                        let take_c = self_slot.filter(|(nm, _)| {
                            !expr_mentions_symbol(inner_a, nm) && !expr_mentions_symbol(mb, nm)
                        });
                        let ra = self.lower_expr(inner_a, true, false);
                        let rb = self.lower_expr(mb, true, false);
                        let rc = self.lower_operand_with_take(a1, take_c);
                        let dst = self.alloc_reg();
                        self.ops.push(FastRegOp::Elemental {
                            dst,
                            kernel: ElementalKernelOp::ScaledMulAdd {
                                scale_bits: sc_rd.to_bits(),
                            },
                            a: ra,
                            b: rb,
                            c: rc,
                        });
                        return dst;
                    }
                    let take_c = self_slot.filter(|(nm, _)| {
                        !expr_mentions_symbol(ma, nm) && !expr_mentions_symbol(mb, nm)
                    });
                    let ra = self.lower_expr(ma, true, false);
                    let rb = self.lower_expr(mb, true, false);
                    let rc = self.lower_operand_with_take(a1, take_c);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::Elemental {
                        dst,
                        kernel: ElementalKernelOp::Fma,
                        a: ra,
                        b: rb,
                        c: rc,
                    });
                    return dst;
                }
                if let RVal::Call(mul_lc) = a1
                    && sym_str(&mul_lc.head) == "*"
                {
                    let ma = mul_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let mb = mul_lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                    let take_c = self_slot.filter(|(nm, _)| {
                        !expr_mentions_symbol(ma, nm) && !expr_mentions_symbol(mb, nm)
                    });
                    let rc = self.lower_operand_with_take(a0, take_c);
                    let ra = self.lower_expr(ma, true, false);
                    let rb = self.lower_expr(mb, true, false);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::Elemental {
                        dst,
                        kernel: ElementalKernelOp::Fma,
                        a: ra,
                        b: rb,
                        c: rc,
                    });
                    return dst;
                }
                if let Some((sa, sb)) = as_binary_call(a0, "-") {
                    let take_c = self_slot.filter(|(nm, _)| {
                        !expr_mentions_symbol(sa, nm) && !expr_mentions_symbol(sb, nm)
                    });
                    let ra = self.lower_expr(sa, true, false);
                    let rb = self.lower_expr(sb, true, false);
                    let rc = self.lower_operand_with_take(a1, take_c);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::Elemental {
                        dst,
                        kernel: ElementalKernelOp::SubAdd,
                        a: ra,
                        b: rb,
                        c: rc,
                    });
                    return dst;
                }
            }
            if head == "-"
                && let Some((ma, mb)) = as_binary_call(a0, "*")
            {
                let take_a = self_slot.filter(|(nm, _)| {
                    !expr_mentions_symbol(mb, nm) && !expr_mentions_symbol(a1, nm)
                });
                let ra = self.lower_operand_with_take(ma, take_a);
                let rb = self.lower_expr(mb, true, false);
                let rc = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Elemental {
                    dst,
                    kernel: ElementalKernelOp::Fms,
                    a: ra,
                    b: rb,
                    c: rc,
                });
                return dst;
            }

            if let Some(kind) = FastArithKind::from_op_str(head) {
                let take_l = self_slot.filter(|(nm, _)| !expr_mentions_symbol(a1, nm));
                let lhs = self.lower_operand_with_take(a0, take_l);
                let rhs = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::BinArith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                });
                return dst;
            }
        }
        self.lower_expr(rhs_expr, true, false)
    }

    /// Lowers a pre-validated [`LangCall`] into `self.ops`.
    ///
    /// # Arguments
    /// * `lc` - Pre-validated call node.
    /// * `need_val` - Whether the expression value is consumed.
    /// * `in_tail` - Whether `lc` sits in tail return position of the closure.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    #[allow(clippy::too_many_lines)]
    fn lower_call(&mut self, lc: &LangCall, need_val: bool, in_tail: bool) -> RegIdx {
        let head = sym_str(&lc.head);

        match head {
            "{" => {
                if lc.args.is_empty() {
                    let dst = self.alloc_reg();
                    let const_idx = self.add_const(RVal::Null);
                    self.ops.push(FastRegOp::LoadConst {
                        dst,
                        const_idx,
                        visible: true,
                    });
                    return dst;
                }
                let last_idx = lc.args.len().saturating_sub(1);
                let mut last_reg = RegIdx::from_raw(0);
                for (i, (_, stmt)) in lc.args.iter().enumerate() {
                    let is_last = i == last_idx;
                    last_reg = self.lower_expr(stmt, is_last && need_val, is_last && in_tail);
                }
                last_reg
            }
            "(" => {
                let inner = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let src = self.lower_expr(inner, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::MoveReg {
                    dst,
                    src,
                    visible: true,
                });
                dst
            }
            "if" => self.lower_if(&lc.args, need_val, in_tail),
            "while" => self.lower_while(&lc.args, need_val),
            "repeat" => self.lower_repeat(&lc.args, need_val),
            "for" => self.lower_for(&lc.args, need_val),
            "break" => {
                let target_depth = self.loop_stack.last().map_or(0, |l| l.for_depth_on_entry);
                if self.active_for_depth > target_depth {
                    self.ops.push(FastRegOp::ForRangePop { target_depth });
                }
                let j_idx = self.ops.len();
                self.ops.push(FastRegOp::Jump { target_pc: 0 });
                let _ = self
                    .loop_stack
                    .last_mut()
                    .map(|l| l.break_jumps.push(j_idx));
                self.alloc_reg()
            }
            "next" => {
                let cont_opt = self.loop_stack.last().and_then(|l| l.continue_target);
                if let Some(target_pc) = cont_opt {
                    self.ops.push(FastRegOp::Jump { target_pc });
                } else {
                    let j_idx = self.ops.len();
                    self.ops.push(FastRegOp::Jump { target_pc: 0 });
                    let _ = self.loop_stack.last_mut().map(|l| l.next_jumps.push(j_idx));
                }
                self.alloc_reg()
            }
            "return" => {
                let ret_reg = if let Some((_, a0)) = lc.args.first() {
                    self.lower_expr(a0, true, self.active_for_depth == 0)
                } else {
                    let dst = self.alloc_reg();
                    let const_idx = self.add_const(RVal::Null);
                    self.ops.push(FastRegOp::LoadConst {
                        dst,
                        const_idx,
                        visible: true,
                    });
                    dst
                };
                if self.active_for_depth > 0 {
                    self.ops.push(FastRegOp::ForRangePop { target_depth: 0 });
                }
                self.ops.push(FastRegOp::Return { src: ret_reg });
                ret_reg
            }
            "<<-" => {
                let var_name = lc.args.first().map_or("", |(_, v)| sym_str(v));
                let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let src = self.lower_expr(rhs, true, false);
                let upval = self.intern_upvalue(var_name);
                let dst = need_val.then(|| self.alloc_reg());
                self.ops.push(FastRegOp::StoreUpvalue { upval, src, dst });
                dst.unwrap_or(RegIdx::from_raw(0))
            }
            "<-" | ":=" | "=" => self.lower_assign_call(lc, need_val),
            "&&" | "||" => {
                let is_or = head == "||";
                let l_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let r_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let lhs = self.lower_expr(l_e, true, false);
                let dst = self.alloc_reg();
                let sc_idx = self.ops.len();
                self.ops.push(FastRegOp::ShortCircuitJump {
                    lhs,
                    is_or,
                    dst,
                    done_pc: 0,
                });
                let rhs = self.lower_expr(r_e, true, false);
                self.ops.push(FastRegOp::ShortCircuitCombine {
                    lhs,
                    rhs,
                    is_or,
                    dst,
                });
                let done_pc = self.current_pc();
                self.patch_jump(sc_idx, done_pc);
                dst
            }
            "!" => {
                let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let src = self.lower_expr(a0, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Unary {
                    dst,
                    kind: FastUnaryKind::Not,
                    src,
                });
                dst
            }
            "+" | "-" => {
                if lc.args.len() == 1 {
                    let kind = FastUnaryKind::from_op_str(head).unwrap_or(FastUnaryKind::Plus);
                    let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let src = self.lower_expr(a0, true, false);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::Unary { dst, kind, src });
                    dst
                } else {
                    self.lower_rhs_with_self_update(&RVal::Call(Rc::new(lc.clone())), None)
                }
            }
            "*" | "/" | "^" | "%%" | "%/%" => {
                self.lower_rhs_with_self_update(&RVal::Call(Rc::new(lc.clone())), None)
            }
            "==" | "!=" | "<" | "<=" | ">" | ">=" => {
                let kind = FastCmpKind::from_op_str(head).unwrap_or(FastCmpKind::Eq);
                let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let lhs = self.lower_expr(a0, true, false);
                let rhs = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Cmp {
                    dst,
                    kind,
                    lhs,
                    rhs,
                });
                dst
            }
            "&" | "|" => {
                let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let lhs = self.lower_expr(a0, true, false);
                let rhs = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::VecLogic {
                    dst,
                    is_or: head == "|",
                    lhs,
                    rhs,
                });
                dst
            }
            ":" => {
                let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let start = self.lower_expr(a0, true, false);
                let end = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Colon { dst, start, end });
                dst
            }
            "[" | "[[" => {
                let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let base = self.lower_expr(a0, true, false);
                let index = self.lower_expr(a1, true, false);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Subset1D {
                    dst,
                    is_double_bracket: head == "[[",
                    base,
                    index,
                });
                dst
            }
            "$" => {
                let base_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let fname = dollar_field_name(lc).unwrap_or("");
                let base = self.lower_expr(base_e, true, false);
                let field_sym_idx = self.add_symbol(fname);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Dollar {
                    dst,
                    base,
                    field_sym_idx,
                });
                dst
            }
            _ => {
                if head == "sum"
                    && let [(None, sum_arg)] = lc.args.as_slice()
                    && let Some((vec_e, lim_e, masked_non_nan)) = match_count_le_sum_arg(sum_arg)
                {
                    let vec_reg = self.lower_expr(vec_e, true, false);
                    let lim_reg = self.lower_expr(lim_e, true, false);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::CountLeF64 {
                        dst,
                        vec_reg,
                        lim_reg,
                        masked_non_nan,
                    });
                    return dst;
                }
                if self.self_name.as_deref() == Some(head)
                    && lc.args.len() == self.param_count
                    && lc.args.iter().all(|(t, _)| t.is_none())
                {
                    let mut arg_regs = Vec::with_capacity(lc.args.len());
                    for (_, a_expr) in &lc.args {
                        arg_regs.push(self.lower_expr(a_expr, true, false));
                    }
                    let sym_idx = self.add_symbol(head);
                    let payload = Box::new(SelfCallPayload {
                        sym_idx,
                        arg_regs: arg_regs.into_boxed_slice(),
                        raw_args: lc.args.clone().into_boxed_slice(),
                    });
                    if in_tail {
                        self.ops.push(FastRegOp::TailSelfCall { payload });
                        return RegIdx::from_raw(0);
                    }
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::SelfCall { dst, payload });
                    return dst;
                }
                if self.find_slot(head).is_none()
                    && let Some(&(kernel_id, arity)) = self.known_kernels.get(head)
                    && lc.args.len() == usize::from(arity)
                    && lc.args.iter().all(|(t, _)| t.is_none())
                {
                    let mut arg_regs = Vec::with_capacity(lc.args.len());
                    for (_, a_expr) in &lc.args {
                        arg_regs.push(self.lower_expr(a_expr, true, false));
                    }
                    let sym_idx = self.add_symbol(head);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::CallNativeKernel {
                        dst,
                        payload: Box::new(NativeCallPayload {
                            kernel_id,
                            sym_idx,
                            arg_regs: arg_regs.into_boxed_slice(),
                            raw_args: lc.args.clone().into_boxed_slice(),
                        }),
                    });
                    return dst;
                }
                if is_direct_fast_builtin(head) {
                    let mut compiled_args = Vec::with_capacity(lc.args.len());
                    for (tag, a_expr) in &lc.args {
                        let r = self.lower_expr(a_expr, true, false);
                        compiled_args.push((tag.clone(), r));
                    }
                    let sym_idx = self.add_symbol(head);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::CallBuiltin {
                        dst,
                        sym_idx,
                        args: compiled_args.into_boxed_slice(),
                    });
                    dst
                } else {
                    let local_callee = self.find_slot(head);
                    let sym_idx = self.add_symbol(head);
                    let dst = self.alloc_reg();
                    if local_callee.is_none()
                        && lc.args.len() == 1
                        && lc.args.first().is_some_and(|(t, _)| t.is_none())
                    {
                        let pic = self.alloc_pic();
                        self.ops.push(FastRegOp::CallGeneric {
                            dst,
                            pic,
                            sym_idx,
                            raw_args: lc.args.clone().into_boxed_slice(),
                        });
                    } else {
                        self.ops.push(FastRegOp::CallDynamic {
                            dst,
                            local_callee,
                            sym_idx,
                            raw_args: lc.args.clone().into_boxed_slice(),
                        });
                    }
                    dst
                }
            }
        }
    }

    /// Emits a conditional false-branch jump (`JumpIfNotCmp` when `cond_expr` is an untagged binary
    /// comparison, otherwise `JumpIfFalse`) and returns its instruction index for forward patching.
    ///
    /// # Arguments
    /// * `cond_expr` - Condition expression.
    ///
    /// # Returns
    /// Emitted branch instruction index in `self.ops`.
    fn lower_cond_jump_false(&mut self, cond_expr: &RVal) -> usize {
        if let RVal::Call(lc) = cond_expr
            && let Some(kind) = FastCmpKind::from_op_str(sym_str(&lc.head))
            && let [(None, a0), (None, a1)] = lc.args.as_slice()
        {
            let lhs = self.lower_expr(a0, true, false);
            let rhs = self.lower_expr(a1, true, false);
            let j_idx = self.ops.len();
            self.ops.push(FastRegOp::JumpIfNotCmp {
                kind,
                lhs,
                rhs,
                target_pc: 0,
            });
            return j_idx;
        }
        let cond = self.lower_expr(cond_expr, true, false);
        let j_idx = self.ops.len();
        self.ops.push(FastRegOp::JumpIfFalse { cond, target_pc: 0 });
        j_idx
    }

    /// Lowers `if (cond) then_expr [else else_expr]`.
    ///
    /// # Arguments
    /// * `args` - `[cond, then_expr, optional_else_expr]`.
    /// * `need_val` - Whether the result register is read.
    /// * `in_tail` - Whether this `if` sits in tail return position of the closure.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_if(
        &mut self,
        args: &[(Option<String>, RVal)],
        need_val: bool,
        in_tail: bool,
    ) -> RegIdx {
        let c_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let t_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let j_false = self.lower_cond_jump_false(c_e);
        let out_reg = self.alloc_reg();
        let t_reg = self.lower_expr(t_e, need_val, in_tail);
        if need_val {
            self.ops.push(FastRegOp::MoveReg {
                dst: out_reg,
                src: t_reg,
                visible: true,
            });
        }
        let j_end = self.ops.len();
        self.ops.push(FastRegOp::Jump { target_pc: 0 });
        let false_pc = self.current_pc();
        self.patch_jump(j_false, false_pc);

        if let Some((_, e_e)) = args.get(2) {
            let e_reg = self.lower_expr(e_e, need_val, in_tail);
            if need_val {
                self.ops.push(FastRegOp::MoveReg {
                    dst: out_reg,
                    src: e_reg,
                    visible: true,
                });
            }
        } else {
            let const_idx = self.add_const(RVal::Null);
            self.ops.push(FastRegOp::LoadConst {
                dst: out_reg,
                const_idx,
                visible: false,
            });
        }
        let end_pc = self.current_pc();
        self.patch_jump(j_end, end_pc);
        out_reg
    }

    /// Lowers `while (cond) body` returning invisible `NULL` when `need_val` is `true`.
    ///
    /// # Arguments
    /// * `args` - `[cond_expr, body_expr]`.
    /// * `need_val` - Whether loop return value (`invisible(NULL)`) is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_while(&mut self, args: &[(Option<String>, RVal)], need_val: bool) -> RegIdx {
        let c_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let b_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let head_pc = self.current_pc();
        self.loop_stack.push(LoopPatchCtx {
            for_depth_on_entry: self.active_for_depth,
            continue_target: Some(head_pc),
            next_jumps: Vec::new(),
            break_jumps: Vec::new(),
        });
        let j_exit = self.lower_cond_jump_false(c_e);
        let _ = self.lower_expr(b_e, false, false);
        self.ops.push(FastRegOp::Jump { target_pc: head_pc });
        let exit_pc = self.current_pc();
        self.patch_jump(j_exit, exit_pc);
        let _ = self.loop_stack.pop().map(|ctx| {
            for b_idx in ctx.break_jumps {
                self.patch_jump(b_idx, exit_pc);
            }
        });
        self.emit_loop_null(need_val)
    }

    /// Lowers `repeat body` returning invisible `NULL` when `need_val` is `true`.
    ///
    /// # Arguments
    /// * `args` - `[body_expr]`.
    /// * `need_val` - Whether loop return value (`invisible(NULL)`) is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_repeat(&mut self, args: &[(Option<String>, RVal)], need_val: bool) -> RegIdx {
        let b_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let head_pc = self.current_pc();
        self.loop_stack.push(LoopPatchCtx {
            for_depth_on_entry: self.active_for_depth,
            continue_target: Some(head_pc),
            next_jumps: Vec::new(),
            break_jumps: Vec::new(),
        });
        let _ = self.lower_expr(b_e, false, false);
        self.ops.push(FastRegOp::Jump { target_pc: head_pc });
        let exit_pc = self.current_pc();
        let _ = self.loop_stack.pop().map(|ctx| {
            for b_idx in ctx.break_jumps {
                self.patch_jump(b_idx, exit_pc);
            }
        });
        self.emit_loop_null(need_val)
    }

    /// Lowers `for (var in seq) body` using [`FastRegOp::ForRangeInit`] + [`FastRegOp::ForRangeStep`].
    ///
    /// # Arguments
    /// * `args` - `[Symbol(var), seq_expr, body_expr]`.
    /// * `need_val` - Whether loop return value (`invisible(NULL)`) is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    #[allow(clippy::too_many_lines)]
    fn lower_for(&mut self, args: &[(Option<String>, RVal)], need_val: bool) -> RegIdx {
        let vname = args.first().map_or("", |(_, v)| sym_str(v));
        let var_slot = self.find_slot(vname).unwrap_or(LocalSlotIdx::from_raw(0));
        let seq_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let body_e = args.get(2).map_or(&RVal::Null, |(_, v)| v);
        let mb_done_jump = self.try_emit_mandelbrot_for(vname, var_slot, seq_e, body_e);

        if let Some((a0, a1)) = as_binary_call(seq_e, ":")
            && let SlotStaticRep::UnboxedI32 { reg: iv_reg, .. } = self.slot_rep(var_slot)
        {
            if !expr_has_loop_transfer(body_e)
                && let (Some(lo), Some(hi)) = (
                    self.eval_compile_time_i32(a0),
                    self.eval_compile_time_i32(a1),
                )
                && lo.abs_diff(hi) < 4
            {
                let step: i64 = if lo <= hi { 1 } else { -1 };
                let trips = i64::from(hi).abs_diff(i64::from(lo)).saturating_add(1);
                let mut cur = i64::from(lo);
                for _ in 0..trips {
                    let k = i32::try_from(cur).unwrap_or(0);
                    self.ops.push(FastRegOp::LoadConstI32 {
                        dst: iv_reg,
                        raw: k,
                    });
                    self.const_i32_bindings.insert(var_slot, k);
                    let _ = self.lower_expr(body_e, false, false);
                    cur = cur.saturating_add(step);
                }
                self.const_i32_bindings.remove(&var_slot);
                return self.emit_loop_null(need_val);
            }
            let start = self.lower_i32_temp(a0);
            let end = self.lower_i32_temp(a1);
            self.ops.push(FastRegOp::ForIntRangeInit {
                iv: iv_reg,
                start,
                end,
            });
            let step_pc = self.current_pc();
            let step_idx = self.ops.len();
            let body_pc = step_pc.saturating_add(1);
            self.ops.push(FastRegOp::ForIntRangeStep {
                body_pc,
                exit_pc: 0,
            });
            let entry_depth = self.active_for_depth;
            self.active_for_depth = self.active_for_depth.saturating_add(1);
            self.loop_stack.push(LoopPatchCtx {
                for_depth_on_entry: entry_depth,
                continue_target: None,
                next_jumps: Vec::new(),
                break_jumps: Vec::new(),
            });
            let _ = self.lower_expr(body_e, false, false);
            self.ops.push(FastRegOp::Jump { target_pc: step_pc });
            self.active_for_depth = entry_depth;
            let exit_pc = self.current_pc();
            self.patch_jump(step_idx, exit_pc);
            let _ = self.loop_stack.pop().map(|ctx| {
                for n_idx in ctx.next_jumps {
                    self.patch_jump(n_idx, step_pc);
                }
                for b_idx in ctx.break_jumps {
                    self.patch_jump(b_idx, exit_pc);
                }
            });
            return self.emit_loop_null(need_val);
        }

        let seq_src = self.lower_expr(seq_e, true, false);
        let init_idx = self.ops.len();
        self.ops.push(FastRegOp::ForRangeInit {
            seq_src,
            var_slot,
            exit_pc: 0,
        });

        let step_pc = self.current_pc();
        let step_idx = self.ops.len();
        let body_pc = step_pc.saturating_add(1);
        let write_var = expr_mentions_symbol(body_e, vname) || expr_has_loop_transfer(body_e);
        self.ops.push(FastRegOp::ForRangeStep {
            var_slot,
            write_var,
            body_pc,
            exit_pc: 0,
        });

        let entry_depth = self.active_for_depth;
        self.active_for_depth = self.active_for_depth.saturating_add(1);
        self.loop_stack.push(LoopPatchCtx {
            for_depth_on_entry: entry_depth,
            continue_target: None,
            next_jumps: Vec::new(),
            break_jumps: Vec::new(),
        });

        let _ = self.lower_expr(body_e, false, false);
        self.ops.push(FastRegOp::Jump { target_pc: step_pc });

        self.active_for_depth = entry_depth;
        let exit_pc = self.current_pc();
        self.patch_jump(init_idx, exit_pc);
        self.patch_jump(step_idx, exit_pc);
        if let Some(j_done) = mb_done_jump {
            self.patch_jump(j_done, exit_pc);
        }
        let _ = self.loop_stack.pop().map(|ctx| {
            for n_idx in ctx.next_jumps {
                self.patch_jump(n_idx, step_pc);
            }
            for b_idx in ctx.break_jumps {
                self.patch_jump(b_idx, exit_pc);
            }
        });
        self.emit_loop_null(need_val)
    }

    /// Emits [`FastRegOp::MandelbrotRecurrenceLoop`] ahead of the standard `for` loop fallback when
    /// `for (iv in 1L:max_iter)` executes a coupled 2-D vector recurrence with loop-local squares.
    ///
    /// # Arguments
    /// * `vname` - Loop induction variable name.
    /// * `var_slot` - Loop induction [`LocalSlotIdx`].
    /// * `seq_e` - Header sequence expression (`1L:max_iter`).
    /// * `body_e` - Loop body expression.
    ///
    /// # Returns
    /// `Some(done_jump_idx)` to patch to `exit_pc` when matched, else `None`.
    #[allow(clippy::similar_names)]
    fn try_emit_mandelbrot_for(
        &mut self,
        vname: &str,
        var_slot: LocalSlotIdx,
        seq_e: &RVal,
        body_e: &RVal,
    ) -> Option<usize> {
        if self.slot_rep(var_slot) != SlotStaticRep::Dynamic {
            return None;
        }
        let (s0, max_e) = as_binary_call(seq_e, ":")?;
        if literal_finite_i32(s0) != Some(1) {
            return None;
        }
        let (zr_n, zi_n, zr2_n, zi2_n, cr_n, ci_n, scale_bits) =
            match_mandelbrot_body(vname, body_e)?;
        if count_symbol_mentions(&self.closure_body, zr2_n) != count_symbol_mentions(body_e, zr2_n)
            || count_symbol_mentions(&self.closure_body, zi2_n)
                != count_symbol_mentions(body_e, zi2_n)
        {
            return None;
        }
        let zr_slot = self.find_slot(zr_n).unwrap_or(LocalSlotIdx::from_raw(0));
        let zi_slot = self.find_slot(zi_n).unwrap_or(LocalSlotIdx::from_raw(0));
        let cr_slot = self.find_slot(cr_n)?;
        let ci_slot = self.find_slot(ci_n)?;
        if [zr_slot, zi_slot, cr_slot, ci_slot]
            .into_iter()
            .any(|s| self.slot_rep(s) != SlotStaticRep::Dynamic)
        {
            return None;
        }
        let max_iter_reg = self.lower_expr(max_e, true, false);
        let mb_idx = self.ops.len();
        self.ops.push(FastRegOp::MandelbrotRecurrenceLoop {
            payload: Box::new(MandelbrotLoopPayload {
                max_iter_reg,
                iv_slot: var_slot,
                zr_slot,
                zi_slot,
                cr_slot,
                ci_slot,
                scale_bits,
                fallback_pc: 0,
            }),
        });
        let j_done = self.ops.len();
        self.ops.push(FastRegOp::Jump { target_pc: 0 });
        let fb_pc = self.current_pc();
        self.patch_jump(mb_idx, fb_pc);
        Some(j_done)
    }

    /// Emits invisible `NULL` after a loop when `need_val` is `true` (elided when `!need_val`).
    ///
    /// # Arguments
    /// * `need_val` - Whether caller reads the returned register.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn emit_loop_null(&mut self, need_val: bool) -> RegIdx {
        if !need_val {
            return RegIdx::from_raw(0);
        }
        let dst = self.alloc_reg();
        let const_idx = self.add_const(RVal::Null);
        self.ops.push(FastRegOp::LoadConst {
            dst,
            const_idx,
            visible: false,
        });
        dst
    }

    /// Emits all deferred cold fallback stubs queued for guarded `SmallF64AxpyLocal` instructions.
    fn emit_deferred_axpy_stubs(&mut self) {
        let stubs = core::mem::take(&mut self.deferred_axpy_stubs);
        for stub in stubs {
            let deopt_pc = self.current_pc();
            self.patch_jump(stub.axpy_inst_idx, deopt_pc);
            let fb_src =
                self.lower_rhs_with_self_update(&stub.rhs, Some((&stub.var_name, stub.slot)));
            self.ops.push(FastRegOp::StoreLocal {
                slot: stub.slot,
                src: fb_src,
                dst: stub.dst,
            });
            self.ops.push(FastRegOp::Jump {
                target_pc: stub.resume_pc,
            });
        }
    }

    /// Lowers a `lhs <- rhs` or `var[idx] <- rhs` assignment call, dispatching unboxed scalar and
    /// small-vector SROA opcodes when `slot` has a specialized [`SlotStaticRep`].
    ///
    /// # Arguments
    /// * `lc` - Assignment [`LangCall`].
    /// * `need_val` - Whether the assignment's invisible value is consumed.
    ///
    /// # Returns
    /// Output [`RegIdx`] (`RegIdx(0)` when `!need_val`).
    #[allow(clippy::too_many_lines)]
    fn lower_assign_call(&mut self, lc: &LangCall, need_val: bool) -> RegIdx {
        let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
        let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
        if let RVal::Symbol(var_name) = lhs {
            let slot = self
                .find_slot(var_name)
                .unwrap_or(LocalSlotIdx::from_raw(0));
            match self.slot_rep(slot) {
                SlotStaticRep::UnboxedF64(freg) => {
                    self.lower_f64_into(rhs, freg);
                    if let Some(dst) = need_val.then(|| self.alloc_reg()) {
                        self.ops.push(FastRegOp::BoxF64 { dst, src: freg });
                        return dst;
                    }
                    return RegIdx::from_raw(0);
                }
                SlotStaticRep::UnboxedI32 { reg, .. } => {
                    self.lower_i32_into(rhs, reg);
                    if let Some(dst) = need_val.then(|| self.alloc_reg()) {
                        self.ops.push(FastRegOp::BoxI32 { dst, src: reg });
                        return dst;
                    }
                    return RegIdx::from_raw(0);
                }
                SlotStaticRep::FixedF64Vec { len, sv } => {
                    if let Some(axpy) =
                        match_small_axpy_reps(rhs, len, &self.slot_names, &self.slot_reps)
                    {
                        let x_sv = self.slot_rep(axpy.x_slot).small_vec_or_zero();
                        let y_sv = self.slot_rep(axpy.y_slot).small_vec_or_zero();
                        let dst = need_val.then(|| self.alloc_reg());
                        if let Some(alpha) = self.try_lower_f64_temp(axpy.alpha_expr) {
                            self.ops.push(FastRegOp::SmallF64AxpyLocal {
                                dst_slot: slot,
                                dst_sv: sv,
                                x_slot: axpy.x_slot,
                                x_sv,
                                alpha,
                                y_slot: axpy.y_slot,
                                y_sv,
                                negate_term: axpy.negate_term,
                                guard_bool: None,
                                dst,
                            });
                            return dst.unwrap_or(RegIdx::from_raw(0));
                        }
                        if let Some((freg, breg)) =
                            self.get_or_alloc_entry_formal_f64(axpy.alpha_expr)
                        {
                            let axpy_inst_idx = self.ops.len();
                            self.ops.push(FastRegOp::SmallF64AxpyLocal {
                                dst_slot: slot,
                                dst_sv: sv,
                                x_slot: axpy.x_slot,
                                x_sv,
                                alpha: freg,
                                y_slot: axpy.y_slot,
                                y_sv,
                                negate_term: axpy.negate_term,
                                guard_bool: Some((breg, 0)),
                                dst,
                            });
                            let resume_pc = self.current_pc();
                            self.deferred_axpy_stubs.push(DeferredAxpyStub {
                                axpy_inst_idx,
                                slot,
                                var_name: var_name.clone(),
                                rhs: rhs.clone(),
                                dst,
                                resume_pc,
                            });
                            return dst.unwrap_or(RegIdx::from_raw(0));
                        }
                        let alpha_boxed = self.lower_expr(axpy.alpha_expr, true, false);
                        let alpha_f64 = self.alloc_f64_reg();
                        let guard_idx = self.ops.len();
                        self.ops.push(FastRegOp::UnboxF64Guard {
                            dst: alpha_f64,
                            src: alpha_boxed,
                            deopt_pc: 0,
                        });
                        self.ops.push(FastRegOp::SmallF64AxpyLocal {
                            dst_slot: slot,
                            dst_sv: sv,
                            x_slot: axpy.x_slot,
                            x_sv,
                            alpha: alpha_f64,
                            y_slot: axpy.y_slot,
                            y_sv,
                            negate_term: axpy.negate_term,
                            guard_bool: None,
                            dst,
                        });
                        let j_done = self.ops.len();
                        self.ops.push(FastRegOp::Jump { target_pc: 0 });
                        let deopt_pc = self.current_pc();
                        self.patch_jump(guard_idx, deopt_pc);
                        let fb_src = self.lower_rhs_with_self_update(rhs, Some((var_name, slot)));
                        self.ops.push(FastRegOp::StoreLocal {
                            slot,
                            src: fb_src,
                            dst,
                        });
                        let done_pc = self.current_pc();
                        self.patch_jump(j_done, done_pc);
                        return dst.unwrap_or(RegIdx::from_raw(0));
                    }
                    let c_args = call_args_slice(rhs);
                    if !need_val
                        && c_args.iter().all(|(_, a_e)| {
                            literal_scalar_f64(a_e).is_some_and(|d| d.to_bits() == 0)
                        })
                    {
                        self.ops.push(FastRegOp::ResetZeroSmallF64Vec {
                            sv,
                            len: u8::try_from(len).unwrap_or(1),
                        });
                        return RegIdx::from_raw(0);
                    }
                    let mut elems = Vec::with_capacity(c_args.len());
                    for (_, a_e) in c_args {
                        elems.push(self.lower_f64_temp(a_e));
                    }
                    let dst = need_val.then(|| self.alloc_reg());
                    self.ops.push(FastRegOp::ConstructSmallF64Vec {
                        slot,
                        sv,
                        elems: elems.into_boxed_slice(),
                        dst,
                    });
                    return dst.unwrap_or(RegIdx::from_raw(0));
                }
                SlotStaticRep::Dynamic => {}
            }
            let src = self.lower_rhs_with_self_update(rhs, Some((var_name, slot)));
            let dst = need_val.then(|| self.alloc_reg());
            self.ops.push(FastRegOp::StoreLocal { slot, src, dst });
            dst.unwrap_or(RegIdx::from_raw(0))
        } else {
            let (sub_head, var_name, idx_e) =
                extract_subassign_lhs(lhs).unwrap_or(("[", "", &RVal::Null));
            let slot = self
                .find_slot(var_name)
                .unwrap_or(LocalSlotIdx::from_raw(0));
            if sub_head == "["
                && let SlotStaticRep::FixedF64Vec { sv, .. } = self.slot_rep(slot)
            {
                if !need_val && self.try_emit_vec_add_scaled_prod(slot, sv, idx_e, rhs) {
                    return RegIdx::from_raw(0);
                }
                let idx = self.lower_i32_temp(idx_e);
                let val = self.lower_f64_temp(rhs);
                let dst = need_val.then(|| self.alloc_reg());
                self.ops.push(FastRegOp::VecSetF64ByI32InPlace {
                    slot,
                    sv,
                    idx,
                    val,
                    dst,
                });
                return dst.unwrap_or(RegIdx::from_raw(0));
            }
            let index = self.lower_expr(idx_e, true, false);
            let value = self.lower_expr(rhs, true, false);
            let dst = need_val.then(|| self.alloc_reg());
            self.ops.push(FastRegOp::SubassignLocal1D {
                slot,
                is_double_bracket: sub_head == "[[",
                index,
                value,
                dst,
            });
            dst.unwrap_or(RegIdx::from_raw(0))
        }
    }

    /// Attempts to lower `expr` as a pure unboxed `f64` scalar expression, returning `None` if `expr`
    /// is not statically proven `F64Scalar`.
    ///
    /// # Arguments
    /// * `expr` - Candidate scalar `double` expression.
    ///
    /// # Returns
    /// `Some(F64RegIdx)` on success, else `None`.
    #[allow(clippy::too_many_lines)]
    fn try_lower_f64_temp(&mut self, expr: &RVal) -> Option<F64RegIdx> {
        let expr = unwrap_parens(expr);
        if let Some(rd) = literal_scalar_f64(expr) {
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::LoadConstF64 {
                dst,
                bits: rd.to_bits(),
            });
            return Some(dst);
        }
        if let RVal::Symbol(s) = expr {
            let slot = self.find_slot(s)?;
            if let SlotStaticRep::UnboxedF64(freg) = self.slot_rep(slot) {
                return Some(freg);
            }
            return None;
        }
        if let Some(inner) = as_unary_call(expr, "+") {
            return self.try_lower_f64_temp(inner);
        }
        if let Some(inner) = as_unary_call(expr, "-") {
            let src = self.try_lower_f64_temp(inner)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64UnaryNeg { dst, src });
            return Some(dst);
        }
        if let Some((a0, a1)) = as_binary_call(expr, "+") {
            if let Some(eps_rd) = literal_scalar_f64(a1)
                && let Some((ea, eb, ec)) = extract_sum_sq3_exprs(a0)
            {
                let a = self.try_lower_f64_temp(ea)?;
                let b = self.try_lower_f64_temp(eb)?;
                let c = self.try_lower_f64_temp(ec)?;
                let dst = self.alloc_f64_reg();
                self.ops.push(FastRegOp::F64SumSq3Eps {
                    dst,
                    a,
                    b,
                    c,
                    eps_bits: eps_rd.to_bits(),
                });
                return Some(dst);
            }
            if let Some((ma, mb)) = as_binary_call(a1, "*") {
                let c = self.try_lower_f64_temp(a0)?;
                let a = self.try_lower_f64_temp(ma)?;
                let b = self.try_lower_f64_temp(mb)?;
                let dst = self.alloc_f64_reg();
                self.ops.push(FastRegOp::F64Fma { dst, a, b, c });
                return Some(dst);
            }
            if let Some((ma, mb)) = as_binary_call(a0, "*") {
                let a = self.try_lower_f64_temp(ma)?;
                let b = self.try_lower_f64_temp(mb)?;
                let c = self.try_lower_f64_temp(a1)?;
                let dst = self.alloc_f64_reg();
                self.ops.push(FastRegOp::F64Fma { dst, a, b, c });
                return Some(dst);
            }
        }
        if let Some((l_sub, r_sub)) = as_binary_call(expr, "-")
            && let (Some((RVal::Symbol(lv_nm), li_e)), Some((RVal::Symbol(rv_nm), ri_e))) =
                (as_binary_call(l_sub, "["), as_binary_call(r_sub, "["))
            && lv_nm == rv_nm
            && let Some(base_slot) = self.find_slot(lv_nm)
            && let SlotStaticRep::FixedF64Vec { sv, .. } = self.slot_rep(base_slot)
        {
            let idx_a = self.try_lower_i32_temp(li_e)?;
            let idx_b = self.try_lower_i32_temp(ri_e)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::VecSubPairF64 {
                dst,
                base_slot,
                sv,
                idx_a,
                idx_b,
            });
            return Some(dst);
        }
        if let Some((num_e, den_e)) = as_binary_call(expr, "/")
            && literal_scalar_f64(num_e).is_some_and(|d| d == RDouble::ONE)
            && let Some(r_expr) = extract_r_times_sqrt_r(den_e)
        {
            let src = self.try_lower_f64_temp(r_expr)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64InvR3 { dst, src });
            return Some(dst);
        }
        let RVal::Call(lc) = expr else {
            return None;
        };
        let head = sym_str(&lc.head);
        if let Some(kind) = FastArithKind::from_op_str(head)
            && let [(None, a0), (None, a1)] = lc.args.as_slice()
        {
            let lhs = self.try_lower_f64_temp(a0)?;
            let rhs = self.try_lower_f64_temp(a1)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64Arith {
                dst,
                kind,
                lhs,
                rhs,
            });
            return Some(dst);
        }
        if let Some(op) = FastMath1Op::from_name(head)
            && let [(None, a0)] = lc.args.as_slice()
        {
            let src = self.try_lower_f64_temp(a0)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::F64Math1 { dst, op, src });
            return Some(dst);
        }
        if let Some((RVal::Symbol(vname), idx_e)) = as_binary_call(expr, "[")
            && let Some(base_slot) = self.find_slot(vname)
            && let SlotStaticRep::FixedF64Vec { sv, .. } = self.slot_rep(base_slot)
        {
            let idx = self.try_lower_i32_temp(idx_e)?;
            let dst = self.alloc_f64_reg();
            self.ops.push(FastRegOp::VecGetF64ByI32 {
                dst,
                base_slot,
                sv,
                idx,
            });
            return Some(dst);
        }
        None
    }

    /// Lowers a pre-validated `F64Scalar` expression into an [`F64RegIdx`].
    ///
    /// # Arguments
    /// * `expr` - Validated `F64Scalar` expression.
    ///
    /// # Returns
    /// Resulting [`F64RegIdx`].
    fn lower_f64_temp(&mut self, expr: &RVal) -> F64RegIdx {
        self.try_lower_f64_temp(expr)
            .unwrap_or(F64RegIdx::from_raw(0))
    }

    /// Lowers a pre-validated `F64Scalar` expression and writes its value into `target`.
    ///
    /// # Arguments
    /// * `expr` - Validated `F64Scalar` expression.
    /// * `target` - Destination [`F64RegIdx`].
    fn lower_f64_into(&mut self, expr: &RVal, target: F64RegIdx) {
        let src = self.lower_f64_temp(expr);
        if src == target {
            return;
        }
        if src.raw() >= self.reserved_f64_regs {
            let _ = self
                .ops
                .last_mut()
                .map(|last| rewrite_f64_dst(last, src, target));
            return;
        }
        self.ops.push(FastRegOp::MoveF64 { dst: target, src });
    }

    /// Evaluates `expr` at compile time when all operands are finite `i32` literals or unrolled loop constants.
    /// Evaluates a compile-time `i32` bound expression (`lit`, unrolled `iv` slot, or `iv +/- lit`).
    ///
    /// # Arguments
    /// * `expr` - Candidate integer bound expression.
    ///
    /// # Returns
    /// `Some(i32)` when statically constant.
    fn eval_compile_time_i32(&self, expr: &RVal) -> Option<i32> {
        eval_compile_time_i32_expr(expr, &self.slot_names, &self.const_i32_bindings)
    }

    /// Attempts to lower `expr` as a pure unboxed `i32` scalar expression.
    ///
    /// # Arguments
    /// * `expr` - Candidate integer expression.
    ///
    /// # Returns
    /// `Some(I32RegIdx)` on success, else `None`.
    fn try_lower_i32_temp(&mut self, expr: &RVal) -> Option<I32RegIdx> {
        let expr = unwrap_parens(expr);
        if let Some(raw) = literal_finite_i32(expr) {
            let dst = self.alloc_i32_reg();
            self.ops.push(FastRegOp::LoadConstI32 { dst, raw });
            return Some(dst);
        }
        if let RVal::Symbol(s) = expr {
            let slot = self.find_slot(s)?;
            if let SlotStaticRep::UnboxedI32 { reg, .. } = self.slot_rep(slot) {
                return Some(reg);
            }
            return None;
        }
        let (negate, a0, a1) = if let Some((l, r)) = as_binary_call(expr, "+") {
            (false, l, r)
        } else if let Some((l, r)) = as_binary_call(expr, "-") {
            (true, l, r)
        } else {
            return None;
        };
        if let Some(imm) = literal_finite_i32(a1) {
            let src = self.try_lower_i32_temp(a0)?;
            let eff_imm = if negate { imm.saturating_neg() } else { imm };
            let dst = self.alloc_i32_reg();
            self.ops.push(FastRegOp::I32AddImm {
                dst,
                src,
                imm: eff_imm,
            });
            return Some(dst);
        }
        if !negate && let Some(imm) = literal_finite_i32(a0) {
            let src = self.try_lower_i32_temp(a1)?;
            let dst = self.alloc_i32_reg();
            self.ops.push(FastRegOp::I32AddImm { dst, src, imm });
            return Some(dst);
        }
        None
    }

    /// Lowers a pre-validated `I32Scalar` expression into an [`I32RegIdx`].
    ///
    /// # Arguments
    /// * `expr` - Validated `I32Scalar` expression.
    ///
    /// # Returns
    /// Resulting [`I32RegIdx`].
    fn lower_i32_temp(&mut self, expr: &RVal) -> I32RegIdx {
        self.try_lower_i32_temp(expr)
            .unwrap_or(I32RegIdx::from_raw(0))
    }

    /// Lowers a pre-validated `I32Scalar` expression and writes its value into `target`.
    ///
    /// # Arguments
    /// * `expr` - Validated `I32Scalar` expression.
    /// * `target` - Destination [`I32RegIdx`].
    fn lower_i32_into(&mut self, expr: &RVal, target: I32RegIdx) {
        let src = self.lower_i32_temp(expr);
        if src != target {
            self.ops.push(FastRegOp::MoveI32 { dst: target, src });
        }
    }

    /// Recognizes `v[idx_e] <- v[idx_e] +/- (m[m_idx_e] * a_e) * b_e` and emits a single
    /// [`FastRegOp::VecAddScaledProdInPlace`] superinstruction.
    ///
    /// # Arguments
    /// * `slot` - Target vector [`LocalSlotIdx`].
    /// * `sv` - Target [`SmallVecSlotIdx`].
    /// * `idx_e` - Target 1-based index expression.
    /// * `rhs` - Right-hand side expression.
    ///
    /// # Returns
    /// `true` when matched and emitted.
    fn try_emit_vec_add_scaled_prod(
        &mut self,
        slot: LocalSlotIdx,
        sv: SmallVecSlotIdx,
        idx_e: &RVal,
        rhs: &RVal,
    ) -> bool {
        let (negate, l_sub, outer_mul) = if let Some((l, r)) = as_binary_call(rhs, "+") {
            (false, l, r)
        } else if let Some((l, r)) = as_binary_call(rhs, "-") {
            (true, l, r)
        } else {
            return false;
        };
        let Some((RVal::Symbol(lv_nm), li_e)) = as_binary_call(l_sub, "[") else {
            return false;
        };
        if self.find_slot(lv_nm) != Some(slot) || li_e != idx_e {
            return false;
        }
        let Some((inner_mul, b_e)) = as_binary_call(outer_mul, "*") else {
            return false;
        };
        let Some((m_sub, a_e)) = as_binary_call(inner_mul, "*") else {
            return false;
        };
        let Some((RVal::Symbol(mv_nm), mi_e)) = as_binary_call(m_sub, "[") else {
            return false;
        };
        let m_slot = self.find_slot(mv_nm).unwrap_or(LocalSlotIdx::from_raw(0));
        let m_sv = self.slot_rep(m_slot).small_vec_or_zero();
        let idx = self.lower_i32_temp(idx_e);
        let m_idx = self.lower_i32_temp(mi_e);
        let a = self.lower_f64_temp(a_e);
        let b = self.lower_f64_temp(b_e);
        self.ops.push(FastRegOp::VecAddScaledProdInPlace {
            slot,
            sv,
            idx,
            m_slot,
            m_sv,
            m_idx,
            a,
            b,
            negate,
        });
        true
    }
}

/// Active `for`-loop iterator state on [`Vm::exec_fast_plan`]'s loop stack.
enum ForIterState {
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
fn frame_slots(all_slots: &[Option<RVal>], slot_base: usize, slot_len: usize) -> &[Option<RVal>] {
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
fn frame_slots_mut(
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
fn take_reg_at(regs: &mut [RVal], reg_base: usize, r: RegIdx) -> RVal {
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
fn set_reg_at(regs: &mut [RVal], reg_base: usize, r: RegIdx, val: RVal) {
    let _ = regs
        .get_mut(reg_base.saturating_add(r.index()))
        .map(|slot| *slot = val);
}

/// Updates `slot` with a finite `i32` loop counter, reusing its `VecBox` in place when uniquely owned.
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

/// Updates `slot` with an `f64` loop counter, reusing its `VecBox` in place when uniquely owned.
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
fn write_compact_elem_to_slot(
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
                    RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(raw_v)),
                );
            }
        }
        CompactSeqMode::Double => {
            write_slot_dbl_in_place(
                slot_ref,
                RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(raw_v)),
            );
        }
    });
}

/// Matches a full set of supplied `(optional_tag, RVal)` actuals against strict `params` (`len == params.len()`).
///
/// Returns `None` if arity mismatches, or if any tag is duplicated/ambiguous/unmatched, so the caller
/// can delegate cleanly to `Vm::bind_and_exec_closure` for partial/missing/error cases.
///
/// # Arguments
/// * `params` - Closure formal parameters (with `is_dots == false` and `default_expr == None`).
/// * `supplied` - Supplied `(optional_tag, RVal)` items.
///
/// # Returns
/// `Some(Vec<RVal>)` ordered by `params` index when every formal is uniquely matched, else `None`.
#[must_use]
pub fn match_strict_args(
    params: &[FormalSpec],
    supplied: Vec<(Option<String>, RVal)>,
) -> Option<Vec<RVal>> {
    if supplied.len() != params.len() {
        return None;
    }
    if supplied
        .iter()
        .all(|(t, _)| t.as_ref().is_none_or(String::is_empty))
    {
        return Some(supplied.into_iter().map(|(_, v)| v).collect());
    }

    let n = params.len();
    let mut matched: Vec<Option<RVal>> = (0..n).map(|_| None).collect();
    let mut unnamed = Vec::new();

    for (stag, val) in supplied {
        if let Some(t) = stag.filter(|s| !s.is_empty()) {
            let pos = if let Some(exact) = params.iter().position(|p| p.name == t) {
                exact
            } else {
                let mut prefix_hit: Option<usize> = None;
                for (pi, p) in params.iter().enumerate() {
                    if matched.get(pi).and_then(Option::as_ref).is_none() && p.name.starts_with(&t)
                    {
                        if prefix_hit.is_some() {
                            return None;
                        }
                        prefix_hit = Some(pi);
                    }
                }
                prefix_hit?
            };
            if matched.get(pos).and_then(Option::as_ref).is_some() {
                return None;
            }
            let _ = matched.get_mut(pos).map(|slot| *slot = Some(val));
        } else {
            unnamed.push(val);
        }
    }

    let mut unnamed_iter = unnamed.into_iter();
    for slot in &mut matched {
        if slot.is_none() {
            *slot = unnamed_iter.next();
        }
    }
    matched.into_iter().collect()
}

/// Evaluates a call-site argument expression eagerly without promise allocation when guaranteed
/// free of observable side effects, S3 dispatch, warnings, and runtime errors.
///
/// Supports self-evaluating literals, already-eager lexical symbols, parenthesized expressions,
/// and unattributed guarded `base` unary/binary arithmetic (`+`, `-`, `*`, `/`) on pure operands.
///
/// # Arguments
/// * `expr` - Raw argument expression at the call site.
/// * `vm` - Active [`Vm`].
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `Some(RVal)` when `expr` evaluates purely and warning-free, else `None`.
#[must_use]
pub fn try_eval_pure_call_arg(expr: &RVal, vm: &Vm, caller_env: u32) -> Option<RVal> {
    match expr {
        RVal::Null
        | RVal::Atomic(_)
        | RVal::CompactSeq(..)
        | RVal::AltRep(_)
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_)
        | RVal::ExternalPtr(_)
        | RVal::WeakRef(_) => Some(expr.clone()),
        RVal::Symbol(s) => {
            (!s.is_empty() && s != "..." && !s.starts_with("..") && vm.has_eager_var(caller_env, s))
                .then(|| vm.read_eager_var(caller_env, s))
        }
        RVal::MissingArg => None,
        RVal::Call(lc) => try_eval_pure_arith_call(lc, vm, caller_env),
    }
}

/// Evaluates an untagged pure guarded `base` parenthesized, unary (`+`, `-`), or binary (`+`, `-`, `*`, `/`)
/// arithmetic call when unshadowed, unclassed, error-free, and warning-free.
///
/// # Arguments
/// * `lc` - Candidate [`LangCall`].
/// * `vm` - Active [`Vm`].
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `Some(RVal)` when `lc` reduces purely with zero warnings, else `None`.
fn try_eval_pure_arith_call(lc: &LangCall, vm: &Vm, caller_env: u32) -> Option<RVal> {
    if vm.base_guard_epoch() != BaseGuardEpoch::INITIAL {
        return None;
    }
    let RVal::Symbol(op) = &lc.head else {
        return None;
    };
    match (op.as_str(), lc.args.as_slice()) {
        ("(", [(None, inner)]) => try_eval_pure_call_arg(inner, vm, caller_env),
        ("+" | "-", [(None, a0)]) => {
            let v0 = try_eval_pure_call_arg(a0, vm, caller_env)?;
            if v0.is_object() {
                return None;
            }
            let mut warns = Vec::new();
            eval_unary_op(op, &v0, &mut warns).ok()
        }
        ("+" | "-" | "*" | "/", [(None, a0), (None, a1)]) => {
            let lv = try_eval_pure_call_arg(a0, vm, caller_env)?;
            let rv = try_eval_pure_call_arg(a1, vm, caller_env)?;
            if lv.is_object() || rv.is_object() {
                return None;
            }
            let mut warns = Vec::new();
            let res = eval_binary_arith_owned(op, lv, rv, &mut warns).ok()?;
            warns.is_empty().then_some(res)
        }
        _ => None,
    }
}

/// Checks whether a raw call-site argument expression can be evaluated eagerly without observable
/// side-effect reordering relative to R's lazy promises.
///
/// # Arguments
/// * `expr` - Raw argument expression at the call site.
/// * `vm` - Active [`Vm`].
/// * `caller_env` - Caller environment id.
///
/// # Returns
/// `true` when `expr` is a self-evaluating literal, eager symbol, or pure warning-free arithmetic call.
#[must_use]
pub fn is_eager_safe_raw_arg(expr: &RVal, vm: &Vm, caller_env: u32) -> bool {
    try_eval_pure_call_arg(expr, vm, caller_env).is_some()
}

impl Vm {
    /// Returns `true` if `name` resolves to an already-evaluated [`VarSlot::Eager`] along `start_env`.
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Variable symbol name.
    ///
    /// # Returns
    /// `true` when `name` is bound eagerly without forcing any promise.
    #[must_use]
    pub fn has_eager_var(&self, start_env: u32, name: &str) -> bool {
        let mut cur = Some(start_env);
        while let Some(eid) = cur {
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                return false;
            };
            if let Some(slot) = env.bindings.get(name) {
                return matches!(slot, VarSlot::Eager(_));
            }
            cur = env.parent;
        }
        false
    }

    /// Returns `true` when `plan` is valid for execution under the current [`BaseGuardEpoch`],
    /// generational [`EnvGenId`], and active condition handler state.
    ///
    /// # Arguments
    /// * `plan` - Candidate [`CompiledClosurePlan`].
    /// * `enclosing_env` - Closure lexical `env_id`.
    ///
    /// # Returns
    /// `true` when speculative `base` guards and generational environment handles hold.
    #[must_use]
    pub fn can_enter_fast_plan(&self, plan: &CompiledClosurePlan, enclosing_env: u32) -> bool {
        plan.enclosing_env.slot == enclosing_env
            && !self.requires_slow_closure_frames()
            && self.resolve_env_gen(plan.enclosing_env).is_some()
            && self.base_guard_epoch == plan.compiled_epoch
            && !self
                .handler_stack
                .iter()
                .any(|h| matches!(h, HandlerEntry::Calling { .. }))
            && (self.base_guard_epoch == BaseGuardEpoch::INITIAL
                || !self.is_any_guarded_sym_shadowed(enclosing_env, &plan.guarded_syms))
    }

    /// Checks whether any symbol in `guarded_syms` resolves to a callable or promise binding in
    /// any non-`baseenv()` lexical frame along `start_env -> ... -> .GlobalEnv`.
    ///
    /// # Arguments
    /// * `start_env` - Starting enclosing environment id.
    /// * `guarded_syms` - Guarded `base` operator/primitive names used by a plan.
    ///
    /// # Returns
    /// `true` when at least one guarded symbol is shadowed by a user callable or promise.
    #[must_use]
    pub fn is_any_guarded_sym_shadowed(&self, start_env: u32, guarded_syms: &[String]) -> bool {
        if guarded_syms.is_empty() {
            return false;
        }
        let mut cur = Some(start_env);
        while let Some(eid) = cur {
            if eid == Self::BASE_ENV {
                break;
            }
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            if guarded_syms.iter().any(|sym| {
                matches!(
                    env.bindings.get(sym),
                    Some(
                        VarSlot::Eager(RVal::Closure(_) | RVal::Builtin(_))
                            | VarSlot::Promise { .. }
                    )
                )
            }) {
                return true;
            }
            cur = env.parent;
        }
        false
    }

    /// Resolves owning generational [`EnvGenId`] handles for all captured lexical upvalues in `(params, body)`.
    ///
    /// # Arguments
    /// * `enclosing_env` - Defining lexical environment id.
    /// * `params` - Closure formal parameters.
    /// * `body` - Closure body expression.
    ///
    /// # Returns
    /// Vector of `(symbol_name, owning_env_gen)` pairs for non-`baseenv` lexical bindings.
    #[must_use]
    pub fn resolve_lexical_upvalues(
        &self,
        enclosing_env: u32,
        params: &[FormalSpec],
        body: &RVal,
    ) -> Vec<(String, EnvGenId)> {
        if enclosing_env == Self::GLOBAL_ENV {
            return Vec::new();
        }
        let mut slot_names = Vec::new();
        if !collect_eligible_slots(params, body, &mut slot_names) {
            return Vec::new();
        }
        let mut free_syms = Vec::new();
        collect_free_upvalue_names(body, &slot_names, &mut free_syms);
        let mut resolved = Vec::with_capacity(free_syms.len());
        for sym in free_syms {
            let owner = self.find_binding_env(enclosing_env, &sym, false);
            let target_slot = if owner == Self::BASE_ENV
                || Some(owner) == self.namespaces.base_ns_env_id
                || self.namespaces.is_attached_search_env(owner)
            {
                enclosing_env
            } else {
                owner
            };
            if let Some(gen_id) = self.env_gen_id(target_slot) {
                resolved.push((sym, gen_id));
            }
        }
        resolved
    }

    /// Returns a validated [`CompiledClosurePlan`] for `cl`, lazily re-validating or recompiling
    /// at `self.base_guard_epoch` when `plan.compiled_epoch` is stale and no used primitive is shadowed.
    ///
    /// # Arguments
    /// * `cl` - Target [`ClosureVal`].
    ///
    /// # Returns
    /// `Some(Rc<CompiledClosurePlan>)` when eligible and unshadowed at the current epoch.
    #[must_use]
    pub fn resolve_or_recompile_fast_plan(
        &self,
        cl: &Rc<ClosureVal>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        if let Some(ref plan) = cl.fast_plan
            && self.can_enter_fast_plan(plan, cl.env_id)
        {
            return Some(plan.clone());
        }
        if cl.purity_tier != ClosurePurityTier::EligibleFastPlan
            || self.requires_slow_closure_frames()
            || self
                .handler_stack
                .iter()
                .any(|h| matches!(h, HandlerEntry::Calling { .. }))
        {
            return None;
        }
        let env_gen = self.env_gen_id(cl.env_id)?;
        let prev_self = cl.fast_plan.as_ref().and_then(|p| p.self_name.as_deref());
        let upvals = self.resolve_lexical_upvalues(cl.env_id, &cl.params, &cl.body);
        let recompiled = compile_closure_plan_full(
            &cl.params,
            &cl.body,
            self.base_guard_epoch,
            env_gen,
            prev_self,
            &self.native_kernel_by_name,
            &upvals,
        )?;
        if self.base_guard_epoch != BaseGuardEpoch::INITIAL
            && self.is_any_guarded_sym_shadowed(cl.env_id, &recompiled.guarded_syms)
        {
            return None;
        }
        Some(recompiled)
    }

    /// Ensures `cl.fast_plan` is compiled and up to date with `self.base_guard_epoch`, caching any
    /// recompiled plan in place on `cl` for higher-order loops (`lapply`, `vapply`, `Map`, `Reduce`, `Filter`).
    ///
    /// # Arguments
    /// * `cl` - Mutable reference-counted [`ClosureVal`].
    ///
    /// # Returns
    /// `Some(Rc<CompiledClosurePlan>)` when fast-plan execution is active for `cl`.
    pub fn upgrade_closure_fast_plan_in_place(
        &self,
        cl: &mut Rc<ClosureVal>,
    ) -> Option<Rc<CompiledClosurePlan>> {
        if let Some(ref plan) = cl.fast_plan
            && self.can_enter_fast_plan(plan, cl.env_id)
        {
            return Some(plan.clone());
        }
        let fresh = self.resolve_or_recompile_fast_plan(cl)?;
        Rc::make_mut(cl).fast_plan = Some(fresh.clone());
        Some(fresh)
    }

    /// Unwraps `res` and flushes any accumulated `warns` via [`Self::flush_warnings`].
    ///
    /// # Arguments
    /// * `res` - Kernel computation result.
    /// * `warns` - Accumulated warning messages.
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Unwrapped [`RVal`].
    ///
    /// # Errors
    /// Propagates kernel errors or exiting warning handler transfers.
    fn finish_op_with_warns(
        &mut self,
        res: rook_error::RookResult<RVal>,
        warns: Vec<&'static str>,
        env_id: u32,
    ) -> FlowResult<RVal> {
        let val = res?;
        if !warns.is_empty() {
            self.flush_warnings(warns, env_id)?;
        }
        Ok(val)
    }

    /// Reads `slots[slot]` or resolves `plan.slot_names[slot]` in `cl.env_id` when not yet bound locally.
    ///
    /// # Arguments
    /// * `slots` - Active local slot array.
    /// * `slot` - Target [`LocalSlotIdx`].
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `enclosing_env` - Closure lexical environment id.
    ///
    /// # Returns
    /// Cloned [`RVal`].
    ///
    /// # Errors
    /// Propagates unbound-variable errors from [`Self::lookup_var`].
    fn read_local_or_enclosing(
        &mut self,
        slots: &[Option<RVal>],
        slot: LocalSlotIdx,
        plan: &CompiledClosurePlan,
        enclosing_env: u32,
    ) -> FlowResult<RVal> {
        if let Some(Some(v)) = slots.get(slot.index()) {
            return Ok(v.clone());
        }
        let name = plan.slot_names.get(slot.index()).map_or("", String::as_str);
        self.lookup_var(enclosing_env, name, false)
    }

    /// Moves `slots[slot]` out by ownership (`take()`) or resolves `plan.slot_names[slot]` in `cl.env_id`.
    ///
    /// # Arguments
    /// * `slots` - Mutable local slot array.
    /// * `slot` - Target [`LocalSlotIdx`].
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `enclosing_env` - Closure lexical environment id.
    ///
    /// # Returns
    /// Owned [`RVal`] (`Rc::strong_count == 1` when unaliased in `slots`).
    ///
    /// # Errors
    /// Propagates unbound-variable errors from [`Self::lookup_var`].
    fn take_local_or_enclosing(
        &mut self,
        slots: &mut [Option<RVal>],
        slot: LocalSlotIdx,
        plan: &CompiledClosurePlan,
        enclosing_env: u32,
    ) -> FlowResult<RVal> {
        if let Some(val) = slots.get_mut(slot.index()).and_then(Option::take) {
            return Ok(val);
        }
        let name = plan.slot_names.get(slot.index()).map_or("", String::as_str);
        self.lookup_var(enclosing_env, name, false)
    }

    /// Checks whether `plan.self_name` still resolves in `.GlobalEnv` to the exact same `cl`
    /// allocation under [`BaseGuardEpoch::INITIAL`] with zero active `Calling` handlers.
    ///
    /// # Arguments
    /// * `cl` - Active [`ClosureVal`] allocation.
    /// * `plan` - Active [`CompiledClosurePlan`].
    ///
    /// # Returns
    /// `true` iff direct [`FastRegOp::SelfCall`] / [`FastRegOp::TailSelfCall`] dispatch is sound.
    #[must_use]
    fn is_self_binding_unchanged(&self, cl: &Rc<ClosureVal>, plan: &CompiledClosurePlan) -> bool {
        let Some(ref self_nm) = plan.self_name else {
            return false;
        };
        if !self.can_enter_fast_plan(plan, cl.env_id) {
            return false;
        }
        usize::try_from(Self::GLOBAL_ENV)
            .ok()
            .and_then(|i| self.envs.get(i))
            .and_then(|env| env.bindings.get(self_nm))
            .is_some_and(|slot| matches!(slot, VarSlot::Eager(RVal::Closure(bound)) if Rc::ptr_eq(bound, cl)))
    }

    /// Evaluates `lv <kind> rv` as a scalar `bool` for [`FastRegOp::JumpIfNotCmp`], avoiding heap
    /// `VecBox` allocation on unclassed scalar `integer` and `double` operands.
    ///
    /// # Arguments
    /// * `kind` - Relational comparison operator.
    /// * `lv` - Left operand [`RVal`].
    /// * `rv` - Right operand [`RVal`].
    /// * `env_id` - Active lexical environment id.
    ///
    /// # Returns
    /// Scalar boolean condition result.
    ///
    /// # Errors
    /// Returns [`EvalFlow::Error`] on `NA`/`NaN` condition values, length `!= 1`, or S3 errors.
    fn eval_fast_cmp_cond(
        &mut self,
        kind: FastCmpKind,
        lv: &RVal,
        rv: &RVal,
        env_id: u32,
    ) -> FlowResult<bool> {
        if !lv.is_object()
            && !rv.is_object()
            && let (RVal::Atomic(la), RVal::Atomic(ra)) = (lv, rv)
        {
            match (&la.storage, &ra.storage) {
                (AtomicStorage::Integer(li), AtomicStorage::Integer(ri))
                    if li.len() == 1 && ri.len() == 1 =>
                {
                    let a = li.first().copied().unwrap_or(RInteger::NA);
                    let b = ri.first().copied().unwrap_or(RInteger::NA);
                    if a.is_na() || b.is_na() {
                        return Err(rt_err("missing value where TRUE/FALSE needed").into());
                    }
                    let av = a.raw_abi();
                    let bv = b.raw_abi();
                    return Ok(match kind {
                        FastCmpKind::Eq => av == bv,
                        FastCmpKind::Ne => av != bv,
                        FastCmpKind::Lt => av < bv,
                        FastCmpKind::Le => av <= bv,
                        FastCmpKind::Gt => av > bv,
                        FastCmpKind::Ge => av >= bv,
                    });
                }
                (AtomicStorage::Double(ld), AtomicStorage::Double(rd))
                    if ld.len() == 1 && rd.len() == 1 =>
                {
                    let a = ld.first().copied().unwrap_or(RDouble::NA);
                    let b = rd.first().copied().unwrap_or(RDouble::NA);
                    if a.is_na_or_nan() || b.is_na_or_nan() {
                        return Err(rt_err("missing value where TRUE/FALSE needed").into());
                    }
                    let av = a.to_f64();
                    let bv = b.to_f64();
                    return Ok(match kind {
                        FastCmpKind::Eq => (av - bv).abs() == 0.0,
                        FastCmpKind::Ne => (av - bv).abs() != 0.0,
                        FastCmpKind::Lt => av < bv,
                        FastCmpKind::Le => av <= bv,
                        FastCmpKind::Gt => av > bv,
                        FastCmpKind::Ge => av >= bv,
                    });
                }
                _ => {}
            }
        }
        let op_s = kind.as_op_str();
        let cmp_val = if (lv.is_object() || rv.is_object())
            && let Some(out) = self.try_s3_binary_ops(op_s, lv, rv, env_id)?
        {
            out.value
        } else {
            let mut warns = Vec::new();
            let raw_res = eval_relational(op_s, lv, rv, &mut warns);
            self.finish_op_with_warns(raw_res, warns, env_id)?
        };
        self.eval_scalar_cond(&cmp_val)
    }

    /// Executes a [`CompiledClosurePlan`] against a pooled contiguous [`FastExecStack`] slab.
    ///
    /// # Arguments
    /// * `cl` - Invoked [`ClosureVal`].
    /// * `plan` - Verified [`CompiledClosurePlan`].
    /// * `matched_args` - Evaluated formal parameter values ordered `0..plan.param_count`.
    /// * `caller_env` - Dynamic caller environment id (used only if materializing a `CallFrame`).
    /// * `s3_ctx` - Optional S3 dispatch context (preserved if materializing a `CallFrame`).
    ///
    /// # Returns
    /// Closure [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates recursion-depth, runtime, and exiting `tryCatch` / `invokeRestart` transfers.
    pub fn exec_fast_plan(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        matched_args: Vec<RVal>,
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) -> FlowResult {
        let base_depth = self.call_stack.len().saturating_add(self.active_fast_plans);
        if base_depth >= self.max_recursion_depth {
            return Err(RookError::RecursionDepthExceeded {
                limit: u32::try_from(self.max_recursion_depth).unwrap_or(u32::MAX),
                span: None,
            }
            .into());
        }
        if let Some(ref sname) = plan.self_name
            && let Some(&(kid, _)) = self.native_kernel_by_name.get(sname)
            && let Some(native_val) = self.try_invoke_native_kernel(kid, &matched_args)
        {
            return Ok(EvalOutput::vis(native_val));
        }
        let mut stack = self.acquire_fast_stack();
        if let Some(ref self_prog) = plan.unboxed_self_prog
            && self.is_self_binding_unchanged(cl, plan)
            && let Some(fast_res) = try_exec_unboxed_i32_self_program(
                self_prog,
                &matched_args,
                &mut stack.i32_regs,
                base_depth.saturating_add(1),
                self.max_recursion_depth,
            )
        {
            self.release_fast_stack(stack);
            return fast_res;
        }
        self.active_fast_plans = self.active_fast_plans.saturating_add(1);
        let res =
            self.exec_fast_plan_on_stack(cl, plan, matched_args, caller_env, s3_ctx, &mut stack);
        self.active_fast_plans = self.active_fast_plans.saturating_sub(1);
        self.release_fast_stack(stack);
        res
    }

    /// Inner bytecode execution loop operating over `stack` across zero-allocation `SelfCall` frames.
    ///
    /// # Arguments
    /// * `cl` - Invoked [`ClosureVal`].
    /// * `plan` - Verified [`CompiledClosurePlan`].
    /// * `matched_args` - Initial formal parameter values ordered `0..plan.param_count`.
    /// * `caller_env` - Dynamic caller environment id.
    /// * `s3_ctx` - Optional S3 dispatch context for the root activation.
    /// * `stack` - Reusable contiguous [`FastExecStack`].
    ///
    /// # Returns
    /// Closure [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates runtime and control-flow errors.
    #[allow(clippy::too_many_lines, clippy::similar_names)]
    fn exec_fast_plan_on_stack(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        matched_args: Vec<RVal>,
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
        stack: &mut FastExecStack,
    ) -> FlowResult {
        let slot_len = plan.slot_names.len();
        let reg_len = plan.reg_count;
        let f64_len = plan.f64_reg_count;
        let i32_len = plan.i32_reg_count;
        let bool_len = plan.bool_reg_count;
        let sv_len = plan.small_vec_count;
        let mut slot_base: usize = 0;
        let mut reg_base: usize = 0;
        let mut f64_base: usize = 0;
        let mut i32_base: usize = 0;
        let mut bool_base: usize = 0;
        let mut sv_base: usize = 0;

        for arg in matched_args {
            stack.local_slots.push(Some(arg));
        }
        stack.local_slots.resize_with(slot_len, || None);
        stack.virt_regs.resize_with(reg_len, || RVal::Null);
        stack.f64_regs.resize(f64_len, 0.0);
        stack.i32_regs.resize(i32_len, 0);
        stack.bool_regs.resize(bool_len, false);
        stack.small_vecs.resize(sv_len, SmallF64Slot::default());
        populate_entry_f64_formals(plan, stack, slot_base, f64_base, bool_base);

        let mut for_stack: Vec<ForIterState> = Vec::new();
        let mut self_valid = self.is_self_binding_unchanged(cl, plan);
        let mut last_vis = true;
        let mut pc: usize = 0;

        while let Some(op) = plan.ops.get(pc) {
            let op_pc = pc;
            pc = pc.saturating_add(1);
            match op {
                FastRegOp::LoadConst {
                    dst,
                    const_idx,
                    visible,
                } => {
                    let v = plan
                        .consts
                        .get(usize::from(*const_idx))
                        .cloned()
                        .unwrap_or(RVal::Null);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, v);
                    last_vis = *visible;
                }
                FastRegOp::MoveReg { dst, src, visible } => {
                    let v = take_reg_at(&mut stack.virt_regs, reg_base, *src);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, v);
                    last_vis = *visible;
                }
                FastRegOp::LoadLocal { dst, slot } => {
                    let slots = frame_slots(&stack.local_slots, slot_base, slot_len);
                    let v = self.read_local_or_enclosing(slots, *slot, plan, cl.env_id)?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, v);
                    last_vis = true;
                }
                FastRegOp::TakeLocal { dst, slot } => {
                    let slots = frame_slots_mut(&mut stack.local_slots, slot_base, slot_len);
                    let v = self.take_local_or_enclosing(slots, *slot, plan, cl.env_id)?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, v);
                    last_vis = true;
                }
                FastRegOp::LoadFree { dst, sym_idx } => {
                    let name = plan
                        .symbols
                        .get(usize::from(*sym_idx))
                        .map_or("", String::as_str);
                    let v = self.lookup_var(cl.env_id, name, false)?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, v);
                    last_vis = true;
                }
                FastRegOp::LoadUpvalue { dst, upval } => {
                    let v = self.exec_load_upvalue(plan, *upval, cl.env_id)?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, v);
                    last_vis = true;
                }
                FastRegOp::StoreUpvalue { upval, src, dst } => {
                    let v = take_reg_at(&mut stack.virt_regs, reg_base, *src);
                    if let Some(d) = dst {
                        set_reg_at(&mut stack.virt_regs, reg_base, *d, v.clone());
                    }
                    self.exec_store_upvalue(plan, *upval, cl.env_id, v)?;
                    self_valid = self.is_self_binding_unchanged(cl, plan);
                    last_vis = false;
                }
                FastRegOp::StoreLocal { slot, src, dst } => {
                    let v = take_reg_at(&mut stack.virt_regs, reg_base, *src);
                    if let Some(d) = dst {
                        set_reg_at(&mut stack.virt_regs, reg_base, *d, v.clone());
                    }
                    let _ = stack
                        .local_slots
                        .get_mut(slot_base.saturating_add(slot.index()))
                        .map(|s| *s = Some(v));
                    last_vis = false;
                }
                FastRegOp::Unary { dst, kind, src } => {
                    let arg = take_reg_at(&mut stack.virt_regs, reg_base, *src);
                    let op_s = kind.as_op_str();
                    if let Some(out) = self.try_oop_unary_op(op_s, &arg, cl.env_id)? {
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let res = eval_unary_op(op_s, &arg, &mut warns)?;
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::BinArith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                } => {
                    let lv = take_reg_at(&mut stack.virt_regs, reg_base, *lhs);
                    let rv = take_reg_at(&mut stack.virt_regs, reg_base, *rhs);
                    let op_s = kind.as_op_str();
                    if (lv.is_object() || rv.is_object())
                        && let Some(out) = self.try_s3_binary_ops(op_s, &lv, &rv, cl.env_id)?
                    {
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_binary_arith_owned(op_s, lv, rv, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::Elemental {
                    dst,
                    kernel,
                    a,
                    b,
                    c,
                } => {
                    let va = take_reg_at(&mut stack.virt_regs, reg_base, *a);
                    let vb = take_reg_at(&mut stack.virt_regs, reg_base, *b);
                    let vc = take_reg_at(&mut stack.virt_regs, reg_base, *c);
                    let out =
                        self.exec_fast_elemental(*kernel, va, vb, vc, cl, plan, &mut self_valid)?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::Cmp {
                    dst,
                    kind,
                    lhs,
                    rhs,
                } => {
                    let lv = take_reg_at(&mut stack.virt_regs, reg_base, *lhs);
                    let rv = take_reg_at(&mut stack.virt_regs, reg_base, *rhs);
                    let op_s = kind.as_op_str();
                    if (lv.is_object() || rv.is_object())
                        && let Some(out) = self.try_s3_binary_ops(op_s, &lv, &rv, cl.env_id)?
                    {
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_relational(op_s, &lv, &rv, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::VecLogic {
                    dst,
                    is_or,
                    lhs,
                    rhs,
                } => {
                    let lv = take_reg_at(&mut stack.virt_regs, reg_base, *lhs);
                    let rv = take_reg_at(&mut stack.virt_regs, reg_base, *rhs);
                    let op_s = if *is_or { "|" } else { "&" };
                    if (lv.is_object() || rv.is_object())
                        && let Some(out) = self.try_s3_binary_ops(op_s, &lv, &rv, cl.env_id)?
                    {
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_vec_logic(op_s, &lv, &rv, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::Colon { dst, start, end } => {
                    let sa = take_reg_at(&mut stack.virt_regs, reg_base, *start);
                    let sb = take_reg_at(&mut stack.virt_regs, reg_base, *end);
                    let out = self.eval_colon_op(&[(None, sa), (None, sb)], cl.env_id)?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = true;
                }
                FastRegOp::Subset1D {
                    dst,
                    is_double_bracket,
                    base,
                    index,
                } => {
                    let bval = take_reg_at(&mut stack.virt_regs, reg_base, *base);
                    let ival = take_reg_at(&mut stack.virt_regs, reg_base, *index);
                    let op_s = if *is_double_bracket { "[[" } else { "[" };
                    if !*is_double_bracket
                        && let Some(fast_v) = vec_get_scalar_fast(&bval, &ival)
                            .or_else(|| vec_gather_contiguous_int_fast(&bval, &ival))
                    {
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, fast_v);
                        last_vis = true;
                    } else if bval.is_object() {
                        let out =
                            self.call_builtin(op_s, vec![(None, bval), (None, ival)], cl.env_id)?;
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = if *is_double_bracket {
                            eval_subset_double(&bval, &[ival], true, &mut warns)
                        } else {
                            eval_subset_single(&bval, &[ival], true, &mut warns)
                        };
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::SubassignLocal1D {
                    slot,
                    is_double_bracket,
                    index,
                    value,
                    dst,
                } => {
                    let ival = take_reg_at(&mut stack.virt_regs, reg_base, *index);
                    let rval = take_reg_at(&mut stack.virt_regs, reg_base, *value);
                    let slots_mut = frame_slots_mut(&mut stack.local_slots, slot_base, slot_len);
                    let mut target =
                        self.take_local_or_enclosing(slots_mut, *slot, plan, cl.env_id)?;
                    if let Some(d) = dst {
                        set_reg_at(&mut stack.virt_regs, reg_base, *d, rval.clone());
                    }
                    let setter = if *is_double_bracket { "[[<-" } else { "[<-" };
                    if !*is_double_bracket
                        && vec_set_scalar_fast(&mut target, &ival, &rval, &mut self.cow_copies)
                    {
                        let _ = stack
                            .local_slots
                            .get_mut(slot_base.saturating_add(slot.index()))
                            .map(|s| *s = Some(target));
                    } else if target.is_object() {
                        let updated = self
                            .call_builtin(
                                setter,
                                vec![
                                    (None, target),
                                    (None, ival),
                                    (Some("value".to_owned()), rval),
                                ],
                                cl.env_id,
                            )?
                            .value;
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        let _ = stack
                            .local_slots
                            .get_mut(slot_base.saturating_add(slot.index()))
                            .map(|s| *s = Some(updated));
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = if *is_double_bracket {
                            apply_subassign_double(
                                &mut target,
                                &ival,
                                &rval,
                                &mut self.cow_copies,
                                &mut warns,
                            )
                        } else {
                            apply_subassign_single(
                                &mut target,
                                &[ival],
                                &rval,
                                &mut self.cow_copies,
                                &mut warns,
                            )
                        };
                        let _ = stack
                            .local_slots
                            .get_mut(slot_base.saturating_add(slot.index()))
                            .map(|s| *s = Some(target));
                        let _ = self.finish_op_with_warns(
                            raw_res.map(|()| RVal::Null),
                            warns,
                            cl.env_id,
                        )?;
                    }
                    last_vis = false;
                }
                FastRegOp::Dollar {
                    dst,
                    base,
                    field_sym_idx,
                } => {
                    let bval = take_reg_at(&mut stack.virt_regs, reg_base, *base);
                    let fname = plan
                        .symbols
                        .get(usize::from(*field_sym_idx))
                        .map_or("", String::as_str);
                    let out = self.eval_fast_dollar(bval, fname, cl.env_id)?;
                    self_valid = self.is_self_binding_unchanged(cl, plan);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::Jump { target_pc } => {
                    pc = usize::try_from(*target_pc).unwrap_or(0);
                }
                FastRegOp::JumpIfFalse { cond, target_pc } => {
                    let cval = take_reg_at(&mut stack.virt_regs, reg_base, *cond);
                    if !self.eval_scalar_cond(&cval)? {
                        pc = usize::try_from(*target_pc).unwrap_or(0);
                    }
                }
                FastRegOp::JumpIfNotCmp {
                    kind,
                    lhs,
                    rhs,
                    target_pc,
                } => {
                    let lv = take_reg_at(&mut stack.virt_regs, reg_base, *lhs);
                    let rv = take_reg_at(&mut stack.virt_regs, reg_base, *rhs);
                    let was_obj = lv.is_object() || rv.is_object();
                    let cond_ok = self.eval_fast_cmp_cond(*kind, &lv, &rv, cl.env_id)?;
                    if was_obj {
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                    }
                    if !cond_ok {
                        pc = usize::try_from(*target_pc).unwrap_or(0);
                    }
                }
                FastRegOp::ShortCircuitJump {
                    lhs,
                    is_or,
                    dst,
                    done_pc,
                } => {
                    let lref = stack
                        .virt_regs
                        .get(reg_base.saturating_add(lhs.index()))
                        .unwrap_or(&RVal::Null);
                    let lv = to_lgl_vec(lref)?;
                    if lv.len() != 1 {
                        return Err(
                            rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into()
                        );
                    }
                    let a = lv.first().copied().unwrap_or(RLogical::Na);
                    if (!*is_or && a == RLogical::False) || (*is_or && a == RLogical::True) {
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, RVal::scalar_lgl(a));
                        last_vis = true;
                        pc = usize::try_from(*done_pc).unwrap_or(0);
                    }
                }
                FastRegOp::ShortCircuitCombine {
                    lhs,
                    rhs,
                    is_or,
                    dst,
                } => {
                    let lval = take_reg_at(&mut stack.virt_regs, reg_base, *lhs);
                    let rval = take_reg_at(&mut stack.virt_regs, reg_base, *rhs);
                    let a = to_lgl_vec(&lval)
                        .ok()
                        .and_then(|v| v.first().copied())
                        .unwrap_or(RLogical::Na);
                    let rv = to_lgl_vec(&rval)?;
                    if rv.len() != 1 {
                        return Err(
                            rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into()
                        );
                    }
                    let b = rv.first().copied().unwrap_or(RLogical::Na);
                    let res = if *is_or {
                        a.kleene_or(b)
                    } else {
                        a.kleene_and(b)
                    };
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, RVal::scalar_lgl(res));
                    last_vis = true;
                }
                FastRegOp::ForRangeInit {
                    seq_src,
                    var_slot,
                    exit_pc,
                } => {
                    let seq_val = take_reg_at(&mut stack.virt_regs, reg_base, *seq_src);
                    if seq_val.r_len_u64() == 0 {
                        let _ = stack
                            .local_slots
                            .get_mut(slot_base.saturating_add(var_slot.index()))
                            .map(|s| *s = Some(RVal::Null));
                        pc = usize::try_from(*exit_pc).unwrap_or(0);
                    } else if let RVal::CompactSeq(seq, mode, _) = seq_val {
                        for_stack.push(ForIterState::Compact { seq, idx: 0, mode });
                    } else {
                        let elems = to_list_elems(&seq_val).unwrap_or_default();
                        for_stack.push(ForIterState::Materialized { elems, idx: 0 });
                    }
                }
                FastRegOp::ForRangeStep {
                    var_slot,
                    write_var,
                    body_pc,
                    exit_pc,
                } => {
                    let stepped = match for_stack.last_mut() {
                        Some(ForIterState::Compact { seq, idx, mode }) if *idx < seq.len => {
                            if *write_var {
                                let raw_v = seq.get_zero_based(*idx).unwrap_or(0);
                                *idx = idx.saturating_add(1);
                                write_compact_elem_to_slot(
                                    stack
                                        .local_slots
                                        .get_mut(slot_base.saturating_add(var_slot.index())),
                                    raw_v,
                                    *mode,
                                );
                            } else {
                                *idx = idx.saturating_add(1);
                            }
                            true
                        }
                        Some(ForIterState::Compact { seq, mode, .. }) => {
                            if !*write_var {
                                let last_v =
                                    seq.get_zero_based(seq.len.saturating_sub(1)).unwrap_or(0);
                                write_compact_elem_to_slot(
                                    stack
                                        .local_slots
                                        .get_mut(slot_base.saturating_add(var_slot.index())),
                                    last_v,
                                    *mode,
                                );
                            }
                            false
                        }
                        Some(ForIterState::Materialized { elems, idx }) if *idx < elems.len() => {
                            let elem = elems
                                .get_mut(*idx)
                                .map_or(RVal::Null, |e| core::mem::replace(e, RVal::Null));
                            *idx = idx.saturating_add(1);
                            let _ = stack
                                .local_slots
                                .get_mut(slot_base.saturating_add(var_slot.index()))
                                .map(|s| *s = Some(elem));
                            true
                        }
                        _ => false,
                    };
                    if stepped {
                        pc = usize::try_from(*body_pc).unwrap_or(0);
                    } else {
                        let _ = for_stack.pop();
                        pc = usize::try_from(*exit_pc).unwrap_or(0);
                    }
                }
                FastRegOp::ForRangePop { target_depth } => {
                    let frame_for_base = stack.self_frames.last().map_or(0, |f| f.prev_for_depth);
                    for_stack.truncate(frame_for_base.saturating_add(usize::from(*target_depth)));
                }
                FastRegOp::CallBuiltin { dst, sym_idx, args } => {
                    let bname = plan
                        .symbols
                        .get(usize::from(*sym_idx))
                        .cloned()
                        .unwrap_or_default();
                    let mut eval_args = Vec::with_capacity(args.len());
                    for (tag, reg) in args {
                        eval_args.push((
                            tag.clone(),
                            take_reg_at(&mut stack.virt_regs, reg_base, *reg),
                        ));
                    }
                    let out = self.call_builtin(&bname, eval_args, cl.env_id)?;
                    self_valid = self.is_self_binding_unchanged(cl, plan);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::CallDynamic {
                    dst,
                    local_callee,
                    sym_idx,
                    raw_args,
                } => {
                    let out = self.exec_fast_dynamic_call(
                        cl,
                        plan,
                        stack,
                        FrameBases {
                            slot: slot_base,
                            f64_r: f64_base,
                            i32_r: i32_base,
                            sv: sv_base,
                        },
                        DynamicCallSpec {
                            local_callee: *local_callee,
                            sym_idx: *sym_idx,
                            raw_args,
                        },
                        caller_env,
                        s3_ctx,
                    )?;
                    self_valid = self.is_self_binding_unchanged(cl, plan);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::CallGeneric {
                    dst,
                    pic,
                    sym_idx,
                    raw_args,
                } => {
                    let out = self.exec_fast_call_generic(
                        cl,
                        plan,
                        stack,
                        FrameBases {
                            slot: slot_base,
                            f64_r: f64_base,
                            i32_r: i32_base,
                            sv: sv_base,
                        },
                        *pic,
                        *sym_idx,
                        raw_args,
                        caller_env,
                        s3_ctx,
                    )?;
                    self_valid = self.is_self_binding_unchanged(cl, plan);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::CallNativeKernel { dst, payload } => {
                    let NativeCallPayload {
                        kernel_id,
                        sym_idx,
                        ref arg_regs,
                        ref raw_args,
                    } = **payload;
                    let mut eval_args = Vec::with_capacity(arg_regs.len());
                    for &areg in arg_regs {
                        eval_args.push(take_reg_at(&mut stack.virt_regs, reg_base, areg));
                    }
                    if let Some(native_val) = self.try_invoke_native_kernel(kernel_id, &eval_args) {
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, native_val);
                        last_vis = true;
                    } else {
                        let out = self.exec_fast_dynamic_call(
                            cl,
                            plan,
                            stack,
                            FrameBases {
                                slot: slot_base,
                                f64_r: f64_base,
                                i32_r: i32_base,
                                sv: sv_base,
                            },
                            DynamicCallSpec {
                                local_callee: None,
                                sym_idx,
                                raw_args,
                            },
                            caller_env,
                            s3_ctx,
                        )?;
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    }
                }
                FastRegOp::MandelbrotRecurrenceLoop { payload } => {
                    let max_val = take_reg_at(&mut stack.virt_regs, reg_base, payload.max_iter_reg);
                    if !self.exec_mandelbrot_loop_op(
                        &mut stack.local_slots,
                        slot_base,
                        payload,
                        &max_val,
                    ) {
                        pc = usize::try_from(payload.fallback_pc).unwrap_or(0);
                    }
                }
                FastRegOp::CountLeF64 {
                    dst,
                    vec_reg,
                    lim_reg,
                    masked_non_nan,
                } => {
                    let v_val = take_reg_at(&mut stack.virt_regs, reg_base, *vec_reg);
                    let l_val = take_reg_at(&mut stack.virt_regs, reg_base, *lim_reg);
                    let out = self.exec_count_le_f64(
                        v_val,
                        l_val,
                        *masked_non_nan,
                        cl,
                        plan,
                        &mut self_valid,
                    )?;
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::SelfCall { dst, payload } => {
                    let SelfCallPayload {
                        sym_idx,
                        ref arg_regs,
                        ref raw_args,
                    } = **payload;
                    if self_valid {
                        let next_depth = self
                            .call_stack
                            .len()
                            .saturating_add(self.active_fast_plans)
                            .saturating_add(stack.self_frames.len());
                        if next_depth >= self.max_recursion_depth {
                            return Err(RookError::RecursionDepthExceeded {
                                limit: u32::try_from(self.max_recursion_depth).unwrap_or(u32::MAX),
                                span: None,
                            }
                            .into());
                        }
                        let new_slot_base = stack.local_slots.len();
                        let new_reg_base = stack.virt_regs.len();
                        let new_f64_base = stack.f64_regs.len();
                        let new_i32_base = stack.i32_regs.len();
                        let new_bool_base = stack.bool_regs.len();
                        let new_sv_base = stack.small_vecs.len();
                        for &areg in arg_regs {
                            let aval = take_reg_at(&mut stack.virt_regs, reg_base, areg);
                            stack.local_slots.push(Some(aval));
                        }
                        stack
                            .local_slots
                            .resize_with(new_slot_base.saturating_add(slot_len), || None);
                        stack
                            .virt_regs
                            .resize_with(new_reg_base.saturating_add(reg_len), || RVal::Null);
                        stack
                            .f64_regs
                            .resize(new_f64_base.saturating_add(f64_len), 0.0);
                        stack
                            .i32_regs
                            .resize(new_i32_base.saturating_add(i32_len), 0);
                        stack
                            .bool_regs
                            .resize(new_bool_base.saturating_add(bool_len), false);
                        stack
                            .small_vecs
                            .resize(new_sv_base.saturating_add(sv_len), SmallF64Slot::default());
                        populate_entry_f64_formals(
                            plan,
                            stack,
                            new_slot_base,
                            new_f64_base,
                            new_bool_base,
                        );
                        let _ = op_pc;
                        let fname = plan
                            .symbols
                            .get(usize::from(sym_idx))
                            .cloned()
                            .unwrap_or_default();
                        stack.self_frames.push(SelfCallFrame {
                            return_pc: u32::try_from(pc).unwrap_or(0),
                            dst_reg: *dst,
                            prev_slot_base: slot_base,
                            prev_reg_base: reg_base,
                            prev_f64_base: f64_base,
                            prev_i32_base: i32_base,
                            prev_bool_base: bool_base,
                            prev_sv_base: sv_base,
                            prev_for_depth: for_stack.len(),
                            prev_vis: last_vis,
                            call_expr: RVal::Symbol(fname),
                        });
                        slot_base = new_slot_base;
                        reg_base = new_reg_base;
                        f64_base = new_f64_base;
                        i32_base = new_i32_base;
                        bool_base = new_bool_base;
                        sv_base = new_sv_base;
                        last_vis = true;
                        pc = 0;
                    } else {
                        for &areg in arg_regs {
                            let _ = take_reg_at(&mut stack.virt_regs, reg_base, areg);
                        }
                        let out = self.exec_fast_dynamic_call(
                            cl,
                            plan,
                            stack,
                            FrameBases {
                                slot: slot_base,
                                f64_r: f64_base,
                                i32_r: i32_base,
                                sv: sv_base,
                            },
                            DynamicCallSpec {
                                local_callee: None,
                                sym_idx,
                                raw_args,
                            },
                            caller_env,
                            s3_ctx,
                        )?;
                        self_valid = self.is_self_binding_unchanged(cl, plan);
                        set_reg_at(&mut stack.virt_regs, reg_base, *dst, out.value);
                        last_vis = out.visible;
                    }
                }
                FastRegOp::TailSelfCall { payload } => {
                    let SelfCallPayload {
                        sym_idx,
                        ref arg_regs,
                        ref raw_args,
                    } = **payload;
                    if self_valid {
                        let mut next_args = Vec::with_capacity(arg_regs.len());
                        for &areg in arg_regs {
                            next_args.push(take_reg_at(&mut stack.virt_regs, reg_base, areg));
                        }
                        let slots_mut =
                            frame_slots_mut(&mut stack.local_slots, slot_base, slot_len);
                        for (idx, slot_cell) in slots_mut.iter_mut().enumerate() {
                            *slot_cell = next_args
                                .get_mut(idx)
                                .map(|v| core::mem::replace(v, RVal::Null));
                        }
                        populate_entry_f64_formals(plan, stack, slot_base, f64_base, bool_base);
                        last_vis = true;
                        pc = 0;
                    } else {
                        for &areg in arg_regs {
                            let _ = take_reg_at(&mut stack.virt_regs, reg_base, areg);
                        }
                        let out = self.exec_fast_dynamic_call(
                            cl,
                            plan,
                            stack,
                            FrameBases {
                                slot: slot_base,
                                f64_r: f64_base,
                                i32_r: i32_base,
                                sv: sv_base,
                            },
                            DynamicCallSpec {
                                local_callee: None,
                                sym_idx,
                                raw_args,
                            },
                            caller_env,
                            s3_ctx,
                        )?;
                        if let Some(caller_frame) = stack.self_frames.pop() {
                            stack.local_slots.truncate(slot_base);
                            stack.virt_regs.truncate(reg_base);
                            stack.f64_regs.truncate(f64_base);
                            stack.i32_regs.truncate(i32_base);
                            stack.bool_regs.truncate(bool_base);
                            stack.small_vecs.truncate(sv_base);
                            slot_base = caller_frame.prev_slot_base;
                            reg_base = caller_frame.prev_reg_base;
                            f64_base = caller_frame.prev_f64_base;
                            i32_base = caller_frame.prev_i32_base;
                            bool_base = caller_frame.prev_bool_base;
                            sv_base = caller_frame.prev_sv_base;
                            for_stack.truncate(caller_frame.prev_for_depth);
                            self_valid = self.is_self_binding_unchanged(cl, plan);
                            set_reg_at(
                                &mut stack.virt_regs,
                                reg_base,
                                caller_frame.dst_reg,
                                out.value,
                            );
                            last_vis = out.visible;
                            pc = usize::try_from(caller_frame.return_pc).unwrap_or(0);
                        } else {
                            return Ok(out);
                        }
                    }
                }
                FastRegOp::Return { src } => {
                    let val = take_reg_at(&mut stack.virt_regs, reg_base, *src);
                    if let Some(caller_frame) = stack.self_frames.pop() {
                        stack.local_slots.truncate(slot_base);
                        stack.virt_regs.truncate(reg_base);
                        stack.f64_regs.truncate(f64_base);
                        stack.i32_regs.truncate(i32_base);
                        stack.bool_regs.truncate(bool_base);
                        stack.small_vecs.truncate(sv_base);
                        slot_base = caller_frame.prev_slot_base;
                        reg_base = caller_frame.prev_reg_base;
                        f64_base = caller_frame.prev_f64_base;
                        i32_base = caller_frame.prev_i32_base;
                        bool_base = caller_frame.prev_bool_base;
                        sv_base = caller_frame.prev_sv_base;
                        for_stack.truncate(caller_frame.prev_for_depth);
                        let _ = caller_frame.prev_vis;
                        set_reg_at(&mut stack.virt_regs, reg_base, caller_frame.dst_reg, val);
                        last_vis = true;
                        pc = usize::try_from(caller_frame.return_pc).unwrap_or(0);
                    } else {
                        return Ok(EvalOutput {
                            value: val,
                            visible: last_vis,
                        });
                    }
                }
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
                    pc = self.exec_unboxed_burst(
                        plan,
                        stack,
                        &mut for_stack,
                        op_pc,
                        BurstFrameWindow {
                            slot_base,
                            slot_len,
                            reg_base,
                            f64_base,
                            f64_len,
                            i32_base,
                            i32_len,
                            bool_base,
                            bool_len,
                            sv_base,
                            sv_len,
                        },
                        &mut last_vis,
                        cl.env_id,
                    )?;
                }
                FastRegOp::F64Arith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                } => {
                    let a = stack
                        .f64_regs
                        .get(f64_base.saturating_add(lhs.index()))
                        .copied()
                        .unwrap_or(0.0);
                    let b = stack
                        .f64_regs
                        .get(f64_base.saturating_add(rhs.index()))
                        .copied()
                        .unwrap_or(0.0);
                    let mut warns = Vec::new();
                    let res = eval_unboxed_f64_arith(*kind, a, b, &mut warns);
                    if !warns.is_empty() {
                        self.flush_warnings(warns, cl.env_id)?;
                    }
                    set_slice_at(
                        &mut stack.f64_regs,
                        f64_base.saturating_add(dst.index()),
                        res,
                    );
                }
                FastRegOp::F64Math1 { dst, op, src } => {
                    let v = stack
                        .f64_regs
                        .get(f64_base.saturating_add(src.index()))
                        .copied()
                        .unwrap_or(0.0);
                    let mut warns = Vec::new();
                    let res = op.eval_f64(v, &mut warns);
                    if !warns.is_empty() {
                        self.flush_warnings(warns, cl.env_id)?;
                    }
                    set_slice_at(
                        &mut stack.f64_regs,
                        f64_base.saturating_add(dst.index()),
                        res,
                    );
                }
                FastRegOp::I32AddImm { dst, src, imm } => {
                    let v = stack
                        .i32_regs
                        .get(i32_base.saturating_add(src.index()))
                        .copied()
                        .unwrap_or(0);
                    let (res, overflowed) = eval_unboxed_i32_add_imm(v, *imm);
                    if overflowed {
                        self.flush_warnings(
                            vec![rook_rt::kernels::INT_OVERFLOW_WARNING],
                            cl.env_id,
                        )?;
                    }
                    set_slice_at(
                        &mut stack.i32_regs,
                        i32_base.saturating_add(dst.index()),
                        res,
                    );
                }
                FastRegOp::ForIntRangeInit { iv, start, end } => {
                    let s = stack
                        .i32_regs
                        .get(i32_base.saturating_add(start.index()))
                        .copied()
                        .unwrap_or(i32::MIN);
                    let e = stack
                        .i32_regs
                        .get(i32_base.saturating_add(end.index()))
                        .copied()
                        .unwrap_or(i32::MIN);
                    if [s, e].contains(&i32::MIN) {
                        return Err(rt_err("NA/NaN argument").into());
                    }
                    let s64 = i64::from(s);
                    let e64 = i64::from(e);
                    let step: i64 = if s64 <= e64 { 1 } else { -1 };
                    let rem = e64.abs_diff(s64).saturating_add(1);
                    for_stack.push(ForIterState::UnboxedInt {
                        iv: *iv,
                        cur: s64,
                        step,
                        rem,
                    });
                }
                FastRegOp::ForIntRangeStep { body_pc, exit_pc } => {
                    let stepped = match for_stack.last_mut() {
                        Some(ForIterState::UnboxedInt { iv, cur, step, rem }) if *rem > 0 => {
                            let v32 = i32::try_from(*cur).unwrap_or(0);
                            set_slice_at(
                                &mut stack.i32_regs,
                                i32_base.saturating_add(iv.index()),
                                v32,
                            );
                            *cur = cur.saturating_add(*step);
                            *rem = rem.saturating_sub(1);
                            true
                        }
                        _ => false,
                    };
                    if stepped {
                        pc = usize::try_from(*body_pc).unwrap_or(0);
                    } else {
                        let _ = for_stack.pop();
                        pc = usize::try_from(*exit_pc).unwrap_or(0);
                    }
                }
                FastRegOp::BoxF64 { dst, src } => {
                    let v = stack
                        .f64_regs
                        .get(f64_base.saturating_add(src.index()))
                        .copied()
                        .unwrap_or(0.0);
                    set_reg_at(
                        &mut stack.virt_regs,
                        reg_base,
                        *dst,
                        RVal::scalar_dbl(RDouble::from_raw_bits(v.to_bits())),
                    );
                    last_vis = true;
                }
                FastRegOp::BoxI32 { dst, src } => {
                    let v = stack
                        .i32_regs
                        .get(i32_base.saturating_add(src.index()))
                        .copied()
                        .unwrap_or(i32::MIN);
                    let ri = RInteger::from_finite_i32(v).unwrap_or(RInteger::NA);
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, RVal::scalar_int(ri));
                    last_vis = true;
                }
                FastRegOp::BoxSmallF64Vec { dst, slot, sv } => {
                    let inline_v = stack
                        .small_vecs
                        .get(sv_base.saturating_add(sv.index()))
                        .and_then(SmallF64Slot::to_rval);
                    let val = if let Some(v) = inline_v {
                        v
                    } else {
                        let slots = frame_slots(&stack.local_slots, slot_base, slot_len);
                        self.read_local_or_enclosing(slots, *slot, plan, cl.env_id)?
                    };
                    set_reg_at(&mut stack.virt_regs, reg_base, *dst, val);
                    last_vis = true;
                }
                FastRegOp::UnboxF64Guard { dst, src, deopt_pc } => {
                    let boxed = take_reg_at(&mut stack.virt_regs, reg_base, *src);
                    let unboxed = literal_scalar_f64(&boxed)
                        .map(|d| f64::from_bits(d.to_bits()))
                        .or_else(|| literal_finite_i32(&boxed).map(f64::from));
                    if let Some(val) = unboxed {
                        set_slice_at(
                            &mut stack.f64_regs,
                            f64_base.saturating_add(dst.index()),
                            val,
                        );
                    } else {
                        spill_small_vecs_to_local_slots(plan, stack, slot_base, sv_base);
                        pc = usize::try_from(*deopt_pc).unwrap_or(0);
                    }
                }
                FastRegOp::ConstructSmallF64Vec {
                    slot,
                    sv,
                    elems,
                    dst,
                } => {
                    let boxed_out = stack
                        .small_vecs
                        .get_mut(sv_base.saturating_add(sv.index()))
                        .and_then(|sv_slot| {
                            for (lane, freg) in sv_slot.lanes.iter_mut().zip(elems.iter()) {
                                *lane = stack
                                    .f64_regs
                                    .get(f64_base.saturating_add(freg.index()))
                                    .copied()
                                    .unwrap_or(0.0);
                            }
                            sv_slot.len = u8::try_from(elems.len()).unwrap_or(0);
                            dst.and_then(|d| sv_slot.to_rval().map(|v| (d, v)))
                        });
                    if let Some((d, v)) = boxed_out {
                        set_reg_at(&mut stack.virt_regs, reg_base, d, v);
                    }
                    set_slice_at(
                        &mut stack.local_slots,
                        slot_base.saturating_add(slot.index()),
                        None,
                    );
                    last_vis = false;
                }
                FastRegOp::VecGetF64ByI32 {
                    dst,
                    base_slot,
                    sv,
                    idx,
                } => {
                    let idx_1 = stack
                        .i32_regs
                        .get(i32_base.saturating_add(idx.index()))
                        .copied()
                        .unwrap_or(i32::MIN);
                    let fast_inline = stack
                        .small_vecs
                        .get(sv_base.saturating_add(sv.index()))
                        .and_then(|sv_s| read_inline_small_vec_f64(sv_s, idx_1));
                    let val = if let Some(v) = fast_inline {
                        v
                    } else {
                        self.read_spilled_vec_f64(
                            plan, stack, slot_base, slot_len, *base_slot, idx_1, cl.env_id,
                        )?
                    };
                    set_slice_at(
                        &mut stack.f64_regs,
                        f64_base.saturating_add(dst.index()),
                        val,
                    );
                }
                FastRegOp::VecSetF64ByI32InPlace {
                    slot,
                    sv,
                    idx,
                    val,
                    dst,
                } => {
                    let idx_1 = stack
                        .i32_regs
                        .get(i32_base.saturating_add(idx.index()))
                        .copied()
                        .unwrap_or(i32::MIN);
                    let fv = stack
                        .f64_regs
                        .get(f64_base.saturating_add(val.index()))
                        .copied()
                        .unwrap_or(0.0);
                    if let Some(d) = dst {
                        set_reg_at(
                            &mut stack.virt_regs,
                            reg_base,
                            *d,
                            RVal::scalar_dbl(RDouble::from_raw_bits(fv.to_bits())),
                        );
                    }
                    let inline_ok = stack
                        .small_vecs
                        .get_mut(sv_base.saturating_add(sv.index()))
                        .is_some_and(|sv_s| write_inline_small_vec_f64(sv_s, idx_1, fv));
                    if !inline_ok {
                        self.write_spilled_vec_f64(
                            plan, stack, slot_base, slot_len, sv_base, *slot, idx_1, fv, cl.env_id,
                        )?;
                    }
                    last_vis = false;
                }
            }
        }
        Ok(EvalOutput::vis(RVal::Null))
    }

    /// Executes a contiguous burst of unboxed scalar and inline `SmallF64Slot` instructions
    /// (including `ForRangeStep` `!write_var` backedges!) with disjoint `noalias` register slices
    /// pinned in hardware registers.
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `stack` - Active [`FastExecStack`].
    /// * `for_stack` - Active `for`-loop iterator stack.
    /// * `start_pc` - First unboxed instruction index.
    /// * `win` - Active frame [`BurstFrameWindow`] slice bounds.
    /// * `last_vis` - Mutable visibility flag.
    /// * `env_id` - Enclosing environment id.
    ///
    /// # Returns
    /// Next instruction offset `pc` to resume in `exec_fast_plan_on_stack`.
    ///
    /// # Errors
    /// Propagates arithmetic or warning handler errors from cold fallback paths.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn exec_unboxed_burst(
        &mut self,
        plan: &CompiledClosurePlan,
        stack: &mut FastExecStack,
        for_stack: &mut [ForIterState],
        start_pc: usize,
        win: BurstFrameWindow,
        last_vis: &mut bool,
        env_id: u32,
    ) -> Result<usize, crate::value::EvalFlow> {
        let mut cur_pc = start_pc;
        loop {
            let stop = {
                let f64_s = stack
                    .f64_regs
                    .get_mut(win.f64_base..win.f64_base.saturating_add(win.f64_len))
                    .unwrap_or(&mut []);
                let i32_s = stack
                    .i32_regs
                    .get_mut(win.i32_base..win.i32_base.saturating_add(win.i32_len))
                    .unwrap_or(&mut []);
                let bool_s = stack
                    .bool_regs
                    .get(win.bool_base..win.bool_base.saturating_add(win.bool_len))
                    .unwrap_or(&[]);
                let sv_s = stack
                    .small_vecs
                    .get_mut(win.sv_base..win.sv_base.saturating_add(win.sv_len))
                    .unwrap_or(&mut []);
                run_unboxed_slice_loop(
                    &plan.ops,
                    UnboxedFrameSlices {
                        floats: f64_s,
                        ints: i32_s,
                        bools: bool_s,
                        vecs: sv_s,
                    },
                    for_stack,
                    cur_pc,
                    last_vis,
                )
            };
            match stop {
                BurstStop::Done(next_pc) => return Ok(next_pc),
                BurstStop::InvR3Slow { dst, vr, resume_pc } => {
                    let res = self.eval_f64_inv_r3_slow(vr, env_id)?;
                    set_slice_at(
                        &mut stack.f64_regs,
                        win.f64_base.saturating_add(dst.index()),
                        res,
                    );
                    cur_pc = resume_pc;
                }
                BurstStop::VecSubPairSpilled {
                    dst,
                    base_slot,
                    ia,
                    ib,
                    resume_pc,
                } => {
                    let slot_opt = stack
                        .local_slots
                        .get(win.slot_base.saturating_add(base_slot.index()))
                        .and_then(Option::as_ref);
                    let na_f64 = f64::from_bits(RDouble::NA.to_bits());
                    let va = read_vec_f64_by_i32(slot_opt, ia).unwrap_or(na_f64);
                    let vb = read_vec_f64_by_i32(slot_opt, ib).unwrap_or(na_f64);
                    set_slice_at(
                        &mut stack.f64_regs,
                        win.f64_base.saturating_add(dst.index()),
                        eval_unboxed_f64_sub(va, vb),
                    );
                    cur_pc = resume_pc;
                }
                BurstStop::ScaledProdSpilled {
                    slot,
                    i_1,
                    m_slot,
                    m_sv,
                    mi_1,
                    va,
                    vb,
                    negate,
                    resume_pc,
                } => {
                    self.exec_spilled_vec_add_scaled_prod(
                        plan,
                        stack,
                        (win.slot_base, win.sv_base),
                        (slot, i_1),
                        (m_slot, m_sv, mi_1),
                        (va, vb, negate),
                    );
                    cur_pc = resume_pc;
                }
                BurstStop::AxpyGuardFailed { deopt_pc } => {
                    spill_small_vecs_to_local_slots(plan, stack, win.slot_base, win.sv_base);
                    return Ok(deopt_pc);
                }
                BurstStop::AxpyBoxedOrSpilled {
                    dst_slot,
                    dst_sv,
                    x_slot,
                    y_slot,
                    av,
                    negate_term,
                    dst,
                    inline_ok,
                    resume_pc,
                } => {
                    if inline_ok {
                        let _ = dst
                            .and_then(|d| {
                                stack
                                    .small_vecs
                                    .get(win.sv_base.saturating_add(dst_sv.index()))
                                    .and_then(SmallF64Slot::to_rval)
                                    .map(|v| (d, v))
                            })
                            .map(|(d, v)| set_reg_at(&mut stack.virt_regs, win.reg_base, d, v));
                    } else {
                        self.exec_spilled_small_axpy(
                            plan,
                            stack,
                            (win.slot_base, win.slot_len, win.reg_base, win.sv_base),
                            (dst_slot, x_slot, y_slot),
                            (av, negate_term, dst),
                            env_id,
                        )?;
                    }
                    cur_pc = resume_pc;
                }
            }
        }
    }

    /// Evaluates `1.0 / (vr * sqrt(vr))` on non-positive or `NA`/`NaN` inputs, flushing domain warnings.
    ///
    /// # Arguments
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
    fn eval_f64_inv_r3_slow(
        &mut self,
        vr: f64,
        env_id: u32,
    ) -> Result<f64, crate::value::EvalFlow> {
        let mut warns = Vec::new();
        let sr = FastMath1Op::Sqrt.eval_f64(vr, &mut warns);
        if !warns.is_empty() {
            self.flush_warnings(warns, env_id)?;
        }
        let den = RDouble::from_raw_bits(vr.to_bits()).r_mul(RDouble::from_raw_bits(sr.to_bits()));
        Ok(f64::from_bits(RDouble::ONE.r_div(den).to_bits()))
    }

    /// Reads 1-based element `idx_1` from a spilled `local_slots[base_slot]` vector or generic `[` fallback.
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `stack` - Active [`FastExecStack`].
    /// * `slot_base` - Frame base in `local_slots`.
    /// * `slot_len` - Frame slot count.
    /// * `base_slot` - Source vector [`LocalSlotIdx`].
    /// * `idx_1` - 1-based R integer index.
    /// * `env_id` - Enclosing environment id.
    ///
    /// # Returns
    /// Extracted `f64` value (`NA_real_` on out-of-bounds or `NA`).
    ///
    /// # Errors
    /// Propagates subsetting or condition handler errors.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn read_spilled_vec_f64(
        &mut self,
        plan: &CompiledClosurePlan,
        stack: &FastExecStack,
        slot_base: usize,
        slot_len: usize,
        base_slot: LocalSlotIdx,
        idx_1: i32,
        env_id: u32,
    ) -> Result<f64, crate::value::EvalFlow> {
        let slot_opt = stack
            .local_slots
            .get(slot_base.saturating_add(base_slot.index()))
            .and_then(Option::as_ref);
        if let Some(fast_v) = read_vec_f64_by_i32(slot_opt, idx_1) {
            return Ok(fast_v);
        }
        let slots = frame_slots(&stack.local_slots, slot_base, slot_len);
        let bval = self.read_local_or_enclosing(slots, base_slot, plan, env_id)?;
        let ri = RInteger::from_finite_i32(idx_1).unwrap_or(RInteger::NA);
        let mut warns = Vec::new();
        let sub = self.finish_op_with_warns(
            eval_subset_single(&bval, &[RVal::scalar_int(ri)], true, &mut warns),
            warns,
            env_id,
        )?;
        Ok(literal_scalar_f64(&sub).map_or_else(
            || f64::from_bits(RDouble::NA.to_bits()),
            |d| f64::from_bits(d.to_bits()),
        ))
    }

    /// Spills inline small vectors and writes `fv` into `local_slots[slot]` at `idx_1` (growing or erroring via `apply_subassign_single` if out of bounds).
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `stack` - Mutable [`FastExecStack`].
    /// * `slot_base` - Frame base in `local_slots`.
    /// * `slot_len` - Frame slot count.
    /// * `sv_base` - Frame base in `small_vecs`.
    /// * `slot` - Target [`LocalSlotIdx`].
    /// * `idx_1` - 1-based R integer index.
    /// * `fv` - Replacement `f64` value.
    /// * `env_id` - Enclosing environment id.
    ///
    /// # Returns
    /// `Ok(())` when complete.
    ///
    /// # Errors
    /// Propagates subassignment or warning handler errors.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn write_spilled_vec_f64(
        &mut self,
        plan: &CompiledClosurePlan,
        stack: &mut FastExecStack,
        slot_base: usize,
        slot_len: usize,
        sv_base: usize,
        slot: LocalSlotIdx,
        idx_1: i32,
        fv: f64,
        env_id: u32,
    ) -> Result<(), crate::value::EvalFlow> {
        spill_small_vecs_to_local_slots(plan, stack, slot_base, sv_base);
        let handled = stack
            .local_slots
            .get_mut(slot_base.saturating_add(slot.index()))
            .is_some_and(|slot_ref| {
                write_vec_f64_by_i32_in_place(slot_ref, idx_1, fv, &mut self.cow_copies)
            });
        if !handled {
            let slots_mut = frame_slots_mut(&mut stack.local_slots, slot_base, slot_len);
            let mut target = self.take_local_or_enclosing(slots_mut, slot, plan, env_id)?;
            let ri = RInteger::from_finite_i32(idx_1).unwrap_or(RInteger::NA);
            let rval = RVal::scalar_dbl(RDouble::from_raw_bits(fv.to_bits()));
            let mut warns = Vec::new();
            let raw_res = apply_subassign_single(
                &mut target,
                &[RVal::scalar_int(ri)],
                &rval,
                &mut self.cow_copies,
                &mut warns,
            );
            set_slice_at(
                &mut stack.local_slots,
                slot_base.saturating_add(slot.index()),
                Some(target),
            );
            let _ = self.finish_op_with_warns(raw_res.map(|()| RVal::Null), warns, env_id)?;
        }
        Ok(())
    }

    /// Spills inline small vectors and executes `VecAddScaledProdInPlace` on `local_slots`.
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `stack` - Mutable [`FastExecStack`].
    /// * `bases` - `(slot_base, sv_base)` frame offsets.
    /// * `target` - `(slot, idx_1)` target coordinate.
    /// * `mult` - `(m_slot, m_sv, m_idx_1)` multiplier coordinate.
    /// * `factors` - `(va, vb, negate)` scalar factors.
    #[cold]
    #[inline(never)]
    fn exec_spilled_vec_add_scaled_prod(
        &mut self,
        plan: &CompiledClosurePlan,
        stack: &mut FastExecStack,
        bases: (usize, usize),
        target: (LocalSlotIdx, i32),
        mult: (LocalSlotIdx, SmallVecSlotIdx, i32),
        factors: (f64, f64, bool),
    ) {
        let (slot_base, sv_base) = bases;
        let (slot, i_1) = target;
        let (m_slot, m_sv, mi_1) = mult;
        let (va, vb, negate) = factors;
        let na_f64 = f64::from_bits(RDouble::NA.to_bits());
        let m_inline = stack
            .small_vecs
            .get(sv_base.saturating_add(m_sv.index()))
            .and_then(|ms| read_inline_small_vec_f64(ms, mi_1));
        spill_small_vecs_to_local_slots(plan, stack, slot_base, sv_base);
        let m_val = m_inline
            .or_else(|| {
                read_vec_f64_by_i32(
                    stack
                        .local_slots
                        .get(slot_base.saturating_add(m_slot.index()))
                        .and_then(Option::as_ref),
                    mi_1,
                )
            })
            .unwrap_or(na_f64);
        let cur = read_vec_f64_by_i32(
            stack
                .local_slots
                .get(slot_base.saturating_add(slot.index()))
                .and_then(Option::as_ref),
            i_1,
        )
        .unwrap_or(na_f64);
        let next = eval_unboxed_scaled_prod_acc(cur, m_val, va, vb, negate);
        let _ = stack
            .local_slots
            .get_mut(slot_base.saturating_add(slot.index()))
            .map(|slot_ref| {
                write_vec_f64_by_i32_in_place(slot_ref, i_1, next, &mut self.cow_copies)
            });
    }

    /// Spills inline small vectors and executes `SmallF64AxpyLocal` against `local_slots` (falling back to generic vector arithmetic if resized/attributed).
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `stack` - Mutable [`FastExecStack`].
    /// * `bases` - `(slot_base, slot_len, reg_base, sv_base)` offsets.
    /// * `vec_slots` - `(dst_slot, x_slot, y_slot)` indices.
    /// * `params` - `(alpha, negate_term, optional_dst_reg)`.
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
        &mut self,
        plan: &CompiledClosurePlan,
        stack: &mut FastExecStack,
        bases: (usize, usize, usize, usize),
        vec_slots: (LocalSlotIdx, LocalSlotIdx, LocalSlotIdx),
        params: (f64, bool, Option<RegIdx>),
        env_id: u32,
    ) -> Result<(), crate::value::EvalFlow> {
        let (slot_base, slot_len, reg_base, sv_base) = bases;
        let (dst_slot, x_slot, y_slot) = vec_slots;
        let (av, negate_term, dst) = params;
        spill_small_vecs_to_local_slots(plan, stack, slot_base, sv_base);
        let fslots = frame_slots_mut(&mut stack.local_slots, slot_base, slot_len);
        if !exec_small_f64_axpy_slots(fslots, dst_slot, x_slot, av, y_slot, negate_term) {
            let slots = frame_slots(&stack.local_slots, slot_base, slot_len);
            let xv = self.read_local_or_enclosing(slots, x_slot, plan, env_id)?;
            let yv = self.read_local_or_enclosing(slots, y_slot, plan, env_id)?;
            let aval = RVal::scalar_dbl(RDouble::from_raw_bits(av.to_bits()));
            let mut warns = Vec::new();
            let scaled = eval_binary_arith_owned("*", aval, yv, &mut warns)?;
            let add_op = if negate_term { "-" } else { "+" };
            let comb = eval_binary_arith_owned(add_op, xv, scaled, &mut warns);
            let res = self.finish_op_with_warns(comb, warns, env_id)?;
            set_slice_at(
                &mut stack.local_slots,
                slot_base.saturating_add(dst_slot.index()),
                Some(res),
            );
        }
        let _ = dst
            .and_then(|d| {
                stack
                    .local_slots
                    .get(slot_base.saturating_add(dst_slot.index()))
                    .cloned()
                    .flatten()
                    .map(|v| (d, v))
            })
            .map(|(d, v)| set_reg_at(&mut stack.virt_regs, reg_base, d, v));
        Ok(())
    }

    /// Executes [`FastRegOp::Elemental`] across all 5 fused vector kernels with S3 `Ops` fallback.
    ///
    /// # Arguments
    /// * `kernel` - Fused [`ElementalKernelOp`].
    /// * `va` - First operand [`RVal`].
    /// * `vb` - Second operand [`RVal`].
    /// * `vc` - Third operand [`RVal`] (unused for `SumSq2`).
    /// * `cl` - Active [`ClosureVal`].
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `self_valid` - Mutable self-binding validity cache.
    ///
    /// # Returns
    /// Resulting [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates arithmetic, S3 method, or warning handler errors.
    #[allow(clippy::too_many_arguments)]
    fn exec_fast_elemental(
        &mut self,
        kernel: ElementalKernelOp,
        va: RVal,
        vb: RVal,
        vc: RVal,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        self_valid: &mut bool,
    ) -> FlowResult {
        let top = match kernel {
            ElementalKernelOp::SumSq2 => {
                if va.is_object() || vb.is_object() {
                    let a2 = self
                        .call_builtin("*", vec![(None, va.clone()), (None, va)], cl.env_id)?
                        .value;
                    let b2 = self
                        .call_builtin("*", vec![(None, vb.clone()), (None, vb)], cl.env_id)?
                        .value;
                    let out = self.call_builtin("+", vec![(None, a2), (None, b2)], cl.env_id)?;
                    *self_valid = self.is_self_binding_unchanged(cl, plan);
                    return Ok(out);
                }
                let mut warns = Vec::new();
                let raw_res = eval_sum_sq2_owned(va, vb, &mut warns);
                let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                return Ok(EvalOutput::vis(res));
            }
            ElementalKernelOp::Fma => TernaryF64Op::Fma,
            ElementalKernelOp::Fms => TernaryF64Op::Fms,
            ElementalKernelOp::SubAdd => TernaryF64Op::SubAdd,
            ElementalKernelOp::ScaledMulAdd { scale_bits } => {
                TernaryF64Op::ScaledMulAdd(scale_bits)
            }
        };
        if va.is_object() || vb.is_object() || vc.is_object() {
            let out = match top {
                TernaryF64Op::Fma => {
                    let p = self
                        .call_builtin("*", vec![(None, va), (None, vb)], cl.env_id)?
                        .value;
                    self.call_builtin("+", vec![(None, p), (None, vc)], cl.env_id)?
                }
                TernaryF64Op::Fms => {
                    let p = self
                        .call_builtin("*", vec![(None, va), (None, vb)], cl.env_id)?
                        .value;
                    self.call_builtin("-", vec![(None, p), (None, vc)], cl.env_id)?
                }
                TernaryF64Op::SubAdd => {
                    let d = self
                        .call_builtin("-", vec![(None, va), (None, vb)], cl.env_id)?
                        .value;
                    self.call_builtin("+", vec![(None, d), (None, vc)], cl.env_id)?
                }
                TernaryF64Op::ScaledMulAdd(bits) => {
                    let sc = RVal::scalar_dbl(RDouble::from_raw_bits(bits));
                    let sa = self
                        .call_builtin("*", vec![(None, sc), (None, va)], cl.env_id)?
                        .value;
                    let p = self
                        .call_builtin("*", vec![(None, sa), (None, vb)], cl.env_id)?
                        .value;
                    self.call_builtin("+", vec![(None, p), (None, vc)], cl.env_id)?
                }
            };
            *self_valid = self.is_self_binding_unchanged(cl, plan);
            return Ok(out);
        }
        let mut warns = Vec::new();
        let raw_res = eval_ternary_f64_owned(top, va, vb, vc, &mut warns);
        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
        Ok(EvalOutput::vis(res))
    }

    /// Executes [`FastRegOp::MandelbrotRecurrenceLoop`] in place when `max_val >= 1` and slot vectors conform.
    ///
    /// # Arguments
    /// * `local_slots` - Frame local slot slab.
    /// * `slot_base` - Current frame offset in `local_slots`.
    /// * `payload` - [`MandelbrotLoopPayload`] slot indices and scale bits.
    /// * `max_val` - Evaluated `max_iter` bound [`RVal`].
    ///
    /// # Returns
    /// `true` when executed in place, `false` to branch to `payload.fallback_pc`.
    #[allow(clippy::similar_names)]
    fn exec_mandelbrot_loop_op(
        &mut self,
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
        let cr_val = local_slots
            .get(slot_base.saturating_add(payload.cr_slot.index()))
            .cloned()
            .flatten()
            .unwrap_or(RVal::Null);
        let ci_val = local_slots
            .get(slot_base.saturating_add(payload.ci_slot.index()))
            .cloned()
            .flatten()
            .unwrap_or(RVal::Null);
        let mut zr_val = local_slots
            .get_mut(slot_base.saturating_add(payload.zr_slot.index()))
            .and_then(Option::take)
            .unwrap_or(RVal::Null);
        let mut zi_val = local_slots
            .get_mut(slot_base.saturating_add(payload.zi_slot.index()))
            .and_then(Option::take)
            .unwrap_or(RVal::Null);
        let ok = eval_mandelbrot_recurrence_in_place(
            trips,
            (&mut zr_val, &mut zi_val),
            (&cr_val, &ci_val),
            payload.scale_bits,
            &mut self.cow_copies,
        );
        set_slice_at(
            local_slots,
            slot_base.saturating_add(payload.zr_slot.index()),
            Some(zr_val),
        );
        set_slice_at(
            local_slots,
            slot_base.saturating_add(payload.zi_slot.index()),
            Some(zi_val),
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

    /// Executes [`FastRegOp::CountLeF64`] via streaming SIMD reduction or R builtin fallback.
    ///
    /// # Arguments
    /// * `v_val` - Evaluated vector [`RVal`].
    /// * `l_val` - Evaluated limit [`RVal`].
    /// * `masked_non_nan` - `true` when `!is.na(v) & !is.nan(v) & v <= limit`.
    /// * `cl` - Active [`ClosureVal`].
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `self_valid` - Mutable self-binding validity cache.
    ///
    /// # Returns
    /// Resulting [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates relational, logical, or `sum` errors from R fallback.
    #[allow(clippy::similar_names)]
    fn exec_count_le_f64(
        &mut self,
        v_val: RVal,
        l_val: RVal,
        masked_non_nan: bool,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        self_valid: &mut bool,
    ) -> FlowResult {
        if let Some(fast_res) = eval_count_le_f64_fast(&v_val, &l_val, masked_non_nan) {
            return Ok(EvalOutput::vis(fast_res));
        }
        let pred = if masked_non_nan {
            let na_v = self
                .call_builtin("is.na", vec![(None, v_val.clone())], cl.env_id)?
                .value;
            let not_na = self.call_builtin("!", vec![(None, na_v)], cl.env_id)?.value;
            let nan_v = self
                .call_builtin("is.nan", vec![(None, v_val.clone())], cl.env_id)?
                .value;
            let not_nan = self
                .call_builtin("!", vec![(None, nan_v)], cl.env_id)?
                .value;
            let m1 = self
                .call_builtin("&", vec![(None, not_na), (None, not_nan)], cl.env_id)?
                .value;
            let le_v = self
                .call_builtin("<=", vec![(None, v_val), (None, l_val)], cl.env_id)?
                .value;
            self.call_builtin("&", vec![(None, m1), (None, le_v)], cl.env_id)?
                .value
        } else {
            self.call_builtin("<=", vec![(None, v_val), (None, l_val)], cl.env_id)?
                .value
        };
        let out = self.call_builtin("sum", vec![(None, pred)], cl.env_id)?;
        *self_valid = self.is_self_binding_unchanged(cl, plan);
        Ok(out)
    }

    /// Evaluates `base$field` inside a fast-plan execution frame.
    ///
    /// # Arguments
    /// * `base` - Evaluated base object.
    /// * `field_name` - Member field name.
    /// * `env_id` - Enclosing lexical environment id.
    ///
    /// # Returns
    /// Extracted [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates S3 `$.<cls>` or invalid atomic `$` errors.
    pub(crate) fn eval_fast_dollar(
        &mut self,
        base: RVal,
        field_name: &str,
        env_id: u32,
    ) -> FlowResult {
        if let RVal::S4(ref s4) = base {
            if let Some(out) = self.try_dispatch_s4_direct(
                "$",
                &[base.clone(), RVal::scalar_str(field_name.to_owned())],
                vec![
                    (None, base.clone()),
                    (None, RVal::scalar_str(field_name.to_owned())),
                ],
                None,
                env_id,
            )? {
                return Ok(out);
            }
            if self.ref_classes.contains_key(&s4.class_name) {
                return self.eval_ref_class_dollar(&base, field_name);
            }
        }
        if self.val_is_object(&base)
            && !matches!(base, RVal::S4(_))
            && let Some((mname, mfn, rem)) = self.find_s3_op_or_group("$", None, &base, env_id)
        {
            let ctx = S3ActiveContext {
                generic: "$".to_owned(),
                method_name: mname,
                remaining_classes: rem,
                forwarded_args: vec![(None, base), (None, RVal::scalar_str(field_name))],
                search_env: env_id,
            };
            return self.invoke_s3_method_with_ctx(mfn, ctx);
        }
        match base {
            RVal::Null => Ok(EvalOutput::vis(RVal::Null)),
            RVal::Env(eid) => {
                let has_exact = usize::try_from(eid)
                    .ok()
                    .and_then(|i| self.envs.get(i))
                    .is_some_and(|e| e.bindings.contains_key(field_name));
                if has_exact {
                    Ok(EvalOutput::vis(self.lookup_var(eid, field_name, false)?))
                } else {
                    Ok(EvalOutput::vis(RVal::Null))
                }
            }
            RVal::List(lb) => {
                let val = lb
                    .attrs
                    .names
                    .as_deref()
                    .and_then(|nms| match_name_index(nms, field_name, false))
                    .and_then(|pos| lb.elems.get(pos))
                    .cloned()
                    .unwrap_or(RVal::Null);
                Ok(EvalOutput::vis(val))
            }
            RVal::MissingArg
            | RVal::Symbol(_)
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Err(rt_err("$ operator is invalid for atomic vectors").into()),
        }
    }

    /// Resolves and invokes a dynamic user/local callable from inside [`Self::exec_fast_plan`],
    /// dispatching fast-plan callees directly or materializing shadow [`EnvSlot`](crate::vm::EnvSlot)
    /// + [`CallFrame`] records on demand when calling dynamic/NSE closures.
    ///
    /// # Arguments
    /// * `cl` - Active caller [`ClosureVal`].
    /// * `plan` - Active caller [`CompiledClosurePlan`].
    /// * `stack` - Active [`FastExecStack`] owning current and ancestor self-call frames.
    /// * `bases` - Active [`FrameBases`] offsets inside `stack`.
    /// * `call_spec` - [`DynamicCallSpec`] call metadata.
    /// * `caller_env` - Dynamic caller environment id of the root activation.
    /// * `s3_ctx` - Optional S3 context of the root activation.
    ///
    /// # Returns
    /// Callee [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates lookup, argument-matching, or callee evaluation errors.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn exec_fast_dynamic_call(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        stack: &mut FastExecStack,
        bases: FrameBases,
        call_spec: DynamicCallSpec<'_>,
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) -> FlowResult {
        let slot_base = bases.slot;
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
            None => self.lookup_var(cl.env_id, &fname, true)?,
        };

        // Direct slot-to-slot fast call when `callee` is ALSO an eligible fast-plan closure (or 1-arg S3 generic or non-NSE builtin) and args are pure!
        let cur_slots = frame_slots(&stack.local_slots, slot_base, slot_len);
        if let RVal::Builtin(ref bname) = callee
            && !is_disqualifying_head(bname)
            && let Some(eval_args) =
                self.try_eval_pure_fast_args(raw_args, cur_slots, plan, cl.env_id)
        {
            return self.call_builtin(bname, eval_args, cl.env_id);
        }
        if let RVal::Closure(ref target_cl) = callee
            && let Some(eval_args) =
                self.try_eval_pure_fast_args(raw_args, cur_slots, plan, cl.env_id)
        {
            if let Some(sub_plan) = self.resolve_or_recompile_fast_plan(target_cl)
                && let Some(matched) = match_strict_args(&target_cl.params, eval_args.clone())
            {
                return self.exec_fast_plan(target_cl, &sub_plan, matched, caller_env, None);
            }
            if let [(None, recv)] = eval_args.as_slice()
                && let Some(s3_res) = self.try_fast_s3_generic_call(target_cl, recv, caller_env)
            {
                return s3_res;
            }
        }

        // Materialize shadow ancestor `SelfCall` frames (if any) + active caller `slots` into real
        // `EnvSlot` + `CallFrame` entries so `parent.frame()`, `sys.nframe()`, `substitute()`, and
        // `tryCatch` unwinding behave with 100% R fidelity!
        let mut materialized_frames: Vec<(usize, u32)> =
            Vec::with_capacity(stack.self_frames.len().saturating_add(1));
        let mut prev_caller_env = caller_env;
        for (depth_idx, sframe) in stack.self_frames.iter().enumerate() {
            let anc_base = sframe.prev_slot_base;
            let anc_env = self.alloc_env(Some(cl.env_id));
            for (idx, name) in plan.slot_names.iter().enumerate() {
                if let Some(Some(val)) = stack.local_slots.get(anc_base.saturating_add(idx)) {
                    self.set_var(anc_env, name.clone(), val.clone());
                }
            }
            let anc_caller_num = self
                .call_stack
                .iter()
                .rposition(|f| f.env_id == prev_caller_env)
                .map_or(0, |pos| pos.saturating_add(1));
            self.call_stack.push(CallFrame {
                env_id: anc_env,
                caller_frame_num: anc_caller_num,
                func: RVal::Closure(cl.clone()),
                call_expr: RVal::make_call(sframe.call_expr.clone(), Vec::new()),
                on_exit: Vec::new(),
                s3_ctx: (depth_idx == 0).then(|| s3_ctx.cloned()).flatten(),
                s4_ctx: None,
                srcref: cl.attrs.custom.get("srcref").cloned(),
            });
            materialized_frames.push((anc_base, anc_env));
            prev_caller_env = anc_env;
        }

        let frame_env = self.alloc_env(Some(cl.env_id));
        for (idx, name) in plan.slot_names.iter().enumerate() {
            if let Some(Some(val)) = stack.local_slots.get(slot_base.saturating_add(idx)) {
                self.set_var(frame_env, name.clone(), val.clone());
            }
        }
        let caller_frame_num = self
            .call_stack
            .iter()
            .rposition(|f| f.env_id == prev_caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let synth_call = RVal::make_call(RVal::Symbol(fname), raw_args.to_vec());
        self.call_stack.push(CallFrame {
            env_id: frame_env,
            caller_frame_num,
            func: RVal::Closure(cl.clone()),
            call_expr: synth_call.clone(),
            on_exit: Vec::new(),
            s3_ctx: stack
                .self_frames
                .is_empty()
                .then(|| s3_ctx.cloned())
                .flatten(),
            s4_ctx: None,
            srcref: cl.attrs.custom.get("srcref").cloned(),
        });
        materialized_frames.push((slot_base, frame_env));

        let pin_mark = self.gc_pinned_rvals.len();
        self.gc_pinned_rvals.extend(
            stack
                .virt_regs
                .iter()
                .filter(|v| !matches!(v, RVal::Null))
                .cloned(),
        );
        let call_res = self.invoke_raw_call(&callee, raw_args, &synth_call, frame_env);
        self.gc_pinned_rvals.truncate(pin_mark);

        for _ in 0..materialized_frames.len() {
            let _ = self.call_stack.pop();
        }

        // Synchronize any bindings mutated via `parent.frame()` / `<<-` back into `stack.local_slots`!
        for &(f_base, f_env) in &materialized_frames {
            let env_idx = usize::try_from(f_env).unwrap_or(usize::MAX);
            for (idx, name) in plan.slot_names.iter().enumerate() {
                let updated = self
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

        self.maybe_collect_garbage_with_fast_stack(&call_res, stack);
        call_res
    }

    /// Reads an eager lexical variable previously verified via [`Self::has_eager_var`].
    ///
    /// # Arguments
    /// * `start_env` - Starting environment id.
    /// * `name` - Variable symbol name.
    ///
    /// # Returns
    /// Cloned [`RVal`].
    #[must_use]
    pub fn read_eager_var(&self, start_env: u32, name: &str) -> RVal {
        let mut cur = Some(start_env);
        while let Some(eid) = cur {
            let Some(env) = usize::try_from(eid).ok().and_then(|i| self.envs.get(i)) else {
                break;
            };
            if let Some(VarSlot::Eager(v)) = env.bindings.get(name) {
                return v.clone();
            }
            cur = env.parent;
        }
        RVal::Null
    }

    /// Evaluates a raw argument previously verified via [`is_eager_safe_raw_arg`] without promise allocation.
    ///
    /// # Arguments
    /// * `expr` - Verified literal, eager symbol, or pure arithmetic expression.
    /// * `caller_env` - Caller environment id.
    ///
    /// # Returns
    /// Evaluated [`RVal`].
    #[must_use]
    pub fn eval_verified_eager_arg(&self, expr: &RVal, caller_env: u32) -> RVal {
        try_eval_pure_call_arg(expr, self, caller_env).unwrap_or(RVal::Null)
    }

    /// Evaluates a single pure expression (`literal`, `slot`, eager outer variable, or guarded
    /// untagged arithmetic call) against `slots` without promise or `EnvSlot` allocation.
    ///
    /// # Arguments
    /// * `expr` - Candidate call-site argument expression.
    /// * `slots` - Active caller local slots.
    /// * `plan` - Active caller [`CompiledClosurePlan`].
    /// * `enclosing_env` - Caller closure lexical `env_id`.
    ///
    /// # Returns
    /// `Some(RVal)` when `expr` reduces purely and warning-free, else `None`.
    fn try_eval_pure_fast_expr(
        &self,
        expr: &RVal,
        slots: &[Option<RVal>],
        plan: &CompiledClosurePlan,
        enclosing_env: u32,
    ) -> Option<RVal> {
        match expr {
            RVal::Null
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::AltRep(_)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_)
            | RVal::ExternalPtr(_)
            | RVal::WeakRef(_) => Some(expr.clone()),
            RVal::Symbol(s) => plan
                .slot_names
                .iter()
                .position(|n| n == s)
                .and_then(|i| slots.get(i))
                .and_then(Option::as_ref)
                .cloned()
                .or_else(|| {
                    self.has_eager_var(enclosing_env, s)
                        .then(|| self.read_eager_var(enclosing_env, s))
                }),
            RVal::MissingArg => None,
            RVal::Call(lc) => {
                if self.base_guard_epoch != BaseGuardEpoch::INITIAL {
                    return None;
                }
                let op = sym_str(&lc.head);
                match (op, lc.args.as_slice()) {
                    ("+" | "-", [(None, a0)]) => {
                        let v0 = self.try_eval_pure_fast_expr(a0, slots, plan, enclosing_env)?;
                        if v0.is_object() {
                            return None;
                        }
                        let mut warns = Vec::new();
                        eval_unary_op(op, &v0, &mut warns).ok()
                    }
                    ("+" | "-" | "*" | "/", [(None, a0), (None, a1)]) => {
                        let lv = self.try_eval_pure_fast_expr(a0, slots, plan, enclosing_env)?;
                        let rv = self.try_eval_pure_fast_expr(a1, slots, plan, enclosing_env)?;
                        if lv.is_object() || rv.is_object() {
                            return None;
                        }
                        let mut warns = Vec::new();
                        let res = eval_binary_arith_owned(op, lv, rv, &mut warns).ok()?;
                        warns.is_empty().then_some(res)
                    }
                    _ => None,
                }
            }
        }
    }

    /// Evaluates `raw_args` without allocating promises when every argument is pure/eager.
    ///
    /// # Arguments
    /// * `raw_args` - Raw `(tag, expr)` pairs.
    /// * `slots` - Active caller local slots.
    /// * `plan` - Active caller [`CompiledClosurePlan`].
    /// * `enclosing_env` - Caller closure lexical `env_id`.
    ///
    /// # Returns
    /// `Some(eval_args)` when all args are pure/eager, `None` when any arg requires lazy promises.
    fn try_eval_pure_fast_args(
        &self,
        raw_args: &[(Option<String>, RVal)],
        slots: &[Option<RVal>],
        plan: &CompiledClosurePlan,
        enclosing_env: u32,
    ) -> Option<Vec<(Option<String>, RVal)>> {
        let mut out = Vec::with_capacity(raw_args.len());
        for (tag, expr) in raw_args {
            let val = self.try_eval_pure_fast_expr(expr, slots, plan, enclosing_env)?;
            out.push((tag.clone(), val));
        }
        Some(out)
    }

    /// Reads a captured lexical upvalue via generational [`UpvalueSlot`] lookup, falling back to
    /// parent-chain resolution when the variable is lazy or resides in an ancestor frame.
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `upval` - Upvalue descriptor index.
    /// * `enclosing_env` - Closure lexical `env_id`.
    ///
    /// # Returns
    /// Resolved [`RVal`].
    ///
    /// # Errors
    /// Propagates unbound-symbol or promise forcing errors.
    fn exec_load_upvalue(
        &mut self,
        plan: &CompiledClosurePlan,
        upval: UpvalueIdx,
        enclosing_env: u32,
    ) -> FlowResult<RVal> {
        let Some(spec) = plan.upvalues.get(upval.index()).copied() else {
            return Err(rt_err("invalid upvalue descriptor").into());
        };
        let name = plan
            .symbols
            .get(usize::from(spec.sym_idx))
            .map_or("", String::as_str);
        if let Some(env) = self.resolve_env_gen(spec.env_gen)
            && let Some(VarSlot::Eager(val)) = env.bindings.get(name)
        {
            return Ok(val.clone());
        }
        self.lookup_var(enclosing_env, name, false)
    }

    /// Mutates a captured lexical upvalue (`var <<- val`) directly in its generational [`EnvSlot`]
    /// when already bound there, or delegates to `super_set_from_parent(Some(enclosing_env), ...)`.
    ///
    /// # Arguments
    /// * `plan` - Active [`CompiledClosurePlan`].
    /// * `upval` - Upvalue descriptor index.
    /// * `enclosing_env` - Closure lexical `env_id`.
    /// * `val` - Assigned [`RVal`].
    ///
    /// # Returns
    /// `Ok(())` when mutation succeeds.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::NamespaceSealedMutation`] (`E1404`) when mutating a sealed namespace binding.
    fn exec_store_upvalue(
        &mut self,
        plan: &CompiledClosurePlan,
        upval: UpvalueIdx,
        enclosing_env: u32,
        val: RVal,
    ) -> FlowResult<()> {
        let Some(spec) = plan.upvalues.get(upval.index()).copied() else {
            return Ok(());
        };
        let name = plan
            .symbols
            .get(usize::from(spec.sym_idx))
            .cloned()
            .unwrap_or_default();
        if spec.env_gen.slot != Self::BASE_ENV
            && spec.env_gen.slot != Self::EMPTY_ENV
            && self
                .resolve_env_gen(spec.env_gen)
                .is_some_and(|e| e.bindings.contains_key(&name))
        {
            return self.write_var_checked(spec.env_gen.slot, name, val);
        }
        self.super_set_from_parent_checked(Some(enclosing_env), name, val)
    }

    /// Evaluates a 1-argument generic receiver expression (including pure `base[[idx]]` / `base[idx]`
    /// element extractions on unclassed local vectors/lists) without allocating a shadow frame.
    ///
    /// # Arguments
    /// * `expr` - Receiver expression at a confirmed 1-arg S3/S4 generic call site.
    /// * `slots` - Synced active local slots.
    /// * `plan` - Active caller [`CompiledClosurePlan`].
    /// * `enclosing_env` - Caller closure lexical `env_id`.
    ///
    /// # Returns
    /// `Some(RVal)` when evaluated cleanly without warnings or errors, else `None`.
    fn try_eval_generic_receiver_expr(
        &self,
        expr: &RVal,
        slots: &[Option<RVal>],
        plan: &CompiledClosurePlan,
        enclosing_env: u32,
    ) -> Option<RVal> {
        if let Some(v) = self.try_eval_pure_fast_expr(expr, slots, plan, enclosing_env) {
            return Some(v);
        }
        let RVal::Call(lc) = unwrap_parens(expr) else {
            return None;
        };
        let op = sym_str(&lc.head);
        if !matches!(op, "[" | "[[") || self.base_guard_epoch != BaseGuardEpoch::INITIAL {
            return None;
        }
        let [(None, base_e), (None, idx_e)] = lc.args.as_slice() else {
            return None;
        };
        let base_v = self.try_eval_pure_fast_expr(base_e, slots, plan, enclosing_env)?;
        if base_v.is_object() {
            return None;
        }
        let idx_v = self.try_eval_pure_fast_expr(idx_e, slots, plan, enclosing_env)?;
        let mut warns = Vec::new();
        let res = if op == "[[" {
            eval_subset_double(&base_v, &[idx_v], true, &mut warns).ok()?
        } else {
            eval_subset_single(&base_v, &[idx_v], true, &mut warns).ok()?
        };
        warns.is_empty().then_some(res)
    }

    /// Executes [`FastRegOp::CallGeneric`] using the call site's 4-way [`crate::oop::S3CallSitePic`]
    /// keyed by `(S3DispatchEpoch, S4DispatchEpoch, ClassSignatureId)`, falling back seamlessly to
    /// [`Self::exec_fast_dynamic_call`] on non-generics, multi-class hierarchies, or NSE methods.
    ///
    /// # Arguments
    /// * `cl` - Active caller [`ClosureVal`].
    /// * `plan` - Active caller [`CompiledClosurePlan`].
    /// * `stack` - Active [`FastExecStack`].
    /// * `bases` - Active [`FrameBases`].
    /// * `pic_idx` - Call-site [`PicSlotIdx`] in `plan.pics`.
    /// * `sym_idx` - Callee symbol index in `plan.symbols`.
    /// * `raw_args` - Single-element raw call argument slice.
    /// * `caller_env` - Dynamic caller environment id.
    /// * `s3_ctx` - Optional active S3 context.
    ///
    /// # Returns
    /// Dispatched callee [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates lookup, dispatch, or callee evaluation errors.
    #[allow(clippy::too_many_arguments)]
    fn exec_fast_call_generic(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        stack: &mut FastExecStack,
        bases: FrameBases,
        pic_idx: PicSlotIdx,
        sym_idx: u16,
        raw_args: &[(Option<String>, RVal)],
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) -> FlowResult {
        let fname = plan
            .symbols
            .get(usize::from(sym_idx))
            .map_or("", String::as_str);
        if let Some(RVal::Closure(callee_cl)) = self.lookup_callable_opt(cl.env_id, fname) {
            let gen_kind = plan
                .pics
                .borrow_mut()
                .get_mut(pic_idx.index())
                .map_or(PicGenericKind::NotGeneric, |p| {
                    p.classify_callee(&callee_cl)
                });
            let generic_target = match &gen_kind {
                PicGenericKind::S3UseMethod(g) => Some((g.as_ref(), false)),
                PicGenericKind::S4StandardGeneric(g) => Some((g.as_ref(), true)),
                PicGenericKind::Unknown | PicGenericKind::NotGeneric => None,
            };
            if let Some((gname, is_s4)) = generic_target {
                sync_unboxed_frame_slots(plan, stack, bases);
                let slot_len = plan.slot_names.len();
                let cur_slots = frame_slots(&stack.local_slots, bases.slot, slot_len);
                let recv_opt = raw_args.first().and_then(|(_, expr)| {
                    self.try_eval_generic_receiver_expr(expr, cur_slots, plan, cl.env_id)
                });
                if let Some(recv) = recv_opt
                    && let Some((sig_id, explicit_cls)) = ClassSignatureId::classify(&recv)
                {
                    let s3_ep = self.s3_dispatch_epoch;
                    let s4_ep = self.s4_dispatch_epoch;
                    let pic_hit = plan
                        .pics
                        .borrow_mut()
                        .get_mut(pic_idx.index())
                        .and_then(|p| p.probe(s3_ep, s4_ep, sig_id, explicit_cls));
                    if let Some(hit_cl) = pic_hit
                        && let Some(hit_plan) = self.resolve_or_recompile_fast_plan(&hit_cl)
                    {
                        return self.exec_fast_plan(
                            &hit_cl,
                            &hit_plan,
                            vec![recv],
                            caller_env,
                            None,
                        );
                    }
                    let explicit_owned = explicit_cls.map(Rc::<str>::from);
                    let resolved_method = if is_s4 {
                        self.resolve_single_arg_s4_method(gname, &recv)
                    } else {
                        let cls_name = explicit_cls
                            .or_else(|| crate::oop::implicit_unclassed_s3_class(&recv))
                            .unwrap_or_else(|| {
                                if recv
                                    .attrs()
                                    .and_then(|a| a.dim.as_deref())
                                    .is_some_and(|d| d.len() == 2)
                                {
                                    "matrix"
                                } else {
                                    "array"
                                }
                            });
                        self.resolve_single_class_use_method(gname, cls_name, cl.env_id)
                            .map(|(_, mfn, _)| mfn)
                    };
                    if let Some(RVal::Closure(mut mcl)) = resolved_method
                        && mcl.params.len() == 1
                        && let Some(mplan) = self.upgrade_closure_fast_plan_in_place(&mut mcl)
                    {
                        let _ = plan.pics.borrow_mut().get_mut(pic_idx.index()).map(|p| {
                            p.insert(S3PicEntry {
                                s3_epoch: s3_ep,
                                s4_epoch: s4_ep,
                                sig_id,
                                explicit_class: explicit_owned,
                                target_method: mcl.clone(),
                            });
                        });
                        return self.exec_fast_plan(&mcl, &mplan, vec![recv], caller_env, None);
                    }
                }
            }
        }
        self.exec_fast_dynamic_call(
            cl,
            plan,
            stack,
            bases,
            DynamicCallSpec {
                local_callee: None,
                sym_idx,
                raw_args,
            },
            caller_env,
            s3_ctx,
        )
    }
}

/// Borrowed call-site metadata passed to [`Vm::exec_fast_dynamic_call`].
#[derive(Clone, Copy)]
struct DynamicCallSpec<'a> {
    /// Optional local/formal slot index if the callee name also matches a local slot.
    local_callee: Option<LocalSlotIdx>,
    /// Interned callee symbol index in `plan.symbols`.
    sym_idx: u16,
    /// Raw unevaluated `(optional_tag, expr)` call arguments.
    raw_args: &'a [(Option<String>, RVal)],
}

/// Base offsets of the active closure frame inside [`FastExecStack`].
#[derive(Clone, Copy)]
struct FrameBases {
    /// Base offset in `local_slots`.
    slot: usize,
    /// Base offset in `f64_regs`.
    f64_r: usize,
    /// Base offset in `i32_regs`.
    i32_r: usize,
    /// Base offset in `small_vecs`.
    sv: usize,
}

/// Evaluates `plan.entry_f64_formals` once per activation frame, populating `f64_regs` + `bool_regs`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `slot_base` - Frame base in `local_slots`.
/// * `f64_base` - Frame base in `f64_regs`.
/// * `bool_base` - Frame base in `bool_regs`.
fn populate_entry_f64_formals(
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

/// Spills all active inline [`SmallF64Slot`] entries into `stack.local_slots` and sets `len = 0`.
///
/// # Arguments
/// * `plan` - Active [`CompiledClosurePlan`].
/// * `stack` - Mutable [`FastExecStack`].
/// * `slot_base` - Frame base in `local_slots`.
/// * `sv_base` - Frame base in `small_vecs`.
fn spill_small_vecs_to_local_slots(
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
fn sync_unboxed_frame_slots(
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
                    && ds.len() <= crate::fast_scalar::MAX_SMALL_F64_VEC_LEN
                {
                    let mut s = SmallF64Slot {
                        lanes: [0.0; crate::fast_scalar::MAX_SMALL_F64_VEC_LEN],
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

/// Returns `true` if `expr` contains `break`, `next`, or `return` inside its subtree.
///
/// # Arguments
/// * `expr` - Candidate loop body expression.
///
/// # Returns
/// `true` when unrolling must be skipped to preserve loop control-transfer targets.
fn expr_has_loop_transfer(expr: &RVal) -> bool {
    let RVal::Call(lc) = expr else {
        return false;
    };
    let head = sym_str(&lc.head);
    if matches!(head, "break" | "next" | "return") {
        return true;
    }
    lc.args.iter().any(|(_, a)| expr_has_loop_transfer(a))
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
fn as_unary_call<'a>(expr: &'a RVal, op: &str) -> Option<&'a RVal> {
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
fn as_binary_call<'a>(expr: &'a RVal, op: &str) -> Option<(&'a RVal, &'a RVal)> {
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

/// Matches `(a * a + b * b) + c * c` returning `Some((a, b, c))`.
///
/// # Arguments
/// * `expr` - Candidate sum-of-3-squares expression.
///
/// # Returns
/// `Some((a, b, c))` when matched.
fn extract_sum_sq3_exprs(expr: &RVal) -> Option<(&RVal, &RVal, &RVal)> {
    let (ab_sum, c_sq) = as_binary_call(expr, "+")?;
    let (a_sq, b_sq) = as_binary_call(ab_sum, "+")?;
    Some((
        extract_self_square(a_sq)?,
        extract_self_square(b_sq)?,
        extract_self_square(c_sq)?,
    ))
}

/// Matches `x * x` returning `Some(x)`.
///
/// # Arguments
/// * `expr` - Candidate square expression.
///
/// # Returns
/// `Some(x)` when `expr` is `x * x`.
fn extract_self_square(expr: &RVal) -> Option<&RVal> {
    let (l, r) = as_binary_call(expr, "*")?;
    (l == r).then_some(l)
}

/// Matches `(r * sqrt(r))` or `r * sqrt(r)` returning `Some(r)`.
///
/// # Arguments
/// * `expr` - Candidate denominator expression.
///
/// # Returns
/// `Some(r)` when matched.
fn extract_r_times_sqrt_r(expr: &RVal) -> Option<&RVal> {
    let (r_e, sq_call) = as_binary_call(expr, "*")?;
    let sq_arg = as_unary_call(sq_call, "sqrt")?;
    (r_e == sq_arg).then_some(r_e)
}

/// Evaluates a compile-time `i32` bound expression (`lit`, unrolled `iv` slot, or `iv +/- lit`).
///
/// # Arguments
/// * `expr` - Candidate integer bound expression.
/// * `slot_names` - Ordered local slot names.
/// * `const_bindings` - Active unrolled induction-variable constant bindings.
///
/// # Returns
/// `Some(i32)` when statically constant and finite (`!= i32::MIN`).
#[must_use]
pub fn eval_compile_time_i32_expr(
    expr: &RVal,
    slot_names: &[String],
    const_bindings: &std::collections::BTreeMap<LocalSlotIdx, i32>,
) -> Option<i32> {
    let expr = unwrap_parens(expr);
    if let Some(lit) = literal_finite_i32(expr) {
        return Some(lit);
    }
    if let RVal::Symbol(s) = expr {
        let pos = slot_names.iter().position(|n| n == s)?;
        let slot = u16::try_from(pos).ok().map(LocalSlotIdx::from_raw)?;
        return const_bindings.get(&slot).copied();
    }
    let (is_sub, a0, a1) = if let Some((l, r)) = as_binary_call(expr, "+") {
        (false, l, r)
    } else if let Some((l, r)) = as_binary_call(expr, "-") {
        (true, l, r)
    } else {
        return None;
    };
    let va = eval_compile_time_i32_expr(a0, slot_names, const_bindings)?;
    let vb = eval_compile_time_i32_expr(a1, slot_names, const_bindings)?;
    let out = if is_sub {
        va.checked_sub(vb)?
    } else {
        va.checked_add(vb)?
    };
    (out != i32::MIN).then_some(out)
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

/// Frame slice offsets passed into [`Vm::exec_unboxed_burst`].
#[derive(Clone, Copy)]
struct BurstFrameWindow {
    /// Base offset in `local_slots`.
    slot_base: usize,
    /// Slot count in `local_slots`.
    slot_len: usize,
    /// Base offset in `virt_regs`.
    reg_base: usize,
    /// Base offset in `f64_regs`.
    f64_base: usize,
    /// Register count in `f64_regs`.
    f64_len: usize,
    /// Base offset in `i32_regs`.
    i32_base: usize,
    /// Register count in `i32_regs`.
    i32_len: usize,
    /// Base offset in `bool_regs`.
    bool_base: usize,
    /// Register count in `bool_regs`.
    bool_len: usize,
    /// Base offset in `small_vecs`.
    sv_base: usize,
    /// Slot count in `small_vecs`.
    sv_len: usize,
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

/// Termination reason returned by [`run_unboxed_slice_loop`].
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
    ScaledProdSpilled {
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
    },
    /// `SmallF64AxpyLocal`'s entry formal guard evaluated to `false`.
    AxpyGuardFailed {
        /// Cold fallback target PC.
        deopt_pc: usize,
    },
    /// `SmallF64AxpyLocal` needs boxed output register materialization or spilled fallback.
    AxpyBoxedOrSpilled {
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
    },
}

/// Tight slice-pinned inner interpreter loop executing unboxed scalar and inline `SmallF64Slot`
/// bursts without `&mut Vm` aliasing.
///
/// # Arguments
/// * `ops` - Instruction stream.
/// * `slices` - Disjoint [`UnboxedFrameSlices`].
/// * `for_stack` - Active `for` iterator stack.
/// * `start_pc` - Initial instruction offset.
/// * `last_vis` - Mutable visibility flag.
///
/// # Returns
/// [`BurstStop`] describing how to resume in [`Vm::exec_unboxed_burst`].
#[allow(clippy::too_many_lines)]
fn run_unboxed_slice_loop(
    ops: &[FastRegOp],
    slices: UnboxedFrameSlices<'_>,
    for_stack: &mut [ForIterState],
    start_pc: usize,
    last_vis: &mut bool,
) -> BurstStop {
    let UnboxedFrameSlices {
        floats: f64_s,
        ints: i32_s,
        bools: bool_s,
        vecs: sv_s,
    } = slices;
    let mut pc = start_pc;
    while let Some(op) = ops.get(pc) {
        let next_pc = pc.saturating_add(1);
        match op {
            FastRegOp::LoadConstF64 { dst, bits } => {
                set_slice_at(f64_s, dst.index(), f64::from_bits(*bits));
                pc = next_pc;
            }
            FastRegOp::LoadConstI32 { dst, raw } => {
                set_slice_at(i32_s, dst.index(), *raw);
                pc = next_pc;
            }
            FastRegOp::MoveF64 { dst, src } => {
                let v = f64_s.get(src.index()).copied().unwrap_or(0.0);
                set_slice_at(f64_s, dst.index(), v);
                pc = next_pc;
            }
            FastRegOp::MoveI32 { dst, src } => {
                let v = i32_s.get(src.index()).copied().unwrap_or(0);
                set_slice_at(i32_s, dst.index(), v);
                pc = next_pc;
            }
            FastRegOp::F64UnaryNeg { dst, src } => {
                let v = f64_s.get(src.index()).copied().unwrap_or(0.0);
                set_slice_at(f64_s, dst.index(), eval_unboxed_f64_neg(v));
                pc = next_pc;
            }
            FastRegOp::F64Fma { dst, a, b, c } => {
                let va = f64_s.get(a.index()).copied().unwrap_or(0.0);
                let vb = f64_s.get(b.index()).copied().unwrap_or(0.0);
                let vc = f64_s.get(c.index()).copied().unwrap_or(0.0);
                set_slice_at(f64_s, dst.index(), eval_unboxed_f64_fma(va, vb, vc));
                pc = next_pc;
            }
            FastRegOp::F64SumSq3Eps {
                dst,
                a,
                b,
                c,
                eps_bits,
            } => {
                let va = f64_s.get(a.index()).copied().unwrap_or(0.0);
                let vb = f64_s.get(b.index()).copied().unwrap_or(0.0);
                let vc = f64_s.get(c.index()).copied().unwrap_or(0.0);
                let res = eval_unboxed_sum_sq3_eps(va, vb, vc, f64::from_bits(*eps_bits));
                set_slice_at(f64_s, dst.index(), res);
                pc = next_pc;
            }
            FastRegOp::F64InvR3 { dst, src } => {
                let vr = f64_s.get(src.index()).copied().unwrap_or(0.0);
                if vr > 0.0 {
                    set_slice_at(f64_s, dst.index(), 1.0 / (vr * vr.sqrt()));
                    pc = next_pc;
                } else {
                    return BurstStop::InvR3Slow {
                        dst: *dst,
                        vr,
                        resume_pc: next_pc,
                    };
                }
            }
            FastRegOp::ResetZeroSmallF64Vec { sv, len } => {
                let _ = sv_s.get_mut(sv.index()).map(|sv_slot| {
                    if *len == 3 {
                        let [d0, d1, d2, ..] = &mut sv_slot.lanes;
                        *d0 = 0.0;
                        *d1 = 0.0;
                        *d2 = 0.0;
                    } else {
                        for lane in sv_slot.lanes.iter_mut().take(usize::from(*len)) {
                            *lane = 0.0;
                        }
                    }
                    sv_slot.len = *len;
                });
                *last_vis = false;
                pc = next_pc;
            }
            FastRegOp::VecSubPairF64 {
                dst,
                base_slot,
                sv,
                idx_a,
                idx_b,
            } => {
                let ia = i32_s.get(idx_a.index()).copied().unwrap_or(i32::MIN);
                let ib = i32_s.get(idx_b.index()).copied().unwrap_or(i32::MIN);
                let pair = sv_s.get(sv.index()).and_then(|sv_slot| {
                    read_inline_small_vec_f64(sv_slot, ia)
                        .zip(read_inline_small_vec_f64(sv_slot, ib))
                });
                if let Some((va, vb)) = pair {
                    set_slice_at(f64_s, dst.index(), eval_unboxed_f64_sub(va, vb));
                    pc = next_pc;
                } else {
                    return BurstStop::VecSubPairSpilled {
                        dst: *dst,
                        base_slot: *base_slot,
                        ia,
                        ib,
                        resume_pc: next_pc,
                    };
                }
            }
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
            } => {
                let i_1 = i32_s.get(idx.index()).copied().unwrap_or(i32::MIN);
                let mi_1 = i32_s.get(m_idx.index()).copied().unwrap_or(i32::MIN);
                let va = f64_s.get(a.index()).copied().unwrap_or(0.0);
                let vb = f64_s.get(b.index()).copied().unwrap_or(0.0);
                let inline_done = sv_s
                    .get(m_sv.index())
                    .and_then(|ms| read_inline_small_vec_f64(ms, mi_1))
                    .and_then(|m_val| {
                        sv_s.get_mut(sv.index()).and_then(|sv_slot| {
                            let cur = read_inline_small_vec_f64(sv_slot, i_1)?;
                            let next = eval_unboxed_scaled_prod_acc(cur, m_val, va, vb, *negate);
                            write_inline_small_vec_f64(sv_slot, i_1, next).then_some(())
                        })
                    })
                    .is_some();
                *last_vis = false;
                if inline_done {
                    pc = next_pc;
                } else {
                    return BurstStop::ScaledProdSpilled {
                        slot: *slot,
                        i_1,
                        m_slot: *m_slot,
                        m_sv: *m_sv,
                        mi_1,
                        va,
                        vb,
                        negate: *negate,
                        resume_pc: next_pc,
                    };
                }
            }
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
            } => {
                if let Some((breg, deopt_pc)) = guard_bool
                    && !bool_s.get(breg.index()).copied().unwrap_or(false)
                {
                    return BurstStop::AxpyGuardFailed {
                        deopt_pc: usize::try_from(*deopt_pc).unwrap_or(0),
                    };
                }
                let av = f64_s.get(alpha.index()).copied().unwrap_or(0.0);
                let inline_ok =
                    exec_inline_small_axpy(sv_s, *dst_sv, *x_sv, av, *y_sv, *negate_term);
                *last_vis = false;
                if inline_ok && dst.is_none() {
                    pc = next_pc;
                } else {
                    return BurstStop::AxpyBoxedOrSpilled {
                        dst_slot: *dst_slot,
                        dst_sv: *dst_sv,
                        x_slot: *x_slot,
                        y_slot: *y_slot,
                        av,
                        negate_term: *negate_term,
                        dst: *dst,
                        inline_ok,
                        resume_pc: next_pc,
                    };
                }
            }
            FastRegOp::Jump { target_pc } => {
                pc = usize::try_from(*target_pc).unwrap_or(0);
            }
            FastRegOp::ForRangeStep {
                write_var: false,
                body_pc,
                ..
            } => {
                if let Some(ForIterState::Compact { seq, idx, .. }) = for_stack.last_mut()
                    && *idx < seq.len
                {
                    *idx = idx.saturating_add(1);
                    pc = usize::try_from(*body_pc).unwrap_or(0);
                } else {
                    return BurstStop::Done(pc);
                }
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
            | FastRegOp::CallNativeKernel { .. }
            | FastRegOp::MandelbrotRecurrenceLoop { .. }
            | FastRegOp::CountLeF64 { .. }
            | FastRegOp::SelfCall { .. }
            | FastRegOp::TailSelfCall { .. }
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
            | FastRegOp::VecSetF64ByI32InPlace { .. } => return BurstStop::Done(pc),
        }
    }
    BurstStop::Done(pc)
}

/// Matches `sum(v <= lim)` or `sum(!is.na(v) & !is.nan(v) & v <= lim)` returning `(v_expr, lim_expr, masked_non_nan)`.
///
/// # Arguments
/// * `arg` - Single argument expression passed to `sum(...)`.
///
/// # Returns
/// `Some((v_expr, lim_expr, masked_non_nan))` when matched.
#[allow(clippy::similar_names)]
fn match_count_le_sum_arg(arg: &RVal) -> Option<(&RVal, &RVal, bool)> {
    if let Some((v_e, lim_e)) = as_binary_call(arg, "<=") {
        return Some((v_e, lim_e, false));
    }
    let (lhs_and, rhs_le) = as_binary_call(arg, "&")?;
    let (not_na, not_nan) = as_binary_call(lhs_and, "&")?;
    let na_call = as_unary_call(not_na, "!")?;
    let nan_call = as_unary_call(not_nan, "!")?;
    let v0 = as_unary_call(na_call, "is.na")?;
    let v1 = as_unary_call(nan_call, "is.nan")?;
    let (v2, lim_e) = as_binary_call(rhs_le, "<=")?;
    if let (RVal::Symbol(s0), RVal::Symbol(s1), RVal::Symbol(s2)) = (v0, v1, v2)
        && s0 == s1
        && s1 == s2
    {
        return Some((v2, lim_e, true));
    }
    None
}

/// Matches a 4-statement coupled Mandelbrot loop body returning `(zr, zi, zr2, zi2, cr, ci, scale_bits)`.
///
/// # Arguments
/// * `vname` - Enclosing `for` induction variable symbol.
/// * `body_e` - Candidate `{ s1; s2; s3; s4 }` loop body.
///
/// # Returns
/// `Some((zr, zi, zr2, zi2, cr, ci, scale_bits))` when all 4 recurrence assignments match.
#[allow(clippy::similar_names)]
fn match_mandelbrot_body<'a>(
    vname: &str,
    body_e: &'a RVal,
) -> Option<(&'a str, &'a str, &'a str, &'a str, &'a str, &'a str, u64)> {
    let RVal::Call(blk) = unwrap_parens(body_e) else {
        return None;
    };
    if sym_str(&blk.head) != "{" {
        return None;
    }
    let [(_, s1), (_, s2), (_, s3), (_, s4)] = blk.args.as_slice() else {
        return None;
    };
    let (zr2_lhs, s1_rhs) = as_assign_pair(s1)?;
    let (zi2_lhs, s2_rhs) = as_assign_pair(s2)?;
    let (zi_lhs, s3_rhs) = as_assign_pair(s3)?;
    let (zr_lhs, s4_rhs) = as_assign_pair(s4)?;
    let RVal::Symbol(zr_s) = extract_self_square(s1_rhs)? else {
        return None;
    };
    let RVal::Symbol(zi_s) = extract_self_square(s2_rhs)? else {
        return None;
    };
    let (s3_mul, RVal::Symbol(ci_s)) = as_binary_call(s3_rhs, "+")? else {
        return None;
    };
    let (s3_sc_zr, RVal::Symbol(s3_zi)) = as_binary_call(s3_mul, "*")? else {
        return None;
    };
    let (sc_lit, RVal::Symbol(s3_zr)) = as_binary_call(s3_sc_zr, "*")? else {
        return None;
    };
    let sc_rd = literal_scalar_f64(sc_lit)?;
    let (s4_sub, RVal::Symbol(cr_s)) = as_binary_call(s4_rhs, "+")? else {
        return None;
    };
    let (RVal::Symbol(s4_zr2), RVal::Symbol(s4_zi2)) = as_binary_call(s4_sub, "-")? else {
        return None;
    };
    if zi_lhs != zi_s
        || zr_lhs != zr_s
        || s3_zr != zr_s
        || s3_zi != zi_s
        || s4_zr2 != zr2_lhs
        || s4_zi2 != zi2_lhs
    {
        return None;
    }
    let names = [
        vname,
        zr_s.as_str(),
        zi_s.as_str(),
        zr2_lhs,
        zi2_lhs,
        cr_s.as_str(),
        ci_s.as_str(),
    ];
    for (i, a) in names.iter().enumerate() {
        if names.iter().skip(i.saturating_add(1)).any(|b| a == b) {
            return None;
        }
    }
    Some((zr_s, zi_s, zr2_lhs, zi2_lhs, cr_s, ci_s, sc_rd.to_bits()))
}

/// Extracts `(lhs_symbol_name, rhs_expr)` from a `<-` / `=` / `:=` assignment expression.
///
/// # Arguments
/// * `stmt` - Candidate assignment statement.
///
/// # Returns
/// `Some((lhs_name, rhs_expr))` when `stmt` assigns directly to a symbol.
fn as_assign_pair(stmt: &RVal) -> Option<(&str, &RVal)> {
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

/// Ensures `EvalFlow` and `RAttrs` imports remain linked cleanly across module items.
const _: Option<(EvalFlow, RAttrs)> = None;
