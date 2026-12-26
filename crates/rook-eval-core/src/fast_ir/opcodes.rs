// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Register-bytecode instruction set (`FastRegOp`) and fused loop/call payloads for `FastPlan`.

use super::indices::{LocalSlotIdx, PicSlotIdx, RegIdx, UpvalueIdx};
use super::scalar_ir::{BoolRegIdx, F64RegIdx, FastMath1Op, I32RegIdx, SmallVecSlotIdx};
use crate::value::RVal;

/// Fused elemental vector kernel opcodes executed inside [`super::CompiledClosurePlan`].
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

/// Heap-allocated cold fallback metadata for [`FastRegOp::SelfCall`] and [`FastRegOp::TailSelfCall`].
#[derive(Debug, Clone, PartialEq)]
pub struct SelfCallPayload {
    /// Callee symbol index in `symbols`.
    pub sym_idx: u16,
    /// Evaluated positional argument registers matching `0..param_count`.
    pub arg_regs: Box<[RegIdx]>,
    /// Original `(optional_tag, raw_expr)` arguments used if the self-binding was shadowed.
    pub raw_args: Box<[(Option<String>, RVal)]>,
}

/// Boxed payload for [`FastRegOp::CallNativeKernel`] carrying register arguments and fallback AST actuals.
#[derive(Debug, Clone, PartialEq)]
pub struct NativeCallPayload {
    /// Registered native [`rook_rt_core::KernelId`].
    pub kernel_id: rook_rt_core::KernelId,
    /// Callee symbol index in `symbols`.
    pub sym_idx: u16,
    /// Evaluated positional argument registers (`0..arity`).
    pub arg_regs: Box<[RegIdx]>,
    /// Original `(optional_tag, raw_expr)` arguments used on deoptimization.
    pub raw_args: Box<[(Option<String>, RVal)]>,
}

/// Boxed payload for [`FastRegOp::MandelbrotRecurrenceLoop`] fusing coupled 2-D vector recurrences in place.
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

/// Flat register-based bytecode instruction inside a [`super::CompiledClosurePlan`].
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
    /// Loads a captured lexical upvalue via generational [`super::indices::UpvalueSlot`] `upval` into `dst`.
    LoadUpvalue {
        /// Destination virtual register.
        dst: RegIdx,
        /// Captured upvalue descriptor index.
        upval: UpvalueIdx,
    },
    /// Mutates a captured lexical upvalue (`var <<- rhs`) via generational [`super::indices::UpvalueSlot`] `upval`.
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
    /// Advances the top `for_stack` iterator, writing `slots[var_slot]` or jumping to `exit_pc`.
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
    /// Invokes a user or local callable (routing fast-plan callees directly or materializing caller frame).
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
    /// Invokes the enclosing closure directly on [`super::FastExecStack`] when its `.GlobalEnv` binding holds.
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
    /// Invokes a registered `@rook_fn_*` machine-code kernel when `BaseGuardEpoch` and shape guards hold.
    CallNativeKernel {
        /// Destination virtual register.
        dst: RegIdx,
        /// Boxed native kernel call descriptor and fallback AST actuals.
        payload: Box<NativeCallPayload>,
    },
    /// Executes a coupled Mandelbrot vector recurrence loop in place with zero heap allocations.
    MandelbrotRecurrenceLoop {
        /// Boxed recurrence slot indices and fallback target.
        payload: Box<MandelbrotLoopPayload>,
    },
    /// Allocation-free streaming predicate count reduction (`sum(v <= limit)` or masked non-NaN form).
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
    /// Evaluates a 1-argument math intrinsic (`sqrt`, `abs`, `sin`, `cos`, `exp`, `log`, `floor`, `ceiling`, `trunc`).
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
    /// Boxes an inline [`super::scalar_ir::SmallF64Slot`] (or spilled `local_slots[slot]`) into `dst`.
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
    /// Writes `c(e1, ..., ek)` (`k <= 8`) into `small_vecs[sv]` with zero heap allocations.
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
    /// Updates `sv[idx] <- sv[idx] +/- (m_sv[m_idx] * a) * b` in a single L1 superinstruction.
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
    /// Fuses `dst_sv <- x_sv +/- alpha * y_sv` directly in inline [`super::scalar_ir::SmallF64Slot`]s.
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
        /// Optional entry-cached formal guard `(cond_bool, deopt_pc)` jumping to fallback when `false`.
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
