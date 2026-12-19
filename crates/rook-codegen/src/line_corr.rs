// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Source provenance (`MlirSourceLoc`) and IR line correlation spans (`rook-codegen::line_corr`).

use core::fmt;
use rook_error::{ColumnNumber, LineNumber, SourceProvider, Span};
use std::collections::BTreeMap;

/// Resolved 1-based source file, line, and column coordinate attached to an [`crate::MlirInst`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MlirSourceLoc {
    /// Logical source file display name (e.g., `"script.R"` or `"<showcase.R>"`).
    pub file: String,
    /// One-based source line number.
    pub line: LineNumber,
    /// One-based UTF-8 character column number.
    pub col: ColumnNumber,
}

impl MlirSourceLoc {
    /// Constructs a new [`MlirSourceLoc`] from resolved file, line, and column coordinates.
    ///
    /// # Arguments
    /// * `file` - Logical source filename.
    /// * `line` - One-based [`LineNumber`].
    /// * `col` - One-based [`ColumnNumber`].
    ///
    /// # Returns
    /// Initialized [`MlirSourceLoc`].
    #[must_use]
    pub fn new(file: impl Into<String>, line: LineNumber, col: ColumnNumber) -> Self {
        Self {
            file: file.into(),
            line,
            col,
        }
    }

    /// Resolves an optional byte [`Span`] against `sources` into an [`MlirSourceLoc`].
    ///
    /// # Arguments
    /// * `span` - Optional originating byte [`Span`].
    /// * `sources` - [`SourceProvider`] mapping `(FileId, BytePos)` to 1-based `(line, column)`.
    ///
    /// # Returns
    /// `Some(MlirSourceLoc)` when `span` is `Some` and `sources` resolves its starting offset, else `None`.
    #[must_use]
    pub fn from_span(span: Option<Span>, sources: &dyn SourceProvider) -> Option<Self> {
        let sp = span?;
        let resolved = sources.resolve_line(sp.file(), sp.start())?;
        Some(Self {
            file: resolved.file_name.to_owned(),
            line: resolved.line_col.line,
            col: resolved.line_col.column,
        })
    }

    /// Formats the upstream MLIR trailing location suffix (` loc("<file>":<line>:<col>)`).
    ///
    /// # Returns
    /// Escaped MLIR `loc(...)` suffix string with a leading space.
    #[must_use]
    pub fn format_mlir_suffix(&self) -> String {
        let escaped = escape_mlir_loc_filename(&self.file);
        format!(" loc(\"{escaped}\":{}:{})", self.line, self.col)
    }

    /// Formats an LLVM IR trailing debug provenance comment (` ; !dbg <file>:<line>:<col>`).
    ///
    /// # Returns
    /// Valid LLVM IR trailing comment suffix with a leading space.
    #[must_use]
    pub fn format_llvm_dbg_suffix(&self) -> String {
        let clean = sanitize_inline_loc_filename(&self.file);
        format!(" ; !dbg {clean}:{}:{}", self.line, self.col)
    }

    /// Formats a native assembly trailing provenance comment (` <prefix> loc <file>:<line>:<col>`).
    ///
    /// # Arguments
    /// * `comment_prefix` - Target assembler comment token (`"#"` for `x86_64`, `";"` for `AArch64`).
    ///
    /// # Returns
    /// Trailing assembly comment string with a leading space.
    #[must_use]
    pub fn format_asm_loc_suffix(&self, comment_prefix: &str) -> String {
        let clean = sanitize_inline_loc_filename(&self.file);
        format!(" {comment_prefix} loc {clean}:{}:{}", self.line, self.col)
    }
}

impl fmt::Display for MlirSourceLoc {
    /// Formats [`MlirSourceLoc`] as `<file>:<line>:<col>`.
    ///
    /// # Arguments
    /// * `f` - Destination formatter.
    ///
    /// # Returns
    /// `fmt::Result`.
    ///
    /// # Errors
    /// Propagates formatter errors.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

/// Inclusive 1-based line interval `[start_line, end_line]` in emitted MLIR, LLVM IR, WAT, or assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OutputLineRange {
    /// Inclusive 1-based starting line number (`>= 1`).
    pub start_line: u32,
    /// Inclusive 1-based ending line number (`>= start_line`).
    pub end_line: u32,
}

impl OutputLineRange {
    /// Constructs a validated 1-based inclusive [`OutputLineRange`], clamping `end_line >= start_line`.
    ///
    /// # Arguments
    /// * `start_line` - Starting 1-based line number.
    /// * `end_line` - Ending 1-based line number.
    ///
    /// # Returns
    /// Normalized [`OutputLineRange`].
    #[must_use]
    pub const fn new(start_line: u32, end_line: u32) -> Self {
        let s = if start_line == 0 { 1 } else { start_line };
        let e = if end_line < s { s } else { end_line };
        Self {
            start_line: s,
            end_line: e,
        }
    }
}

/// Deterministic map from 1-based R source line numbers to sorted, coalesced [`OutputLineRange`] spans.
pub type LineCorrelationMap = BTreeMap<u32, Vec<OutputLineRange>>;

/// Incremental `O(delta)` 1-based line tracker for append-only IR and assembly text buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputLineCursor {
    /// Prefix byte count of the output buffer already scanned for `'\n'` delimiters.
    scanned_bytes: usize,
    /// Cached 1-based line number of the next line to be appended (`1 + newline_count`).
    next_line: u32,
}

impl Default for OutputLineCursor {
    /// Constructs a fresh [`OutputLineCursor`] positioned at byte `0` (1-based line `1`).
    ///
    /// # Returns
    /// Initialized [`Self`].
    fn default() -> Self {
        Self::new()
    }
}

impl OutputLineCursor {
    /// Constructs a fresh [`OutputLineCursor`] positioned at byte `0` (1-based line `1`).
    ///
    /// # Returns
    /// Initialized [`Self`].
    #[must_use]
    pub const fn new() -> Self {
        Self {
            scanned_bytes: 0,
            next_line: 1,
        }
    }

    /// Scans only bytes appended to `buf` since the last query and returns the 1-based line
    /// number of the next line to be written (`1 + newline_count(buf)`).
    ///
    /// # Arguments
    /// * `buf` - Append-only output text buffer accumulated so far.
    ///
    /// # Returns
    /// `1 + newline_count(buf)`.
    #[must_use]
    pub fn next_line_1based(&mut self, buf: &str) -> u32 {
        let delta_newlines = buf
            .get(self.scanned_bytes..)
            .unwrap_or("")
            .matches('\n')
            .count();
        self.scanned_bytes = buf.len();
        let add = u32::try_from(delta_newlines).unwrap_or(u32::MAX);
        self.next_line = self.next_line.saturating_add(add);
        self.next_line
    }

    /// Scans only bytes appended to `buf` since the last query and returns the inclusive 1-based
    /// ending line number (`>= start_line`).
    ///
    /// # Arguments
    /// * `buf` - Append-only output text buffer after emitting one or more lines.
    /// * `start_line` - 1-based starting line captured before emission.
    ///
    /// # Returns
    /// Inclusive 1-based ending line (`>= start_line`).
    #[must_use]
    pub fn last_written_line_1based(&mut self, buf: &str, start_line: u32) -> u32 {
        self.next_line_1based(buf).saturating_sub(1).max(start_line)
    }
}

/// Computes the 1-based line number of the next line to be appended to `buf`.
///
/// # Arguments
/// * `buf` - Output text buffer accumulated so far.
///
/// # Returns
/// `1 + newline_count(buf)`.
#[must_use]
pub fn next_output_line_1based(buf: &str) -> u32 {
    OutputLineCursor::default().next_line_1based(buf)
}

/// Computes the 1-based line number of the last completed line in `buf` (`>= start_line`).
///
/// # Arguments
/// * `buf` - Output text buffer after emitting one or more lines.
/// * `start_line` - 1-based starting line captured before emission.
///
/// # Returns
/// Inclusive 1-based ending line (`>= start_line`).
#[must_use]
pub fn last_written_line_1based(buf: &str, start_line: u32) -> u32 {
    OutputLineCursor::new().last_written_line_1based(buf, start_line)
}

/// Records `[start_line, end_line]` for 1-based `source_line` into `map`, coalescing adjacent or
/// overlapping ranges in ascending order.
///
/// # Arguments
/// * `map` - Mutable [`LineCorrelationMap`].
/// * `source_line` - One-based R source line number.
/// * `start_line` - Inclusive 1-based output start line.
/// * `end_line` - Inclusive 1-based output end line.
pub fn record_line_correlation(
    map: &mut LineCorrelationMap,
    source_line: u32,
    start_line: u32,
    end_line: u32,
) {
    if source_line == 0 {
        return;
    }
    let range = OutputLineRange::new(start_line, end_line);
    let ranges = map.entry(source_line).or_default();
    if let Some(last) = ranges.last_mut()
        && range.start_line <= last.end_line.saturating_add(1)
        && range.end_line.saturating_add(1) >= last.start_line
    {
        if range.start_line < last.start_line {
            last.start_line = range.start_line;
        }
        if range.end_line > last.end_line {
            last.end_line = range.end_line;
        }
        return;
    }
    ranges.push(range);
}

/// Shifts every [`OutputLineRange`] in `map` downward by `line_offset` lines.
///
/// Used when a module header is prepended ahead of an emitted function body buffer.
///
/// # Arguments
/// * `map` - Source [`LineCorrelationMap`] with body-relative 1-based line numbers.
/// * `line_offset` - Number of header lines prepended before line 1 of the body buffer.
///
/// # Returns
/// Shifted [`LineCorrelationMap`] with final document 1-based line numbers.
#[must_use]
pub fn shift_line_correlations(map: &LineCorrelationMap, line_offset: u32) -> LineCorrelationMap {
    let mut out = LineCorrelationMap::new();
    for (&src_line, ranges) in map {
        let shifted = ranges
            .iter()
            .map(|r| OutputLineRange {
                start_line: r.start_line.saturating_add(line_offset),
                end_line: r.end_line.saturating_add(line_offset),
            })
            .collect();
        out.insert(src_line, shifted);
    }
    out
}

/// Escapes `\` and `"` inside a filename for an MLIR string literal `loc("...")`.
///
/// # Arguments
/// * `raw` - Raw logical filename.
///
/// # Returns
/// Escaped single-line filename string.
fn escape_mlir_loc_filename(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' | '\r' => out.push('_'),
            other => out.push(other),
        }
    }
    out
}

/// Sanitizes control characters out of `raw` for single-line `; !dbg` and `# loc` comments.
///
/// # Arguments
/// * `raw` - Raw logical filename.
///
/// # Returns
/// Single-line filename without `\r` or `\n`.
fn sanitize_inline_loc_filename(raw: &str) -> String {
    raw.chars()
        .map(|c| if matches!(c, '\n' | '\r') { '_' } else { c })
        .collect()
}
