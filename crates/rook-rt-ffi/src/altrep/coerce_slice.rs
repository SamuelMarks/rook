// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Lazy [`DeferredCoerceAltRep`] coercions and zero-copy [`ReadOnlySliceViewAltRep`] buffer views.

use super::{
    AltRepBacking, Sortedness, check_altrep_bounds, check_materialize_cap, decode_le_i32_rc,
    decode_seq_24_le, encode_seq_24_le, rdouble_to_rinteger_lossy,
};
use crate::ffi_handle::verify_dbl_slice_no_na;
use rook_core::{InternedStr, RDouble, RInteger, SymbolId};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::VecElemKind;
use rook_rt_core::heap::VecData;
use rook_rt_core::seq::{CompactSeqDesc, i64_to_f64_approx};
use rook_rt_io::rds::RDS_WIRE_NA_REAL_BITS;
use std::rc::Rc;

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

/// Built-in zero-allocation lazy coercion [`AltRepBacking`] (`as.character(1L:N)`).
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
    /// # Returns
    /// Formatted character vector.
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
    /// # Returns
    /// Coerced [`RDouble`].
    fn f64_at_inbounds(&self, idx_0: u64) -> RDouble {
        match &self.source {
            DeferredCoerceSource::ArithSeq(seq) => {
                RDouble::from_f64(i64_to_f64_approx(seq.get_zero_based(idx_0).unwrap_or(0)))
            }
            DeferredCoerceSource::IntBuffer { elems, .. } => elems
                .get(usize::try_from(idx_0).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA)
                .to_r_double(),
        }
    }

    /// Deserializes a byte buffer produced by [`AltRepBacking::serialize_state`].
    ///
    /// # Arguments
    /// * `bytes` - Serialized state payload.
    /// # Returns
    /// Reconstructed [`DeferredCoerceAltRep`].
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
                Ok(Self::from_seq(decode_seq_24_le(tail), target))
            }
            1 => {
                let ints =
                    decode_le_i32_rc(tail, "unaligned DeferredCoerceAltRep int buffer state")?;
                Ok(Self::from_int_buffer(ints, target))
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
    /// # Returns
    /// [`VecElemKind`].
    fn elem_kind(&self) -> VecElemKind {
        match self.target {
            DeferredCoerceTarget::ToDouble => VecElemKind::Double,
            DeferredCoerceTarget::ToCharacter => VecElemKind::Character,
        }
    }

    /// Returns `true` when `self.source` is guaranteed free of `NA_integer_`.
    /// # Returns
    /// `true` when `NO_NA` holds.
    fn is_known_no_na(&self) -> bool {
        match &self.source {
            DeferredCoerceSource::ArithSeq(_) => true,
            DeferredCoerceSource::IntBuffer { known_no_na, .. } => *known_no_na,
        }
    }

    /// Reports [`Sortedness`] for numeric sequence widenings (`Unknown` for character).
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
    /// # Returns
    /// Widened [`RDouble`].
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
    /// # Returns
    /// Source [`RInteger`].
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
            DeferredCoerceSource::IntBuffer { elems, .. } => Ok(elems
                .get(usize::try_from(idx_0).unwrap_or(0))
                .copied()
                .unwrap_or(RInteger::NA)),
        }
    }

    /// Lazily formats element `idx_0` as a decimal string (`None` for `NA_integer_`).
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    /// # Returns
    /// Formatted `Option<String>`.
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

    /// Computes `(min, max)` directly from the sequence or `NO_NA` integer buffer.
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
    /// # Returns
    /// Number of elements written.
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
    /// # Returns
    /// Materialized [`VecData`].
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
    /// # Returns
    /// `Ok(Some(Vec<u8>))`.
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
                encode_seq_24_le(seq, &mut buf);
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
    /// # Returns
    /// Validated [`ReadOnlySliceViewAltRep`].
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
    /// # Returns
    /// `Some(&[RInteger])` without copying or materialization when contiguous `i32`-aligned.
    #[must_use]
    pub fn as_direct_i32_slice(&self) -> Option<&[RInteger]> {
        match &self.payload {
            SliceViewPayload::I32Slice { data, .. } => Some(data),
            SliceViewPayload::F64Slice { .. } | SliceViewPayload::MmapLeF64Bytes { .. } => None,
        }
    }

    /// Decodes one 8-byte little-endian IEEE-754 `f64` word from `bytes` at element `pos`.
    ///
    /// Translates `RDS` wire `0x7ff0_0000_0000_07a2` to [`RDouble::NA`].
    ///
    /// # Arguments
    /// * `bytes` - Backing byte slice.
    /// * `pos` - Zero-based `f64` element index.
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
    /// # Returns
    /// Reconstructed [`ReadOnlySliceViewAltRep`].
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
            1 => Ok(Self::from_i32_slice(decode_le_i32_rc(
                tail,
                "misaligned i32 ReadOnlySliceViewAltRep state",
            )?)),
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
    /// # Returns
    /// [`Sortedness::Unknown`].
    fn is_sorted(&self) -> Sortedness {
        Sortedness::Unknown
    }

    /// Reads element `idx_0` as [`RDouble`] directly from the slice or byte view.
    ///
    /// # Arguments
    /// * `idx_0` - Zero-based element index.
    /// # Returns
    /// [`RDouble`].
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
    /// # Returns
    /// [`RInteger`].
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
    /// # Returns
    /// `Option<String>`.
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
    /// # Returns
    /// Number of elements written.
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
    /// # Returns
    /// Owned [`VecData`].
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
    /// # Returns
    /// `Ok(Some(Vec<u8>))`.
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
