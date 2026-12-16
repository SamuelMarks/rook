// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Extensible, strongly-typed `AltRep` deferred and virtual vector protocol (`rook-rt::altrep`).
//!
//! Generalizes [`crate::seq::CompactSeqDesc`] into a clean-room trait-based virtual vector
//! architecture ([`AltRepBacking`], [`AltRepVector`], [`AltRepRegistry`]) with zero raw `SEXPREC`
//! exposure:
//! 1. [`CompactArithSeqAltRep`]: `O(1)` arithmetic progressions (`1:N`, `seq.int`).
//! 2. [`ConstantRepAltRep`]: `O(1)` repeated scalar vectors (`rep(val, N)`).
//! 3. [`DeferredCoerceAltRep`]: Lazy zero-allocation `as.character(1L:N)` and `as.double(int_vec)`.
//! 4. [`ReadOnlySliceViewAltRep`]: Zero-copy read-only `f64`/`i32` and little-endian byte views
//!    (`mmap`, WebAssembly `Float64Array`, and `RDS` lazy columns) that materialize only on mutation.
//! 5. [`ForeignCAltRepBacking`]: Custom `C23` (`rook_ext.h`) and Rust embedder
//!    [`rook_core::AltRepClassId`] registrations with deterministic `ExternalPtr`-style state finalizers.

use crate::abi::VecElemKind;
use crate::ffi_handle::{
    RookExtPtrFinalizerFn, RookFfiStatus, RookFfiUtf8View, verify_dbl_slice_no_na,
};
use crate::heap::VecData;
use crate::rds::RDS_WIRE_NA_REAL_BITS;
use crate::seq::{CompactSeqDesc, i64_to_f64_approx};
use core::ffi::c_void;
use core::fmt;
use rook_core::{
    AltRepClassId, AltRepInstanceId, InternedStr, RDouble, RInteger, RLogical, SymbolId,
};
use rook_error::{RookError, RookResult};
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

/// Converts an unsigned `u64` integer to IEEE-754 `f64` without `as` casts (exact up to `2^53`).
///
/// # Arguments
/// * `val` - Unsigned 64-bit count or index.
///
/// # Returns
/// IEEE-754 `f64` value.
#[must_use]
pub fn u64_to_f64_lossless_hi_lo(val: u64) -> f64 {
    let hi = u32::try_from(val >> 32).unwrap_or(0);
    let lo = u32::try_from(val & 0xffff_ffff).unwrap_or(0);
    f64::from(hi).mul_add(4_294_967_296.0, f64::from(lo))
}

/// Clean-room virtual/deferred vector protocol generalizing [`CompactSeqDesc`].
#[allow(clippy::len_without_is_empty)]
pub trait AltRepBacking: fmt::Debug {
    /// Returns the logical 64-bit element count (`length(x)`).
    ///
    /// # Returns
    /// Element count (`u64`, supporting 64-bit long vectors `> 2^31 - 1`).
    fn len(&self) -> u64;

    /// Returns the logical element storage kind (`Int`, `Double`, `Logical`, `Character`, `Raw`, etc.).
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

    /// Reads the 0-based element at `idx_0` formatted or extracted as `Option<String>` (`None` == `NA_character_`).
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
    /// `Ok(Some(bytes))` when compact serialization is supported, or `Ok(None)` to serialize materialized data.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if custom state serialization fails.
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>>;
}

/// Validates `idx_0 < total_len`, returning an index-out-of-bounds [`RookError::Runtime`] otherwise.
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
fn check_altrep_bounds(idx_0: u64, total_len: u64) -> RookResult<()> {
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
fn check_materialize_cap(len: u64) -> RookResult<usize> {
    if len > CompactSeqDesc::MAX_MATERIALIZE_LEN {
        return Err(RookError::Runtime {
            message: format!("AltRep vector of length {len} is too large to materialize in memory"),
            span: None,
        });
    }
    Ok(usize::try_from(len).unwrap_or(0))
}

/// Truncates a finite `f64` into an [`RInteger`] (`NA_integer_` on out-of-range, `NaN`, or `Inf`).
///
/// # Arguments
/// * `d` - Source [`RDouble`].
///
/// # Returns
/// Coerced [`RInteger`].
#[must_use]
pub fn rdouble_to_rinteger_lossy(d: RDouble) -> RInteger {
    if d.is_na_or_nan() || d.is_infinite() {
        return RInteger::NA;
    }
    let t = d.to_f64().trunc();
    if !(-2_147_483_647.0..=2_147_483_647.0).contains(&t) {
        return RInteger::NA;
    }
    if t == 0.0 {
        return RInteger::ZERO;
    }
    let bits = t.to_bits();
    let neg = (bits >> 63) != 0;
    let exp = u32::try_from((bits >> 52) & 0x7ff)
        .unwrap_or(0)
        .saturating_sub(1023);
    let mant = (bits & 0x000f_ffff_ffff_ffff) | 0x0010_0000_0000_0000;
    let mag = i32::try_from(mant >> 52_u32.saturating_sub(exp)).unwrap_or(0);
    let signed = if neg { mag.wrapping_neg() } else { mag };
    RInteger::from_finite_i32(signed).unwrap_or(RInteger::NA)
}

// ============================================================================
// Built-in Class 1: `CompactArithSeqAltRep`
// ============================================================================

/// Logical storage mode of a [`CompactArithSeqAltRep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ArithSeqElemMode {
    /// 32-bit `integer` storage (`typeof == "integer"`).
    Int32,
    /// 64-bit IEEE-754 `double` storage (`typeof == "double"`).
    Float64,
}

/// Built-in `O(1)` arithmetic progression [`AltRepBacking`] wrapping [`CompactSeqDesc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompactArithSeqAltRep {
    /// Underlying arithmetic sequence descriptor.
    pub desc: CompactSeqDesc,
    /// Logical element mode (`Int32` or `Float64`).
    pub mode: ArithSeqElemMode,
}

impl CompactArithSeqAltRep {
    /// Constructs a new [`CompactArithSeqAltRep`].
    ///
    /// # Arguments
    /// * `desc` - Validated [`CompactSeqDesc`].
    /// * `mode` - Element storage mode.
    ///
    /// # Returns
    /// Initialized [`CompactArithSeqAltRep`].
    #[must_use]
    pub const fn new(desc: CompactSeqDesc, mode: ArithSeqElemMode) -> Self {
        Self { desc, mode }
    }

    /// Deserializes a 25-byte little-endian payload produced by [`AltRepBacking::serialize_state`].
    ///
    /// # Arguments
    /// * `bytes` - Serialized state bytes.
    ///
    /// # Returns
    /// Reconstructed [`CompactArithSeqAltRep`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `bytes.len() != 25` or the mode tag is unrecognized.
    pub fn deserialize_state(bytes: &[u8]) -> RookResult<Self> {
        if bytes.len() != 25 {
            return Err(RookError::Runtime {
                message: "corrupt CompactArithSeqAltRep state length".to_owned(),
                span: None,
            });
        }
        let mode = match bytes.first().copied().unwrap_or(255) {
            0 => ArithSeqElemMode::Int32,
            1 => ArithSeqElemMode::Float64,
            _ => {
                return Err(RookError::Runtime {
                    message: "unknown CompactArithSeqAltRep mode byte".to_owned(),
                    span: None,
                });
            }
        };
        let mut start_bytes = [0_u8; 8];
        start_bytes.copy_from_slice(bytes.get(1..9).unwrap_or(&[0; 8]));
        let mut stride_bytes = [0_u8; 8];
        stride_bytes.copy_from_slice(bytes.get(9..17).unwrap_or(&[0; 8]));
        let mut count_bytes = [0_u8; 8];
        count_bytes.copy_from_slice(bytes.get(17..25).unwrap_or(&[0; 8]));
        let desc = CompactSeqDesc {
            start: i64::from_le_bytes(start_bytes),
            step: i64::from_le_bytes(stride_bytes),
            len: u64::from_le_bytes(count_bytes),
            refcount: crate::abi::RefCountWord::UNIQUE,
        };
        Ok(Self { desc, mode })
    }
}

impl AltRepBacking for CompactArithSeqAltRep {
    /// Returns the logical 64-bit element length.
    ///
    /// # Returns
    /// Sequence length (`u64`).
    fn len(&self) -> u64 {
        self.desc.len()
    }

    /// Returns [`VecElemKind::Int`] or [`VecElemKind::Double`].
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        match self.mode {
            ArithSeqElemMode::Int32 => VecElemKind::Int,
            ArithSeqElemMode::Float64 => VecElemKind::Double,
        }
    }

    /// Reports `true` because arithmetic progressions never produce `NA`/`NaN`.
    ///
    /// # Returns
    /// `true`.
    fn is_known_no_na(&self) -> bool {
        true
    }

    /// Reports monotonic [`Sortedness`] from the progression step sign.
    ///
    /// # Returns
    /// [`Sortedness::Increasing`] or [`Sortedness::Decreasing`].
    fn is_sorted(&self) -> Sortedness {
        if self.desc.len <= 1 || self.desc.step >= 0 {
            Sortedness::Increasing
        } else {
            Sortedness::Decreasing
        }
    }

    /// Computes element `idx_0` in `O(1)` as [`RDouble`].
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// Computed [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        check_altrep_bounds(idx_0, self.desc.len)?;
        let v = self.desc.get_zero_based(idx_0).unwrap_or(0);
        Ok(RDouble::from_f64(i64_to_f64_approx(v)))
    }

    /// Computes element `idx_0` in `O(1)` as [`RInteger`] (`NA_integer_` if outside `i32`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// Computed [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        check_altrep_bounds(idx_0, self.desc.len)?;
        let ri = self
            .desc
            .get_zero_based(idx_0)
            .and_then(|v| i32::try_from(v).ok())
            .and_then(RInteger::from_finite_i32)
            .unwrap_or(RInteger::NA);
        Ok(ri)
    }

    /// Formats element `idx_0` as a decimal string.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// `Some(String)` decimal text.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        check_altrep_bounds(idx_0, self.desc.len)?;
        let v = self.desc.get_zero_based(idx_0).unwrap_or(0);
        Ok(Some(v.to_string()))
    }

    /// Computes the closed-form Gauss arithmetic series sum in `O(1)`.
    ///
    /// # Arguments
    /// * `_na_rm` - Ignored (`CompactArithSeqAltRep` is `NA`-free).
    ///
    /// # Returns
    /// `Some(RDouble)` sum.
    fn fast_sum_f64(&self, _na_rm: bool) -> Option<RDouble> {
        Some(self.desc.sum_f64())
    }

    /// Computes `(min, max)` endpoints in `O(1)` when non-empty.
    ///
    /// # Returns
    /// `Some((min, max))` or `None` when empty.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        let lo = self.desc.min_val()?;
        let hi = self.desc.max_val().unwrap_or(lo);
        Some((
            RDouble::from_f64(i64_to_f64_approx(lo)),
            RDouble::from_f64(i64_to_f64_approx(hi)),
        ))
    }

    /// Populates `out` with `RDouble` progression values starting at `start_0`.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Number of elements written.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        if start_0 >= self.desc.len || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(self.desc.len.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        for (offset, slot) in out.iter_mut().take(take).enumerate() {
            let idx = start_0.saturating_add(u64::try_from(offset).unwrap_or(0));
            let v = self.desc.get_zero_based(idx).unwrap_or(0);
            *slot = RDouble::from_f64(i64_to_f64_approx(v));
        }
        Ok(take)
    }

    /// Materializes the sequence into [`VecData::Int`] or [`VecData::Double`].
    ///
    /// # Returns
    /// Materialized [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len()` exceeds materialization bounds.
    fn materialize(&self) -> RookResult<VecData> {
        let _ = check_materialize_cap(self.desc.len)?;
        if self.mode == ArithSeqElemMode::Int32
            && let Some(ints) = self.desc.materialize_i32()
        {
            return Ok(VecData::Int(ints));
        }
        Ok(VecData::Double(
            self.desc.materialize_f64().unwrap_or_default(),
        ))
    }

    /// Serializes `(mode, start, step, len)` into 25 little-endian bytes.
    ///
    /// # Returns
    /// `Ok(Some(Vec<u8>))`.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        let mut buf = Vec::with_capacity(25);
        buf.push(match self.mode {
            ArithSeqElemMode::Int32 => 0,
            ArithSeqElemMode::Float64 => 1,
        });
        buf.extend_from_slice(&self.desc.start.to_le_bytes());
        buf.extend_from_slice(&self.desc.step.to_le_bytes());
        buf.extend_from_slice(&self.desc.len.to_le_bytes());
        Ok(Some(buf))
    }
}

// ============================================================================
// Built-in Class 2: `ConstantRepAltRep`
// ============================================================================

/// Repeated scalar payload stored in `O(1)` memory by [`ConstantRepAltRep`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConstantRepScalar {
    /// Three-valued `logical` scalar (`rep(TRUE, N)`).
    Logical(
        /// Repeated [`RLogical`] value.
        RLogical,
    ),
    /// Signed 32-bit `integer` scalar (`rep(42L, N)`).
    Int(
        /// Repeated [`RInteger`] value.
        RInteger,
    ),
    /// IEEE-754 `double` scalar (`rep(3.5, N)`).
    Double(
        /// Repeated [`RDouble`] value.
        RDouble,
    ),
    /// UTF-8 `character` scalar (`rep("abc", N)` or `rep(NA_character_, N)`).
    Character(
        /// Repeated optional string (`None` == `NA_character_`).
        Option<String>,
    ),
}

impl ConstantRepScalar {
    /// Returns the [`VecElemKind`] corresponding to this scalar.
    ///
    /// # Returns
    /// [`VecElemKind`].
    #[must_use]
    pub const fn elem_kind(&self) -> VecElemKind {
        match self {
            Self::Logical(_) => VecElemKind::Logical,
            Self::Int(_) => VecElemKind::Int,
            Self::Double(_) => VecElemKind::Double,
            Self::Character(_) => VecElemKind::Character,
        }
    }

    /// Returns `true` if this scalar is `NA` or `NaN`.
    ///
    /// # Returns
    /// `true` when missing or `NaN`.
    #[must_use]
    pub const fn is_na_or_nan(&self) -> bool {
        match self {
            Self::Logical(l) => l.is_na(),
            Self::Int(i) => i.is_na(),
            Self::Double(d) => d.is_na_or_nan(),
            Self::Character(s) => s.is_none(),
        }
    }
}

/// Built-in `O(1)` constant repetition [`AltRepBacking`] (`rep(val, N)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstantRepAltRep {
    /// Repeated scalar element.
    pub scalar: ConstantRepScalar,
    /// Total repetition count (`64`-bit long-vector capable).
    pub count: u64,
}

impl ConstantRepAltRep {
    /// Constructs a new [`ConstantRepAltRep`].
    ///
    /// # Arguments
    /// * `scalar` - Repeated scalar value.
    /// * `count` - Element count.
    ///
    /// # Returns
    /// Initialized [`ConstantRepAltRep`].
    #[must_use]
    pub const fn new(scalar: ConstantRepScalar, count: u64) -> Self {
        Self { scalar, count }
    }

    /// Materializes a character [`ConstantRepAltRep`] directly into `Vec<Option<String>>`.
    ///
    /// # Returns
    /// Repeated string vector.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.count` exceeds materialization limits.
    pub fn materialize_strings(&self) -> RookResult<Vec<Option<String>>> {
        let cap = check_materialize_cap(self.count)?;
        let elem = self.get_str_value();
        Ok(vec![elem; cap])
    }

    /// Converts the scalar to `Option<String>` without index checks.
    ///
    /// # Returns
    /// String form of `self.scalar` (`None` when `NA`).
    fn get_str_value(&self) -> Option<String> {
        match &self.scalar {
            ConstantRepScalar::Logical(RLogical::True) => Some("TRUE".to_owned()),
            ConstantRepScalar::Logical(RLogical::False) => Some("FALSE".to_owned()),
            ConstantRepScalar::Int(i) => i.to_finite_i32().map(|v| v.to_string()),
            ConstantRepScalar::Double(d) => {
                if d.is_na_real() {
                    None
                } else if d.is_nan_not_na() {
                    Some("NaN".to_owned())
                } else if d.is_infinite() {
                    Some(if d.to_f64().is_sign_negative() {
                        "-Inf".to_owned()
                    } else {
                        "Inf".to_owned()
                    })
                } else {
                    Some(format!("{}", d.to_f64()))
                }
            }
            ConstantRepScalar::Character(s) => s.clone(),
            ConstantRepScalar::Logical(RLogical::Na) => None,
        }
    }

    /// Projects `self.scalar` to [`RDouble`] if numeric or logical.
    ///
    /// # Returns
    /// `Ok(RDouble)` for `Logical`/`Int`/`Double`, `Err` for `Character`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `self.scalar` is `Character`.
    fn numeric_f64_value(&self) -> RookResult<RDouble> {
        match &self.scalar {
            ConstantRepScalar::Logical(RLogical::False) => Ok(RDouble::ZERO),
            ConstantRepScalar::Logical(RLogical::True) => Ok(RDouble::ONE),
            ConstantRepScalar::Logical(RLogical::Na) => Ok(RDouble::NA),
            ConstantRepScalar::Int(i) => Ok(i.to_r_double()),
            ConstantRepScalar::Double(d) => Ok(*d),
            ConstantRepScalar::Character(_) => Err(RookError::Runtime {
                message: "character ConstantRepAltRep cannot be read as double".to_owned(),
                span: None,
            }),
        }
    }

    /// Deserializes a byte buffer produced by [`AltRepBacking::serialize_state`].
    ///
    /// # Arguments
    /// * `bytes` - Serialized state payload.
    ///
    /// # Returns
    /// Reconstructed [`ConstantRepAltRep`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `bytes` is truncated or malformed.
    pub fn deserialize_state(bytes: &[u8]) -> RookResult<Self> {
        if bytes.len() < 9 {
            return Err(RookError::Runtime {
                message: "corrupt ConstantRepAltRep state header".to_owned(),
                span: None,
            });
        }
        let tag = bytes.first().copied().unwrap_or(255);
        let mut c_arr = [0_u8; 8];
        c_arr.copy_from_slice(bytes.get(1..9).unwrap_or(&[0; 8]));
        let count = u64::from_le_bytes(c_arr);
        let tail = bytes.get(9..).unwrap_or(&[]);
        let scalar = match tag {
            0 => {
                let code = tail.first().copied().ok_or_else(|| RookError::Runtime {
                    message: "truncated logical ConstantRepAltRep state".to_owned(),
                    span: None,
                })?;
                let lgl = match code {
                    0 => RLogical::False,
                    1 => RLogical::True,
                    _ => RLogical::Na,
                };
                ConstantRepScalar::Logical(lgl)
            }
            1 => {
                if tail.len() != 4 {
                    return Err(RookError::Runtime {
                        message: "truncated int ConstantRepAltRep state".to_owned(),
                        span: None,
                    });
                }
                let mut arr = [0_u8; 4];
                arr.copy_from_slice(tail);
                ConstantRepScalar::Int(RInteger::from_raw_abi(i32::from_le_bytes(arr)))
            }
            2 => {
                if tail.len() != 8 {
                    return Err(RookError::Runtime {
                        message: "truncated double ConstantRepAltRep state".to_owned(),
                        span: None,
                    });
                }
                let mut arr = [0_u8; 8];
                arr.copy_from_slice(tail);
                ConstantRepScalar::Double(RDouble::from_raw_bits_normalized(u64::from_le_bytes(
                    arr,
                )))
            }
            3 => ConstantRepScalar::Character(None),
            4 => {
                let s = std::str::from_utf8(tail).map_err(|_| RookError::Runtime {
                    message: "invalid UTF-8 in ConstantRepAltRep state".to_owned(),
                    span: None,
                })?;
                ConstantRepScalar::Character(Some(s.to_owned()))
            }
            _ => {
                return Err(RookError::Runtime {
                    message: "unknown ConstantRepAltRep scalar tag".to_owned(),
                    span: None,
                });
            }
        };
        Ok(Self { scalar, count })
    }
}

impl AltRepBacking for ConstantRepAltRep {
    /// Returns the repetition count `self.count`.
    ///
    /// # Returns
    /// Repetition count (`u64`).
    fn len(&self) -> u64 {
        self.count
    }

    /// Returns the [`VecElemKind`] of `self.scalar`.
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        self.scalar.elem_kind()
    }

    /// Returns `true` when empty or `self.scalar` is neither `NA` nor `NaN`.
    ///
    /// # Returns
    /// `true` when `NO_NA` holds.
    fn is_known_no_na(&self) -> bool {
        self.count == 0 || !self.scalar.is_na_or_nan()
    }

    /// Constant repetitions are non-decreasing (`Sortedness::Increasing`).
    ///
    /// # Returns
    /// [`Sortedness::Increasing`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::Increasing
    }

    /// Returns the repeated scalar widened to [`RDouble`].
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0` or character scalar.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        check_altrep_bounds(idx_0, self.count)?;
        self.numeric_f64_value()
    }

    /// Returns the repeated scalar coerced to [`RInteger`].
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0` or character scalar.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        check_altrep_bounds(idx_0, self.count)?;
        match &self.scalar {
            ConstantRepScalar::Logical(RLogical::False) => Ok(RInteger::ZERO),
            ConstantRepScalar::Logical(RLogical::True) => Ok(RInteger::ONE),
            ConstantRepScalar::Logical(RLogical::Na) => Ok(RInteger::NA),
            ConstantRepScalar::Int(i) => Ok(*i),
            ConstantRepScalar::Double(d) => Ok(rdouble_to_rinteger_lossy(*d)),
            ConstantRepScalar::Character(_) => Err(RookError::Runtime {
                message: "character ConstantRepAltRep cannot be read as integer".to_owned(),
                span: None,
            }),
        }
    }

    /// Returns the repeated scalar formatted as `Option<String>`.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// `Some(String)` or `None` for `NA`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0`.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        check_altrep_bounds(idx_0, self.count)?;
        Ok(self.get_str_value())
    }

    /// Computes `count * scalar` in `O(1)` for numeric/logical scalars.
    ///
    /// # Arguments
    /// * `na_rm` - Whether missing values evaluate to `0.0`.
    ///
    /// # Returns
    /// `Some(RDouble)` for numeric/logical scalars, `None` for character.
    fn fast_sum_f64(&self, na_rm: bool) -> Option<RDouble> {
        let d = self.numeric_f64_value().ok()?;
        if self.count == 0 {
            return Some(RDouble::ZERO);
        }
        if d.is_na_real() {
            return Some(if na_rm { RDouble::ZERO } else { RDouble::NA });
        }
        if d.is_nan_not_na() {
            return Some(if na_rm { RDouble::ZERO } else { RDouble::NAN });
        }
        Some(RDouble::from_f64(
            d.to_f64() * u64_to_f64_lossless_hi_lo(self.count),
        ))
    }

    /// Returns `(d, d)` in `O(1)` when non-empty and non-missing.
    ///
    /// # Returns
    /// `Some((min, max))` or `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        if self.count == 0 {
            return None;
        }
        let d = self.numeric_f64_value().ok()?;
        if d.is_na_or_nan() {
            return None;
        }
        Some((d, d))
    }

    /// Fills `out` with the repeated [`RDouble`] value starting at `start_0`.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Number of elements written.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.scalar` is character.
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        let d = self.numeric_f64_value()?;
        if start_0 >= self.count || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(self.count.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        for slot in out.iter_mut().take(take) {
            *slot = d;
        }
        Ok(take)
    }

    /// Materializes `count` copies of `self.scalar` into [`VecData`].
    ///
    /// # Returns
    /// Materialized [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.count` exceeds materialization bounds.
    fn materialize(&self) -> RookResult<VecData> {
        let cap = check_materialize_cap(self.count)?;
        match &self.scalar {
            ConstantRepScalar::Logical(l) => Ok(VecData::Logical(vec![*l; cap])),
            ConstantRepScalar::Int(i) => Ok(VecData::Int(vec![*i; cap])),
            ConstantRepScalar::Double(d) => Ok(VecData::Double(vec![*d; cap])),
            ConstantRepScalar::Character(opt) => {
                let is_val = if opt.is_some() {
                    InternedStr::Present(SymbolId::MIN)
                } else {
                    InternedStr::Na
                };
                Ok(VecData::Character(vec![is_val; cap]))
            }
        }
    }

    /// Serializes `(tag, count, scalar_payload)` into compact state bytes.
    ///
    /// # Returns
    /// `Ok(Some(Vec<u8>))`.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        let mut buf = Vec::with_capacity(17);
        match &self.scalar {
            ConstantRepScalar::Logical(l) => {
                buf.push(0);
                buf.extend_from_slice(&self.count.to_le_bytes());
                buf.push(match l {
                    RLogical::False => 0,
                    RLogical::True => 1,
                    RLogical::Na => 2,
                });
            }
            ConstantRepScalar::Int(i) => {
                buf.push(1);
                buf.extend_from_slice(&self.count.to_le_bytes());
                buf.extend_from_slice(&i.raw_abi().to_le_bytes());
            }
            ConstantRepScalar::Double(d) => {
                buf.push(2);
                buf.extend_from_slice(&self.count.to_le_bytes());
                buf.extend_from_slice(&d.to_bits().to_le_bytes());
            }
            ConstantRepScalar::Character(None) => {
                buf.push(3);
                buf.extend_from_slice(&self.count.to_le_bytes());
            }
            ConstantRepScalar::Character(Some(s)) => {
                buf.push(4);
                buf.extend_from_slice(&self.count.to_le_bytes());
                buf.extend_from_slice(s.as_bytes());
            }
        }
        Ok(Some(buf))
    }
}

// ============================================================================
// Built-in Class 3: `DeferredCoerceAltRep`
// ============================================================================

/// Backing integer source wrapped by [`DeferredCoerceAltRep`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeferredCoerceSource {
    /// `O(1)` arithmetic sequence (`as.character(1L:N)` or `as.double(1L:N)`).
    ArithSeq(
        /// Source [`CompactSeqDesc`].
        CompactSeqDesc,
    ),
    /// Shared immutable `RInteger` slice (`as.double(int_vec)` or `as.character(int_vec)`).
    IntBuffer {
        /// Shared integer elements.
        elems: Rc<[RInteger]>,
        /// Pre-computed guarantee that `elems` contains zero `NA_integer_` entries.
        known_no_na: bool,
    },
}

/// Target element representation produced lazily by [`DeferredCoerceAltRep`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeferredCoerceTarget {
    /// Lazy widening to IEEE-754 `double` (`as.double(x)`).
    ToDouble,
    /// Lazy decimal formatting to UTF-8 `character` (`as.character(x)`).
    ToCharacter,
}

/// Built-in zero-allocation lazy coercion [`AltRepBacking`] (`as.character(1L:N)`, `as.double(int_vec)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeferredCoerceAltRep {
    /// Source sequence or shared integer buffer.
    pub source: DeferredCoerceSource,
    /// Target element kind (`ToDouble` or `ToCharacter`).
    pub target: DeferredCoerceTarget,
}

impl DeferredCoerceAltRep {
    /// Constructs a deferred coercion over a [`CompactSeqDesc`].
    ///
    /// # Arguments
    /// * `seq` - Source arithmetic progression.
    /// * `target` - Target coercion mode.
    ///
    /// # Returns
    /// Initialized [`DeferredCoerceAltRep`].
    #[must_use]
    pub const fn from_seq(seq: CompactSeqDesc, target: DeferredCoerceTarget) -> Self {
        Self {
            source: DeferredCoerceSource::ArithSeq(seq),
            target,
        }
    }

    /// Constructs a deferred coercion over a shared `Rc<[RInteger]>` buffer.
    ///
    /// # Arguments
    /// * `elems` - Shared integer buffer.
    /// * `target` - Target coercion mode.
    ///
    /// # Returns
    /// Initialized [`DeferredCoerceAltRep`].
    #[must_use]
    pub fn from_int_buffer(elems: Rc<[RInteger]>, target: DeferredCoerceTarget) -> Self {
        let known_no_na = elems.iter().all(|x| !x.is_na());
        Self {
            source: DeferredCoerceSource::IntBuffer { elems, known_no_na },
            target,
        }
    }

    /// Materializes a `ToCharacter` deferred coercion directly into `Vec<Option<String>>`.
    ///
    /// # Returns
    /// Formatted character vector.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len()` exceeds materialization bounds.
    pub fn materialize_strings(&self) -> RookResult<Vec<Option<String>>> {
        let cap = check_materialize_cap(self.len())?;
        let mut out = Vec::with_capacity(cap);
        for k in 0..self.len() {
            out.push(self.str_at_inbounds(k));
        }
        Ok(out)
    }

    /// Formats the in-bounds element at `idx_0` (`idx_0 < self.len()`) as `Option<String>`.
    ///
    /// # Arguments
    /// * `idx_0` - Validated 0-based offset.
    ///
    /// # Returns
    /// Formatted string or `None` for `NA_integer_`.
    fn str_at_inbounds(&self, idx_0: u64) -> Option<String> {
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => {
                Some(seq.get_zero_based(idx_0).unwrap_or(0).to_string())
            }
            DeferredCoerceSource::IntBuffer { elems, .. } => {
                let pos = usize::try_from(idx_0).unwrap_or(0);
                elems
                    .get(pos)
                    .copied()
                    .unwrap_or(RInteger::NA)
                    .to_finite_i32()
                    .map(|v| v.to_string())
            }
        }
    }

    /// Widens the in-bounds element at `idx_0` (`idx_0 < self.len()`) to [`RDouble`].
    ///
    /// # Arguments
    /// * `idx_0` - Validated 0-based offset.
    ///
    /// # Returns
    /// Coerced [`RDouble`].
    fn f64_at_inbounds(&self, idx_0: u64) -> RDouble {
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => {
                let v = seq.get_zero_based(idx_0).unwrap_or(0);
                RDouble::from_f64(i64_to_f64_approx(v))
            }
            DeferredCoerceSource::IntBuffer { elems, .. } => {
                let pos = usize::try_from(idx_0).unwrap_or(0);
                elems
                    .get(pos)
                    .copied()
                    .unwrap_or(RInteger::NA)
                    .to_r_double()
            }
        }
    }

    /// Deserializes a byte buffer produced by [`AltRepBacking::serialize_state`].
    ///
    /// # Arguments
    /// * `bytes` - Serialized state payload.
    ///
    /// # Returns
    /// Reconstructed [`DeferredCoerceAltRep`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on corrupt state bytes.
    pub fn deserialize_state(bytes: &[u8]) -> RookResult<Self> {
        if bytes.len() < 2 {
            return Err(RookError::Runtime {
                message: "corrupt DeferredCoerceAltRep state header".to_owned(),
                span: None,
            });
        }
        let target = match bytes.first().copied().unwrap_or(255) {
            0 => DeferredCoerceTarget::ToDouble,
            1 => DeferredCoerceTarget::ToCharacter,
            _ => {
                return Err(RookError::Runtime {
                    message: "unknown DeferredCoerceAltRep target byte".to_owned(),
                    span: None,
                });
            }
        };
        let src_kind = bytes.get(1).copied().unwrap_or(255);
        let tail = bytes.get(2..).unwrap_or(&[]);
        match src_kind {
            0 => {
                if tail.len() != 24 {
                    return Err(RookError::Runtime {
                        message: "corrupt DeferredCoerceAltRep seq state".to_owned(),
                        span: None,
                    });
                }
                let mut start_bytes = [0_u8; 8];
                start_bytes.copy_from_slice(tail.get(0..8).unwrap_or(&[0; 8]));
                let mut stride_bytes = [0_u8; 8];
                stride_bytes.copy_from_slice(tail.get(8..16).unwrap_or(&[0; 8]));
                let mut count_bytes = [0_u8; 8];
                count_bytes.copy_from_slice(tail.get(16..24).unwrap_or(&[0; 8]));
                let seq = CompactSeqDesc {
                    start: i64::from_le_bytes(start_bytes),
                    step: i64::from_le_bytes(stride_bytes),
                    len: u64::from_le_bytes(count_bytes),
                    refcount: crate::abi::RefCountWord::UNIQUE,
                };
                Ok(Self::from_seq(seq, target))
            }
            1 => {
                let (chunks, rem) = tail.as_chunks::<4>();
                if !rem.is_empty() {
                    return Err(RookError::Runtime {
                        message: "unaligned DeferredCoerceAltRep int buffer state".to_owned(),
                        span: None,
                    });
                }
                let mut ints = Vec::with_capacity(chunks.len());
                for &chunk in chunks {
                    ints.push(RInteger::from_raw_abi(i32::from_le_bytes(chunk)));
                }
                Ok(Self::from_int_buffer(Rc::from(ints), target))
            }
            _ => Err(RookError::Runtime {
                message: "unknown DeferredCoerceAltRep source tag".to_owned(),
                span: None,
            }),
        }
    }
}

impl AltRepBacking for DeferredCoerceAltRep {
    /// Returns the element count of `self.source`.
    ///
    /// # Returns
    /// Element count (`u64`).
    fn len(&self) -> u64 {
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => seq.len(),
            DeferredCoerceSource::IntBuffer { elems, .. } => {
                u64::try_from(elems.len()).unwrap_or(0)
            }
        }
    }

    /// Returns [`VecElemKind::Double`] or [`VecElemKind::Character`] according to `self.target`.
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        match self.target {
            DeferredCoerceTarget::ToDouble => VecElemKind::Double,
            DeferredCoerceTarget::ToCharacter => VecElemKind::Character,
        }
    }

    /// Returns `true` when `self.source` is guaranteed free of `NA_integer_`.
    ///
    /// # Returns
    /// `true` when `NO_NA` holds.
    fn is_known_no_na(&self) -> bool {
        match &self.source {
            DeferredCoerceSource::ArithSeq(_) => true,
            DeferredCoerceSource::IntBuffer { known_no_na, .. } => *known_no_na,
        }
    }

    /// Reports [`Sortedness`] for numeric sequence widenings (`Unknown` for lexicographic character).
    ///
    /// # Returns
    /// [`Sortedness`].
    fn is_sorted(&self) -> Sortedness {
        if self.target == DeferredCoerceTarget::ToCharacter {
            return Sortedness::Unknown;
        }
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => {
                if seq.len <= 1 || seq.step >= 0 {
                    Sortedness::Increasing
                } else {
                    Sortedness::Decreasing
                }
            }
            DeferredCoerceSource::IntBuffer { .. } => Sortedness::Unknown,
        }
    }

    /// Lazily widens element `idx_0` to [`RDouble`].
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// Widened [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] for `ToCharacter` targets or out-of-bounds `idx_0`.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        if self.target == DeferredCoerceTarget::ToCharacter {
            return Err(RookError::Runtime {
                message: "character DeferredCoerceAltRep cannot be read as double".to_owned(),
                span: None,
            });
        }
        check_altrep_bounds(idx_0, self.len())?;
        Ok(self.f64_at_inbounds(idx_0))
    }

    /// Reads source integer `idx_0` directly without materialization.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// Source [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        check_altrep_bounds(idx_0, self.len())?;
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => Ok(seq
                .get_zero_based(idx_0)
                .and_then(|v| i32::try_from(v).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA)),
            DeferredCoerceSource::IntBuffer { elems, .. } => {
                let pos = usize::try_from(idx_0).unwrap_or(0);
                Ok(elems.get(pos).copied().unwrap_or(RInteger::NA))
            }
        }
    }

    /// Lazily formats element `idx_0` as a decimal string (`None` for `NA_integer_`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// Formatted `Option<String>`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        check_altrep_bounds(idx_0, self.len())?;
        Ok(self.str_at_inbounds(idx_0))
    }

    /// Sums `ToDouble` coercions directly from the underlying sequence or integer slice.
    ///
    /// # Arguments
    /// * `na_rm` - Whether missing values are skipped.
    ///
    /// # Returns
    /// `Some(RDouble)` for `ToDouble`, `None` for `ToCharacter`.
    fn fast_sum_f64(&self, na_rm: bool) -> Option<RDouble> {
        if self.target == DeferredCoerceTarget::ToCharacter {
            return None;
        }
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => Some(seq.sum_f64()),
            DeferredCoerceSource::IntBuffer { elems, .. } => {
                let mut sum_i128: i128 = 0;
                for &ri in elems.iter() {
                    if let Some(v) = ri.to_finite_i32() {
                        sum_i128 = sum_i128.saturating_add(i128::from(v));
                    } else if !na_rm {
                        return Some(RDouble::NA);
                    }
                }
                let narrow = i64::try_from(sum_i128).unwrap_or(0);
                Some(RDouble::from_f64(i64_to_f64_approx(narrow)))
            }
        }
    }

    /// Computes `(min, max)` directly from the underlying sequence or `NO_NA` integer buffer.
    ///
    /// # Returns
    /// `Some((min, max))` or `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        if self.target == DeferredCoerceTarget::ToCharacter {
            return None;
        }
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => {
                let lo = seq.min_val()?;
                let hi = seq.max_val().unwrap_or(lo);
                Some((
                    RDouble::from_f64(i64_to_f64_approx(lo)),
                    RDouble::from_f64(i64_to_f64_approx(hi)),
                ))
            }
            DeferredCoerceSource::IntBuffer { elems, known_no_na } => {
                if !*known_no_na || elems.is_empty() {
                    return None;
                }
                let mut lo = i32::MAX;
                let mut hi = i32::MIN;
                for &ri in elems.iter() {
                    let v = ri.raw_abi();
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
                Some((RDouble::from_i32_exact(lo), RDouble::from_i32_exact(hi)))
            }
        }
    }

    /// Extracts widened [`RDouble`] elements starting at `start_0` into `out`.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Number of elements written.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.target == DeferredCoerceTarget::ToCharacter`.
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        if self.target == DeferredCoerceTarget::ToCharacter {
            return Err(RookError::Runtime {
                message: "character DeferredCoerceAltRep cannot extract f64 region".to_owned(),
                span: None,
            });
        }
        let total = self.len();
        if start_0 >= total || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(total.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        for (offset, slot) in out.iter_mut().take(take).enumerate() {
            let idx = start_0.saturating_add(u64::try_from(offset).unwrap_or(0));
            *slot = self.f64_at_inbounds(idx);
        }
        Ok(take)
    }

    /// Materializes the deferred coercion into [`VecData::Double`] or [`VecData::Character`].
    ///
    /// # Returns
    /// Materialized [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len()` exceeds materialization bounds.
    fn materialize(&self) -> RookResult<VecData> {
        let cap = check_materialize_cap(self.len())?;
        match self.target {
            DeferredCoerceTarget::ToDouble => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len() {
                    out.push(self.f64_at_inbounds(k));
                }
                Ok(VecData::Double(out))
            }
            DeferredCoerceTarget::ToCharacter => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len() {
                    let item = if self.str_at_inbounds(k).is_some() {
                        InternedStr::Present(SymbolId::MIN)
                    } else {
                        InternedStr::Na
                    };
                    out.push(item);
                }
                Ok(VecData::Character(out))
            }
        }
    }

    /// Serializes `(target_tag, source_tag, source_payload)` into compact state bytes.
    ///
    /// # Returns
    /// `Ok(Some(Vec<u8>))`.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        let mut buf = Vec::new();
        buf.push(match self.target {
            DeferredCoerceTarget::ToDouble => 0,
            DeferredCoerceTarget::ToCharacter => 1,
        });
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => {
                buf.push(0);
                buf.extend_from_slice(&seq.start.to_le_bytes());
                buf.extend_from_slice(&seq.step.to_le_bytes());
                buf.extend_from_slice(&seq.len.to_le_bytes());
            }
            DeferredCoerceSource::IntBuffer { elems, .. } => {
                buf.push(1);
                buf.reserve(elems.len().saturating_mul(4));
                for &ri in elems.iter() {
                    buf.extend_from_slice(&ri.raw_abi().to_le_bytes());
                }
            }
        }
        Ok(Some(buf))
    }
}

// ============================================================================
// Built-in Class 4: `ReadOnlySliceViewAltRep`
// ============================================================================

/// Zero-copy shared backing buffer of a [`ReadOnlySliceViewAltRep`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SliceViewPayload {
    /// Direct shared `RDouble` buffer (WASM `Float64Array` / zero-copy host buffer).
    F64Slice {
        /// Shared immutable `RDouble` slice.
        data: Rc<[RDouble]>,
        /// Cached `NO_NA` invariant bit.
        known_no_na: bool,
    },
    /// Direct shared `RInteger` buffer (WASM `Int32Array` / zero-copy host buffer).
    I32Slice {
        /// Shared immutable `RInteger` slice.
        data: Rc<[RInteger]>,
        /// Cached `NO_NA` invariant bit.
        known_no_na: bool,
    },
    /// Unaligned little-endian IEEE-754 `f64` byte view (`mmap` / `RDS` lazy column view).
    MmapLeF64Bytes {
        /// Shared byte slice whose length is a multiple of `8`.
        bytes: Rc<[u8]>,
    },
}

/// Built-in zero-copy read-only view [`AltRepBacking`] materializing only on first mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlySliceViewAltRep {
    /// Backing zero-copy slice or byte view.
    pub payload: SliceViewPayload,
}

impl ReadOnlySliceViewAltRep {
    /// Constructs a zero-copy `double` [`ReadOnlySliceViewAltRep`] from `Rc<[RDouble]>`.
    ///
    /// # Arguments
    /// * `data` - Shared `RDouble` slice.
    ///
    /// # Returns
    /// Initialized [`ReadOnlySliceViewAltRep`].
    #[must_use]
    pub fn from_f64_slice(data: Rc<[RDouble]>) -> Self {
        let known_no_na = verify_dbl_slice_no_na(&data);
        Self {
            payload: SliceViewPayload::F64Slice { data, known_no_na },
        }
    }

    /// Constructs a zero-copy `integer` [`ReadOnlySliceViewAltRep`] from `Rc<[RInteger]>`.
    ///
    /// # Arguments
    /// * `data` - Shared `RInteger` slice.
    ///
    /// # Returns
    /// Initialized [`ReadOnlySliceViewAltRep`].
    #[must_use]
    pub fn from_i32_slice(data: Rc<[RInteger]>) -> Self {
        let known_no_na = data.iter().all(|x| !x.is_na());
        Self {
            payload: SliceViewPayload::I32Slice { data, known_no_na },
        }
    }

    /// Constructs a lazy little-endian IEEE-754 `f64` byte view (`mmap` / `RDS` column).
    ///
    /// # Arguments
    /// * `bytes` - Shared byte buffer whose length must be divisible by `8`.
    ///
    /// # Returns
    /// Validated [`ReadOnlySliceViewAltRep`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `bytes.len()` is not a multiple of `8`.
    pub fn from_le_f64_bytes(bytes: Rc<[u8]>) -> RookResult<Self> {
        if bytes.len().checked_rem(8) != Some(0) {
            return Err(RookError::Runtime {
                message: "ReadOnlySliceViewAltRep byte length must be a multiple of 8".to_owned(),
                span: None,
            });
        }
        Ok(Self {
            payload: SliceViewPayload::MmapLeF64Bytes { bytes },
        })
    }

    /// Returns a direct zero-copy `&[RDouble]` slice when backed by [`SliceViewPayload::F64Slice`].
    ///
    /// # Returns
    /// `Some(&[RDouble])` without copying or materialization when contiguous `f64`-aligned.
    #[must_use]
    pub fn as_direct_f64_slice(&self) -> Option<&[RDouble]> {
        match &self.payload {
            SliceViewPayload::F64Slice { data, .. } => Some(data),
            SliceViewPayload::I32Slice { .. } | SliceViewPayload::MmapLeF64Bytes { .. } => None,
        }
    }

    /// Returns a direct zero-copy `&[RInteger]` slice when backed by [`SliceViewPayload::I32Slice`].
    ///
    /// # Returns
    /// `Some(&[RInteger])` without copying or materialization when contiguous `i32`-aligned.
    #[must_use]
    pub fn as_direct_i32_slice(&self) -> Option<&[RInteger]> {
        match &self.payload {
            SliceViewPayload::I32Slice { data, .. } => Some(data),
            SliceViewPayload::F64Slice { .. } | SliceViewPayload::MmapLeF64Bytes { .. } => None,
        }
    }

    /// Decodes one 8-byte little-endian IEEE-754 `f64` word from `bytes` at element `pos`,
    /// translating `RDS` wire `0x7ff0_0000_0000_07a2` to [`RDouble::NA`].
    ///
    /// # Arguments
    /// * `bytes` - Backing byte slice.
    /// * `pos` - Zero-based `f64` element index.
    ///
    /// # Returns
    /// Decoded [`RDouble`].
    fn decode_le_f64_at(bytes: &[u8], pos: usize) -> RDouble {
        let base = pos.saturating_mul(8);
        let mut arr = [0_u8; 8];
        arr.copy_from_slice(bytes.get(base..base.saturating_add(8)).unwrap_or(&[0; 8]));
        let raw_bits = u64::from_le_bytes(arr);
        if raw_bits == RDS_WIRE_NA_REAL_BITS {
            RDouble::NA
        } else {
            RDouble::from_raw_bits_normalized(raw_bits)
        }
    }

    /// Deserializes a byte buffer produced by [`AltRepBacking::serialize_state`].
    ///
    /// # Arguments
    /// * `bytes` - Serialized state payload.
    ///
    /// # Returns
    /// Reconstructed [`ReadOnlySliceViewAltRep`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on truncated or misaligned state bytes.
    pub fn deserialize_state(bytes: &[u8]) -> RookResult<Self> {
        let Some(&tag) = bytes.first() else {
            return Err(RookError::Runtime {
                message: "empty ReadOnlySliceViewAltRep state".to_owned(),
                span: None,
            });
        };
        let tail = bytes.get(1..).unwrap_or(&[]);
        match tag {
            0 => {
                let (chunks, rem) = tail.as_chunks::<8>();
                if !rem.is_empty() {
                    return Err(RookError::Runtime {
                        message: "misaligned f64 ReadOnlySliceViewAltRep state".to_owned(),
                        span: None,
                    });
                }
                let mut dbls = Vec::with_capacity(chunks.len());
                for &chunk in chunks {
                    dbls.push(RDouble::from_raw_bits_normalized(u64::from_le_bytes(chunk)));
                }
                Ok(Self::from_f64_slice(Rc::from(dbls)))
            }
            1 => {
                let (chunks, rem) = tail.as_chunks::<4>();
                if !rem.is_empty() {
                    return Err(RookError::Runtime {
                        message: "misaligned i32 ReadOnlySliceViewAltRep state".to_owned(),
                        span: None,
                    });
                }
                let mut ints = Vec::with_capacity(chunks.len());
                for &chunk in chunks {
                    ints.push(RInteger::from_raw_abi(i32::from_le_bytes(chunk)));
                }
                Ok(Self::from_i32_slice(Rc::from(ints)))
            }
            2 => Self::from_le_f64_bytes(Rc::from(tail.to_vec())),
            _ => Err(RookError::Runtime {
                message: "unknown ReadOnlySliceViewAltRep tag".to_owned(),
                span: None,
            }),
        }
    }
    /// Reads the in-bounds element at `pos` (`pos < self.len()`) as [`RDouble`].
    ///
    /// # Arguments
    /// * `pos` - Validated 0-based `usize` offset.
    ///
    /// # Returns
    /// [`RDouble`] element.
    fn f64_at_pos(&self, pos: usize) -> RDouble {
        match &self.payload {
            SliceViewPayload::F64Slice { data, .. } => {
                data.get(pos).copied().unwrap_or(RDouble::NA)
            }
            SliceViewPayload::I32Slice { data, .. } => {
                data.get(pos).copied().unwrap_or(RInteger::NA).to_r_double()
            }
            SliceViewPayload::MmapLeF64Bytes { bytes } => Self::decode_le_f64_at(bytes, pos),
        }
    }
}

impl AltRepBacking for ReadOnlySliceViewAltRep {
    /// Returns the element count of the zero-copy slice or byte view.
    ///
    /// # Returns
    /// Element count (`u64`).
    fn len(&self) -> u64 {
        let n = match &self.payload {
            SliceViewPayload::F64Slice { data, .. } => data.len(),
            SliceViewPayload::I32Slice { data, .. } => data.len(),
            SliceViewPayload::MmapLeF64Bytes { bytes } => bytes.len().checked_div(8).unwrap_or(0),
        };
        u64::try_from(n).unwrap_or(0)
    }

    /// Returns [`VecElemKind::Double`] or [`VecElemKind::Int`].
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        match &self.payload {
            SliceViewPayload::F64Slice { .. } | SliceViewPayload::MmapLeF64Bytes { .. } => {
                VecElemKind::Double
            }
            SliceViewPayload::I32Slice { .. } => VecElemKind::Int,
        }
    }

    /// Returns the cached `NO_NA` invariant (`false` for unscanned byte views).
    ///
    /// # Returns
    /// `true` when proven `NA`-free.
    fn is_known_no_na(&self) -> bool {
        match &self.payload {
            SliceViewPayload::F64Slice { known_no_na, .. }
            | SliceViewPayload::I32Slice { known_no_na, .. } => *known_no_na,
            SliceViewPayload::MmapLeF64Bytes { .. } => false,
        }
    }

    /// Reports [`Sortedness::Unknown`] for arbitrary slice views.
    ///
    /// # Returns
    /// [`Sortedness::Unknown`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::Unknown
    }

    /// Reads element `idx_0` as [`RDouble`] directly from the slice or byte view.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        check_altrep_bounds(idx_0, self.len())?;
        Ok(self.f64_at_pos(usize::try_from(idx_0).unwrap_or(0)))
    }

    /// Reads element `idx_0` as [`RInteger`] directly from the slice or byte view.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        check_altrep_bounds(idx_0, self.len())?;
        let pos = usize::try_from(idx_0).unwrap_or(0);
        match &self.payload {
            SliceViewPayload::I32Slice { data, .. } => {
                Ok(data.get(pos).copied().unwrap_or(RInteger::NA))
            }
            SliceViewPayload::F64Slice { data, .. } => Ok(rdouble_to_rinteger_lossy(
                data.get(pos).copied().unwrap_or(RDouble::NA),
            )),
            SliceViewPayload::MmapLeF64Bytes { bytes } => Ok(rdouble_to_rinteger_lossy(
                Self::decode_le_f64_at(bytes, pos),
            )),
        }
    }

    /// Formats element `idx_0` as `Option<String>` (`None` for `NA`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// `Option<String>`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] when `idx_0 >= self.len()`.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        check_altrep_bounds(idx_0, self.len())?;
        let pos = usize::try_from(idx_0).unwrap_or(0);
        if let SliceViewPayload::I32Slice { data, .. } = &self.payload {
            return Ok(data
                .get(pos)
                .copied()
                .unwrap_or(RInteger::NA)
                .to_finite_i32()
                .map(|v| v.to_string()));
        }
        let d = self.f64_at_pos(pos);
        Ok((!d.is_na_real()).then(|| format!("{}", d.to_f64())))
    }

    /// Sums the slice view in place without allocating an intermediate `Vec`.
    ///
    /// # Arguments
    /// * `na_rm` - Whether missing values are skipped.
    ///
    /// # Returns
    /// `Some(RDouble)` sum.
    fn fast_sum_f64(&self, na_rm: bool) -> Option<RDouble> {
        let total = usize::try_from(self.len()).unwrap_or(0);
        let mut acc = 0.0_f64;
        for pos in 0..total {
            let d = self.f64_at_pos(pos);
            if d.is_na_real() {
                if !na_rm {
                    return Some(RDouble::NA);
                }
            } else if d.is_nan_not_na() {
                if !na_rm {
                    return Some(RDouble::NAN);
                }
            } else {
                acc += d.to_f64();
            }
        }
        Some(RDouble::from_f64(acc))
    }

    /// Computes `(min, max)` over the view without heap materialization when `NA`-free.
    ///
    /// # Returns
    /// `Some((min, max))` or `None` if empty or missing values exist.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        let total = usize::try_from(self.len()).unwrap_or(0);
        if total == 0 {
            return None;
        }
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for pos in 0..total {
            let d = self.f64_at_pos(pos);
            if d.is_na_or_nan() {
                return None;
            }
            lo = lo.min(d.to_f64());
            hi = hi.max(d.to_f64());
        }
        Some((RDouble::from_f64(lo), RDouble::from_f64(hi)))
    }

    /// Copies a window of [`RDouble`] elements starting at `start_0` into `out`.
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Number of elements written.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        let total = self.len();
        if start_0 >= total || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(total.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        let st = usize::try_from(start_0).unwrap_or(0);
        for (offset, slot) in out.iter_mut().take(take).enumerate() {
            *slot = self.f64_at_pos(st.saturating_add(offset));
        }
        Ok(take)
    }

    /// Materializes an owned [`VecData`] copy (invoked only on copy-on-write mutation).
    ///
    /// # Returns
    /// Owned [`VecData`].
    ///
    /// # Errors
    /// Infallible (`Ok`) for in-memory slice views.
    fn materialize(&self) -> RookResult<VecData> {
        let cap = usize::try_from(self.len()).unwrap_or(0);
        match &self.payload {
            SliceViewPayload::F64Slice { data, .. } => Ok(VecData::Double(data.to_vec())),
            SliceViewPayload::I32Slice { data, .. } => Ok(VecData::Int(data.to_vec())),
            SliceViewPayload::MmapLeF64Bytes { bytes } => {
                let mut out = Vec::with_capacity(cap);
                for pos in 0..cap {
                    out.push(Self::decode_le_f64_at(bytes, pos));
                }
                Ok(VecData::Double(out))
            }
        }
    }

    /// Serializes the slice view payload tag and little-endian words.
    ///
    /// # Returns
    /// `Ok(Some(Vec<u8>))`.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        let mut buf = Vec::new();
        match &self.payload {
            SliceViewPayload::F64Slice { data, .. } => {
                buf.push(0);
                buf.reserve(data.len().saturating_mul(8));
                for &d in data.iter() {
                    buf.extend_from_slice(&d.to_bits().to_le_bytes());
                }
            }
            SliceViewPayload::I32Slice { data, .. } => {
                buf.push(1);
                buf.reserve(data.len().saturating_mul(4));
                for &i in data.iter() {
                    buf.extend_from_slice(&i.raw_abi().to_le_bytes());
                }
            }
            SliceViewPayload::MmapLeF64Bytes { bytes } => {
                buf.push(2);
                buf.extend_from_slice(bytes);
            }
        }
        Ok(Some(buf))
    }
}

// ============================================================================
// C23 Foreign `AltRep` Callback Vtable & Backing (`rook_ext.h`)
// ============================================================================

/// C23 callback reading one `double` element at `idx_0` from foreign `AltRep` `state`.
pub type RookAltRepGetF64Fn =
    unsafe extern "C" fn(state: *const c_void, idx_0: u64, out_val: *mut f64) -> RookFfiStatus;

/// C23 callback reading one `int32_t` element at `idx_0` from foreign `AltRep` `state`.
pub type RookAltRepGetI32Fn =
    unsafe extern "C" fn(state: *const c_void, idx_0: u64, out_val: *mut i32) -> RookFfiStatus;

/// C23 callback reading one UTF-8 string view at `idx_0` from foreign `AltRep` `state`.
pub type RookAltRepGetUtf8Fn = unsafe extern "C" fn(
    state: *const c_void,
    idx_0: u64,
    out_view: *mut RookFfiUtf8View,
) -> RookFfiStatus;

/// C23 optional fast `sum(x, na.rm)` callback returning `true` when computed in `O(1)`.
pub type RookAltRepFastSumF64Fn =
    unsafe extern "C" fn(state: *const c_void, na_rm: bool, out_sum: *mut f64) -> bool;

/// C23 optional region extraction callback copying up to `count` `double`s starting at `start_0`.
pub type RookAltRepExtractRegionF64Fn = unsafe extern "C" fn(
    state: *const c_void,
    start_0: u64,
    out_buf: *mut f64,
    count: usize,
    out_written: *mut usize,
) -> RookFfiStatus;

/// `#[repr(C)]` C23 foreign `AltRep` class method table registered via `rook_ffi_register_altrep_class`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct RookAltRepClassVtable {
    /// Logical element kind (`VecElemKind::Int`, `Double`, `Character`, `Logical`).
    pub elem_kind: VecElemKind,
    /// Static `NO_NA` guarantee (`true` when instances never produce `NA`/`NaN`).
    pub known_no_na: bool,
    /// Static [`Sortedness`] discriminant (`0..=5`).
    pub sortedness: u8,
    /// Optional `double` element getter.
    pub get_f64: Option<RookAltRepGetF64Fn>,
    /// Optional `int32_t` element getter.
    pub get_i32: Option<RookAltRepGetI32Fn>,
    /// Optional UTF-8 `character` element getter.
    pub get_utf8: Option<RookAltRepGetUtf8Fn>,
    /// Optional `O(1)` fast sum callback.
    pub fast_sum_f64: Option<RookAltRepFastSumF64Fn>,
    /// Optional contiguous `double` region extractor.
    pub extract_region_f64: Option<RookAltRepExtractRegionF64Fn>,
}

impl fmt::Debug for RookAltRepClassVtable {
    /// Formats [`RookAltRepClassVtable`] metadata without raw function pointers.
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
        f.debug_struct("RookAltRepClassVtable")
            .field("elem_kind", &self.elem_kind)
            .field("known_no_na", &self.known_no_na)
            .field("sortedness", &self.sortedness)
            .finish_non_exhaustive()
    }
}

/// Foreign `C23` [`AltRepBacking`] invoking registered [`RookAltRepClassVtable`] callbacks and
/// running its deterministic `state_finalizer` on drop.
pub struct ForeignCAltRepBacking {
    /// Logical 64-bit element length.
    pub len: u64,
    /// Opaque foreign pointer address (`usize` provenance).
    pub state_addr: usize,
    /// Registered C23 callback vtable.
    pub vtable: RookAltRepClassVtable,
    /// Optional deterministic C finalizer freeing `state_addr` once all references drop.
    pub state_finalizer: Option<RookExtPtrFinalizerFn>,
}

impl fmt::Debug for ForeignCAltRepBacking {
    /// Formats [`ForeignCAltRepBacking`] without raw function addresses.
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
        f.debug_struct("ForeignCAltRepBacking")
            .field("len", &self.len)
            .field("state_addr", &self.state_addr)
            .field("vtable", &self.vtable)
            .finish_non_exhaustive()
    }
}

impl Drop for ForeignCAltRepBacking {
    /// Invokes `state_finalizer` deterministically at most once when the backing drops.
    fn drop(&mut self) {
        if let Some(fin) = self.state_finalizer.take() {
            let ptr = core::ptr::with_exposed_provenance_mut::<c_void>(self.state_addr);
            // SAFETY: `fin` was supplied alongside `state_addr` when constructing this foreign AltRep instance.
            unsafe { fin(ptr) };
        }
    }
}

impl ForeignCAltRepBacking {
    /// Materializes a character foreign `AltRep` into `Vec<Option<String>>`.
    ///
    /// # Returns
    /// Materialized string vector.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `len` exceeds materialization limits or `get_str` fails.
    pub fn materialize_strings(&self) -> RookResult<Vec<Option<String>>> {
        let cap = check_materialize_cap(self.len)?;
        let mut out = Vec::with_capacity(cap);
        for k in 0..self.len {
            out.push(self.get_str(k)?);
        }
        Ok(out)
    }

    /// Reconstructs the `*const c_void` state pointer passed to `C23` callbacks.
    ///
    /// # Returns
    /// Const void state pointer.
    #[must_use]
    const fn raw_state_ptr(&self) -> *const c_void {
        core::ptr::with_exposed_provenance::<c_void>(self.state_addr)
    }
}

impl AltRepBacking for ForeignCAltRepBacking {
    /// Returns the logical 64-bit length supplied to `rook_ffi_make_altrep`.
    ///
    /// # Returns
    /// Element count (`u64`).
    fn len(&self) -> u64 {
        self.len
    }

    /// Returns the [`VecElemKind`] configured in `self.vtable`.
    ///
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        self.vtable.elem_kind
    }

    /// Returns the static `known_no_na` flag configured in `self.vtable`.
    ///
    /// # Returns
    /// `true` when `NO_NA` is guaranteed by the foreign class.
    fn is_known_no_na(&self) -> bool {
        self.vtable.known_no_na
    }

    /// Decodes the `u8` `sortedness` field from `self.vtable`.
    ///
    /// # Returns
    /// [`Sortedness`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::from_u8(self.vtable.sortedness)
    }

    /// Invokes `vtable.get_f64` (or falls back to widening `vtable.get_i32`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RDouble`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0` or non-`Ok` foreign callback status.
    fn get_f64(&self, idx_0: u64) -> RookResult<RDouble> {
        check_altrep_bounds(idx_0, self.len)?;
        if let Some(cb) = self.vtable.get_f64 {
            let mut val = 0.0_f64;
            // SAFETY: `cb` is a registered C23 `RookAltRepGetF64Fn` and `&mut val` is valid.
            let st = unsafe { cb(self.raw_state_ptr(), idx_0, &raw mut val) };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep get_f64 failed with status {st:?}"),
                    span: None,
                });
            }
            return Ok(RDouble::from_raw_bits_normalized(val.to_bits()));
        }
        Ok(self.get_i32(idx_0)?.to_r_double())
    }

    /// Invokes `vtable.get_i32` (or falls back to truncating `vtable.get_f64`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// [`RInteger`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0`, missing numeric getters, or foreign status error.
    fn get_i32(&self, idx_0: u64) -> RookResult<RInteger> {
        check_altrep_bounds(idx_0, self.len)?;
        if let Some(cb) = self.vtable.get_i32 {
            let mut val = 0_i32;
            // SAFETY: `cb` is a registered C23 `RookAltRepGetI32Fn` and `&mut val` is valid.
            let st = unsafe { cb(self.raw_state_ptr(), idx_0, &raw mut val) };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep get_i32 failed with status {st:?}"),
                    span: None,
                });
            }
            return Ok(RInteger::from_raw_abi(val));
        }
        if self.vtable.get_f64.is_some() {
            return Ok(rdouble_to_rinteger_lossy(self.get_f64(idx_0)?));
        }
        Err(RookError::Runtime {
            message: "foreign AltRep class provides neither get_i32 nor get_f64".to_owned(),
            span: None,
        })
    }

    /// Invokes `vtable.get_utf8` (or formats `get_i32`/`get_f64` when `get_utf8` is omitted).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    ///
    /// # Returns
    /// `Option<String>` (`None` for `NA`).
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on out-of-bounds `idx_0` or foreign status error.
    fn get_str(&self, idx_0: u64) -> RookResult<Option<String>> {
        check_altrep_bounds(idx_0, self.len)?;
        if let Some(cb) = self.vtable.get_utf8 {
            let mut view = RookFfiUtf8View::default();
            // SAFETY: `cb` is a registered C23 `RookAltRepGetUtf8Fn` and `&mut view` is valid.
            let st = unsafe { cb(self.raw_state_ptr(), idx_0, &raw mut view) };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep get_utf8 failed with status {st:?}"),
                    span: None,
                });
            }
            if view.is_na {
                return Ok(None);
            }
            if view.len == 0 || view.ptr.is_null() {
                return Ok(Some(String::new()));
            }
            // SAFETY: Foreign callback guarantees `view.ptr` points to `view.len` readable bytes during the call.
            let bytes = unsafe { core::slice::from_raw_parts(view.ptr, view.len) };
            return Ok(Some(String::from_utf8_lossy(bytes).into_owned()));
        }
        match self.vtable.elem_kind {
            VecElemKind::Int | VecElemKind::Logical => {
                Ok(self.get_i32(idx_0)?.to_finite_i32().map(|v| v.to_string()))
            }
            VecElemKind::Double
            | VecElemKind::Complex
            | VecElemKind::Raw
            | VecElemKind::Character
            | VecElemKind::List => {
                let d = self.get_f64(idx_0)?;
                Ok((!d.is_na_real()).then(|| format!("{}", d.to_f64())))
            }
        }
    }

    /// Invokes optional `vtable.fast_sum_f64`.
    ///
    /// # Arguments
    /// * `na_rm` - Whether missing values should be skipped.
    ///
    /// # Returns
    /// `Some(RDouble)` if the foreign callback returns `true`, else `None`.
    fn fast_sum_f64(&self, na_rm: bool) -> Option<RDouble> {
        let cb = self.vtable.fast_sum_f64?;
        let mut sum = 0.0_f64;
        // SAFETY: `cb` is a registered C23 `RookAltRepFastSumF64Fn` and `&mut sum` is valid.
        let ok = unsafe { cb(self.raw_state_ptr(), na_rm, &raw mut sum) };
        ok.then(|| RDouble::from_raw_bits_normalized(sum.to_bits()))
    }

    /// Returns `None` so `min`/`max` stream through [`Self::extract_region_f64`].
    ///
    /// # Returns
    /// `None`.
    fn fast_min_max_f64(&self) -> Option<(RDouble, RDouble)> {
        None
    }

    /// Invokes `vtable.extract_region_f64` when provided, or loops over [`Self::get_f64`].
    ///
    /// # Arguments
    /// * `start_0` - Zero-based starting index.
    /// * `out` - Destination slice.
    ///
    /// # Returns
    /// Number of elements written.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on non-`Ok` foreign callback status.
    fn extract_region_f64(&self, start_0: u64, out: &mut [RDouble]) -> RookResult<usize> {
        if start_0 >= self.len || out.is_empty() {
            return Ok(0);
        }
        let avail = usize::try_from(self.len.saturating_sub(start_0)).unwrap_or(usize::MAX);
        let take = out.len().min(avail);
        if let Some(cb) = self.vtable.extract_region_f64 {
            let mut written: usize = 0;
            // SAFETY: `RDouble` is `#[repr(transparent)]` over `u64` (8-byte `f64` layout), and `take <= out.len()`.
            let st = unsafe {
                cb(
                    self.raw_state_ptr(),
                    start_0,
                    out.as_mut_ptr().cast::<f64>(),
                    take,
                    &raw mut written,
                )
            };
            if st != RookFfiStatus::Ok {
                return Err(RookError::Runtime {
                    message: format!("foreign AltRep extract_region_f64 failed: {st:?}"),
                    span: None,
                });
            }
            let clamped = written.min(take);
            for slot in out.iter_mut().take(clamped) {
                *slot = RDouble::from_raw_bits_normalized(slot.to_bits());
            }
            return Ok(clamped);
        }
        for (offset, slot) in out.iter_mut().take(take).enumerate() {
            let idx = start_0.saturating_add(u64::try_from(offset).unwrap_or(0));
            *slot = self.get_f64(idx)?;
        }
        Ok(take)
    }

    /// Materializes the foreign `AltRep` vector into an owned [`VecData`].
    ///
    /// # Returns
    /// Materialized [`VecData`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len` exceeds materialization bounds or getters fail.
    fn materialize(&self) -> RookResult<VecData> {
        let cap = check_materialize_cap(self.len)?;
        match self.vtable.elem_kind {
            VecElemKind::Int => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    out.push(self.get_i32(k)?);
                }
                Ok(VecData::Int(out))
            }
            VecElemKind::Logical => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    out.push(self.get_i32(k)?.to_r_logical());
                }
                Ok(VecData::Logical(out))
            }
            VecElemKind::Character => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    let item = if self.get_str(k)?.is_some() {
                        InternedStr::Present(SymbolId::MIN)
                    } else {
                        InternedStr::Na
                    };
                    out.push(item);
                }
                Ok(VecData::Character(out))
            }
            VecElemKind::Double | VecElemKind::Complex | VecElemKind::Raw | VecElemKind::List => {
                let mut out = Vec::with_capacity(cap);
                for k in 0..self.len {
                    out.push(self.get_f64(k)?);
                }
                Ok(VecData::Double(out))
            }
        }
    }

    /// Returns `Ok(None)` so foreign `C23` `AltRep` instances serialize materialized elements in `RDS`.
    ///
    /// # Returns
    /// `Ok(None)`.
    ///
    /// # Errors
    /// Infallible (`Ok`).
    fn serialize_state(&self) -> RookResult<Option<Vec<u8>>> {
        Ok(None)
    }
}

// ============================================================================
// `AltRepVector`, `AltRepClassDescriptor`, & `AltRepRegistry`
// ============================================================================

/// Deserializer callback reconstructing an `Rc<dyn AltRepBacking>` from serialized `RDS` bytes.
pub type AltRepStateDeserializer = fn(&[u8]) -> RookResult<Rc<dyn AltRepBacking>>;

/// Strongly-typed virtual vector pairing its [`AltRepInstanceId`], [`AltRepClassId`], class/package
/// provenance, and polymorphic [`AltRepBacking`].
#[derive(Debug, Clone)]
pub struct AltRepVector {
    /// Monotonic 1-based instance identifier.
    pub instance_id: AltRepInstanceId,
    /// Registered 1-based class descriptor identifier.
    pub class_id: AltRepClassId,
    /// Class name (e.g. `"compact_arith_seq"`, `"constant_rep"`, `"deferred_coerce"`).
    pub class_name: String,
    /// Owning package or embedder namespace name (e.g. `"base"`).
    pub package_name: String,
    /// Shared virtual backing implementation.
    pub backing: Rc<dyn AltRepBacking>,
    /// Optional zero-copy `&[RDouble]` extractor when backed by [`ReadOnlySliceViewAltRep`].
    direct_f64_ptr_len: Option<(*const RDouble, usize)>,
    /// Optional zero-copy `&[RInteger]` extractor when backed by [`ReadOnlySliceViewAltRep`].
    direct_i32_ptr_len: Option<(*const RInteger, usize)>,
}

impl AltRepVector {
    /// Constructs an [`AltRepVector`] with explicit instance and class provenance.
    ///
    /// # Arguments
    /// * `instance_id` - Unique [`AltRepInstanceId`].
    /// * `class_id` - Registered [`AltRepClassId`].
    /// * `class_name` - Human-readable `AltRep` class name.
    /// * `package_name` - Defining package name.
    /// * `backing` - Shared [`AltRepBacking`] trait object.
    ///
    /// # Returns
    /// Initialized [`AltRepVector`].
    #[must_use]
    pub fn new(
        instance_id: AltRepInstanceId,
        class_id: AltRepClassId,
        class_name: impl Into<String>,
        package_name: impl Into<String>,
        backing: Rc<dyn AltRepBacking>,
    ) -> Self {
        Self {
            instance_id,
            class_id,
            class_name: class_name.into(),
            package_name: package_name.into(),
            backing,
            direct_f64_ptr_len: None,
            direct_i32_ptr_len: None,
        }
    }

    /// Attaches zero-copy slice pointers extracted from a [`ReadOnlySliceViewAltRep`].
    ///
    /// # Arguments
    /// * `view` - Source [`ReadOnlySliceViewAltRep`].
    ///
    /// # Returns
    /// Updated [`AltRepVector`] supporting zero-copy read-only pointer borrowing.
    #[must_use]
    pub fn with_slice_view_fast_ptrs(mut self, view: &ReadOnlySliceViewAltRep) -> Self {
        if let Some(s) = view.as_direct_f64_slice() {
            self.direct_f64_ptr_len = Some((s.as_ptr(), s.len()));
        }
        if let Some(s) = view.as_direct_i32_slice() {
            self.direct_i32_ptr_len = Some((s.as_ptr(), s.len()));
        }
        self
    }

    /// Returns the logical 64-bit element count (`O(1)`).
    ///
    /// # Returns
    /// Element count.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.backing.len()
    }

    /// Returns `true` when `self.len() == 0`.
    ///
    /// # Returns
    /// `true` if empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.backing.len() == 0
    }

    /// Returns the [`VecElemKind`] of this virtual vector.
    ///
    /// # Returns
    /// [`VecElemKind`].
    #[must_use]
    pub fn elem_kind(&self) -> VecElemKind {
        self.backing.elem_kind()
    }

    /// Returns the R `typeof(x)` string corresponding to [`Self::elem_kind`].
    ///
    /// # Returns
    /// Canonical R `typeof` name.
    #[must_use]
    pub fn typeof_str(&self) -> &'static str {
        match self.backing.elem_kind() {
            VecElemKind::Logical => "logical",
            VecElemKind::Int => "integer",
            VecElemKind::Double => "double",
            VecElemKind::Complex => "complex",
            VecElemKind::Raw => "raw",
            VecElemKind::Character => "character",
            VecElemKind::List => "list",
        }
    }

    /// Borrows a direct zero-copy `&[RDouble]` slice if backed by an aligned in-memory `f64` view.
    ///
    /// # Returns
    /// `Some(&[RDouble])` when contiguous and unmaterialized, else `None`.
    #[must_use]
    pub fn as_direct_f64_slice(&self) -> Option<&[RDouble]> {
        let (ptr, len) = self.direct_f64_ptr_len?;
        // SAFETY: `ptr` and `len` originate from the `Rc<[RDouble]>` kept alive inside `self.backing`.
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    }

    /// Borrows a direct zero-copy `&[RInteger]` slice if backed by an aligned in-memory `i32` view.
    ///
    /// # Returns
    /// `Some(&[RInteger])` when contiguous and unmaterialized, else `None`.
    #[must_use]
    pub fn as_direct_i32_slice(&self) -> Option<&[RInteger]> {
        let (ptr, len) = self.direct_i32_ptr_len?;
        // SAFETY: `ptr` and `len` originate from the `Rc<[RInteger]>` kept alive inside `self.backing`.
        Some(unsafe { core::slice::from_raw_parts(ptr, len) })
    }

    /// Materializes character elements into `Vec<Option<String>>`.
    ///
    /// # Returns
    /// Materialized `Option<String>` vector.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len()` exceeds materialization bounds.
    pub fn materialize_strings(&self) -> RookResult<Vec<Option<String>>> {
        default_materialize_strings(self.backing.as_ref(), self.len())
    }
}

/// Default character materializer calling [`AltRepBacking::get_str`] across `0..len`.
///
/// # Arguments
/// * `backing` - Source [`AltRepBacking`].
/// * `len` - Total element count.
///
/// # Returns
/// Materialized `Vec<Option<String>>`.
///
/// # Errors
/// Returns [`RookError::Runtime`] if `len` exceeds materialization limits or `get_str` fails.
fn default_materialize_strings(
    backing: &dyn AltRepBacking,
    len: u64,
) -> RookResult<Vec<Option<String>>> {
    let cap = check_materialize_cap(len)?;
    let mut out = Vec::with_capacity(cap);
    for k in 0..len {
        out.push(backing.get_str(k)?);
    }
    Ok(out)
}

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

    /// Registers a `C23` `rook_ext.h` foreign [`RookAltRepClassVtable`] and returns its [`AltRepClassId`].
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

    /// Instantiates an [`AltRepVector`] for a registered [`AltRepClassId`] and Rust [`AltRepBacking`].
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

    /// Instantiates a foreign `C23` [`AltRepVector`] for a class registered via [`Self::register_foreign_c_class`].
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

    /// Constructs a built-in [`ReadOnlySliceViewAltRep`] [`AltRepVector`] with zero-copy slice pointers.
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
    /// `Ok(Some(AltRepVector))` when `(package_name, class_name)` is registered with a deserializer,
    /// or `Ok(None)` when the class is unregistered so the caller may use materialized fallback data.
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
