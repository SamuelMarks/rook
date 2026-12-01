// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Precomputed line-start byte offset table for `O(log N)` line and UTF-8 column resolution.
//!
//! [`LineIndex`] scans a source buffer once upon registration and answers arbitrary
//! byte-to-[`LineCol`] and line-to-[`Span`] queries via binary search.

use rook_error::{BytePos, ColumnNumber, FileId, LineCol, LineNumber, RookError, RookResult, Span};

/// ASCII Line Feed (`LF`, `0x0A`) byte constant.
const LF_BYTE: u8 = 0x0A;

/// ASCII Carriage Return (`CR`, `0x0D`) byte constant.
const CR_BYTE: u8 = 0x0D;

/// Precomputed table of 0-based byte offsets where each 1-based line begins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineIndex {
    /// Sorted starting byte positions for each 1-based line (`line_starts[0] == 0`).
    line_starts: Vec<BytePos>,
    /// Total byte length of the indexed source text.
    source_len: u32,
}

impl LineIndex {
    /// Builds a [`LineIndex`] for `source` using the maximum `u32::MAX` byte limit.
    ///
    /// # Arguments
    /// * `name` - Logical file name used in error reporting if size limits are exceeded.
    /// * `source` - UTF-8 source text to index.
    ///
    /// # Returns
    /// Constructed [`LineIndex`] with at least one line entry (`BytePos::ZERO`).
    ///
    /// # Errors
    /// Returns [`RookError::SourceFileTooLarge`] if `source.len() > u32::MAX`.
    pub fn new(name: &str, source: &str) -> RookResult<Self> {
        Self::with_max_bytes(name, source, u32::MAX)
    }

    /// Builds a [`LineIndex`] for `source`, enforcing `max_bytes` as an upper size bound.
    ///
    /// # Arguments
    /// * `name` - Logical file name used in error reporting if `source` exceeds `max_bytes`.
    /// * `source` - UTF-8 source text to index.
    /// * `max_bytes` - Maximum allowed byte length for `source`.
    ///
    /// # Returns
    /// Constructed [`LineIndex`] over `source`.
    ///
    /// # Errors
    /// Returns [`RookError::SourceFileTooLarge`] if `source.len()` exceeds `max_bytes`.
    pub fn with_max_bytes(name: &str, source: &str, max_bytes: u32) -> RookResult<Self> {
        let limit_usize = usize::try_from(max_bytes).unwrap_or(usize::MAX);
        if source.len() > limit_usize {
            return Err(RookError::SourceFileTooLarge {
                name: name.to_owned(),
                size: source.len(),
                max_bytes,
            });
        }

        let source_len = u32::try_from(source.len()).unwrap_or(u32::MAX);
        let mut line_starts = vec![BytePos::ZERO];

        for (idx, byte) in source.as_bytes().iter().enumerate() {
            if *byte == LF_BYTE {
                let next_offset = u32::try_from(idx.saturating_add(1)).unwrap_or(u32::MAX);
                line_starts.push(BytePos::new(next_offset));
            }
        }

        Ok(Self {
            line_starts,
            source_len,
        })
    }

    /// Returns the total number of 1-based lines in the indexed buffer (`>= 1`).
    ///
    /// # Returns
    /// Total line count as `u32`.
    #[must_use]
    pub fn line_count(&self) -> u32 {
        u32::try_from(self.line_starts.len()).unwrap_or(u32::MAX)
    }

    /// Returns the total byte length of the indexed buffer.
    ///
    /// # Returns
    /// Source byte length as `u32`.
    #[must_use]
    pub const fn source_len(&self) -> u32 {
        self.source_len
    }

    /// Resolves a byte offset `pos` into a 1-based `(line, column)` coordinate in `O(log N)`.
    ///
    /// # Arguments
    /// * `file` - Source [`FileId`] reported in error variants if `pos` is invalid.
    /// * `source` - Exact UTF-8 source string that was passed when constructing `self`.
    /// * `pos` - Zero-based byte offset (`0 <= pos <= source.len()`).
    ///
    /// # Returns
    /// Resolved 1-based [`LineCol`] coordinate.
    ///
    /// # Errors
    /// Returns [`RookError::SourceOffsetOutOfBounds`] if `pos` exceeds `source.len()`, or
    /// [`RookError::SourceNotCharBoundary`] if `pos` splits a multi-byte UTF-8 scalar.
    pub fn line_col(&self, file: FileId, source: &str, pos: BytePos) -> RookResult<LineCol> {
        let pos_usize = pos.as_usize();
        if pos_usize > source.len() {
            return Err(RookError::SourceOffsetOutOfBounds {
                file,
                offset: pos,
                len: self.source_len,
            });
        }
        if !source.is_char_boundary(pos_usize) {
            return Err(RookError::SourceNotCharBoundary { file, offset: pos });
        }

        let line_idx_zero = match self.line_starts.binary_search(&pos) {
            Ok(exact) => exact,
            Err(insert_point) => insert_point.saturating_sub(1),
        };

        let line_start_pos = self
            .line_starts
            .get(line_idx_zero)
            .copied()
            .unwrap_or(BytePos::ZERO);
        let prefix = source
            .get(line_start_pos.as_usize()..pos_usize)
            .unwrap_or("");
        let col_raw = u32::try_from(prefix.chars().count())
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let line_raw = u32::try_from(line_idx_zero)
            .unwrap_or(u32::MAX)
            .saturating_add(1);

        let line_num = LineNumber::from_raw(line_raw).unwrap_or(LineNumber::MIN);
        let col_num = ColumnNumber::from_raw(col_raw).unwrap_or(ColumnNumber::MIN);
        Ok(LineCol::new(line_num, col_num))
    }

    /// Computes the byte [`Span`] of 1-based `line`, stripping any trailing LF or CRLF bytes.
    ///
    /// # Arguments
    /// * `file` - File identifier embedded in the returned [`Span`].
    /// * `source` - Exact UTF-8 source string that was indexed.
    /// * `line` - One-based line number to retrieve.
    ///
    /// # Returns
    /// `Some(Span)` covering the line's text without line terminators, or `None` if `line`
    /// exceeds [`Self::line_count`].
    #[must_use]
    pub fn line_span(&self, file: FileId, source: &str, line: LineNumber) -> Option<Span> {
        let idx = usize::try_from(line.raw().saturating_sub(1)).unwrap_or(usize::MAX);
        let start = *self.line_starts.get(idx)?;
        let raw_end = self
            .line_starts
            .get(idx.saturating_add(1))
            .map_or(self.source_len, |next| next.raw());

        let bytes = source.as_bytes();
        let mut trimmed_end = usize::try_from(raw_end).unwrap_or(bytes.len());
        if trimmed_end > start.as_usize()
            && bytes.get(trimmed_end.saturating_sub(1)) == Some(&LF_BYTE)
        {
            trimmed_end = trimmed_end.saturating_sub(1);
        }
        if trimmed_end > start.as_usize()
            && bytes.get(trimmed_end.saturating_sub(1)) == Some(&CR_BYTE)
        {
            trimmed_end = trimmed_end.saturating_sub(1);
        }

        let end_pos = BytePos::new(u32::try_from(trimmed_end).unwrap_or(self.source_len));
        Span::try_new(file, start, end_pos).ok()
    }
}
