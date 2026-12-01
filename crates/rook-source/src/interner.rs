// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Deterministic fixed-seed symbol interner (`SymbolInterner` and `SymbolId`).
//!
//! Uses 64-bit FNV-1a hashing with power-of-two bucket chains so symbol IDs and hash
//! probe orders are 100% reproducible across runs, platforms, and threads without
//! process-random hash seeds.

use core::fmt;
use core::num::NonZeroU32;
use rook_error::{RookError, RookResult};

/// 64-bit FNV-1a offset basis constant for deterministic symbol hashing.
const FNV1A_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;

/// 64-bit FNV-1a prime multiplier constant.
const FNV1A_PRIME: u64 = 0x0100_0000_01b3;

/// Strongly-typed 1-based identifier for an interned identifier or string symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SymbolId(
    /// Underlying non-zero 32-bit symbol index.
    NonZeroU32,
);

impl SymbolId {
    /// Minimum valid 1-based [`SymbolId`] (`1`).
    pub const MIN: Self = Self(NonZeroU32::MIN);

    /// Constructs a [`SymbolId`] from a raw 1-based `u32` value.
    ///
    /// # Arguments
    /// * `raw` - One-based raw symbol identifier; `0` is rejected.
    ///
    /// # Returns
    /// `Some(SymbolId)` if `raw >= 1`, or `None` if `raw == 0`.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// Returns the underlying raw 1-based `u32` value.
    ///
    /// # Returns
    /// Non-zero `u32` representation of this [`SymbolId`].
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for SymbolId {
    /// Formats [`SymbolId`] as `sym#<id>`.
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
        write!(f, "sym#{}", self.0.get())
    }
}

/// Deterministic string interner mapping unique UTF-8 strings to compact [`SymbolId`] handles.
#[derive(Debug, Clone)]
pub struct SymbolInterner {
    /// Contiguous 0-indexed table of owned interned strings (`SymbolId(n)` is at `n - 1`).
    strings: Vec<String>,
    /// Power-of-two hash buckets storing colliding [`SymbolId`] entries.
    buckets: Vec<Vec<SymbolId>>,
    /// Maximum number of unique symbols allowed in this interner.
    max_symbols: u32,
}

impl Default for SymbolInterner {
    /// Creates an empty [`SymbolInterner`] with default capacity (`16` buckets, `u32::MAX - 1` limit).
    ///
    /// # Returns
    /// Empty deterministic [`SymbolInterner`].
    fn default() -> Self {
        Self::new()
    }
}

impl SymbolInterner {
    /// Creates an empty [`SymbolInterner`] with `16` initial buckets and full `u32` symbol limit.
    ///
    /// # Returns
    /// Empty [`SymbolInterner`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_buckets_and_limit(16, u32::MAX.saturating_sub(1))
    }

    /// Creates an empty [`SymbolInterner`] with a custom bucket count and maximum symbol limit.
    ///
    /// # Arguments
    /// * `initial_buckets` - Requested initial bucket count (rounded up to a power of two `>= 2`).
    /// * `max_symbols` - Maximum number of unique interned symbols permitted.
    ///
    /// # Returns
    /// Configured empty [`SymbolInterner`].
    #[must_use]
    pub fn with_buckets_and_limit(initial_buckets: usize, max_symbols: u32) -> Self {
        let normalized = initial_buckets.max(2).next_power_of_two();
        Self {
            strings: Vec::new(),
            buckets: vec![Vec::new(); normalized],
            max_symbols,
        }
    }

    /// Returns the number of unique symbols currently interned.
    ///
    /// # Returns
    /// Count of unique symbols.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.strings.len()
    }

    /// Returns `true` if zero symbols have been interned.
    ///
    /// # Returns
    /// `true` when empty, `false` otherwise.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    /// Interns `text`, returning its existing [`SymbolId`] if already present or allocating a new one.
    ///
    /// # Arguments
    /// * `text` - UTF-8 symbol text to deduplicate and intern.
    ///
    /// # Returns
    /// Canonical [`SymbolId`] representing `text`.
    ///
    /// # Errors
    /// Returns [`RookError::SymbolTableCapacityExceeded`] if `text` is new and `max_symbols`
    /// has already been reached.
    pub fn intern(&mut self, text: &str) -> RookResult<SymbolId> {
        if let Some(existing) = self.lookup(text) {
            return Ok(existing);
        }

        let next_raw = u32::try_from(self.strings.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        if next_raw > self.max_symbols {
            return Err(RookError::SymbolTableCapacityExceeded {
                max_symbols: self.max_symbols,
            });
        }

        if self.strings.len() >= self.buckets.len() {
            self.rehash(self.buckets.len().saturating_mul(2));
        }

        let sym = SymbolId::from_raw(next_raw).unwrap_or(SymbolId::MIN);
        self.strings.push(text.to_owned());

        let bucket_idx = Self::bucket_index(text, self.buckets.len());
        let _ = self
            .buckets
            .get_mut(bucket_idx)
            .map(|bucket| bucket.push(sym));

        Ok(sym)
    }

    /// Looks up `text` without inserting it.
    ///
    /// # Arguments
    /// * `text` - UTF-8 string to search for.
    ///
    /// # Returns
    /// `Some(SymbolId)` if `text` has already been interned, otherwise `None`.
    #[must_use]
    pub fn lookup(&self, text: &str) -> Option<SymbolId> {
        let bucket_idx = Self::bucket_index(text, self.buckets.len());
        let bucket = self.buckets.get(bucket_idx).map_or(&[][..], Vec::as_slice);
        for &candidate in bucket {
            let str_idx = usize::try_from(candidate.raw().saturating_sub(1)).unwrap_or(usize::MAX);
            if self.strings.get(str_idx).map(String::as_str) == Some(text) {
                return Some(candidate);
            }
        }
        None
    }

    /// Resolves an interned [`SymbolId`] back to its canonical `&str`.
    ///
    /// # Arguments
    /// * `symbol` - Previously interned [`SymbolId`] handle.
    ///
    /// # Returns
    /// Canonical UTF-8 `&str` slice for `symbol`.
    ///
    /// # Errors
    /// Returns [`RookError::UnknownSymbolId`] if `symbol` was not allocated by this interner.
    pub fn resolve(&self, symbol: SymbolId) -> RookResult<&str> {
        let idx = usize::try_from(symbol.raw().saturating_sub(1)).unwrap_or(usize::MAX);
        self.strings
            .get(idx)
            .map(String::as_str)
            .ok_or_else(|| RookError::UnknownSymbolId {
                raw_id: symbol.raw(),
            })
    }

    /// Rebuilds the hash bucket table with `new_bucket_count` power-of-two buckets.
    ///
    /// # Arguments
    /// * `new_bucket_count` - New power-of-two bucket count (`>= 2`).
    fn rehash(&mut self, new_bucket_count: usize) {
        let mut new_buckets = vec![Vec::new(); new_bucket_count];
        for (idx_zero, stored) in self.strings.iter().enumerate() {
            let raw = u32::try_from(idx_zero)
                .unwrap_or(u32::MAX)
                .saturating_add(1);
            let sym = SymbolId::from_raw(raw).unwrap_or(SymbolId::MIN);
            let bucket_idx = Self::bucket_index(stored, new_bucket_count);
            let _ = new_buckets
                .get_mut(bucket_idx)
                .map(|bucket| bucket.push(sym));
        }
        self.buckets = new_buckets;
    }

    /// Computes deterministic 64-bit FNV-1a hash of `text` masked to `bucket_count`.
    ///
    /// # Arguments
    /// * `text` - Input UTF-8 string bytes to hash.
    /// * `bucket_count` - Power-of-two number of buckets (`>= 2`).
    ///
    /// # Returns
    /// Bucket index in `0..bucket_count`.
    fn bucket_index(text: &str, bucket_count: usize) -> usize {
        let mut hash = FNV1A_OFFSET_BASIS;
        for &byte in text.as_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(FNV1A_PRIME);
        }
        let mask = u64::try_from(bucket_count.saturating_sub(1)).unwrap_or(0);
        usize::try_from(hash & mask).unwrap_or(0)
    }
}
