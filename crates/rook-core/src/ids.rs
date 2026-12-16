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

define_entity_id!(
    /// Strongly-typed R package namespace arena identifier.
    NamespaceId,
    "ns"
);

define_entity_id!(
    /// Strongly-typed installed or loaded R package manifest identifier.
    PackageId,
    "pkg"
);

define_entity_id!(
    /// Strongly-typed `NAMESPACE` export symbol table identifier.
    ExportTableId,
    "exp"
);

define_entity_id!(
    /// Strongly-typed extensible `AltRep` vector class descriptor identifier.
    AltRepClassId,
    "altcls"
);

define_entity_id!(
    /// Strongly-typed extensible `AltRep` vector instance identifier.
    AltRepInstanceId,
    "altvec"
);

define_entity_id!(
    /// Strongly-typed active or background graphics device identifier.
    GraphicsDeviceId,
    "dev"
);

define_entity_id!(
    /// Strongly-typed `grid` or base graphics display-list scene node identifier.
    DisplayListNodeId,
    "grob"
);

define_entity_id!(
    /// Strongly-typed `makeActiveBinding` callback slot identifier.
    ActiveBindingId,
    "actbind"
);

define_entity_id!(
    /// Strongly-typed garbage-collector weak reference handle identifier.
    WeakRefId,
    "wref"
);

define_entity_id!(
    /// Strongly-typed `reg.finalizer` callback registration identifier.
    FinalizerId,
    "fin"
);

define_entity_id!(
    /// Strongly-typed `srcref` source provenance record identifier.
    SrcRefId,
    "srcref"
);

define_entity_id!(
    /// Strongly-typed interactive step-debugger breakpoint identifier.
    BreakpointId,
    "bp"
);

define_entity_id!(
    /// Strongly-typed `Rprof` call-stack sample record identifier.
    ProfileSampleId,
    "prof"
);

/// Generates a `#[repr(C)]` generational `(slot, generation)` [`NonZeroU32`] handle newtype
/// immune to ABA slot-reuse bugs across connection tables and foreign C23 handle scopes.
macro_rules! define_generational_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(C)]
        pub struct $name {
            /// One-based arena slot index.
            slot: NonZeroU32,
            /// Monotonic non-zero slot generation counter.
            generation: NonZeroU32,
        }

        impl $name {
            /// Minimum valid generational handle (`slot = 1, generation = 1`).
            pub const MIN: Self = Self {
                slot: NonZeroU32::MIN,
                generation: NonZeroU32::MIN,
            };

            /// Constructs a generational handle from validated [`NonZeroU32`] `slot` and `generation` parts.
            ///
            /// # Arguments
            /// * `slot` - One-based non-zero slot index.
            /// * `generation` - Non-zero generation counter.
            ///
            /// # Returns
            /// Constructed generational handle.
            #[must_use]
            pub const fn new(slot: NonZeroU32, generation: NonZeroU32) -> Self {
                Self { slot, generation }
            }

            /// Constructs a generational handle from raw `u32` `slot` and `generation` words.
            ///
            /// # Arguments
            /// * `slot` - Raw 1-based slot word (`0` rejected).
            /// * `generation` - Raw 1-based generation word (`0` rejected).
            ///
            /// # Returns
            /// `Some(Self)` when both `slot >= 1` and `generation >= 1`, otherwise `None`.
            #[must_use]
            pub const fn from_raw_parts(slot: u32, generation: u32) -> Option<Self> {
                let Some(s) = NonZeroU32::new(slot) else {
                    return None;
                };
                let Some(g) = NonZeroU32::new(generation) else {
                    return None;
                };
                Some(Self {
                    slot: s,
                    generation: g,
                })
            }

            /// Returns the 1-based [`NonZeroU32`] arena slot component.
            ///
            /// # Returns
            /// Non-zero slot identifier.
            #[must_use]
            pub const fn slot(self) -> NonZeroU32 {
                self.slot
            }

            /// Returns the 1-based [`NonZeroU32`] generation component.
            ///
            /// # Returns
            /// Non-zero generation counter.
            #[must_use]
            pub const fn generation(self) -> NonZeroU32 {
                self.generation
            }

            /// Returns the 0-based `usize` arena index (`self.slot().get() - 1`).
            ///
            /// # Returns
            /// Zero-based `usize` slot index.
            #[must_use]
            pub fn zero_index(self) -> usize {
                usize::try_from(self.slot.get().saturating_sub(1)).unwrap_or(0)
            }

            /// Packs `(generation << 32) | slot` into a single C-ABI `u64` word.
            ///
            /// # Returns
            /// Non-zero 64-bit packed handle.
            #[must_use]
            pub fn pack_u64(self) -> u64 {
                (u64::from(self.generation.get()) << 32) | u64::from(self.slot.get())
            }

            /// Unpacks a 64-bit word produced by [`Self::pack_u64`].
            ///
            /// # Arguments
            /// * `packed` - Packed `(generation << 32) | slot` word.
            ///
            /// # Returns
            /// `Some(Self)` when both halves are non-zero, otherwise `None`.
            #[must_use]
            pub fn unpack_u64(packed: u64) -> Option<Self> {
                let lo = u32::try_from(packed & 0xffff_ffff).unwrap_or(0);
                let hi = u32::try_from(packed >> 32).unwrap_or(0);
                Self::from_raw_parts(lo, hi)
            }
        }

        impl fmt::Display for $name {
            /// Formats the generational handle as `<prefix>#<slot>@<generation>`.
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
                write!(
                    f,
                    concat!($prefix, "#{}@{}"),
                    self.slot.get(),
                    self.generation.get()
                )
            }
        }
    };
}

define_generational_id!(
    /// Generational handle identifying an open or closed R stream/file/socket connection.
    ConnectionId,
    "conn"
);

define_generational_id!(
    /// Generational opaque value handle passed across the clean-room `C23` foreign extension ABI.
    FfiHandleId,
    "ffi"
);

define_generational_id!(
    /// Generational RAII pin-scope handle protecting temporary FFI allocations.
    FfiPinScopeId,
    "ffiscope"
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

/// Target address and `usize` bit width (`32`-bit `wasm32` vs `64`-bit native / `wasm64`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PointerWidth {
    /// 32-bit linear address space (`wasm32-unknown-unknown`, `wasm32-wasip1`, `wasm32-wasip2`).
    Bits32,
    /// 64-bit flat address space (`x86_64`, `aarch64`, `wasm64-unknown-unknown`).
    Bits64,
}

impl PointerWidth {
    /// Maximum single-slab byte count safe for 32-bit signed/unsigned pointer arithmetic (`2 GiB - 1`).
    pub const MAX_BITS32_ALLOC_BYTES: u64 = 0x7fff_ffff;

    /// Maximum single-slab byte count safe for 64-bit signed pointer offsets (`i64::MAX`).
    pub const MAX_BITS64_ALLOC_BYTES: u64 = 0x7fff_ffff_ffff_ffff;

    /// Classifies a pointer byte size (`4` vs `8`) into its [`PointerWidth`].
    ///
    /// # Arguments
    /// * `pointer_bytes` - Target `size_of::<usize>()` in bytes.
    ///
    /// # Returns
    /// [`PointerWidth::Bits32`] when `pointer_bytes <= 4`, otherwise [`PointerWidth::Bits64`].
    #[must_use]
    pub const fn from_pointer_bytes(pointer_bytes: usize) -> Self {
        if pointer_bytes <= 4 {
            Self::Bits32
        } else {
            Self::Bits64
        }
    }

    /// Detects the active host compile-time [`PointerWidth`].
    ///
    /// # Returns
    /// [`PointerWidth`] matching `core::mem::size_of::<usize>()`.
    #[must_use]
    pub const fn host() -> Self {
        Self::from_pointer_bytes(core::mem::size_of::<usize>())
    }

    /// Pointer size in bytes (`4` or `8`).
    ///
    /// # Returns
    /// Byte width of a pointer/word on this target.
    #[must_use]
    pub const fn byte_size(self) -> u32 {
        match self {
            Self::Bits32 => 4,
            Self::Bits64 => 8,
        }
    }

    /// Pointer size in bits (`32` or `64`).
    ///
    /// # Returns
    /// Bit width of a pointer/word on this target.
    #[must_use]
    pub const fn bit_width(self) -> u32 {
        match self {
            Self::Bits32 => 32,
            Self::Bits64 => 64,
        }
    }

    /// Canonical LLVM IR integer type matching target `usize` (`"i32"` or `"i64"`).
    ///
    /// # Returns
    /// Static LLVM IR integer type token.
    #[must_use]
    pub const fn llvm_int_ty(self) -> &'static str {
        match self {
            Self::Bits32 => "i32",
            Self::Bits64 => "i64",
        }
    }

    /// Maximum single allocation byte budget permitted under this [`PointerWidth`].
    ///
    /// # Returns
    /// [`Self::MAX_BITS32_ALLOC_BYTES`] for `Bits32` or [`Self::MAX_BITS64_ALLOC_BYTES`] for `Bits64`.
    #[must_use]
    pub const fn max_alloc_bytes(self) -> u64 {
        match self {
            Self::Bits32 => Self::MAX_BITS32_ALLOC_BYTES,
            Self::Bits64 => Self::MAX_BITS64_ALLOC_BYTES,
        }
    }

    /// Validates that `elem_count * elem_size` does not overflow or exceed [`Self::max_alloc_bytes`].
    ///
    /// # Arguments
    /// * `elem_count` - Number of elements requested.
    /// * `elem_size` - Byte size of each element.
    ///
    /// # Returns
    /// Checked total byte count on success.
    ///
    /// # Errors
    /// Returns [`RookError::WasmMemoryLimitExceeded`] (`E0906`) if `elem_count` or `elem_count * elem_size`
    /// overflows `u64` or exceeds [`Self::max_alloc_bytes`].
    pub const fn check_alloc_bytes(self, elem_count: u64, elem_size: u64) -> RookResult<u64> {
        let limit = self.max_alloc_bytes();
        if elem_count > limit {
            return Err(RookError::WasmMemoryLimitExceeded {
                requested_bytes: elem_count,
                max_bytes: limit,
            });
        }
        let Some(total) = elem_count.checked_mul(elem_size) else {
            return Err(RookError::WasmMemoryLimitExceeded {
                requested_bytes: u64::MAX,
                max_bytes: limit,
            });
        };
        if total > limit {
            return Err(RookError::WasmMemoryLimitExceeded {
                requested_bytes: total,
                max_bytes: limit,
            });
        }
        Ok(total)
    }

    /// Validates `elem_count * elem_size` under `self` and converts `elem_count` to `usize`.
    ///
    /// # Arguments
    /// * `elem_count` - Number of elements requested.
    /// * `elem_size` - Byte size of each element.
    ///
    /// # Returns
    /// Validated `usize` element count guaranteed to fit within `self`'s address space.
    ///
    /// # Errors
    /// Returns [`RookError::WasmMemoryLimitExceeded`] (`E0906`) if bounds are exceeded.
    pub fn try_len_to_usize(self, elem_count: u64, elem_size: u64) -> RookResult<usize> {
        let _ = self.check_alloc_bytes(elem_count, elem_size)?;
        Ok(usize::try_from(elem_count).unwrap_or(0))
    }
}
