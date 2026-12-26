// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Unified workspace error core (`rook-error`).
//!
//! In compliance with Rook's strict architectural mandate, the entire workspace uses
//! **one** unified error enum [`RookError`] powered by `derive_more` (`Display`, `Error`,
//! `From`), completely eliminating `anyhow`, `thiserror`, `eyre`, and trait-object errors.

#![debugger_visualizer(natvis_file = "../../../share/natvis/rook.natvis")]

/// Stable diagnostic error codes (`E0001`..).
pub mod code;
/// Canonical `RookResult<T>`, path-annotated `IoFailure`, and panic-free `ensure` helper.
pub mod constructors;
/// Single unified `RookError` enum (`derive_more::{Display, Error, From}`).
pub mod error_enum;
/// Diagnostic code mapping, span-label extraction, remediation hints, and rendering on `RookError`.
pub mod metadata;
/// Chronologically ordered R 4.0–4.6 language standard selector (`RLanguageVersion`).
pub mod r_version;
/// Multi-span pure-Rust diagnostic snippet rendering.
pub mod render;
/// Source coordinate and span primitives shared across all crates.
pub mod span_types;

pub use code::DiagnosticCode;
pub use constructors::{IoFailure, RookResult, ensure};
pub use error_enum::RookError;
pub use r_version::RLanguageVersion;
pub use render::{
    EmptySourceProvider, ResolvedLine, SourceProvider, render_diagnostic, render_span_label,
};
pub use span_types::{BytePos, ColumnNumber, FileId, LineCol, LineNumber, Span, SpanLabel};
