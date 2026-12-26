// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! `O(1)` ALTREP-style compact arithmetic sequence descriptors (`rook-rt::seq`).
//!
//! Represents `from:to` and `seq.int(from, to, by)` in 32 bytes without allocating a backing
//! vector, supporting `O(1)` `length`, 1-based indexing, contiguous sub-slicing, closed-form
//! `sum` / `min` / `max`, and lazy materialization when mutated under Copy-On-Modify (`COW`).

use crate::abi::RefCountWord;
use rook_core::{IntegerOverflow, RDouble, RInteger};
use rook_error::{RookError, RookResult};

/// Compact arithmetic progression descriptor `start + k * step` for `0 <= k < len`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CompactSeqDesc {
    /// Initial element (`k == 0`).
    pub start: i64,
    /// Non-zero stride between consecutive elements (`+1` or `-1` for `:`).
    pub step: i64,
    /// Total element count (`64`-bit R long-vector capable).
    pub len: u64,
    /// Reference-count word (`Unique = 1`, `Shared(n)`, `Immortal`).
    pub refcount: RefCountWord,
}

impl CompactSeqDesc {
    /// Constructs an R colon range `from:to` (`step = +1` when `from <= to`, `-1` when `from > to`).
    ///
    /// # Arguments
    /// * `from` - Inclusive starting integer (`64`-bit).
    /// * `to` - Inclusive ending integer (`64`-bit).
    ///
    /// # Returns
    /// Fresh [`RefCountWord::UNIQUE`] [`CompactSeqDesc`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `|to - from| + 1` exceeds `i64::MAX` / vector length bounds.
    pub fn colon(from: i64, to: i64) -> RookResult<Self> {
        let step: i64 = if from <= to { 1 } else { -1 };
        let diff = i128::from(to).saturating_sub(i128::from(from));
        let abs_diff = diff.unsigned_abs();
        let len = u64::try_from(abs_diff.saturating_add(1)).map_err(|_| RookError::Runtime {
            message: "result would be too long a vector".to_owned(),
            span: None,
        })?;
        Ok(Self {
            start: from,
            step,
            len,
            refcount: RefCountWord::UNIQUE,
        })
    }

    /// Constructs `seq.int(from, to, by)` in `O(1)` space.
    ///
    /// # Arguments
    /// * `from` - Starting integer.
    /// * `to` - Target bound integer.
    /// * `by` - Step size (`0` is rejected unless `from == to`, wrong sign is rejected).
    ///
    /// # Returns
    /// Validated [`CompactSeqDesc`].
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] on invalid `by` sign or zero stride when `from != to`.
    pub fn seq_int(from: i64, to: i64, by: i64) -> RookResult<Self> {
        if from == to {
            let norm_step = if by == 0 { 1 } else { by };
            return Ok(Self {
                start: from,
                step: norm_step,
                len: 1,
                refcount: RefCountWord::UNIQUE,
            });
        }
        if by == 0 || (to > from && by < 0) || (to < from && by > 0) {
            return Err(RookError::Runtime {
                message: "wrong sign in 'by' argument".to_owned(),
                span: None,
            });
        }
        let span = i128::from(to)
            .saturating_sub(i128::from(from))
            .unsigned_abs();
        let stride = i128::from(by).unsigned_abs();
        let steps = span.checked_div(stride).unwrap_or(0);
        let len = u64::try_from(steps.saturating_add(1)).map_err(|_| RookError::Runtime {
            message: "result would be too long a vector".to_owned(),
            span: None,
        })?;
        Ok(Self {
            start: from,
            step: by,
            len,
            refcount: RefCountWord::UNIQUE,
        })
    }

    /// Returns the `O(1)` element count (`length(x)`).
    ///
    /// # Returns
    /// Number of elements in the sequence.
    #[must_use]
    pub const fn len(&self) -> u64 {
        self.len
    }

    /// Returns `true` iff `self.len == 0`.
    ///
    /// # Returns
    /// `true` when empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Evaluates the 0-based element `start + index * step` in `O(1)` time.
    ///
    /// # Arguments
    /// * `index` - Zero-based offset (`0 <= index < self.len`).
    ///
    /// # Returns
    /// `Some(i64)` when `index < self.len` and arithmetic fits in `i64`, else `None`.
    #[must_use]
    pub fn get_zero_based(&self, index: u64) -> Option<i64> {
        if index >= self.len {
            return None;
        }
        let term = i128::from(self.start)
            .saturating_add(i128::from(index).saturating_mul(i128::from(self.step)));
        i64::try_from(term).ok()
    }

    /// Evaluates the 1-based R element `x[r_index]` in `O(1)` time.
    ///
    /// # Arguments
    /// * `r_index` - One-based R index (`1 <= r_index <= self.len`).
    ///
    /// # Returns
    /// `Some(i64)` when in bounds, else `None` (out-of-bounds reads yield `NA` in R).
    #[must_use]
    pub fn get_one_based(&self, r_index: u64) -> Option<i64> {
        let zero_idx = r_index.checked_sub(1)?;
        self.get_zero_based(zero_idx)
    }

    /// Slices a contiguous 1-based sub-range `x[first_one..=last_one]` into a new `O(1)`
    /// [`CompactSeqDesc`] (supporting both forward and reversed sub-slices!).
    ///
    /// # Arguments
    /// * `first_one` - Inclusive 1-based starting position (`1..=self.len`).
    /// * `last_one` - Inclusive 1-based ending position (`1..=self.len`).
    ///
    /// # Returns
    /// `Some(CompactSeqDesc)` when both endpoints lie in `1..=self.len`, else `None`.
    #[must_use]
    pub fn slice_contiguous(&self, first_one: u64, last_one: u64) -> Option<Self> {
        let first_val = self.get_one_based(first_one)?;
        let _ = self.get_one_based(last_one)?;
        let (sub_len, sub_step) = if first_one <= last_one {
            (
                last_one.saturating_sub(first_one).saturating_add(1),
                self.step,
            )
        } else {
            (
                first_one.saturating_sub(last_one).saturating_add(1),
                self.step.checked_neg()?,
            )
        };
        Some(Self {
            start: first_val,
            step: sub_step,
            len: sub_len,
            refcount: RefCountWord::UNIQUE,
        })
    }

    /// Computes `min(x)` in `O(1)` time.
    ///
    /// # Returns
    /// `Some(min_i64)` when non-empty, `None` when empty.
    #[must_use]
    pub fn min_val(&self) -> Option<i64> {
        let first = self.get_zero_based(0)?;
        let last = self.get_zero_based(self.len.saturating_sub(1))?;
        Some(first.min(last))
    }

    /// Computes `max(x)` in `O(1)` time.
    ///
    /// # Returns
    /// `Some(max_i64)` when non-empty, `None` when empty.
    #[must_use]
    pub fn max_val(&self) -> Option<i64> {
        let first = self.get_zero_based(0)?;
        let last = self.get_zero_based(self.len.saturating_sub(1))?;
        Some(first.max(last))
    }

    /// Computes closed-form `sum(as.numeric(x))` in `O(1)` time using `i128` exact arithmetic
    /// before narrowing to [`RDouble`].
    ///
    /// # Returns
    /// Closed-form [`RDouble`] sum (`0.0` when empty).
    #[must_use]
    pub fn sum_f64(&self) -> RDouble {
        if self.len == 0 {
            return RDouble::ZERO;
        }
        let first = i128::from(self.start);
        let n_minus_1 = i128::from(self.len.saturating_sub(1));
        let last = first.saturating_add(n_minus_1.saturating_mul(i128::from(self.step)));
        let n = i128::from(self.len);
        // Either `n` is even or `(first + last)` may be odd; compute `(n * (first + last)) / 2` in i128
        // when without overflow, falling back to f64 for astronomical sequences.
        if let Some(prod) = n.checked_mul(first.saturating_add(last)) {
            let exact = prod.checked_div(2).unwrap_or(0);
            if let Ok(narrow_i64) = i64::try_from(exact)
                && narrow_i64.unsigned_abs() <= (1_u64 << 53)
            {
                let hi = i32::try_from(narrow_i64 >> 32).unwrap_or(0);
                let lo = u32::try_from(narrow_i64.cast_unsigned() & 0xffff_ffff).unwrap_or(0);
                let val = f64::from(hi).mul_add(4_294_967_296.0, f64::from(lo));
                return RDouble::from_f64(val);
            }
        }
        let n_f = u32::try_from(self.len >> 32).map_or(0.0, |hi| f64::from(hi) * 4_294_967_296.0)
            + u32::try_from(self.len & 0xffff_ffff).map_or(0.0, f64::from);
        let first_f = i64_to_f64_approx(self.start);
        let step_f = i64_to_f64_approx(self.step);
        let last_f = (n_f - 1.0).mul_add(step_f, first_f);
        RDouble::from_f64(0.5 * n_f * (first_f + last_f))
    }

    /// Computes closed-form checked 32-bit `sum(x)` in `O(1)` time, reporting integer overflow
    /// when the exact `i128` sum exceeds `[-2147483647, 2147483647]`.
    ///
    /// # Returns
    /// `(RInteger, IntegerOverflow)` pair.
    #[must_use]
    pub fn sum_checked_i32(&self) -> (RInteger, IntegerOverflow) {
        if self.len == 0 {
            return (RInteger::ZERO, IntegerOverflow::Exact);
        }
        let first = i128::from(self.start);
        let last = first.saturating_add(
            i128::from(self.len.saturating_sub(1)).saturating_mul(i128::from(self.step)),
        );
        let Some(numer) = i128::from(self.len).checked_mul(first.saturating_add(last)) else {
            return (RInteger::NA, IntegerOverflow::OverflowToNa);
        };
        let exact = numer.checked_div(2).unwrap_or(0);
        i32::try_from(exact)
            .ok()
            .and_then(RInteger::from_finite_i32)
            .map_or((RInteger::NA, IntegerOverflow::OverflowToNa), |ri| {
                (ri, IntegerOverflow::Exact)
            })
    }

    /// Returns `true` iff every element in the sequence fits inside finite 32-bit [`RInteger`]
    /// (`[-2147483647, 2147483647]`).
    ///
    /// # Returns
    /// `true` when representable as an `integer` vector, `false` when `double` storage is required.
    #[must_use]
    pub fn fits_in_i32(&self) -> bool {
        if self.len == 0 {
            return true;
        }
        let min_ok = self
            .min_val()
            .and_then(|v| i32::try_from(v).ok())
            .and_then(RInteger::from_finite_i32)
            .is_some();
        let max_ok = self
            .max_val()
            .and_then(|v| i32::try_from(v).ok())
            .and_then(RInteger::from_finite_i32)
            .is_some();
        min_ok && max_ok
    }

    /// Materializes this compact sequence into a dense `Vec<RInteger>` when [`Self::fits_in_i32`] holds.
    ///
    /// # Returns
    /// `Some(Vec<RInteger>)` when all elements fit in finite `i32`, else `None`.
    #[must_use]
    pub fn materialize_i32(&self) -> Option<Vec<RInteger>> {
        if !self.fits_in_i32() {
            return None;
        }
        let cap = usize::try_from(self.len).unwrap_or(usize::MAX);
        let mut out = Vec::with_capacity(cap);
        for k in 0..self.len {
            let ri = self
                .get_zero_based(k)
                .and_then(|v| i32::try_from(v).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(RInteger::NA);
            out.push(ri);
        }
        Some(out)
    }

    /// Maximum element count permitted when materializing a compact sequence into a dense heap vector.
    pub const MAX_MATERIALIZE_LEN: u64 = 1_u64 << 22;

    /// Materializes this compact sequence into a dense `Vec<RDouble>`.
    ///
    /// # Returns
    /// `RookResult<Vec<RDouble>>`.
    ///
    /// # Errors
    /// Returns [`RookError::Runtime`] if `self.len > Self::MAX_MATERIALIZE_LEN`.
    pub fn materialize_f64(&self) -> RookResult<Vec<RDouble>> {
        if self.len > Self::MAX_MATERIALIZE_LEN {
            return Err(RookError::Runtime {
                message: "sequence too large to materialize in memory".to_owned(),
                span: None,
            });
        }
        let cap = usize::try_from(self.len).unwrap_or(0);
        let mut out = Vec::with_capacity(cap);
        for k in 0..self.len {
            let v = self.get_zero_based(k).unwrap_or(0);
            out.push(RDouble::from_f64(i64_to_f64_approx(v)));
        }
        Ok(out)
    }
}

/// Converts a signed `i64` into IEEE-754 `f64` without `as` casts (`cast_precision_loss` safe).
///
/// # Arguments
/// * `val` - Signed 64-bit integer.
///
/// # Returns
/// Closest IEEE-754 `f64` value.
#[must_use]
pub fn i64_to_f64_approx(val: i64) -> f64 {
    let hi = i32::try_from(val >> 32).unwrap_or(0);
    let lo = u32::try_from(val.cast_unsigned() & 0xffff_ffff).unwrap_or(0);
    f64::from(hi).mul_add(4_294_967_296.0, f64::from(lo))
}
