// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Pure-Rust multi-span diagnostic snippet renderer for [`crate::RookError`].
//!
//! Renders human-readable compiler diagnostics with error codes, file:line:column
//! headers, gutter line numbers, primary (`^`) and secondary (`~`) underline carets,
//! and actionable `help:` hints without any external trait-object error crates.

use crate::RookError;
use crate::span_types::{BytePos, FileId, LineCol, Span, SpanLabel};
use core::fmt::Write as _;

/// Cohesive resolved source line context returned by [`SourceProvider::resolve_line`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedLine<'a> {
    /// Display name or path of the file.
    pub file_name: &'a str,
    /// Full UTF-8 source buffer of the file.
    pub full_source: &'a str,
    /// Resolved 1-based `(line, column)` of the queried byte position.
    pub line_col: LineCol,
    /// Byte [`Span`] of the containing line (excluding CR/LF line terminators).
    pub line_bounds: Span,
    /// UTF-8 text slice of the containing line (excluding CR/LF line terminators).
    pub line_text: &'a str,
}

/// Read-only source lookup interface implemented by `rook_source::SourceMap`.
pub trait SourceProvider {
    /// Resolves `pos` within `file` into its [`ResolvedLine`] snippet context.
    ///
    /// # Arguments
    /// * `file` - Identifier of the registered file.
    /// * `pos` - Starting byte offset of a diagnostic label.
    ///
    /// # Returns
    /// `Some(ResolvedLine)` when `file` exists and `pos` lies on a valid UTF-8 boundary,
    /// otherwise `None`.
    fn resolve_line(&self, file: FileId, pos: BytePos) -> Option<ResolvedLine<'_>>;
}

/// Empty [`SourceProvider`] implementation for rendering diagnostics when no source map is loaded.
#[derive(Debug, Clone, Copy, Default)]
pub struct EmptySourceProvider;

impl SourceProvider for EmptySourceProvider {
    /// Always returns `None` because no files are stored.
    ///
    /// # Arguments
    /// * `_file` - Ignored file identifier.
    /// * `_pos` - Ignored byte offset.
    ///
    /// # Returns
    /// Always `None`.
    fn resolve_line(&self, _file: FileId, _pos: BytePos) -> Option<ResolvedLine<'_>> {
        None
    }
}

/// Renders a [`RookError`] into a deterministic multi-line compiler diagnostic string.
///
/// # Arguments
/// * `error` - The [`RookError`] instance to format.
/// * `sources` - Source map provider supplying file names, text, and line coordinates.
///
/// # Returns
/// Formatted multi-line diagnostic text with header, snippets, carets, and optional hint.
#[must_use]
pub fn render_diagnostic(error: &RookError, sources: &dyn SourceProvider) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "error[{}]: {}", error.code(), error);

    for label in error.labels() {
        out.push_str(&render_span_label(&label, sources));
    }

    if let Some(hint) = error.hint() {
        let _ = writeln!(out, "  = help: {hint}");
    }

    out
}

/// Renders one [`SpanLabel`] block into a formatted snippet string, falling back cleanly
/// when the referenced file or line coordinates are unavailable in `sources`.
///
/// # Arguments
/// * `label` - Span label to render.
/// * `sources` - Source provider queried for file text and line bounds.
///
/// # Returns
/// Formatted snippet block for `label`.
#[must_use]
pub fn render_span_label(label: &SpanLabel, sources: &dyn SourceProvider) -> String {
    let mut out = String::new();
    let file_id = label.span.file();
    let marker = if label.is_primary { '^' } else { '~' };

    if let Some(resolved) = sources.resolve_line(file_id, label.span.start()) {
        let line_num_str = resolved.line_col.line.to_string();
        let gutter_pad = " ".repeat(line_num_str.len());
        let col_offset =
            usize::try_from(resolved.line_col.column.raw().saturating_sub(1)).unwrap_or(0);
        let caret_width =
            compute_caret_width(resolved.full_source, label.span, resolved.line_bounds);
        let indent = " ".repeat(col_offset);
        let carets: String = core::iter::repeat_n(marker, caret_width).collect();

        let _ = writeln!(
            out,
            "{gutter_pad}--> {}:{}",
            resolved.file_name, resolved.line_col
        );
        let _ = writeln!(out, "{gutter_pad} |");
        let _ = writeln!(out, "{line_num_str} | {}", resolved.line_text);
        if label.message.is_empty() {
            let _ = writeln!(out, "{gutter_pad} | {indent}{carets}");
        } else {
            let _ = writeln!(out, "{gutter_pad} | {indent}{carets} {}", label.message);
        }
        return out;
    }

    let _ = writeln!(
        out,
        "  --> {}:{}..{} ({})",
        file_id,
        label.span.start(),
        label.span.end(),
        label.message
    );
    out
}

/// Computes the number of underline carets (`>= 1`) to draw on the starting line of `span`.
///
/// # Arguments
/// * `src` - Full UTF-8 source text of the file.
/// * `span` - Highlighted target span.
/// * `line_bounds` - Byte bounds of the starting line of `span`.
///
/// # Returns
/// Number of UTF-8 characters (`>= 1`) to underline on the starting line.
fn compute_caret_width(src: &str, span: Span, line_bounds: Span) -> usize {
    let clamped_end = if span.end().raw() <= line_bounds.end().raw() {
        span.end()
    } else {
        line_bounds.end()
    };
    let slice_opt = src.get(span.start().as_usize()..clamped_end.as_usize());
    let char_len = slice_opt.map_or(0, |s| s.chars().count());
    if char_len == 0 { 1 } else { char_len }
}
