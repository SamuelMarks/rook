// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed R 4.x runtime values, Copy-On-Modify (`COW`) boxes, and control-flow transfers (`rook-eval::value`).
//!
//! Uses `std::rc::Rc` reference counting so `Rc::strong_count == 1` enables zero-copy in-place
//! updates (`0` COW copies) while `strong_count > 1` triggers exact Copy-On-Modify cloning.

use crate::fast_plan::{
    BaseGuardEpoch, ClosurePurityTier, CompiledClosurePlan, classify_closure_purity,
    compile_closure_plan_for_env,
};
use crate::vm::EnvGenId;
use rook_core::{RComplex, RDouble, RInteger, RLogical, WeakRefId};
use rook_error::{RookError, RookResult};
use rook_rt::{AltRepVector, CompactSeqDesc, VecData, VecElemKind};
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
    pub fn is_completely_empty(&self) -> bool {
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
    /// synchronized with [`rook_rt::VecFlags::no_na`].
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

    /// Synchronizes `self.all_finite_or_no_na` and `!self.attrs.class.is_none()` into a runtime [`rook_rt::VecHeader`].
    ///
    /// # Arguments
    /// * `header` - Mutable `#[repr(C)]` [`rook_rt::VecHeader`] descriptor.
    pub const fn sync_vec_header(&self, header: &mut rook_rt::VecHeader) {
        header.flags = rook_rt::VecFlags::new(self.all_finite_or_no_na, self.attrs.class.is_some());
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
    /// [`CompiledClosurePlan`] across both `.GlobalEnv` and lexical enclosing environments.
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
        let purity_tier = classify_closure_purity(&params, &body);
        let fast_plan = if purity_tier == ClosurePurityTier::EligibleFastPlan {
            compile_closure_plan_for_env(&params, &body, epoch, enclosing_env, upvalue_envs)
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
    /// Compares `instance_id` and `attrs`, falling back to structural type/length/materialized comparison.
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
    /// One-based session external pointer identifier in [`crate::ffi_eval::FfiExtPtrTable`].
    pub id: u32,
    /// Shared interior-mutable address, tag, protected value, and C finalizer state (`None` when dangling).
    pub obj: Option<Rc<crate::ffi_eval::FfiExtPtrObj>>,
    /// Optional attributes attached to this external pointer.
    pub attrs: RAttrs,
}

impl ExtPtrBox {
    /// Constructs a live [`ExtPtrBox`] backed by `obj`.
    ///
    /// # Arguments
    /// * `id` - One-based session identifier.
    /// * `obj` - Shared [`crate::ffi_eval::FfiExtPtrObj`].
    ///
    /// # Returns
    /// Initialized [`ExtPtrBox`].
    #[must_use]
    pub fn new(id: u32, obj: Rc<crate::ffi_eval::FfiExtPtrObj>) -> Self {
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

impl RVal {
    /// Constructs a 1-element unattributed logical vector.
    ///
    /// # Arguments
    /// * `v` - [`RLogical`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_lgl(v: RLogical) -> Self {
        Self::lgl_vec(vec![v])
    }

    /// Constructs a 1-element unattributed boolean logical vector.
    ///
    /// # Arguments
    /// * `b` - Rust boolean.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_bool(b: bool) -> Self {
        Self::scalar_lgl(RLogical::from_bool(b))
    }

    /// Constructs a 1-element unattributed integer vector.
    ///
    /// # Arguments
    /// * `v` - [`RInteger`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_int(v: RInteger) -> Self {
        Self::int_vec(vec![v])
    }

    /// Constructs a 1-element unattributed double vector.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_dbl(v: RDouble) -> Self {
        Self::dbl_vec_with_no_na(vec![v], !v.is_na_real())
    }

    /// Constructs a 1-element unattributed complex vector.
    ///
    /// # Arguments
    /// * `v` - [`RComplex`] scalar.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_cplx(v: RComplex) -> Self {
        Self::cplx_vec(vec![v])
    }

    /// Constructs a 1-element unattributed character vector (`Some(s)` or `None` for `NA_character_`).
    ///
    /// # Arguments
    /// * `v` - Optional string value.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_chr(v: Option<String>) -> Self {
        Self::chr_vec(vec![v])
    }

    /// Constructs a 1-element unattributed non-`NA` character string vector.
    ///
    /// # Arguments
    /// * `s` - UTF-8 string value.
    ///
    /// # Returns
    /// Scalar [`RVal::Atomic`].
    #[must_use]
    pub fn scalar_str(s: impl Into<String>) -> Self {
        Self::scalar_chr(Some(s.into()))
    }

    /// Constructs an unattributed raw byte vector.
    ///
    /// # Arguments
    /// * `v` - Raw bytes.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Raw`].
    #[must_use]
    pub fn raw_vec(v: Vec<u8>) -> Self {
        Self::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Raw(v),
            RAttrs::default(),
            true,
        )))
    }

    /// Constructs an unattributed logical vector.
    ///
    /// # Arguments
    /// * `v` - [`RLogical`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Logical`].
    #[must_use]
    pub fn lgl_vec(v: Vec<RLogical>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Logical(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed integer vector.
    ///
    /// # Arguments
    /// * `v` - [`RInteger`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Integer`].
    #[must_use]
    pub fn int_vec(v: Vec<RInteger>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Integer(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed double vector.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Double`].
    #[must_use]
    pub fn dbl_vec(v: Vec<RDouble>) -> Self {
        let no_na = v.len() <= 8 && v.iter().all(|d| !d.is_na_real());
        Self::dbl_vec_with_no_na(v, no_na)
    }

    /// Constructs an unattributed `double` vector proven free of `NA_real_` (`1954`) lanes.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] elements proven free of `NA_real_`.
    ///
    /// # Returns
    /// [`RVal::Atomic`] with `all_finite_or_no_na = true`.
    #[must_use]
    pub fn dbl_vec_no_na(v: Vec<RDouble>) -> Self {
        Self::dbl_vec_with_no_na(v, true)
    }

    /// Constructs an unattributed `double` vector with an explicit `no_na` invariant flag.
    ///
    /// # Arguments
    /// * `v` - [`RDouble`] elements.
    /// * `no_na` - Whether `v` is proven free of `NA_real_` (`1954`).
    ///
    /// # Returns
    /// [`RVal::Atomic`].
    #[must_use]
    pub fn dbl_vec_with_no_na(v: Vec<RDouble>, no_na: bool) -> Self {
        Self::Atomic(Rc::new(VecBox::with_no_na(
            AtomicStorage::Double(v),
            RAttrs::default(),
            no_na,
        )))
    }

    /// Returns `true` when `self` is an `AtomicStorage::Double` (or `CompactSeq(Double)`) proven free of `NA_real_`.
    ///
    /// # Returns
    /// `true` when `NA_real_` (`1954`) cannot appear in `self`.
    #[must_use]
    pub fn is_no_na_dbl(&self) -> bool {
        match self {
            Self::Atomic(vb) => {
                matches!(vb.storage, AtomicStorage::Double(_)) && vb.all_finite_or_no_na
            }
            Self::CompactSeq(_, CompactSeqMode::Double, _) => true,
            Self::AltRep(ab) => {
                ab.vec.elem_kind() == VecElemKind::Double && ab.vec.backing.is_known_no_na()
            }
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::CompactSeq(_, CompactSeqMode::Integer, _)
            | Self::List(_)
            | Self::Call(_)
            | Self::Closure(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::ExternalPtr(_)
            | Self::WeakRef(_) => false,
        }
    }

    /// Constructs an unattributed complex vector.
    ///
    /// # Arguments
    /// * `v` - [`RComplex`] elements.
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Complex`].
    #[must_use]
    pub fn cplx_vec(v: Vec<RComplex>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Complex(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed character vector.
    ///
    /// # Arguments
    /// * `v` - Optional string elements (`None` == `NA_character_`).
    ///
    /// # Returns
    /// [`RVal::Atomic`] wrapping [`AtomicStorage::Character`].
    #[must_use]
    pub fn chr_vec(v: Vec<Option<String>>) -> Self {
        Self::Atomic(Rc::new(VecBox::new(
            AtomicStorage::Character(v),
            RAttrs::default(),
        )))
    }

    /// Constructs an unattributed generic `list` (or named `list` when `names` is `Some`).
    ///
    /// # Arguments
    /// * `elems` - List elements.
    /// * `names` - Optional element names.
    ///
    /// # Returns
    /// [`RVal::List`].
    #[must_use]
    pub fn list_with_names(elems: Vec<Self>, names: Option<Vec<Option<String>>>) -> Self {
        Self::List(Rc::new(ListBox {
            elems,
            is_pairlist: false,
            is_expr_vec: false,
            attrs: RAttrs {
                names,
                ..RAttrs::default()
            },
        }))
    }

    /// Constructs a homoiconic language [`RVal::Call`] node.
    ///
    /// # Arguments
    /// * `head` - Callee expression (`RVal::Symbol` or callable).
    /// * `args` - Ordered `(optional_tag, arg_expr)` pairs.
    ///
    /// # Returns
    /// [`RVal::Call`].
    #[must_use]
    pub fn make_call(head: Self, args: Vec<(Option<String>, Self)>) -> Self {
        Self::Call(Rc::new(LangCall {
            head,
            args,
            attrs: RAttrs::default(),
        }))
    }

    /// Returns R's `typeof(self)` string.
    ///
    /// # Returns
    /// Canonical R internal storage type string.
    #[must_use]
    pub fn typeof_str(&self) -> &'static str {
        match self {
            Self::Null => "NULL",
            Self::MissingArg | Self::Symbol(_) => "symbol",
            Self::Atomic(vb) => vb.storage.typeof_str(),
            Self::CompactSeq(_, CompactSeqMode::Integer, _) => "integer",
            Self::CompactSeq(_, CompactSeqMode::Double, _) => "double",
            Self::AltRep(ab) => ab.vec.typeof_str(),
            Self::List(lb) => {
                if lb.is_expr_vec {
                    "expression"
                } else if lb.is_pairlist {
                    "pairlist"
                } else {
                    "list"
                }
            }
            Self::Call(_) => "language",
            Self::Closure(_) | Self::Builtin(_) => "closure",
            Self::Env(_) => "environment",
            Self::S4(_) => "S4",
            Self::ExternalPtr(_) => "externalptr",
            Self::WeakRef(_) => "weakref",
        }
    }

    /// Returns the element count (`length(self)`) in `O(1)` time (supporting 64-bit compact ranges).
    ///
    /// # Returns
    /// Logical element length (`u64`).
    #[must_use]
    pub fn r_len_u64(&self) -> u64 {
        match self {
            Self::Null | Self::ExternalPtr(_) | Self::WeakRef(_) => 0,
            Self::S4(_) if crate::linalg_sparse_builtins::is_sparse_s4(self) => {
                crate::linalg_sparse_builtins::sparse_length_u64(self)
            }
            Self::MissingArg
            | Self::Symbol(_)
            | Self::Closure(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_) => 1,
            Self::Atomic(vb) => u64::try_from(vb.storage.len()).unwrap_or(u64::MAX),
            Self::CompactSeq(seq, ..) => seq.len(),
            Self::AltRep(ab) => ab.vec.len(),
            Self::List(lb) => u64::try_from(lb.elems.len()).unwrap_or(u64::MAX),
            Self::Call(lc) => u64::try_from(lc.args.len()).unwrap_or(0).saturating_add(1),
        }
    }

    /// Returns `&RAttrs` attached to this value, if any.
    ///
    /// # Returns
    /// Optional reference to [`RAttrs`].
    #[must_use]
    pub fn attrs(&self) -> Option<&RAttrs> {
        match self {
            Self::Atomic(vb) => Some(&vb.attrs),
            Self::CompactSeq(_, _, a) => Some(a.as_ref()),
            Self::AltRep(ab) => Some(&ab.attrs),
            Self::List(lb) => Some(&lb.attrs),
            Self::Call(lc) => Some(&lc.attrs),
            Self::Closure(cl) => Some(&cl.attrs),
            Self::ExternalPtr(ep) => Some(&ep.attrs),
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::WeakRef(_) => None,
        }
    }

    /// Returns `true` when R's `is.object(self)` bit holds (explicit S3 `class` attr or S4 object).
    ///
    /// # Returns
    /// `true` iff `oldClass(self)` is non-empty or `self` is [`RVal::S4`].
    #[must_use]
    pub fn is_object(&self) -> bool {
        if matches!(self, Self::S4(_)) {
            return true;
        }
        self.attrs()
            .and_then(|a| a.class.as_ref())
            .is_some_and(|c| !c.is_empty())
    }

    /// Returns the heap allocation identity address for `tracemem()` / `Rprofmem()`, or `None` for
    /// non-traceable immediates (`NULL`, `Symbol`, `Builtin`, `Env`, `MissingArg`, `WeakRef`).
    ///
    /// # Returns
    /// `Some(addr)` for `Rc`-backed COW containers, otherwise `None`.
    #[must_use]
    pub fn tracemem_addr(&self) -> Option<usize> {
        match self {
            Self::Atomic(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::CompactSeq(_, _, rc) => Some(Rc::as_ptr(rc).addr()),
            Self::AltRep(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::List(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::Call(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::Closure(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::S4(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::ExternalPtr(rc) => Some(Rc::as_ptr(rc).addr()),
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::WeakRef(_) => None,
        }
    }

    /// Estimates the heap allocation footprint in bytes of a newly materialized or COW-cloned [`RVal`].
    ///
    /// # Returns
    /// Estimated byte size (`0` for non-heap immediates).
    #[must_use]
    pub fn estimated_alloc_bytes(&self) -> u64 {
        match self {
            Self::Atomic(vb) => {
                let payload = match &vb.storage {
                    AtomicStorage::Raw(v) => v.len(),
                    AtomicStorage::Logical(v) => v.len(),
                    AtomicStorage::Integer(v) => v.len().saturating_mul(4),
                    AtomicStorage::Double(v) => v.len().saturating_mul(8),
                    AtomicStorage::Complex(v) => v.len().saturating_mul(16),
                    AtomicStorage::Character(v) => v
                        .iter()
                        .map(|o| o.as_ref().map_or(16, |s| s.len().saturating_add(24)))
                        .fold(0_usize, usize::saturating_add),
                };
                u64::try_from(payload.saturating_add(48)).unwrap_or(u64::MAX)
            }
            Self::CompactSeq(..) => 32,
            Self::AltRep(_) => 64,
            Self::List(lb) => u64::try_from(lb.elems.len().saturating_mul(32).saturating_add(48))
                .unwrap_or(u64::MAX),
            Self::Call(lc) => u64::try_from(lc.args.len().saturating_mul(40).saturating_add(48))
                .unwrap_or(u64::MAX),
            Self::Closure(cl) => {
                u64::try_from(cl.params.len().saturating_mul(32).saturating_add(96))
                    .unwrap_or(u64::MAX)
            }
            Self::S4(s4) => u64::try_from(s4.slots.len().saturating_mul(48).saturating_add(64))
                .unwrap_or(u64::MAX),
            Self::ExternalPtr(_) => 48,
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::WeakRef(_) => 0,
        }
    }

    /// Acquires mutable access to [`RAttrs`], incrementing `cow_copies` iff shared (`strong_count > 1`).
    ///
    /// # Arguments
    /// * `cow_copies` - Mutable COW copy counter incremented when cloning shared storage.
    ///
    /// # Returns
    /// Mutable reference to [`RAttrs`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when setting attributes on `NULL` or non-attributable values.
    pub fn attrs_mut(&mut self, cow_copies: &mut u64) -> RookResult<&mut RAttrs> {
        match self {
            Self::Atomic(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::CompactSeq(_, _, rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(Rc::make_mut(rc))
            }
            Self::AltRep(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::List(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::Call(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::Closure(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::ExternalPtr(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                Ok(&mut Rc::make_mut(rc).attrs)
            }
            Self::Null => Err(rt_err("attempt to set an attribute on NULL")),
            Self::MissingArg
            | Self::Symbol(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::WeakRef(_) => Err(rt_err("cannot set attributes on this object")),
        }
    }

    /// Materializes a [`RVal::CompactSeq`] or [`RVal::AltRep`] into a mutable [`VecBox`] if needed,
    /// returning `&mut VecBox` with exact Copy-On-Modify tracking (`0` copies when `Rc::strong_count == 1`).
    ///
    /// # Arguments
    /// * `cow_copies` - Mutable COW copy counter incremented iff `strong_count > 1`.
    ///
    /// # Returns
    /// Mutable reference to the uniquely owned [`VecBox`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self` is not an atomic vector, compact sequence, or `AltRep` vector.
    pub fn make_atomic_mut(&mut self, cow_copies: &mut u64) -> RookResult<&mut VecBox> {
        if let Self::CompactSeq(seq, mode, attrs) = self {
            let storage = materialize_compact_storage(seq, *mode)?;
            let cloned_attrs = (**attrs).clone();
            *self = Self::Atomic(Rc::new(VecBox::with_no_na(storage, cloned_attrs, true)));
        } else if let Self::AltRep(ab) = self {
            let storage = ab.materialize_storage()?;
            let no_na = ab.vec.backing.is_known_no_na();
            let cloned_attrs = ab.attrs.clone();
            *self = Self::Atomic(Rc::new(VecBox::with_no_na(storage, cloned_attrs, no_na)));
        }
        match self {
            Self::Atomic(rc) => {
                if Rc::strong_count(rc) > 1 {
                    *cow_copies = cow_copies.saturating_add(1);
                }
                let vb = Rc::make_mut(rc);
                vb.all_finite_or_no_na = false;
                Ok(vb)
            }
            Self::Null
            | Self::MissingArg
            | Self::Symbol(_)
            | Self::CompactSeq(..)
            | Self::AltRep(_)
            | Self::List(_)
            | Self::Call(_)
            | Self::Closure(_)
            | Self::Builtin(_)
            | Self::Env(_)
            | Self::S4(_)
            | Self::ExternalPtr(_)
            | Self::WeakRef(_) => Err(rt_err("object is not an atomic vector")),
        }
    }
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
