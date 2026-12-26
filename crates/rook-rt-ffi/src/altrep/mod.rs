// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Extensible, strongly-typed `AltRep` deferred and virtual vector protocol (`rook-rt-ffi::altrep`).
//!
//! Generalizes [`rook_rt_core::CompactSeqDesc`] into a clean-room trait-based virtual vector architecture
//! ([`AltRepBacking`], [`AltRepVector`], [`AltRepRegistry`]) with zero raw `SEXPREC` exposure:
//! 1. [`CompactArithSeqAltRep`]: `O(1)` arithmetic progressions (`1:N`, `seq.int`).
//! 2. [`ConstantRepAltRep`]: `O(1)` repeated scalar vectors (`rep(val, N)`).
//! 3. [`DeferredCoerceAltRep`]: Lazy zero-allocation `as.character(1L:N)` and `as.double(int_vec)`.
//! 4. [`ReadOnlySliceViewAltRep`]: Zero-copy read-only `f64`/`i32` and little-endian byte views
//!    (`mmap`, WebAssembly `Float64Array`, and `RDS` lazy columns) materializing only on mutation.
//! 5. [`ForeignCAltRepBacking`]: Custom `C23` (`rook_ext.h`) and Rust embedder
//!    [`rook_core::AltRepClassId`] registrations with deterministic `ExternalPtr`-style state finalizers.

/// Lazy `DeferredCoerceAltRep` coercions and zero-copy `ReadOnlySliceViewAltRep` buffer views.
///
mod coerce_slice;
/// Built-in `CompactArithSeqAltRep` progressions and `ConstantRepAltRep` scalar repetitions.
///
mod compact_const;
/// `C23` `RookAltRepClassVtable` callback table and `ForeignCAltRepBacking` implementation.
///
mod foreign_c;

pub use coerce_slice::{
    DeferredCoerceAltRep, DeferredCoerceSource, DeferredCoerceTarget, ReadOnlySliceViewAltRep,
    SliceViewPayload,
};
pub use compact_const::{
    ArithSeqElemMode, CompactArithSeqAltRep, ConstantRepAltRep, ConstantRepScalar,
    rdouble_to_rinteger_lossy, u64_to_f64_lossless_hi_lo,
};
pub use foreign_c::{
    AltRepVector, ForeignCAltRepBacking, RookAltRepClassVtable, RookAltRepExtractRegionF64Fn,
    RookAltRepFastSumF64Fn, RookAltRepGetF64Fn, RookAltRepGetI32Fn, RookAltRepGetUtf8Fn,
};

use crate::ffi_handle::RookExtPtrFinalizerFn;
use core::fmt;
use rook_core::{AltRepClassId, AltRepInstanceId, RDouble, RInteger};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::{RefCountWord, VecElemKind};
use rook_rt_core::heap::VecData;
use rook_rt_core::seq::CompactSeqDesc;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Known element ordering metadata reported by [`AltRepBacking::is_sorted`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Sortedness {
    /// Ordering has not been computed or proven (`0`).
    #[default]
    Unknown = 0,
    /// Non-decreasing order (`x[i] <= x[i + 1]`) with any `NA` values at the end (`1`).
    Increasing = 1,
    /// Non-decreasing order with `NA` values placed at the beginning (`2`).
    IncreasingNaFirst = 2,
    /// Non-increasing order (`x[i] >= x[i + 1]`) with any `NA` values at the end (`3`).
    Decreasing = 3,
    /// Non-increasing order with `NA` values placed at the beginning (`4`).
    DecreasingNaFirst = 4,
    /// Proven to contain at least one strict ordering inversion (`5`).
    KnownUnsorted = 5,
}

impl Sortedness {
    /// Converts a `#[repr(u8)]` wire or `C23` integer code into [`Sortedness`].
    ///
    /// # Arguments
    /// * `code` - Raw sortedness discriminant byte.
    ///
    /// # Returns
    /// Matching [`Sortedness`] (`Unknown` for unrecognized codes).
    #[must_use]
    pub const fn from_u8(code: u8) -> Self {
        match code {
            1 => Self::Increasing,
            2 => Self::IncreasingNaFirst,
            3 => Self::Decreasing,
            4 => Self::DecreasingNaFirst,
            5 => Self::KnownUnsorted,
            _ => Self::Unknown,
        }
    }

    /// Returns the `u8` discriminant code for this [`Sortedness`].
    ///
    /// # Returns
    /// Canonical `u8` code in `0..=5`.
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::Increasing => 1,
            Self::IncreasingNaFirst => 2,
            Self::Decreasing => 3,
            Self::DecreasingNaFirst => 4,
            Self::KnownUnsorted => 5,
        }
    }

    /// Returns `true` when elements are proven sorted in either direction.
    ///
    /// # Returns
    /// `true` for `Increasing*` or `Decreasing*` variants.
    #[must_use]
    pub const fn is_known_sorted(self) -> bool {
        matches!(
            self,
            Self::Increasing | Self::IncreasingNaFirst | Self::Decreasing | Self::DecreasingNaFirst
        )
    }
}

/// Clean-room virtual/deferred vector protocol generalizing [`CompactSeqDesc`].
pub trait AltRepBacking: fmt::Debug {
    /// Returns the logical 64-bit element count (`length(x)`).
    ///
    /// # Returns
    /// Element count (`u64`, supporting 64-bit long vectors `> 2^31 - 1`).
    fn len(&self) -> u64;

    /// Returns `true` when the virtual vector contains zero elements (`self.len() == 0`).
    ///
    /// # Returns
    /// `true` if `self.len() == 0`, otherwise `false`.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the logical element storage kind (`Int`, `Double`, `Logical`, `Character`, etc.).
    ///
    /// # Returns
    /// [`VecElemKind`] reported to R's `typeof(x)`.
    fn elem_kind(&self) -> VecElemKind;

    /// Returns `true` when this vector is proven free of `NA` (and `NaN` for floating-point).
    ///
    /// # Returns
    /// `true` if `NO_NA` fast loops may skip missingness checks.
    fn is_known_no_na(&self) -> bool;

    /// Reports known element ordering metadata (`sort` / `is.unsorted` fast paths).
    ///
    /// # Returns
    /// [`Sortedness`] state.
    fn is_sorted(&self) -> Sortedness;

    /// Reads the 0-based element at `idx_0` coerced or widened to [`RDouble`].
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index (`0 <= idx_0 < self.len()`).
    ///
    /// # Returns
    /// Element value as [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `idx_0 >= self.len()` or element kind is non-numeric.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble>;

    /// Reads the 0-based element at `idx_0` coerced or narrowed to [`RInteger`].
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index (`0 <= idx_0 < self.len()`).
    ///
    /// # Returns
    /// Element value as [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `idx_0 >= self.len()` or element kind is incompatible.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger>;

    /// Reads the 0-based element at `idx_0` extracted as `Option<String>` (`None` == `NA_character_`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index (`0 <= idx_0 < self.len()`).
    ///
    /// # Returns
    /// `Some(String)` for non-missing text or `None` for `NA`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `idx_0 >= self.len()`.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>>;

    /// Optional `O(1)` closed-form `sum(as.numeric(x), na.rm = na_rm)` accelerator.
    ///
    /// # Arguments
    /// * `na_rm` - Whether missing values should be skipped (`na.rm = TRUE`).
    ///
    /// # Returns
    /// `Some(sum)` when computable without scanning all elements, or `None` to fall back.
    fn fast_sum_f64(&self, na_rm: bool) -> Option<RDouble>;

    /// Optional `O(1)` closed-form `(min(x), max(x))` accelerator when non-empty and `NA`-free.
    ///
    /// # Returns
    /// `Some((min_val, max_val))` when available in `O(1)`, or `None` when empty/unknown.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)>;

    /// Copies a contiguous window `[start_0 .. start_0 + count]` as [`RDouble`]s into `out`.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination buffer defining the maximum window size.
    ///
    /// # Returns
    /// Number of elements written (`0` if `start_0 >= self.len()`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if elements cannot be projected to [`RDouble`].
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize>;

    /// Materializes the entire virtual vector into an eager [`VecData`] payload for `RtHeap`.
    ///
    /// # Returns
    /// Materialized [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len()` exceeds materialization memory limits.
    fn materialize(&self) -> RookResult<VecData>;

    /// Serializes compact `AltRep` reconstruction state bytes for `RDS` Format Version 3 streams.
    ///
    /// # Returns
    /// `Ok(Some(bytes))` when compact serialization is supported, or `Ok(None)` to materialize.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if custom state serialization fails.
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>>;
}

/// Validates `idx_0 < total_len`, returning an out-of-bounds [`RookError::Runtime`] otherwise.
///
/// # Arguments
/// * `idx_0` - Zero-based requested index.
/// * `total_len` - Vector element count.
///
/// # Returns
/// `Ok(())` when `idx_0 < total_len`.
///
/// # Errors
/// Returns [`RookError::Runtime`] when `idx_0 >= total_len`.
pub(super) fn check_altrep_bounds(idx_0: u64, total_len: u64) -> RookResult<()> {
    if idx_0 >= total_len {
        return Err(RookError::Runtime {
            message: format!("AltRep index {idx_0} out of bounds for length {total_len}"),
            span: None,
        });
    }
    Ok(())
}

/// Validates `len <= CompactSeqDesc::MAX_MATERIALIZE_LEN` and converts to `usize`.
///
/// # Arguments
/// * `len` - Candidate element count to materialize in heap memory.
///
/// # Returns
/// Materializable `usize` capacity.
///
/// # Errors
/// Returns [`RookError::Runtime`] when `len > CompactSeqDesc::MAX_MATERIALIZE_LEN`.
pub(super) fn check_materialize_cap(len: u64) -> RookResult<usize> {
    if len > CompactSeqDesc::MAX_MATERIALIZE_LEN {
        return Err(RookError::Runtime {
            message: format!("AltRep vector of length {len} is too large to materialize in memory"),
            span: None,
        });
    }
    Ok(usize::try_from(len).unwrap_or(0))
}

/// Decodes 24 pre-validated little-endian `(start, step, len)` bytes into a [`CompactSeqDesc`].
///
/// # Arguments
/// * `bytes` - 24-byte slice encoding `(start: i64, step: i64, len: u64)` in little-endian order.
///
/// # Returns
/// Decoded [`CompactSeqDesc`] with unique reference count.
pub(super) fn decode_seq_24_le(bytes: &[u8]) -> CompactSeqDesc {
    let mut start_bytes = [0_u8; 8];
    start_bytes.copy_from_slice(bytes.get(0..8).unwrap_or(&[0; 8]));
    let mut stride_bytes = [0_u8; 8];
    stride_bytes.copy_from_slice(bytes.get(8..16).unwrap_or(&[0; 8]));
    let mut count_bytes = [0_u8; 8];
    count_bytes.copy_from_slice(bytes.get(16..24).unwrap_or(&[0; 8]));
    CompactSeqDesc {
        start: i64::from_le_bytes(start_bytes),
        step: i64::from_le_bytes(stride_bytes),
        len: u64::from_le_bytes(count_bytes),
        refcount: RefCountWord::UNIQUE,
    }
}

/// Appends `(seq.start, seq.step, seq.len)` as 24 little-endian bytes to `buf`.
///
/// # Arguments
/// * `seq` - Source [`CompactSeqDesc`].
/// * `buf` - Destination byte buffer.
pub(super) fn encode_seq_24_le(seq: &CompactSeqDesc, buf: &mut Vec<u8>) {
    buf.extend_from_slice(&seq.start.to_le_bytes());
    buf.extend_from_slice(&seq.step.to_le_bytes());
    buf.extend_from_slice(&seq.len.to_le_bytes());
}

/// Decodes 4-byte little-endian `i32` chunks into an `Rc<[RInteger]>`.
///
/// # Arguments
/// * `bytes` - Raw little-endian `i32` byte payload.
/// * `err_msg` - Diagnostic message returned when `bytes.len()` is not a multiple of `4`.
///
/// # Returns
/// Shared `Rc<[RInteger]>` slice.
///
/// # Errors
/// Returns [`RookError::Runtime`] when `bytes.len()` is not divisible by `4`.
pub(super) fn decode_le_i32_rc(bytes: &[u8], err_msg: &'static str) -> RookResult<Rc<[RInteger]>> {
    let (chunks, rem) = bytes.as_chunks::<4>();
    if !rem.is_empty() {
        return Err(RookError::Runtime {
            message: err_msg.to_owned(),
            span: None,
        });
    }
    let mut ints = Vec::with_capacity(chunks.len());
    for &chunk in chunks {
        ints.push(RInteger::from_raw_abi(i32::from_le_bytes(chunk)));
    }
    Ok(Rc::from(ints))
}

/// Deserializer callback reconstructing an `Rc<dyn AltRepBacking>` from serialized `RDS` bytes.
pub type AltRepStateDeserializer = fn(&[u8]) -> RookResult<Rc<dyn AltRepBacking>>;

/// Registered class metadata inside [`AltRepRegistry`].
#[derive(Debug, Clone)]
pub struct AltRepClassDescriptor {
    /// Assigned 1-based [`AltRepClassId`].
    pub id: AltRepClassId,
    /// Class identifier within `package_name`.
    pub class_name: String,
    /// Defining package or embedder name.
    pub package_name: String,
    /// Optional `RDS` state deserializer callback.
    pub deserializer: Option<AltRepStateDeserializer>,
    /// Optional `C23` foreign vtable when registered through `rook_ext.h`.
    pub foreign_vtable: Option<RookAltRepClassVtable>,
}

/// Session-scoped registry of built-in, Rust-embedder, and `C23` `rook_ext.h` `AltRep` classes.
#[derive(Debug, Clone)]
pub struct AltRepRegistry {
    /// Registered class descriptors indexed by `AltRepClassId::zero_index()`.
    classes: Vec<AltRepClassDescriptor>,
    /// Lookup index `(package_name, class_name) -> AltRepClassId`.
    by_qualified_name: BTreeMap<(String, String), AltRepClassId>,
    /// Next 1-based raw `u32` for [`AltRepInstanceId`] allocation.
    next_instance_raw: u32,
}

impl Default for AltRepRegistry {
    /// Creates an [`AltRepRegistry`] pre-populated with the four built-in `base` `AltRep` classes.
    ///
    /// # Returns
    /// Initialized [`AltRepRegistry`].
    fn default() -> Self {
        Self::new()
    }
}

/// Deserializes [`CompactArithSeqAltRep`] into a trait object for [`AltRepRegistry`].
///
/// # Arguments
/// * `bytes` - State bytes.
///
/// # Returns
/// Trait-object [`AltRepBacking`].
///
/// # Errors
/// Propagates [`CompactArithSeqAltRep::deserialize_state`] errors.
fn deser_compact_arith(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
    Ok(Rc::new(CompactArithSeqAltRep::deserialize_state(bytes)?))
}

/// Deserializes [`ConstantRepAltRep`] into a trait object for [`AltRepRegistry`].
///
/// # Arguments
/// * `bytes` - State bytes.
///
/// # Returns
/// Trait-object [`AltRepBacking`].
///
/// # Errors
/// Propagates [`ConstantRepAltRep::deserialize_state`] errors.
fn deser_constant_rep(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
    Ok(Rc::new(ConstantRepAltRep::deserialize_state(bytes)?))
}

/// Deserializes [`DeferredCoerceAltRep`] into a trait object for [`AltRepRegistry`].
///
/// # Arguments
/// * `bytes` - State bytes.
///
/// # Returns
/// Trait-object [`AltRepBacking`].
///
/// # Errors
/// Propagates [`DeferredCoerceAltRep::deserialize_state`] errors.
fn deser_deferred_coerce(bytes: &[u8]) -> RookResult<Rc<dyn AltRepBacking>> {
    Ok(Rc::new(DeferredCoerceAltRep::deserialize_state(bytes)?))
}

impl AltRepRegistry {
    /// Built-in [`AltRepClassId`] (`1`) for [`CompactArithSeqAltRep`].
    pub const CLASS_COMPACT_ARITH_SEQ: u32 = 1;
    /// Built-in [`AltRepClassId`] (`2`) for [`ConstantRepAltRep`].
    pub const CLASS_CONSTANT_REP: u32 = 2;
    /// Built-in [`AltRepClassId`] (`3`) for [`DeferredCoerceAltRep`].
    pub const CLASS_DEFERRED_COERCE: u32 = 3;
    /// Built-in [`AltRepClassId`] (`4`) for [`ReadOnlySliceViewAltRep`].
    pub const CLASS_READONLY_SLICE_VIEW: u32 = 4;

    /// Constructs a new [`AltRepRegistry`] with all four built-in `base` classes registered.
    ///
    /// # Returns
    /// Pre-populated [`AltRepRegistry`].
    #[must_use]
    pub fn new() -> Self {
        let mut reg = Self {
            classes: Vec::with_capacity(8),
            by_qualified_name: BTreeMap::new(),
            next_instance_raw: 1,
        };
        let _ = reg.register_rust_class("compact_arith_seq", "base", Some(deser_compact_arith));
        let _ = reg.register_rust_class("constant_rep", "base", Some(deser_constant_rep));
        let _ = reg.register_rust_class("deferred_coerce", "base", Some(deser_deferred_coerce));
        let _ = reg.register_rust_class("readonly_slice_view", "base", None);
        reg
    }

    /// Registers (or returns an existing matching) Rust-backed [`AltRepClassId`].
    ///
    /// # Arguments
    /// * `class_name` - Non-empty class identifier.
    /// * `package_name` - Non-empty owning package or embedder name.
    /// * `deserializer` - Optional `RDS` state deserializer callback.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `class_name` or `package_name` is empty.
    pub fn register_rust_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        deserializer: Option<AltRepStateDeserializer>,
    ) -> RookResult<AltRepClassId> {
        self.register_entry(class_name, package_name, deserializer, None)
    }

    /// Registers a `C23` `rook_ext.h` foreign [`RookAltRepClassVtable`].
    ///
    /// # Arguments
    /// * `class_name` - Non-empty class identifier.
    /// * `package_name` - Non-empty owning package name.
    /// * `vtable` - Foreign `C23` callback table.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if names are empty.
    pub fn register_foreign_c_class(
        &mut self,
        class_name: &str,
        package_name: &str,
        vtable: RookAltRepClassVtable,
    ) -> RookResult<AltRepClassId> {
        self.register_entry(class_name, package_name, None, Some(vtable))
    }

    /// Internal class registration routine shared by Rust and `C23` registrations.
    ///
    /// # Arguments
    /// * `class_name` - Class name.
    /// * `package_name` - Package name.
    /// * `deserializer` - Optional deserializer.
    /// * `foreign_vtable` - Optional C23 vtable.
    ///
    /// # Returns
    /// Assigned [`AltRepClassId`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `class_name` or `package_name` is empty.
    fn register_entry(
        &mut self,
        class_name: &str,
        package_name: &str,
        deserializer: Option<AltRepStateDeserializer>,
        foreign_vtable: Option<RookAltRepClassVtable>,
    ) -> RookResult<AltRepClassId> {
        if class_name.is_empty() || package_name.is_empty() {
            return Err(RookError::Runtime {
                message: "AltRep class_name and package_name must be non-empty".to_owned(),
                span: None,
            });
        }
        let key = (package_name.to_owned(), class_name.to_owned());
        if let Some(&existing) = self.by_qualified_name.get(&key) {
            let _ = self.classes.get_mut(existing.zero_index()).map(|slot| {
                if deserializer.is_some() {
                    slot.deserializer = deserializer;
                }
                if foreign_vtable.is_some() {
                    slot.foreign_vtable = foreign_vtable;
                }
            });
            return Ok(existing);
        }
        let id = AltRepClassId::from_zero_index(self.classes.len()).unwrap_or(AltRepClassId::MIN);
        self.classes.push(AltRepClassDescriptor {
            id,
            class_name: class_name.to_owned(),
            package_name: package_name.to_owned(),
            deserializer,
            foreign_vtable,
        });
        self.by_qualified_name.insert(key, id);
        Ok(id)
    }

    /// Looks up a registered [`AltRepClassDescriptor`] by [`AltRepClassId`].
    ///
    /// # Arguments
    /// * `id` - Target [`AltRepClassId`].
    ///
    /// # Returns
    /// Optional [`AltRepClassDescriptor`] reference.
    #[must_use]
    pub fn class_by_id(&self, id: AltRepClassId) -> Option<&AltRepClassDescriptor> {
        self.classes.get(id.zero_index())
    }

    /// Looks up a registered [`AltRepClassId`] by `(package_name, class_name)`.
    ///
    /// # Arguments
    /// * `package_name` - Owning package name.
    /// * `class_name` - Class name.
    ///
    /// # Returns
    /// Optional [`AltRepClassId`].
    #[must_use]
    pub fn lookup_class_id(&self, package_name: &str, class_name: &str) -> Option<AltRepClassId> {
        self.by_qualified_name
            .get(&(package_name.to_owned(), class_name.to_owned()))
            .copied()
    }

    /// Allocates a fresh monotonic [`AltRepInstanceId`].
    ///
    /// # Returns
    /// Fresh [`AltRepInstanceId`].
    pub fn next_instance_id(&mut self) -> AltRepInstanceId {
        let raw = self.next_instance_raw;
        self.next_instance_raw = self.next_instance_raw.saturating_add(1).max(1);
        AltRepInstanceId::from_raw(raw).unwrap_or(AltRepInstanceId::MIN)
    }

    /// Instantiates an [`AltRepVector`] for a registered [`AltRepClassId`] and [`AltRepBacking`].
    ///
    /// # Arguments
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `backing` - Shared [`AltRepBacking`] implementation.
    ///
    /// # Returns
    /// Constructed [`AltRepVector`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `class_id` is unknown.
    pub fn instantiate(
        &mut self,
        class_id: AltRepClassId,
        backing: Rc<dyn AltRepBacking>,
    ) -> RookResult<AltRepVector> {
        let Some(desc) = self.classes.get(class_id.zero_index()).cloned() else {
            return Err(RookError::Runtime {
                message: format!("unknown AltRepClassId {class_id}"),
                span: None,
            });
        };
        let inst_id = self.next_instance_id();
        Ok(AltRepVector::new(
            inst_id,
            class_id,
            desc.class_name,
            desc.package_name,
            backing,
        ))
    }

    /// Instantiates a foreign `C23` [`AltRepVector`] for a registered foreign class.
    ///
    /// # Arguments
    /// * `class_id` - Registered foreign [`AltRepClassId`].
    /// * `len` - Logical 64-bit element count.
    /// * `state_addr` - Opaque `void*` foreign state address.
    /// * `state_finalizer` - Optional deterministic C finalizer freeing `state_addr`.
    ///
    /// # Returns
    /// Constructed [`AltRepVector`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `class_id` is unknown or has no foreign vtable.
    pub fn instantiate_foreign_c(
        &mut self,
        class_id: AltRepClassId,
        len: u64,
        state_addr: usize,
        state_finalizer: Option<RookExtPtrFinalizerFn>,
    ) -> RookResult<AltRepVector> {
        let Some(desc) = self.classes.get(class_id.zero_index()).cloned() else {
            return Err(RookError::Runtime {
                message: format!("unknown foreign AltRepClassId {class_id}"),
                span: None,
            });
        };
        let Some(vtable) = desc.foreign_vtable else {
            return Err(RookError::Runtime {
                message: format!("AltRep class '{}' has no C23 vtable", desc.class_name),
                span: None,
            });
        };
        let backing = Rc::new(ForeignCAltRepBacking {
            len,
            state_addr,
            vtable,
            state_finalizer,
        });
        let inst_id = self.next_instance_id();
        Ok(AltRepVector::new(
            inst_id,
            class_id,
            desc.class_name,
            desc.package_name,
            backing,
        ))
    }

    /// Constructs a built-in [`CompactArithSeqAltRep`] [`AltRepVector`].
    ///
    /// # Arguments
    /// * `seq` - Arithmetic progression descriptor.
    /// * `mode` - Element mode (`Int32` or `Float64`).
    ///
    /// # Returns
    /// [`AltRepVector`].
    pub fn make_compact_arith_seq(
        &mut self,
        seq: CompactSeqDesc,
        mode: ArithSeqElemMode,
    ) -> AltRepVector {
        let cid =
            AltRepClassId::from_raw(Self::CLASS_COMPACT_ARITH_SEQ).unwrap_or(AltRepClassId::MIN);
        let inst_id = self.next_instance_id();
        AltRepVector::new(
            inst_id,
            cid,
            "compact_arith_seq",
            "base",
            Rc::new(CompactArithSeqAltRep::new(seq, mode)),
        )
    }

    /// Constructs a built-in [`ConstantRepAltRep`] [`AltRepVector`].
    ///
    /// # Arguments
    /// * `scalar` - Repeated scalar value.
    /// * `count` - Repetition count.
    ///
    /// # Returns
    /// [`AltRepVector`].
    pub fn make_constant_rep(&mut self, scalar: ConstantRepScalar, count: u64) -> AltRepVector {
        let cid = AltRepClassId::from_raw(Self::CLASS_CONSTANT_REP).unwrap_or(AltRepClassId::MIN);
        let inst_id = self.next_instance_id();
        AltRepVector::new(
            inst_id,
            cid,
            "constant_rep",
            "base",
            Rc::new(ConstantRepAltRep::new(scalar, count)),
        )
    }

    /// Constructs a built-in [`DeferredCoerceAltRep`] [`AltRepVector`].
    ///
    /// # Arguments
    /// * `coerce` - Configured [`DeferredCoerceAltRep`].
    ///
    /// # Returns
    /// [`AltRepVector`].
    pub fn make_deferred_coerce(&mut self, coerce: DeferredCoerceAltRep) -> AltRepVector {
        let cid =
            AltRepClassId::from_raw(Self::CLASS_DEFERRED_COERCE).unwrap_or(AltRepClassId::MIN);
        let inst_id = self.next_instance_id();
        AltRepVector::new(inst_id, cid, "deferred_coerce", "base", Rc::new(coerce))
    }

    /// Constructs a built-in [`ReadOnlySliceViewAltRep`] [`AltRepVector`] with fast slice pointers.
    ///
    /// # Arguments
    /// * `view` - Configured [`ReadOnlySliceViewAltRep`].
    ///
    /// # Returns
    /// [`AltRepVector`].
    pub fn make_readonly_slice_view(&mut self, view: ReadOnlySliceViewAltRep) -> AltRepVector {
        let cid =
            AltRepClassId::from_raw(Self::CLASS_READONLY_SLICE_VIEW).unwrap_or(AltRepClassId::MIN);
        let inst_id = self.next_instance_id();
        let rc_view = Rc::new(view);
        let base_vec =
            AltRepVector::new(inst_id, cid, "readonly_slice_view", "base", rc_view.clone());
        base_vec.with_slice_view_fast_ptrs(&rc_view)
    }

    /// Reconstructs an [`AltRepVector`] from serialized `RDS` class provenance and state bytes.
    ///
    /// # Arguments
    /// * `package_name` - Defining package name.
    /// * `class_name` - Registered `AltRep` class name.
    /// * `state_bytes` - Raw state payload produced by [`AltRepBacking::serialize_state`].
    ///
    /// # Returns
    /// `Ok(Some(AltRepVector))` when `(package_name, class_name)` has a deserializer, or
    /// `Ok(None)` when unregistered so the caller may use materialized fallback data.
    ///
    /// # Errors
    /// Propagates state deserialization errors when the registered deserializer rejects `state_bytes`.
    pub fn try_deserialize(
        &mut self,
        package_name: &str,
        class_name: &str,
        state_bytes: &[u8],
    ) -> RookResult<Option<AltRepVector>> {
        let Some(cid) = self.lookup_class_id(package_name, class_name) else {
            return Ok(None);
        };
        if package_name == "base" && class_name == "readonly_slice_view" {
            let parsed_view = ReadOnlySliceViewAltRep::deserialize_state(state_bytes)?;
            return Ok(Some(self.make_readonly_slice_view(parsed_view)));
        }
        let Some(deser) = self
            .classes
            .get(cid.zero_index())
            .and_then(|d| d.deserializer)
        else {
            return Ok(None);
        };
        let backing = deser(state_bytes)?;
        let inst_id = self.next_instance_id();
        Ok(Some(AltRepVector::new(
            inst_id,
            cid,
            class_name,
            package_name,
            backing,
        )))
    }
}
