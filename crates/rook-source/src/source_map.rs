// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed source file registry (`SourceMap` and `SourceFile`).
//!
//! Stores virtual (REPL, synthesized, test) and disk-backed `.R` / IR source files
//! with lossless UTF-8 and raw byte views and implements [`rook_error::SourceProvider`].

use crate::line_index::LineIndex;
use rook_error::{BytePos, FileId, ResolvedLine, RookError, RookResult, SourceProvider, Span};
use std::fs;
use std::path::{Path, PathBuf};

/// Provenance classification for a [`SourceFile`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceOrigin {
    /// In-memory virtual buffer (e.g., REPL input, generated snippet, unit test).
    Virtual,
    /// File loaded from a host filesystem path.
    Disk(
        /// Filesystem path used when loading the file.
        PathBuf,
    ),
}

/// Immutable registered source buffer with precomputed [`LineIndex`].
#[derive(Debug, Clone)]
pub struct SourceFile {
    /// Unique 1-based identifier within the owning [`SourceMap`].
    id: FileId,
    /// Human-readable display name or path string.
    name: String,
    /// Provenance (virtual vs disk-backed).
    origin: SourceOrigin,
    /// Full lossless UTF-8 source buffer.
    content: String,
    /// Precomputed `O(log N)` line-offset index.
    line_index: LineIndex,
}

impl SourceFile {
    /// Returns the unique [`FileId`] of this source file.
    ///
    /// # Returns
    /// 1-based [`FileId`].
    #[must_use]
    pub const fn id(&self) -> FileId {
        self.id
    }

    /// Returns the logical display name or path of this source file.
    ///
    /// # Returns
    /// UTF-8 name slice.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the [`SourceOrigin`] describing how this file was created.
    ///
    /// # Returns
    /// Reference to [`SourceOrigin`].
    #[must_use]
    pub const fn origin(&self) -> &SourceOrigin {
        &self.origin
    }

    /// Returns the full UTF-8 source string.
    ///
    /// # Returns
    /// Lossless `&str` view of the buffer.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.content
    }

    /// Returns the raw UTF-8 byte view of the source buffer.
    ///
    /// # Returns
    /// Byte slice `&[u8]` of the buffer.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8] {
        self.content.as_bytes()
    }

    /// Returns the byte length of the source buffer.
    ///
    /// # Returns
    /// Length in bytes as `u32`.
    #[must_use]
    pub const fn len_bytes(&self) -> u32 {
        self.line_index.source_len()
    }

    /// Returns `true` when the source buffer contains zero bytes.
    ///
    /// # Returns
    /// `true` if empty, `false` otherwise.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.line_index.source_len() == 0
    }

    /// Returns a reference to the precomputed [`LineIndex`].
    ///
    /// # Returns
    /// Borrowed [`LineIndex`].
    #[must_use]
    pub const fn line_index(&self) -> &LineIndex {
        &self.line_index
    }

    /// Extracts the UTF-8 substring covered by `span` after validating file ownership and UTF-8 bounds.
    ///
    /// # Arguments
    /// * `span` - Validated byte interval belonging to this file.
    ///
    /// # Returns
    /// Borrowed `&str` slice for `[span.start(), span.end())`.
    ///
    /// # Errors
    /// Returns [`RookError::SpanFileMismatch`] if `span.file() != self.id()`,
    /// [`RookError::SourceOffsetOutOfBounds`] if `span.end()` exceeds buffer length, or
    /// [`RookError::SourceNotCharBoundary`] if either endpoint splits a UTF-8 scalar.
    pub fn slice(&self, span: Span) -> RookResult<&str> {
        if span.file() != self.id {
            return Err(RookError::SpanFileMismatch {
                left: self.id,
                right: span.file(),
            });
        }
        let end_usize = span.end().as_usize();
        if end_usize > self.content.len() {
            return Err(RookError::SourceOffsetOutOfBounds {
                file: self.id,
                offset: span.end(),
                len: self.len_bytes(),
            });
        }
        let start_usize = span.start().as_usize();
        if !self.content.is_char_boundary(start_usize) {
            return Err(RookError::SourceNotCharBoundary {
                file: self.id,
                offset: span.start(),
            });
        }
        if !self.content.is_char_boundary(end_usize) {
            return Err(RookError::SourceNotCharBoundary {
                file: self.id,
                offset: span.end(),
            });
        }
        Ok(self.content.get(start_usize..end_usize).unwrap_or(""))
    }
}

/// Registry owning all [`SourceFile`] instances for a compilation or REPL session.
#[derive(Debug, Clone)]
pub struct SourceMap {
    /// Contiguous 0-indexed storage (`FileId(n)` is stored at `n - 1`).
    files: Vec<SourceFile>,
    /// Maximum number of files permitted in this map.
    max_files: u32,
    /// Maximum byte size permitted for any single file in this map.
    max_file_bytes: u32,
}

impl Default for SourceMap {
    /// Creates an empty [`SourceMap`] with default full `u32` limits.
    ///
    /// # Returns
    /// Empty [`SourceMap`].
    fn default() -> Self {
        Self::new()
    }
}

impl SourceMap {
    /// Creates a new empty [`SourceMap`] allowing up to `u32::MAX - 1` files of up to `u32::MAX` bytes.
    ///
    /// # Returns
    /// Empty [`SourceMap`].
    #[must_use]
    pub const fn new() -> Self {
        Self::with_limits(u32::MAX.saturating_sub(1), u32::MAX)
    }

    /// Creates an empty [`SourceMap`] with explicit file count and per-file byte limits.
    ///
    /// # Arguments
    /// * `max_files` - Maximum number of files that can be registered.
    /// * `max_file_bytes` - Maximum byte length allowed for any single registered file.
    ///
    /// # Returns
    /// Configured empty [`SourceMap`].
    #[must_use]
    pub const fn with_limits(max_files: u32, max_file_bytes: u32) -> Self {
        Self {
            files: Vec::new(),
            max_files,
            max_file_bytes,
        }
    }

    /// Returns the number of files currently registered in this map.
    ///
    /// # Returns
    /// Count of registered [`SourceFile`] entries.
    #[must_use]
    pub const fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Returns `true` if no files have been registered yet.
    ///
    /// # Returns
    /// `true` when `file_count() == 0`, otherwise `false`.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Registers an in-memory virtual source file and returns its newly assigned [`FileId`].
    ///
    /// # Arguments
    /// * `name` - Logical display name (e.g., `"<repl>"` or `"test.R"`).
    /// * `content` - Full UTF-8 source text.
    ///
    /// # Returns
    /// Newly assigned [`FileId`].
    ///
    /// # Errors
    /// Returns [`RookError::SourceMapCapacityExceeded`] if `max_files` has been reached, or
    /// [`RookError::SourceFileTooLarge`] if `content.len()` exceeds `max_file_bytes`.
    pub fn add_virtual_file(
        &mut self,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> RookResult<FileId> {
        self.insert_file(name.into(), SourceOrigin::Virtual, content.into())
    }

    /// Reads a UTF-8 file from disk at `path`, registers it, and returns its [`FileId`].
    ///
    /// # Arguments
    /// * `path` - Filesystem path to load.
    ///
    /// # Returns
    /// Newly assigned [`FileId`] for the loaded disk file.
    ///
    /// # Errors
    /// Returns [`RookError::Io`] if reading `path` fails,
    /// [`RookError::SourceMapCapacityExceeded`] if `max_files` is exceeded, or
    /// [`RookError::SourceFileTooLarge`] if the file size exceeds `max_file_bytes`.
    pub fn load_disk_file(&mut self, path: &Path) -> RookResult<FileId> {
        let content = fs::read_to_string(path).map_err(|err| RookError::io_with_path(path, err))?;
        let display_name = path.to_string_lossy().into_owned();
        self.insert_file(
            display_name,
            SourceOrigin::Disk(path.to_path_buf()),
            content,
        )
    }

    /// Internal helper inserting a validated [`SourceFile`] into `self.files`.
    ///
    /// # Arguments
    /// * `name` - Display name for diagnostics.
    /// * `origin` - Provenance (`Virtual` vs `Disk`).
    /// * `content` - UTF-8 text buffer.
    ///
    /// # Returns
    /// Newly assigned [`FileId`].
    ///
    /// # Errors
    /// Returns [`RookError::SourceMapCapacityExceeded`] or [`RookError::SourceFileTooLarge`].
    fn insert_file(
        &mut self,
        name: String,
        origin: SourceOrigin,
        content: String,
    ) -> RookResult<FileId> {
        let next_raw = u32::try_from(self.files.len())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        if next_raw > self.max_files {
            return Err(RookError::SourceMapCapacityExceeded {
                name,
                max_files: self.max_files,
            });
        }
        let line_index = LineIndex::with_max_bytes(&name, &content, self.max_file_bytes)?;
        let id = FileId::from_raw(next_raw).unwrap_or(FileId::MIN);
        self.files.push(SourceFile {
            id,
            name,
            origin,
            content,
            line_index,
        });
        Ok(id)
    }

    /// Retrieves a registered [`SourceFile`] by its [`FileId`].
    ///
    /// # Arguments
    /// * `file` - 1-based identifier of the file to fetch.
    ///
    /// # Returns
    /// Shared reference to the registered [`SourceFile`].
    ///
    /// # Errors
    /// Returns [`RookError::UnknownFileId`] if `file` is not present in this [`SourceMap`].
    pub fn get_file(&self, file: FileId) -> RookResult<&SourceFile> {
        let idx = usize::try_from(file.raw().saturating_sub(1)).unwrap_or(usize::MAX);
        self.files.get(idx).ok_or(RookError::UnknownFileId { file })
    }
}

impl SourceProvider for SourceMap {
    /// Resolves `pos` within `file` into its [`ResolvedLine`] snippet context.
    ///
    /// # Arguments
    /// * `file` - Identifier of the registered file.
    /// * `pos` - Starting byte offset of a diagnostic label.
    ///
    /// # Returns
    /// `Some(ResolvedLine)` when `file` exists and `pos` lies on a valid UTF-8 boundary,
    /// otherwise `None`.
    fn resolve_line(&self, file: FileId, pos: BytePos) -> Option<ResolvedLine<'_>> {
        let sf = self.get_file(file).ok()?;
        let full_source = sf.as_str();
        let line_col = sf.line_index().line_col(file, full_source, pos).ok()?;
        let fallback_bounds = Span::point(file, pos);
        let line_bounds = sf
            .line_index()
            .line_span(file, full_source, line_col.line)
            .unwrap_or(fallback_bounds);
        let line_text = full_source
            .get(line_bounds.start().as_usize()..line_bounds.end().as_usize())
            .unwrap_or("");
        Some(ResolvedLine {
            file_name: sf.name(),
            full_source,
            line_col,
            line_bounds,
            line_text,
        })
    }
}
