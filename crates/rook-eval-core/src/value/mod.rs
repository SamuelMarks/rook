// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Runtime `RVal`, Copy-On-Modify (`COW`) boxes, and control-flow transfers (`rook-eval-core::value`).
//!
//! Uses `std::rc::Rc` reference counting so `Rc::strong_count == 1` enables zero-copy in-place
//! updates (`0` COW copies) while `strong_count > 1` triggers exact Copy-On-Modify cloning.

/// Constructors, type introspection, and Copy-On-Modify mutators on [`RVal`].
///
pub mod rval_methods;

use crate::core_types::FfiExtPtrObj;
use crate::fast_ir::{BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan};
use crate::ports::{ClosureCompileReq, default_domain_ports};
use crate::vm::EnvGenId;
use rook_core::{RComplex, RDouble, RInteger, RLogical, WeakRefId};
use rook_error::{RookError, RookResult};
use rook_rt_core::{CompactSeqDesc, VecData, VecElemKind, VecFlags, VecHeader};
use rook_rt_ffi::AltRepVector;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Constructs a runtime [`RookError::Runtime`] without source span context.
///
/// # Arguments
/// * `message` - Human-readable R runtime error message.
///
/// # Returns
/// [`RookError::Runtime`].
#[must_use]
pub fn rt_err(message: impl Into<String>) -> RookError {
    RookError::Runtime {
        message: message.into(),
        span: None,
    }
}

/// Per-dimension optional character name vectors (`dimnames(x)`).
pub type DimNamesList = Vec<Option<Vec<Option<String>>>>;

/// Canonical R object attributes attached to vectors, lists, and language calls.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RAttrs {
    /// Element names (`names(x)`), where `None` inside the vector represents `NA_character_`.
    pub names: Option<Vec<Option<String>>>,
    /// Multi-dimensional extents (`dim(x)`).
    pub dim: Option<Vec<usize>>,
    /// Per-dimension name vectors (`dimnames(x)`).
    pub dimnames: Option<DimNamesList>,
    /// Explicit S3 `oldClass(x)` vector (`class` attribute).
    pub class: Option<Vec<String>>,
    /// Arbitrary user-defined attributes (`attr(x, key)`).
    pub custom: BTreeMap<String, RVal>,
}

impl RAttrs {
    /// Returns `true` when every attribute slot (`names`, `dim`, `dimnames`, `class`, `custom`) is empty.
    ///
    /// # Returns
    /// `true` iff no attributes are set.
    #[must_use]
    pub const fn is_completely_empty(&self) -> bool {
        self.names.is_none()
            && self.dim.is_none()
            && self.dimnames.is_none()
            && self.class.is_none()
            && self.custom.is_empty()
    }
}

/// Homogeneous typed payload of an R atomic vector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AtomicStorage {
    /// Raw byte vector (`typeof == "raw"`).
    Raw(
        /// Contiguous raw bytes.
        Vec<u8>,
    ),
    /// Three-valued logical vector (`typeof == "logical"`).
    Logical(
        /// Contiguous [`RLogical`] elements.
        Vec<RLogical>,
    ),
    /// Checked 32-bit integer vector (`typeof == "integer"`).
    Integer(
        /// Contiguous [`RInteger`] elements.
        Vec<RInteger>,
    ),
    /// IEEE-754 double vector (`typeof == "double"`).
    Double(
        /// Contiguous [`RDouble`] elements.
        Vec<RDouble>,
    ),
    /// Complex pair vector (`typeof == "complex"`).
    Complex(
        /// Contiguous [`RComplex`] elements.
        Vec<RComplex>,
    ),
    /// UTF-8 character vector (`typeof == "character"`, `None` == `NA_character_`).
    Character(
        /// Contiguous optional string elements.
        Vec<Option<String>>,
    ),
}

impl AtomicStorage {
    /// Returns the number of elements in this atomic vector payload.
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub const fn len(&self) -> usize {
        match self {
            Self::Raw(v) => v.len(),
            Self::Logical(v) => v.len(),
            Self::Integer(v) => v.len(),
            Self::Double(v) => v.len(),
            Self::Complex(v) => v.len(),
            Self::Character(v) => v.len(),
        }
    }

    /// Returns `true` iff `self.len() == 0`.
    ///
    /// # Returns
    /// `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the R `typeof(x)` string for this atomic storage kind.
    ///
    /// # Returns
    /// Static R type name (`"raw"`, `"logical"`, `"integer"`, `"double"`, `"complex"`, `"character"`).
    #[must_use]
    pub const fn typeof_str(&self) -> &'static str {
        match self {
            Self::Raw(_) => "raw",
            Self::Logical(_) => "logical",
            Self::Integer(_) => "integer",
            Self::Double(_) => "double",
            Self::Complex(_) => "complex",
            Self::Character(_) => "character",
        }
    }
}

/// Reference-counted (`COW`) atomic vector pairing [`AtomicStorage`] with [`RAttrs`] and `no_na` flag.
#[derive(Debug, Clone)]
pub struct VecBox {
    /// Typed element buffer.
    pub storage: AtomicStorage,
    /// Object attributes.
    pub attrs: RAttrs,
    /// Cached guarantee that a `Double` buffer contains zero `NA_real_` (`1954`) lanes,
    /// synchronized with [`VecFlags::no_na`].
    pub all_finite_or_no_na: bool,
}

impl PartialEq for VecBox {
    /// Compares `storage` and `attrs`, ignoring the cached `all_finite_or_no_na` fast-path hint.
    ///
    /// # Arguments
    /// * `other` - Right-hand [`VecBox`].
    ///
    /// # Returns
    /// `true` iff `storage` and `attrs` are equal.
    fn eq(&self, other: &Self) -> bool {
        self.storage == other.storage && self.attrs == other.attrs
    }
}

impl VecBox {
    /// Constructs a [`VecBox`] with `all_finite_or_no_na = false`.
    ///
    /// # Arguments
    /// * `storage` - Atomic element payload.
    /// * `attrs` - Object attributes.
    ///
    /// # Returns
    /// Initialized [`VecBox`].
    #[must_use]
    pub const fn new(storage: AtomicStorage, attrs: RAttrs) -> Self {
        Self {
            storage,
            attrs,
            all_finite_or_no_na: false,
        }
    }

    /// Constructs a [`VecBox`] with an explicit `all_finite_or_no_na` invariant flag.
    ///
    /// # Arguments
    /// * `storage` - Atomic element payload.
    /// * `attrs` - Object attributes.
    /// * `all_finite_or_no_na` - Whether `storage` is proven free of `NA_real_` (`1954`).
    ///
    /// # Returns
    /// Initialized [`VecBox`].
    #[must_use]
    pub const fn with_no_na(
        storage: AtomicStorage,
        attrs: RAttrs,
        all_finite_or_no_na: bool,
    ) -> Self {
        Self {
            storage,
            attrs,
            all_finite_or_no_na,
        }
    }

    /// Synchronizes `self.all_finite_or_no_na` and `self.attrs.class.is_some()` into a [`VecHeader`].
    ///
    /// # Arguments
    /// * `header` - Mutable `#[repr(C)]` [`VecHeader`] descriptor.
    pub const fn sync_vec_header(&self, header: &mut VecHeader) {
        header.flags = VecFlags::new(self.all_finite_or_no_na, self.attrs.class.is_some());
    }
}

/// Reference-counted (`COW`) generic vector (`list`), `pairlist`, or `expression` vector.
#[derive(Debug, Clone, PartialEq)]
pub struct ListBox {
    /// Heterogeneous element slots.
    pub elems: Vec<RVal>,
    /// `true` when representing an R dotted `pairlist`.
    pub is_pairlist: bool,
    /// `true` when representing an R `expression(...)` vector.
    pub is_expr_vec: bool,
    /// Object attributes.
    pub attrs: RAttrs,
}

/// Reference-counted (`COW`) homoiconic R language call object (`typeof == "language"`).
#[derive(Debug, Clone, PartialEq)]
pub struct LangCall {
    /// Callee head (`Symbol` or arbitrary callable expression).
    pub head: RVal,
    /// Ordered `(optional_tag, argument_expr)` pairs.
    pub args: Vec<(Option<String>, RVal)>,
    /// Optional language object attributes.
    pub attrs: RAttrs,
}

/// Formal parameter specification inside an R [`ClosureVal`].
#[derive(Debug, Clone, PartialEq)]
pub struct FormalSpec {
    /// Parameter name (`"..."` when `is_dots` is `true`).
    pub name: String,
    /// Optional default value expression (`None` when parameter has no default).
    pub default_expr: Option<RVal>,
    /// `true` iff this parameter is variadic `...`.
    pub is_dots: bool,
}

/// Reference-counted R lexical closure (`typeof == "closure"`).
#[derive(Debug, Clone, PartialEq)]
pub struct ClosureVal {
    /// Monotonic closure identity handle for `identical(f, g)` checks.
    pub id: u32,
    /// Ordered formal parameter list.
    pub params: Vec<FormalSpec>,
    /// Unevaluated homoiconic body expression.
    pub body: RVal,
    /// Enclosing lexical environment arena identifier.
    pub env_id: u32,
    /// Static NSE/introspection purity classification enabling zero-promise eager actual binding.
    pub purity_tier: ClosurePurityTier,
    /// Optional ahead-of-time compiled flat register bytecode plan (`None` when NSE/dynamic).
    pub fast_plan: Option<Rc<CompiledClosurePlan>>,
    /// Optional closure attributes (e.g. `srcref` attached under `options(keep.source = TRUE)`).
    pub attrs: RAttrs,
}

impl ClosureVal {
    /// Constructs a [`ClosureVal`], classifies its [`ClosurePurityTier`], and compiles its
    /// [`CompiledClosurePlan`] across `.GlobalEnv` or lexical enclosing environments.
    ///
    /// # Arguments
    /// * `id` - Monotonic closure identifier.
    /// * `params` - Ordered formal parameter specifications.
    /// * `body` - Unevaluated homoiconic body expression.
    /// * `env_id` - Enclosing lexical environment id.
    /// * `epoch` - Current [`BaseGuardEpoch`].
    ///
    /// # Returns
    /// Initialized [`ClosureVal`].
    #[must_use]
    pub fn new(
        id: u32,
        params: Vec<FormalSpec>,
        body: RVal,
        env_id: u32,
        epoch: BaseGuardEpoch,
    ) -> Self {
        Self::new_with_upvalues(id, params, body, EnvGenId::new(env_id, 0), epoch, &[])
    }

    /// Constructs a [`ClosureVal`] with generational [`EnvGenId`] provenance and pre-resolved
    /// lexical upvalue environment handles.
    ///
    /// # Arguments
    /// * `id` - Monotonic closure identifier.
    /// * `params` - Ordered formal parameter specifications.
    /// * `body` - Unevaluated homoiconic body expression.
    /// * `enclosing_env` - Generational [`EnvGenId`] of the defining lexical scope.
    /// * `epoch` - Current [`BaseGuardEpoch`].
    /// * `upvalue_envs` - Pre-resolved `(symbol_name, owning_env_gen)` pairs for captured upvalues.
    ///
    /// # Returns
    /// Initialized [`ClosureVal`].
    #[must_use]
    pub fn new_with_upvalues(
        id: u32,
        params: Vec<FormalSpec>,
        body: RVal,
        enclosing_env: EnvGenId,
        epoch: BaseGuardEpoch,
        upvalue_envs: &[(String, EnvGenId)],
    ) -> Self {
        let fast = default_domain_ports().fast;
        let purity_tier = fast.classify_closure_purity(&params, &body);
        let fast_plan = if purity_tier == ClosurePurityTier::EligibleFastPlan {
            fast.compile_closure_plan_for_env(ClosureCompileReq {
                params: &params,
                body: &body,
                epoch,
                enclosing_env,
                upvalue_envs,
            })
        } else {
            None
        };
        Self {
            id,
            params,
            body,
            env_id: enclosing_env.slot,
            purity_tier,
            fast_plan,
            attrs: RAttrs::default(),
        }
    }
}

/// Reference-counted (`COW` / materialize-on-write) extensible [`AltRepVector`] pairing virtual
/// backing storage with [`RAttrs`].
#[derive(Debug, Clone)]
pub struct AltRepBox {
    /// Strongly-typed `AltRep` virtual vector instance.
    pub vec: AltRepVector,
    /// Attached R object attributes.
    pub attrs: RAttrs,
}

impl AltRepBox {
    /// Constructs a new unattributed [`AltRepBox`] wrapping `vec`.
    ///
    /// # Arguments
    /// * `vec` - Instantiated [`AltRepVector`].
    ///
    /// # Returns
    /// Initialized [`AltRepBox`].
    #[must_use]
    pub fn new(vec: AltRepVector) -> Self {
        Self {
            vec,
            attrs: RAttrs::default(),
        }
    }

    /// Materializes `self.vec` into eager [`AtomicStorage`].
    ///
    /// # Returns
    /// Materialized [`AtomicStorage`].
    ///
    /// # Errors
    /// Propagates materialization limit or unsupported element kind errors.
    pub fn materialize_storage(&self) -> RookResult<AtomicStorage> {
        if self.vec.elem_kind() == VecElemKind::Character {
            return Ok(AtomicStorage::Character(self.vec.materialize_strings()?));
        }
        match self.vec.backing.materialize()? {
            VecData::Logical(v) => Ok(AtomicStorage::Logical(v)),
            VecData::Int(v) => Ok(AtomicStorage::Integer(v)),
            VecData::Double(v) => Ok(AtomicStorage::Double(v)),
            VecData::Complex(v) => Ok(AtomicStorage::Complex(v)),
            VecData::Raw(v) => Ok(AtomicStorage::Raw(
                v.into_iter().map(rook_core::RRaw::byte).collect(),
            )),
            VecData::Character(_) | VecData::List(_) => Err(rt_err(
                "AltRep backing cannot materialize to atomic storage",
            )),
        }
    }
}

impl PartialEq for AltRepBox {
    /// Compares `instance_id` and `attrs`, falling back to materialized element comparison.
    ///
    /// # Arguments
    /// * `other` - Right-hand [`AltRepBox`].
    ///
    /// # Returns
    /// `true` when equivalent.
    fn eq(&self, other: &Self) -> bool {
        if self.attrs != other.attrs
            || self.vec.elem_kind() != other.vec.elem_kind()
            || self.vec.len() != other.vec.len()
        {
            return false;
        }
        if self.vec.instance_id == other.vec.instance_id {
            return true;
        }
        match (self.materialize_storage(), other.materialize_storage()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}

/// Reference-counted foreign `externalptr` object (`typeof == "externalptr"`).
#[derive(Debug, Clone)]
pub struct ExtPtrBox {
    /// One-based session external pointer identifier in [`crate::core_types::FfiExtPtrTable`].
    pub id: u32,
    /// Shared interior-mutable address, tag, protected value, and C finalizer state (`None` when dangling).
    pub obj: Option<Rc<FfiExtPtrObj>>,
    /// Optional attributes attached to this external pointer.
    pub attrs: RAttrs,
}

impl ExtPtrBox {
    /// Constructs a live [`ExtPtrBox`] backed by `obj`.
    ///
    /// # Arguments
    /// * `id` - One-based session identifier.
    /// * `obj` - Shared [`FfiExtPtrObj`].
    ///
    /// # Returns
    /// Initialized [`ExtPtrBox`].
    #[must_use]
    pub fn new(id: u32, obj: Rc<FfiExtPtrObj>) -> Self {
        Self {
            id,
            obj: Some(obj),
            attrs: RAttrs::default(),
        }
    }

    /// Constructs an unattached [`ExtPtrBox`] carrying only `id`.
    ///
    /// # Arguments
    /// * `id` - One-based session identifier.
    ///
    /// # Returns
    /// Dangling [`ExtPtrBox`].
    #[must_use]
    pub fn dangling(id: u32) -> Self {
        Self {
            id,
            obj: None,
            attrs: RAttrs::default(),
        }
    }

    /// Reads the current raw pointer address (`0` when null, cleared, or dangling).
    ///
    /// # Returns
    /// Raw pointer address as `usize`.
    #[must_use]
    pub fn raw_addr(&self) -> usize {
        self.obj.as_ref().map_or(0, |o| o.state.borrow().addr)
    }
}

impl PartialEq for ExtPtrBox {
    /// Compares external pointer identity `id` and `attrs`.
    ///
    /// # Arguments
    /// * `other` - Right-hand [`ExtPtrBox`].
    ///
    /// # Returns
    /// `true` iff `self.id == other.id && self.attrs == other.attrs`.
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.attrs == other.attrs
    }
}

/// Reference-counted S4 formal instance (`isS4(x) == TRUE`).
#[derive(Debug, Clone, PartialEq)]
pub struct S4Box {
    /// Concrete S4 class name.
    pub class_name: String,
    /// Named slot values (`slot(x, name)` / `x@name`).
    pub slots: BTreeMap<String, RVal>,
}

/// Element storage mode of a zero-allocation [`RVal::CompactSeq`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactSeqMode {
    /// 32-bit R `integer` mode (`typeof == "integer"`).
    Integer,
    /// Coerced IEEE-754 R `double` mode (`typeof == "double"`, e.g. `as.numeric(a:b)`).
    Double,
}

/// Materializes a [`CompactSeqDesc`] into dense [`AtomicStorage`] matching `mode`.
///
/// # Arguments
/// * `seq` - Compact arithmetic sequence descriptor.
/// * `mode` - Target [`CompactSeqMode`] (`Integer` or `Double`).
///
/// # Returns
/// Materialized [`AtomicStorage::Integer`] or [`AtomicStorage::Double`].
///
/// # Errors
/// Returns [`RookError::Runtime`] if the sequence exceeds materialization bounds.
pub fn materialize_compact_storage(
    seq: &CompactSeqDesc,
    mode: CompactSeqMode,
) -> RookResult<AtomicStorage> {
    match mode {
        CompactSeqMode::Integer => seq
            .materialize_i32()
            .map(AtomicStorage::Integer)
            .ok_or_else(|| rt_err("sequence too long to materialize")),
        CompactSeqMode::Double => seq.materialize_f64().map(AtomicStorage::Double),
    }
}

/// Unified R 4.x runtime value (`SEXP` equivalent with zero `unsafe` pointer casts).
#[derive(Debug, Clone, PartialEq)]
pub enum RVal {
    /// `NULL` (`typeof == "NULL"`).
    Null,
    /// Missing call/formal argument token (`quote(expr = )`).
    MissingArg,
    /// Interned/named language symbol (`typeof == "symbol"`).
    Symbol(
        /// Symbol text.
        String,
    ),
    /// Copy-On-Modify atomic vector (`raw`, `logical`, `integer`, `double`, `complex`, `character`).
    Atomic(
        /// Shared/unique atomic vector allocation.
        Rc<VecBox>,
    ),
    /// `O(1)` compact arithmetic sequence (`1L:1000000000L` or `as.numeric(1L:100000000L)`).
    CompactSeq(
        /// Arithmetic progression descriptor.
        CompactSeqDesc,
        /// Logical element storage mode (`Integer` vs `Double`).
        CompactSeqMode,
        /// Optional attributes (`names`, `dim`, `class`, etc.).
        Rc<RAttrs>,
    ),
    /// Extensible deferred/virtual `AltRep` vector (`ConstantRep`, `DeferredCoerce`, `SliceView`, or custom).
    AltRep(
        /// Shared/unique virtual vector allocation.
        Rc<AltRepBox>,
    ),
    /// Copy-On-Modify `list`, `pairlist`, or `expression` vector.
    List(
        /// Shared/unique generic vector allocation.
        Rc<ListBox>,
    ),
    /// Copy-On-Modify homoiconic language call (`typeof == "language"`).
    Call(
        /// Shared/unique call node allocation.
        Rc<LangCall>,
    ),
    /// Lexical closure (`typeof == "closure"`).
    Closure(
        /// Shared closure definition.
        Rc<ClosureVal>,
    ),
    /// Built-in primitive or base function (`typeof == "builtin"` / `"closure"`).
    Builtin(
        /// Canonical builtin function name.
        String,
    ),
    /// Mutable lexical environment reference (`typeof == "environment"`).
    Env(
        /// Environment slot index in `Vm::envs`.
        u32,
    ),
    /// S4 formal class instance (`typeof == "S4"`).
    S4(
        /// Shared/unique S4 instance allocation.
        Rc<S4Box>,
    ),
    /// Foreign `externalptr` object (`typeof == "externalptr"`).
    ExternalPtr(
        /// Shared external pointer box.
        Rc<ExtPtrBox>,
    ),
    /// Garbage-collector weak reference (`typeof == "weakref"`).
    WeakRef(
        /// Session [`WeakRefId`] handle.
        WeakRefId,
    ),
}

/// Evaluated value paired with R's visibility flag (`withVisible`).
#[derive(Debug, Clone, PartialEq)]
pub struct EvalOutput {
    /// Resulting R value.
    pub value: RVal,
    /// `true` when top-level evaluation should auto-`print(value)`.
    pub visible: bool,
}

impl EvalOutput {
    /// Constructs a visible [`EvalOutput`].
    ///
    /// # Arguments
    /// * `value` - Evaluated [`RVal`].
    ///
    /// # Returns
    /// Visible [`EvalOutput`].
    #[must_use]
    pub const fn vis(value: RVal) -> Self {
        Self {
            value,
            visible: true,
        }
    }

    /// Constructs an invisible [`EvalOutput`].
    ///
    /// # Arguments
    /// * `value` - Evaluated [`RVal`].
    ///
    /// # Returns
    /// Invisible [`EvalOutput`].
    #[must_use]
    pub const fn invis(value: RVal) -> Self {
        Self {
            value,
            visible: false,
        }
    }
}

/// Strongly-typed validated callable target for R 4.4-4.6 `Tailcall(FUN, ...)`.
#[derive(Debug, Clone)]
pub enum TailCallTarget {
    /// Lexical R closure (`typeof == "closure"`).
    Closure(
        /// Target closure handle.
        Rc<ClosureVal>,
    ),
    /// Built-in R primitive (`typeof == "builtin"`).
    Builtin(
        /// Built-in primitive name.
        String,
    ),
}

/// Bounce-free R 4.4-4.6 `Tailcall(FUN, ...)` payload pairing a validated [`TailCallTarget`]
/// with its GC-rootable [`RVal`] representation and evaluated argument list.
#[derive(Debug, Clone)]
pub struct ValidatedTailCall {
    /// Strongly-typed target callable variant.
    pub target: TailCallTarget,
    /// GC-rootable [`RVal`] representation of `target`.
    pub callee_rval: RVal,
    /// Evaluated `(optional_tag, RVal)` arguments forwarded into `target`.
    pub args: Vec<(Option<String>, RVal)>,
}

/// Structured unwind-safe non-local control flow (without C `longjmp`).
#[derive(Debug)]
pub enum EvalFlow {
    /// Early function `return(val)` targeting frame `frame_depth`.
    Return(
        /// Return value and visibility.
        EvalOutput,
    ),
    /// Bounce-free R 4.4-4.6 `Tailcall(FUN, ...)` frame replacement request.
    TailCall(
        /// Validated tail-call target and arguments.
        ValidatedTailCall,
    ),
    /// Loop `break`.
    Break,
    /// Loop `next`.
    Next,
    /// Exiting `tryCatch` handler transfer targeting `handler_id`.
    ExitingCatch {
        /// Target `tryCatch` handler slot identifier.
        handler_id: u32,
        /// Matched handler function value.
        handler_fn: RVal,
        /// Condition object passed to `handler_fn`.
        condition: RVal,
    },
    /// `invokeRestart(name, ...)` transfer targeting `restart_id`.
    RestartJump {
        /// Target `withRestarts` entry identifier.
        restart_id: u32,
        /// Evaluated restart arguments.
        args: Vec<RVal>,
    },
    /// `Q` inside `browser()` / `recover()`: abort execution cleanly back to the top-level prompt.
    AbortToTopLevel,
    /// Uncaught runtime error.
    Error(
        /// Underlying [`RookError`].
        RookError,
    ),
}

impl From<RookError> for EvalFlow {
    /// Wraps a [`RookError`] into [`EvalFlow::Error`].
    ///
    /// # Arguments
    /// * `err` - Originating [`RookError`].
    ///
    /// # Returns
    /// [`EvalFlow::Error`].
    fn from(err: RookError) -> Self {
        Self::Error(err)
    }
}

/// Internal evaluator result type distinguishing normal [`EvalOutput`] from [`EvalFlow`] transfers.
pub type FlowResult<T = EvalOutput> = core::result::Result<T, EvalFlow>;
