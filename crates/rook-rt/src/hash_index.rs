// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Cache-friendly dense integer LUTs and open-addressed primitive hash tables (`rook-rt::hash_index`).
//!
//! Accelerates `match`, `%in%`, `unique`, `duplicated`, `anyDuplicated`, and `tabulate` across
//! `CompactSeq`, `Integer`, `Double` (separating `NA_real_` payload `1954` from non-NA `NaN`s and
//! canonicalizing `-0.0` to `+0.0`), and `Character` slices in `O(n + m)` time with zero `unsafe`.

use crate::seq::CompactSeqDesc;
use rook_core::{RDouble, RInteger, RLogical};

/// Maximum dense integer value span (`max - min`) materialized into a direct [`DenseIntMatchLut`].
pub const MAX_DENSE_LUT_SPAN: u64 = 1_048_576;

/// 64-bit golden-ratio odd multiplier used for Fibonacci multiplicative hashing.
const FIBONACCI_MULT: u64 = 0x9E37_79B9_7F4A_7C15;

/// Converts a 0-based `usize` index into a 1-based `i32` position (`0` on `i32` overflow).
///
/// # Arguments
/// * `zero_idx` - 0-based element index.
///
/// # Returns
/// 1-based `i32` position (`>= 1` for valid R vector lengths).
#[inline]
fn one_based_i32(zero_idx: usize) -> i32 {
    zero_idx
        .checked_add(1)
        .and_then(|o| i32::try_from(o).ok())
        .unwrap_or(0)
}

/// Computes power-of-two open-addressing table capacity (`>= 16`, load factor `<= 50%`) and right-shift.
///
/// # Arguments
/// * `item_count` - Number of items to insert.
///
/// # Returns
/// `(capacity, mask, fib_shift)` tuple.
#[inline]
fn open_table_geometry(item_count: usize) -> (usize, usize, u32) {
    let cap = item_count
        .saturating_mul(2)
        .max(16)
        .checked_next_power_of_two()
        .unwrap_or(16);
    let bits = cap.trailing_zeros().max(1);
    let shift = 64_u32.saturating_sub(bits);
    (cap, cap.saturating_sub(1), shift)
}

/// Evaluates `match(keys, seq, nomatch)` in `O(|keys|)` arithmetic time with **zero** table memory.
///
/// # Arguments
/// * `keys` - Query [`RInteger`] slice.
/// * `seq` - Target [`CompactSeqDesc`] (`start + k * step`, `0 <= k < len`).
/// * `nomatch` - Fallback [`RInteger`] returned when a query key is absent or `NA_integer_`.
///
/// # Returns
/// 1-based match positions (`Vec<RInteger>`).
#[must_use]
pub fn match_int_in_compact_seq(
    keys: &[RInteger],
    seq: CompactSeqDesc,
    nomatch: RInteger,
) -> Vec<RInteger> {
    if seq.len == 0 {
        return vec![nomatch; keys.len()];
    }
    if seq.step == 1 {
        let start = seq.start;
        let len = seq.len;
        return keys
            .iter()
            .map(|&q| {
                q.to_finite_i32()
                    .and_then(|v| i64::from(v).checked_sub(start))
                    .and_then(|d| u64::try_from(d).ok())
                    .filter(|&ku| ku < len)
                    .and_then(|ku| ku.checked_add(1))
                    .and_then(|p1| i32::try_from(p1).ok())
                    .and_then(RInteger::from_finite_i32)
                    .unwrap_or(nomatch)
            })
            .collect();
    }
    keys.iter()
        .map(|&q| {
            lookup_in_compact_seq(q, seq)
                .and_then(|ku| ku.checked_add(1))
                .and_then(|p1| i32::try_from(p1).ok())
                .and_then(RInteger::from_finite_i32)
                .unwrap_or(nomatch)
        })
        .collect()
}

/// Evaluates `keys %in% seq` in `O(|keys|)` arithmetic time directly into `Vec<RLogical>`.
///
/// # Arguments
/// * `keys` - Query [`RInteger`] slice.
/// * `seq` - Target [`CompactSeqDesc`].
///
/// # Returns
/// Boolean membership flags (`Vec<RLogical>`, never `NA`).
#[must_use]
pub fn in_int_compact_seq(keys: &[RInteger], seq: CompactSeqDesc) -> Vec<RLogical> {
    if seq.len == 0 {
        return vec![RLogical::False; keys.len()];
    }
    keys.iter()
        .map(|&q| RLogical::from_bool(lookup_in_compact_seq(q, seq).is_some()))
        .collect()
}

/// Computes the 0-based index `k` (`0 <= k < seq.len`) if `q` equals `seq.start + k * seq.step`.
///
/// # Arguments
/// * `q` - Candidate [`RInteger`].
/// * `seq` - Non-empty [`CompactSeqDesc`].
///
/// # Returns
/// `Some(k)` when `q` lies in `seq`, otherwise `None`.
#[inline]
fn lookup_in_compact_seq(q: RInteger, seq: CompactSeqDesc) -> Option<u64> {
    let v = i64::from(q.to_finite_i32()?);
    let diff = v.checked_sub(seq.start)?;
    let rem = diff.checked_rem(seq.step)?;
    if rem != 0 {
        return None;
    }
    let idx = diff.checked_div(seq.step).unwrap_or(0);
    let ku = u64::try_from(idx).ok()?;
    (ku < seq.len).then_some(ku)
}

/// Direct-indexed first-occurrence lookup table for bounded integer value ranges.
pub struct DenseIntMatchLut {
    /// Minimum finite integer value represented at `slots[0]`.
    min_val: i64,
    /// First 1-based occurrence (`RInteger::ZERO` denotes absent; `>= 1` denotes 1-based hit).
    slots: Vec<RInteger>,
    /// First 1-based occurrence of `NA_integer_`, if present in `table`.
    na_pos: Option<RInteger>,
}

impl DenseIntMatchLut {
    /// Builds a [`DenseIntMatchLut`] when `table`'s finite range fits within bounded density limits.
    ///
    /// # Arguments
    /// * `table` - Lookup table [`RInteger`] slice.
    ///
    /// # Returns
    /// `Some(DenseIntMatchLut)` when dense indexing is compact, or `None` when sparse.
    #[must_use]
    pub fn try_build(table: &[RInteger]) -> Option<Self> {
        let mut min_v = i32::MAX;
        let mut max_v = i32::MIN;
        let mut has_finite = false;
        let mut na_pos = None;

        for (idx, &v) in table.iter().enumerate() {
            if let Some(iv) = v.to_finite_i32() {
                if has_finite {
                    min_v = min_v.min(iv);
                    max_v = max_v.max(iv);
                } else {
                    min_v = iv;
                    max_v = iv;
                    has_finite = true;
                }
            } else if na_pos.is_none() {
                na_pos = RInteger::from_finite_i32(one_based_i32(idx));
            }
        }

        if !has_finite {
            return Some(Self {
                min_val: 0,
                slots: Vec::new(),
                na_pos,
            });
        }

        let min_64 = i64::from(min_v);
        let span = u64::try_from(i64::from(max_v).saturating_sub(min_64)).unwrap_or(u64::MAX);
        let max_allowed = u64::try_from(table.len())
            .unwrap_or(0)
            .max(256)
            .saturating_mul(4)
            .min(MAX_DENSE_LUT_SPAN);
        if span > max_allowed {
            return None;
        }

        let lut_len = usize::try_from(span.saturating_add(1)).unwrap_or(0);
        let mut slots = vec![RInteger::ZERO; lut_len];
        for (idx, &v) in table.iter().enumerate() {
            if let Some(iv) = v.to_finite_i32() {
                let off =
                    usize::try_from(i64::from(iv).saturating_sub(min_64)).unwrap_or(usize::MAX);
                let _ = slots.get_mut(off).map(|cell| {
                    if *cell == RInteger::ZERO {
                        *cell =
                            RInteger::from_finite_i32(one_based_i32(idx)).unwrap_or(RInteger::ZERO);
                    }
                });
            }
        }

        Some(Self {
            min_val: min_64,
            slots,
            na_pos,
        })
    }

    /// Looks up the first 1-based position of `key` (or `nomatch` when absent).
    ///
    /// # Arguments
    /// * `key` - Query [`RInteger`].
    /// * `nomatch` - Fallback [`RInteger`].
    ///
    /// # Returns
    /// 1-based position or `nomatch`.
    #[inline]
    #[must_use]
    pub fn lookup(&self, key: RInteger, nomatch: RInteger) -> RInteger {
        let Some(iv) = key.to_finite_i32() else {
            return self.na_pos.unwrap_or(nomatch);
        };
        let Some(off) = usize::try_from(i64::from(iv).saturating_sub(self.min_val)).ok() else {
            return nomatch;
        };
        match self.slots.get(off).copied() {
            Some(pos) if pos != RInteger::ZERO => pos,
            _ => nomatch,
        }
    }

    /// Returns `true` iff `key` appears at least once in the indexed table.
    ///
    /// # Arguments
    /// * `key` - Query [`RInteger`].
    ///
    /// # Returns
    /// `true` when present, `false` when absent.
    #[inline]
    #[must_use]
    pub fn contains(&self, key: RInteger) -> bool {
        let Some(iv) = key.to_finite_i32() else {
            return self.na_pos.is_some();
        };
        usize::try_from(i64::from(iv).saturating_sub(self.min_val))
            .ok()
            .and_then(|off| self.slots.get(off))
            .is_some_and(|&pos| pos != RInteger::ZERO)
    }
}

/// Open-addressed Fibonacci-hashed first-position table for arbitrary 32-bit [`RInteger`] slices.
pub struct IntFirstPosTable {
    /// Flat `(key, first_1based_pos)` slots (`pos == 0` denotes an empty slot).
    slots: Vec<(i32, i32)>,
    /// Power-of-two capacity bitmask (`slots.len() - 1`).
    mask: usize,
    /// Right shift (`64 - log2(cap)`) mapping Fibonacci product to initial bucket.
    shift: u32,
    /// First 1-based occurrence of `NA_integer_`, if present.
    na_pos: Option<RInteger>,
}

impl IntFirstPosTable {
    /// Builds an [`IntFirstPosTable`] indexing first occurrences in `table`.
    ///
    /// # Arguments
    /// * `table` - Lookup table [`RInteger`] slice.
    ///
    /// # Returns
    /// Populated [`IntFirstPosTable`].
    #[must_use]
    pub fn build(table: &[RInteger]) -> Self {
        if table.is_empty() {
            return Self {
                slots: Vec::new(),
                mask: 0,
                shift: 63,
                na_pos: None,
            };
        }
        let (cap, mask, shift) = open_table_geometry(table.len());
        let mut out = Self {
            slots: vec![(0, 0); cap],
            mask,
            shift,
            na_pos: None,
        };
        for (idx, &v) in table.iter().enumerate() {
            let pos1 = one_based_i32(idx);
            let _ = out.insert_first(v, pos1);
        }
        out
    }

    /// Inserts `(val, pos1)` if `val` has not been seen yet, returning `true` when newly inserted.
    ///
    /// # Arguments
    /// * `val` - Candidate [`RInteger`].
    /// * `pos1` - 1-based encounter index (`>= 1`).
    ///
    /// # Returns
    /// `true` if `val` was newly inserted, `false` if already present.
    fn insert_first(&mut self, val: RInteger, pos1: i32) -> bool {
        let Some(iv) = val.to_finite_i32() else {
            if self.na_pos.is_some() {
                return false;
            }
            self.na_pos = RInteger::from_finite_i32(pos1);
            return true;
        };
        let raw_u = u64::from(u32::from_ne_bytes(iv.to_ne_bytes()));
        let mut idx = usize::try_from(raw_u.wrapping_mul(FIBONACCI_MULT) >> self.shift)
            .unwrap_or(0)
            & self.mask;
        loop {
            let (sk, spos) = self.slots.get(idx).copied().unwrap_or((0, 0));
            if spos == 0 {
                let _ = self.slots.get_mut(idx).map(|slot| *slot = (iv, pos1));
                return true;
            }
            if sk == iv {
                return false;
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }

    /// Looks up the first 1-based position of `key` (or `nomatch` when absent).
    ///
    /// # Arguments
    /// * `key` - Query [`RInteger`].
    /// * `nomatch` - Fallback [`RInteger`].
    ///
    /// # Returns
    /// 1-based position or `nomatch`.
    #[must_use]
    pub fn lookup(&self, key: RInteger, nomatch: RInteger) -> RInteger {
        let Some(iv) = key.to_finite_i32() else {
            return self.na_pos.unwrap_or(nomatch);
        };
        let raw_u = u64::from(u32::from_ne_bytes(iv.to_ne_bytes()));
        let mut idx = usize::try_from(raw_u.wrapping_mul(FIBONACCI_MULT) >> self.shift)
            .unwrap_or(0)
            & self.mask;
        loop {
            let Some(&(sk, spos)) = self.slots.get(idx) else {
                return nomatch;
            };
            if spos == 0 {
                return nomatch;
            }
            if sk == iv {
                return RInteger::from_finite_i32(spos).unwrap_or(nomatch);
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }

    /// Returns `true` iff `key` exists in this table.
    ///
    /// # Arguments
    /// * `key` - Query [`RInteger`].
    ///
    /// # Returns
    /// `true` when present, `false` when absent.
    #[must_use]
    pub fn contains(&self, key: RInteger) -> bool {
        let Some(iv) = key.to_finite_i32() else {
            return self.na_pos.is_some();
        };
        let raw_u = u64::from(u32::from_ne_bytes(iv.to_ne_bytes()));
        let mut idx = usize::try_from(raw_u.wrapping_mul(FIBONACCI_MULT) >> self.shift)
            .unwrap_or(0)
            & self.mask;
        loop {
            let Some(&(sk, spos)) = self.slots.get(idx) else {
                return false;
            };
            if spos == 0 {
                return false;
            }
            if sk == iv {
                return true;
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }
}

/// Evaluates `match(x, table, nomatch)` for [`RInteger`] slices, automatically choosing
/// [`DenseIntMatchLut`] when bounded or [`IntFirstPosTable`] when sparse.
///
/// # Arguments
/// * `x` - Query [`RInteger`] slice.
/// * `table` - Lookup table [`RInteger`] slice.
/// * `nomatch` - Fallback [`RInteger`].
///
/// # Returns
/// 1-based match vector (`Vec<RInteger>`).
#[must_use]
pub fn match_int_slice(x: &[RInteger], table: &[RInteger], nomatch: RInteger) -> Vec<RInteger> {
    if let Some(lut) = DenseIntMatchLut::try_build(table) {
        return x.iter().map(|&q| lut.lookup(q, nomatch)).collect();
    }
    let tbl = IntFirstPosTable::build(table);
    x.iter().map(|&q| tbl.lookup(q, nomatch)).collect()
}

/// Evaluates `x %in% table` for [`RInteger`] slices directly into `Vec<RLogical>`.
///
/// # Arguments
/// * `x` - Query [`RInteger`] slice.
/// * `table` - Lookup table [`RInteger`] slice.
///
/// # Returns
/// Membership flags (`Vec<RLogical>`).
#[must_use]
pub fn in_int_slice(x: &[RInteger], table: &[RInteger]) -> Vec<RLogical> {
    if let Some(lut) = DenseIntMatchLut::try_build(table) {
        return x
            .iter()
            .map(|&q| RLogical::from_bool(lut.contains(q)))
            .collect();
    }
    let tbl = IntFirstPosTable::build(table);
    x.iter()
        .map(|&q| RLogical::from_bool(tbl.contains(q)))
        .collect()
}

/// Evaluates `duplicated(items)` in `O(n)` time over an [`RInteger`] slice.
///
/// # Arguments
/// * `items` - Input [`RInteger`] slice.
///
/// # Returns
/// Duplicate flags (`Vec<RLogical>`).
#[must_use]
pub fn int_duplicated(items: &[RInteger]) -> Vec<RLogical> {
    if items.is_empty() {
        return Vec::new();
    }
    let (cap, mask, shift) = open_table_geometry(items.len());
    let mut tbl = IntFirstPosTable {
        slots: vec![(0, 0); cap],
        mask,
        shift,
        na_pos: None,
    };
    items
        .iter()
        .enumerate()
        .map(|(i, &v)| RLogical::from_bool(!tbl.insert_first(v, one_based_i32(i))))
        .collect()
}

/// Evaluates `anyDuplicated(items)` in `O(n)` time with immediate short-circuiting on the first duplicate.
///
/// # Arguments
/// * `items` - Input [`RInteger`] slice.
///
/// # Returns
/// 1-based index of the first duplicate, or `0` if all elements are unique.
#[must_use]
pub fn int_any_duplicated(items: &[RInteger]) -> i32 {
    if items.len() <= 1 {
        return 0;
    }
    let (cap, mask, shift) = open_table_geometry(items.len());
    let mut tbl = IntFirstPosTable {
        slots: vec![(0, 0); cap],
        mask,
        shift,
        na_pos: None,
    };
    for (i, &v) in items.iter().enumerate() {
        let pos1 = one_based_i32(i);
        if !tbl.insert_first(v, pos1) {
            return pos1;
        }
    }
    0
}

/// Canonicalizes a non-`NA`/non-`NaN` [`RDouble`] into 64-bit bits (`-0.0 -> +0.0` = `0_u64`).
///
/// # Arguments
/// * `d` - Non-`NaN` [`RDouble`].
///
/// # Returns
/// Canonical `u64` bit pattern.
#[inline]
fn canonical_f64_bits(d: RDouble) -> u64 {
    if d.to_f64() == 0.0 {
        0_u64
    } else {
        d.to_bits()
    }
}

/// Open-addressed Fibonacci-hashed first-position table for [`RDouble`] slices.
///
/// Separates `NA_real_` (`0x7ff8_0000_0000_07a2`, payload `1954`) from non-`NA` IEEE `NaN`s and
/// canonicalizes `-0.0` to `+0.0` (`0_u64`) for 100% R 4.x compliance.
pub struct DoubleFirstPosTable {
    /// Flat `(canonical_bits, first_1based_pos)` slots (`pos == 0` denotes an empty slot).
    slots: Vec<(u64, i32)>,
    /// Power-of-two capacity bitmask (`slots.len() - 1`).
    mask: usize,
    /// Right shift (`64 - log2(cap)`).
    shift: u32,
    /// First 1-based occurrence of `NA_real_` (`1954` payload).
    na_real_pos: Option<RInteger>,
    /// First 1-based occurrence of non-`NA` `NaN`.
    nan_pos: Option<RInteger>,
}

impl DoubleFirstPosTable {
    /// Builds a [`DoubleFirstPosTable`] indexing first occurrences in `table`.
    ///
    /// # Arguments
    /// * `table` - Lookup table [`RDouble`] slice.
    ///
    /// # Returns
    /// Populated [`DoubleFirstPosTable`].
    #[must_use]
    pub fn build(table: &[RDouble]) -> Self {
        if table.is_empty() {
            return Self {
                slots: Vec::new(),
                mask: 0,
                shift: 63,
                na_real_pos: None,
                nan_pos: None,
            };
        }
        let (cap, mask, shift) = open_table_geometry(table.len());
        let mut out = Self {
            slots: vec![(0, 0); cap],
            mask,
            shift,
            na_real_pos: None,
            nan_pos: None,
        };
        for (idx, &d) in table.iter().enumerate() {
            let _ = out.insert_first(d, one_based_i32(idx));
        }
        out
    }

    /// Inserts `(d, pos1)` if not yet seen, returning `true` when newly inserted.
    ///
    /// # Arguments
    /// * `d` - Candidate [`RDouble`].
    /// * `pos1` - 1-based encounter index (`>= 1`).
    ///
    /// # Returns
    /// `true` if `d` was newly inserted, `false` if already present.
    fn insert_first(&mut self, d: RDouble, pos1: i32) -> bool {
        if d.is_na_real() {
            if self.na_real_pos.is_some() {
                return false;
            }
            self.na_real_pos = RInteger::from_finite_i32(pos1);
            return true;
        }
        if d.is_nan_not_na() {
            if self.nan_pos.is_some() {
                return false;
            }
            self.nan_pos = RInteger::from_finite_i32(pos1);
            return true;
        }
        let bits = canonical_f64_bits(d);
        let mixed = bits ^ (bits >> 32);
        let mut idx = usize::try_from(mixed.wrapping_mul(FIBONACCI_MULT) >> self.shift)
            .unwrap_or(0)
            & self.mask;
        loop {
            let (sbits, spos) = self.slots.get(idx).copied().unwrap_or((0, 0));
            if spos == 0 {
                let _ = self.slots.get_mut(idx).map(|slot| *slot = (bits, pos1));
                return true;
            }
            if sbits == bits {
                return false;
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }

    /// Looks up the first 1-based position of `key` (or `nomatch` when absent).
    ///
    /// # Arguments
    /// * `key` - Query [`RDouble`].
    /// * `nomatch` - Fallback [`RInteger`].
    ///
    /// # Returns
    /// 1-based position or `nomatch`.
    #[must_use]
    pub fn lookup(&self, key: RDouble, nomatch: RInteger) -> RInteger {
        if key.is_na_real() {
            return self.na_real_pos.unwrap_or(nomatch);
        }
        if key.is_nan_not_na() {
            return self.nan_pos.unwrap_or(nomatch);
        }
        let bits = canonical_f64_bits(key);
        let mixed = bits ^ (bits >> 32);
        let mut idx = usize::try_from(mixed.wrapping_mul(FIBONACCI_MULT) >> self.shift)
            .unwrap_or(0)
            & self.mask;
        loop {
            let Some(&(sbits, spos)) = self.slots.get(idx) else {
                return nomatch;
            };
            if spos == 0 {
                return nomatch;
            }
            if sbits == bits {
                return RInteger::from_finite_i32(spos).unwrap_or(nomatch);
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }

    /// Returns `true` iff `key` exists in this table.
    ///
    /// # Arguments
    /// * `key` - Query [`RDouble`].
    ///
    /// # Returns
    /// `true` when present, `false` when absent.
    #[must_use]
    pub fn contains(&self, key: RDouble) -> bool {
        if key.is_na_real() {
            return self.na_real_pos.is_some();
        }
        if key.is_nan_not_na() {
            return self.nan_pos.is_some();
        }
        let bits = canonical_f64_bits(key);
        let mixed = bits ^ (bits >> 32);
        let mut idx = usize::try_from(mixed.wrapping_mul(FIBONACCI_MULT) >> self.shift)
            .unwrap_or(0)
            & self.mask;
        loop {
            let Some(&(sbits, spos)) = self.slots.get(idx) else {
                return false;
            };
            if spos == 0 {
                return false;
            }
            if sbits == bits {
                return true;
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }
}

/// Evaluates `duplicated(items)` in `O(n)` time over an [`RDouble`] slice.
///
/// # Arguments
/// * `items` - Input [`RDouble`] slice.
///
/// # Returns
/// Duplicate flags (`Vec<RLogical>`).
#[must_use]
pub fn dbl_duplicated(items: &[RDouble]) -> Vec<RLogical> {
    if items.is_empty() {
        return Vec::new();
    }
    let (cap, mask, shift) = open_table_geometry(items.len());
    let mut tbl = DoubleFirstPosTable {
        slots: vec![(0, 0); cap],
        mask,
        shift,
        na_real_pos: None,
        nan_pos: None,
    };
    items
        .iter()
        .enumerate()
        .map(|(i, &d)| RLogical::from_bool(!tbl.insert_first(d, one_based_i32(i))))
        .collect()
}

/// Evaluates `anyDuplicated(items)` in `O(n)` time over an [`RDouble`] slice.
///
/// # Arguments
/// * `items` - Input [`RDouble`] slice.
///
/// # Returns
/// 1-based index of the first duplicate, or `0` if all elements are unique.
#[must_use]
pub fn dbl_any_duplicated(items: &[RDouble]) -> i32 {
    if items.len() <= 1 {
        return 0;
    }
    let (cap, mask, shift) = open_table_geometry(items.len());
    let mut tbl = DoubleFirstPosTable {
        slots: vec![(0, 0); cap],
        mask,
        shift,
        na_real_pos: None,
        nan_pos: None,
    };
    for (i, &d) in items.iter().enumerate() {
        let pos1 = one_based_i32(i);
        if !tbl.insert_first(d, pos1) {
            return pos1;
        }
    }
    0
}

/// Computes deterministic 64-bit FNV-1a hash over an arbitrary byte slice.
///
/// # Arguments
/// * `bytes` - Input byte slice.
///
/// # Returns
/// 64-bit FNV-1a hash.
#[inline]
fn hash_bytes_fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Computes deterministic 64-bit FNV-1a hash over UTF-8 string bytes.
///
/// # Arguments
/// * `s` - Input string slice.
///
/// # Returns
/// 64-bit FNV-1a hash.
#[inline]
fn hash_str_fnv1a(s: &str) -> u64 {
    hash_bytes_fnv1a(s.as_bytes())
}

/// Borrowed open-addressed first-position table for `Character` (`&[Option<String>]`) slices.
///
/// Avoids cloning `String` keys by storing compact 4-byte `1based_pos` slots referencing `table`.
pub struct StringFirstPosTable<'a> {
    /// Borrowed `Character` lookup slice.
    table: &'a [Option<String>],
    /// Flat `first_1based_pos` slots (`0` denotes an empty slot).
    slots: Vec<i32>,
    /// Power-of-two capacity bitmask (`slots.len() - 1`).
    mask: usize,
    /// Right shift (`64 - log2(cap)`).
    shift: u32,
    /// First 1-based occurrence of `NA_character_` (`None`).
    na_chr_pos: Option<RInteger>,
}

impl<'a> StringFirstPosTable<'a> {
    /// Builds a [`StringFirstPosTable`] over borrowed `table` without cloning strings.
    ///
    /// # Arguments
    /// * `table` - Lookup table `Option<String>` slice.
    ///
    /// # Returns
    /// Populated [`StringFirstPosTable`].
    #[must_use]
    pub fn build(table: &'a [Option<String>]) -> Self {
        if table.is_empty() {
            return Self {
                table,
                slots: Vec::new(),
                mask: 0,
                shift: 63,
                na_chr_pos: None,
            };
        }
        let (cap, mask, shift) = open_table_geometry(table.len());
        let mut out = Self {
            table,
            slots: vec![0; cap],
            mask,
            shift,
            na_chr_pos: None,
        };
        for (idx, item) in table.iter().enumerate() {
            let _ = out.insert_first(item.as_deref(), one_based_i32(idx));
        }
        out
    }

    /// Inserts `(opt_s, pos1)` if not yet seen, returning `true` when newly inserted.
    ///
    /// # Arguments
    /// * `opt_s` - Optional `&str` (`None` = `NA_character_`).
    /// * `pos1` - 1-based index into `self.table`.
    ///
    /// # Returns
    /// `true` if newly inserted, `false` if already present.
    fn insert_first(&mut self, opt_s: Option<&str>, pos1: i32) -> bool {
        let Some(s) = opt_s else {
            if self.na_chr_pos.is_some() {
                return false;
            }
            self.na_chr_pos = RInteger::from_finite_i32(pos1);
            return true;
        };
        let h = hash_str_fnv1a(s);
        let mut idx =
            usize::try_from(h.wrapping_mul(FIBONACCI_MULT) >> self.shift).unwrap_or(0) & self.mask;
        loop {
            let spos = self.slots.get(idx).copied().unwrap_or(0);
            if spos == 0 {
                let _ = self.slots.get_mut(idx).map(|slot| *slot = pos1);
                return true;
            }
            let existing = usize::try_from(spos.saturating_sub(1))
                .ok()
                .and_then(|ti| self.table.get(ti))
                .and_then(Option::as_deref);
            if existing == Some(s) {
                return false;
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }

    /// Looks up the first 1-based position of `key` (or `nomatch` when absent).
    ///
    /// # Arguments
    /// * `key` - Optional query `&str` (`None` = `NA_character_`).
    /// * `nomatch` - Fallback [`RInteger`].
    ///
    /// # Returns
    /// 1-based position or `nomatch`.
    #[must_use]
    pub fn lookup(&self, key: Option<&str>, nomatch: RInteger) -> RInteger {
        let Some(s) = key else {
            return self.na_chr_pos.unwrap_or(nomatch);
        };
        let h = hash_str_fnv1a(s);
        let mut idx =
            usize::try_from(h.wrapping_mul(FIBONACCI_MULT) >> self.shift).unwrap_or(0) & self.mask;
        loop {
            let Some(&spos) = self.slots.get(idx) else {
                return nomatch;
            };
            if spos == 0 {
                return nomatch;
            }
            let existing = usize::try_from(spos.saturating_sub(1))
                .ok()
                .and_then(|ti| self.table.get(ti))
                .and_then(Option::as_deref);
            if existing == Some(s) {
                return RInteger::from_finite_i32(spos).unwrap_or(nomatch);
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }

    /// Returns `true` iff `key` exists in this table.
    ///
    /// # Arguments
    /// * `key` - Optional query `&str`.
    ///
    /// # Returns
    /// `true` when present, `false` when absent.
    #[must_use]
    pub fn contains(&self, key: Option<&str>) -> bool {
        let Some(s) = key else {
            return self.na_chr_pos.is_some();
        };
        let h = hash_str_fnv1a(s);
        let mut idx =
            usize::try_from(h.wrapping_mul(FIBONACCI_MULT) >> self.shift).unwrap_or(0) & self.mask;
        loop {
            let Some(&spos) = self.slots.get(idx) else {
                return false;
            };
            if spos == 0 {
                return false;
            }
            let existing = usize::try_from(spos.saturating_sub(1))
                .ok()
                .and_then(|ti| self.table.get(ti))
                .and_then(Option::as_deref);
            if existing == Some(s) {
                return true;
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }
}

/// Evaluates `duplicated(items)` in `O(n)` time over a `Character` (`&[Option<String>]`) slice.
///
/// # Arguments
/// * `items` - Input `Option<String>` slice.
///
/// # Returns
/// Duplicate flags (`Vec<RLogical>`).
#[must_use]
pub fn chr_duplicated(items: &[Option<String>]) -> Vec<RLogical> {
    if items.is_empty() {
        return Vec::new();
    }
    let (cap, mask, shift) = open_table_geometry(items.len());
    let mut tbl = StringFirstPosTable {
        table: items,
        slots: vec![0; cap],
        mask,
        shift,
        na_chr_pos: None,
    };
    items
        .iter()
        .enumerate()
        .map(|(i, s)| RLogical::from_bool(!tbl.insert_first(s.as_deref(), one_based_i32(i))))
        .collect()
}

/// Evaluates `anyDuplicated(items)` in `O(n)` time over a `Character` (`&[Option<String>]`) slice.
///
/// # Arguments
/// * `items` - Input `Option<String>` slice.
///
/// # Returns
/// 1-based index of the first duplicate, or `0` if all elements are unique.
#[must_use]
pub fn chr_any_duplicated(items: &[Option<String>]) -> i32 {
    if items.len() <= 1 {
        return 0;
    }
    let (cap, mask, shift) = open_table_geometry(items.len());
    let mut tbl = StringFirstPosTable {
        table: items,
        slots: vec![0; cap],
        mask,
        shift,
        na_chr_pos: None,
    };
    for (i, s) in items.iter().enumerate() {
        let pos1 = one_based_i32(i);
        if !tbl.insert_first(s.as_deref(), pos1) {
            return pos1;
        }
    }
    0
}

/// Evaluates R's `tabulate(bin, nbins)` counting positive integers in `1..=nbins` (ignoring `<= 0` and `NA`).
///
/// # Arguments
/// * `bins` - Input 1-based integer bin vector.
/// * `nbins` - Output bin count (`None` defaults to `max(1, bins, na.rm = TRUE)` or `0` if none `>= 1`).
///
/// # Returns
/// Bin count vector (`Vec<RInteger>`).
#[must_use]
pub fn tabulate_int(bins: &[RInteger], nbins: Option<usize>) -> Vec<RInteger> {
    let resolved_nbins = nbins.unwrap_or_else(|| {
        bins.iter()
            .filter_map(|b| b.to_finite_i32())
            .filter(|&v| v >= 1)
            .filter_map(|v| usize::try_from(v).ok())
            .max()
            .unwrap_or(0)
    });
    let mut counts = vec![0_i32; resolved_nbins];
    for &b in bins {
        if let Some(v) = b.to_finite_i32()
            && v >= 1
        {
            let idx = usize::try_from(v.saturating_sub(1)).unwrap_or(usize::MAX);
            let _ = counts
                .get_mut(idx)
                .map(|slot| *slot = slot.saturating_add(1));
        }
    }
    counts
        .into_iter()
        .map(|c| RInteger::from_finite_i32(c).unwrap_or(RInteger::NA))
        .collect()
}

/// Single-pass open-addressed group-index partitioner and `O(1)` hash-join index over canonical byte keys.
///
/// Powers `split`, `tapply`, `by`, `aggregate`, `ave`, and relational `merge` joins in `O(N + M)` average time.
#[derive(Debug)]
pub struct ByteKeyGroupTable<'a> {
    /// Borrowed per-row canonical byte-key slice.
    keys: &'a [Vec<u8>],
    /// Open-addressed `1-based` group id slots (`0` denotes empty; `g + 1` denotes group `g`).
    slots: Vec<usize>,
    /// Power-of-two capacity bitmask (`slots.len() - 1`).
    mask: usize,
    /// Fibonacci right-shift (`64 - log2(cap)`).
    shift: u32,
    /// 0-based index of the first representative row for each discovered group `0..group_count()`.
    pub first_rep_indices: Vec<usize>,
    /// 0-based group id assigned to each input row `0..keys.len()`.
    pub group_of_row: Vec<usize>,
    /// Contiguous 0-based row-index buckets for each group `0..group_count()` in encounter order.
    pub buckets: Vec<Vec<usize>>,
}

impl<'a> ByteKeyGroupTable<'a> {
    /// Partitions `keys` into distinct equivalence groups in a single `O(N)` open-addressed pass.
    ///
    /// # Arguments
    /// * `keys` - Per-row canonical byte-key slice.
    ///
    /// # Returns
    /// Populated [`ByteKeyGroupTable`] with `first_rep_indices`, `group_of_row`, and `buckets`.
    #[must_use]
    pub fn partition(keys: &'a [Vec<u8>]) -> Self {
        if keys.is_empty() {
            return Self {
                keys,
                slots: Vec::new(),
                mask: 0,
                shift: 63,
                first_rep_indices: Vec::new(),
                group_of_row: Vec::new(),
                buckets: Vec::new(),
            };
        }
        let (cap, mask, shift) = open_table_geometry(keys.len());
        let mut out = Self {
            keys,
            slots: vec![0; cap],
            mask,
            shift,
            first_rep_indices: Vec::new(),
            group_of_row: Vec::with_capacity(keys.len()),
            buckets: Vec::new(),
        };
        for (row_idx, key) in keys.iter().enumerate() {
            let h = hash_bytes_fnv1a(key);
            let mut idx =
                usize::try_from(h.wrapping_mul(FIBONACCI_MULT) >> shift).unwrap_or(0) & mask;
            loop {
                let gid1 = out.slots.get(idx).copied().unwrap_or(0);
                if gid1 == 0 {
                    let new_gid = out.buckets.len();
                    let _ = out
                        .slots
                        .get_mut(idx)
                        .map(|slot| *slot = new_gid.saturating_add(1));
                    out.first_rep_indices.push(row_idx);
                    out.group_of_row.push(new_gid);
                    out.buckets.push(vec![row_idx]);
                    break;
                }
                let gid0 = gid1.saturating_sub(1);
                let is_match = out
                    .first_rep_indices
                    .get(gid0)
                    .and_then(|&rep| keys.get(rep))
                    .is_some_and(|rk| rk.as_slice() == key.as_slice());
                if is_match {
                    out.group_of_row.push(gid0);
                    let _ = out.buckets.get_mut(gid0).map(|b| b.push(row_idx));
                    break;
                }
                idx = idx.wrapping_add(1) & mask;
            }
        }
        out
    }

    /// Returns the number of distinct groups discovered in `self`.
    ///
    /// # Returns
    /// Group cardinality (`0` when `keys` was empty).
    #[must_use]
    pub const fn group_count(&self) -> usize {
        self.buckets.len()
    }

    /// Probes the open-addressed table for `query`, returning its 0-based group id if present.
    ///
    /// # Arguments
    /// * `query` - Probe byte-key slice.
    ///
    /// # Returns
    /// `Some(group_id)` when matched, or `None` when absent.
    #[must_use]
    pub fn lookup_group(&self, query: &[u8]) -> Option<usize> {
        if self.slots.is_empty() {
            return None;
        }
        let h = hash_bytes_fnv1a(query);
        let mut idx =
            usize::try_from(h.wrapping_mul(FIBONACCI_MULT) >> self.shift).unwrap_or(0) & self.mask;
        loop {
            let gid1 = self.slots.get(idx).copied().unwrap_or(0);
            if gid1 == 0 {
                return None;
            }
            let gid0 = gid1.saturating_sub(1);
            let is_match = self
                .first_rep_indices
                .get(gid0)
                .and_then(|&rep| self.keys.get(rep))
                .is_some_and(|rk| rk.as_slice() == query);
            if is_match {
                return Some(gid0);
            }
            idx = idx.wrapping_add(1) & self.mask;
        }
    }
}

/// Strongly-typed interval endpoint and clamping flags for R's `findInterval`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IntervalSearchFlags {
    /// When `true`, closes the outermost boundary (`[vec[m-1], vec[m]]` or `[vec[0], vec[1]]` under `left_open`).
    pub rightmost_closed: bool,
    /// When `true`, clamps indices `0 -> 1` and `m -> m - 1` (`1` when `m == 1`).
    pub all_inside: bool,
    /// When `true`, intervals are `(a, b]` (left-open, right-closed) instead of `[a, b)`.
    pub left_open: bool,
}

/// Verifies that `breakpoints` contains no `NA`/`NaN` values and is sorted non-decreasingly.
///
/// # Arguments
/// * `breakpoints` - Candidate breakpoint [`RDouble`] slice.
///
/// # Returns
/// `true` iff every element is non-`NaN` and `breakpoints[i] <= breakpoints[i + 1]`.
#[must_use]
pub fn validate_non_decreasing_no_na(breakpoints: &[RDouble]) -> bool {
    let mut prev: Option<f64> = None;
    for &d in breakpoints {
        if d.is_na_or_nan() {
            return false;
        }
        let v = d.to_f64();
        if let Some(p) = prev
            && p > v
        {
            return false;
        }
        prev = Some(v);
    }
    true
}

/// Evaluates binary-search `findInterval(x, vec, rightmost.closed, all.inside, left.open)` in `O(|x| log |vec|)`.
///
/// # Arguments
/// * `x` - Query [`RDouble`] slice (`NA`/`NaN` elements produce `RInteger::NA`).
/// * `breakpoints` - Validated non-decreasing non-`NA` [`RDouble`] slice.
/// * `flags` - [`IntervalSearchFlags`] controlling boundary closure and interior clamping.
///
/// # Returns
/// Interval indices (`Vec<RInteger>`, `0..=breakpoints.len()`).
#[must_use]
pub fn find_interval_f64(
    x: &[RDouble],
    breakpoints: &[RDouble],
    flags: IntervalSearchFlags,
) -> Vec<RInteger> {
    let m = breakpoints.len();
    if m == 0 {
        return x
            .iter()
            .map(|&d| {
                if d.is_na_or_nan() {
                    RInteger::NA
                } else {
                    RInteger::ZERO
                }
            })
            .collect();
    }
    x.iter()
        .map(|&d| {
            if d.is_na_or_nan() {
                return RInteger::NA;
            }
            let xv = d.to_f64();
            let mut idx = if flags.left_open {
                breakpoints.partition_point(|b| b.to_f64() < xv)
            } else {
                breakpoints.partition_point(|b| b.to_f64() <= xv)
            };
            if flags.rightmost_closed {
                if flags.left_open {
                    if idx == 0 && breakpoints.first().is_some_and(|b0| xv >= b0.to_f64()) {
                        idx = 1;
                    }
                } else if idx == m && breakpoints.last().is_some_and(|bm| xv <= bm.to_f64()) {
                    idx = m.saturating_sub(1);
                }
            }
            if flags.all_inside {
                if idx == 0 {
                    idx = 1;
                } else if idx == m && m >= 2 {
                    idx = m.saturating_sub(1);
                }
            }
            RInteger::from_finite_i32(i32::try_from(idx).unwrap_or(0)).unwrap_or(RInteger::NA)
        })
        .collect()
}
