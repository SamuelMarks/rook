// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Result alias, path-annotated I/O wrapper, and panic-free assertion helpers (`rook-error::constructors`).

use crate::RookError;
use derive_more::{Display, Error};
use std::path::PathBuf;

/// Canonical result alias used across every crate, tool, and test in the `rook` workspace.
pub type RookResult<T> = core::result::Result<T, RookError>;

/// Strongly-typed host I/O error payload carrying optional filesystem path provenance.
#[derive(Debug, Display, Error)]
#[display("I/O error{}: {source}", Self::fmt_optional_path(path.as_ref()))]
pub struct IoFailure {
    /// Optional filesystem path involved in the failed I/O operation.
    pub path: Option<PathBuf>,
    /// Underlying standard library I/O error.
    #[error(source)]
    pub source: std::io::Error,
}

impl IoFailure {
    /// Formats an optional path suffix for [`IoFailure`] display messages.
    ///
    /// # Arguments
    /// * `path` - Optional filesystem path reference.
    ///
    /// # Returns
    /// Formatted `" ('<path>')"` string when `Some`, or empty string when `None`.
    fn fmt_optional_path(path: Option<&PathBuf>) -> String {
        path.map_or_else(String::new, |p| format!(" ('{}')", p.display()))
    }
}

impl From<std::io::Error> for RookError {
    /// Converts a bare [`std::io::Error`] into [`RookError::Io`] without a path attachment.
    ///
    /// # Arguments
    /// * `source` - Underlying standard I/O error.
    ///
    /// # Returns
    /// [`RookError::Io`] wrapping `source` with `path: None`.
    fn from(source: std::io::Error) -> Self {
        Self::from(IoFailure { path: None, source })
    }
}

impl RookError {
    /// Constructs a [`RookError::Io`] annotated with the filesystem `path` that failed.
    ///
    /// # Arguments
    /// * `path` - Filesystem path involved in the I/O operation.
    /// * `source` - Underlying standard I/O error.
    ///
    /// # Returns
    /// Path-annotated [`RookError::Io`].
    #[must_use]
    pub fn io_with_path(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::from(IoFailure {
            path: Some(path.into()),
            source,
        })
    }
}

/// Evaluates `condition` without panicking, returning [`RookError::ToolQualityGate`] when `false`.
///
/// Used across `rook` tools, invariants, and panic-free `RookResult<()>` test suites.
///
/// # Arguments
/// * `condition` - Boolean predicate expected to hold.
/// * `message` - Diagnostic description emitted if `condition` is `false`.
///
/// # Returns
/// `Ok(())` when `condition` is `true`.
///
/// # Errors
/// Returns [`RookError::ToolQualityGate`] when `condition` is `false`.
pub fn ensure(condition: bool, message: &str) -> RookResult<()> {
    if condition {
        Ok(())
    } else {
        Err(RookError::ToolQualityGate {
            tool: "ensure",
            message: message.to_owned(),
        })
    }
}
