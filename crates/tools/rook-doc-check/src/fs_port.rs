// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Hexagonal filesystem port and UTF-8 BOM / SPDX header helpers (`rook-doc-check::fs_port`).

use rook_error::{RookError, RookResult};
use std::fs;
use std::path::{Path, PathBuf};

/// UTF-8 byte-order mark (`U+FEFF`) forbidden before line-1 SPDX headers.
pub const UTF8_BOM: char = '\u{feff}';

/// Expected line-1 SPDX header prefix for Rust, WIT, ESM `.mjs`, and TypeScript `.d.ts`/`.ts` files.
pub const SLASH_SPDX_HEADER: &str = "// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Expected SPDX header line for `.toml`, `.py`, `.sh`, `.R`, `.hlrir`, `.rir`, and `.spec` files.
pub const HASH_SPDX_HEADER: &str = "# SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Expected line-1 SPDX header for WebAssembly Text Format (`.wat`) files.
pub const WAT_SPDX_HEADER: &str = ";; SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Expected line-1 SPDX header for C23 extension header (`.h`) files.
pub const C_HEADER_SPDX_HEADER: &str =
    "/* SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception */";

/// Expected line-1 SPDX header for R documentation (`.Rd`) manual files.
pub const RD_SPDX_HEADER: &str = "% SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception";

/// Strips an unexpected UTF-8 BOM (recording a violation) and verifies line-1 `expected_spdx`.
///
/// # Arguments
/// * `display_path` - Human-readable file path for diagnostics.
/// * `content` - Raw file text.
/// * `expected_spdx` - Required line-1 SPDX prefix.
/// * `violations` - Mutable violation accumulator.
///
/// # Returns
/// BOM-stripped file text.
pub fn strip_bom_and_require_spdx<'a>(
    display_path: &str,
    content: &'a str,
    expected_spdx: &str,
    violations: &mut Vec<String>,
) -> &'a str {
    let clean = content.strip_prefix(UTF8_BOM).map_or(content, |stripped| {
        violations.push(format!(
            "{display_path}: unexpected UTF-8 BOM before line-1 SPDX header"
        ));
        stripped
    });
    if !clean.starts_with(expected_spdx) {
        violations.push(format!("{display_path}: missing line-1 `{expected_spdx}`"));
    }
    clean
}

/// Thread-safe hexagonal filesystem port enabling parallel `rayon` scans and deterministic fault injection.
pub trait DocFs: Send + Sync {
    /// Lists sorted `(entry_path, is_dir)` pairs inside `dir`.
    ///
    /// # Arguments
    /// * `dir` - Directory path to scan.
    ///
    /// # Returns
    /// Sorted list of `(PathBuf, bool)` child entries.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading `dir` fails.
    fn read_dir_sorted(&self, dir: &Path) -> RookResult<Vec<(PathBuf, bool)>>;

    /// Reads the UTF-8 contents of `path`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading or UTF-8 decoding fails.
    fn read_to_string(&self, path: &Path) -> RookResult<String>;
}

/// Production [`DocFs`] backed by portable `std::fs` operations.
#[derive(Debug, Clone, Copy, Default)]
pub struct StdDocFs;

impl DocFs for StdDocFs {
    /// Lists sorted `(entry_path, is_dir)` pairs inside `dir` via `std::fs::read_dir`.
    ///
    /// # Arguments
    /// * `dir` - Directory path to scan.
    ///
    /// # Returns
    /// Sorted list of `(PathBuf, bool)` child entries.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `dir` on failure.
    fn read_dir_sorted(&self, dir: &Path) -> RookResult<Vec<(PathBuf, bool)>> {
        let mut paths: Vec<PathBuf> = fs::read_dir(dir)
            .map_err(|e| RookError::io_with_path(dir, e))?
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect();
        paths.sort();
        Ok(paths
            .into_iter()
            .map(|path| {
                let is_dir = path.is_dir();
                (path, is_dir)
            })
            .collect())
    }

    /// Reads UTF-8 text from `path` via `std::fs::read_to_string`.
    ///
    /// # Arguments
    /// * `path` - File path to read.
    ///
    /// # Returns
    /// Owned UTF-8 string.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] annotated with `path` on failure.
    fn read_to_string(&self, path: &Path) -> RookResult<String> {
        fs::read_to_string(path).map_err(|e| RookError::io_with_path(path, e))
    }
}
