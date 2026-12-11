// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal virtual filesystem (`MemoryVfs`) and monotonic clock (`HostClockState`) (`rook-wasm::vfs`).
//!
//! Avoids `std::fs` and `std::time::Instant::now()` on freestanding `wasm32-unknown-unknown`
//! guests while enabling multi-file `source("utils.R")` R scripts and deterministic timing.

use rook_error::{RookError, RookResult};
use std::collections::BTreeMap;

/// Normalizes a virtual filesystem path by trimming whitespace and leading `"./"` prefixes.
///
/// # Arguments
/// * `raw_path` - User-supplied virtual path.
///
/// # Returns
/// Normalized non-empty path string.
///
/// # Errors
/// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) if the normalized path is empty.
pub fn normalize_vfs_path(raw_path: &str) -> RookResult<String> {
    let mut trimmed = raw_path.trim();
    while let Some(rest) = trimmed.strip_prefix("./") {
        trimmed = rest;
    }
    if trimmed.is_empty() {
        return Err(RookError::WasmUnsupportedOperation {
            operation: "vfs_path",
            detail: "virtual filesystem path must not be empty".to_owned(),
        });
    }
    Ok(trimmed.to_owned())
}

/// Deterministic in-memory virtual filesystem mounted inside `rook-wasm`.
#[derive(Debug, Clone, Default)]
pub struct MemoryVfs {
    /// Map from normalized UTF-8 virtual path to raw file bytes.
    files: BTreeMap<String, Vec<u8>>,
}

impl MemoryVfs {
    /// Creates an empty [`MemoryVfs`].
    ///
    /// # Returns
    /// Empty [`MemoryVfs`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes `data` at `path`, creating or overwriting the virtual file.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    /// * `data` - Raw file payload bytes.
    ///
    /// # Returns
    /// `Ok(())` on success.
    ///
    /// # Errors
    /// Propagates [`normalize_vfs_path`] errors if `path` is empty.
    pub fn write_file(&mut self, path: &str, data: Vec<u8>) -> RookResult<()> {
        let key = normalize_vfs_path(path)?;
        self.files.insert(key, data);
        Ok(())
    }

    /// Reads the raw bytes stored at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// Shared byte slice `&[u8]`.
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) if `path` is empty or does not exist.
    pub fn read_file(&self, path: &str) -> RookResult<&[u8]> {
        let key = normalize_vfs_path(path)?;
        self.files
            .get(&key)
            .map(Vec::as_slice)
            .ok_or_else(|| RookError::WasmUnsupportedOperation {
                operation: "vfs_read",
                detail: format!("virtual file '{key}' not found in MemoryVfs"),
            })
    }

    /// Removes the virtual file at `path`.
    ///
    /// # Arguments
    /// * `path` - Virtual file path.
    ///
    /// # Returns
    /// `Ok(true)` if removed, `Ok(false)` if absent.
    ///
    /// # Errors
    /// Propagates [`normalize_vfs_path`] errors if `path` is empty.
    pub fn remove_file(&mut self, path: &str) -> RookResult<bool> {
        let key = normalize_vfs_path(path)?;
        Ok(self.files.remove(&key).is_some())
    }

    /// Lists all mounted virtual file paths in deterministic lexicographical order, joined by `\n`.
    ///
    /// # Returns
    /// Newline-delimited UTF-8 file listing.
    #[must_use]
    pub fn list_files_newline(&self) -> String {
        self.files.keys().cloned().collect::<Vec<_>>().join("\n")
    }

    /// Pre-expands top-level `source("path.R")` lines against mounted UTF-8 virtual files.
    ///
    /// Allows multi-file browser R projects to load helper scripts from [`MemoryVfs`] without OS `std::fs`.
    ///
    /// # Arguments
    /// * `source` - Input R script text.
    ///
    /// # Returns
    /// Expanded R script text.
    ///
    /// # Errors
    /// Returns [`RookError::WasmUnsupportedOperation`] (`E0908`) if a referenced `source("...")` virtual file is missing or non-UTF-8.
    pub fn expand_virtual_source_directives(&self, source: &str) -> RookResult<String> {
        if self.files.is_empty() || !source.contains("source(") {
            return Ok(source.to_owned());
        }
        let mut out = String::with_capacity(source.len());
        for line in source.lines() {
            let trimmed = line.trim();
            if let Some(inner) = trimmed
                .strip_prefix("source(\"")
                .and_then(|r| r.strip_suffix("\")"))
            {
                let bytes = self.read_file(inner)?;
                let text = core::str::from_utf8(bytes).map_err(|_| {
                    RookError::WasmUnsupportedOperation {
                        operation: "vfs_source",
                        detail: format!("virtual file '{inner}' is not valid UTF-8"),
                    }
                })?;
                out.push_str(text);
            } else {
                out.push_str(line);
            }
            out.push('\n');
        }
        Ok(out)
    }
}

/// Injectable monotonic microsecond clock safe across browsers, Cloudflare Workers, and WASI.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostClockState {
    /// Current monotonic microsecond reading.
    micros: u64,
}

impl HostClockState {
    /// Sets the active monotonic timestamp in microseconds (injected from JS `performance.now() * 1000`).
    ///
    /// # Arguments
    /// * `micros` - Monotonic microsecond timestamp.
    pub const fn set_micros(&mut self, micros: u64) {
        self.micros = micros;
    }

    /// Reads the monotonic microsecond clock, advancing by `1` microsecond to preserve strict monotonicity.
    ///
    /// # Returns
    /// Monotonic microsecond timestamp.
    pub const fn read_and_tick(&mut self) -> u64 {
        let cur = self.micros;
        self.micros = self.micros.saturating_add(1);
        cur
    }
}
