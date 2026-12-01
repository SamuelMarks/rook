// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed arena SSA graph, value types, and high-level operations (`rook-hlrir::ir`).
//!
//! Models whole-vector R value semantics (analogous to LLVM Flang's `HLFIR` `!hlfir.expr<...>`):
//! - [`HlModule`]: Owns arena tables of [`HlFunc`], [`HlRegion`], [`HlBlock`], and [`HlInst`].
//! - [`HlType`]: Distinguishes 5-axis vector/scalar tensors (`!hlrir.tensor<...>`), lazy promises
//!   (`!hlrir.promise<...>`), 1-based elemental/loop indices (`!hlrir.index`), and dynamic
//!   lexical environment frames (`!hlrir.env`).
//! - [`HlOp`]: Represents whole-array elemental kernels, reductions, matrix ops, functional/COW
//!   subsetting and subassignment, lazy promises, closures, S3 dispatch, and structured `scf`
//!   regions carrying SSA `iter_args`.

use core::fmt;
use rook_core::{
    BlockId, FuncId, InstId, InternedStr, RComplex, RDouble, RInteger, RLogical, RRaw, RegionId,
    Span, SsaValId, SymbolId,
};
use rook_error::{RookError, RookResult};
use rook_sema::{NaState, RDataType, RTypeLattice, ScopePurity};

/// Canonical SSA value handle in `HLRIR` (`SsaValId`).
pub type ValId = SsaValId;

/// Stage label used in [`RookError::Ir`] diagnostics emitted by `rook-hlrir`.
pub const HLRIR_STAGE: &str = "HLRIR";

/// Constructs an `HLRIR`-tagged [`RookError::Ir`] diagnostic.
///
/// # Arguments
/// * `message` - Human-readable verification, parse, or lowering failure description.
/// * `span` - Optional originating source [`Span`].
///
/// # Returns
/// Structured [`RookError::Ir`] with `stage = "HLRIR"`.
#[must_use]
pub fn hlrir_err(message: impl Into<String>, span: Option<Span>) -> RookError {
    RookError::Ir {
        stage: HLRIR_STAGE,
        message: message.into(),
        span,
    }
}

/// First-class SSA value type in `HLRIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlType {
    /// Whole-vector or scalar R value carrying 5-axis [`RTypeLattice`] facts (`!hlrir.tensor<...>`).
    Tensor(
        /// Static `(data_type, shape, na, object, cow)` lattice descriptor.
        RTypeLattice,
    ),
    /// Lazy evaluation thunk yielding an [`RTypeLattice`] value when forced (`!hlrir.promise<...>`).
    Promise(
        /// Static [`RTypeLattice`] produced upon forcing this promise.
        RTypeLattice,
    ),
    /// Unboxed 1-based iteration or elemental index (`!hlrir.index`).
    Index,
    /// Materialized runtime lexical environment frame (`!hlrir.env`).
    Env,
}

impl HlType {
    /// Constructs a fresh scalar constant [`HlType::Tensor`] with [`NaState`].
    ///
    /// # Arguments
    /// * `dt` - [`RDataType`] of the scalar.
    /// * `na` - [`NaState`] guarantee (`GuaranteedNoNa` or `AlwaysNa`).
    ///
    /// # Returns
    /// Scalar [`HlType::Tensor`].
    #[must_use]
    pub const fn scalar_tensor(dt: RDataType, na: NaState) -> Self {
        Self::Tensor(RTypeLattice::scalar_const(dt, na))
    }

    /// Constructs the universal dynamic `!hlrir.tensor<any, ...>` top value type.
    ///
    /// # Returns
    /// Universal [`HlType::Tensor`].
    #[must_use]
    pub const fn any_tensor() -> Self {
        Self::Tensor(RTypeLattice::top_any())
    }

    /// Extracts the inner [`RTypeLattice`] if `self` is [`HlType::Tensor`].
    ///
    /// # Returns
    /// `Some(&RTypeLattice)` for `Tensor`, otherwise `None`.
    #[must_use]
    pub const fn as_tensor(&self) -> Option<&RTypeLattice> {
        match self {
            Self::Tensor(lat) => Some(lat),
            Self::Promise(_) | Self::Index | Self::Env => None,
        }
    }

    /// Extracts a mutable reference to the inner [`RTypeLattice`] if `self` is [`HlType::Tensor`].
    ///
    /// # Returns
    /// `Some(&mut RTypeLattice)` for `Tensor`, otherwise `None`.
    #[must_use]
    pub const fn as_tensor_mut(&mut self) -> Option<&mut RTypeLattice> {
        match self {
            Self::Tensor(lat) => Some(lat),
            Self::Promise(_) | Self::Index | Self::Env => None,
        }
    }
}

/// Clean-room scalar literal constant embedded in `hlrir.const_scalar` and `hlrir.const_vec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlScalar {
    /// Singleton `NULL` (`NILSXP`).
    Null,
    /// Three-valued Kleene logical scalar (`FALSE`, `TRUE`, `NA`).
    Logical(
        /// Logical payload.
        RLogical,
    ),
    /// Checked 32-bit R integer scalar (`i32::MIN` == `NA_integer_`).
    Int(
        /// Integer payload.
        RInteger,
    ),
    /// Bit-exact IEEE-754 R `double` scalar (`0x7ff8_0000_0000_07a2` == `NA_real_`).
    Double(
        /// Double payload.
        RDouble,
    ),
    /// R `complex` scalar pair (`re`, `im`).
    Complex(
        /// Complex payload.
        RComplex,
    ),
    /// Interned R character scalar (`NA_character_` or interned UTF-8 [`SymbolId`]).
    Str(
        /// Character payload.
        InternedStr,
    ),
    /// Unsigned 8-bit R `raw` byte scalar.
    Raw(
        /// Raw byte payload.
        RRaw,
    ),
}

impl HlScalar {
    /// Infers the exact [`RDataType`] and [`NaState`] of this scalar constant.
    ///
    /// # Returns
    /// `(RDataType, NaState)` pair.
    #[must_use]
    pub const fn lattice_type_and_na(self) -> (RDataType, NaState) {
        match self {
            Self::Null => (RDataType::Null, NaState::GuaranteedNoNa),
            Self::Logical(v) => (
                RDataType::Logical,
                if v.is_na() {
                    NaState::AlwaysNa
                } else {
                    NaState::GuaranteedNoNa
                },
            ),
            Self::Int(v) => (
                RDataType::Int,
                if v.is_na() {
                    NaState::AlwaysNa
                } else {
                    NaState::GuaranteedNoNa
                },
            ),
            Self::Double(v) => (
                RDataType::Double,
                if v.is_na_or_nan() {
                    NaState::AlwaysNa
                } else {
                    NaState::GuaranteedNoNa
                },
            ),
            Self::Complex(v) => (
                RDataType::Complex,
                if v.is_na() {
                    NaState::AlwaysNa
                } else {
                    NaState::GuaranteedNoNa
                },
            ),
            Self::Str(v) => (
                RDataType::Character,
                if v.is_na() {
                    NaState::AlwaysNa
                } else {
                    NaState::GuaranteedNoNa
                },
            ),
            Self::Raw(_) => (RDataType::Raw, NaState::GuaranteedNoNa),
        }
    }
}

/// Binary scalar arithmetic, relational, and Kleene logical opcodes for `hlrir.arith`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlArithOp {
    /// Addition (`+`).
    Add,
    /// Subtraction (`-`).
    Sub,
    /// Multiplication (`*`).
    Mul,
    /// Real division (`/`).
    Div,
    /// Exponentiation (`^`).
    Pow,
    /// Floor integer division (`%/%`).
    IntDiv,
    /// Floor modulo (`%%`).
    Modulo,
    /// Equality (`==`).
    Eq,
    /// Inequality (`!=`).
    Ne,
    /// Less-than (`<`).
    Lt,
    /// Less-than-or-equal (`<=`).
    Le,
    /// Greater-than (`>`).
    Gt,
    /// Greater-than-or-equal (`>=`).
    Ge,
    /// Kleene three-valued conjunction (`&` / `&&`).
    And,
    /// Kleene three-valued disjunction (`|` / `||`).
    Or,
}

impl HlArithOp {
    /// Canonical `.hlrir` mnemonic for this binary opcode.
    ///
    /// # Returns
    /// Lowercase opcode slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Sub => "sub",
            Self::Mul => "mul",
            Self::Div => "div",
            Self::Pow => "pow",
            Self::IntDiv => "int_div",
            Self::Modulo => "modulo",
            Self::Eq => "eq",
            Self::Ne => "ne",
            Self::Lt => "lt",
            Self::Le => "le",
            Self::Gt => "gt",
            Self::Ge => "ge",
            Self::And => "and",
            Self::Or => "or",
        }
    }

    /// Parses a binary opcode mnemonic from `.hlrir` source.
    ///
    /// # Arguments
    /// * `s` - Candidate opcode identifier.
    ///
    /// # Returns
    /// `Some(HlArithOp)` when valid, otherwise `None`.
    #[must_use]
    pub fn from_mnemonic(s: &str) -> Option<Self> {
        match s {
            "add" => Some(Self::Add),
            "sub" => Some(Self::Sub),
            "mul" => Some(Self::Mul),
            "div" => Some(Self::Div),
            "pow" => Some(Self::Pow),
            "int_div" => Some(Self::IntDiv),
            "modulo" => Some(Self::Modulo),
            "eq" => Some(Self::Eq),
            "ne" => Some(Self::Ne),
            "lt" => Some(Self::Lt),
            "le" => Some(Self::Le),
            "gt" => Some(Self::Gt),
            "ge" => Some(Self::Ge),
            "and" => Some(Self::And),
            "or" => Some(Self::Or),
            _ => None,
        }
    }
}

impl fmt::Display for HlArithOp {
    /// Formats [`HlArithOp`] using [`Self::as_str`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Unary scalar opcodes for `hlrir.unary`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlUnaryOp {
    /// Numeric promotion (`+x`).
    Plus,
    /// Arithmetic negation (`-x`).
    Neg,
    /// Kleene three-valued logical negation (`!x`).
    Not,
}

impl HlUnaryOp {
    /// Canonical `.hlrir` mnemonic for this unary opcode.
    ///
    /// # Returns
    /// Lowercase opcode slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plus => "plus",
            Self::Neg => "neg",
            Self::Not => "not",
        }
    }

    /// Parses a unary opcode mnemonic from `.hlrir` source.
    ///
    /// # Arguments
    /// * `s` - Candidate mnemonic.
    ///
    /// # Returns
    /// `Some(HlUnaryOp)` when valid, otherwise `None`.
    #[must_use]
    pub fn from_mnemonic(s: &str) -> Option<Self> {
        match s {
            "plus" => Some(Self::Plus),
            "neg" => Some(Self::Neg),
            "not" => Some(Self::Not),
            _ => None,
        }
    }
}

impl fmt::Display for HlUnaryOp {
    /// Formats [`HlUnaryOp`] using [`Self::as_str`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Unary transcendental and rounding intrinsics for `hlrir.math`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlMathOp {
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

impl HlMathOp {
    /// Canonical `.hlrir` mnemonic (also matching R's `base` builtin name).
    ///
    /// # Returns
    /// Lowercase intrinsic name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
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

    /// Parses a math intrinsic mnemonic from `.hlrir` or `base` symbol text.
    ///
    /// # Arguments
    /// * `s` - Candidate math intrinsic name.
    ///
    /// # Returns
    /// `Some(HlMathOp)` when valid, otherwise `None`.
    #[must_use]
    pub fn from_mnemonic(s: &str) -> Option<Self> {
        match s {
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
}

impl fmt::Display for HlMathOp {
    /// Formats [`HlMathOp`] using [`Self::as_str`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Whole-vector reduction kind for `hlrir.reduce`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlReduceKind {
    /// Additive reduction (`sum`).
    Sum,
    /// Multiplicative reduction (`prod`).
    Prod,
    /// Minimum reduction (`min`).
    Min,
    /// Maximum reduction (`max`).
    Max,
    /// Existential logical reduction (`any`).
    Any,
    /// Universal logical reduction (`all`).
    All,
}

impl HlReduceKind {
    /// Canonical `.hlrir` mnemonic (also matching R's `base` builtin name).
    ///
    /// # Returns
    /// Lowercase reduction mnemonic.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Prod => "prod",
            Self::Min => "min",
            Self::Max => "max",
            Self::Any => "any",
            Self::All => "all",
        }
    }

    /// Parses a reduction kind mnemonic from `.hlrir` or `base` symbol text.
    ///
    /// # Arguments
    /// * `s` - Candidate reduction name.
    ///
    /// # Returns
    /// `Some(HlReduceKind)` when valid, otherwise `None`.
    #[must_use]
    pub fn from_mnemonic(s: &str) -> Option<Self> {
        match s {
            "sum" => Some(Self::Sum),
            "prod" => Some(Self::Prod),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            "any" => Some(Self::Any),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

impl fmt::Display for HlReduceKind {
    /// Formats [`HlReduceKind`] using [`Self::as_str`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Indexing mode for `hlrir.subset` and `hlrir.subassign`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlSubsetKind {
    /// Single-bracket slice/mask subsetting (`x[...]`).
    Single,
    /// Double-bracket single-element extraction/update (`x[[...]]`).
    Double,
}

impl HlSubsetKind {
    /// Canonical `.hlrir` mnemonic (`"single"` or `"double"`).
    ///
    /// # Returns
    /// Lowercase subset kind label.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Double => "double",
        }
    }

    /// Parses an [`HlSubsetKind`] mnemonic.
    ///
    /// # Arguments
    /// * `s` - `"single"` or `"double"`.
    ///
    /// # Returns
    /// `Some(HlSubsetKind)` when valid, otherwise `None`.
    #[must_use]
    pub fn from_mnemonic(s: &str) -> Option<Self> {
        match s {
            "single" => Some(Self::Single),
            "double" => Some(Self::Double),
            _ => None,
        }
    }
}

impl fmt::Display for HlSubsetKind {
    /// Formats [`HlSubsetKind`] using [`Self::as_str`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter write errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Target specification for an `hlrir.call` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HlCallee {
    /// Direct static call to a lowered [`HlFunc`] (`direct(#fn2)`).
    Direct(
        /// Target IR [`FuncId`].
        FuncId,
    ),
    /// Direct call to a named runtime/`base` builtin (`builtin("c")`).
    Builtin(
        /// Interned builtin [`SymbolId`].
        SymbolId,
    ),
    /// Indirect call through a first-class closure SSA value (`indirect(%v1)`).
    Indirect(
        /// Closure [`ValId`].
        ValId,
    ),
}

/// High-Level R IR (`HLRIR`) operation payload owned by an [`HlInst`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlOp {
    /// Materializes a compile-time scalar literal (`hlrir.const_scalar`).
    ConstScalar(
        /// Scalar literal constant.
        HlScalar,
    ),
    /// Materializes a compile-time homogeneous vector literal (`hlrir.const_vec`).
    ConstVec {
        /// Homogeneous element [`RDataType`].
        elem_type: RDataType,
        /// Ordered scalar elements.
        elements: Vec<HlScalar>,
    },
    /// Constructs a compact `O(1)` arithmetic sequence `start:end` (`hlrir.compact_seq`).
    CompactSeq {
        /// Inclusive start scalar [`ValId`].
        start: ValId,
        /// Inclusive end scalar [`ValId`].
        end: ValId,
    },
    /// Extracts the 1-based element `base[index]` inside an elemental or loop body (`hlrir.elem_at`).
    ElemAt {
        /// Source vector/array [`ValId`].
        base: ValId,
        /// 1-based [`HlType::Index`] or integer [`ValId`].
        index: ValId,
    },
    /// Evaluates a binary scalar arithmetic, relational, or Kleene operation (`hlrir.arith`).
    Arith {
        /// Binary opcode.
        op: HlArithOp,
        /// Left-hand operand [`ValId`].
        lhs: ValId,
        /// Right-hand operand [`ValId`].
        rhs: ValId,
    },
    /// Evaluates a unary scalar operation (`hlrir.unary`).
    Unary {
        /// Unary opcode.
        op: HlUnaryOp,
        /// Input operand [`ValId`].
        input: ValId,
    },
    /// Evaluates a unary math intrinsic (`hlrir.math`).
    Math {
        /// Math intrinsic kind.
        op: HlMathOp,
        /// Input operand [`ValId`].
        input: ValId,
    },
    /// Rank/length-polymorphic elemental kernel region (`hlrir.elemental`, mirroring Flang `hlfir.elemental`).
    Elemental {
        /// Input vector/scalar operands referenced inside `body`.
        inputs: Vec<ValId>,
        /// Optional index into `inputs` proven uniquely owned for destructive in-place buffer reuse.
        in_place_input: Option<usize>,
        /// Single-block elemental kernel region taking `(%idx: !hlrir.index)` and yielding 1 scalar.
        body: RegionId,
    },
    /// Whole-vector reduction (`hlrir.reduce`: `sum`, `prod`, `min`, `max`, `any`, `all`).
    Reduce {
        /// Reduction operator.
        kind: HlReduceKind,
        /// Input vector [`ValId`].
        input: ValId,
        /// Static `na.rm` flag (`true` strips `NA`/`NaN` values).
        na_rm: bool,
    },
    /// Dense matrix/vector multiplication `%*%` (`hlrir.matmul`).
    MatMul {
        /// Left-hand matrix/vector [`ValId`].
        lhs: ValId,
        /// Right-hand matrix/vector [`ValId`].
        rhs: ValId,
    },
    /// Matrix transpose `t(x)` (`hlrir.transpose`).
    Transpose {
        /// Input matrix [`ValId`].
        input: ValId,
    },
    /// Functional vector/array extraction (`hlrir.subset`).
    Subset {
        /// `[` vs `[[` mode.
        kind: HlSubsetKind,
        /// Source container [`ValId`].
        base: ValId,
        /// Ordered 1-based index/mask operands.
        indices: Vec<ValId>,
    },
    /// Value-returning functional vector/array subassignment (`hlrir.subassign`).
    Subassign {
        /// `[<-` vs `[[<-` mode.
        kind: HlSubsetKind,
        /// Input container [`ValId`].
        base: ValId,
        /// Ordered 1-based index/mask operands.
        indices: Vec<ValId>,
        /// Replacement value [`ValId`].
        value: ValId,
        /// `true` when proven `UniqueOwned` last-use by the COW elision pass (zero-copy mutation!).
        in_place: bool,
    },
    /// Allocates a lazy evaluation thunk wrapping `body` (`hlrir.promise.create`).
    PromiseCreate {
        /// Optional source expression label for `substitute` / `deparse(substitute(x))`.
        expr_hint: Option<SymbolId>,
        /// Single-block region taking 0 block args and terminating in `hlrir.yield (%val)`.
        body: RegionId,
    },
    /// Forces and memoizes a `!hlrir.promise<T>` into `!hlrir.tensor<T>` (`hlrir.promise.force`).
    PromiseForce {
        /// Promise operand [`ValId`].
        promise: ValId,
    },
    /// Constructs a first-class lexical closure capturing `captures` (`hlrir.closure.create`).
    ClosureCreate {
        /// Lowered target [`FuncId`].
        func: FuncId,
        /// Captured upvalue/environment operands.
        captures: Vec<ValId>,
    },
    /// Direct, builtin, or indirect R call (`hlrir.call`).
    Call {
        /// Target [`HlCallee`].
        callee: HlCallee,
        /// Call-site argument [`ValId`]s (eager tensors or lazy `!hlrir.promise` values).
        args: Vec<ValId>,
    },
    /// S3 generic method dispatch (`hlrir.dispatch_s3`).
    DispatchS3 {
        /// Generic function name symbol (e.g., `"print"`, `"+"`).
        generic: SymbolId,
        /// Dispatch argument [`ValId`]s (first argument is primary S3 receiver).
        args: Vec<ValId>,
    },
    /// Materializes a first-class lexical environment frame for NSE/escaped scopes (`hlrir.env.alloc`).
    EnvAlloc,
    /// Reads a dynamic binding from a materialized `!hlrir.env` frame (`hlrir.env.load`).
    EnvLoad {
        /// Environment [`ValId`].
        env: ValId,
        /// Variable [`SymbolId`].
        sym: SymbolId,
    },
    /// Writes or super-assigns (`<<-`) a binding in a materialized `!hlrir.env` (`hlrir.env.store`).
    EnvStore {
        /// Environment [`ValId`].
        env: ValId,
        /// Variable [`SymbolId`].
        sym: SymbolId,
        /// Stored value [`ValId`].
        value: ValId,
        /// `true` for enclosing-chain `<<-` / `->>` super-assignment.
        is_super: bool,
    },
    /// Structured two-arm conditional region (`hlrir.scf.if`).
    ScfIf {
        /// Scalar logical condition [`ValId`].
        cond: ValId,
        /// `then` region (0 block params, terminates with `hlrir.yield`).
        then_region: RegionId,
        /// `else` region (0 block params, terminates with `hlrir.yield`).
        else_region: RegionId,
    },
    /// Structured counted 1-based loop carrying SSA `iter_args` (`hlrir.scf.for`).
    ScfFor {
        /// Inclusive lower-bound index/integer [`ValId`].
        lower: ValId,
        /// Inclusive upper-bound index/integer [`ValId`].
        upper: ValId,
        /// Initial loop-carried SSA values (`iter_args`).
        iter_args: Vec<ValId>,
        /// Loop body region taking `(%iv: !hlrir.index, %iter_0, ...)` and yielding updated `iter_args`.
        body: RegionId,
    },
    /// Structured `while` loop carrying SSA `iter_args` (`hlrir.scf.while`).
    ScfWhile {
        /// Initial loop-carried SSA values.
        init_args: Vec<ValId>,
        /// Header region taking `(%iter_0, ...)` and terminating in `hlrir.condition`.
        cond_region: RegionId,
        /// Body region taking `(%iter_0, ...)` and terminating in `hlrir.yield`.
        body_region: RegionId,
    },
    /// Function return terminator (`hlrir.return`).
    Return {
        /// Returned [`ValId`].
        value: ValId,
    },
    /// Structured region terminator yielding `0..N` SSA values (`hlrir.yield`).
    Yield {
        /// Yielded [`ValId`]s.
        values: Vec<ValId>,
    },
    /// Header terminator for [`HlOp::ScfWhile`] (`hlrir.condition`).
    Condition {
        /// Scalar logical loop-continuation condition [`ValId`].
        cond: ValId,
        /// Forwarded `iter_args` passed into `body_region` (when true) or returned as `ScfWhile` results (when false).
        args: Vec<ValId>,
    },
    /// Unconditional intra-region basic-block jump (`hlrir.br`).
    Br {
        /// Target [`BlockId`] within the same region.
        target: BlockId,
        /// Block argument [`ValId`]s.
        args: Vec<ValId>,
    },
    /// Conditional intra-region basic-block branch (`hlrir.cond_br`).
    CondBr {
        /// Scalar logical condition [`ValId`].
        cond: ValId,
        /// Target [`BlockId`] when `cond` is `TRUE`.
        then_bb: BlockId,
        /// Arguments forwarded to `then_bb`.
        then_args: Vec<ValId>,
        /// Target [`BlockId`] when `cond` is `FALSE`.
        else_bb: BlockId,
        /// Arguments forwarded to `else_bb`.
        else_args: Vec<ValId>,
    },
}

impl HlOp {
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

    /// Collects all direct SSA [`ValId`] operands referenced by this instruction (excluding nested regions).
    ///
    /// # Returns
    /// Ordered vector of direct operand [`ValId`]s.
    #[must_use]
    pub fn direct_operands(&self) -> Vec<ValId> {
        match self {
            Self::ConstScalar(_)
            | Self::ConstVec { .. }
            | Self::PromiseCreate { .. }
            | Self::EnvAlloc => Vec::new(),
            Self::CompactSeq { start, end }
            | Self::ElemAt {
                base: start,
                index: end,
            }
            | Self::Arith {
                lhs: start,
                rhs: end,
                ..
            }
            | Self::MatMul {
                lhs: start,
                rhs: end,
            } => vec![*start, *end],
            Self::Unary { input, .. }
            | Self::Math { input, .. }
            | Self::Reduce { input, .. }
            | Self::Transpose { input }
            | Self::PromiseForce { promise: input }
            | Self::EnvLoad { env: input, .. }
            | Self::ScfIf { cond: input, .. }
            | Self::Return { value: input } => vec![*input],
            Self::Elemental { inputs, .. }
            | Self::ClosureCreate {
                captures: inputs, ..
            }
            | Self::DispatchS3 { args: inputs, .. }
            | Self::ScfWhile {
                init_args: inputs, ..
            }
            | Self::Yield { values: inputs }
            | Self::Br { args: inputs, .. } => inputs.clone(),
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
            Self::EnvStore { env, value, .. } => vec![*env, *value],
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

    /// Returns all nested [`RegionId`]s directly owned by this operation.
    ///
    /// # Returns
    /// Vector of child [`RegionId`]s (`0`, `1`, or `2`).
    #[must_use]
    pub fn child_regions(&self) -> Vec<RegionId> {
        match self {
            Self::Elemental { body, .. }
            | Self::PromiseCreate { body, .. }
            | Self::ScfFor { body, .. } => vec![*body],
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
            | Self::ConstVec { .. }
            | Self::CompactSeq { .. }
            | Self::ElemAt { .. }
            | Self::Arith { .. }
            | Self::Unary { .. }
            | Self::Math { .. }
            | Self::Reduce { .. }
            | Self::MatMul { .. }
            | Self::Transpose { .. }
            | Self::Subset { .. }
            | Self::Subassign { .. }
            | Self::PromiseForce { .. }
            | Self::ClosureCreate { .. }
            | Self::Call { .. }
            | Self::DispatchS3 { .. }
            | Self::EnvAlloc
            | Self::EnvLoad { .. }
            | Self::EnvStore { .. }
            | Self::Return { .. }
            | Self::Yield { .. }
            | Self::Condition { .. }
            | Self::Br { .. }
            | Self::CondBr { .. } => Vec::new(),
        }
    }

    /// Returns `true` iff this operation is side-effect-free and safe to inline/DCE when unused.
    ///
    /// # Returns
    /// `true` for pure value-producing operations.
    #[must_use]
    pub const fn is_pure_value_op(&self) -> bool {
        matches!(
            self,
            Self::ConstScalar(_)
                | Self::ConstVec { .. }
                | Self::CompactSeq { .. }
                | Self::ElemAt { .. }
                | Self::Arith { .. }
                | Self::Unary { .. }
                | Self::Math { .. }
                | Self::Elemental { .. }
                | Self::Reduce { .. }
                | Self::MatMul { .. }
                | Self::Transpose { .. }
                | Self::ClosureCreate { .. }
        )
    }

    /// Prepends `head` onto `tail` in a fresh `Vec<ValId>`.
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

/// Arena-allocated SSA instruction node in [`HlModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlInst {
    /// Unique 1-based instruction handle.
    pub id: InstId,
    /// Zero or more SSA `(ValId, HlType)` results defined by this instruction.
    pub results: Vec<(ValId, HlType)>,
    /// Operation payload.
    pub op: HlOp,
    /// Optional source span for diagnostics.
    pub span: Option<Span>,
}

/// Typed SSA block parameter (`^bb(%v: <ty>)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlBlockParam {
    /// Defined SSA [`ValId`].
    pub val: ValId,
    /// Static [`HlType`] of the block parameter.
    pub ty: HlType,
}

/// Arena-allocated basic block inside an [`HlRegion`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlBlock {
    /// Unique 1-based basic block handle.
    pub id: BlockId,
    /// Ordered SSA block parameters.
    pub params: Vec<HlBlockParam>,
    /// Ordered instruction handles executed sequentially in this block.
    pub insts: Vec<InstId>,
}

/// Arena-allocated structured region owning one or more [`HlBlock`]s (entry block is `blocks[0]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlRegion {
    /// Unique 1-based region handle.
    pub id: RegionId,
    /// Ordered [`BlockId`]s belonging to this region (`blocks[0]` is entry).
    pub blocks: Vec<BlockId>,
}

/// Arena-allocated function definition inside [`HlModule`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlFunc {
    /// Unique 1-based function handle.
    pub id: FuncId,
    /// Interned function name symbol (e.g., `"main"`, `"lambda_1"`).
    pub name: SymbolId,
    /// Static return [`HlType`].
    pub return_type: HlType,
    /// Lexical frame discipline inferred by `rook-sema`.
    pub purity: ScopePurity,
    /// Root function body [`RegionId`].
    pub body: RegionId,
}

/// Arena-backed High-Level R IR (`HLRIR`) module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlModule {
    /// Arena of lowered functions (`FuncId` -> `funcs[id.zero_index()]`).
    pub funcs: Vec<HlFunc>,
    /// Arena of structured regions (`RegionId` -> `regions[id.zero_index()]`).
    pub regions: Vec<HlRegion>,
    /// Arena of basic blocks (`BlockId` -> `blocks[id.zero_index()]`).
    pub blocks: Vec<HlBlock>,
    /// Arena of instructions (`InstId` -> `insts[id.zero_index()]`).
    pub insts: Vec<HlInst>,
    /// Next fresh 1-based [`ValId`] raw counter (`>= 1`).
    pub next_val_raw: u32,
}

impl Default for HlModule {
    /// Constructs an empty [`HlModule`].
    ///
    /// # Returns
    /// Empty [`HlModule`] with `next_val_raw = 1`.
    fn default() -> Self {
        Self::new()
    }
}

impl HlModule {
    /// Constructs a new empty [`HlModule`].
    ///
    /// # Returns
    /// Empty [`HlModule`].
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
    /// * `val` - Explicit [`ValId`] observed during parsing.
    pub const fn observe_val(&mut self, val: ValId) {
        let candidate = val.raw().saturating_add(1);
        if candidate > self.next_val_raw {
            self.next_val_raw = candidate;
        }
    }

    /// Allocates an empty [`HlBlock`] with `params` and returns its [`BlockId`].
    ///
    /// # Arguments
    /// * `params` - Block parameter list.
    ///
    /// # Returns
    /// Newly allocated [`BlockId`].
    pub fn alloc_block(&mut self, params: Vec<HlBlockParam>) -> BlockId {
        let id = BlockId::from_zero_index(self.blocks.len()).unwrap_or(BlockId::MIN);
        self.blocks.push(HlBlock {
            id,
            params,
            insts: Vec::new(),
        });
        id
    }

    /// Allocates an [`HlRegion`] containing `blocks` and returns its [`RegionId`].
    ///
    /// # Arguments
    /// * `blocks` - Ordered [`BlockId`] list for the region.
    ///
    /// # Returns
    /// Newly allocated [`RegionId`].
    pub fn alloc_region(&mut self, blocks: Vec<BlockId>) -> RegionId {
        let id = RegionId::from_zero_index(self.regions.len()).unwrap_or(RegionId::MIN);
        self.regions.push(HlRegion { id, blocks });
        id
    }

    /// Allocates an [`HlInst`] in the module arena and returns its [`InstId`].
    ///
    /// # Arguments
    /// * `results` - Zero or more `(ValId, HlType)` results.
    /// * `op` - [`HlOp`] payload.
    /// * `span` - Optional source [`Span`].
    ///
    /// # Returns
    /// Newly allocated [`InstId`].
    pub fn alloc_inst(
        &mut self,
        results: Vec<(ValId, HlType)>,
        op: HlOp,
        span: Option<Span>,
    ) -> InstId {
        for (v, _) in &results {
            self.observe_val(*v);
        }
        let id = InstId::from_zero_index(self.insts.len()).unwrap_or(InstId::MIN);
        self.insts.push(HlInst {
            id,
            results,
            op,
            span,
        });
        id
    }

    /// Appends an allocated [`InstId`] onto `block_id`.
    ///
    /// # Arguments
    /// * `block_id` - Destination [`BlockId`].
    /// * `inst_id` - Instruction [`InstId`] to append.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `block_id` is out of bounds.
    pub fn append_inst(&mut self, block_id: BlockId, inst_id: InstId) -> RookResult<()> {
        let blk = self.block_mut(block_id)?;
        blk.insts.push(inst_id);
        Ok(())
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

    /// Inserts `inst_id` at index `0` of an internally allocated `block_id`.
    ///
    /// # Arguments
    /// * `block_id` - Known-valid [`BlockId`] in `self.blocks`.
    /// * `inst_id` - Instruction [`InstId`] to insert at the block header.
    pub fn prepend_inst_to_block(&mut self, block_id: BlockId, inst_id: InstId) {
        let _ = self
            .blocks
            .get_mut(block_id.zero_index())
            .map(|b| b.insts.insert(0, inst_id));
    }

    /// Allocates a new [`HlFunc`] in `self.funcs` and returns its [`FuncId`].
    ///
    /// # Arguments
    /// * `name` - Function [`SymbolId`].
    /// * `return_type` - Static return [`HlType`].
    /// * `purity` - [`ScopePurity`] discipline.
    /// * `body` - Body [`RegionId`].
    ///
    /// # Returns
    /// Newly allocated [`FuncId`].
    pub fn alloc_func(
        &mut self,
        name: SymbolId,
        return_type: HlType,
        purity: ScopePurity,
        body: RegionId,
    ) -> FuncId {
        let id = FuncId::from_zero_index(self.funcs.len()).unwrap_or(FuncId::MIN);
        self.funcs.push(HlFunc {
            id,
            name,
            return_type,
            purity,
            body,
        });
        id
    }

    /// Looks up an [`HlFunc`] by [`FuncId`].
    ///
    /// # Arguments
    /// * `id` - Target [`FuncId`].
    ///
    /// # Returns
    /// Shared reference to [`HlFunc`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn func(&self, id: FuncId) -> RookResult<&HlFunc> {
        self.funcs
            .get(id.zero_index())
            .ok_or_else(|| hlrir_err(format!("invalid {id}"), None))
    }

    /// Looks up an [`HlRegion`] by [`RegionId`].
    ///
    /// # Arguments
    /// * `id` - Target [`RegionId`].
    ///
    /// # Returns
    /// Shared reference to [`HlRegion`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn region(&self, id: RegionId) -> RookResult<&HlRegion> {
        self.regions
            .get(id.zero_index())
            .ok_or_else(|| hlrir_err(format!("invalid {id}"), None))
    }

    /// Looks up an [`HlBlock`] by [`BlockId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BlockId`].
    ///
    /// # Returns
    /// Shared reference to [`HlBlock`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn block(&self, id: BlockId) -> RookResult<&HlBlock> {
        self.blocks
            .get(id.zero_index())
            .ok_or_else(|| hlrir_err(format!("invalid {id}"), None))
    }

    /// Looks up a mutable [`HlBlock`] by [`BlockId`].
    ///
    /// # Arguments
    /// * `id` - Target [`BlockId`].
    ///
    /// # Returns
    /// Mutable reference to [`HlBlock`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn block_mut(&mut self, id: BlockId) -> RookResult<&mut HlBlock> {
        self.blocks
            .get_mut(id.zero_index())
            .ok_or_else(|| hlrir_err(format!("invalid {id}"), None))
    }

    /// Looks up an [`HlInst`] by [`InstId`].
    ///
    /// # Arguments
    /// * `id` - Target [`InstId`].
    ///
    /// # Returns
    /// Shared reference to [`HlInst`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `id` is out of bounds.
    pub fn inst(&self, id: InstId) -> RookResult<&HlInst> {
        self.insts
            .get(id.zero_index())
            .ok_or_else(|| hlrir_err(format!("invalid {id}"), None))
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

    /// Returns the entry [`HlBlockParam`] slice of a verified [`BlockId`].
    ///
    /// # Arguments
    /// * `id` - Verified [`BlockId`].
    ///
    /// # Returns
    /// [`HlBlockParam`] slice (empty if `id` is out of bounds).
    #[must_use]
    pub fn block_params(&self, id: BlockId) -> &[HlBlockParam] {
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

    /// Clones all [`HlInst`] records inside a verified [`BlockId`] for pass traversal.
    ///
    /// # Arguments
    /// * `block_id` - Verified [`BlockId`].
    ///
    /// # Returns
    /// Cloned [`HlInst`] vector in block execution order.
    #[must_use]
    pub fn collect_block_insts(&self, block_id: BlockId) -> Vec<HlInst> {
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

    /// Applies `f` in-place to a verified [`HlBlock`].
    ///
    /// # Arguments
    /// * `block_id` - Verified [`BlockId`].
    /// * `f` - In-place block mutator closure.
    pub fn update_block<F: FnOnce(&mut HlBlock)>(&mut self, block_id: BlockId, f: F) {
        let _ = self.blocks.get_mut(block_id.zero_index()).map(f);
    }

    /// Applies `f` in-place to a verified [`HlInst`].
    ///
    /// # Arguments
    /// * `inst_id` - Verified [`InstId`].
    /// * `f` - In-place instruction mutator closure.
    pub fn update_inst<F: FnOnce(&mut HlInst)>(&mut self, inst_id: InstId, f: F) {
        let _ = self.insts.get_mut(inst_id.zero_index()).map(f);
    }

    /// Applies `f` in-place to a pre-allocated [`HlFunc`].
    ///
    /// # Arguments
    /// * `func_id` - Pre-allocated [`FuncId`].
    /// * `f` - In-place function mutator closure.
    pub fn update_func<F: FnOnce(&mut HlFunc)>(&mut self, func_id: FuncId, f: F) {
        let _ = self.funcs.get_mut(func_id.zero_index()).map(f);
    }
}
