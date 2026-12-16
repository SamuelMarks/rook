// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Stable `#[repr(C)]` value and vector-header layout (`rook-rt::abi`).
//!
//! Callable directly across the `extern "C"` `ABI` from `LLVM`-generated code.
//!
//! Architectural invariants:
//! - [`Sexp`] is an exact 16-byte, 8-byte-aligned `#[repr(C)]` value passed in two 64-bit
//!   registers on `System V AMD64` (`x86_64` Unix) and `AAPCS64` (`aarch64` Unix & Windows), and
//!   via hidden `sret` (`RCX`) / indirect pointer on Microsoft `x64` (`x86_64-pc-windows-msvc`),
//!   representing unboxed scalars (`NULL`, `logical`, `integer`, `double`, `raw`, `character`)
//!   as well as 1-based handles into the runtime heap (`Vector`, `CompactSeq`, `Environment`,
//!   `Promise`, `Closure`, `S4Object`).
//! - [`VecHeader`] is an exact 32-byte `#[repr(C)]` descriptor header exposing `refcount == 1`
//!   in-place mutation checks, `no_na` fast-path flags, `is_object` `S3`/`S4` dispatch guards,
//!   64-bit vector lengths, data pointer addresses, and optional attribute table handles.
//! - [`RefCountWord`] implements the saturating reference-count state machine
//!   (`Unique = 1`, `Shared(n)`, `Immortal = u32::MAX`) mirroring [`rook_core::RefState`].

pub use crate::native_kernel::{
    KernelId, NativeKernelDescriptor, NativeKernelEntry, NativeKernelFn, NativeKernelSig,
    NativeParamAbi, NativeRetAbi, alloc_f64_kernel_buf_from_f64, alloc_f64_kernel_buf_from_rdouble,
    native_kernel_descriptor_size, read_f64_kernel_buf, rook_rt_alloc_vec, rook_rt_buf_len,
    rook_rt_ensure_unique, rook_rt_fill_zero, rook_rt_matmul_blas, rook_rt_release, rook_rt_retain,
    take_f64_kernel_buf_to_rdouble, try_words_for_kernel_buf,
};

use core::fmt;
use core::num::NonZeroU32;
use rook_core::{
    EnvId, InternedStr, PointerWidth, PromiseId, RDouble, RInteger, RLogical, RRaw, RefState,
    ReleaseOutcome, SymbolId,
};

/// Generates a strongly-typed 1-based [`NonZeroU32`] runtime heap handle.
macro_rules! define_rt_id {
    ($(#[$meta:meta])* $name:ident, $prefix:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $name(
            /// Underlying 1-based non-zero handle word.
            NonZeroU32,
        );

        impl $name {
            /// Minimum valid 1-based handle (`1`).
            pub const MIN: Self = Self(NonZeroU32::MIN);

            /// Constructs a handle from a raw 1-based `u32` (`0` returns `None`).
            ///
            /// # Arguments
            /// * `raw` - Raw 1-based handle word.
            ///
            /// # Returns
            /// `Some(Self)` if `raw != 0`, otherwise `None`.
            #[must_use]
            pub const fn from_raw(raw: u32) -> Option<Self> {
                match NonZeroU32::new(raw) {
                    Some(nz) => Some(Self(nz)),
                    None => None,
                }
            }

            /// Constructs a 1-based handle from a 0-based arena index (`index + 1`).
            ///
            /// # Arguments
            /// * `index` - Zero-based slot index in an arena vector.
            ///
            /// # Returns
            /// `Some(Self)` when `index + 1 <= u32::MAX`, otherwise `None`.
            #[must_use]
            pub fn from_zero_index(index: usize) -> Option<Self> {
                u32::try_from(index)
                    .ok()
                    .and_then(|v| v.checked_add(1))
                    .and_then(Self::from_raw)
            }

            /// Returns the 0-based arena vector index (`raw - 1`).
            ///
            /// # Returns
            /// Zero-based `usize` slot index.
            #[must_use]
            pub fn zero_index(self) -> usize {
                usize::try_from(self.0.get().saturating_sub(1)).unwrap_or(0)
            }

            /// Returns the raw 1-based `u32` word.
            ///
            /// # Returns
            /// Non-zero `u32` handle value.
            #[must_use]
            pub const fn raw(self) -> u32 {
                self.0.get()
            }
        }

        impl fmt::Display for $name {
            /// Formats the handle with its domain prefix.
            ///
            /// # Arguments
            /// * `f` - Destination formatter.
            ///
            /// # Returns
            /// `fmt::Result` indicating formatting success.
            ///
            /// # Errors
            /// Returns [`fmt::Error`] if writing to `f` fails.
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "#{}"), self.0.get())
            }
        }
    };
}

define_rt_id!(
    /// Strongly-typed 1-based handle to a heap-allocated vector or list in `RtHeap`.
    VecId,
    "vec"
);

define_rt_id!(
    /// Strongly-typed 1-based handle to a compact arithmetic sequence descriptor in `RtHeap`.
    SeqId,
    "seq"
);

define_rt_id!(
    /// Strongly-typed 1-based handle to a heap-allocated R closure in `RtHeap`.
    ClosureId,
    "clos"
);

define_rt_id!(
    /// Strongly-typed 1-based handle to an `S4` class instance in `RtHeap`.
    S4ObjId,
    "s4"
);

/// Saturating `#[repr(C)]` 32-bit reference-count word embedded in [`VecHeader`] and heap slots.
///
/// Encoding:
/// - `1`: `Unique` single owner (`O(1)` in-place mutation allowed without copying).
/// - `2 ..= u32::MAX - 1`: `Shared(n)` (`COW` duplication required before mutation).
/// - `u32::MAX`: `Immortal` (literals, global constants; `retain`/`release` are no-ops).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct RefCountWord(
    /// Raw 1-based saturating reference count (`>= 1`).
    u32,
);

impl Default for RefCountWord {
    /// Returns [`RefCountWord::UNIQUE`] (`1`) for freshly allocated objects.
    ///
    /// # Returns
    /// Fresh single-owner [`RefCountWord`].
    fn default() -> Self {
        Self::UNIQUE
    }
}

impl RefCountWord {
    /// Single-owner state (`1`), enabling zero-copy in-place mutation.
    pub const UNIQUE: Self = Self(1);

    /// Immortal saturating state (`u32::MAX`), never freed by reference counting.
    pub const IMMORTAL: Self = Self(u32::MAX);

    /// Constructs a [`RefCountWord`] from a raw `u32` (`0` is rejected as invalid).
    ///
    /// # Arguments
    /// * `raw` - Raw count (`1` = `Unique`, `2..=u32::MAX - 1` = `Shared`, `u32::MAX` = `Immortal`).
    ///
    /// # Returns
    /// `Some(RefCountWord)` when `raw >= 1`, or `None` when `raw == 0`.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        if raw == 0 { None } else { Some(Self(raw)) }
    }

    /// Converts a [`rook_core::RefState`] into its `#[repr(C)]` [`RefCountWord`] representation.
    ///
    /// # Arguments
    /// * `state` - Strongly-typed [`RefState`] from `rook-core`.
    ///
    /// # Returns
    /// Equivalent `#[repr(C)]` [`RefCountWord`].
    #[must_use]
    pub const fn from_ref_state(state: RefState) -> Self {
        match state {
            RefState::Unique => Self::UNIQUE,
            RefState::Shared(n) => {
                if n.get() == 1 {
                    Self(2)
                } else {
                    Self(n.get())
                }
            }
            RefState::Immutable => Self::IMMORTAL,
        }
    }

    /// Converts this [`RefCountWord`] into [`rook_core::RefState`].
    ///
    /// # Returns
    /// Corresponding [`RefState`] (`Unique`, `Shared`, or `Immutable`).
    #[must_use]
    pub fn to_ref_state(self) -> RefState {
        if self.0 == u32::MAX {
            RefState::Immutable
        } else {
            NonZeroU32::new(self.0)
                .filter(|nz| nz.get() >= 2)
                .map_or(RefState::Unique, RefState::Shared)
        }
    }

    /// Returns the raw `u32` reference-count word.
    ///
    /// # Returns
    /// Raw count in `1..=u32::MAX`.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Returns `true` iff this object has a single unique owner (`refcount == 1`).
    ///
    /// # Returns
    /// `true` when in-place destructive updates are sound without copying.
    #[must_use]
    pub const fn is_unique(self) -> bool {
        self.0 == 1
    }

    /// Returns `true` iff this object is in the saturating [`Self::IMMORTAL`] state.
    ///
    /// # Returns
    /// `true` when `self.raw() == u32::MAX`.
    #[must_use]
    pub const fn is_immortal(self) -> bool {
        self.0 == u32::MAX
    }

    /// Increments the reference count, saturating to [`Self::IMMORTAL`] at `u32::MAX`.
    ///
    /// # Returns
    /// Updated [`RefCountWord`].
    #[must_use]
    pub const fn retain(self) -> Self {
        Self(self.0.saturating_add(1))
    }

    /// Decrements a reference count on scope exit or reassignment.
    ///
    /// # Returns
    /// `(next_word, outcome)` where `outcome` is [`ReleaseOutcome::Deallocate`] iff `self` was
    /// [`Self::UNIQUE`], and [`ReleaseOutcome::Retained`] otherwise.
    #[must_use]
    pub fn release(self) -> (Self, ReleaseOutcome) {
        let outcome = self.to_ref_state().release();
        let next = match outcome {
            ReleaseOutcome::Retained(st) => Self::from_ref_state(st),
            ReleaseOutcome::Deallocate => Self::UNIQUE,
        };
        (next, outcome)
    }
}

/// `#[repr(C)]` pair returned by [`rook_rt_refcount_release`] across the C `ABI`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct AbiReleaseResult {
    /// Updated reference-count word after release.
    pub next: RefCountWord,
    /// `true` when the caller must deallocate the backing storage (`Unique` dropped to `0`).
    pub should_deallocate: bool,
}

/// Discriminant tag for [`Sexp`] values (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum SexpTag {
    /// Singleton `NULL` (`NILSXP` equivalent).
    Null = 0,
    /// Immediate scalar Kleene `RLogical` (`FALSE`, `TRUE`, `NA`).
    LogicalScalar = 1,
    /// Immediate scalar 32-bit `RInteger` (`i32::MIN` == `NA_integer_`).
    IntScalar = 2,
    /// Immediate scalar 64-bit IEEE-754 `RDouble` (`0x7ff80000000007a2` == `NA_real_`).
    DoubleScalar = 3,
    /// Immediate scalar 8-bit `RRaw` byte.
    RawScalar = 4,
    /// Immediate scalar `InternedStr` (`NA_character_` or [`SymbolId`]).
    StrScalar = 5,
    /// Heap-allocated homogeneous atomic or generic (`list`) vector ([`VecId`]).
    Vector = 6,
    /// Heap-allocated `O(1)` compact arithmetic sequence descriptor ([`SeqId`]).
    CompactSeq = 7,
    /// Lexical environment frame handle ([`EnvId`]).
    Environment = 8,
    /// Lazy evaluation promise handle ([`PromiseId`]).
    Promise = 9,
    /// First-class lexical closure handle ([`ClosureId`]).
    Closure = 10,
    /// `S4` typed slot instance handle ([`S4ObjId`]).
    S4Object = 11,
}

/// Element storage kind for [`VecHeader`] (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum VecElemKind {
    /// Three-valued `RLogical` elements.
    Logical = 0,
    /// Signed 32-bit `RInteger` elements.
    Int = 1,
    /// 64-bit IEEE-754 `RDouble` elements.
    Double = 2,
    /// Pair-of-`f64` `RComplex` elements.
    Complex = 3,
    /// Unsigned 8-bit `RRaw` byte elements.
    Raw = 4,
    /// Interned UTF-8 `InternedStr` character elements.
    Character = 5,
    /// Heterogeneous boxed `Sexp` list elements (`VECSXP`).
    List = 6,
}

/// Bit-packed fast-path metadata flags carried in [`VecHeader`] and [`Sexp`] (`#[repr(C)]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct VecFlags(
    /// Bitmask (`bit 0` = `NO_NA`, `bit 1` = `IS_OBJECT`).
    u8,
);

impl VecFlags {
    /// Bitmask indicating the vector is proven free of `NA` / `NaN` values.
    pub const NO_NA_BIT: u8 = 0b0000_0001;

    /// Bitmask indicating the value carries an explicit `S3` or `S4` `class` attribute.
    pub const IS_OBJECT_BIT: u8 = 0b0000_0010;

    /// Constructs [`VecFlags`] from explicit `no_na` and `is_object` booleans.
    ///
    /// # Arguments
    /// * `no_na` - Whether all elements are guaranteed non-`NA` (and non-`NaN` for `double`).
    /// * `is_object` - Whether `S3`/`S4` object dispatch is active (`OBJECT` bit).
    ///
    /// # Returns
    /// Packed [`VecFlags`] byte.
    #[must_use]
    pub const fn new(no_na: bool, is_object: bool) -> Self {
        let mut bits = 0_u8;
        if no_na {
            bits |= Self::NO_NA_BIT;
        }
        if is_object {
            bits |= Self::IS_OBJECT_BIT;
        }
        Self(bits)
    }

    /// Returns `true` when the `NO_NA` fast-path bit is set.
    ///
    /// # Returns
    /// `true` if `NO_NA_BIT` is active.
    #[must_use]
    pub const fn no_na(self) -> bool {
        (self.0 & Self::NO_NA_BIT) != 0
    }

    /// Updates the `NO_NA` fast-path bit in place.
    ///
    /// # Arguments
    /// * `enabled` - New `no_na` state.
    pub const fn set_no_na(&mut self, enabled: bool) {
        if enabled {
            self.0 |= Self::NO_NA_BIT;
        } else {
            self.0 &= !Self::NO_NA_BIT;
        }
    }

    /// Returns `true` when the `IS_OBJECT` (`S3`/`S4` dispatch) bit is set.
    ///
    /// # Returns
    /// `true` if `IS_OBJECT_BIT` is active.
    #[must_use]
    pub const fn is_object(self) -> bool {
        (self.0 & Self::IS_OBJECT_BIT) != 0
    }

    /// Updates the `IS_OBJECT` (`S3`/`S4` dispatch) bit in place.
    ///
    /// # Arguments
    /// * `enabled` - New `is_object` state.
    pub const fn set_is_object(&mut self, enabled: bool) {
        if enabled {
            self.0 |= Self::IS_OBJECT_BIT;
        } else {
            self.0 &= !Self::IS_OBJECT_BIT;
        }
    }

    /// Returns the raw `u8` flags byte.
    ///
    /// # Returns
    /// Packed `u8` bitmask.
    #[must_use]
    pub const fn raw(self) -> u8 {
        self.0
    }
}

/// Stable 32-byte `#[repr(C)]` vector descriptor header directly addressable from `LLVM` `IR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct VecHeader {
    /// Homogeneous element storage type (`Logical`, `Int`, `Double`, etc.).
    pub elem_kind: VecElemKind,
    /// Fast-path `no_na` and `is_object` bitflags.
    pub flags: VecFlags,
    /// Array rank (`1` for plain vector, `2` for matrix, `k` for N-D array).
    pub rank: u8,
    /// Reserved alignment byte (always `0`).
    pub reserved: u8,
    /// Saturating `COW` reference-count state machine word.
    pub refcount: RefCountWord,
    /// Total element count (`64`-bit R long-vector capable).
    pub len: u64,
    /// Pointer-width-invariant 64-bit contiguous element payload base address (`0` when empty;
    /// zero-extended 32-bit linear-memory offset on `wasm32`, full 64-bit address on native/`wasm64`).
    pub data_addr: u64,
    /// Optional 1-based attribute table handle (`0` when unattributed).
    pub attr_handle: u32,
    /// Explicit trailing padding ensuring identical 32-byte layout and offsets across 32/64-bit targets.
    pub pad: u32,
}

impl VecHeader {
    /// Constructs a fresh [`RefCountWord::UNIQUE`] [`VecHeader`].
    ///
    /// # Arguments
    /// * `elem_kind` - Element storage domain.
    /// * `len` - Element count.
    /// * `no_na` - Initial `no_na` fast-path guarantee.
    /// * `data_addr` - Contiguous slice address (`u64` linear or virtual address).
    ///
    /// # Returns
    /// Newly initialized 1-D [`VecHeader`] with `refcount = 1`.
    #[must_use]
    pub const fn new_unique(elem_kind: VecElemKind, len: u64, no_na: bool, data_addr: u64) -> Self {
        Self {
            elem_kind,
            flags: VecFlags::new(no_na, false),
            rank: 1,
            reserved: 0,
            refcount: RefCountWord::UNIQUE,
            len,
            data_addr,
            attr_handle: 0,
            pad: 0,
        }
    }

    /// Validates that `self.data_addr` fits within the address space of `width`.
    ///
    /// # Arguments
    /// * `width` - Target [`PointerWidth`] (`Bits32` vs `Bits64`).
    ///
    /// # Returns
    /// `Some(addr)` when `self.data_addr` fits `width` (`<= u32::MAX` for `Bits32`), else `None`.
    #[must_use]
    pub const fn data_addr_for_width(self, width: PointerWidth) -> Option<u64> {
        match width {
            PointerWidth::Bits32 => {
                if self.data_addr <= 0xffff_ffff {
                    Some(self.data_addr)
                } else {
                    None
                }
            }
            PointerWidth::Bits64 => Some(self.data_addr),
        }
    }
}

/// Universal 16-byte `#[repr(C)]` R runtime value (`Sexp`).
///
/// Calling-convention representation:
/// - `System V AMD64` (`x86_64` Linux/macOS/BSD) & `AAPCS64` (`aarch64` macOS/Linux/Windows):
///   passed and returned directly in two 64-bit registers.
/// - Microsoft `x64` (`x86_64-pc-windows-msvc` / `arm64ec-pc-windows-msvc`): aggregates `> 8` bytes
///   are passed by hidden pointer (`ptr`) and returned via a caller-allocated `sret` slot in `RCX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(C)]
pub struct Sexp {
    /// Value domain tag.
    pub tag: SexpTag,
    /// Fast-path `no_na` and `is_object` flags.
    pub flags: VecFlags,
    /// Auxiliary 16-bit metadata (`1` when `StrScalar` is `Present`, `0` when `NA_character_`).
    pub aux: u16,
    /// Upper 32-bit payload word (reserved / `0` for standard variants).
    pub hi: u32,
    /// Primary 64-bit payload (raw IEEE-754 float bits, sign-extended integer, or 1-based handle).
    pub lo: u64,
}

/// Decoded safe Rust view of a [`Sexp`] value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodedSexp {
    /// Singleton `NULL`.
    Null,
    /// Unboxed scalar `RLogical`.
    Logical(
        /// Scalar three-valued logical payload.
        RLogical,
    ),
    /// Unboxed scalar `RInteger`.
    Int(
        /// Scalar checked 32-bit integer payload.
        RInteger,
    ),
    /// Unboxed scalar `RDouble` (preserving `NA_real_` payload `1954` vs `NaN`).
    Double(
        /// Scalar bit-exact IEEE-754 double payload.
        RDouble,
    ),
    /// Unboxed scalar `RRaw`.
    Raw(
        /// Scalar unsigned byte payload.
        RRaw,
    ),
    /// Unboxed scalar `InternedStr`.
    Str(
        /// Scalar interned character payload.
        InternedStr,
    ),
    /// Heap vector or list handle.
    Vector(
        /// Arena [`VecId`] handle.
        VecId,
    ),
    /// Compact arithmetic sequence handle.
    CompactSeq(
        /// Arena [`SeqId`] handle.
        SeqId,
    ),
    /// Lexical environment handle.
    Environment(
        /// Arena [`EnvId`] handle.
        EnvId,
    ),
    /// Lazy evaluation promise handle.
    Promise(
        /// Arena [`PromiseId`] handle.
        PromiseId,
    ),
    /// Lexical closure handle.
    Closure(
        /// Arena [`ClosureId`] handle.
        ClosureId,
    ),
    /// `S4` class instance handle.
    S4Object(
        /// Arena [`S4ObjId`] handle.
        S4ObjId,
    ),
}

impl Default for Sexp {
    /// Returns [`Sexp::NULL`].
    ///
    /// # Returns
    /// Singleton `NULL` [`Sexp`].
    fn default() -> Self {
        Self::NULL
    }
}

impl Sexp {
    /// Canonical singleton `NULL` value.
    pub const NULL: Self = Self {
        tag: SexpTag::Null,
        flags: VecFlags::new(true, false),
        aux: 0,
        hi: 0,
        lo: 0,
    };

    /// Encodes a scalar [`RLogical`] into an immediate [`Sexp`].
    ///
    /// # Arguments
    /// * `val` - Three-valued logical (`False`, `True`, or `Na`).
    ///
    /// # Returns
    /// Immediate `LogicalScalar` [`Sexp`].
    #[must_use]
    pub const fn logical(val: RLogical) -> Self {
        let code: u64 = match val {
            RLogical::False => 0,
            RLogical::True => 1,
            RLogical::Na => 2,
        };
        Self {
            tag: SexpTag::LogicalScalar,
            flags: VecFlags::new(!val.is_na(), false),
            aux: 0,
            hi: 0,
            lo: code,
        }
    }

    /// Encodes a scalar [`RInteger`] into an immediate [`Sexp`].
    ///
    /// # Arguments
    /// * `val` - Checked 32-bit R integer (`i32::MIN` == `NA_integer_`).
    ///
    /// # Returns
    /// Immediate `IntScalar` [`Sexp`].
    #[must_use]
    pub fn int(val: RInteger) -> Self {
        let bits = u64::from(val.raw_abi().cast_unsigned());
        Self {
            tag: SexpTag::IntScalar,
            flags: VecFlags::new(!val.is_na(), false),
            aux: 0,
            hi: 0,
            lo: bits,
        }
    }

    /// Encodes a scalar [`RDouble`] (preserving bit-exact `NA_real_` vs `NaN`) into [`Sexp`].
    ///
    /// # Arguments
    /// * `val` - IEEE-754 R double value.
    ///
    /// # Returns
    /// Immediate `DoubleScalar` [`Sexp`].
    #[must_use]
    pub const fn double(val: RDouble) -> Self {
        Self {
            tag: SexpTag::DoubleScalar,
            flags: VecFlags::new(!val.is_na_or_nan(), false),
            aux: 0,
            hi: 0,
            lo: val.to_bits(),
        }
    }

    /// Encodes a scalar [`RRaw`] byte into an immediate [`Sexp`].
    ///
    /// # Arguments
    /// * `val` - Unsigned 8-bit raw byte.
    ///
    /// # Returns
    /// Immediate `RawScalar` [`Sexp`].
    #[must_use]
    pub fn raw_byte(val: RRaw) -> Self {
        Self {
            tag: SexpTag::RawScalar,
            flags: VecFlags::new(true, false),
            aux: 0,
            hi: 0,
            lo: u64::from(val.byte()),
        }
    }

    /// Encodes a scalar [`InternedStr`] into an immediate [`Sexp`].
    ///
    /// # Arguments
    /// * `val` - Interned string or `NA_character_`.
    ///
    /// # Returns
    /// Immediate `StrScalar` [`Sexp`].
    #[must_use]
    pub fn str_scalar(val: InternedStr) -> Self {
        match val {
            InternedStr::Na => Self {
                tag: SexpTag::StrScalar,
                flags: VecFlags::new(false, false),
                aux: 0,
                hi: 0,
                lo: 0,
            },
            InternedStr::Present(sym) => Self {
                tag: SexpTag::StrScalar,
                flags: VecFlags::new(true, false),
                aux: 1,
                hi: 0,
                lo: u64::from(sym.raw()),
            },
        }
    }

    /// Wraps a heap [`VecId`] handle into a [`Sexp`].
    ///
    /// # Arguments
    /// * `id` - Heap vector handle.
    /// * `flags` - Cached `no_na` and `is_object` flags.
    ///
    /// # Returns
    /// `Vector`-tagged [`Sexp`].
    #[must_use]
    pub fn vector(id: VecId, flags: VecFlags) -> Self {
        Self {
            tag: SexpTag::Vector,
            flags,
            aux: 0,
            hi: 0,
            lo: u64::from(id.raw()),
        }
    }

    /// Wraps a compact sequence [`SeqId`] handle into a [`Sexp`].
    ///
    /// # Arguments
    /// * `id` - Compact sequence arena handle.
    ///
    /// # Returns
    /// `CompactSeq`-tagged [`Sexp`].
    #[must_use]
    pub fn compact_seq(id: SeqId) -> Self {
        Self {
            tag: SexpTag::CompactSeq,
            flags: VecFlags::new(true, false),
            aux: 0,
            hi: 0,
            lo: u64::from(id.raw()),
        }
    }

    /// Wraps a lexical [`EnvId`] handle into a [`Sexp`].
    ///
    /// # Arguments
    /// * `id` - Environment frame handle.
    ///
    /// # Returns
    /// `Environment`-tagged [`Sexp`].
    #[must_use]
    pub fn environment(id: EnvId) -> Self {
        Self {
            tag: SexpTag::Environment,
            flags: VecFlags::new(true, false),
            aux: 0,
            hi: 0,
            lo: u64::from(id.raw()),
        }
    }

    /// Wraps a lazy [`PromiseId`] handle into a [`Sexp`].
    ///
    /// # Arguments
    /// * `id` - Promise slot handle.
    ///
    /// # Returns
    /// `Promise`-tagged [`Sexp`].
    #[must_use]
    pub fn promise(id: PromiseId) -> Self {
        Self {
            tag: SexpTag::Promise,
            flags: VecFlags::new(false, false),
            aux: 0,
            hi: 0,
            lo: u64::from(id.raw()),
        }
    }

    /// Wraps a [`ClosureId`] handle into a [`Sexp`].
    ///
    /// # Arguments
    /// * `id` - Closure slot handle.
    ///
    /// # Returns
    /// `Closure`-tagged [`Sexp`].
    #[must_use]
    pub fn closure(id: ClosureId) -> Self {
        Self {
            tag: SexpTag::Closure,
            flags: VecFlags::new(true, false),
            aux: 0,
            hi: 0,
            lo: u64::from(id.raw()),
        }
    }

    /// Wraps an [`S4ObjId`] instance handle into a [`Sexp`] with `IS_OBJECT` enabled.
    ///
    /// # Arguments
    /// * `id` - `S4` instance handle.
    ///
    /// # Returns
    /// `S4Object`-tagged [`Sexp`].
    #[must_use]
    pub fn s4_object(id: S4ObjId) -> Self {
        Self {
            tag: SexpTag::S4Object,
            flags: VecFlags::new(true, true),
            aux: 0,
            hi: 0,
            lo: u64::from(id.raw()),
        }
    }

    /// Returns `true` when this [`Sexp`] is `NULL`.
    ///
    /// # Returns
    /// `true` iff `self.tag == SexpTag::Null`.
    #[must_use]
    pub const fn is_null(self) -> bool {
        matches!(self.tag, SexpTag::Null)
    }

    /// Decodes this [`Sexp`] into a strongly-typed [`DecodedSexp`] (`None` if handle bits are `0`).
    ///
    /// # Returns
    /// `Some(DecodedSexp)` for well-formed values, or `None` if a handle-bearing tag carries `0`.
    #[must_use]
    pub fn decode(self) -> Option<DecodedSexp> {
        let low_u32 = u32::try_from(self.lo).ok();
        match self.tag {
            SexpTag::Null => Some(DecodedSexp::Null),
            SexpTag::LogicalScalar => {
                let l = match self.lo {
                    0 => RLogical::False,
                    1 => RLogical::True,
                    _ => RLogical::Na,
                };
                Some(DecodedSexp::Logical(l))
            }
            SexpTag::IntScalar => {
                let raw_u32 = low_u32?;
                Some(DecodedSexp::Int(RInteger::from_raw_abi(
                    raw_u32.cast_signed(),
                )))
            }
            SexpTag::DoubleScalar => Some(DecodedSexp::Double(RDouble::from_raw_bits(self.lo))),
            SexpTag::RawScalar => {
                let b = u8::try_from(self.lo).ok()?;
                Some(DecodedSexp::Raw(RRaw::new(b)))
            }
            SexpTag::StrScalar => {
                if self.aux == 0 {
                    Some(DecodedSexp::Str(InternedStr::Na))
                } else {
                    let sym = low_u32.and_then(SymbolId::from_raw)?;
                    Some(DecodedSexp::Str(InternedStr::Present(sym)))
                }
            }
            SexpTag::Vector => low_u32.and_then(VecId::from_raw).map(DecodedSexp::Vector),
            SexpTag::CompactSeq => low_u32
                .and_then(SeqId::from_raw)
                .map(DecodedSexp::CompactSeq),
            SexpTag::Environment => low_u32
                .and_then(EnvId::from_raw)
                .map(DecodedSexp::Environment),
            SexpTag::Promise => low_u32
                .and_then(PromiseId::from_raw)
                .map(DecodedSexp::Promise),
            SexpTag::Closure => low_u32
                .and_then(ClosureId::from_raw)
                .map(DecodedSexp::Closure),
            SexpTag::S4Object => low_u32
                .and_then(S4ObjId::from_raw)
                .map(DecodedSexp::S4Object),
        }
    }
}

/// `extern "C"` constructor returning singleton `NULL` [`Sexp`].
///
/// # Returns
/// [`Sexp::NULL`].
#[must_use]
pub const extern "C" fn rook_rt_sexp_null() -> Sexp {
    Sexp::NULL
}

/// `extern "C"` constructor wrapping a raw 32-bit R integer (`i32::MIN` = `NA_integer_`).
///
/// # Arguments
/// * `raw` - Signed 32-bit integer value.
///
/// # Returns
/// Immediate `IntScalar` [`Sexp`].
#[must_use]
pub extern "C" fn rook_rt_sexp_from_int(raw: i32) -> Sexp {
    Sexp::int(RInteger::from_raw_abi(raw))
}

/// `extern "C"` constructor wrapping raw IEEE-754 `f64` bits into [`Sexp`].
///
/// # Arguments
/// * `bits` - Exact 64-bit IEEE-754 bit pattern.
///
/// # Returns
/// Immediate `DoubleScalar` [`Sexp`].
#[must_use]
pub const extern "C" fn rook_rt_sexp_from_double_bits(bits: u64) -> Sexp {
    Sexp::double(RDouble::from_raw_bits(bits))
}

/// `extern "C"` inline helper checking whether `word` represents unique single ownership (`1`).
///
/// # Arguments
/// * `word` - Reference-count word from [`VecHeader`].
///
/// # Returns
/// `true` iff `word == RefCountWord::UNIQUE`.
#[must_use]
pub const extern "C" fn rook_rt_refcount_is_unique(word: RefCountWord) -> bool {
    word.is_unique()
}

/// `extern "C"` helper incrementing `word` with saturation at [`RefCountWord::IMMORTAL`].
///
/// # Arguments
/// * `word` - Current [`RefCountWord`].
///
/// # Returns
/// Incremented [`RefCountWord`].
#[must_use]
pub const extern "C" fn rook_rt_refcount_retain(word: RefCountWord) -> RefCountWord {
    word.retain()
}

/// `extern "C"` helper decrementing `word` and signaling whether backing memory must be freed.
///
/// # Arguments
/// * `word` - Current [`RefCountWord`].
///
/// # Returns
/// [`AbiReleaseResult`] containing the updated count and deallocation flag.
#[must_use]
pub extern "C" fn rook_rt_refcount_release(word: RefCountWord) -> AbiReleaseResult {
    let (next, outcome) = word.release();
    AbiReleaseResult {
        next,
        should_deallocate: outcome == ReleaseOutcome::Deallocate,
    }
}

/// `extern "C"` helper mutating a [`VecHeader`]'s reference count via `retain`.
///
/// # Arguments
/// * `header` - Mutable reference to a `#[repr(C)]` [`VecHeader`].
pub const extern "C" fn rook_rt_vec_header_retain(header: &mut VecHeader) {
    header.refcount = header.refcount.retain();
}

/// `extern "C"` helper mutating a [`VecHeader`]'s reference count via `release`.
///
/// # Arguments
/// * `header` - Mutable reference to a `#[repr(C)]` [`VecHeader`].
///
/// # Returns
/// `true` when the vector transitioned from `Unique` (`1`) to deallocated.
#[must_use]
pub extern "C" fn rook_rt_vec_header_release(header: &mut VecHeader) -> bool {
    let (next, outcome) = header.refcount.release();
    header.refcount = next;
    outcome == ReleaseOutcome::Deallocate
}

/// Calling-convention-neutral `extern "C"` helper writing [`Sexp::NULL`] into `out_slot`.
///
/// Uses a single pointer argument (`RCX` on `Win64`, `RDI` on `SysV`, `X0` on `AAPCS64`),
/// avoiding 16-byte aggregate `sret` differences across `x86_64-pc-windows-msvc` and Unix.
///
/// # Arguments
/// * `out_slot` - Mutable destination [`Sexp`] reference.
pub const extern "C" fn rook_rt_sexp_write_null_out(out_slot: &mut Sexp) {
    *out_slot = Sexp::NULL;
}

/// Calling-convention-neutral `extern "C"` helper writing an `IntScalar` [`Sexp`] into `out_slot`.
///
/// # Arguments
/// * `out_slot` - Mutable destination [`Sexp`] reference.
/// * `raw` - Signed 32-bit R integer (`i32::MIN` == `NA_integer_`).
pub extern "C" fn rook_rt_sexp_write_int_out(out_slot: &mut Sexp, raw: i32) {
    *out_slot = rook_rt_sexp_from_int(raw);
}

/// Calling-convention-neutral `extern "C"` helper writing a `DoubleScalar` [`Sexp`] into `out_slot`.
///
/// # Arguments
/// * `out_slot` - Mutable destination [`Sexp`] reference.
/// * `bits` - Exact 64-bit IEEE-754 double bit pattern.
pub const extern "C" fn rook_rt_sexp_write_double_bits_out(out_slot: &mut Sexp, bits: u64) {
    *out_slot = rook_rt_sexp_from_double_bits(bits);
}

/// Compile-time C-ABI size, alignment, and field-offset verification across 32-bit (`wasm32`) and
/// 64-bit (`LP64`, `LLP64`, `wasm64`) targets.
const _: () = {
    assert!(core::mem::size_of::<RefCountWord>() == 4);
    assert!(core::mem::align_of::<RefCountWord>() == 4);
    assert!(core::mem::size_of::<AbiReleaseResult>() == 8);
    assert!(core::mem::align_of::<AbiReleaseResult>() == 4);
    assert!(core::mem::size_of::<Sexp>() == 16);
    assert!(core::mem::align_of::<Sexp>() == 8);
    assert!(core::mem::size_of::<VecHeader>() == 32);
    assert!(core::mem::align_of::<VecHeader>() == 8);
    assert!(core::mem::offset_of!(VecHeader, elem_kind) == 0);
    assert!(core::mem::offset_of!(VecHeader, flags) == 1);
    assert!(core::mem::offset_of!(VecHeader, rank) == 2);
    assert!(core::mem::offset_of!(VecHeader, reserved) == 3);
    assert!(core::mem::offset_of!(VecHeader, refcount) == 4);
    assert!(core::mem::offset_of!(VecHeader, len) == 8);
    assert!(core::mem::offset_of!(VecHeader, data_addr) == 16);
    assert!(core::mem::offset_of!(VecHeader, attr_handle) == 24);
    assert!(core::mem::offset_of!(VecHeader, pad) == 28);
};
