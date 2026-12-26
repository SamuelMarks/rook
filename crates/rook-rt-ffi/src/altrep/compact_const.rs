// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Built-in `O(1)` [`CompactArithSeqAltRep`] progressions and [`ConstantRepAltRep`] repetitions.

use super::{
    AltRepBacking, Sortedness, check_altrep_bounds, check_materialize_cap, decode_seq_24_le,
    encode_seq_24_le,
};
use rook_core::{InternedStr, RDouble, RInteger, RLogical, SymbolId};
use rook_error::{RookError, RookResult};
use rook_rt_core::abi::VecElemKind;
use rook_rt_core::heap::VecData;
use rook_rt_core::seq::{CompactSeqDesc, i64_to_f64_approx};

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
        let desc = decode_seq_24_le(bytes.get(1..25).unwrap_or(&[0; 24]));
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
        encode_seq_24_le(&self.desc, &mut buf);
        Ok(Some(buf))
    }
}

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
