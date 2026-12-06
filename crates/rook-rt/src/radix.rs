// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Clean-room `NA`/`NaN`-partitioned IEEE-754 LSD radix `sort` and `order` (`rook-rt::radix`).
//!
//! Implements bijective order-preserving unsigned key encodings for `i32` (`u32`) and IEEE-754
//! `f64` (`u64`), linear-time `NA`/`NaN` partitioning with encounter-order stability, monotonic
//! `O(n)` pre-scans, small-slice stable sorting (`N <= 64`), and 8-bit LSD radix passes with
//! trivial-byte pass skipping.

use rook_core::{RDouble, RInteger};

/// Cutoff at or below which slices use cache-local stable comparison sorting instead of radix histograms.
pub const SMALL_RADIX_CUTOFF: usize = 64;

/// Strongly-typed sort ordering direction (`decreasing = FALSE` vs `TRUE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortDirection {
    /// Non-decreasing order (`decreasing = FALSE`).
    Ascending,
    /// Non-increasing order (`decreasing = TRUE`).
    Descending,
}

/// Alias for [`SortDirection`] (`Ascending` vs `Descending`).
pub type SortOrder = SortDirection;

impl SortDirection {
    /// Converts R's boolean `decreasing` flag into a [`SortDirection`].
    ///
    /// # Arguments
    /// * `decreasing` - `true` for descending order, `false` for ascending order.
    ///
    /// # Returns
    /// Corresponding [`SortDirection`].
    #[must_use]
    pub const fn from_decreasing(decreasing: bool) -> Self {
        if decreasing {
            Self::Descending
        } else {
            Self::Ascending
        }
    }
}

/// Strongly-typed `NA`/`NaN` placement policy (`na.last = NA` / `TRUE` / `FALSE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NaSortPolicy {
    /// Drop `NA` and `NaN` elements (`na.last = NA`, default for `sort`).
    Omit,
    /// Place `NA` and `NaN` elements after all sorted values (`na.last = TRUE`, default for `order`).
    Last,
    /// Place `NA` and `NaN` elements before all sorted values (`na.last = FALSE`).
    First,
}

/// Alias for [`NaSortPolicy`] (`Omit` / `Last` / `First`).
pub type NaPlacement = NaSortPolicy;

impl NaSortPolicy {
    /// Converts `Option<bool>` (`None` = `NA`, `Some(true)` = `TRUE`, `Some(false)` = `FALSE`) into [`NaSortPolicy`].
    ///
    /// # Arguments
    /// * `na_last` - Optional boolean matching R's three-valued `na.last` parameter.
    ///
    /// # Returns
    /// Corresponding [`NaSortPolicy`].
    #[must_use]
    pub const fn from_na_last(na_last: Option<bool>) -> Self {
        match na_last {
            None => Self::Omit,
            Some(true) => Self::Last,
            Some(false) => Self::First,
        }
    }
}

/// Encodes a signed 32-bit integer `val` into an order-preserving unsigned `u32` radix key.
///
/// Flips the sign bit (`0x8000_0000`) so `i32::MIN -> 0x0000_0000`, `0 -> 0x8000_0000`, and
/// `i32::MAX -> 0xFFFF_FFFF`.
///
/// # Arguments
/// * `val` - Finite 32-bit integer value.
///
/// # Returns
/// Monotonic unsigned 32-bit radix key.
#[must_use]
pub const fn encode_i32_radix_key(val: i32) -> u32 {
    u32::from_ne_bytes(val.to_ne_bytes()) ^ 0x8000_0000
}

/// Encodes a non-`NaN` IEEE-754 `f64` `val` into an order-preserving unsigned `u64` radix key.
///
/// Canonicalizes `-0.0` to `+0.0` (`0_u64`) before bit transformation so `-0.0` and `+0.0` share
/// identical sort keys (`0x8000_0000_0000_0000`) and preserve encounter-order tie stability.
///
/// # Arguments
/// * `val` - Finite or `+-Inf` IEEE-754 double.
///
/// # Returns
/// Monotonic unsigned 64-bit radix key.
#[must_use]
pub fn encode_f64_radix_key(val: f64) -> u64 {
    let bits = if val == 0.0 { 0_u64 } else { val.to_bits() };
    if (bits & 0x8000_0000_0000_0000) != 0 {
        !bits
    } else {
        bits ^ 0x8000_0000_0000_0000
    }
}

/// Key-payload pair sorted stably by `key`.
#[derive(Clone, Copy)]
struct KeyedEntry<K, V> {
    /// Order-preserving unsigned radix key (already inverted when `SortDirection::Descending`).
    key: K,
    /// Associated value or 1-based original index.
    val: V,
}

/// Converts a 0-based `usize` slice index into a 1-based [`RInteger`].
///
/// # Arguments
/// * `zero_idx` - 0-based element index.
///
/// # Returns
/// 1-based [`RInteger`] (`RInteger::NA` only if exceeding `i32::MAX`).
#[inline]
fn to_one_based_rint(zero_idx: usize) -> RInteger {
    zero_idx
        .checked_add(1)
        .and_then(|o| i32::try_from(o).ok())
        .and_then(RInteger::from_finite_i32)
        .unwrap_or(RInteger::NA)
}

/// Sorts `items` stably by `u32` `key` using monotonic pre-checks, small-slice `sort_by_key`, or
/// 4-pass 8-bit LSD radix sort with trivial-byte skipping.
///
/// # Arguments
/// * `items` - Mutable slice of `(u32, V)` entries.
fn sort_keyed_u32<V: Copy>(items: &mut Vec<KeyedEntry<u32, V>>) {
    let len = items.len();
    if len <= 1
        || items
            .iter()
            .zip(items.iter().skip(1))
            .all(|(a, b)| a.key <= b.key)
    {
        return;
    }
    if items
        .iter()
        .zip(items.iter().skip(1))
        .all(|(a, b)| a.key > b.key)
    {
        items.reverse();
        return;
    }
    if len <= SMALL_RADIX_CUTOFF {
        items.sort_by_key(|e| e.key);
        return;
    }

    let mut scratch = items.clone();
    for shift in [0_u32, 8, 16, 24] {
        if radix_pass_u32(items, &mut scratch, shift) {
            core::mem::swap(items, &mut scratch);
        }
    }
}

/// Executes a single 8-bit LSD pass at `shift` over `src` into `dst`, returning `false` when a
/// single byte bucket holds all `src.len()` keys (skipping the scatter pass).
///
/// # Arguments
/// * `src` - Input keyed entries.
/// * `dst` - Output buffer of identical length.
/// * `shift` - Bit shift (`0`, `8`, `16`, or `24`).
///
/// # Returns
/// `true` when `dst` was populated, or `false` when the byte is uniform across `src`.
fn radix_pass_u32<V: Copy>(
    src: &[KeyedEntry<u32, V>],
    dst: &mut [KeyedEntry<u32, V>],
    shift: u32,
) -> bool {
    let len = src.len();
    let mut counts = [0_usize; 256];
    for entry in src {
        let b = usize::from(u8::try_from((entry.key >> shift) & 0xFF).unwrap_or(0));
        let _ = counts.get_mut(b).map(|c| *c = c.saturating_add(1));
    }
    if counts.contains(&len) {
        return false;
    }
    let mut offsets = [0_usize; 256];
    let mut running = 0_usize;
    for (off, &cnt) in offsets.iter_mut().zip(counts.iter()) {
        *off = running;
        running = running.saturating_add(cnt);
    }
    for &entry in src {
        let b = usize::from(u8::try_from((entry.key >> shift) & 0xFF).unwrap_or(0));
        let pos = offsets.get_mut(b).map_or(0, |p| {
            let cur = *p;
            *p = cur.saturating_add(1);
            cur
        });
        let _ = dst.get_mut(pos).map(|slot| *slot = entry);
    }
    true
}

/// Sorts `items` stably by `u64` `key` using monotonic pre-checks, small-slice `sort_by_key`, or
/// 8-pass 8-bit LSD radix sort with trivial-byte skipping (ping-ponging without extra `copy_from_slice` when even).
///
/// # Arguments
/// * `items` - Mutable `Vec` of `(u64, V)` entries.
fn sort_keyed_u64<V: Copy>(items: &mut Vec<KeyedEntry<u64, V>>) {
    let len = items.len();
    if len <= 1
        || items
            .iter()
            .zip(items.iter().skip(1))
            .all(|(a, b)| a.key <= b.key)
    {
        return;
    }
    if items
        .iter()
        .zip(items.iter().skip(1))
        .all(|(a, b)| a.key > b.key)
    {
        items.reverse();
        return;
    }
    if len <= SMALL_RADIX_CUTOFF {
        items.sort_by_key(|e| e.key);
        return;
    }

    let mut scratch = items.clone();
    for shift in [0_u32, 8, 16, 24, 32, 40, 48, 56] {
        if radix_pass_u64(items, &mut scratch, shift) {
            core::mem::swap(items, &mut scratch);
        }
    }
}

/// Executes a single 8-bit LSD pass at `shift` over 64-bit keyed `src` into `dst`.
///
/// # Arguments
/// * `src` - Input 64-bit keyed entries.
/// * `dst` - Output buffer of identical length.
/// * `shift` - Bit shift (`0`, `8`, ..., `56`).
///
/// # Returns
/// `true` when `dst` was populated, or `false` when all keys share the same byte at `shift`.
fn radix_pass_u64<V: Copy>(
    src: &[KeyedEntry<u64, V>],
    dst: &mut [KeyedEntry<u64, V>],
    shift: u32,
) -> bool {
    let len = src.len();
    let mut counts = [0_usize; 256];
    for entry in src {
        let b = usize::from(u8::try_from((entry.key >> shift) & 0xFF).unwrap_or(0));
        let _ = counts.get_mut(b).map(|c| *c = c.saturating_add(1));
    }
    if counts.contains(&len) {
        return false;
    }
    let mut offsets = [0_usize; 256];
    let mut running = 0_usize;
    for (off, &cnt) in offsets.iter_mut().zip(counts.iter()) {
        *off = running;
        running = running.saturating_add(cnt);
    }
    for &entry in src {
        let b = usize::from(u8::try_from((entry.key >> shift) & 0xFF).unwrap_or(0));
        let pos = offsets.get_mut(b).map_or(0, |p| {
            let cur = *p;
            *p = cur.saturating_add(1);
            cur
        });
        let _ = dst.get_mut(pos).map(|slot| *slot = entry);
    }
    true
}

/// Sorts an [`RInteger`] slice directly into sorted values according to `direction` and `na_policy`.
///
/// # Arguments
/// * `values` - Input [`RInteger`] slice.
/// * `direction` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
///
/// # Returns
/// Newly allocated sorted `Vec<RInteger>`.
#[must_use]
pub fn radix_sort_i32(
    values: &[RInteger],
    direction: SortDirection,
    na_policy: NaSortPolicy,
) -> Vec<RInteger> {
    let mut keyed = Vec::with_capacity(values.len());
    let mut na_count = 0_usize;
    for &v in values {
        if let Some(i) = v.to_finite_i32() {
            let k0 = encode_i32_radix_key(i);
            let key = match direction {
                SortDirection::Ascending => k0,
                SortDirection::Descending => !k0,
            };
            keyed.push(KeyedEntry { key, val: v });
        } else {
            na_count = na_count.saturating_add(1);
        }
    }
    sort_keyed_u32(&mut keyed);

    let total = match na_policy {
        NaSortPolicy::Omit => keyed.len(),
        NaSortPolicy::Last | NaSortPolicy::First => keyed.len().saturating_add(na_count),
    };
    let mut out = Vec::with_capacity(total);
    if na_policy == NaSortPolicy::First {
        out.resize(na_count, RInteger::NA);
    }
    out.extend(keyed.into_iter().map(|e| e.val));
    if na_policy == NaSortPolicy::Last {
        out.resize(out.len().saturating_add(na_count), RInteger::NA);
    }
    out
}

/// Computes the 1-based stable permutation `order(values)` for an [`RInteger`] slice.
///
/// # Arguments
/// * `values` - Input [`RInteger`] slice.
/// * `direction` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
#[must_use]
pub fn radix_order_i32(
    values: &[RInteger],
    direction: SortDirection,
    na_policy: NaSortPolicy,
) -> Vec<RInteger> {
    let mut keyed = Vec::with_capacity(values.len());
    let mut na_indices = Vec::new();
    for (idx, &v) in values.iter().enumerate() {
        let one_idx = to_one_based_rint(idx);
        if let Some(i) = v.to_finite_i32() {
            let k0 = encode_i32_radix_key(i);
            let key = match direction {
                SortDirection::Ascending => k0,
                SortDirection::Descending => !k0,
            };
            keyed.push(KeyedEntry { key, val: one_idx });
        } else if na_policy != NaSortPolicy::Omit {
            na_indices.push(one_idx);
        }
    }
    sort_keyed_u32(&mut keyed);

    let mut out = Vec::with_capacity(keyed.len().saturating_add(na_indices.len()));
    if na_policy == NaSortPolicy::First {
        out.extend(na_indices.iter().copied());
    }
    out.extend(keyed.into_iter().map(|e| e.val));
    if na_policy == NaSortPolicy::Last {
        out.extend(na_indices);
    }
    out
}

/// Sorts an [`RDouble`] slice directly into sorted values, preserving input encounter order among
/// `NA_real_` and `NaN` payloads when retained via `na.last = TRUE` / `FALSE`.
///
/// # Arguments
/// * `values` - Input [`RDouble`] slice.
/// * `direction` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
///
/// # Returns
/// Newly allocated sorted `Vec<RDouble>`.
#[must_use]
pub fn radix_sort_f64(
    values: &[RDouble],
    direction: SortDirection,
    na_policy: NaSortPolicy,
) -> Vec<RDouble> {
    let mut keyed = Vec::with_capacity(values.len());
    let mut na_vals = Vec::new();
    for &v in values {
        if v.is_na_or_nan() {
            if na_policy != NaSortPolicy::Omit {
                na_vals.push(v);
            }
        } else {
            let k0 = encode_f64_radix_key(v.to_f64());
            let key = match direction {
                SortDirection::Ascending => k0,
                SortDirection::Descending => !k0,
            };
            keyed.push(KeyedEntry { key, val: v });
        }
    }
    sort_keyed_u64(&mut keyed);

    let mut out = Vec::with_capacity(keyed.len().saturating_add(na_vals.len()));
    if na_policy == NaSortPolicy::First {
        out.extend(na_vals.iter().copied());
    }
    out.extend(keyed.into_iter().map(|e| e.val));
    if na_policy == NaSortPolicy::Last {
        out.extend(na_vals);
    }
    out
}

/// Computes the 1-based stable permutation `order(values)` for an [`RDouble`] slice.
///
/// # Arguments
/// * `values` - Input [`RDouble`] slice.
/// * `direction` - [`SortDirection`].
/// * `na_policy` - [`NaSortPolicy`].
///
/// # Returns
/// 1-based permutation indices (`Vec<RInteger>`).
#[must_use]
pub fn radix_order_f64(
    values: &[RDouble],
    direction: SortDirection,
    na_policy: NaSortPolicy,
) -> Vec<RInteger> {
    let mut keyed = Vec::with_capacity(values.len());
    let mut na_indices = Vec::new();
    for (idx, &v) in values.iter().enumerate() {
        let one_idx = to_one_based_rint(idx);
        if v.is_na_or_nan() {
            if na_policy != NaSortPolicy::Omit {
                na_indices.push(one_idx);
            }
        } else {
            let k0 = encode_f64_radix_key(v.to_f64());
            let key = match direction {
                SortDirection::Ascending => k0,
                SortDirection::Descending => !k0,
            };
            keyed.push(KeyedEntry { key, val: one_idx });
        }
    }
    sort_keyed_u64(&mut keyed);

    let mut out = Vec::with_capacity(keyed.len().saturating_add(na_indices.len()));
    if na_policy == NaSortPolicy::First {
        out.extend(na_indices.iter().copied());
    }
    out.extend(keyed.into_iter().map(|e| e.val));
    if na_policy == NaSortPolicy::Last {
        out.extend(na_indices);
    }
    out
}
