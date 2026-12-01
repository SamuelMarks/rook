// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Source file management, byte spans, `O(log N)` line maps, and symbol interning (`rook-source`).
//!
//! Corresponds to `flang::parser::AllSources` and provenance tables in LLVM Flang,
//! providing byte-accurate spans and deterministic symbol IDs for every stage of `rook`.

/// Deterministic fixed-seed symbol interning.
pub mod interner;
/// `O(log N)` binary-searched line and UTF-8 column index.
pub mod line_index;
/// Virtual and disk-backed source file registry.
pub mod source_map;

pub use interner::{SymbolId, SymbolInterner};
pub use line_index::LineIndex;
pub use rook_error::{BytePos, ColumnNumber, FileId, LineCol, LineNumber, Span, SpanLabel};
pub use source_map::{SourceFile, SourceMap, SourceOrigin};
