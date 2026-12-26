// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Monotone 5-axis static type, shape, `NA`, class, and `COW` lattice (`rook-sema::lattice`).
//!
//! Corresponds to Flang's semantic type/shape analysis adapted to R's dynamic vector semantics:
//! - [`RDataType`]: R value storage lattice from unreachable `Bottom` through `Null`, `Logical`,
//!   `Int`, `Double`, `Complex`, `Character`, `Raw`, `List`, `Closure`, up to `AnySexp`.
//! - [`ShapeState`]: Cardinality and tensor rank/extents (`Scalar`, `KnownLen`, inline-first
//!   `KnownDims`, `DynamicRank`, `UnknownShape`).
//! - [`NaState`]: Missingness guarantee (`GuaranteedNoNa` enabling branchless SIMD fast loops,
//!   `AlwaysNa`, `MayContainNa`).
//! - [`ObjectState`]: S3/S4 dispatch guard (`GuaranteedUnclassed` bypassing `OBJECT` bit checks,
//!   `KnownClass`, `MayBeObject`).
//! - [`CowState`]: Ownership provenance (`UniqueOwned` enabling destructive in-place updates,
//!   `BorrowedReadOnly`, `MaybeShared`).

use core::fmt;
use rook_core::{DimExtent, MAX_ARRAY_RANK, Rank, Span, SymbolId};
use rook_error::{RookError, RookResult};

/// Static R storage/value type lattice element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RDataType {
    /// Unreachable or uninitialized dataflow bottom element (`⊥`).
    Bottom,
    /// Singleton `NULL` (`NILSXP`).
    Null,
    /// Three-valued logical vector (`LGLSXP`).
    Logical,
    /// 32-bit signed integer vector (`INTSXP`).
    Int,
    /// IEEE-754 double-precision numeric vector (`REALSXP`).
    Double,
    /// Complex double-pair vector (`CPLXSXP`).
    Complex,
    /// UTF-8 interned character vector (`STRSXP`).
    Character,
    /// Unsigned byte raw vector (`RAWSXP`).
    Raw,
    /// Generic heterogeneous vector (`VECSXP`).
    List,
    /// First-class lexical closure or primitive callable (`CLOSXP` / `BUILTINSXP`).
    Closure,
    /// Universal dynamically-typed R value top element (`⊤`).
    AnySexp,
}

impl RDataType {
    /// Computes the least upper bound (`self ⊔ other`) across control-flow merge points.
    ///
    /// Note that control-flow merging (`if (cond) 1L else 2.5`) does *not* coerce values at
    /// runtime, so distinct concrete types join to [`Self::AnySexp`].
    ///
    /// # Arguments
    /// * `other` - Right-hand [`RDataType`] lattice element.
    ///
    /// # Returns
    /// Monotone join [`RDataType`].
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bottom, x) | (x, Self::Bottom) => x,
            (Self::Null, Self::Null) => Self::Null,
            (Self::Logical, Self::Logical) => Self::Logical,
            (Self::Int, Self::Int) => Self::Int,
            (Self::Double, Self::Double) => Self::Double,
            (Self::Complex, Self::Complex) => Self::Complex,
            (Self::Character, Self::Character) => Self::Character,
            (Self::Raw, Self::Raw) => Self::Raw,
            (Self::List, Self::List) => Self::List,
            (Self::Closure, Self::Closure) => Self::Closure,
            _ => Self::AnySexp,
        }
    }

    /// Returns the numeric/vector concatenation coercion rank (`0` for `Null` .. `7` for `List`),
    /// or `None` for non-coercible types (`Bottom`, `Closure`, `AnySexp`).
    ///
    /// Hierarchy: `Null < Raw < Logical < Int < Double < Complex < Character < List`.
    ///
    /// # Returns
    /// `Some(u8)` rank in R's implicit vector coercion hierarchy, or `None`.
    #[must_use]
    const fn concat_rank(self) -> Option<u8> {
        match self {
            Self::Null => Some(0),
            Self::Raw => Some(1),
            Self::Logical => Some(2),
            Self::Int => Some(3),
            Self::Double => Some(4),
            Self::Complex => Some(5),
            Self::Character => Some(6),
            Self::List => Some(7),
            Self::Bottom | Self::Closure | Self::AnySexp => None,
        }
    }

    /// Computes R's implicit `c(...)` concatenation target type for `self` and `other`.
    ///
    /// # Arguments
    /// * `other` - Element type being concatenated with `self`.
    ///
    /// # Returns
    /// Promoted [`RDataType`] along `Null -> Raw -> Logical -> Int -> Double -> Complex -> Character -> List`.
    #[must_use]
    pub const fn promote_concat(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bottom, _) | (_, Self::Bottom) => Self::Bottom,
            (a, b) => match (a.concat_rank(), b.concat_rank()) {
                (Some(ra), Some(rb)) => {
                    if ra >= rb {
                        a
                    } else {
                        b
                    }
                }
                _ => Self::AnySexp,
            },
        }
    }

    /// Computes R's binary arithmetic (`+`, `-`, `*`) result type for `self` and `other`.
    ///
    /// `Logical` widens to `Int`; `Int` + `Double` widens to `Double`; `Complex` dominates numeric types.
    ///
    /// # Arguments
    /// * `other` - Right-hand arithmetic operand type.
    ///
    /// # Returns
    /// Resulting [`RDataType`] (or [`Self::AnySexp`] when dynamic/non-numeric).
    #[must_use]
    pub const fn promote_arithmetic(self, other: Self) -> Self {
        match (self, other) {
            (Self::Bottom, _) | (_, Self::Bottom) => Self::Bottom,
            (Self::Complex, Self::Logical | Self::Int | Self::Double | Self::Complex)
            | (Self::Logical | Self::Int | Self::Double, Self::Complex) => Self::Complex,
            (Self::Double, Self::Logical | Self::Int | Self::Double)
            | (Self::Logical | Self::Int, Self::Double) => Self::Double,
            (Self::Logical | Self::Int, Self::Logical | Self::Int) => Self::Int,
            _ => Self::AnySexp,
        }
    }

    /// Returns canonical short name for diagnostics and `--emit-sema`.
    ///
    /// # Returns
    /// Static type name slice.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Null => "null",
            Self::Logical => "logical",
            Self::Int => "int",
            Self::Double => "double",
            Self::Complex => "complex",
            Self::Character => "character",
            Self::Raw => "raw",
            Self::List => "list",
            Self::Closure => "closure",
            Self::AnySexp => "any_sexp",
        }
    }
}

impl fmt::Display for RDataType {
    /// Formats [`RDataType`] using [`Self::as_str`].
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Inline-first array dimension vector storing up to 4 [`DimExtent`] axes without heap allocation,
/// spilling higher-rank tensors (`5..=64`) to a `Box<[DimExtent]>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ShapeDims {
    /// 1-D `dim` attribute `[d0]`.
    Rank1(
        /// Single axis extent.
        [DimExtent; 1],
    ),
    /// 2-D matrix `dim` `[nrow, ncol]`.
    Rank2(
        /// Row and column extents.
        [DimExtent; 2],
    ),
    /// 3-D array `dim` `[d0, d1, d2]`.
    Rank3(
        /// Three axis extents.
        [DimExtent; 3],
    ),
    /// 4-D tensor `dim` `[d0, d1, d2, d3]`.
    Rank4(
        /// Four axis extents.
        [DimExtent; 4],
    ),
    /// Higher-rank (`5..=MAX_ARRAY_RANK`) heap-allocated extents.
    Higher(
        /// Validated dimension extents of length `5..=MAX_ARRAY_RANK`.
        Box<[DimExtent]>,
    ),
}

impl ShapeDims {
    /// Constructs [`ShapeDims`] from a non-empty slice of `1..=MAX_ARRAY_RANK` [`DimExtent`]s.
    ///
    /// # Arguments
    /// * `dims` - Ordered axis extents (`[nrow, ncol, ...]`).
    /// * `span` - Optional source [`Span`] for error reporting.
    ///
    /// # Returns
    /// Inline or heap-backed [`ShapeDims`].
    ///
    /// # Errors
    /// Returns [`RookError::Sema`] if `dims` is empty or exceeds [`MAX_ARRAY_RANK`].
    pub fn try_from_slice(dims: &[DimExtent], span: Span) -> RookResult<Self> {
        match dims {
            [] => Err(RookError::Sema {
                message: "array KnownDims requires at least 1 dimension".to_owned(),
                span,
            }),
            [d0] => Ok(Self::Rank1([*d0])),
            [d0, d1] => Ok(Self::Rank2([*d0, *d1])),
            [d0, d1, d2] => Ok(Self::Rank3([*d0, *d1, *d2])),
            [d0, d1, d2, d3] => Ok(Self::Rank4([*d0, *d1, *d2, *d3])),
            rest => {
                if rest.len() > usize::from(MAX_ARRAY_RANK) {
                    Err(RookError::Sema {
                        message: format!(
                            "array dimension count {} exceeds maximum {MAX_ARRAY_RANK}",
                            rest.len()
                        ),
                        span,
                    })
                } else {
                    Ok(Self::Higher(rest.into()))
                }
            }
        }
    }

    /// Borrows the contiguous slice of [`DimExtent`] axes.
    ///
    /// # Returns
    /// Shared slice of axis extents.
    #[must_use]
    pub fn as_slice(&self) -> &[DimExtent] {
        match self {
            Self::Rank1(d) => d,
            Self::Rank2(d) => d,
            Self::Rank3(d) => d,
            Self::Rank4(d) => d,
            Self::Higher(d) => d,
        }
    }

    /// Returns the validated [`Rank`] of this dimension vector.
    ///
    /// # Returns
    /// Array [`Rank`] in `1..=MAX_ARRAY_RANK`.
    #[must_use]
    pub fn rank(&self) -> Rank {
        let len_u8 = u8::try_from(self.as_slice().len()).unwrap_or(MAX_ARRAY_RANK);
        Rank::try_new(len_u8).unwrap_or(Rank::MATRIX)
    }

    /// Computes total checked element count across all dimensions.
    ///
    /// # Returns
    /// `Some(DimExtent)` product, or `None` if `u64` multiplication overflows.
    #[must_use]
    pub fn total_len(&self) -> Option<DimExtent> {
        DimExtent::checked_product(self.as_slice())
    }
}

/// Static cardinality and tensor rank/shape lattice element.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ShapeState {
    /// Unattributed unit-length scalar (`length == 1`, no `dim` attribute).
    Scalar,
    /// Unattributed 1-D vector of statically known element count `len` (`0` for `NULL` or `integer(0)`).
    KnownLen(
        /// Exact vector length.
        DimExtent,
    ),
    /// N-D matrix or array with statically known extents along every axis.
    KnownDims(
        /// Exact axis extents (`Inline` up to rank 4).
        ShapeDims,
    ),
    /// Known tensor [`Rank`] (`1` for vector, `2` for matrix, etc.) with dynamic axis lengths.
    DynamicRank(
        /// Validated tensor rank.
        Rank,
    ),
    /// Completely unknown rank and length (`⊤`).
    UnknownShape,
}

impl ShapeState {
    /// Computes the associative, commutative, idempotent join (`self ⊔ other`) of two shapes.
    ///
    /// # Arguments
    /// * `other` - Right-hand [`ShapeState`].
    ///
    /// # Returns
    /// Least upper bound [`ShapeState`].
    #[must_use]
    pub fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Scalar, Self::Scalar) => Self::Scalar,
            (Self::Scalar, Self::KnownLen(n)) | (Self::KnownLen(n), Self::Scalar) => {
                if *n == DimExtent::ONE {
                    Self::KnownLen(DimExtent::ONE)
                } else {
                    Self::DynamicRank(Rank::VECTOR)
                }
            }
            (Self::KnownLen(a), Self::KnownLen(b)) => {
                if a == b {
                    Self::KnownLen(*a)
                } else {
                    Self::DynamicRank(Rank::VECTOR)
                }
            }
            (Self::Scalar | Self::KnownLen(_), Self::KnownDims(d))
            | (Self::KnownDims(d), Self::Scalar | Self::KnownLen(_)) => {
                if d.rank() == Rank::VECTOR {
                    Self::DynamicRank(Rank::VECTOR)
                } else {
                    Self::UnknownShape
                }
            }
            (Self::KnownDims(a), Self::KnownDims(b)) => {
                if a == b {
                    Self::KnownDims(a.clone())
                } else if a.rank() == b.rank() {
                    Self::DynamicRank(a.rank())
                } else {
                    Self::UnknownShape
                }
            }
            (Self::Scalar | Self::KnownLen(_), Self::DynamicRank(r))
            | (Self::DynamicRank(r), Self::Scalar | Self::KnownLen(_)) => {
                if *r == Rank::VECTOR {
                    Self::DynamicRank(Rank::VECTOR)
                } else {
                    Self::UnknownShape
                }
            }
            (Self::KnownDims(d), Self::DynamicRank(r))
            | (Self::DynamicRank(r), Self::KnownDims(d)) => {
                if d.rank() == *r {
                    Self::DynamicRank(*r)
                } else {
                    Self::UnknownShape
                }
            }
            (Self::DynamicRank(r1), Self::DynamicRank(r2)) => {
                if r1 == r2 {
                    Self::DynamicRank(*r1)
                } else {
                    Self::UnknownShape
                }
            }
            _ => Self::UnknownShape,
        }
    }

    /// Computes R's binary elemental vector recycling output shape for `self` and `other`.
    ///
    /// Zero-length operands dominate (`0 + n -> 0`); otherwise output length is `max(len_a, len_b)`.
    ///
    /// # Arguments
    /// * `other` - Right-hand elemental operand shape.
    ///
    /// # Returns
    /// Result [`ShapeState`] of elementwise binary operation.
    #[must_use]
    pub fn recycle_binary(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Scalar, Self::Scalar) => Self::Scalar,
            (Self::Scalar, Self::KnownLen(n)) | (Self::KnownLen(n), Self::Scalar) => {
                Self::KnownLen(*n)
            }
            (Self::KnownLen(a), Self::KnownLen(b)) => {
                if a.is_zero() || b.is_zero() {
                    Self::KnownLen(DimExtent::ZERO)
                } else if a.raw() >= b.raw() {
                    Self::KnownLen(*a)
                } else {
                    Self::KnownLen(*b)
                }
            }
            (Self::KnownDims(a), Self::KnownDims(b)) if a == b => Self::KnownDims(a.clone()),
            (Self::KnownDims(d), Self::Scalar) | (Self::Scalar, Self::KnownDims(d)) => {
                Self::KnownDims(d.clone())
            }
            (
                Self::Scalar | Self::KnownLen(_) | Self::DynamicRank(Rank::VECTOR),
                Self::DynamicRank(Rank::VECTOR),
            )
            | (Self::DynamicRank(Rank::VECTOR), Self::Scalar | Self::KnownLen(_)) => {
                Self::DynamicRank(Rank::VECTOR)
            }
            _ => Self::UnknownShape,
        }
    }
}

impl fmt::Display for ShapeState {
    /// Formats [`ShapeState`] for `--emit-sema` diagnostics.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scalar => f.write_str("scalar"),
            Self::KnownLen(n) => write!(f, "len({n})"),
            Self::KnownDims(dims) => {
                use core::fmt::Write as _;
                let mut buf = String::from("dims[");
                for (idx, ext) in dims.as_slice().iter().enumerate() {
                    if idx > 0 {
                        buf.push('x');
                    }
                    let _ = write!(buf, "{ext}");
                }
                buf.push(']');
                f.write_str(&buf)
            }
            Self::DynamicRank(rank) => write!(f, "{rank}"),
            Self::UnknownShape => f.write_str("unknown_shape"),
        }
    }
}

/// Static missingness (`NA` / `NaN`) guarantee lattice element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NaState {
    /// Statically proven free of `NA` and `NaN` values (`no_na == true` fast path).
    GuaranteedNoNa,
    /// Every element is statically known to be `NA` or `NaN`.
    AlwaysNa,
    /// May contain `NA` or `NaN` values (`⊤`).
    MayContainNa,
}

impl NaState {
    /// Computes the diamond lattice join (`self ⊔ other`).
    ///
    /// # Arguments
    /// * `other` - Right-hand [`NaState`].
    ///
    /// # Returns
    /// Joined [`NaState`].
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::GuaranteedNoNa, Self::GuaranteedNoNa) => Self::GuaranteedNoNa,
            (Self::AlwaysNa, Self::AlwaysNa) => Self::AlwaysNa,
            _ => Self::MayContainNa,
        }
    }
}

impl fmt::Display for NaState {
    /// Formats [`NaState`] as `"no_na"`, `"always_na"`, or `"may_na"`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::GuaranteedNoNa => "no_na",
            Self::AlwaysNa => "always_na",
            Self::MayContainNa => "may_na",
        };
        f.write_str(s)
    }
}

/// Static S3/S4 class attribute lattice element governing generic dispatch elision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ObjectState {
    /// Proven unclassed base value (`OBJECT` bit unset) — skips S3/S4 dispatch completely.
    GuaranteedUnclassed,
    /// Known primary class symbol (`class(x)[1]`).
    KnownClass(
        /// Interned primary class name symbol.
        SymbolId,
    ),
    /// Dynamically classed or unknown object state (`⊤`).
    MayBeObject,
}

impl ObjectState {
    /// Computes the diamond lattice join (`self ⊔ other`).
    ///
    /// # Arguments
    /// * `other` - Right-hand [`ObjectState`].
    ///
    /// # Returns
    /// Joined [`ObjectState`].
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::GuaranteedUnclassed, Self::GuaranteedUnclassed) => Self::GuaranteedUnclassed,
            (Self::KnownClass(a), Self::KnownClass(b)) if a == b => Self::KnownClass(a),
            _ => Self::MayBeObject,
        }
    }
}

impl fmt::Display for ObjectState {
    /// Formats [`ObjectState`] for diagnostics.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GuaranteedUnclassed => f.write_str("unclassed"),
            Self::KnownClass(sym) => write!(f, "class({sym})"),
            Self::MayBeObject => f.write_str("may_object"),
        }
    }
}

/// Static Copy-On-Modify (`COW`) ownership state lattice element.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CowState {
    /// Freshly allocated or unaliased single-owner value (`refcount == 1`), safe for in-place update.
    UniqueOwned,
    /// Read-only constant or unmutated parameter borrow.
    BorrowedReadOnly,
    /// Potentially aliased across multiple bindings or closures (`⊤`).
    MaybeShared,
}

impl CowState {
    /// Computes the diamond lattice join (`self ⊔ other`).
    ///
    /// # Arguments
    /// * `other` - Right-hand [`CowState`].
    ///
    /// # Returns
    /// Joined [`CowState`].
    #[must_use]
    pub const fn join(self, other: Self) -> Self {
        match (self, other) {
            (Self::UniqueOwned, Self::UniqueOwned) => Self::UniqueOwned,
            (Self::BorrowedReadOnly, Self::BorrowedReadOnly) => Self::BorrowedReadOnly,
            _ => Self::MaybeShared,
        }
    }
}

impl fmt::Display for CowState {
    /// Formats [`CowState`] as `"unique"`, `"borrowed"`, or `"maybe_shared"`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::UniqueOwned => "unique",
            Self::BorrowedReadOnly => "borrowed",
            Self::MaybeShared => "maybe_shared",
        };
        f.write_str(s)
    }
}

/// Combined monotone 5-tuple product lattice `(RDataType, ShapeState, NaState, ObjectState, CowState)`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RTypeLattice {
    /// Storage/value data type.
    pub data_type: RDataType,
    /// Cardinality and tensor rank/dimensions.
    pub shape: ShapeState,
    /// Missing-value (`NA`/`NaN`) invariant.
    pub na: NaState,
    /// S3/S4 object dispatch invariant.
    pub object: ObjectState,
    /// Copy-On-Modify ownership provenance.
    pub cow: CowState,
}

impl RTypeLattice {
    /// Unreachable dataflow bottom element (`⊥`).
    ///
    /// # Returns
    /// Bottom [`RTypeLattice`] state (`RDataType::Bottom`).
    #[must_use]
    pub const fn bottom() -> Self {
        Self {
            data_type: RDataType::Bottom,
            shape: ShapeState::Scalar,
            na: NaState::GuaranteedNoNa,
            object: ObjectState::GuaranteedUnclassed,
            cow: CowState::UniqueOwned,
        }
    }

    /// Universal conservative dynamic top element (`⊤`).
    ///
    /// # Returns
    /// Conservative top [`RTypeLattice`] state (`RDataType::AnySexp`).
    #[must_use]
    pub const fn top_any() -> Self {
        Self {
            data_type: RDataType::AnySexp,
            shape: ShapeState::UnknownShape,
            na: NaState::MayContainNa,
            object: ObjectState::MayBeObject,
            cow: CowState::MaybeShared,
        }
    }

    /// Constructs a pure unclassed scalar constant lattice state.
    ///
    /// # Arguments
    /// * `data_type` - Concrete scalar [`RDataType`].
    /// * `na` - [`NaState`] of the constant (`GuaranteedNoNa` or `AlwaysNa`).
    ///
    /// # Returns
    /// [`RTypeLattice`] for an unclassed literal constant.
    #[must_use]
    pub const fn scalar_const(data_type: RDataType, na: NaState) -> Self {
        Self {
            data_type,
            shape: ShapeState::Scalar,
            na,
            object: ObjectState::GuaranteedUnclassed,
            cow: CowState::BorrowedReadOnly,
        }
    }

    /// Constructs a freshly allocated unclassed 1-D vector lattice state (`UniqueOwned`).
    ///
    /// # Arguments
    /// * `data_type` - Element [`RDataType`].
    /// * `shape` - Vector [`ShapeState`] (`KnownLen` or `DynamicRank(VECTOR)`).
    /// * `na` - [`NaState`] of the vector elements.
    ///
    /// # Returns
    /// [`RTypeLattice`] with `GuaranteedUnclassed` and `UniqueOwned`.
    #[must_use]
    pub const fn fresh_vector(data_type: RDataType, shape: ShapeState, na: NaState) -> Self {
        Self {
            data_type,
            shape,
            na,
            object: ObjectState::GuaranteedUnclassed,
            cow: CowState::UniqueOwned,
        }
    }

    /// Computes the monotone least upper bound (`self ⊔ other`) across all 5 lattice axes.
    ///
    /// [`RDataType::Bottom`] acts as the universal identity element `⊥ ⊔ x = x`.
    ///
    /// # Arguments
    /// * `other` - Right-hand [`RTypeLattice`].
    ///
    /// # Returns
    /// Joined [`RTypeLattice`].
    #[must_use]
    pub fn join(&self, other: &Self) -> Self {
        if self.data_type == RDataType::Bottom {
            return other.clone();
        }
        if other.data_type == RDataType::Bottom {
            return self.clone();
        }
        Self {
            data_type: self.data_type.join(other.data_type),
            shape: self.shape.join(&other.shape),
            na: self.na.join(other.na),
            object: self.object.join(other.object),
            cow: self.cow.join(other.cow),
        }
    }

    /// Returns a copy of `self` with `cow` updated to `new_cow`.
    ///
    /// # Arguments
    /// * `new_cow` - Replacement [`CowState`].
    ///
    /// # Returns
    /// Updated [`RTypeLattice`].
    #[must_use]
    pub fn with_cow(&self, new_cow: CowState) -> Self {
        let mut copy = self.clone();
        copy.cow = new_cow;
        copy
    }
}

impl fmt::Display for RTypeLattice {
    /// Formats [`RTypeLattice`] as `<type>[<shape>, <na>, <object>, <cow>]`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.data_type == RDataType::Bottom {
            f.write_str("bottom")
        } else {
            write!(
                f,
                "{}[{}, {}, {}, {}]",
                self.data_type, self.shape, self.na, self.object, self.cow
            )
        }
    }
}
