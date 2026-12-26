// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unboxed scalar (`f64` / `i32` / `bool`) register types, small-vector SROA slots, and `i32` self-recursion IR.

use super::indices::LocalSlotIdx;
use super::opcodes::FastCmpKind;
use crate::value::{AtomicStorage, RVal};
use rook_core::RDouble;
use rook_rt_core::kernels::NAN_PRODUCED_WARNING;
use std::collections::BTreeSet;

/// Maximum fixed element count eligible for `FixedF64Vec` small-vector SROA (`k <= 8`).
pub const MAX_SMALL_F64_VEC_LEN: usize = 8;

/// Validated 16-bit index into a closure activation's unboxed `f64` register slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct F64RegIdx(
    /// Raw zero-based 16-bit `f64` register index.
    u16,
);

impl F64RegIdx {
    /// Wraps a raw `u16` unboxed `f64` register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based `f64` register index.
    ///
    /// # Returns
    /// Typed [`F64RegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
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

/// Validated 16-bit index into a closure activation's unboxed `i32` register slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct I32RegIdx(
    /// Raw zero-based 16-bit `i32` register index.
    u16,
);

impl I32RegIdx {
    /// Wraps a raw `u16` unboxed `i32` register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based `i32` register index.
    ///
    /// # Returns
    /// Typed [`I32RegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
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

/// Validated 16-bit index into a closure activation's unboxed `bool` guard register slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct BoolRegIdx(
    /// Raw zero-based 16-bit `bool` register index.
    u16,
);

impl BoolRegIdx {
    /// Wraps a raw `u16` unboxed `bool` register index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based `bool` register index.
    ///
    /// # Returns
    /// Typed [`BoolRegIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` register index.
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

/// Validated 16-bit index into a closure activation's inline [`SmallF64Slot`] array.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(transparent)]
pub struct SmallVecSlotIdx(
    /// Raw zero-based 16-bit small-vector slot index.
    u16,
);

impl SmallVecSlotIdx {
    /// Wraps a raw `u16` small-vector slot index.
    ///
    /// # Arguments
    /// * `raw` - Zero-based small-vector slot index.
    ///
    /// # Returns
    /// Typed [`SmallVecSlotIdx`].
    #[must_use]
    pub const fn from_raw(raw: u16) -> Self {
        Self(raw)
    }

    /// Returns the raw `u16` slot index.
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

/// Stack-allocated inline small `f64` vector slot (`k <= 8`), avoiding heap allocations across
/// inner timesteps (`len == 0` indicates spilled to `local_slots`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SmallF64Slot {
    /// Inline `f64` element lanes (`0..len`).
    pub lanes: [f64; MAX_SMALL_F64_VEC_LEN],
    /// Active inline lane count (`1..=8`, or `0` if spilled to `local_slots`).
    pub len: u8,
}

impl SmallF64Slot {
    /// Materializes this inline small vector into a boxed `RVal::dbl_vec`.
    ///
    /// # Returns
    /// `Some(RVal)` when `self.len > 0`, or `None` when spilled (`self.len == 0`).
    #[must_use]
    pub fn to_rval(&self) -> Option<RVal> {
        if self.len == 0 {
            return None;
        }
        let n = usize::from(self.len);
        let vec_d: Vec<RDouble> = self
            .lanes
            .get(..n)
            .unwrap_or(&[])
            .iter()
            .map(|&v| RDouble::from_raw_bits(v.to_bits()))
            .collect();
        Some(RVal::dbl_vec(vec_d))
    }
}

/// Unary scalar math intrinsic opcode executed directly on unboxed `f64` registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastMath1Op {
    /// Square root (`sqrt`).
    Sqrt,
    /// Magnitude (`abs`).
    Abs,
    /// Sine (`sin`).
    Sin,
    /// Cosine (`cos`).
    Cos,
    /// Natural exponential (`exp`).
    Exp,
    /// Natural logarithm (`log`).
    Log,
    /// Floor (`floor`).
    Floor,
    /// Ceiling (`ceiling`).
    Ceiling,
    /// Truncation toward zero (`trunc`).
    Trunc,
}

impl FastMath1Op {
    /// Parses a `base` unary math builtin name into [`FastMath1Op`].
    ///
    /// # Arguments
    /// * `name` - Candidate builtin symbol text.
    ///
    /// # Returns
    /// `Some(FastMath1Op)` for supported 1-argument math intrinsics, else `None`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "sqrt" => Some(Self::Sqrt),
            "abs" => Some(Self::Abs),
            "sin" => Some(Self::Sin),
            "cos" => Some(Self::Cos),
            "exp" => Some(Self::Exp),
            "log" => Some(Self::Log),
            "floor" => Some(Self::Floor),
            "ceiling" => Some(Self::Ceiling),
            "trunc" => Some(Self::Trunc),
            _ => None,
        }
    }

    /// Returns the canonical R `base` builtin name for this intrinsic.
    ///
    /// # Returns
    /// Static builtin name slice.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Sqrt => "sqrt",
            Self::Abs => "abs",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Exp => "exp",
            Self::Log => "log",
            Self::Floor => "floor",
            Self::Ceiling => "ceiling",
            Self::Trunc => "trunc",
        }
    }

    /// Evaluates this math intrinsic on an unboxed `f64`, preserving `NA_real_` (`1954` payload)
    /// and pushing `NAN_PRODUCED_WARNING` when a finite domain error produces `NaN`.
    ///
    /// # Arguments
    /// * `val` - Input `f64` (whose raw bits may carry `RDouble::NA_BITS`).
    /// * `warns` - Mutable warning accumulator.
    ///
    /// # Returns
    /// Resulting `f64` (preserving `RDouble::NA_BITS` when `val` is `NA_real_`).
    #[must_use]
    pub fn eval_f64(self, val: f64, warns: &mut Vec<&'static str>) -> f64 {
        if val.is_nan() {
            let rd = RDouble::from_raw_bits(val.to_bits());
            return if rd.is_na_real() {
                f64::from_bits(RDouble::NA.to_bits())
            } else {
                f64::from_bits(RDouble::NAN.to_bits())
            };
        }
        let res = match self {
            Self::Sqrt => val.sqrt(),
            Self::Abs => val.abs(),
            Self::Sin => val.sin(),
            Self::Cos => val.cos(),
            Self::Exp => val.exp(),
            Self::Log => val.ln(),
            Self::Floor => val.floor(),
            Self::Ceiling => val.ceil(),
            Self::Trunc => val.trunc(),
        };
        if res.is_nan() {
            warns.push(NAN_PRODUCED_WARNING);
            return f64::from_bits(RDouble::NAN.to_bits());
        }
        res
    }
}

/// Unboxed register binding metadata synchronizing unboxed locals into materialized shadow `CallFrame`s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnboxedSlotSync {
    /// Local variable lives in an unboxed `f64` register.
    F64(
        /// Backing `f64` register index.
        F64RegIdx,
    ),
    /// Local variable lives in an unboxed `i32` register.
    I32(
        /// Backing `i32` register index.
        I32RegIdx,
    ),
    /// Local variable lives in an inline [`SmallF64Slot`].
    SmallVec(
        /// Backing small-vector slot index.
        SmallVecSlotIdx,
    ),
}

/// Static intraprocedural representation inferred for a closure's [`LocalSlotIdx`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotStaticRep {
    /// Dynamic [`RVal`] stored in `FastExecStack::local_slots`.
    Dynamic,
    /// Unattributed scalar `double` kept in a dedicated [`F64RegIdx`].
    UnboxedF64(
        /// Assigned `f64` register index.
        F64RegIdx,
    ),
    /// Unattributed scalar `integer` kept in a dedicated [`I32RegIdx`] (with `positive_1_based` guarantee).
    UnboxedI32 {
        /// Assigned `i32` register index.
        reg: I32RegIdx,
        /// `true` when statically proven `>= 1` (safe 1-based vector subscript).
        positive_1_based: bool,
    },
    /// Unattributed fixed-length `double` vector (`1 <= len <= 8`) kept in an inline [`SmallF64Slot`].
    FixedF64Vec {
        /// Exact invariant element count (`1..=8`).
        len: u16,
        /// Assigned inline [`SmallVecSlotIdx`].
        sv: SmallVecSlotIdx,
    },
}

impl SlotStaticRep {
    /// Returns the assigned [`SmallVecSlotIdx`] when `self` is [`Self::FixedF64Vec`], or `0` otherwise.
    ///
    /// # Returns
    /// Assigned [`SmallVecSlotIdx`].
    #[must_use]
    pub const fn small_vec_or_zero(self) -> SmallVecSlotIdx {
        match self {
            Self::FixedF64Vec { sv, .. } => sv,
            Self::Dynamic | Self::UnboxedF64(_) | Self::UnboxedI32 { .. } => {
                SmallVecSlotIdx::from_raw(0)
            }
        }
    }
}

/// Complete slot representation table produced by closure slot analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotStoragePlan {
    /// Representation per [`LocalSlotIdx`] (`0..slot_names.len()`).
    pub reps: Vec<SlotStaticRep>,
    /// Number of dedicated `f64` registers pre-allocated for `UnboxedF64` slots.
    pub reserved_f64_regs: u16,
    /// Number of dedicated `i32` registers pre-allocated for `UnboxedI32` slots.
    pub reserved_i32_regs: u16,
    /// Number of inline [`SmallF64Slot`] entries required per frame.
    pub small_vec_count: u16,
    /// Unmutated formal parameter indices (`0..param_count`).
    pub unmutated_formals: BTreeSet<LocalSlotIdx>,
    /// `(slot, UnboxedSlotSync)` pairs for shadow `CallFrame` materialization.
    pub sync_entries: Vec<(LocalSlotIdx, UnboxedSlotSync)>,
}

/// Checked 32-bit integer arithmetic operator inside [`I32SelfOp::BinArith`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I32ArithKind {
    /// Checked addition (`+`).
    Add,
    /// Checked subtraction (`-`).
    Sub,
    /// Checked multiplication (`*`).
    Mul,
}

/// Instruction set for a pure unboxed `i32` self-recursive closure (`fib(28L)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum I32SelfOp {
    /// Loads immediate finite `i32` into `dst`.
    Const {
        /// Destination register.
        dst: I32RegIdx,
        /// Finite integer value.
        val: i32,
    },
    /// Copies `src` into `dst`.
    Move {
        /// Destination register.
        dst: I32RegIdx,
        /// Source register.
        src: I32RegIdx,
    },
    /// Evaluates checked `i32` `+`, `-`, or `*` (deopting if overflow produces `NA_integer_`).
    BinArith {
        /// Destination register.
        dst: I32RegIdx,
        /// `+`, `-`, or `*`.
        kind: I32ArithKind,
        /// Left operand register.
        lhs: I32RegIdx,
        /// Right operand register.
        rhs: I32RegIdx,
    },
    /// Jumps to `target_pc` when `!(lhs <kind> rhs)` (aborting to boxed plan if either operand is `NA_integer_`).
    JumpIfNotCmp {
        /// Comparison operator.
        kind: FastCmpKind,
        /// Left register.
        lhs: I32RegIdx,
        /// Right register.
        rhs: I32RegIdx,
        /// Target PC when false.
        target_pc: u32,
    },
    /// Unconditional jump.
    Jump {
        /// Target PC.
        target_pc: u32,
    },
    /// Direct unboxed recursive call pushing a return record onto `frames`.
    SelfCall {
        /// Caller destination register.
        dst: I32RegIdx,
        /// Argument registers (`len == param_count`).
        args: Vec<I32RegIdx>,
    },
    /// Tail-recursive rebinding of `0..param_count` + jump to `pc = 0`.
    TailSelfCall {
        /// Argument registers (`len == param_count`).
        args: Vec<I32RegIdx>,
    },
    /// Returns `regs[src]` from the current activation.
    Return {
        /// Return register.
        src: I32RegIdx,
    },
}

impl I32SelfOp {
    /// Updates the branch destination offset when `self` is a jump instruction.
    ///
    /// # Arguments
    /// * `target` - Resolved destination PC.
    pub const fn patch_target(&mut self, target: u32) {
        match self {
            Self::JumpIfNotCmp { target_pc, .. } | Self::Jump { target_pc } => {
                *target_pc = target;
            }
            Self::Const { .. }
            | Self::Move { .. }
            | Self::BinArith { .. }
            | Self::SelfCall { .. }
            | Self::TailSelfCall { .. }
            | Self::Return { .. } => {}
        }
    }
}

/// Pre-compiled unboxed `i32` self-recursive bytecode program (`fib(28L)` runs with `0` heap allocs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnboxedI32SelfProgram {
    /// Formal parameter count (`1..=4`, mapped to registers `0..param_count`).
    pub param_count: u16,
    /// Total `i32` registers per activation frame.
    pub frame_regs: u16,
    /// Flat unboxed `i32` instruction stream.
    pub ops: Vec<I32SelfOp>,
}

/// Extracts an unattributed scalar `RDouble` from `expr` when `expr` is a literal double scalar.
///
/// # Arguments
/// * `expr` - Candidate literal [`RVal`].
///
/// # Returns
/// `Some(RDouble)` when `expr` is a length-1 unattributed `Double`.
#[must_use]
pub fn literal_scalar_f64(expr: &RVal) -> Option<RDouble> {
    let RVal::Atomic(vb) = expr else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Double(v) = &vb.storage else {
        return None;
    };
    let [only] = v.as_slice() else {
        return None;
    };
    Some(*only)
}

/// Extracts an unattributed finite scalar `i32` from `expr` when `expr` is a literal integer scalar.
///
/// # Arguments
/// * `expr` - Candidate literal [`RVal`].
///
/// # Returns
/// `Some(i32)` when `expr` is a length-1 unattributed finite `Integer`.
#[must_use]
pub fn literal_finite_i32(expr: &RVal) -> Option<i32> {
    let RVal::Atomic(vb) = expr else {
        return None;
    };
    if !vb.attrs.is_completely_empty() {
        return None;
    }
    let AtomicStorage::Integer(v) = &vb.storage else {
        return None;
    };
    let [only] = v.as_slice() else {
        return None;
    };
    only.to_finite_i32()
}
