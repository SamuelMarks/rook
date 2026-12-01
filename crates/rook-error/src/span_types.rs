// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Strongly-typed source coordinate, file identifier, byte offset, and span types.
//!
//! These foundational copyable value types live in `rook-error` (and are publicly
//! re-exported by `rook-source`) so that every subsystem in the workspace can attach
//! exact source provenance to [`crate::RookError`] without circular crate dependencies.

use core::fmt;
use core::num::NonZeroU32;

/// Strongly-typed 1-based identifier for a file registered in a source map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(
    /// Underlying non-zero 32-bit identifier.
    NonZeroU32,
);

impl FileId {
    /// Minimum valid 1-based [`FileId`] (`1`).
    pub const MIN: Self = Self(NonZeroU32::MIN);

    /// Constructs a [`FileId`] from a raw 1-based `u32` integer.
    ///
    /// # Arguments
    /// * `raw` - Raw 1-based identifier; `0` is rejected as invalid.
    ///
    /// # Returns
    /// `Some(FileId)` when `raw >= 1`, or `None` when `raw == 0`.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// Constructs a [`FileId`] from a validated [`NonZeroU32`].
    ///
    /// # Arguments
    /// * `id` - Validated non-zero 32-bit file identifier.
    ///
    /// # Returns
    /// The wrapped [`FileId`].
    #[must_use]
    pub const fn from_non_zero(id: NonZeroU32) -> Self {
        Self(id)
    }

    /// Returns the underlying raw 1-based `u32` identifier.
    ///
    /// # Returns
    /// Non-zero `u32` representation of this [`FileId`].
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for FileId {
    /// Formats the [`FileId`] as `file#<id>`.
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
        write!(f, "file#{}", self.0.get())
    }
}

/// Strongly-typed 0-based UTF-8 byte offset within a single source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BytePos(
    /// Underlying 0-based byte offset.
    u32,
);

impl BytePos {
    /// Zero byte offset at the start of a file.
    pub const ZERO: Self = Self(0);

    /// Constructs a [`BytePos`] from a raw `u32` byte offset.
    ///
    /// # Arguments
    /// * `raw` - Zero-based byte offset from the beginning of a source file.
    ///
    /// # Returns
    /// Wrapped [`BytePos`].
    #[must_use]
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Attempts to construct a [`BytePos`] from a `usize` byte offset.
    ///
    /// # Arguments
    /// * `offset` - Zero-based `usize` byte offset to convert without truncation.
    ///
    /// # Returns
    /// `Some(BytePos)` if `offset <= u32::MAX`, otherwise `None`.
    #[must_use]
    pub fn try_from_usize(offset: usize) -> Option<Self> {
        u32::try_from(offset).ok().map(Self)
    }

    /// Returns the raw `u32` byte offset.
    ///
    /// # Returns
    /// Zero-based `u32` byte offset.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Converts this [`BytePos`] into a `usize` for safe slice range indexing.
    ///
    /// # Returns
    /// Zero-based `usize` byte offset.
    #[must_use]
    pub fn as_usize(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }

    /// Advances this byte offset by `delta` bytes using checked `u32` addition.
    ///
    /// # Arguments
    /// * `delta` - Number of bytes to add to `self`.
    ///
    /// # Returns
    /// `Some(BytePos)` if `self.raw() + delta` does not overflow `u32`, otherwise `None`.
    #[must_use]
    pub const fn checked_add(self, delta: u32) -> Option<Self> {
        match self.0.checked_add(delta) {
            Some(sum) => Some(Self(sum)),
            None => None,
        }
    }
}

impl fmt::Display for BytePos {
    /// Formats the [`BytePos`] as its raw byte index.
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
        write!(f, "{}", self.0)
    }
}

/// Strongly-typed 1-based line number within a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineNumber(
    /// Underlying non-zero 1-based line index.
    NonZeroU32,
);

impl LineNumber {
    /// Minimum valid 1-based [`LineNumber`] (`1`).
    pub const MIN: Self = Self(NonZeroU32::MIN);

    /// Constructs a 1-based [`LineNumber`] from a raw `u32`.
    ///
    /// # Arguments
    /// * `raw` - Raw 1-based line number; `0` is rejected.
    ///
    /// # Returns
    /// `Some(LineNumber)` if `raw >= 1`, or `None` if `raw == 0`.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// Returns the raw 1-based `u32` line number.
    ///
    /// # Returns
    /// Non-zero 1-based line number.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for LineNumber {
    /// Formats the 1-based line number.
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
        write!(f, "{}", self.0.get())
    }
}

/// Strongly-typed 1-based UTF-8 character column number within a source line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ColumnNumber(
    /// Underlying non-zero 1-based character column index.
    NonZeroU32,
);

impl ColumnNumber {
    /// Minimum valid 1-based [`ColumnNumber`] (`1`).
    pub const MIN: Self = Self(NonZeroU32::MIN);

    /// Constructs a 1-based [`ColumnNumber`] from a raw `u32`.
    ///
    /// # Arguments
    /// * `raw` - Raw 1-based column number; `0` is rejected.
    ///
    /// # Returns
    /// `Some(ColumnNumber)` if `raw >= 1`, or `None` if `raw == 0`.
    #[must_use]
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    /// Returns the raw 1-based `u32` column number.
    ///
    /// # Returns
    /// Non-zero 1-based column number.
    #[must_use]
    pub const fn raw(self) -> u32 {
        self.0.get()
    }
}

impl fmt::Display for ColumnNumber {
    /// Formats the 1-based column number.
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
        write!(f, "{}", self.0.get())
    }
}

/// Resolved 1-based `(line, column)` human-readable source coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LineCol {
    /// One-based line number.
    pub line: LineNumber,
    /// One-based UTF-8 character column number.
    pub column: ColumnNumber,
}

impl LineCol {
    /// Constructs a [`LineCol`] from validated [`LineNumber`] and [`ColumnNumber`] values.
    ///
    /// # Arguments
    /// * `line` - One-based line number.
    /// * `column` - One-based UTF-8 character column number.
    ///
    /// # Returns
    /// Combined [`LineCol`] coordinate.
    #[must_use]
    pub const fn new(line: LineNumber, column: ColumnNumber) -> Self {
        Self { line, column }
    }
}

impl fmt::Display for LineCol {
    /// Formats [`LineCol`] as `line:column`.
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
        write!(f, "{}:{}", self.line, self.column)
    }
}

/// Validated half-open byte interval `[start, end)` within a single [`FileId`].
///
/// Invariant: `start.raw() <= end.raw()` holds for every constructed [`Span`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    /// Identifier of the source file containing this span.
    file: FileId,
    /// Inclusive starting byte offset (`start <= end`).
    start: BytePos,
    /// Exclusive ending byte offset (`end >= start`).
    end: BytePos,
}

impl Span {
    /// Constructs a validated [`Span`] if `start <= end`.
    ///
    /// # Arguments
    /// * `file` - Source file identifier.
    /// * `start` - Inclusive starting byte offset.
    /// * `end` - Exclusive ending byte offset.
    ///
    /// # Returns
    /// Wrapped [`Span`] when `start <= end`.
    ///
    /// # Errors
    /// Returns [`crate::RookError::InvalidSpanBounds`] when `start > end`.
    pub const fn try_new(file: FileId, start: BytePos, end: BytePos) -> crate::RookResult<Self> {
        if start.raw() <= end.raw() {
            Ok(Self { file, start, end })
        } else {
            Err(crate::RookError::InvalidSpanBounds { file, start, end })
        }
    }

    /// Constructs a zero-length point [`Span`] at `pos` (`[pos, pos)`).
    ///
    /// # Arguments
    /// * `file` - Source file identifier.
    /// * `pos` - Byte offset for both `start` and `end`.
    ///
    /// # Returns
    /// Zero-width [`Span`] at `pos`.
    #[must_use]
    pub const fn point(file: FileId, pos: BytePos) -> Self {
        Self {
            file,
            start: pos,
            end: pos,
        }
    }

    /// Returns the [`FileId`] associated with this span.
    ///
    /// # Returns
    /// Source [`FileId`].
    #[must_use]
    pub const fn file(self) -> FileId {
        self.file
    }

    /// Returns the inclusive start [`BytePos`] of this span.
    ///
    /// # Returns
    /// Inclusive starting [`BytePos`].
    #[must_use]
    pub const fn start(self) -> BytePos {
        self.start
    }

    /// Returns the exclusive end [`BytePos`] of this span.
    ///
    /// # Returns
    /// Exclusive ending [`BytePos`].
    #[must_use]
    pub const fn end(self) -> BytePos {
        self.end
    }

    /// Returns the byte length `end - start` of this span.
    ///
    /// # Returns
    /// Non-negative length in bytes.
    #[must_use]
    pub const fn len_bytes(self) -> u32 {
        self.end.raw().saturating_sub(self.start.raw())
    }

    /// Returns `true` when `start == end`.
    ///
    /// # Returns
    /// `true` if the span covers zero bytes, `false` otherwise.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.start.raw() == self.end.raw()
    }

    /// Computes the smallest enclosing [`Span`] covering both `self` and `other`.
    ///
    /// # Arguments
    /// * `other` - Second span that must belong to the same [`FileId`].
    ///
    /// # Returns
    /// Merged [`Span`] spanning `[min(start), max(end))`.
    ///
    /// # Errors
    /// Returns [`crate::RookError::SpanFileMismatch`] if `self.file() != other.file()`.
    pub const fn merge(self, other: Self) -> crate::RookResult<Self> {
        if self.file.raw() != other.file.raw() {
            return Err(crate::RookError::SpanFileMismatch {
                left: self.file,
                right: other.file,
            });
        }
        let start = if self.start.raw() <= other.start.raw() {
            self.start
        } else {
            other.start
        };
        let end = if self.end.raw() >= other.end.raw() {
            self.end
        } else {
            other.end
        };
        Ok(Self {
            file: self.file,
            start,
            end,
        })
    }
}

impl fmt::Display for Span {
    /// Formats [`Span`] as `file#<id>:start..end`.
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
        write!(f, "{}:{}..{}", self.file, self.start, self.end)
    }
}

/// Annotated span label attached to a diagnostic message for multi-span rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpanLabel {
    /// Source span to highlight.
    pub span: Span,
    /// Inline explanation rendered beneath the carets.
    pub message: String,
    /// Whether this label uses primary (`^`) vs secondary (`~`) underline markers.
    pub is_primary: bool,
}

impl SpanLabel {
    /// Creates a primary (`^`) [`SpanLabel`].
    ///
    /// # Arguments
    /// * `span` - Primary source span to highlight.
    /// * `message` - Inline label explanation.
    ///
    /// # Returns
    /// Primary [`SpanLabel`].
    #[must_use]
    pub fn primary(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            is_primary: true,
        }
    }

    /// Creates a secondary (`~`) [`SpanLabel`].
    ///
    /// # Arguments
    /// * `span` - Secondary related source span to highlight.
    /// * `message` - Inline context explanation.
    ///
    /// # Returns
    /// Secondary [`SpanLabel`].
    #[must_use]
    pub fn secondary(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
            is_primary: false,
        }
    }
}
