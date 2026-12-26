// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed `FNV-1a` content-hash cache for sub-30ms incremental `rook-doc-check` sweeps.

use rook_error::RookResult;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Schema version invalidating cached entries whenever `rook-doc-check` rules tighten.
pub const DOC_CACHE_SCHEMA_VERSION: u32 = 2;

/// Cached verification fingerprint for a single passing file.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct CachedFileStamp {
    /// Byte length of the verified UTF-8 content.
    pub byte_len: u64,
    /// 64-bit `FNV-1a` digest of the verified UTF-8 content.
    pub fnv1a_hash: u64,
}

impl CachedFileStamp {
    /// Computes the `(byte_len, fnv1a_hash)` stamp for `content`.
    ///
    /// # Arguments
    /// * `content` - UTF-8 file text.
    ///
    /// # Returns
    /// Deterministic [`CachedFileStamp`].
    #[must_use]
    pub fn from_content(content: &str) -> Self {
        Self {
            byte_len: u64::try_from(content.len()).unwrap_or(u64::MAX),
            fnv1a_hash: fnv1a_64(content.as_bytes()),
        }
    }
}

/// Strongly-typed on-disk cache mapping file paths to passing [`CachedFileStamp`]s.
#[derive(Deserialize)]
pub struct DocCheckCache {
    /// Cache format version (`DOC_CACHE_SCHEMA_VERSION`).
    pub schema_version: u32,
    /// Sorted map of file path string -> passing [`CachedFileStamp`].
    pub entries: BTreeMap<String, CachedFileStamp>,
}

impl Default for DocCheckCache {
    /// Constructs an empty [`DocCheckCache`] tagged with [`DOC_CACHE_SCHEMA_VERSION`].
    ///
    /// # Returns
    /// Empty [`DocCheckCache`].
    fn default() -> Self {
        Self {
            schema_version: DOC_CACHE_SCHEMA_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

impl DocCheckCache {
    /// Loads a [`DocCheckCache`] from `path`, returning an empty cache if missing or stale.
    ///
    /// # Arguments
    /// * `path` - Cache JSON path (e.g. `target/rook-doc-check-cache.json`).
    ///
    /// # Returns
    /// Loaded [`DocCheckCache`] when valid and schema-matched, otherwise `DocCheckCache::default()`.
    #[must_use]
    pub fn load_or_empty(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(parsed) = serde_json::from_str::<Self>(&raw) else {
            return Self::default();
        };
        if parsed.schema_version == DOC_CACHE_SCHEMA_VERSION {
            parsed
        } else {
            Self::default()
        }
    }

    /// Returns `true` when `display_path` matches `stamp` in this cache.
    ///
    /// # Arguments
    /// * `display_path` - Path key to look up.
    /// * `stamp` - Observed [`CachedFileStamp`] of the current file buffer.
    ///
    /// # Returns
    /// `true` if the file was previously verified with identical length and hash.
    #[must_use]
    pub fn is_fresh(&self, display_path: &str, stamp: CachedFileStamp) -> bool {
        self.entries.get(display_path).copied() == Some(stamp)
    }

    /// Serializes and writes this [`DocCheckCache`] to `path`.
    ///
    /// # Arguments
    /// * `path` - Destination JSON file path.
    ///
    /// # Returns
    /// `Ok(())` on write completion.
    ///
    /// # Errors
    /// Returns [`rook_error::RookError::Io`] if writing `path` fails.
    pub fn save_to(&self, path: &Path) -> RookResult<()> {
        let mut buf = format!(
            "{{\"schema_version\":{},\"entries\":{{",
            self.schema_version
        );
        for (idx, (key, val)) in self.entries.iter().enumerate() {
            if idx > 0 {
                buf.push(',');
            }
            buf.push('"');
            for ch in key.chars() {
                if ch == '\\' || ch == '"' {
                    buf.push('\\');
                }
                buf.push(ch);
            }
            buf.push_str("\":{\"byte_len\":");
            buf.push_str(&val.byte_len.to_string());
            buf.push_str(",\"fnv1a_hash\":");
            buf.push_str(&val.fnv1a_hash.to_string());
            buf.push('}');
        }
        buf.push_str("}}\n");
        fs::write(path, buf)?;
        Ok(())
    }
}

/// Computes the deterministic 64-bit `FNV-1a` digest of `bytes`.
///
/// # Arguments
/// * `bytes` - Input byte slice.
///
/// # Returns
/// 64-bit `FNV-1a` hash word.
#[must_use]
pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}
