// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Epoch-guarded register bytecode closure plans and indexed frame slots (`rook-eval::fast_plan`).
//!
//! Compiles eligible NSE-free R closures into flat [`crate::fast_plan::CompiledClosurePlan`]
//! instruction arrays operating over contiguous indexed local slots (`Vec<Option<RVal>>`) and
//! virtual registers (`Vec<RVal>`). Eliminates per-iteration [`std::collections::BTreeMap`] string
//! lookups, `PromiseEntry` allocations on pure actuals, intermediate vector allocations (via
//! `TakeLocal` and fused [`crate::fast_plan::ElementalKernelOp::Fma`]), and `for`-loop scalar counter boxing.

use crate::arith::{
    eval_binary_arith_owned, eval_fma_owned, eval_relational, eval_unary_op, eval_vec_logic,
};
use crate::coerce::{to_lgl_vec, to_list_elems};
use crate::subset::{
    apply_subassign_double, apply_subassign_single, eval_subset_double, eval_subset_single,
    match_name_index, vec_gather_contiguous_int_fast, vec_get_scalar_fast, vec_set_scalar_fast,
};
use crate::value::{
    AtomicStorage, ClosureVal, CompactSeqMode, EvalFlow, EvalOutput, FlowResult, FormalSpec,
    LangCall, RAttrs, RVal, rt_err,
};
use crate::vm::{CallFrame, HandlerEntry, S3ActiveContext, VarSlot, Vm};
use rook_core::{RDouble, RInteger, RLogical};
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
    /// Advances the top `for_stack` iterator, writing `slots[var_slot]` in place or jumping to `exit_pc`.
    ForRangeStep {
        /// Loop induction variable slot.
        var_slot: LocalSlotIdx,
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
        args: Vec<(Option<String>, RegIdx)>,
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
        raw_args: Vec<(Option<String>, RVal)>,
    },
    /// Exits the closure returning `regs[src]` with current `last_vis`.
    Return {
        /// Return value register.
        src: RegIdx,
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
            | Self::ShortCircuitJump {
                done_pc: target_pc, ..
            }
            | Self::ForRangeInit {
                exit_pc: target_pc, ..
            }
            | Self::ForRangeStep {
                exit_pc: target_pc, ..
            } => *target_pc = new_target,
            Self::LoadConst { .. }
            | Self::MoveReg { .. }
            | Self::LoadLocal { .. }
            | Self::TakeLocal { .. }
            | Self::LoadFree { .. }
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
            | Self::Return { .. } => {}
        }
    }
}

/// Pre-compiled flat register bytecode plan attached to an eligible [`ClosureVal`].
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledClosurePlan {
    /// `BaseGuardEpoch` captured when this plan was compiled.
    pub compiled_epoch: BaseGuardEpoch,
    /// Ordered local slot names (`0..param_count` are formals, `param_count..` are assigned locals).
    pub slot_names: Vec<String>,
    /// Number of formal parameters (`0..=slot_names.len()`).
    pub param_count: usize,
    /// Total virtual registers required during execution.
    pub reg_count: usize,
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
                | "get"
                | "rm"
                | "ls"
                | "environment"
                | "parent.frame"
                | "on.exit"
                | "UseMethod"
                | "NextMethod"
                | "<<-"
                | "~"
                | "::"
                | ":::"
                | "@"
                | "@<-"
                | "slot"
                | "slot<-"
                | "Recall"
                | "match.call"
                | "do.call"
                | "standardGeneric"
                | "switch"
                | "tryCatch"
                | "withCallingHandlers"
                | "withRestarts"
                | "suppressWarnings"
                | "suppressMessages"
                | "invokeRestart"
                | "globalCallingHandlers"
                | "trace"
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
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => "",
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
        | RVal::List(_)
        | RVal::Call(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => None,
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
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => true,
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

/// Compiles `(params, body)` into an `Rc<CompiledClosurePlan>` stamped with `compiled_epoch`
/// whenever [`classify_closure_purity`] returns [`ClosurePurityTier::EligibleFastPlan`].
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
    let mut slot_names = Vec::new();
    if !collect_eligible_slots(params, body, &mut slot_names) {
        return None;
    }
    let mut builder = PlanBuilder {
        param_count: params.len(),
        slot_names,
        next_reg: 1,
        consts: Vec::new(),
        symbols: Vec::new(),
        ops: Vec::new(),
        loop_stack: Vec::new(),
        active_for_depth: 0,
    };
    let ret_reg = builder.lower_expr(body, true);
    builder.ops.push(FastRegOp::Return { src: ret_reg });
    Some(Rc::new(CompiledClosurePlan {
        compiled_epoch,
        slot_names: builder.slot_names,
        param_count: builder.param_count,
        reg_count: usize::from(builder.next_reg),
        consts: builder.consts,
        symbols: builder.symbols,
        ops: builder.ops,
    }))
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
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => false,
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

/// Infallible bytecode builder lowering a pre-validated `(params, body)` pair into [`FastRegOp`]s.
struct PlanBuilder {
    /// Ordered local variable names (`0..param_count` are formals).
    slot_names: Vec<String>,
    /// Formal parameter count.
    param_count: usize,
    /// Next virtual register id (`0` reserved as unused sink register).
    next_reg: u16,
    /// Constant pool.
    consts: Vec<RVal>,
    /// Interned symbol/builtin name pool.
    symbols: Vec<String>,
    /// Emitted bytecode instructions.
    ops: Vec<FastRegOp>,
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
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    fn lower_expr(&mut self, expr: &RVal, need_val: bool) -> RegIdx {
        match expr {
            RVal::Symbol(s) => {
                let dst = self.alloc_reg();
                if let Some(slot) = self.find_slot(s) {
                    self.ops.push(FastRegOp::LoadLocal { dst, slot });
                } else {
                    let sym_idx = self.add_symbol(s);
                    self.ops.push(FastRegOp::LoadFree { dst, sym_idx });
                }
                dst
            }
            RVal::Call(lc) => self.lower_call(lc, need_val),
            RVal::Null
            | RVal::MissingArg
            | RVal::Atomic(_)
            | RVal::CompactSeq(..)
            | RVal::List(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::Env(_)
            | RVal::S4(_) => {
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
            let rhs = self.lower_expr(a1, true);
            let dst = self.alloc_reg();
            self.ops.push(FastRegOp::BinArith {
                dst,
                kind,
                lhs,
                rhs,
            });
            return dst;
        }
        self.lower_expr(expr, true)
    }

    /// Lowers a binary `+` (`ElementalKernelOp::Fma`) or arithmetic expression with optional `TakeLocal`.
    ///
    /// # Arguments
    /// * `rhs_expr` - Expression to lower.
    /// * `self_slot` - Optional `(lhs_name, LocalSlotIdx)` when lowering `lhs_name <- rhs_expr`.
    ///
    /// # Returns
    /// Computed [`RegIdx`].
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
                if let RVal::Call(mul_lc) = a0
                    && sym_str(&mul_lc.head) == "*"
                {
                    let ma = mul_lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                    let mb = mul_lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                    let take_c = self_slot.filter(|(nm, _)| {
                        !expr_mentions_symbol(ma, nm) && !expr_mentions_symbol(mb, nm)
                    });
                    let ra = self.lower_expr(ma, true);
                    let rb = self.lower_expr(mb, true);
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
                    let ra = self.lower_expr(ma, true);
                    let rb = self.lower_expr(mb, true);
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
            }

            if let Some(kind) = FastArithKind::from_op_str(head) {
                let take_l = self_slot.filter(|(nm, _)| !expr_mentions_symbol(a1, nm));
                let lhs = self.lower_operand_with_take(a0, take_l);
                let rhs = self.lower_expr(a1, true);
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
        self.lower_expr(rhs_expr, true)
    }

    /// Lowers a pre-validated [`LangCall`] into `self.ops`.
    ///
    /// # Arguments
    /// * `lc` - Pre-validated call node.
    /// * `need_val` - Whether the expression value is consumed.
    ///
    /// # Returns
    /// Resulting [`RegIdx`].
    #[allow(clippy::too_many_lines)]
    fn lower_call(&mut self, lc: &LangCall, need_val: bool) -> RegIdx {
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
                    last_reg = self.lower_expr(stmt, i == last_idx && need_val);
                }
                last_reg
            }
            "(" => {
                let inner = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let src = self.lower_expr(inner, true);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::MoveReg {
                    dst,
                    src,
                    visible: true,
                });
                dst
            }
            "if" => self.lower_if(&lc.args, need_val),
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
                    self.lower_expr(a0, true)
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
            "<-" | ":=" | "=" => {
                let lhs = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let rhs = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                if let RVal::Symbol(var_name) = lhs {
                    let slot = self
                        .find_slot(var_name)
                        .unwrap_or(LocalSlotIdx::from_raw(0));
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
                    let index = self.lower_expr(idx_e, true);
                    let value = self.lower_expr(rhs, true);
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
            "&&" | "||" => {
                let is_or = head == "||";
                let l_e = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let r_e = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let lhs = self.lower_expr(l_e, true);
                let dst = self.alloc_reg();
                let sc_idx = self.ops.len();
                self.ops.push(FastRegOp::ShortCircuitJump {
                    lhs,
                    is_or,
                    dst,
                    done_pc: 0,
                });
                let rhs = self.lower_expr(r_e, true);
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
                let src = self.lower_expr(a0, true);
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
                    let src = self.lower_expr(a0, true);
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
                let lhs = self.lower_expr(a0, true);
                let rhs = self.lower_expr(a1, true);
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
                let lhs = self.lower_expr(a0, true);
                let rhs = self.lower_expr(a1, true);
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
                let start = self.lower_expr(a0, true);
                let end = self.lower_expr(a1, true);
                let dst = self.alloc_reg();
                self.ops.push(FastRegOp::Colon { dst, start, end });
                dst
            }
            "[" | "[[" => {
                let a0 = lc.args.first().map_or(&RVal::Null, |(_, v)| v);
                let a1 = lc.args.get(1).map_or(&RVal::Null, |(_, v)| v);
                let base = self.lower_expr(a0, true);
                let index = self.lower_expr(a1, true);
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
                let base = self.lower_expr(base_e, true);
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
                if is_direct_fast_builtin(head) {
                    let mut compiled_args = Vec::with_capacity(lc.args.len());
                    for (tag, a_expr) in &lc.args {
                        let r = self.lower_expr(a_expr, true);
                        compiled_args.push((tag.clone(), r));
                    }
                    let sym_idx = self.add_symbol(head);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::CallBuiltin {
                        dst,
                        sym_idx,
                        args: compiled_args,
                    });
                    dst
                } else {
                    let local_callee = self.find_slot(head);
                    let sym_idx = self.add_symbol(head);
                    let dst = self.alloc_reg();
                    self.ops.push(FastRegOp::CallDynamic {
                        dst,
                        local_callee,
                        sym_idx,
                        raw_args: lc.args.clone(),
                    });
                    dst
                }
            }
        }
    }

    /// Lowers `if (cond) then_expr [else else_expr]`.
    ///
    /// # Arguments
    /// * `args` - `[cond, then_expr, optional_else_expr]`.
    /// * `need_val` - Whether the result register is read.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn lower_if(&mut self, args: &[(Option<String>, RVal)], need_val: bool) -> RegIdx {
        let c_e = args.first().map_or(&RVal::Null, |(_, v)| v);
        let t_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let cond = self.lower_expr(c_e, true);
        let j_false = self.ops.len();
        self.ops.push(FastRegOp::JumpIfFalse { cond, target_pc: 0 });
        let out_reg = self.alloc_reg();
        let t_reg = self.lower_expr(t_e, need_val);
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
            let e_reg = self.lower_expr(e_e, need_val);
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
        let cond = self.lower_expr(c_e, true);
        let j_exit = self.ops.len();
        self.ops.push(FastRegOp::JumpIfFalse { cond, target_pc: 0 });
        let _ = self.lower_expr(b_e, false);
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
        let _ = self.lower_expr(b_e, false);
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
    fn lower_for(&mut self, args: &[(Option<String>, RVal)], need_val: bool) -> RegIdx {
        let vname = args.first().map_or("", |(_, v)| sym_str(v));
        let var_slot = self.find_slot(vname).unwrap_or(LocalSlotIdx::from_raw(0));
        let seq_e = args.get(1).map_or(&RVal::Null, |(_, v)| v);
        let body_e = args.get(2).map_or(&RVal::Null, |(_, v)| v);

        let seq_src = self.lower_expr(seq_e, true);
        let init_idx = self.ops.len();
        self.ops.push(FastRegOp::ForRangeInit {
            seq_src,
            var_slot,
            exit_pc: 0,
        });

        let step_pc = self.current_pc();
        let step_idx = self.ops.len();
        let body_pc = step_pc.saturating_add(1);
        self.ops.push(FastRegOp::ForRangeStep {
            var_slot,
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

        let _ = self.lower_expr(body_e, false);
        self.ops.push(FastRegOp::Jump { target_pc: step_pc });

        self.active_for_depth = entry_depth;
        let exit_pc = self.current_pc();
        self.patch_jump(init_idx, exit_pc);
        self.patch_jump(step_idx, exit_pc);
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

    /// Emits invisible `NULL` after a loop (`LoadConst` when `need_val` is `true`, else sets `last_vis = false` via `LoadConst` into reg `0`).
    ///
    /// # Arguments
    /// * `need_val` - Whether caller reads the returned register.
    ///
    /// # Returns
    /// Output [`RegIdx`].
    fn emit_loop_null(&mut self, need_val: bool) -> RegIdx {
        let dst = if need_val {
            self.alloc_reg()
        } else {
            RegIdx::from_raw(0)
        };
        let const_idx = self.add_const(RVal::Null);
        self.ops.push(FastRegOp::LoadConst {
            dst,
            const_idx,
            visible: false,
        });
        dst
    }
}

/// Active `for`-loop iterator state on [`Vm::exec_fast_plan`]'s loop stack.
enum ForIterState {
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

/// Moves `regs[r]` out by ownership (`core::mem::replace` with `RVal::Null`) so `Rc::strong_count` stays minimal.
///
/// # Arguments
/// * `regs` - Virtual register file.
/// * `r` - Source [`RegIdx`].
///
/// # Returns
/// Moved [`RVal`].
#[inline]
fn take_reg(regs: &mut [RVal], r: RegIdx) -> RVal {
    regs.get_mut(r.index())
        .map_or(RVal::Null, |slot| core::mem::replace(slot, RVal::Null))
}

/// Writes `val` into `regs[r]`.
///
/// # Arguments
/// * `regs` - Virtual register file.
/// * `r` - Destination [`RegIdx`].
/// * `val` - Value to store.
#[inline]
fn set_reg(regs: &mut [RVal], r: RegIdx, val: RVal) {
    let _ = regs.get_mut(r.index()).map(|slot| *slot = val);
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
        | RVal::List(_)
        | RVal::Closure(_)
        | RVal::Builtin(_)
        | RVal::Env(_)
        | RVal::S4(_) => Some(expr.clone()),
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

    /// Returns `true` when `plan` is valid for execution under the current [`BaseGuardEpoch`] and handler state.
    ///
    /// # Arguments
    /// * `plan` - Candidate [`CompiledClosurePlan`].
    /// * `enclosing_env` - Closure lexical `env_id`.
    ///
    /// # Returns
    /// `true` when speculative `base` guards hold and no `Calling` handlers are active.
    #[must_use]
    pub fn can_enter_fast_plan(&self, plan: &CompiledClosurePlan, enclosing_env: u32) -> bool {
        self.base_guard_epoch == plan.compiled_epoch
            && enclosing_env == Self::GLOBAL_ENV
            && !self
                .handler_stack
                .iter()
                .any(|h| matches!(h, HandlerEntry::Calling { .. }))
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

    /// Executes a [`CompiledClosurePlan`] against a contiguous `Vec<Option<RVal>>` frame and register file.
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
    /// Propagates uncaught runtime errors and exiting `tryCatch` / `invokeRestart` transfers.
    #[allow(clippy::too_many_lines, clippy::similar_names)]
    pub fn exec_fast_plan(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        matched_args: Vec<RVal>,
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) -> FlowResult {
        let mut slots: Vec<Option<RVal>> = Vec::with_capacity(plan.slot_names.len());
        for arg in matched_args {
            slots.push(Some(arg));
        }
        slots.resize_with(plan.slot_names.len(), || None);

        let mut regs: Vec<RVal> = vec![RVal::Null; plan.reg_count];
        let mut for_stack: Vec<ForIterState> = Vec::new();
        let mut last_vis = true;
        let mut pc: usize = 0;

        while let Some(op) = plan.ops.get(pc) {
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
                    set_reg(&mut regs, *dst, v);
                    last_vis = *visible;
                }
                FastRegOp::MoveReg { dst, src, visible } => {
                    let v = take_reg(&mut regs, *src);
                    set_reg(&mut regs, *dst, v);
                    last_vis = *visible;
                }
                FastRegOp::LoadLocal { dst, slot } => {
                    let v = self.read_local_or_enclosing(&slots, *slot, plan, cl.env_id)?;
                    set_reg(&mut regs, *dst, v);
                    last_vis = true;
                }
                FastRegOp::TakeLocal { dst, slot } => {
                    let v = self.take_local_or_enclosing(&mut slots, *slot, plan, cl.env_id)?;
                    set_reg(&mut regs, *dst, v);
                    last_vis = true;
                }
                FastRegOp::LoadFree { dst, sym_idx } => {
                    let name = plan
                        .symbols
                        .get(usize::from(*sym_idx))
                        .map_or("", String::as_str);
                    let v = self.lookup_var(cl.env_id, name, false)?;
                    set_reg(&mut regs, *dst, v);
                    last_vis = true;
                }
                FastRegOp::StoreLocal { slot, src, dst } => {
                    let v = take_reg(&mut regs, *src);
                    if let Some(d) = dst {
                        set_reg(&mut regs, *d, v.clone());
                    }
                    let _ = slots.get_mut(slot.index()).map(|s| *s = Some(v));
                    last_vis = false;
                }
                FastRegOp::Unary { dst, kind, src } => {
                    let arg = take_reg(&mut regs, *src);
                    let op_s = kind.as_op_str();
                    if arg.is_object()
                        && let Some((mname, mfn, rem)) =
                            self.find_s3_op_or_group(op_s, Some("Ops"), &arg, cl.env_id)
                    {
                        let ctx = S3ActiveContext {
                            generic: op_s.to_owned(),
                            method_name: mname,
                            remaining_classes: rem,
                            forwarded_args: vec![(None, arg)],
                            search_env: cl.env_id,
                        };
                        let out = self.invoke_s3_method_with_ctx(mfn, ctx)?;
                        set_reg(&mut regs, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let res = eval_unary_op(op_s, &arg, &mut warns)?;
                        set_reg(&mut regs, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::BinArith {
                    dst,
                    kind,
                    lhs,
                    rhs,
                } => {
                    let lv = take_reg(&mut regs, *lhs);
                    let rv = take_reg(&mut regs, *rhs);
                    let op_s = kind.as_op_str();
                    if (lv.is_object() || rv.is_object())
                        && let Some(out) = self.try_s3_binary_ops(op_s, &lv, &rv, cl.env_id)?
                    {
                        set_reg(&mut regs, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_binary_arith_owned(op_s, lv, rv, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg(&mut regs, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::Elemental {
                    dst,
                    kernel: ElementalKernelOp::Fma,
                    a,
                    b,
                    c,
                } => {
                    let va = take_reg(&mut regs, *a);
                    let vb = take_reg(&mut regs, *b);
                    let vc = take_reg(&mut regs, *c);
                    if va.is_object() || vb.is_object() || vc.is_object() {
                        let prod = self
                            .call_builtin("*", vec![(None, va), (None, vb)], cl.env_id)?
                            .value;
                        let out =
                            self.call_builtin("+", vec![(None, prod), (None, vc)], cl.env_id)?;
                        set_reg(&mut regs, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_fma_owned(va, vb, vc, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg(&mut regs, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::Cmp {
                    dst,
                    kind,
                    lhs,
                    rhs,
                } => {
                    let lv = take_reg(&mut regs, *lhs);
                    let rv = take_reg(&mut regs, *rhs);
                    let op_s = kind.as_op_str();
                    if (lv.is_object() || rv.is_object())
                        && let Some(out) = self.try_s3_binary_ops(op_s, &lv, &rv, cl.env_id)?
                    {
                        set_reg(&mut regs, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_relational(op_s, &lv, &rv, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg(&mut regs, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::VecLogic {
                    dst,
                    is_or,
                    lhs,
                    rhs,
                } => {
                    let lv = take_reg(&mut regs, *lhs);
                    let rv = take_reg(&mut regs, *rhs);
                    let op_s = if *is_or { "|" } else { "&" };
                    if (lv.is_object() || rv.is_object())
                        && let Some(out) = self.try_s3_binary_ops(op_s, &lv, &rv, cl.env_id)?
                    {
                        set_reg(&mut regs, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = eval_vec_logic(op_s, &lv, &rv, &mut warns);
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg(&mut regs, *dst, res);
                        last_vis = true;
                    }
                }
                FastRegOp::Colon { dst, start, end } => {
                    let sa = take_reg(&mut regs, *start);
                    let sb = take_reg(&mut regs, *end);
                    let out = self.eval_colon_op(&[(None, sa), (None, sb)], cl.env_id)?;
                    set_reg(&mut regs, *dst, out.value);
                    last_vis = true;
                }
                FastRegOp::Subset1D {
                    dst,
                    is_double_bracket,
                    base,
                    index,
                } => {
                    let bval = take_reg(&mut regs, *base);
                    let ival = take_reg(&mut regs, *index);
                    let op_s = if *is_double_bracket { "[[" } else { "[" };
                    if !*is_double_bracket
                        && let Some(fast_v) = vec_get_scalar_fast(&bval, &ival)
                            .or_else(|| vec_gather_contiguous_int_fast(&bval, &ival))
                    {
                        set_reg(&mut regs, *dst, fast_v);
                        last_vis = true;
                    } else if bval.is_object() {
                        let out =
                            self.call_builtin(op_s, vec![(None, bval), (None, ival)], cl.env_id)?;
                        set_reg(&mut regs, *dst, out.value);
                        last_vis = out.visible;
                    } else {
                        let mut warns = Vec::new();
                        let raw_res = if *is_double_bracket {
                            eval_subset_double(&bval, &[ival], true, &mut warns)
                        } else {
                            eval_subset_single(&bval, &[ival], true, &mut warns)
                        };
                        let res = self.finish_op_with_warns(raw_res, warns, cl.env_id)?;
                        set_reg(&mut regs, *dst, res);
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
                    let ival = take_reg(&mut regs, *index);
                    let rval = take_reg(&mut regs, *value);
                    let mut target =
                        self.take_local_or_enclosing(&mut slots, *slot, plan, cl.env_id)?;
                    if let Some(d) = dst {
                        set_reg(&mut regs, *d, rval.clone());
                    }
                    let setter = if *is_double_bracket { "[[<-" } else { "[<-" };
                    if !*is_double_bracket
                        && vec_set_scalar_fast(&mut target, &ival, &rval, &mut self.cow_copies)
                    {
                        let _ = slots.get_mut(slot.index()).map(|s| *s = Some(target));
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
                        let _ = slots.get_mut(slot.index()).map(|s| *s = Some(updated));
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
                        let _ = slots.get_mut(slot.index()).map(|s| *s = Some(target));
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
                    let bval = take_reg(&mut regs, *base);
                    let fname = plan
                        .symbols
                        .get(usize::from(*field_sym_idx))
                        .map_or("", String::as_str);
                    let out = self.eval_fast_dollar(bval, fname, cl.env_id)?;
                    set_reg(&mut regs, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::Jump { target_pc } => {
                    pc = usize::try_from(*target_pc).unwrap_or(0);
                }
                FastRegOp::JumpIfFalse { cond, target_pc } => {
                    let cval = take_reg(&mut regs, *cond);
                    if !self.eval_scalar_cond(&cval)? {
                        pc = usize::try_from(*target_pc).unwrap_or(0);
                    }
                }
                FastRegOp::ShortCircuitJump {
                    lhs,
                    is_or,
                    dst,
                    done_pc,
                } => {
                    let lv = to_lgl_vec(regs.get(lhs.index()).unwrap_or(&RVal::Null))?;
                    if lv.len() != 1 {
                        return Err(
                            rt_err("'length(x) = 0 or > 1' in coercion to 'logical(1)'").into()
                        );
                    }
                    let a = lv.first().copied().unwrap_or(RLogical::Na);
                    if (!*is_or && a == RLogical::False) || (*is_or && a == RLogical::True) {
                        set_reg(&mut regs, *dst, RVal::scalar_lgl(a));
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
                    let lval = take_reg(&mut regs, *lhs);
                    let rval = take_reg(&mut regs, *rhs);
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
                    set_reg(&mut regs, *dst, RVal::scalar_lgl(res));
                    last_vis = true;
                }
                FastRegOp::ForRangeInit {
                    seq_src,
                    var_slot,
                    exit_pc,
                } => {
                    let seq_val = take_reg(&mut regs, *seq_src);
                    if seq_val.r_len_u64() == 0 {
                        let _ = slots
                            .get_mut(var_slot.index())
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
                    body_pc,
                    exit_pc,
                } => {
                    let stepped = match for_stack.last_mut() {
                        Some(ForIterState::Compact { seq, idx, mode }) if *idx < seq.len => {
                            let raw_v = seq.get_zero_based(*idx).unwrap_or(0);
                            *idx = idx.saturating_add(1);
                            let _ = slots.get_mut(var_slot.index()).map(|slot_ref| match mode {
                                CompactSeqMode::Integer => {
                                    if let Ok(v32) = i32::try_from(raw_v)
                                        && let Some(ri) = RInteger::from_finite_i32(v32)
                                    {
                                        write_slot_int_in_place(slot_ref, ri);
                                    } else {
                                        write_slot_dbl_in_place(
                                            slot_ref,
                                            RDouble::from_f64(rook_rt::seq::i64_to_f64_approx(
                                                raw_v,
                                            )),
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
                            true
                        }
                        Some(ForIterState::Materialized { elems, idx }) if *idx < elems.len() => {
                            let elem = elems
                                .get_mut(*idx)
                                .map_or(RVal::Null, |e| core::mem::replace(e, RVal::Null));
                            *idx = idx.saturating_add(1);
                            let _ = slots.get_mut(var_slot.index()).map(|s| *s = Some(elem));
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
                    for_stack.truncate(usize::from(*target_depth));
                }
                FastRegOp::CallBuiltin { dst, sym_idx, args } => {
                    let bname = plan
                        .symbols
                        .get(usize::from(*sym_idx))
                        .cloned()
                        .unwrap_or_default();
                    let mut eval_args = Vec::with_capacity(args.len());
                    for (tag, reg) in args {
                        eval_args.push((tag.clone(), take_reg(&mut regs, *reg)));
                    }
                    let out = self.call_builtin(&bname, eval_args, cl.env_id)?;
                    set_reg(&mut regs, *dst, out.value);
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
                        &mut slots,
                        DynamicCallSpec {
                            local_callee: *local_callee,
                            sym_idx: *sym_idx,
                            raw_args,
                        },
                        caller_env,
                        s3_ctx,
                    )?;
                    set_reg(&mut regs, *dst, out.value);
                    last_vis = out.visible;
                }
                FastRegOp::Return { src } => {
                    let val = take_reg(&mut regs, *src);
                    return Ok(EvalOutput {
                        value: val,
                        visible: last_vis,
                    });
                }
            }
        }
        Ok(EvalOutput::vis(RVal::Null))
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
    fn eval_fast_dollar(&mut self, base: RVal, field_name: &str, env_id: u32) -> FlowResult {
        if base.is_object()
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
            | RVal::Call(_)
            | RVal::Closure(_)
            | RVal::Builtin(_)
            | RVal::S4(_) => Err(rt_err("$ operator is invalid for atomic vectors").into()),
        }
    }

    /// Resolves and invokes a dynamic user/local callable from inside [`Self::exec_fast_plan`],
    /// dispatching fast-plan callees directly or materializing a temporary [`EnvSlot`](crate::vm::EnvSlot)
    /// + [`CallFrame`] on demand when calling dynamic/NSE closures.
    ///
    /// # Arguments
    /// * `cl` - Active caller [`ClosureVal`].
    /// * `plan` - Active caller [`CompiledClosurePlan`].
    /// * `slots` - Mutable caller local slots.
    /// * `call_spec` - [`DynamicCallSpec`] call metadata.
    /// * `caller_env` - Dynamic caller environment id of `cl`.
    /// * `s3_ctx` - Optional S3 context of `cl`.
    ///
    /// # Returns
    /// Callee [`EvalOutput`].
    ///
    /// # Errors
    /// Propagates lookup, argument-matching, or callee evaluation errors.
    fn exec_fast_dynamic_call(
        &mut self,
        cl: &Rc<ClosureVal>,
        plan: &CompiledClosurePlan,
        slots: &mut [Option<RVal>],
        call_spec: DynamicCallSpec<'_>,
        caller_env: u32,
        s3_ctx: Option<&S3ActiveContext>,
    ) -> FlowResult {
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
            .and_then(|s| slots.get(s.index()))
            .and_then(Option::as_ref)
            .filter(|v| matches!(v, RVal::Closure(_) | RVal::Builtin(_)))
            .cloned();
        let callee = match local_callable {
            Some(c) => c,
            None => self.lookup_var(cl.env_id, &fname, true)?,
        };

        // Direct slot-to-slot fast call when `callee` is ALSO an eligible fast-plan closure (or 1-arg S3 generic) and args are pure!
        if let RVal::Closure(ref target_cl) = callee
            && let Some(eval_args) = self.try_eval_pure_fast_args(raw_args, slots, plan, cl.env_id)
        {
            if let Some(ref sub_plan) = target_cl.fast_plan
                && self.can_enter_fast_plan(sub_plan, target_cl.env_id)
                && let Some(matched) = match_strict_args(&target_cl.params, eval_args.clone())
            {
                return self.exec_fast_plan(target_cl, sub_plan, matched, caller_env, None);
            }
            if let [(None, recv)] = eval_args.as_slice()
                && let Some(s3_res) = self.try_fast_s3_generic_call(target_cl, recv, caller_env)
            {
                return s3_res;
            }
        }

        // Materialize caller `slots` into a real `EnvSlot` + `CallFrame` so `parent.frame()`,
        // `sys.nframe()`, `substitute()`, `missing()`, and `UseMethod()` behave with 100% R fidelity!
        let frame_env = self.alloc_env(Some(cl.env_id));
        for (idx, val_opt) in slots.iter().enumerate() {
            if let (Some(name), Some(val)) = (plan.slot_names.get(idx), val_opt) {
                self.set_var(frame_env, name.clone(), val.clone());
            }
        }
        let caller_frame_num = self
            .call_stack
            .iter()
            .rposition(|f| f.env_id == caller_env)
            .map_or(0, |pos| pos.saturating_add(1));
        let synth_call = RVal::make_call(RVal::Symbol(fname), raw_args.to_vec());
        self.call_stack.push(CallFrame {
            env_id: frame_env,
            caller_frame_num,
            func: RVal::Closure(cl.clone()),
            call_expr: synth_call.clone(),
            on_exit: Vec::new(),
            s3_ctx: s3_ctx.cloned(),
        });
        let call_res = self.invoke_raw_call(&callee, raw_args, &synth_call, frame_env);
        let _ = self.call_stack.pop();

        // Synchronize any bindings mutated via `parent.frame()` / `<<-` back into `slots`!
        let env_idx = usize::try_from(frame_env).unwrap_or(usize::MAX);
        for (idx, name) in plan.slot_names.iter().enumerate() {
            let updated = self
                .envs
                .get(env_idx)
                .and_then(|e| e.bindings.get(name))
                .and_then(|vs| match vs {
                    VarSlot::Eager(v) => Some(v.clone()),
                    VarSlot::Promise { .. } | VarSlot::Missing | VarSlot::Dots(_) => None,
                });
            if let Some(v) = updated {
                let _ = slots.get_mut(idx).map(|s| *s = Some(v));
            }
        }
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

    /// Evaluates `raw_args` without allocating promises when every argument is a literal or local/eager symbol.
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
            let val = match expr {
                RVal::Null
                | RVal::Atomic(_)
                | RVal::CompactSeq(..)
                | RVal::List(_)
                | RVal::Closure(_)
                | RVal::Builtin(_)
                | RVal::Env(_)
                | RVal::S4(_) => expr.clone(),
                RVal::Symbol(s) => {
                    if let Some(v) = plan
                        .slot_names
                        .iter()
                        .position(|n| n == s)
                        .and_then(|i| slots.get(i))
                        .and_then(Option::as_ref)
                    {
                        v.clone()
                    } else if self.has_eager_var(enclosing_env, s) {
                        self.read_eager_var(enclosing_env, s)
                    } else {
                        return None;
                    }
                }
                RVal::MissingArg | RVal::Call(_) => return None,
            };
            out.push((tag.clone(), val));
        }
        Some(out)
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

/// Ensures `EvalFlow` and `RAttrs` imports remain linked cleanly across module items.
const _: Option<(EvalFlow, RAttrs)> = None;
