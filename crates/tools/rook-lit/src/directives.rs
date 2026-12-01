// SPDX-License-Identifier: Apache-2.0 WITH LLVM-exception
//! Directive parser for `# RUN:`, `# XFAIL:`, and `# CHECK*:` comments in test files.
//!
//! Supports both `#` (R, shell, Python) and `//` (IR, C, Rust) comment prefixes so `.R`,
//! `.hlrir`, `.rir`, and `.mlir` test files share a single parser.

use rook_error::{RookError, RookResult};
use std::path::Path;

/// Specific `FileCheck` assertion flavor parsed from a comment line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckKind {
    /// `CHECK:`: Matches on the current or any subsequent line, advancing the cursor.
    Check,
    /// `CHECK-NEXT:`: Matches strictly on the line immediately following the previous match.
    CheckNext,
    /// `CHECK-SAME:`: Matches strictly on the same line after the previous match end.
    CheckSame,
    /// `CHECK-NOT:`: Asserts the pattern does not occur before the next positive match or EOF.
    CheckNot,
    /// `CHECK-DAG:`: Matches unordered within a consecutive `CHECK-DAG` group.
    CheckDag,
    /// `CHECK-LABEL:`: Anchors a named section boundary, flushing prior `CHECK-NOT` checks.
    CheckLabel,
}

/// Single parsed `FileCheck` directive with 1-based source line provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckDirective {
    /// Assertion kind (`CHECK`, `CHECK-NEXT`, etc.).
    pub kind: CheckKind,
    /// Trimmed pattern string (may contain `[[VAR:regex]]` and `[[VAR]]` expressions).
    pub pattern: String,
    /// One-based line number in the test file where this directive appeared.
    pub line_number: u32,
}

/// Complete set of `lit` execution and `FileCheck` directives extracted from one test file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LitTestSpec {
    /// Ordered shell command lines extracted from `RUN:` directives.
    pub run_commands: Vec<String>,
    /// Ordered `FileCheck` directives verified against command output.
    pub checks: Vec<CheckDirective>,
    /// Whether the test is marked `XFAIL:` (expected to fail).
    pub xfail: bool,
}

/// Parses all `RUN:`, `XFAIL:`, and `CHECK*:` directives from `source`.
///
/// # Arguments
/// * `path` - Test file path used for [`RookError::LitDirective`] diagnostics.
/// * `source` - Full UTF-8 text of the test file.
///
/// # Returns
/// Validated [`LitTestSpec`] containing at least one `RUN:` command.
///
/// # Errors
/// Returns [`RookError::LitDirective`] if any directive has an empty payload or if zero
/// `RUN:` directives exist in `source`.
pub fn parse_lit_directives(path: &Path, source: &str) -> RookResult<LitTestSpec> {
    let mut run_commands = Vec::new();
    let mut checks = Vec::new();
    let mut xfail = false;

    for (idx_zero, raw_line) in source.lines().enumerate() {
        let line_no = u32::try_from(idx_zero)
            .unwrap_or(u32::MAX)
            .saturating_add(1);
        let Some(body) = strip_comment_prefix(raw_line) else {
            continue;
        };

        if let Some(rest) = body.strip_prefix("RUN:") {
            let cmd = rest.trim();
            if cmd.is_empty() {
                return Err(RookError::LitDirective {
                    path: path.to_path_buf(),
                    line: line_no,
                    message: "empty `RUN:` directive".to_owned(),
                });
            }
            run_commands.push(cmd.to_owned());
        } else if let Some(rest) = body.strip_prefix("XFAIL:") {
            if rest.trim().is_empty() {
                return Err(RookError::LitDirective {
                    path: path.to_path_buf(),
                    line: line_no,
                    message: "empty `XFAIL:` directive".to_owned(),
                });
            }
            xfail = true;
        } else if let Some((kind, raw_pat)) = match_check_prefix(body) {
            let pat = raw_pat.trim();
            if pat.is_empty() {
                return Err(RookError::LitDirective {
                    path: path.to_path_buf(),
                    line: line_no,
                    message: "empty `CHECK` pattern".to_owned(),
                });
            }
            checks.push(CheckDirective {
                kind,
                pattern: pat.to_owned(),
                line_number: line_no,
            });
        }
    }

    if run_commands.is_empty() {
        return Err(RookError::LitDirective {
            path: path.to_path_buf(),
            line: 1,
            message: "test file contains no `RUN:` directives".to_owned(),
        });
    }

    Ok(LitTestSpec {
        run_commands,
        checks,
        xfail,
    })
}

/// Strips leading whitespace and a `#` or `//` comment leader from `line`.
///
/// # Arguments
/// * `line` - Single line from a test file.
///
/// # Returns
/// `Some(&str)` with trimmed comment text when `line` starts with `#` or `//`, else `None`.
fn strip_comment_prefix(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    trimmed
        .strip_prefix('#')
        .or_else(|| trimmed.strip_prefix("//"))
        .map(str::trim_start)
}

/// Matches any supported `CHECK*:` prefix at the start of `comment_body`.
///
/// # Arguments
/// * `comment_body` - Trimmed text following `#` or `//`.
///
/// # Returns
/// `Some((CheckKind, remaining_pattern))` if `comment_body` starts with a `CHECK` tag,
/// otherwise `None`.
fn match_check_prefix(comment_body: &str) -> Option<(CheckKind, &str)> {
    const TABLE: [(&str, CheckKind); 6] = [
        ("CHECK-LABEL:", CheckKind::CheckLabel),
        ("CHECK-NEXT:", CheckKind::CheckNext),
        ("CHECK-SAME:", CheckKind::CheckSame),
        ("CHECK-NOT:", CheckKind::CheckNot),
        ("CHECK-DAG:", CheckKind::CheckDag),
        ("CHECK:", CheckKind::Check),
    ];
    for (prefix, kind) in TABLE {
        if let Some(rest) = comment_body.strip_prefix(prefix) {
            return Some((kind, rest));
        }
    }
    None
}
