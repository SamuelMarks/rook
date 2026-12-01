// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed compiler arena identifiers and array shape/dimension newtypes.
//!
//! Eliminates primitive obsession across the AST, semantic scope graph, SSA intermediate
//! representations (`HLRIR` / `RIR`), and runtime handle tables by wrapping every 1-based
//! handle in its own [`core::num::NonZeroU32`] newtype and validating array ranks and extents.

use core::fmt;
use core::num::NonZeroU32;
use rook_error::{RookError, RookResult};

pub use rook_error::{BytePos, ColumnNumber, FileId, LineCol, LineNumber, Span, SpanLabel};
pub use rook_source::SymbolId;

/// Generates a strongly-typed 1-based [`NonZeroU32`] entity identifier newtype.
macro_rules! define_entity_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(
            /// Underlying 1-based non-zero identifier word.
            NonZeroU32,
        );

        impl $name {
            /// Minimum valid 1-based identifier (`1`).
            pub const MIN: Self = Self(NonZeroU32::MIN);

            /// Constructs an identifier from a raw 1-based `u32` value.
            ///
            /// # Arguments
            /// * `raw` - One-based raw integer handle (`0` is rejected).
            ///
            /// # Returns
            /// `Some(Self)` when `raw >= 1`, or `None` when `raw == 0`.
            #[must_use]
            pub const fn from_raw(raw: u32) -> Option<Self> {
                match NonZeroU32::new(raw) {
                    Some(nz) => Some(Self(nz)),
                    None => None,
                }
            }

            /// Constructs an identifier from a 0-based arena slice index (`index + 1`).
            ///
            /// # Arguments
            /// * `index` - Zero-based arena slot index (`0 <= index < u32::MAX`).
            ///
            /// # Returns
            /// `Some(Self)` when `index + 1 <= u32::MAX`, otherwise `None`.
            #[must_use]
            pub fn from_zero_index(index: usize) -> Option<Self> {
                u32::try_from(index)
                    .ok()
                    .and_then(|z| z.checked_add(1))
                    .and_then(Self::from_raw)
            }

            /// Returns the 0-based `usize` arena slot index (`self.raw() - 1`).
            ///
            /// # Returns
            /// Zero-based `usize` index corresponding to this 1-based handle.
            #[must_use]
            pub fn zero_index(self) -> usize {
                usize::try_from(self.0.get().saturating_sub(1)).unwrap_or(0)
            }

            /// Returns the underlying raw 1-based `u32` handle.
            ///
            /// # Returns
            /// Non-zero 1-based `u32` value.
            #[must_use]
            pub const fn raw(self) -> u32 {
                self.0.get()
            }
        }

        impl fmt::Display for $name {
            /// Formats the strongly-typed handle with its domain prefix.
            ///
            /// # Arguments
            /// * `f` - Destination formatter.
            ///
            /// # Returns
            /// `fmt::Result` indicating formatting success or failure.
            ///
            /// # Errors
            /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "#{}"), self.0.get())
            }
        }
    };
}

define_entity_id!(
    /// Strongly-typed lexical scope identifier in `rook-sema`.
    ScopeId,
    "scope"
);

define_entity_id!(
    /// Strongly-typed variable or callable binding identifier in `rook-sema`.
    BindingId,
    "bind"
);

define_entity_id!(
    /// Strongly-typed arena expression identifier in `rook-ast`.
    ExprId,
    "expr"
);

define_entity_id!(
    /// Strongly-typed arena statement identifier in `rook-ast`.
    StmtId,
    "stmt"
);

define_entity_id!(
    /// Strongly-typed binding or destructuring pattern identifier in `rook-ast`.
    PatId,
    "pat"
);

define_entity_id!(
    /// Strongly-typed formal function parameter identifier in `rook-ast`.
    ParamId,
    "param"
);

define_entity_id!(
    /// Strongly-typed call-site argument slot identifier in `rook-ast`.
    ArgId,
    "arg"
);

define_entity_id!(
    /// Strongly-typed SSA value identifier in `HLRIR` and `RIR`.
    SsaValId,
    "val"
);

define_entity_id!(
    /// Strongly-typed SSA instruction identifier in `HLRIR` and `RIR`.
    InstId,
    "inst"
);

define_entity_id!(
    /// Strongly-typed basic block identifier inside an IR region.
    BlockId,
    "bb"
);

define_entity_id!(
    /// Strongly-typed structured region identifier inside an IR operation or function.
    RegionId,
    "reg"
);

define_entity_id!(
    /// Strongly-typed compiled or IR function identifier.
    FuncId,
    "fn"
);

define_entity_id!(
    /// Strongly-typed lexical environment frame handle in `rook-rt`.
    EnvId,
    "env"
);

define_entity_id!(
    /// Strongly-typed lazy evaluation promise handle in `rook-rt`.
    PromiseId,
    "prom"
);

/// Maximum supported tensor/array rank (`64` dimensions).
pub const MAX_ARRAY_RANK: u8 = 64;

/// Strongly-typed N-dimensional array rank (`0` for scalar, `1` for vector, `2` for matrix).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Rank(
    /// Validated dimension count in `0..=MAX_ARRAY_RANK`.
    u8,
);

impl Rank {
    /// Zero-dimensional scalar rank (`0`).
    pub const SCALAR: Self = Self(0);
    /// One-dimensional vector rank (`1`).
    pub const VECTOR: Self = Self(1);
    /// Two-dimensional column-major matrix rank (`2`).
    pub const MATRIX: Self = Self(2);

    /// Constructs a validated [`Rank`] when `dims <= MAX_ARRAY_RANK`.
    ///
    /// # Arguments
    /// * `dims` - Number of array dimensions (`0..=64`).
    ///
    /// # Returns
    /// Validated [`Rank`].
    ///
    /// # Errors
    /// Returns [`RookError::Ir`] if `dims > MAX_ARRAY_RANK`.
    pub fn try_new(dims: u8) -> RookResult<Self> {
        if dims <= MAX_ARRAY_RANK {
            Ok(Self(dims))
        } else {
            Err(RookError::Ir {
                stage: "Rank",
                message: format!("array rank {dims} exceeds maximum {MAX_ARRAY_RANK}"),
                span: None,
            })
        }
    }

    /// Returns the raw dimension count `u8`.
    ///
    /// # Returns
    /// Dimension count in `0..=MAX_ARRAY_RANK`.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }

    /// Returns `true` when this rank represents a 0-D scalar (`0`).
    ///
    /// # Returns
    /// `true` if `self.raw() == 0`, otherwise `false`.
    #[must_use]
    pub const fn is_scalar(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for Rank {
    /// Formats [`Rank`] as `rank(<n>)`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "rank({})", self.0)
    }
}

/// Strongly-typed non-negative axis length (`dim[k]`) or vector length (`64`-bit R long vector support).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct DimExtent(
    /// Non-negative element count along a single axis.
    u64,
);

impl DimExtent {
    /// Zero-element extent (`0`).
    pub const ZERO: Self = Self(0);
    /// Unit-length scalar extent (`1`).
    pub const ONE: Self = Self(1);

    /// Wraps a raw `u64` axis length into a [`DimExtent`].
    ///
    /// # Arguments
    /// * `len` - Non-negative element count along an axis.
    ///
    /// # Returns
    /// Wrapped [`DimExtent`].
    #[must_use]
    pub const fn new(len: u64) -> Self {
        Self(len)
    }

    /// Returns the underlying `u64` element count.
    ///
    /// # Returns
    /// Raw `u64` axis length.
    #[must_use]
    pub const fn raw(self) -> u64 {
        self.0
    }

    /// Returns `true` if this extent has zero elements (`0`).
    ///
    /// # Returns
    /// `true` when `self.raw() == 0`, otherwise `false`.
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Computes the checked total element count across a slice of [`DimExtent`] axes.
    ///
    /// # Arguments
    /// * `extents` - Ordered dimension extents (`[nrow, ncol, ...]`).
    ///
    /// # Returns
    /// `Some(DimExtent)` containing the product of all extents (`1` for empty slice),
    /// or `None` if `u64` multiplication overflows.
    #[must_use]
    pub fn checked_product(extents: &[Self]) -> Option<Self> {
        let mut acc: u64 = 1;
        for ext in extents {
            acc = acc.checked_mul(ext.0)?;
        }
        Some(Self(acc))
    }
}

impl fmt::Display for DimExtent {
    /// Formats [`DimExtent`] as its integer count.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result` indicating formatting success or failure.
    ///
    /// # Errors
    /// Returns [`fmt::Error`] if writing to the underlying formatter fails.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}
