// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Explicit-memory descriptor types, low-level operations, and arena SSA graph (`rook-rir::ir`).
//!
//! Mirrors LLVM Flang's `FIR` (`!fir.box`, `!fir.heap`) adapted to R 4.x runtime descriptors:
//! - [`RirType::Sexp`]: Universal tagged R value (`!rir.sexp`).
//! - [`RirType::VecBox`]: Explicit contiguous vector/array box descriptor (`!rir.vec_box<...>`),
//!   carrying element storage kind, column-major rank, `CowState` reference-count discipline,
//!   `no_na` fast-path guarantee, `is_object` S3/S4 dispatch flag, and optional `AttrPtr` presence.
//! - [`RirType::SeqBox`]: `O(1)` compact arithmetic sequence `(start, len, step)` (`!rir.seq_box`).
//! - [`RirType::EnvRef`], [`RirType::PromiseRef`], [`RirType::ClosureRef`]: Runtime heap handles.
//! - [`RirType::Index`], [`RirType::I1`], [`RirType::I32`], [`RirType::F64`]: Unboxed fast-path
//!   machine lanes lowered directly to `MLIR` `arith` / `math` / `vector` operations.

use core::fmt;
use rook_core::{
    BlockId, FuncId, InstId, RDouble, RInteger, Rank, RegionId, Span, SsaValId, SymbolId,
};
use rook_error::{RookError, RookResult};
use rook_hlrir::{HlArithOp, HlCallee, HlMathOp, HlReduceKind, HlScalar, HlSubsetKind, HlUnaryOp};
use rook_sema::{CowState, ScopePurity};

/// Canonical SSA value handle in `RIR` (`SsaValId`).
pub type ValId = SsaValId;

/// Stage label used in [`RookError::Ir`] diagnostics emitted by `rook-rir`.
pub const RIR_STAGE: &str = "RIR";

/// Constructs an `RIR`-tagged [`RookError::Ir`] diagnostic.
///
/// # Arguments
/// * `message` - Human-readable verification, parse, or bufferization failure description.
/// * `span` - Optional originating source [`Span`].
///
/// # Returns
/// Structured [`RookError::Ir`] with `stage = "RIR"`.
#[must_use]
pub fn rir_err(message: impl Into<String>, span: Option<Span>) -> RookError {
    RookError::Ir {
        stage: RIR_STAGE,
        message: message.into(),
        span,
    }
}

/// Homogeneous element storage domain inside a `!rir.vec_box<ElemTy, Rank>` descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RirElemTy {
    /// Three-valued `RLogical` elements (`logical`).
    Logical,
    /// Signed 32-bit `RInteger` elements (`i32`).
    Int,
    /// 64-bit IEEE-754 `RDouble` elements (`f64`).
    Double,
    /// Pair-of-`f64` `RComplex` elements (`complex`).
    Complex,
    /// Unsigned 8-bit `RRaw` byte elements (`raw`).
    Raw,
    /// Interned UTF-8 `InternedStr` character elements (`str`).
    Character,
    /// Generic boxed `Sexp` list elements (`sexp`).
    Sexp,
}

impl RirElemTy {
    /// Returns the canonical `.rir` assembly mnemonic for this element type.
    ///
    /// # Returns
    /// Static mnemonic string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Logical => "logical",
            Self::Int => "i32",
            Self::Double => "f64",
            Self::Complex => "complex",
            Self::Raw => "raw",
            Self::Character => "str",
            Self::Sexp => "sexp",
        }
    }

    /// Parses an [`RirElemTy`] from its `.rir` assembly mnemonic.
    ///
    /// # Arguments
    /// * `text` - Mnemonic token (`"logical"`, `"i32"`, `"f64"`, `"complex"`, `"raw"`, `"str"`, `"sexp"`).
    ///
    /// # Returns
    /// `Some(RirElemTy)` on match, otherwise `None`.
    #[must_use]
    pub fn from_mnemonic(text: &str) -> Option<Self> {
        match text {
            "logical" => Some(Self::Logical),
            "i32" => Some(Self::Int),
            "f64" => Some(Self::Double),
            "complex" => Some(Self::Complex),
            "raw" => Some(Self::Raw),
            "str" => Some(Self::Character),
            "sexp" => Some(Self::Sexp),
            _ => None,
        }
    }

    /// Returns the corresponding unboxed machine lane [`RirType`] (`I32` for `Int`, `F64` for `Double`).
    ///
    /// # Returns
    /// `Some(RirType::I32 | RirType::F64)` for fast-path SIMD numeric domains, else `None`.
    #[must_use]
    pub const fn unboxed_lane_type(self) -> Option<RirType> {
        match self {
            Self::Int => Some(RirType::I32),
            Self::Double => Some(RirType::F64),
            Self::Logical | Self::Complex | Self::Raw | Self::Character | Self::Sexp => None,
        }
    }
}

impl fmt::Display for RirElemTy {
    /// Formats the element storage mnemonic.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Column-major tensor rank descriptor carried inside [`RirBoxMeta`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RirRank {
    /// Statically known rank (`1` = vector, `2` = matrix, `k` = N-D column-major array).
    Known(
        /// Validated rank in `1..=MAX_ARRAY_RANK`.
        Rank,
    ),
    /// Dynamically ranked array whose extents are inspected via descriptor strides at runtime (`*`).
    Dynamic,
}

/// Explicit memory-descriptor metadata for `!rir.vec_box<ElemTy, Rank, ...>`.
///
/// Mirrors the runtime `VecHeader` layout: contiguous `data_ptr`, `length`, column-major
/// strides/extents (`rank`), `refcount_state` (`cow`), `no_na` flag, `is_object` flag,
/// and optional `AttrPtr` (`has_attrs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RirBoxMeta {
    /// Contiguous element storage type.
    pub elem_ty: RirElemTy,
    /// Static or dynamic column-major rank.
    pub rank: RirRank,
    /// Copy-On-Modify reference-count ownership state (`UniqueOwned`, `BorrowedReadOnly`, `MaybeShared`).
    pub cow: CowState,
    /// `true` when the box is statically proven free of `NA` / `NaN` values.
    pub no_na: bool,
    /// `true` when the box may carry an explicit `S3` or `S4` `class` attribute (`OBJECT` bit).
    pub is_object: bool,
    /// `true` when an optional `AttrPtr` (`names`, `dim`, `dimnames`, custom attributes) may be attached.
    pub has_attrs: bool,
}

impl RirBoxMeta {
    /// Constructs a canonical 1-D unclassed vector descriptor.
    ///
    /// # Arguments
    /// * `elem_ty` - Element storage domain.
    /// * `cow` - Reference-count ownership state.
    /// * `no_na` - Whether `no_na` is statically guaranteed.
    ///
    /// # Returns
    /// 1-D unclassed [`RirBoxMeta`].
    #[must_use]
    pub const fn vector_1d(elem_ty: RirElemTy, cow: CowState, no_na: bool) -> Self {
        Self {
            elem_ty,
            rank: RirRank::Known(Rank::VECTOR),
            cow,
            no_na,
            is_object: false,
            has_attrs: false,
        }
    }
}

/// First-class SSA value type in `RIR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RirType {
    /// Universal tagged R value (`!rir.sexp`).
    Sexp,
    /// Explicit contiguous vector/array descriptor (`!rir.vec_box<...>`).
    VecBox(
        /// Descriptor layout metadata.
        RirBoxMeta,
    ),
    /// Compact `O(1)` arithmetic sequence descriptor `(start, len, step)` (`!rir.seq_box`).
    SeqBox,
    /// Lexical environment frame reference (`!rir.env_ref`).
    EnvRef,
    /// Lazy evaluation promise reference (`!rir.promise_ref`).
    PromiseRef,
    /// First-class closure reference (`!rir.closure_ref`).
    ClosureRef,
    /// Unboxed 1-based iteration or linear subscript index (`!rir.index`).
    Index,
    /// Unboxed 1-bit boolean condition / speculative guard flag (`!rir.i1`).
    I1,
    /// Unboxed 32-bit signed integer fast-path lane (`!rir.i32`).
    I32,
    /// Unboxed 64-bit IEEE-754 double fast-path lane (`!rir.f64`).
    F64,
}

impl RirType {
    /// Extracts the inner [`RirBoxMeta`] if `self` is [`RirType::VecBox`].
    ///
    /// # Returns
    /// `Some(&RirBoxMeta)` for `VecBox`, otherwise `None`.
    #[must_use]
    pub const fn as_vec_box(&self) -> Option<&RirBoxMeta> {
        match self {
            Self::VecBox(meta) => Some(meta),
            Self::Sexp
            | Self::SeqBox
            | Self::EnvRef
            | Self::PromiseRef
            | Self::ClosureRef
            | Self::Index
            | Self::I1
            | Self::I32
            | Self::F64 => None,
        }
    }

    /// Extracts a mutable reference to [`RirBoxMeta`] if `self` is [`RirType::VecBox`].
    ///
    /// # Returns
    /// `Some(&mut RirBoxMeta)` for `VecBox`, otherwise `None`.
    #[must_use]
    pub const fn as_vec_box_mut(&mut self) -> Option<&mut RirBoxMeta> {
        match self {
            Self::VecBox(meta) => Some(meta),
            Self::Sexp
            | Self::SeqBox
            | Self::EnvRef
            | Self::PromiseRef
            | Self::ClosureRef
            | Self::Index
            | Self::I1
            | Self::I32
            | Self::F64 => None,
        }
    }

    /// Returns `true` iff values of this type participate in heap COW reference counting.
    ///
    /// # Returns
    /// `true` for `Sexp`, `VecBox`, `SeqBox`, `EnvRef`, `PromiseRef`, and `ClosureRef`.
    #[must_use]
    pub const fn is_refcounted(&self) -> bool {
        matches!(
            self,
            Self::Sexp
                | Self::VecBox(_)
                | Self::SeqBox
                | Self::EnvRef
                | Self::PromiseRef
                | Self::ClosureRef
        )
    }
}

/// Low-level instruction operation in `RIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RirOp {
    /// Boxed R scalar constant (`rir.const_scalar <scalar>`).
    ConstScalar(
        /// Scalar literal value.
        HlScalar,
    ),
    /// Unboxed 1-based index constant (`rir.const_index <u64>`).
    ConstIndex(
        /// Index literal (`>= 0`).
        u64,
    ),
    /// Unboxed boolean `i1` constant (`rir.const_i1 <bool>`).
    ConstI1(
        /// Boolean literal.
        bool,
    ),
    /// Unboxed 32-bit integer lane constant (`rir.const_i32 <RInteger>`).
    ConstI32(
        /// Checked integer constant.
        RInteger,
    ),
    /// Unboxed 64-bit float lane constant (`rir.const_f64 <RDouble>`).
    ConstF64(
        /// IEEE-754 double constant.
        RDouble,
    ),
    /// Materialized constant vector descriptor (`rir.const_vec <elem_ty> [...]`).
    ConstVec {
        /// Homogeneous element storage type.
        elem_ty: RirElemTy,
        /// Constant scalar elements.
        elements: Vec<HlScalar>,
    },
    /// Allocates an `O(1)` compact arithmetic sequence descriptor (`rir.seq_box.create %start, %end, %step`).
    SeqBoxCreate {
        /// Inclusive start bound SSA value.
        start: ValId,
        /// Inclusive end bound SSA value.
        end: ValId,
        /// Step increment SSA value.
        step: ValId,
    },
    /// Allocates a fresh `UniqueOwned` `!rir.vec_box` buffer (`rir.alloc_vec <elem_ty> len=%len no_na=<bool>`).
    AllocVec {
        /// Element storage domain.
        elem_ty: RirElemTy,
        /// Element count (`!rir.index` or scalar integer).
        len: ValId,
        /// Initial `no_na` flag written into `VecHeader`.
        no_na: bool,
    },
    /// Queries the 64-bit element length of a vector/sequence/sexp (`rir.vec_len %input`).
    VecLen {
        /// Input container [`ValId`].
        input: ValId,
    },
    /// Updates the `no_na` header bit on a uniquely owned `!rir.vec_box` (`rir.set_no_na %target, <bool>`).
    SetNoNa {
        /// Target `!rir.vec_box` [`ValId`].
        target: ValId,
        /// New `no_na` guarantee value.
        no_na: bool,
    },
    /// Widens a typed descriptor or unboxed lane into universal `!rir.sexp` (`rir.box_sexp %input`).
    BoxSexp {
        /// Input SSA [`ValId`].
        input: ValId,
    },
    /// Narrows or coerces a universal `!rir.sexp` into a typed `!rir.vec_box` (`rir.unbox_vec <elem_ty> %input`).
    UnboxVec {
        /// Target [`RirElemTy`].
        elem_ty: RirElemTy,
        /// Input `!rir.sexp` [`ValId`].
        input: ValId,
    },
    /// Increments the saturating COW reference count of `value` (`rir.retain %value`).
    Retain {
        /// Reference-counted [`ValId`] to retain.
        value: ValId,
    },
    /// Decrements the saturating COW reference count of `value` (`rir.release %value`).
    Release {
        /// Reference-counted [`ValId`] to release.
        value: ValId,
    },
    /// Guarantees `UniqueOwned` (`refcount == 1`) buffer ownership, duplicating iff shared (`rir.ensure_unique %input`).
    EnsureUnique {
        /// Input `!rir.vec_box` [`ValId`].
        input: ValId,
    },
    /// Combined speculative loop-header fast-path guard (`rir.fast_guard (%inputs...) unshadowed=<bool>`).
    ///
    /// Evaluates `!is_object && same_or_scalar_len && no_na && base_primitive_unshadowed` in `O(1)`.
    FastGuard {
        /// Vector/scalar box inputs checked by the guard.
        inputs: Vec<ValId>,
        /// Static or epoch-verified unshadowed `base` primitive status.
        unshadowed: bool,
    },
    /// Computes the recycled output length across fast-path vector/scalar inputs (`rir.broadcast_len (%inputs...)`).
    BroadcastLen {
        /// Input `!rir.vec_box` [`ValId`]s.
        inputs: Vec<ValId>,
    },
    /// Loads an unboxed `f64`/`i32` lane at 1-based `index` (broadcasting length-1 scalars) (`rir.vec_load_unboxed %base[%index]`).
    VecLoadUnboxed {
        /// Contiguous `!rir.vec_box` [`ValId`].
        base: ValId,
        /// 1-based `!rir.index` [`ValId`].
        index: ValId,
    },
    /// Stores an unboxed `f64`/`i32` lane at 1-based `index` of a `UniqueOwned` buffer (`rir.vec_store_unboxed %base[%index] <- %value`).
    VecStoreUnboxed {
        /// Destination `UniqueOwned` `!rir.vec_box` [`ValId`].
        base: ValId,
        /// 1-based `!rir.index` [`ValId`].
        index: ValId,
        /// Unboxed lane [`ValId`] (`!rir.f64` or `!rir.i32`).
        value: ValId,
    },
    /// Branchless/SIMD-ready unboxed arithmetic operation (`rir.unboxed_arith <op> %lhs, %rhs checked_i32=<bool>`).
    UnboxedArith {
        /// Arithmetic/comparison opcode.
        op: HlArithOp,
        /// Left unboxed lane [`ValId`].
        lhs: ValId,
        /// Right unboxed lane [`ValId`].
        rhs: ValId,
        /// Whether signed `i32` overflow checking (`-> NA_integer_`) is required.
        checked_i32: bool,
    },
    /// Unboxed unary operation (`rir.unboxed_unary <op> %input`).
    UnboxedUnary {
        /// Unary opcode.
        op: HlUnaryOp,
        /// Input unboxed lane [`ValId`].
        input: ValId,
    },
    /// Unboxed `f64` math intrinsic (`rir.unboxed_math <op> %input`).
    UnboxedMath {
        /// Math opcode.
        op: HlMathOp,
        /// Input unboxed `!rir.f64` [`ValId`].
        input: ValId,
    },
    /// Full R slow-path elemental fallback (`rir.slow_elemental "<kernel>" (%inputs...)`).
    ///
    /// Preserves `NA_real_` payload `1954`, `NA_integer_` `INT_MIN` overflow + warnings,
    /// fractional recycling warnings, attribute propagation, and S3/S4 `Ops`/`Math` dispatch.
    SlowElemental {
        /// Interned kernel/descriptor name.
        kernel: SymbolId,
        /// Boxed vector/sexp operands.
        inputs: Vec<ValId>,
    },
    /// Full R slow-path reduction fallback (`rir.slow_reduce <kind> %input na_rm=<bool>`).
    SlowReduce {
        /// Reduction kind (`sum`, `prod`, `min`, `max`, `any`, `all`).
        kind: HlReduceKind,
        /// Input vector/sexp [`ValId`].
        input: ValId,
        /// Whether `NA`/`NaN` values are removed (`na.rm`).
        na_rm: bool,
    },
    /// Matrix multiplication descriptor/BLAS operation (`rir.matmul %lhs, %rhs`).
    MatMul {
        /// Left matrix/vector [`ValId`].
        lhs: ValId,
        /// Right matrix/vector [`ValId`].
        rhs: ValId,
    },
    /// Matrix transpose operation (`rir.transpose %input`).
    Transpose {
        /// Input matrix [`ValId`].
        input: ValId,
    },
    /// Subsetting extraction (`rir.subset <kind> %base[%indices...]`).
    Subset {
        /// Single (`[`) or double (`[[`) bracket mode.
        kind: HlSubsetKind,
        /// Source container [`ValId`].
        base: ValId,
        /// Subscript [`ValId`]s.
        indices: Vec<ValId>,
    },
    /// Destructive/COW-prepared subassignment (`rir.subassign <kind> %base[%indices...] <- %value`).
    Subassign {
        /// Single (`[<-`) or double (`[[<-`) bracket mode.
        kind: HlSubsetKind,
        /// Unique/COW-checked target container [`ValId`].
        base: ValId,
        /// Subscript [`ValId`]s.
        indices: Vec<ValId>,
        /// Replacement value [`ValId`].
        value: ValId,
    },
    /// Allocates a dynamic lexical environment frame (`rir.env.alloc`).
    EnvAlloc,
    /// Reads `sym` from `env` (`rir.env.load %env, "<sym>"`).
    EnvLoad {
        /// `!rir.env_ref` [`ValId`].
        env: ValId,
        /// Symbol [`SymbolId`].
        sym: SymbolId,
    },
    /// Stores `value` into `sym` in `env` (`rir.env.store %env, "<sym>", %value super=<bool>`).
    EnvStore {
        /// `!rir.env_ref` [`ValId`].
        env: ValId,
        /// Target [`SymbolId`].
        sym: SymbolId,
        /// Stored [`ValId`].
        value: ValId,
        /// `true` for `<<-` super-assignment.
        is_super: bool,
    },
    /// Allocates a lazy evaluation promise (`rir.promise.create [sym="<hint>"] { ... }`).
    PromiseCreate {
        /// Optional quoted expression symbol hint for NSE `substitute()`.
        expr_hint: Option<SymbolId>,
        /// Thunk [`RegionId`].
        body: RegionId,
    },
    /// Forces and memoizes a `!rir.promise_ref` (`rir.promise.force %promise`).
    PromiseForce {
        /// `!rir.promise_ref` [`ValId`].
        promise: ValId,
    },
    /// Allocates a lexical closure capturing `captures` (`rir.closure.create #fnN (%captures...)`).
    ClosureCreate {
        /// Target [`FuncId`].
        func: FuncId,
        /// Captured upvalue [`ValId`]s.
        captures: Vec<ValId>,
    },
    /// Direct, builtin, or indirect call (`rir.call <callee> (%args...)`).
    Call {
        /// Call target descriptor.
        callee: HlCallee,
        /// Evaluated argument [`ValId`]s.
        args: Vec<ValId>,
    },
    /// S3 generic dispatch call (`rir.dispatch_s3 "<generic>" (%args...)`).
    DispatchS3 {
        /// Generic name [`SymbolId`].
        generic: SymbolId,
        /// Argument [`ValId`]s.
        args: Vec<ValId>,
    },
    /// Structured conditional region (`rir.scf.if %cond then { ... } else { ... }`).
    ScfIf {
        /// Condition [`ValId`] (`!rir.i1` or scalar R condition).
        cond: ValId,
        /// `then` [`RegionId`].
        then_region: RegionId,
        /// `else` [`RegionId`].
        else_region: RegionId,
    },
    /// Structured counted loop (`rir.scf.for %lower to %upper iter_args(%init...) { ... }`).
    ScfFor {
        /// Inclusive lower bound [`ValId`].
        lower: ValId,
        /// Inclusive upper bound [`ValId`].
        upper: ValId,
        /// Initial loop-carried [`ValId`]s.
        iter_args: Vec<ValId>,
        /// Loop body [`RegionId`].
        body: RegionId,
    },
    /// Structured `while` loop (`rir.scf.while iter_args(%init...) cond { ... } do { ... }`).
    ScfWhile {
        /// Initial loop-carried [`ValId`]s.
        init_args: Vec<ValId>,
        /// Condition [`RegionId`].
        cond_region: RegionId,
        /// Body [`RegionId`].
        body_region: RegionId,
    },
    /// Function return terminator (`rir.return %value`).
    Return {
        /// Returned [`ValId`].
        value: ValId,
    },
    /// Structured region yield terminator (`rir.yield (%values...)`).
    Yield {
        /// Yielded [`ValId`]s.
        values: Vec<ValId>,
    },
    /// `rir.scf.while` condition header terminator (`rir.condition %cond (%args...)`).
    Condition {
        /// Continuation condition [`ValId`].
        cond: ValId,
        /// Forwarded [`ValId`]s.
        args: Vec<ValId>,
    },
    /// Unconditional intra-region CFG branch (`rir.br ^bbN(%args...)`).
    Br {
        /// Target [`BlockId`].
        target: BlockId,
        /// Forwarded [`ValId`]s.
        args: Vec<ValId>,
    },
    /// Conditional intra-region CFG branch (`rir.cond_br %cond, ^bbT(%t...), ^bbF(%f...)`).
    CondBr {
        /// Branch condition [`ValId`].
        cond: ValId,
        /// True-branch [`BlockId`].
        then_bb: BlockId,
        /// True-branch [`ValId`] arguments.
        then_args: Vec<ValId>,
        /// False-branch [`BlockId`].
        else_bb: BlockId,
        /// False-branch [`ValId`] arguments.
        else_args: Vec<ValId>,
    },
}

impl RirOp {
    /// Returns `true` iff this operation is a basic-block terminator.
    ///
    /// # Returns
    /// `true` for `Return`, `Yield`, `Condition`, `Br`, and `CondBr`.
    #[must_use]
    pub const fn is_terminator(&self) -> bool {
        matches!(
            self,
            Self::Return { .. }
                | Self::Yield { .. }
                | Self::Condition { .. }
                | Self::Br { .. }
                | Self::CondBr { .. }
        )
    }

    /// Returns `true` iff this non-terminator operation produces zero SSA results.
    ///
    /// # Returns
    /// `true` for `SetNoNa`, `Retain`, `Release`, `VecStoreUnboxed`, and `EnvStore`.
    #[must_use]
    pub const fn is_zero_result_side_effect(&self) -> bool {
        matches!(
            self,
            Self::SetNoNa { .. }
                | Self::Retain { .. }
                | Self::Release { .. }
                | Self::VecStoreUnboxed { .. }
                | Self::EnvStore { .. }
        )
    }

    /// Collects all direct SSA [`ValId`] operands read by this instruction (excluding nested regions).
    ///
    /// # Returns
    /// Ordered `Vec<ValId>` of direct operands.
    #[must_use]
    pub fn direct_operands(&self) -> Vec<ValId> {
        match self {
            Self::ConstScalar(_)
            | Self::ConstIndex(_)
            | Self::ConstI1(_)
            | Self::ConstI32(_)
            | Self::ConstF64(_)
            | Self::ConstVec { .. }
            | Self::PromiseCreate { .. }
            | Self::EnvAlloc => Vec::new(),
            Self::SeqBoxCreate { start, end, step } => vec![*start, *end, *step],
            Self::AllocVec { len: input, .. }
            | Self::VecLen { input }
            | Self::SetNoNa { target: input, .. }
            | Self::BoxSexp { input }
            | Self::UnboxVec { input, .. }
            | Self::Retain { value: input }
            | Self::Release { value: input }
            | Self::EnsureUnique { input }
            | Self::UnboxedUnary { input, .. }
            | Self::UnboxedMath { input, .. }
            | Self::SlowReduce { input, .. }
            | Self::Transpose { input }
            | Self::EnvLoad { env: input, .. }
            | Self::PromiseForce { promise: input }
            | Self::ScfIf { cond: input, .. }
            | Self::Return { value: input } => vec![*input],
            Self::FastGuard { inputs, .. }
            | Self::BroadcastLen { inputs }
            | Self::SlowElemental { inputs, .. }
            | Self::ClosureCreate {
                captures: inputs, ..
            }
            | Self::DispatchS3 { args: inputs, .. }
            | Self::ScfWhile {
                init_args: inputs, ..
            }
            | Self::Yield { values: inputs }
            | Self::Br { args: inputs, .. } => inputs.clone(),
            Self::VecLoadUnboxed {
                base: lhs,
                index: rhs,
            }
            | Self::UnboxedArith { lhs, rhs, .. }
            | Self::MatMul { lhs, rhs }
            | Self::EnvStore {
                env: lhs,
                value: rhs,
                ..
            } => vec![*lhs, *rhs],
            Self::VecStoreUnboxed { base, index, value } => vec![*base, *index, *value],
            Self::Subset { base, indices, .. } => Self::head_and_slice(*base, indices),
            Self::Subassign {
                base,
                indices,
                value,
                ..
            } => {
                let mut v = Self::head_and_slice(*base, indices);
                v.push(*value);
                v
            }
            Self::Call { callee, args } => match callee {
                HlCallee::Direct(_) | HlCallee::Builtin(_) => args.clone(),
                HlCallee::Indirect(fv) => Self::head_and_slice(*fv, args),
            },
            Self::ScfFor {
                lower,
                upper,
                iter_args,
                ..
            } => {
                let mut v = Vec::with_capacity(iter_args.len().saturating_add(2));
                v.push(*lower);
                v.push(*upper);
                v.extend_from_slice(iter_args);
                v
            }
            Self::Condition { cond, args } => Self::head_and_slice(*cond, args),
            Self::CondBr {
                cond,
                then_args,
                else_args,
                ..
            } => {
                let mut v = Self::head_and_slice(*cond, then_args);
                v.extend_from_slice(else_args);
                v
            }
        }
    }

    /// Returns all nested [`RegionId`]s directly owned by this instruction.
    ///
    /// # Returns
    /// Vector of child [`RegionId`]s (`0`, `1`, or `2`).
    #[must_use]
    pub fn child_regions(&self) -> Vec<RegionId> {
        match self {
            Self::PromiseCreate { body, .. } | Self::ScfFor { body, .. } => vec![*body],
            Self::ScfIf {
                then_region,
                else_region,
                ..
            }
            | Self::ScfWhile {
                cond_region: then_region,
                body_region: else_region,
                ..
            } => vec![*then_region, *else_region],
            Self::ConstScalar(_)
            | Self::ConstIndex(_)
            | Self::ConstI1(_)
            | Self::ConstI32(_)
            | Self::ConstF64(_)
            | Self::ConstVec { .. }
            | Self::SeqBoxCreate { .. }
            | Self::AllocVec { .. }
            | Self::VecLen { .. }
            | Self::SetNoNa { .. }
            | Self::BoxSexp { .. }
            | Self::UnboxVec { .. }
            | Self::Retain { .. }
            | Self::Release { .. }
            | Self::EnsureUnique { .. }
            | Self::FastGuard { .. }
            | Self::BroadcastLen { .. }
            | Self::VecLoadUnboxed { .. }
            | Self::VecStoreUnboxed { .. }
            | Self::UnboxedArith { .. }
            | Self::UnboxedUnary { .. }
            | Self::UnboxedMath { .. }
            | Self::SlowElemental { .. }
            | Self::SlowReduce { .. }
            | Self::MatMul { .. }
            | Self::Transpose { .. }
            | Self::Subset { .. }
            | Self::Subassign { .. }
            | Self::EnvAlloc
            | Self::EnvLoad { .. }
            | Self::EnvStore { .. }
            | Self::PromiseForce { .. }
            | Self::ClosureCreate { .. }
            | Self::Call { .. }
            | Self::DispatchS3 { .. }
            | Self::Return { .. }
            | Self::Yield { .. }
            | Self::Condition { .. }
            | Self::Br { .. }
            | Self::CondBr { .. } => Vec::new(),
        }
    }

    /// Prepends `head` onto `tail` in a newly allocated `Vec<ValId>`.
    ///
    /// # Arguments
    /// * `head` - Leading [`ValId`].
    /// * `tail` - Remaining [`ValId`] slice.
    ///
    /// # Returns
    /// Combined `Vec<ValId>`.
    fn head_and_slice(head: ValId, tail: &[ValId]) -> Vec<ValId> {
        let mut out = Vec::with_capacity(tail.len().saturating_add(1));
        out.push(head);
        out.extend_from_slice(tail);
        out
    }
}

/// Arena-allocated SSA instruction node in [`RirModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RirInst {
    /// Unique 1-based instruction handle.
    pub id: InstId,
    /// Zero or more `(ValId, RirType)` SSA results defined by this instruction.
    pub results: Vec<(ValId, RirType)>,
    /// Operation payload.
    pub op: RirOp,
    /// Optional originating source [`Span`].
    pub span: Option<Span>,
}

/// Typed SSA basic-block parameter (`^bbN(%v: <ty>)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RirBlockParam {
    /// Defined SSA [`ValId`].
    pub val: ValId,
    /// Static [`RirType`] of the block parameter.
    pub ty: RirType,
}

/// Arena-allocated basic block inside an [`RirRegion`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RirBlock {
    /// Unique 1-based basic block handle.
    pub id: BlockId,
    /// Ordered SSA block parameters.
    pub params: Vec<RirBlockParam>,
    /// Ordered instruction handles executed sequentially in this block.
    pub insts: Vec<InstId>,
}

/// Arena-allocated structured region owning one or more [`RirBlock`]s (`blocks[0]` is entry).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RirRegion {
    /// Unique 1-based region handle.
    pub id: RegionId,
    /// Ordered [`BlockId`]s belonging to this region.
    pub blocks: Vec<BlockId>,
}

/// Arena-allocated function definition inside [`RirModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RirFunc {
    /// Unique 1-based function handle.
    pub id: FuncId,
    /// Interned function name symbol.
    pub name: SymbolId,
    /// Static return [`RirType`].
    pub return_type: RirType,
    /// Lexical frame discipline inferred by `rook-sema`.
    pub purity: ScopePurity,
    /// Root function body [`RegionId`].
    pub body: RegionId,
}

/// Arena-backed Mid/Low-Level R IR (`RIR`) module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RirModule {
    /// Arena of lowered functions (`FuncId` -> `funcs[id.zero_index()]`).
    pub funcs: Vec<RirFunc>,
    /// Arena of structured regions (`RegionId` -> `regions[id.zero_index()]`).
    pub regions: Vec<RirRegion>,
    /// Arena of basic blocks (`BlockId` -> `blocks[id.zero_index()]`).
    pub blocks: Vec<RirBlock>,
    /// Arena of instructions (`InstId` -> `insts[id.zero_index()]`).
    pub insts: Vec<RirInst>,
    /// Next fresh 1-based [`ValId`] raw counter (`>= 1`).
    pub next_val_raw: u32,
}

impl Default for RirModule {
    /// Constructs an empty [`RirModule`].
    ///
    /// # Returns
    /// Empty [`RirModule`] with `next_val_raw = 1`.
    fn default() -> Self {
        Self::new()
    }
}

impl RirModule {
    /// Constructs a new empty [`RirModule`].
    ///
    /// # Returns
    /// Empty [`RirModule`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            funcs: Vec::new(),
            regions: Vec::new(),
            blocks: Vec::new(),
            insts: Vec::new(),
            next_val_raw: 1,
        }
    }

    /// Allocates the next fresh SSA [`ValId`] in this module.
    ///
    /// # Returns
    /// Fresh [`ValId`].
    pub fn fresh_val(&mut self) -> ValId {
        let raw = self.next_val_raw.max(1);
        self.next_val_raw = raw.saturating_add(1);
        ValId::from_raw(raw).unwrap_or(ValId::MIN)
    }

    /// Ensures `self.next_val_raw` exceeds `val.raw()` when parsing explicit `%vN` identifiers.
    ///
    /// # Arguments
    /// * `val` - Explicit [`ValId`] observed during parsing or construction.
    pub const fn observe_val(&mut self, val: ValId) {
        let candidate = val.raw().saturating_add(1);
        if candidate > self.next_val_raw {
            self.next_val_raw = candidate;
        }
    }

    /// Allocates an empty [`RirBlock`] with `params` and returns its [`BlockId`].
    ///
    /// # Arguments
    /// * `params` - Block parameter list.
    ///
    /// # Returns
    /// Newly allocated [`BlockId`].
    pub fn alloc_block(&mut self, params: Vec<RirBlockParam>) -> BlockId {
        for p in &params {
            self.observe_val(p.val);
        }
        let id = BlockId::from_zero_index(self.blocks.len()).unwrap_or(BlockId::MIN);
        self.blocks.push(RirBlock {
            id,
            params,
            insts: Vec::new(),
        });
        id
    }

    /// Allocates an [`RirRegion`] containing `blocks` and returns its [`RegionId`].
    ///
    /// # Arguments
    /// * `blocks` - Ordered [`BlockId`] list.
    ///
    /// # Returns
    /// Newly allocated [`RegionId`].
    pub fn alloc_region(&mut self, blocks: Vec<BlockId>) -> RegionId {
        let id = RegionId::from_zero_index(self.regions.len()).unwrap_or(RegionId::MIN);
        self.regions.push(RirRegion { id, blocks });
        id
    }

    /// Allocates an [`RirInst`] in the module arena and returns its [`InstId`].
    ///
    /// # Arguments
    /// * `results` - Zero or more `(ValId, RirType)` SSA results.
    /// * `op` - [`RirOp`] payload.
    /// * `span` - Optional source [`Span`].
    ///
    /// # Returns
    /// Newly allocated [`InstId`].
    pub fn alloc_inst(
        &mut self,
        results: Vec<(ValId, RirType)>,
        op: RirOp,
        span: Option<Span>,
    ) -> InstId {
        for (v, _) in &results {
            self.observe_val(*v);
        }
        let id = InstId::from_zero_index(self.insts.len()).unwrap_or(InstId::MIN);
        self.insts.push(RirInst {
            id,
            results,
            op,
            span,
        });
        id
    }

    /// Appends `inst_id` onto an internally allocated `block_id`.
    ///
    /// # Arguments
    /// * `block_id` - Known-valid [`BlockId`] in `self.blocks`.
    /// * `inst_id` - Instruction [`InstId`] to append.
    pub fn push_inst_to_block(&mut self, block_id: BlockId, inst_id: InstId) {
        let _ = self
            .blocks
            .get_mut(block_id.zero_index())
            .map(|b| b.insts.push(inst_id));
    }

    /// Allocates a new [`RirFunc`] in `self.funcs` and returns its [`FuncId`].
    ///
    /// # Arguments
    /// * `name` - Function [`SymbolId`].
    /// * `return_type` - Static return [`RirType`].
    /// * `purity` - [`ScopePurity`] discipline.
    /// * `body` - Body [`RegionId`].
    ///
    /// # Returns
    /// Newly allocated [`FuncId`].
    pub fn alloc_func(
        &mut self,
        name: SymbolId,
        return_type: RirType,
        purity: ScopePurity,
        body: RegionId,
    ) -> FuncId {
        let id = FuncId::from_zero_index(self.funcs.len()).unwrap_or(FuncId::MIN);
        self.funcs.push(RirFunc {
            id,
            name,
            return_type,
            purity,
            body,
        });
        id
    }

    /// Looks up an [`RirFunc`] by [`FuncId`].
    ///
    /// # Arguments
    /// * `id` - Target [`FuncId`].
    ///
    /// # Returns
    /// Shared reference to [`RirFunc`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn func(&self, id: FuncId) -> RookResult<&RirFunc> {
        self.funcs
            .get(id.zero_index())
            .ok_or_else(|| rir_err(format!("invalid {id}"), None))
    }

    /// Looks up an [`RirRegion`] by [`RegionId`].
    ///
    /// # Arguments
    /// * `id` - Target [`RegionId`].
    ///
    /// # Returns
    /// Shared reference to [`RirRegion`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn region(&self, id: RegionId) -> RookResult<&RirRegion> {
        self.regions
            .get(id.zero_index())
            .ok_or_else(|| rir_err(format!("invalid {id}"), None))
    }

    /// Looks up an [`RirBlock`] by [`BlockId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BlockId`].
    ///
    /// # Returns
    /// Shared reference to [`RirBlock`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn block(&self, id: BlockId) -> RookResult<&RirBlock> {
        self.blocks
            .get(id.zero_index())
            .ok_or_else(|| rir_err(format!("invalid {id}"), None))
    }

    /// Looks up an [`RirInst`] by [`InstId`].
    ///
    /// # Arguments
    /// * `id` - Target [`InstId`].
    ///
    /// # Returns
    /// Shared reference to [`RirInst`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn inst(&self, id: InstId) -> RookResult<&RirInst> {
        self.insts
            .get(id.zero_index())
            .ok_or_else(|| rir_err(format!("invalid {id}"), None))
    }

    /// Returns the ordered [`BlockId`] slice of a verified [`RegionId`].
    ///
    /// # Arguments
    /// * `id` - Verified [`RegionId`].
    ///
    /// # Returns
    /// Ordered [`BlockId`] slice (empty if `id` is out of bounds).
    #[must_use]
    pub fn region_blocks(&self, id: RegionId) -> &[BlockId] {
        self.regions
            .get(id.zero_index())
            .map_or(&[], |r| r.blocks.as_slice())
    }

    /// Returns the entry [`RirBlockParam`] slice of a verified [`BlockId`].
    ///
    /// # Arguments
    /// * `id` - Verified [`BlockId`].
    ///
    /// # Returns
    /// [`RirBlockParam`] slice (empty if `id` is out of bounds).
    #[must_use]
    pub fn block_params(&self, id: BlockId) -> &[RirBlockParam] {
        self.blocks
            .get(id.zero_index())
            .map_or(&[], |b| b.params.as_slice())
    }

    /// Returns the ordered [`InstId`] slice of a verified [`BlockId`].
    ///
    /// # Arguments
    /// * `id` - Verified [`BlockId`].
    ///
    /// # Returns
    /// Ordered [`InstId`] slice (empty if `id` is out of bounds).
    #[must_use]
    pub fn block_insts(&self, id: BlockId) -> &[InstId] {
        self.blocks
            .get(id.zero_index())
            .map_or(&[], |b| b.insts.as_slice())
    }

    /// Clones all [`RirInst`] records inside a verified [`BlockId`] for pass traversal.
    ///
    /// # Arguments
    /// * `block_id` - Verified [`BlockId`].
    ///
    /// # Returns
    /// Cloned [`RirInst`] vector in execution order.
    #[must_use]
    pub fn collect_block_insts(&self, block_id: BlockId) -> Vec<RirInst> {
        self.block_insts(block_id)
            .iter()
            .filter_map(|id| self.insts.get(id.zero_index()).cloned())
            .collect()
    }

    /// Replaces the instruction list of a verified [`BlockId`].
    ///
    /// # Arguments
    /// * `block_id` - Verified [`BlockId`].
    /// * `insts` - Replacement [`InstId`] schedule.
    pub fn set_block_insts(&mut self, block_id: BlockId, insts: Vec<InstId>) {
        let _ = self
            .blocks
            .get_mut(block_id.zero_index())
            .map(|b| b.insts = insts);
    }

    /// Mutates a pre-allocated [`RirInst`] slot if `inst_id` is in bounds.
    ///
    /// # Arguments
    /// * `inst_id` - Target [`InstId`].
    ///
    /// # Returns
    /// `Option<&mut RirInst>`.
    pub fn inst_mut(&mut self, inst_id: InstId) -> Option<&mut RirInst> {
        self.insts.get_mut(inst_id.zero_index())
    }

    /// Mutates a pre-allocated [`RirFunc`] slot if `func_id` is in bounds.
    ///
    /// # Arguments
    /// * `func_id` - Target [`FuncId`].
    ///
    /// # Returns
    /// `Option<&mut RirFunc>`.
    pub fn func_mut(&mut self, func_id: FuncId) -> Option<&mut RirFunc> {
        self.funcs.get_mut(func_id.zero_index())
    }
}
